//! Fakes for the recorder core: an in-memory filesystem that can die or fill up at a chosen
//! operation, a clock that only moves when told, a mixer that needs no ffmpeg, an event log.

use crate::recorder::engine::{Engine, LiveInfo, SourceSpec};
use crate::recorder::finish::{MixInput, Mixer};
use crate::recorder::io::{Clock, DirEntryInfo, Fs, FsFile};
use crate::recorder::live::SessionWriter;
use crate::recorder::manifest::Role;
use crate::recorder::status::{Event, Events, FinishPayload, Warning};
use crate::recorder::wav::{self, SampleFormat, WavFormat};
use crate::recorder::writer::WriterConfig;
use chrono::{DateTime, FixedOffset};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const MS: u64 = 1_000_000;
pub const SEC: u64 = 1_000 * MS;

#[derive(Default)]
struct MemFile {
    /// The first bytes of the file; the rest is only counted when `keep_bytes` is set.
    data: Vec<u8>,
    len: u64,
    /// What a power cut would leave.
    synced: u64,
}

#[derive(Default)]
struct Inner {
    files: BTreeMap<PathBuf, MemFile>,
    dirs: BTreeSet<PathBuf>,
    /// Mutating operations so far.
    ops: u64,
    /// The operation at which the process dies: it is applied half way (a torn write) or not
    /// at all, and every later operation fails.
    crash_at: Option<u64>,
    crashed: bool,
    /// Appends and creates under a path containing this fail with "no space left".
    full_for: Option<String>,
    /// Appends alone fail under a path containing this: files can be created, not filled.
    no_append_for: Option<String>,
    /// Overwrites of existing bytes (header patches) fail: a full copy-on-write volume.
    no_patch: bool,
    keep_bytes: Option<u64>,
    removed: Vec<PathBuf>,
}

impl Inner {
    /// Count a mutating operation. `Err` once the process is dead; `Ok(true)` if this very
    /// operation is the one that kills it.
    fn step(&mut self) -> io::Result<bool> {
        if self.crashed {
            return Err(io::Error::other("the process is dead"));
        }
        self.ops += 1;
        if self.crash_at == Some(self.ops) {
            self.crashed = true;
            return Ok(true);
        }
        Ok(false)
    }

    fn is_full(&self, path: &Path) -> bool {
        self.full_for
            .as_deref()
            .is_some_and(|marker| path.to_string_lossy().contains(marker))
    }

    fn write(&mut self, path: &Path, offset: Option<u64>, buf: &[u8]) -> io::Result<()> {
        let dying = self.step()?;
        let marked = |marker: &Option<String>| {
            marker
                .as_deref()
                .is_some_and(|marker| path.to_string_lossy().contains(marker))
        };
        let refused = match offset {
            None => self.is_full(path) || marked(&self.no_append_for),
            Some(_) => self.no_patch,
        };
        if refused {
            return Err(io::Error::new(io::ErrorKind::StorageFull, "no space left on device"));
        }
        let keep = self.keep_bytes;
        let file = self
            .files
            .get_mut(path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "file is gone"))?;
        let buf = if dying { &buf[..buf.len() / 2] } else { buf };
        let at = offset.unwrap_or(file.len);
        let kept = (keep.unwrap_or(u64::MAX).saturating_sub(at)).min(buf.len() as u64) as usize;
        if kept > 0 {
            let start = at as usize;
            if file.data.len() < start + kept {
                file.data.resize(start + kept, 0);
            }
            file.data[start..start + kept].copy_from_slice(&buf[..kept]);
        }
        file.len = file.len.max(at + buf.len() as u64);
        if dying {
            return Err(io::Error::other("the process died during this write"));
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct MemFs {
    inner: Arc<Mutex<Inner>>,
}

struct MemHandle {
    inner: Arc<Mutex<Inner>>,
    path: PathBuf,
}

impl FsFile for MemHandle {
    fn append(&mut self, buf: &[u8]) -> io::Result<()> {
        self.inner.lock().unwrap().write(&self.path, None, buf)
    }

    fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<()> {
        self.inner.lock().unwrap().write(&self.path, Some(offset), buf)
    }

    fn sync_data(&mut self) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap();
        if inner.step()? {
            return Err(io::Error::other("the process died during this sync"));
        }
        if let Some(file) = inner.files.get_mut(&self.path) {
            file.synced = file.len;
        }
        Ok(())
    }
}

impl MemFs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep only the first `bytes` of every file's content; lengths stay exact. Lets a test
    /// "write" gigabytes.
    pub fn sparse(bytes: u64) -> Self {
        let fs = Self::default();
        fs.inner.lock().unwrap().keep_bytes = Some(bytes);
        fs
    }

