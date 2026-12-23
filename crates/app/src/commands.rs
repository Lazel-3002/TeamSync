//! IPC commands — one per `ipcMain` handler of the old main.js. Commands that
//! touch the account, network or input are only honoured for the main
//! window (Electron's `isMainWindowSender`).

use crate::{activity, diag, discovery, hooks, identity, paths, power, remote, settings, shell, state::AppState, store, updater, wins};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, State, Webview};

fn is_main(w: &Webview) -> bool {
    w.label() == wins::MAIN
}

macro_rules! main_only {
    ($w:expr, $default:expr) => {
        if !is_main(&$w) {
            return $default;
        }
    };
}

fn dotenv() -> Vec<(String, String)> {
    // Development convenience (the packaged app never ships a .env).
    if !cfg!(debug_assertions) {
        return Vec::new();
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join(".env");
    std::fs::read_to_string(root)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            let (k, v) = (k.trim(), v.trim());
            (!k.is_empty() && !v.is_empty()).then(|| (k.to_string(), v.to_string()))
        })
        .collect()
}

/// The anon key is public by design (JWT role=anon, the database is protected
/// by RLS); it was embedded in the Electron build the same way.
const SUPABASE_URL: &str = "https://zperyrjpfumtblossyod.supabase.co";
const SUPABASE_ANON_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6InpwZXJ5cmpwZnVtdGJsb3NzeW9kIiwicm9sZSI6ImFub24iLCJpYXQiOjE3ODM5NjU5ODAsImV4cCI6MjA5OTU0MTk4MH0.BwA7IabSS3qySc0EF3XI__a4J8RlBSa5cLf1HhT4Bc4";

#[tauri::command]
pub fn get_env(window: Webview, st: State<AppState>) -> Value {
    main_only!(window, Value::Null);
    if st.e2e_offline {
        return json!({ "SUPABASE_URL": null, "SUPABASE_ANON_KEY": null, "E2E_OFFLINE": true });
    }
    let env = dotenv();
    let get = |k: &str, d: &str| {
        std::env::var(k).ok().or_else(|| env.iter().find(|(ek, _)| ek == k).map(|(_, v)| v.clone())).unwrap_or_else(|| d.to_string())
    };
    json!({ "SUPABASE_URL": get("SUPABASE_URL", SUPABASE_URL), "SUPABASE_ANON_KEY": get("SUPABASE_ANON_KEY", SUPABASE_ANON_KEY) })
}

#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[tauri::command]
pub fn set_voice_session(window: Webview, active: bool) {
    main_only!(window, ());
    power::set_voice_session(active);
}

#[tauri::command]
pub fn get_local_ips(window: Webview) -> Value {
    main_only!(window, json!([]));
    json!(discovery::local_ips())
}

/// Cloudflare WARP detection: `warp=on|plus` in 1.1.1.1/cdn-cgi/trace. Done
/// natively because the endpoint sends no CORS headers.
#[tauri::command]
pub async fn detect_warp(window: Webview) -> Option<String> {
    if !is_main(&window) {
        return None;
    }
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(5)).build().ok()?;
    let text = client.get("https://1.1.1.1/cdn-cgi/trace").send().await.ok()?.text().await.ok()?;
    text.lines().find_map(|l| match l.trim() {
        "warp=on" => Some("on".to_string()),
        "warp=plus" => Some("plus".to_string()),
        _ => None,
    })
}

/// GET for endpoints without CORS (plain text, 1 MiB cap, http(s) only).
#[tauri::command]
pub async fn http_get_text(window: Webview, url: String) -> Option<String> {
    if !is_main(&window) || !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build().ok()?;
    let resp = client.get(url).send().await.ok()?;
    let bytes = resp.bytes().await.ok()?;
    if bytes.len() > 1 << 20 {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).to_string())
}

#[tauri::command]
pub fn toggle_fullscreen(window: Webview) -> bool {
    main_only!(window, false);
    let full = window.window().is_fullscreen().unwrap_or(false);
    let _ = window.window().set_fullscreen(!full);
    !full
}

