//! TeamSync desktop shell — the Rust replacement for the Electron main process.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activity;
mod commands;
mod browser;
mod deeplink;
mod diag;
mod discovery;
mod downloads;
mod hooks;
mod identity;
mod netdiag;
mod notify;
mod paths;
mod power;
mod remote;
mod secure;
mod settings;
mod shell;
mod state;
mod tray;
mod updater;
mod wins;
mod wv2;

use state::AppState;
use tauri::{AppHandle, Manager, RunEvent};

/// Releases everything and exits (tray "Quit completely" / force quit).
/// A downloaded update is installed silently on the way out.
pub fn force_quit(app: &AppHandle) {
    app.state::<AppState>().set_quitting();
    if updater::has_download() {
        updater::run_installer(false);
    }
    cleanup_and_exit(app);
}

pub fn cleanup_and_exit(app: &AppHandle) {
    power::set_voice_session(false);
    remote::set_enabled(false);
    discovery::stop();
    hooks::unregister_ptt();
    app.exit(0);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Network diagnosis CLI: no window, no profile lock.
    if args.iter().any(|a| a == "--diagnose-net") {
        std::process::exit(netdiag::run(&args));
    }
    let paths = paths::init();
    let deep_link = deeplink::from_args(args.iter().skip(1).cloned());

    // A link opened from outside starts a new process: hand it to the running
    // instance and leave (if there is none, this instance opens it itself).
    if paths.second_instance {
        if let Some(link) = &deep_link {
            if deeplink::forward_to_primary(link) {
                paths.cleanup();
                return;
            }
        }
    }

    let hw = settings::hardware_acceleration();
    let browser_args = wv2::browser_args(hw, &settings::dns_provider());
    diag::init(hw, &browser_args);

    let app = tauri::Builder::default()
        .manage(AppState::new(browser_args, hw, deep_link))
        .invoke_handler(tauri::generate_handler![
            commands::get_env,
            commands::get_app_version,
            commands::set_voice_session,
            commands::get_local_ips,
            commands::detect_warp,
            commands::http_get_text,
            commands::toggle_fullscreen,
            commands::load_accounts,
            commands::save_accounts,
            commands::get_dns_provider,
            commands::set_dns_provider,
            commands::set_app_language,
            commands::tray_get_strings,
            commands::tray_action_show,
            commands::tray_action_quit,
            commands::get_hardware_acceleration,
            commands::get_effective_hardware_acceleration,
            commands::set_hardware_acceleration,
            commands::set_window_theme,
            commands::is_second_instance,
            commands::get_system_idle_time,
            commands::diag_enabled,
            commands::diag_capture,
            commands::get_device_credentials,
            commands::get_device_id,
            commands::get_device_info,
            commands::get_account_code,
            commands::import_account_code,
            commands::forget_imported_account,
            commands::window_min,
            commands::window_max,
            commands::window_close,
            commands::app_quit_force,
            commands::update_check,
            commands::update_get_status,
            commands::update_install,
            commands::start_discovery,
            commands::stop_discovery,
            commands::send_udp_signal,
            commands::direct_connect,
            commands::register_ptt,
            commands::unregister_ptt,
            commands::notify,
            commands::set_remote_control,
            commands::update_control_pointer,
            commands::set_control_owner,
            commands::remote_input,
            commands::take_deep_link,
            commands::show_in_folder,
            commands::open_external,
            commands::activity_get_state,
            commands::activity_set_enabled,
            commands::activity_list_running,
            commands::activity_add_custom,
            commands::activity_remove_custom,
            commands::activity_set_hidden,
            commands::activity_rescan,
            browser::sb_bounds,
            browser::sb_navigate,
            browser::sb_url,
            browser::sb_history,
            browser::sb_set_muted,
            browser::sb_set_locked,
            browser::sb_eval,
            browser::sb_destroy,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            wins::create_main(&handle)?;
            wins::create_tray_menu(&handle)?;
            wins::create_notification(&handle)?;
            tray::create(&handle)?;
            hooks::init(handle.clone());
            browser::init();
            remote::init(handle.clone());
            power::start(handle.clone());
            activity::init(handle.clone());
            updater::start(handle.clone());
            if !paths::get().second_instance {
                let h = handle.clone();
                deeplink::listen(move |link| {
                    *h.state::<AppState>().pending_deep_link.lock() = Some(link.clone());
                    let h2 = h.clone();
                    let _ = h.run_on_main_thread(move || {
                        wins::show_main(&h2);
                        wins::emit_main(&h2, "deep-link", link);
                    });
                });
                deeplink::register();
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building TeamSync");

    app.run(|app, event| match event {
        // Closing the main window only hides it (tray app); quitting is explicit.
        RunEvent::ExitRequested { api, code, .. } => {
            if code.is_none() && !app.state::<AppState>().is_quitting() {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            power::set_voice_session(false);
            discovery::stop();
            paths::get().cleanup();
        }
        _ => {}
    });
}
