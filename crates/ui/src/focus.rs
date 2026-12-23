//! Focus / fullscreen / lock (v2) and activity-card helpers
//! (port of renderer.js L7250-7630).
//!
//! The focused card is never moved in the DOM (iframes/webviews would
//! reload): it gets `.focused` and is absolutely positioned over the
//! `#focus-area` placeholder; fullscreen is requested on the card itself.

use crate::i18n::t;
use crate::{dom, toast};
use std::cell::{Cell, RefCell};
use web_sys::HtmlElement;

thread_local! {
    static FOCUSED: RefCell<Option<HtmlElement>> = const { RefCell::new(None) };
    static MINIMIZED: Cell<bool> = const { Cell::new(false) };
    static LOCKED: Cell<bool> = const { Cell::new(false) };
}

const CARD_TITLES: &[(&str, &str)] = &[
    ("wb-card", "Beyaz Tahta"),
    ("wt-card", "Birlikte İzle"),
    ("sb-card", "Ortak Tarayıcı"),
    ("uno-card", "UNO"),
    ("poll-card", "Anket"),
    ("lvs-card", "Film Gecesi"),
    ("wheel-card", "Şans Çarkı"),
    ("namecity-card", "İsim-Şehir"),
];

const SVG_LOCKED: &str = r#"<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2" ry="2"></rect><path d="M7 11V7a5 5 0 0 1 10 0v4"></path></svg>"#;
const SVG_UNLOCKED: &str = r#"<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2" ry="2"></rect><path d="M7 11V7a5 5 0 0 1 9.9-1"></path></svg>"#;
const SVG_FS_EXIT: &str = r#"<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3v3a2 2 0 0 1-2 2H3m18 0h-3a2 2 0 0 1-2-2V3m0 18v-3a2 2 0 0 1 2-2h3M3 16h3a2 2 0 0 1 2 2v3"></path></svg>"#;
const SVG_FS_ENTER: &str = r#"<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3"></path></svg>"#;
const SVG_SHRINK: &str = r#"<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 14 10 14 10 20"></polyline><polyline points="20 10 14 10 14 4"></polyline><line x1="14" y1="10" x2="21" y2="3"></line><line x1="3" y1="21" x2="10" y2="14"></line></svg>"#;

pub fn focused() -> Option<HtmlElement> {
    FOCUSED.with(|f| f.borrow().clone())
}
pub fn is_minimized() -> bool {
    MINIMIZED.with(|m| m.get())
}
pub fn is_locked() -> bool {
    LOCKED.with(|l| l.get())
}
pub fn set_locked(v: bool) {
    LOCKED.with(|l| l.set(v));
    update_lock_btn();
}
fn is_focused(card: &HtmlElement) -> bool {
    FOCUSED.with(|f| f.borrow().as_ref().is_some_and(|c| c == card))
}
fn fullscreen_active() -> bool {
    dom::document().fullscreen_element().is_some()
}
fn exit_fullscreen() {
    if fullscreen_active() {
        dom::document().exit_fullscreen();
    }
}
fn main_el() -> Option<HtmlElement> {
    dom::qs(".main")
}

/// Matches the focused card's box to the placeholder's. The card resolves its
/// absolute position against `.main`, so a scrolled strip doesn't move it.
pub fn sync_focus_layout() {
    let Some(card) = focused() else { return };
    if is_minimized() || fullscreen_active() {
        return;
    }
    let (Some(main), Some(spacer)) = (main_el(), dom::by_id("focus-area")) else { return };
    let m = dom::rect(&main);
    let r = dom::rect(&spacer);
    dom::set_style(&card, "top", &format!("{}px", r.top() - m.top()));
    dom::set_style(&card, "left", &format!("{}px", r.left() - m.left()));
    dom::set_style(&card, "width", &format!("{}px", r.width()));
    dom::set_style(&card, "height", &format!("{}px", r.height()));
}

fn clear_inline_layout(card: &HtmlElement) {
    for p in ["top", "left", "width", "height"] {
        dom::set_style(card, p, "");
    }
}