#[tauri::command]
pub fn load_accounts(window: Webview) -> Value {
    main_only!(window, json!([]));
    store::load_json(&paths::get().base_file("accounts.json"), Value::is_array).good().unwrap_or_else(|| json!([]))
}

#[tauri::command]
pub fn save_accounts(window: Webview, accounts: Value) -> bool {
    main_only!(window, false);
    match accounts.as_array() {
        Some(a) if a.len() <= 20 => {}
        _ => return false,
    }
    let text = serde_json::to_string_pretty(&accounts).unwrap_or_default();
    let p = paths::get();
    store::exclusive(&p.base, || store::save_json(&p.base_file("accounts.json"), &text, Value::is_array)).is_ok()
}

#[tauri::command]
pub fn get_dns_provider(window: Webview) -> Option<String> {
    main_only!(window, None);
    Some(settings::dns_provider())
}

/// Takes effect on the next start (WebView2 reads its switches once).
#[tauri::command]
pub fn set_dns_provider(window: Webview, provider: String) -> bool {
    main_only!(window, false);
    if !settings::DNS_PROVIDERS.iter().any(|(k, _)| *k == provider) {
        return false;
    }
    settings::update(|s| {
        s.insert("dnsProvider".into(), json!(provider));
    })
}

#[tauri::command]
pub fn set_app_language(window: Webview, app: AppHandle, st: State<AppState>, lang: String) {
    main_only!(window, ());
    let next = if lang == "tr" { "tr" } else { "en" };
    {
        let mut cur = st.language.lock();
        if *cur == next {
            return;
        }
        *cur = next.to_string();
    }
    settings::update(|s| {
        s.insert("appLanguage".into(), json!(next));
    });
    if let Some(w) = app.get_webview_window(wins::TRAY_MENU) {
        use tauri::Emitter;
        let _ = w.emit("tray-set-strings", crate::tray::strings(next));
    }
}

#[tauri::command]
pub fn tray_get_strings(st: State<AppState>) -> Value {
    crate::tray::strings(&st.language())
}

#[tauri::command]
pub fn tray_action_show(app: AppHandle) {
    wins::show_main(&app);
    if let Some(w) = app.get_webview_window(wins::TRAY_MENU) {
        let _ = w.hide();
    }
}

#[tauri::command]
pub fn tray_action_quit(app: AppHandle) {
    crate::force_quit(&app);
}

#[tauri::command]
pub fn get_hardware_acceleration(window: Webview) -> bool {
    is_main(&window) && settings::hardware_acceleration()
}

#[tauri::command]
pub fn get_effective_hardware_acceleration(window: Webview, st: State<AppState>) -> bool {
    is_main(&window) && st.hw_accel_effective
}

#[tauri::command]
pub fn set_hardware_acceleration(window: Webview, enabled: bool) -> bool {
    main_only!(window, false);
    settings::update(|s| {
        s.insert("hardwareAcceleration".into(), json!(enabled));
    })
}

#[tauri::command]
pub fn set_window_theme(window: Webview, app: AppHandle, theme: String, persist: bool, custom_bg: Option<String>) {
    main_only!(window, ());
    let custom = custom_bg.filter(|c| theme == "custom" && settings::is_hex_color(c));
    let color = match &custom {
        Some(c) => c.clone(),
        None => settings::theme_bg(&theme).unwrap_or("#20162b").to_string(),
    };
    if persist {
        settings::update(|s| {
            let t = if custom.is_some() { "custom".to_string() } else if settings::theme_bg(&theme).is_some() { theme.clone() } else { "aurora".into() };
            s.insert("theme".into(), json!(t));
            if let Some(c) = &custom {
                s.insert("customBg".into(), json!(c));
            }
        });
    }
    wins::set_background(&app, &color);
}

#[tauri::command]
pub fn is_second_instance(window: Webview) -> bool {
    is_main(&window) && paths::get().second_instance
}

#[tauri::command]
pub fn get_system_idle_time(window: Webview) -> u64 {
    main_only!(window, 0);
    power::idle_seconds()
}

#[tauri::command]
pub fn diag_enabled(window: Webview) -> bool {
    is_main(&window) && diag::enabled()
}

