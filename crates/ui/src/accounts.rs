//! Accounts: device-bound Supabase accounts (slots of one device identity,
//! max 3, code-imported accounts at slot ≥ 1000) and old "legacy" profiles
//! that only live in this device's accounts.json.

use crate::bridge;
use crate::dom;
use crate::i18n::{t, tv};
use crate::state::{self, Friend, FriendRequest};
use crate::storage;
use crate::supabase;
use crate::toast::{self, Kind};
use crate::shell::ui::icon;
use crate::util::{escape_html, safe_avatar_ref, safe_avatar_url};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use teamsync_core::account_rules as rules;

const DEVICE_ACCOUNTS_KEY: &str = "teamsync_device_accounts";
const ACTIVE_SLOT_KEY: &str = "teamsync_active_slot";
const DEFAULT_ACCOUNT_KEY: &str = "teamsync_default_account";
/// Bu cihazda şimdiye dek açılmış en yüksek yerel yuva.
const SLOT_HIGH_KEY: &str = "teamsync_device_slot_high";
pub const MAX_DEVICE_ACCOUNTS: usize = 3;
pub const IMPORTED_SLOT_BASE: u32 = 1000;

struct UsernameStep {
    user_id: String,
    profile: Value,
    slot: Option<u32>,
}

thread_local! {
    /// Sunucuyla son eşitlenen arkadaş kimlikleri.
    static SYNC_BASE: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    static CLOUD_BUSY: Cell<bool> = const { Cell::new(false) };
    static CLOUD_AGAIN: Cell<bool> = const { Cell::new(false) };
    static UNAME: RefCell<Option<UsernameStep>> = const { RefCell::new(None) };
    static UNAME_TIMER: Cell<i32> = const { Cell::new(0) };
    static UNAME_SEQ: Cell<u32> = const { Cell::new(0) };
    static UNAME_BUSY: Cell<bool> = const { Cell::new(false) };
}

pub fn is_imported_slot(slot: u32) -> bool {
    slot >= IMPORTED_SLOT_BASE
}

// --- legacy profiles (accounts.json) ---------------------------------------

pub async fn legacy_accounts() -> Vec<Value> {
    bridge::load_accounts().await.as_array().cloned().unwrap_or_default()
}

/// "Eski tip" listesine girecek kayıt: sunucuya taşınmış profilin yedeği ve
/// sunucu hesabının yerel yansıması hariç.
fn is_listed_legacy(acc: &Value) -> bool {
    let set = |k: &str| acc[k].as_bool().unwrap_or(false);
    acc["id"].as_str().is_some_and(|i| !i.is_empty()) && !set("migrated") && !set("cloudMirror")
}

async fn save_legacy_accounts(list: &[Value]) {
    bridge::save_accounts(&Value::Array(list.to_vec())).await;
}

pub async fn update_account_in_list(profile: &Value) {
    let mut accounts = legacy_accounts().await;
    let id = profile["id"].as_str().unwrap_or("");
    let idx = accounts.iter().position(|a| a["id"].as_str() == Some(id));
    let is_default = idx.map(|i| accounts[i]["isDefault"].as_bool().unwrap_or(false)).unwrap_or(false);
    let mut data = profile.clone();
    data["isDefault"] = json!(is_default);
    let old = idx.map(|i| accounts[i].clone()).unwrap_or_default();
    let migrated = old["migrated"].as_bool().unwrap_or(false);
    if migrated {
        data["migrated"] = json!(true);
        data["migratedAt"] = old["migratedAt"].clone();
    }
    if state::with(|s| s.account_kind == "cloud") || (old["cloudMirror"].as_bool().unwrap_or(false) && !migrated) {
        data["cloudMirror"] = json!(true);
    }
    match idx {
        Some(i) => accounts[i] = data,
        None => accounts.push(data),
    }
    save_legacy_accounts(&accounts).await;
}

pub async fn delete_legacy_account(id: &str) {
    let accounts: Vec<Value> = legacy_accounts().await.into_iter().filter(|a| a["id"].as_str() != Some(id)).collect();
    save_legacy_accounts(&accounts).await;
    if storage::get_value("teamsync_profile")["id"].as_str() == Some(id) {
        storage::remove("teamsync_profile");
    }
    let pinned = storage::get_value(DEFAULT_ACCOUNT_KEY);
    if pinned["type"] == "legacy" && pinned["id"].as_str() == Some(id) {
        storage::remove(DEFAULT_ACCOUNT_KEY);
    }
}

fn friends_from(v: &Value) -> IndexMap<String, Friend> {
    v.as_object()
        .map(|m| m.iter().filter_map(|(k, f)| serde_json::from_value::<Friend>(f.clone()).ok().map(|f| (k.clone(), f))).collect())
        .unwrap_or_default()
}

fn requests_from(v: &Value) -> Vec<FriendRequest> {
    serde_json::from_value(v.clone()).unwrap_or_default()
}

fn set_sync_base(ids: Vec<String>) {
    SYNC_BASE.with(|b| *b.borrow_mut() = Some(ids));
}

fn friend_ids() -> Vec<String> {
    state::with(|s| s.friends.keys().cloned().collect())
}

/// Zaten arkadaş olanın isteği listede (ve öbür cihazdan gelen kayıtta) kalmasın.
fn drop_handled_requests() {
    state::with_mut(|s| {
        let friends = &s.friends;
        s.friend_requests.retain(|r| friends.get(&r.id).is_none_or(|f| f.temporary));
    });
}

fn friends_json() -> Value {
    state::with(|s| serde_json::to_value(&s.friends).unwrap_or(json!({})))
}

fn store_active_profile() {
    let v = state::with(|s| {
        json!({
            "name": s.my_name,
            "id": s.friend_id,
            "avatar": s.my_avatar,
            "avatarHash": s.my_avatar_hash,
            "requests": s.friend_requests,
        })
    });
    let mut v = v;
    v["friends"] = friends_json();
    storage::set_json("teamsync_profile", &v);
}

fn show_profile_header() {
    let (name, fid, avatar) = state::with(|s| (s.my_name.clone(), s.friend_id.clone(), s.my_avatar.clone()));
    dom::set_text_id("display-name", &name);
    dom::set_text_id("my-friend-id", &fid);
    let img = dom::by_id_as::<web_sys::HtmlImageElement>("my-avatar-img");
    match (avatar.map(|a| safe_avatar_url(&a)).filter(|a| !a.is_empty()), img) {
        (Some(a), Some(img)) => {
            img.set_src(&a);
            dom::set_display(&img, "block");
            dom::display_id("my-avatar-default", "none");
        }
        (_, img) => {
            if let Some(img) = img {
                dom::set_display(&img, "none");
            }
            dom::display_id("my-avatar-default", "flex");
        }
    }
}

fn hide_login_steps() {
    for id in ["step-auth", "step-accounts", "step-name", "step-username"] {
        dom::hide_id(id);
    }
}

fn render_my_username() {
    let u = state::with(|s| s.my_username.clone());
    dom::set_text_id("my-username", &if u.is_empty() { String::new() } else { format!("@{u}") });
    dom::class_id("my-username", "hidden", u.is_empty());
}

fn show_action_step() {
    hide_login_steps();
    dom::show_id("step-action");
    if let Some(c) = dom::qs(".login-card") {
        dom::add_class(&c, "expanded");
    }
}

