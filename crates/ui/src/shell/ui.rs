//! Shared shell UI helpers (port of js/ts-ui.js): avatars with frames and
//! status dots, elapsed-time tickers, game art, one-at-a-time popovers.

use crate::i18n::t;
use crate::{dom, toast};
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlImageElement};

pub const FRAMES: &[&str] = &["none", "neon", "gold", "rainbow", "flame", "frost"];
const STATUSES: &[&str] = &["online", "idle", "dnd", "offline", "invisible"];
pub const GAMEPAD_SVG: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="6" y1="11" x2="10" y2="11"></line><line x1="8" y1="9" x2="8" y2="13"></line><line x1="15" y1="12" x2="15.01" y2="12"></line><line x1="18" y1="10" x2="18.01" y2="10"></line><path d="M17.32 5H6.68a4 4 0 0 0-3.978 3.59c-.006.052-.01.101-.017.152C2.604 9.416 2 14.456 2 16a3 3 0 0 0 3 3c1 0 1.5-.5 2-1l1.414-1.414A2 2 0 0 1 9.828 16h4.344a2 2 0 0 1 1.414.586L17 18c.5.5 1 1 2 1a3 3 0 0 0 3-3c0-1.545-.604-6.584-.685-7.258-.007-.05-.011-.1-.017-.151A4 4 0 0 0 17.32 5z"></path></svg>"#;

pub fn esc(s: &str) -> String {
    dom::esc(s)
}

/// Same hash as the JS (`(h*31 + code) | 0` over UTF-16 units).
pub fn color_from_string(v: &str) -> String {
    let text = if v.is_empty() { "?" } else { v };
    let mut h: i32 = 0;
    for u in text.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(u as i32);
    }
    format!("hsl({} 55% 45%)", (h as i64).abs() % 360)
}

#[derive(Default)]
pub struct Avatar<'a> {
    pub size: u32,
    pub name: &'a str,
    pub src: Option<&'a str>,
    pub anim: Option<&'a str>,
    pub animate: bool,
    pub frame: &'a str,
    pub status: Option<&'a str>,
    pub color: Option<&'a str>,
    pub seed: Option<&'a str>,
    pub cls: &'a str,
}

fn safe_img(src: Option<&str>) -> String {
    src.map(crate::util::safe_avatar_url).unwrap_or_default()
}

