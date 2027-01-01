//! The transfer against a real socket: a small HTTP server on loopback that drops connections,
//! honours or ignores `Range`, and changes the file under the download.

use super::*;
use std::io::{BufRead, BufReader, Read};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

/// One request as the server saw it.
#[derive(Debug, Clone, Default)]
struct Seen {
    range: Option<String>,
    if_range: Option<String>,
    accept_encoding: Option<String>,
}

impl Seen {
    /// The first byte asked for: `bytes=100-` → 100.
    fn range_start(&self) -> Option<usize> {
        self.range.as_deref()?.strip_prefix("bytes=")?.strip_suffix('-')?.parse().ok()
    }
}

/// What the server answers. `cut_after` closes the connection after that many body bytes while
/// the headers promised all of them, which is what a dropped connection looks like.
struct Reply {
    status: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    cut_after: Option<usize>,
}

impl Reply {
    fn new(status: &'static str, body: &[u8]) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.to_vec(),
            cut_after: None,
        }
    }

    fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_string(), value.into()));
        self
    }

    fn cut_after(mut self, bytes: usize) -> Self {
        self.cut_after = Some(bytes);
        self
    }

    fn full(data: &[u8]) -> Self {
        Self::new("200 OK", data)
    }

    /// `206` for everything from `start`.
    fn partial(data: &[u8], start: usize) -> Self {
        Self::new("206 Partial Content", &data[start..])
            .header("Content-Range", format!("bytes {start}-{}/{}", data.len() - 1, data.len()))
    }

    fn unsatisfiable(total: usize) -> Self {
        Self::new("416 Range Not Satisfiable", b"").header("Content-Range", format!("bytes */{total}"))
    }
}

struct Server {
    url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    /// `respond(request_number, request)`; request numbers start at 0. `None` closes the
    /// connection without a word.
    fn start(respond: impl Fn(usize, &Seen) -> Option<Reply> + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let count = AtomicUsize::new(0);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let Some(request) = read_request(&stream) else { continue };
                log.lock().unwrap().push(request.clone());
                let number = count.fetch_add(1, Ordering::SeqCst);
                if let Some(reply) = respond(number, &request) {
                    write_reply(stream, reply);
                }
            }
        });
        Self { url, seen }
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

fn read_request(stream: &TcpStream) -> Option<Seen> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut seen = Seen::default();
    let mut line = String::new();
    reader.read_line(&mut line).ok().filter(|read| *read > 0)?;
    loop {
        line.clear();
        reader.read_line(&mut line).ok()?;
        let header = line.trim_end();
        if header.is_empty() {
            return Some(seen);
        }
        let (name, value) = header.split_once(':')?;
        let value = Some(value.trim().to_string());
        match name.to_ascii_lowercase().as_str() {
            "range" => seen.range = value,
            "if-range" => seen.if_range = value,
            "accept-encoding" => seen.accept_encoding = value,
            _ => {}
        }
    }
}

fn write_reply(mut stream: TcpStream, reply: Reply) {
    let mut head = format!(
        "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reply.status,
        reply.body.len()
    );
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let body = match reply.cut_after {
        Some(bytes) => &reply.body[..bytes.min(reply.body.len())],
        None => &reply.body[..],
    };
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
    // Close the sending side and let the client finish reading, so the cut is a clean EOF in the
    // middle of the body and not a reset that may also throw away bytes already sent.
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.read(&mut [0u8; 16]);
}

fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn part_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "vibe-transfer-{name}-{}-{}",
        std::process::id(),
        crate::ffmpeg::random_string(8)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("model.bin.part")
}

fn fast() -> RetryPolicy {
    RetryPolicy {
        max_failures: 4,
        base_delay: Duration::from_millis(5),
        max_delay: Duration::from_millis(20),
        connect_timeout: Duration::from_secs(5),
        read_timeout: Duration::from_secs(5),
    }
}

struct Run {
    end: Result<TransferEnd, TransferError>,
    progress: Vec<(u64, u64)>,
}

async fn run(urls: &[String], partial: &Path, expected_size: Option<u64>, hash_checked: bool) -> Run {
    run_on(|_| None, urls, partial, expected_size, hash_checked).await
}

