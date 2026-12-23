//! Shared browser: one host plus authorised users drive a real browser that
//! everyone sees. The page is a native child webview (app/src/browser.rs)
//! laid over `#sb-webview`; navigation and video play/pause/seek are synced
//! with timestamps (last writer wins), the host beacons its session every 5 s
//! so late joiners can always join, and the host role passes on if the host
//! leaves (port of js/shared-browser.js).

use crate::{bridge, dom, focus, rtc, state, toast};
use serde_json::{json, Value};
use std::cell::RefCell;

/// Uzak senkronun yerel videoda yarattığı durum; tek seferlik yankı jetonu.
#[derive(Clone, Copy)]
struct Echo {
    paused: bool,
    t: f64,
    rate: f64,
    at: f64,
}

impl Echo {
    fn matches(&self, paused: bool, time: f64, now: f64) -> bool {
        let expected = if self.paused { self.t } else { self.t + (now - self.at) / 1000.0 * self.rate };
        now - self.at <= 4000.0 && paused == self.paused && (time - expected).abs() <= 3.5
    }
}

#[derive(Default)]
struct Sb {
    host: Option<String>,
    joined: bool,
    started_at: f64,
    authorized: Vec<String>,
    auth_ts: f64,
    last_url: String,
    desired_url: String,
    applied_remote_url: String,
    remote_nav_ts: f64,
    last_nav_ts: f64,
    last_video: Option<(bool, f64, f64, f64)>,
    last_action_ts: f64,
    last_video_sync_ts: f64,
    last_routine_sync_ts: f64,
    remote_echo: Option<Echo>,
    sync_apply_seq: u64,
    current_url: String,
    bounds: Option<(i64, i64, i64, i64, bool)>,
    last_thumb_scan: f64,
    thumb_scan_busy: bool,
}

thread_local! {
    static S: RefCell<Sb> = RefCell::new(Sb::default());
}

fn s<R>(f: impl FnOnce(&mut Sb) -> R) -> R {
    S.with(|x| f(&mut x.borrow_mut()))
}

fn me() -> String {
    state::my_id()
}

fn card_open() -> bool {
    dom::by_id("sb-card").is_some_and(|c| !dom::has_class(&c, "hidden"))
}

fn norm(u: &str) -> &str {
    u.trim_end_matches('/')
}

// ------------------------------ native view ------------------------------

async fn eval(script: &str) -> Value {
    bridge::invoke_raw("sb_eval", json!({ "script": script })).await.ok().and_then(|v| crate::js::from_js::<Value>(v)).unwrap_or(Value::Null)
}

fn eval_bg(script: String) {
    dom::spawn(async move {
        eval(&script).await;
    });
}

fn current_url() -> String {
    s(|x| x.current_url.clone())
}

fn set_muted(m: bool) {
    bridge::send("sb_set_muted", json!({ "muted": m }));
}

fn navigate_raw(url: &str) {
    s(|x| x.current_url = url.to_string());
    bridge::send("sb_navigate", json!({ "url": url }));
}

/// The view must never cover open dialogs, menus or the auth panel.
fn overlay_open() -> bool {
    dom::qs(".srv-modal-overlay, .ts-popover, .ts-dialog-overlay, .modal:not(.hidden), #settings-modal:not(.hidden), #activities-modal:not(.hidden)").is_some()
        || dom::by_id("sb-auth-panel").is_some_and(|p| !dom::has_class(&p, "hidden"))
}

fn sync_bounds() {
    let next = match dom::by_id("sb-webview").filter(|_| card_open()) {
        Some(el) => {
            let r = dom::rect(&el);
            let visible = r.width() > 2.0 && r.height() > 2.0 && dom::is_visible(&el) && !overlay_open() && crate::js::get_str(dom::document().as_ref(), "visibilityState").as_deref() != Some("hidden");
            (r.left().round() as i64, r.top().round() as i64, r.width().round() as i64, r.height().round() as i64, visible)
        }
        None => (0, 0, 0, 0, false),
    };
    if s(|x| x.bounds == Some(next)) {
        return;
    }
    let had = s(|x| x.bounds.replace(next));
    if !next.4 && had.is_none() {
        return;
    }
    bridge::send("sb_bounds", json!({ "x": next.0, "y": next.1, "w": next.2, "h": next.3, "visible": next.4 }));
}

// ------------------------------ playback control ------------------------------

/// Stops playback before the card hides: mute, empty every media element (a
/// few times, YouTube revives it), stop loading.
fn stop_playback() {
    set_muted(true);
    eval_bg(
        r#"(() => {
      const kill = () => {
        try { const p = document.getElementById('movie_player'); if (p && typeof p.pauseVideo === 'function') p.pauseVideo(); } catch (e) {}
        document.querySelectorAll('video,audio').forEach(m => { try { m.pause(); m.muted = true; m.removeAttribute('src'); m.load(); } catch (e) {} });
      };
      kill();
      [400, 1000, 2000, 3500, 5000].forEach(d => setTimeout(kill, d));
    })()"#
            .into(),
    );
    bridge::send("sb_history", json!({ "action": "stop" }));
}

/// After closing: park the view on about:blank (instant commit, no late
/// navigation can overwrite a later re-open).
fn ensure_parked(attempt: u32) {
    if card_open() {
        return;
    }
    dom::spawn(async move {
        let cur: String = bridge::invoke("sb_url", json!({})).await.unwrap_or_default();
        let parked = cur.is_empty() || cur == "about:blank" || cur.split("://").nth(1).is_some_and(|r| r.split('/').next().is_some_and(|h| h == "duckduckgo.com" || h.ends_with(".duckduckgo.com")));
        if parked || card_open() {
            return;
        }
        set_muted(true);
        eval_bg("document.querySelectorAll('video,audio').forEach(m => { try { m.pause(); m.muted = true; } catch (e) {} })".into());
        navigate_raw("about:blank");
        if attempt < 8 {
            dom::set_timeout(1200, move || ensure_parked(attempt + 1));
        }
    });
}

