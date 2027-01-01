//! Microphones that refuse to open, each modelled on a report: what is tried next, and when it stops.

use crate::recorder::mic_fallback::*;
use cpal::{DeviceType, Error, ErrorKind, InterfaceType, SampleFormat};
use std::cell::RefCell;

const DEFAULT: Format = format(2, 48_000, SampleFormat::F32);

const fn format(channels: u16, sample_rate: u32, sample_format: SampleFormat) -> Format {
    Format {
        channels,
        sample_rate,
        sample_format,
    }
}

fn range(channels: u16, min_rate: u32, max_rate: u32, sample_format: SampleFormat) -> FormatRange {
    FormatRange {
        channels,
        min_rate,
        max_rate,
        sample_format,
    }
}

fn unsupported() -> Error {
    Error::with_message(
        ErrorKind::UnsupportedConfig,
        "Stream configuration is not supported in shared mode",
    )
}

/// A microphone that answers every attempt with `answer` and remembers what it was asked.
struct FakeMic<F> {
    default: Result<Format, Error>,
    supported: Result<Vec<FormatRange>, Error>,
    answer: F,
    asked: RefCell<Vec<Format>>,
}

impl<F: Fn(usize, Format) -> Result<(), Error>> FakeMic<F> {
    fn new(default: Result<Format, Error>, supported: Result<Vec<FormatRange>, Error>, answer: F) -> Self {
        Self {
            default,
            supported,
            answer,
            asked: RefCell::default(),
        }
    }

    fn open(&self) -> Result<Format, OpenFailure> {
        self.open_until(&|| false)
    }

    fn open_until(&self, expired: &dyn Fn() -> bool) -> Result<Format, OpenFailure> {
        open_formats(
            self.default.clone(),
            || self.supported.clone(),
            expired,
            |format| {
                self.asked.borrow_mut().push(format);
                (self.answer)(self.asked.borrow().len(), format)
            },
        )
        .map(|(format, ())| format)
    }

    fn asked(&self) -> Vec<Format> {
        self.asked.borrow().clone()
    }
}

#[test]
fn a_working_default_is_used_as_is() {
    let mic = FakeMic::new(Ok(DEFAULT), Ok(vec![range(1, 16_000, 16_000, SampleFormat::I16)]), |_, _| {
        Ok(())
    });
    assert_eq!(mic.open(), Ok(DEFAULT));
    assert_eq!(mic.asked(), [DEFAULT]);
}

/// #1199: the default format is listed, and refused.
#[test]
fn a_refused_default_gives_way_to_the_closest_supported_format() {
    let supported = vec![
        range(1, 16_000, 16_000, SampleFormat::I16),
        range(2, 44_100, 44_100, SampleFormat::F32),
        range(2, 48_000, 48_000, SampleFormat::F32),
        range(2, 48_000, 48_000, SampleFormat::I16),
        range(2, 48_000, 48_000, SampleFormat::F64),
    ];
    let mic = FakeMic::new(Ok(DEFAULT), Ok(supported), |_, format| {
        if format.sample_rate == 16_000 {
            Ok(())
        } else {
            Err(unsupported())
        }
    });
    assert_eq!(mic.open(), Ok(format(1, 16_000, SampleFormat::I16)));
    assert_eq!(
        mic.asked(),
        [
            DEFAULT,
            format(2, 48_000, SampleFormat::I16),
            format(2, 44_100, SampleFormat::F32),
            format(1, 16_000, SampleFormat::I16),
        ],
        "never the default twice, never a format that cannot be written"
    );
}

/// #1141: WASAPI gives neither a default format nor a list, so the usual formats are tried.
#[test]
fn a_device_that_describes_nothing_is_tried_with_usual_formats() {
    let mic = FakeMic::new(Err(unsupported()), Err(unsupported()), |_, format| {
        if format == self::format(1, 48_000, SampleFormat::I16) {
            Ok(())
        } else {
            Err(unsupported())
        }
    });
    assert_eq!(mic.open(), Ok(format(1, 48_000, SampleFormat::I16)));
}

