//! Room file transfer and the in-app file preview (port of renderer.js
//! L312-330, L5950-5970, L6385-6457, L12542-12965).
//!
//! Wire format (unchanged): `file-meta` JSON, then binary chunks
//! `{"id":…,"fromId":…}|<bytes>` (≤ 64 KiB) over data channels or the MQTT
//! `teamsync/room/<room>/file` topic, then `file-done`.

use crate::i18n::t;
use crate::state::{self, RoomFile};
use crate::{dom, js, rtc, signaling, storage, toast, util};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::*;

pub const CHUNK_SIZE: usize = 64 * 1024;
const LARGE_ROOM_FILE_WARN_THRESHOLD: f64 = 250.0 * 1024.0 * 1024.0;
const ROOM_FILE_WARN_SKIP_KEY: &str = "teamsync_skip_large_file_warning";
const MAX_PENDING_ROOM_BYTES: usize = 300 * 1024 * 1024;
const MAX_PENDING_ROOM_FILES: usize = 4;
const FP_MAX_HIGHLIGHTS: usize = 500;
const FP_MAX_PREVIEW_BYTES: f64 = 4.0 * 1024.0 * 1024.0;

#[derive(Default)]
struct Preview {
    raw: String,
    hits: Vec<HtmlElement>,
    index: i64,
    case_sensitive: bool,
}

thread_local! {
    /// Blob URLs of shared files; revoked when leaving the room.
    static CHAT_BLOB_URLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static FP: RefCell<Preview> = RefCell::new(Preview { index: -1, ..Default::default() });
    static FP_DEBOUNCE: dom::Timer = const { dom::Timer::new() };
    static BOUND: Cell<bool> = const { Cell::new(false) };
}

pub fn release_chat_blob_urls() {
    for u in CHAT_BLOB_URLS.with(|c| std::mem::take(&mut *c.borrow_mut())) {
        util::revoke_url(&u);
        crate::media::forget_chat_media(&u);
    }
}

pub fn clear_buffers() {
    state::with_mut(|s| s.room_files.clear());
}

fn track_blob(url: &str, blob: &Blob, name: &str) {
    CHAT_BLOB_URLS.with(|c| c.borrow_mut().push(url.to_string()));
    // "Add to collection" reads from this registry (CSP blocks fetch(blob:)).
    crate::media::register_chat_media(url, blob, name);
}

// ------------------------------------------------------------ receiving

/// Splits `<json header>|<bytes>`; the header must sit in the first 100 bytes.
fn split_chunk(buf: &[u8]) -> Option<(Value, &[u8])> {
    let pipe = buf.iter().take(100).position(|&b| b == b'|').filter(|&i| i > 0)?;
    let header: Value = serde_json::from_slice(&buf[..pipe]).ok()?;
    Some((header, &buf[pipe + 1..]))
}

pub fn on_room_chunk(peer_id: &str, bytes: &js_sys::Uint8Array, from_dc: bool) {
    let buf = bytes.to_vec();
    let Some((header, chunk)) = split_chunk(&buf) else { return };
    let id = header["id"].as_str().unwrap_or("").to_string();
    let from = header["fromId"].as_str().unwrap_or("");
    let progress = state::with_mut(|s| {
        let f = s.room_files.get_mut(&id)?;
        let sender_ok = if from_dc { from == peer_id && f.peer_id == peer_id } else { from == f.peer_id };
        if !sender_ok || chunk.len() > CHUNK_SIZE || f.received + chunk.len() > f.size {
            return None;
        }
        f.chunks.push(js_sys::Uint8Array::from(chunk));
        f.received += chunk.len();
        f.last_chunk_at = dom::now();
        Some((f.received, f.size))
    });
    if let Some((r, total)) = progress {
        update_file_progress(&id, r as f64, total as f64);
    }
}