/// Activities redraw often; keep the focus controls inside the active card
/// (or on `.main` while minimised, so "restore" stays reachable).
pub fn ensure_focus_controls_visible() {
    let Some(card) = focused() else { return };
    let (Some(controls), Some(main)) = (dom::by_id("focus-controls"), main_el()) else { return };
    let min = is_minimized();
    dom::remove_class(&controls, "hidden");
    dom::toggle_class(&controls, "focus-controls-minimized", min);
    dom::toggle_class(&controls, "focus-controls-locked", is_locked() && !min);
    let host = if min { main } else { card };
    if controls.parent_element().as_ref() != Some(host.as_ref()) {
        let _ = host.append_child(&controls);
    }
}

fn tr(source: &str, fallback: &str) -> String {
    let lang = crate::i18n::lang();
    if lang == "tr" {
        return source.to_string();
    }
    crate::i18n::with(|i| i.translate_legacy(&lang, source)).unwrap_or_else(|| fallback.to_string())
}

fn refresh_titles() {
    let locked = is_locked();
    if let Some(fs) = dom::by_id("focus-fullscreen-btn") {
        let title = if locked {
            tr("Tam ekran için önce odak kilidini aç", "Unlock focus before changing fullscreen")
        } else if fullscreen_active() {
            tr("Tam Ekrandan Çık (F)", "Exit Fullscreen (F)")
        } else {
            tr("Tam Ekran (F)", "Fullscreen (F)")
        };
        fs.set_title(&title);
        dom::set_attr(&fs, "aria-label", &title);
    }
    if let Some(ex) = dom::by_id("focus-exit-btn") {
        let title = if locked {
            tr("Boyutu değiştirmek için önce odak kilidini aç", "Unlock focus before changing the size")
        } else if is_minimized() {
            tr("Tekrar Büyüt", "Restore Focus")
        } else {
            tr("Küçült", "Minimize")
        };
        ex.set_title(&title);
        dom::set_attr(&ex, "aria-label", &title);
    }
}

pub fn update_lock_btn() {
    let Some(btn) = dom::by_id("focus-lock-btn") else { return };
    let locked = is_locked();
    dom::toggle_class(&btn, "locked", locked);
    btn.set_inner_html(if locked { SVG_LOCKED } else { SVG_UNLOCKED });
    let src = if locked { "Odak Kilidini Aç" } else { "Odak Kilidi (yanlışlıkla çıkmayı engeller)" };
    let lang = crate::i18n::lang();
    btn.set_title(&crate::i18n::with(|i| i.translate_legacy(&lang, src)).unwrap_or_else(|| src.to_string()));
    ensure_focus_controls_visible();
    update_fullscreen_btn();
    update_exit_btn();
}

pub fn update_fullscreen_btn() {
    let Some(btn) = dom::by_id("focus-fullscreen-btn") else { return };
    let locked = is_locked();
    btn.set_inner_html(if fullscreen_active() { SVG_FS_EXIT } else { SVG_FS_ENTER });
    crate::js::set(btn.as_ref(), "disabled", locked);
    dom::set_attr(&btn, "aria-disabled", if locked { "true" } else { "false" });
    refresh_titles();
}

pub fn update_exit_btn() {
    let Some(btn) = dom::by_id("focus-exit-btn") else { return };
    let locked = is_locked();
    btn.set_inner_html(if is_minimized() { SVG_FS_ENTER } else { SVG_SHRINK });
    crate::js::set(btn.as_ref(), "disabled", locked);
    dom::set_attr(&btn, "aria-disabled", if locked { "true" } else { "false" });
    refresh_titles();
}

fn set_focus_mode(on: bool) {
    if let Some(m) = main_el() {
        dom::toggle_class(&m, "focus-mode", on);
    }
    dom::class_id("focus-area", "hidden", !on);
}

pub fn enter_focus(card: &HtmlElement) {
    if dom::has_class(card, "hidden") || is_focused(card) {
        return;
    }
    if let Some(prev) = focused() {
        dom::remove_class(&prev, "focused");
        dom::remove_class(&prev, "focus-minimized");
        clear_inline_layout(&prev);
    }
    FOCUSED.with(|f| *f.borrow_mut() = Some(card.clone()));
    MINIMIZED.with(|m| m.set(false));
    dom::add_class(card, "focused");
    dom::remove_class(card, "focus-minimized");
    dom::set_attr(card, "data-focused-at", &(dom::now() as i64).to_string());
    set_focus_mode(true);
    // Controls live inside the card so they show in fullscreen too.
    ensure_focus_controls_visible();
    update_lock_btn();
    sync_focus_layout();
    // The placeholder only just became visible; measure again next frame.
    dom::raf(sync_focus_layout);
}

