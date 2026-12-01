use crate::config::STORE_FILENAME;
use crate::error::CommandResult;
use eyre::{eyre, Result};
use std::path::PathBuf;
use tauri::Manager;
use tauri_plugin_store::StoreExt;

pub use super::config_file::{open_store, recover_config_file, save_store, start_autosave};

/// Config key holding the base URL of the running local API. Must match `CONFIG_KEYS.apiBaseUrl`.
pub const API_BASE_URL_KEY: &str = "api.baseUrl";

/// Config key for the CPU backend build the engine should use. Must match `CONFIG_KEYS.cpuVariant`.
pub const CPU_VARIANT_KEY: &str = "server.cpuVariant";

/// Which build of the engine's CPU backend to run.
///
/// `Auto` lets the engine decide from CPUID. `Baseline` (AVX) is for a machine that advertises
/// AVX2 it cannot execute, which happens on a Hackintosh with spoofed CPUID (#1499): the
/// engine then dies with an illegal instruction while loading the model. `Sse` is the build
/// with AVX off, which `Auto` already picks on a CPU that reports no AVX (#1731).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuVariant {
    Auto,
    Avx2,
    Baseline,
    Sse,
}

impl CpuVariant {
    fn parse(value: &str) -> Self {
        match value {
            "avx2" => Self::Avx2,
            "baseline" => Self::Baseline,
            "sse" => Self::Sse,
            _ => Self::Auto,
        }
    }

    /// The value the engine reads from `VIBE_SERVER_CPU_VARIANT`; `None` leaves detection alone.
    pub fn env_value(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Avx2 => Some("avx2"),
            Self::Baseline => Some("baseline"),
            Self::Sse => Some("sse"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Avx2 => "avx2",
            Self::Baseline => "baseline",
            Self::Sse => "sse",
        }
    }

    /// The builds to try, in order, after this one died with an illegal instruction.
    pub fn lower(self) -> &'static [Self] {
        match self {
            Self::Auto | Self::Avx2 => &[Self::Baseline, Self::Sse],
            Self::Baseline => &[Self::Sse],
            Self::Sse => &[],
        }
    }
}

/// The user's CPU build choice from `app_config.json`; `Auto` when unset or unreadable.
pub fn cpu_variant(app_handle: &tauri::AppHandle) -> CpuVariant {
    app_handle
        .store(STORE_FILENAME)
        .ok()
        .and_then(|store| store.get(CPU_VARIANT_KEY))
        .and_then(|value| value.as_str().map(CpuVariant::parse))
        .unwrap_or(CpuVariant::Auto)
}

/// Persist the CPU build choice, so a fallback the app made on its own shows in Settings and holds.
pub fn set_cpu_variant(app_handle: &tauri::AppHandle, variant: CpuVariant) -> Result<()> {
    let store = app_handle.store(STORE_FILENAME).map_err(|e| eyre!("{:?}", e))?;
    store.set(CPU_VARIANT_KEY, serde_json::Value::String(variant.as_str().to_string()));
    save_store(app_handle)
}

/// Absolute path of `app_config.json`, so the UI (and agents told where to look) can find it.
#[tauri::command]
pub fn get_config_path(app_handle: tauri::AppHandle) -> CommandResult<PathBuf> {
    Ok(app_handle.path().app_config_dir()?.join(STORE_FILENAME))
}

/// Publish (or clear) the local API's base URL in the config file.
///
/// The port is picked per run and lives in memory only, so an agent outside the app has no way to
/// find it. Writing it where the skill already points solves that; clearing it on stop and on exit
/// keeps a dead port from outliving the server it belonged to.
pub fn set_api_base_url(app_handle: &tauri::AppHandle, base_url: Option<&str>) -> Result<()> {
    let store = app_handle.store(STORE_FILENAME).map_err(|e| eyre!("{:?}", e))?;
    match base_url {
        Some(url) => store.set(API_BASE_URL_KEY, serde_json::Value::String(url.to_string())),
        None => {
            store.delete(API_BASE_URL_KEY);
        }
    }
    save_store(app_handle)
}