    pub fn ops(&self) -> u64 {
        self.inner.lock().unwrap().ops
    }

    pub fn crash_at(&self, op: u64) {
        self.inner.lock().unwrap().crash_at = Some(op);
    }

    pub fn crashed(&self) -> bool {
        self.inner.lock().unwrap().crashed
    }

    /// The next process: the files are as the dead one left them.
    pub fn revive(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.crashed = false;
        inner.crash_at = None;
        inner.full_for = None;
    }

    /// The power goes: of every file only what was synced is left.
    pub fn cut_power(&self) {
        for file in self.inner.lock().unwrap().files.values_mut() {
            file.len = file.synced;
            file.data.truncate(file.synced as usize);
        }
    }

    /// Make appends and creates fail under paths containing `marker`; `None` frees the disk.
    pub fn set_full(&self, marker: Option<&str>) {
        self.inner.lock().unwrap().full_for = marker.map(str::to_string);
    }

    /// Make appends alone fail under paths containing `marker` (creating a file still works).
    pub fn fail_appends(&self, marker: Option<&str>) {
        self.inner.lock().unwrap().no_append_for = marker.map(str::to_string);
    }

    /// Make every overwrite of existing bytes fail, as on a full copy-on-write volume.
    pub fn fail_patches(&self, on: bool) {
        self.inner.lock().unwrap().no_patch = on;
    }

    pub fn bytes(&self, path: &Path) -> Vec<u8> {
        let inner = self.inner.lock().unwrap();
        let file = inner.files.get(path).unwrap_or_else(|| panic!("no file {}", path.display()));
        let mut bytes = file.data.clone();
        bytes.resize(file.len as usize, 0);
        bytes
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.inner.lock().unwrap().files.keys().cloned().collect()
    }

    pub fn removed(&self) -> Vec<PathBuf> {
        self.inner.lock().unwrap().removed.clone()
    }

    fn mutate<T>(&self, path: &Path, apply: impl FnOnce(&mut Inner) -> io::Result<T>) -> io::Result<T> {
        let mut inner = self.inner.lock().unwrap();
        if inner.step()? {
            return Err(io::Error::other(format!("the process died at {}", path.display())));
        }
        apply(&mut inner)
    }
}

impl Fs for MemFs {
    fn create_dir_all(&self, path: &Path) -> io::Result<()> {
        self.mutate(path, |inner| {
            for ancestor in path.ancestors() {
                inner.dirs.insert(ancestor.to_path_buf());
            }
            Ok(())
        })
    }

    fn create(&self, path: &Path) -> io::Result<Box<dyn FsFile>> {
        self.mutate(path, |inner| {
            if inner.is_full(path) {
                return Err(io::Error::new(io::ErrorKind::StorageFull, "no space left on device"));
            }
            if !path.parent().is_some_and(|parent| inner.dirs.contains(parent)) {
                return Err(io::Error::new(io::ErrorKind::NotFound, "no such directory"));
            }
            inner.files.insert(path.to_path_buf(), MemFile::default());
            Ok(())
        })?;
        Ok(Box::new(MemHandle {
            inner: self.inner.clone(),
            path: path.to_path_buf(),
        }))
    }

