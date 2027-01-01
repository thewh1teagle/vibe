//! What to try when a microphone refuses its default format, and when to try another microphone.
//! Decisions only: nothing here talks to a device, so every refusal a driver can produce is a test.

use super::capture::wav_sample_format;
use cpal::{DeviceType, ErrorKind, InterfaceType, SampleFormat};

/// Formats tried on one device, the default included.
const MAX_FORMATS: usize = 8;
/// Microphones tried in place of a system default that does not open.
const MAX_SUBSTITUTES: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub channels: u16,
    pub sample_rate: u32,
    pub sample_format: SampleFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatRange {
    pub channels: u16,
    pub min_rate: u32,
    pub max_rate: u32,
    pub sample_format: SampleFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The system refuses this app the microphone: no format and no other device will help.
    AccessDenied,
    /// There is no audio service to open anything with.
    NoHost,
    Device,
}

/// Why a device could not be opened: the first refusal, which is about its own default format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFailure {
    pub cause: Cause,
    pub message: String,
    pub formats_tried: usize,
}

impl std::fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.cause == Cause::AccessDenied {
            return write!(f, "{} ({})", ACCESS_DENIED_HELP, self.message);
        }
        f.write_str(&self.message)?;
        if self.formats_tried > 1 {
            write!(f, " ({} recording formats tried)", self.formats_tried)?;
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
const ACCESS_DENIED_HELP: &str =
    "microphone access is denied; allow Vibe in System Settings → Privacy & Security → Microphone, then try again";
#[cfg(target_os = "windows")]
const ACCESS_DENIED_HELP: &str = "microphone access is denied; in Windows Settings → Privacy & security → Microphone, turn on microphone access and let desktop apps use it, then try again";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const ACCESS_DENIED_HELP: &str = "microphone access is denied; allow this user to use the sound device, then try again";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    OtherFormat,
    /// CoreAudio did not confirm a sample rate change in time. It often lands a moment later, and
    /// the same format then opens without waiting for anything.
    SameFormat,
    GiveUp(Cause),
}

/// E_ACCESSDENIED as std prints it, whole or unwrapped to its Win32 code, and as older cpal did.
const ACCESS_DENIED_CODES: [&str; 3] = ["(os error -2147024891)", "(os error 5)", "(0x80070005)"];

fn after(error: &cpal::Error) -> Next {
    let text = error.to_string();
    // cpal has no kind for WASAPI's E_ACCESSDENIED. The code is matched, not the sentence before
    // it, which Windows translates.
    if error.kind() == ErrorKind::PermissionDenied || ACCESS_DENIED_CODES.iter().any(|code| text.contains(code)) {
        return Next::GiveUp(Cause::AccessDenied);
    }
    match error.kind() {
        ErrorKind::HostUnavailable => Next::GiveUp(Cause::NoHost),
        ErrorKind::DeviceNotAvailable if text.contains("Sample rate update timed out") => Next::SameFormat,
        ErrorKind::DeviceNotAvailable | ErrorKind::DeviceBusy | ErrorKind::ResourceExhausted => Next::GiveUp(Cause::Device),
        _ => Next::OtherFormat,
    }
}

fn recordable(format: SampleFormat) -> bool {
    wav_sample_format(format).is_ok()
}

/// Smaller is better: what is closest to the default first, then what suits speech.
fn rank(format: &Format, default: Option<&Format>) -> (bool, bool, bool, usize, usize) {
    let position = |found: Option<usize>| found.unwrap_or(usize::MAX);
    (
        default.is_some_and(|default| default.channels != format.channels),
        format.channels > 2,
        default.is_some_and(|default| default.sample_rate != format.sample_rate),
        position(USUAL_RATES.iter().position(|rate| *rate == format.sample_rate)),
        position(USUAL_FORMATS.iter().position(|usual| *usual == format.sample_format)),
    )
}

const USUAL_RATES: [u32; 5] = [48_000, 44_100, 32_000, 16_000, 96_000];
const USUAL_FORMATS: [SampleFormat; 4] = [SampleFormat::F32, SampleFormat::I16, SampleFormat::I32, SampleFormat::I8];

/// The formats to try after the default one, best first.
fn alternatives(default: Option<Format>, supported: &[FormatRange]) -> Vec<Format> {
    let mut formats = Vec::new();
    for range in supported
        .iter()
        .filter(|range| recordable(range.sample_format) && range.channels > 0)
    {
        let wanted = default.iter().map(|default| default.sample_rate).chain(USUAL_RATES);
        let mut rates: Vec<u32> = wanted
            .filter(|rate| (range.min_rate..=range.max_rate).contains(rate))
            .collect();
        if rates.is_empty() && range.max_rate > 0 {
            rates.push(range.max_rate);
        }
        for sample_rate in rates {
            let format = Format {
                channels: range.channels,
                sample_rate,
                sample_format: range.sample_format,
            };
            if Some(format) != default && !formats.contains(&format) {
                formats.push(format);
            }
        }
    }
    formats.sort_by_key(|format| rank(format, default.as_ref()));
    formats
}

