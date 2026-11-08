//! Emoji: `:shortcode:` replacement, `:name` autocomplete, picker, and the
//! "emoji-only → jumbo" check (port of js/ui/emoji.js). Data:
//! resources/emoji/shortcodes.json (emojibase, MIT) embedded at build time.

use crate::i18n::{t, tv};
use crate::shell::ui::{self, esc, Anchor};
use crate::dom;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, HtmlInputElement};

pub const QUICK_REACTIONS: &[&str] = &["👍", "❤️", "😂", "😮", "😢", "🔥", "💀", "👀"];

struct Data {
    codes: HashMap<String, String>,
    names: Vec<String>,
    popular: Vec<String>,
    rank: HashMap<String, usize>,
}

fn load() -> Data {
    let v: serde_json::Value = serde_json::from_str(include_str!("../../../../resources/emoji/shortcodes.json")).unwrap_or_default();
    let codes: HashMap<String, String> = v["codes"].as_object().map(|m| m.iter().filter_map(|(k, e)| Some((k.clone(), e.as_str()?.to_string()))).collect()).unwrap_or_default();
    // Keep the JSON order for deterministic search (JS used Object.keys order).
    let names: Vec<String> = v["codes"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
    let popular: Vec<String> = v["popular"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let rank = popular.iter().enumerate().map(|(i, n)| (n.clone(), i)).collect();
    Data { codes, names, popular, rank }
}

thread_local! {
    static DATA: Data = load();
    static POPUP: RefCell<Option<Popup>> = const { RefCell::new(None) };
    static ATTACHED: RefCell<Vec<HtmlInputElement>> = const { RefCell::new(Vec::new()) };
}

struct Popup {
    el: HtmlElement,
    input: HtmlInputElement,
    items: Vec<(String, String)>,
    sel: usize,
    start: u32,
}

fn is_code_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '+' || c == '-'
}

/// `:thumbsup:` → 👍 (unknown codes stay as typed).
pub fn replace_shortcodes(text: &str) -> String {
    if !text.contains(':') {
        return text.to_string();
    }
    DATA.with(|d| {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(i) = rest.find(':') {
            out.push_str(&rest[..i]);
            let after = &rest[i + 1..];
            let len = after.chars().take_while(|c| is_code_char(*c)).map(char::len_utf8).sum::<usize>();
            let name = &after[..len];
            if (1..=40).contains(&name.chars().count()) && after[len..].starts_with(':') {
                if let Some(e) = d.codes.get(&name.to_lowercase()) {
                    out.push_str(e);
                    rest = &after[len + 1..];
                    continue;
                }
                // JS regex is non-overlapping: the closing ':' can't open a new match.
                out.push(':');
                out.push_str(name);
                out.push(':');
                rest = &after[len + 1..];
                continue;
            }
            out.push(':');
            rest = after;
        }
        out.push_str(rest);
        out
    })
}

/// Only emoji (≤ 27 graphemes) → rendered large. Uses the engine's Unicode
/// property regex and Intl.Segmenter, like the original.
pub fn is_jumbo(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.encode_utf16().count() > 120 {
        return false;
    }
    let keycap = js_sys::RegExp::new("[#*0-9]\u{fe0f}?\u{20e3}", "g");
    let stripped: String = js_sys::JsString::from(t).replace_by_pattern(&keycap, "").into();
    if stripped.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    let re = js_sys::RegExp::new("^(?:\\p{Extended_Pictographic}|\\p{Emoji_Component}|\\p{Emoji_Modifier}|\u{200d}|\u{fe0f}|\\s)+$", "u");
    if !re.test(t) {
        return false;
    }
    let count = (|| -> Option<usize> {
        let intl = crate::js::get(&crate::js::global(), "Intl");
        let ctor: js_sys::Function = crate::js::get(&intl, "Segmenter").dyn_into().ok()?;
        let seg = js_sys::Reflect::construct(&ctor, &js_sys::Array::of2(&wasm_bindgen::JsValue::UNDEFINED, &crate::jsobj! { "granularity" => "grapheme" })).ok()?;
        let it = crate::js::call(&seg, "segment", &[t.into()]).ok()?;
        let arr = js_sys::Array::from(&it);
        Some(arr.iter().filter(|s| crate::js::get_str(s, "segment").is_some_and(|x| !x.trim().is_empty())).count())
    })()
    .unwrap_or_else(|| t.chars().filter(|c| !c.is_whitespace()).count());
    count > 0 && count <= 27
}

/// Prefix matches first, then substring matches; popular codes rank higher.
pub fn search(query: &str, limit: usize) -> Vec<(String, String)> {
    let q = query.to_lowercase();
    if q.chars().count() < 2 {
        return Vec::new();
    }
    DATA.with(|d| {
        let (mut prefix, mut contains) = (Vec::new(), Vec::new());
        for n in &d.names {
            match n.find(&q) {
                Some(0) => prefix.push(n.clone()),
                Some(_) => contains.push(n.clone()),
                None => {}
            }
            if prefix.len() > 200 {
                break;
            }
        }
        let rank = |n: &String| d.rank.get(n).copied().unwrap_or(1000) as f64 + n.len() as f64 / 100.0;
        prefix.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
        contains.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for n in prefix.into_iter().chain(contains) {
            let e = d.codes[&n].clone();
            if !seen.insert(e.clone()) {
                continue;
            }
            out.push((n, e));
            if out.len() >= limit {
                break;
            }
        }
        out
    })
}

fn close_popup() {
    if let Some(p) = POPUP.with(|p| p.borrow_mut().take()) {
        p.el.remove();
    }
}

/// `(^|[\s(]):name` right before the caret.
fn token_at_caret(input: &HtmlInputElement) -> Option<(String, u32)> {
    let pos = input.selection_start().ok()??;
    if Some(pos) != input.selection_end().ok()? {
        return None;
    }
    let units: Vec<u16> = input.value().encode_utf16().collect();
    let before = String::from_utf16_lossy(&units[..(pos as usize).min(units.len())]);
    let colon = before.rfind(':')?;
    let name = &before[colon + 1..];
    let n = name.chars().count();
    if !(2..=40).contains(&n) || !name.chars().all(is_code_char) {
        return None;
    }
    let prev = before[..colon].chars().last();
    if prev.is_some_and(|c| !(c.is_whitespace() || c == '(')) {
        return None;
    }
    let start = pos - (name.encode_utf16().count() as u32 + 1);
    Some((name.to_string(), start))
}

fn render_popup(input: &HtmlInputElement, query: &str, start: u32) {
    let items = search(query, 8);
    if items.is_empty() {
        close_popup();
        return;
    }
    let same = POPUP.with(|p| p.borrow().as_ref().is_some_and(|p| &p.input == input));
    if !same {
        close_popup();
        let el = dom::create_with("div", "emoji-ac", "");
        dom::set_attr(&el, "data-i18n-ignore", "");
        let _ = dom::body().append_child(&el);
        dom::on_el(&el, "mousedown", |e| {
            let Some(row) = dom::closest(&e, "[data-i]") else { return };
            e.prevent_default();
            let i = dom::data(&row, "i").and_then(|v| v.parse().ok()).unwrap_or(0);
            POPUP.with(|p| {
                if let Some(p) = p.borrow_mut().as_mut() {
                    p.sel = i;
                }
            });
            choose();
        });
        POPUP.with(|p| *p.borrow_mut() = Some(Popup { el, input: input.clone(), items: Vec::new(), sel: 0, start: 0 }));
    }
    POPUP.with(|p| {
        let mut p = p.borrow_mut();
        let Some(p) = p.as_mut() else { return };
        p.items = items.clone();
        p.start = start;
        p.sel = p.sel.min(items.len() - 1);
        let rows: String = items
            .iter()
            .enumerate()
            .map(|(i, (n, e))| format!(r#"<div class="emoji-ac-row {}" data-i="{i}"><span class="emoji-ac-e">{e}</span><span>:{}:</span></div>"#, if i == p.sel { "sel" } else { "" }, esc(n)))
            .collect();
        p.el.set_inner_html(&format!(r#"<div class="emoji-ac-head">{}</div>{rows}"#, esc(&tv("emoji.matching", &[("q", &query)]))));
        let r = dom::rect(input);
        let (_, ih) = dom::inner_size();
        dom::set_style(&p.el, "left", &format!("{}px", r.left().round()));
        dom::set_style(&p.el, "width", &format!("{}px", r.width().clamp(240.0, 420.0).round()));
        dom::set_style(&p.el, "bottom", &format!("{}px", (ih - r.top() + 6.0).round()));
    });
}

fn choose() {
    let Some(p) = POPUP.with(|p| p.borrow_mut().take()) else { return };
    p.el.remove();
    let Some((_, emoji)) = p.items.get(p.sel).cloned() else { return };
    let input = p.input;
    let pos = input.selection_start().ok().flatten().unwrap_or(0) as usize;
    let units: Vec<u16> = input.value().encode_utf16().collect();
    let head = String::from_utf16_lossy(&units[..(p.start as usize).min(units.len())]);
    let tail = String::from_utf16_lossy(&units[pos.min(units.len())..]);
    input.set_value(&format!("{head}{emoji} {tail}"));
    let caret = p.start + emoji.encode_utf16().count() as u32 + 1;
    let _ = input.set_selection_range(caret, caret);
    let init = web_sys::EventInit::new();
    init.set_bubbles(true);
    if let Ok(ev) = web_sys::Event::new_with_event_init_dict("input", &init) {
        let _ = input.dispatch_event(&ev);
    }
    let _ = input.focus();
}

fn is_attached(el: &web_sys::EventTarget) -> Option<HtmlInputElement> {
    ATTACHED.with(|a| a.borrow().iter().find(|i| i.unchecked_ref::<web_sys::EventTarget>() == el).cloned())
}

pub fn attach(input: Option<HtmlInputElement>) {
    let Some(input) = input else { return };
    if ATTACHED.with(|a| a.borrow().contains(&input)) {
        return;
    }
    ATTACHED.with(|a| a.borrow_mut().push(input.clone()));
    let i2 = input.clone();
    dom::on_el(&input, "input", move |_| match token_at_caret(&i2) {
        Some((q, s)) => render_popup(&i2, &q, s),
        None => {
            if POPUP.with(|p| p.borrow().as_ref().is_some_and(|p| p.input == i2)) {
                close_popup();
            }
        }
    });
    let i3 = input.clone();
    dom::on_el(&input, "blur", move |_| {
        let i4 = i3.clone();
        dom::set_timeout(120, move || {
            if POPUP.with(|p| p.borrow().as_ref().is_some_and(|p| p.input == i4)) {
                close_popup();
            }
        });
    });
    let i5 = input.clone();
    dom::on_el(&input, "click", move |_| {
        if POPUP.with(|p| p.borrow().as_ref().is_some_and(|p| p.input == i5)) && token_at_caret(&i5).is_none() {
            close_popup();
        }
    });
}

pub fn open_picker(anchor: Anchor, placement: &str, on_pick: impl Fn(String) + 'static) {
    let grid = |list: &[(String, String)]| -> String {
        list.iter().map(|(n, e)| format!(r#"<button type="button" class="ep-e" data-e="{}" title=":{}:">{e}</button>"#, esc(e), esc(n))).collect()
    };
    let popular: Vec<(String, String)> = DATA.with(|d| d.popular.iter().filter_map(|n| Some((n.clone(), d.codes.get(n)?.clone()))).collect());
    let quick: String = QUICK_REACTIONS.iter().map(|e| format!(r#"<button type="button" class="ep-e ep-quick-e" data-e="{e}">{e}</button>"#)).collect();
    let html = format!(
        r#"<div class="emoji-picker">
      <div class="ep-quick">{quick}</div>
      <input type="text" class="ep-search" placeholder="{}" />
      <div class="ep-grid">{}</div></div>"#,
        esc(&t("emoji.search")),
        grid(&popular)
    );
    let pop = ui::popover(&html, anchor, "emoji-picker-pop", if placement.is_empty() { "top" } else { placement }, None);
    let (Some(input), Some(grid_el)) = (dom::qs_in(&pop, ".ep-search"), dom::qs_in(&pop, ".ep-grid")) else { return };
    let input: HtmlInputElement = input.unchecked_into();
    let i2 = input.clone();
    dom::on_el(&input, "input", move |_| {
        let q = i2.value().trim().to_lowercase();
        grid_el.set_inner_html(&if q.chars().count() >= 2 { grid(&search(&q, 64)) } else { grid(&popular) });
    });
    dom::on_el(&pop, "click", move |e| {
        let Some(b) = dom::closest(&e, "[data-e]") else { return };
        let emoji = dom::data(&b, "e").unwrap_or_default();
        ui::close_popover();
        on_pick(emoji);
    });
    dom::set_timeout(30, move || {
        let _ = input.focus();
    });
}

pub fn init() {
    dom::on_capture(dom::document().as_ref(), "keydown", |e: web_sys::Event| {
        let Some(k) = dom::as_kb(&e).cloned() else { return };
        let Some(target) = e.target() else { return };
        let popup_input = POPUP.with(|p| p.borrow().as_ref().map(|p| p.input.clone()));
        if let Some(pi) = popup_input.filter(|pi| pi.unchecked_ref::<web_sys::EventTarget>() == &target) {
            match k.key().as_str() {
                "ArrowDown" | "ArrowUp" => {
                    e.prevent_default();
                    e.stop_immediate_propagation();
                    let down = k.key() == "ArrowDown";
                    let start = POPUP.with(|p| {
                        let mut p = p.borrow_mut();
                        let p = p.as_mut()?;
                        let n = p.items.len();
                        p.sel = (p.sel + if down { 1 } else { n - 1 }) % n;
                        Some(p.start)
                    });
                    if let Some(s) = start {
                        let q = token_at_caret(&pi).map(|t| t.0).unwrap_or_default();
                        render_popup(&pi, &q, s);
                    }
                    return;
                }
                "Enter" | "Tab" => {
                    e.prevent_default();
                    e.stop_immediate_propagation();
                    choose();
                    return;
                }
                "Escape" => {
                    e.prevent_default();
                    e.stop_immediate_propagation();
                    close_popup();
                    return;
                }
                _ => {}
            }
        }
        if k.key() == "Enter" && !k.is_composing() {
            if let Some(i) = is_attached(&target) {
                let next = replace_shortcodes(&i.value());
                if next != i.value() {
                    i.set_value(&next);
                }
            }
        }
    });
    dom::on_capture(dom::document().as_ref(), "click", |e: web_sys::Event| {
        let Some(b) = dom::closest(&e, "[data-emoji-send-for]") else { return };
        if let Some(i) = dom::input(&dom::data(&b, "emojiSendFor").unwrap_or_default()) {
            i.set_value(&replace_shortcodes(&i.value()));
        }
    });
    dom::on_capture(dom::document().as_ref(), "submit", |e: web_sys::Event| {
        let Some(form) = dom::event_target_el(&e) else { return };
        if let Some(i) = form.query_selector("input[type=\"text\"], input:not([type])").ok().flatten() {
            if let Some(i) = is_attached(&i.clone().into()) {
                i.set_value(&replace_shortcodes(&i.value()));
            }
        }
    });
    attach(dom::input("dm-input"));
    attach(dom::input("cinput"));
    if let Some(b) = dom::by_id("dm-btn-send") {
        dom::set_attr(&b, "data-emoji-send-for", "dm-input");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcodes() {
        assert_eq!(replace_shortcodes("hi :thumbsup: there"), "hi 👍 there");
        assert_eq!(replace_shortcodes("a :nope: b"), "a :nope: b");
        assert_eq!(replace_shortcodes("12:30:45"), "12:30:45");
        assert_eq!(replace_shortcodes(":fire::fire:"), "🔥🔥");
        assert!(search("thu", 8).iter().any(|(n, _)| n == "thumbsup"));
    }
}