    fn open_existing(&self, path: &Path) -> io::Result<Box<dyn FsFile>> {
        let inner = self.inner.lock().unwrap();
        if inner.crashed {
            return Err(io::Error::other("the process is dead"));
        }
        if !inner.files.contains_key(path) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such file"));
        }
        Ok(Box::new(MemHandle {
            inner: self.inner.clone(),
            path: path.to_path_buf(),
        }))
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let len = self.len(path)?;
        self.read_at(path, 0, len as usize)
    }

    fn read_at(&self, path: &Path, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let inner = self.inner.lock().unwrap();
        let file = inner
            .files
            .get(path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))?;
        let end = (offset + len as u64).min(file.len);
        let mut out = vec![0u8; end.saturating_sub(offset) as usize];
        let stored_end = end.min(file.data.len() as u64);
        if offset < stored_end {
            let stored = &file.data[offset as usize..stored_end as usize];
            out[..stored.len()].copy_from_slice(stored);
        }
        Ok(out)
    }

    fn len(&self, path: &Path) -> io::Result<u64> {
        let inner = self.inner.lock().unwrap();
        inner
            .files
            .get(path)
            .map(|file| file.len)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))
    }

    fn exists(&self, path: &Path) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.files.contains_key(path) || inner.dirs.contains(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.mutate(from, |inner| {
            let file = inner
                .files
                .remove(from)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))?;
            inner.files.insert(to.to_path_buf(), file);
            Ok(())
        })
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.mutate(path, |inner| {
            inner
                .files
                .remove(path)
                .map(|_| inner.removed.push(path.to_path_buf()))
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))
        })
    }

    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        self.mutate(path, |inner| {
            let doomed: Vec<PathBuf> = inner.files.keys().filter(|file| file.starts_with(path)).cloned().collect();
            for file in doomed {
                inner.files.remove(&file);
                inner.removed.push(file);
            }
            inner.dirs.retain(|dir| !dir.starts_with(path));
            Ok(())
        })
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
        let inner = self.inner.lock().unwrap();
        if !inner.dirs.contains(path) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such directory"));
        }
        let child = |candidate: &PathBuf, is_dir: bool| {
            (candidate.parent() == Some(path)).then(|| DirEntryInfo {
                name: candidate.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                is_dir,
            })
        };
        Ok(inner
            .dirs
            .iter()
            .filter_map(|dir| child(dir, true))
            .chain(inner.files.keys().filter_map(|file| child(file, false)))
            .collect())
    }
}

pub struct FakeClock {
    ns: AtomicU64,
}

impl FakeClock {
    pub fn new() -> Self {
        Self { ns: AtomicU64::new(0) }
    }

    pub fn set(&self, ns: u64) {
        self.ns.store(ns, Ordering::SeqCst);
    }

    pub fn advance(&self, ns: u64) -> u64 {
        self.ns.fetch_add(ns, Ordering::SeqCst) + ns
    }

    pub fn now_ns(&self) -> u64 {
        self.ns.load(Ordering::SeqCst)
    }
}

impl Clock for FakeClock {
    fn now_ns(&self) -> u64 {
        FakeClock::now_ns(self)
    }

    fn wall(&self) -> DateTime<FixedOffset> {
        let start = DateTime::parse_from_rfc3339("2026-12-01T14:32:00+02:00").unwrap();
        start + chrono::Duration::nanoseconds(self.now_ns() as i64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixMode {
    Works,
    /// ffmpeg is missing or broken: every render fails.
    Fails,
    /// Only a real mix (two or more sources) fails.
    FailsToMerge,
    /// Renders a file half as long as it should be.
    Truncates,
}

/// Stands in for ffmpeg: writes a 16 kHz mono file as long as the longest (delayed) source.
pub struct FakeMixer {
    fs: Arc<dyn Fs>,
    pub mode: Mutex<MixMode>,
    pub calls: AtomicUsize,
    /// Runs in the middle of a render, where the app would be waiting for ffmpeg.
    pub during: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl FakeMixer {
    pub fn new(fs: Arc<dyn Fs>) -> Self {
        Self {
            fs,
            mode: Mutex::new(MixMode::Works),
            calls: AtomicUsize::new(0),
            during: Mutex::new(None),
        }
    }

    pub fn set(&self, mode: MixMode) {
        *self.mode.lock().unwrap() = mode;
    }
}

pub const MIXED_FORMAT: WavFormat = WavFormat {
    sample_rate: 16_000,
    channels: 1,
    sample_format: SampleFormat::I16,
};

impl Mixer for FakeMixer {
    fn render(&self, inputs: &[MixInput], out: &Path) -> Result<(), String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(hook) = self.during.lock().unwrap().as_ref() {
            hook();
        }
        let mode = *self.mode.lock().unwrap();
        if mode == MixMode::Fails || (mode == MixMode::FailsToMerge && inputs.len() > 1) {
            return Err("ffmpeg failed (exit status: 1): simulated".to_string());
        }
        let mut longest_ms = 0;
        for input in inputs {
            let mut ms = input.delay_ms;
            for segment in &input.segments {
                ms += wav::inspect(self.fs.as_ref(), segment)
                    .map_err(|error| format!("{}: {error}", segment.display()))?
                    .duration_ms();
            }
            longest_ms = longest_ms.max(ms);
        }
        if mode == MixMode::Truncates {
            longest_ms /= 2;
        }
        let data_len = (longest_ms * 16 * 2) as u32;
        let write = || -> io::Result<()> {
            let mut file = self.fs.create(out)?;
            file.append(&wav::header(&MIXED_FORMAT, data_len))?;
            let block = vec![0u8; 1 << 16];
            let mut left = data_len as usize;
            while left > 0 {
                let count = left.min(block.len());
                file.append(&block[..count])?;
                left -= count;
            }
            file.sync_data()
        };
        write().map_err(|error| error.to_string())
    }
}

#[derive(Default)]
pub struct EventLog {
    events: Mutex<Vec<Event>>,
}

impl Events for EventLog {
    fn emit(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
}

impl EventLog {
    pub fn take(&self) -> Vec<Event> {
        std::mem::take(&mut self.events.lock().unwrap())
    }
}

pub fn finishes(events: &[Event]) -> Vec<&FinishPayload> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Finish(payload) => Some(payload),
            _ => None,
        })
        .collect()
}

pub fn errors(events: &[Event]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Error { message, .. } => Some(message.as_str()),
            _ => None,
        })
        .collect()
}

