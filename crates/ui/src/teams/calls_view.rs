//! Calls page: speed dial (friends) on the left, call history grouped by day
//! on the right. The rail badge counts unseen missed calls.

use super::call_log::{self, Entry};
use super::{days_ago, DRAWER, PHONE};
use crate::i18n::{format_time, t};
use crate::shell::ui::{self, esc, Avatar};
use crate::{dom, state};
use std::cell::RefCell;
use wasm_bindgen::JsCast;

const CHAT: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.4 8.4 0 0 1-9 8.4 9.5 9.5 0 0 1-3.6-.7L3 21l1.6-4.6A8 8 0 0 1 3 11.5 8.4 8.4 0 0 1 12 3a8.4 8.4 0 0 1 9 8.5z"/></svg>"#;

fn dir_icon(dir: &str) -> &'static str {
    match dir {
        "in" => r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><line x1="17" y1="7" x2="7" y2="17"/><polyline points="16 17 7 17 7 8"/></svg>"#,
        "missed" => r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><line x1="17" y1="7" x2="7" y2="17"/><polyline points="16 17 7 17 7 8"/><line x1="15" y1="3" x2="21" y2="9"/><line x1="21" y1="3" x2="15" y2="9"/></svg>"#,
        "declined" => r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><line x1="5.6" y1="5.6" x2="18.4" y2="18.4"/></svg>"#,
        _ => r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><line x1="7" y1="17" x2="17" y2="7"/><polyline points="8 7 17 7 17 16"/></svg>"#,
    }
}

thread_local! {
    static FILTER: RefCell<String> = RefCell::new("all".into());
}

pub fn fmt_duration(ms: f64) -> String {
    let s = (ms / 1000.0).round().max(0.0) as u64;
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m}:{sec:02}")
    }
}

fn bucket(ts: f64) -> String {
    match days_ago(ts) {
        d if d <= 0 => t("calls.today"),
        1 => t("calls.yesterday"),
        _ => super::date_fmt(ts, crate::jsobj! { "weekday" => "long", "day" => "numeric", "month" => "long" }),
    }
}

fn kind_label(k: &str) -> String {
    t(match k {
        "group" => "calls.group",
        "server" => "calls.server",
        "direct" => "dmh.voiceCall",
        _ => "calls.room",
    })
}

fn dir_label(dir: &str) -> String {
    t(match dir {
        "missed" => "calls.missed",
        "declined" => "calls.declined",
        "in" => "calls.incoming",
        _ => "calls.outgoing",
    })
}