pub fn login_with_legacy(acc: &Value) {
    state::with_mut(|s| {
        s.account_kind = "legacy".into();
        s.my_username.clear();
        s.account_slot = None;
        s.my_name = acc["name"].as_str().unwrap_or("").to_string();
        s.friend_id = acc["id"].as_str().unwrap_or("").to_string();
        s.my_avatar = Some(safe_avatar_ref(acc["avatar"].as_str().unwrap_or(""))).filter(|a| !a.is_empty());
        s.my_avatar_hash = acc["avatarHash"].as_str().map(str::to_string);
        s.friends = friends_from(&acc["friends"]);
        s.friend_requests = requests_from(&acc["requests"]);
    });
    crate::dm::switch_dm_account();
    render_my_username();
    if !acc["profileExt"].is_null() {
        crate::shell::profile::import_ext(&acc["profileExt"]);
    }
    store_active_profile();
    show_profile_header();
    show_action_step();
    crate::friends::render_friends();
    crate::presence::setup_global_mqtt();
}

fn shown_name(acc: &Value) -> String {
    acc["name"].as_str().filter(|n| !n.is_empty()).map_or_else(|| t("accpick.anon"), str::to_string)
}

async fn confirm_delete(acc: &Value) -> bool {
    crate::modals::confirm(&t("accpick.delete"), &tv("accpick.deleteConfirm", &[("name", &shown_name(acc))])).await
}

/// Offline/E2E first run: the classic legacy account list or the name step.
pub async fn render_accounts_list() {
    let Some(container) = dom::by_id("accounts-list") else { return };
    container.set_inner_html("");
    let accounts = legacy_accounts().await;
    if accounts.is_empty() {
        dom::hide_id("step-accounts");
        dom::show_id("step-name");
        dom::hide_id("btn-back-accounts");
        return;
    }
    for acc in accounts {
        let row = dom::create("div");
        row.set_class_name("account-row");
        let avatar = safe_avatar_url(acc["avatar"].as_str().unwrap_or(""));
        let avatar_html = if avatar.is_empty() {
            format!("<div class=\"account-row-avatar\">{}</div>", icon("user", 20))
        } else {
            format!("<img class=\"account-row-avatar\" src=\"{}\" />", escape_html(&avatar))
        };
        row.set_inner_html(&format!(
            r#"{avatar_html}<div class="account-row-info"><div class="account-row-name">{}</div><div class="account-row-id">{}</div></div>
<div class="account-row-actions"><label class="account-row-checkbox-label"><input type="checkbox" class="default-chk" {} /> {}</label>
<button class="account-row-delete-btn" type="button" title="{del}" aria-label="{del}">{}</button></div>"#,
            escape_html(acc["name"].as_str().unwrap_or("")),
            escape_html(acc["id"].as_str().unwrap_or("")),
            if acc["isDefault"].as_bool().unwrap_or(false) { "checked" } else { "" },
            escape_html(&t("accpick.auto")),
            icon("trash", 16),
            del = escape_html(&t("accpick.delete"))
        ));
        if let Some(label) = dom::qs_in(&row, ".account-row-checkbox-label") {
            dom::on_el(&label, "click", |e| dom::stop(&e));
        }
        if let Some(chk) = dom::qs_in(&row, ".default-chk") {
            let id = acc["id"].as_str().unwrap_or("").to_string();
            let chk2 = chk.clone();
            dom::on_el(&chk, "change", move |e| {
                dom::stop(&e);
                let checked = chk2.dyn_ref::<web_sys::HtmlInputElement>().is_some_and(|i| i.checked());
                let id = id.clone();
                dom::spawn(async move {
                    let mut list = legacy_accounts().await;
                    for a in list.iter_mut() {
                        if a["id"].as_str() == Some(id.as_str()) {
                            a["isDefault"] = json!(checked);
                        } else if checked {
                            a["isDefault"] = json!(false);
                        }
                    }
                    save_legacy_accounts(&list).await;
                    render_accounts_list().await;
                });
            });
        }
        if let Some(del) = dom::qs_in(&row, ".account-row-delete-btn") {
            let acc2 = acc.clone();
            dom::on_el(&del, "click", move |e| {
                dom::stop(&e);
                let acc = acc2.clone();
                dom::spawn(async move {
                    if confirm_delete(&acc).await {
                        delete_legacy_account(acc["id"].as_str().unwrap_or("")).await;
                        render_accounts_list().await;
                    }
                });
            });
        }
        let acc2 = acc.clone();
        dom::on_el(&row, "click", move |_| login_with_legacy(&acc2));
        let _ = container.append_child(&row);
    }
}

use wasm_bindgen::JsCast;

pub fn trash_icon_svg() -> &'static str {
    r#"<svg class="trash-icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
    <path class="trash-icon-lid" d="M4 6.25h16v2H4zM8.2 4.25l.7-2h6.2l.7 2z" />
    <path class="trash-icon-body" d="M6.25 8.25h11.5l-1 13.25H7.25z" />
    <path class="trash-icon-lines" d="M9.5 11v7.25M12 11v7.25M14.5 11v7.25" />
  </svg>"#
}

pub fn star_icon_svg(filled: bool) -> String {
    format!(
        r#"<svg class="star-icon" viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" focusable="false" fill="{}" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
    <polygon points="12 2.5 15.1 8.85 22 9.85 17 14.75 18.18 21.65 12 18.35 5.82 21.65 7 14.75 2 9.85 8.9 8.85" />
  </svg>"#,
        if filled { "currentColor" } else { "none" }
    )
}

// --- profile persistence ----------------------------------------------------

pub fn profile_json() -> Value {
    let mut v = state::with(|s| {
        json!({
            "name": s.my_name,
            "id": s.friend_id,
            "avatar": s.my_avatar,
            "avatarHash": s.my_avatar_hash,
            "requests": s.friend_requests,
        })
    });
    v["friends"] = friends_json();
    let ext = crate::shell::profile::export_ext();
    if !ext.is_null() {
        v["profileExt"] = ext;
    }
    v
}

/// Local copy + accounts.json + (cloud accounts) the Supabase profile row.
pub fn save_profile() {
    drop_handled_requests();
    let data = profile_json();
    storage::set_json("teamsync_profile", &data);
    // Eski tip hesap açıkken bulut hesabına ve cihaz listesine yazılmaz: önceki
    // oturumdan kalan Supabase oturumu başka bir hesaba ait olabilir.
    let cloud = state::with(|s| s.account_kind == "cloud");
    if cloud {
        sync_active_device_account();
    }
    crate::friends::render_friends();
    dom::spawn(async move {
        update_account_in_list(&data).await;
        if cloud && supabase::available() && data["id"] == state::friend_id().as_str() {
            queue_cloud_save().await;
        }
    });
}

/// Üst üste binen kayıtlar birbirini geri almasın: tek tek yazılır, kayıt
/// sürerken gelen çağrılar ardından TEK bir kayıt daha başlatır.
async fn queue_cloud_save() {
    CLOUD_AGAIN.with(|c| c.set(true));
    if CLOUD_BUSY.with(|c| c.replace(true)) {
        return;
    }
    while CLOUD_AGAIN.with(|c| c.replace(false)) {
        push_cloud_profile().await;
    }
    CLOUD_BUSY.with(|c| c.set(false));
}

