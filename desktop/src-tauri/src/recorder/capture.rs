//! The cpal side of a recording: choosing each source's device and format, and the stream whose
//! callback does one thing — hand the buffer, stamped with its arrival time, to the writer thread.

use super::engine::SourceSpec;
use super::io::Clock;
use super::live::SourceFailure;
use super::manifest::Role;
use super::mic_fallback::{self, Cause, Format, FormatRange, Listed, OpenFailure};
use super::wav::{SampleFormat, WavFormat};
use crate::cmd::audio::{device_name, pick_device, AudioDevice, DeviceFallback};
use crate::cmd::permissions::{get_microphone_permission_status, PermissionStatus};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, Sample, SizedSample, Stream, StreamInstant};
use eyre::{bail, Context, Result};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long trying other formats and microphones may take; a device can need a second to refuse.
const FALLBACK_BUDGET: Duration = Duration::from_secs(5);

/// What the streams send to the session's writer thread.
pub enum Msg {
    Chunk {
        source: usize,
        at_ns: u64,
        /// How long before `at_ns` the first sample was captured, as the device tells it.
        latency_ns: Option<u64>,
        data: Vec<u8>,
        peak: f32,
    },
    Failure {
        source: usize,
        failure: SourceFailure,
        message: String,
    },
    /// Nothing to write; look at the recorder's state now.
    Wake,
}

pub struct StreamHandle(Stream);
unsafe impl Send for StreamHandle {}
unsafe impl Sync for StreamHandle {}

impl StreamHandle {
    pub fn play(&self) -> Result<()> {
        self.0.play()?;
        tracing::debug!("Stream started playing");
        Ok(())
    }

    /// Pause, then drop: no callback runs after this returns.
    pub fn stop(self) {
        tracing::debug!("Pausing stream");
        if let Err(error) = self.0.pause() {
            tracing::error!("could not pause a stream: {error:?}");
        }
    }
}

/// A source whose stream is built, and silent until [`StreamHandle::play`]: the device took the
/// format in `spec`, so that is what its files are written in.
pub struct Opened {
    pub stream: StreamHandle,
    pub spec: SourceSpec,
    pub fallback: Option<DeviceFallback>,
}

/// Where a stream's buffers go: to the writer thread, as source number `source`.
#[derive(Clone)]
pub struct Sink {
    pub source: usize,
    pub tx: Sender<Msg>,
    pub clock: Arc<dyn Clock>,
}

/// Peak magnitude of a buffer, normalized to 0..1. Every sample counts: a stride would only ever
/// read some channels of an interleaved buffer and could call a live channel silent.
pub fn buffer_peak<T>(input: &[T]) -> f32
where
    T: Sample,
    f32: FromSample<T>,
{
    let mut peak = 0.0f32;
    for &sample in input.iter() {
        let value = f32::from_sample(sample).abs();
        if value > peak {
            peak = value;
        }
    }
    peak.min(1.0)
}

/// The on-disk format for a device format: 16-bit stays 16-bit, everything wider becomes float.
pub(super) fn wav_sample_format(format: cpal::SampleFormat) -> Result<SampleFormat> {
    match format {
        cpal::SampleFormat::I8 | cpal::SampleFormat::I16 => Ok(SampleFormat::I16),
        cpal::SampleFormat::I32 | cpal::SampleFormat::F32 => Ok(SampleFormat::F32),
        sample_format => bail!("Unsupported sample format '{}'", sample_format),
    }
}

fn bytes_from_i8(input: &[i8]) -> Vec<u8> {
    input
        .iter()
        .flat_map(|&sample| (i16::from(sample) << 8).to_le_bytes())
        .collect()
}

fn bytes_from_i16(input: &[i16]) -> Vec<u8> {
    bytemuck::cast_slice(input).to_vec()
}

fn bytes_from_i32(input: &[i32]) -> Vec<u8> {
    input
        .iter()
        .flat_map(|&sample| (sample as f32 / 2_147_483_648.0).to_le_bytes())
        .collect()
}