fn resume_audio() {
    set_muted(false);
}

/// Navigates and re-checks: a freshly shown view may drop the first request.
fn navigate_view(url: String, attempt: u32) {
    s(|x| x.desired_url = url.clone());
    navigate_raw(&url);
    if attempt >= 10 {
        return;
    }
    dom::set_timeout(900, move || {
        if s(|x| x.desired_url != url) || !card_open() {
            return;
        }
        dom::spawn(async move {
            let cur: String = bridge::invoke("sb_url", json!({})).await.unwrap_or_default();
            if cur.is_empty() || cur == "about:blank" {
                navigate_view(url, attempt + 1);
            }
        });
    });
}

fn apply_remote_nav(url: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    if let Some(i) = dom::input("sb-url") {
        if !dom::active_element().is_some_and(|a| a.is_same_node(Some(&i))) {
            i.set_value(url);
        }
    }
    if norm(&current_url()) == norm(url) {
        return;
    }
    s(|x| {
        x.applied_remote_url = url.to_string();
        x.remote_nav_ts = dom::now();
    });
    navigate_view(url.to_string(), 0);
}

// ------------------------------ authorisation ------------------------------

fn is_host() -> bool {
    s(|x| x.host.as_deref() == Some(me().as_str()))
}

fn can_interact() -> bool {
    let me = me();
    s(|x| match &x.host {
        None => true,
        Some(h) if *h == me => true,
        _ => x.authorized.contains(&me),
    })
}

fn peer_can_interact(pid: &str) -> bool {
    s(|x| match &x.host {
        None => true,
        Some(h) if h == pid => true,
        _ => x.authorized.iter().any(|a| a == pid),
    })
}

/// Toolbar + page lock follow the authorisation state. Focus and Close are
/// never locked.
pub fn update_controls_ui() {
    let host = is_host();
    let can = can_interact();
    if let Some(w) = dom::by_id("sb-auth-wrap") {
        dom::set_display(&w, if host { "block" } else { "none" });
    }
    if !host {
        dom::class_id("sb-auth-panel", "hidden", true);
    }
    for id in ["sb-back", "sb-forward", "sb-refresh", "sb-go"] {
        if let Some(b) = dom::by_id(id) {
            let _ = b.toggle_attribute_with_force("disabled", !can);
            dom::set_style(&b, "opacity", if can { "" } else { "0.35" });
        }
    }
    if let Some(i) = dom::input("sb-url") {
        i.set_disabled(!can);
    }
    dom::class_id("sb-guard", "hidden", can);
    bridge::send("sb_set_locked", json!({ "locked": !can }));
}

fn broadcast_auth() {
    let (list, ts) = s(|x| {
        x.auth_ts = dom::now();
        (x.authorized.clone(), x.auth_ts)
    });
    rtc::broadcast(json!({ "type": "sb-auth", "list": list, "ts": ts }));
}

fn render_auth_panel() {
    let Some(panel) = dom::by_id("sb-auth-panel") else { return };
    let peers = state::peers();
    let mut html = r#"<div style="font-size:12px; font-weight:bold; color:#a1a1aa; margin-bottom:8px; text-transform:uppercase; letter-spacing:0.5px;">Yetkilendirme</div>"#.to_string();
    if peers.is_empty() {
        html.push_str(r#"<div style="font-size:13px; color:#71717a; padding:6px 0;">Odada başka kimse yok</div>"#);
    }
    let auth = s(|x| x.authorized.clone());
    for (id, p) in peers {
        let ok = auth.contains(&id);
        let name = p.borrow().name.clone();
        html.push_str(&format!(
            r#"<div style="display:flex; align-items:center; justify-content:space-between; gap:10px; padding:6px 0; border-bottom:1px solid rgba(255,255,255,0.05);"><span style="font-size:13px; color:#fff; overflow:hidden; text-overflow:ellipsis; white-space:nowrap;">{}</span><button data-sb-auth="{}" style="flex-shrink:0; font-size:12px; padding:4px 10px; border-radius:12px; border:none; cursor:pointer; color:#fff; background:{};">{}</button></div>"#,
            dom::esc(if name.is_empty() { "Bilinmeyen" } else { &name }),
            dom::esc(&id),
            if ok { "#22c55e" } else { "rgba(255,255,255,0.12)" },
            if ok { "Yetkili" } else { "Yetki Ver" }
        ));
    }
    panel.set_inner_html(&html);
}

/// The host left: a deterministic successor (seeded by the departed id, so
/// every client picks the same one) keeps the session alive.
fn handle_host_left(departed: &str) {
    if s(|x| x.host.as_deref() != Some(departed)) {
        return;
    }
    let me = me();
    let connected = |id: &str| id == me || state::peer(id).is_some();
    let mut cands: Vec<String> = s(|x| {
        x.authorized.retain(|a| a != departed);
        x.authorized.iter().filter(|a| connected(a)).cloned().collect()
    });
    if cands.is_empty() {
        cands = std::iter::once(me.clone()).chain(state::peers().into_iter().map(|(k, _)| k)).filter(|k| connected(k)).collect();
    }
    if cands.is_empty() {
        s(|x| x.host = None);
        update_controls_ui();
        return;
    }
    cands.sort();
    let mut h: u32 = 0;
    for c in departed.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(c as u32);
    }
    // Lobideki oturumu yalnız üyeler görür: halef, lobi devriyle aynı sırayla.
    let lobby_next = crate::lobbies::active_lobby().filter(|l| l["activity"] == "sb").and_then(|l| {
        let players = l["players"].as_array().into_iter().flatten().map(|p| &p["id"]);
        std::iter::once(&l["hostId"]).chain(players).filter_map(|v| v.as_str()).find(|id| *id != departed && connected(id)).map(str::to_string)
    });
    let successor = lobby_next.unwrap_or_else(|| cands[(h as usize) % cands.len()].clone());
    s(|x| {
        x.host = Some(successor.clone());
        if x.started_at == 0.0 {
            x.started_at = dom::now();
        }
    });
    if successor == me {
        if card_open() && s(|x| x.joined) {
            toast::info("Kurucu ayrıldı — Ortak Tarayıcı'nın yeni kurucusu sensin");
            rtc::broadcast(state_beacon());
        }
    } else if s(|x| x.joined) {
        let name = state::peer(&successor).map(|p| p.borrow().name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "seçildi".into());
        toast::info(&format!("Kurucu ayrıldı — yeni kurucu: {name}"));
    }
    update_controls_ui();
}