/// #1563: a CoreAudio default input without an input stream. Guessing would record nothing.
#[test]
fn a_device_without_any_input_is_not_guessed_at() {
    let unknown = Error::with_message(ErrorKind::BackendError, "Unknown property");
    let mic = FakeMic::new(Err(unknown), Ok(vec![]), |_, _| Ok(()));
    let failure = mic.open().unwrap_err();
    assert_eq!((failure.cause, failure.formats_tried), (Cause::Device, 0));
    assert_eq!(failure.to_string(), "Unknown property");
    assert!(mic.asked().is_empty());
}

#[test]
fn a_default_that_cannot_be_written_to_disk_is_replaced() {
    let mic = FakeMic::new(
        Ok(format(2, 48_000, SampleFormat::F64)),
        Ok(vec![range(2, 8_000, 192_000, SampleFormat::I32)]),
        |_, _| Ok(()),
    );
    assert_eq!(mic.open(), Ok(format(2, 48_000, SampleFormat::I32)));
}

/// #1692: the rate change lands after cpal stopped waiting for it.
#[test]
fn a_late_sample_rate_change_gets_one_more_try() {
    let timed_out = || Error::with_message(ErrorKind::DeviceNotAvailable, "Sample rate update timed out");
    let late = FakeMic::new(
        Ok(DEFAULT),
        Ok(vec![]),
        |attempt, _| {
            if attempt == 1 {
                Err(timed_out())
            } else {
                Ok(())
            }
        },
    );
    assert_eq!(late.open(), Ok(DEFAULT));
    assert_eq!(late.asked(), [DEFAULT, DEFAULT]);

    // A device stuck at another rate opens at that one.
    let stuck = FakeMic::new(
        Ok(DEFAULT),
        Ok(vec![
            range(2, 48_000, 48_000, SampleFormat::F32),
            range(2, 44_100, 44_100, SampleFormat::F32),
        ]),
        |_, format| {
            if format.sample_rate == 44_100 {
                Ok(())
            } else {
                Err(timed_out())
            }
        },
    );
    assert_eq!(stuck.open(), Ok(format(2, 44_100, SampleFormat::F32)));
    assert_eq!(stuck.asked().len(), 3);
}

/// #1083: as WASAPI reports it, in a translated Windows too.
#[test]
fn access_denied_stops_at_once_and_says_what_to_do() {
    for error in [
        Error::new(ErrorKind::PermissionDenied),
        Error::with_message(
            ErrorKind::BackendError,
            "Failed to build audio client: Zugriff verweigert (os error -2147024891)",
        ),
        Error::with_message(
            ErrorKind::BackendError,
            "Failed to get audio client: Access is denied. (os error 5)",
        ),
        Error::with_message(ErrorKind::BackendError, "Access is denied. (0x80070005)"),
    ] {
        let built = FakeMic::new(Ok(DEFAULT), Ok(vec![range(1, 16_000, 16_000, SampleFormat::I16)]), |_, _| {
            Err(error.clone())
        });
        let failure = built.open().unwrap_err();
        assert_eq!(failure.cause, Cause::AccessDenied);
        assert!(failure.to_string().contains("microphone access is denied"), "{failure}");
        assert_eq!(built.asked(), [DEFAULT]);

        let described = FakeMic::new(Err(error.clone()), Err(error.clone()), |_, _| Ok(()));
        assert_eq!(described.open().unwrap_err().cause, Cause::AccessDenied);
        assert!(described.asked().is_empty());
    }
}

#[test]
fn a_busy_or_unplugged_device_is_not_tried_in_other_formats() {
    for kind in [ErrorKind::DeviceBusy, ErrorKind::DeviceNotAvailable] {
        let mic = FakeMic::new(Ok(DEFAULT), Ok(vec![range(1, 16_000, 16_000, SampleFormat::I16)]), |_, _| {
            Err(Error::new(kind))
        });
        assert_eq!(mic.open().unwrap_err().cause, Cause::Device);
        assert_eq!(mic.asked(), [DEFAULT]);
    }
}

