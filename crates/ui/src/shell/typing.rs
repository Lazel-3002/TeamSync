//! "X is typing…" indicators with custom verbs (port of js/ui/typing.js).
//! Scopes: `dm:<fid>`, `grp:<gid>`, `srv:<sid>:<cid>`.

use crate::i18n::{t, tv};
use crate::shell::ui::esc;
use crate::{dom, state};
use serde_json::json;
use std::cell::RefCell;
use std::collections::HashMap;

const SEND_EVERY: f64 = 3000.0;
const SHOW_FOR: f64 = 6000.0;

struct Typer {
    name: String,
    verb: String,
    until: f64,
}

thread_local! {
    static TYPERS: RefCell<HashMap<String, Vec<(String, Typer)>>> = RefCell::new(HashMap::new());
    static LAST_SENT: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
    static RENDERERS: RefCell<Vec<(String, std::rc::Rc<dyn Fn()>)>> = const { RefCell::new(Vec::new()) };
}

/// Same rule as the profile verb: CR/LF/<> runs → one space, ≤ 24 chars.
pub fn sanitize_verb(v: &str) -> String {
    let mut out = String::new();
    let mut run = false;
    for c in v.chars() {
        if matches!(c, '\r' | '\n' | '<' | '>') {
            if !run {
                out.push(' ');
            }
            run = true;
        } else {
            out.push(c);
            run = false;
        }
    }
    out.trim().chars().take(24).collect()
}

pub fn my_verb() -> String {
    sanitize_verb(&crate::shell::profile::mine().typing_verb)
}

/// Throttled (3 s) "I'm typing" signal; never while invisible.
pub fn local_activity(scope: &str, send: impl FnOnce(String)) {
    if crate::shell::status::is_invisible() {
        return;
    }
    let now = dom::now();
    let due = LAST_SENT.with(|l| {
        let mut l = l.borrow_mut();
        if now - l.get(scope).copied().unwrap_or(0.0) < SEND_EVERY {
            return false;
        }
        l.insert(scope.to_string(), now);
        true
    });
    if due {
        send(my_verb());
    }
}

pub fn local_sent(scope: &str) {
    LAST_SENT.with(|l| l.borrow_mut().insert(scope.to_string(), 0.0));
}

pub fn remote_typing(scope: &str, fid: &str, name: &str, verb: &str) {
    if fid.is_empty() {
        return;
    }
    let entry = Typer { name: name.chars().take(40).collect::<String>(), verb: sanitize_verb(verb), until: dom::now() + SHOW_FOR };
    let entry = if entry.name.is_empty() { Typer { name: "?".into(), ..entry } } else { entry };
    TYPERS.with(|t| {
        let mut t = t.borrow_mut();
        let list = t.entry(scope.to_string()).or_default();
        list.retain(|(f, _)| f != fid);
        list.push((fid.to_string(), entry));
    });
    render(scope);
}

pub fn remote_stopped(scope: &str, fid: &str) {
    let removed = TYPERS.with(|t| {
        let mut t = t.borrow_mut();
        let Some(list) = t.get_mut(scope) else { return false };
        let before = list.len();
        list.retain(|(f, _)| f != fid);
        before != list.len()
    });
    if removed {
        render(scope);
    }
}

pub fn text(scope: &str) -> String {
    let now = dom::now();
    let list: Vec<(String, String)> =
        TYPERS.with(|t| t.borrow().get(scope).map(|l| l.iter().filter(|(_, v)| v.until > now).map(|(_, v)| (v.name.clone(), v.verb.clone())).collect()).unwrap_or_default());
    if list.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = list.iter().take(3).map(|(n, v)| format!("{n} {}", if v.is_empty() { t("typing.default") } else { v.clone() })).collect();
    let more = if list.len() > 3 { format!(" {}", tv("typing.more", &[("n", &(list.len() - 3))])) } else { String::new() };
    format!("{}{more}…", parts.join(", "))
}

fn render(scope: &str) {
    let fns: Vec<std::rc::Rc<dyn Fn()>> = RENDERERS.with(|r| r.borrow().iter().filter(|(p, _)| scope.starts_with(p.as_str())).map(|(_, f)| f.clone()).collect());
    for f in fns {
        f();
    }
}

pub fn on_render(prefix: &str, f: impl Fn() + 'static) {
    RENDERERS.with(|r| {
        let mut r = r.borrow_mut();
        r.retain(|(p, _)| p != prefix);
        r.push((prefix.to_string(), std::rc::Rc::new(f)));
    });
}

pub fn line_html(text: &str) -> String {
    if text.is_empty() {
        String::new()
    } else {
        format!(r#"<span class="typing-dots"><i></i><i></i><i></i></span><span>{}</span>"#, esc(text))
    }
}

fn send_dm_typing(fid: &str) {
    let fid = fid.to_string();
    local_activity(&format!("dm:{fid}"), |verb| {
        if let Some(c) = state::global_mqtt().filter(|c| c.connected()) {
            let (me, name) = state::with(|s| (s.friend_id.clone(), s.my_name.clone()));
            c.publish(
                &format!("teamsync/user/{fid}/events"),
                &json!({ "type": "dm_typing", "fromId": me, "name": name, "tv": verb }).to_string(),
                crate::mqtt::PubOpts::default(),
            );
        }
    });
}

pub fn on_dm_typing_event(data: &serde_json::Value) {
    let Some(fid) = data["fromId"].as_str() else { return };
    let Some(f) = state::with(|s| s.friends.get(fid).cloned()) else { return };
    if f.is_muted {
        return;
    }
    let name = if f.name.is_empty() { data["name"].as_str().unwrap_or("").to_string() } else { f.name };
    remote_typing(&format!("dm:{fid}"), fid, &name, data["tv"].as_str().unwrap_or(""));
}

pub fn init() {
    dom::set_interval(1000, || {
        let now = dom::now();
        let changed: Vec<String> = TYPERS.with(|t| {
            let mut t = t.borrow_mut();
            let mut out = Vec::new();
            for (scope, list) in t.iter_mut() {
                let before = list.len();
                list.retain(|(_, v)| v.until > now);
                if list.len() != before {
                    out.push(scope.clone());
                }
            }
            out
        });
        for s in changed {
            render(&s);
        }
    });
    let Some(input) = dom::input("dm-input") else { return };
    let i2 = input.clone();
    dom::on_el(&input, "input", move |_| {
        if let Some(fid) = state::with(|s| s.active_dm.clone()) {
            if !i2.value().trim().is_empty() {
                send_dm_typing(&fid);
            }
        }
    });
    let line = dom::create("div");
    line.set_id("dm-typing");
    line.set_class_name("typing-line");
    dom::set_attr(&line, "data-i18n-ignore", "");
    dom::set_attr(&line, "aria-live", "polite");
    if let Some(host) = dom::by_id("dm-main-host") {
        let _ = host.append_child(&line);
    }
    on_render("dm:", move || {
        let txt = state::with(|s| s.active_dm.clone()).map(|f| text(&format!("dm:{f}"))).unwrap_or_default();
        line.set_inner_html(&line_html(&txt));
    });
    dom::on_el(dom::document().as_ref(), "ts:view", |_| render("dm:"));
}