fn state_beacon() -> Value {
    let (started, auth) = s(|x| (x.started_at, x.authorized.clone()));
    json!({ "type": "sb-state", "host": me(), "startedAt": started, "url": current_url(), "auth": auth })
}

// ------------------------------ lobby / room glue ------------------------------

pub fn reset_state() {
    s(|x| {
        let url = std::mem::take(&mut x.current_url);
        let bounds = x.bounds;
        *x = Sb { current_url: url, bounds, ..Sb::default() };
        // The parking navigation must not be broadcast as a user navigation.
        x.applied_remote_url = "https://duckduckgo.com".into();
        x.remote_nav_ts = dom::now();
    });
    let cur = current_url();
    if !cur.is_empty() && cur != "about:blank" {
        stop_playback();
        navigate_raw("about:blank");
        dom::set_timeout(800, || ensure_parked(0));
    }
    sync_bounds();
    update_controls_ui();
}

pub fn on_join_lobby(host_id: &str, creating: bool) {
    s(|x| {
        x.host = Some(host_id.to_string());
        x.joined = true;
        if creating {
            x.authorized.clear();
            x.auth_ts = dom::now();
        }
    });
    update_controls_ui();
    if !creating {
        // Ask the host to sync right away (its loop only speaks on changes).
        rtc::broadcast(json!({ "type": "sb-joined" }));
    }
}

pub fn set_host(host_id: &str) {
    s(|x| x.host = Some(host_id.to_string()));
    update_controls_ui();
}

fn start_msgs() -> Vec<Value> {
    let url = dom::value("sb-url");
    let (started, auth) = s(|x| (x.started_at, x.authorized.clone()));
    let mut v = vec![json!({ "type": "sb-start", "host": me(), "interactive": true, "startedAt": started, "url": url, "auth": auth })];
    if !url.is_empty() {
        v.push(json!({ "type": "sb-nav", "url": url, "ts": dom::now() }));
    }
    v
}

/// Late joiners over a fresh data channel (only when we host).
pub fn late_join_msgs() -> Vec<Value> {
    if is_host() { start_msgs() } else { Vec::new() }
}

pub fn sync_to(peer_id: &str) {
    for m in start_msgs() {
        rtc::broadcast_to(peer_id, m);
    }
}

pub fn on_peer_left(peer_id: &str) {
    handle_host_left(peer_id);
}

// ------------------------------ opening ------------------------------

fn open_card_view() {
    let Some(card) = dom::by_id("sb-card") else { return };
    dom::remove_class(&card, "hidden");
    focus::make_card_focusable(&card);
}

fn join_session() {
    s(|x| x.joined = true);
    focus::remove_inactive_overlay("sb-card");
    if focus::focused().is_none() {
        if let Some(c) = dom::by_id("sb-card") {
            focus::toggle_focus(&c);
        }
    }
    resume_audio();
    let url = s(|x| x.last_url.clone());
    if !url.is_empty() {
        apply_remote_nav(&url);
    }
    update_controls_ui();
    rtc::broadcast(json!({ "type": "sb-sync-req" }));
}

fn launch() {
    dom::class_id("activities-modal", "hidden", true);
    let me = me();
    if s(|x| x.host.as_ref().is_some_and(|h| *h != me)) {
        if let Some(b) = dom::qs("#sb-card .inactive-overlay button") {
            b.click();
            return;
        }
        super::close_all_cards(false, Some("sb-card"));
        open_card_view();
        join_session_guest_direct();
        return;
    }
    super::close_all_cards(false, Some("sb-card"));
    s(|x| x.joined = true);
    open_card_view();
    if focus::focused().is_none() {
        if let Some(c) = dom::by_id("sb-card") {
            focus::toggle_focus(&c);
        }
    }
    resume_audio();
    s(|x| {
        x.host = Some(me.clone());
        x.started_at = dom::now();
        x.authorized.clear();
        x.auth_ts = dom::now();
    });
    update_controls_ui();
    sync_bounds();
    let cur = current_url();
    if cur.is_empty() || cur == "about:blank" {
        navigate_view("https://duckduckgo.com/".into(), 0);
    }
    let started = s(|x| x.started_at);
    rtc::broadcast(json!({ "type": "sb-start", "host": me, "interactive": true, "startedAt": started, "url": current_url(), "auth": [] }));
}

fn join_session_guest_direct() {
    s(|x| x.joined = true);
    if focus::focused().is_none() {
        if let Some(c) = dom::by_id("sb-card") {
            focus::toggle_focus(&c);
        }
    }
    resume_audio();
    let url = s(|x| x.last_url.clone());
    if !url.is_empty() {
        apply_remote_nav(&url);
    }
    update_controls_ui();
    rtc::broadcast(json!({ "type": "sb-sync-req" }));
}

// ------------------------------ page scripts ------------------------------