pub fn avatar_html(o: &Avatar) -> String {
    let size = if o.size == 0 { 32 } else { o.size };
    let name = if o.name.is_empty() { "?" } else { o.name };
    let src = safe_img(o.src);
    let anim = if o.animate { safe_img(o.anim) } else { String::new() };
    let frame = if FRAMES.contains(&o.frame) { o.frame } else { "none" };
    let valid_color = o.color.filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit()));
    let bg = valid_color.map(str::to_string).unwrap_or_else(|| color_from_string(o.seed.unwrap_or(name)));
    let shown = if !anim.is_empty() { &anim } else { &src };
    let inner = if !shown.is_empty() {
        format!(r#"<img class="ts-av-img" src="{}" alt="" draggable="false" loading="lazy" />"#, esc(shown))
    } else {
        let initial = name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
        format!(r#"<span class="ts-av-initial" style="background:{bg}">{}</span>"#, esc(&initial))
    };
    let dot = o.status.filter(|s| STATUSES.contains(s)).map(|s| format!(r#"<i class="ts-dot s-{s}" aria-hidden="true"></i>"#)).unwrap_or_default();
    let mut cls = vec!["ts-av".to_string()];
    if frame != "none" {
        cls.push(format!("ts-frame ts-frame-{frame}"));
    }
    if !o.cls.is_empty() {
        cls.push(o.cls.to_string());
    }
    format!(r#"<span class="{}" style="--av:{size}px">{inner}{dot}</span>"#, cls.join(" "))
}

pub fn status_label(status: &str) -> String {
    let s = if status == "invisible" {
        "invisible"
    } else if STATUSES.contains(&status) {
        status
    } else {
        "offline"
    };
    t(&format!("status.{s}"))
}

pub fn format_elapsed(ms: f64) -> String {
    let total = (ms / 1000.0).floor().max(0.0) as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn since_html(since: f64, cls: &str) -> String {
    if since <= 0.0 {
        return String::new();
    }
    format!(r#"<span class="ts-since {cls}" data-ts-since="{}">{}</span>"#, since as i64, format_elapsed(dom::now() - since))
}

fn tick() {
    if dom::document().hidden() {
        return;
    }
    let now = dom::now();
    for el in dom::qsa("[data-ts-since]") {
        let Some(since) = dom::data(&el, "tsSince").and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0) else { continue };
        let txt = format_elapsed(now - since);
        if dom::text_of(&el) != txt {
            dom::set_text(&el, &txt);
        }
    }
}

pub fn steam_art(app_id: i64, header: bool) -> String {
    if app_id <= 0 || app_id > 99_999_999 {
        return String::new();
    }
    if header {
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/header.jpg")
    } else {
        format!("https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/library_600x900.jpg")
    }
}

/// Game art with a header-image fallback and a gamepad icon last
/// (handled by the delegated `error` listener, no inline handlers).
pub fn game_art_html(sid: i64, icon: Option<&str>, size: u32) -> String {
    let first = steam_art(sid, false);
    let second = steam_art(sid, true);
    let local = icon.filter(|i| i.starts_with("data:image/png;base64,")).unwrap_or("");
    let fallback = format!(r#"<span class="ts-game-fallback">{GAMEPAD_SVG}</span>"#);
    if first.is_empty() && local.is_empty() {
        return format!(r#"<span class="ts-game-art" style="--gs:{size}px">{fallback}</span>"#);
    }
    let src = if first.is_empty() { local } else { &first };
    format!(
        r#"<span class="ts-game-art" style="--gs:{size}px"><img src="{}" alt="" loading="lazy" referrerpolicy="no-referrer" data-art-fallback="{}" /></span>"#,
        esc(src),
        esc(&second)
    )
}

fn on_art_error(e: web_sys::Event) {
    let Some(img) = e.target().and_then(|t| t.dyn_into::<HtmlImageElement>().ok()) else { return };
    let Some(next) = dom::attr(&img, "data-art-fallback") else { return };
    if !next.is_empty() && dom::attr(&img, "data-f").is_none() {
        dom::set_attr(&img, "data-f", "1");
        img.set_src(&next);
        return;
    }
    let span = dom::create_with("span", "ts-game-fallback", GAMEPAD_SVG);
    let _ = img.replace_with_with_node_1(&span);
}

// ---------------------------------------------------------------- popover

struct Open {
    el: HtmlElement,
    on_close: Option<Box<dyn FnOnce()>>,
    listeners: Vec<dom::Listener>,
    down_timer: i32,
}

thread_local! {
    static POPOVER: RefCell<Option<Open>> = const { RefCell::new(None) };
}

pub enum Anchor {
    El(Element),
    Point(f64, f64),
    Center,
}

pub fn close_popover() {
    let Some(o) = POPOVER.with(|p| p.borrow_mut().take()) else { return };
    dom::clear_timeout(o.down_timer);
    for l in o.listeners {
        l.remove();
    }
    o.el.remove();
    if let Some(f) = o.on_close {
        f();
    }
}

pub fn popover_is(el: &HtmlElement) -> bool {
    POPOVER.with(|p| p.borrow().as_ref().is_some_and(|o| &o.el == el))
}

/// Opens a popover (closing any other). `placement`: right/left/top/bottom.
pub fn popover(html: &str, anchor: Anchor, cls: &str, placement: &str, on_close: Option<Box<dyn FnOnce()>>) -> HtmlElement {
    close_popover();
    let el = dom::create("div");
    el.set_class_name(&format!("ts-popover {cls}"));
    dom::set_attr(&el, "role", "dialog");
    dom::set_attr(&el, "data-i18n-ignore", "");
    el.set_inner_html(html);
    dom::set_style(&el, "visibility", "hidden");
    let _ = dom::body().append_child(&el);
    place(&el, &anchor, placement);

    let anchor_el = match &anchor {
        Anchor::El(a) => Some(a.clone()),
        _ => None,
    };
    let e2 = el.clone();
    let down_timer = dom::set_timeout(0, move || {
        let e3 = e2.clone();
        let l = dom::Listener::new(dom::document().as_ref(), "mousedown", true, move |ev| {
            let Some(t) = dom::event_target_el(&ev) else { return };
            if e3.contains(Some(&t)) || anchor_el.as_ref().is_some_and(|a| a.contains(Some(&t))) || t.closest(".ts-popover-keep").ok().flatten().is_some() {
                return;
            }
            close_popover();
        });
        POPOVER.with(|p| {
            if let Some(o) = p.borrow_mut().as_mut().filter(|o| o.el == e2) {
                o.listeners.push(l);
            } else {
                l.remove();
            }
        });
    });
    let key = dom::Listener::new(dom::document().as_ref(), "keydown", true, |ev| {
        if dom::key_of(&ev) == "Escape" {
            ev.stop_propagation();
            close_popover();
        }
    });
    let resize = dom::Listener::new(dom::window().as_ref(), "resize", false, |_| close_popover());
    POPOVER.with(|p| *p.borrow_mut() = Some(Open { el: el.clone(), on_close, listeners: vec![key, resize], down_timer }));
    el
}

pub fn place(el: &HtmlElement, anchor: &Anchor, placement: &str) {
    let de = dom::document().document_element().expect("html");
    let (vw, vh) = (de.client_width() as f64, de.client_height() as f64);
    let r = dom::rect(el);
    let gap = 8.0;
    let (mut x, mut y) = match anchor {
        Anchor::El(a) => {
            let a = dom::rect(a);
            let (mut x, mut y) = match placement {
                "top" => (a.left(), a.top() - r.height() - gap),
                "bottom" => (a.left(), a.bottom() + gap),
                "left" => (a.left() - r.width() - gap, a.top()),
                _ => (a.right() + gap, a.top()),
            };
            if placement == "right" && x + r.width() > vw - 8.0 {
                x = a.left() - r.width() - gap;
            }
            if placement == "top" && y < 43.0 {
                y = a.bottom() + gap;
            }
            (x, y)
        }
        Anchor::Point(x, y) => (*x, *y),
        Anchor::Center => ((vw - r.width()) / 2.0, ((vh - r.height()) / 2.0).max(43.0)),
    };
    x = x.min(vw - r.width() - 8.0).max(8.0);
    y = y.min(vh - r.height() - 8.0).max(43.0);
    dom::set_style(el, "left", &format!("{}px", x.round()));
    dom::set_style(el, "top", &format!("{}px", y.round()));
    dom::set_style(el, "visibility", "");
}

pub fn copy_text(text: &str) {
    if text.is_empty() {
        return;
    }
    let p = dom::copy_to_clipboard(text);
    dom::spawn(async move {
        if wasm_bindgen_futures::JsFuture::from(p).await.is_ok() {
            toast::ok(&t("toast.idCopied"));
        }
    });
}

pub fn init() {
    dom::set_interval(1000, tick);
    dom::on_el(dom::document().as_ref(), "visibilitychange", |_| tick());
    // Image errors don't bubble: listen in the capture phase.
    dom::on_capture(dom::document().as_ref(), "error", |e: web_sys::Event| on_art_error(e));
}

#[cfg(test)]
mod tests {
    #[test]
    fn hash_colour_matches_js() {
        // JS: colorFromString('KNK-ABC') → hue from (h*31+c)|0
        assert_eq!(super::color_from_string("a"), "hsl(97 55% 45%)");
        assert_eq!(super::format_elapsed(3_725_000.0), "1:02:05");
        assert_eq!(super::format_elapsed(65_000.0), "1:05");
    }
}
