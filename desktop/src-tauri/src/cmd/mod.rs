use serde::Serialize;
pub mod app;
pub mod audio;
pub mod config;
pub mod config_file;
pub mod config_migration;
pub mod download;
mod download_transfer;
pub mod files;
pub mod fonts;
pub mod handoff_cmd;
pub mod js_runtime;
pub mod keepawake_cmd;
pub mod model_paths;
pub mod permissions;
mod process_tree;
mod resume;
pub mod server_cmd;
pub mod skill;
pub mod transcribe;
pub mod ui;
pub mod ytdlp;

pub use transcribe::TranscribeOptions;

/// Structured error response for Tauri commands
#[derive(Debug, Serialize, Clone)]
pub struct CommandError {
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl From<eyre::Error> for CommandError {
    fn from(err: eyre::Error) -> Self {
        CommandError {
            code: "internal_error".to_string(),
            message: err.to_string(),
        }
    }
}