const ADSKIP_JS: &str = r#"(() => { try {
  if (window.__adskip_injected) return;
  window.__adskip_injected = true;
  const st = document.createElement('style');
  st.textContent = '.ad-showing video, .ad-interrupting video { opacity: 0 !important; } .ad-showing .ytp-ad-player-overlay, .ytp-ad-overlay-slot { opacity: 0 !important; }';
  (document.head || document.documentElement).appendChild(st);
  setInterval(() => { try {
    const skip = document.querySelector('.ytp-ad-skip-button, .ytp-skip-ad-button, .ytp-ad-skip-button-modern, .ytp-ad-overlay-close-button');
    if (skip) skip.click();
    const ad = document.querySelector('.ad-showing, .ad-interrupting, .ytp-ad-player-overlay');
    const v = document.querySelector('video');
    if (ad && v) { v.muted = true; v.playbackRate = 16.0; if (!isNaN(v.duration) && v.duration > 0) v.currentTime = v.duration - 0.1; }
    else if (v && v.muted && window.__adskip_muted) v.muted = false;
    window.__adskip_muted = !!(ad && v);
  } catch (e) {} }, 200);
} catch (e) {} })()"#;

const RYD_JS: &str = r#"(() => {
  if (!location.hostname.includes('youtube.com') || window.__ryd_injected) return;
  window.__ryd_injected = true;
  const fmt = n => n >= 1e9 ? (n / 1e9).toFixed(1) + 'B' : n >= 1e6 ? (n / 1e6).toFixed(1) + 'M' : n >= 1e3 ? (n / 1e3).toFixed(1) + 'K' : String(n);
  const put = text => {
    const b = document.querySelector('dislike-button-view-model button');
    if (!b) return false;
    let el = b.querySelector('.cbox');
    if (!el) { el = document.createElement('span'); el.className = 'cbox'; el.style.cssText = 'margin-left:6px;font-size:1.4rem;font-weight:500;line-height:2rem'; b.appendChild(el); }
    el.textContent = text;
    return true;
  };
  async function update() {
    const id = new URLSearchParams(location.search).get('v');
    if (!id) return;
    try {
      const r = await fetch('https://returnyoutubedislikeapi.com/votes?videoId=' + id);
      const d = await r.json();
      if (!d || !d.dislikes) return;
      const text = fmt(d.dislikes);
      if (!put(text)) {
        const obs = new MutationObserver((m, o) => { if (put(text)) o.disconnect(); });
        obs.observe(document.body, { childList: true, subtree: true });
        setTimeout(() => obs.disconnect(), 15000);
      }
    } catch (e) {}
  }
  window.addEventListener('yt-navigate-finish', update);
  update();
})()"#;

/// Family-safe mode: keyword blur/hide on YouTube lists and a short scan
/// curtain on watch pages.
fn sfw_js(game_mode: bool) -> String {
    let words = [
        "cinsel", "çıplak", "porno", "ifşa", "+18", "seks", "şiddet", "intihar", "kanlı", "vahşet", "kavgası", "kırmızı balık", "pepee", "niloya", "bebek şarkıları", "linç", "utanç verici", "beni tanıyın", "kombin", "benimle hazırlan",
        "grwm", "makyaj", "dedikodu", "magazin", "sevgilim", "aldatma", "kışkırtma", "galaya kaçtım", "vlog", "alışveriş", "sohbet", "soru cevap", "rutin", "cey", "ceylazuli", "limonify", "limonifyclips", "mido", "midoburak",
        "alfacocukgoko", "tugbayiilmaaz", "aydingoksintv", "manifest", "tiktok", "akım", "gıybet", "drama", "bikini", "mayo", "plaj", "frikik", "roleplay", "rp", "hamile", "ergen", "esra çelik", "esrita", "zeynep atılgan", "ahlaksız",
    ];
    format!(
        r#"(() => {{ try {{
  if (window.__sfw_injected) return;
  window.__sfw_injected = true;
  if (location.hostname.includes('youtube.com')) document.cookie = "PREF=f2=8000000; domain=.youtube.com; path=/; max-age=31536000";
  const badWords = {words}.map(w => w.toLocaleLowerCase('tr-TR'));
  const style = document.createElement('style');
  style.textContent = `.ai-sfw-blur {{ filter: blur(30px) !important; pointer-events: none !important; opacity: 0.1 !important; }}
.ai-sfw-hidden {{ display: none !important; width: 0 !important; height: 0 !important; opacity: 0 !important; pointer-events: none !important; position: absolute !important; }}
#ai-scan-overlay {{ position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: rgba(0,0,0,0.98); color: #fff; z-index: 9999999; display: flex; flex-direction: column; align-items: center; justify-content: center; font-family: sans-serif; font-size: 24px; transition: opacity 0.5s; }}
body.ai-sfw-active ytd-feed-filter-chip-bar-renderer, body.ai-sfw-active yt-chip-cloud-renderer, body.ai-sfw-active yt-related-chip-cloud-renderer {{ display: none !important; }}
body.ai-sfw-active ytd-rich-grid-row, body.ai-sfw-active ytd-rich-grid-row > #contents {{ display: contents !important; }}
body.ai-sfw-active ytd-rich-grid-renderer > #contents {{ display: flex !important; flex-wrap: wrap !important; justify-content: flex-start !important; }}`;
  (document.head || document.documentElement).appendChild(style);
  const checkNode = node => {{
    if (!document.body.classList.contains('ai-sfw-active') || !node) return;
    try {{
      const text = (node.innerText || node.textContent || '').toLocaleLowerCase('tr-TR');
      const html = (node.innerHTML || '').toLocaleLowerCase('tr-TR');
      if (!badWords.some(w => text.includes(w) || html.includes('/@' + w) || html.includes('"' + w + '"'))) return;
      if (node.tagName && node.tagName.includes('RENDERER')) {{
        const del = document.createElement('div');
        del.style.cssText = 'padding:10px;text-align:center;color:#ef4444;font-size:12px;font-weight:bold;';
        del.textContent = 'AI Tarafından Silindi';
        node.replaceChildren(del);
        node.classList.add('ai-sfw-hidden');
      }} else node.classList.add('ai-sfw-blur');
    }} catch (e) {{}}
  }};
  if ((location.pathname === '/watch' || location.pathname.startsWith('/shorts/')) && document.body.classList.contains('ai-sfw-active')) {{
    const overlay = document.createElement('div');
    overlay.id = 'ai-scan-overlay';
    const line = (t, css) => {{ const d = document.createElement('div'); d.style.cssText = css; d.textContent = t; return d; }};
    overlay.append(line('Aile Dostu Yapay Zeka — Analiz Ediyor...', 'margin-bottom:20px; text-align:center;'), line('(İçerik Taranıyor)', 'font-size:16px;color:#aaa;'));
    document.body.appendChild(overlay);
    setTimeout(() => {{ try {{
      const t = document.querySelector('h1, h2.title');
      if (t && t.innerText && badWords.some(w => t.innerText.toLocaleLowerCase('tr-TR').includes(w))) {{
        overlay.replaceChildren(line('Bu Video Yapay Zeka Tarafından Engellendi.', 'color:#ef4444; text-align:center;'), line('(Sakıncalı İçerik)', 'font-size:16px;'));
        const v = document.querySelector('video'); if (v) v.remove();
        return;
      }}
      overlay.style.opacity = '0'; setTimeout(() => overlay.remove(), 500);
    }} catch (e) {{ overlay.remove(); }} }}, 1500);
  }}
  setInterval(() => {{ try {{ document.querySelectorAll('ytd-rich-item-renderer, ytd-video-renderer, ytd-compact-video-renderer, ytd-reel-video-renderer').forEach(checkNode); }} catch (e) {{}} }}, {interval});
}} catch (e) {{}} }})()"#,
        words = serde_json::to_string(&words[..]).unwrap_or_else(|_| "[]".into()),
        interval = if game_mode { 4500 } else { 1500 }
    )
}