#[test]
fn attempts_are_bounded_by_number_and_time() {
    let everything: Vec<FormatRange> = (1..=8)
        .map(|channels| range(channels, 8_000, 192_000, SampleFormat::F32))
        .collect();
    let mic = FakeMic::new(Ok(DEFAULT), Ok(everything.clone()), |_, _| Err(unsupported()));
    let failure = mic.open().unwrap_err();
    assert_eq!((mic.asked().len(), failure.formats_tried), (8, 8));
    assert_eq!(
        failure.to_string(),
        "Stream configuration is not supported in shared mode (8 recording formats tried)"
    );

    let slow = FakeMic::new(Ok(DEFAULT), Ok(everything), |_, _| Err(unsupported()));
    slow.open_until(&|| slow.asked.borrow().len() >= 3).unwrap_err();
    assert_eq!(slow.asked().len(), 3);
}

fn failure(cause: Cause) -> OpenFailure {
    OpenFailure {
        cause,
        message: "refused".into(),
        formats_tried: 1,
    }
}

#[test]
fn another_microphone_stands_in_and_the_failure_is_reported() {
    let open = |device: &&str| {
        if *device == "usb" {
            Ok(())
        } else {
            Err(failure(Cause::Device))
        }
    };
    let (used, (), why) = open_device("default", || vec!["broken", "usb"], open).unwrap();
    assert_eq!((used, why), ("usb", Some(failure(Cause::Device))));
    // A microphone the user picked: nothing is offered in its place.
    assert_eq!(open_device("default", Vec::new, open), Err(failure(Cause::Device)));
    assert_eq!(open_device("usb", || unreachable!(), open), Ok(("usb", (), None)));
}

#[test]
fn a_refusal_that_concerns_every_microphone_tries_no_other() {
    for cause in [Cause::AccessDenied, Cause::NoHost] {
        let result = open_device("default", || unreachable!(), |_| Err::<(), _>(failure(cause)));
        assert_eq!(result, Err(failure(cause)));
    }
}

#[test]
fn only_real_microphones_stand_in() {
    let listed = |id: &str, device_type, interface_type| Listed {
        id: id.into(),
        is_input: true,
        device_type,
        interface_type,
    };
    let (unknown, anywhere) = (DeviceType::Unknown, InterfaceType::Unknown);
    let mac = [
        listed("coreaudio:BlackHole2ch_UID", unknown, anywhere),
        listed("coreaudio:MSLoopbackDriverDevice_UID", unknown, anywhere),
        listed("coreaudio:AppleUSBAudioEngine:Blue:Yeti:1", unknown, anywhere),
        listed("coreaudio:BuiltInMicrophoneDevice", unknown, anywhere),
    ];
    assert_eq!(substitutes("coreaudio:BlackHole2ch_UID", &mac), [3, 2]);
    assert_eq!(substitutes("coreaudio:BuiltInMicrophoneDevice", &mac), [2]);

    let mut windows = vec![
        listed("wasapi:{stereo-mix}", unknown, InterfaceType::Line),
        listed("wasapi:{virtual}", DeviceType::Microphone, InterfaceType::Virtual),
        listed("wasapi:{headset}", DeviceType::Headset, InterfaceType::Bluetooth),
        listed("wasapi:{array}", DeviceType::Microphone, InterfaceType::BuiltIn),
        listed("wasapi:{usb}", DeviceType::Microphone, InterfaceType::Usb),
        listed("wasapi:{out}", DeviceType::Headset, InterfaceType::Usb),
    ];
    windows[5].is_input = false;
    assert_eq!(
        substitutes("wasapi:{virtual}", &windows),
        [3, 2],
        "built-in first, at most two"
    );
}
