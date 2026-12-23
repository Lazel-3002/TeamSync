//! Name-City: the host picks language/rounds/time; every round has a random
//! letter, answers are locked, duplicates are dropped and the room votes each
//! answer (ties reject). Events are applied locally and broadcast, so every
//! client runs the same state machine (port of renderer.js initNameCityModule).

use crate::{dom, focus, i18n, rtc, state, toast};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::JsCast;

const DATA: &str = include_str!("../../../../resources/localization/namecity.json");

#[derive(Deserialize)]
struct Catalog {
    locale: String,
    name: String,
    letters: Vec<String>,
    categories: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct Data {
    catalogs: IndexMap<String, Catalog>,
    ui: HashMap<String, HashMap<String, String>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Player {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Challenge {
    pub id: String,
    pub category: String,
    pub owner_id: String,
    pub answer: String,
    pub votes: IndexMap<String, bool>,
    pub resolved: bool,
    pub accepted: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Game {
    pub id: String,
    pub host_id: String,
    pub language: String,
    pub rounds: u32,
    pub seconds: u32,
    pub categories: Vec<String>,
    pub round: u32,
    pub letter: String,
    pub phase: String,
    pub deadline_at: f64,
    pub voting_deadline_at: f64,
    pub submissions: IndexMap<String, IndexMap<String, String>>,
    pub challenges: IndexMap<String, Challenge>,
    pub duplicates: IndexMap<String, bool>,
    pub scores: IndexMap<String, i64>,
    pub round_scores: IndexMap<String, i64>,
    pub players: Vec<Player>,
}

#[derive(Default)]
struct Nc {
    game: Option<Game>,
    draft: HashMap<String, String>,
}

thread_local! {
    static D: Data = serde_json::from_str(DATA).expect("namecity.json");
    static NC: RefCell<Nc> = RefCell::new(Nc::default());
}

fn lang() -> String {
    i18n::lang()
}

/// Localised Name-City string with `{name}` placeholders.
pub fn text(key: &str, vars: &[(&str, &dyn std::fmt::Display)]) -> String {
    let l = lang();
    let mut v = D.with(|d| d.ui.get(&l).and_then(|m| m.get(key)).or_else(|| d.ui.get("en").and_then(|m| m.get(key))).cloned()).unwrap_or_else(|| key.to_string());
    for (k, x) in vars {
        v = v.replace(&format!("{{{k}}}"), &x.to_string());
    }
    v
}

fn unit_text(kind: &str, n: u32) -> String {
    let round = kind == "round";
    let pl = |s: &'static str| -> &'static str { if n == 1 { "" } else { s } };
    match lang().as_str() {
        "tr" => if round { format!("{n} tur") } else { format!("{n} saniye") },
        "de" => if round { format!("{n} Runde{}", pl("n")) } else { format!("{n} Sekunde{}", pl("n")) },
        "es" => if round { format!("{n} ronda{}", pl("s")) } else { format!("{n} segundo{}", pl("s")) },
        "fr" => if round { format!("{n} manche{}", pl("s")) } else { format!("{n} seconde{}", pl("s")) },
        "it" => if round { format!("{n} round") } else { format!("{n} second{}", if n == 1 { "o" } else { "i" }) },
        _ => if round { format!("{n} round{}", pl("s")) } else { format!("{n} second{}", pl("s")) },
    }
}

fn with_catalog<R>(language: &str, f: impl FnOnce(&Catalog) -> R) -> R {
    D.with(|d| f(d.catalogs.get(language).or_else(|| d.catalogs.get("tr")).expect("tr catalog")))
}

fn upper(v: &str, language: &str) -> String {
    let t = v.trim();
    if with_catalog(language, |c| c.locale == "tr-TR") {
        t.chars().map(crate::util::tr_upper).collect()
    } else {
        t.to_uppercase()
    }
}

fn norm(v: &str, language: &str) -> String {
    teamsync_core::filter::strip_diacritics(&upper(v, language))
}

fn starts_with_letter(v: &str, letter: &str, language: &str) -> bool {
    upper(v, language).starts_with(&upper(letter, language))
}

fn my_id() -> String {
    state::my_id()
}

fn players(g: &Game) -> Vec<Player> {
    if g.players.is_empty() {
        vec![Player { id: my_id(), name: my_name() }]
    } else {
        g.players.clone()
    }
}

fn my_name() -> String {
    let n = state::my_name();
    if n.is_empty() { "Sen".into() } else { n }
}

fn player_name(pid: &str) -> String {
    if pid == my_id() {
        return my_name();
    }
    state::peer(pid)
        .map(|p| p.borrow().name.clone())
        .filter(|n| !n.is_empty())
        .or_else(|| NC.with(|n| n.borrow().game.as_ref().and_then(|g| g.players.iter().find(|p| p.id == pid).map(|p| p.name.clone()))))
        .unwrap_or_else(|| "Oyuncu".into())
}

fn random_letter(language: &str) -> String {
    with_catalog(language, |c| c.letters[(js_sys::Math::random() * c.letters.len() as f64).floor() as usize % c.letters.len()].clone())
}

fn empty_scores(g: &Game) -> IndexMap<String, i64> {
    players(g).into_iter().map(|p| (p.id, 0)).collect()
}

fn make_challenges(g: &Game, subs: &IndexMap<String, IndexMap<String, String>>) -> (IndexMap<String, Challenge>, IndexMap<String, bool>) {
    let mut challenges = IndexMap::new();
    let mut dups = IndexMap::new();
    for cat in &g.categories {
        let mut seen = std::collections::HashSet::new();
        for p in players(g) {
            let answer = subs.get(&p.id).and_then(|s| s.get(cat)).map(|a| a.trim().to_string()).unwrap_or_default();
            if answer.is_empty() {
                continue;
            }
            if !seen.insert(norm(&answer, &g.language)) {
                dups.insert(format!("{}:{cat}", p.id), true);
                continue;
            }
            let id = format!("{}:{cat}:{}", g.round, p.id);
            challenges.insert(id.clone(), Challenge { id, category: cat.clone(), owner_id: p.id.clone(), answer, ..Default::default() });
        }
    }
    (challenges, dups)
}

fn parse_map<T: serde::de::DeserializeOwned + Default>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_default()
}

fn apply(ev: &Value) {
    let ty = ev["type"].as_str().unwrap_or("");
    let round = ev["round"].as_u64().map(|r| r as u32);
    let changed = NC.with(|nc| {
        let mut nc = nc.borrow_mut();
        if ty == "namecity-start" {
            nc.game = serde_json::from_value(ev["game"].clone()).ok();
            nc.draft.clear();
            return Some(true);
        }
        let g = nc.game.as_mut()?;
        let same_round = round == Some(g.round);
        match ty {
            "namecity-submit" if same_round => {
                let pid = ev["playerId"].as_str().unwrap_or("").to_string();
                g.submissions.insert(pid, parse_map(&ev["answers"]));
            }
            "namecity-reveal" if same_round => {
                g.submissions = parse_map(&ev["submissions"]);
                g.challenges = parse_map(&ev["challenges"]);
                g.duplicates = parse_map(&ev["duplicates"]);
                g.voting_deadline_at = ev["votingDeadlineAt"].as_f64().unwrap_or(0.0);
                g.phase = "review".into();
            }
            "namecity-vote" if same_round => {
                if let Some(c) = ev["challengeId"].as_str().and_then(|id| g.challenges.get_mut(id)).filter(|c| !c.resolved) {
                    c.votes.insert(ev["voterId"].as_str().unwrap_or("").to_string(), ev["accept"].as_bool().unwrap_or(false));
                }
            }
            "namecity-resolve" if same_round => {
                if let Some(c) = ev["challengeId"].as_str().and_then(|id| g.challenges.get_mut(id)) {
                    c.resolved = true;
                    c.accepted = ev["accepted"].as_bool().unwrap_or(false);
                }
            }
            "namecity-round-result" if same_round => {
                g.round_scores = parse_map(&ev["roundScores"]);
                if ev["scores"].is_object() {
                    g.scores = parse_map(&ev["scores"]);
                }
                g.phase = "result".into();
            }
            "namecity-next" => {
                if let Ok(next) = serde_json::from_value(ev["game"].clone()) {
                    nc.game = Some(next);
                }
                nc.draft.clear();
                return Some(false);
            }
            "namecity-finish" => {
                if ev["scores"].is_object() {
                    g.scores = parse_map(&ev["scores"]);
                }
                g.phase = "finished".into();
            }
            _ => {}
        }
        Some(false)
    });
    match changed {
        Some(true) => open(false),
        Some(false) => render(),
        None => {}
    }
}

fn emit(ty: &str, payload: Value) {
    let mut ev = payload;
    ev["type"] = json!(ty);
    apply(&ev);
    rtc::broadcast(ev);
}

fn players_for_start() -> Vec<Player> {
    let me = my_id();
    let mut list = vec![Player { id: me.clone(), name: my_name() }];
    // Lobideyken yalnız lobinin oyuncuları; odadaki diğerleri oyunu bekletmesin.
    if let Some(lobby) = crate::lobbies::active_lobby() {
        for p in lobby["players"].as_array().into_iter().flatten() {
            let Some(pid) = p["id"].as_str().filter(|i| *i != me) else { continue };
            let known = state::peer(pid).map(|p| p.borrow().name.clone()).filter(|n| !n.is_empty());
            let name = known.or_else(|| p["name"].as_str().filter(|n| !n.is_empty()).map(str::to_string)).unwrap_or_else(|| "Oyuncu".into());
            list.push(Player { id: pid.into(), name });
        }
        return list;
    }
    for (pid, p) in state::peers() {
        if pid != me {
            let name = p.borrow().name.clone();
            let short: String = pid.chars().take(4).collect();
            list.push(Player { id: pid, name: if name.is_empty() { format!("Oyuncu {short}") } else { name } });
        }
    }
    list
}

fn start_game() {
    if !state::with(|s| s.is_lobby_host) {
        return;
    }
    let lobby = players_for_start();
    if lobby.len() < 2 {
        toast::info(&format!("{} · {}", text("needPlayers", &[]), text("recommended", &[])));
        update_setup_gate();
        return;
    }
    let language = dom::by_id_as::<web_sys::HtmlSelectElement>("nc-language").map(|s| s.value()).unwrap_or_else(|| "tr".into());
    let selected: Vec<String> = dom::qsa(r#"#namecity-root input[name="nc-category"]:checked"#).iter().map(|i| dom::el_value(i)).collect();
    let num = |id: &str, d: u32| dom::by_id_as::<web_sys::HtmlSelectElement>(id).and_then(|s| s.value().parse::<u32>().ok()).unwrap_or(d);
    let rounds = num("nc-rounds", 3).clamp(1, 10);
    let seconds = num("nc-seconds", 90).clamp(30, 180);
    let categories = if selected.is_empty() { with_catalog(&language, |c| c.categories.iter().take(4).map(|x| x.0.clone()).collect()) } else { selected };
    let mut g = Game {
        id: format!("namecity-game-{}-{}", dom::now() as u64, crate::util::rand_hex(6)),
        host_id: my_id(),
        letter: random_letter(&language),
        language,
        rounds,
        seconds,
        categories,
        round: 1,
        phase: "writing".into(),
        deadline_at: dom::now() + seconds as f64 * 1000.0,
        players: lobby,
        ..Default::default()
    };
    g.scores = empty_scores(&g);
    emit("namecity-start", json!({ "game": g }));
}

fn submit_answers() {
    let Some((round, answers)) = NC.with(|nc| {
        let nc = nc.borrow();
        let g = nc.game.as_ref().filter(|g| g.phase == "writing")?;
        let answers: IndexMap<String, String> = g.categories.iter().map(|c| (c.clone(), nc.draft.get(c).cloned().unwrap_or_default())).collect();
        Some((g.round, answers))
    }) else {
        return;
    };
    emit("namecity-submit", json!({ "round": round, "playerId": my_id(), "answers": answers }));
    if let Some(b) = dom::by_id("nc-submit") {
        let _ = b.toggle_attribute_with_force("disabled", true);
        dom::set_text(&b, &text("locked", &[]));
    }
}

fn game() -> Option<Game> {
    NC.with(|n| n.borrow().game.clone())
}

fn reveal_round() {
    let Some(g) = game().filter(|g| g.phase == "writing" && g.host_id == my_id()) else { return };
    let mut subs = g.submissions.clone();
    for p in players(&g) {
        subs.entry(p.id).or_default();
    }
    let (challenges, dups) = make_challenges(&g, &subs);
    let empty = challenges.is_empty();
    emit("namecity-reveal", json!({ "round": g.round, "submissions": subs, "challenges": challenges, "duplicates": dups, "votingDeadlineAt": dom::now() + 30_000.0 }));
    if empty {
        finish_round();
    }
}

fn all_voted(g: &Game, c: &Challenge) -> bool {
    players(g).iter().all(|p| c.votes.contains_key(&p.id))
}

fn resolve(g: &Game, c: &Challenge) {
    if c.resolved || g.host_id != my_id() {
        return;
    }
    let yes = c.votes.values().filter(|v| **v).count();
    let no = c.votes.len() - yes;
    emit("namecity-resolve", json!({ "round": g.round, "challengeId": c.id, "accepted": yes > no }));
}

fn finish_round() {
    let Some(g) = game().filter(|g| g.host_id == my_id() && g.phase != "result" && g.phase != "finished") else { return };
    let mut round_scores = empty_scores(&g);
    for c in g.challenges.values() {
        if c.resolved && c.accepted && starts_with_letter(&c.answer, &g.letter, &g.language) {
            *round_scores.entry(c.owner_id.clone()).or_default() += 1;
        }
    }
    let mut scores = g.scores.clone();
    for (pid, pts) in &round_scores {
        *scores.entry(pid.clone()).or_default() += pts;
    }
    emit("namecity-round-result", json!({ "round": g.round, "roundScores": round_scores, "scores": scores }));
}

fn next_round() {
    let Some(g) = game().filter(|g| g.host_id == my_id() && g.phase == "result") else { return };
    if g.round >= g.rounds {
        emit("namecity-finish", json!({ "scores": g.scores }));
        return;
    }
    let next = Game {
        round: g.round + 1,
        letter: random_letter(&g.language),
        phase: "writing".into(),
        deadline_at: dom::now() + g.seconds as f64 * 1000.0,
        submissions: IndexMap::new(),
        challenges: IndexMap::new(),
        duplicates: IndexMap::new(),
        round_scores: IndexMap::new(),
        players: players_for_start(),
        ..g
    };
    emit("namecity-next", json!({ "game": next }));
}

fn tick() {
    let Some(g) = game() else {
        update_setup_gate();
        return;
    };
    let me = my_id();
    if g.phase == "writing" {
        let submitted = players(&g).iter().all(|p| g.submissions.contains_key(&p.id));
        if g.host_id == me && (submitted || dom::now() >= g.deadline_at) {
            reveal_round();
        }
        update_timer();
    } else if g.phase == "review" && g.host_id == me {
        let timed_out = dom::now() >= g.voting_deadline_at;
        for c in g.challenges.values() {
            if !c.resolved && (timed_out || all_voted(&g, c)) {
                resolve(&g, c);
            }
        }
        if let Some(g2) = game() {
            if !g2.challenges.is_empty() && g2.challenges.values().all(|c| c.resolved) {
                finish_round();
            }
        }
        update_timer();
    }
}

fn update_timer() {
    let (Some(el), Some(g)) = (dom::by_id("nc-timer-value"), game()) else { return };
    let deadline = if g.phase == "review" { g.voting_deadline_at } else { g.deadline_at };
    dom::set_text(&el, &format!("{}s", ((deadline - dom::now()) / 1000.0).ceil().max(0.0) as i64));
}

fn update_setup_gate() {
    if game().is_some() {
        return;
    }
    let count = players_for_start().len();
    dom::set_text_id("nc-player-count", &count.to_string());
    let Some(b) = dom::by_id("nc-start") else { return };
    let host = state::with(|s| s.is_lobby_host);
    let _ = b.toggle_attribute_with_force("disabled", !(host && count >= 2));
    dom::set_text(&b, &text(if !host { "waiting" } else if count < 2 { "needPlayers" } else { "start" }, &[]));
}

fn esc(s: &str) -> String {
    dom::esc(s)
}

fn header(g: &Game) -> String {
    let cname = with_catalog(&g.language, |c| c.name.to_uppercase());
    format!(
        r#"<header class="namecity-header"><button id="nc-close-top" class="namecity-exit" type="button">{}</button><div><span class="namecity-kicker">KANKORD · {}</span><h2>{}</h2><p>{}</p></div><div class="namecity-players">{}</div></header>"#,
        esc(&text("exit", &[])),
        esc(&cname),
        esc(&text("title", &[])),
        esc(&text("intro", &[])),
        players(g).iter().map(|p| format!(r#"<span class="namecity-player-pill">{}</span>"#, esc(&p.name))).collect::<String>()
    )
}

fn render_setup() -> String {
    let l = lang();
    let current = if D.with(|d| d.catalogs.contains_key(&l)) { l } else { "en".into() };
    let host = state::with(|s| s.is_lobby_host);
    let langs: String = D.with(|d| d.catalogs.iter().map(|(k, c)| format!(r#"<option value="{k}" {}>{}</option>"#, if *k == current { "selected" } else { "" }, esc(&c.name))).collect());
    let cats: String = with_catalog(&current, |c| {
        c.categories.iter().enumerate().map(|(i, (k, label))| format!(r#"<label class="namecity-category"><input type="checkbox" name="nc-category" value="{k}" {}> {}</label>"#, if i < 4 { "checked" } else { "" }, esc(label))).collect()
    });
    let opt = |v: u32, kind: &str, sel: bool| format!(r#"<option value="{v}" {}>{}</option>"#, if sel { "selected" } else { "" }, esc(&unit_text(kind, v)));
    format!(
        r#"<div class="namecity-shell"><header class="namecity-header"><button id="nc-close-top" class="namecity-exit" type="button">{}</button><div><span class="namecity-kicker">{}</span><h2>{}</h2><p>{}</p></div><span class="namecity-chip">{}</span></header><section class="namecity-panel"><div class="namecity-form-grid"><label class="namecity-field">{}<select id="nc-language">{langs}</select></label><label class="namecity-field">{}<select id="nc-rounds">{}{}{}{}</select></label><label class="namecity-field">{}<select id="nc-seconds">{}{}{}</select></label></div><div class="namecity-category-grid">{cats}</div><p class="namecity-player-rule">{}: <strong id="nc-player-count">1</strong> · {} · {}</p><button id="nc-start" class="namecity-primary">{}</button><p class="namecity-muted">{}</p></section></div>"#,
        esc(&text("exit", &[])),
        esc(&text("setupKicker", &[])),
        esc(&text("title", &[])),
        esc(&text("intro", &[])),
        esc(&text(if host { "host" } else { "waiting" }, &[])),
        esc(&text("language", &[])),
        esc(&text("rounds", &[])),
        opt(1, "round", false),
        opt(3, "round", true),
        opt(5, "round", false),
        opt(10, "round", false),
        esc(&text("duration", &[])),
        opt(45, "second", false),
        opt(90, "second", true),
        opt(120, "second", false),
        esc(&text("players", &[])),
        esc(&text("minimum", &[])),
        esc(&text("recommended", &[])),
        esc(&text("start", &[])),
        esc(&text("rule", &[]))
    )
}

fn labels(g: &Game) -> HashMap<String, String> {
    with_catalog(&g.language, |c| c.categories.iter().cloned().collect())
}

fn render_writing(g: &Game) -> String {
    let labels = labels(g);
    let draft = NC.with(|n| n.borrow().draft.clone());
    format!(
        r#"<div class="namecity-shell">{}<section class="namecity-panel"><div class="namecity-roundbar"><div><span class="namecity-kicker">{}</span><div class="namecity-timer">{} <strong id="nc-timer-value">--</strong></div></div><div class="namecity-letter">{}</div></div><div class="namecity-answer-grid">{}</div><div style="display:flex;align-items:center;justify-content:space-between;gap:12px;margin-top:18px"><span class="namecity-muted">{}</span><button id="nc-submit" class="namecity-primary">{}</button></div></section></div>"#,
        header(g),
        esc(&text("round", &[("round", &g.round), ("total", &g.rounds)])),
        esc(&text("timeLeft", &[])),
        esc(&g.letter),
        g.categories
            .iter()
            .map(|c| format!(
                r#"<label>{}<input data-nc-category="{}" maxlength="40" autocomplete="off" value="{}" placeholder="{}"></label>"#,
                esc(labels.get(c).unwrap_or(c)),
                esc(c),
                esc(draft.get(c).map(String::as_str).unwrap_or("")),
                esc(&format!("{} …", g.letter))
            ))
            .collect::<String>(),
        esc(&text("lockHelp", &[])),
        esc(&text("lock", &[]))
    )
}

fn render_review(g: &Game) -> String {
    let labels = labels(g);
    let me = my_id();
    let rows: String = g
        .challenges
        .values()
        .map(|c| {
            let yes = c.votes.values().filter(|v| **v).count();
            let no = c.votes.len() - yes;
            let own = c.votes.get(&me).copied();
            let dis = if c.resolved { "disabled" } else { "" };
            let status = if c.accepted {
                format!(" · {}", text("accepted", &[]))
            } else if c.resolved {
                format!(" · {}", text("rejected", &[]))
            } else {
                String::new()
            };
            format!(
                r#"<div class="namecity-review-row"><div><div class="namecity-review-answer">{}</div><div class="namecity-review-meta">{} · {}</div></div><div class="namecity-review-meta">{}: {yes} · {}: {no}{}</div><div class="namecity-vote-actions"><button class="accept {}" data-nc-vote="yes" data-nc-challenge="{}" {dis}>{}</button><button class="reject {}" data-nc-vote="no" data-nc-challenge="{}" {dis}>{}</button></div></div>"#,
                esc(&c.answer),
                esc(labels.get(&c.category).unwrap_or(&c.category)),
                esc(&player_name(&c.owner_id)),
                esc(&text("accept", &[])),
                esc(&text("reject", &[])),
                esc(&status),
                if own == Some(true) { "selected" } else { "" },
                esc(&c.id),
                esc(&text("accept", &[])),
                if own == Some(false) { "selected" } else { "" },
                esc(&c.id),
                esc(&text("reject", &[]))
            )
        })
        .collect();
    let dups = g.duplicates.len();
    let deadline_text = text("reviewDeadline", &[("seconds", &"\u{0}")]);
    let (pre, post) = deadline_text.split_once("\u{0}s").or_else(|| deadline_text.split_once('\u{0}')).unwrap_or((&deadline_text, ""));
    format!(
        r#"<div class="namecity-shell">{}<section class="namecity-panel"><div class="namecity-roundbar"><div><span class="namecity-kicker">{}</span><h3 style="margin:5px 0">{}</h3><span class="namecity-muted">{}<strong id="nc-timer-value">--</strong>{}</span></div><div class="namecity-letter">{}</div></div>{}<div class="namecity-review-list">{}</div></section></div>"#,
        header(g),
        esc(&text("reviewKicker", &[])),
        esc(&text("reviewTitle", &[])),
        esc(pre),
        esc(post),
        esc(&g.letter),
        if dups > 0 { format!(r#"<p class="namecity-muted">{}</p>"#, esc(&text("duplicate", &[("count", &dups)]))) } else { String::new() },
        if rows.is_empty() { format!(r#"<p class="namecity-muted">{}</p>"#, esc(&text("noAnswers", &[]))) } else { rows }
    )
}

fn render_result(g: &Game, finished: bool) -> String {
    let mut ps = players(g);
    ps.sort_by_key(|p| std::cmp::Reverse(g.scores.get(&p.id).copied().unwrap_or(0)));
    let rows: String = ps
        .iter()
        .enumerate()
        .map(|(i, p)| format!("<tr><td>{}. {}</td><td>+{}</td><td>{}</td></tr>", i + 1, esc(&p.name), g.round_scores.get(&p.id).copied().unwrap_or(0), g.scores.get(&p.id).copied().unwrap_or(0)))
        .collect();
    let next = if !finished && g.host_id == my_id() { format!(r#"<button id="nc-next" class="namecity-primary">{}</button>"#, esc(&text(if g.round >= g.rounds { "showResults" } else { "next" }, &[]))) } else { String::new() };
    format!(
        r#"<div class="namecity-shell">{}<section class="namecity-panel"><span class="namecity-kicker">{}</span><h3>{}</h3><table class="namecity-score-table"><thead><tr><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>{rows}</tbody></table><div style="display:flex;gap:10px;justify-content:flex-end;margin-top:18px"><button id="nc-close" class="namecity-secondary">{}</button>{next}</div></section></div>"#,
        header(g),
        esc(&if finished { text("gameOver", &[]) } else { text("result", &[("round", &g.round)]) }),
        esc(&if finished { text("winner", &[]) } else { text("roundLabel", &[]) }),
        esc(&text("players", &[])),
        esc(&text("roundLabel", &[])),
        esc(&text("totalLabel", &[])),
        esc(&text("exit", &[]))
    )
}

pub fn render() {
    let Some(root) = dom::by_id("namecity-root") else { return };
    let html = match game() {
        None => render_setup(),
        Some(g) if g.phase == "writing" => render_writing(&g),
        Some(g) if g.phase == "review" => render_review(&g),
        Some(g) => render_result(&g, g.phase == "finished"),
    };
    root.set_inner_html(&html);
    if game().is_none() {
        update_setup_gate();
    } else {
        update_timer();
    }
}

pub fn open(announce: bool) {
    super::close_all_cards(false, Some("namecity-card"));
    dom::class_id("activities-modal", "hidden", true);
    focus::open_card_focused("namecity-card");
    render();
    if announce {
        rtc::broadcast(json!({ "type": "activity_change", "activity": "namecity" }));
    }
}

fn close() {
    super::close_all_cards(true, None);
    NC.with(|n| *n.borrow_mut() = Nc::default());
}

/// Süren oyun sonraki lobiye taşınmasın.
pub fn reset() {
    let had = NC.with(|n| std::mem::take(&mut *n.borrow_mut()).game.is_some());
    if had {
        render();
    }
}

/// Geç katılan süren oyunu görsün (eski sürümler de `namecity-start` anlar).
pub fn sync_peer(peer_id: &str) {
    if let Some(g) = game() {
        rtc::broadcast_to(peer_id, json!({ "type": "namecity-start", "game": g }));
    }
}

/// Lobi kuruculuğu bize geçti: turları artık biz ilerletiriz.
pub fn take_host() {
    let me = my_id();
    let changed = NC.with(|n| n.borrow_mut().game.as_mut().is_some_and(|g| std::mem::replace(&mut g.host_id, me.clone()) != me));
    if changed {
        render();
    }
}

pub fn handle_message(msg: &Value) {
    apply(msg);
}

pub fn refresh_locale() {
    for el in dom::qsa("[data-namecity-label]") {
        if let Some(k) = dom::data(&el, "namecityLabel") {
            dom::set_text(&el, &text(&k, &[]));
        }
    }
    if state::with(|s| s.selected_lobby_activity.as_deref() == Some("namecity")) {
        dom::set_text_id("act-lobby-title", &text("lobbies", &[]));
    }
    if dom::by_id("namecity-card").is_some_and(|c| !dom::has_class(&c, "hidden")) {
        render();
    }
}

pub fn init() {
    dom::on_click("act-namecity", |_| open(true));
    if let Some(root) = dom::by_id("namecity-root") {
        dom::on_el(&root, "click", |e| {
            let Some(t) = dom::closest(&e, "button") else { return };
            match t.id().as_str() {
                "nc-close-top" | "nc-close" => close(),
                "nc-start" => start_game(),
                "nc-submit" => submit_answers(),
                "nc-next" => next_round(),
                _ => {
                    let (Some(cid), Some(vote)) = (dom::data(&t, "ncChallenge"), dom::data(&t, "ncVote")) else { return };
                    if let Some(round) = game().map(|g| g.round) {
                        emit("namecity-vote", json!({ "round": round, "challengeId": cid, "voterId": my_id(), "accept": vote == "yes" }));
                    }
                }
            }
        });
        dom::on_el(&root, "input", |e| {
            let Some(i) = dom::event_target_el(&e).and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) else { return };
            if let Some(cat) = dom::data(&i, "ncCategory") {
                NC.with(|n| n.borrow_mut().draft.insert(cat, i.value()));
            }
        });
    }
    dom::set_interval(250, tick);
    render();
}
