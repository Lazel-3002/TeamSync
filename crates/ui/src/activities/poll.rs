//! Quick poll: builder with live preview, voting with optional vote change,
//! donut + leader summary, host end/new (port of the poll part of
//! js/lucky-wheel.js). Late joiners receive the full state in one packet.

use crate::{dom, rtc, state};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, HtmlInputElement};

const MAX_OPTIONS: usize = 6;
const COLORS: [&str; 6] = ["#8b5cf6", "#ec4899", "#14b8a6", "#f59e0b", "#3b82f6", "#f97316"];
const REMOVE_SVG: &str = r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="m7 7 10 10M17 7 7 17"></path></svg>"#;

struct Poll {
    id: String,
    question: String,
    options: Vec<String>,
    allow_change: bool,
    voters: IndexMap<String, usize>,
    legacy_votes: Vec<u32>,
    ended: bool,
    is_host: bool,
}

thread_local! {
    static P: RefCell<Option<Poll>> = const { RefCell::new(None) };
}

fn el(id: &str) -> Option<HtmlElement> {
    dom::by_id(id)
}

fn letter(i: usize) -> char {
    (b'A' + i as u8) as char
}

pub fn sanitize(v: &str, max: usize) -> String {
    v.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

fn local_voter() -> String {
    let id = state::my_id();
    if id.is_empty() { "local-poll-voter".into() } else { id }
}

/// The full poll state for a late joiner.
pub fn sync_payload() -> Option<Value> {
    P.with(|p| {
        p.borrow().as_ref().map(|p| {
            json!({
                "type": "poll_start", "id": p.id, "question": p.question, "q": p.question,
                "options": p.options, "opts": p.options, "allowChange": p.allow_change,
                "voters": p.voters, "ended": p.ended
            })
        })
    })
}

fn editor_rows() -> Vec<HtmlElement> {
    el("poll-options-editor").map(|e| dom::qsa_in(&e, ".poll-option-editor")).unwrap_or_default()
}

fn row_input(row: &HtmlElement) -> Option<HtmlInputElement> {
    dom::qs_in(row, "input").map(|i| i.unchecked_into())
}

fn editor_options() -> Vec<String> {
    editor_rows().iter().filter_map(row_input).map(|i| sanitize(&i.value(), 56)).filter(|s| !s.is_empty()).collect()
}

fn make_option_editor(value: &str) -> HtmlElement {
    let row = dom::create_with("label", "poll-option-editor", "");
    let _ = row.append_child(&dom::create("i"));
    let input: HtmlInputElement = dom::create("input").unchecked_into();
    input.set_type("text");
    input.set_max_length(56);
    input.set_autocomplete("off");
    input.set_value(&sanitize(value, 56));
    let _ = row.append_child(&input);
    let rm = dom::create_with("button", "poll-remove-option", REMOVE_SVG);
    dom::set_attr(&rm, "type", "button");
    let _ = row.append_child(&rm);
    row
}

fn reindex_editors() {
    let rows = editor_rows();
    let n = rows.len();
    for (i, row) in rows.iter().enumerate() {
        let l = letter(i);
        if let Some(input) = row_input(row) {
            input.set_id(&format!("poll-opt{}", i + 1));
            input.set_placeholder(&if i < 2 { format!("{}. zorunlu seçenek", i + 1) } else { format!("{}. seçenek (isteğe bağlı)", i + 1) });
            dom::set_attr(row, "for", &input.id());
        }
        if let Some(lt) = dom::qs_in(row, "i") {
            dom::set_text(&lt, &l.to_string());
            dom::set_style(&lt, "--poll-color", COLORS[i]);
        }
        if let Some(rm) = dom::qs_in(row, "button") {
            let _ = rm.toggle_attribute_with_force("disabled", n <= 2);
            dom::set_attr(&rm, "aria-label", &format!("{l} seçeneğini kaldır"));
        }
    }
    dom::set_text_id("poll-option-count", &format!("{n} / {MAX_OPTIONS}"));
    if let Some(a) = el("poll-add-option") {
        let _ = a.toggle_attribute_with_force("disabled", n >= MAX_OPTIONS);
    }
}

fn render_preview() {
    let question = sanitize(&dom::value("poll-q"), 120);
    let options = editor_options();
    if let Some(pq) = el("poll-preview-question") {
        let _ = pq.toggle_attribute_with_force("data-i18n-ignore", !question.is_empty());
        dom::set_text(&pq, if question.is_empty() { "Sence en iyi seçenek hangisi?" } else { &question });
    }
    dom::set_text_id("poll-preview-state", &if question.is_empty() { "Sorunu yazmaya başla".into() } else { format!("{} seçenekli anket", options.len().max(2)) });
    if let Some(host) = el("poll-preview-options") {
        let shown: Vec<String> = if options.is_empty() { vec!["İlk seçenek".into(), "İkinci seçenek".into()] } else { options.clone() };
        host.set_inner_html(
            &shown
                .iter()
                .take(4)
                .enumerate()
                .map(|(i, o)| format!(r#"<div><i style="--poll-color:{}">{}</i><span{}>{}</span></div>"#, COLORS[i], letter(i), if options.is_empty() { "" } else { r#" data-i18n-ignore="true""# }, dom::esc(o)))
                .collect::<String>(),
        );
    }
}

fn validate(show_error: bool) -> Option<(String, Vec<String>)> {
    let question = sanitize(&dom::value("poll-q"), 120);
    let options = editor_options();
    let unique: std::collections::HashSet<String> = options.iter().map(|o| o.to_lowercase()).collect();
    let msg = if question.is_empty() {
        "Anket sorusunu yazmalısın."
    } else if options.len() < 2 {
        "En az iki dolu seçenek gerekli."
    } else if unique.len() != options.len() {
        "Seçeneklerin birbirinden farklı olmalı."
    } else {
        ""
    };
    if let Some(c) = el("poll-create") {
        let _ = c.toggle_attribute_with_force("disabled", !msg.is_empty());
    }
    dom::set_text_id("poll-setup-error", if show_error { msg } else { "" });
    msg.is_empty().then_some((question, options))
}

fn refresh_editor() {
    reindex_editors();
    dom::set_text_id("poll-question-count", &format!("{} / 120", dom::value("poll-q").encode_utf16().count()));
    render_preview();
    validate(false);
}

fn replace_editor_options(options: &[String]) {
    let Some(ed) = el("poll-options-editor") else { return };
    ed.set_inner_html("");
    let mut norm: Vec<String> = options.iter().map(|o| sanitize(o, 56)).filter(|o| !o.is_empty()).take(MAX_OPTIONS).collect();
    while norm.len() < 2 {
        norm.push(String::new());
    }
    for o in norm {
        let _ = ed.append_child(&make_option_editor(&o));
    }
    refresh_editor();
}

fn counts(p: &Poll) -> Vec<u32> {
    let mut c = p.legacy_votes.clone();
    for &i in p.voters.values() {
        if i < c.len() {
            c[i] += 1;
        }
    }
    c
}

pub fn sync_host_controls() {
    let (can, ended) = P.with(|p| p.borrow().as_ref().map(|p| (p.is_host, p.ended)).unwrap_or((false, false)));
    let can = can && !state::with(|s| s.spectating);
    dom::class_id("poll-end", "hidden", !can || ended);
    dom::class_id("poll-new", "hidden", !can || !ended);
}

fn render() {
    let me = local_voter();
    let Some(html) = P.with(|p| {
        let p = p.borrow();
        let p = p.as_ref()?;
        let c = counts(p);
        let total: u32 = c.iter().sum();
        let my = p.voters.get(&me).copied();
        if let Some(q) = el("poll-view-q") {
            dom::set_attr(&q, "data-i18n-ignore", "true");
            dom::set_text(&q, &p.question);
        }
        dom::set_text_id("poll-total-votes", &format!("{total} oy"));
        dom::set_text_id("poll-donut-total", &total.to_string());
        dom::set_text_id("poll-participation", &if total > 0 { format!("{total} katılımcı") } else { "Henüz oy yok".into() });
        if let Some(b) = el("poll-live-badge") {
            dom::toggle_class(&b, "is-ended", p.ended);
            if let Some(last) = b.last_child() {
                last.set_text_content(Some(if p.ended { " OYLAMA BİTTİ" } else { " OYLAMA AÇIK" }));
            }
        }
        dom::class_id("poll-finished-banner", "hidden", !p.ended);
        dom::set_text_id(
            "poll-vote-hint",
            if p.ended {
                "Kesin sonuçlar"
            } else if my.is_none() {
                "Bir seçeneğe dokunarak oy ver"
            } else if p.allow_change {
                "Oyunu değiştirebilirsin"
            } else {
                "Oyun kaydedildi"
            },
        );
        dom::set_text_id(
            "poll-change-note",
            if p.ended {
                "Bu anketin kesin sonuçları gösteriliyor."
            } else if p.allow_change {
                "Oyunu sonuçlanana kadar değiştirebilirsin."
            } else {
                "Her katılımcının tek oy hakkı var."
            },
        );
        let disabled = p.ended || (!p.allow_change && my.is_some());
        let check = crate::shell::ui::icon_stroke("check", 12, 3.0);
        let opts: String = p
            .options
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let n = c.get(i).copied().unwrap_or(0);
                let pct = if total > 0 { (n as f64 / total as f64 * 100.0).round() as u32 } else { 0 };
                let mine = my == Some(i);
                format!(
                    r#"<button type="button" class="poll-opt{}" data-poll-choice="{i}" style="--poll-option-color:{};--poll-percent:{pct}%" role="radio" aria-checked="{mine}"{}><span class="poll-bar"></span><span class="poll-opt-letter">{}</span><span class="poll-opt-copy"><strong data-i18n-ignore="true">{}</strong><small>{}</small></span><span class="poll-opt-metric"><strong>{pct}</strong><span>%</span><span class="poll-check">{check}</span></span></button>"#,
                    if mine { " voted" } else { "" },
                    COLORS[i],
                    if disabled { " disabled" } else { "" },
                    letter(i),
                    dom::esc(o),
                    if mine { "Senin oyun".to_string() } else { format!("{n} oy") }
                )
            })
            .collect();
        let (donut, icon, icon_bg, leader, single) = if total == 0 {
            ("conic-gradient(#302b3b 0 100%)".to_string(), "–".to_string(), "#302a3c".to_string(), "Sonuç bekleniyor".to_string(), false)
        } else {
            let mut cursor = 0.0;
            let segs: Vec<String> = c
                .iter()
                .enumerate()
                .map(|(i, &n)| {
                    let start = cursor;
                    cursor += n as f64 / total as f64 * 100.0;
                    format!("{} {start}% {cursor}%", COLORS[i])
                })
                .collect();
            let high = c.iter().copied().max().unwrap_or(0);
            let leaders: Vec<usize> = c.iter().enumerate().filter(|(_, &n)| n == high).map(|(i, _)| i).collect();
            let first = leaders[0];
            if leaders.len() > 1 {
                (format!("conic-gradient({})", segs.join(", ")), "=".into(), "#51485e".into(), format!("{} seçenek berabere", leaders.len()), false)
            } else {
                (format!("conic-gradient({})", segs.join(", ")), letter(first).to_string(), COLORS[first].to_string(), p.options[first].clone(), true)
            }
        };
        if let Some(d) = el("poll-donut") {
            dom::set_style(&d, "background", &donut);
        }
        if let Some(li) = el("poll-leader-icon") {
            dom::set_text(&li, &icon);
            dom::set_style(&li, "background", &icon_bg);
        }
        if let Some(lt) = el("poll-leader-text") {
            let _ = lt.toggle_attribute_with_force("data-i18n-ignore", single);
            dom::set_text(&lt, &leader);
        }
        Some(opts)
    }) else {
        return;
    };
    dom::set_html_id("poll-opts-container", &html);
    sync_host_controls();
}

fn handle_start(d: &Value, is_host: bool) {
    let question = sanitize(d["question"].as_str().or(d["q"].as_str()).unwrap_or(""), 120);
    let raw = if d["options"].is_array() { &d["options"] } else { &d["opts"] };
    let options: Vec<String> = raw.as_array().map(|a| a.iter().map(|o| sanitize(&value_text(o), 56)).filter(|o| !o.is_empty()).take(MAX_OPTIONS).collect()).unwrap_or_default();
    if question.is_empty() || options.len() < 2 {
        return;
    }
    let mut voters = IndexMap::new();
    if let Some(v) = d["voters"].as_object() {
        for (k, c) in v {
            if let Some(i) = choice(c).filter(|i| *i < options.len()) {
                voters.insert(k.clone(), i);
            }
        }
    }
    let n = options.len();
    P.with(|p| {
        *p.borrow_mut() = Some(Poll {
            id: d["id"].as_str().map(str::to_string).unwrap_or_else(|| format!("poll-{}", dom::now() as u64)),
            question,
            options,
            allow_change: d["allowChange"] != json!(false),
            voters,
            legacy_votes: vec![0; n],
            ended: d["ended"].as_bool().unwrap_or(false),
            is_host,
        })
    });
    dom::class_id("poll-setup", "hidden", true);
    dom::class_id("poll-view", "hidden", false);
    render();
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        o => o.to_string(),
    }
}