const TICK_JS: &str = r#"(() => {
  const skip = document.querySelector('.ytp-ad-skip-button, .ytp-skip-ad-button, .ytp-ad-overlay-close-button');
  if (skip) skip.click();
  const ad = document.querySelector('.ad-showing, .ad-interrupting, .ytp-ad-player-overlay');
  const v = document.querySelector('video');
  if (ad && v) { v.playbackRate = 16.0; v.muted = true; if (!isNaN(v.duration) && v.duration > 0) v.currentTime = v.duration - 0.1; }
  document.querySelectorAll('ytd-reel-video-renderer, ytd-rich-item-renderer, ytd-video-renderer, ytd-promoted-sparkles-web-renderer, ytd-ad-slot-renderer').forEach(el => {
    const tag = el.tagName.toLowerCase();
    if (tag.includes('ad-slot') || tag.includes('promoted')) { el.remove(); return; }
    for (const b of el.querySelectorAll('.badge-shape-wiz__text, #ad-badge, .ytd-badge-supported-renderer, [id^="ad-text"]')) {
      const t = b.innerText ? b.innerText.trim().toLowerCase() : '';
      if (t === 'sponsorlu' || t === 'ad' || t === 'reklam') { el.remove(); break; }
    }
  });
  if (!window.__sbActionTracker) {
    window.__sbActionTracker = true;
    window.__sbLastUserAction = 0;
    const mark = () => { if (Date.now() - (window.__sbApplying || 0) < 400) return; window.__sbLastUserAction = Date.now(); };
    document.addEventListener('play', mark, true);
    document.addEventListener('pause', mark, true);
    document.addEventListener('seeked', mark, true);
  }
  if (ad) return { ad: true };
  if (!v) return null;
  return { paused: v.paused, currentTime: v.currentTime, rate: v.playbackRate || 1, readyState: v.readyState };
})()"#;

fn on_dom_ready() {
    eval_bg(ADSKIP_JS.into());
    let me = me();
    if s(|x| x.joined && x.host.as_ref().is_some_and(|h| *h != me)) {
        rtc::broadcast(json!({ "type": "sb-sync-req" }));
    }
    let game = state::with(|st| st.game_mode);
    eval_bg(sfw_js(game));
    eval_bg(RYD_JS.into());
}

fn on_local_nav(url: &str, user: bool) {
    s(|x| {
        x.last_video = None;
        x.remote_echo = None;
        x.last_action_ts = 0.0;
        x.current_url = url.to_string();
    });
    if let Some(i) = dom::input("sb-url") {
        if !dom::active_element().is_some_and(|a| a.is_same_node(Some(&i))) {
            i.set_value(url);
        }
    }
    // The echo of a remote navigation (and its redirect chain) is not re-broadcast,
    // but a real user click always is.
    if !user {
        let (applied, ts) = s(|x| (x.applied_remote_url.clone(), x.remote_nav_ts));
        if norm(url) == norm(&applied) || dom::now() - ts < 2500.0 {
            return;
        }
    }
    if !s(|x| x.joined && x.host.is_some()) || !can_interact() {
        return;
    }
    let ts = dom::now();
    s(|x| {
        x.last_url = url.to_string();
        x.last_nav_ts = ts;
    });
    rtc::broadcast(json!({ "type": "sb-nav", "url": url, "ts": ts }));
}

// ------------------------- SFW thumbnail scan -------------------------

/// Unscanned video tiles with a loaded thumbnail → `[{ id, src }]`. A tile is
/// marked only once its image has a real URL: YouTube lazy-loads thumbnails,
/// and marking tiles whose `src` was still empty left them unscanned forever.
const THUMBS_JS: &str = r#"(() => Array.from(document.querySelectorAll('ytd-rich-item-renderer, ytd-video-renderer, ytd-compact-video-renderer, ytd-reel-video-renderer, ytd-shorts')).map(node => {
  if (node.hasAttribute('data-ai-thumb-checked')) return null;
  const img = node.querySelector('img.yt-core-image') || node.querySelector('img');
  if (!img || !img.src || !img.src.startsWith('http')) return null;
  node.setAttribute('data-ai-thumb-checked', 'true');
  const id = Math.random().toString(36).slice(2);
  node.setAttribute('data-ai-id', id);
  return { id, src: img.src };
}).filter(Boolean).slice(0, 24))()"#;

