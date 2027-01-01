//! Getting the bytes of a download onto disk, across dropped connections.
//!
//! One job: fill `<name>.part`. A connection that drops is picked up where it stopped with an
//! HTTP `Range` request, a few times, with a growing pause in between; the next mirror continues
//! the same file. Nothing here knows about the app, the models folder or what the file is — the
//! caller verifies the finished file and decides what a failure means.

use eyre::eyre;
use futures_util::StreamExt;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::recorder::io::is_disk_full;

/// What to download and where.
pub(super) struct Transfer<'a> {
    /// The URL and its mirrors, tried in turn. All serve the same file.
    pub urls: &'a [String],
    pub partial: &'a Path,
    /// The size the finished file must have, when the catalog says.
    pub expected_size: Option<u64>,
    /// The caller checks the finished file against a hash. Bytes from an earlier run or another
    /// mirror can then be continued without asking the server whether the file changed: a wrong
    /// join fails the hash. Without one, a resume needs the server's own validator (`If-Range`).
    pub hash_checked: bool,
    /// Ignore what is on disk and start over.
    pub from_zero: bool,
    /// Bytes that can still be written to the drive of a folder; `None` when that is not known.
    pub free_space: fn(&Path) -> Option<u64>,
}

#[derive(Debug, Clone)]
pub(super) struct RetryPolicy {
    /// Failures in a row, without a byte received in between, before giving up.
    pub max_failures: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    /// How long a request may take to produce its response headers.
    pub connect_timeout: Duration,
    /// How long the body may stay silent.
    pub read_timeout: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_failures: 8,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(30),
            read_timeout: Duration::from_secs(45),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum TransferEnd {
    /// The `.part` is complete as far as the transport can tell. `resumed` when it was put
    /// together from more than one response, which is when a failed verification is worth one
    /// fresh start.
    Completed {
        resumed: bool,
    },
    Cancelled,
}

#[derive(Debug)]
pub(super) enum TransferError {
    /// The connection kept failing. The `.part` is kept: the next try continues it.
    Interrupted(String),
    /// The drive has no room for what is missing. The `.part` is kept here too.
    DiskFull(DiskFull),
    /// Not a matter of trying again: every URL refused, or the disk did.
    Failed(eyre::Report),
}

/// How far a drive is from holding the rest of a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DiskFull {
    /// Bytes still to be written, when the size of the file is known.
    pub needed: Option<u64>,
    pub available: u64,
}

/// What the server said about the file a `.part` belongs to, for downloads with no hash to check.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct PartMeta {
    pub url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl PartMeta {
    /// What goes into `If-Range`: a strong ETag, else the modification date. A weak ETag (`W/`)
    /// says "equivalent", not "same bytes", and may not be used for a range.
    fn validator(&self) -> Option<&str> {
        self.etag
            .as_deref()
            .filter(|etag| !etag.starts_with("W/") && !etag.is_empty())
            .or(self.last_modified.as_deref().filter(|date| !date.is_empty()))
    }
}

pub(super) fn meta_path(partial: &Path) -> PathBuf {
    let mut meta = partial.as_os_str().to_os_string();
    meta.push(".meta");
    PathBuf::from(meta)
}

fn read_meta(partial: &Path) -> Option<PartMeta> {
    serde_json::from_slice(&std::fs::read(meta_path(partial)).ok()?).ok()
}

fn write_meta(partial: &Path, meta: &PartMeta) {
    if let Ok(bytes) = serde_json::to_vec(meta) {
        if let Err(error) = std::fs::write(meta_path(partial), bytes) {
            tracing::debug!("could not save the download's validator: {error}");
        }
    }
}

/// Remove the `.part` and what was remembered about it.
pub(super) fn discard_partial(partial: &Path) {
    for path in [partial.to_path_buf(), meta_path(partial)] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!("failed to remove {}: {error}", path.display()),
        }
    }
}

/// `bytes 100-199/200` → `(Some(100), Some(200))`; `bytes */200` → `(None, Some(200))`.
fn parse_content_range(value: &str) -> Option<(Option<u64>, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let total = match total.trim() {
        "*" => None,
        total => Some(total.parse().ok()?),
    };
    let start = match range.trim() {
        "*" => None,
        range => Some(range.split_once('-')?.0.trim().parse().ok()?),
    };
    Some((start, total))
}