/// JS `Number(x)` + `Number.isInteger` for a choice index.
fn choice(v: &Value) -> Option<usize> {
    let n = match v {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (n.fract() == 0.0 && n >= 0.0).then_some(n as usize)
}

fn apply_vote(d: &Value) {
    let changed = P.with(|p| {
        let mut p = p.borrow_mut();
        let Some(p) = p.as_mut().filter(|p| !p.ended && d["pollId"].as_str() == Some(p.id.as_str())) else { return false };
        let idx = match &d["choiceIndex"] {
            Value::Number(n) if n.as_f64().is_some_and(|f| f.fract() == 0.0) => n.as_f64().map(|f| f as i64).unwrap_or(-1),
            _ => d["opt"].as_str().and_then(|o| p.options.iter().position(|x| x == o)).map(|i| i as i64).unwrap_or(-1),
        };
        if idx < 0 || idx as usize >= p.options.len() {
            return false;
        }
        let idx = idx as usize;
        match d["voterId"].as_str().filter(|v| !v.is_empty()) {
            Some(voter) => {
                if !p.allow_change && p.voters.contains_key(voter) {
                    return false;
                }
                p.voters.insert(voter.to_string(), idx);
            }
            None => {
                p.legacy_votes[idx] += 1;
                if let Some(old) = d["old"].as_str().and_then(|o| p.options.iter().position(|x| x == o)) {
                    if p.legacy_votes[old] > 0 {
                        p.legacy_votes[old] -= 1;
                    }
                }
            }
        }
        true
    });
    if changed {
        render();
    }
}

fn cast_vote(i: usize) {
    let voter = local_voter();
    let Some(payload) = P.with(|p| {
        let p = p.borrow();
        let p = p.as_ref().filter(|p| !p.ended)?;
        let prev = p.voters.get(&voter).copied();
        if (!p.allow_change && prev.is_some()) || prev == Some(i) {
            return None;
        }
        Some(json!({
            "type": "poll_vote", "pollId": p.id, "voterId": voter, "choiceIndex": i,
            "opt": p.options.get(i), "old": prev.and_then(|x| p.options.get(x))
        }))
    }) else {
        return;
    };
    apply_vote(&payload);
    rtc::broadcast(payload);
}

fn handle_end(d: &Value) {
    let ok = P.with(|p| {
        let mut p = p.borrow_mut();
        let Some(p) = p.as_mut() else { return false };
        if d["pollId"].as_str().is_some_and(|id| id != p.id) {
            return false;
        }
        if let Some(v) = d["voters"].as_object() {
            for (k, c) in v {
                if let Some(i) = choice(c).filter(|i| *i < p.options.len()) {
                    p.voters.insert(k.clone(), i);
                }
            }
        }
        p.ended = true;
        true
    });
    if ok {
        render();
    }
}

/// Lobi kuruculuğu devralınınca anketi bitirme/yenileme düğmeleri de gelsin.
pub fn take_over() {
    let ok = P.with(|p| p.borrow_mut().as_mut().map(|p| p.is_host = true).is_some());
    if ok {
        sync_host_controls();
    }
}

pub fn reset(clear_builder: bool) {
    P.with(|p| *p.borrow_mut() = None);
    dom::class_id("poll-view", "hidden", true);
    dom::class_id("poll-setup", "hidden", false);
    if clear_builder {
        dom::set_value("poll-q", "");
        replace_editor_options(&[String::new(), String::new(), String::new(), String::new()]);
        dom::set_checked("poll-allow-change", true);
    }
    dom::set_text_id("poll-setup-error", "");
    refresh_editor();
}

pub fn handle_message(ty: &str, d: &Value) {
    match ty {
        "poll_start" => handle_start(d, false),
        "poll_vote" => apply_vote(d),
        "poll_end" => handle_end(d),
        "poll_reset" => reset(true),
        _ => {}
    }
}

pub fn init() {
    if let Some(ed) = el("poll-options-editor") {
        dom::on_el(&ed, "input", |_| refresh_editor());
        dom::on_el(&ed, "click", |e| {
            let Some(rm) = dom::closest(&e, ".poll-remove-option") else { return };
            e.prevent_default();
            if editor_rows().len() <= 2 {
                return;
            }
            if let Some(row) = dom::closest_el(&rm, ".poll-option-editor") {
                row.remove();
            }
            refresh_editor();
        });
    }
    dom::on_id("poll-q", "input", |_| refresh_editor());
    dom::on_id("poll-q", "keydown", |e| {
        if dom::key_of(&e) == "Enter" {
            e.prevent_default();
            if let Some(i) = editor_rows().first().and_then(row_input) {
                let _ = i.focus();
            }
        }
    });
    dom::on_click("poll-add-option", |_| {
        if editor_rows().len() >= MAX_OPTIONS {
            return;
        }
        let row = make_option_editor("");
        if let Some(ed) = el("poll-options-editor") {
            let _ = ed.append_child(&row);
        }
        refresh_editor();
        if let Some(i) = row_input(&row) {
            let _ = i.focus();
        }
    });
    for b in dom::qsa(".poll-template") {
        let b2 = b.clone();
        dom::on_el(&b, "click", move |_| {
            dom::set_value("poll-q", &sanitize(&dom::data(&b2, "question").unwrap_or_default(), 120));
            let opts: Vec<String> = dom::data(&b2, "options").unwrap_or_default().split('|').map(str::to_string).collect();
            replace_editor_options(&opts);
            if let Some(q) = dom::by_id_as::<web_sys::HtmlTextAreaElement>("poll-q") {
                let _ = q.focus();
                let n = q.value().encode_utf16().count() as u32;
                let _ = q.set_selection_range(n, n);
            } else if let Some(q) = dom::input("poll-q") {
                let _ = q.focus();
                let n = q.value().encode_utf16().count() as u32;
                let _ = q.set_selection_range(n, n);
            }
        });
    }
    if let Some(c) = el("poll-opts-container") {
        dom::on_el(&c, "click", |e| {
            if let Some(b) = dom::closest(&e, "[data-poll-choice]") {
                if let Some(i) = dom::data(&b, "pollChoice").and_then(|v| v.parse().ok()) {
                    cast_vote(i);
                }
            }
        });
    }
    dom::on_click("poll-create", |_| {
        let Some((q, opts)) = validate(true) else { return };
        let payload = json!({
            "type": "poll_start",
            "id": format!("poll-{}-{}", dom::now() as u64, crate::util::rand_hex(5)),
            "question": q, "q": q, "options": opts, "opts": opts,
            "allowChange": dom::checked("poll-allow-change"),
            "hostId": state::my_id()
        });
        rtc::broadcast(payload.clone());
        handle_start(&payload, true);
    });
    dom::on_click("poll-end", |_| {
        let Some(payload) = P.with(|p| p.borrow().as_ref().filter(|p| !p.ended && p.is_host).map(|p| json!({ "type": "poll_end", "pollId": p.id, "voters": p.voters }))) else { return };
        rtc::broadcast(payload.clone());
        handle_end(&payload);
        crate::lobbies::mark_waiting();
    });
    dom::on_click("poll-new", |_| {
        let Some(id) = P.with(|p| p.borrow().as_ref().filter(|p| p.is_host).map(|p| p.id.clone())) else { return };
        rtc::broadcast(json!({ "type": "poll_reset", "pollId": id }));
        reset(true);
        crate::lobbies::mark_waiting();
    });
    refresh_editor();
}
