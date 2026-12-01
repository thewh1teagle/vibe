//! Recorder tests that need no audio hardware: simulated sources on a fake clock, a crash at
//! every write, random event sequences, and a real process killed mid-recording.

mod crash;
mod kill;
mod lifecycle;
mod model;
mod sim;
mod support;
