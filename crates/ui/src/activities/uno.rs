//! UNO, host-authoritative: the host keeps deck, hands and turn order; others
//! know only their own hand and the public state. Moves are requests to the
//! host, which validates, updates, broadcasts the public state and sends each
//! changed hand privately. House rules: stacking (+2/+4) and blocking (skip
//! cancels a pending penalty); a playable drawn card offers Play / Keep.
//! Bots play on the host (port of js/uno.js).

use crate::shell::ui::{icon, icon_stroke};
use crate::{dom, focus, rtc, state, toast};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use web_sys::{Element, HtmlElement};

const COLORS: [&str; 4] = ["red", "yellow", "green", "blue"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Card {
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default, deserialize_with = "de_value")]
    pub value: String,
    #[serde(rename = "_r", default, skip_serializing_if = "Option::is_none")]
    pub r: Option<f64>,
    #[serde(rename = "_dx", default, skip_serializing_if = "Option::is_none")]
    pub dx: Option<f64>,
    #[serde(rename = "_dy", default, skip_serializing_if = "Option::is_none")]
    pub dy: Option<f64>,
    #[serde(rename = "_tint", default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<String>,
}

fn de_value<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    })
}

impl Card {
    fn new(color: Option<&str>, value: &str) -> Card {
        Card { color: color.map(str::to_string), value: value.into(), ..Default::default() }
    }
    fn same(&self, o: &Card) -> bool {
        self.color == o.color && self.value == o.value
    }
    fn plain(&self) -> Card {
        Card::new(if is_wild(self) { None } else { self.color.as_deref() }, &self.value)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rules {
    #[serde(default)]
    pub stack: bool,
    #[serde(default)]
    pub block: bool,
    #[serde(default = "seven")]
    pub start_cards: u32,
}

fn seven() -> u32 {
    7
}

impl Default for Rules {
    fn default() -> Self {
        Rules { stack: false, block: false, start_cards: 7 }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Player {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub count: u32,
    #[serde(skip)]
    pub is_bot: bool,
}

struct Uno {
    host: Option<String>,
    started: bool,
    joined: bool,
    max_players: usize,
    bot_timer: i32,
    players: Vec<Player>,
    hand: Vec<Card>,
    turn_id: Option<String>,
    turn_index: usize,
    dir: i32,
    color: Option<String>,
    top: Option<Card>,
    pile: Vec<Card>,
    play_seq: u64,
    action_seq: u64,
    events: Vec<Event>,
    rules: Rules,
    pending_count: u32,
    pending_kind: Option<String>,
    await_id: Option<String>,
    await_card: Option<Card>,
    deck: Vec<Card>,
    discard: Vec<Card>,
    hands: HashMap<String, Vec<Card>>,
    winner_id: Option<String>,
    // animation bookkeeping
    prev_hand_len: usize,
    last_seq: Option<u64>,
    last_action_seq: u64,
    last_dir: i32,
    celebrated: Option<Option<String>>,
}

impl Default for Uno {
    fn default() -> Self {
        Uno {
            host: None,
            started: false,
            joined: false,
            max_players: 4,
            bot_timer: 0,
            players: Vec::new(),
            hand: Vec::new(),
            turn_id: None,
            turn_index: 0,
            dir: 1,
            color: None,
            top: None,
            pile: Vec::new(),
            play_seq: 0,
            action_seq: 0,
            events: Vec::new(),
            rules: Rules::default(),
            pending_count: 0,
            pending_kind: None,
            await_id: None,
            await_card: None,
            deck: Vec::new(),
            discard: Vec::new(),
            hands: HashMap::new(),
            winner_id: None,
            prev_hand_len: 0,
            last_seq: None,
            last_action_seq: 0,
            last_dir: 0,
            celebrated: None,
        }
    }
}

thread_local! {
    static U: RefCell<Uno> = RefCell::new(Uno::default());
}

fn u<R>(f: impl FnOnce(&mut Uno) -> R) -> R {
    U.with(|x| f(&mut x.borrow_mut()))
}

fn me() -> String {
    state::my_id()
}

fn is_wild(c: &Card) -> bool {
    c.value == "wild" || c.value == "wild4"
}

fn label(c: &Card) -> String {
    match c.value.as_str() {
        "skip" => "⊘".into(),
        "reverse" => "⇄".into(),
        "draw2" => "+2".into(),
        "wild" => "★".into(),
        "wild4" => "+4".into(),
        // Only 0-9: the value lands in innerHTML and comes from the network.
        v if v.len() == 1 && v.as_bytes()[0].is_ascii_digit() => v.into(),
        _ => "?".into(),
    }
}

fn face_html(c: &Card) -> String {
    let v = label(c);
    if is_wild(c) {
        return format!(r#"<span class="u-val">{v}</span>"#);
    }
    format!(r#"<span class="u-oval"></span><span class="u-val">{v}</span><span class="u-corner tl">{v}</span><span class="u-corner br">{v}</span>"#)
}

fn initial(name: &str) -> String {
    name.trim().chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

fn rand_below(n: usize) -> usize {
    ((js_sys::Math::random() * n as f64).floor() as usize).min(n.saturating_sub(1))
}

fn is_host() -> bool {
    u(|s| s.host.as_deref() == Some(me().as_str()))
}

fn name_of(id: &str) -> String {
    u(|s| s.players.iter().find(|p| p.id == id).map(|p| p.name.clone())).unwrap_or_else(|| "?".into())
}

fn actor_el(id: &str) -> Option<HtmlElement> {
    if id == me() {
        return dom::by_id("uno-hand");
    }
    dom::qs(&format!(r#".u-opp[data-pid="{}"]"#, crate::util::css_escape(id)))
}

/// A temporary "flying card" between two elements (viewport coordinates).
fn fly_between(from: Option<&Element>, to: Option<&Element>, face: &str, cls: &str, rot: f64, dx: f64, dy: f64) {
    let (Some(from), Some(to)) = (from, to) else { return };
    let (a, b) = (dom::rect(from), dom::rect(to));
    if (a.width() == 0.0 && a.height() == 0.0) || (b.width() == 0.0 && b.height() == 0.0) {
        return;
    }
    let (sx, sy) = (a.left() + a.width() / 2.0, a.top() + a.height() / 2.0);
    let (ex, ey) = (b.left() + b.width() / 2.0 + dx, b.top() + b.height() / 2.0 + dy);
    let fly = dom::create_with("div", &format!("u-card u-fly {cls}"), face);
    dom::set_style(&fly, "left", &format!("{sx}px"));
    dom::set_style(&fly, "top", &format!("{sy}px"));
    dom::set_style(&fly, "transform", &format!("translate(-50%,-50%) rotate({}deg)", -rot * 0.4));
    // In fullscreen focus only the fullscreen element is painted.
    let parent: Element = dom::document().fullscreen_element().unwrap_or_else(|| dom::body().into());
    let _ = parent.append_child(&fly);
    let f2 = fly.clone();
    dom::raf(move || dom::set_style(&f2, "transform", &format!("translate(-50%,-50%) translate({}px,{}px) rotate({rot}deg)", ex - sx, ey - sy)));
    dom::set_timeout(520, move || fly.remove());
}

fn make_deck() -> Vec<Card> {
    let mut d = Vec::new();
    for c in COLORS {
        d.push(Card::new(Some(c), "0"));
        for v in 1..=9 {
            d.push(Card::new(Some(c), &v.to_string()));
            d.push(Card::new(Some(c), &v.to_string()));
        }
        for a in ["skip", "reverse", "draw2"] {
            d.push(Card::new(Some(c), a));
            d.push(Card::new(Some(c), a));
        }
    }
    for _ in 0..4 {
        d.push(Card::new(None, "wild"));
        d.push(Card::new(None, "wild4"));
    }
    d
}

fn shuffle(v: &mut [Card]) {
    for i in (1..v.len()).rev() {
        let j = rand_below(i + 1);
        v.swap(i, j);
    }
}

/// A fixed random tilt so the discard pile looks scattered but stable.
fn stamp(c: &mut Card) {
    let sign = if js_sys::Math::random() < 0.5 { -1.0 } else { 1.0 };
    c.r = Some(sign * (10.0 + (js_sys::Math::random() * 12.0).round()));
    c.dx = Some((js_sys::Math::random() * 22.0 - 11.0).round());
    c.dy = Some((js_sys::Math::random() * 16.0 - 8.0).round());
}

fn can_play(c: &Card, top: Option<&Card>, color: Option<&str>) -> bool {
    match top {
        None => true,
        Some(t) => is_wild(c) || c.color.as_deref() == color || c.value == t.value,
    }
}

fn can_respond_pending(s: &Uno, c: &Card) -> bool {
    if s.pending_count == 0 {
        return false;
    }
    (s.rules.stack && c.value == "wild4") || (s.rules.stack && c.value == "draw2" && s.pending_kind.as_deref() == Some("draw2")) || (s.rules.block && c.value == "skip")
}

fn penalty_is_pending(s: &Uno) -> bool {
    s.rules.stack || s.rules.block
}

// ------------------------------ views ------------------------------

fn show_view(view: &str) {
    for id in ["uno-lobby", "uno-game", "uno-over"] {
        dom::class_id(id, "hidden", id != view);
    }
}

fn render_lobby() {
    show_view("uno-lobby");
    let me = me();
    let host = is_host();
    let (players, host_id, started, maxp) = u(|s| (s.players.clone(), s.host.clone(), s.started, s.max_players));
    if let Some(list) = dom::by_id("uno-players") {
        list.set_inner_html(
            &players
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let bot = p.id.starts_with("bot-");
                    let is_h = host_id.as_deref() == Some(p.id.as_str());
                    format!(
                        r#"<div class="u-lobby-player{}{}" style="animation-delay:{}s"><span class="u-av">{}</span>{}{}{}{}{}</div>"#,
                        if is_h { " host" } else { "" },
                        if bot { " bot" } else { "" },
                        i as f64 * 0.05,
                        dom::esc(&initial(&p.name)),
                        dom::esc(&p.name),
                        if is_h { format!(r#" <span class="u-role-ico" title="Kurucu">{}</span>"#, icon("crown", 14)) } else { String::new() },
                        if bot { format!(r#" <span class="u-role-ico" title="Bot">{}</span>"#, icon("bot", 14)) } else { String::new() },
                        if p.id == me { r#" <span class="u-you">(sen)</span>"# } else { "" },
                        if host && p.id != me { format!(r#"<button class="u-kick" data-uno-kick="{}" title="{t} at" aria-label="{t} at">{}</button>"#, dom::esc(&p.id), icon_stroke("x", 12, 2.5), t = if bot { "Botu" } else { "Oyuncuyu" }) } else { String::new() }
                    )
                })
                .collect::<String>(),
        );
    }
    u(|s| {
        s.prev_hand_len = 0;
        s.last_seq = None;
        s.last_action_seq = s.action_seq;
        s.celebrated = None;
    });
    dom::class_id("uno-host-settings", "hidden", !host || started);
    render_settings();
    if let Some(sel) = dom::by_id_as::<web_sys::HtmlSelectElement>("uno-max") {
        sel.set_value(&maxp.to_string());
    }
    if let Some(b) = dom::by_id("uno-add-bot") {
        let _ = b.toggle_attribute_with_force("disabled", players.len() >= maxp);
    }
    dom::set_text_id("uno-seat-info", &format!("{} / {maxp} koltuk dolu", players.len()));
    dom::class_id("uno-start", "hidden", !host || players.len() < 2);
    dom::set_text_id(
        "uno-lobby-hint",
        if host {
            if players.len() < 2 { "En az 2 oyuncu gerekli. Arkadaşların katılmasını bekle…" } else { "Herkes hazır olduğunda \"Başlat\"a bas." }
        } else {
            "Kurucunun oyunu başlatması bekleniyor…"
        },
    );
}

fn render_pile(hide_top: bool) -> Option<HtmlElement> {
    let disc = dom::by_id("uno-discard")?;
    disc.set_class_name("u-pile");
    disc.set_inner_html("");
    let pile = u(|s| if !s.pile.is_empty() { s.pile.clone() } else { s.top.clone().into_iter().collect() });
    if pile.is_empty() {
        let _ = disc.append_child(&dom::create_with("div", "u-card empty", ""));
        return None;
    }
    let mut top_outer = None;
    let n = pile.len();
    for (i, c) in pile.iter().enumerate() {
        let fi = i as f64;
        let r = c.r.unwrap_or_else(|| (if i % 2 == 1 { 1.0 } else { -1.0 }) * (10.0 + ((i * 7) % 12) as f64));
        let dx = c.dx.unwrap_or((fi - 2.0) * 5.0);
        let dy = c.dy.unwrap_or(((i % 2) as f64) * 4.0 - 2.0);
        let outer = dom::create_with("div", "u-pile-card", "");
        dom::set_style(&outer, "transform", &format!("translate(-50%,-50%) translate({dx}px,{dy}px) rotate({r}deg)"));
        dom::set_style(&outer, "z-index", &i.to_string());
        let inner = dom::create_with("div", &format!("u-card {}", c.color.as_deref().unwrap_or("wild")), &face_html(c));
        if let Some(t) = &c.tint {
            dom::add_class(&inner, "u-tint");
            dom::add_class(&inner, &format!("u-tint-{t}"));
        }
        let _ = outer.append_child(&inner);
        if i == n - 1 {
            if hide_top {
                dom::add_class(&outer, "u-pile-hidden");
            }
            top_outer = Some(outer.clone());
        }
        let _ = disc.append_child(&outer);
    }
    top_outer
}

fn restart_anim(el: &Element, cls: &str) {
    dom::remove_class(el, cls);
    let _ = el.dyn_ref_html().map(|h| h.offset_width());
    dom::add_class(el, cls);
}

trait DynHtml {
    fn dyn_ref_html(&self) -> Option<&HtmlElement>;
}
impl DynHtml for Element {
    fn dyn_ref_html(&self) -> Option<&HtmlElement> {
        wasm_bindgen::JsCast::dyn_ref::<HtmlElement>(self)
    }
}

fn direction_effect(dir: i32) {
    let Some(center) = dom::qs("#uno-game .u-center") else { return };
    let fx = dom::create_with("div", "u-dir-fx", if dir == 1 { "↻" } else { "↺" });
    let _ = center.append_child(&fx);
    dom::set_timeout(900, move || fx.remove());
}

fn block_effect(pid: &str) {
    let Some(el) = actor_el(pid) else { return };
    restart_anim(&el, "u-blocked-shake");
    let stamp = dom::create_with("div", "u-block-stamp", "BLOK!");
    let _ = el.append_child(&stamp);
    dom::set_timeout(850, move || stamp.remove());
    dom::set_timeout(500, move || dom::remove_class(&el, "u-blocked-shake"));
}

fn render_game() {
    show_view("uno-game");
    let me = me();
    let (players, turn_id, dir, color, top, pending_n, await_id, hand, seq, events_all, last_action_seq, last_dir, play_seq, last_seq, prev_len) = u(|s| {
        (
            s.players.clone(),
            s.turn_id.clone(),
            s.dir,
            s.color.clone(),
            s.top.clone(),
            s.pending_count,
            s.await_id.clone(),
            s.hand.clone(),
            s.action_seq,
            s.events.clone(),
            s.last_action_seq,
            s.last_dir,
            s.play_seq,
            s.last_seq,
            s.prev_hand_len,
        )
    });
    let my_turn = turn_id.as_deref() == Some(me.as_str());
    let me_idx = players.iter().position(|p| p.id == me);
    let n = players.len();
    let new_batch = seq > 0 && seq != last_action_seq;
    let events: Vec<Event> = if new_batch { events_all } else { Vec::new() };
    u(|s| s.last_action_seq = seq);
    let play_event = events.iter().find(|e| e.kind == "play").cloned();
    let my_draw = events.iter().any(|e| e.kind == "draw" && e.actor_id.as_deref() == Some(me.as_str()));

    if let Some(opp) = dom::by_id("uno-opponents") {
        // İzleyici masada değil: herkes listede görünsün.
        let html: String = (usize::from(me_idx.is_some())..n)
            .filter_map(|k| players.get(me_idx.map_or(k, |i| (i + k) % n)))
            .map(|p| {
                let bot = p.id.starts_with("bot-");
                format!(
                    r#"<div class="u-opp{}{}" data-pid="{}"><div class="u-opp-fan">{}</div><div class="u-opp-badge"><span class="u-opp-av">{}</span><span class="u-opp-name">{}</span><span class="u-opp-count">{}</span></div></div>"#,
                    if turn_id.as_deref() == Some(p.id.as_str()) { " turn" } else { "" },
                    if bot { " bot" } else { "" },
                    dom::esc(&p.id),
                    r#"<span class="u-mini-back"></span>"#.repeat(p.count.clamp(1, 10) as usize),
                    dom::esc(&initial(&p.name)),
                    dom::esc(&p.name),
                    p.count
                )
            })
            .collect();
        opp.set_inner_html(&html);
    }
    if let Some(b) = dom::by_id("uno-color") {
        b.set_class_name(&format!("u-color-badge {}", color.as_deref().unwrap_or("")));
        dom::set_text(
            &b,
            match color.as_deref() {
                Some("red") => "Kırmızı",
                Some("yellow") => "Sarı",
                Some("green") => "Yeşil",
                Some("blue") => "Mavi",
                _ => "",
            },
        );
    }
    let awaiting_me = await_id.as_deref() == Some(me.as_str());
    if let Some(t) = dom::by_id("uno-turn") {
        let turn_name = turn_id.as_deref().map(name_of).unwrap_or_default();
        let txt = if awaiting_me {
            "Çektiğin kart oynanabilir — at ya da beklet!".to_string()
        } else if let Some(a) = &await_id {
            format!("{} çektiği kartı düşünüyor…", name_of(a))
        } else if pending_n > 0 {
            if my_turn { format!("Sıra sende! +{pending_n} ceza — yanıtla ya da desteden çek") } else { format!("Sıra: {turn_name} (+{pending_n} ceza bekliyor)") }
        } else if my_turn {
            "Sıra sende!".into()
        } else {
            format!("Sıra: {turn_name}")
        };
        dom::set_text(&t, &txt);
        dom::toggle_class(&t, "me", my_turn);
    }
    dom::class_id("uno-draw-choice", "hidden", !awaiting_me);
    if let Some(d) = dom::by_id("uno-dir") {
        dom::set_text(&d, if dir == 1 { "↻" } else { "↺" });
        if dir != last_dir {
            u(|s| s.last_dir = dir);
            restart_anim(&d, "u-spin");
        }
    }
    if events.iter().any(|e| e.kind == "reverse") {
        direction_effect(dir);
    }
    for e in events.iter().filter(|e| e.kind == "skip") {
        if let Some(a) = &e.actor_id {
            block_effect(a);
        }
    }
    let deck_el = dom::by_id("uno-deck");
    if let Some(d) = &deck_el {
        dom::toggle_class(d, "u-actionable", my_turn);
        d.set_title(&if pending_n > 0 && my_turn { format!("Cezayı çek (+{pending_n})") } else { "Kart çek".into() });
    }
    // Discard pile: a played card flies from its player and slams down.
    let discard = dom::by_id("uno-discard");
    let play_fly = play_event.is_some() && top.is_some();
    if let Some(disc) = &discard {
        let top_outer = render_pile(play_fly);
        let top_inner = top_outer.as_ref().and_then(|o| o.first_element_child());
        if let (true, Some(outer), Some(t)) = (play_fly, top_outer.clone(), top.as_ref()) {
            let from = play_event.as_ref().and_then(|e| e.actor_id.as_deref()).and_then(actor_el);
            fly_between(from.as_deref(), Some(&**disc), &face_html(t), t.color.as_deref().unwrap_or("wild"), t.r.unwrap_or(0.0), t.dx.unwrap_or(0.0), t.dy.unwrap_or(0.0));
            if let (Some(i), Some(_)) = (&top_inner, &t.tint) {
                dom::remove_class(i, "u-tint");
                dom::add_class(i, "u-tint-anim");
            }
            let inner = top_inner.clone();
            dom::set_timeout(440, move || {
                dom::remove_class(&outer, "u-pile-hidden");
                if let Some(i) = &inner {
                    restart_anim(i, "u-slam");
                }
            });
        } else if let Some(i) = &top_inner {
            if Some(play_seq) != last_seq {
                if top.as_ref().is_some_and(|t| t.tint.is_some()) {
                    dom::remove_class(i, "u-tint");
                    dom::add_class(i, "u-tint-anim");
                }
                restart_anim(i, "u-slam");
            }
        }
        u(|s| s.last_seq = Some(play_seq));
    }
    // My hand: drawn cards fly in from the deck one after another.
    if let Some(hand_el) = dom::by_id("uno-hand") {
        let anim_mine = my_draw && hand.len() > prev_len;
        dom::toggle_class(&hand_el, "my-turn", my_turn);
        hand_el.set_inner_html("");
        let mut pending_els = Vec::new();
        let snapshot = U.with(|x| {
            let s = x.borrow();
            hand.iter().map(|c| can_respond_pending(&s, c)).collect::<Vec<_>>()
        });
        for (i, c) in hand.iter().enumerate() {
            let playable = if awaiting_me {
                i == hand.len() - 1
            } else {
                my_turn && if pending_n > 0 { snapshot[i] } else { can_play(c, top.as_ref(), color.as_deref()) }
            };
            let el = dom::create_with(
                "div",
                &format!("u-card {}{}{}", c.color.as_deref().unwrap_or("wild"), if playable { " playable" } else { "" }, if my_turn && !playable { " dimmed" } else { "" }),
                &face_html(c),
            );
            if awaiting_me && i == hand.len() - 1 {
                dom::add_class(&el, "u-drawn");
            }
            if i >= prev_len {
                if anim_mine {
                    dom::add_class(&el, "u-pending");
                    pending_els.push(el.clone());
                } else {
                    dom::add_class(&el, "u-deal-in");
                    dom::set_style(&el, "--d", &format!("{}s", (i - prev_len) as f64 * 0.05));
                }
            }
            dom::set_style(&el, "z-index", &i.to_string());
            dom::set_attr(&el, "data-uno-card", &i.to_string());
            let _ = hand_el.append_child(&el);
        }
        if let (true, Some(deck)) = (anim_mine, deck_el.clone()) {
            for (j, el) in pending_els.into_iter().enumerate() {
                let (d2, h2) = (deck.clone(), hand_el.clone());
                dom::set_timeout((j * 150) as i32, move || fly_between(Some(&*d2), Some(&*h2), r#"<span class="u-val">UNO</span>"#, "back", (js_sys::Math::random() * 16.0 - 8.0).round(), 0.0, 0.0));
                dom::set_timeout((j * 150 + 300) as i32, move || {
                    dom::remove_class(&el, "u-pending");
                    dom::add_class(&el, "u-deal-in");
                    dom::set_style(&el, "--d", "0s");
                });
            }
        }
        u(|s| s.prev_hand_len = hand.len());
    }
    if let Some(deck) = &deck_el {
        for e in events.iter().filter(|e| e.kind == "draw" && e.actor_id.as_deref() != Some(me.as_str())) {
            let target = e.actor_id.as_deref().and_then(actor_el);
            for j in 0..e.count.unwrap_or(1).max(1) {
                let (d2, t2) = (deck.clone(), target.clone());
                dom::set_timeout((j * 130) as i32, move || fly_between(Some(&*d2), t2.as_deref(), r#"<span class="u-val">UNO</span>"#, "back", (js_sys::Math::random() * 20.0 - 10.0).round(), 0.0, 0.0));
            }
        }
    }
}

fn confetti() {
    let Some(host) = dom::by_id("uno-over") else { return };
    for c in dom::qsa_in(&host, ".u-confetti") {
        c.remove();
    }
    let colors = ["#d9282f", "#f4b41a", "#2f9e44", "#1a71c9", "#a855f7", "#fff"];
    let r = js_sys::Math::random;
    for _ in 0..44 {
        let c = dom::create_with("div", "u-confetti", "");
        dom::set_style(&c, "left", &format!("{}%", r() * 100.0));
        dom::set_style(&c, "background", colors[rand_below(colors.len())]);
        dom::set_style(&c, "animation-duration", &format!("{}s", 1.4 + r() * 1.5));
        dom::set_style(&c, "animation-delay", &format!("{}s", r() * 0.6));
        dom::set_style(&c, "width", &format!("{}px", 7.0 + r() * 6.0));
        dom::set_style(&c, "height", &format!("{}px", 10.0 + r() * 8.0));
        let _ = host.append_child(&c);
    }
    dom::set_timeout(3800, move || {
        for c in dom::qsa_in(&host, ".u-confetti") {
            c.remove();
        }
    });
}

fn render_over() {
    show_view("uno-over");
    let wid = u(|s| s.winner_id.clone());
    dom::set_text_id("uno-over-winner", &if wid.as_deref() == Some(me().as_str()) { "Kazandın!".into() } else { format!("{} kazandı!", wid.as_deref().map(name_of).unwrap_or_default()) });
    let host = is_host();
    dom::class_id("uno-replay", "hidden", !host);
    dom::class_id("uno-over-wait", "hidden", host);
    if u(|s| s.celebrated.as_ref() != Some(&s.winner_id)) {
        u(|s| s.celebrated = Some(s.winner_id.clone()));
        confetti();
    }
}

// ------------------------------ player actions ------------------------------

fn play_from_hand(index: usize) {
    let me = me();
    let (card, turn, await_id, hand_len, pending, respond, playable) = u(|s| {
        let card = s.hand.get(index).cloned();
        let respond = card.as_ref().is_some_and(|c| can_respond_pending(s, c));
        let playable = card.as_ref().is_some_and(|c| can_play(c, s.top.as_ref(), s.color.as_deref()));
        (card, s.turn_id.clone(), s.await_id.clone(), s.hand.len(), s.pending_count, respond, playable)
    });
    let Some(card) = card else { return };
    if turn.as_deref() != Some(me.as_str()) {
        toast::warn("Sıra sende değil.");
        return;
    }
    if await_id.as_deref() == Some(me.as_str()) && index != hand_len - 1 {
        toast::warn("Yalnızca çektiğin kartı oynayabilir ya da bekletebilirsin.");
        return;
    }
    if pending > 0 {
        if !respond {
            toast::warn(&format!("+{pending} ceza bekliyor: yanıt kartı oyna ya da desteden çek."));
            return;
        }
    } else if !playable {
        toast::warn("Bu kart oynanamaz.");
        return;
    }
    if is_wild(&card) {
        open_color_picker(move |c| request_play(&card, Some(c)));
    } else {
        request_play(&card, None);
    }
}

fn request_play(card: &Card, chosen: Option<String>) {
    if is_host() {
        host_apply_play(&me(), card, chosen.as_deref());
    } else if let Some(h) = u(|s| s.host.clone()) {
        rtc::broadcast_to(&h, json!({ "type": "uno-play", "card": { "color": card.color, "value": card.value }, "color": chosen }));
    }
}

fn request_draw() {
    let me = me();
    let (turn, await_id, host) = u(|s| (s.turn_id.clone(), s.await_id.clone(), s.host.clone()));
    if turn.as_deref() != Some(me.as_str()) {
        toast::warn("Sıra sende değil.");
        return;
    }
    if await_id.as_deref() == Some(me.as_str()) {
        request_keep();
        return;
    }
    if is_host() {
        host_apply_draw(&me);
    } else if let Some(h) = host {
        rtc::broadcast_to(&h, json!({ "type": "uno-draw" }));
    }
}

fn request_keep() {
    let me = me();
    if u(|s| s.await_id.as_deref() != Some(me.as_str())) {
        return;
    }
    if is_host() {
        host_apply_keep(&me);
    } else if let Some(h) = u(|s| s.host.clone()) {
        rtc::broadcast_to(&h, json!({ "type": "uno-keep" }));
    }
}

thread_local! {
    static PICK: RefCell<Option<Box<dyn FnOnce(String)>>> = const { RefCell::new(None) };
}

fn open_color_picker(cb: impl FnOnce(String) + 'static) {
    let Some(p) = dom::by_id("uno-color-picker") else {
        cb(COLORS[rand_below(4)].to_string());
        return;
    };
    PICK.with(|x| *x.borrow_mut() = Some(Box::new(cb)));
    dom::remove_class(&p, "hidden");
}

// ------------------------------ host logic ------------------------------

fn bot_pick_color(hand: &[Card]) -> String {
    let mut best = COLORS[rand_below(4)];
    let mut bv = -1i32;
    for c in COLORS {
        let n = hand.iter().filter(|x| x.color.as_deref() == Some(c)).count() as i32;
        if n > bv {
            bv = n;
            best = c;
        }
    }
    best.into()
}

fn next_bot_slot(s: &Uno) -> usize {
    let mut i = 1;
    while s.players.iter().any(|p| p.id == format!("bot-{i}")) {
        i += 1;
    }
    i
}

fn add_bot() {
    if !is_host() || u(|s| s.started) {
        return;
    }
    if u(|s| s.players.len() >= s.max_players) {
        toast::warn("Koltuklar dolu.");
        return;
    }
    u(|s| {
        let i = next_bot_slot(s);
        s.players.push(Player { id: format!("bot-{i}"), name: format!("Bot {i}"), count: 0, is_bot: true });
    });
    host_broadcast_lobby();
    render_lobby();
}

fn bot_play(bot: &str) {
    if !is_host() || !u(|s| s.started && s.turn_id.as_deref() == Some(bot)) {
        return;
    }
    let choice = u(|s| {
        let hand = s.hands.get(bot).cloned().unwrap_or_default();
        let idx = if s.pending_count > 0 {
            hand.iter().position(|c| !is_wild(c) && can_respond_pending(s, c)).or_else(|| hand.iter().position(|c| can_respond_pending(s, c)))
        } else {
            hand.iter().position(|c| !is_wild(c) && can_play(c, s.top.as_ref(), s.color.as_deref())).or_else(|| hand.iter().position(is_wild))
        };
        idx.map(|i| (hand[i].clone(), if is_wild(&hand[i]) { Some(bot_pick_color(&hand)) } else { None }))
    });
    match choice {
        Some((card, color)) => host_apply_play(bot, &card, color.as_deref()),
        None => host_apply_draw(bot),
    }
}

fn maybe_bot_turn() {
    if !is_host() || !u(|s| s.started) {
        return;
    }
    let cur = u(|s| s.players.get(s.turn_index).filter(|p| p.is_bot).map(|p| p.id.clone()));
    if let Some(id) = cur {
        let old = u(|s| s.bot_timer);
        dom::clear_timeout(old);
        let t = dom::set_timeout(850, move || bot_play(&id));
        u(|s| s.bot_timer = t);
    }
}

fn host_start() {
    if !is_host() {
        return;
    }
    if dom::checked("uno-fill-bots") {
        u(|s| {
            while s.players.len() < s.max_players {
                let i = next_bot_slot(s);
                s.players.push(Player { id: format!("bot-{i}"), name: format!("Bot {i}"), count: 0, is_bot: true });
            }
        });
    }
    if u(|s| s.players.len() < 2) {
        toast::warn("En az 2 oyuncu gerekli.");
        return;
    }
    u(|s| {
        let mut deck = make_deck();
        shuffle(&mut deck);
        let mut hands: HashMap<String, Vec<Card>> = HashMap::new();
        for p in s.players.iter_mut() {
            hands.insert(p.id.clone(), Vec::new());
            p.count = 0;
        }
        let start = s.rules.start_cards.clamp(5, 10);
        for _ in 0..start {
            for p in &s.players {
                if let Some(c) = deck.pop() {
                    hands.get_mut(&p.id).map(|h| h.push(c));
                }
            }
        }
        // The first discard is a number card (no wild/action start).
        let mut first = deck.pop();
        let mut guard = 0;
        while let Some(f) = first.clone().filter(|f| is_wild(f) || !(f.value.len() == 1 && f.value.as_bytes()[0].is_ascii_digit())) {
            deck.insert(0, f);
            first = deck.pop();
            guard += 1;
            if guard > 200 {
                break;
            }
        }
        let mut first = first.unwrap_or_else(|| Card::new(Some("red"), "0"));
        stamp(&mut first);
        s.deck = deck;
        s.discard = vec![first.clone()];
        s.hands = hands;
        s.color = first.color.clone();
        s.top = Some(first);
        s.dir = 1;
        s.turn_index = 0;
        s.turn_id = s.players.first().map(|p| p.id.clone());
        s.started = true;
        s.winner_id = None;
        s.play_seq = 0;
        s.action_seq = 0;
        s.events.clear();
        s.pending_count = 0;
        s.pending_kind = None;
        s.await_id = None;
        s.await_card = None;
    });
    host_sync();
}

fn reshuffle_if_needed(s: &mut Uno) {
    if !s.deck.is_empty() || s.discard.len() <= 1 {
        return;
    }
    let top = s.discard.pop();
    let mut rest: Vec<Card> = s.discard.iter().map(Card::plain).collect();
    shuffle(&mut rest);
    s.deck = rest;
    s.discard = top.into_iter().collect();
}

fn host_draw(s: &mut Uno, pid: &str, count: u32) {
    if !s.hands.contains_key(pid) {
        return;
    }
    for _ in 0..count {
        reshuffle_if_needed(s);
        let Some(c) = s.deck.pop() else { break };
        s.hands.get_mut(pid).map(|h| h.push(c));
    }
}

fn index_at(s: &Uno, offset: i32) -> usize {
    let n = s.players.len() as i32;
    if n == 0 {
        return 0;
    }
    ((s.turn_index as i32 + s.dir * offset).rem_euclid(n)) as usize
}

fn advance(s: &mut Uno, steps: i32) {
    s.turn_index = index_at(s, steps);
}

fn host_apply_play(pid: &str, card: &Card, chosen: Option<&str>) {
    if !is_host() {
        return;
    }
    enum Out {
        Ignore,
        Won(String),
        Next,
    }
    let out = u(|s| {
        if !s.started || s.turn_id.as_deref() != Some(pid) {
            return Out::Ignore;
        }
        let Some(idx) = s.hands.get(pid).and_then(|h| h.iter().position(|c| c.same(card))) else { return Out::Ignore };
        let played = s.hands[pid][idx].clone();
        if let Some(a) = s.await_id.clone() {
            if a != pid || !s.await_card.as_ref().is_some_and(|ac| ac.same(&played)) {
                return Out::Ignore;
            }
            s.await_id = None;
            s.await_card = None;
        }
        if s.pending_count > 0 {
            if !can_respond_pending(s, &played) {
                return Out::Ignore;
            }
        } else if !can_play(&played, s.top.as_ref(), s.color.as_deref()) {
            return Out::Ignore;
        }
        let mut played = s.hands.get_mut(pid).map(|h| h.remove(idx)).unwrap_or(played);
        stamp(&mut played);
        s.play_seq += 1;
        s.action_seq += 1;
        s.events = vec![Event { kind: "play".into(), actor_id: Some(pid.into()), count: None }];
        s.color = if is_wild(&played) {
            Some(chosen.filter(|c| COLORS.contains(c)).map(str::to_string).unwrap_or_else(|| COLORS[rand_below(4)].to_string()))
        } else {
            played.color.clone()
        };
        if is_wild(&played) {
            played.tint = s.color.clone();
        }
        s.discard.push(played.clone());
        s.top = Some(played.clone());
        let left = s.hands.get(pid).map(|h| h.len()).unwrap_or(0);
        if left == 0 {
            s.started = false;
            s.winner_id = Some(pid.into());
            return Out::Won(pid.into());
        }
        if left == 1 {
            let name = s.players.iter().find(|p| p.id == pid).map(|p| p.name.clone()).unwrap_or_default();
            rtc::broadcast(json!({ "type": "uno-uno", "id": pid, "name": name }));
        }
        let n = s.players.len();
        if s.pending_count > 0 {
            match played.value.as_str() {
                "skip" => {
                    s.pending_count = 0;
                    s.pending_kind = None;
                }
                "draw2" => s.pending_count += 2,
                "wild4" => {
                    s.pending_count += 4;
                    s.pending_kind = Some("wild4".into());
                }
                _ => {}
            }
            advance(s, 1);
            return Out::Next;
        }
        match played.value.as_str() {
            "reverse" => {
                if n == 2 {
                    let victim = s.players[index_at(s, 1)].id.clone();
                    s.events.push(Event { kind: "skip".into(), actor_id: Some(victim), count: None });
                    advance(s, 2);
                } else {
                    s.dir *= -1;
                    advance(s, 1);
                }
                s.events.push(Event { kind: "reverse".into(), ..Default::default() });
            }
            "skip" => {
                let victim = s.players[index_at(s, 1)].id.clone();
                s.events.push(Event { kind: "skip".into(), actor_id: Some(victim), count: None });
                advance(s, 2);
            }
            v @ ("draw2" | "wild4") => {
                let k = if v == "draw2" { 2 } else { 4 };
                if penalty_is_pending(s) {
                    s.pending_count = k;
                    s.pending_kind = Some(v.into());
                    advance(s, 1);
                } else {
                    let victim = s.players[index_at(s, 1)].id.clone();
                    host_draw(s, &victim, k);
                    s.events.push(Event { kind: "draw".into(), actor_id: Some(victim), count: Some(k) });
                    advance(s, 2);
                }
            }
            _ => advance(s, 1),
        }
        Out::Next
    });
    match out {
        Out::Ignore => {}
        Out::Won(w) => {
            update_counts();
            rtc::broadcast(json!({ "type": "uno-over", "winnerId": w, "winnerName": name_of(&w) }));
            host_sync();
        }
        Out::Next => host_sync(),
    }
}

fn host_apply_draw(pid: &str) {
    if !is_host() || !u(|s| s.started && s.turn_id.as_deref() == Some(pid)) {
        return;
    }
    if u(|s| s.await_id.as_deref() == Some(pid)) {
        host_apply_keep(pid);
        return;
    }
    // Some((card, is_bot)) when the drawn card is playable without a penalty.
    let playable = u(|s| {
        let count = if s.pending_count > 0 { s.pending_count } else { 1 };
        let was_penalty = s.pending_count > 0;
        s.pending_count = 0;
        s.pending_kind = None;
        let before = s.hands.get(pid).map(|h| h.len()).unwrap_or(0);
        host_draw(s, pid, count);
        let hand = s.hands.get(pid).cloned().unwrap_or_default();
        let drawn = (hand.len() > before).then(|| hand.last().cloned()).flatten();
        s.action_seq += 1;
        s.events = vec![Event { kind: "draw".into(), actor_id: Some(pid.into()), count: Some(count) }];
        match drawn.filter(|d| !was_penalty && can_play(d, s.top.as_ref(), s.color.as_deref())) {
            Some(d) => {
                let bot = s.players.iter().find(|p| p.id == pid).is_some_and(|p| p.is_bot);
                if !bot {
                    s.await_id = Some(pid.into());
                    s.await_card = Some(d.plain_keep_color());
                }
                Some((d, bot, hand))
            }
            None => {
                advance(s, 1);
                None
            }
        }
    });
    host_sync();
    if let Some((d, true, hand)) = playable {
        let pid = pid.to_string();
        let old = u(|s| s.bot_timer);
        dom::clear_timeout(old);
        let t = dom::set_timeout(700, move || {
            if !u(|s| s.started && s.turn_id.as_deref() == Some(pid.as_str())) {
                return;
            }
            let color = is_wild(&d).then(|| bot_pick_color(&hand));
            host_apply_play(&pid, &d, color.as_deref());
        });
        u(|s| s.bot_timer = t);
    }
}

impl Card {
    fn plain_keep_color(&self) -> Card {
        Card::new(self.color.as_deref(), &self.value)
    }
}

fn host_apply_keep(pid: &str) {
    if !is_host() {
        return;
    }
    let ok = u(|s| {
        if !s.started || s.await_id.as_deref() != Some(pid) {
            return false;
        }
        s.await_id = None;
        s.await_card = None;
        s.events.clear();
        advance(s, 1);
        true
    });
    if ok {
        host_sync();
    }
}

fn update_counts() {
    u(|s| {
        for p in s.players.iter_mut() {
            p.count = s.hands.get(&p.id).map(|h| h.len() as u32).unwrap_or(0);
        }
    });
}

fn public_players(s: &Uno, zero: bool) -> Value {
    Value::Array(s.players.iter().map(|p| json!({ "id": p.id, "name": p.name, "count": if zero { 0 } else { p.count } })).collect())
}

fn state_msg(s: &Uno, events: bool, winner: bool) -> Value {
    json!({
        "type": "uno-state",
        "started": s.started,
        "players": public_players(s, false),
        "turnId": s.turn_id,
        "dir": s.dir,
        "color": s.color,
        "top": s.top,
        "pile": s.discard[s.discard.len().saturating_sub(5)..].to_vec(),
        "playSeq": s.play_seq,
        "actionSeq": s.action_seq,
        "events": if events { serde_json::to_value(&s.events).unwrap_or_default() } else { json!([]) },
        "winnerId": if winner { json!(s.winner_id) } else { Value::Null },
        "rules": s.rules,
        "pendingCount": s.pending_count,
        "pendingKind": s.pending_kind,
        "awaitId": s.await_id
    })
}

/// Ağdan gelen oyuncu listesi: yalnız beklenen alanlar, doğru tiplerle.
fn sanitize_players(v: &Value) -> Vec<Player> {
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        o => o.to_string(),
    };
    v.as_array()
        .into_iter()
        .flatten()
        .take(12)
        .filter_map(|p| {
            let id = p["id"].as_str().filter(|i| !i.is_empty() && i.len() <= 128)?;
            let count = p["count"].as_f64().or_else(|| p["count"].as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0.0);
            Some(Player { id: id.into(), name: crate::util::trunc(&text(&p["name"]), 40), count: count.clamp(0.0, 200.0) as u32, is_bot: false })
        })
        .collect()
}

fn spectating() -> bool {
    state::with(|s| s.spectating)
}

/// Broadcast the public state, send everyone their own hand, redraw.
fn host_sync() {
    update_counts();
    let me = me();
    let (msg, hands) = u(|s| {
        if s.started {
            s.turn_id = s.players.get(s.turn_index).map(|p| p.id.clone());
        }
        let hands: Vec<(String, Vec<Card>)> = s.players.iter().filter(|p| p.id != me && !p.is_bot).map(|p| (p.id.clone(), s.hands.get(&p.id).cloned().unwrap_or_default())).collect();
        s.pile = s.discard[s.discard.len().saturating_sub(5)..].to_vec();
        s.hand = s.hands.get(&me).cloned().unwrap_or_default();
        (state_msg(s, true, true), hands)
    });
    rtc::broadcast(msg);
    for (pid, hand) in hands {
        rtc::broadcast_to(&pid, json!({ "type": "uno-hand", "hand": hand }));
    }
    render_current();
    maybe_bot_turn();
    // `uno-state` yayını lobiyi "oynanıyor" yapar; oyun bittiyse geri açılır.
    if !u(|s| s.started) {
        crate::lobbies::mark_waiting();
    }
}

fn render_current() {
    let (started, winner) = u(|s| (s.started, s.winner_id.is_some()));
    if !started && winner {
        render_over();
    } else if started {
        render_game();
    } else {
        render_lobby();
    }
}

fn lobby_msg(s: &Uno) -> Value {
    json!({ "type": "uno-lobby", "host": s.host, "started": s.started, "maxPlayers": s.max_players, "players": public_players(s, true), "rules": s.rules })
}

fn host_broadcast_lobby() {
    let (msg, seats) = u(|s| (lobby_msg(s), s.max_players.saturating_sub(s.players.iter().filter(|p| p.is_bot).count())));
    rtc::broadcast(msg);
    crate::lobbies::set_seats(seats);
}

fn render_settings() {
    let (rules, started) = u(|s| (s.rules.clone(), s.started));
    let host = is_host();
    let can_edit = host && !started;
    let sc = rules.start_cards.clamp(5, 10);
    if let Some(sel) = dom::by_id_as::<web_sys::HtmlSelectElement>("uno-rule-startcards") {
        sel.set_value(&sc.to_string());
        sel.set_disabled(!can_edit);
    }
    dom::set_text_id("uno-startcards-sum", &format!("{sc} kart"));
    for (key, id, on) in [("stack", "uno-rule-stack", rules.stack), ("block", "uno-rule-block", rules.block)] {
        if let Some(cb) = dom::input(id) {
            cb.set_checked(on);
            cb.set_disabled(!can_edit);
        }
        if let Some(l) = dom::qs(&format!(r#".u-rule-state[data-for="{key}"]"#)) {
            dom::set_text(&l, if on { "Açık" } else { "Kapalı" });
            dom::toggle_class(&l, "on", on);
        }
        if let Some(c) = dom::qs(&format!(r#".u-rule-card[data-rule="{key}"]"#)) {
            dom::toggle_class(&c, "on", on);
        }
    }
    dom::set_text_id(
        "uno-settings-hint",
        if can_edit {
            "Kurucu olarak kuralları buradan değiştirebilirsin."
        } else if host {
            "Kurallar oyun sırasında değiştirilemez."
        } else {
            "Kuralları yalnızca kurucu değiştirebilir."
        },
    );
}

fn host_set_rule(key: &str, value: &str, on: bool) {
    if !is_host() || u(|s| s.started) {
        render_settings();
        return;
    }
    let rules = u(|s| {
        match key {
            "startCards" => s.rules.start_cards = value.parse::<u32>().unwrap_or(7).clamp(5, 10),
            "stack" => s.rules.stack = on,
            _ => s.rules.block = on,
        }
        s.rules.clone()
    });
    render_settings();
    rtc::broadcast(json!({ "type": "uno-rules", "rules": rules }));
}

// ------------------------------ open / join ------------------------------

fn open_card() {
    super::close_all_cards(false, Some("uno-card"));
    let Some(card) = dom::by_id("uno-card") else { return };
    dom::remove_class(&card, "hidden");
    focus::make_card_focusable(&card);
    if focus::focused().is_none() {
        focus::toggle_focus(&card);
    }
}

fn me_player() -> Player {
    Player { id: me(), name: state::my_name(), count: 0, is_bot: false }
}

fn become_host() {
    u(|s| {
        s.host = Some(me());
        s.started = false;
        s.winner_id = None;
        s.joined = true;
        s.players = vec![me_player()];
    });
    open_card();
    render_lobby();
    host_broadcast_lobby();
}

fn ensure_me_listed() -> bool {
    let me = me();
    u(|s| {
        if s.players.iter().any(|p| p.id == me) {
            false
        } else {
            s.players.push(me_player());
            true
        }
    })
}

fn send_join() {
    if let Some(h) = u(|s| s.host.clone()) {
        rtc::broadcast_to(&h, json!({ "type": "uno-join", "name": state::my_name() }));
    }
}

fn join_as_guest() {
    u(|s| s.joined = true);
    focus::remove_inactive_overlay("uno-card");
    let watching = spectating();
    if !watching {
        ensure_me_listed();
    }
    if focus::focused().is_none() {
        if let Some(c) = dom::by_id("uno-card") {
            focus::toggle_focus(&c);
        }
    }
    if !watching {
        send_join();
    }
    render_lobby();
}

/// Kurucu gidince lobide de kalma: yoksa oda geneli etkinlik mesajları düşer.
fn leave_dead_lobby() {
    if let Some(l) = crate::lobbies::active_lobby().filter(|l| l["activity"] == "uno") {
        crate::lobbies::exit_dead_lobby(&l, true);
        crate::lobbies::sync_lobbies_list();
    }
}

fn host_remove_player(pid: &str) {
    if !is_host() {
        return;
    }
    let removed = u(|s| {
        let idx = s.players.iter().position(|p| p.id == pid)?;
        s.players.remove(idx);
        s.hands.remove(pid);
        dom::clear_timeout(s.bot_timer);
        if s.await_id.as_deref() == Some(pid) {
            s.await_id = None;
            s.await_card = None;
        }
        Some(idx)
    });
    let Some(idx) = removed else { return };
    if !u(|s| s.started) {
        host_broadcast_lobby();
        render_lobby();
        return;
    }
    let ended = u(|s| {
        if s.players.len() < 2 {
            s.started = false;
            s.winner_id = s.players.first().map(|p| p.id.clone());
            return Some(s.winner_id.clone());
        }
        // Everyone after the removed seat shifts left; keep the turn in place.
        if idx < s.turn_index {
            s.turn_index -= 1;
        }
        if s.turn_index >= s.players.len() {
            s.turn_index = 0;
        }
        None
    });
    if let Some(Some(w)) = &ended {
        rtc::broadcast(json!({ "type": "uno-over", "winnerId": w, "winnerName": name_of(w) }));
    }
    host_sync();
}

fn host_kick(pid: &str) {
    if !is_host() || pid == me() {
        return;
    }
    let Some(name) = u(|s| s.players.iter().find(|p| p.id == pid).map(|p| p.name.clone())) else { return };
    if !pid.starts_with("bot-") {
        rtc::broadcast_to(pid, json!({ "type": "uno-kick" }));
    }
    toast::info(&format!("{name} oyundan atıldı."));
    host_remove_player(pid);
}

pub fn on_peer_left(peer_id: &str) {
    let (host, me) = (u(|s| s.host.clone()), me());
    let Some(host) = host else { return };
    if peer_id == host {
        if host != me {
            toast::warn("Kurucu bağlantısı koptu, UNO kapatıldı.");
            close_local();
            leave_dead_lobby();
        }
        return;
    }
    if host == me {
        host_remove_player(peer_id);
    }
}

/// Host only: bring a late joiner up to date.
pub fn sync_new_peer(peer_id: &str) {
    if !is_host() {
        return;
    }
    let msg = u(|s| {
        if s.started {
            state_msg(s, false, false)
        } else {
            lobby_msg(s)
        }
    });
    rtc::broadcast_to(peer_id, msg);
}

pub fn close_local() {
    u(|s| {
        dom::clear_timeout(s.bot_timer);
        let max = s.max_players;
        let rules = s.rules.clone();
        *s = Uno { max_players: max, rules, ..Uno::default() };
    });
    dom::class_id("uno-settings", "hidden", true);
    if let Some(card) = dom::by_id("uno-card").filter(|c| !dom::has_class(c, "hidden")) {
        if focus::focused().is_some_and(|f| f.id() == "uno-card") {
            focus::toggle_focus(&card);
        }
        dom::add_class(&card, "hidden");
    }
    show_view("uno-lobby");
}

/// closeAllCards: the lobby view comes back and the session state resets.
pub fn on_close_all() {
    u(|s| {
        s.host = None;
        s.started = false;
        s.joined = false;
        s.players.clear();
        s.hand.clear();
        s.hands.clear();
        s.winner_id = None;
    });
    dom::class_id("uno-game", "hidden", true);
    dom::class_id("uno-over", "hidden", true);
    dom::class_id("uno-lobby", "hidden", false);
}

/// Lobby glue: who hosts, and whether we already joined.
pub fn set_host(host_id: &str, joined: bool) {
    u(|s| {
        s.host = Some(host_id.to_string());
        if joined {
            s.joined = true;
        }
    });
}

fn coerce_rules(v: &Value) -> Rules {
    serde_json::from_value(v.clone()).unwrap_or_default()
}

fn parse_list<T: serde::de::DeserializeOwned>(v: &Value, limit: usize) -> Vec<T> {
    v.as_array().map(|a| a.iter().filter(|x| x.is_object()).take(limit).filter_map(|x| serde_json::from_value(x.clone()).ok()).collect()).unwrap_or_default()
}

pub fn handle_message(peer_id: &str, msg: &Value) {
    let me = me();
    let host = u(|s| s.host.clone());
    let i_host = host.as_deref() == Some(me.as_str());
    let from_host = host.as_deref().is_none_or(|h| h == peer_id);
    match msg["type"].as_str().unwrap_or("") {
        "uno-lobby" => {
            // Only the host itself may announce its lobby.
            if i_host || msg["host"].as_str() != Some(peer_id) {
                return;
            }
            let started = msg["started"].as_bool().unwrap_or(false);
            u(|s| {
                s.host = Some(peer_id.to_string());
                s.started = started;
                if let Some(m) = msg["maxPlayers"].as_u64().filter(|m| (1..=12).contains(m)) {
                    s.max_players = m as usize;
                }
                if msg["rules"].is_object() {
                    s.rules = coerce_rules(&msg["rules"]);
                }
                s.players = sanitize_players(&msg["players"]);
            });
            if !started {
                open_card();
                if u(|s| s.joined) {
                    if !spectating() && ensure_me_listed() {
                        send_join();
                    }
                    render_lobby();
                } else {
                    render_lobby();
                    focus::show_inactive_overlay("uno-card", "UNO", join_as_guest);
                }
            }
        }
        "uno-join" => {
            if !i_host {
                return;
            }
            // "İzle" ile gelen oyuncu yapılmaz (eski sürümler yine uno-join yollar).
            let in_list = |l: &Value, k: &str| l[k].as_array().is_some_and(|a| a.iter().any(|p| p["id"].as_str() == Some(peer_id)));
            let watcher = crate::lobbies::active_lobby().is_some_and(|l| in_list(&l, "spectators") && !in_list(&l, "players"));
            if watcher || u(|s| s.started) {
                sync_new_peer(peer_id);
                return;
            }
            let added = u(|s| {
                let already = s.players.iter().any(|p| p.id == peer_id);
                if !already && s.players.len() >= s.max_players {
                    return false;
                }
                if !already {
                    let name = msg["name"].as_str().filter(|n| !n.is_empty()).map(|n| crate::util::trunc(n, 40)).unwrap_or_else(|| "?".into());
                    s.players.push(Player { id: peer_id.into(), name, count: 0, is_bot: false });
                }
                true
            });
            if added {
                host_broadcast_lobby();
                render_lobby();
            } else {
                // Masa dolu: sessizce yok sayılan kişi sonsuza dek bekliyordu.
                rtc::broadcast_to(peer_id, json!({ "type": "uno-kick", "reason": "full" }));
            }
        }
        "uno-play" if i_host => {
            if let Ok(card) = serde_json::from_value::<Card>(msg["card"].clone()) {
                host_apply_play(peer_id, &card, msg["color"].as_str());
            }
        }
        "uno-draw" if i_host => host_apply_draw(peer_id),
        "uno-keep" if i_host => host_apply_keep(peer_id),
        "uno-state" => {
            // Game state is only accepted from the host.
            if i_host || !from_host {
                return;
            }
            let started = msg["started"].as_bool().unwrap_or(false);
            let winner = msg["winnerId"].as_str().map(str::to_string);
            u(|s| {
                s.started = started;
                s.players = sanitize_players(&msg["players"]);
                s.turn_id = msg["turnId"].as_str().map(str::to_string);
                s.dir = msg["dir"].as_i64().map(|d| if d < 0 { -1 } else { 1 }).unwrap_or(1);
                s.color = msg["color"].as_str().map(str::to_string);
                s.top = serde_json::from_value(msg["top"].clone()).ok();
                s.pile = if msg["pile"].is_array() { parse_list(&msg["pile"], 10) } else { s.top.clone().into_iter().collect() };
                s.play_seq = msg["playSeq"].as_u64().unwrap_or(0);
                s.action_seq = msg["actionSeq"].as_u64().unwrap_or(0);
                s.events = parse_list(&msg["events"], 16);
                s.winner_id = winner.clone();
                if msg["rules"].is_object() {
                    s.rules = coerce_rules(&msg["rules"]);
                }
                s.pending_count = msg["pendingCount"].as_u64().unwrap_or(0) as u32;
                s.pending_kind = msg["pendingKind"].as_str().map(str::to_string);
                s.await_id = msg["awaitId"].as_str().map(str::to_string);
            });
            render_settings();
            open_card();
            render_current();
        }
        "uno-hand" => {
            if i_host || !from_host {
                return;
            }
            let hand = parse_list(&msg["hand"], 120);
            u(|s| s.hand = hand);
            if u(|s| s.started) {
                render_game();
            }
        }
        "uno-uno" => {
            let name = msg["name"].as_str().map(str::to_string).unwrap_or_else(|| name_of(msg["id"].as_str().unwrap_or("")));
            toast::ok(&format!("{name}: UNO!"));
        }
        "uno-over" => {
            if !from_host {
                return;
            }
            u(|s| {
                s.started = false;
                s.winner_id = msg["winnerId"].as_str().map(str::to_string);
            });
            open_card();
            render_over();
        }
        "uno-leave" => {
            if host.as_deref() == Some(peer_id) {
                toast::warn("Kurucu ayrıldı, UNO kapatıldı.");
                close_local();
                leave_dead_lobby();
            } else if i_host {
                // Oyuncu kapattı: listeden düşmezse sıra onda takılı kalıyordu.
                host_remove_player(peer_id);
            }
        }
        "uno-kick" => {
            if host.as_deref() != Some(peer_id) {
                return;
            }
            toast::warn(if msg["reason"].as_str() == Some("full") { "Koltuklar dolu." } else { "Kurucu seni UNO oyunundan attı." });
            if state::with(|s| s.active_lobby_id.is_some()) {
                crate::lobbies::leave_active_lobby();
            }
            close_local();
        }
        "uno-rules" => {
            if host.as_deref() != Some(peer_id) {
                return;
            }
            u(|s| s.rules = coerce_rules(&msg["rules"]));
            render_settings();
            toast::info("Kurucu oyun kurallarını güncelledi.");
        }
        _ => {}
    }
}

pub fn init() {
    dom::on_click("act-uno", |_| {
        let me = me();
        match u(|s| s.host.clone()).filter(|h| *h != me) {
            Some(_) => {
                open_card();
                u(|s| s.joined = true);
                if !spectating() {
                    ensure_me_listed();
                    send_join();
                }
                render_lobby();
            }
            None => become_host(),
        }
    });
    dom::on_click("uno-close", |_| {
        let host = u(|s| s.host.clone());
        if host.as_deref() == Some(me().as_str()) {
            rtc::broadcast(json!({ "type": "uno-leave" }));
        } else if let Some(h) = host {
            rtc::broadcast_to(&h, json!({ "type": "uno-leave" }));
        }
        if state::with(|s| s.active_lobby_id.is_some()) {
            crate::lobbies::leave_active_lobby();
        }
        close_local();
    });
    dom::on_click("uno-start", |_| host_start());
    dom::on_click("uno-add-bot", |_| add_bot());
    if let Some(list) = dom::by_id("uno-players") {
        dom::on_el(&list, "click", |e| {
            if let Some(k) = dom::closest(&e, "[data-uno-kick]") {
                e.stop_propagation();
                host_kick(&dom::data(&k, "unoKick").unwrap_or_default());
            }
        });
    }
    if let Some(hand) = dom::by_id("uno-hand") {
        dom::on_el(&hand, "click", |e| {
            if let Some(c) = dom::closest(&e, "[data-uno-card]") {
                if let Some(i) = dom::data(&c, "unoCard").and_then(|v| v.parse().ok()) {
                    play_from_hand(i);
                }
            }
        });
    }
    if let Some(p) = dom::by_id("uno-color-picker") {
        let p2 = p.clone();
        dom::on_el(&p, "click", move |e| {
            let Some(sw) = dom::closest(&e, ".u-swatch") else { return };
            dom::add_class(&p2, "hidden");
            if let Some(cb) = PICK.with(|x| x.borrow_mut().take()) {
                cb(dom::data(&sw, "color").unwrap_or_else(|| COLORS[0].into()));
            }
        });
    }
    dom::on_click("uno-settings-btn", |_| {
        render_settings();
        dom::class_id("uno-settings", "hidden", false);
    });
    dom::on_click("uno-settings-close", |_| dom::class_id("uno-settings", "hidden", true));
    dom::on_id("uno-rule-stack", "change", |_| host_set_rule("stack", "", dom::checked("uno-rule-stack")));
    dom::on_id("uno-rule-block", "change", |_| host_set_rule("block", "", dom::checked("uno-rule-block")));
    dom::on_id("uno-rule-startcards", "change", |_| {
        let v = dom::by_id_as::<web_sys::HtmlSelectElement>("uno-rule-startcards").map(|s| s.value()).unwrap_or_default();
        host_set_rule("startCards", &v, false);
    });
    dom::on_click("uno-draw-play", |_| {
        let me = me();
        if u(|s| s.await_id.as_deref() != Some(me.as_str())) {
            return;
        }
        let n = u(|s| s.hand.len());
        if n > 0 {
            play_from_hand(n - 1);
        }
    });
    dom::on_click("uno-draw-keep", |_| request_keep());
    dom::on_id("uno-max", "change", |_| {
        if !is_host() {
            return;
        }
        let Some(sel) = dom::by_id_as::<web_sys::HtmlSelectElement>("uno-max") else { return };
        let v = sel.value().parse::<usize>().unwrap_or(4).clamp(2, 8).max(u(|s| s.players.len()));
        u(|s| s.max_players = v);
        sel.set_value(&v.to_string());
        host_broadcast_lobby();
        render_lobby();
    });
    dom::on_click("uno-deck", |_| request_draw());
    dom::on_click("uno-replay", |_| {
        if !is_host() {
            return;
        }
        u(|s| {
            s.started = false;
            s.winner_id = None;
            s.hand.clear();
        });
        render_lobby();
        host_broadcast_lobby();
    });
}
