//! Generic confirm / prompt dialogs and the shared profile card.
//! Opening a second dialog resolves the first one as "cancel" — otherwise
//! one Yes button would confirm two operations.

use crate::dom;
use crate::util::{escape_html, safe_avatar_url};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;

type Resolver<T> = Rc<RefCell<Option<Box<dyn FnOnce(T)>>>>;

thread_local! {
    static OPEN_CONFIRM: RefCell<Option<Resolver<bool>>> = const { RefCell::new(None) };
    static OPEN_PROMPT: RefCell<Option<Resolver<Option<String>>>> = const { RefCell::new(None) };
}

fn ensure_confirm_modal() -> web_sys::HtmlElement {
    if let Some(m) = dom::by_id("generic-confirm-modal") {
        return m;
    }
    let modal = dom::create("div");
    modal.set_id("generic-confirm-modal");
    modal.set_class_name("hidden");
    let _ = modal.set_attribute("style", "position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: rgba(0,0,0,0.85); z-index: 10000; display: flex; align-items: center; justify-content: center;");
    modal.set_inner_html(r#"<div class="mcard" style="background: #1e293b; border: 1px solid rgba(255,255,255,0.1); border-radius: 12px; width: 400px; padding: 24px; text-align: center;">
<h3 id="generic-confirm-title" style="margin-top: 0; margin-bottom: 15px; font-size: 20px; color: #f8fafc;">⚠️ Onay</h3>
<p id="generic-confirm-message" style="margin-bottom: 24px; color: #94a3b8; font-size: 15px; line-height: 1.5;">Emin misiniz?</p>
<div style="display: flex; gap: 12px; justify-content: center;">
<button id="generic-confirm-yes" class="btn-pri" style="flex: 1; padding: 10px; border-radius: 8px; background: #ef4444; border: none; color: white; font-weight: bold; cursor: pointer;">Evet</button>
<button id="generic-confirm-no" class="btn-sec" style="flex: 1; padding: 10px; border-radius: 8px; background: rgba(255,255,255,0.1); border: 1px solid rgba(255,255,255,0.2); color: white; font-weight: bold; cursor: pointer;">İptal</button>
</div></div>"#);
    let _ = dom::body().append_child(&modal);
    modal
}

fn bind_once<T: 'static>(btn_id: &str, slot: &'static std::thread::LocalKey<RefCell<Option<Resolver<T>>>>, value: impl Fn() -> T + 'static, modal_id: &'static str) {
    let Some(btn) = dom::by_id(btn_id) else { return };
    if btn.get_attribute("data-bound").is_some() {
        return;
    }
    dom::set_attr(&btn, "data-bound", "1");
    dom::on_el(&btn, "click", move |_| {
        let r = slot.with(|s| s.borrow_mut().take());
        if let Some(r) = r {
            dom::hide_id(modal_id);
            if let Some(f) = r.borrow_mut().take() {
                f(value());
            }
        }
    });
}

/// Başlıktaki eski emoji önekleri ("⚠️ Hesabı Sil") atılır; simge ayrı öğede.
pub fn plain_title(s: &str) -> &str {
    s.trim_start_matches(|c: char| {
        c.is_whitespace()
            || matches!(c as u32, 0x200D | 0xFE0F | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x21AA | 0x231A..=0x23FF | 0x24C2 | 0x25AA..=0x27BF | 0x2934..=0x2935 | 0x2B05..=0x2B55 | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x1F000..=0x1FAFF)
    })
}

