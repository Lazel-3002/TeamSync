//! Direct messages over the personal MQTT topics (port of renderer.js
//! L1215-1262 and L12976-13480).
//!
//! Messages are stored per friend as JSON objects (`state.dms`) so the
//! extensions (reactions, pending/acks, merged ids) survive round trips; only
//! this device keeps them — DM content is never written to Supabase.

use crate::i18n::t;
use crate::mqtt::PubOpts;
use crate::state::{self, Friend, IncomingDmFile};
use crate::{dom, storage, toast, util};
use serde_json::{json, Map, Value};
use wasm_bindgen::JsCast;
use web_sys::{File, HtmlElement, HtmlInputElement};

pub const MAX_DM_FILE_SIZE: f64 = 20.0 * 1024.0 * 1024.0;
const MAX_PENDING_DM_BYTES: usize = 40 * 1024 * 1024;
const DM_CHUNK: usize = 60_000;
const DM_LIMIT: usize = 100;
const STORAGE_KEY: &str = "teamsync_dms";

pub fn load_dms() {
    if let Some(Value::Object(m)) = storage::get(STORAGE_KEY).and_then(|s| serde_json::from_str(&s).ok()) {
        state::with_mut(|s| s.dms = m);
    }
}

/// Keeps the last 100 messages per friend; on quota errors the oldest media
/// contents are dropped from the persisted copy only (text is never touched).
pub fn save_dms() {
    let mut copy = state::with_mut(|s| {
        for v in s.dms.values_mut() {
            if let Some(a) = v.as_array_mut() {
                if a.len() > DM_LIMIT {
                    let cut = a.len() - DM_LIMIT;
                    a.drain(..cut);
                }
            }
        }
        s.dms.clone()
    });
    for _ in 0..5 {
        if storage::try_set(STORAGE_KEY, &Value::Object(copy.clone()).to_string()) {
            return;
        }
        let mut media: Vec<(String, usize, f64)> = Vec::new();
        for (fid, list) in &copy {
            for (i, m) in list.as_array().into_iter().flatten().enumerate() {
                let ty = m["type"].as_str().unwrap_or("");
                if matches!(ty, "image" | "video" | "file") && m["content"].as_str().is_some_and(|c| !c.is_empty()) {
                    media.push((fid.clone(), i, m["timestamp"].as_f64().unwrap_or(0.0)));
                }
            }
        }
        if media.is_empty() {
            crate::warn!("DM history could not be saved (quota)");
            return;
        }
        media.sort_by(|a, b| a.2.total_cmp(&b.2));
        let n = media.len().div_ceil(2).max(1);
        for (fid, i, _) in media.into_iter().take(n) {
            if let Some(m) = copy.get_mut(&fid).and_then(|l| l.get_mut(i)) {
                m["content"] = json!("");
                m["expired"] = json!(true);
            }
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
    v.as_array_mut().unwrap()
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
    render_dms();
    if crate::shell::core::is_active() {
        crate::shell::dm::unhide(fid);
        crate::shell::core::set_view("dm", Some(fid));
    }
}

const EMPTY_PICK: &str = r#"<div class="muted" style="text-align:center; margin-top:50px;">Mesajlaşmaya başlamak için bir arkadaş seç.</div>"#;

pub fn close_dm() {
    state::with_mut(|s| s.active_dm = None);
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
    if let Some(c) = dom::by_id("dm-messages") {
        c.set_inner_html(&crate::shell::dm::grouped_html(&fid, &rendered));
        dom::scroll_to_bottom(&c);
    }
    if let Some(c) = dom::by_id("server-dm-messages") {
        c.set_inner_html(if bubbles.is_empty() { empty } else { &bubbles });
        dom::scroll_to_bottom(&c);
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
            let same = entry["type"] == "text"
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

pub async fn send_dm_text(text: &str) {
    let Some(fid) = state::with(|s| s.active_dm.clone()) else { return };
    if text.trim().is_empty() {
        return;
    }
    let Some(client) = mqtt_ready() else { return };
    let text = crate::shell::emoji::replace_shortcodes(text);
    crate::shell::typing::local_sent(&format!("dm:{fid}"));
    let res = crate::chat::check_text_with_ai(&text).await;
    let censored = !res.ok;
    let content = if res.ok { text } else { res.text };
    if censored {
        toast::danger(&t("toast.aiContentBlocked"));
    }
    // mid lets the receiver drop QoS-1 duplicates (old clients ignore it).
    let mid = util::uuid();
    push_dm_message(&fid, json!({ "id": mid, "sender": "me", "type": "text", "content": content, "isCensored": censored, "timestamp": dom::now() }));
    save_dms();
    render_dms();
    let (my_fid, my_name) = state::with(|s| (s.friend_id.clone(), s.my_name.clone()));
    let payload = json!({
        "type": "dm_msg", "fromId": my_fid, "fromName": my_name, "msgType": "text",
        "content": content, "isCensored": censored, "mid": mid
    });
    client.publish(&format!("teamsync/user/{fid}/events"), &payload.to_string(), PubOpts::default());
    // Reliable delivery: "pending" until acknowledged.
    if crate::shell::dm_extras::track(&fid, &payload) {
        state::with_mut(|s| {
            if let Some(m) = ensure_list(s, &fid).iter_mut().find(|m| m["id"] == json!(mid)) {
                m["pending"] = json!(true);
            }
        });
        save_dms();
        render_dms();
    }
}

/// Text DM to a specific friend without changing the open conversation.
pub async fn send_dm_text_to(fid: &str, text: &str) -> bool {
    if !state::is_friend(fid) {
        return false;
    }
    let prev = state::with_mut(|s| s.active_dm.replace(fid.to_string()));
    send_dm_text(text).await;
    state::with_mut(|s| s.active_dm = prev);
    render_dms();
    true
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
    state::with_mut(|s| {
        ensure_list(s, &fid).push(json!({ "id": util::uuid(), "sender": "me", "type": ty, "content": data, "fileName": file.name(), "timestamp": dom::now() }))
    });
    save_dms();
    render_dms();
    // QoS 1 everywhere: one dropped chunk silently killed big GIF transfers.
    let total = data.len().div_ceil(DM_CHUNK);
    let file_id = util::uuid();
    let my_fid = state::friend_id();
    let topic = format!("teamsync/user/{fid}/events");
    let start = json!({
        "type": "dm_file_start", "fromId": my_fid, "fromName": state::my_name(), "fileId": file_id,
        "msgType": ty, "fileName": file.name(), "totalChunks": total
    });
    client.publish(&topic, &start.to_string(), PubOpts::QOS1);
    for i in 0..total {
        // data URLs are ASCII, so byte slicing is char-safe.
        let chunk = &data[i * DM_CHUNK..((i + 1) * DM_CHUNK).min(data.len())];
        let msg = json!({ "type": "dm_file_chunk", "fromId": my_fid, "fileId": file_id, "chunkIndex": i, "data": chunk });
        client.publish(&topic, &msg.to_string(), PubOpts::QOS1);
        dom::sleep(15).await;
    }
    true
}

fn valid_mid(v: &Value) -> Option<String> {
    v.as_str().filter(|m| (8..=64).contains(&m.len()) && m.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).map(str::to_string)
}

fn notify_received(from: &str, key: &str) {
    let viewing = crate::shell::dm::is_viewing(from);
    if state::with(|s| s.active_dm.as_deref() == Some(from)) {
        render_dms();
    }
    if !viewing && !crate::shell::status::is_dnd() {
        let name = state::with(|s| s.friends.get(from).map(|f| f.name.clone())).unwrap_or_else(|| t("toast.defaultSomeone"));
        toast::info(&format!("{name} {}", t(key)));
    }
    crate::shell::dm::on_received(from);
}

pub fn receive_dm(from: &str, data: Value) {
    let from = from.to_string();
    dom::spawn(async move { receive_dm_async(&from, data).await });
}

async fn receive_dm_async(from: &str, data: Value) {
    if from.is_empty() || from.len() > 128 || !data.is_object() {
        return;
    }
    let from_name = data["fromName"].as_str().unwrap_or("").to_string();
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
            let max = if ty == "text" { 20_000 } else { 30 * 1024 * 1024 };
            if !matches!(ty, "text" | "image" | "video" | "file") || content.len() > max {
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
            push_dm_message(from, entry);
            save_dms();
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
            state::with_mut(|s| {
                let pending: usize = s.incoming_dm_files.values().map(|f| f.meta["totalChunks"].as_u64().unwrap_or(0) as usize * DM_CHUNK).sum();
                if s.incoming_dm_files.len() >= 4 || pending + total * DM_CHUNK > MAX_PENDING_DM_BYTES {
                    return;
                }
                s.incoming_dm_files.insert(
                    file_id.to_string(),
                    IncomingDmFile {
                        from_id: from.to_string(),
                        meta: json!({ "msgType": ty, "fileName": util::safe_file_name(name), "totalChunks": total }),
                        chunks: vec![String::new(); total],
                        received: 0,
                        last_chunk_at: dom::now(),
                    },
                );
            });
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
                if f.chunks[idx].is_empty() {
                    f.chunks[idx] = chunk.to_string();
                    f.received += 1;
                }
                if f.received != f.chunks.len() {
                    return None;
                }
                let f = s.incoming_dm_files.remove(&file_id)?;
                let entry = json!({
                    "sender": "them", "type": f.meta["msgType"], "content": f.chunks.concat(),
                    "fileName": f.meta["fileName"], "timestamp": dom::now()
                });
                ensure_list(s, from).push(entry);
                Some(())
            });
            if done.is_some() {
                save_dms();
                notify_received(from, "toast.friendSentFile");
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- avatar

/// Downscales the picked image to ≤128 px JPEG, checks it in SFW rooms,
/// uploads to Supabase Storage (falls back to the data URL) and announces it.
async fn change_avatar(file: File) {
    let Some(src) = read_data_url(&file).await else { return };
    let Ok(img) = web_sys::HtmlImageElement::new() else { return };
    let (tx, rx) = crate::modals::futures_oneshot::<bool>();
    let tx = std::rc::Rc::new(std::cell::RefCell::new(Some(tx)));
    for (ev, ok) in [("load", true), ("error", false)] {
        let tx = tx.clone();
        dom::on_el(&img, ev, move |_| {
            if let Some(f) = tx.borrow_mut().take() {
                f(ok);
            }
        });
    }
    img.set_src(&src);
    if !rx.await.unwrap_or(false) {
        return;
    }
    let (mut w, mut h) = (img.width() as f64, img.height() as f64);
    const MAX: f64 = 128.0;
    if w > h {
        if w > MAX {
            h *= MAX / w;
            w = MAX;
        }
    } else if h > MAX {
        w *= MAX / h;
        h = MAX;
    }
    let canvas: web_sys::HtmlCanvasElement = dom::create("canvas").unchecked_into();
    canvas.set_width(w as u32);
    canvas.set_height(h as u32);
    let Some(ctx) = canvas.get_context("2d").ok().flatten().and_then(|c| c.dyn_into::<web_sys::CanvasRenderingContext2d>().ok()) else { return };
    let _ = ctx.draw_image_with_html_image_element_and_dw_and_dh(&img, 0.0, 0.0, w, h);
    let Ok(data_url) = canvas.to_data_url_with_type_and_encoder_options("image/jpeg", &wasm_bindgen::JsValue::from_f64(0.8)) else { return };
    if state::with(|s| s.sfw_mode) && crate::chat::check_avatar(&data_url).await.is_none() {
        toast::danger(&t("toast.aiContentBlocked"));
        return;
    }
    let blob = util::data_url_to_blob(&data_url);
    let public = match blob {
        Some(b) => crate::accounts::upload_avatar_to_storage(b).await,
        None => None,
    };
    let avatar = public.unwrap_or(data_url);
    state::with_mut(|s| {
        s.my_avatar = Some(avatar.clone());
        s.my_avatar_hash = util::avatar_hash(&avatar);
    });
    if let Some(i) = dom::by_id_as::<web_sys::HtmlImageElement>("my-avatar-img") {
        i.set_src(&avatar);
        dom::set_display(&i, "block");
    }
    dom::display_id("my-avatar-default", "none");
    crate::accounts::save_profile();
    crate::presence::publish_presence();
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
    let _ = Map::<String, Value>::new();
}