/// The pause before try number `failures + 1`: doubling from the base, capped, and spread by
/// `jitter` (0.0..=1.0 maps to 75%..125%) so that many clients cut off by the same outage do not
/// all come back in the same second.
pub(super) fn backoff_delay(failures: u32, policy: &RetryPolicy, jitter: f64) -> Duration {
    let doubled = policy
        .base_delay
        .saturating_mul(1u32.checked_shl(failures.saturating_sub(1)).unwrap_or(u32::MAX));
    let capped = doubled.min(policy.max_delay);
    capped
        .mul_f64(0.75 + 0.5 * jitter.clamp(0.0, 1.0))
        .clamp(policy.base_delay.min(policy.max_delay), policy.max_delay)
}

async fn aborted(abort: &AtomicBool) {
    while !abort.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// How one request ended.
enum Attempt {
    Done,
    /// The connection failed; `progressed` when it delivered something first.
    Retry {
        progressed: bool,
        reason: String,
    },
    /// What is on disk cannot be continued; start the file over.
    Restart(String),
    /// This URL answered that it will not serve the file.
    Rejected(StatusCode),
    DiskFull(DiskFull),
    Fatal(eyre::Report),
}

type Progress<'a> = &'a mut (dyn FnMut(u64, u64) + Send);

/// How often one call may start the file over before the server is taken to be broken.
const MAX_RESTARTS: u32 = 2;
/// One call never receives more than this many times the expected size, whatever the server
/// does: a backstop against any loop of restarts and resumes that the other checks miss.
const TRANSFER_BUDGET_FACTOR: u64 = 3;

/// The server's file is not the one the catalog describes. Trying again cannot change that.
fn size_mismatch(served: u64, expected: u64) -> Attempt {
    Attempt::Fatal(eyre!(
        "size mismatch: the server's file is {served} bytes, expected {expected}"
    ))
}

/// Fill `job.partial`. Returns when the file is complete, the user cancelled (`abort`), or there
/// is no point in going on. `progress(bytes_on_disk, total)` is called as bytes arrive, with
/// `total == 0` when the size is unknown; a resumed download starts at its offset, not at zero.
pub(super) async fn transfer(
    client: &reqwest::Client,
    job: &Transfer<'_>,
    policy: &RetryPolicy,
    abort: &AtomicBool,
    progress: Progress<'_>,
) -> Result<TransferEnd, TransferError> {
    if job.urls.is_empty() {
        return Err(TransferError::Failed(eyre!("no URL to download from")));
    }
    if job.from_zero {
        discard_partial(job.partial);
    }
    let mut rejected: Vec<Option<StatusCode>> = vec![None; job.urls.len()];
    let mut url_index = 0;
    let mut failures = 0u32;
    let mut restarts = 0u32;
    let mut resumed = false;
    // Body bytes received by this call, over every request.
    let mut received = 0u64;

    loop {
        if abort.load(Ordering::Relaxed) {
            return Ok(TransferEnd::Cancelled);
        }
        let url = &job.urls[url_index];
        let attempt = tokio::select! {
            attempt = attempt(client, job, url, policy, &mut resumed, &mut received, &mut *progress) => attempt,
            () = aborted(abort) => return Ok(TransferEnd::Cancelled),
        };
        let (progressed, reason) = match attempt {
            Attempt::Done => return Ok(TransferEnd::Completed { resumed }),
            Attempt::Fatal(report) => return Err(TransferError::Failed(report)),
            Attempt::DiskFull(full) => return Err(TransferError::DiskFull(full)),
            Attempt::Rejected(status) => {
                tracing::warn!("download source {} of {} answered {status}", url_index + 1, job.urls.len());
                rejected[url_index] = Some(status);
                match next_url(&rejected, url_index) {
                    Some(next) => {
                        url_index = next;
                        continue;
                    }
                    None => return Err(TransferError::Failed(eyre!("The download server answered {status}"))),
                }
            }
            // A server that keeps sending something that cannot be continued is a broken server:
            // going on would download the file again and again.
            Attempt::Restart(reason) => {
                discard_partial(job.partial);
                resumed = false;
                restarts += 1;
                if restarts > MAX_RESTARTS {
                    return Err(TransferError::Failed(eyre!(
                        "The download was started over {MAX_RESTARTS} times and still cannot be completed: {reason}"
                    )));
                }
                tracing::warn!("restarting the download from zero: {reason}");
                continue;
            }
            Attempt::Retry { progressed, reason } => (progressed, reason),
        };
        // A connection that delivered something first is a slow download, not a failing one.
        failures = if progressed { 0 } else { failures + 1 };
        if failures >= policy.max_failures {
            return Err(TransferError::Interrupted(reason));
        }
        url_index = next_url(&rejected, url_index).unwrap_or(url_index);
        let delay = backoff_delay(failures.max(1), policy, rand::random::<f64>());
        tracing::warn!("download interrupted ({reason}); trying again in {delay:?}");
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = aborted(abort) => return Ok(TransferEnd::Cancelled),
        }
    }
}