fn entry_html(e: &Entry) -> String {
    let peers: Vec<_> = e.peers.iter().filter(|p| p.fid.is_some() || !p.name.is_empty()).collect();
    let first = peers.first();
    let ff = first.and_then(|p| p.fid.as_deref()).and_then(super::friend);
    let names: Vec<String> = peers
        .iter()
        .map(|p| p.fid.as_deref().and_then(super::friend).map(|f| f.name).filter(|n| !n.is_empty()).unwrap_or_else(|| if p.name.is_empty() { p.fid.clone().unwrap_or_default() } else { p.name.clone() }))
        .filter(|n| !n.is_empty())
        .collect();
    let joined = names.join(", ");
    let title = if e.kind == "direct" && !names.is_empty() {
        joined.clone()
    } else if !e.title.is_empty() {
        e.title.clone()
    } else if !joined.is_empty() {
        joined.clone()
    } else {
        t("calls.withYouOnly")
    };
    let sub = if e.kind == "direct" { String::new() } else if names.is_empty() { t("calls.withYouOnly") } else { joined };
    let av = match first {
        Some(p) => {
            let name = ff.as_ref().map(|f| f.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| if p.name.is_empty() { "?".into() } else { p.name.clone() });
            let status = p.fid.as_deref().map(crate::shell::status::status_of);
            ui::avatar_html(&Avatar { src: ff.as_ref().and_then(|f| f.avatar.as_deref()), name: &name, seed: Some(p.fid.as_deref().unwrap_or(&p.name)), size: 36, status: status.as_deref(), ..Default::default() })
        }
        None => format!(r#"<span class="calls-room-ico">{PHONE}</span>"#),
    };
    let dur = if e.dir == "missed" || e.dir == "declined" {
        String::new()
    } else if e.answered == Some(false) {
        t("calls.unanswered")
    } else {
        let end = if e.end > 0.0 { e.end } else { dom::now() };
        fmt_duration(end - if e.connected_at > 0.0 { e.connected_at } else { e.start })
    };
    let callable = first.and_then(|p| p.fid.clone()).filter(|_| ff.is_some());
    format!(
        r#"
      <li class="calls-row is-{}" data-entry="{}">
        {av}
        <span class="calls-copy">
          <strong>{}</strong>
          <small><span class="calls-dir">{}{}</span> · {}{}</small>
        </span>
        <span class="calls-meta"><time>{}</time>{}</span>
        <span class="calls-actions">{}</span>
      </li>"#,
        esc(&e.dir),
        esc(&e.id),
        esc(&title),
        dir_icon(&e.dir),
        esc(&dir_label(&e.dir)),
        esc(&kind_label(&e.kind)),
        if sub.is_empty() { String::new() } else { format!(" · {}", esc(&sub)) },
        esc(&format_time(e.start, None)),
        if dur.is_empty() { String::new() } else { format!("<small>{}</small>", esc(&dur)) },
        callable
            .map(|fid| format!(
                r#"<button type="button" class="ts-icon-btn" data-call-msg="{f}" title="{}">{CHAT}</button>
          <button type="button" class="ts-icon-btn is-call" data-call-back="{f}" title="{}">{PHONE}</button>"#,
                esc(&t("calls.message")),
                esc(&t("calls.callBack")),
                f = esc(&fid)
            ))
            .unwrap_or_default()
    )
}

pub fn render() {
    let Some(host) = dom::by_id("view-calls") else { return };
    let filter = FILTER.with(|f| f.borrow().clone());
    let all = call_log::list();
    let list: Vec<&Entry> = all.iter().filter(|e| filter != "missed" || e.dir == "missed" || e.dir == "declined").collect();
    let mut groups: Vec<(String, Vec<&Entry>)> = Vec::new();
    for e in list {
        let b = bucket(e.start);
        match groups.last_mut() {
            Some(g) if g.0 == b => g.1.push(e),
            _ => groups.push((b, vec![e])),
        }
    }
    let mut friends: Vec<(String, state::Friend)> = state::with(|s| s.friends.iter().filter(|(_, f)| !f.name.is_empty() && !f.temporary).map(|(k, f)| (k.clone(), f.clone())).collect());
    friends.sort_by(|a, b| {
        let off = |fid: &str| crate::shell::status::status_of(fid) == "offline";
        off(&a.0).cmp(&off(&b.0)).then_with(|| a.1.name.cmp(&b.1.name))
    });
    let speed = if friends.is_empty() {
        format!(r#"<p class="cal-empty">{}</p>"#, esc(&t("calls.noFriends")))
    } else {
        format!(
            "<ul>{}</ul>",
            friends
                .iter()
                .map(|(fid, f)| {
                    let st = crate::shell::status::status_of(fid);
                    format!(
                        r#"
            <li class="calls-speed-row">
              {}
              <span class="calls-speed-name">{}</span>
              <button type="button" class="ts-icon-btn is-call" data-call-back="{}" title="{}">{PHONE}</button>
            </li>"#,
                        ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 32, status: Some(&st), ..Default::default() }),
                        esc(&f.name),
                        esc(fid),
                        esc(&t("dmh.voiceCall"))
                    )
                })
                .collect::<String>()
        )
    };
    let history = if groups.is_empty() {
        format!(
            r#"
            <div class="calls-empty">
              <span class="calls-empty-ico">{PHONE}</span>
              <strong>{}</strong>
              <p>{}</p>
            </div>"#,
            esc(&t("calls.empty")),
            esc(&t("calls.emptyLead"))
        )
    } else {
        groups.iter().map(|(label, items)| format!(r#"<h3 class="calls-day">{}</h3><ul class="calls-list">{}</ul>"#, esc(label), items.iter().map(|e| entry_html(e)).collect::<String>())).collect()
    };
    host.set_inner_html(&format!(
        r#"
      <header class="view-header calls-header">
        <button class="vh-drawer" type="button" data-shell-drawer title="{}">{DRAWER}</button>
        <div class="vh-title">{PHONE}<span>{}</span></div>
        <div class="calls-filters">
          <button type="button" class="chat-chip {}" data-calls-filter="all">{}</button>
          <button type="button" class="chat-chip {}" data-calls-filter="missed">{}</button>
        </div>
        <div class="vh-actions">{}</div>
      </header>
      <div class="calls-body">
        <aside class="calls-speed">
          <h3>{}</h3>
          {speed}
        </aside>
        <section class="calls-history">{history}</section>
      </div>"#,
        esc(&t("shell.menu")),
        esc(&t("calls.title")),
        if filter == "all" { "active" } else { "" },
        esc(&t("calls.filterAll")),
        if filter == "missed" { "active" } else { "" },
        esc(&t("calls.filterMissed")),
        if all.is_empty() { String::new() } else { format!(r#"<button type="button" class="ts-pill-btn" data-calls-clear>{}</button>"#, esc(&t("calls.clear"))) },
        esc(&t("calls.speedDial"))
    ));
}

pub fn render_badge() {
    let Some(badge) = dom::by_id("rail-calls-badge") else { return };
    let n = if crate::shell::core::current_view() == "calls" { 0 } else { call_log::unseen_missed() };
    dom::set_text(&badge, &if n > 99 { "99+".into() } else { n.to_string() });
    dom::toggle_class(&badge, "hidden", n == 0);
}

pub fn bind() {
    let Some(host) = dom::by_id("view-calls") else { return };
    dom::on_el(&host, "click", |e| {
        if let Some(f) = dom::closest(&e, "[data-calls-filter]") {
            FILTER.with(|x| *x.borrow_mut() = dom::data(&f, "callsFilter").unwrap_or_else(|| "all".into()));
            render();
            return;
        }
        if dom::closest(&e, "[data-calls-clear]").is_some() {
            dom::spawn(async {
                if crate::modals::confirm(&t("calls.clear"), &t("calls.clearConfirm")).await {
                    call_log::clear();
                    render();
                }
            });
            return;
        }
        if let Some(b) = dom::closest(&e, "[data-call-back]") {
            super::direct_call::call(&dom::data(&b, "callBack").unwrap_or_default());
            return;
        }
        if let Some(m) = dom::closest(&e, "[data-call-msg]") {
            crate::dm::open_dm(&dom::data(&m, "callMsg").unwrap_or_default());
        }
    });
    let doc = dom::document();
    dom::on_el(doc.as_ref(), "ts:view", |e| {
        let view = e.dyn_ref::<web_sys::CustomEvent>().and_then(|c| crate::js::get_str(&c.detail(), "view"));
        if view.as_deref() == Some("calls") {
            render();
            call_log::mark_seen();
        }
        render_badge();
    });
    dom::on_el(doc.as_ref(), "ts:calllog", |_| {
        render_badge();
        if crate::shell::core::current_view() == "calls" {
            render();
        }
    });
    dom::on_el(doc.as_ref(), "ts:presence", |_| {
        if crate::shell::core::current_view() == "calls" {
            render();
        }
    });
}