#[tauri::command]
pub fn diag_capture(window: Webview, info: Value) {
    main_only!(window, ());
    diag::capture(&info);
}

#[tauri::command]
pub fn get_device_credentials(window: Webview, slot: Option<i64>) -> Option<Value> {
    main_only!(window, None);
    identity::credentials(slot).and_then(|c| serde_json::to_value(c).ok())
}

#[tauri::command]
pub fn get_device_id(window: Webview) -> Option<String> {
    main_only!(window, None);
    identity::device_id()
}

#[tauri::command]
pub fn get_device_info(window: Webview) -> Option<Value> {
    main_only!(window, None);
    identity::device_info(env!("CARGO_PKG_VERSION"))
}

#[tauri::command]
pub fn get_account_code(window: Webview, slot: Option<i64>) -> Option<String> {
    main_only!(window, None);
    identity::account_code(slot)
}

#[tauri::command]
pub fn get_account_channel_key(window: Webview, slot: i64) -> Option<String> {
    main_only!(window, None);
    identity::account_channel_key(slot)
}

#[tauri::command]
pub fn code_rotation(window: Webview, slot: i64, step: String) -> Option<Value> {
    main_only!(window, None);
    identity::code_rotation(slot, &step)
}

#[tauri::command]
pub fn backup_key(window: Webview, slot: i64, op: String, value: Option<String>, replace: Option<bool>) -> Option<String> {
    main_only!(window, None);
    identity::backup_key(slot, &op, value.as_deref(), replace.unwrap_or(false))
}

#[tauri::command]
pub fn account_identity(window: Webview, fid: String, op: String, value: Option<Value>) -> Value {
    main_only!(window, Value::Null);
    identity::account_identity(&fid, &op, &value.unwrap_or(Value::Null))
}

/// Settings > Connections, "DNS" row: a real, uncached lookup with the chosen
/// DNS-over-HTTPS provider.
#[tauri::command]
pub async fn net_dns_check(window: Webview) -> Option<Value> {
    if !is_main(&window) {
        return None;
    }
    Some(crate::dns::check().await)
}

#[tauri::command]
pub fn import_account_code(window: Webview, code: String) -> Value {
    main_only!(window, json!({ "ok": false, "error": "invalid" }));
    identity::import_account_code(&code)
}

#[tauri::command]
pub fn forget_imported_account(window: Webview, slot: i64) -> bool {
    main_only!(window, false);
    identity::forget_imported(slot)
}

#[tauri::command]
pub fn window_min(window: Webview) {
    main_only!(window, ());
    let _ = window.window().minimize();
    use tauri::Emitter;
    let _ = window.emit("window-ui-active", false);
}

#[tauri::command]
pub fn window_max(window: Webview) {
    main_only!(window, ());
    if window.window().is_maximized().unwrap_or(false) {
        let _ = window.window().unmaximize();
    } else {
        let _ = window.window().maximize();
    }
}

#[tauri::command]
pub fn window_close(window: Webview) {
    main_only!(window, ());
    let _ = window.window().close();
}

#[tauri::command]
pub fn app_quit_force(window: Webview, app: AppHandle) {
    main_only!(window, ());
    crate::force_quit(&app);
}

#[tauri::command]
pub async fn update_check(window: Webview, app: AppHandle) -> Value {
    if !is_main(&window) {
        return json!({ "state": "denied" });
    }
    updater::check(app).await
}

#[tauri::command]
pub fn update_get_status(window: Webview, app: AppHandle) -> Value {
    if !is_main(&window) {
        return json!({ "state": "denied" });
    }
    updater::status(&app)
}

#[tauri::command]
pub fn update_install(window: Webview, app: AppHandle) {
    main_only!(window, ());
    if updater::run_installer(true) {
        app.state::<AppState>().set_quitting();
        crate::cleanup_and_exit(&app);
    }
}

#[tauri::command]
pub fn start_discovery(window: Webview, app: AppHandle, peer_id: String, name: String, room: String) {
    main_only!(window, ());
    discovery::start(app, &peer_id, &name, &room);
}

#[tauri::command]
pub fn stop_discovery(window: Webview) {
    main_only!(window, ());
    discovery::stop();
}