/// `run` on a drive with this much free space.
async fn run_on(
    free_space: fn(&Path) -> Option<u64>,
    urls: &[String],
    partial: &Path,
    expected_size: Option<u64>,
    hash_checked: bool,
) -> Run {
    let abort = AtomicBool::new(false);
    let mut progress = Vec::new();
    let job = Transfer {
        urls,
        partial,
        expected_size,
        hash_checked,
        from_zero: false,
        free_space,
    };
    let end = transfer(&reqwest::Client::new(), &job, &fast(), &abort, &mut |done, total| {
        progress.push((done, total))
    })
    .await;
    Run { end, progress }
}

fn cleanup(partial: &Path) {
    let _ = std::fs::remove_dir_all(partial.parent().unwrap());
}

#[tokio::test]
async fn a_dropped_connection_is_continued_with_a_range_request() {
    let file = data(100_000, 1);
    let served = file.clone();
    let server = Server::start(move |number, request| {
        Some(match (number, request.range_start()) {
            (0, _) => Reply::full(&served).cut_after(30_000),
            (_, Some(start)) => Reply::partial(&served, start),
            (_, None) => Reply::full(&served),
        })
    });
    let partial = part_path("resume");

    let run = run(std::slice::from_ref(&server.url), &partial, Some(file.len() as u64), true).await;

    assert_eq!(run.end.unwrap(), TransferEnd::Completed { resumed: true });
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].range, None);
    assert_eq!(seen[1].range.as_deref(), Some("bytes=30000-"));
    assert_eq!(seen[1].if_range, None, "a hash-checked file needs no validator");
    assert!(seen
        .iter()
        .all(|request| request.accept_encoding.as_deref() == Some("identity")));
    // Progress is absolute: the second response starts where the first stopped.
    assert!(run.progress.contains(&(30_000, 100_000)));
    assert_eq!(run.progress.last(), Some(&(100_000, 100_000)));
    assert!(run.progress.windows(2).all(|pair| pair[0].0 <= pair[1].0), "never backwards");
    cleanup(&partial);
}

#[tokio::test]
async fn a_part_from_an_earlier_run_is_continued() {
    let file = data(50_000, 2);
    let served = file.clone();
    let server = Server::start(move |_, request| request.range_start().map(|start| Reply::partial(&served, start)));
    let partial = part_path("earlier");
    std::fs::write(&partial, &file[..20_000]).unwrap();

    let run = run(std::slice::from_ref(&server.url), &partial, Some(file.len() as u64), true).await;

    assert_eq!(run.end.unwrap(), TransferEnd::Completed { resumed: true });
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    assert_eq!(server.seen()[0].range.as_deref(), Some("bytes=20000-"));
    assert_eq!(run.progress.first(), Some(&(20_000, 50_000)));
    cleanup(&partial);
}

#[tokio::test]
async fn a_server_that_ignores_range_restarts_the_file() {
    let file = data(60_000, 3);
    let served = file.clone();
    let server = Server::start(move |number, _| {
        Some(if number == 0 {
            Reply::full(&served).cut_after(25_000)
        } else {
            Reply::full(&served)
        })
    });
    let partial = part_path("ignores-range");

    let run = run(std::slice::from_ref(&server.url), &partial, Some(file.len() as u64), true).await;

    assert_eq!(run.end.unwrap(), TransferEnd::Completed { resumed: false });
    assert_eq!(
        std::fs::read(&partial).unwrap(),
        file,
        "the 200 replaced the part instead of being appended to it"
    );
    assert_eq!(server.seen()[1].range.as_deref(), Some("bytes=25000-"));
    cleanup(&partial);
}

#[tokio::test]
async fn a_416_means_complete_when_the_size_matches_and_a_restart_when_not() {
    let file = data(40_000, 4);

    // The part already holds the whole file (a run that could not publish it).
    let total = file.len();
    let server = Server::start(move |_, _| Some(Reply::unsatisfiable(total)));
    let partial = part_path("416-complete");
    std::fs::write(&partial, &file).unwrap();
    let run_complete = run(std::slice::from_ref(&server.url), &partial, None, true).await;
    assert_eq!(run_complete.end.unwrap(), TransferEnd::Completed { resumed: true });
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    assert_eq!(server.seen()[0].range.as_deref(), Some("bytes=40000-"));
    cleanup(&partial);

    // The part is longer than the file on the server: not this file, so start over.
    let served = file.clone();
    let server = Server::start(move |_, request| {
        Some(match request.range {
            Some(_) => Reply::unsatisfiable(served.len()),
            None => Reply::full(&served),
        })
    });
    let partial = part_path("416-restart");
    std::fs::write(&partial, data(70_000, 9)).unwrap();
    let run_restart = run(std::slice::from_ref(&server.url), &partial, None, true).await;
    assert_eq!(run_restart.end.unwrap(), TransferEnd::Completed { resumed: false });
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    assert_eq!(server.seen().len(), 2);
    assert_eq!(server.seen()[1].range, None);
    cleanup(&partial);
}