async fn push_cloud_profile() {
    let owner = state::friend_id();
    // Her beklemeden sonra bakılır: iki hesabın arkadaşları karışmasın.
    let stale = || state::with(|s| s.friend_id != owner || s.account_kind != "cloud");
    if owner.is_empty() || stale() {
        return;
    }
    let Some(uid) = supabase::user_id().await else { return };
    match supabase::from("profiles").eq("id", &uid).single("friends,friend_id").await {
        Ok(row) => {
            // Oturum, kimlik değişmeden önce öbür hesaba geçmiş olabilir.
            if stale() || row["friend_id"].as_str().is_some_and(|f| !f.is_empty() && f != owner) {
                return;
            }
            if let Some(map) = row["friends"].as_object() {
                let server: Vec<String> = map.keys().cloned().collect();
                let (drop, add) = SYNC_BASE.with(|b| rules::merge_ids(b.borrow().as_deref(), &server, &friend_ids()));
                if !drop.is_empty() || !add.is_empty() {
                    let mut incoming = friends_from(&row["friends"]);
                    state::with_mut(|s| {
                        s.friends.retain(|k, _| !drop.contains(k));
                        for id in add {
                            if let Some(f) = incoming.shift_remove(&id) {
                                s.friends.insert(id, f);
                            }
                        }
                    });
                    drop_handled_requests();
                    storage::set_json("teamsync_profile", &profile_json());
                    crate::friends::render_friends();
                }
            }
        }
        Err(e) => crate::warn!("cloud friend list could not be read: {e}"),
    }
    if stale() {
        return;
    }
    drop_handled_requests();
    // Taban GÖNDERİLEN listedir: yazma sürerken yapılan çıkarma geri gelmesin.
    let sent = friend_ids();
    let (name, requests) = state::with(|s| (s.my_name.clone(), s.friend_requests.clone()));
    // Resim verisi sunucuya asla yazılmaz (`server_safe`).
    let row = json!({
        "name": name,
        "avatar": crate::profile_media::server_avatar(),
        "friends": friends_json(),
        "requests": requests,
        "updated_at": iso_now(),
    });
    match supabase::from("profiles").eq("id", &uid).update(crate::profile_media::server_safe(&row, "profiles")).await {
        Ok(()) if !stale() => set_sync_base(sent),
        Ok(()) => {}
        Err(e) => crate::error!("Supabase profile sync error: {e}"),
    }
}

pub fn iso_now() -> String {
    js_sys::Date::new_0().to_iso_string().as_string().unwrap_or_default()
}

/// Uploads the avatar to the public `avatars` bucket; returns a cache-busted URL.
pub async fn upload_avatar_to_storage(blob: web_sys::Blob) -> Option<String> {
    let uid = supabase::user_id().await?;
    let path = format!("{uid}.jpg");
    match supabase::upload("avatars", &path, blob, "image/jpeg", 3600).await {
        Ok(()) => Some(format!("{}?t={}", supabase::public_url("avatars", &path), dom::now() as u64)),
        Err(e) => {
            crate::error!("avatar upload failed: {e}");
            None
        }
    }
}

// --- device accounts ---------------------------------------------------------

pub fn device_accounts() -> Vec<Value> {
    storage::get_value(DEVICE_ACCOUNTS_KEY).as_array().cloned().unwrap_or_default()
}

fn save_device_accounts(list: &[Value]) {
    storage::set_json(DEVICE_ACCOUNTS_KEY, list);
}

fn slot_of(a: &Value) -> Option<u32> {
    a["slot"].as_u64().map(|s| s as u32)
}

pub fn active_slot() -> u32 {
    storage::get(ACTIVE_SLOT_KEY).and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0)
}

/// Bu oturumun slotu: girişte doğrulanan (JS state.deviceSlot), yoksa etkin slot.
pub fn current_slot() -> u32 {
    state::with(|s| s.account_slot).unwrap_or_else(active_slot)
}

fn slot_high() -> Option<u32> {
    storage::get(SLOT_HIGH_KEY).and_then(|s| s.trim().parse().ok())
}

fn remember_slot_used(slot: u32) {
    if !is_imported_slot(slot) && slot_high().is_none_or(|h| h < slot) {
        storage::try_set(SLOT_HIGH_KEY, &slot.to_string());
    }
}

fn default_account() -> Option<Value> {
    let v = storage::get_value(DEFAULT_ACCOUNT_KEY);
    match v["type"].as_str() {
        Some("device") if v["slot"].as_u64().is_some() => Some(v),
        Some("legacy") if v["id"].as_str().is_some_and(|i| !i.is_empty()) => Some(v),
        _ => None,
    }
}

fn is_default_ref(r: &Value) -> bool {
    match default_account() {
        Some(cur) if cur["type"] == r["type"] => {
            if r["type"] == "device" {
                cur["slot"] == r["slot"]
            } else {
                cur["id"] == r["id"]
            }
        }
        _ => false,
    }
}

fn toggle_default(r: Value) {
    if is_default_ref(&r) {
        storage::remove(DEFAULT_ACCOUNT_KEY);
    } else {
        storage::set_json(DEFAULT_ACCOUNT_KEY, &r);
    }
}

fn upsert_device_account(slot: u32, patch: Value) {
    let mut list = device_accounts();
    match list.iter().position(|a| slot_of(a) == Some(slot)) {
        Some(i) => {
            if let (Some(obj), Some(p)) = (list[i].as_object_mut(), patch.as_object()) {
                for (k, v) in p {
                    obj.insert(k.clone(), v.clone());
                }
            }
        }
        None => {
            let mut a = json!({ "slot": slot, "name": "Anonim", "avatar": null });
            if let (Some(obj), Some(p)) = (a.as_object_mut(), patch.as_object()) {
                for (k, v) in p {
                    obj.insert(k.clone(), v.clone());
                }
            }
            list.push(a);
        }
    }
    list.sort_by_key(|a| slot_of(a).unwrap_or(0));
    save_device_accounts(&list);
}

pub fn sync_active_device_account() {
    let (n, a, i) = state::with(|s| (s.my_name.clone(), s.my_avatar.clone(), s.friend_id.clone()));
    upsert_device_account(current_slot(), json!({ "name": n, "avatar": a, "id": i }));
}

/// Accounts of this device for the settings panel.
pub async fn list_for_settings() -> Vec<Value> {
    let (kind, fid) = state::with(|s| (s.account_kind.clone(), s.friend_id.clone()));
    let active = current_slot();
    let all: Vec<Value> = device_accounts()
        .iter()
        .map(|a| {
            let slot = slot_of(a).unwrap_or(0);
            json!({
                "slot": slot,
                "name": a["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Anonim"),
                "id": a["id"].as_str().unwrap_or(""),
                "kind": if is_imported_slot(slot) { "code" } else { "local" },
                "lastUsed": a["lastUsed"].as_f64().unwrap_or(0.0),
                "active": kind == "cloud" && slot == active,
            })
        })
        .collect();
    // Aynı kimlik iki yuvada görünüyorsa tek satır: etkin olan, yoksa en son
    // kullanılan. Öteki yuvanın verisine dokunulmaz.
    let mut out: Vec<Value> = Vec::new();
    for row in &all {
        match out.iter().position(|d| d["id"] == row["id"] && row["id"] != "") {
            None => out.push(row.clone()),
            Some(i) => {
                let is_active = |v: &Value| v["active"].as_bool().unwrap_or(false);
                if is_active(row) || (!is_active(&out[i]) && row["lastUsed"].as_f64() > out[i]["lastUsed"].as_f64()) {
                    out[i] = row.clone();
                }
            }
        }
    }
    for acc in legacy_accounts().await {
        let id = acc["id"].as_str().unwrap_or("");
        if !is_listed_legacy(&acc) || all.iter().any(|d| d["id"].as_str() == Some(id)) {
            continue;
        }
        out.push(json!({ "name": acc["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Anonim"), "id": id, "kind": "legacy", "active": kind == "legacy" && id == fid }));
    }
    out
}

