use super::{
    abort_is_for, check_model_files_in, cleanup_partial_downloads_in, download_client, failure_code, leftover_may_be_complete,
    partial_path, publish_download, remove_if_exists, validate_model_file, verify_finished_download, ActivePart, DownloadError,
    DownloadFailure, DownloadIntegrity, MIN_MODEL_SIZE, PARTIAL_MAX_AGE,
};
use std::{
    fs,
    path::Path,
    path::PathBuf,
    time::{Duration, SystemTime},
};

fn test_dir(name: &str) -> PathBuf {
    let unique = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
    std::env::temp_dir().join(format!("vibe-download-{name}-{}-{unique}", std::process::id()))
}

fn write_model(path: &Path, magic: &[u8; 4]) {
    let mut bytes = magic.to_vec();
    bytes.resize(MIN_MODEL_SIZE as usize + 16, 0);
    fs::write(path, bytes).unwrap();
}

#[test]
fn partial_path_keeps_the_model_extension_out_of_the_final_suffix() {
    assert_eq!(
        partial_path(PathBuf::from("model.bin").as_path()),
        PathBuf::from("model.bin.part")
    );
}

#[test]
fn publish_download_moves_a_complete_partial_file() {
    let dir = test_dir("publish");
    fs::create_dir_all(&dir).unwrap();
    let destination = dir.join("model.bin");
    let partial = partial_path(&destination);
    fs::write(&partial, b"complete model").unwrap();

    publish_download(&partial, &destination).unwrap();

    assert_eq!(fs::read(&destination).unwrap(), b"complete model");
    assert!(!partial.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn publish_download_replaces_an_existing_file_without_leaving_a_backup() {
    let dir = test_dir("replace");
    fs::create_dir_all(&dir).unwrap();
    let destination = dir.join("yt-dlp");
    let partial = partial_path(&destination);
    let backup = dir.join("yt-dlp.backup");
    fs::write(&destination, b"old binary").unwrap();
    fs::write(&partial, b"new binary").unwrap();

    publish_download(&partial, &destination).unwrap();

    assert_eq!(fs::read(&destination).unwrap(), b"new binary");
    assert!(!partial.exists());
    assert!(!backup.exists());
    remove_if_exists(&destination).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn validate_model_file_accepts_ggml_and_gguf_and_rejects_truncated_files() {
    let dir = test_dir("validate");
    fs::create_dir_all(&dir).unwrap();

    let ggml = dir.join("ggml-model.bin");
    write_model(&ggml, b"lmgg");
    validate_model_file(&ggml).unwrap();

    let gguf = dir.join("model.gguf");
    write_model(&gguf, b"GGUF");
    validate_model_file(&gguf).unwrap();

    let tinyasr = dir.join("model.tzf.gz");
    write_model(&tinyasr, &[0x1f, 0x8b, 0x08, 0x08]);
    validate_model_file(&tinyasr).unwrap();

    let html = dir.join("error.bin");
    write_model(&html, b"<htm");
    assert!(validate_model_file(&html).is_err());

    let truncated = dir.join("truncated.bin");
    fs::write(&truncated, b"lmgg").unwrap();
    assert!(validate_model_file(&truncated).is_err());

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn verify_finished_download_checks_size_and_hash_when_the_catalog_provides_them() {
    let dir = test_dir("verify");
    fs::create_dir_all(&dir).unwrap();
    let destination = dir.join("ggml-model.bin");
    let partial = partial_path(&destination);
    write_model(&partial, b"lmgg");
    let size = fs::metadata(&partial).unwrap().len();

    verify_finished_download(&partial, &destination, &DownloadIntegrity::default()).unwrap();
    verify_finished_download(
        &partial,
        &destination,
        &DownloadIntegrity {
            size: Some(size),
            sha256: None,
        },
    )
    .unwrap();
    assert!(verify_finished_download(
        &partial,
        &destination,
        &DownloadIntegrity {
            size: Some(size + 1),
            sha256: None,
        },
    )
    .is_err());
    assert!(verify_finished_download(
        &partial,
        &destination,
        &DownloadIntegrity {
            size: None,
            sha256: Some("00".repeat(32)),
        },
    )
    .is_err());

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn check_model_files_reports_a_reason_for_corrupt_files() {
    let dir = test_dir("check");
    fs::create_dir_all(&dir).unwrap();
    let good = dir.join("ggml-good.bin");
    let bad = dir.join("ggml-bad.bin");
    write_model(&good, b"lmgg");
    fs::write(&bad, b"").unwrap();

    let outside = std::env::temp_dir().join("ggml-elsewhere.bin");
    let checks = check_model_files_in(vec![
        good.to_string_lossy().to_string(),
        bad.to_string_lossy().to_string(),
        outside.to_string_lossy().to_string(),
    ]);

    assert!(checks[0].valid);
    assert!(!checks[1].valid);
    assert!(checks[1].reason.is_some());
    // A model selected from outside the folder is judged on its own bytes, not its location.
    assert!(!checks[2].valid);
    fs::remove_dir_all(dir).unwrap();
}

fn age(path: &Path, now: SystemTime, age: Duration) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(now - age)
        .unwrap();
}

#[test]
fn cleanup_partial_downloads_removes_only_old_leftover_parts() {
    let dir = test_dir("sweep");
    fs::create_dir_all(&dir).unwrap();
    let day = Duration::from_secs(24 * 60 * 60);
    let now = SystemTime::now();
    let model = dir.join("ggml-model.bin");
    let old = dir.join("ggml-old.bin.part");
    let old_meta = dir.join("ggml-old.bin.part.meta");
    let fresh = dir.join("ggml-fresh.bin.part");
    let fresh_meta = dir.join("ggml-fresh.bin.part.meta");
    let orphan_meta = dir.join("ggml-gone.bin.part.meta");
    let downloading = dir.join("ggml-active.bin.part");
    write_model(&model, b"lmgg");
    for path in [&old, &old_meta, &fresh, &fresh_meta, &orphan_meta, &downloading] {
        fs::write(path, b"half").unwrap();
    }
    age(&model, now, 30 * day);
    age(&old, now, 8 * day);
    age(&fresh, now, 6 * day);
    // An old part that a download is writing to right now (its mtime can be old on a resume
    // that has not received its first byte yet).
    age(&downloading, now, 20 * day);
    let _active = ActivePart::claim(&downloading).unwrap();

    let other = test_dir("sweep-other");
    fs::create_dir_all(&other).unwrap();
    assert!(cleanup_partial_downloads_in(&other, dir.to_string_lossy().to_string(), PARTIAL_MAX_AGE, now).is_err());
    assert!(old.exists());
    fs::remove_dir_all(other).unwrap();

    let removed = cleanup_partial_downloads_in(&dir, dir.to_string_lossy().to_string(), PARTIAL_MAX_AGE, now).unwrap();

    assert_eq!(removed.len(), 1, "{removed:?}");
    assert!(removed[0].ends_with("ggml-old.bin.part"));
    assert!(model.exists(), "an installed model is never swept, however old");
    assert!(!old.exists());
    assert!(!old_meta.exists(), "what was remembered about a removed part goes with it");
    assert!(fresh.exists(), "a part younger than a week can still be resumed");
    assert!(fresh_meta.exists());
    assert!(!orphan_meta.exists());
    assert!(downloading.exists(), "never the part of a running download");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_part_is_claimed_by_one_download_at_a_time() {
    let part = test_dir("claim").join("model.bin.part");
    let first = ActivePart::claim(&part).unwrap();
    assert!(ActivePart::is_active(&part));
    assert!(ActivePart::claim(&part).is_err());
    drop(first);
    assert!(!ActivePart::is_active(&part));
    assert!(ActivePart::claim(&part).is_ok());
}

#[test]
fn only_a_part_that_could_be_whole_is_verified_before_downloading() {
    let both = DownloadIntegrity {
        size: Some(1000),
        sha256: Some("00".repeat(32)),
    };
    assert!(leftover_may_be_complete(1000, &both));
    assert!(!leftover_may_be_complete(400, &both), "a half is resumed, not hashed");
    let hash_only = DownloadIntegrity {
        size: None,
        sha256: Some("00".repeat(32)),
    };
    assert!(leftover_may_be_complete(400, &hash_only), "only the hash can tell");
    // Nothing to check against: a truncated model passes the magic check, so it must go through
    // the transfer, where the server says whether anything is missing.
    assert!(!leftover_may_be_complete(400, &DownloadIntegrity::default()));
    assert!(!leftover_may_be_complete(0, &hash_only));
}

#[test]
fn interrupted_and_disk_full_downloads_carry_a_code() {
    let interrupted = DownloadError::from_failure(DownloadFailure::Interrupted("connection reset".into()));
    let json = serde_json::to_value(&interrupted).unwrap();
    assert_eq!(json["code"], "download_interrupted");
    assert!(json["message"].as_str().unwrap().contains("connection reset"));

    let full = crate::cmd::download_transfer::DiskFull {
        needed: Some(6_000),
        available: 5_999,
    };
    let full = DownloadError::from_failure(DownloadFailure::DiskFull(full, PathBuf::from("/models")));
    let json = serde_json::to_value(&full).unwrap();
    assert_eq!(json["code"], "disk_full");
    assert_eq!(
        (json["needed"].as_u64(), json["available"].as_u64(), json["folder"].as_str()),
        (Some(6_000), Some(5_999), Some("/models"))
    );

    // Every other failure stays the plain text it always was.
    let other = DownloadError::from_failure(DownloadFailure::Other(eyre::eyre!(
        "Corrupt download: expected sha256 aa, got bb"
    )));
    let json = serde_json::to_value(&other).unwrap();
    assert!(json.as_str().unwrap().contains("Corrupt download"));
}

#[test]
fn analytics_tells_a_full_disk_from_other_failures() {
    let full = eyre::Report::new(std::io::Error::from(std::io::ErrorKind::StorageFull)).wrap_err("Error while writing to file");
    assert_eq!(failure_code(&DownloadFailure::Other(full)), "disk_full");
    assert_eq!(failure_code(&DownloadFailure::Other(eyre::eyre!("no"))), "internal_error");
    assert_eq!(
        failure_code(&DownloadFailure::Interrupted("reset".into())),
        "download_interrupted"
    );
}

/// Network: `cargo test redirects_stay_on_https -- --ignored`. Hugging Face and GitHub both
/// redirect to a CDN over https, which the redirect policy must keep following.
#[tokio::test]
#[ignore]
async fn redirects_stay_on_https() {
    for url in [
        "https://huggingface.co/ggml-org/whisper-vad/resolve/main/ggml-silero-v6.2.0.bin",
        "https://github.com/yt-dlp/yt-dlp/releases/download/2026.08.19/SHA2-256SUMS",
    ] {
        let response = download_client().unwrap().head(url).send().await.unwrap();
        assert!(response.status().is_success(), "{url}: {}", response.status());
        assert_ne!(response.url().as_str(), url, "{url} was expected to redirect");
    }
}

#[test]
fn an_abort_that_names_a_file_leaves_other_downloads_alone() {
    let vad = Path::new("/models/ggml-silero-v6.2.0.bin");
    let model = Path::new("/models/ggml-large-v3-turbo.bin");
    let named = "\"ggml-silero-v6.2.0.bin\"";
    assert!(abort_is_for(named, vad));
    assert!(!abort_is_for(named, model));
    // `emit('abort_download')` without a payload still stops everything.
    assert!(abort_is_for("null", model));
    assert!(abort_is_for("", model));
}
