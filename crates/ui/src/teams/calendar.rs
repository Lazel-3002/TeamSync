//! Calendar: month view, the selected day's meetings and the upcoming list.
//! Meetings stay on this device per account. Saving DMs a one-line notice to
//! invitees; "Start" opens a room and rings them (direct_call::meet).

use super::{date_fmt, DRAWER};
use crate::i18n::{format_time, t, tv};
use crate::shell::ui::{self, esc, Avatar};
use crate::{dom, state, storage, toast};
use js_sys::Date;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashSet;
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, HtmlInputElement};

const DURATIONS: [u32; 7] = [15, 30, 45, 60, 90, 120, 180];
const ICON_CAL: &str = r#"<svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="18" rx="3"/><line x1="16" y1="2" x2="16" y2="6"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="3" y1="10" x2="21" y2="10"/></svg>"#;
const ICON_PREV: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><polyline points="15 18 9 12 15 6"/></svg>"#;
const ICON_NEXT: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><polyline points="9 18 15 12 9 6"/></svg>"#;
const ICON_PLUS: &str = r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/></svg>"#;
const ICON_VIDEO: &str = r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="6" width="14" height="12" rx="3"/><path d="M16 10.5 22 7v10l-6-3.5"/></svg>"#;
const ICON_EDIT: &str = r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z"/></svg>"#;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub start: f64,
    #[serde(default = "default_dur")]
    pub dur: u32,
    #[serde(default)]
    pub attendees: Vec<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub organizer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<f64>,
}

fn default_dur() -> u32 {
    60
}

struct Cal {
    owner: String,
    events: Vec<Event>,
    /// First day of the shown month.
    cursor: (u32, u32),
    selected: String,
    notified: HashSet<String>,
}

thread_local! {
    static C: RefCell<Cal> = RefCell::new({
        let now = Date::new_0();
        Cal { owner: String::new(), events: Vec::new(), cursor: (now.get_full_year(), now.get_month()), selected: day_key(dom::now()), notified: HashSet::new() }
    });
}

fn key(fid: &str) -> String {
    format!("teamsync_calendar_{fid}")
}

pub fn day_key(ms: f64) -> String {
    let d = Date::new(&ms.into());
    format!("{}-{:02}-{:02}", d.get_full_year(), d.get_month() + 1, d.get_date())
}

/// `YYYY-MM-DD` at local noon.
fn day_ms(key: &str) -> f64 {
    let p: Vec<i32> = key.split('-').filter_map(|x| x.parse().ok()).collect();
    if p.len() != 3 {
        return dom::now();
    }
    Date::new_with_year_month_day_hr(p[0] as u32, p[1] - 1, p[2], 12).get_time()
}

fn load() {
    let me = super::me();
    if me.is_empty() {
        return;
    }
    C.with(|c| {
        let mut c = c.borrow_mut();
        if c.owner == me {
            return;
        }
        c.owner = me.clone();
        let raw: Vec<serde_json::Value> = storage::get(&key(&me)).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        c.events = raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
    });
}

fn save() {
    let me = super::me();
    if me.is_empty() {
        return;
    }
    C.with(|c| {
        let mut c = c.borrow_mut();
        c.events.sort_by(|a, b| a.start.total_cmp(&b.start));
        if let Ok(s) = serde_json::to_string(&c.events) {
            storage::try_set(&key(&me), &s);
        }
    });
    dom::dispatch(dom::document().as_ref(), "ts:calendar");
}

pub fn list() -> Vec<Event> {
    load();
    C.with(|c| c.borrow().events.clone())
}

fn end_of(e: &Event) -> f64 {
    e.start + e.dur as f64 * 60_000.0
}

fn on_day(k: &str) -> Vec<Event> {
    let mut v: Vec<Event> = list().into_iter().filter(|e| day_key(e.start) == k).collect();
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    v
}

fn upcoming() -> Vec<Event> {
    let now = dom::now();
    let mut v: Vec<Event> = list().into_iter().filter(|e| end_of(e) > now).collect();
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    v.truncate(6);
    v
}

fn today_remaining() -> usize {
    let now = dom::now();
    on_day(&day_key(now)).iter().filter(|e| end_of(e) > now).count()
}

fn is_live(e: &Event) -> bool {
    let now = dom::now();
    now >= e.start - 300_000.0 && now < end_of(e)
}

