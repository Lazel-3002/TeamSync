//! Bridge to the native shell — the replacement for `preload.js`'s
//! `window.electronAPI`. Requests go through Tauri's `invoke`, pushed events
//! through Tauri's event system.

use crate::js;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

fn tauri() -> JsValue {
    js::get(&js::global(), "__TAURI__")
}

pub fn available() -> bool {
    !js::is_nullish(&tauri())
}

/// Calls a native command. Arguments are a JSON object (camelCase keys).
pub async fn invoke_raw(cmd: &str, args: Value) -> Result<JsValue, String> {
    let core = js::get(&tauri(), "core");
    if js::is_nullish(&core) {
        return Err("native bridge unavailable".into());
    }
    let p = js::call(&core, "invoke", &[JsValue::from_str(cmd), js::to_js(&args)]).map_err(js::js_err)?;
    js::await_value(p).await.map_err(js::js_err)
}

pub async fn invoke<T: DeserializeOwned>(cmd: &str, args: Value) -> Result<T, String> {
    let v = invoke_raw(cmd, args).await?;
    serde_wasm_bindgen::from_value(v).map_err(|e| e.to_string())
}

/// Fire-and-forget command (the old `ipcRenderer.send`).
pub fn send(cmd: &'static str, args: Value) {
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = invoke_raw(cmd, args).await {
            crate::warn!("native command {cmd} failed: {e}");
        }
    });
}

/// Subscribes to a native event for the life of the page.
pub fn listen<F: FnMut(JsValue) + 'static>(event: &str, mut f: F) {
    let ev = js::get(&tauri(), "event");
    if js::is_nullish(&ev) {
        return;
    }
    let cb = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| f(js::get(&e, "payload")));
    let _ = js::call(&ev, "listen", &[JsValue::from_str(event), cb.as_ref().clone()]);
    cb.forget();
}

pub fn listen_json<T: DeserializeOwned + 'static, F: FnMut(T) + 'static>(event: &str, mut f: F) {
    listen(event, move |v| {
        if let Ok(t) = serde_wasm_bindgen::from_value::<T>(v) {
            f(t);
        }
    });
}

pub fn emit<T: Serialize>(event: &str, payload: &T) {
    let ev = js::get(&tauri(), "event");
    if js::is_nullish(&ev) {
        return;
    }
    let _ = js::call(&ev, "emit", &[JsValue::from_str(event), js::to_js(payload)]);
}

// ---------------------------------------------------------------------------
// Typed wrappers (one per old electronAPI method).

#[derive(serde::Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub struct Env {
    pub supabase_url: Option<String>,
    pub supabase_anon_key: Option<String>,
    #[serde(default, rename = "E2E_OFFLINE")]
    pub e2e_offline: bool,
}

pub async fn get_env() -> Env {
    invoke("get_env", json!({})).await.unwrap_or_default()
}

pub async fn get_app_version() -> String {
    invoke("get_app_version", json!({})).await.unwrap_or_default()
}

pub fn set_voice_session(active: bool) {
    send("set_voice_session", json!({ "active": active }));
}

pub fn window_min() {
    send("window_min", json!({}));
}
pub fn window_max() {
    send("window_max", json!({}));
}
pub fn window_close() {
    send("window_close", json!({}));
}
pub async fn toggle_fullscreen() -> bool {
    invoke("toggle_fullscreen", json!({})).await.unwrap_or(false)
}
pub fn app_quit_force() {
    send("app_quit_force", json!({}));
}

pub async fn load_accounts() -> Value {
    invoke("load_accounts", json!({})).await.unwrap_or(Value::Array(vec![]))
}
pub async fn save_accounts(accounts: &Value) -> bool {
    invoke("save_accounts", json!({ "accounts": accounts })).await.unwrap_or(false)
}
pub async fn is_second_instance() -> bool {
    invoke("is_second_instance", json!({})).await.unwrap_or(false)
}