/// Kendi başka cihazımdan gelen "bu cihazdan çıkış yap". Hesap buraya kodla
/// eklendiyse kod da unutulur; yoksa tek tıkla yeniden girilebilirdi.
pub async fn remote_sign_out() {
    let slot = state::with(|s| s.account_slot);
    if supabase::available() {
        supabase::sign_out().await;
    }
    if let Some(slot) = slot.filter(|s| is_imported_slot(*s)) {
        let left: Vec<Value> = device_accounts().into_iter().filter(|a| slot_of(a) != Some(slot)).collect();
        save_device_accounts(&left);
        bridge::forget_imported_account(slot).await;
        let fid = state::friend_id();
        if !fid.is_empty() {
            bridge::account_identity(&fid, "delete", None).await;
        }
        crate::space::crypto::forget_identity();
        if active_slot() == slot {
            storage::remove(ACTIVE_SLOT_KEY);
        }
        if is_default_ref(&json!({ "type": "device", "slot": slot })) {
            storage::remove(DEFAULT_ACCOUNT_KEY);
        }
    }
    dom::hide_id("settings-modal");
    if crate::room::in_room() {
        crate::room::disconnect_app();
    }
    dom::click_id("btn-logout");
}

fn set_auth_status(msg: &str, is_error: bool) {
    if let Some(el) = dom::by_id("auth-status-text") {
        // Kalırsa dil uygulanınca hata metninin üzerine ilk metin yazılıyordu.
        dom::remove_attr(&el, "data-i18n");
        dom::set_text(&el, msg);
        dom::set_style(&el, "color", if is_error { "#f87171" } else { "" });
    }
    dom::class_id("auth-visual", "error", is_error);
    dom::class_id("btn-retry-auth", "hidden", !is_error);
    dom::class_id("btn-auth-accounts", "hidden", !is_error);
}

/// Legacy profile → new cloud account in an unused device slot (friend id kept).
pub async fn migrate_legacy_account() -> Result<u32, String> {
    let (kind, fid) = state::with(|s| (s.account_kind.clone(), s.friend_id.clone()));
    if kind != "legacy" || fid.is_empty() {
        return Err(t("settings.migrateNotLegacy"));
    }
    if !supabase::available() {
        return Err(t("auth.serverConfigMissing"));
    }
    let list = device_accounts();
    if list.iter().any(|a| a["id"].as_str() == Some(fid.as_str())) {
        return Err(t("settings.migrateAlready"));
    }
    if list.len() >= MAX_DEVICE_ACCOUNTS {
        return Err(t("auth.accountLimit"));
    }
    match migrate_to_cloud(&fid, &list).await {
        Ok(slot) => Ok(slot),
        Err(e) => {
            // Arama sırasında açılan oturum kalırsa sonraki açılışta yanlış yuvaya yazılır.
            supabase::sign_out().await;
            Err(e)
        }
    }
}

async fn migrate_to_cloud(fid: &str, list: &[Value]) -> Result<u32, String> {
    let used: Vec<u32> = list.iter().filter_map(slot_of).collect();
    let (name, avatar, requests) = state::with(|s| (if s.my_name.is_empty() { "Anonim".to_string() } else { s.my_name.clone() }, s.my_avatar.clone(), s.friend_requests.clone()));
    let mut found: Option<(u32, String)> = None;
    for s in 0..50u32 {
        if used.contains(&s) {
            continue;
        }
        let creds = bridge::get_device_credentials(s).await.ok_or("no credentials")?;
        let email = creds["email"].as_str().unwrap_or("");
        let password = creds["password"].as_str().unwrap_or("");
        match supabase::sign_in_with_password(email, password).await {
            Ok(_) => continue, // slot already has a cloud account: never overwrite it
            Err(e) if e.is_unreachable() => return Err(t("auth.serverUnreachable")),
            Err(_) => {}
        }
        let (session, user) = supabase::sign_up(email, password, &name).await.map_err(|e| e.message)?;
        if session.is_none() {
            return Err(t("auth.emailConfirmationPending"));
        }
        found = Some((s, user["id"].as_str().unwrap_or("").to_string()));
        break;
    }
    let Some((slot, user_id)) = found else { return Err(t("auth.accountLimit")) };
    let mut row = json!({
        "id": user_id,
        "name": name,
        "friend_id": fid,
        "avatar": avatar.clone().filter(|a| crate::profile_media::is_legacy_url(a)),
        "requests": requests,
        "updated_at": iso_now(),
    });
    row["friends"] = friends_json();
    let ext = crate::shell::profile::export_ext();
    if !ext.is_null() {
        row["profile_ext"] = ext;
    }
    if let Err(e) = supabase::from("profiles").upsert(crate::profile_media::server_safe(&row, "profiles"), "id").await {
        return Err(if e.code == "23505" { t("settings.migrateIdTaken") } else { e.message });
    }
    state::with_mut(|s| {
        s.account_kind = "cloud".into();
        s.account_slot = Some(slot);
        s.supabase_user_id = Some(user_id.clone());
    });
    set_sync_base(friend_ids());
    remember_slot_used(slot);
    storage::set(ACTIVE_SLOT_KEY, &slot.to_string());
    storage::set_json(DEFAULT_ACCOUNT_KEY, &json!({ "type": "device", "slot": slot }));
    upsert_device_account(slot, json!({ "name": name, "avatar": avatar, "id": fid, "lastUsed": dom::now_ms() }));
    // Eski kayıt silinmez (yedek); "taşındı" diye işaretlenip listeden düşer.
    let mut stored = legacy_accounts().await;
    if let Some(e) = stored.iter_mut().find(|a| a["id"].as_str() == Some(fid)) {
        e["migrated"] = json!(true);
        e["migratedAt"] = json!(iso_now());
        save_legacy_accounts(&stored).await;
    }
    register_device_account(&user_id).await;
    Ok(slot)
}

/// Which account was opened on which device (public.device_accounts).
async fn register_device_account(user_id: &str) {
    if user_id.is_empty() {
        return;
    }
    let Some(info) = bridge::get_device_info().await else { return };
    let Some(device_id) = info["deviceId"].as_str() else { return };
    let (fid, name) = state::with(|s| (s.friend_id.clone(), s.my_name.clone()));
    let row = json!({
        "device_id": device_id,
        "user_id": user_id,
        "friend_id": if fid.is_empty() { Value::Null } else { json!(fid) },
        "account_name": if name.is_empty() { Value::Null } else { json!(name) },
        "kind": if is_imported_slot(current_slot()) { "code" } else { "local" },
        "app_version": info["appVersion"],
        "device_name": info["deviceName"],
        "os_name": info["osName"],
        "os_release": info["osRelease"],
        "arch": info["arch"],
        "cpu": info["cpu"],
        "cpu_cores": info["cpuCores"],
        "ram_gb": info["ramGb"],
        "device_first_seen": info["firstSeen"],
        "last_seen": iso_now(),
    });
    match supabase::from("device_accounts").upsert(row, "device_id,user_id").await {
        Ok(()) => crate::log!("device registered in Supabase: {device_id}"),
        Err(e) => crate::warn!("device registry could not be written: {e}"),
    }
}