/// Escape yalnızca bu pencereyi kapatır, arkadakini değil (window yakalama).
fn bind_escape() {
    thread_local!(static BOUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if BOUND.with(|b| b.replace(true)) {
        return;
    }
    dom::on_capture::<web_sys::Event, _>(dom::window().as_ref(), "keydown", |e| {
        if dom::key_of(&e) != "Escape" || OPEN_CONFIRM.with(|s| s.borrow().is_none()) {
            return;
        }
        // Uzak denetimden çıkış yolu (Escape) hiçbir zaman engellenmez.
        if crate::state::with(|s| s.active_control.is_none()) {
            e.prevent_default();
            e.stop_immediate_propagation();
        }
        dom::click_id("generic-confirm-no");
    });
}

/// `await showConfirm(title, message)`: yıkıcı işlem, "Evet" düğmesi.
pub async fn confirm(title: &str, message: &str) -> bool {
    confirm_with(title, message, true, "").await
}

/// `danger`: kırmızı düğme; `yes`: onay düğmesinin metni (boş = "Evet").
pub async fn confirm_with(title: &str, message: &str, danger: bool, yes: &str) -> bool {
    // Cancel a confirm that is still open.
    if let Some(prev) = OPEN_CONFIRM.with(|s| s.borrow_mut().take()) {
        if let Some(f) = prev.borrow_mut().take() {
            f(false);
        }
    }
    let modal = ensure_confirm_modal();
    if let Some(el) = dom::by_id("generic-confirm-title") {
        let title = plain_title(title);
        el.set_inner_text(&if title.is_empty() { crate::i18n::t("confirm.title") } else { title.to_string() });
    }
    if let Some(b) = dom::by_id("generic-confirm-yes") {
        dom::toggle_class(&b, "btn-danger", danger);
        dom::set_text(&b, &if yes.is_empty() { crate::i18n::t("confirm.yes") } else { yes.to_string() });
    }
    dom::set_text_id("generic-confirm-no", &crate::i18n::t("common.cancel"));
    if let Some(card) = dom::qs_in(&modal, ".ts-confirm-card") {
        dom::toggle_class(&card, "is-danger", danger);
    }
    bind_escape();
    if let Some(m) = dom::by_id("generic-confirm-message") {
        m.set_inner_text(message);
    }
    bind_once("generic-confirm-yes", &OPEN_CONFIRM, || true, "generic-confirm-modal");
    bind_once("generic-confirm-no", &OPEN_CONFIRM, || false, "generic-confirm-modal");
    dom::remove_class(&modal, "hidden");
    let (tx, rx) = futures_oneshot();
    let resolver: Resolver<bool> = Rc::new(RefCell::new(Some(Box::new(move |v| tx(v)))));
    OPEN_CONFIRM.with(|s| *s.borrow_mut() = Some(resolver));
    rx.await.unwrap_or(false)
}

fn ensure_prompt_modal() -> web_sys::HtmlElement {
    if let Some(m) = dom::by_id("generic-prompt-modal") {
        return m;
    }
    let modal = dom::create("div");
    modal.set_id("generic-prompt-modal");
    modal.set_class_name("hidden");
    let _ = modal.set_attribute("style", "position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: rgba(0,0,0,0.85); z-index: 10000; display: flex; align-items: center; justify-content: center;");
    modal.set_inner_html(r#"<div class="mcard" style="background: #1e293b; border: 1px solid rgba(255,255,255,0.1); border-radius: 12px; width: 400px; padding: 24px; text-align: center;">
<h3 id="generic-prompt-title" style="margin-top: 0; margin-bottom: 10px; font-size: 20px; color: #f8fafc;"></h3>
<p id="generic-prompt-message" style="margin-bottom: 16px; color: #94a3b8; font-size: 14px; line-height: 1.5;"></p>
<input id="generic-prompt-input" type="text" maxlength="120" style="width: 100%; box-sizing: border-box; padding: 10px 12px; margin-bottom: 20px; border-radius: 8px; border: 1px solid rgba(255,255,255,0.15); background: rgba(15,23,42,0.8); color: #f8fafc; font-size: 15px; outline: none;" />
<div style="display: flex; gap: 12px; justify-content: center;">
<button id="generic-prompt-ok" class="btn-pri" style="flex: 1; padding: 10px; border-radius: 8px; background: var(--acc, #6366f1); border: none; color: white; font-weight: bold; cursor: pointer;">Kaydet</button>
<button id="generic-prompt-cancel" class="btn-sec" style="flex: 1; padding: 10px; border-radius: 8px; background: rgba(255,255,255,0.1); border: 1px solid rgba(255,255,255,0.2); color: white; font-weight: bold; cursor: pointer;">İptal</button>
</div></div>"#);
    let _ = dom::body().append_child(&modal);
    if let Some(input) = dom::by_id("generic-prompt-input") {
        dom::on_el(&input, "keydown", |e| match dom::key_of(&e).as_str() {
            "Enter" => dom::click_id("generic-prompt-ok"),
            "Escape" => dom::click_id("generic-prompt-cancel"),
            _ => {}
        });
    }
    modal
}

/// `await showPrompt(...)` → Some(text) or None when cancelled.
pub async fn prompt(title: &str, message: &str, default: &str, placeholder: &str, max_len: u32) -> Option<String> {
    if let Some(prev) = OPEN_PROMPT.with(|s| s.borrow_mut().take()) {
        if let Some(f) = prev.borrow_mut().take() {
            f(None);
        }
    }
    let modal = ensure_prompt_modal();
    if let Some(t) = dom::by_id("generic-prompt-title") {
        t.set_inner_text(title);
    }
    if let Some(m) = dom::by_id("generic-prompt-message") {
        m.set_inner_text(message);
    }
    if let Some(i) = dom::input("generic-prompt-input") {
        i.set_value(default);
        i.set_placeholder(placeholder);
        i.set_max_length(if max_len > 0 { max_len as i32 } else { 120 });
    }
    bind_once("generic-prompt-ok", &OPEN_PROMPT, || Some(dom::value("generic-prompt-input")), "generic-prompt-modal");
    bind_once("generic-prompt-cancel", &OPEN_PROMPT, || None, "generic-prompt-modal");
    dom::remove_class(&modal, "hidden");
    dom::set_timeout(50, || dom::focus_id("generic-prompt-input"));
    let (tx, rx) = futures_oneshot();
    let resolver: Resolver<Option<String>> = Rc::new(RefCell::new(Some(Box::new(move |v| tx(v)))));
    OPEN_PROMPT.with(|s| *s.borrow_mut() = Some(resolver));
    rx.await.flatten()
}

/// A tiny single-use channel resolved from a callback.
pub fn futures_oneshot<T: 'static>() -> (impl FnOnce(T), impl std::future::Future<Output = Option<T>>) {
    let slot: Rc<RefCell<Option<T>>> = Rc::new(RefCell::new(None));
    let resolve_fn: Rc<RefCell<Option<js_sys::Function>>> = Rc::new(RefCell::new(None));
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        *resolve_fn.borrow_mut() = Some(resolve);
    });
    let (s2, r2) = (slot.clone(), resolve_fn.clone());
    let tx = move |v: T| {
        *s2.borrow_mut() = Some(v);
        if let Some(f) = r2.borrow_mut().take() {
            let _ = f.call0(&wasm_bindgen::JsValue::NULL);
        }
    };
    let rx = async move {
        let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
        slot.borrow_mut().take()
    };
    (tx, rx)
}