fn bytes_from_f32(input: &[f32]) -> Vec<u8> {
    bytemuck::cast_slice(input).to_vec()
}

/// Which stream errors end a source, which are worth a warning, and which are only noise.
fn classify(kind: cpal::ErrorKind) -> Option<SourceFailure> {
    use cpal::ErrorKind::*;
    match kind {
        DeviceNotAvailable | StreamInvalidated | HostUnavailable => Some(SourceFailure::DeviceLost),
        // Rerouted by the system, a glitch the gap fill covers, or only a scheduling refusal.
        DeviceChanged | Xrun | RealtimeDenied => None,
        _ => Some(SourceFailure::Stream),
    }
}

#[allow(unused_variables)]
fn output_device_and_config(
    host: &cpal::Host,
    audio_device: &AudioDevice,
) -> Result<(Device, cpal::SupportedStreamConfig, Option<DeviceFallback>)> {
    // On macOS, use the default output device directly — cpal's loopback support
    // requires this path to build an input stream from an output device.
    #[cfg(target_os = "macos")]
    {
        use eyre::ContextCompat;
        // Without the permission CoreAudio still opens the stream and records silence, so fail
        // clearly instead of handing back an empty recording.
        if !crate::system_audio::is_granted() {
            bail!("System audio recording permission is required to record system audio; grant it in System Settings → Privacy & Security → Screen & System Audio Recording");
        }
        let device = host.default_output_device().context("Failed to get default output device")?;
        let config = device
            .default_output_config()
            .context("Failed to get default output config")?;
        Ok((device, config, None))
    }

    #[cfg(not(target_os = "macos"))]
    {
        let (device, fallback) = pick_device(host, audio_device)?;
        let config = device
            .default_output_config()
            .context("Failed to get default output config")?;
        Ok((device, config, fallback))
    }
}

/// The sound server's name ("pulseaudio", "PulseAudio (on PipeWire 1.0.5)"), asked over its own
/// protocol. `None` if it does not answer within two seconds.
#[cfg(target_os = "linux")]
fn pulse_server_name() -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let name = std::ffi::CString::new(format!("vibe-recorder-{}", std::process::id())).ok();
        let server = name
            .and_then(|name| pulseaudio::Client::from_env(&name).ok())
            .and_then(|client| futures::executor::block_on(client.server_info()).ok())
            .and_then(|info| info.server_name)
            .map(|name| name.to_string_lossy().into_owned());
        tx.send(server).ok();
    });
    rx.recv_timeout(std::time::Duration::from_secs(2)).ok().flatten()
}

/// With a PulseAudio-protocol server, system audio is a sink's monitor source, every stream is
/// opened as f32 (the server converts), and the buffer request depends on which server it is:
/// see [`super::linux::pulse_buffer`].
#[cfg(target_os = "linux")]
fn open_pulse(host: &cpal::Host, requested: &AudioDevice, sink: &Sink) -> Result<Opened> {
    use super::linux::{monitor_id, pulse_buffer, PulseBuffer};
    use eyre::ContextCompat;
    let (device, fallback, name) = if requested.is_input {
        let (device, fallback) = pick_device(host, requested)?;
        let name = device_name(&device);
        (device, fallback, name)
    } else {
        let by_id = |id: &str| {
            host.devices()
                .ok()?
                .find(|device| device.supports_input() && device.id().is_ok_and(|device_id| device_id.to_string() == id))
        };
        match by_id(&monitor_id(&requested.id)) {
            // Named after the sink, as the list showed it; the device itself is "Monitor of ...".
            Some(device) => (device, None, requested.name.clone()),
            None => {
                let output = host.default_output_device().context("No system audio output is available")?;
                let sink_id = output.id().context("The default output has no id")?.to_string();
                let device = by_id(&monitor_id(&sink_id)).context("The default output cannot be recorded")?;
                let fallback = (!requested.id.is_empty()).then(|| DeviceFallback {
                    requested: requested.name.clone(),
                    used: device_name(&output),
                    is_input: false,
                    reason: None,
                });
                (device, fallback, device_name(&output))
            }
        }
    };
    let default = device.default_input_config().context("Failed to get default input config")?;
    let server = pulse_server_name();
    let buffer = pulse_buffer(server.as_deref(), default.sample_rate());
    tracing::debug!("sound server {server:?}: capture buffer {buffer:?}");
    let config = cpal::StreamConfig {
        channels: default.channels(),
        sample_rate: default.sample_rate(),
        buffer_size: match buffer {
            PulseBuffer::ServerDefault => cpal::BufferSize::Default,
            PulseBuffer::Fixed(frames) => cpal::BufferSize::Fixed(frames),
        },
    };
    Ok(Opened {
        spec: SourceSpec {
            role: if requested.is_input { Role::Mic } else { Role::System },
            device_name: name,
            device_id: device.id().map(|id| id.to_string()).unwrap_or_default(),
            format: WavFormat {
                sample_rate: config.sample_rate,
                channels: config.channels,
                sample_format: SampleFormat::F32,
            },
            // The server keeps what a late client has not read yet: late is never lost.
            fill_gaps: false,
        },
        stream: build_stream(&device, config, cpal::SampleFormat::F32, sink)?,
        fallback,
    })
}

