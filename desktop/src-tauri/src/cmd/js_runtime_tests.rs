use super::*;
use std::io::{BufRead, BufReader, Cursor};
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;
use zip::write::SimpleFileOptions;

const BINARY: &[u8] = b"#!/bin/sh\necho deno 9.9.9\n";

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn build_of(zip: &[u8], binary: &[u8]) -> Build {
    Build {
        os: "linux",
        arch: "test",
        target: "test",
        zip_size: zip.len() as u64,
        zip_sha256: Box::leak(sha256(zip).into_boxed_str()),
        binary_sha256: Box::leak(sha256(binary).into_boxed_str()),
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("vibe-deno-test-{}", crate::ffmpeg::random_string(12)));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Serves `body`, from the offset a `Range` header asks for. The first answer stops after
/// `first_cut` bytes. Returns the URL and the number of requests so far.
fn serve(body: Vec<u8>, first_cut: usize) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/deno.zip", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let requests = count.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut offset = None;
            for line in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok) {
                if line.is_empty() {
                    break;
                }
                if let Some(range) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                    offset = range.trim_end_matches('-').parse::<usize>().ok();
                }
            }
            let rest = &body[offset.unwrap_or(0)..];
            let status = match offset {
                Some(start) => format!(
                    "206 Partial Content\r\nContent-Range: bytes {start}-{}/{}",
                    body.len() - 1,
                    body.len()
                ),
                None => "200 OK".to_string(),
            };
            let sent = if requests.fetch_add(1, Ordering::SeqCst) == 0 {
                first_cut.min(rest.len())
            } else {
                rest.len()
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                rest.len()
            );
            let _ = stream.write_all(&rest[..sent]);
        }
    });
    (url, count)
}

async fn run(folder: &Folder, build: &Build, url: &str) -> Result<Option<PathBuf>> {
    ensure(&folder.0, build, &[url.to_string()], &AtomicBool::new(false), &mut |_, _| {}).await
}

fn installed_name() -> String {
    format!("deno-{VERSION}")
}

fn with_record(name: String) -> [String; 2] {
    [name.clone(), format!("{name}.verified")]
}

#[test]
fn only_a_ytdlp_that_knows_the_option_gets_it() {
    for version in ["2025.11.12", "2025.11.12.123456", "2026.07.04", "2026.12.12"] {
        assert!(is_supported_by(Some(version)), "{version}");
    }
    for version in [None, Some("2025.10.22"), Some("2025.11.11"), Some("nightly"), Some("")] {
        assert!(!is_supported_by(version), "{version:?}");
    }
}

#[test]
fn it_is_hashed_again_only_when_the_file_changed() {
    let build = build_of(b"", BINARY);
    let folder = Folder::new();
    let path = build.installed_path(&folder.0);
    std::fs::write(&path, BINARY).unwrap();
    assert_eq!(installed_build(&folder.0, &build), Some(path.clone()));

    // Another expected hash goes unnoticed while the record fits the file, so it was not read.
    let other = build_of(b"", b"another");
    assert_eq!(installed_build(&folder.0, &other), Some(path.clone()));

    // The same size, written later.
    std::fs::write(&path, vec![b'x'; BINARY.len()]).unwrap();
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
    assert_eq!(installed_build(&folder.0, &build), None);
}

#[test]
fn every_platform_vibe_ships_for_has_a_build() {
    let hashes: std::collections::HashSet<_> = BUILDS
        .iter()
        .flat_map(|build| [build.zip_sha256, build.binary_sha256])
        .collect();
    assert_eq!(hashes.len(), BUILDS.len() * 2, "a hash was pasted twice");
    for hash in hashes {
        assert!(hash.len() == 64 && hash.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
    }
    for (os, arch) in [
        ("macos", "aarch64"),
        ("macos", "x86_64"),
        ("linux", "aarch64"),
        ("linux", "x86_64"),
        ("windows", "x86_64"),
    ] {
        assert!(BUILDS.iter().any(|build| build.os == os && build.arch == arch), "{os} {arch}");
    }
    assert!(
        is_runtime_file(&format!("deno-{VERSION}")),
        "an update must be able to remove it"
    );
}

#[tokio::test]
async fn it_is_installed_once_and_replaces_other_versions() {
    let zip = zip_of(&[("deno", BINARY)]);
    let build = build_of(&zip, BINARY);
    let folder = Folder::new();
    for name in [
        "deno-1.2.3",
        "deno-1.2.3.exe",
        "deno-1.2.3.zip.part",
        "deno-notes.bin",
        "yt-dlp_macos",
        "deno",
    ] {
        std::fs::write(folder.0.join(name), "x").unwrap();
    }
    let (url, requests) = serve(zip, usize::MAX);

    let path = run(&folder, &build, &url).await.unwrap().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), BINARY);
    let [name, record] = with_record(installed_name());
    assert_eq!(folder.names(), ["deno", &name, &record, "deno-notes.bin", "yt-dlp_macos"]);
    #[cfg(unix)]
    assert!(std::process::Command::new(&path).status().unwrap().success());

    assert_eq!(run(&folder, &build, &url).await.unwrap(), Some(path));
    assert_eq!(requests.load(Ordering::SeqCst), 1, "the second call downloads nothing");
}