/// Signs in the given (or default/last used) slot. With `auto` and no
/// account on this device yet, the account chooser is shown instead of
/// silently creating a new account.
pub async fn device_login(slot: Option<u32>, auto: bool) {
    let slot = slot.unwrap_or_else(|| match default_account() {
        Some(d) if d["type"] == "device" => d["slot"].as_u64().unwrap_or(0) as u32,
        _ => active_slot(),
    });
    hide_login_steps();
    dom::show_id("step-auth");
    if !supabase::available() {
        set_auth_status(&t("auth.serverConfigMissing"), true);
        return;
    }
    set_auth_status(&t("auth.verifyingDevice"), false);
    let result: Result<Option<Value>, supabase::Error> = async {
        let Some(creds) = bridge::get_device_credentials(slot).await else {
            return Err(supabase::Error { status: 400, code: String::new(), message: t("auth.codeInvalid"), network: false });
        };
        let email = creds["email"].as_str().unwrap_or("").to_string();
        let password = creds["password"].as_str().unwrap_or("").to_string();
        let mut res = supabase::sign_in_with_password(&email, &password).await;
        // Yarıda kalmış giriş kodu yenileme: parola sunucuda değişmiş ama burada
        // kaydedilmemiş olabilir. Yeni parola tutarsa tamamlanır, eski tuttuysa iptal.
        if let Some(pending) = creds["pendingPassword"].as_str() {
            match &res {
                Ok(_) => {
                    bridge::code_rotation(slot, "abort").await;
                }
                Err(e) if !e.is_unreachable() => {
                    let retry = supabase::sign_in_with_password(&email, pending).await;
                    if retry.is_ok() {
                        bridge::code_rotation(slot, "commit").await;
                        res = retry;
                    }
                }
                Err(_) => {}
            }
        }
        match res {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.is_unreachable() => Err(e),
            Err(_) => {
                if is_imported_slot(slot) {
                    // Daha önce çalışmış kod tutmuyorsa kaynak cihazda yenilenmiştir.
                    let known = device_accounts().iter().any(|a| slot_of(a) == Some(slot));
                    if !known {
                        bridge::forget_imported_account(slot).await;
                    }
                    let key = if known { "net.codeExpired" } else { "auth.codeNotFound" };
                    return Err(supabase::Error { status: 404, code: String::new(), message: t(key), network: false });
                }
                if auto && device_accounts().is_empty() {
                    let legacy = legacy_accounts().await.iter().filter(|a| is_listed_legacy(a)).count();
                    if legacy == 0 {
                        render_device_accounts().await;
                        return Ok(None);
                    }
                }
                set_auth_status(&t("auth.creatingAccount"), false);
                let (session, _) = supabase::sign_up(&email, &password, "Anonim").await?;
                match session {
                    Some(s) => Ok(Some(s)),
                    None => Err(supabase::Error { status: 400, code: String::new(), message: t("auth.emailConfirmationPending"), network: false }),
                }
            }
        }
    }
    .await;
    match result {
        Ok(Some(session)) => {
            storage::set(ACTIVE_SLOT_KEY, &slot.to_string());
            let uid = session["user"]["id"].as_str().unwrap_or("").to_string();
            load_supabase_profile(&uid, Some(slot)).await;
        }
        Ok(None) => {}
        Err(e) => {
            crate::error!("device login error: {e}");
            set_auth_status(&if e.is_unreachable() { t("auth.serverUnreachable") } else { format!("{}{}", t("auth.loginFailed"), e.message) }, true);
        }
    }
}

async fn delete_device_account(slot: u32) {
    let accounts = device_accounts();
    let Some(account) = accounts.iter().find(|a| slot_of(a) == Some(slot)).cloned() else { return };
    if !confirm_delete(&account).await {
        return;
    }
    remember_slot_used(slot);
    let mut remaining: Vec<Value> = accounts.into_iter().filter(|a| slot_of(a) != Some(slot)).collect();
    save_device_accounts(&remaining);
    if is_imported_slot(slot) {
        bridge::forget_imported_account(slot).await;
        // Kodla eklenen hesabın kimlik anahtarları da bu cihazda kalmasın.
        if let Some(id) = account["id"].as_str().filter(|i| !i.is_empty() && *i != state::friend_id()) {
            bridge::account_identity(id, "delete", None).await;
        }
    }
    if active_slot() == slot {
        remaining.sort_by_key(|a| slot_of(a).unwrap_or(0));
        match remaining.first().and_then(slot_of) {
            Some(s) => storage::set(ACTIVE_SLOT_KEY, &s.to_string()),
            None => storage::remove(ACTIVE_SLOT_KEY),
        }
    }
    if is_default_ref(&json!({ "type": "device", "slot": slot })) {
        storage::remove(DEFAULT_ACCOUNT_KEY);
    }
    render_device_accounts().await;
}

fn update_account_limit_ui(count: usize) {
    dom::set_text_id("accounts-limit-note", &tv("auth.accountCount", &[("n", &count), ("max", &MAX_DEVICE_ACCOUNTS)]));
    dom::class_id("btn-new-account", "is-limit", count >= MAX_DEVICE_ACCOUNTS);
}

/// "Switch account": accounts opened on this device + legacy profiles.
pub async fn render_device_accounts() {
    let Some(container) = dom::by_id("accounts-list") else { return };
    hide_login_steps();
    dom::show_id("step-accounts");
    container.set_inner_html("");
    let device = device_accounts();
    update_account_limit_ui(device.len());
    let legacy: Vec<Value> = legacy_accounts()
        .await
        .into_iter()
        .filter(|a| is_listed_legacy(a) && !device.iter().any(|d| d["id"] == a["id"]))
        .collect();
    if device.is_empty() && legacy.is_empty() {
        let empty = dom::create_with("div", "muted", "");
        dom::set_style(&empty, "text-align", "center");
        dom::set_style(&empty, "padding", "16px");
        dom::set_style(&empty, "line-height", "1.5");
        dom::set_text(&empty, &t("auth.noAccountsHint"));
        let _ = container.append_child(&empty);
        return;
    }
    let active = active_slot();
    let rows: Vec<(Value, bool)> = device.into_iter().map(|a| (a, true)).chain(legacy.into_iter().map(|a| (a, false))).collect();
    for (acc, is_device) in rows {
        let slot = slot_of(&acc).unwrap_or(0);
        let default_ref = if is_device { json!({ "type": "device", "slot": slot }) } else { json!({ "type": "legacy", "id": acc["id"] }) };
        let is_default = is_default_ref(&default_ref);
        let mut suffix: Vec<String> = Vec::new();
        if is_device && slot == active {
            suffix.push(t("accpick.lastUsed"));
        }
        if is_default {
            suffix.push(t("accpick.main"));
        }
        let suffix = if suffix.is_empty() { String::new() } else { format!(" · {}", suffix.join(" · ")) };
        let avatar = safe_avatar_url(acc["avatar"].as_str().unwrap_or(""));
        let avatar_html = if avatar.is_empty() {
            format!("<div class=\"account-row-avatar\">{}</div>", icon("user", 20))
        } else {
            format!("<img class=\"account-row-avatar\" src=\"{}\" />", escape_html(&avatar))
        };
        let id_text = if !is_device {
            tv("accpick.legacy", &[("id", &acc["id"].as_str().unwrap_or(""))]) + &suffix
        } else if is_imported_slot(slot) {
            t("accpick.imported") + &suffix
        } else {
            tv("accpick.deviceSlot", &[("n", &(slot + 1))]) + &suffix
        };
        let (star, del) = (escape_html(&t(if is_default { "accpick.mainUnset" } else { "accpick.makeMain" })), escape_html(&t("accpick.delete")));
        let row = dom::create("div");
        row.set_class_name("account-row");
        row.set_inner_html(&format!(
            r#"{avatar_html}<div class="account-row-info"><div class="account-row-name">{}</div><div class="account-row-id">{}</div></div>
<div class="account-row-actions"><button class="account-row-star-btn{}" type="button" title="{star}" aria-label="{star}" aria-pressed="{is_default}">{}</button>
<button class="account-row-delete-btn" type="button" title="{del}" aria-label="{del}">{}</button></div>"#,
            escape_html(&shown_name(&acc)),
            escape_html(&id_text),
            if is_default { " is-default" } else { "" },
            star_icon_svg(is_default),
            icon("trash", 16)
        ));
        if is_device && slot == active {
            dom::set_style(&row, "border", "1px solid var(--acc)");
        }
        if let Some(star) = dom::qs_in(&row, ".account-row-star-btn") {
            let r = default_ref.clone();
            dom::on_el(&star, "click", move |e| {
                dom::prevent(&e);
                dom::stop(&e);
                toggle_default(r.clone());
                dom::spawn(render_device_accounts());
            });
        }
        if let Some(del) = dom::qs_in(&row, ".account-row-delete-btn") {
            let acc2 = acc.clone();
            dom::on_el(&del, "click", move |e| {
                dom::prevent(&e);
                dom::stop(&e);
                let acc = acc2.clone();
                dom::spawn(async move {
                    if is_device {
                        delete_device_account(slot).await;
                    } else if confirm_delete(&acc).await {
                        delete_legacy_account(acc["id"].as_str().unwrap_or("")).await;
                        render_device_accounts().await;
                    }
                });
            });
        }
        let acc2 = acc.clone();
        dom::on_el(&row, "click", move |_| {
            if is_device {
                dom::spawn(device_login(Some(slot), false));
            } else {
                login_with_legacy(&acc2);
            }
        });
        let _ = container.append_child(&row);
    }
}

