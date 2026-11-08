//! Teams-style surfaces on top of the shell: direct/meeting calls, call log,
//! the Calls page, the calendar, last-seen times and the call-screen toolbar
//! (port of js/teams/*).

pub mod call_log;
pub mod calendar;
pub mod calls_view;
pub mod direct_call;
pub mod last_seen;
pub mod shell_teams;

use crate::state;
use wasm_bindgen::JsValue;

pub(crate) fn friend(fid: &str) -> Option<state::Friend> {
    state::with(|s| s.friends.get(fid).cloned())
}

pub(crate) fn me() -> String {
    state::friend_id()
}

/// `document.documentElement.lang` (or the runtime default when empty).
pub(crate) fn locale() -> JsValue {
    match crate::dom::html().get_attribute("lang").filter(|l| !l.is_empty()) {
        Some(l) => l.into(),
        None => JsValue::UNDEFINED,
    }
}

/// `new Date(ms).toLocaleDateString(lang, opts)`.
pub(crate) fn date_fmt(ms: f64, opts: JsValue) -> String {
    let d = js_sys::Date::new(&ms.into());
    crate::js::call(&d, "toLocaleDateString", &[locale(), opts]).ok().and_then(|v| v.as_string()).unwrap_or_default()
}

/// Local midnight of the day containing `ms`.
pub(crate) fn start_of_day(ms: f64) -> f64 {
    let d = js_sys::Date::new(&ms.into());
    js_sys::Date::new_with_year_month_day(d.get_full_year(), d.get_month() as i32, d.get_date() as i32).get_time()
}

/// Whole calendar days between `ms` and now (0 = today).
pub(crate) fn days_ago(ms: f64) -> i64 {
    ((start_of_day(crate::dom::now()) - start_of_day(ms)) / 86_400_000.0).round() as i64
}

pub(crate) fn svg(d: &str, w: u32, sw: f32) -> String {
    format!(r#"<svg viewBox="0 0 24 24" width="{w}" height="{w}" fill="none" stroke="currentColor" stroke-width="{sw}" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{d}</svg>"#)
}

pub(crate) const PHONE: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72c.13.96.36 1.9.7 2.81a2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45c.91.34 1.85.57 2.81.7A2 2 0 0 1 22 16.92z"/></svg>"#;
pub(crate) const DRAWER: &str = r#"<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><line x1="3" y1="6" x2="21" y2="6"/><line x1="3" y1="12" x2="21" y2="12"/><line x1="3" y1="18" x2="21" y2="18"/></svg>"#;

pub fn init() {
    last_seen::init();
    call_log::init();
    direct_call::init();
    calls_view::bind();
    calendar::bind();
    shell_teams::init();
}