fn format_of(config: &cpal::SupportedStreamConfig) -> Format {
    Format {
        channels: config.channels(),
        sample_rate: config.sample_rate(),
        sample_format: config.sample_format(),
    }
}

fn build_format(device: &Device, format: Format, sink: &Sink) -> std::result::Result<StreamHandle, cpal::Error> {
    let config = cpal::StreamConfig {
        channels: format.channels,
        sample_rate: format.sample_rate,
        buffer_size: cpal::BufferSize::Default,
    };
    build_stream(device, config, format.sample_format, sink)
}

/// Open a microphone in the first format it takes. Another microphone is only used in place of
/// the system default, never of one the user picked, and comes back as a fallback to warn about.
fn open_microphone(
    host: &cpal::Host,
    requested: &AudioDevice,
    sink: &Sink,
) -> Result<(Device, Format, StreamHandle, Option<DeviceFallback>)> {
    let (chosen, missing) = pick_device(host, requested)?;
    let deadline = Instant::now() + FALLBACK_BUDGET;
    let may_substitute = requested.follows_default && missing.is_none();
    let failed_id = chosen.id().map(|id| id.to_string()).unwrap_or_default();
    let others = || {
        if !may_substitute || Instant::now() >= deadline {
            return Vec::new();
        }
        let devices: Vec<Device> = host.devices().map(Iterator::collect).unwrap_or_default();
        let listed: Vec<Listed> = devices
            .iter()
            .map(|device| {
                let description = device.description().ok();
                Listed {
                    id: device.id().map(|id| id.to_string()).unwrap_or_default(),
                    is_input: device.supports_input(),
                    device_type: description.as_ref().map(|d| d.device_type()).unwrap_or_default(),
                    interface_type: description.as_ref().map(|d| d.interface_type()).unwrap_or_default(),
                }
            })
            .collect();
        mic_fallback::substitutes(&failed_id, &listed)
            .into_iter()
            .map(|index| devices[index].clone())
            .collect()
    };
    let open = |device: &Device| {
        mic_fallback::open_formats(
            device.default_input_config().map(|config| format_of(&config)),
            || {
                let ranges = device.supported_input_configs()?;
                Ok(ranges
                    .map(|range| FormatRange {
                        channels: range.channels(),
                        min_rate: range.min_sample_rate(),
                        max_rate: range.max_sample_rate(),
                        sample_format: range.sample_format(),
                    })
                    .collect())
            },
            &|| Instant::now() >= deadline,
            |format| build_format(device, format, sink),
        )
        .map_err(explain_permission)
    };
    let requested_name = device_name(&chosen);
    let (device, (format, stream), failure) =
        mic_fallback::open_device(chosen, others, open).map_err(|failure| eyre::eyre!("{failure}"))?;
    let fallback = missing.or_else(|| {
        failure.map(|failure| DeviceFallback {
            requested: requested_name,
            used: device_name(&device),
            is_input: true,
            reason: Some(failure.to_string()),
        })
    });
    if let Some(DeviceFallback {
        requested,
        used,
        reason: Some(reason),
        ..
    }) = &fallback
    {
        tracing::warn!("The default microphone {requested:?} did not open ({reason}); recording from {used:?} instead");
    }
    Ok((device, format, stream, fallback))
}

