//! Direct messages over the personal MQTT topics (port of renderer.js
//! L1215-1262 and L12976-13480).
//!
//! Messages are stored per friend as JSON objects (`state.dms`) so the
//! extensions (reactions, pending/acks, merged ids) survive round trips; only
//! this device keeps them — DM content is never written to Supabase.

use crate::i18n::{t, tv};
use crate::space::dm_e2ee;
use crate::state::{self, Friend, IncomingDmFile};
use crate::{dom, storage, toast, util};
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;
use teamsync_core::dm_text;
use wasm_bindgen::JsCast;
use web_sys::{File, HtmlElement, HtmlInputElement};

pub const MAX_DM_FILE_SIZE: f64 = 20.0 * 1024.0 * 1024.0;
const MAX_PENDING_DM_BYTES: usize = 40 * 1024 * 1024;
const DM_CHUNK: usize = 60_000;
// Metin küçüktür (yedekten geri yükleme için 1000); dosya/görsel İÇERİĞİ
// yalnızca arkadaş başına en yeni 100 medya mesajında tutulur.
const DM_LIMIT: usize = 1000;
const DM_MEDIA_LIMIT: usize = 100;
/// Alıcı daha uzununu atıyor (UTF-16 birimi).
const DM_TEXT_MAX: usize = 20_000;
/// Eski ortak geçmiş; ilk açan hesaba taşınır.
const LEGACY_DM_KEY: &str = "teamsync_dms";

struct Outgoing {
    me: String,
    fid: String,
    text: String,
    done: Box<dyn FnOnce(())>,
}

thread_local! {
    /// `state.dms` hangi hesabın geçmişi? (None: hiç yüklenmedi)
    static LOADED_FOR: RefCell<Option<String>> = const { RefCell::new(None) };
    static STORAGE_WARNED: Cell<bool> = const { Cell::new(false) };
    static SEND_QUEUE: RefCell<VecDeque<Outgoing>> = const { RefCell::new(VecDeque::new()) };
    static SENDING: Cell<bool> = const { Cell::new(false) };
    static FILES_SENDING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn storage_key(fid: &str) -> String {
    format!("teamsync_dms_{fid}")
}

/// DM geçmişi hesap başına ayrı anahtardadır.
pub fn load_dms() {
    let me = state::friend_id();
    LOADED_FOR.with(|l| *l.borrow_mut() = Some(me.clone()));
    let mut map = Map::new();
    if !me.is_empty() {
        let raw = storage::get(&storage_key(&me)).or_else(|| {
            let legacy = storage::get(LEGACY_DM_KEY)?;
            if storage::try_set(&storage_key(&me), &legacy) {
                storage::remove(LEGACY_DM_KEY);
            }
            Some(legacy)
        });
        if let Some(Value::Object(m)) = raw.and_then(|s| serde_json::from_str(&s).ok()) {
            map = m;
        }
    }
    state::with_mut(|s| s.dms = map);
}

/// Hesap değişince (giriş, çıkış, yeni hesap) o hesabın geçmişi yüklenir.
pub fn switch_dm_account() {
    let me = state::friend_id();
    if LOADED_FOR.with(|l| l.borrow().as_deref() == Some(me.as_str())) {
        return;
    }
    state::with_mut(|s| s.active_dm = None);
    load_dms();
}

fn has_media(m: &Value) -> bool {
    m["type"].as_str() != Some("text") && m["content"].as_str().is_some_and(|c| !c.is_empty())
}

fn expire(m: &mut Value) {
    m["content"] = json!("");
    m["expired"] = json!(true);
}

/// On quota errors the oldest media contents are dropped from the persisted
/// copy only (text is never touched).
pub fn save_dms() {
    let me = state::friend_id();
    if me.is_empty() {
        return;
    }
    let loaded = LOADED_FOR.with(|l| l.borrow().clone());
    if loaded.as_deref() != Some(me.as_str()) {
        // Hesapsız açılışta biriken mesajlar yeni hesabın geçmişine katılır;
        // başka bir hesabın bellekteki geçmişi bu hesaba yazılmaz.
        let carry = if loaded.as_deref() == Some("") { state::with_mut(|s| std::mem::take(&mut s.dms)) } else { Map::new() };
        load_dms();
        state::with_mut(|s| {
            for (fid, list) in carry {
                if let Value::Array(a) = list {
                    ensure_list(s, &fid).extend(a);
                }
            }
        });
    }
    let mut copy = state::with_mut(|s| {
        for v in s.dms.values_mut() {
            let Some(a) = v.as_array_mut() else { continue };
            if a.len() > DM_LIMIT {
                let cut = a.len() - DM_LIMIT;
                a.drain(..cut);
            }
            a.iter_mut().rev().filter(|m| has_media(m)).skip(DM_MEDIA_LIMIT).for_each(expire);
        }
        s.dms.clone()
    });
    crate::msg_backup::note_dm_change();
    let key = storage_key(&me);
    for _ in 0..5 {
        if storage::try_set(&key, &Value::Object(copy.clone()).to_string()) {
            return;
        }
        let mut media: Vec<(String, usize, f64)> = Vec::new();
        for (fid, list) in &copy {
            for (i, m) in list.as_array().into_iter().flatten().enumerate() {
                if has_media(m) {
                    media.push((fid.clone(), i, m["timestamp"].as_f64().unwrap_or(0.0)));
                }
            }
        }
        if media.is_empty() {
            break;
        }
        media.sort_by(|a, b| a.2.total_cmp(&b.2));
        let n = media.len().div_ceil(2);
        for (fid, i, _) in media.into_iter().take(n) {
            if let Some(m) = copy.get_mut(&fid).and_then(|l| l.get_mut(i)) {
                expire(m);
            }
        }
    }
    // Yarılamak yetmedi: metin kaybolmasın diye tüm medya içeriği çıkarılır.
    for m in copy.values_mut().filter_map(Value::as_array_mut).flatten() {
        if has_media(m) {
            expire(m);
        }
    }
    if !storage::try_set(&key, &Value::Object(copy).to_string()) {
        crate::warn!("DM history could not be saved (quota)");
        if !STORAGE_WARNED.with(|w| w.replace(true)) {
            toast::warn(&t("dm.storageFull"));
        }
    }
}

fn messages_of(fid: &str) -> Vec<Value> {
    state::with(|s| s.dms.get(fid).and_then(|v| v.as_array().cloned()).unwrap_or_default())
}

fn ensure_list<'a>(s: &'a mut state::State, fid: &str) -> &'a mut Vec<Value> {
    let v = s.dms.entry(fid.to_string()).or_insert_with(|| json!([]));
    if !v.is_array() {
        *v = json!([]);
    }
    match v {
        Value::Array(a) => a,
        _ => unreachable!(),
    }
}

