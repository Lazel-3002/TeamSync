//! Friends page: tabs (online/all/pending/blocked/add), search, pending
//! requests incl. remembered outgoing ones, "Active now" column, badges
//! (port of js/shell-friends.js). The friend rows themselves come from
//! `crate::friends::render_friends`.

use crate::i18n::{t, tv};
use crate::shell::ui::{self, esc, Avatar};
use crate::{dom, state, storage};
use serde_json::{json, Value};
use std::cell::RefCell;

const TAB_KEY: &str = "teamsync_friends_tab";

thread_local! {
    static TAB: RefCell<String> = RefCell::new(storage::get(TAB_KEY).unwrap_or_else(|| "online".into()));
}

fn out_key(fid: &str) -> String {
    format!("teamsync_outgoing_requests_{fid}")
}

fn valid_id(id: &str) -> bool {
    (3..=128).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[derive(Clone)]
struct Out {
    id: String,
    at: f64,
    name: Option<String>,
}

fn outgoing() -> Vec<Out> {
    let fid = state::friend_id();
    if fid.is_empty() {
        return Vec::new();
    }
    let raw: Vec<Value> = storage::get_value(&out_key(&fid)).as_array().cloned().unwrap_or_default();
    let now = dom::now();
    let list: Vec<Out> = raw
        .iter()
        .filter_map(|r| Some(Out { id: r["id"].as_str()?.to_string(), at: r["at"].as_f64().unwrap_or(0.0), name: r["name"].as_str().map(str::to_string) }))
        .collect();
    let pruned: Vec<Out> = list
        .iter()
        .filter(|r| valid_id(&r.id) && !state::with(|s| s.friends.get(&r.id).is_some_and(|f| !f.temporary)) && now - r.at < 30.0 * 24.0 * 3600.0 * 1000.0)
        .cloned()
        .collect();
    if pruned.len() != raw.len() {
        save_outgoing(&pruned);
    }
    pruned
}

fn save_outgoing(list: &[Out]) {
    let fid = state::friend_id();
    if fid.is_empty() {
        return;
    }
    let start = list.len().saturating_sub(100);
    let v: Vec<Value> = list[start..]
        .iter()
        .map(|r| {
            let mut o = json!({ "id": r.id, "at": r.at });
            if let Some(n) = &r.name {
                o["name"] = json!(n);
            }
            o
        })
        .collect();
    storage::set_json(&out_key(&fid), &v);
}

pub fn on_friend_request_sent(id: &str) {
    let mut list: Vec<Out> = outgoing().into_iter().filter(|r| r.id != id).collect();
    list.push(Out { id: id.into(), at: dom::now(), name: None });
    save_outgoing(&list);
    show_add_message(&tv("friends.requestSentTo", &[("id", &id)]), "ok");
    render();
}

pub fn remember_outgoing(id: &str, at: f64, name: Option<&str>) {
    let mut list = outgoing();
    match list.iter_mut().find(|r| r.id == id) {
        Some(f) => {
            let Some(n) = name.filter(|n| f.name.as_deref() != Some(*n)) else { return };
            f.name = Some(n.into());
        }
        None => list.push(Out { id: id.into(), at: if at > 0.0 { at } else { dom::now() }, name: name.map(str::to_string) }),
    }
    save_outgoing(&list);
    render();
}

pub fn drop_outgoing(id: &str) {
    let list: Vec<Out> = outgoing().into_iter().filter(|r| r.id != id).collect();
    save_outgoing(&list);
    render();
}

pub fn outgoing_ids() -> Vec<String> {
    outgoing().into_iter().map(|r| r.id).collect()
}

pub fn was_requested(id: &str) -> bool {
    outgoing().iter().any(|r| r.id == id)
}

fn show_add_message(text: &str, kind: &str) {
    if let Some(el) = dom::by_id("add-friend-msg") {
        dom::set_text(&el, text);
        el.set_class_name(&format!("add-friend-msg {kind}"));
    }
}

pub fn add_friend_error(text: &str) {
    show_add_message(text, "error");
}

pub fn set_tab(next: &str) {
    TAB.with(|t| *t.borrow_mut() = next.to_string());
    storage::set(TAB_KEY, next);
    render();
    if next == "add" {
        dom::set_timeout(30, || dom::focus_id("friend-id-input"));
    }
}

pub fn render() {
    let Some(list) = dom::by_id("friends-list") else { return };
    let tab = TAB.with(|t| t.borrow().clone());
    for b in dom::qsa("#friends-tabs [data-ftab]") {
        dom::toggle_class(&b, "active", dom::data(&b, "ftab").as_deref() == Some(tab.as_str()));
    }
    let list_tab = matches!(tab.as_str(), "online" | "all" | "blocked");
    dom::class_id("friends-pane-list", "hidden", !list_tab);
    dom::class_id("friends-pane-pending", "hidden", tab != "pending");
    dom::class_id("friends-pane-add", "hidden", tab != "add");
    dom::set_attr(&list, "data-filter", if list_tab { &tab } else { "all" });
    let q = dom::input("friends-search").map(|i| i.value().trim().to_lowercase()).unwrap_or_default();
    let mut visible = 0;
    for li in dom::qsa("#friends-list > .friend-item") {
        let name = dom::qs_in(&li, ".friend-name").map(|n| dom::text_of(&n).to_lowercase()).unwrap_or_default();
        let fid = dom::data(&li, "fid").unwrap_or_default().to_lowercase();
        let miss = !q.is_empty() && !name.contains(&q) && !fid.contains(&q);
        dom::toggle_class(&li, "fl-search-miss", miss);
        let flag = |k: &str| dom::data(&li, k).as_deref() == Some("1");
        let passes = !flag("temp")
            && match tab.as_str() {
                "blocked" => flag("muted"),
                "online" => flag("online"),
                _ => true,
            };
        if passes && !miss {
            visible += 1;
        }
    }
    let count_key = match tab.as_str() {
        "online" => "friends.countOnline",
        "blocked" => "friends.countBlocked",
        _ => "friends.countAll",
    };
    dom::set_text_id("friends-count", &tv(count_key, &[("n", &visible)]));
    if let Some(empty) = dom::by_id("friends-empty") {
        let key = if !q.is_empty() {
            "friends.emptySearch"
        } else {
            match tab.as_str() {
                "online" => "friends.emptyOnline",
                "blocked" => "friends.emptyBlocked",
                _ => "friends.emptyAll",
            }
        };
        empty.set_inner_html(&format!(r#"<div class="friends-empty-art">{}</div><p>{}</p>"#, ui::GAMEPAD_SVG, esc(&t(key))));
        dom::toggle_class(&empty, "hidden", visible > 0 || !list_tab);
    }
    render_pending();
    render_active_now();
    render_badges();
}

pub fn after_render() {
    render();
}

const SVG_OK: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.4"><polyline points="20 6 9 17 4 12"/></svg>"#;
const SVG_X: &str = r#"<svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.4"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>"#;

fn render_pending() {
    let Some(host) = dom::by_id("pending-list") else { return };
    let incoming: Vec<(String, String, Option<usize>)> =
        state::with(|s| s.friend_requests.iter().enumerate().map(|(i, r)| (r.id.clone(), r.name.clone(), Some(i))).collect());
    let out: Vec<(String, String, Option<usize>)> = outgoing()
        .into_iter()
        .map(|r| {
            let name = r.name.clone().or_else(|| state::with(|s| s.friends.get(&r.id).map(|f| f.name.clone()))).unwrap_or_else(|| r.id.clone());
            (r.id, name, None)
        })
        .collect();
    let all: Vec<_> = incoming.into_iter().chain(out).collect();
    dom::set_text_id("pending-count", &tv("friends.countPending", &[("n", &all.len())]));
    if all.is_empty() {
        host.set_inner_html(&format!(r#"<li class="friends-empty"><div class="friends-empty-art">{}</div><p>{}</p></li>"#, ui::GAMEPAD_SVG, esc(&t("friends.emptyPending"))));
        return;
    }
    let html: String = all
        .iter()
        .map(|(id, name, idx)| {
            let shown = if name.is_empty() { id } else { name };
            let dir = if idx.is_some() { "in" } else { "out" };
            let accept = idx.map(|i| format!(r#"<button type="button" class="round-act ok" data-accept="{i}" title="{}">{SVG_OK}</button>"#, esc(&t("friends.accept")))).unwrap_or_default();
            let (attr, title) = match idx {
                Some(i) => (format!(r#"data-reject="{i}""#), t("friends.reject")),
                None => (format!(r#"data-cancel="{}""#, esc(id)), t("friends.cancelRequest")),
            };
            format!(
                r#"
      <li class="pending-item" data-dir="{dir}">
        {}
        <div class="pending-copy"><b>{}</b><small>{} · {}</small></div>
        <div class="pending-actions">
          {accept}
          <button type="button" class="round-act danger" {attr} title="{}">{SVG_X}</button>
        </div>
      </li>"#,
                ui::avatar_html(&Avatar { name: shown, seed: Some(id), size: 32, ..Default::default() }),
                esc(shown),
                esc(&t(if idx.is_some() { "friends.incoming" } else { "friends.outgoing" })),
                esc(id),
                esc(&title)
            )
        })
        .collect();
    host.set_inner_html(&html);
}

fn render_active_now() {
    let Some(host) = dom::by_id("active-now-list") else { return };
    let friends: Vec<(String, crate::state::Friend)> = state::with(|s| s.friends.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
    let rows: Vec<(String, crate::state::Friend, Value)> = friends
        .into_iter()
        .filter(|(_, f)| f.online && !f.temporary)
        .filter_map(|(fid, f)| {
            let p = crate::shell::status::presence_of(&fid).unwrap_or(Value::Null);
            let in_room = f.room.as_deref().is_some_and(|r| !r.is_empty());
            (p["act"].is_object() || in_room).then_some((fid, f, p))
        })
        .collect();
    if rows.is_empty() {
        host.set_inner_html(&format!(
            r#"<div class="active-now-empty"><strong>{}</strong><p>{}</p></div>"#,
            esc(&t("friends.activeNowEmpty")),
            esc(&t("friends.activeNowDesc"))
        ));
        return;
    }
    let html: String = rows
        .iter()
        .map(|(fid, f, p)| {
            let act = &p["act"];
            let has_act = act.is_object();
            let st = crate::shell::status::status_of(fid);
            let in_room = f.room.as_deref().is_some_and(|r| !r.is_empty());
            format!(
                r#"
        <div class="an-card" data-fid="{}">
          <div class="an-head">
            {}
            <div class="an-copy"><b>{}</b><small>{}</small></div>
            {}
          </div>
          {}
          {}
        </div>"#,
                esc(fid),
                ui::avatar_html(&Avatar { src: f.avatar.as_deref(), name: &f.name, seed: Some(fid), size: 32, status: Some(&st), ..Default::default() }),
                esc(&f.name),
                if has_act { esc(act["n"].as_str().unwrap_or("")) } else { esc(&t("friends.inVoice")) },
                if has_act { ui::game_art_html(act["sid"].as_i64().unwrap_or(0), None, 32) } else { String::new() },
                if has_act {
                    format!(
                        r#"<div class="an-activity">{}<span>{}</span>{}</div>"#,
                        ui::GAMEPAD_SVG,
                        esc(act["n"].as_str().unwrap_or("")),
                        ui::since_html(act["startLocal"].as_f64().unwrap_or(0.0), "an-time")
                    )
                } else {
                    String::new()
                },
                if in_room { format!(r#"<button type="button" class="an-join" data-join="{}">{}</button>"#, esc(fid), esc(&t("friends.joinRoom"))) } else { String::new() },
            )
        })
        .collect();
    host.set_inner_html(&html);
}

pub fn render_badges() {
    let set = |id: &str, n: usize| {
        if let Some(el) = dom::by_id(id) {
            dom::set_text(&el, &if n > 99 { "99+".into() } else { n.to_string() });
            dom::toggle_class(&el, "hidden", n == 0);
        }
    };
    let pending = state::with(|s| s.friend_requests.len());
    set("side-requests-badge", pending);
    set("ftab-pending-badge", pending);
    set("rail-home-badge", crate::shell::dm::total_unread());
}

pub fn bind() {
    if let Some(tabs) = dom::by_id("friends-tabs") {
        dom::on_el(&tabs, "click", |e| {
            if let Some(b) = dom::closest(&e, "[data-ftab]") {
                set_tab(&dom::data(&b, "ftab").unwrap_or_default());
            }
        });
    }
    if let Some(s) = dom::by_id("friends-search") {
        dom::on_el(&s, "input", |_| render());
    }
    if let Some(pl) = dom::by_id("pending-list") {
        dom::on_el(&pl, "click", |e| {
            if let Some(a) = dom::closest(&e, "[data-accept]") {
                crate::friends::accept_invite(dom::data(&a, "accept").and_then(|v| v.parse().ok()).unwrap_or(0));
            } else if let Some(r) = dom::closest(&e, "[data-reject]") {
                crate::friends::reject_invite(dom::data(&r, "reject").and_then(|v| v.parse().ok()).unwrap_or(0));
            } else if let Some(c) = dom::closest(&e, "[data-cancel]") {
                let id = dom::data(&c, "cancel").unwrap_or_default();
                let list: Vec<Out> = outgoing().into_iter().filter(|r| r.id != id).collect();
                save_outgoing(&list);
                dom::spawn(async move {
                    crate::presence::friend_request_rpc("clear_friend_request", json!({ "p_to": id })).await;
                });
                render();
            }
        });
    }
    if let Some(an) = dom::by_id("active-now-list") {
        dom::on_el(&an, "click", |e| {
            if let Some(j) = dom::closest(&e, "[data-join]") {
                crate::friends::request_join_room(&dom::data(&j, "join").unwrap_or_default());
                return;
            }
            if let Some(card) = dom::closest(&e, "[data-fid]") {
                crate::shell::profile::show_friend(&dom::data(&card, "fid").unwrap_or_default(), ui::Anchor::El(card.into()));
            }
        });
    }
    if let Some(i) = dom::by_id("friend-id-input") {
        dom::on_el(&i, "input", |_| show_add_message("", ""));
        dom::on_el(&i, "keydown", |e| {
            if dom::key_of(&e) == "Enter" {
                dom::click_id("btn-add-friend");
            }
        });
    }
    dom::on_el(dom::document().as_ref(), "ts:presence", |_| render_active_now());
}
