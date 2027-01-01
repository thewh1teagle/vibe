// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analytics;
mod cli;
mod cmd;
mod config;
mod config_watcher;
mod crash;
mod diagnostics;
mod dictation_indicator;
mod disk_space;
#[cfg(all(feature = "e2e", target_os = "macos"))]
mod e2e_background;
mod error;
mod ffmpeg;
#[cfg(test)]
mod fs_scope_tests;
mod handoff;
mod keepawake;
mod logging;
mod meeting_prompt;
mod opened;
mod recorder;
mod recording_indicator;
mod server;
mod setup;
mod startup_cleanup;
mod transcript;
mod tray;
mod updater;

#[cfg(target_os = "macos")]
mod app_menu;
#[cfg(target_os = "macos")]
mod dock;
#[cfg(target_os = "macos")]
mod system_audio;

#[cfg(windows)]
mod custom_protocol;

// Compiled for tests everywhere, so its logic is checked on the machines that build it.
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod linux_graphics;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod linux_media;

use eyre::Result;
use tauri::Manager;
use tauri_plugin_window_state::StateFlags;

use error::LogError;

/// Guards the clean-exit event: `ExitRequested` and `Exit` both fire on a quit.
static EXIT_REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[tokio::main]
async fn main() -> Result<()> {
    // Attach console in Windows:
    #[cfg(all(windows, not(debug_assertions)))]
    cli::attach_console();

    // Before any window: WebKit's processes inherit the environment they are spawned with.
    #[cfg(target_os = "linux")]
    {
        linux_graphics::avoid_nvidia_wayland_crash();
        linux_media::enable_asset_playback();
    }

    #[allow(unused_mut)]
    let mut builder = tauri::Builder::default()
        .manage(tray::TrayState::default())
        .manage(keepawake::KeepAwake::new())
        .manage(updater::Updater::default())
        .manage(opened::Opened::default())
        .manage(tokio::sync::Mutex::<Option<handoff::HandoffState>>::new(None))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            tracing::debug!("{}, {argv:?}, {cwd}", app.package_info().name);
            tray::show_main_window(app);
            let args: Vec<String> = argv.into_iter().skip(1).collect();
            if !cli::is_cli_args(args.clone()) {
                opened::add(app, args, std::path::Path::new(&cwd));
            }
        }))
        .setup(|app| {
            // Before `setup`: it reports what the updater finds at launch (`update_applied`,
            // `update_failed`), and an event tracked before the client exists is dropped. `init`
            // needs only the package version and a handle.
            analytics::init(app);
            setup::setup(app)?;
            if !cli::is_cli_detected() {
                analytics::track_event(app, analytics::events::APP_STARTED);
            }

            Ok(())
        })
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(!StateFlags::VISIBLE)
                // The floating windows have one size and are placed each time they are shown.
                .with_denylist(&["meeting-prompt", "dictation-indicator", "recording-indicator"])
                .build(),
        )
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::default().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![cli::AUTOSTART_ARG]),
        ));

    #[cfg(target_os = "macos")]
    {
        builder = builder
            .plugin(tauri_nspanel::init())
            .menu(app_menu::build)
            .on_menu_event(app_menu::on_event);
    }

    // Test builds only (`--features e2e`): a WebDriver server inside the app. Not compiled otherwise.
    #[cfg(feature = "e2e")]
    {
        builder = builder.plugin(tauri_plugin_wdio_webdriver::init());
    }
    #[cfg(all(feature = "e2e", target_os = "macos"))]
    {
        builder = builder.plugin(e2e_background::init());
    }

    let app = builder
        .invoke_handler(tauri::generate_handler![
            cmd::handoff_cmd::handoff_status,
            cmd::handoff_cmd::handoff_start,
            cmd::handoff_cmd::handoff_stop,
            cmd::handoff_cmd::handoff_regenerate_token,
            cmd::handoff_cmd::handoff_revoke_device,
            cmd::handoff_cmd::handoff_revoke_all,
            cmd::keepawake_cmd::keepawake_start,
            cmd::keepawake_cmd::keepawake_stop,
            cmd::app::get_cargo_features,
            cmd::config_file::write_config_atomically,
            cmd::config_file::save_app_config,
            cmd::config::get_config_path,
            cmd::skill::install_agent_skill,
            cmd::skill::get_agent_paths,
            tray::set_tray,
            #[cfg(target_os = "macos")]
            app_menu::set_settings_menu,
            cmd::transcribe::transcribe,
            cmd::files::glob_files,
            cmd::files::is_folder_available,
            cmd::files::missing_files,
            cmd::files::pick_media_paths,
            cmd::download::download_model,
            cmd::download::check_model_files,
            cmd::download::cleanup_partial_downloads,
            cmd::server_cmd::load_model,
            cmd::server_cmd::engine_status,
            cmd::server_cmd::get_gpu_devices,
            cmd::server_cmd::get_model_metadata,
            cmd::server_cmd::get_api_base_url,
            cmd::server_cmd::start_api_server,
            cmd::server_cmd::stop_api_server,
            cmd::app::track_analytics_event,
            cmd::app::get_commit_hash,
            cmd::app::is_avx2_enabled,
            cmd::app::is_rosetta,
            cmd::app::is_online,
            cmd::files::get_path_dst,
            cmd::app::get_logs,
            cmd::files::open_path,
            cmd::files::get_save_path,
            opened::take_opened,
            cmd::files::get_default_projects_path,
            cmd::audio::get_audio_devices,
            cmd::audio::start_record,
            recorder::stop_recording,
            recorder::pause_recording,
            recorder::resume_recording,
            recorder::recording_state,
            recorder::complete_recording,
            recorder::list_interrupted_recordings,
            recorder::recover_recording,
            recorder::discard_recording,
            recording_indicator::hide_recording_indicator,
            cmd::app::get_models_folder,
            cmd::app::get_logs_folder,
            cmd::app::show_log_path,
            cmd::app::show_temp_path,
            cmd::files::get_ffmpeg_path,
            cmd::fonts::find_system_font,
            cmd::js_runtime::prepare_js_runtime,
            cmd::ytdlp::download_audio,
            cmd::ytdlp::download_ytdlp,
            cmd::ytdlp::get_temp_path,
            cmd::ytdlp::get_latest_ytdlp_version,
            cmd::app::is_crashed_recently,
            cmd::app::rename_crash_file,
            cmd::app::type_text,
            cmd::permissions::request_system_audio_permission,
            cmd::permissions::open_system_audio_settings,
            cmd::permissions::get_system_audio_permission_status,
            cmd::permissions::get_microphone_permission_status,
            cmd::permissions::request_microphone_permission,
            cmd::permissions::open_microphone_settings,
            cmd::permissions::get_screen_recording_permission_status,
            cmd::permissions::request_screen_recording_permission,
            cmd::permissions::open_screen_recording_settings,
            dictation_indicator::get_dictation_indicator_enabled,
            dictation_indicator::set_dictation_indicator_enabled,
            dictation_indicator::show_dictation_indicator,
            dictation_indicator::get_dictation_indicator_state,
            dictation_indicator::dictation_indicator_ready,
            dictation_indicator::hide_dictation_indicator,
            meeting_prompt::get_meeting_detection_enabled,
            meeting_prompt::set_meeting_detection_enabled,
            meeting_prompt::get_meeting_prompt_state,
            meeting_prompt::dismiss_meeting_prompt,
            meeting_prompt::meeting_prompt_ready,
            updater::update_state,
            updater::update_check_now,
            updater::update_install_now,
            updater::update_take_notice,
            updater::update_remind_later,
            #[cfg(feature = "e2e")]
            updater::update_simulate_relaunch,
            #[cfg(feature = "e2e")]
            updater::update_simulate_state
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    #[cfg(all(feature = "e2e", target_os = "macos"))]
    let app = {
        let mut app = app;
        e2e_background::forbid_activation(&mut app);
        app
    };

    app.run(|app, event| match event {
        // Clicking the dock icon while the window is hidden in the tray has to bring it back;
        // macOS reports the click here rather than as a window event.
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { has_visible_windows, .. } => {
            if !has_visible_windows {
                tray::show_main_window(app);
            }
        }
        // macOS hands over files and links as an event, never as arguments.
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Opened { urls } => {
            tray::show_main_window(app);
            opened::add(app, urls.iter().map(ToString::to_string), std::path::Path::new("/"));
        }
        tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit => on_exit(app),
        _ => {}
    });
    Ok(())
}

/// The one place the app goes through on its way out, however the exit was asked for: the last
/// window closing, the tray's Quit (`app.exit(0)`), the restart of an update. `ExitRequested` and
/// `Exit` both fire on a quit, so everything that must happen once is behind `EXIT_REPORTED`.
/// Nothing here prevents the exit.
fn on_exit(app: &tauri::AppHandle) {
    if !EXIT_REPORTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        // First, and once: a recording in progress is finalized on disk and left recoverable
        // before anything below can take time or the process goes away.
        recorder::flush_on_exit(app);

        analytics::track_unfinished_transcriptions(app);
        if !cli::is_cli_detected() {
            analytics::track_event_handle(app, analytics::events::APP_EXITED);
        }
        // Bounded: a slow or unreachable ingest host must not hold up quitting.
        analytics::flush_events_bounded(std::time::Duration::from_secs(2));
    }
    // A base URL left in the config file would point an agent at a dead port.
    cmd::config::set_api_base_url(app, None).log_error();
    let mutex = app.state::<tokio::sync::Mutex<setup::ServerState>>();
    if let Ok(mut guard) = mutex.try_lock() {
        if let Some(ref mut process) = guard.process {
            process.kill();
        }
    };
    // Drop the handoff router so the iroh endpoint closes cleanly.
    let handoff = app.state::<tokio::sync::Mutex<Option<handoff::HandoffState>>>();
    if let Ok(mut guard) = handoff.try_lock() {
        guard.take();
    };
}