/// Start-up: pinned legacy profile, E2E offline mode, existing session or device login.
pub async fn check_session(e2e_offline: bool) {
    if let Some(d) = default_account().filter(|d| d["type"] == "legacy") {
        let id = d["id"].as_str().unwrap_or("").to_string();
        if let Some(acc) = legacy_accounts().await.into_iter().find(|a| a["id"].as_str() == Some(id.as_str()) && is_listed_legacy(a)) {
            login_with_legacy(&acc);
            return;
        }
        storage::remove(DEFAULT_ACCOUNT_KEY);
    }
    if !supabase::available() && e2e_offline {
        dom::hide_id("step-auth");
        render_accounts_list().await;
        return;
    }
    if !supabase::available() {
        dom::show_id("step-auth");
        set_auth_status(&t("auth.serverConfigMissing"), true);
        return;
    }
    let mut session = supabase::session().await;
    // Saklı oturum sunucuda iptal edilmiş olabilir (kod yenilendi, uzaktan çıkış).
    // Sunucu tanımıyorsa atılır, saklı kodla yeniden girilir; ağ hatasında kalır.
    if session.is_some() {
        if let Err(e) = supabase::fetch_user().await {
            if !e.is_unreachable() {
                crate::warn!("stored session rejected by the server: {e}");
                supabase::sign_out().await;
                session = None;
            }
        }
    }
    let Some(session) = session else { return device_login(None, true).await };
    // Sabitlenmiş ana hesap, saklı oturumdan önce gelir.
    let pinned = default_account().filter(|d| d["type"] == "device").and_then(|d| slot_of(&d));
    if let Some(p) = pinned.filter(|p| *p != active_slot() && device_accounts().iter().any(|a| slot_of(a) == Some(*p))) {
        return device_login(Some(p), true).await;
    }
    // Oturum, "etkin yuva" işaretçisine körü körüne değil e-postasıyla eşlenir.
    match find_slot_for_session(&session).await {
        Some(slot) => load_supabase_profile(session["user"]["id"].as_str().unwrap_or(""), Some(slot)).await,
        None => device_login(None, true).await,
    }
}

async fn find_slot_for_session(session: &Value) -> Option<u32> {
    let email = session["user"]["email"].as_str().unwrap_or("").to_lowercase();
    if email.is_empty() {
        return None;
    }
    let mut slots = vec![active_slot()];
    slots.extend(device_accounts().iter().filter_map(slot_of).filter(|s| *s != slots[0]).collect::<Vec<_>>());
    for s in slots {
        let creds = bridge::get_device_credentials(s).await;
        if creds.is_some_and(|c| c["email"].as_str().unwrap_or("").to_lowercase() == email) {
            return Some(s);
        }
    }
    None
}

async fn load_supabase_profile(user_id: &str, slot: Option<u32>) {
    let r: Result<(), supabase::Error> = async {
        let mut res = supabase::from("profiles").eq("id", user_id).single("*").await;
        if matches!(&res, Err(e) if e.code == "PGRST116") {
            // The DB trigger may still be creating the row.
            dom::sleep(500).await;
            res = supabase::from("profiles").eq("id", user_id).single("*").await;
        }
        match res {
            Ok(profile) => {
                ensure_username_then_login(user_id, profile, slot).await;
                Ok(())
            }
            Err(_) => {
                crate::warn!("profile not found, creating a default one");
                let user = supabase::get_user().await.unwrap_or(Value::Null);
                let nickname = user["user_metadata"]["display_name"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| user["email"].as_str().and_then(|e| e.split('@').next()).map(str::to_string))
                    .unwrap_or_else(|| "Anonim".into());
                let new_profile = json!({
                    "id": user_id,
                    "name": nickname,
                    "friend_id": format!("KNK-{}", crate::util::uuid().to_uppercase()),
                    "avatar": null,
                    "friends": {},
                    "requests": [],
                });
                if let Err(e) = supabase::from("profiles").insert(json!([new_profile.clone()])).await {
                    crate::warn!("profile insert failed, trying one last fetch: {e}");
                    let p = supabase::from("profiles").eq("id", user_id).single("*").await.map_err(|_| e)?;
                    ensure_username_then_login(user_id, p, slot).await;
                    return Ok(());
                }
                ensure_username_then_login(user_id, new_profile, slot).await;
                Ok(())
            }
        }
    }
    .await;
    if let Err(e) = r {
        crate::error!("load profile error: {e}");
        toast::show(&format!("{}{}", t("toast.profileLoadError"), e.message), Kind::Danger);
        dom::show_id("step-auth");
        set_auth_status(&format!("{}{}", t("auth.profileLoadFailed"), e.message), true);
    }
}

// ---- Benzersiz kullanıcı adı + takma ad -------------------------------------
// Bulut hesabının kullanıcı adı yoksa giriş tamamlanmadan bir kez sorulur.
// Benzersizliği sunucu sağlar (supabase/usernames.sql). Tablo yoksa ya da
// sunucuya ulaşılamıyorsa giriş ENGELLENMEZ, bir sonraki girişte sorulur.

async fn fetch_my_username(user_id: &str) -> supabase::Result<Option<String>> {
    let rows = supabase::from("usernames").eq("user_id", user_id).limit(1).select("username").await?;
    Ok(rows[0]["username"].as_str().map(str::to_string))
}