/// CoreAudio fails in many ways without the microphone permission, none of which say so.
fn explain_permission(mut failure: OpenFailure) -> OpenFailure {
    if matches!(
        get_microphone_permission_status(),
        PermissionStatus::Denied | PermissionStatus::Restricted
    ) {
        failure.cause = Cause::AccessDenied;
    }
    failure
}

/// Choose the device and format for one requested source, and build its stream without starting it.
pub fn open(host: &cpal::Host, requested: &AudioDevice, sink: &Sink) -> Result<Opened> {
    tracing::debug!("Recording from device: {} ({})", requested.name, requested.id);
    #[cfg(target_os = "linux")]
    if host.id() == cpal::HostId::PulseAudio {
        return open_pulse(host, requested, sink);
    }
    let (device, format, stream, fallback) = if requested.is_input {
        open_microphone(host, requested, sink)?
    } else {
        let (device, config, fallback) = output_device_and_config(host, requested)?;
        let format = format_of(&config);
        let stream = build_format(&device, format, sink)?;
        (device, format, stream, fallback)
    };
    Ok(Opened {
        spec: SourceSpec {
            role: if requested.is_input { Role::Mic } else { Role::System },
            device_name: device_name(&device),
            device_id: device.id().map(|id| id.to_string()).unwrap_or_default(),
            format: WavFormat {
                sample_rate: format.sample_rate,
                channels: format.channels,
                sample_format: wav_sample_format(format.sample_format)?,
            },
            fill_gaps: true,
        },
        stream,
        fallback,
    })
}

/// How long ago the first sample of a buffer was captured. cpal's `callback` is the present, except
/// on macOS, where it is the device's own time for the buffer: a callback that runs late does not
/// show in it. There the present comes from `now_ns`, on the same clock.
fn latency_ns(capture: StreamInstant, callback: StreamInstant, now_ns: Option<u64>) -> Option<u64> {
    let now = now_ns.map_or(callback, |now_ns| StreamInstant::from_nanos(now_ns).max(callback));
    now.checked_duration_since(capture).map(|latency| latency.as_nanos() as u64)
}

/// The clock CoreAudio stamps buffers with (`mach_absolute_time`), in nanoseconds.
#[cfg(target_os = "macos")]
fn host_now_ns() -> Option<u64> {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `now` outlives the call that fills it in.
    let failed = unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut now) } != 0;
    (!failed).then_some(now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64)
}

#[cfg(not(target_os = "macos"))]
fn host_now_ns() -> Option<u64> {
    None
}

fn build_typed<T>(
    device: &Device,
    config: cpal::StreamConfig,
    sink: &Sink,
    to_bytes: fn(&[T]) -> Vec<u8>,
) -> std::result::Result<Stream, cpal::Error>
where
    T: SizedSample + 'static,
    f32: FromSample<T>,
{
    let Sink { source, tx, clock } = sink.clone();
    let errors = tx.clone();
    device.build_input_stream(
        config,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let at_ns = clock.now_ns();
            let told = info.timestamp();
            let latency_ns = latency_ns(told.capture, told.callback, host_now_ns());
            tx.send(Msg::Chunk {
                source,
                at_ns,
                latency_ns,
                data: to_bytes(data),
                peak: buffer_peak(data),
            })
            .ok();
        },
        move |error| {
            tracing::error!("An error occurred on stream: {}", error);
            if let Some(failure) = classify(error.kind()) {
                errors
                    .send(Msg::Failure {
                        source,
                        failure,
                        message: error.to_string(),
                    })
                    .ok();
            }
        },
        None,
    )
}