fn valid_file_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 100 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn handle_message(peer_id: &str, ty: &str, msg: &Value) {
    let id = msg["id"].as_str().unwrap_or("").to_string();
    if ty == "file-meta" {
        let name = msg["name"].as_str().unwrap_or("");
        let size = msg["size"].as_u64().filter(|s| *s > 0).map(|s| s as usize);
        let mime = msg["mime"].as_str();
        let (Some(size), Some(mime)) = (size, mime) else { return };
        if !valid_file_id(&id) || name.is_empty() || name.chars().count() > 255 || mime.len() > 128 {
            return;
        }
        let ok = state::with_mut(|s| {
            let pending: usize = s.room_files.values().map(|f| f.size).sum();
            if s.room_files.contains_key(&id) || s.room_files.len() >= MAX_PENDING_ROOM_FILES || pending + size > MAX_PENDING_ROOM_BYTES {
                return false;
            }
            let mut meta = msg.clone();
            meta["name"] = json!(util::safe_file_name(name));
            s.room_files.insert(
                id.clone(),
                RoomFile { peer_id: peer_id.to_string(), meta, size, chunks: Vec::new(), received: 0, last_chunk_at: dom::now() },
            );
            true
        });
        if ok {
            append_file_msg(&id, &util::safe_file_name(name), size as f64, mime);
        }
        return;
    }
    // file-done
    let f = state::with_mut(|s| {
        let f = s.room_files.get(&id)?;
        if f.peer_id != peer_id {
            return None;
        }
        s.room_files.remove(&id)
    });
    let Some(f) = f else { return };
    if f.received != f.size {
        return;
    }
    let name = f.meta["name"].as_str().unwrap_or("dosya").to_string();
    let mime = f.meta["mime"].as_str().unwrap_or("").to_string();
    let parts = js_sys::Array::new();
    for c in &f.chunks {
        parts.push(c);
    }
    let bag = BlobPropertyBag::new();
    bag.set_type(&mime);
    let Ok(blob) = Blob::new_with_u8_array_sequence_and_options(&parts, &bag) else { return };
    let url = util::object_url(&blob);
    track_blob(&url, &blob, &name);
    if let Some(div) = dom::by_id(&format!("file-{id}")) {
        render_file_ready(&div, &url, &blob, &name, &mime);
    }
}

const DL_ICON_IMG: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><g class="dl-arrow"><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></g></svg>"#;
const VIEW_ICON: &str = r#"<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"></path><circle cx="12" cy="12" r="3"></circle></svg>"#;
const DL_ICON: &str = r#"<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></svg>"#;

/// Turns a finished file card into an inline image or preview/download buttons.
fn render_file_ready(div: &HtmlElement, url: &str, blob: &Blob, name: &str, mime: &str) {
    if util::is_image_file(name, mime) {
        div.set_inner_html("");
        for (k, v) in [("background", "transparent"), ("border", "none"), ("padding", "0")] {
            dom::set_style(div, k, v);
        }
        let wrap = dom::create_with("div", "img-wrap", "");
        dom::set_style(&wrap, "margin-top", "0");
        wrap.set_inner_html(&format!(
            r#"
            <img src="{u}" class="chat-img" />
            <a href="{u}" download="{n}" class="dl-btn" title="İndir" aria-label="İndir">{DL_ICON_IMG}</a>
          "#,
            u = dom::esc(url),
            n = dom::esc(name)
        ));
        let _ = div.append_child(&wrap);
        return;
    }
    let group = dom::create_with("div", "file-actions", "");
    if util::is_previewable_file(name, mime) {
        let b = dom::create_with("button", "text-dl view-btn", &format!("{VIEW_ICON} {}", dom::esc(&t("viewer.preview"))));
        dom::set_attr(&b, "type", "button");
        let (blob, name) = (blob.clone(), name.to_string());
        dom::on_el(&b, "click", move |_| open_file_preview(&blob, &name));
        let _ = group.append_child(&b);
    }
    let a: HtmlAnchorElement = dom::create("a").unchecked_into();
    a.set_href(url);
    a.set_download(&util::safe_file_name(name));
    a.set_class_name("text-dl");
    a.set_inner_html(&format!("{DL_ICON} {}", dom::esc(&t("viewer.download"))));
    let _ = group.append_child(&a);
    if let Some(p) = dom::qs_in(div, ".prog-wrap") {
        p.remove();
    }
    let _ = div.append_child(&group);
}

