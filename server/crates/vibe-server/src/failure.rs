//! What a failure is called on the wire. A client acts on the code, not the
//! message: it retries on the CPU for `gpu_error`, stops its queue for
//! `disk_full`, and shows everything else to a person.

use std::io;

/// The code a failed engine call reports. `on_gpu` is whether the model was on
/// (or was being loaded onto) a GPU: a backend that fails there is the device's
/// or its driver's doing and the same work may succeed on the CPU, so it gets a
/// code of its own. The same failure on the CPU has nowhere else to go.
pub fn failure_code(err: &anyhow::Error, on_gpu: bool) -> &'static str {
    for cause in err.chain() {
        if let Some(code) = cause_code(cause, on_gpu) {
            return code;
        }
    }
    "internal_error"
}

fn cause_code(cause: &(dyn std::error::Error + 'static), on_gpu: bool) -> Option<&'static str> {
    let backend: Option<&str> = if let Some(error) = cause.downcast_ref::<whisper_rs::Error>() {
        match error {
            whisper_rs::Error::OutOfMemory { gpu: true, .. } => return Some("gpu_out_of_memory"),
            whisper_rs::Error::OutOfMemory { gpu: false, .. } | whisper_rs::Error::InsufficientMemory { .. } => {
                return Some("out_of_memory")
            }
            whisper_rs::Error::Checkpoint => return Some("cannot_resume"),
            whisper_rs::Error::Backend(what) => Some(what),
            _ => None,
        }
    } else if let Some(error) = cause.downcast_ref::<parakeet_rs::Error>() {
        match error {
            parakeet_rs::Error::Backend(what) => Some(what),
            _ => None,
        }
    } else if let Some(error) = cause.downcast_ref::<nemotron_rs::Error>() {
        match error {
            nemotron_rs::Error::Backend(what) => Some(what),
            _ => None,
        }
    } else if let Some(error) = cause.downcast_ref::<zipformer_rs::Error>() {
        match error {
            zipformer_rs::Error::Backend(what) => Some(what),
            _ => None,
        }
    } else if let Some(vad_rs::Error::Checkpoint(_)) = cause.downcast_ref::<vad_rs::Error>() {
        return Some("cannot_resume");
    } else {
        None
    };
    match backend? {
        _ if on_gpu => Some("gpu_error"),
        // On the CPU, placing a graph only fails when its buffer cannot be allocated.
        "ggml_gallocr_alloc_graph" | "ggml_backend_sched_alloc_graph" => Some("out_of_memory"),
        _ => None,
    }
}

/// Whether an io error means the volume is full. The kind covers what std maps;
/// the raw codes are there for errors that arrive unmapped.
pub fn is_disk_full(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::StorageFull || err.raw_os_error().is_some_and(|code| is_disk_full_code(code, cfg!(windows)))
}

/// ENOSPC on Unix; ERROR_DISK_FULL and ERROR_HANDLE_DISK_FULL on Windows.
fn is_disk_full_code(code: i32, windows: bool) -> bool {
    if windows {
        matches!(code, 112 | 39)
    } else {
        code == 28
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;

    #[test]
    fn a_checkpoint_that_does_not_fit_is_named_for_every_engine() {
        let errors: [anyhow::Error; 4] = [
            whisper_rs::Error::Checkpoint.into(),
            parakeet_rs::Error::from(vad_rs::Error::Checkpoint(7)).into(),
            nemotron_rs::Error::from(vad_rs::Error::Checkpoint(7)).into(),
            zipformer_rs::Error::from(vad_rs::Error::Checkpoint(7)).into(),
        ];
        for error in errors {
            assert_eq!(failure_code(&error.context("inference failed"), true), "cannot_resume");
        }
    }

    #[test]
    fn a_backend_failure_on_the_gpu_is_a_gpu_error_for_every_engine() {
        let errors: [anyhow::Error; 4] = [
            whisper_rs::Error::Backend("encoder graph compute").into(),
            parakeet_rs::Error::Backend("ggml graph compute").into(),
            nemotron_rs::Error::Backend("ggml graph compute").into(),
            zipformer_rs::Error::Backend("ggml graph compute").into(),
        ];
        for error in &errors {
            assert_eq!(failure_code(error, true), "gpu_error", "{error}");
            // Nothing to fall back to from the CPU.
            assert_eq!(failure_code(error, false), "internal_error", "{error}");
        }
    }

    #[test]
    fn a_graph_that_found_no_memory_says_so_on_the_cpu() {
        let errors: [anyhow::Error; 3] = [
            parakeet_rs::Error::Backend("ggml_gallocr_alloc_graph").into(),
            nemotron_rs::Error::Backend("ggml_backend_sched_alloc_graph").into(),
            zipformer_rs::Error::Backend("ggml_gallocr_alloc_graph").into(),
        ];
        for error in &errors {
            assert_eq!(failure_code(error, false), "out_of_memory", "{error}");
            assert_eq!(failure_code(error, true), "gpu_error", "{error}");
        }
    }

    #[test]
    fn the_backend_error_is_found_under_added_context() {
        let error = Err::<(), _>(parakeet_rs::Error::Backend("ggml graph compute"))
            .context("Parakeet inference failed")
            .unwrap_err();
        assert_eq!(failure_code(&error, true), "gpu_error");
        assert_eq!(
            format!("{error:#}"),
            "Parakeet inference failed: GGML operation failed: ggml graph compute"
        );
        let error = Err::<(), _>(zipformer_rs::Error::Backend("ggml graph compute"))
            .context("Zipformer inference failed")
            .unwrap_err();
        assert_eq!(failure_code(&error, true), "gpu_error");
    }

    #[test]
    fn load_and_logic_errors_are_not_gpu_errors() {
        let errors: [anyhow::Error; 6] = [
            whisper_rs::Error::Ggml("graph context").into(),
            whisper_rs::Error::LoadModel("model.bin".into()).into(),
            parakeet_rs::Error::Ggml("ggml_init").into(),
            nemotron_rs::Error::UnsupportedLanguage("xx".into()).into(),
            zipformer_rs::Error::Load("bad file".into()).into(),
            anyhow::anyhow!("Parakeet does not support translation"),
        ];
        for error in &errors {
            assert_eq!(failure_code(error, true), "internal_error", "{error}");
        }
    }

    #[test]
    fn running_out_of_memory_names_whose_memory_it_was() {
        let gpu: anyhow::Error = whisper_rs::Error::OutOfMemory {
            what: "encoder graph",
            gpu: true,
        }
        .into();
        let cpu: anyhow::Error = whisper_rs::Error::OutOfMemory {
            what: "model buffer",
            gpu: false,
        }
        .into();
        let refused: anyhow::Error = whisper_rs::Error::InsufficientMemory {
            path: "model.bin".into(),
            required: 3 << 30,
            available: 1 << 30,
        }
        .into();
        for on_gpu in [true, false] {
            assert_eq!(failure_code(&gpu, on_gpu), "gpu_out_of_memory");
            assert_eq!(failure_code(&cpu, on_gpu), "out_of_memory");
            assert_eq!(failure_code(&refused, on_gpu), "out_of_memory");
        }
    }

    #[test]
    fn a_vad_failure_keeps_its_cause_in_the_message() {
        let error: anyhow::Error = parakeet_rs::Error::from(vad_rs::Error::Segmentation).into();
        assert_eq!(format!("{error:#}"), "VAD failed: failed to run VAD segmentation");
        assert_eq!(failure_code(&error, true), "internal_error");
    }

    #[test]
    fn a_full_disk_is_recognised_by_kind_and_by_raw_code() {
        assert!(is_disk_full(&io::Error::from(io::ErrorKind::StorageFull)));
        assert!(!is_disk_full(&io::Error::from(io::ErrorKind::PermissionDenied)));
        assert!(!is_disk_full(&io::Error::other("No space left on device")));

        assert!(is_disk_full_code(28, false));
        assert!(!is_disk_full_code(112, false));
        assert!(is_disk_full_code(112, true));
        assert!(is_disk_full_code(39, true));
        assert!(!is_disk_full_code(28, true));
        assert!(!is_disk_full_code(13, false) && !is_disk_full_code(5, true));

        let native = if cfg!(windows) { 112 } else { 28 };
        assert!(is_disk_full(&io::Error::from_raw_os_error(native)));
        assert!(!is_disk_full(&io::Error::from_raw_os_error(2)));
    }
}