#[tokio::test]
async fn a_file_that_changed_on_the_server_is_downloaded_again() {
    let old = data(50_000, 5);
    let new = data(45_000, 6);
    let (old_served, new_served) = (old.clone(), new.clone());
    let server = Server::start(move |number, request| {
        Some(if number == 0 {
            Reply::full(&old_served).header("ETag", "\"v1\"").cut_after(10_000)
        } else if request.if_range.as_deref() == Some("\"v2\"") {
            Reply::partial(&new_served, request.range_start().unwrap())
        } else {
            // `If-Range` names the old file: the whole new one comes back.
            Reply::full(&new_served).header("ETag", "\"v2\"")
        })
    });
    let partial = part_path("etag");

    // No hash to check: the resume leans on the server's validator.
    let run = run(std::slice::from_ref(&server.url), &partial, None, false).await;

    assert_eq!(run.end.unwrap(), TransferEnd::Completed { resumed: false });
    assert_eq!(std::fs::read(&partial).unwrap(), new);
    let seen = server.seen();
    assert_eq!(seen[1].range.as_deref(), Some("bytes=10000-"));
    assert_eq!(seen[1].if_range.as_deref(), Some("\"v1\""));
    let meta: PartMeta = serde_json::from_slice(&std::fs::read(meta_path(&partial)).unwrap()).unwrap();
    assert_eq!(meta.etag.as_deref(), Some("\"v2\""));
    assert_eq!(meta.url, server.url);
    cleanup(&partial);
}

#[tokio::test]
async fn without_a_hash_or_a_validator_nothing_is_resumed() {
    let file = data(30_000, 7);
    let served = file.clone();
    // A weak ETag does not vouch for the bytes.
    let server = Server::start(move |number, _| {
        let reply = Reply::full(&served).header("ETag", "W/\"weak\"");
        Some(if number == 0 { reply.cut_after(12_000) } else { reply })
    });
    let partial = part_path("no-validator");

    let run = run(std::slice::from_ref(&server.url), &partial, None, false).await;

    assert_eq!(run.end.unwrap(), TransferEnd::Completed { resumed: false });
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    assert_eq!(
        server.seen()[1].range,
        None,
        "started over rather than joining unverifiable bytes"
    );
    cleanup(&partial);
}

#[tokio::test]
async fn the_next_mirror_continues_the_same_part() {
    let file = data(80_000, 8);
    let first_served = file.clone();
    let first = Server::start(move |_, _| Some(Reply::full(&first_served).cut_after(35_000)));
    let second_served = file.clone();
    let second = Server::start(move |_, request| {
        Some(match request.range_start() {
            Some(start) => Reply::partial(&second_served, start),
            None => Reply::full(&second_served),
        })
    });
    let partial = part_path("mirror");

    let urls = [first.url.clone(), second.url.clone()];
    let run = run(&urls, &partial, Some(file.len() as u64), true).await;

    assert_eq!(run.end.unwrap(), TransferEnd::Completed { resumed: true });
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    assert_eq!(first.seen().len(), 1);
    assert_eq!(second.seen()[0].range.as_deref(), Some("bytes=35000-"));
    cleanup(&partial);
}