/// The next URL that has not refused the file, after `current`; `current` itself when it is the
/// only one left, `None` when every one refused.
fn next_url(rejected: &[Option<StatusCode>], current: usize) -> Option<usize> {
    (1..=rejected.len())
        .map(|step| (current + step) % rejected.len())
        .find(|index| rejected[*index].is_none())
}

fn truncate(partial: &Path) -> std::io::Result<()> {
    std::fs::File::create(partial).map(|_| ())
}

async fn attempt(
    client: &reqwest::Client,
    job: &Transfer<'_>,
    url: &str,
    policy: &RetryPolicy,
    resumed: &mut bool,
    received: &mut u64,
    progress: Progress<'_>,
) -> Attempt {
    let partial = job.partial;
    let mut offset = std::fs::metadata(partial).map(|metadata| metadata.len()).unwrap_or(0);

    // Without a hash to catch a wrong join, only the server can say the file is still the same.
    let validator = if job.hash_checked {
        None
    } else {
        read_meta(partial)
            .filter(|meta| meta.url == url)
            .and_then(|meta| meta.validator().map(str::to_string))
    };
    if offset > 0 && !job.hash_checked && validator.is_none() {
        offset = 0;
    }
    if let Some(expected) = job.expected_size {
        if offset == expected && offset > 0 {
            return Attempt::Done;
        }
        if offset > expected {
            offset = 0;
        }
    }

    // `identity`: a compressed body has other offsets than the file, so ranges would not line up.
    let mut request = client.get(url).header(ACCEPT_ENCODING, "identity");
    if offset > 0 {
        request = request.header(RANGE, format!("bytes={offset}-"));
        if let Some(validator) = &validator {
            request = request.header(IF_RANGE, validator);
        }
    }
    let response = match tokio::time::timeout(policy.connect_timeout, request.send()).await {
        Err(_) => return retry(false, "the server did not answer in time"),
        // A redirect the client refuses (to plain http) or a URL it cannot use will not get better.
        Ok(Err(error)) if error.is_redirect() || error.is_builder() => return Attempt::Fatal(error.into()),
        Ok(Err(error)) => return retry(false, format!("{error:#}")),
        Ok(Ok(response)) => response,
    };

    let status = response.status();
    let content_range = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_content_range);
    let mut new_meta = None;
    let total = match status {
        StatusCode::PARTIAL_CONTENT => {
            let Some((Some(start), total)) = content_range else {
                return Attempt::Restart("the server sent a partial response without a usable Content-Range".into());
            };
            if start != offset {
                return Attempt::Restart(format!("asked for bytes from {offset}, the server sent from {start}"));
            }
            if let (Some(expected), Some(total)) = (job.expected_size, total) {
                if total != expected {
                    return size_mismatch(total, expected);
                }
            }
            *resumed |= offset > 0;
            job.expected_size.or(total)
        }
        StatusCode::OK => {
            // The whole file: the server ignored the range, or the file changed since (`If-Range`).
            offset = 0;
            *resumed = false;
            if let (Some(expected), Some(length)) = (job.expected_size, response.content_length()) {
                if length != expected {
                    return size_mismatch(length, expected);
                }
            }
            if !job.hash_checked {
                new_meta = Some({
                    let header = |name| {
                        response
                            .headers()
                            .get(name)
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_string)
                    };
                    PartMeta {
                        url: url.to_string(),
                        etag: header(ETAG),
                        last_modified: header(LAST_MODIFIED),
                    }
                });
            }
            job.expected_size.or(response.content_length().filter(|length| *length > 0))
        }
        StatusCode::RANGE_NOT_SATISFIABLE => {
            // Nothing after `offset`: either the part already holds the whole file, or it is not
            // a part of this file at all.
            let server_total = content_range.and_then(|(_, total)| total);
            if let (Some(expected), Some(total)) = (job.expected_size, server_total) {
                if total != expected {
                    return size_mismatch(total, expected);
                }
            }
            let complete = offset > 0 && job.expected_size.or(server_total) == Some(offset);
            if complete {
                *resumed = true;
                return Attempt::Done;
            }
            return Attempt::Restart(format!("the server has nothing after byte {offset}"));
        }
        status
            if status == StatusCode::REQUEST_TIMEOUT || status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() =>
        {
            return retry(false, format!("the download server answered {status}"));
        }
        status => return Attempt::Rejected(status),
    };

    // Before anything on disk is touched, so that what an earlier run left can still be continued.
    if let (Some(total), Some(free)) = (total, partial.parent().and_then(job.free_space)) {
        // Starting over gives back the room the old bytes take.
        let reclaimed = if offset == 0 {
            std::fs::metadata(partial).map_or(0, |metadata| metadata.len())
        } else {
            0
        };
        let needed = total.saturating_sub(offset);
        let available = free.saturating_add(reclaimed);
        if needed > available {
            return Attempt::DiskFull(DiskFull {
                needed: Some(needed),
                available,
            });
        }
    }
    // The drive can still fill up on the way, from this download or from anything else.
    let write_failed = |error: std::io::Error, on_disk: u64, what: &str| {
        if is_disk_full(&error) {
            return Attempt::DiskFull(DiskFull {
                needed: total.map(|total| total.saturating_sub(on_disk)),
                available: partial.parent().and_then(crate::disk_space::free_now).unwrap_or(0),
            });
        }
        Attempt::Fatal(eyre::Report::new(error).wrap_err(format!("{what} {}", partial.display())))
    };

    if let Some(meta) = new_meta {
        write_meta(partial, &meta);
    }
    if offset == 0 {
        if let Err(error) = truncate(partial) {
            return write_failed(error, 0, "Failed to create file");
        }
    }
    let mut file = match std::fs::OpenOptions::new().append(true).open(partial) {
        Ok(file) => file,
        Err(error) => {
            return Attempt::Fatal(eyre::Report::new(error).wrap_err(format!("Failed to open file {}", partial.display())))
        }
    };

    let budget = job
        .expected_size
        .map(|expected| expected.saturating_mul(TRANSFER_BUDGET_FACTOR));
    let mut on_disk = offset;
    progress(on_disk, total.unwrap_or(0));
    let mut stream = response.bytes_stream();
    let interruption = loop {
        match tokio::time::timeout(policy.read_timeout, stream.next()).await {
            Err(_) => break Some("the connection went silent".to_string()),
            Ok(None) => break None,
            Ok(Some(Err(error))) => break Some(format!("{error:#}")),
            Ok(Some(Ok(chunk))) => {
                if let Err(error) = file.write_all(&chunk) {
                    return write_failed(error, on_disk, "Error while writing to file");
                }
                on_disk += chunk.len() as u64;
                *received += chunk.len() as u64;
                if let Some(expected) = job.expected_size.filter(|expected| on_disk > *expected) {
                    // No length was announced, and the body runs past the file's size.
                    return size_mismatch(on_disk, expected);
                }
                if budget.is_some_and(|budget| *received > budget) {
                    return Attempt::Fatal(eyre!(
                        "the download received {received} bytes for a file of {} and is still not complete",
                        job.expected_size.unwrap_or(0)
                    ));
                }
                progress(on_disk, total.unwrap_or(0));
            }
        }
    };
    // What arrived stays on disk either way: the next request continues after it.
    let flushed = file.flush().and_then(|()| file.sync_all());
    if let Err(error) = flushed {
        return write_failed(error, on_disk, "Failed to flush to disk the file");
    }
    let progressed = on_disk > offset;
    if let Some(reason) = interruption {
        return retry(progressed, reason);
    }
    match total {
        Some(total) if on_disk < total => retry(progressed, format!("the connection closed after {on_disk} of {total} bytes")),
        Some(total) if on_disk > total => Attempt::Restart(format!("received {on_disk} bytes for a file of {total}")),
        Some(_) => Attempt::Done,
        // Chunked responses arrive without a length, so a stream that ends cleanly proves nothing
        // about the bytes; only the caller's content checks decide whether this is the file.
        None => {
            tracing::warn!("no Content-Length for the download, falling back to content verification");
            Attempt::Done
        }
    }
}

fn retry(progressed: bool, reason: impl Into<String>) -> Attempt {
    Attempt::Retry {
        progressed,
        reason: reason.into(),
    }
}

#[cfg(test)]
#[path = "download_transfer_tests.rs"]
mod tests;
