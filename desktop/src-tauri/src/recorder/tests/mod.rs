//! Recorder tests that need no audio hardware: simulated sources on a fake clock, a crash at
//! every write, random event sequences, and a real process killed mid-recording.

mod crash;
mod faults;
mod golden;
mod kill;
mod lifecycle;
#[cfg(target_os = "linux")]
mod linux_live;
#[cfg(target_os = "linux")]
mod linux_pause;
mod mic_fallback;
mod model;
mod pause;
mod pause_session;
mod pause_streams;
mod sim;
mod support;