#[tokio::test]
async fn a_dropped_connection_and_a_damaged_leftover_recover() {
    let zip = zip_of(&[("deno", BINARY)]);
    let build = build_of(&zip, BINARY);

    let folder = Folder::new();
    let (url, _) = serve(zip.clone(), 40);
    assert!(run(&folder, &build, &url).await.unwrap().is_some());
    assert_eq!(folder.names(), with_record(installed_name()));

    // As long as the real one, or shorter, and wrong either way.
    for len in [zip.len(), 20] {
        let folder = Folder::new();
        std::fs::write(folder.0.join(format!("deno-{VERSION}.zip.part")), vec![7; len]).unwrap();
        // A run killed while unpacking.
        std::fs::write(folder.0.join(format!("deno-{VERSION}.new")), "half").unwrap();
        let (url, _) = serve(zip.clone(), usize::MAX);
        assert!(run(&folder, &build, &url).await.unwrap().is_some());
        assert_eq!(folder.names(), with_record(installed_name()));
    }
}

#[tokio::test]
async fn a_damaged_runtime_is_not_used_and_is_replaced() {
    let zip = zip_of(&[("deno", BINARY)]);
    let build = build_of(&zip, BINARY);
    let folder = Folder::new();
    let path = build.installed_path(&folder.0);
    std::fs::write(&path, &BINARY[..10]).unwrap();
    assert_eq!(installed_build(&folder.0, &build), None);

    let (url, _) = serve(zip, usize::MAX);
    assert_eq!(run(&folder, &build, &url).await.unwrap(), Some(path.clone()));
    assert_eq!(installed_build(&folder.0, &build), Some(path));
}

#[tokio::test]
async fn a_download_with_the_wrong_hash_leaves_nothing() {
    let zip = zip_of(&[("deno", BINARY)]);
    let mut build = build_of(&zip, BINARY);
    build.zip_sha256 = build.binary_sha256;
    let folder = Folder::new();
    let (url, _) = serve(zip, usize::MAX);
    let error = run(&folder, &build, &url).await.unwrap_err().to_string();
    assert!(error.contains("Corrupt download"), "{error}");
    assert!(folder.names().is_empty());
}

#[test]
fn only_the_expected_file_comes_out_of_the_archive() {
    let outer = Folder::new();
    let inner = outer.0.join("inner");
    std::fs::create_dir(&inner).unwrap();
    let archive = outer.0.join("a.zip");
    let out = inner.join("deno-new");

    let zip = zip_of(&[("../evil", b"evil"), ("/evil", b"evil"), ("deno", BINARY), ("other", b"x")]);
    std::fs::write(&archive, &zip).unwrap();
    extract_binary(&archive, &build_of(&zip, BINARY), &out).unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), BINARY);
    assert_eq!(std::fs::read_dir(&inner).unwrap().count(), 1);
    assert_eq!(outer.names(), ["a.zip", "inner"]);

    for (entries, expected) in [
        (vec![("../deno", BINARY)], "There is no deno"),
        (vec![("deno/", b"".as_slice())], "There is no deno"),
        (vec![("deno", b"something else".as_slice())], "Unexpected Deno executable"),
    ] {
        let zip = zip_of(&entries);
        std::fs::write(&archive, &zip).unwrap();
        let path = inner.join("deno-target");
        let error = format!("{:#}", unpack(&archive, &build_of(&zip, BINARY), &path).unwrap_err());
        assert!(error.contains(expected), "{error}");
        assert_eq!(std::fs::read_dir(&inner).unwrap().count(), 1, "only the good copy is left");
    }
}

#[tokio::test]
async fn cancel_and_no_connection_leave_nothing_behind() {
    let zip = zip_of(&[("deno", BINARY)]);
    let build = build_of(&zip, BINARY);
    let folder = Folder::new();
    let (url, _) = serve(zip, 40);
    let cancel = Arc::new(AtomicBool::new(false));
    let set_on_progress = cancel.clone();
    let cancelled = ensure(&folder.0, &build, &[url], &cancel, &mut |_, _| {
        set_on_progress.store(true, Ordering::Relaxed);
    })
    .await
    .unwrap();
    assert_eq!(cancelled, None);
    assert!(folder.names().is_empty());

    // A port nobody listens on.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    assert!(run(&folder, &build, &format!("http://{closed}/deno.zip")).await.is_err());
    assert!(folder.names().is_empty());
}

/// Downloads one link with the real programs, for checking by hand that a site works:
/// `VIBE_LIVE_TOOLS=<folder with yt-dlp> VIBE_LIVE_URL=<link> cargo test -- --ignored live_link`.
/// `VIBE_LIVE_DENO=1` installs Deno there and makes the try that follows a failure: with it, and
/// without the visionos client.
#[test]
#[ignore = "uses the network"]
fn live_link() {
    use crate::cmd::ytdlp::{fetch_audio, get_binary_name, Tools};
    let folder = PathBuf::from(std::env::var_os("VIBE_LIVE_TOOLS").expect("VIBE_LIVE_TOOLS"));
    let url = std::env::var("VIBE_LIVE_URL").expect("VIBE_LIVE_URL");
    let cancel = AtomicBool::new(false);
    let js_runtime = std::env::var_os("VIBE_LIVE_DENO").map(|_| {
        let build = Build::current().expect("a build for this system");
        let urls = [build.url()];
        let mut progress = |_, _| {};
        let install = ensure(&folder, build, &urls, &cancel, &mut progress);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(install).unwrap().expect("not cancelled")
    });
    let tools = Tools {
        ytdlp: &folder.join(get_binary_name()),
        ffmpeg: &crate::ffmpeg::find_ffmpeg_path().expect("ffmpeg"),
        skip_visionos: js_runtime.is_some(),
        js_runtime,
    };
    let out = folder.join("live.m4a");
    fetch_audio(&tools, &url, &out, &cancel, |_| {}).unwrap();
    println!("{:?}: {} bytes", tools.js_runtime, std::fs::metadata(&out).unwrap().len());
}