#[tokio::test]
async fn a_refused_url_falls_through_to_its_mirror_and_fails_only_when_all_refuse() {
    let file = data(20_000, 10);
    let gone = Server::start(|_, _| Some(Reply::new("404 Not Found", b"nope")));
    let served = file.clone();
    let mirror = Server::start(move |_, _| Some(Reply::full(&served)));
    let partial = part_path("refused");

    let urls = [gone.url.clone(), mirror.url.clone()];
    let ok = run(&urls, &partial, Some(file.len() as u64), true).await;
    assert_eq!(ok.end.unwrap(), TransferEnd::Completed { resumed: false });
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    assert_eq!(gone.seen().len(), 1, "a 404 is not retried");
    cleanup(&partial);

    let partial = part_path("refused-all");
    let failed = run(std::slice::from_ref(&gone.url), &partial, None, true).await;
    match failed.end {
        Err(TransferError::Failed(error)) => assert!(error.to_string().contains("404"), "{error}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(!partial.exists(), "an error page is never written into the part");
    cleanup(&partial);
}

#[tokio::test]
async fn it_gives_up_after_repeated_failures_and_keeps_the_part() {
    let file = data(50_000, 11);
    let served = file.clone();
    // Delivers the first 8000 bytes once, then only ever closes the connection.
    let server = Server::start(move |number, _| (number == 0).then(|| Reply::full(&served).cut_after(8_000)));
    let partial = part_path("gives-up");

    let run = run(std::slice::from_ref(&server.url), &partial, Some(file.len() as u64), true).await;

    assert!(matches!(run.end, Err(TransferError::Interrupted(_))), "{:?}", run.end);
    assert_eq!(std::fs::read(&partial).unwrap(), &file[..8_000], "kept for the next try");
    // The one that made progress does not count: four failures in a row after it.
    assert_eq!(server.seen().len(), 1 + fast().max_failures as usize);
    cleanup(&partial);
}

#[tokio::test]
async fn a_server_error_is_retried() {
    let file = data(10_000, 12);
    let served = file.clone();
    let server = Server::start(move |number, _| {
        Some(if number < 2 {
            Reply::new("503 Service Unavailable", b"busy")
        } else {
            Reply::full(&served)
        })
    });
    let partial = part_path("503");
    let run = run(std::slice::from_ref(&server.url), &partial, None, true).await;
    assert_eq!(run.end.unwrap(), TransferEnd::Completed { resumed: false });
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    cleanup(&partial);
}

#[tokio::test]
async fn a_cancel_stops_a_stalled_transfer() {
    // Accepts the connection and never answers.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
    let partial = part_path("cancel");
    let abort = Arc::new(AtomicBool::new(false));
    let setter = abort.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        setter.store(true, Ordering::Relaxed);
    });
    let urls = [url];
    let job = Transfer {
        urls: &urls,
        partial: &partial,
        expected_size: None,
        hash_checked: true,
        from_zero: false,
        free_space: |_| None,
    };
    let started = std::time::Instant::now();
    let end = transfer(&reqwest::Client::new(), &job, &fast(), &abort, &mut |_, _| {}).await;
    assert_eq!(end.unwrap(), TransferEnd::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(3));
    drop(listener);
    cleanup(&partial);
}

#[tokio::test]
async fn starting_from_zero_ignores_the_part_on_disk() {
    let file = data(15_000, 13);
    let served = file.clone();
    let server = Server::start(move |_, _| Some(Reply::full(&served)));
    let partial = part_path("from-zero");
    std::fs::write(&partial, data(9_000, 99)).unwrap();
    let abort = AtomicBool::new(false);
    let urls = [server.url.clone()];
    let job = Transfer {
        urls: &urls,
        partial: &partial,
        expected_size: Some(file.len() as u64),
        hash_checked: true,
        from_zero: true,
        free_space: |_| None,
    };
    let end = transfer(&reqwest::Client::new(), &job, &fast(), &abort, &mut |_, _| {}).await;
    assert_eq!(end.unwrap(), TransferEnd::Completed { resumed: false });
    assert_eq!(server.seen()[0].range, None);
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    cleanup(&partial);
}