fn dur_label(m: u32) -> String {
    if m % 60 == 0 && m >= 60 {
        tv("cal.hours", &[("n", &(m / 60))])
    } else {
        tv("cal.minutes", &[("n", &m)])
    }
}

fn fmt_when(ms: f64) -> String {
    format!("{} {}", date_fmt(ms, crate::jsobj! { "weekday" => "long", "day" => "numeric", "month" => "long" }), format_time(ms, None))
}

fn attendees_html(e: &Event) -> String {
    let shown: Vec<(String, state::Friend)> = e.attendees.iter().filter_map(|f| super::friend(f).map(|x| (f.clone(), x))).take(5).collect();
    if shown.is_empty() {
        return String::new();
    }
    format!(
        r#"<span class="cal-att">{}{}</span>"#,
        shown.iter().map(|(fid, f)| ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 22, ..Default::default() })).collect::<String>(),
        if e.attendees.len() > 5 { format!(r#"<span class="cal-att-more">+{}</span>"#, e.attendees.len() - 5) } else { String::new() }
    )
}

fn event_card_html(e: &Event) -> String {
    let end = end_of(e);
    let now = dom::now();
    format!(
        r#"
      <div class="cal-ev {} {}" data-ev="{}">
        <span class="cal-ev-bar"></span>
        <div class="cal-ev-main">
          <div class="cal-ev-time">{} – {}</div>
          <div class="cal-ev-title">{}</div>
          {}
          {}
        </div>
        <div class="cal-ev-actions">
          {}
          <button type="button" class="ts-icon-btn" data-cal-edit="{}" title="{}">{ICON_EDIT}</button>
        </div>
      </div>"#,
        if is_live(e) { "is-live" } else { "" },
        if end < now { "is-past" } else { "" },
        esc(&e.id),
        esc(&format_time(e.start, None)),
        esc(&format_time(end, None)),
        esc(&e.title),
        if e.note.is_empty() { String::new() } else { format!(r#"<div class="cal-ev-note">{}</div>"#, esc(&e.note)) },
        attendees_html(e),
        if end > now { format!(r#"<button type="button" class="ts-pill-btn is-primary" data-cal-start="{}">{ICON_VIDEO}<span>{}</span></button>"#, esc(&e.id), esc(&t("cal.start"))) } else { String::new() },
        esc(&e.id),
        esc(&t("cal.edit"))
    )
}

pub fn render() {
    let Some(host) = dom::by_id("view-calendar") else { return };
    load();
    let ((y, m), selected) = C.with(|c| (c.borrow().cursor, c.borrow().selected.clone()));
    let first = Date::new_with_year_month_day(y, m as i32, 1);
    let month_label = date_fmt(first.get_time(), crate::jsobj! { "month" => "long", "year" => "numeric" });
    // Six-week grid starting on Monday.
    let offset = (first.get_day() + 6) % 7;
    let today = day_key(dom::now());
    let weekdays: String = (0..7)
        .map(|i| {
            // 1 Jan 2024 was a Monday.
            let d = Date::new_with_year_month_day(2024, 0, 1 + i);
            format!("<span>{}</span>", esc(&date_fmt(d.get_time(), crate::jsobj! { "weekday" => "short" })))
        })
        .collect();
    let mut cells = String::new();
    for i in 0..42 {
        let d = Date::new_with_year_month_day(y, m as i32, 1 - offset as i32 + i);
        let k = day_key(d.get_time());
        let evs = on_day(&k);
        cells.push_str(&format!(
            r#"
        <button type="button" class="cal-cell {} {} {}" data-day="{k}">
          <span class="cal-cell-num">{}</span>
          {}
          {}
        </button>"#,
            if d.get_month() != m { "is-out" } else { "" },
            if k == today { "is-today" } else { "" },
            if k == selected { "is-selected" } else { "" },
            d.get_date(),
            evs.iter().take(2).map(|e| format!(r#"<span class="cal-chip">{} {}</span>"#, esc(&format_time(e.start, None)), esc(&e.title))).collect::<String>(),
            if evs.len() > 2 { format!(r#"<span class="cal-chip-more">+{}</span>"#, evs.len() - 2) } else { String::new() }
        ));
    }
    let sel_label = date_fmt(day_ms(&selected), crate::jsobj! { "weekday" => "long", "day" => "numeric", "month" => "long" });
    let day_events = on_day(&selected);
    let up = upcoming();
    host.set_inner_html(&format!(
        r#"
      <header class="view-header cal-header">
        <button class="vh-drawer" type="button" data-shell-drawer title="{}">{DRAWER}</button>
        <div class="vh-title">{ICON_CAL}<span>{}</span></div>
        <div class="cal-nav">
          <button type="button" class="ts-pill-btn" data-cal-nav="today">{}</button>
          <button type="button" class="ts-icon-btn" data-cal-nav="prev" title="{}">{ICON_PREV}</button>
          <button type="button" class="ts-icon-btn" data-cal-nav="next" title="{}">{ICON_NEXT}</button>
          <span class="cal-month-label">{ml}</span>
        </div>
        <div class="vh-actions">
          <button type="button" class="ts-pill-btn is-primary" data-cal-new>{ICON_PLUS}<span>{}</span></button>
        </div>
      </header>
      <div class="cal-body">
        <section class="cal-month" aria-label="{ml}">
          <div class="cal-weekdays">{weekdays}</div>
          <div class="cal-grid">{cells}</div>
        </section>
        <aside class="cal-side">
          <div class="cal-side-head">
            <h2>{}</h2>
            <button type="button" class="ts-icon-btn" data-cal-new-day="{}" title="{}">{ICON_PLUS}</button>
          </div>
          <div class="cal-day-list">{}</div>
          <h3 class="cal-side-sub">{}</h3>
          <div class="cal-up-list">{}</div>
          <p class="cal-note">{}</p>
        </aside>
      </div>"#,
        esc(&t("shell.menu")),
        esc(&t("cal.title")),
        esc(&t("cal.today")),
        esc(&t("cal.prev")),
        esc(&t("cal.next")),
        esc(&t("cal.new")),
        esc(&sel_label),
        esc(&selected),
        esc(&t("cal.new")),
        if day_events.is_empty() { format!(r#"<p class="cal-empty">{}</p>"#, esc(&t("cal.dayEmpty"))) } else { day_events.iter().map(event_card_html).collect() },
        esc(&t("cal.upcoming")),
        if up.is_empty() {
            format!(r#"<p class="cal-empty">{}</p>"#, esc(&t("cal.noUpcoming")))
        } else {
            up.iter()
                .map(|e| format!(
                    r#"
            <button type="button" class="cal-up {}" data-day="{}">
              <span class="cal-up-date"><b>{}</b><small>{}</small></span>
              <span class="cal-up-copy"><strong>{}</strong><small>{} · {}</small></span>
            </button>"#,
                    if is_live(e) { "is-live" } else { "" },
                    day_key(e.start),
                    Date::new(&e.start.into()).get_date(),
                    esc(&date_fmt(e.start, crate::jsobj! { "month" => "short" })),
                    esc(&e.title),
                    esc(&format_time(e.start, None)),
                    esc(&dur_label(e.dur))
                ))
                .collect()
        },
        esc(&t("cal.localOnly")),
        ml = esc(&month_label)
    ));
}

// ---------- meeting dialog ----------

pub fn open_editor(ev: Option<Event>, day_hint: Option<&str>) {
    let mut friends: Vec<(String, state::Friend)> = state::with(|s| s.friends.iter().filter(|(_, f)| !f.name.is_empty() && !f.temporary).map(|(k, f)| (k.clone(), f.clone())).collect());
    friends.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    let base = match &ev {
        Some(e) => Date::new(&e.start.into()),
        None => {
            let d = Date::new(&day_hint.map(day_ms).unwrap_or_else(dom::now).into());
            let now = Date::new_0();
            if day_key(d.get_time()) == day_key(now.get_time()) {
                d.set_hours(now.get_hours() + 1);
            } else {
                d.set_hours(20);
            }
            d.set_minutes(0);
            d.set_seconds(0);
            d.set_milliseconds(0);
            d
        }
    };
    let sel: HashSet<String> = ev.as_ref().map(|e| e.attendees.iter().cloned().collect()).unwrap_or_default();
    let dur = ev.as_ref().map(|e| e.dur).unwrap_or(60);
    let overlay = dom::create_with("div", "modal ts-dialog-overlay cal-dialog-overlay", "");
    dom::set_attr(&overlay, "data-i18n-ignore", "");
    overlay.set_inner_html(&format!(
        r#"
      <form class="ts-dialog cal-dialog" role="dialog" aria-modal="true">
        <h2>{}</h2>
        <label class="ts-field"><span>{}</span><input name="title" type="text" maxlength="80" required value="{}" placeholder="{}" /></label>
        <div class="ts-field-row">
          <label class="ts-field"><span>{}</span><input name="date" type="date" required value="{}" /></label>
          <label class="ts-field"><span>{}</span><input name="time" type="time" required value="{:02}:{:02}" /></label>
          <label class="ts-field"><span>{}</span><select name="dur">{}</select></label>
        </div>
        <div class="ts-field"><span>{}</span>
          <div class="cal-pick">{}</div>
        </div>
        <label class="ts-field"><span>{}</span><textarea name="note" rows="2" maxlength="300" placeholder="{}">{}</textarea></label>
        <div class="ts-dialog-actions">
          {}
          <span class="ts-spacer"></span>
          <button type="button" class="ts-pill-btn" data-act="cancel">{}</button>
          <button type="submit" class="ts-pill-btn is-primary">{}</button>
        </div>
      </form>"#,
        esc(&t(if ev.is_some() { "cal.edit" } else { "cal.new" })),
        esc(&t("cal.fieldTitle")),
        esc(ev.as_ref().map(|e| e.title.as_str()).unwrap_or("")),
        esc(&t("cal.titlePlaceholder")),
        esc(&t("cal.fieldDate")),
        day_key(base.get_time()),
        esc(&t("cal.fieldTime")),
        base.get_hours(),
        base.get_minutes(),
        esc(&t("cal.fieldDuration")),
        DURATIONS.iter().map(|d| format!(r#"<option value="{d}" {}>{}</option>"#, if *d == dur { "selected" } else { "" }, esc(&dur_label(*d)))).collect::<String>(),
        esc(&t("cal.fieldAttendees")),
        if friends.is_empty() {
            format!(r#"<p class="cal-empty">{}</p>"#, esc(&t("cal.noFriends")))
        } else {
            friends
                .iter()
                .map(|(fid, f)| format!(
                    r#"
            <label class="cal-pick-row">
              <input type="checkbox" name="att" value="{}" {} />
              {}
              <span>{}</span>
            </label>"#,
                    esc(fid),
                    if sel.contains(fid) { "checked" } else { "" },
                    ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 24, ..Default::default() }),
                    esc(&f.name)
                ))
                .collect()
        },
        esc(&t("cal.fieldNote")),
        esc(&t("cal.notePlaceholder")),
        esc(ev.as_ref().map(|e| e.note.as_str()).unwrap_or("")),
        if ev.is_some() { format!(r#"<button type="button" class="ts-pill-btn is-danger" data-act="delete">{}</button>"#, esc(&t("cal.delete"))) } else { String::new() },
        esc(&t("cal.cancel")),
        esc(&t("cal.save"))
    ));
    let _ = dom::body().append_child(&overlay);
    let Some(form) = dom::qs_in(&overlay, "form") else { return };
    let ov = overlay.clone();
    dom::on_el(&overlay, "mousedown", move |e| {
        if e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok()).is_some_and(|n| n.is_same_node(Some(&ov))) {
            ov.remove();
        }
    });
    let ov = overlay.clone();
    dom::on_el(&overlay, "keydown", move |e| {
        if dom::key_of(&e) == "Escape" {
            e.stop_propagation();
            ov.remove();
        }
    });
    if let Some(c) = dom::qs_in(&form, r#"[data-act="cancel"]"#) {
        let ov = overlay.clone();
        dom::on_el(&c, "click", move |_| ov.remove());
    }
    if let (Some(d), Some(e0)) = (dom::qs_in(&form, r#"[data-act="delete"]"#), ev.clone()) {
        let ov = overlay.clone();
        dom::on_el(&d, "click", move |_| {
            load();
            C.with(|c| c.borrow_mut().events.retain(|x| x.id != e0.id));
            save();
            ov.remove();
            render();
        });
    }
    let (ov, f2) = (overlay.clone(), form.clone());
    dom::on_el(&form, "submit", move |e| {
        e.prevent_default();
        submit(&f2, &ov, ev.as_ref());
    });
    let f3 = form.clone();
    dom::set_timeout(20, move || {
        if let Some(i) = dom::qs_in(&f3, r#"input[name="title"]"#) {
            let _ = i.focus();
        }
    });
}

fn field(form: &HtmlElement, name: &str) -> String {
    dom::qs_in(form, &format!(r#"[name="{name}"]"#)).map(|i| dom::el_value(&i)).unwrap_or_default()
}

fn submit(form: &HtmlElement, overlay: &HtmlElement, ev: Option<&Event>) {
    let title = field(form, "title").trim().to_string();
    if title.is_empty() {
        toast::warn(&t("cal.needTitle"));
        return;
    }
    let start = Date::new(&format!("{}T{}:00", field(form, "date"), field(form, "time")).into()).get_time();
    if !start.is_finite() {
        return;
    }
    let attendees: Vec<String> = dom::qsa_in(form, r#"input[name="att"]"#).into_iter().filter(|i| i.unchecked_ref::<HtmlInputElement>().checked()).map(|i| dom::el_value(&i)).collect();
    let before: HashSet<String> = ev.map(|e| e.attendees.iter().cloned().collect()).unwrap_or_default();
    let time_changed = ev.is_some_and(|e| e.start != start);
    let note: String = field(form, "note").trim().chars().take(300).collect();
    let dur = field(form, "dur").parse().unwrap_or(60);
    load();
    C.with(|c| {
        let mut c = c.borrow_mut();
        match ev.and_then(|e| c.events.iter_mut().find(|x| x.id == e.id)) {
            Some(rec) => {
                rec.title = title.clone();
                rec.start = start;
                rec.dur = dur;
                rec.attendees = attendees.clone();
                rec.note = note;
            }
            None => c.events.push(Event {
                id: crate::util::uuid(),
                title: title.clone(),
                start,
                dur,
                attendees: attendees.clone(),
                note,
                created_at: dom::now(),
                organizer: super::me(),
                started_at: None,
            }),
        }
        let d = Date::new(&start.into());
        c.selected = day_key(start);
        c.cursor = (d.get_full_year(), d.get_month());
    });
    save();
    overlay.remove();
    render();
    // One-line DM to invitees (new ones, or everyone when the time moved).
    let notify: Vec<String> = attendees.into_iter().filter(|f| time_changed || !before.contains(f)).collect();
    if !notify.is_empty() {
        let text = tv("cal.inviteText", &[("title", &title), ("when", &fmt_when(start))]);
        dom::spawn(async move {
            for fid in notify {
                crate::dm::send_dm_text_to(&fid, &text).await;
            }
        });
    }
    toast::ok(&t("cal.saved"));
}

pub fn start_event(id: &str) {
    load();
    let Some(e) = C.with(|c| {
        let mut c = c.borrow_mut();
        let e = c.events.iter_mut().find(|x| x.id == id)?;
        e.started_at = Some(dom::now());
        Some(e.clone())
    }) else {
        return;
    };
    save();
    dom::spawn(async move {
        super::direct_call::meet(&e.title, e.attendees).await;
    });
}

// ---------- reminders ----------

fn reminder_card(e: &Event, text: &str) {
    let el = dom::create_with("div", "dc-ring cal-ring", "");
    dom::set_attr(&el, "data-i18n-ignore", "");
    el.set_inner_html(&format!(
        r#"
      <div class="dc-ring-av cal-ring-icon">{ICON_CAL}</div>
      <div class="dc-ring-copy"><strong>{}</strong><small>{}</small></div>
      <div class="dc-ring-actions">
        <button type="button" class="ts-pill-btn" data-r="close">{}</button>
        <button type="button" class="ts-pill-btn is-primary" data-r="start">{ICON_VIDEO}<span>{}</span></button>
      </div>"#,
        esc(&e.title),
        esc(text),
        esc(&t("common.close")),
        esc(&t("cal.startNow"))
    ));
    let _ = dom::body().append_child(&el);
    let e2 = el.clone();
    dom::raf(move || dom::add_class(&e2, "show"));
    let close = {
        let el = el.clone();
        move || {
            dom::remove_class(&el, "show");
            let el = el.clone();
            dom::set_timeout(200, move || el.remove());
        }
    };
    let c1 = close.clone();
    let timer = dom::set_timeout(60_000, c1);
    let id = e.id.clone();
    dom::on_el(&el, "click", move |ev| {
        let Some(b) = dom::closest(&ev, "[data-r]") else { return };
        dom::clear_timeout(timer);
        close();
        if dom::data(&b, "r").as_deref() == Some("start") {
            start_event(&id);
        }
    });
}

pub fn tick() {
    if super::me().is_empty() {
        return;
    }
    let now = dom::now();
    for e in list() {
        if e.started_at.is_some() {
            continue;
        }
        let (k5, k0) = (format!("{}:5", e.id), format!("{}:0", e.id));
        let seen = |k: &str| C.with(|c| c.borrow().notified.contains(k));
        if now >= e.start - 300_000.0 && now < e.start - 60_000.0 && !seen(&k5) {
            C.with(|c| c.borrow_mut().notified.insert(k5));
            reminder_card(&e, &tv("cal.reminder", &[("title", &e.title)]));
        } else if now >= e.start && now < e.start + 600_000.0 && !seen(&k0) {
            C.with(|c| {
                let mut c = c.borrow_mut();
                c.notified.insert(k0);
                c.notified.insert(k5);
            });
            reminder_card(&e, &tv("cal.startsNow", &[("title", &e.title)]));
        }
    }
    if let Some(badge) = dom::by_id("rail-calendar-badge") {
        let n = today_remaining();
        dom::set_text(&badge, &n.to_string());
        dom::toggle_class(&badge, "hidden", n == 0);
    }
}

pub fn bind() {
    let Some(host) = dom::by_id("view-calendar") else { return };
    dom::on_el(&host, "click", |e| {
        if let Some(nav) = dom::closest(&e, "[data-cal-nav]") {
            let k = dom::data(&nav, "calNav").unwrap_or_default();
            C.with(|c| {
                let mut c = c.borrow_mut();
                if k == "today" {
                    let now = Date::new_0();
                    c.cursor = (now.get_full_year(), now.get_month());
                    c.selected = day_key(now.get_time());
                } else {
                    let (y, m) = c.cursor;
                    let d = Date::new_with_year_month_day(y, m as i32 + if k == "next" { 1 } else { -1 }, 1);
                    c.cursor = (d.get_full_year(), d.get_month());
                }
            });
            render();
            return;
        }
        if dom::closest(&e, "[data-cal-new]").is_some() {
            let sel = C.with(|c| c.borrow().selected.clone());
            open_editor(None, Some(&sel));
            return;
        }
        if let Some(d) = dom::closest(&e, "[data-cal-new-day]") {
            open_editor(None, dom::data(&d, "calNewDay").as_deref());
            return;
        }
        if let Some(s) = dom::closest(&e, "[data-cal-start]") {
            start_event(&dom::data(&s, "calStart").unwrap_or_default());
            return;
        }
        if let Some(ed) = dom::closest(&e, "[data-cal-edit]") {
            let id = dom::data(&ed, "calEdit").unwrap_or_default();
            if let Some(ev) = list().into_iter().find(|x| x.id == id) {
                open_editor(Some(ev), None);
            }
            return;
        }
        if let Some(day) = dom::closest(&e, "[data-day]") {
            let k = dom::data(&day, "day").unwrap_or_default();
            let d = Date::new(&day_ms(&k).into());
            C.with(|c| {
                let mut c = c.borrow_mut();
                c.selected = k;
                if c.cursor != (d.get_full_year(), d.get_month()) {
                    c.cursor = (d.get_full_year(), d.get_month());
                }
            });
            render();
        }
    });
    dom::on_el(&host, "dblclick", |e| {
        if let Some(day) = dom::closest(&e, ".cal-cell[data-day]") {
            open_editor(None, dom::data(&day, "day").as_deref());
        }
    });
    let doc = dom::document();
    dom::on_el(doc.as_ref(), "ts:view", |e| {
        if e.dyn_ref::<web_sys::CustomEvent>().and_then(|c| crate::js::get_str(&c.detail(), "view")).as_deref() == Some("calendar") {
            render();
        }
    });
    dom::on_el(doc.as_ref(), "ts:calendar", |_| tick());
    dom::set_interval(20_000, tick);
    dom::set_timeout(3000, tick);
}