pub fn append_file_msg(file_id: &str, name: &str, size: f64, mime: &str) {
    let Some(wrap) = dom::by_id("msgs") else { return };
    let div = dom::create_with("div", "msg-file", "");
    div.set_id(&format!("file-{file_id}"));
    div.set_inner_html(&format!(
        r#"
    <div class="icon">{}</div>
    <div class="info">
      <div class="name">{}</div>
      <div class="muted">{:.2} MB</div>
      <div class="prog-wrap"><div class="prog" id="prog-{}"></div></div>
    </div>
  "#,
        util::file_card_icon(name, mime),
        dom::esc(name),
        size / 1024.0 / 1024.0,
        dom::esc(file_id)
    ));
    let _ = wrap.append_child(&div);
    dom::scroll_to_bottom(&wrap);
}

fn remove_file_progress(file_id: &str) {
    if let Some(p) = dom::qs(&format!("#file-{} .prog-wrap", file_id)) {
        p.remove();
    }
}

pub fn update_file_progress(file_id: &str, received: f64, total: f64) {
    let Some(p) = dom::by_id(&format!("prog-{file_id}")) else { return };
    if !total.is_finite() || total <= 0.0 {
        return;
    }
    let pct = (received / total * 100.0).clamp(0.0, 100.0);
    dom::set_style(&p, "width", &format!("{pct}%"));
    if pct >= 100.0 {
        if let Some(parent) = p.parent_element() {
            parent.remove();
        }
    }
}

// ---------------------------------------------------------------- sending

