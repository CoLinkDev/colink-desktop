#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::time::Duration;

mod api;
mod auth;
mod castboard_ipc;
mod castboard_plugins;
mod commands;
mod control;
mod crypto;
mod dev_log;
mod developer;
mod device_cache;
mod device_presence;
mod error;
#[cfg(windows)]
mod gsmtc_service;
#[cfg(target_os = "macos")]
mod macos_media;
#[cfg(target_os = "macos")]
mod macos_menu;
mod i18n;
mod models;
mod music;
mod network;
mod notes;
mod protocol;
mod runtime;
mod runtime_events;
mod sysinfo;
mod service;
mod shell;
mod state;
mod store;
mod sync;
mod system_control;
mod tray_indicator;

use commands::{
    bootstrap_app, cancel_transfer, check_update, clear_saved_login, clear_transfers,
    castboard_event, delete_castboard_plugin, delete_device, forget_lan_trust,
    get_castboard_plugin_config, get_castboard_status, get_music_providers, get_saved_login,
    get_settings, handle_castboard_window_event, list_available_music_providers,
    create_pair_string, import_castboard_plugin, list_castboard_monitors,
    list_castboard_plugins, list_devices, list_lan_pairing_candidates,
    refresh_devices,
    list_remote_filesystem, list_remote_filesystem_downloads, list_remote_filesystem_uploads, list_remote_filesystem_roots, login, logout,
    install_tauri_update, open_castboard_on_monitor, open_received_file, open_update_download,
    pending_file_offers,
    pick_castboard_plugin, pick_download_directory, pick_files, pick_folders, register_account, respond_file_offer,
    respond_lan_pairing, reveal_received_file, rotate_device_key, save_saved_login, send_files,
    send_text, start_lan_pairing, stop_castboard, update_device_name, update_music_providers,
    update_castboard_plugin_config, update_settings, toggle_castboard_plugin,
    download_remote_filesystem_file, upload_remote_filesystem_file,
    get_remote_terminal_support, open_terminal, write_terminal, resize_terminal, close_terminal,
    get_remote_camera_support, get_remote_camera_transport_hint, list_remote_cameras, open_remote_camera, send_camera_alive,
    close_remote_camera, configure_remote_camera,
    get_pending_share_files, parse_send_args, SYSTEM_SHARE_FILES_EVENT,
    disconnect_developer_transport, clear_traffic_events, export_traffic_events, get_developer_snapshot, list_traffic_events, open_log_folder, reset_developer_overrides, update_developer_faults, update_developer_routes,
    notes_list, notes_get, notes_upsert, notes_delete, notes_new_id,
    notes_tags_list, notes_tags_create, notes_tags_rename, notes_tags_delete,
    notes_attachments_stage, notes_attachments_list, notes_attachments_delete,
    notes_attachments_resolve_path, notes_attachments_open,
    notes_sync, notes_resolve_conflict, notes_storage,
};
use state::AppState;
use tauri::{Manager, WindowEvent};
use tauri::Emitter;

fn forward_share_files<R: tauri::Runtime>(app: &tauri::AppHandle<R>, paths: Vec<String>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for attempt in 0..100 {
            if let Some(state) = app.try_state::<AppState>() {
                tracing::debug!(attempt, paths = ?paths, "forwarding files from a secondary instance");
                state.queue_share_files(paths.iter().cloned());
                let _ = app.emit(SYSTEM_SHARE_FILES_EVENT, ());
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tracing::warn!(path_count = paths.len(), "timed out waiting for application state while forwarding files");
    });
}

fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();

    let builder = tauri::Builder::default()
        .register_uri_scheme_protocol("colink-plugin", |context, request| {
            castboard_plugins::protocol_response(context, request)
        })
        .plugin(tauri_plugin_notification::init());

    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
        tracing::debug!(args = ?args, cwd = %_cwd, "received single-instance invocation");
        let _ = shell::show_main_window(app, None);
        let Some(paths) = parse_send_args(&args) else {
            tracing::warn!(arg_count = args.len(), "single-instance invocation did not contain send arguments");
            return;
        };
        tracing::debug!(paths = ?paths, "parsed files from a single-instance invocation");
        forward_share_files(app, paths);
    }));

    #[cfg(target_os = "windows")]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());

    builder
        .setup(|app| {
            let tracing_guard = dev_log::initialize(app.handle())?;
            app.manage(tracing_guard);
            let state = AppState::initialize(app.handle())?;
            let startup_args = std::env::args().collect::<Vec<_>>();
            let startup_share_files = parse_send_args(&startup_args);
            tracing::debug!(args = ?startup_args, paths = ?startup_share_files, "application startup arguments");
            if let Some(paths) = startup_share_files.as_ref() {
                state.queue_share_files(paths.iter().cloned());
            }
            let settings = state.database.load_settings()?.unwrap_or_else(|| {
                panic!("application settings should exist after initialization")
            });
            app.manage(state);
            if let Err(error) = app
                .state::<AppState>()
                .control
                .apply(app.handle(), control::ControlConfig::from(&settings))
            {
                tracing::warn!(%error, "failed to apply the command-line control setting");
            }
            if let Err(error) = shell::apply_auto_start(settings.auto_start) {
                tracing::warn!(%error, "failed to apply the auto-start setting");
            }
            shell::apply_context_menu(true, &settings.language)?;
            let shell_state = shell::initialize(app.handle(), &settings)?;
            app.manage(shell_state);
            shell::refresh_tray(app.handle())?;
            #[cfg(target_os = "macos")]
            if let Err(error) = macos_menu::apply(app.handle(), &settings.language) {
                tracing::warn!(%error, "failed to build the macOS menu bar");
            }
            if startup_share_files.is_some() {
                shell::show_main_window(app.handle(), None)?;
            }
            Ok(())
        })
        .on_menu_event(|app, event| {
            let _ = shell::handle_menu_event(app, event.id().0.as_ref());
        })
        .on_window_event(|window, event| {
            if window.label() == "castboard" {
                let app = window.app_handle();
                let state = app.state::<AppState>();
                handle_castboard_window_event(app, &state, event);
                return;
            }
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::ThemeChanged(_) = event {
                let _ = shell::refresh_tray(window.app_handle());
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                let shell_state = window.app_handle().state::<shell::ShellState>();
                if shell_state.should_allow_exit() {
                    return;
                }
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap_app,
            login,
            register_account,
            logout,
            get_saved_login,
            save_saved_login,
            clear_saved_login,
            list_devices,
            refresh_devices,
            update_device_name,
            delete_device,
            forget_lan_trust,
            rotate_device_key,
            list_lan_pairing_candidates,
            create_pair_string,
            list_remote_filesystem_roots,
            list_remote_filesystem,
            list_remote_filesystem_downloads,
            list_remote_filesystem_uploads,
            download_remote_filesystem_file,
            upload_remote_filesystem_file,
            start_lan_pairing,
            respond_lan_pairing,
            get_settings,
            update_settings,
            disconnect_developer_transport,
            get_developer_snapshot,
            update_developer_routes,
            update_developer_faults,
            reset_developer_overrides,
            open_log_folder,
            list_traffic_events,
            clear_traffic_events,
            export_traffic_events,
            get_music_providers,
            update_music_providers,
            list_available_music_providers,
            list_castboard_monitors,
            get_castboard_status,
            open_castboard_on_monitor,
            stop_castboard,
            castboard_event,
            list_castboard_plugins,
            get_castboard_plugin_config,
            update_castboard_plugin_config,
            pick_castboard_plugin,
            import_castboard_plugin,
            toggle_castboard_plugin,
            delete_castboard_plugin,
            check_update,
            open_update_download,
            install_tauri_update,
            pick_download_directory,
            send_text,
            pick_files,
            pick_folders,
            send_files,
            cancel_transfer,
            open_received_file,
            reveal_received_file,
            pending_file_offers,
            respond_file_offer,
            clear_transfers,
            get_remote_terminal_support,
            open_terminal,
            write_terminal,
            resize_terminal,
            close_terminal,
            get_remote_camera_support,
            get_remote_camera_transport_hint,
            list_remote_cameras,
            open_remote_camera,
            configure_remote_camera,
            send_camera_alive,
            close_remote_camera,
            get_pending_share_files,
            notes_list,
            notes_get,
            notes_upsert,
            notes_delete,
            notes_new_id,
            notes_tags_list,
            notes_tags_create,
            notes_tags_rename,
            notes_tags_delete,
            notes_attachments_stage,
            notes_attachments_list,
            notes_attachments_delete,
            notes_attachments_resolve_path,
            notes_attachments_open,
            notes_sync,
            notes_resolve_conflict,
            notes_storage,
            control::control_confirm_respond,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build CoLink desktop")
        .run(|app, event| match event {
            // Quitting from the macOS app menu (Cmd+Q) or the Dock bypasses the tray quit item.
            tauri::RunEvent::Exit => shell::shutdown_services(app),
            // Files opened from Finder ("Open With" or dropped on the Dock icon).
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Opened { urls } => {
                let paths = urls
                    .iter()
                    .filter_map(|url| url.to_file_path().ok())
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                tracing::debug!(paths = ?paths, "received files opened from Finder");
                if !paths.is_empty() {
                    let _ = shell::show_main_window(app, None);
                    forward_share_files(app, paths);
                }
            }
            // Clicking the Dock icon brings back the main window, even while a full-screen
            // CastBoard window keeps the app "visible".
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                let _ = shell::show_main_window(app, None);
            }
            _ => {}
        })
}

#[cfg(test)]
mod command_permission_tests {
    #[test]
    fn every_invoke_handler_command_is_allowed_by_a_permission() {
        let main = include_str!("main.rs");
        let start = main.find("generate_handler![").expect("handler list") + "generate_handler![".len();
        let end = start + main[start..].find(']').expect("handler list end");
        let permissions = [
            include_str!("../permissions/main.toml"),
            include_str!("../permissions/castboard.toml"),
        ]
        .concat();
        let missing: Vec<&str> = main[start..end]
            .split(',')
            .map(|name| name.trim().rsplit("::").next().unwrap_or_default())
            .filter(|name| !name.is_empty())
            .filter(|name| !permissions.contains(&format!("\"{name}\"")))
            .collect();
        assert!(missing.is_empty(), "commands missing from permissions: {missing:?}");
    }
}
