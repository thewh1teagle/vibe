pub const LOG_FILENAME_PREFIX: &str = "log";
pub const LOG_FILENAME_SUFFIX: &str = ".txt";
/// `meeting_detect` is its own crate: `vibe=` alone drops its lines, warnings included.
pub const DEFAULT_LOG_DIRECTIVE: &str = "vibe=DEBUG,meeting_detect=DEBUG";
/// Open the store with `cmd::config::config_store`, never by this bare name: see `config_path` there.
pub const STORE_FILENAME: &str = "app_config.json";
pub const DOCUMENTS_SUBFOLDER: &str = "Vibe";
