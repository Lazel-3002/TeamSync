//! "Telefonda aç": görüşmedeki odanın bağlantısını QR kod olarak gösterir
//! (js/room-qr.js). İçerik web uygulamasının adresidir; telefonun kendi
//! kamerası yeter. QR yerelde üretilir, hiçbir sunucuya gitmez.

use crate::i18n::t;
use crate::{dom, state};
use qrcodegen::{QrCode, QrCodeEcc};
use std::cell::RefCell;

const WEB_APP_URL: &str = "https://lazel-3002.github.io/TeamSync/app/";
/// Kenardaki boş pay (modül): tarayıcıların kodu bulması için standart 4.
const QUIET: i32 = 4;

thread_local! {
    static KEY: RefCell<Option<dom::Listener>> = const { RefCell::new(None) };
}

fn valid_id(id: &str) -> bool {
    (4..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Kimlik yalnızca `[A-Za-z0-9_-]` içerir, kaçış gerekmez.
fn room_link(room: &str) -> Option<String> {
    valid_id(room).then(|| format!("{WEB_APP_URL}#join={room}"))
}

fn qr_svg(text: &str) -> String {
    let Ok(qr) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return String::new() };
    let mut path = String::new();
    for y in 0..qr.size() {
        for x in (0..qr.size()).filter(|x| qr.get_module(*x, y)) {
            path.push_str(&format!("M{},{}h1v1h-1z", x + QUIET, y + QUIET));
        }
    }
    let n = qr.size() + QUIET * 2;
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {n} {n}" preserveAspectRatio="xMinYMin meet" shape-rendering="crispEdges"><rect width="100%" height="100%" fill="#fff"/><path d="{path}" fill="#000"/></svg>"##)
}

pub fn open(room: &str) {
    let room = if room.is_empty() { state::with(|s| s.room.clone()) } else { room.to_string() };
    let Some(link) = room_link(&room) else { return };
    close();
    let html = format!(
        r#"<div class="room-qr-card"><div class="room-qr-head"><h3 id="room-qr-title">{}</h3><button type="button" class="room-qr-x" data-qr="close" aria-label="{}">{}</button></div><div class="room-qr-code">{}</div><p class="room-qr-desc">{}</p><div class="room-qr-link"><code>{}</code><button type="button" class="ts-pill-btn" data-qr="copy">{}</button></div></div>"#,
        dom::esc(&t("roomQr.title")),
        dom::esc(&t("common.close")),
        crate::shell::ui::icon("x", 18),
        qr_svg(&link),
        dom::esc(&t("roomQr.desc")),
        dom::esc(&link),
        dom::esc(&t("roomQr.copyLink"))
    );
    let wrap = dom::create_with("div", "room-qr-modal", &html);
    wrap.set_id("room-qr-modal");
    dom::set_attr(&wrap, "role", "dialog");
    dom::set_attr(&wrap, "aria-modal", "true");
    dom::set_attr(&wrap, "aria-labelledby", "room-qr-title");
    let w2 = wrap.clone();
    dom::on_el(&wrap, "click", move |e| {
        let action = dom::closest(&e, "[data-qr]").and_then(|b| dom::data(&b, "qr"));
        let backdrop = dom::event_target_el(&e).is_some_and(|x| w2.is_same_node(Some(&x)));
        match action.as_deref() {
            Some("copy") => crate::shell::ui::copy_text(&link),
            Some("close") => close(),
            _ if backdrop => close(),
            _ => {}
        }
    });
    let _ = dom::body().append_child(&wrap);
    let key = dom::Listener::new(dom::document().as_ref(), "keydown", true, |e| {
        if dom::key_of(&e) == "Escape" {
            e.stop_propagation();
            close();
        }
    });
    KEY.with(|k| *k.borrow_mut() = Some(key));
    if let Some(x) = dom::qs_in(&wrap, ".room-qr-x") {
        let _ = x.focus();
    }
}

pub fn close() {
    dom::remove_id("room-qr-modal");
    if let Some(l) = KEY.with(|k| k.borrow_mut().take()) {
        l.remove();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        assert_eq!(room_link("abc_-9").as_deref(), Some("https://lazel-3002.github.io/TeamSync/app/#join=abc_-9"));
        for bad in ["abc", "a b c d", "oda#1", "ödaodaoda", ""] {
            assert_eq!(room_link(bad), None);
        }
        assert!(qr_svg("https://lazel-3002.github.io/TeamSync/app/#join=abcd").starts_with("<svg"));
    }
}