/// Warn (not block) on big files; "don't show again" persists.
async fn confirm_large_file_send(file: &File) -> bool {
    if storage::get(ROOM_FILE_WARN_SKIP_KEY).as_deref() == Some("1") {
        return true;
    }
    let modal = match dom::by_id("large-file-warn-modal") {
        Some(m) => m,
        None => {
            let m = dom::create("div");
            m.set_id("large-file-warn-modal");
            m.set_class_name("hidden");
            dom::set_attr(&m, "style", "position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: rgba(0,0,0,0.85); z-index: 10000; display: flex; align-items: center; justify-content: center; backdrop-filter: blur(5px);");
            m.set_inner_html(r#"
        <div class="mcard" style="background: #1e293b; border: 1px solid rgba(255,255,255,0.1); border-radius: 12px; box-shadow: 0 8px 32px rgba(0,0,0,0.5); width: 400px; padding: 24px; text-align: center;">
          <h3 style="margin-top: 0; margin-bottom: 15px; font-size: 20px; color: #f8fafc;">⚠️ Büyük Dosya</h3>
          <p id="large-file-warn-message" style="margin-bottom: 18px; color: #94a3b8; font-size: 15px; line-height: 1.5;"></p>
          <label style="display: flex; align-items: center; gap: 8px; margin-bottom: 20px; color: #94a3b8; font-size: 13px; cursor: pointer; justify-content: center;">
            <input type="checkbox" id="large-file-warn-skip" style="width: 16px; height: 16px; cursor: pointer;" />
            Bir daha gösterme
          </label>
          <div style="display: flex; gap: 12px; justify-content: center;">
            <button id="large-file-warn-yes" class="btn-pri" style="flex: 1; padding: 10px; border-radius: 8px; background: #ef4444; border: none; color: white; font-weight: bold; cursor: pointer; transition: 0.2s;">Yine de Gönder</button>
            <button id="large-file-warn-no" class="btn-sec" style="flex: 1; padding: 10px; border-radius: 8px; background: rgba(255,255,255,0.1); border: 1px solid rgba(255,255,255,0.2); color: white; font-weight: bold; cursor: pointer; transition: 0.2s;">İptal</button>
          </div>
        </div>
      "#);
            let _ = dom::body().append_child(&m);
            m
        }
    };
    dom::set_text_id(
        "large-file-warn-message",
        &format!(
            "\"{}\" dosyası {:.1} MB. Büyük dosyalar gönderim ve alım tarafında yavaş olabilir. Yine de göndermek istiyor musunuz?",
            file.name(),
            file.size() / 1024.0 / 1024.0
        ),
    );
    dom::set_checked("large-file-warn-skip", false);
    dom::remove_class(&modal, "hidden");
    let (tx, rx) = crate::modals::futures_oneshot::<bool>();
    let tx = std::rc::Rc::new(RefCell::new(Some(tx)));
    let mut listeners = Vec::new();
    for (id, val) in [("large-file-warn-yes", true), ("large-file-warn-no", false)] {
        if let Some(b) = dom::by_id(id) {
            let tx = tx.clone();
            listeners.push(dom::Listener::new(b.as_ref(), "click", false, move |_| {
                if let Some(f) = tx.borrow_mut().take() {
                    f(val);
                }
            }));
        }
    }
    let yes = rx.await.unwrap_or(false);
    for l in listeners {
        l.remove();
    }
    if yes && dom::checked("large-file-warn-skip") {
        storage::set(ROOM_FILE_WARN_SKIP_KEY, "1");
    }
    dom::add_class(&modal, "hidden");
    yes
}

fn chunk_message(file_id: &str, my_id: &str, chunk: &[u8]) -> Vec<u8> {
    let mut out = json!({ "id": file_id, "fromId": my_id }).to_string().into_bytes();
    out.push(b'|');
    out.extend_from_slice(chunk);
    out
}

async fn read_slice(file: &File, start: f64, end: f64) -> Option<Vec<u8>> {
    let blob = file.slice_with_f64_and_f64(start, end).ok()?;
    let buf = JsFuture::from(blob.array_buffer()).await.ok()?;
    Some(js_sys::Uint8Array::new(&buf).to_vec())
}

pub async fn send_file(file: File) {
    if file.size() > LARGE_ROOM_FILE_WARN_THRESHOLD && !confirm_large_file_send(&file).await {
        return;
    }
    let id = util::uuid();
    let (name, size, mime) = (file.name(), file.size(), file.type_());
    append_file_msg(&id, &name, size, &mime);
    let my_id = state::my_id();
    let open: Vec<RtcDataChannel> = state::peers()
        .iter()
        .filter_map(|(_, p)| p.borrow().dc.clone())
        .filter(|dc| dc.ready_state() == RtcDataChannelState::Open)
        .collect();
    let meta = json!({ "type": "file-meta", "id": id, "name": name, "size": size as u64, "mime": mime });
    if !open.is_empty() {
        for dc in &open {
            let _ = dc.send_with_str(&meta.to_string());
        }
        let mut offset = 0.0;
        while offset < size {
            let Some(chunk) = read_slice(&file, offset, (offset + CHUNK_SIZE as f64).min(size)).await else { break };
            let msg = chunk_message(&id, &my_id, &chunk);
            for dc in &open {
                if dc.ready_state() == RtcDataChannelState::Open {
                    while dc.buffered_amount() > 2 * 1024 * 1024 {
                        dom::sleep(50).await;
                    }
                    let _ = dc.send_with_u8_array(&msg);
                }
            }
            offset += chunk.len() as f64;
            update_file_progress(&id, offset, size);
        }
        for dc in &open {
            let _ = dc.send_with_str(&json!({ "type": "file-done", "id": id }).to_string());
        }
    } else if signaling::connected() && crate::room::in_room() {
        if size > 2.0 * 1024.0 * 1024.0 {
            toast::warn(&t("toast.largeFileMqttWarning"));
        }
        rtc::broadcast(meta);
        let topic = format!("teamsync/room/{}/file", state::with(|s| s.room.clone()));
        let mut offset = 0.0;
        while offset < size {
            let Some(chunk) = read_slice(&file, offset, (offset + CHUNK_SIZE as f64).min(size)).await else { break };
            // QoS 1: plain QoS 0 silently lost chunks.
            signaling::publish_bytes(&topic, &chunk_message(&id, &my_id, &chunk));
            offset += chunk.len() as f64;
            update_file_progress(&id, offset, size);
            dom::sleep(15).await;
        }
        rtc::broadcast(json!({ "type": "file-done", "id": id }));
    }
    if let Some(div) = dom::by_id(&format!("file-{id}")) {
        remove_file_progress(&id);
        let url = util::object_url(&file);
        track_blob(&url, &file, &name);
        render_file_ready(&div, &url, &file, &name, &mime);
    }
}

pub fn init_file_transfer() {
    if BOUND.with(|b| b.replace(true)) {
        return;
    }
    let overlay = dom::by_id("drop-overlay");
    let doc = dom::document();
    if let Some(o) = overlay.clone() {
        dom::on_el(doc.as_ref(), "dragover", move |e| {
            e.prevent_default();
            dom::add_class(&o, "active");
        });
    }
    if let Some(o) = overlay.clone() {
        dom::on_el(doc.as_ref(), "dragleave", move |e| {
            if dom::event_target_el(&e).is_some_and(|t| o.is_same_node(Some(&t))) {
                dom::remove_class(&o, "active");
            }
        });
    }
    dom::on_el(doc.as_ref(), "drop", move |e| {
        e.prevent_default();
        if let Some(o) = &overlay {
            dom::remove_class(o, "active");
        }
        let Some(file) = e.dyn_ref::<DragEvent>().and_then(|d| d.data_transfer()).and_then(|dt| dt.files()).and_then(|f| f.get(0)) else {
            return;
        };
        // The file goes wherever the shell is: a DM in DM view, the room in
        // call view, nowhere on the friends list.
        match crate::shell::core::current_view().as_str() {
            "dm" => dom::spawn(async move {
                crate::dm::send_dm_file(file).await;
            }),
            "call" => dom::spawn(send_file(file)),
            _ => {}
        }
    });
    dom::on_click("fbtn", |e| {
        let anchor = e.current_target().and_then(|t| t.dyn_into::<HtmlElement>().ok());
        if !anchor.is_some_and(|a| crate::media::open_attachment_menu(&a, "finput", "room")) {
            dom::click_id("finput");
        }
    });
    if let Some(fi) = dom::input("finput") {
        let f2 = fi.clone();
        dom::on_el(&fi, "change", move |_| {
            if let Some(file) = f2.files().and_then(|l| l.get(0)) {
                dom::spawn(send_file(file));
            }
        });
    }
    init_file_preview_modal();
}

// ---------------------------------------------------------------- preview

fn escape_regex_free_find(hay: &str, needle: &str, case_sensitive: bool) -> Vec<(usize, usize)> {
    // Plain substring search (the old RegExp escaped every metacharacter).
    let mut out = Vec::new();
    if needle.is_empty() {
        return out;
    }
    if case_sensitive {
        let mut start = 0;
        while let Some(i) = hay[start..].find(needle) {
            out.push((start + i, start + i + needle.len()));
            start += i + needle.len();
            if out.len() > FP_MAX_HIGHLIGHTS {
                break;
            }
        }
    } else {
        // Case-insensitive: compare char-wise lowercased windows.
        let n: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
        let idx: Vec<(usize, char)> = hay.char_indices().collect();
        let mut i = 0;
        while i < idx.len() {
            let mut j = 0;
            let mut k = i;
            let mut buf: Vec<char> = Vec::new();
            while k < idx.len() && buf.len() < n.len() {
                buf.extend(idx[k].1.to_lowercase());
                k += 1;
                j += 1;
            }
            if buf == n {
                let end = idx.get(k).map(|c| c.0).unwrap_or(hay.len());
                out.push((idx[i].0, end));
                i += j.max(1);
                if out.len() > FP_MAX_HIGHLIGHTS {
                    break;
                }
            } else {
                i += 1;
            }
        }
    }
    out
}

/// Highlights matches with <mark>; only the first 500 are wrapped (a file of
/// millions of hits used to freeze the UI).
fn render_highlights(query: &str) {
    let Some(text_el) = dom::by_id("fp-text") else { return };
    let (raw, cs) = FP.with(|f| {
        let f = f.borrow();
        (f.raw.clone(), f.case_sensitive)
    });
    FP.with(|f| {
        let mut f = f.borrow_mut();
        f.hits.clear();
        f.index = -1;
    });
    if query.is_empty() {
        dom::set_text(&text_el, &raw);
        dom::set_text_id("fp-search-count", "");
        return;
    }
    let mut ranges = escape_regex_free_find(&raw, query, cs);
    let truncated = ranges.len() > FP_MAX_HIGHLIGHTS;
    ranges.truncate(FP_MAX_HIGHLIGHTS);
    let mut html = String::new();
    let mut last = 0;
    for (n, (s, e)) in ranges.iter().enumerate() {
        html.push_str(&dom::esc(&raw[last..*s]));
        html.push_str(&format!(r#"<mark class="fp-hit" data-hit="{n}">{}</mark>"#, dom::esc(&raw[*s..*e])));
        last = *e;
    }
    html.push_str(&dom::esc(&raw[last..]));
    text_el.set_inner_html(&html);
    let hits = dom::qsa_in(&text_el, ".fp-hit");
    let count = hits.len();
    FP.with(|f| f.borrow_mut().hits = hits);
    dom::set_text_id("fp-search-count", &if count > 0 { format!("0/{count}{}", if truncated { "+" } else { "" }) } else { "0/0".into() });
    if count > 0 {
        go_to_hit(0);
    }
}

fn go_to_hit(index: i64) {
    let (hit, i, n) = FP.with(|f| {
        let mut f = f.borrow_mut();
        let n = f.hits.len() as i64;
        if n == 0 {
            return (None, 0, 0);
        }
        if f.index >= 0 {
            if let Some(h) = f.hits.get(f.index as usize) {
                dom::remove_class(h, "fp-hit-active");
            }
        }
        f.index = ((index % n) + n) % n;
        (f.hits.get(f.index as usize).cloned(), f.index, n)
    });
    let Some(hit) = hit else { return };
    dom::add_class(&hit, "fp-hit-active");
    let o = ScrollIntoViewOptions::new();
    o.set_block(ScrollLogicalPosition::Center);
    hit.scroll_into_view_with_scroll_into_view_options(&o);
    dom::set_text_id("fp-search-count", &format!("{}/{n}", i + 1));
}

pub fn open_file_preview(blob: &Blob, name: &str) {
    let Some(modal) = dom::by_id("file-preview-modal") else { return };
    let url = util::object_url(blob);
    dom::set_attr(&modal, "data-preview-url", &url);
    dom::set_text_id("fp-name", name);
    if let Some(dl) = dom::by_id_as::<HtmlAnchorElement>("fp-download") {
        dl.set_href(&url);
        dl.set_download(name);
    }
    let text_el = dom::by_id("fp-text");
    let frame = dom::by_id_as::<HtmlIFrameElement>("fp-frame");
    let video = dom::by_id_as::<HtmlVideoElement>("fp-video");
    for id in ["fp-text", "fp-frame", "fp-video", "fp-search"] {
        dom::class_id(id, "hidden", true);
    }
    if let Some(t) = &text_el {
        dom::set_text(t, "");
    }
    if let Some(f) = &frame {
        let _ = f.remove_attribute("src");
    }
    if let Some(v) = &video {
        let _ = v.pause();
        let _ = v.remove_attribute("src");
        v.load();
    }
    dom::set_value("fp-search-input", "");
    FP_DEBOUNCE.with(|d| d.clear());
    FP.with(|f| *f.borrow_mut() = Preview { index: -1, ..Default::default() });
    if let Some(b) = dom::by_id("fp-search-case") {
        dom::set_attr(&b, "aria-pressed", "false");
    }
    let mime = blob.type_();
    if util::is_video_file(name, &mime) {
        if let Some(v) = &video {
            v.set_src(&url);
            dom::remove_class(v, "hidden");
        }
    } else if util::is_pdf_file(name, &mime) {
        if let Some(f) = &frame {
            f.set_src(&url);
            dom::remove_class(f, "hidden");
        }
    } else {
        dom::class_id("fp-search", "hidden", false);
        dom::class_id("fp-text", "hidden", false);
        let truncated = blob.size() > FP_MAX_PREVIEW_BYTES;
        let target = if truncated { blob.slice_with_f64_and_f64(0.0, FP_MAX_PREVIEW_BYTES).unwrap_or(blob.clone()) } else { blob.clone() };
        dom::spawn(async move {
            if let Ok(txt) = JsFuture::from(target.text()).await {
                let txt = txt.as_string().unwrap_or_default();
                if let Some(t) = dom::by_id("fp-text") {
                    dom::set_text(&t, &txt);
                }
                FP.with(|f| f.borrow_mut().raw = txt);
                if truncated {
                    toast::info(&format!(
                        "Dosya büyük, yalnızca ilk {} gösteriliyor. Tamamı için indir.",
                        util::format_file_size(FP_MAX_PREVIEW_BYTES)
                    ));
                }
            }
        });
    }
    dom::remove_class(&modal, "hidden");
    dom::set_attr(&modal, "aria-hidden", "false");
}

pub fn close_file_preview() {
    let Some(modal) = dom::by_id("file-preview-modal") else { return };
    if dom::has_class(&modal, "hidden") {
        return;
    }
    dom::add_class(&modal, "hidden");
    dom::set_attr(&modal, "aria-hidden", "true");
    if let Some(f) = dom::by_id("fp-frame") {
        let _ = f.remove_attribute("src");
    }
    if let Some(v) = dom::by_id_as::<HtmlVideoElement>("fp-video") {
        let _ = v.pause();
        let _ = v.remove_attribute("src");
        v.load();
    }
    if let Some(u) = dom::attr(&modal, "data-preview-url") {
        util::revoke_url(&u);
        dom::remove_attr(&modal, "data-preview-url");
    }
    FP.with(|f| *f.borrow_mut() = Preview { index: -1, ..Default::default() });
    FP_DEBOUNCE.with(|d| d.clear());
}

/// The preview window is used by DMs too, so it is wired once at startup.
pub fn init_preview() {
    init_file_preview_modal();
}

fn init_file_preview_modal() {
    thread_local! {
        static PREVIEW_BOUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if PREVIEW_BOUND.with(|b| b.replace(true)) {
        return;
    }
    let Some(modal) = dom::by_id("file-preview-modal") else { return };
    dom::on_click("fp-close", |_| close_file_preview());
    // DM bubbles are re-rendered constantly: delegate.
    dom::on_el(dom::document().as_ref(), "click", |e| {
        let Some(btn) = dom::closest(&e, "[data-dm-preview]") else { return };
        let data = dom::data(&btn, "dmPreview").unwrap_or_default();
        if let Some(blob) = util::data_url_to_blob(&data) {
            open_file_preview(&blob, &dom::data(&btn, "dmPreviewName").unwrap_or_else(|| "dosya".into()));
        }
    });
    let m2 = modal.clone();
    dom::on_el(&modal, "click", move |e| {
        if dom::event_target_el(&e).is_some_and(|t| m2.is_same_node(Some(&t))) {
            close_file_preview();
        }
    });
    let Some(input) = dom::input("fp-search-input") else { return };
    let i2 = input.clone();
    dom::on_el(&input, "input", move |_| {
        let v = i2.value();
        FP_DEBOUNCE.with(|d| d.set(150, move || render_highlights(&v)));
    });
    let i3 = input.clone();
    dom::on_el(&input, "keydown", move |e| {
        let Some(k) = dom::as_kb(&e) else { return };
        if k.key() == "Enter" {
            e.prevent_default();
            FP_DEBOUNCE.with(|d| d.clear());
            render_highlights(&i3.value());
            let cur = FP.with(|f| f.borrow().index);
            go_to_hit(cur + if k.shift_key() { -1 } else { 1 });
        } else if k.key() == "Escape" {
            e.stop_propagation();
            let _ = i3.blur();
        }
    });
    dom::on_click("fp-search-next", |_| go_to_hit(FP.with(|f| f.borrow().index) + 1));
    dom::on_click("fp-search-prev", |_| go_to_hit(FP.with(|f| f.borrow().index) - 1));
    let i4 = input.clone();
    dom::on_click("fp-search-case", move |_| {
        let cs = FP.with(|f| {
            let mut f = f.borrow_mut();
            f.case_sensitive = !f.case_sensitive;
            f.case_sensitive
        });
        if let Some(b) = dom::by_id("fp-search-case") {
            dom::set_attr(&b, "aria-pressed", if cs { "true" } else { "false" });
        }
        render_highlights(&i4.value());
    });
    let m3 = modal.clone();
    dom::on_el(dom::document().as_ref(), "keydown", move |e| {
        if dom::has_class(&m3, "hidden") {
            return;
        }
        let Some(k) = dom::as_kb(&e) else { return };
        if k.key() == "Escape" {
            close_file_preview();
            return;
        }
        // Ctrl/Cmd+F opens our own search box, not the browser's.
        let search_visible = dom::by_id("fp-search").is_some_and(|s| !dom::has_class(&s, "hidden"));
        if (k.ctrl_key() || k.meta_key()) && k.key().to_lowercase() == "f" && search_visible {
            e.prevent_default();
            let _ = input.focus();
            input.select();
        }
    });
    let _ = js::obj();
}