/// The catalog and the server disagree about the file's size. No retry, resume or restart can
/// make them agree, so the transfer ends at once instead of downloading the file for ever.
#[tokio::test]
async fn a_file_of_another_size_than_the_catalog_says_fails_without_looping() {
    for (served_len, label) in [(30_000usize, "shorter"), (50_000, "longer")] {
        let file = data(served_len, 21);
        let served = file.clone();
        let server = Server::start(move |_, request| {
            Some(match request.range_start() {
                Some(start) if start >= served.len() => Reply::unsatisfiable(served.len()),
                Some(start) => Reply::partial(&served, start),
                None => Reply::full(&served),
            })
        });
        let partial = part_path(label);
        let ended = run(std::slice::from_ref(&server.url), &partial, Some(40_000), true).await;
        let Err(TransferError::Failed(report)) = ended.end else {
            panic!("{label}: {:?}", ended.end);
        };
        assert!(format!("{report:#}").contains("size mismatch"), "{label}: {report:#}");
        assert_eq!(server.seen().len(), 1, "{label}: one request, no second download");
        cleanup(&partial);

        // The same with a part of an earlier run on disk: the range answer names the real size.
        let partial = part_path(label);
        std::fs::write(&partial, &file[..10_000]).unwrap();
        let ended = run(std::slice::from_ref(&server.url), &partial, Some(40_000), true).await;
        assert!(matches!(ended.end, Err(TransferError::Failed(_))), "{label}: {:?}", ended.end);
        assert_eq!(server.seen().len(), 2, "{label}");
        cleanup(&partial);
    }
}

#[tokio::test]
async fn a_server_that_always_answers_416_is_given_up_on() {
    let server = Server::start(|_, _| Some(Reply::unsatisfiable(40_000)));
    let partial = part_path("always-416");
    std::fs::write(&partial, data(10_000, 23)).unwrap();
    let ended = run(std::slice::from_ref(&server.url), &partial, Some(40_000), true).await;
    let Err(TransferError::Failed(report)) = ended.end else {
        panic!("{:?}", ended.end);
    };
    assert!(format!("{report:#}").contains("started over"), "{report:#}");
    assert_eq!(server.seen().len(), 3, "the first try and two fresh starts, then no more");

    // Without a size to compare against, the count of restarts still ends it.
    let server = Server::start(|_, _| Some(Reply::unsatisfiable(40_000)));
    std::fs::write(&partial, data(10_000, 23)).unwrap();
    let ended = run(std::slice::from_ref(&server.url), &partial, None, true).await;
    assert!(matches!(ended.end, Err(TransferError::Failed(_))), "{:?}", ended.end);
    assert_eq!(server.seen().len(), 3);
    cleanup(&partial);
}

#[test]
fn content_range_headers_are_read() {
    assert_eq!(parse_content_range("bytes 100-199/200"), Some((Some(100), Some(200))));
    assert_eq!(parse_content_range("bytes 0-9/*"), Some((Some(0), None)));
    assert_eq!(parse_content_range("bytes */200"), Some((None, Some(200))));
    assert_eq!(parse_content_range("items 0-9/10"), None);
    assert_eq!(parse_content_range("bytes x-9/10"), None);
    assert_eq!(parse_content_range(""), None);
}

#[test]
fn the_pause_doubles_from_one_second_and_stops_at_thirty() {
    let policy = RetryPolicy::default();
    assert_eq!(policy.max_failures, 8);
    let middle = |failures| backoff_delay(failures, &policy, 0.5);
    assert_eq!(middle(1), Duration::from_secs(1));
    assert_eq!(middle(2), Duration::from_secs(2));
    assert_eq!(middle(4), Duration::from_secs(8));
    assert_eq!(middle(6), Duration::from_secs(30));
    assert_eq!(middle(60), Duration::from_secs(30));
    for failures in 0..12 {
        for jitter in [0.0, 0.3, 1.0, 7.0, -1.0] {
            let delay = backoff_delay(failures, &policy, jitter);
            assert!(
                (Duration::from_secs(1)..=Duration::from_secs(30)).contains(&delay),
                "{failures} {jitter} {delay:?}"
            );
        }
    }
    assert!(backoff_delay(3, &policy, 0.0) < backoff_delay(3, &policy, 1.0));
}

#[test]
fn only_a_strong_validator_allows_a_resume() {
    let meta = |etag: Option<&str>, last_modified: Option<&str>| PartMeta {
        url: "https://example.com/a".into(),
        etag: etag.map(str::to_string),
        last_modified: last_modified.map(str::to_string),
    };
    assert_eq!(meta(Some("\"abc\""), None).validator(), Some("\"abc\""));
    assert_eq!(meta(Some("W/\"abc\""), None).validator(), None);
    let date = "Wed, 21 Oct 2026 07:28:00 GMT";
    assert_eq!(meta(Some("W/\"abc\""), Some(date)).validator(), Some(date));
    assert_eq!(meta(None, None).validator(), None);
}

