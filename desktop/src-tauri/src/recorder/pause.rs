//! The recording clock: real time with the pauses taken out. Pure; no audio, no files, no I/O.
//!
//! A pause never stops a stream. The devices keep delivering, and what was captured between
//! Pause and Resume is thrown away before it reaches a writer. Every source is cut at the same
//! two instants, by the time its samples were captured rather than the time they arrived, and
//! the writers are only ever given the recording clock. To them a pause never happened: there is
//! no gap to fill with silence, and the sources stay as aligned as they were.

use super::wav::WavFormat;
use std::ops::Range;

/// Recording resumes this long after Resume was pressed. A device reports its own latency too
/// low at times (Bluetooth), which makes its samples look newer than they are: without this, the
/// last moments of the pause would pass for the first ones after it.
pub const RESUME_GUARD_NS: u64 = 60_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pause {
    from_ns: u64,
    /// `None` while it lasts.
    to_ns: Option<u64>,
    /// Real time that all earlier pauses took out.
    before_ns: u64,
}

impl Pause {
    fn end_ns(&self) -> u64 {
        self.to_ns.unwrap_or(u64::MAX)
    }
}

/// Every pause of one session, in order, never overlapping. All instants are on the process
/// clock (`Clock::now_ns`).
#[derive(Debug, Clone, Default)]
pub struct PauseClock {
    started_ns: u64,
    pauses: Vec<Pause>,
}

impl PauseClock {
    pub fn new(started_ns: u64) -> Self {
        Self {
            started_ns,
            pauses: Vec::new(),
        }
    }

    /// False, and nothing changes, when it is paused already.
    pub fn pause(&mut self, now_ns: u64) -> bool {
        let Some(last) = self.pauses.last_mut() else {
            self.pauses.push(Pause {
                from_ns: now_ns.max(self.started_ns),
                to_ns: None,
                before_ns: 0,
            });
            return true;
        };
        let Some(to_ns) = last.to_ns else { return false };
        if now_ns <= to_ns {
            // Before the last resume took effect: that pause simply goes on.
            last.to_ns = None;
        } else {
            let before_ns = last.before_ns + (to_ns - last.from_ns);
            self.pauses.push(Pause {
                from_ns: now_ns,
                to_ns: None,
                before_ns,
            });
        }
        true
    }

    /// False, and nothing changes, when it is not paused.
    pub fn resume(&mut self, now_ns: u64) -> bool {
        match self.pauses.last_mut() {
            Some(last) if last.to_ns.is_none() => {
                last.to_ns = Some(now_ns.max(last.from_ns) + RESUME_GUARD_NS);
                true
            }
            _ => false,
        }
    }

    /// Pause has not been pressed in this recording.
    pub fn is_untouched(&self) -> bool {
        self.pauses.is_empty()
    }

    /// When the pause that is going on began; `None` while recording.
    pub fn paused_since(&self) -> Option<u64> {
        self.pauses
            .last()
            .filter(|last| last.to_ns.is_none())
            .map(|last| last.from_ns)
    }

    /// How long the pause that is going on has lasted; `None` while recording.
    pub fn paused_ms(&self, now_ns: u64) -> Option<u64> {
        self.paused_since().map(|since| now_ns.saturating_sub(since) / 1_000_000)
    }

    pub fn is_paused(&self) -> bool {
        self.paused_since().is_some()
    }

    /// The recording clock at a real instant: it runs with real time, stands still during a
    /// pause, and goes on from there. Without a pause it is real time itself.
    pub fn recorded(&self, at_ns: u64) -> u64 {
        let after = self.pauses.partition_point(|pause| pause.from_ns <= at_ns);
        match after.checked_sub(1).map(|index| self.pauses[index]) {
            None => at_ns,
            Some(pause) => {
                let inside = at_ns.min(pause.end_ns()) - pause.from_ns;
                at_ns - pause.before_ns - inside
            }
        }
    }

    /// How long has been recorded so far.
    pub fn elapsed_ns(&self, at_ns: u64) -> u64 {
        self.recorded(at_ns).saturating_sub(self.started_ns)
    }

    /// Which of `frames` frames, the first captured at `start_ns`, belong to the recording.
    /// Neighbouring buffers of one stream never both claim or both lose a frame at a cut.
    pub fn kept(&self, start_ns: u64, frames: u64, format: &WavFormat) -> Vec<Range<u64>> {
        let index_at = |at_ns: u64| {
            let after = u128::from(at_ns.saturating_sub(start_ns)) * u128::from(format.sample_rate);
            after.div_ceil(1_000_000_000).min(u128::from(frames)) as u64
        };
        let mut kept = Vec::new();
        let mut next = 0;
        let first = self.pauses.partition_point(|pause| pause.end_ns() <= start_ns);
        for pause in &self.pauses[first..] {
            let cut = index_at(pause.from_ns);
            if cut > next {
                kept.push(next..cut);
            }
            next = next.max(index_at(pause.end_ns()));
            if next >= frames || cut >= frames {
                next = frames;
                break;
            }
        }
        if next < frames {
            kept.push(next..frames);
        }
        kept
    }
}