pub fn open_dm(fid: &str) {
    let Some(name) = state::with(|s| s.friends.get(fid).map(|f| f.name.clone())) else { return };
    state::with_mut(|s| {
        s.active_dm = Some(fid.to_string());
        ensure_list(s, fid);
    });
    dom::class_id("step-action", "dm-open", true);
    if let Some(c) = dom::qs(".login-card") {
        dom::add_class(&c, "dm-open");
    }
    dom::set_text_id("dm-active-name", &name);
    dom::set_text_id("server-dm-active-name", &name);
    if let Some(a) = dom::by_id("server-dm-input-area") {
        dom::set_display(&a, "flex");
    }
    forget_dm_scroll();
    render_dms();
    if crate::shell::core::is_active() {
        crate::shell::dm::unhide(fid);
        crate::shell::core::set_view("dm", Some(fid));
    }
}

const EMPTY_PICK: &str = r#"<div class="muted" style="text-align:center; margin-top:50px;">Mesajlaşmaya başlamak için bir arkadaş seç.</div>"#;

pub fn close_dm() {
    state::with_mut(|s| s.active_dm = None);
    forget_dm_scroll();
    dom::class_id("step-action", "dm-open", false);
    if let Some(c) = dom::qs(".login-card") {
        dom::remove_class(&c, "dm-open");
    }
    dom::set_text_id("server-dm-active-name", "Arkadaş Seçin");
    if let Some(a) = dom::by_id("server-dm-input-area") {
        dom::set_display(&a, "none");
    }
    dom::set_html_id("dm-messages", EMPTY_PICK);
    dom::set_html_id("server-dm-messages", EMPTY_PICK);
}

/// Çıkarılan/engellenen kişinin sohbeti açık kalmasın, sayacı da silinsin.
pub fn leave_dm(fid: &str) {
    crate::shell::dm::clear_unread(fid);
    let shown = crate::shell::core::current_view() == "dm" && crate::shell::core::view_param().as_deref() == Some(fid);
    if state::with(|s| s.active_dm.as_deref() == Some(fid)) {
        close_dm();
    }
    if shown {
        crate::shell::core::set_view("friends", None);
    }
    render_server_dm_friends();
}

const DL_IMG: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><g class="dl-arrow"><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></g></svg>"#;
const VIEW_SVG: &str = r#"<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"></path><circle cx="12" cy="12" r="3"></circle></svg>"#;
const DL_SVG: &str = r#"<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></svg>"#;