/// What nearly every microphone accepts, for a device that cannot say what it supports: WASAPI
/// answers that question only when its default format is a supported one.
const COMMON: [FormatRange; 4] = {
    const fn common(channels: u16, sample_format: SampleFormat) -> FormatRange {
        FormatRange {
            channels,
            min_rate: 44_100,
            max_rate: 48_000,
            sample_format,
        }
    }
    [
        common(2, SampleFormat::F32),
        common(2, SampleFormat::I16),
        common(1, SampleFormat::F32),
        common(1, SampleFormat::I16),
    ]
};

/// Open one microphone: its default format, then a few others. `expired` bounds the time, as a
/// device can take a second to refuse a format. The device is only asked what it supports once
/// the default has failed.
pub fn open_formats<S>(
    default: Result<Format, cpal::Error>,
    supported: impl FnOnce() -> Result<Vec<FormatRange>, cpal::Error>,
    expired: &dyn Fn() -> bool,
    mut build: impl FnMut(Format) -> Result<S, cpal::Error>,
) -> Result<(Format, S), OpenFailure> {
    let mut tried = 0;
    let mut retried = false;
    let mut attempt = |format: Format| {
        tried += 1;
        let mut result = build(format);
        if !retried && !expired() && result.as_ref().is_err_and(|error| after(error) == Next::SameFormat) {
            retried = true;
            result = build(format);
        }
        result.map_err(|error| {
            tracing::warn!("the microphone refused {format:?}: {error} ({:?})", error.kind());
            error
        })
    };

    let known = default.as_ref().ok().copied();
    let first = match default {
        Ok(format) if recordable(format.sample_format) => match attempt(format) {
            Ok(stream) => return Ok((format, stream)),
            Err(error) => error,
        },
        Ok(format) => cpal::Error::with_message(
            ErrorKind::UnsupportedConfig,
            format!("Unsupported sample format '{}'", format.sample_format),
        ),
        Err(error) => error,
    };
    let mut cause = match after(&first) {
        Next::GiveUp(cause) => Some(cause),
        _ => None,
    };
    let mut message = first.to_string();
    if cause.is_none() {
        let listed = supported();
        // An empty answer from a device without a default format is an answer: it has no input.
        let guess = match &listed {
            Ok(ranges) => ranges.is_empty() && known.is_some(),
            Err(_) => true,
        };
        let ranges = if guess { COMMON.to_vec() } else { listed.unwrap_or_default() };
        for format in alternatives(known, &ranges).into_iter().take(MAX_FORMATS - 1) {
            if expired() {
                break;
            }
            match attempt(format) {
                Ok(stream) => return Ok((format, stream)),
                Err(error) => {
                    if let Next::GiveUp(reason) = after(&error) {
                        // The refusal that explains all the others.
                        if reason != Cause::Device {
                            message = error.to_string();
                        }
                        cause = Some(reason);
                        break;
                    }
                }
            }
        }
    }
    Err(OpenFailure {
        cause: cause.unwrap_or(Cause::Device),
        message,
        formats_tried: tried,
    })
}

/// A microphone in the system's list, as far as choosing a substitute goes.
#[derive(Debug, Clone)]
pub struct Listed {
    pub id: String,
    pub is_input: bool,
    pub device_type: DeviceType,
    pub interface_type: InterfaceType,
}

/// Only what is surely a real microphone: a virtual driver (BlackHole, Teams) or "Stereo Mix" would
/// open happily and record silence.
fn is_real_microphone(listed: &Listed) -> bool {
    let Some((host, uid)) = listed.id.split_once(':') else {
        return false;
    };
    match host {
        // cpal does not tell a virtual driver from hardware here; the uids of Apple's drivers do.
        "coreaudio" => {
            listed.interface_type != InterfaceType::Aggregate
                && (uid.starts_with("BuiltInMicrophone") || uid.starts_with("AppleUSBAudioEngine"))
        }
        "wasapi" => {
            listed.interface_type != InterfaceType::Virtual
                && matches!(
                    listed.device_type,
                    DeviceType::Microphone | DeviceType::Headset | DeviceType::Handset
                )
        }
        // A Linux sound server already routes its default to what works.
        _ => false,
    }
}

/// Positions of the microphones that may stand in for the system default `failed`, built-in first.
pub fn substitutes(failed: &str, listed: &[Listed]) -> Vec<usize> {
    let mut found: Vec<usize> = (0..listed.len())
        .filter(|&index| listed[index].is_input && listed[index].id != failed && is_real_microphone(&listed[index]))
        .collect();
    found.sort_by_key(|&index| {
        let listed = &listed[index];
        !(listed.interface_type == InterfaceType::BuiltIn || listed.id.contains("BuiltIn"))
    });
    found.truncate(MAX_SUBSTITUTES);
    found
}

/// Open `chosen`; if it fails for a reason of its own, whatever `others` offers in its place. The
/// failure of `chosen` comes back either way: to warn about it, or as the error.
pub fn open_device<D, S>(
    chosen: D,
    others: impl FnOnce() -> Vec<D>,
    mut open: impl FnMut(&D) -> Result<S, OpenFailure>,
) -> Result<(D, S, Option<OpenFailure>), OpenFailure> {
    let failure = match open(&chosen) {
        Ok(opened) => return Ok((chosen, opened, None)),
        Err(failure) => failure,
    };
    if failure.cause == Cause::Device {
        for other in others() {
            if let Ok(opened) = open(&other) {
                return Ok((other, opened, Some(failure)));
            }
        }
    }
    Err(failure)
}