/// Visual SFW guard: in SFW rooms every video thumbnail on the shared page is
/// classified with nsfwjs (the model chat loads for SFW rooms) and explicit
/// ones are hidden. Every 3 s (6 s in game mode); one scan at a time.
async fn scan_thumbnails() {
    if !card_open() || !state::with(|st| st.sfw_mode) {
        return;
    }
    let Some(model) = crate::chat::image_model() else { return };
    let now = dom::now();
    let delay = if state::with(|st| st.game_mode) { 6000.0 } else { 3000.0 };
    if s(|x| x.thumb_scan_busy || now - x.last_thumb_scan < delay) {
        return;
    }
    s(|x| {
        x.thumb_scan_busy = true;
        x.last_thumb_scan = now;
    });
    let thumbs = eval(THUMBS_JS).await;
    for t in thumbs.as_array().into_iter().flatten() {
        let (Some(id), Some(src)) = (t["id"].as_str(), t["src"].as_str()) else { continue };
        if !id.chars().all(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        let Some(img) = crate::chat::load_image(src, true).await else { continue };
        if crate::chat::is_explicit(&model, &img, 0.35).await {
            eval_bg(format!("(() => {{ const n = document.querySelector('[data-ai-id=\"{id}\"]'); if (n) n.classList.add('ai-sfw-hidden'); return true; }})()"));
        }
    }
    s(|x| x.thumb_scan_busy = false);
}

/// 1 s loop: SFW class, ad skipping, and video sync (user actions are
/// broadcast by anyone allowed; the host adds a routine drift fix every 3 s).
async fn tick() {
    if !card_open() {
        return;
    }
    let sfw = state::with(|st| st.sfw_mode);
    eval(&format!(
        "(() => {{ if ({sfw}) document.body.classList.add('ai-sfw-active'); else {{ document.body.classList.remove('ai-sfw-active'); document.querySelectorAll('.ai-sfw-blur, .ai-sfw-hidden').forEach(n => n.classList.remove('ai-sfw-blur', 'ai-sfw-hidden')); }} }})()"
    ))
    .await;
    let v = eval(TICK_JS).await;
    if v.is_null() {
        return;
    }
    if v["ad"].as_bool() == Some(true) {
        s(|x| x.last_video = None);
        return;
    }
    let now = dom::now();
    if v["readyState"].as_f64().is_some_and(|r| r < 3.0) {
        s(|x| x.last_video = None);
        return;
    }
    let (paused, time, rate) = (v["paused"].as_bool().unwrap_or(true), v["currentTime"].as_f64().unwrap_or(0.0), v["rate"].as_f64().unwrap_or(1.0));
    let probe = s(|x| x.last_video.replace((paused, time, rate, now)));
    if let Some((pp, pt, pr, pw)) = probe {
        if can_interact() {
            let expected = if pp { pt } else { pt + ((now - pw) / 1000.0) * pr };
            // Uzak komutun beklenen durumuna uyan ilk değişim yankıdır; uymayan
            // her değişim gerçek bir eylemdir (eski 1,5 sn'lik pencere hemen
            // ardından basılan duraklatmayı da yutuyordu).
            if (pp != paused || (time - expected).abs() > 3.5) && !s(|x| x.remote_echo.take()).is_some_and(|e| e.matches(paused, time, now)) {
                s(|x| {
                    x.last_video_sync_ts = now;
                    x.last_action_ts = now;
                });
                rtc::broadcast(json!({ "type": "sb-video-sync", "paused": paused, "currentTime": time, "ts": now }));
            }
        }
    }
    if is_host() && now - s(|x| x.last_routine_sync_ts) >= 3000.0 {
        s(|x| x.last_routine_sync_ts = now);
        rtc::broadcast(json!({ "type": "sb-video-sync", "routine": true, "paused": paused, "currentTime": time, "ts": now }));
    }
}

fn apply_video_sync(time: f64, paused: bool, routine: bool, tolerance: f64, recv: f64, seq: u64, attempt: u32) {
    if s(|x| x.sync_apply_seq != seq) || !card_open() {
        return;
    }
    let target = time + if paused { 0.0 } else { (dom::now() - recv) / 1000.0 };
    // Rutin için: video son yoklamadan sapmışsa yerelde henüz yayınlanmamış bir
    // eylem var demektir; rutin onu ezmesin.
    let probe = match s(|x| x.last_video).filter(|_| routine) {
        Some((p, t, r, at)) => json!({ "paused": p, "currentTime": t, "rate": r, "wallTs": at }),
        None => Value::Null,
    };
    let script = format!(
        r#"(() => {{
  if (document.querySelector('.ad-showing, .ad-interrupting, .ytp-ad-player-overlay')) return 'retry';
  const v = document.querySelector('video');
  if (!v) return 'retry';
  if ({routine} && Date.now() - (window.__sbLastUserAction || 0) < 6000) return false;
  const probe = {probe};
  if (probe) {{
    if (v.paused !== probe.paused) return false;
    const exp = probe.paused ? probe.currentTime : probe.currentTime + ((Date.now() - probe.wallTs) / 1000) * probe.rate;
    if (Math.abs(v.currentTime - exp) > 3.5) return false;
  }}
  window.__sbApplying = Date.now();
  let changed = false;
  if (Math.abs(v.currentTime - {target}) > {tolerance}) {{ v.currentTime = {target}; changed = true; }}
  if ({paused} && !v.paused) {{ v.pause(); changed = true; }}
  if (!{paused} && v.paused) {{ v.play().catch(() => {{}}); changed = true; }}
  if (!changed) return false;
  return {{ paused: !!v.paused, t: Number(v.currentTime), rate: v.playbackRate || 1 }};
}})()"#
    );
    dom::spawn(async move {
        match eval(&script).await {
            Value::Object(r) => {
                if let Some(t) = r.get("t").and_then(Value::as_f64).filter(|t| t.is_finite()) {
                    let paused = r.get("paused").and_then(Value::as_bool).unwrap_or(false);
                    let rate = r.get("rate").and_then(Value::as_f64).unwrap_or(1.0);
                    s(|x| x.remote_echo = Some(Echo { paused, t, rate, at: dom::now() }));
                }
            }
            Value::String(r) if r == "retry" && attempt < 15 => {
                dom::set_timeout(1000, move || apply_video_sync(time, paused, routine, tolerance, recv, seq, attempt + 1));
            }
            _ => {}
        }
    });
}