pub async fn get_device_credentials(slot: u32) -> Option<Value> {
    invoke("get_device_credentials", json!({ "slot": slot })).await.ok().flatten()
}
pub async fn get_device_id() -> Option<String> {
    invoke("get_device_id", json!({})).await.ok().flatten()
}
pub async fn get_device_info() -> Option<Value> {
    invoke("get_device_info", json!({})).await.ok().flatten()
}
pub async fn get_account_code(slot: u32) -> Option<String> {
    invoke("get_account_code", json!({ "slot": slot })).await.ok().flatten()
}
/// Key of the account's "my own devices" channel (64 hex characters).
pub async fn get_account_channel_key(slot: u32) -> Option<String> {
    invoke("get_account_channel_key", json!({ "slot": slot })).await.ok().flatten()
}
/// Renewal of the login code: `begin` -> `{password}`, then `commit` or
/// `abort` -> `{ok}`. `None` = failed, or an account of another device.
pub async fn code_rotation(slot: u32, step: &str) -> Option<Value> {
    invoke("code_rotation", json!({ "slot": slot, "step": step })).await.ok().flatten()
}
/// Key of the message backup (64 hex characters). `op`: `get`, `create`
/// (keeps an existing key), `set` (keeps it unless `replace`).
pub async fn backup_key(slot: u32, op: &str, value: Option<&str>, replace: bool) -> Option<String> {
    invoke("backup_key", json!({ "slot": slot, "op": op, "value": value, "replace": replace })).await.ok().flatten()
}
/// The account's end-to-end identity. `op`: `get` -> record or `Null`, `set`
/// -> the record that is stored now (an existing one wins) or `Null`,
/// `delete` -> `true`.
pub async fn account_identity(fid: &str, op: &str, value: Option<&Value>) -> Value {
    invoke("account_identity", json!({ "fid": fid, "op": op, "value": value })).await.unwrap_or(Value::Null)
}
pub async fn import_account_code(code: &str) -> Value {
    invoke("import_account_code", json!({ "code": code }))
        .await
        .unwrap_or(json!({ "ok": false, "error": "invalid" }))
}
pub async fn forget_imported_account(slot: u32) -> bool {
    invoke("forget_imported_account", json!({ "slot": slot })).await.unwrap_or(false)
}


pub async fn get_local_ips() -> Value {
    invoke("get_local_ips", json!({})).await.unwrap_or(Value::Array(vec![]))
}
pub async fn detect_warp() -> Option<String> {
    invoke("detect_warp", json!({})).await.ok().flatten()
}
/// An uncached lookup with the chosen DNS provider: `{provider, ok, ms, error}`.
pub async fn net_dns_check() -> Option<Value> {
    invoke("net_dns_check", json!({})).await.ok().flatten()
}
pub fn start_discovery(peer_id: &str, name: &str, room: &str) {
    send("start_discovery", json!({ "peerId": peer_id, "name": name, "room": room }));
}
pub fn stop_discovery() {
    send("stop_discovery", json!({}));
}
pub fn send_udp_signal(ip: &str, signal: &Value) {
    send("send_udp_signal", json!({ "ip": ip, "signal": signal }));
}
pub fn direct_connect(ip: &str) {
    send("direct_connect", json!({ "ip": ip }));
}

/// `binding`: `{code, ctrl, alt, shift}` (the key's position); without it only
/// the accelerator is used.
pub fn register_ptt(accel: &str, binding: Option<&Value>) {
    send("register_ptt", json!({ "key": accel, "binding": binding }));
}
pub fn unregister_ptt() {
    send("unregister_ptt", json!({}));
}
pub fn notify(title: &str, body: &str) {
    send("notify", json!({ "title": title, "body": body }));
}

pub fn set_remote_control(active: bool) {
    send("set_remote_control", json!({ "active": active }));
}
/// False for a window or a browser tab: remote control must not be offered.
pub fn share_is_whole_screen(track: &web_sys::MediaStreamTrack) -> bool {
    share_info(track).0 == "monitor"
}
fn share_info(track: &web_sys::MediaStreamTrack) -> (String, f64, f64) {
    let s: JsValue = track.get_settings().into();
    let num = |k: &str| js::get(&s, k).as_f64().unwrap_or(0.0);
    (js::get_str(&s, "displaySurface").unwrap_or_default(), num("width"), num("height"))
}
/// Tells the native side what is shared: after `getDisplayMedia` and, with
/// `None`, when the share ends. True = a whole screen.
pub async fn set_shared_track(track: Option<&web_sys::MediaStreamTrack>) -> bool {
    let (surface, w, h) = track.map(share_info).unwrap_or_default();
    let label = track.map(|t| t.label()).unwrap_or_default();
    invoke("set_share_target", json!({ "surface": surface, "label": label, "width": w, "height": h })).await.unwrap_or(false)
}
pub fn update_control_pointer(data: &Value) {
    send("update_control_pointer", json!({ "data": data }));
}
pub async fn set_control_owner(owner: &str) -> Value {
    invoke("set_control_owner", json!({ "owner": owner })).await.unwrap_or(json!({ "owner": "host" }))
}
pub fn send_remote_input(data: &Value) {
    send("remote_input", json!({ "data": data }));
}