/// Content HTML of one DM (text / image / video / file); pure.
pub fn dm_content_html(m: &Value) -> String {
    let content = m["content"].as_str().unwrap_or("");
    let ty = m["type"].as_str().unwrap_or("text");
    let censored = m["isCensored"].as_bool().unwrap_or(false);
    let esc = dom::esc;
    let mut html = esc(content);
    if censored {
        html = crate::chat::censored_text_html(content);
    } else if m["restored"].as_bool().unwrap_or(false) && ty != "text" {
        // Mesaj yedeğinden gelen kayıt: içerik sunucuya hiç yüklenmedi.
        let name = m["fileName"].as_str().filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| t("backup.stubFile"));
        html = format!(r#"<span class="dm-restored-stub">{}</span>"#, esc(&tv("backup.stubMedia", &[("name", &name)])));
    } else if m["expired"].as_bool().unwrap_or(false) {
        html = format!(
            r#"<span style="color: #94a3b8; font-style: italic;">{} — eski dosya, yer açmak için kaldırıldı</span>"#,
            esc(m["fileName"].as_str().unwrap_or("Dosya"))
        );
    } else if ty == "image" || ty == "video" {
        let src = esc(&util::safe_media_url(content, ty));
        let name = util::safe_file_name(m["fileName"].as_str().unwrap_or(if ty == "image" { "Gorsel" } else { "Video" }));
        html = if ty == "image" {
            format!(
                r#"
        <div class="img-wrap">
          <img src="{src}" class="chat-img" alt="{a}" data-media-name="{n}" />
          <a href="{src}" download="{n}" class="dl-btn" title="İndir" aria-label="İndir">{DL_IMG}</a>
        </div>"#,
                a = esc(&name),
                n = esc(&name)
            )
        } else {
            format!(
                r#"
        <div class="img-wrap">
          <video src="{src}" controls playsinline preload="metadata" aria-label="{n}" data-media-name="{n}"></video>
          <a href="{src}" download="{n}" class="dl-btn" title="İndir" aria-label="İndir">{DL_IMG}</a>
        </div>"#,
                n = esc(&name)
            )
        };
    } else if ty == "file" {
        let raw = util::safe_media_url(content, "file");
        let name = util::safe_file_name(m["fileName"].as_str().unwrap_or("dosya"));
        let size = util::format_file_size(util::data_url_byte_size(&raw) as f64);
        let preview = if util::is_previewable_file(&name, "") {
            format!(
                r#"<button type="button" class="text-dl view-btn" data-dm-preview="{}" data-dm-preview-name="{}">{VIEW_SVG} {}</button>"#,
                esc(&raw),
                esc(&name),
                t("viewer.preview")
            )
        } else {
            String::new()
        };
        html = format!(
            r#"
        <div class="msg-file">
          <div class="icon">{}</div>
          <div class="info">
            <div class="name">{}</div>
            <div class="muted">{size}</div>
          </div>
          <div class="file-actions">
            {preview}
            <a href="{}" download="{}" class="text-dl">{DL_SVG} {}</a>
          </div>
        </div>"#,
            util::file_card_icon(&name, ""),
            esc(&name),
            esc(&raw),
            esc(&name),
            t("viewer.download")
        );
    }
    if ty == "text" && !censored && crate::shell::emoji::is_jumbo(content) {
        html = format!(r#"<span class="emoji-jumbo">{html}</span>"#);
    }
    if let Some(c) = m["count"].as_u64().filter(|c| *c > 1) {
        html.push_str(&format!(r#"<span class="msg-repeat-badge">×{c}</span>"#));
    }
    // Server invite links → "Join" card.
    if ty == "text" && !censored {
        html.push_str(&crate::space::server_view::invite_card_html(content));
    }
    html.push_str(&crate::shell::dm_extras::reactions_html(m));
    html
}

const DM_BOXES: [&str; 2] = ["dm-messages", "server-dm-messages"];

/// Her onay/tepki yeniden çizdirir: yalnızca sondayken, sohbet yeni açılınca ya
/// da benim yeni mesajım gelince sona kaydırılır.
fn set_dm_html(el: &HtmlElement, html: &str, fid: &str, count: usize, last: Option<&Value>) {
    let near_bottom = el.scroll_height() - el.client_height() - el.scroll_top() < 80;
    let top = el.scroll_top();
    let sig = last.map(|m| format!("{count}:{}:{}", m["timestamp"], m["count"].as_u64().unwrap_or(1))).unwrap_or_default();
    let jump = near_bottom
        || dom::data(el, "dmFid").as_deref() != Some(fid)
        || last.is_some_and(|m| m["sender"] == "me" && dom::data(el, "dmLast").as_deref() != Some(sig.as_str()));
    el.set_inner_html(html);
    if jump {
        dom::scroll_to_bottom(el);
    } else {
        el.set_scroll_top(top);
    }
    if el.client_height() > 0 {
        dom::set_attr(el, "data-dm-fid", fid);
    } else {
        // Görünüm henüz açılmadıysa açılınca kaydır; gizliyken konum tutulamaz.
        dom::remove_attr(el, "data-dm-fid");
        if jump {
            let e2 = el.clone();
            dom::raf(move || dom::scroll_to_bottom(&e2));
        }
    }
    dom::set_attr(el, "data-dm-last", &sig);
}

fn forget_dm_scroll() {
    for el in DM_BOXES.iter().filter_map(|id| dom::by_id(id)) {
        dom::remove_attr(&el, "data-dm-fid");
    }
}

pub fn render_dms() {
    let Some(fid) = state::with(|s| s.active_dm.clone()) else { return };
    let rendered: Vec<(Value, String)> = messages_of(&fid).into_iter().map(|m| {
        let h = dm_content_html(&m);
        (m, h)
    }).collect();
    let bubbles: String = rendered
        .iter()
        .map(|(m, h)| format!(r#"<div class="dm-msg {}">{h}</div>"#, if m["sender"] == "me" { "sent" } else { "recv" }))
        .collect();
    let empty = r#"<div class="muted" style="text-align:center; margin-top:50px;">Henüz mesaj yok.</div>"#;
    let last = rendered.last().map(|(m, _)| m);
    if let Some(c) = dom::by_id("dm-messages") {
        set_dm_html(&c, &crate::shell::dm::grouped_html(&fid, &rendered), &fid, rendered.len(), last);
    }
    if let Some(c) = dom::by_id("server-dm-messages") {
        set_dm_html(&c, if bubbles.is_empty() { empty } else { &bubbles }, &fid, rendered.len(), last);
    }
    crate::shell::dm::render_list();
}

pub fn render_server_dm_friends() {
    let Some(list) = dom::by_id("server-dm-friend-list") else { return };
    list.set_inner_html("");
    let (mut friends, active): (Vec<(String, Friend)>, Option<String>) =
        state::with(|s| (s.friends.iter().map(|(k, v)| (k.clone(), v.clone())).collect(), s.active_dm.clone()));
    if friends.is_empty() {
        list.set_inner_html(r#"<li class="muted" style="text-align: center; padding: 16px;">Henüz arkadaşın yok.</li>"#);
        return;
    }
    friends.sort_by_key(|(_, f)| !f.online);
    for (fid, f) in friends {
        let is_active = active.as_deref() == Some(fid.as_str());
        let li = dom::create("li");
        li.set_class_name(&format!("server-dm-friend{}{}", if is_active { " active" } else { "" }, if f.online { "" } else { " offline" }));
        li.set_inner_html(&format!(r#"<div class="friend-status {}"></div> <b>{}</b>"#, if f.online { "online" } else { "" }, dom::esc(&f.name)));
        if !is_active {
            let l2 = li.clone();
            dom::on_el(&li, "mouseover", move |_| dom::add_class(&l2, "hover"));
            let l3 = li.clone();
            dom::on_el(&li, "mouseout", move |_| dom::remove_class(&l3, "hover"));
        }
        dom::on_el(&li, "click", move |_| {
            open_dm(&fid);
            render_server_dm_friends();
        });
        let _ = list.append_child(&li);
    }
}

/// Identical consecutive text from the same side bumps a ×N counter.
fn push_dm_message(fid: &str, entry: Value) {
    state::with_mut(|s| {
        let list = ensure_list(s, fid);
        if let Some(last) = list.last_mut() {
            let same = !last["failed"].as_bool().unwrap_or(false)
                && entry["type"] == "text"
                && last["type"] == "text"
                && last["sender"] == entry["sender"]
                && last["content"] == entry["content"]
                && last["isCensored"].as_bool().unwrap_or(false) == entry["isCensored"].as_bool().unwrap_or(false);
            if same {
                last["count"] = json!(last["count"].as_u64().unwrap_or(1) + 1);
                last["timestamp"] = entry["timestamp"].clone();
                // Remember merged ids so QoS-1 duplicates don't inflate ×N.
                if let Some(id) = entry["id"].as_str() {
                    let mut ids: Vec<Value> = last["mergedIds"].as_array().cloned().unwrap_or_default();
                    ids.push(json!(id));
                    let cut = ids.len().saturating_sub(50);
                    last["mergedIds"] = Value::Array(ids.split_off(cut));
                }
                return;
            }
        }
        list.push(entry);
    });
}

fn mqtt_ready() -> Option<std::rc::Rc<crate::mqtt::Client>> {
    state::global_mqtt().filter(|c| c.connected())
}

/// Açık sohbete metin DM'si. Alıcı ve hesap ÇAĞRI anında sabitlenir; mesajlar
/// sırayla işlenir (denetim beklerken yazılan sonraki mesaj öne geçmesin).
pub fn send_dm_text(text: &str) -> impl std::future::Future<Output = ()> {
    let target = state::with(|s| s.active_dm.clone()).filter(|_| !text.trim().is_empty());
    let rx = target.map(|fid| enqueue_text(&fid, text));
    async move {
        if let Some(rx) = rx {
            rx.await;
        }
    }
}

fn enqueue_text(fid: &str, text: &str) -> impl std::future::Future<Output = Option<()>> {
    let (tx, rx) = crate::modals::futures_oneshot::<()>();
    SEND_QUEUE.with(|q| q.borrow_mut().push_back(Outgoing { me: state::friend_id(), fid: fid.to_string(), text: text.to_string(), done: Box::new(tx) }));
    if !SENDING.with(|s| s.replace(true)) {
        dom::spawn(async {
            while let Some(o) = SEND_QUEUE.with(|q| q.borrow_mut().pop_front()) {
                deliver_dm_text(&o.me, &o.fid, &o.text).await;
                (o.done)(());
            }
            SENDING.with(|s| s.set(false));
        });
    }
    rx
}

fn set_flag(fid: &str, mid: &str, key: &str) {
    state::with_mut(|s| {
        if let Some(m) = ensure_list(s, fid).iter_mut().find(|m| m["id"].as_str() == Some(mid)) {
            m[key] = json!(true);
        }
    });
}

/// Bağlantı yokken de mesaj kaybolmaz: kaydedilir, kuyruğa alınır ve bağlantı /
/// arkadaş geri gelince gönderilir (shell/dm_extras.rs).
async fn deliver_dm_text(me: &str, fid: &str, text: &str) {
    if state::friend_id() != me {
        return;
    }
    if crate::friends::is_blocked(fid) {
        toast::warn(&t("friends.blockedNoDm"));
        return;
    }
    let text = crate::shell::emoji::replace_shortcodes(text);
    crate::shell::typing::local_sent(&format!("dm:{fid}"));
    let res = crate::chat::check_text_with_ai(&text).await;
    let censored = !res.ok;
    let content = if res.ok { text } else { res.text };
    if censored {
        toast::danger(&t("toast.aiContentBlocked"));
    }
    if state::friend_id() != me {
        return;
    }
    // mid lets the receiver drop QoS-1 duplicates (old clients ignore it).
    let parts: Vec<(String, String)> = dm_text::split_text(&content, DM_TEXT_MAX).into_iter().map(|c| (c, util::uuid())).collect();
    // Arkadaşın hesap anahtarı yoksa (eski sürüm) şifresiz gider: işaretlenir.
    let plain = !dm_e2ee::can_encrypt_to(fid);
    for (content, mid) in &parts {
        let mut entry = json!({ "id": mid, "sender": "me", "type": "text", "content": content, "isCensored": censored, "timestamp": dom::now() });
        if plain {
            entry["plain"] = json!(true);
        }
        push_dm_message(fid, entry);
    }
    keep_temporary_contact(fid);
    save_dms();
    render_dms();
    let mut waiting = false;
    for (content, mid) in &parts {
        let payload = json!({
            "type": "dm_msg", "fromId": me, "fromName": state::my_name(), "msgType": "text",
            "content": content, "isCensored": censored, "mid": mid
        });
        let published = mqtt_ready().is_some();
        if published {
            state::publish_user_event(fid, &payload, false);
        }
        // Reliable delivery: "pending" until acknowledged.
        if crate::shell::dm_extras::track(fid, &payload, !published) {
            set_flag(fid, mid, "pending");
            waiting = true;
        }
    }
    if waiting {
        save_dms();
        render_dms();
    }
}

/// Text DM to a specific friend without changing the open conversation.
pub async fn send_dm_text_to(fid: &str, text: &str) -> bool {
    if !state::with(|s| s.friends.contains_key(fid)) {
        return false;
    }
    if !text.trim().is_empty() {
        enqueue_text(fid, text).await;
        render_dms();
    }
    true
}

/// Odada DM ile oluşan geçici kişi, geçmişi varsa yeniden başlatmada da dursun.
fn keep_temporary_contact(fid: &str) {
    let changed = state::with_mut(|s| match s.friends.get_mut(fid) {
        Some(f) if f.temporary && f.extra.get("kept") != Some(&json!(true)) => {
            f.extra.insert("kept".into(), json!(true));
            true
        }
        _ => false,
    });
    if changed {
        crate::accounts::save_profile();
    }
}

async fn read_data_url(file: &File) -> Option<String> {
    let reader = web_sys::FileReader::new().ok()?;
    let (tx, rx) = crate::modals::futures_oneshot::<bool>();
    let tx = std::rc::Rc::new(std::cell::RefCell::new(Some(tx)));
    for (ev, ok) in [("load", true), ("error", false)] {
        let tx = tx.clone();
        dom::on_el(&reader, ev, move |_| {
            if let Some(f) = tx.borrow_mut().take() {
                f(ok);
            }
        });
    }
    reader.read_as_data_url(file).ok()?;
    if !rx.await.unwrap_or(false) {
        return None;
    }
    reader.result().ok()?.as_string()
}

pub async fn send_dm_file(file: File) -> bool {
    let fid = state::with(|s| s.active_dm.clone());
    let (Some(fid), Some(client)) = (fid, mqtt_ready()) else {
        toast::warn(&t("dm.notConnected"));
        return false;
    };
    let me = state::friend_id();
    if crate::friends::is_blocked(&fid) {
        toast::warn(&t("friends.blockedNoDm"));
        return false;
    }
    if file.size() > MAX_DM_FILE_SIZE {
        toast::warn(&t("dm.fileTooLarge"));
        return false;
    }
    let Some(data) = read_data_url(&file).await else {
        crate::error!("DM file read error");
        return false;
    };
    let ty = if util::is_image_file(&file.name(), &file.type_()) {
        "image"
    } else if util::is_video_file(&file.name(), &file.type_()) {
        "video"
    } else {
        "file"
    };
    // Okuma sürerken çıkış/hesap değişimi olduysa öbür hesabın geçmişine yazma.
    if state::friend_id() != me || !same_client(&client) {
        return false;
    }
    let mid = util::uuid();
    // Çevrimdışı görünüyorsa hemen yine gönderilir (görünmez olabilir), ayrıca
    // çevrimiçi olunca bir kez daha (shell/dm_extras.rs).
    let waiting = state::with(|s| s.friends.get(&fid).is_some_and(|f| !f.temporary && !f.online));
    let mut entry = json!({ "id": mid, "sender": "me", "type": ty, "content": data, "fileName": file.name(), "timestamp": dom::now() });
    if !dm_e2ee::can_encrypt_to(&fid) {
        entry["plain"] = json!(true);
    }
    if waiting {
        entry["pending"] = json!(true);
        crate::shell::dm_extras::track_file(&fid, &mid);
    }
    state::with_mut(|s| ensure_list(s, &fid).push(entry.clone()));
    keep_temporary_contact(&fid);
    save_dms();
    render_dms();
    publish_dm_file(&client, &me, &fid, &entry).await
}

fn same_client(c: &Rc<crate::mqtt::Client>) -> bool {
    state::global_mqtt().is_some_and(|cur| Rc::ptr_eq(&cur, c))
}

struct SendingFile(String);
impl Drop for SendingFile {
    fn drop(&mut self) {
        FILES_SENDING.with(|f| f.borrow_mut().remove(&self.0));
    }
}

/// `true`: tüm parçalar bağlıyken verildi. QoS 1: tek bir kayıp parça büyük
/// transferleri sessizce öldürüyordu.
async fn publish_dm_file(client: &Rc<crate::mqtt::Client>, me: &str, fid: &str, m: &Value) -> bool {
    let (mid, data) = (m["id"].as_str().unwrap_or(""), m["content"].as_str().unwrap_or(""));
    let alive = || same_client(client) && state::friend_id() == me;
    if data.is_empty() || !data.is_ascii() || !alive() || !FILES_SENDING.with(|f| f.borrow_mut().insert(mid.to_string())) {
        return false;
    }
    let _guard = SendingFile(mid.to_string());
    let total = data.len().div_ceil(DM_CHUNK);
    let file_id = util::uuid();
    let mut connected = client.connected();
    let start = json!({
        "type": "dm_file_start", "fromId": me, "fromName": state::my_name(), "fileId": file_id, "mid": mid,
        "msgType": m["type"], "fileName": m["fileName"], "totalChunks": total
    });
    state::publish_user_event(fid, &start, true);
    for (i, chunk) in data.as_bytes().chunks(DM_CHUNK).enumerate() {
        if !alive() {
            return false; // çıkış / hesap değişimi
        }
        connected &= client.connected();
        let msg = json!({ "type": "dm_file_chunk", "fromId": me, "fileId": file_id, "chunkIndex": i, "data": String::from_utf8_lossy(chunk) });
        state::publish_user_event(fid, &msg, true);
        dom::sleep(15).await;
    }
    connected && alive()
}

pub async fn resend_dm_file(fid: &str, message: &Value) -> bool {
    let Some(client) = mqtt_ready() else { return false };
    publish_dm_file(&client, &state::friend_id(), fid, message).await
}

fn valid_mid(v: &Value) -> Option<String> {
    v.as_str().filter(|m| (8..=64).contains(&m.len()) && m.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).map(str::to_string)
}

fn may_notify(from: &str) -> bool {
    !crate::shell::status::is_dnd() && !state::with(|s| s.friends.get(from).is_some_and(|f| f.is_muted))
}

fn name_or_someone(from: &str) -> String {
    state::with(|s| s.friends.get(from).map(|f| f.name.clone())).filter(|n| !n.is_empty()).unwrap_or_else(|| t("toast.defaultSomeone"))
}

fn notify_received(from: &str, key: &str) {
    let viewing = crate::shell::dm::is_viewing(from);
    if state::with(|s| s.active_dm.as_deref() == Some(from)) {
        render_dms();
    }
    if !viewing && may_notify(from) {
        toast::info(&format!("{} {}", name_or_someone(from), t(key)));
    }
    crate::shell::dm::on_received(from);
}

/// `encrypted`: olay uçtan uca şifreli zarfla geldi.
pub fn receive_dm(from: &str, data: Value, encrypted: bool) {
    let from = from.to_string();
    dom::spawn(async move { receive_dm_async(&from, data, encrypted).await });
}

async fn receive_dm_async(from: &str, data: Value, encrypted: bool) {
    if from.is_empty() || from.len() > 128 || !data.is_object() {
        return;
    }
    let me = state::friend_id();
    let from_name: String = data["fromName"].as_str().unwrap_or("").replace(['\r', '\n', '\t'], " ").trim().chars().take(60).collect();
    let added = state::with_mut(|s| {
        ensure_list(s, from);
        if !s.friends.contains_key(from) && !from_name.is_empty() {
            // DM from a non-friend (e.g. a server member): temporary entry.
            s.friends.insert(from.to_string(), Friend { name: from_name.clone(), online: true, temporary: true, ..Default::default() });
            return true;
        }
        false
    });
    if added {
        crate::friends::render_friends();
        render_server_dm_friends();
    }
    match data["type"].as_str().unwrap_or("") {
        "dm_msg" => {
            let ty = data["msgType"].as_str().unwrap_or("");
            let Some(content) = data["content"].as_str() else { return };
            let too_long = if ty == "text" { dm_text::utf16_len(content) > DM_TEXT_MAX } else { content.len() > 30 * 1024 * 1024 };
            if !matches!(ty, "text" | "image" | "video" | "file") || too_long {
                return;
            }
            let mut censored = data["isCensored"].as_bool().unwrap_or(false);
            let mut safe = content.to_string();
            // Only text is filtered: base64 media matched random "words".
            if !censored && !content.is_empty() && ty == "text" {
                let r = crate::chat::check_text_with_ai(content).await;
                if !r.ok {
                    censored = true;
                    safe = r.text;
                }
            }
            // Denetim beklerken hesap değişti: öbür hesabın geçmişine yazma.
            if state::friend_id() != me {
                return;
            }
            let mid = valid_mid(&data["mid"]);
            if let Some(m) = &mid {
                crate::shell::dm_extras::send_ack(from, m); // ack even duplicates
            }
            crate::shell::typing::remote_stopped(&format!("dm:{from}"), from);
            if let Some(m) = &mid {
                let dup = messages_of(from).iter().any(|x| {
                    x["id"].as_str() == Some(m) || x["mergedIds"].as_array().is_some_and(|ids| ids.iter().any(|i| i.as_str() == Some(m)))
                });
                if dup {
                    return;
                }
            }
            let mut entry = json!({ "sender": "them", "type": ty, "content": safe, "isCensored": censored, "timestamp": dom::now() });
            if let Some(m) = mid {
                entry["id"] = json!(m);
            }
            if !encrypted {
                entry["plain"] = json!(true);
            }
            push_dm_message(from, entry);
            save_dms();
            keep_temporary_contact(from);
            notify_received(from, "toast.friendSentMessage");
        }
        "dm_file_start" => {
            let file_id = data["fileId"].as_str().unwrap_or("");
            let ty = data["msgType"].as_str().unwrap_or("");
            let name = data["fileName"].as_str().unwrap_or("");
            let total = data["totalChunks"].as_u64().unwrap_or(0) as usize;
            let max_chunks = (MAX_DM_FILE_SIZE * 1.4 / DM_CHUNK as f64).ceil() as usize;
            let id_ok = !file_id.is_empty() && file_id.len() <= 100 && file_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !id_ok
                || data["fromId"].as_str() != Some(from)
                || !matches!(ty, "image" | "video" | "file")
                || name.is_empty()
                || name.chars().count() > 255
                || total < 1
                || total > max_chunks
            {
                return;
            }
            if state::with(|s| s.incoming_dm_files.contains_key(file_id)) {
                return;
            }
            let mid = valid_mid(&data["mid"]);
            if let Some(m) = &mid {
                // Bu dosya zaten var (yeniden gönderim): yalnızca onayla.
                if messages_of(from).iter().any(|x| x["id"].as_str() == Some(m)) {
                    crate::shell::dm_extras::send_ack(from, m);
                    return;
                }
                // Yarım kalmış önceki deneme yenisiyle değişir.
                state::with_mut(|s| s.incoming_dm_files.retain(|_, f| f.from_id != from || f.meta["mid"].as_str() != Some(m)));
            }
            let accepted = state::with_mut(|s| {
                let pending: usize = s.incoming_dm_files.values().map(|f| f.meta["totalChunks"].as_u64().unwrap_or(0) as usize * DM_CHUNK).sum();
                if s.incoming_dm_files.len() >= 4 || pending + total * DM_CHUNK > MAX_PENDING_DM_BYTES {
                    return false;
                }
                s.incoming_dm_files.insert(
                    file_id.to_string(),
                    IncomingDmFile {
                        from_id: from.to_string(),
                        meta: json!({ "msgType": ty, "fileName": util::safe_file_name(name), "totalChunks": total, "mid": mid, "plain": !encrypted }),
                        chunks: vec![String::new(); total],
                        received: 0,
                        last_chunk_at: dom::now(),
                    },
                );
                true
            });
            if !accepted && may_notify(from) {
                toast::warn(&tv("dm.fileRefused", &[("name", &name_or_someone(from))]));
            }
        }
        "dm_file_chunk" => {
            let file_id = data["fileId"].as_str().unwrap_or("").to_string();
            let Some(idx) = data["chunkIndex"].as_u64().map(|i| i as usize) else { return };
            let Some(chunk) = data["data"].as_str().filter(|d| !d.is_empty() && d.len() <= 90_000) else { return };
            if data["fromId"].as_str() != Some(from) {
                return;
            }
            let done = state::with_mut(|s| {
                let f = s.incoming_dm_files.get_mut(&file_id)?;
                if f.from_id != from || idx >= f.chunks.len() {
                    return None;
                }
                f.last_chunk_at = dom::now();
                if !encrypted {
                    f.meta["plain"] = json!(true);
                }
                if f.chunks[idx].is_empty() {
                    f.chunks[idx] = chunk.to_string();
                    f.received += 1;
                }
                if f.received != f.chunks.len() {
                    return None;
                }
                let f = s.incoming_dm_files.remove(&file_id)?;
                let mid = f.meta["mid"].as_str().map(str::to_string);
                let list = ensure_list(s, from);
                if mid.is_some() && list.iter().any(|m| m["id"].as_str() == mid.as_deref()) {
                    return Some((mid, false));
                }
                let mut entry = json!({
                    "sender": "them", "type": f.meta["msgType"], "content": f.chunks.concat(),
                    "fileName": f.meta["fileName"], "timestamp": dom::now()
                });
                if let Some(m) = &mid {
                    entry["id"] = json!(m);
                }
                if f.meta["plain"] == true {
                    entry["plain"] = json!(true);
                }
                list.push(entry);
                Some((mid, true))
            });
            let Some((mid, fresh)) = done else { return };
            if let Some(m) = mid {
                crate::shell::dm_extras::send_ack(from, &m);
            }
            if fresh {
                save_dms();
                keep_temporary_contact(from);
                notify_received(from, "toast.friendSentFile");
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- avatar

/// Profil fotoğrafı bu cihazda işlenir ve saklanır; arkadaşlar P2P alır.
async fn change_avatar(file: File) {
    match crate::profile_media::set_own_avatar_from_file(file).await {
        Ok(()) => toast::ok(&t("profile.avatarSaved")),
        Err(e) if e.code == "sfw" => toast::danger(&crate::profile_media::error_text(&e)),
        Err(e) => toast::warn(&crate::profile_media::error_text(&e)),
    }
}

fn bind_send(input_id: &'static str, button_id: &'static str) {
    dom::on_click(button_id, move |_| {
        if let Some(i) = dom::input(input_id) {
            let v = i.value();
            i.set_value("");
            dom::spawn(async move { send_dm_text(&v).await });
        }
    });
    if let Some(inp) = dom::input(input_id) {
        let i2 = inp.clone();
        dom::on_el(&inp, "keypress", move |e| {
            if dom::key_of(&e) == "Enter" {
                let v = i2.value();
                i2.set_value("");
                dom::spawn(async move { send_dm_text(&v).await });
            }
        });
    }
}

fn bind_file(button_id: &'static str, input_id: &'static str) {
    dom::on_click(button_id, move |e| {
        if let Some(a) = e.current_target().and_then(|t| t.dyn_into::<HtmlElement>().ok()) {
            crate::media::open_attachment_menu(&a, input_id, "dm");
        }
    });
    if let Some(inp) = dom::input(input_id) {
        let i2: HtmlInputElement = inp.clone();
        dom::on_el(&inp, "change", move |_| {
            if let Some(f) = i2.files().and_then(|l| l.get(0)) {
                dom::spawn(async move {
                    send_dm_file(f).await;
                });
            }
            i2.set_value("");
        });
    }
}

/// Start-screen bindings that used to live in the DOMContentLoaded handler:
/// title bar, DM panels, avatar picker, audio-context unlock.
pub fn bind() {
    load_dms();
    dom::on_click("tb-min", |_| crate::bridge::window_min());
    dom::on_click("tb-max", |_| crate::bridge::window_max());
    dom::on_click("tb-close", |_| crate::bridge::window_close());
    dom::on_click("tb-forcequit", |_| crate::bridge::app_quit_force());
    dom::on_click("dm-close-btn", |_| close_dm());
    dom::on_click("server-dm-close", |_| {
        dom::class_id("server-dm-modal", "hidden", true);
        close_dm();
    });
    bind_send("dm-input", "dm-btn-send");
    bind_send("server-dm-input", "server-dm-btn-send");
    bind_file("dm-btn-file", "dm-file-input");
    bind_file("server-dm-btn-file", "server-dm-file-input");
    dom::on_click("btn-edit-avatar", |_| dom::click_id("my-avatar-input"));
    if let Some(inp) = dom::input("my-avatar-input") {
        let i2 = inp.clone();
        dom::on_el(&inp, "change", move |_| {
            if let Some(f) = i2.files().and_then(|l| l.get(0)) {
                dom::spawn(change_avatar(f));
            }
            i2.set_value("");
        });
    }
    dom::on_click("btn-show-server-dms", |_| {
        dom::class_id("server-dm-modal", "hidden", false);
        render_server_dm_friends();
    });
    // Any click may unlock suspended audio contexts (autoplay policy).
    dom::on_el(dom::window().as_ref(), "click", |_| {
        for c in [state::with(|s| s.remote_audio_ctx.clone()), state::with(|s| s.audio_ctx.clone()), crate::audio::gate_ctx()].into_iter().flatten() {
            crate::audio::resume_if_suspended(&c);
        }
        crate::sounds::resume();
    });
}