async fn ensure_username_then_login(user_id: &str, profile: Value, slot: Option<u32>) {
    let res = fetch_my_username(user_id).await;
    let name = match res {
        Ok(None) => {
            state::with_mut(|s| s.my_username.clear());
            return show_username_step(user_id, profile, slot);
        }
        Ok(Some(n)) => n,
        Err(e) => {
            crate::warn!("username could not be read, login continues: {e}");
            String::new()
        }
    };
    state::with_mut(|s| s.my_username = name);
    login_with_profile_data(&profile, user_id, slot);
}

fn set_uname_status(text: &str, kind: &str) {
    if let Some(el) = dom::by_id("uname-status") {
        dom::set_text(&el, text);
        el.set_class_name(&if kind.is_empty() { "uname-status".to_string() } else { format!("uname-status is-{kind}") });
    }
}

fn check_username_soon() {
    dom::clear_timeout(UNAME_TIMER.with(|c| c.get()));
    let seq = UNAME_SEQ.with(|c| {
        c.set(c.get() + 1);
        c.get()
    });
    let v = dom::value("uname-input").trim().to_string();
    if v.is_empty() {
        return set_uname_status("", "");
    }
    if !rules::valid_username(&v) {
        return set_uname_status(&t("uname.invalid"), "bad");
    }
    set_uname_status(&t("uname.checking"), "");
    let id = dom::set_timeout(400, move || {
        dom::spawn(async move {
            let res = supabase::rpc("username_available", json!({ "p_name": v })).await;
            if UNAME_SEQ.with(|c| c.get()) != seq {
                return;
            }
            match res.ok().and_then(|r| r.as_bool()) {
                Some(true) => set_uname_status(&t("uname.available"), "ok"),
                Some(false) => set_uname_status(&t("uname.taken"), "bad"),
                None => set_uname_status("", ""),
            }
        })
    });
    UNAME_TIMER.with(|c| c.set(id));
}

fn show_username_step(user_id: &str, profile: Value, slot: Option<u32>) {
    let current = profile["name"].as_str().filter(|n| *n != "Anonim").unwrap_or("").to_string();
    UNAME.with(|u| *u.borrow_mut() = Some(UsernameStep { user_id: user_id.into(), profile, slot }));
    hide_login_steps();
    dom::show_id("step-username");
    dom::set_value("uname-nick", &current);
    dom::set_value("uname-input", &rules::suggest_username(&current));
    dom::focus_id("uname-input");
    check_username_soon();
}

async fn submit_username() {
    // Enter basılı tutulunca birden çok istek gitmesin.
    if UNAME.with(|u| u.borrow().is_none()) || UNAME_BUSY.with(|b| b.get()) {
        return;
    }
    let uname = dom::value("uname-input").trim().to_string();
    if !rules::valid_username(&uname) {
        set_uname_status(&t("uname.invalid"), "bad");
        dom::focus_id("uname-input");
        return;
    }
    let nick = dom::value("uname-nick").replace(['\r', '\n', '\t'], " ");
    let nick = String::from_utf16_lossy(&nick.trim().encode_utf16().take(20).collect::<Vec<_>>());
    let nick = if nick.is_empty() { uname.clone() } else { nick };
    // Süren uygunluk denetiminin yanıtı sonucu ezmesin.
    UNAME_SEQ.with(|c| c.set(c.get() + 1));
    dom::clear_timeout(UNAME_TIMER.with(|c| c.get()));
    UNAME_BUSY.with(|b| b.set(true));
    let lock = |on: bool| {
        if let Some(b) = dom::by_id("uname-submit") {
            crate::js::set(b.as_ref(), "disabled", on);
        }
    };
    lock(true);
    let res = supabase::rpc("claim_username", json!({ "p_name": uname })).await;
    match res.as_ref().map(|v| v.as_str().unwrap_or("")) {
        Ok("taken") => {
            set_uname_status(&t("uname.taken"), "bad");
            dom::focus_id("uname-input");
        }
        Ok("invalid") => set_uname_status(&t("uname.invalid"), "bad"),
        Ok(r @ ("ok" | "already")) => finish_username(&uname, &nick, r == "ok").await,
        other => {
            crate::error!("username could not be claimed: {other:?}");
            let offline = matches!(&res, Err(e) if e.is_unreachable());
            set_uname_status(&t(if offline { "auth.serverUnreachable" } else { "uname.failed" }), "bad");
        }
    }
    UNAME_BUSY.with(|b| b.set(false));
    lock(false);
}

async fn finish_username(uname: &str, nick: &str, claimed: bool) {
    // "Hesap seçimine dön" bu arada basılmış olabilir.
    let Some(UsernameStep { user_id, mut profile, slot }) = UNAME.with(|u| u.borrow_mut().take()) else { return };
    // 'already': hesap adını başka cihazdan almış; GERÇEK ad okunur, okunamazsa
    // yayınlanmaz (arkadaşlar ilk gördüğünü sabitler).
    let mine = fetch_my_username(&user_id).await.ok().flatten().or_else(|| claimed.then(|| uname.to_string()));
    state::with_mut(|s| s.my_username = mine.unwrap_or_default());
    if profile["name"] != nick {
        if let Err(e) = supabase::from("profiles").eq("id", &user_id).update(json!({ "name": nick })).await {
            crate::warn!("nickname not saved, the next profile save will: {e}");
        }
        profile["name"] = json!(nick);
    }
    set_uname_status("", "");
    login_with_profile_data(&profile, &user_id, slot);
}