pub fn minimize_focus() {
    let Some(card) = focused() else { return };
    if is_minimized() || is_locked() {
        return;
    }
    exit_fullscreen();
    dom::remove_class(&card, "focused");
    dom::add_class(&card, "focus-minimized");
    clear_inline_layout(&card);
    set_focus_mode(false);
    MINIMIZED.with(|m| m.set(true));
    ensure_focus_controls_visible();
    update_fullscreen_btn();
    update_exit_btn();
}

pub fn restore_focus() {
    let Some(card) = focused() else { return };
    if !is_minimized() || dom::has_class(&card, "hidden") || is_locked() {
        return;
    }
    MINIMIZED.with(|m| m.set(false));
    dom::remove_class(&card, "focus-minimized");
    dom::add_class(&card, "focused");
    dom::set_attr(&card, "data-focused-at", &(dom::now() as i64).to_string());
    set_focus_mode(true);
    ensure_focus_controls_visible();
    update_fullscreen_btn();
    update_exit_btn();
    sync_focus_layout();
    dom::raf(sync_focus_layout);
}

pub fn exit_focus() {
    let Some(card) = FOCUSED.with(|f| f.borrow_mut().take()) else { return };
    exit_fullscreen();
    MINIMIZED.with(|m| m.set(false));
    dom::remove_class(&card, "focused");
    dom::remove_class(&card, "focus-minimized");
    clear_inline_layout(&card);
    set_focus_mode(false);
    if let Some(controls) = dom::by_id("focus-controls") {
        dom::add_class(&controls, "hidden");
        dom::remove_class(&controls, "focus-controls-minimized");
        dom::remove_class(&controls, "focus-controls-locked");
        // Move controls out of the card so they survive its removal.
        if let Some(m) = main_el() {
            let _ = m.append_child(&controls);
        }
    }
    // A lock belongs to one focus session.
    LOCKED.with(|l| l.set(false));
    update_lock_btn();
    update_exit_btn();
}

/// Activity API: same card → leave (programmatic exits ignore the lock, a
/// closed card stuck in a locked focus was the old freeze); switching to a
/// different card is blocked while locked.
pub fn toggle_focus(card: &HtmlElement) {
    if is_focused(card) {
        if is_minimized() {
            restore_focus();
        } else {
            exit_focus();
        }
        return;
    }
    if is_locked() && focused().is_some() {
        return;
    }
    enter_focus(card);
}

pub fn toggle_focus_id(id: &str) {
    if let Some(c) = dom::by_id(id) {
        toggle_focus(&c);
    }
}

pub fn toggle_focus_fullscreen() {
    let Some(card) = focused() else { return };
    if is_locked() {
        toast::info(&t("toast.focusLockedFullscreen"));
        return;
    }
    if fullscreen_active() {
        dom::document().exit_fullscreen();
    } else {
        if is_minimized() {
            restore_focus();
        }
        if let Err(e) = card.request_fullscreen() {
            crate::warn!("fullscreen toggle failed: {}", crate::js::js_err(e));
        }
    }
}

/// Every activity-opening path must use this (poll/lvs/wheel once lacked focus
/// because they skipped these steps).
pub fn open_card_focused(id: &str) {
    let Some(el) = dom::by_id(id) else { return };
    dom::remove_class(&el, "hidden");
    make_card_focusable(&el);
    if focused().is_none() {
        enter_focus(&el);
    }
}

const NON_FOCUS_TARGETS: &str = "#focus-controls, .card-actions, .inactive-overlay";

