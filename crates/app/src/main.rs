//! Kankord desktop shell — the Rust replacement for the Electron main process.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activity;
mod commands;
mod browser;
mod deeplink;
mod diag;
mod discovery;
mod dns;
mod downloads;
mod hooks;
mod identity;
mod instance;
mod keyscan;
mod migrate;
mod netdiag;
mod notify;
mod paths;
mod power;
mod remote;
mod secure;
mod settings;
mod shell;
mod state;
mod store;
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
    remote::shutdown();
    discovery::stop();
    hooks::unregister_ptt();
    app.exit(0);
}

/// Another start of the app: shows the window and opens its link, if any.
fn on_second_start(app: &AppHandle, msg: deeplink::Message) -> bool {
    let st = app.state::<AppState>();
    if st.is_quitting() {
        return false;
    }
    let link = match msg {
        deeplink::Message::Link(l) => Some(l),
        deeplink::Message::Show => None,
    };
    if link.is_some() {
        *st.pending_deep_link.lock() = link.clone();
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let h = app.clone();
    let _ = app.run_on_main_thread(move || {
        wins::show_main(&h);
        if let Some(l) = link {
            wins::emit_main(&h, "deep-link", l);
        }
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(std::time::Duration::from_secs(3));
    true
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Network diagnosis CLI: no window, no profile lock.
    if args.iter().any(|a| a == "--diagnose-net") {
        std::process::exit(netdiag::run(&args));
    }
    let deep_link = deeplink::from_args(args.iter().skip(1).cloned());
    // Zaten çalışıyorsa pencere öne getirildi ve bağlantı iletildi; burada iş yok.
    if paths::init(&args, deep_link.as_deref()).is_none() {
        return;
    }
    identity::upgrade_files();
    migrate::init();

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
            commands::get_account_channel_key,
            commands::code_rotation,
            commands::backup_key,
            commands::account_identity,
            commands::net_dns_check,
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
            commands::set_share_target,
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
            migrate::migration_available,
            migrate::migration_prepare,
            migrate::migration_read,
            migrate::migration_finish,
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
            let p = paths::get();
            if p.owns_base() {
                let h = handle.clone();
                deeplink::listen(deeplink::pipe_name(&p.base, p.isolated), move |msg| on_second_start(&h, msg));
                if !p.isolated {
                    deeplink::register();
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Kankord");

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