pub async fn get_hardware_acceleration() -> bool {
    invoke("get_hardware_acceleration", json!({})).await.unwrap_or(true)
}
pub async fn get_effective_hardware_acceleration() -> bool {
    invoke("get_effective_hardware_acceleration", json!({})).await.unwrap_or(true)
}
pub async fn set_hardware_acceleration(enabled: bool) -> bool {
    invoke("set_hardware_acceleration", json!({ "enabled": enabled })).await.unwrap_or(false)
}
pub async fn get_dns_provider() -> Option<String> {
    invoke("get_dns_provider", json!({})).await.ok().flatten()
}
pub async fn set_dns_provider(provider: &str) -> bool {
    invoke("set_dns_provider", json!({ "provider": provider })).await.unwrap_or(false)
}
pub async fn diag_enabled() -> bool {
    invoke("diag_enabled", json!({})).await.unwrap_or(false)
}
pub fn diag_capture(info: &Value) {
    send("diag_capture", json!({ "info": info }));
}

pub async fn update_check() -> Value {
    invoke("update_check", json!({})).await.unwrap_or(json!({ "state": "error" }))
}
pub async fn update_get_status() -> Value {
    invoke("update_get_status", json!({})).await.unwrap_or(json!({ "state": "idle" }))
}
pub fn update_install() {
    send("update_install", json!({}));
}

pub fn set_window_theme(theme: &str, persist: bool, custom_bg: Option<&str>) {
    send("set_window_theme", json!({ "theme": theme, "persist": persist, "customBg": custom_bg }));
}
pub fn set_app_language(lang: &str) {
    send("set_app_language", json!({ "lang": lang }));
}
pub fn show_in_folder(path: &str) {
    send("show_in_folder", json!({ "path": path }));
}
pub fn open_external(url: &str) {
    send("open_external", json!({ "url": url }));
}
pub async fn get_system_idle_time() -> f64 {
    invoke("get_system_idle_time", json!({})).await.unwrap_or(0.0)
}
pub async fn take_deep_link() -> Option<String> {
    invoke("take_deep_link", json!({})).await.ok().flatten()
}

pub async fn activity_get_state() -> Value {
    invoke("activity_get_state", json!({})).await.unwrap_or(Value::Null)
}
pub async fn activity_set_enabled(enabled: bool) -> Value {
    invoke("activity_set_enabled", json!({ "enabled": enabled })).await.unwrap_or(Value::Null)
}
pub async fn activity_list_running() -> Value {
    invoke("activity_list_running", json!({})).await.unwrap_or(Value::Array(vec![]))
}
pub async fn activity_add_custom(game: &Value) -> Value {
    invoke("activity_add_custom", json!({ "game": game })).await.unwrap_or(Value::Null)
}
pub async fn activity_remove_custom(id: &str) -> Value {
    invoke("activity_remove_custom", json!({ "id": id })).await.unwrap_or(Value::Null)
}
/// `name` is stored for games the native side does not know (any more).
pub async fn activity_set_hidden(id: &str, hidden: bool, name: Option<&str>) -> Value {
    invoke("activity_set_hidden", json!({ "id": id, "hidden": hidden, "name": name })).await.unwrap_or(Value::Null)
}
/// The published game changed (`Null` = none).
pub fn on_activity_changed<F: FnMut(Value) + 'static>(f: F) {
    listen_json("activity-changed", f);
}
/// The full state changed (a hidden game started or ended).
pub fn on_activity_state<F: FnMut(Value) + 'static>(f: F) {
    listen_json("activity-state-changed", f);
}
pub async fn activity_rescan() -> Value {
    invoke("activity_rescan", json!({})).await.unwrap_or(Value::Null)
}

pub async fn start_cloudflared(port: u16) -> Result<String, String> {
    invoke("start_cloudflared", json!({ "port": port })).await
}
pub fn stop_cloudflared() {
    send("stop_cloudflared", json!({}));
}

/// Native HTTP for endpoints that do not send CORS headers.
pub async fn http_get_text(url: &str) -> Option<String> {
    invoke("http_get_text", json!({ "url": url })).await.ok().flatten()
}

/// `source` is `"hook"` when the key was observed, not swallowed: such a press
/// also types into a focused text field, and a release event follows.
#[derive(serde::Deserialize, Default, Clone, Debug)]
pub struct PttInfo {
    #[serde(default)]
    pub source: String,
}

fn ptt_info(v: JsValue) -> PttInfo {
    js::from_js(v).unwrap_or_default()
}

pub fn on_ptt<F: FnMut(PttInfo) + 'static>(mut f: F) {
    listen("ptt-trigger", move |v| f(ptt_info(v)));
}
pub fn on_ptt_release<F: FnMut(PttInfo) + 'static>(mut f: F) {
    listen("ptt-release", move |v| f(ptt_info(v)));
}

pub fn is_tauri_event_ok(v: &JsValue) -> bool {
    v.dyn_ref::<js_sys::Object>().is_some()
}