#[tokio::test]
async fn a_resumed_file_that_fails_its_hash_is_downloaded_once_more_from_zero() {
    use crate::cmd::download::{fill_and_verify, DownloadFailure, DownloadIntegrity, DownloadOutcome};
    use sha2::{Digest, Sha256};

    let file = data(64_000, 14);
    let integrity = DownloadIntegrity {
        size: Some(file.len() as u64),
        sha256: Some(Sha256::digest(&file).iter().map(|byte| format!("{byte:02x}")).collect()),
    };
    let served = file.clone();
    let server = Server::start(move |_, request| {
        Some(match request.range_start() {
            Some(start) => Reply::partial(&served, start),
            None => Reply::full(&served),
        })
    });
    // What an earlier run left: the right length so far, the wrong bytes.
    // Not a model name: this is about the hash, not the model magic.
    let partial = part_path("bad-join").with_file_name("tool.dat.part");
    std::fs::write(&partial, data(20_000, 77)).unwrap();
    let destination = partial.with_extension("");
    let abort = AtomicBool::new(false);
    let urls = [server.url.clone()];

    let client = reqwest::Client::new();
    let outcome = fill_and_verify(&client, &urls, &partial, &destination, &integrity, &abort, &mut |_, _| {}).await;

    assert_eq!(outcome.unwrap(), DownloadOutcome::Completed);
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].range.as_deref(), Some("bytes=20000-"));
    assert_eq!(seen[1].range, None, "the second download starts from zero");

    // A file that is wrong even when downloaded in one piece is an error, and leaves no part.
    let wrong = DownloadIntegrity {
        size: Some(file.len() as u64),
        sha256: Some("00".repeat(32)),
    };
    std::fs::remove_file(&partial).unwrap();
    let outcome = fill_and_verify(&client, &urls, &partial, &destination, &wrong, &abort, &mut |_, _| {}).await;
    match outcome {
        Err(DownloadFailure::Other(error)) => assert!(error.to_string().contains("Corrupt download"), "{error}"),
        other => panic!("expected a verification failure, got {other:?}"),
    }
    assert!(!partial.exists());
    assert_eq!(server.seen().len(), 3, "one piece, so no second download");
    cleanup(&partial);
}

#[tokio::test]
async fn a_download_that_does_not_fit_is_refused_and_continues_once_it_does() {
    let file = data(10_000, 1);
    let server = Server::start(|_, request| Some(Reply::partial(&data(10_000, 1), request.range_start()?)));
    let urls = [server.url.clone()];
    let partial = part_path("no-space");
    std::fs::write(&partial, &file[..4_000]).unwrap();

    // Only the missing 6000 bytes count, not the whole file.
    let refused = run_on(|_| Some(5_999), &urls, &partial, Some(10_000), true).await;
    let error = format!("{:?}", refused.end.unwrap_err());
    assert_eq!(error, "DiskFull(DiskFull { needed: Some(6000), available: 5999 })");
    assert_eq!(std::fs::read(&partial).unwrap(), &file[..4_000]);
    let done = run_on(|_| Some(6_000), &urls, &partial, Some(10_000), true).await;
    assert_eq!(done.end.unwrap(), TransferEnd::Completed { resumed: true });
    assert_eq!(std::fs::read(&partial).unwrap(), file);
    cleanup(&partial);
}

/// Refusing a changed file must leave the old part with the validator of its own version, or the
/// next resume would join the two.
#[tokio::test]
async fn refusing_a_changed_file_keeps_the_old_part_and_its_validator() {
    let server = Server::start(|_, _| Some(Reply::full(&data(10_000, 2)).header("ETag", "\"new\"")));
    let partial = part_path("no-space-changed");
    std::fs::write(&partial, data(4_000, 1)).unwrap();
    let old = PartMeta {
        url: server.url.clone(),
        etag: Some("\"old\"".into()),
        last_modified: None,
    };
    write_meta(&partial, &old);
    // The size comes from the server here, and the 4000 old bytes would be given back.
    let refused = run_on(|_| Some(5_000), std::slice::from_ref(&server.url), &partial, None, false).await;
    let error = format!("{:?}", refused.end.unwrap_err());
    assert_eq!(error, "DiskFull(DiskFull { needed: Some(10000), available: 9000 })");
    assert_eq!(std::fs::read(&partial).unwrap(), data(4_000, 1));
    assert_eq!(read_meta(&partial), Some(old));
    cleanup(&partial);
}