#[tauri::command]
pub fn send_udp_signal(window: Webview, ip: String, signal: Value) {
    main_only!(window, ());
    discovery::send_signal(&ip, signal);
}

#[tauri::command]
pub fn direct_connect(window: Webview, ip: String) {
    main_only!(window, ());
    discovery::direct_connect(&ip);
}

#[tauri::command]
pub fn register_ptt(window: Webview, key: String, binding: Option<Value>) {
    main_only!(window, ());
    if key.len() <= 64 {
        hooks::register_ptt(if key.is_empty() { "Space" } else { &key }, binding.as_ref());
    }
}

#[tauri::command]
pub fn unregister_ptt(window: Webview) {
    main_only!(window, ());
    hooks::unregister_ptt();
}

#[tauri::command]
pub fn notify(window: Webview, app: AppHandle, title: String, body: String) {
    main_only!(window, ());
    crate::notify::show(&app, &title, &body);
}

#[tauri::command]
pub fn set_remote_control(window: Webview, app: AppHandle, active: bool) {
    main_only!(window, ());
    let on = remote::set_enabled(active);
    eprintln!("remote control: {}", if on { "ACTIVE" } else { "off" });
    if active && !on {
        // Yalnızca bir pencere paylaşılıyor: arayüz de oturumu kapatsın.
        eprintln!("remote control refused: not a whole screen");
        wins::emit_main(&app, "remote-control-killed", ());
    }
}

/// The surface being shared; true = a whole screen (control is possible).
#[tauri::command]
pub fn set_share_target(window: Webview, surface: String, label: String, width: f64, height: f64) -> bool {
    main_only!(window, false);
    remote::set_share_target(&surface, &label, width, height)
}

#[tauri::command]
pub fn update_control_pointer(window: Webview, data: Value) {
    main_only!(window, ());
    remote::update_pointer(&data);
}

#[tauri::command]
pub fn set_control_owner(window: Webview, owner: String) -> Value {
    if !is_main(&window) {
        return remote::set_owner("host");
    }
    remote::set_owner(&owner)
}

#[tauri::command]
pub fn remote_input(window: Webview, data: Value) {
    main_only!(window, ());
    remote::input(&data);
}

#[tauri::command]
pub fn take_deep_link(window: Webview, st: State<AppState>) -> Option<String> {
    main_only!(window, None);
    st.pending_deep_link.lock().take()
}

#[tauri::command]
pub fn show_in_folder(window: Webview, path: String) {
    main_only!(window, ());
    shell::show_in_folder(&path);
}

#[tauri::command]
pub fn open_external(window: Webview, url: String) {
    main_only!(window, ());
    shell::open(&url);
}

#[tauri::command]
pub fn activity_get_state(window: Webview) -> Value {
    main_only!(window, Value::Null);
    activity::state()
}

#[tauri::command]
pub fn activity_set_enabled(window: Webview, enabled: bool) -> Value {
    main_only!(window, Value::Null);
    activity::set_enabled(enabled)
}

#[tauri::command]
pub async fn activity_list_running(window: Webview) -> Value {
    if !is_main(&window) {
        return Value::Null;
    }
    tauri::async_runtime::spawn_blocking(activity::list_running).await.unwrap_or(json!([]))
}

#[tauri::command]
pub fn activity_add_custom(window: Webview, game: Value) -> Value {
    main_only!(window, Value::Null);
    activity::add_custom(&game)
}

#[tauri::command]
pub fn activity_remove_custom(window: Webview, id: String) -> Value {
    main_only!(window, Value::Null);
    activity::remove_custom(&id)
}

#[tauri::command]
pub fn activity_set_hidden(window: Webview, id: String, hidden: bool, name: Option<String>) -> Value {
    main_only!(window, Value::Null);
    activity::set_hidden(&id, hidden, name.as_deref())
}

#[tauri::command]
pub async fn activity_rescan(window: Webview) -> Value {
    if !is_main(&window) {
        return Value::Null;
    }
    tauri::async_runtime::spawn_blocking(activity::rescan).await.unwrap_or(Value::Null)
}
