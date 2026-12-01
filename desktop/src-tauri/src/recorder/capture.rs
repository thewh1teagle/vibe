//! The cpal side of a recording: choosing each source's device and format, and the stream whose
//! callback does one thing — hand the buffer, stamped with its arrival time, to the writer thread.

use super::engine::SourceSpec;
use super::io::Clock;
use super::live::SourceFailure;
use super::manifest::Role;
use super::wav::{SampleFormat, WavFormat};
use crate::cmd::audio::{device_name, pick_device, AudioDevice, DeviceFallback};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{Device, FromSample, Sample, SizedSample, Stream};
use eyre::{bail, Context, Result};
use std::sync::mpsc::Sender;
use std::sync::Arc;

/// What the streams send to the session's writer thread.
pub enum Msg {
    Chunk {
        source: usize,
        at_ns: u64,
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
    /// Pause, then drop: no callback runs after this returns.
    pub fn stop(self) {
        tracing::debug!("Pausing stream");
        if let Err(error) = self.0.pause() {
            tracing::error!("could not pause a stream: {error:?}");
        }
    }
}

/// A source ready to stream: the device, how to open it, and how it will be described on disk.
pub struct Opened {
    device: Device,
    config: cpal::StreamConfig,
    sample_format: cpal::SampleFormat,
    pub spec: SourceSpec,
    pub fallback: Option<DeviceFallback>,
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
fn wav_sample_format(format: cpal::SampleFormat) -> Result<SampleFormat> {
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
        use cpal::traits::HostTrait;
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
fn open_pulse(host: &cpal::Host, requested: &AudioDevice) -> Result<Opened> {
    use super::linux::{monitor_id, pulse_buffer, PulseBuffer};
    use cpal::traits::HostTrait;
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
                let sink = host.default_output_device().context("No system audio output is available")?;
                let sink_id = sink.id().context("The default output has no id")?.to_string();
                let device = by_id(&monitor_id(&sink_id)).context("The default output cannot be recorded")?;
                let fallback = (!requested.id.is_empty()).then(|| DeviceFallback {
                    requested: requested.name.clone(),
                    used: device_name(&sink),
                    is_input: false,
                });
                (device, fallback, device_name(&sink))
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
        device,
        config,
        sample_format: cpal::SampleFormat::F32,
        fallback,
    })
}

/// Choose the device and format for one requested source. Opens nothing yet.
pub fn open(host: &cpal::Host, requested: &AudioDevice) -> Result<Opened> {
    tracing::debug!("Recording from device: {} ({})", requested.name, requested.id);
    #[cfg(target_os = "linux")]
    if host.id() == cpal::HostId::PulseAudio {
        return open_pulse(host, requested);
    }
    let (device, config, fallback) = if requested.is_input {
        let (device, fallback) = pick_device(host, requested)?;
        let config = device.default_input_config().context("Failed to get default input config")?;
        (device, config, fallback)
    } else {
        output_device_and_config(host, requested)?
    };
    Ok(Opened {
        spec: SourceSpec {
            role: if requested.is_input { Role::Mic } else { Role::System },
            device_name: device_name(&device),
            device_id: device.id().map(|id| id.to_string()).unwrap_or_default(),
            format: WavFormat {
                sample_rate: config.sample_rate(),
                channels: config.channels(),
                sample_format: wav_sample_format(config.sample_format())?,
            },
            fill_gaps: true,
        },
        sample_format: config.sample_format(),
        config: config.into(),
        device,
        fallback,
    })
}

fn build_typed<T>(
    opened: &Opened,
    source: usize,
    tx: Sender<Msg>,
    clock: Arc<dyn Clock>,
    to_bytes: fn(&[T]) -> Vec<u8>,
) -> Result<Stream>
where
    T: SizedSample + 'static,
    f32: FromSample<T>,
{
    let errors = tx.clone();
    let stream = opened.device.build_input_stream(
        opened.config,
        move |data: &[T], _: &_| {
            let at_ns = clock.now_ns();
            tx.send(Msg::Chunk {
                source,
                at_ns,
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
    )?;
    Ok(stream)
}

/// Build the source's stream and start it. Every buffer goes to `tx` as source number `source`.
pub fn start_stream(opened: &Opened, source: usize, tx: Sender<Msg>, clock: Arc<dyn Clock>) -> Result<StreamHandle> {
    let stream = match opened.sample_format {
        cpal::SampleFormat::I8 => build_typed::<i8>(opened, source, tx, clock, bytes_from_i8),
        cpal::SampleFormat::I16 => build_typed::<i16>(opened, source, tx, clock, bytes_from_i16),
        cpal::SampleFormat::I32 => build_typed::<i32>(opened, source, tx, clock, bytes_from_i32),
        cpal::SampleFormat::F32 => build_typed::<f32>(opened, source, tx, clock, bytes_from_f32),
        sample_format => bail!("Unsupported sample format '{}'", sample_format),
    }?;
    stream.play()?;
    tracing::debug!("Stream started playing");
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
    fn only_a_lost_device_ends_a_source() {
        assert_eq!(classify(cpal::ErrorKind::DeviceNotAvailable), Some(SourceFailure::DeviceLost));
        assert_eq!(classify(cpal::ErrorKind::StreamInvalidated), Some(SourceFailure::DeviceLost));
        assert_eq!(classify(cpal::ErrorKind::BackendError), Some(SourceFailure::Stream));
        assert_eq!(classify(cpal::ErrorKind::Xrun), None);
        assert_eq!(classify(cpal::ErrorKind::DeviceChanged), None);
    }
}