pub struct Badge {
    pub text: String,
    pub color: String,
}

pub struct Action {
    pub label: String,
    pub danger: bool,
    pub on_click: Box<dyn Fn()>,
}

pub fn show_profile_modal(name: &str, avatar: Option<&str>, id_label: &str, badges: Vec<Badge>, actions: Vec<Action>) {
    let modal = match dom::by_id("profile-view-modal") {
        Some(m) => m,
        None => {
            let modal = dom::create("div");
            modal.set_id("profile-view-modal");
            modal.set_class_name("hidden");
            let _ = modal.set_attribute("style", "position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: rgba(0,0,0,0.85); z-index: 10000; display: flex; align-items: center; justify-content: center;");
            modal.set_inner_html(r#"<div class="mcard" style="background: #1e293b; border: 1px solid rgba(255,255,255,0.1); border-radius: 12px; width: 320px; padding: 24px; text-align: center;">
<div style="width: 84px; height: 84px; margin: 0 auto 14px; position: relative;">
<img id="profile-view-avatar-img" style="display:none; width: 84px; height: 84px; border-radius: 50%; object-fit: cover; border: 3px solid rgba(255,255,255,0.1);" />
<div id="profile-view-avatar-default" style="width: 84px; height: 84px; border-radius: 50%; background: rgba(255,255,255,0.08); display:flex; align-items:center; justify-content:center; font-size: 34px; border: 3px solid rgba(255,255,255,0.1);">👤</div></div>
<h3 id="profile-view-name" style="margin: 0 0 6px; font-size: 19px; color: #f8fafc; word-break: break-word;"></h3>
<div id="profile-view-badges" style="display:flex; gap:6px; justify-content:center; flex-wrap:wrap; margin-bottom: 8px;"></div>
<div id="profile-view-id" class="muted" style="font-size: 12px; margin-bottom: 18px;"></div>
<div id="profile-view-actions" style="display:flex; flex-direction:column; gap:8px;"></div>
<button id="profile-view-close" class="btn-sec" style="width:100%; margin-top:12px; padding:10px; border-radius:8px; background: rgba(255,255,255,0.1); border: 1px solid rgba(255,255,255,0.2); color:white; cursor:pointer;">Kapat</button></div>"#);
            let _ = dom::body().append_child(&modal);
            dom::on_click("profile-view-close", |_| dom::hide_id("profile-view-modal"));
            let m2 = modal.clone();
            dom::on_el(&modal, "click", move |e| {
                if e.target().is_some_and(|t| t.dyn_ref::<web_sys::Node>().is_some_and(|n| n.is_same_node(Some(&m2)))) {
                    dom::add_class(&m2, "hidden");
                }
            });
            modal
        }
    };
    dom::set_text_id("profile-view-name", if name.is_empty() { "Bilinmeyen" } else { name });
    dom::set_text_id("profile-view-id", id_label);
    let safe = avatar.map(safe_avatar_url).unwrap_or_default();
    if let (Some(img), Some(def)) = (dom::by_id_as::<web_sys::HtmlImageElement>("profile-view-avatar-img"), dom::by_id("profile-view-avatar-default")) {
        if safe.is_empty() {
            dom::set_display(&img, "none");
            dom::set_display(&def, "flex");
        } else {
            img.set_src(&safe);
            dom::set_display(&img, "block");
            dom::set_display(&def, "none");
        }
    }
    if let Some(b) = dom::by_id("profile-view-badges") {
        b.set_inner_html(
            &badges
                .iter()
                .map(|x| {
                    format!(
                        "<span style=\"font-size: 11px; font-weight: bold; padding: 3px 9px; border-radius: 20px; background: {c}22; color: {c}; border: 1px solid {c}55;\">{}</span>",
                        escape_html(&x.text),
                        c = escape_html(&x.color)
                    )
                })
                .collect::<String>(),
        );
    }
    if let Some(list) = dom::by_id("profile-view-actions") {
        list.set_inner_html("");
        for a in actions {
            let btn = dom::create("button");
            btn.set_class_name(if a.danger { "btn-sec" } else { "btn-pri" });
            let _ = btn.set_attribute(
                "style",
                if a.danger {
                    "padding:10px; border-radius:8px; color:#fca5a5; border-color: rgba(239,68,68,0.3); background: rgba(239,68,68,0.1); cursor:pointer;"
                } else {
                    "padding:10px; border-radius:8px; cursor:pointer;"
                },
            );
            dom::set_text(&btn, &a.label);
            let cb = a.on_click;
            dom::on_el(&btn, "click", move |_| {
                dom::hide_id("profile-view-modal");
                cb();
            });
            let _ = list.append_child(&btn);
        }
    }
    dom::remove_class(&modal, "hidden");
}

/// `window.alert()` (WebView2 shows the same native dialog Electron did).
pub fn alert(msg: &str) {
    let _ = dom::window().alert_with_message(msg);
}