fn build_stream(
    device: &Device,
    config: cpal::StreamConfig,
    sample_format: cpal::SampleFormat,
    sink: &Sink,
) -> std::result::Result<StreamHandle, cpal::Error> {
    let stream = match sample_format {
        cpal::SampleFormat::I8 => build_typed::<i8>(device, config, sink, bytes_from_i8),
        cpal::SampleFormat::I16 => build_typed::<i16>(device, config, sink, bytes_from_i16),
        cpal::SampleFormat::I32 => build_typed::<i32>(device, config, sink, bytes_from_i32),
        cpal::SampleFormat::F32 => build_typed::<f32>(device, config, sink, bytes_from_f32),
        sample_format => Err(cpal::Error::with_message(
            cpal::ErrorKind::UnsupportedConfig,
            format!("Unsupported sample format '{sample_format}'"),
        )),
    }?;
    Ok(StreamHandle(stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_peak_reads_every_channel() {
        // Interleaved stereo with sound only on the right channel.
        let buffer = [0.0f32, 0.5, 0.0, -0.25, 0.0, 0.0, 0.0, 0.0];
        assert_eq!(buffer_peak(&buffer), 0.5);
    }

    #[test]
    fn samples_keep_their_value_on_the_way_to_disk() {
        assert_eq!(bytes_from_i16(&[1, -2]), [1, 0, 0xFE, 0xFF]);
        assert_eq!(bytes_from_i8(&[1, -128]), [0, 1, 0, 0x80]);
        assert_eq!(bytes_from_f32(&[0.5]), 0.5f32.to_le_bytes());
        let wide = bytes_from_i32(&[i32::MIN, 1 << 30]);
        assert_eq!(f32::from_le_bytes(wide[0..4].try_into().unwrap()), -1.0);
        assert_eq!(f32::from_le_bytes(wide[4..8].try_into().unwrap()), 0.5);
    }

    #[test]
    fn a_late_callback_does_not_make_its_audio_newer() {
        let at = |ms: u64| StreamInstant::from_nanos(ms * 1_000_000);
        // Captured at 1000 ms, stamped by the device at 1020, delivered at 1120.
        assert_eq!(latency_ns(at(1000), at(1020), Some(1_120_000_000)), Some(120_000_000));
        assert_eq!(latency_ns(at(1000), at(1020), None), Some(20_000_000));
        // A stamp ahead of the clock is believed over it.
        assert_eq!(latency_ns(at(1000), at(1020), Some(1_010_000_000)), Some(20_000_000));
        assert_eq!(latency_ns(at(1000), at(990), None), None);
    }

    /// The clock must be the one cpal converts CoreAudio's host time to.
    #[cfg(target_os = "macos")]
    #[allow(deprecated)]
    #[test]
    fn the_host_clock_is_core_audios() {
        let mut base = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: `base` outlives the call that fills it in.
        let host = unsafe {
            libc::mach_timebase_info(&mut base);
            libc::mach_absolute_time()
        };
        let host_ns = (u128::from(host) * u128::from(base.numer) / u128::from(base.denom)) as u64;
        assert!(host_now_ns().unwrap().abs_diff(host_ns) < 50_000_000);
    }

    #[test]
    fn only_a_lost_device_ends_a_source() {
        assert_eq!(classify(cpal::ErrorKind::DeviceNotAvailable), Some(SourceFailure::DeviceLost));
        assert_eq!(classify(cpal::ErrorKind::StreamInvalidated), Some(SourceFailure::DeviceLost));
        assert_eq!(classify(cpal::ErrorKind::BackendError), Some(SourceFailure::Stream));
        assert_eq!(classify(cpal::ErrorKind::Xrun), None);
        assert_eq!(classify(cpal::ErrorKind::DeviceChanged), None);
    }
}