pub fn root() -> PathBuf {
    PathBuf::from("/data/recordings")
}

/// An engine on fakes. `relaunch` gives the next process on the same disk.
pub struct World {
    pub fs: MemFs,
    pub clock: Arc<FakeClock>,
    pub mixer: Arc<FakeMixer>,
    pub log: Arc<EventLog>,
    pub engine: Arc<Engine>,
}

impl World {
    pub fn new() -> Self {
        Self::on(MemFs::new())
    }

    pub fn on(fs: MemFs) -> Self {
        Self::configured(fs, WriterConfig::default())
    }

    pub fn configured(fs: MemFs, cfg: WriterConfig) -> Self {
        let clock = Arc::new(FakeClock::new());
        let mixer = Arc::new(FakeMixer::new(Arc::new(fs.clone())));
        let log = Arc::new(EventLog::default());
        let mut engine = Engine::new(
            Arc::new(fs.clone()),
            clock.clone(),
            mixer.clone(),
            log.clone(),
            root(),
            "3.4.0-test".to_string(),
        );
        engine.cfg = cfg;
        let engine = Arc::new(engine);
        Self {
            fs,
            clock,
            mixer,
            log,
            engine,
        }
    }

    /// A new process on the same disk, at the same instant.
    pub fn relaunch(&self) -> Self {
        let next = Self::configured(self.fs.clone(), self.engine.cfg.clone());
        next.clock.set(self.clock.now_ns());
        next.mixer.set(*self.mixer.mode.lock().unwrap());
        next
    }
}

pub fn spec(role: Role, name: &str, sample_rate: u32, channels: u16, sample_format: SampleFormat) -> SourceSpec {
    SourceSpec {
        role,
        device_name: name.to_string(),
        device_id: format!("test:{name}"),
        format: WavFormat {
            sample_rate,
            channels,
            sample_format,
        },
        fill_gaps: true,
    }
}

pub fn mic() -> SourceSpec {
    spec(Role::Mic, "Test Microphone", 48_000, 1, SampleFormat::I16)
}

pub fn system() -> SourceSpec {
    spec(Role::System, "Test Speakers", 48_000, 2, SampleFormat::F32)
}

/// `frames` frames of a non-silent constant, so real audio is told from inserted silence.
pub fn tone(format: &WavFormat, frames: u64) -> Vec<u8> {
    let samples = (frames * u64::from(format.channels)) as usize;
    match format.sample_format {
        SampleFormat::I16 => 1000i16.to_le_bytes().repeat(samples),
        SampleFormat::F32 => 0.25f32.to_le_bytes().repeat(samples),
    }
}

/// Feed every source 10 ms chunks for `ms`, ticking every 50 ms, as the writer thread would.
pub fn feed(world: &World, writer: &mut SessionWriter, specs: &[SourceSpec], ms: u64) -> Vec<Warning> {
    let mut warnings = Vec::new();
    for step in 1..=ms / 10 {
        let now = world.clock.advance(10 * MS);
        for (index, source) in specs.iter().enumerate() {
            let chunk = tone(&source.format, u64::from(source.format.sample_rate) / 100);
            warnings.extend(writer.push(index, now, &chunk, 0.25));
        }
        if step % 5 == 0 {
            warnings.extend(writer.tick(now));
        }
    }
    warnings
}

/// Start a session and record `ms` of every source.
pub fn record(world: &World, specs: &[SourceSpec], ms: u64) -> (LiveInfo, SessionWriter) {
    world.engine.reserve().unwrap();
    let (info, mut writer) = world.engine.begin(None, false, specs).unwrap();
    feed(world, &mut writer, specs, ms);
    (info, writer)
}

/// Deterministic xorshift64*: the same seed is the same test, on every machine.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }

    pub fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}