fn login_with_profile_data(profile: &Value, user_id: &str, slot: Option<u32>) {
    // Profil yalnızca oturumu gerçekten açan yuvaya yazılır.
    let slot = slot.unwrap_or_else(active_slot);
    storage::set(ACTIVE_SLOT_KEY, &slot.to_string());
    remember_slot_used(slot);
    state::with_mut(|s| {
        s.account_kind = "cloud".into();
        s.account_slot = Some(slot);
        s.supabase_user_id = Some(user_id.to_string());
        s.my_name = profile["name"].as_str().unwrap_or("").to_string();
        s.friend_id = profile["friend_id"].as_str().unwrap_or("").to_string();
        // Sunucudaki avatar yalnızca eski kova adresi olabilir; güncel olan aşağıda.
        s.my_avatar = Some(safe_avatar_ref(profile["avatar"].as_str().unwrap_or(""))).filter(|a| !a.is_empty());
        s.my_avatar_hash = None;
        s.friends = friends_from(&profile["friends"]);
        s.friend_requests = requests_from(&profile["requests"]);
    });
    set_sync_base(profile["friends"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default());
    crate::dm::switch_dm_account();
    if !profile["profile_ext"].is_null() {
        crate::shell::profile::import_ext(&profile["profile_ext"]);
    }
    let own = crate::shell::profile::mine().avatar_ref;
    if crate::profile_media::is_ref(&own) {
        state::with_mut(|s| s.my_avatar = Some(own));
    }
    store_active_profile();
    show_profile_header();
    show_action_step();
    render_my_username();
    // Yanlış yuvaya yazılmış eski kimlik burada düzelir.
    let (n, a, i) = state::with(|s| (s.my_name.clone(), s.my_avatar.clone(), s.friend_id.clone()));
    upsert_device_account(slot, json!({ "name": n, "avatar": a, "id": i, "lastUsed": dom::now_ms() }));
    let uid = profile["id"].as_str().unwrap_or(user_id).to_string();
    dom::spawn(async move { register_device_account(&uid).await });
    crate::friends::render_friends();
    crate::presence::setup_global_mqtt();
    // Bu cihazda bu hesapla ilk girişse mesaj yedeğini geri yükler.
    dom::set_timeout(0, crate::msg_backup::start);
}

/// First-run name step (offline / legacy mode).
pub fn create_legacy_from_name(name: &str) {
    let n = if name.trim().is_empty() { "Anonim".to_string() } else { name.trim().to_string() };
    state::with_mut(|s| {
        s.account_kind = "legacy".into();
        s.my_username.clear();
        s.account_slot = None;
        s.my_name = n.clone();
        s.friend_id = format!("KNK-{}", crate::util::uuid().to_uppercase());
    });
    crate::dm::switch_dm_account();
    render_my_username();
    dom::set_text_id("display-name", &n);
    dom::set_text_id("my-friend-id", &state::friend_id());
    save_profile();
    crate::presence::setup_global_mqtt();
    dom::hide_id("step-name");
    dom::show_id("step-action");
    if let Some(c) = dom::qs(".login-card") {
        dom::add_class(&c, "expanded");
    }
}

pub fn new_account_clicked() {
    if supabase::available() {
        let list = device_accounts();
        if list.len() >= MAX_DEVICE_ACCOUNTS {
            toast::show(&t("auth.accountLimit"), Kind::Warn);
            return;
        }
        let local: Vec<u32> = list.iter().filter_map(slot_of).filter(|s| !is_imported_slot(*s)).collect();
        let next = rules::next_fresh_slot(slot_high(), &local);
        remember_slot_used(next);
        dom::spawn(device_login(Some(next), false));
        return;
    }
    dom::hide_id("step-accounts");
    dom::show_id("step-name");
    dom::show_id("btn-back-accounts");
}

fn show_code_error(msg: &str) {
    if let Some(el) = dom::by_id("code-login-error") {
        dom::set_text(&el, msg);
        dom::toggle_class(&el, "hidden", msg.is_empty());
    }
}

pub async fn submit_code_login() {
    if !supabase::available() {
        show_code_error(&t("auth.serverConfigMissing"));
        return;
    }
    let code: String = dom::value("code-login-input").chars().filter(|c| !c.is_whitespace()).collect();
    if code.is_empty() {
        return;
    }
    let res = bridge::import_account_code(&code).await;
    if res["ok"].as_bool() != Some(true) {
        show_code_error(&t(if res["error"] == "storage" { "auth.codeStorageFailed" } else { "auth.codeInvalid" }));
        return;
    }
    let slot = res["slot"].as_u64().unwrap_or(0) as u32;
    let list = device_accounts();
    if !list.iter().any(|a| slot_of(a) == Some(slot)) && list.len() >= MAX_DEVICE_ACCOUNTS {
        if res["local"].as_bool() != Some(true) {
            bridge::forget_imported_account(slot).await;
        }
        show_code_error(&t("auth.accountLimit"));
        return;
    }
    dom::set_value("code-login-input", "");
    show_code_error("");
    dom::hide_id("code-login-box");
    device_login(Some(slot), false).await;
    let auth_error = dom::by_id("step-auth").is_some_and(|e| !dom::is_hidden(&e)) && dom::by_id("btn-retry-auth").is_some_and(|e| !dom::is_hidden(&e));
    if auth_error && is_imported_slot(slot) && !device_accounts().iter().any(|a| slot_of(a) == Some(slot)) {
        let msg = dom::by_id("auth-status-text").map(|e| dom::text_of(&e)).unwrap_or_default();
        render_device_accounts().await;
        dom::show_id("code-login-box");
        show_code_error(&msg);
    }
}

pub async fn logout() {
    crate::signaling::stop();
    crate::presence::shutdown(true);
    if supabase::available() {
        supabase::sign_out().await;
    }
    storage::remove("teamsync_profile");
    state::with_mut(|s| {
        s.account_kind.clear();
        s.account_slot = None;
        s.my_username.clear();
        s.my_name.clear();
        s.friend_id.clear();
        s.my_avatar = None;
        s.my_avatar_hash = None;
        s.friends.clear();
        s.friend_requests.clear();
    });
    SYNC_BASE.with(|b| *b.borrow_mut() = None);
    crate::dm::switch_dm_account();
    render_my_username();
    dom::hide_id("step-action");
    if let Some(c) = dom::qs(".login-card") {
        dom::remove_class(&c, "expanded");
    }
    render_device_accounts().await;
}

pub fn bind() {
    dom::on_click("btn-retry-auth", |_| dom::spawn(device_login(None, true)));
    dom::on_click("btn-auth-accounts", |_| dom::spawn(render_device_accounts()));
    dom::on_click("btn-next-name", |_| create_legacy_from_name(&dom::value("name")));
    dom::on_click("btn-new-account", |_| new_account_clicked());
    dom::on_id("uname-input", "input", |_| check_username_soon());
    dom::on_click("uname-submit", |_| dom::spawn(submit_username()));
    for id in ["uname-input", "uname-nick"] {
        dom::on_id(id, "keydown", |e| {
            if dom::key_of(&e) == "Enter" {
                dom::prevent(&e);
                dom::spawn(submit_username());
            }
        });
    }
    // Yanlışlıkla açılan yeni hesap / yanlış kod: hesap listesine dönülebilsin.
    dom::on_click("uname-back", |_| {
        UNAME.with(|u| *u.borrow_mut() = None);
        set_uname_status("", "");
        dom::spawn(async {
            supabase::sign_out().await;
            render_device_accounts().await;
        });
    });
    dom::on_click("btn-code-login", |_| {
        let Some(b) = dom::by_id("code-login-box") else { return };
        let open = !dom::has_class(&b, "hidden");
        dom::toggle_class(&b, "hidden", open);
        show_code_error("");
        if !open {
            dom::focus_id("code-login-input");
        }
    });
    dom::on_click("code-login-submit", |_| dom::spawn(submit_code_login()));
    dom::on_id("code-login-input", "keydown", |e| {
        if let Some(k) = dom::as_kb(&e) {
            if k.key() == "Enter" && !k.shift_key() {
                dom::prevent(&e);
                dom::spawn(submit_code_login());
            }
        }
    });
    dom::on_click("btn-back-accounts", |_| {
        dom::hide_id("step-name");
        dom::show_id("step-accounts");
        dom::spawn(render_accounts_list());
    });
    dom::on_click("btn-logout", |_| dom::spawn(logout()));
    let copy_id = |_| {
        let p = dom::copy_to_clipboard(&state::friend_id());
        dom::spawn(async move {
            if crate::js::await_promise(p).await.is_ok() {
                toast::show(&t("toast.idCopied"), Kind::Ok);
            }
        });
    };
    dom::on_click("my-friend-id", copy_id);
    dom::on_click("btn-copy-friend-id", copy_id);
    dom::on_click("btn-edit-name", |_| {
        dom::set_value("edit-name-input", &state::my_name());
        dom::show_id("edit-name-modal");
        dom::focus_id("edit-name-input");
    });
    dom::on_click("edit-name-cancel", |_| dom::hide_id("edit-name-modal"));
    dom::on_click("edit-name-save", |_| {
        let n = dom::value("edit-name-input").trim().to_string();
        if !n.is_empty() {
            state::with_mut(|s| s.my_name = n.clone());
            dom::set_text_id("display-name", &n);
            save_profile();
            toast::show(&t("toast.nameUpdated"), Kind::Ok);
            dom::hide_id("edit-name-modal");
        }
    });
}