// ------------------------------ messages ------------------------------

fn str_list(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
}

pub fn handle_message(peer_id: &str, msg: &Value) {
    let could_before = can_interact();
    let me = me();
    let num = |k: &str| msg[k].as_f64().filter(|f| f.is_finite()).unwrap_or(0.0);
    match msg["type"].as_str().unwrap_or("") {
        ty @ ("sb-start" | "sb-state") => {
            let host = msg["host"].as_str().unwrap_or("").to_string();
            // Host yalnızca kendini duyurabilir.
            if host == me || host != peer_id {
                return;
            }
            // Two hosts (both opened at once / sb-start lost): the earlier
            // session wins and the loser becomes a guest.
            if s(|x| x.host.as_deref() == Some(me.as_str()) && x.joined) {
                let theirs = num("startedAt");
                if theirs == 0.0 || s(|x| x.started_at) <= theirs {
                    return;
                }
                s(|x| {
                    x.host = Some(host.clone());
                    x.started_at = 0.0;
                    if let Some(a) = str_list(&msg["auth"]) {
                        x.authorized = a;
                    }
                });
                if let Some(u) = msg["url"].as_str().filter(|u| !u.is_empty()) {
                    s(|x| x.last_url = u.to_string());
                    apply_remote_nav(u);
                }
                update_controls_ui();
                return;
            }
            s(|x| {
                x.host = Some(host.clone());
                if num("startedAt") > 0.0 {
                    x.started_at = num("startedAt");
                }
                if let Some(a) = str_list(&msg["auth"]) {
                    x.authorized = a;
                }
                if let Some(u) = msg["url"].as_str().filter(|u| !u.is_empty()) {
                    if !x.joined {
                        x.last_url = u.to_string();
                    }
                }
            });
            let can_now = can_interact();
            if s(|x| x.joined) && can_now != could_before {
                if can_now {
                    toast::info("Ortak Tarayıcı'da yetkilendirildin");
                } else {
                    toast::warn("Ortak Tarayıcı yetkin alındı");
                }
            }
            update_controls_ui();
            // The beacon never forces the card open.
            if ty == "sb-state" {
                return;
            }
            super::close_all_cards(false, Some("sb-card"));
            open_card_view();
            if !s(|x| x.joined) {
                focus::show_inactive_overlay("sb-card", "Ortak Tarayıcı", join_session);
            }
        }
        "sb-auth" => {
            if s(|x| x.host.as_deref() != Some(peer_id)) {
                return;
            }
            let ts = num("ts");
            if ts > 0.0 && s(|x| x.auth_ts > 0.0 && ts < x.auth_ts) {
                return;
            }
            s(|x| {
                x.auth_ts = if ts > 0.0 { ts } else { dom::now() };
                if let Some(a) = str_list(&msg["list"]) {
                    x.authorized = a;
                }
            });
            let can_now = can_interact();
            if s(|x| x.joined) && can_now != could_before {
                if can_now {
                    toast::info("Ortak Tarayıcı'da yetkilendirildin — artık tıklayıp yazabilirsin");
                } else {
                    toast::warn("Ortak Tarayıcı yetkin alındı");
                }
            }
            update_controls_ui();
        }
        "sb-nav" => {
            if !peer_can_interact(peer_id) {
                return;
            }
            let ts = num("ts");
            if ts > 0.0 && s(|x| x.last_nav_ts > 0.0 && ts < x.last_nav_ts) {
                return;
            }
            let url = msg["url"].as_str().unwrap_or("").to_string();
            s(|x| {
                x.last_nav_ts = if ts > 0.0 { ts } else { dom::now() };
                x.last_url = url.clone();
            });
            if s(|x| x.joined) {
                apply_remote_nav(&url);
            }
        }
        "sb-video-sync" => {
            if !peer_can_interact(peer_id) || !s(|x| x.joined) {
                return;
            }
            let Some(time) = msg["currentTime"].as_f64().filter(|t| t.is_finite()) else { return };
            let ts = num("ts");
            let paused = msg["paused"].as_bool().unwrap_or(false);
            let routine = msg["routine"].as_bool().unwrap_or(false);
            if routine {
                // Routine drift fixes only from the host, and never right after an action.
                if s(|x| x.host.as_deref() != Some(peer_id)) || dom::now() - s(|x| x.last_action_ts) < 12_000.0 {
                    return;
                }
            } else {
                if ts > 0.0 && s(|x| x.last_video_sync_ts > 0.0 && ts < x.last_video_sync_ts) {
                    return;
                }
                s(|x| {
                    x.last_video_sync_ts = if ts > 0.0 { ts } else { dom::now() };
                    x.last_action_ts = dom::now();
                });
            }
            let seq = s(|x| {
                x.sync_apply_seq += 1;
                x.sync_apply_seq
            });
            apply_video_sync(time, paused, routine, if routine { 3.5 } else { 2.0 }, dom::now(), seq, 0);
        }
        "sb-sync-req" | "sb-joined" => {
            if !is_host() || !s(|x| x.joined) {
                return;
            }
            dom::spawn(async {
                let v = eval("(() => { if (document.querySelector('.ad-showing, .ad-interrupting, .ytp-ad-player-overlay')) return null; const v = document.querySelector('video'); if (!v || (typeof v.readyState === 'number' && v.readyState < 3)) return null; return { paused: v.paused, currentTime: v.currentTime }; })()").await;
                let Some(t) = v["currentTime"].as_f64().filter(|t| t.is_finite()) else { return };
                let now = dom::now();
                s(|x| x.last_routine_sync_ts = now);
                rtc::broadcast(json!({ "type": "sb-video-sync", "routine": true, "paused": v["paused"].as_bool().unwrap_or(false), "currentTime": t, "ts": now }));
            });
        }
        "sb-close" => {
            if s(|x| x.host.as_deref() == Some(peer_id)) {
                handle_host_left(peer_id);
            }
        }
        "sb-leave" => {}
        _ => {}
    }
}

