use crate::config::STORE_FILENAME;
use crate::error::{CommandResult, LogError};
use eyre::{eyre, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::Manager;
use tauri_plugin_store::{Store, StoreExt};

pub use super::config_file::{open_store, recover_config_file, save_store, start_autosave};

/// Config key holding the base URL of the running local API. Must match `CONFIG_KEYS.apiBaseUrl`.
pub const API_BASE_URL_KEY: &str = "api.baseUrl";

/// Config key for the CPU backend build the engine should use. Must match `CONFIG_KEYS.cpuVariant`.
pub const CPU_VARIANT_KEY: &str = "server.cpuVariant";

/// Config key for a lower CPU build the app moved to by itself: `{version, from, to}`. Must match
/// `CONFIG_KEYS.cpuVariantFallback`.
pub const CPU_VARIANT_FALLBACK_KEY: &str = "server.cpuVariantFallback";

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

    /// The builds to try, in order, after the engine died on this one.
    pub fn lower(self) -> &'static [Self] {
        match self {
            Self::Auto | Self::Avx2 => &[Self::Baseline, Self::Sse],
            Self::Baseline => &[Self::Sse],
            Self::Sse => &[],
        }
    }
}

/// A lower CPU build the app chose after the engine kept dying. The lower builds are many times
/// slower and the next version may fix the crash, so it holds only for the version that saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CpuVariantFallback {
    version: String,
    /// What was configured before, to go back to.
    from: String,
    to: String,
}

impl CpuVariantFallback {
    /// A second step down in the same version still goes back to what the user had.
    fn new(previous: Option<Self>, version: &str, asked: CpuVariant, worked: CpuVariant) -> Self {
        let from = previous
            .filter(|previous| previous.to == asked.as_str())
            .map_or_else(|| asked.as_str().to_string(), |previous| previous.from);
        Self {
            version: version.to_string(),
            from,
            to: worked.as_str().to_string(),
        }
    }

    /// The build to go back to, once another version runs. A build picked since then stays.
    fn expired(&self, version: &str, configured: CpuVariant) -> Option<CpuVariant> {
        (self.version != version).then(|| {
            if self.to == configured.as_str() {
                CpuVariant::parse(&self.from)
            } else {
                configured
            }
        })
    }
}

fn stored_fallback<R: tauri::Runtime>(store: &Store<R>) -> Option<CpuVariantFallback> {
    store
        .get(CPU_VARIANT_FALLBACK_KEY)
        .and_then(|value| serde_json::from_value(value).ok())
}

/// The CPU build to run, from `app_config.json`; `Auto` when unset or unreadable. Undoes a fallback
/// that an earlier version of the app made.
pub fn cpu_variant(app_handle: &tauri::AppHandle) -> CpuVariant {
    let Ok(store) = app_handle.store(STORE_FILENAME) else {
        return CpuVariant::Auto;
    };
    let configured = store
        .get(CPU_VARIANT_KEY)
        .and_then(|value| value.as_str().map(CpuVariant::parse))
        .unwrap_or(CpuVariant::Auto);
    let version = app_handle.package_info().version.to_string();
    let Some(variant) = stored_fallback(&store).and_then(|fallback| fallback.expired(&version, configured)) else {
        return configured;
    };
    tracing::info!("trying CPU build {} again: the app was updated", variant.as_str());
    store.set(CPU_VARIANT_KEY, variant.as_str());
    store.delete(CPU_VARIANT_FALLBACK_KEY);
    save_store(app_handle).log_error();
    variant
}

/// Persist a fallback from `asked` to `worked`, so it shows in Settings and holds for this version.
pub fn keep_cpu_variant_fallback(app_handle: &tauri::AppHandle, asked: CpuVariant, worked: CpuVariant) -> Result<()> {
    let store = app_handle.store(STORE_FILENAME).map_err(|e| eyre!("{:?}", e))?;
    let version = app_handle.package_info().version.to_string();
    let fallback = CpuVariantFallback::new(stored_fallback(&store), &version, asked, worked);
    store.set(CPU_VARIANT_FALLBACK_KEY, serde_json::to_value(fallback)?);
    store.set(CPU_VARIANT_KEY, worked.as_str());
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

#[cfg(test)]
mod tests {
    use super::*;
    use CpuVariant::{Auto, Baseline, Sse};

    #[test]
    fn a_cpu_fallback_ends_with_the_version_that_made_it() {
        let fallback = CpuVariantFallback::new(None, "3.5.0", Auto, Baseline);
        assert_eq!(fallback.expired("3.5.0", Baseline), None);
        assert_eq!(fallback.expired("3.5.1", Baseline), Some(Auto));
        assert_eq!(fallback.expired("3.5.1", Sse), Some(Sse), "picked by the user since");
    }

    #[test]
    fn a_second_step_down_goes_back_to_the_first_choice() {
        let first = CpuVariantFallback::new(None, "3.5.0", Auto, Baseline);
        let second = CpuVariantFallback::new(Some(first.clone()), "3.5.0", Baseline, Sse);
        assert_eq!(second.expired("3.5.1", Sse), Some(Auto));
        // An old fallback the user has since overruled says nothing about this one.
        let unrelated = CpuVariantFallback::new(Some(first), "3.5.0", Auto, Sse);
        assert_eq!(unrelated.from, "auto");
    }
}