pub fn make_card_focusable(card: &HtmlElement) {
    if dom::data(card, "focusable").is_some() {
        return;
    }
    dom::set_attr(card, "data-focusable", "true");
    if let Some((_, title)) = CARD_TITLES.iter().find(|(id, _)| *id == card.id()) {
        if dom::data(card, "focusTitle").is_none() {
            dom::set_attr(card, "data-focus-title", title);
        }
    }
    // Capture-phase guard: activities that stop/redraw on click must not
    // leave the controls hidden while locked.
    let c = card.clone();
    dom::on_capture(card.as_ref(), "click", move |_: web_sys::Event| {
        if !is_focused(&c) || !is_locked() {
            return;
        }
        let c2 = c.clone();
        dom::raf(move || {
            if is_focused(&c2) && is_locked() {
                ensure_focus_controls_visible();
            }
        });
    });
    let c = card.clone();
    dom::on_el(card, "click", move |e| {
        let excluded = dom::closest(&e, NON_FOCUS_TARGETS).is_some();
        // Clicking inside the focused card never breaks focus.
        if is_focused(&c) {
            if is_minimized() && !excluded {
                restore_focus();
            }
            return;
        }
        if excluded {
            return;
        }
        if is_locked() && focused().is_some() {
            toast::info(&t("toast.focusLockedSwitch"));
            return;
        }
        enter_focus(&c);
    });
    // Double click on empty space of the focused card toggles fullscreen.
    let c = card.clone();
    dom::on_el(card, "dblclick", move |e| {
        if dom::event_target_el(&e).is_some_and(|t| t.tag_name() == "CANVAS") {
            return;
        }
        if dom::closest(&e, ".sb-tools, .card-actions, button, select, input, label, .u-card, .u-swatch, .u-picker, .u-hand, #focus-controls, .mactions").is_some() {
            return;
        }
        if is_locked() {
            return;
        }
        let at = dom::data(&c, "focusedAt").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        if dom::now() - at < 500.0 {
            return;
        }
        if is_focused(&c) {
            toggle_focus_fullscreen();
        }
    });
}

/// NFD minus marks, Turkish lowercase, dotless ı → i.
pub fn normalize_activity_search_text(v: &str) -> String {
    let s = teamsync_core::filter::strip_diacritics(v);
    // tr-TR lowercase: I → ı (then folded to i), İ → i (mark already stripped).
    s.chars()
        .map(|c| match c {
            'I' | 'ı' => 'i',
            c => c.to_lowercase().next().unwrap_or(c),
        })
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn filter_activity_cards(query: &str) {
    let Some(picker) = dom::by_id("act-list-card") else { return };
    let q = normalize_activity_search_text(query);
    let mut visible = 0;
    for card in dom::qsa_in(&picker, ".card-act-btn") {
        let text = format!("{} {}", dom::data(&card, "search").unwrap_or_default(), dom::text_of(&card));
        let matches = q.is_empty() || normalize_activity_search_text(&text).contains(&q);
        dom::toggle_class(&card, "activity-filtered", !matches);
        if matches {
            visible += 1;
        }
    }
    dom::toggle_class(&picker, "activity-picker-searching", !q.is_empty());
    if let Some(c) = dom::qs_in(&picker, ".activity-section-hint") {
        dom::set_text(&c, &crate::i18n::tv("activity.count", &[("n", &visible)]));
    }
    dom::class_id("activity-empty", "hidden", visible != 0);
}

pub fn show_inactive_overlay(card_id: &str, title: &str, on_join: impl Fn() + 'static) {
    if crate::state::with(|s| s.active_lobby_id.is_some()) {
        on_join();
        return;
    }
    let Some(card) = dom::by_id(card_id) else { return };
    if dom::qs_in(&card, ".inactive-overlay").is_some() {
        return;
    }
    let overlay = dom::create("div");
    overlay.set_class_name("inactive-overlay");
    dom::set_attr(&overlay, "style", "position: absolute; top:0; left:0; width:100%; height:100%; background:rgba(0,0,0,0.85); z-index: 50; display:flex; flex-direction:column; align-items:center; justify-content:center; border-radius: 12px;");
    let btn = dom::create("button");
    btn.set_class_name("btn-pri");
    btn.set_inner_html(&format!(r#"<span style="font-size:24px; font-weight:bold;">+</span><br/>Katıl: {}"#, dom::esc(title)));
    dom::set_attr(&btn, "style", "padding: 10px 20px; border-radius: 12px; display:flex; flex-direction:column; align-items:center; box-shadow: 0 4px 12px rgba(0,0,0,0.5); cursor: pointer; border: none; background: var(--acc); color: white;");
    dom::on_el(&btn, "click", move |e| {
        e.stop_propagation();
        on_join();
    });
    let _ = overlay.append_child(&btn);
    let _ = card.append_child(&overlay);
}

pub fn remove_inactive_overlay(card_id: &str) {
    if let Some(o) = dom::by_id(card_id).and_then(|c| dom::qs_in(&c, ".inactive-overlay")) {
        o.remove();
    }
}