// ------------------------------ init ------------------------------

pub fn init() {
    dom::on_click("act-sb", |_| launch());
    dom::on_click("sb-auth-btn", |e| {
        e.stop_propagation();
        if !is_host() {
            return;
        }
        if let Some(p) = dom::by_id("sb-auth-panel") {
            if dom::has_class(&p, "hidden") {
                render_auth_panel();
                dom::remove_class(&p, "hidden");
            } else {
                dom::add_class(&p, "hidden");
            }
        }
        sync_bounds();
    });
    if let Some(p) = dom::by_id("sb-auth-panel") {
        dom::on_el(&p, "click", |e| {
            let Some(b) = dom::closest(&e, "[data-sb-auth]") else { return };
            e.stop_propagation();
            if !is_host() {
                return;
            }
            let id = dom::data(&b, "sbAuth").unwrap_or_default();
            let name = state::peer(&id).map(|p| p.borrow().name.clone()).unwrap_or_default();
            let was = s(|x| {
                let was = x.authorized.contains(&id);
                if was {
                    x.authorized.retain(|a| *a != id);
                } else {
                    x.authorized.push(id.clone());
                }
                was
            });
            if was {
                toast::warn(&format!("{name} yetkisi alındı"));
            } else {
                toast::info(&format!("{name} yetkilendirildi"));
            }
            broadcast_auth();
            render_auth_panel();
        });
    }
    dom::on_el(dom::document().as_ref(), "click", |e| {
        if let Some(p) = dom::by_id("sb-auth-panel").filter(|p| !dom::has_class(p, "hidden")) {
            if dom::closest(&e, "#sb-auth-wrap").is_none() {
                dom::add_class(&p, "hidden");
            }
        }
    });
    dom::on_click("sb-guard", |e| {
        e.stop_propagation();
        toast::warn("Etkileşim için kurucudan yetki almalısın");
    });
    // Hidden to the tray: mute the page (never unmute a closed card).
    bridge::listen("window-visibility", |v| {
        let visible = v.as_bool().unwrap_or(true);
        set_muted(!visible || !card_open());
    });
    bridge::listen("sb-navigated", |v| {
        let url = crate::js::get_str(&v, "url").unwrap_or_default();
        let user = crate::js::get_bool(&v, "user").unwrap_or(false);
        on_local_nav(&url, user);
    });
    bridge::listen("sb-dom-ready", |_| on_dom_ready());
    dom::on_click("sb-close", |e| {
        e.stop_propagation();
        if is_host() {
            rtc::broadcast(json!({ "type": "sb-close" }));
        }
        stop_playback();
        super::close_all_cards(true, None);
    });
    dom::on_click("sb-focus", |e| {
        e.stop_propagation();
        if let Some(c) = dom::by_id("sb-card") {
            focus::toggle_focus(&c);
        }
    });
    let clear_suppression = || {
        s(|x| {
            x.applied_remote_url.clear();
            x.remote_nav_ts = 0.0;
        })
    };
    dom::on_click("sb-go", move |e| {
        e.stop_propagation();
        if !can_interact() {
            toast::warn("Gezinmek için kurucudan yetki almalısın");
            return;
        }
        let raw = dom::value("sb-url").trim().to_string();
        if raw.is_empty() {
            return;
        }
        let url = if raw.starts_with("http://") || raw.starts_with("https://") {
            raw
        } else if raw.contains('.') && !raw.contains(' ') {
            format!("https://{raw}")
        } else {
            let q: String = js_sys::encode_uri_component(&raw).into();
            let mut u = format!("https://duckduckgo.com/?q={q}");
            if state::with(|st| st.sfw_mode) {
                u.push_str("&kp=1");
            }
            u
        };
        clear_suppression();
        navigate_raw(&url);
    });
    dom::on_id("sb-url", "keydown", |e| {
        if dom::key_of(&e) == "Enter" {
            dom::click_id("sb-go");
        }
    });
    for (id, action) in [("sb-back", "back"), ("sb-forward", "forward"), ("sb-refresh", "reload")] {
        dom::on_click(id, move |e| {
            e.stop_propagation();
            if action != "reload" {
                clear_suppression();
            }
            bridge::send("sb_history", json!({ "action": action }));
        });
    }
    dom::set_interval(1000, || dom::spawn(tick()));
    dom::set_interval(1000, || dom::spawn(scan_thumbnails()));
    // Session beacon: who hosts, the current page and the auth list.
    dom::set_interval(5000, || {
        if card_open() && is_host() {
            rtc::broadcast(state_beacon());
        }
    });
    dom::set_interval(150, sync_bounds);
    dom::on_el(dom::window().as_ref(), "resize", |_| sync_bounds());
}
