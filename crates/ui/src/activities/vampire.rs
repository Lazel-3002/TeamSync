//! Vampire-Villager: host-authoritative hidden-role game (night actions, day
//! council chat, votes with a run-off, hunter shot, executioner) with
//! Ollama-driven bots. A bot's brain (role, memory, beliefs, rewards) lives
//! only on its operator's computer; the host forwards roles and private
//! results to that operator (port of js/vampire-villager.js).

use crate::shell::ui::{icon, icon_stroke};
use crate::{dom, focus, rtc, state, storage, toast};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use wasm_bindgen::JsCast;

const SPECIALS: [&str; 9] = ["seer", "oracle", "fool", "doctor", "healer", "hunter", "warrior", "spy", "executioner"];
const NIGHT_ROLES: [&str; 6] = ["vampire", "doctor", "seer", "oracle", "fool", "spy"];
const CHAT_LIMIT: usize = 100;
const MAX_PLAYERS: usize = 10;
const BOT_PREFIX: &str = "vvbot-";
const OLLAMA_BASE_KEY: &str = "teamsync_vv_ollama_base";
const OLLAMA_MODEL_KEY: &str = "teamsync_vv_ollama_model";
const DEFAULT_MODEL: &str = "gemma3:1b";
const BOT_CHAT_COOLDOWN: f64 = 6500.0;
const BOT_REPLY_COOLDOWN: f64 = 2500.0;
const BOT_GLOBAL_GAP: f64 = 2500.0;
const MEMORY_LIMIT: usize = 60;
const DEFAULT_PERSONA: &str = "Sakin ama şüpheci bir oyuncusun. Kısa, doğal ve tutarlı konuşursun.";
const BOT_LANGS: [&str; 13] = ["tr", "en", "de", "es", "fr", "pt-BR", "ru", "ar", "kk", "tk", "mn", "zh-CN", "ja"];

fn role_info(role: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match role {
        "vampire" => ("Vampir", "vampire", "Her gece vampir takımıyla bir hedef seçer."),
        "villager" => ("Köylü", "village", "Gündüz tartışır ve vampirleri oylamayla bulmaya çalışır."),
        "seer" => ("Büyücü", "village", "Her gece bir oyuncunun tam rolünü öğrenir."),
        "oracle" => ("Kâhin", "village", "Her gece bir oyuncunun vampir tarafında olup olmadığını öğrenir."),
        "fool" => ("Deli Köylü", "village", "Her gece bir kişiyi araştırır; ancak aldığı taraf bilgisi her zaman ters çıkar."),
        "doctor" => ("Doktor", "village", "Her gece bir oyuncuyu korur; aynı hedefi iki gece üst üste seçemez."),
        "healer" => ("Şifacı", "village", "Oyun boyunca bir kez elenmiş bir oyuncuyu hayata döndürür."),
        "hunter" => ("Avcı", "village", "Elendiğinde bir kişiye son atış yapar."),
        "warrior" => ("Savaşçı", "village", "Oyun boyunca bir kez gece saldırısı yapabilir."),
        "spy" => ("Casus", "village", "Her gece bir oyuncunun vampir tarafında olup olmadığını öğrenir."),
        "executioner" => ("Cellat", "independent", "Gizli hedefi gündüz oylamasıyla sürülürse tek başına kazanır."),
        _ => return None,
    })
}
fn role_name(r: &str) -> &'static str {
    role_info(r).map(|i| i.0).unwrap_or("Bilinmiyor")
}
fn role_team(r: &str) -> &'static str {
    role_info(r).map(|i| i.1).unwrap_or("unknown")
}
fn role_desc(r: &str) -> &'static str {
    role_info(r).map(|i| i.2).unwrap_or("")
}
fn role_art(r: &str) -> (&'static str, &'static str) {
    match r {
        "vampire" => ("♜", "KAN YEMİNİ"),
        "villager" => ("⌂", "KÖY HALKI"),
        "seer" => ("✦", "GİZLİ BİLGİ"),
        "oracle" => ("◉", "KEHANET"),
        "fool" => ("◌", "ÇARPIK SEZGİ"),
        "doctor" => ("✚", "KORUYUCU"),
        "healer" => ("❋", "TEK KULLANIM"),
        "hunter" => ("⌖", "SON ATIŞ"),
        "warrior" => ("⚔", "TEK KULLANIM"),
        "spy" => ("◇", "GÖZLEMCİ"),
        "executioner" => ("†", "BAĞIMSIZ"),
        _ => ("◆", "GİZLİ ROL"),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    #[serde(deserialize_with = "de_str")]
    vampire_count: String,
    preset: String,
    phase_seconds: f64,
    seer: bool,
    oracle: bool,
    fool: bool,
    doctor: bool,
    healer: bool,
    hunter: bool,
    warrior: bool,
    spy: bool,
    executioner: bool,
}

fn de_str<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        _ => "auto".into(),
    })
}

impl Default for Settings {
    fn default() -> Self {
        Settings { vampire_count: "auto".into(), preset: "balanced".into(), phase_seconds: 0.0, seer: true, oracle: false, fool: false, doctor: true, healer: false, hunter: true, warrior: false, spy: false, executioner: false }
    }
}

impl Settings {
    fn get(&self, k: &str) -> bool {
        match k {
            "seer" => self.seer,
            "oracle" => self.oracle,
            "fool" => self.fool,
            "doctor" => self.doctor,
            "healer" => self.healer,
            "hunter" => self.hunter,
            "warrior" => self.warrior,
            "spy" => self.spy,
            "executioner" => self.executioner,
            _ => false,
        }
    }
    fn set(&mut self, k: &str, v: bool) {
        match k {
            "seer" => self.seer = v,
            "oracle" => self.oracle = v,
            "fool" => self.fool = v,
            "doctor" => self.doctor = v,
            "healer" => self.healer = v,
            "hunter" => self.hunter = v,
            "warrior" => self.warrior = v,
            "spy" => self.spy = v,
            "executioner" => self.executioner = v,
            _ => {}
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Player {
    id: String,
    name: String,
    alive: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    is_bot: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    operator_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    model: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    persona: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    language: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Named {
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMsg {
    id: String,
    sender_id: String,
    name: String,
    text: String,
    sent_at: f64,
}

#[derive(Clone, Debug)]
struct Intel {
    round: u32,
    message: String,
}

#[derive(Clone, Debug, Default)]
struct Actions {
    vampire: IndexMap<String, String>,
    votes: IndexMap<String, String>,
    single: HashMap<String, (String, String)>,
}

#[derive(Clone, Debug, Default)]
struct Game {
    host: Option<String>,
    started: bool,
    phase: String,
    round: u32,
    players: Vec<Player>,
    roles: HashMap<String, String>,
    local_role: Option<String>,
    local_teammates: Vec<Named>,
    local_doctor_last: Option<String>,
    private_intel: Vec<Intel>,
    doctor_history: HashMap<String, String>,
    settings: Settings,
    actions: Actions,
    used_healer: bool,
    used_warrior: bool,
    execution_targets: HashMap<String, String>,
    winner_id: Option<String>,
    winner_team: Option<String>,
    pending_hunter: Option<String>,
    /// Avcı oylamayla sürüldü: atıştan sonra yeni gün değil gece gelir.
    hunter_from_vote: bool,
    phase_ends_at: f64,
    vote_attempt: u32,
    vote_candidates: Option<Vec<String>>,
    last_elimination: Option<Value>,
    private_note: String,
    log: Vec<String>,
    chat: Vec<ChatMsg>,
    vote_count: Option<usize>,
    revealed_roles: Option<Vec<Value>>,
}

fn blank() -> Game {
    Game { phase: "lobby".into(), ..Default::default() }
}

#[derive(Clone, Debug, Default)]
struct Belief {
    score: i32,
    evidence: Vec<(String, String)>,
}

#[derive(Default)]
struct Brains {
    busy: HashSet<String>,
    acted_key: HashMap<String, String>,
    last_chat_at: HashMap<String, f64>,
    ollama: HashMap<String, (String, String, Vec<String>)>,
    last_answered: HashMap<String, String>,
    global_chat_at: f64,
    chat_cursor: usize,
    chat_phase_key: String,
    memory: HashMap<String, Vec<(u32, String, String, String)>>,
    beliefs: HashMap<String, HashMap<String, Belief>>,
    roles: HashMap<String, String>,
    teammates: HashMap<String, Vec<String>>,
    doctor_last: HashMap<String, String>,
    processed_claims: HashMap<String, Vec<String>>,
    rewards: HashMap<String, i32>,
    outcome_key: String,
}

thread_local! {
    static G: RefCell<Game> = RefCell::new(blank());
    static B: RefCell<Brains> = RefCell::new(Brains::default());
    static PHASE_TIMER: Cell<i32> = const { Cell::new(0) };
    static REVEAL_TIMER: Cell<i32> = const { Cell::new(0) };
    static REVEAL_KEY: RefCell<Option<String>> = const { RefCell::new(None) };
    static SELECTIONS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static SELECTED_BOT: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn g<R>(f: impl FnOnce(&mut Game) -> R) -> R {
    G.with(|x| f(&mut x.borrow_mut()))
}
fn b<R>(f: impl FnOnce(&mut Brains) -> R) -> R {
    B.with(|x| f(&mut x.borrow_mut()))
}
fn me() -> String {
    state::my_id()
}
fn is_bot_id(id: &str) -> bool {
    id.starts_with(BOT_PREFIX)
}
fn host() -> bool {
    g(|x| x.host.as_deref() == Some(me().as_str()))
}
fn esc(s: &str) -> String {
    dom::esc(s)
}
fn el(id: &str) -> Option<web_sys::HtmlElement> {
    dom::by_id(id)
}
fn player(id: &str) -> Option<Player> {
    g(|x| x.players.iter().find(|p| p.id == id).cloned())
}
fn pname(id: &str) -> String {
    player(id).map(|p| p.name).unwrap_or_default()
}
fn alive() -> Vec<Player> {
    g(|x| x.players.iter().filter(|p| p.alive).cloned().collect())
}
fn alive_count() -> usize {
    g(|x| x.players.iter().filter(|p| p.alive).count())
}
fn mine() -> Option<Player> {
    player(&me())
}
fn role_of(id: &str) -> Option<String> {
    g(|x| x.roles.get(id).cloned())
}
fn note(msg: String) {
    g(|x| {
        x.log.insert(0, msg);
        x.log.truncate(9);
    });
}
fn recommended_vampires(n: usize) -> usize {
    if n <= 5 {
        1
    } else if n <= 7 {
        2
    } else {
        (n / 3).max(2)
    }
}
fn active_lobby() -> Option<Value> {
    state::with(|s| {
        let id = s.active_lobby_id.clone()?;
        s.lobbies.iter().find(|l| l["id"] == json!(id) && l["activity"] == "vampire").cloned()
    })
}
fn lobby_players() -> Vec<Value> {
    active_lobby().and_then(|l| l["players"].as_array().cloned()).unwrap_or_default()
}
fn is_lobby_player(id: &str) -> bool {
    lobby_players().iter().any(|p| p["id"].as_str() == Some(id))
}
fn can_see_chat() -> bool {
    !state::with(|s| s.spectating) && is_lobby_player(&me())
}
fn can_use_chat() -> bool {
    can_see_chat() && (!g(|x| x.started) || (mine().is_some_and(|m| m.alive) && g(|x| x.phase == "day" || x.phase == "vote")))
}
fn mutate_lobby(f: impl FnOnce(&mut Value)) {
    state::with_mut(|s| {
        let Some(id) = s.active_lobby_id.clone() else { return };
        if let Some(l) = s.lobbies.iter_mut().find(|l| l["id"] == json!(id)) {
            f(l);
        }
    });
}
fn initials(name: &str) -> String {
    name.split_whitespace().take(2).filter_map(|p| p.chars().next()).flat_map(|c| crate::util::tr_upper(c).chars().collect::<Vec<_>>()).collect()
}
fn lang_name(code: &str) -> String {
    crate::i18n::with(|i| i.meta.get(code).map(|m| m.name.clone())).unwrap_or_else(|| {
        match code {
            "en" => "English",
            "de" => "Deutsch",
            "es" => "Español",
            "fr" => "Français",
            "pt-BR" => "Português (Brasil)",
            "ru" => "Русский",
            "ar" => "العربية",
            "kk" => "Қазақша",
            "tk" => "Türkmençe",
            "mn" => "Монгол",
            "zh-CN" => "简体中文",
            "ja" => "日本語",
            _ => "Türkçe",
        }
        .into()
    })
}
fn bot_lang(p: &Player) -> String {
    if BOT_LANGS.contains(&p.language.as_str()) { p.language.clone() } else { "tr".into() }
}

// ---------------------------------------------------------------- bot brain

fn ollama_base() -> String {
    storage::get(OLLAMA_BASE_KEY).filter(|s| !s.is_empty()).unwrap_or_else(|| "http://localhost:11434".into()).trim_end_matches('/').to_string()
}

fn default_model() -> String {
    match storage::get(OLLAMA_MODEL_KEY).filter(|s| !s.is_empty()) {
        // Older builds saved a tag Ollama never had: migrate it.
        Some(s) if s == "gemma3:e2b" => {
            storage::set(OLLAMA_MODEL_KEY, DEFAULT_MODEL);
            DEFAULT_MODEL.into()
        }
        Some(s) => s,
        None => DEFAULT_MODEL.into(),
    }
}

fn bot_role_of(id: &str) -> Option<String> {
    role_of(id).or_else(|| b(|x| x.roles.get(id).cloned()))
}

fn known_vampires(bot: &str) -> HashSet<String> {
    if bot_role_of(bot).as_deref() != Some("vampire") {
        return HashSet::new();
    }
    if host() {
        return g(|x| x.players.iter().filter(|p| x.roles.get(&p.id).map(String::as_str) == Some("vampire")).map(|p| p.id.clone()).collect());
    }
    let mut s: HashSet<String> = b(|x| x.teammates.get(bot).cloned().unwrap_or_default()).into_iter().collect();
    s.insert(bot.to_string());
    s
}

fn add_memory(bot: &str, text: &str, kind: &str) {
    if text.is_empty() {
        return;
    }
    let (round, phase) = g(|x| (x.round, x.phase.clone()));
    let t: String = text.chars().take(400).collect();
    b(|x| {
        let list = x.memory.entry(bot.to_string()).or_default();
        if list.iter().any(|(r, p, _, tx)| *tx == t && *r == round && *p == phase) {
            return;
        }
        list.push((round, phase, kind.to_string(), t));
        let n = list.len();
        if n > MEMORY_LIMIT {
            list.drain(0..n - MEMORY_LIMIT);
        }
    });
}

fn memory_lines(bot: &str) -> Vec<String> {
    b(|x| x.memory.get(bot).map(|l| l.iter().map(|(r, p, _, t)| format!("[{r}. tur/{p}] {t}")).collect()).unwrap_or_default())
}

fn remember_belief(bot: &str, target: &str, delta: f64, reason: &str, source: &str) {
    if target.is_empty() || bot == target || !player(bot).is_some_and(|p| p.is_bot) {
        return;
    }
    let d = delta.clamp(-100.0, 100.0) as i32;
    b(|x| {
        let e = x.beliefs.entry(bot.to_string()).or_default().entry(target.to_string()).or_default();
        e.score = (e.score + d).clamp(-100, 100);
        if !reason.is_empty() {
            e.evidence.push((reason.chars().take(180).collect(), source.to_string()));
            let n = e.evidence.len();
            if n > 5 {
                e.evidence.drain(0..n - 5);
            }
        }
    });
}

fn belief(bot: &str, target: &str) -> Belief {
    b(|x| x.beliefs.get(bot).and_then(|m| m.get(target)).cloned()).unwrap_or_default()
}

fn belief_summary(bot: &str) -> String {
    let lines: Vec<String> = g(|x| x.players.clone())
        .into_iter()
        .filter(|p| p.id != bot)
        .map(|p| {
            let bl = belief(bot, &p.id);
            let latest = bl.evidence.iter().rev().take(2).rev().map(|(r, s)| format!("{s}: {r}")).collect::<Vec<_>>().join(" | ");
            format!("{} = {}: şüphe {}/100; {}", p.id, p.name, bl.score, if latest.is_empty() { "henüz somut kanıt yok".into() } else { latest })
        })
        .collect();
    if lines.is_empty() { "(değerlendirilecek oyuncu yok)".into() } else { lines.join("\n") }
}

fn apply_decision_beliefs(bot: &str, decision: &Value) {
    let Some(list) = decision["supheler"].as_array() else { return };
    let valid: HashSet<String> = g(|x| x.players.iter().filter(|p| p.id != bot).map(|p| p.id.clone()).collect());
    for item in list.iter().take(3) {
        let Some(t) = item["targetId"].as_str().filter(|t| valid.contains(*t)) else { continue };
        // A chat reading is not proof: one decision moves a belief ≤ 20 points.
        let d = item["delta"].as_f64().unwrap_or(0.0).clamp(-20.0, 20.0);
        remember_belief(bot, t, d, item["neden"].as_str().unwrap_or("Sohbet ve davranış değerlendirmesi"), "çıkarım");
    }
}

fn mention_key(v: &str) -> String {
    v.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

fn fold(v: &str) -> String {
    let s = teamsync_core::filter::strip_diacritics(&v.to_lowercase());
    let s: String = s.chars().map(|c| match c {
        'ç' | 'ć' | 'č' => 'c',
        'ğ' => 'g',
        'ı' => 'i',
        'ö' => 'o',
        'ş' | 'š' => 's',
        'ü' => 'u',
        c if c.is_alphanumeric() || c == '?' => c,
        _ => ' ',
    })
    .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn mentions_player(text: &str, name: &str) -> bool {
    let (t, n) = (text.to_lowercase(), name.to_lowercase());
    let n = n.trim();
    let compact = mention_key(name);
    (n.chars().count() >= 3 && t.contains(n)) || (compact.chars().count() >= 3 && mention_key(&t).contains(&compact))
}

fn any_of(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

struct Claim {
    denial: bool,
    accusation: bool,
    has_evidence: bool,
    baseless: bool,
    targets: Vec<Player>,
}

fn analyze_claim(m: &ChatMsg) -> Claim {
    let text = m.text.to_lowercase();
    let f = fold(&text);
    let targets: Vec<Player> = alive().into_iter().filter(|p| p.id != m.sender_id && mentions_player(&text, &p.name)).collect();
    let denial = any_of(&f, &["vampir degil", "katil degil", "suclu degil", "suphelenmiyorum", "supelenmiyorum", "masum", "temiz", "guveniyorum", "guvenilir", "iyi biri", "koylu", "innocent", "not a vampire", "not vampire", "i trust", "no es vampiro", "inocente", "pas vampire", "unschuldig"]);
    let strong = any_of(
        &f,
        &["vampir", "katil", "oldur", "suphe", "supel", "supe duy", "yalan", "suclu", "hain", "oy ver", "atalim", "surgun", "killer", "murderer", "suspect", "suspicious", "vampire", "liar", "guilty", "vote for", "vote out", "vampiro", "sospech", "culpable", "mentiro", "menteur", "verdachtig", "lugner"],
    );
    let weak = !targets.is_empty()
        && any_of(&f, &["bence", "sanirim", "galiba", "olabilir", "kesin o", "gibi geliyor", "guven vermiyo", "guvenmiyorum", "icime sinmi", "sessiz", "garip", "tuhaf", "i think", "maybe", "probably", "dont trust", "doesnt feel right"]);
    let accusation = !denial && (strong || weak);
    let has_evidence = any_of(
        &f,
        &["cunku", "nedeni", "sebebi", "kanit", "oyunu", "oy verdi", "oy degist", "gece", "once", "sonra", "dedi", "soyledi", "celis", "savun", "koru", "hedef", "oldu", "sonuc", "sessiz", "guven vermiyor", "because", "voted", "last night", "said", "changed", "contradict"],
    );
    Claim { denial, accusation, has_evidence, baseless: accusation && !targets.is_empty() && !has_evidence, targets }
}

fn apply_persuasion(bot: &Player, m: &ChatMsg) {
    let (started, phase) = g(|x| (x.started, x.phase.clone()));
    if !started || !(phase == "day" || phase == "vote") || m.sender_id == bot.id {
        return;
    }
    let seen = b(|x| {
        let l = x.processed_claims.entry(bot.id.clone()).or_default();
        if l.contains(&m.id) {
            return true;
        }
        l.push(m.id.clone());
        if l.len() > 80 {
            let n = l.len();
            l.drain(0..n - 60);
        }
        false
    });
    if seen {
        return;
    }
    let c = analyze_claim(m);
    if !c.accusation && !c.denial {
        return;
    }
    let speaker = belief(&bot.id, &m.sender_id).score as f64;
    let cred = (1.0 - speaker / 160.0).clamp(0.35, 1.25);
    let known = known_vampires(&bot.id);
    for t in c.targets.iter().filter(|t| t.id != bot.id) {
        if known.contains(&t.id) {
            continue;
        }
        let base = if c.accusation { if c.has_evidence { 14.0 } else { 3.0 } } else { -10.0 };
        let snippet: String = m.text.chars().take(110).collect();
        remember_belief(&bot.id, &t.id, (base * cred).round(), &format!("{}: “{snippet}”", m.name), "sohbet iddiası");
        add_memory(
            &bot.id,
            &format!(
                "{}, {} hakkında {} sundu; bunu kesin bilgi değil, tartışma sinyali olarak değerlendirdin.",
                m.name,
                t.name,
                if c.accusation { if c.has_evidence { "gerekçeli bir suçlama" } else { "kanıtsız bir suçlama" } } else { "savunucu bir iddia" }
            ),
            "ikna",
        );
    }
    if c.baseless && !known.contains(&m.sender_id) {
        let names = c.targets.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(", ");
        remember_belief(&bot.id, &m.sender_id, 10.0, &format!("{}, {names} hakkında somut olay göstermeden kesin suçlama yaptı.", m.name), "kanıtsız suçlama");
        add_memory(&bot.id, &format!("{} somut bir gece, oy veya çelişki göstermeden suçlama yaptı; bu yüzden suçlayanın güvenilirliği azaldı.", m.name), "sosyal okuma");
    }
}

fn apply_reward(bot: &str, delta: f64, reason: &str) {
    if !player(bot).is_some_and(|p| p.is_bot) || !delta.is_finite() {
        return;
    }
    let amount = delta.round() as i32;
    let total = b(|x| {
        let t = x.rewards.entry(bot.to_string()).or_default();
        *t = (*t + amount).clamp(-500, 500);
        *t
    });
    add_memory(bot, &format!("{} {}{amount} (toplam {total}): {reason}", if amount >= 0 { "Ödül" } else { "Ceza" }, if amount >= 0 { "+" } else { "" }), "pekiştirme");
}

fn reward_bot(bot: &str, delta: i32, reason: &str) {
    let Some(p) = player(bot).filter(|p| p.is_bot) else { return };
    if !host() {
        return;
    }
    if p.operator_id == me() {
        apply_reward(bot, delta as f64, reason);
    } else {
        rtc::broadcast_to(&p.operator_id, json!({ "type": "vv-bot-reward", "botId": bot, "delta": delta, "reason": reason }));
    }
}

fn reward_outcome(team: &str, winner: Option<&str>) {
    let key = format!("{}:{team}:{}", g(|x| x.round), winner.unwrap_or(""));
    if b(|x| std::mem::replace(&mut x.outcome_key, key.clone()) == key) {
        return;
    }
    for p in g(|x| x.players.clone()).into_iter().filter(|p| p.is_bot) {
        let won = if team == "executioner" { Some(p.id.as_str()) == winner } else { role_of(&p.id).is_some_and(|r| role_team(&r) == team) };
        reward_bot(&p.id, if won { 24 } else { -16 }, if won { "Takımın oyunu kazandı; işe yarayan kararlarını koru." } else { "Takımın oyunu kaybetti; hatalı şüphe ve hedeflerini yeniden değerlendir." });
    }
}

fn clear_brains() {
    b(|x| *x = Brains::default());
}

fn remember_public_log(lines: &[String]) {
    if !g(|x| x.started) {
        return;
    }
    let me = me();
    let bots: Vec<String> = g(|x| x.players.iter().filter(|p| p.is_bot && p.operator_id == me).map(|p| p.id.clone()).collect());
    for line in lines.iter().rev() {
        for bot in &bots {
            add_memory(bot, &format!("Herkesin gördüğü olay: {line}"), "olay");
        }
    }
}

// ---------------------------------------------------------------- views

fn open_card() {
    focus::open_card_focused("vampire-card");
}

fn close_local() {
    let Some(card) = el("vampire-card").filter(|c| !dom::has_class(c, "hidden")) else { return };
    if dom::has_class(&card, "focused") {
        focus::exit_focus();
    }
    dom::add_class(&card, "hidden");
}

fn hide_reveal() {
    dom::clear_timeout(REVEAL_TIMER.with(|t| t.replace(0)));
    dom::class_id("vv-role-reveal", "hidden", true);
}

fn show_reveal(role: &str, teammates: &[Named], target_name: &str) {
    let (started, h, round) = g(|x| (x.started, x.host.clone().unwrap_or_default(), x.round));
    if !started || role_info(role).is_none() {
        return;
    }
    let key = format!("{h}:{round}:{role}");
    if REVEAL_KEY.with(|k| k.borrow().as_deref() == Some(key.as_str())) {
        return;
    }
    REVEAL_KEY.with(|k| *k.borrow_mut() = Some(key));
    let Some(ov) = el("vv-role-reveal") else { return };
    dom::set_attr(&ov, "data-role", role);
    dom::set_attr(&ov, "data-team", role_team(role));
    let (glyph, label) = role_art(role);
    dom::set_text_id("vv-reveal-eyebrow", &format!("{label} · GİZLİ ROLÜN"));
    dom::set_text_id("vv-reveal-sigil", glyph);
    dom::set_text_id("vv-reveal-title", role_name(role));
    dom::set_text_id("vv-reveal-description", role_desc(role));
    let team_text = if role == "vampire" && !teammates.is_empty() {
        format!("Vampir takımın: {}", teammates.iter().map(|t| t.name.clone()).collect::<Vec<_>>().join(", "))
    } else if !target_name.is_empty() {
        format!("Gizli hedefin: {target_name}")
    } else {
        String::new()
    };
    dom::set_text_id("vv-reveal-team", &team_text);
    dom::class_id("vv-reveal-team", "hidden", team_text.is_empty());
    dom::remove_class(&ov, "hidden");
    if let Some(c) = el("vampire-card") {
        c.set_scroll_top(0);
    }
    dom::clear_timeout(REVEAL_TIMER.with(|t| t.get()));
    REVEAL_TIMER.with(|t| t.set(dom::set_timeout(5000, hide_reveal)));
}

fn refresh_timer_label() {
    let Some(st) = el("vampire-status") else { return };
    let Some(base) = dom::data(&st, "base") else { return };
    let ends = g(|x| x.phase_ends_at);
    let left = if ends > 0.0 { ((ends - dom::now()) / 1000.0).ceil().max(0.0) as i64 } else { 0 };
    dom::set_text(&st, &if left > 0 { format!("{base} · {left} sn") } else { base });
}

fn revealed(x: &Game) -> Vec<Value> {
    x.players
        .iter()
        .map(|p| {
            let r = x.roles.get(&p.id).cloned().unwrap_or_default();
            json!({ "id": p.id, "name": p.name, "alive": p.alive, "role": r, "roleName": role_name(&r), "team": role_team(&r) })
        })
        .collect()
}

fn snapshot() -> Value {
    g(|x| {
        let players: Vec<Value> = x
            .players
            .iter()
            .map(|p| {
                if p.is_bot {
                    json!({ "id": p.id, "name": p.name, "alive": p.alive, "isBot": true, "operatorId": p.operator_id, "model": p.model, "persona": p.persona, "language": bot_lang(p) })
                } else {
                    json!({ "id": p.id, "name": p.name, "alive": p.alive })
                }
            })
            .collect();
        json!({
            "type": "vv-state", "host": x.host, "started": x.started, "phase": x.phase, "round": x.round, "settings": x.settings,
            "pendingHunterId": x.pending_hunter, "phaseEndsAt": x.phase_ends_at, "voteCount": x.actions.votes.len(),
            "voteAttempt": x.vote_attempt, "voteCandidates": x.vote_candidates, "lastElimination": x.last_elimination,
            "winnerId": x.winner_id, "winnerTeam": x.winner_team,
            "revealedRoles": if x.phase == "over" { Value::Array(revealed(x)) } else { Value::Null },
            "log": x.log, "players": players
        })
    })
}

fn publish() {
    rtc::broadcast(snapshot());
    // Oyun sürmüyorken lobi yeniden katılıma açık olsun.
    if g(|x| x.phase == "over" || x.phase == "lobby") {
        crate::lobbies::mark_waiting();
    }
    let log = g(|x| x.log.clone());
    remember_public_log(&log);
    render();
}

fn send_role(id: &str) {
    let Some((role, target_name, teammates)) = g(|x| {
        let role = x.roles.get(id)?.clone();
        let target_name = x.execution_targets.get(id).and_then(|t| x.players.iter().find(|p| p.id == *t)).map(|p| p.name.clone()).unwrap_or_default();
        let teammates: Vec<Named> = if role == "vampire" {
            x.players.iter().filter(|p| p.id != id && x.roles.get(&p.id).map(String::as_str) == Some("vampire")).map(|p| Named { id: p.id.clone(), name: p.name.clone() }).collect()
        } else {
            Vec::new()
        };
        Some((role, target_name, teammates))
    }) else {
        return;
    };
    if let Some(p) = player(id).filter(|p| p.is_bot) {
        if p.operator_id == me() {
            apply_bot_role(id, &role, &target_name, &teammates);
        } else {
            rtc::broadcast_to(&p.operator_id, json!({ "type": "vv-bot-role", "botId": id, "role": role, "targetName": target_name, "teammates": teammates }));
        }
        return;
    }
    if id == me() {
        g(|x| {
            x.local_role = Some(role.clone());
            x.local_teammates = teammates.clone();
            if !target_name.is_empty() {
                x.private_note = format!("Cellat hedefin: {target_name}. Hedefin gündüz oylamasıyla sürülürse kazanırsın.");
            }
        });
        show_reveal(&role, &teammates, &target_name);
    } else {
        rtc::broadcast_to(id, json!({ "type": "vv-role", "role": role, "targetName": target_name, "teammates": teammates }));
    }
}

fn apply_bot_role(bot: &str, role: &str, target_name: &str, teammates: &[Named]) {
    b(|x| {
        x.roles.insert(bot.into(), role.into());
        x.teammates.insert(bot.into(), teammates.iter().map(|t| t.id.clone()).collect());
    });
    for t in teammates {
        remember_belief(bot, &t.id, -100.0, &format!("{} doğrulanmış vampir takım arkadaşın", t.name), "gizli bilgi");
    }
    add_memory(bot, &format!("Gizli rolün: {}. {}", role_name(role), role_desc(role)), "rol");
    if !teammates.is_empty() {
        add_memory(bot, &format!("Vampir takım arkadaşların: {}. Onlara asla saldırma ve oy verme.", teammates.iter().map(|t| t.name.clone()).collect::<Vec<_>>().join(", ")), "rol");
    }
    if !target_name.is_empty() {
        add_memory(bot, &format!("Cellat hedefin: {target_name}. Onu gündüz oylamasıyla sürdürürsen tek başına kazanırsın."), "rol");
    }
    render();
}

/// Players only (spectators get no game or chat sync).
/// Lobby phase: the roster follows the lobby — humans who joined are added,
/// humans who left are dropped, bots stay. (1.x only picked up joiners at the
/// start, so the start button counted host + bots and two humans needed
/// three bots.)
pub fn refresh_lobby_roster() {
    if !host() || g(|x| x.started) {
        return;
    }
    let lobby = lobby_players();
    if lobby.is_empty() {
        return;
    }
    let ids: HashSet<String> = lobby.iter().filter_map(|p| p["id"].as_str().map(str::to_string)).collect();
    let changed = g(|x| {
        let before: Vec<String> = x.players.iter().map(|p| p.id.clone()).collect();
        x.players.retain(|p| p.is_bot || ids.contains(&p.id));
        for p in &lobby {
            let id = p["id"].as_str().unwrap_or("");
            if id.is_empty() || p["isBot"].as_bool() == Some(true) || x.players.iter().any(|q| q.id == id) {
                continue;
            }
            x.players.push(Player { id: id.into(), name: p["name"].as_str().unwrap_or("").into(), alive: true, ..Default::default() });
        }
        x.players.iter().map(|p| p.id.as_str()).ne(before.iter().map(String::as_str))
    });
    if changed {
        publish();
    }
}

pub fn sync_peer(id: &str) {
    if !is_lobby_player(id) {
        return;
    }
    rtc::broadcast_to(id, snapshot());
    if g(|x| x.started && x.roles.contains_key(id)) {
        send_role(id);
    }
    let chat = g(|x| x.chat.clone());
    if !chat.is_empty() {
        let tail = chat[chat.len().saturating_sub(CHAT_LIMIT)..].to_vec();
        rtc::broadcast_to(id, json!({ "type": "vv-chat-history", "messages": tail }));
    }
}

fn normalize_chat(raw: &Value) -> Option<ChatMsg> {
    let sender = raw["senderId"].as_str()?.to_string();
    let lp = lobby_players();
    let lobby_player = lp.iter().find(|p| p["id"].as_str() == Some(sender.as_str()))?;
    let text: String = raw["text"].as_str().unwrap_or("").trim().chars().take(500).collect();
    if text.is_empty() || active_lobby().is_none() {
        return None;
    }
    let sent_at = raw["sentAt"].as_f64().filter(|t| *t > 0.0).unwrap_or_else(dom::now);
    Some(ChatMsg {
        id: raw["id"].as_str().map(str::to_string).unwrap_or_else(|| format!("{sender}-{sent_at}")),
        name: lobby_player["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Oyuncu").to_string(),
        sender_id: sender,
        text,
        sent_at,
    })
}

fn render_chat() {
    let (Some(wrap), Some(form)) = (el("vv-chat-messages"), el("vv-chat-form")) else { return };
    dom::toggle_class(&form, "hidden", !can_use_chat());
    let (started, chat) = g(|x| (x.started, x.chat.clone()));
    let html = if !can_see_chat() {
        format!(
            r#"<div class="vv-chat-empty">{}</div>"#,
            if started && !mine().is_some_and(|m| m.alive) { "Elendiğin için meclis sohbetini yalnızca izleyebilirsin." } else { "Sohbet yalnızca lobide ve gündüz meclisinde açıktır." }
        )
    } else if chat.is_empty() {
        format!(r#"<div class="vv-chat-empty">{}</div>"#, if started { "Meclis açıldı. İlk iddiayı sen ortaya at." } else { "Lobi sohbeti hazır. İlk mesajı sen yaz." })
    } else {
        let me = me();
        chat.iter()
            .map(|m| {
                let time = crate::js::call(&js_sys::Date::new(&m.sent_at.into()), "toLocaleTimeString", &["tr-TR".into(), crate::jsobj! { "hour" => "2-digit", "minute" => "2-digit" }]).ok().and_then(|v| v.as_string()).unwrap_or_default();
                format!(
                    r#"<article class="vv-chat-message{}"><div class="vv-chat-meta"><span class="vv-chat-name">{}</span><time class="vv-chat-time">{time}</time></div><div class="vv-chat-text">{}</div></article>"#,
                    if m.sender_id == me { " mine" } else { "" },
                    esc(&m.name),
                    esc(&m.text)
                )
            })
            .collect()
    };
    wrap.set_inner_html(&html);
    wrap.set_scroll_top(wrap.scroll_height());
}

fn add_chat(raw: &Value) {
    let Some(m) = normalize_chat(raw) else { return };
    if g(|x| x.chat.iter().any(|c| c.id == m.id)) {
        return;
    }
    g(|x| {
        x.chat.push(m.clone());
        let n = x.chat.len();
        if n > CHAT_LIMIT {
            x.chat.drain(0..n - CHAT_LIMIT);
        }
    });
    render_chat();
    let me = me();
    for bot in g(|x| x.players.iter().filter(|p| p.is_bot && p.operator_id == me && p.id != m.sender_id).cloned().collect::<Vec<_>>()) {
        add_memory(&bot.id, &format!("{} sohbette dedi ki: {}", m.name, m.text), "sohbet");
        apply_persuasion(&bot, &m);
    }
    run_bots_if_needed();
}

fn send_chat() {
    let Some(i) = dom::input("vv-chat-input") else { return };
    if !can_use_chat() {
        return;
    }
    let text: String = i.value().trim().chars().take(500).collect();
    if text.is_empty() {
        return;
    }
    let msg = json!({ "type": "vv-chat", "id": crate::util::uuid(), "senderId": me(), "text": text, "sentAt": dom::now() });
    add_chat(&msg);
    i.set_value("");
    let me = me();
    for p in lobby_players() {
        if let Some(id) = p["id"].as_str().filter(|id| *id != me) {
            rtc::broadcast_to(id, msg.clone());
        }
    }
}

fn reset_host_lobby() {
    hide_reveal();
    REVEAL_KEY.with(|k| *k.borrow_mut() = None);
    SELECTIONS.with(|s| s.borrow_mut().clear());
    clear_brains();
    let settings = g(|x| x.settings.clone());
    let lobby: Vec<Player> = lobby_players()
        .iter()
        .map(|p| {
            let id = p["id"].as_str().unwrap_or("").to_string();
            // Botun operatörü, modeli ve kişiliği yalnız oyunda duruyor; yeni
            // lobide kaybolursa bot bir daha hiç oynamaz.
            match player(&id).filter(|q| q.is_bot) {
                Some(bot) => Player { alive: true, ..bot },
                None => Player { id, name: p["name"].as_str().unwrap_or("").into(), alive: true, ..Default::default() },
            }
        })
        .collect();
    let players = if lobby.is_empty() { vec![Player { id: me(), name: state::my_name(), alive: true, ..Default::default() }] } else { lobby };
    g(|x| {
        *x = Game { host: Some(me()), settings, players, log: vec!["Kurucu lobi kurallarını ayarlıyor. En az 4 oyuncu gerekir.".into()], ..blank() };
    });
    open_card();
    publish();
}

fn use_preset(key: &str) {
    g(|x| {
        let secs = x.settings.phase_seconds;
        let mut s = Settings::default();
        match key {
            "classic" => {}
            "chaos" => {
                for k in SPECIALS {
                    s.set(k, true);
                }
            }
            _ => {
                s.seer = true;
                s.doctor = true;
                s.hunter = true;
            }
        }
        s.preset = key.into();
        s.phase_seconds = secs;
        x.settings = s;
    });
}

fn add_bot() {
    if !host() || g(|x| x.started || x.players.len() >= MAX_PLAYERS) {
        return;
    }
    let name = {
        let used: HashSet<String> = g(|x| x.players.iter().filter(|p| p.is_bot).map(|p| p.name.clone()).collect());
        let mut i = 1;
        while used.contains(&format!("Bot {i}")) {
            i += 1;
        }
        format!("Bot {i}")
    };
    let lang = crate::i18n::lang();
    let bot = Player {
        id: format!("{BOT_PREFIX}{}", crate::util::uuid()),
        name,
        alive: true,
        is_bot: true,
        operator_id: me(),
        model: default_model(),
        persona: DEFAULT_PERSONA.into(),
        language: if BOT_LANGS.contains(&lang.as_str()) { lang } else { "tr".into() },
    };
    g(|x| x.players.push(bot.clone()));
    mutate_lobby(|l| {
        if let Some(a) = l["players"].as_array_mut() {
            a.push(json!({ "id": bot.id, "name": bot.name, "isBot": true }));
        }
    });
    crate::lobbies::sync_lobbies_list();
    publish();
    request_ollama_check(&bot.id);
}

fn remove_bot(id: &str) {
    if !host() || g(|x| x.started) || !is_bot_id(id) {
        return;
    }
    g(|x| x.players.retain(|p| p.id != id));
    mutate_lobby(|l| {
        if let Some(a) = l["players"].as_array_mut() {
            a.retain(|p| p["id"].as_str() != Some(id));
        }
    });
    crate::lobbies::sync_lobbies_list();
    b(|x| {
        x.busy.remove(id);
        x.acted_key.remove(id);
        x.last_chat_at.remove(id);
        x.last_answered.remove(id);
        x.ollama.remove(id);
        x.memory.remove(id);
        x.beliefs.remove(id);
        x.roles.remove(id);
        x.teammates.remove(id);
    });
    publish();
}

fn set_bot_field(id: &str, field: &str, value: &str) {
    if !host() || !is_bot_id(id) {
        return;
    }
    let ok = g(|x| {
        let Some(p) = x.players.iter_mut().find(|p| p.id == id) else { return false };
        match field {
            "language" => p.language = if BOT_LANGS.contains(&value) { value.into() } else { "tr".into() },
            "name" => p.name = value.into(),
            "operatorId" => p.operator_id = value.into(),
            "model" => p.model = value.into(),
            "persona" => p.persona = value.into(),
            _ => {}
        }
        true
    });
    if !ok {
        return;
    }
    if field == "name" {
        mutate_lobby(|l| {
            if let Some(p) = l["players"].as_array_mut().and_then(|a| a.iter_mut().find(|p| p["id"].as_str() == Some(id))) {
                p["name"] = json!(value);
            }
        });
        crate::lobbies::sync_lobbies_list();
    }
    publish();
}

/// Lobi kuruculuğu bize geçti. Gizli roller eski kurucuyla gitti: lobi baştan
/// kurulur.
pub fn take_host() {
    if host() || active_lobby().is_none() {
        return;
    }
    let was_started = g(|x| x.started);
    mutate_lobby(|l| {
        // Eski kurucunun botları sahipsiz kaldı.
        if let Some(a) = l["players"].as_array_mut() {
            a.retain(|p| !p["id"].as_str().is_some_and(is_bot_id));
        }
        l["status"] = json!("waiting");
    });
    crate::lobbies::sync_lobbies_list();
    reset_host_lobby();
    if was_started {
        note(crate::i18n::t("vampire.hostLeft"));
        publish();
    }
}

/// A bot's operator left: the host takes the bot over so the game never stalls.
pub fn on_peer_left(peer: &str) {
    if !host() || peer == me() {
        return;
    }
    // Son atışı beklenen avcı gitti: oyun onu sonsuza dek beklemesin.
    if g(|x| x.phase == "hunter-shot" && x.pending_hunter.as_deref() == Some(peer)) {
        note(crate::i18n::t("vampire.hunterLeft"));
        end_hunter_phase(None);
    }
    let me = me();
    let moved: Vec<(String, String)> = g(|x| {
        x.players
            .iter_mut()
            .filter(|p| p.is_bot && p.operator_id == peer)
            .map(|p| {
                p.operator_id = me.clone();
                (p.id.clone(), p.name.clone())
            })
            .collect()
    });
    if moved.is_empty() {
        return;
    }
    for (_, name) in &moved {
        note(format!("{name} adlı bot artık kurucunun bilgisayarında çalışıyor (önceki operatör ayrıldı)."));
    }
    publish();
    for (id, _) in moved {
        request_ollama_check(&id);
    }
}

// ---------------------------------------------------------------- Ollama

async fn ollama_fetch(path: &str, body: Option<String>, timeout_ms: u32) -> Result<Value, String> {
    let init = web_sys::RequestInit::new();
    if let Ok(sig) = crate::js::call(&crate::js::get(&js_sys::global(), "AbortSignal"), "timeout", &[timeout_ms.into()]) {
        init.set_signal(sig.dyn_ref::<web_sys::AbortSignal>());
    }
    if let Some(b) = body {
        init.set_method("POST");
        let h = web_sys::Headers::new().map_err(crate::js::js_err)?;
        let _ = h.set("Content-Type", "application/json");
        init.set_headers(&h);
        init.set_body(&b.into());
    }
    let resp = crate::js::await_promise(dom::window().fetch_with_str_and_init(&format!("{}{path}", ollama_base()), &init)).await.map_err(crate::js::js_err)?;
    let resp: web_sys::Response = resp.dyn_into().map_err(|_| "bad response".to_string())?;
    if !resp.ok() {
        return Err(format!("Ollama HTTP {}", resp.status()));
    }
    let json = crate::js::await_promise(resp.json().map_err(crate::js::js_err)?).await.map_err(crate::js::js_err)?;
    crate::js::from_js(json).ok_or_else(|| "bad json".into())
}

async fn ollama_decide(model: &str, system: &str, user: &str) -> Option<Value> {
    let body = json!({ "model": model, "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }], "stream": false, "format": "json", "options": { "temperature": 0.9 } });
    let data = ollama_fetch("/api/chat", Some(body.to_string()), 9000).await.ok()?;
    serde_json::from_str(data["message"]["content"].as_str().unwrap_or("{}")).ok()
}

async fn run_ollama_check(bot: Player) {
    b(|x| x.ollama.insert(bot.id.clone(), ("checking".into(), String::new(), Vec::new())));
    render();
    let (ok, detail, models) = match ollama_fetch("/api/tags", None, 6000).await {
        Ok(d) => {
            let models: Vec<String> = d["models"].as_array().map(|a| a.iter().filter_map(|m| m["name"].as_str().map(str::to_string)).collect()).unwrap_or_default();
            (true, format!("{} model bulundu", models.len()), models)
        }
        Err(e) => (false, e, Vec::new()),
    };
    b(|x| x.ollama.insert(bot.id.clone(), (if ok { "ok" } else { "error" }.into(), detail.clone(), models.clone())));
    render();
    let payload = json!({ "type": "vv-bot-ollama-status", "botId": bot.id, "ok": ok, "detail": detail, "models": models });
    let me = me();
    for p in lobby_players() {
        if let Some(id) = p["id"].as_str().filter(|id| *id != me && !is_bot_id(id)) {
            rtc::broadcast_to(id, payload.clone());
        }
    }
}

fn request_ollama_check(bot_id: &str) {
    let Some(bot) = player(bot_id).filter(|p| p.is_bot) else { return };
    if bot.operator_id == me() {
        dom::spawn(run_ollama_check(bot));
    } else {
        rtc::broadcast_to(&bot.operator_id, json!({ "type": "vv-bot-ollama-check", "botId": bot_id }));
    }
}

// ---------------------------------------------------------------- phases

fn clear_phase_timer() {
    dom::clear_timeout(PHASE_TIMER.with(|t| t.replace(0)));
    g(|x| x.phase_ends_at = 0.0);
}

fn arm_phase_timer() {
    clear_phase_timer();
    let (secs, phase, round) = g(|x| (x.settings.phase_seconds, x.phase.clone(), x.round));
    let secs = if secs.is_finite() { secs.clamp(0.0, 120.0) } else { 0.0 };
    if !host() || secs <= 0.0 || !(phase == "night" || phase == "vote") {
        return;
    }
    let ends = dom::now() + secs * 1000.0;
    g(|x| x.phase_ends_at = ends);
    let t = dom::set_timeout((secs * 1000.0) as i32, move || {
        // A queued stale callback must not resolve a newer round or phase.
        if g(|x| x.phase != phase || x.round != round || x.phase_ends_at != ends) {
            return;
        }
        if phase == "night" {
            resolve_night(true);
        } else {
            resolve_vote();
        }
    });
    PHASE_TIMER.with(|p| p.set(t));
}

fn selected_roles(count: usize, s: &Settings) -> (usize, Vec<&'static str>, Vec<&'static str>) {
    let max_v = count.saturating_sub(1).max(1);
    let vampires = match s.vampire_count.parse::<usize>() {
        Ok(n) if s.vampire_count != "auto" => n.clamp(1, max_v),
        _ => recommended_vampires(count),
    };
    let capacity = count.saturating_sub(vampires + 1);
    let on: Vec<&'static str> = SPECIALS.iter().copied().filter(|r| s.get(r)).collect();
    let special = on.iter().copied().take(capacity).collect();
    let ignored = on.iter().copied().skip(capacity).collect();
    (vampires, special, ignored)
}

fn start() {
    if !host() {
        return;
    }
    let lobby: Vec<Player> = lobby_players()
        .iter()
        .map(|p| {
            let id = p["id"].as_str().unwrap_or("").to_string();
            let existing = player(&id);
            Player { alive: true, name: p["name"].as_str().unwrap_or("").into(), ..existing.unwrap_or(Player { id: id.clone(), ..Default::default() }) }
        })
        .collect();
    if !lobby.is_empty() {
        g(|x| x.players = lobby);
    }
    g(|x| x.players.iter_mut().for_each(|p| p.alive = true));
    let n = g(|x| x.players.len());
    if n < 4 {
        return;
    }
    let settings = g(|x| x.settings.clone());
    let (v, special, _) = selected_roles(n, &settings);
    let mut bag: Vec<String> = std::iter::repeat_n("vampire".to_string(), v).chain(special.iter().map(|s| s.to_string())).collect();
    while bag.len() < n {
        bag.push("villager".into());
    }
    let mut order: Vec<Player> = g(|x| x.players.clone());
    for i in (1..order.len()).rev() {
        let j = (js_sys::Math::random() * (i + 1) as f64).floor() as usize;
        order.swap(i, j.min(i));
    }
    let roles: HashMap<String, String> = order.iter().zip(bag).map(|(p, r)| (p.id.clone(), r)).collect();
    let mut targets = HashMap::new();
    let all = g(|x| x.players.clone());
    for ex in all.iter().filter(|p| roles.get(&p.id).map(String::as_str) == Some("executioner")) {
        let cands: Vec<&Player> = all.iter().filter(|p| p.id != ex.id).collect();
        if !cands.is_empty() {
            let i = (js_sys::Math::random() * cands.len() as f64).floor() as usize;
            targets.insert(ex.id.clone(), cands[i.min(cands.len() - 1)].id.clone());
        }
    }
    hide_reveal();
    REVEAL_KEY.with(|k| *k.borrow_mut() = None);
    SELECTIONS.with(|s| s.borrow_mut().clear());
    b(|x| {
        x.doctor_last.clear();
        x.rewards.clear();
        x.outcome_key.clear();
    });
    g(|x| {
        x.roles = roles;
        x.execution_targets = targets;
        x.started = true;
        x.phase = "night".into();
        x.round = 1;
        x.actions = Actions::default();
        x.used_healer = false;
        x.used_warrior = false;
        x.doctor_history.clear();
        x.local_doctor_last = None;
        x.private_intel.clear();
        x.private_note.clear();
        x.pending_hunter = None;
        x.winner_id = None;
        x.winner_team = None;
        x.vote_attempt = 0;
        x.vote_candidates = None;
        x.last_elimination = None;
        x.log = vec![format!("{}. gece başladı. Herkes kendi gizli ekranındaki yeteneği kullanabilir.", x.round)];
    });
    mutate_lobby(|l| l["status"] = json!("playing"));
    crate::lobbies::sync_lobbies_list();
    arm_phase_timer();
    // State first, then the roles: a guest shows its role reveal only once it
    // knows the game has started (1.x sent the roles first, so guests never
    // saw the reveal — only the host did).
    publish();
    for p in g(|x| x.players.clone()) {
        send_role(&p.id);
    }
}

fn last_doctor_target(actor: &str) -> Option<String> {
    if host() {
        return g(|x| x.doctor_history.get(actor).cloned());
    }
    if actor == me() {
        return g(|x| x.local_doctor_last.clone());
    }
    b(|x| x.doctor_last.get(actor).cloned())
}

fn record_doctor_target(actor: &str, target: &str) {
    let Some(a) = player(actor) else { return };
    g(|x| x.doctor_history.insert(actor.into(), target.into()));
    if a.is_bot {
        if a.operator_id == me() {
            b(|x| x.doctor_last.insert(actor.into(), target.into()));
        } else {
            rtc::broadcast_to(&a.operator_id, json!({ "type": "vv-bot-doctor-history", "botId": actor, "targetId": target }));
        }
    } else if actor == me() {
        g(|x| x.local_doctor_last = Some(target.into()));
    } else {
        rtc::broadcast_to(actor, json!({ "type": "vv-doctor-history", "targetId": target }));
    }
}

/// Host-authoritative; each action is valid only in its own phase (a forged
/// packet cannot preload a night action).
fn set_action(actor_id: &str, action: &str, target_id: &str) -> bool {
    if !host() {
        return false;
    }
    let (Some(actor), Some(target)) = (player(actor_id), player(target_id)) else { return false };
    let phase = g(|x| x.phase.clone());
    if if action == "hunter" { phase != "hunter-shot" } else { phase != "night" } {
        return false;
    }
    let role = role_of(actor_id).unwrap_or_default();
    let (used_h, used_w, pending) = g(|x| (x.used_healer, x.used_warrior, x.pending_hunter.clone()));
    let t_alive = target.alive;
    let ok = match action {
        "vampire" => role == "vampire" && actor.alive && t_alive && role_of(target_id).as_deref() != Some("vampire"),
        "doctor" => role == "doctor" && actor.alive && t_alive && last_doctor_target(actor_id).as_deref() != Some(target_id),
        "seer" | "oracle" | "fool" | "spy" => role == action && actor.alive && t_alive,
        "healer" => role == "healer" && actor.alive && !used_h && !t_alive,
        "warrior" => role == "warrior" && actor.alive && !used_w && t_alive && target_id != actor_id,
        "hunter" => role == "hunter" && pending.as_deref() == Some(actor_id) && t_alive && target_id != actor_id,
        _ => false,
    };
    if ok {
        g(|x| {
            if action == "vampire" {
                x.actions.vampire.insert(actor_id.into(), target_id.into());
            } else {
                x.actions.single.insert(action.into(), (actor_id.into(), target_id.into()));
            }
        });
    }
    render();
    ok
}

fn direct_result(id: &str, message: &str, intel: Option<(String, f64, String)>) {
    if player(id).is_some_and(|p| p.is_bot) {
        return deliver_bot_note(id, message, intel);
    }
    let iv = intel.as_ref().map(|(t, d, r)| json!({ "targetId": t, "delta": d, "reason": r })).unwrap_or(Value::Null);
    if id == me() {
        receive_private_result(message);
    } else {
        rtc::broadcast_to(id, json!({ "type": "vv-result", "message": message, "intel": iv }));
    }
}

fn receive_private_result(message: &str) {
    g(|x| {
        x.private_note = message.into();
        x.private_intel.push(Intel { round: x.round, message: message.into() });
        let n = x.private_intel.len();
        if n > 8 {
            x.private_intel.drain(0..n - 8);
        }
    });
}

fn deliver_bot_note(bot: &str, message: &str, intel: Option<(String, f64, String)>) {
    let Some(p) = player(bot).filter(|p| p.is_bot) else { return };
    if p.operator_id == me() {
        add_memory(bot, &format!("Sana özel bilgi: {message}"), "gizli");
        if let Some((t, d, r)) = intel {
            remember_belief(bot, &t, d, if r.is_empty() { message } else { &r }, "doğrulanmış gizli bilgi");
        }
        render();
    } else {
        let iv = intel.map(|(t, d, r)| json!({ "targetId": t, "delta": d, "reason": r })).unwrap_or(Value::Null);
        rtc::broadcast_to(&p.operator_id, json!({ "type": "vv-bot-note", "botId": bot, "message": message, "intel": iv }));
    }
}

/// Returns true when a hunter died (the hunter-shot phase takes over).
fn kill(id: &str, reason: &str) -> bool {
    let Some(name) = g(|x| {
        let p = x.players.iter_mut().find(|p| p.id == id && p.alive)?;
        p.alive = false;
        Some(p.name.clone())
    }) else {
        return false;
    };
    note(format!("{name} {reason}."));
    // Bağlantısı kopmuş bir avcının atışı beklenmez.
    let reachable = is_bot_id(id) || id == me() || state::peer(id).is_some();
    if reachable && role_of(id).as_deref() == Some("hunter") {
        clear_phase_timer();
        g(|x| {
            x.pending_hunter = Some(id.into());
            x.phase = "hunter-shot".into();
        });
        direct_result(id, "Avcı olarak elendin. Son atışını seç!", None);
        return true;
    }
    false
}

fn winner() -> bool {
    if g(|x| x.winner_id.is_some()) {
        return true;
    }
    let remaining = alive();
    let vamps = remaining.iter().filter(|p| role_of(&p.id).as_deref() == Some("vampire")).count();
    let villagers = remaining.iter().filter(|p| role_of(&p.id).is_some_and(|r| role_team(&r) == "village")).count();
    let team = if vamps == 0 {
        note("Köylüler kazandı: tüm vampirler elendi.".into());
        "village"
    } else if vamps >= villagers {
        note("Vampirler kazandı: köylü sayısına eşitlendiler.".into());
        "vampire"
    } else {
        return false;
    };
    g(|x| {
        x.phase = "over".into();
        x.winner_team = Some(team.into());
    });
    clear_phase_timer();
    reward_outcome(team, None);
    true
}

fn after_night() {
    if winner() {
        return publish();
    }
    g(|x| x.phase = "day".into());
    clear_phase_timer();
    note("Gündüz başladı. Sesli sohbette tartışın, sonra kurucu oylamayı açsın.".into());
    publish();
}

fn required_local_night_action() -> Option<String> {
    let me = me();
    if !host() || g(|x| x.phase != "night") || !mine().is_some_and(|m| m.alive) {
        return None;
    }
    let role = role_of(&me)?;
    if !NIGHT_ROLES.contains(&role.as_str()) {
        return None;
    }
    let done = g(|x| if role == "vampire" { x.actions.vampire.contains_key(&me) } else { x.actions.single.get(&role).is_some_and(|(a, _)| *a == me) });
    (!done).then_some(role)
}

fn pending_local_bot_night() -> usize {
    if !host() || g(|x| x.phase != "night") {
        return 0;
    }
    let me = me();
    g(|x| x.players.clone())
        .into_iter()
        .filter(|p| p.is_bot && p.alive && p.operator_id == me)
        .filter(|p| {
            let Some(role) = bot_role_of(&p.id).filter(|r| NIGHT_ROLES.contains(&r.as_str())) else { return false };
            !g(|x| if role == "vampire" { x.actions.vampire.contains_key(&p.id) } else { x.actions.single.get(&role).is_some_and(|(a, _)| *a == p.id) })
        })
        .count()
}

fn single(action: &str) -> Option<(String, String)> {
    g(|x| x.actions.single.get(action).cloned())
}

fn resolve_night(force: bool) {
    if !host() || g(|x| x.phase != "night") {
        return;
    }
    if !force && required_local_night_action().is_some() {
        toast::warn("Önce gece hedefini seçmelisin.");
        render();
        return;
    }
    if let Some((a, t)) = single("doctor") {
        record_doctor_target(&a, &t);
    }
    if let Some((a, t)) = single("healer") {
        let revived = g(|x| {
            let p = x.players.iter_mut().find(|p| p.id == t && !p.alive)?;
            p.alive = true;
            x.used_healer = true;
            Some(p.name.clone())
        });
        if let Some(n) = revived {
            note(format!("Şifacı {n} adlı oyuncuyu hayata döndürdü."));
            reward_bot(&a, 10, &format!("{n} başarıyla hayata döndürüldü."));
        }
    }
    if let Some((a, t)) = single("seer") {
        let r = role_of(&t).unwrap_or_default();
        let n = pname(&t);
        direct_result(&a, &format!("Büyücü sonucu: {n} rolü {}.", role_name(&r)), Some((t.clone(), if r == "vampire" { 100.0 } else { -85.0 }, format!("{n} rolü doğrulanmış olarak {}", role_name(&r)))));
        reward_bot(&a, if r == "vampire" { 10 } else { 4 }, if r == "vampire" { "İncelemen bir vampiri ortaya çıkardı." } else { "İncelemen yeni ve doğrulanmış rol bilgisi sağladı." });
    }
    if let Some((a, t)) = single("oracle") {
        let vs = role_of(&t).as_deref() == Some("vampire");
        let n = pname(&t);
        direct_result(&a, &format!("Kâhin sonucu: {n} {}", if vs { "vampir tarafında." } else { "köy tarafında." }), Some((t.clone(), if vs { 100.0 } else { -75.0 }, format!("{n} tarafı doğrulandı: {}", if vs { "vampir" } else { "köy" }))));
        reward_bot(&a, if vs { 10 } else { 4 }, if vs { "Kehanetin vampir tarafındaki birini buldu." } else { "Kehanetin yeni taraf bilgisi sağladı." });
    }
    if let Some((a, t)) = single("fool") {
        let shown = if role_of(&t).as_deref() == Some("vampire") { "köy tarafında" } else { "vampir tarafında" };
        let n = pname(&t);
        direct_result(&a, &format!("Deli Köylü işareti (bilgi ters olabilir): {n} {shown}."), Some((t.clone(), 0.0, format!("{n} hakkında ters olabileceği bilinen güvenilmez işaret alındı"))));
        reward_bot(&a, 2, "Yeni bir işaret topladın; ters olabileceğini unutmadan kullan.");
    }
    if let Some((a, t)) = single("spy") {
        let vs = role_of(&t).as_deref() == Some("vampire");
        let n = pname(&t);
        direct_result(&a, &format!("Casus sonucu: {n} {}", if vs { "vampir tarafında." } else { "vampir tarafında değil." }), Some((t.clone(), if vs { 95.0 } else { -70.0 }, format!("{n} için casusluk sonucu: {}", if vs { "vampir" } else { "vampir değil" }))));
        reward_bot(&a, if vs { 10 } else { 4 }, if vs { "Casusluğun vampir tarafındaki birini buldu." } else { "Casusluğun yeni taraf bilgisi sağladı." });
    }
    // Savaşçı avcıyı vursa da gece sürer: vampirlerin saldırısı kaybolmasın.
    let mut hunter_died = false;
    if let Some((a, t)) = single("warrior") {
        g(|x| x.used_warrior = true);
        let hit = role_of(&t).as_deref() == Some("vampire");
        reward_bot(&a, if hit { 18 } else { -14 }, if hit { "Saldırın bir vampiri vurdu." } else { "Saldırın vampir olmayan bir oyuncuyu vurdu." });
        hunter_died |= kill(&t, "Savaşçının saldırısıyla elendi");
    }
    let votes = g(|x| x.actions.vampire.clone());
    let mut totals: IndexMap<String, usize> = IndexMap::new();
    for t in votes.values() {
        *totals.entry(t.clone()).or_default() += 1;
    }
    // Stable sort by count: the first inserted target wins a tie.
    let victim = totals.values().max().copied().and_then(|best| totals.iter().find(|(_, c)| **c == best).map(|(k, _)| k.clone()));
    let protected = single("doctor").map(|(_, t)| t);
    for (a, t) in &votes {
        if Some(t) != victim.as_ref() {
            reward_bot(a, -4, "Vampir takımıyla aynı hedefte birleşemedin.");
        } else if victim == protected {
            reward_bot(a, -10, "Seçtiğin kurban doktor tarafından kurtarıldı; saldırı başarısız oldu.");
        } else {
            reward_bot(a, 14, "Seçtiğin kurban gece saldırısında öldü.");
        }
    }
    if let Some((a, _)) = single("doctor") {
        let blocked = victim.is_some() && victim == protected;
        reward_bot(&a, if blocked { 14 } else { -5 }, if blocked { "Koruduğun oyuncuya gelen vampir saldırısını engelledin." } else { "Bu gece koruduğun oyuncuya vampir saldırısı gelmedi." });
    }
    match &victim {
        Some(v) if Some(v) == protected.as_ref() => note("Gece sona erdi: Doktor bir kişinin ölümünü engelledi; bu gece kimse ölmedi.".into()),
        Some(v) => hunter_died |= kill(v, "gece sona erdiğinde vampirlerin saldırısında öldü"),
        None => note("Vampirler hedef belirlemedi; gece sessiz geçti.".into()),
    }
    g(|x| x.actions = Actions::default());
    if hunter_died {
        return publish();
    }
    after_night();
}

fn hunter_shot() {
    if !host() || g(|x| x.phase != "hunter-shot") {
        return;
    }
    let Some((a, t)) = single("hunter") else { return };
    let hit = role_of(&t).as_deref() == Some("vampire");
    reward_bot(&a, if hit { 18 } else { -14 }, if hit { "Son atışın bir vampiri vurdu." } else { "Son atışın vampir olmayan bir oyuncuyu vurdu." });
    end_hunter_phase(Some(&t));
}

/// Avcının atışı bitti (ya da avcı gitti): oylamada sürüldüyse gün biter,
/// gece öldüyse gündüz başlar.
fn end_hunter_phase(target: Option<&str>) {
    let from_vote = g(|x| {
        x.pending_hunter = None;
        x.actions = Actions::default();
        std::mem::take(&mut x.hunter_from_vote)
    });
    if target.is_some_and(|t| kill(t, "Avcının son atışıyla elendi")) {
        g(|x| x.hunter_from_vote = from_vote);
        return publish();
    }
    if from_vote {
        after_vote();
    } else {
        after_night();
    }
}

fn after_vote() {
    if winner() {
        return publish();
    }
    g(|x| {
        x.phase = "vote-result".into();
        x.actions = Actions::default();
        x.vote_candidates = None;
    });
    clear_phase_timer();
    publish();
}

fn open_vote() {
    if !host() || g(|x| x.phase != "day") {
        return;
    }
    g(|x| {
        x.phase = "vote".into();
        x.actions.votes.clear();
        x.vote_attempt = 1;
        x.vote_candidates = None;
    });
    note("Oylama başladı. Her yaşayan oyuncu bir kez oy verir.".into());
    arm_phase_timer();
    publish();
}

fn cast_vote(actor: &str, target: &str) {
    if !host() || g(|x| x.phase != "vote") {
        return;
    }
    let allowed = g(|x| x.vote_candidates.as_ref().is_none_or(|c| c.is_empty() || c.iter().any(|t| t == target)));
    if allowed && actor != target && player(actor).is_some_and(|p| p.alive) && player(target).is_some_and(|p| p.alive) {
        g(|x| x.actions.votes.insert(actor.into(), target.into()));
    }
    render();
}

fn resolve_vote() {
    if !host() || g(|x| x.phase != "vote") {
        return;
    }
    let votes = g(|x| x.actions.votes.clone());
    let mut totals: IndexMap<String, usize> = IndexMap::new();
    for t in votes.values() {
        *totals.entry(t.clone()).or_default() += 1;
    }
    let mut ranked: Vec<(String, usize)> = totals.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1));
    if ranked.is_empty() {
        note("Henüz oy kullanılmadı; oylama açık kalıyor.".into());
        return publish();
    }
    let tie = ranked.len() > 1 && ranked[0].1 == ranked[1].1;
    let top: Vec<String> = ranked.iter().filter(|(_, c)| *c == ranked[0].1).map(|(k, _)| k.clone()).collect();
    if tie && g(|x| x.vote_attempt.max(1)) < 2 {
        g(|x| {
            x.vote_attempt = 2;
            x.vote_candidates = Some(top.clone());
            x.actions.votes.clear();
        });
        clear_phase_timer();
        note(format!("Oylar eşitlendi. {} aday arasında son tur başladı.", top.len()));
        arm_phase_timer();
        return publish();
    }
    let elim = if tie {
        let mut t = top.clone();
        t.sort();
        t[0].clone()
    } else {
        ranked[0].0.clone()
    };
    let executioner = g(|x| x.execution_targets.iter().find(|(id, t)| **id != elim && **t == elim && x.players.iter().any(|p| p.id == **id && p.alive)).map(|(id, _)| id.clone()));
    let er = role_of(&elim).unwrap_or_default();
    g(|x| {
        x.last_elimination = Some(json!({ "id": elim, "name": x.players.iter().find(|p| p.id == elim).map(|p| p.name.clone()).unwrap_or_else(|| "Oyuncu".into()), "role": er, "roleName": role_name(&er), "team": role_team(&er), "reason": if tie { "İkinci eşitlikte kura" } else { "Köy oylaması" } }));
    });
    for (a, t) in &votes {
        if !player(a).is_some_and(|p| p.is_bot) {
            continue;
        }
        if *t != elim {
            reward_bot(a, -2, "Oyun elenen aday üzerinde birleşmedi; oy gerekçeni yeniden değerlendir.");
            continue;
        }
        match role_of(a).as_deref() {
            Some("vampire") => reward_bot(a, if er == "vampire" { -12 } else { 10 }, if er == "vampire" { "Oyun vampir takımından birinin sürülmesine katkı sağladı." } else { "Oyun köy tarafındaki birinin sürülmesine katkı sağladı." }),
            Some("executioner") => {
                let hit = g(|x| x.execution_targets.get(a).map(String::as_str) == Some(elim.as_str()));
                reward_bot(a, if hit { 18 } else { -3 }, if hit { "Oyun gizli hedefinin sürülmesini sağladı." } else { "Oyun gizli hedefin yerine başka birini sürdürdü." });
            }
            _ => reward_bot(a, if er == "vampire" { 12 } else { -8 }, if er == "vampire" { "Oyun bir vampirin sürülmesine katkı sağladı." } else { "Oyun vampir olmayan bir oyuncunun sürülmesine katkı sağladı." }),
        }
    }
    let was_hunter = kill(&elim, if tie { "ikinci eşitlikte kura ile sürüldü" } else { "köy oylamasıyla sürüldü" });
    if let Some(ex) = executioner {
        g(|x| {
            x.winner_id = Some(ex.clone());
            x.winner_team = Some("executioner".into());
            x.phase = "over".into();
            x.pending_hunter = None;
        });
        clear_phase_timer();
        note(format!("{} adlı Cellat gizli hedefini oylamayla sürdürdü ve tek başına kazandı!", pname(&ex)));
        reward_outcome("executioner", Some(&ex));
        return publish();
    }
    if was_hunter {
        g(|x| {
            x.hunter_from_vote = true;
            x.actions = Actions::default();
            x.vote_candidates = None;
        });
        return publish();
    }
    after_vote();
}

fn continue_after_vote() {
    if !host() || g(|x| x.phase != "vote-result") {
        return;
    }
    g(|x| {
        x.phase = "night".into();
        x.round += 1;
        x.actions = Actions::default();
        x.last_elimination = None;
    });
    note(format!("{}. gece başladı. Gizli roller harekete geçiyor.", g(|x| x.round)));
    arm_phase_timer();
    publish();
}

/// Oylamada tur sayısı da anahtarda: eşitlik turunda eski oy seçili görünmesin.
fn selection_key(action: &str) -> String {
    g(|x| format!("{}:{}:{action}:{}", x.round, x.phase, if action == "vote" { x.vote_attempt.max(1) } else { 0 }))
}

fn selected_target(action: &str) -> Option<String> {
    let me = me();
    if host() {
        return g(|x| match action {
            "vampire" => x.actions.vampire.get(&me).cloned(),
            "vote" => x.actions.votes.get(&me).cloned(),
            a => x.actions.single.get(a).filter(|(ac, _)| *ac == me).map(|(_, t)| t.clone()),
        });
    }
    SELECTIONS.with(|s| s.borrow().get(&selection_key(action)).cloned())
}

fn send_action(action: &str, target: &str) {
    SELECTIONS.with(|s| s.borrow_mut().insert(selection_key(action), target.into()));
    if host() {
        set_action(&me(), action, target);
    } else {
        render();
        if let Some(h) = g(|x| x.host.clone()) {
            rtc::broadcast_to(&h, json!({ "type": "vv-action", "action": action, "targetId": target }));
        }
    }
}

fn send_vote(target: &str) {
    SELECTIONS.with(|s| s.borrow_mut().insert(selection_key("vote"), target.into()));
    if host() {
        cast_vote(&me(), target);
        publish();
    } else {
        render();
        if let Some(h) = g(|x| x.host.clone()) {
            rtc::broadcast_to(&h, json!({ "type": "vv-vote", "targetId": target }));
        }
    }
}

fn submit_bot_action(bot: &Player, kind: &str, target: &str) {
    let h = g(|x| x.host.clone()).unwrap_or_default();
    if kind == "vote" {
        if host() {
            cast_vote(&bot.id, target);
            publish();
        } else {
            rtc::broadcast_to(&h, json!({ "type": "vv-bot-vote", "botId": bot.id, "targetId": target }));
        }
        return;
    }
    if host() {
        set_action(&bot.id, kind, target);
    } else {
        rtc::broadcast_to(&h, json!({ "type": "vv-bot-action", "botId": bot.id, "action": kind, "targetId": target }));
    }
}

fn send_bot_chat(bot: &Player, text: &str) {
    if active_lobby().is_none() {
        return;
    }
    let msg = json!({ "type": "vv-chat", "id": crate::util::uuid(), "senderId": bot.id, "text": text, "sentAt": dom::now() });
    add_chat(&msg);
    let me = me();
    for p in lobby_players() {
        if let Some(id) = p["id"].as_str().filter(|id| *id != me) {
            rtc::broadcast_to(id, msg.clone());
        }
    }
}

// ---------------------------------------------------------------- bot prompts

fn rules_text() -> String {
    let lines: String = ["vampire", "villager"].iter().chain(SPECIALS.iter()).map(|k| format!("- {} ({k}): {}", role_name(k), role_desc(k))).collect::<Vec<_>>().join("\n");
    [
        "OYUNUN KURALLARI (küçük modeller için sade anlatım):".to_string(),
        "VAMPİR KÖYLÜ, gizli rollere dayalı bir sosyal çıkarım oyunudur (Werewolf/Mafia türü). Her oyuncunun gizli bir rolü vardır ve kimse başkasının rolünü bilmez.".into(),
        "Roller:".into(),
        lines,
        "Fazlar sırayla tekrar eder:".into(),
        "1) GECE: Herkes susar. Vampirler ortak bir kurban seçer. Doktor kendisi dahil yaşayan bir kişiyi korur, fakat önceki gece koruduğu kişiyi hemen tekrar seçemez. Büyücü/Kâhin/Casus/Deli Köylü bir kişiyi araştırır ve gizli bir bilgi alır (Deli Köylünün aldığı bilgi her zaman terstir). Şifacı ölü birini bir kez diriltebilir, Savaşçı bir kez saldırabilir.".into(),
        "2) GÜNDÜZ: Gece kimin öldüğü herkese açıklanır. Herkes sohbette konuşur, suçlar, savunur, soru sorar ve bilgi paylaşır. İstersen rolünü açıklarsın ya da yalan söylersin.".into(),
        "3) OYLAMA: Yaşayan herkes bir kişiye oy verir. En çok oyu alan köyden sürülür ve elenir. İlk eşitlikte yalnızca eşit adaylarla son tur yapılır; ikinci eşitlikte kura tek kişiyi sürgün eder. Avcı elenirse ölürken bir kişiyi vurur.".into(),
        "Kazanma: Tüm vampirler elenirse KÖY kazanır. Vampir sayısı yaşayan köylü sayısına eşitlenirse VAMPİRLER kazanır. Cellat, gizli hedefi gündüz oylamasıyla sürülürse tek başına kazanır.".into(),
        "Bilmen gerekenler: Elenen oyuncu bir daha konuşamaz ve oy veremez. Gece yaptığın seçimi kimse görmez, gündüz söylediğin her şeyi herkes görür. Aldığın gizli bilgileri hafızandan takip et; kimin ne dediğini ve kimin kime oy verdiğini unutma.".into(),
    ]
    .join("\n")
}

fn situation_text() -> String {
    let (phase, round, players) = g(|x| (x.phase.clone(), x.round, x.players.clone()));
    let phase_text = match phase.as_str() {
        "lobby" => "Oyun henüz başlamadı, lobide bekliyor ve sohbet ediyorsunuz".to_string(),
        "night" => format!("{round}. GECE (kimse konuşmuyor, gizli seçim zamanı)"),
        "day" => format!("{round}. GÜNDÜZ tartışması (herkes konuşuyor)"),
        "vote" => format!("{round}. tur OYLAMA fazı"),
        "vote-result" => "Oylama sonucu ve sürgün kimliği açıklanıyor".into(),
        "hunter-shot" => "Avcının son atışı".into(),
        "over" => "Oyun bitti".into(),
        p => p.into(),
    };
    let living = players.iter().filter(|p| p.alive).map(|p| p.name.clone()).collect::<Vec<_>>().join(", ");
    let dead = players.iter().filter(|p| !p.alive).map(|p| p.name.clone()).collect::<Vec<_>>().join(", ");
    format!("ŞU ANKİ DURUM: {phase_text}. Yaşayanlar: {}.{}", if living.is_empty() { "yok".into() } else { living }, if dead.is_empty() { " Henüz kimse elenmedi.".into() } else { format!(" Elenenler: {dead}.") })
}

fn strategy(role: &str) -> &'static str {
    match role {
        "vampire" => "Vampirsin: takım arkadaşlarını hedef alma veya gereksiz yere suçlama. Köyün güvendiği ya da bilgi rolü olabilecek kişileri gece ele. Gündüz gerçek sohbet çelişkilerini seçerek büyütebilir, şüpheyi başka yöne çekebilir ve takım arkadaşını ölçülü biçimde savunabilirsin. Yalanın tutarlı ve kontrol edilebilir olsun: olmayan bir gece sonucunu kesin gerçek diye uydurma; gerekirse belirsiz gözlem, davranış yorumu veya sahte ama sürdürülebilir bir rol iddiası kullan. Çok saldırganlaşıp kendini belli etme.",
        "seer" => "Büyücüsün: daha önce incelemediğin kişileri araştır. Doğrulanmış vampiri uygun zamanda paylaş; köylü sonucu masumiyet için güçlü ama kusursuz olmayan dayanak olarak kullan.",
        "oracle" => "Kâhinsin: taraf sonuçlarını biriktir, aynı kişiyi boşa tekrar inceleme ve bilgi açıklarken gece hedefi olmamayı düşün.",
        "fool" => "Deli Köylüsün: sonuçlarının ters olduğunu biliyorsun; sonucu tek başına kanıt sayma, diğer davranışlarla karşılaştır.",
        "doctor" => "Doktorsun: kendin dahil bilgi rolü iddiasındaki veya köy için değerli görünen kişiyi koru. Aynı kişiyi iki gece üst üste koruyamazsın; geçerli adaylardan yeni bir hedef seç.",
        "healer" => "Şifacısın: tek hakkını erken ve değersiz kullanma; köye bilgi sağlayan veya güçlü biçimde masum görünen birini diriltmeyi tercih et.",
        "hunter" => "Avcısın: son atışta en yüksek şüpheliyi seç; sırf seni suçladı diye birini vurma.",
        "warrior" => "Savaşçısın: tek saldırını orta veya güçlü kanıt oluşmadan harcama.",
        "spy" => "Casussun: taraf bilgisini biriktir, doğruladığın vampiri köye aktarırken kendi güvenliğini de düşün.",
        "executioner" => "Cellatsın: gizli hedefinin sürülmesini sağlamaya çalış; hedefe karşı inandırıcı ama ölçülü bir dava kur ve bağımsız rolünü gizle.",
        _ => "Köylüsün: kesin bilgiye sahipmiş gibi davranma. Çelişkileri, oy davranışını ve savunmaları kıyasla; zayıf kanıtta fikrini değiştirmeye açık ol.",
    }
}

fn system_prompt(bot: &Player, role: Option<&str>) -> String {
    let code = bot_lang(bot);
    let role_line = match role.filter(|r| role_info(r).is_some()) {
        Some(r) => format!("{} ({r}) — {}", role_name(r), role_desc(r)),
        None => "oyun başlamadı, henüz rolün yok".into(),
    };
    let persona = bot.persona.trim();
    [
        format!("Sen \"Vampir Köylü\" oyununda oynayan otonom bir oyuncusun. Adın: {}. Bir insan seni yönetmiyor; kararları sen veriyorsun.", if bot.name.is_empty() { "Bot" } else { &bot.name }),
        if persona.is_empty() { String::new() } else { format!("Karakterin (bu kişilikle konuş ve oyna): {persona}") },
        rules_text(),
        format!("Senin gizli rolün: {role_line}."),
        situation_text(),
        format!("ROL STRATEJİN: {}", strategy(role.unwrap_or("villager"))),
        "ORTALAMA OYUNCU SEVİYESİ: Kusursuz veya her şeyi bilen biri değilsin. Yalnızca sana verilen gizli bilgiler, açık olaylar ve sohbette gördüklerin üzerinden çıkarım yap. İddia ile doğrulanmış bilgiyi ayır; kanıt zayıfsa emin olmadığını söyle ve yeni bilgi gelince fikrini değiştirebil.".into(),
        "KARAR DİSİPLİNİ: Önce en fazla üç somut gözlemi tart, sonra hedef seç. Aynı suçlamayı kanıtsız tekrarlama, rastgele hedef değiştirme, elenmiş oyuncuyu hedefleme ve kendi gizli bilgilerinle çelişme. Şüphe tablosundaki puan bir yardımcıdır; gerekçesiz kesin gerçek değildir. İnsanların sohbetteki iddiaları seni ikna edebilir ama bunları doğrulanmış bilgi sayma; iddiayı söyleyenin güvenilirliğini ve karşı savunmayı da tart.".into(),
        "PEKİŞTİRMELİ ÖĞRENME: Kendi önceki eylemlerinden ödül veya ceza alırsın. Ödül alan kararların hangi kanıta dayandığını hatırla; ceza alan hedefleri körü körüne tekrarlama. Yine de tek bir sonuçtan kesin kural çıkarma ve yalnızca sana gösterilen bilgilerle düşün.".into(),
        format!("SOHBET DİLİ: Yalnızca {} ({code}) konuş. Başka dilde kelime veya cümle karıştırma. Oyuncu adlarını aynen koru. Sana bir soru sorulduysa ya da adın geçtiyse cevap ver. Mesajın doğal ve kısa olsun (çoğunlukla 1, en fazla 2 cümle); \"yapay zeka\", prompt veya model olduğundan bahsetme.", lang_name(&code)),
        "SOSYAL OYUN: Rolüne uygunsa bilgi paylaşabilir, savunma yapabilir, soru sorabilir veya aldatabilirsin. Biri senden şüphelenirse suçlamayı görmezden gelme: somut kanıtını sor, iddiasındaki boşluğu göster veya gerçek bir olayla karşı savunma yap. Bir oyuncu başka birini yalnızca “bence vampir” diyerek, gece/oy/çelişki gibi hiçbir somut gerekçe göstermeden suçlarsa hedefi hemen suçlu sayma; suçlayandan kanıt iste ve kanıtsız baskıyı suçlayanın güvenilirliği aleyhine değerlendir. Başkasını suçlarken yalnızca gördüğün sohbet, oy davranışı ve açık olaylardan gerçek bir gerekçe seç; gerekçe yoksa kesin hüküm yerine soru sor. Ancak gerçek bir ortalama oyuncu gibi ölçülü ol; her mesajda rol açıklama, sürekli aynı kişiye yüklenme veya hiçbir dayanak olmadan kesin konuşma.".into(),
        "Sana her istekte geçerli hedef kimlikleri (id) listesi verilecek; targetId alanı için SADECE bu listeden bir id seçebilirsin ya da isteğe bağlıysa null bırakabilirsin.".into(),
        "ÇOK ÖNEMLİ: Yanıtın SADECE tek bir JSON nesnesi olsun; açıklama, markdown veya kod bloğu yazma. Şema: {\"dusunce\":\"<kanıta dayalı kısa özel muhakeme>\",\"targetId\":\"<geçerli id veya null>\",\"chat\":\"<seçilen dilde kısa mesaj veya null>\",\"supheler\":[{\"targetId\":\"<oyuncu id>\",\"delta\":<-20 ile 20>,\"neden\":\"<kısa gerekçe>\"}]}".into(),
        "supheler alanı yalnızca bu tur gördüğün davranışların kanaatini nasıl değiştirdiğini anlatır: pozitif delta daha şüpheli, negatif delta daha güvenilir demektir. Kesin gizli sonuçlar sistem tarafından ayrıca işlenir.".into(),
        "Örnek doğru yanıt: {\"dusunce\":\"Ali savunmasını değiştirdi ama kesin kanıtım yok.\",\"targetId\":\"abc-123\",\"chat\":\"Ali, önceki sözünle bu söylediğin çelişiyor; açıklar mısın?\",\"supheler\":[{\"targetId\":\"abc-123\",\"delta\":12,\"neden\":\"savunması değişti\"}]}".into(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

fn context_text(bot: &Player) -> String {
    let (players, chat, log) = g(|x| (x.players.clone(), x.chat.clone(), x.log.clone()));
    let roster = players.iter().map(|p| format!("{} = {}{}", p.id, p.name, if p.alive { "" } else { " (elendi)" })).collect::<Vec<_>>().join("\n");
    let chat_lines = chat.iter().rev().take(20).rev().map(|m| format!("{}: {}", m.name, m.text)).collect::<Vec<_>>().join("\n");
    let mem = memory_lines(&bot.id);
    let mem = mem[mem.len().saturating_sub(25)..].join("\n");
    let events = log.iter().take(8).cloned().collect::<Vec<_>>().join("\n");
    format!(
        "Oyuncu listesi:\n{roster}\nŞüphe tablon (-100 güvenilir, +100 çok şüpheli; puanlar kesin gerçek değildir):\n{}\nÖdül/ceza durumun:\nToplam pekiştirme puanın: {}. Ödül alan karar örüntülerini koru; ceza alanları aynı kanıt olmadan tekrarlama.\nHafızan (yalnızca sen biliyorsun):\n{}\nSon olaylar:\n{}\nSon lobi sohbeti:\n{}",
        belief_summary(&bot.id),
        b(|x| x.rewards.get(&bot.id).copied().unwrap_or(0)),
        if mem.is_empty() { "(hafızan henüz boş)".into() } else { mem },
        if events.is_empty() { "(henüz olay yok)".into() } else { events },
        if chat_lines.is_empty() { "(henüz mesaj yok)".into() } else { chat_lines }
    )
}

fn candidates(bot: &Player, kind: &str) -> Vec<Player> {
    let all_alive = alive();
    let others = |v: Vec<Player>| -> Vec<Player> { v.into_iter().filter(|p| p.id != bot.id).collect() };
    match kind {
        "vampire" => {
            let f = known_vampires(&bot.id);
            all_alive.into_iter().filter(|p| p.id != bot.id && !f.contains(&p.id)).collect()
        }
        "doctor" => {
            let prev = last_doctor_target(&bot.id);
            all_alive.into_iter().filter(|p| Some(&p.id) != prev.as_ref()).collect()
        }
        "seer" | "oracle" | "fool" | "spy" => all_alive,
        "healer" => g(|x| x.players.iter().filter(|p| !p.alive).cloned().collect()),
        "vote" => {
            let pool: Vec<Player> = match g(|x| x.vote_candidates.clone()).filter(|c| !c.is_empty()) {
                Some(c) => all_alive.into_iter().filter(|p| c.contains(&p.id)).collect(),
                None => all_alive,
            };
            if bot_role_of(&bot.id).as_deref() == Some("vampire") {
                let f = known_vampires(&bot.id);
                pool.into_iter().filter(|p| p.id != bot.id && !f.contains(&p.id)).collect()
            } else {
                others(pool)
            }
        }
        "warrior" | "hunter" => others(all_alive),
        _ => Vec::new(),
    }
}

fn fallback_target(bot: &Player, kind: &str, cands: &[Player]) -> Option<String> {
    if cands.is_empty() {
        return None;
    }
    let mut ranked: Vec<(&Player, i32, usize)> = cands.iter().map(|p| {
        let bl = belief(&bot.id, &p.id);
        (p, bl.score, bl.evidence.len())
    }).collect();
    match kind {
        "seer" | "oracle" | "fool" | "spy" => {
            // An average info role investigates the unknown, not the same person twice.
            ranked.sort_by(|a, b| a.2.cmp(&b.2).then(a.1.abs().cmp(&b.1.abs())).then(a.0.id.cmp(&b.0.id)));
            Some(ranked[0].0.id.clone())
        }
        "doctor" | "healer" | "vampire" => {
            ranked.sort_by(|a, b| a.1.cmp(&b.1).then(b.2.cmp(&a.2)).then(a.0.id.cmp(&b.0.id)));
            if kind == "healer" && ranked[0].1 > -25 {
                return None;
            }
            Some(ranked[0].0.id.clone())
        }
        _ => {
            ranked.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.id.cmp(&b.0.id)));
            if kind == "warrior" && ranked[0].1 < 45 {
                return None;
            }
            Some(ranked[0].0.id.clone())
        }
    }
}

fn task_label(kind: &str) -> &'static str {
    match kind {
        "vampire" => "Gece saldırı hedefini seç (vampir takımı adına).",
        "doctor" => "Bu gece korumak istediğin oyuncuyu seç. Önceki geceki hedefin geçerli adaylardan çıkarılmıştır.",
        "seer" => "Bu gece tam rolünü öğrenmek istediğin oyuncuyu seç.",
        "oracle" => "Bu gece vampir tarafında olup olmadığını öğrenmek istediğin oyuncuyu seç.",
        "fool" => "Bu gece araştırmak istediğin oyuncuyu seç (unutma: sonuç sana ters gösterilecek).",
        "spy" => "Bu gece vampir tarafında olup olmadığını araştırmak istediğin oyuncuyu seç.",
        "healer" => "İstersen elenmiş bir oyuncuyu diriltmek için seç (tek kullanımlık hakkın); istemiyorsan targetId null bırak.",
        "warrior" => "İstersen gece saldırısı yapmak için hedef seç (tek kullanımlık hakkın); istemiyorsan targetId null bırak.",
        "hunter" => "Elendin; son atış hakkın için bir hedef seç.",
        _ => "Gündüz oylamasında köyden sürülmesini istediğin oyuncuya oy ver.",
    }
}

fn pending_bot_work() -> Vec<(Player, String, String)> {
    let (started, phase, round, attempt, pending_hunter, used_h, used_w) = g(|x| (x.started, x.phase.clone(), x.round, x.vote_attempt.max(1), x.pending_hunter.clone(), x.used_healer, x.used_warrior));
    if !started || phase == "over" {
        return Vec::new();
    }
    let me = me();
    let mut work = Vec::new();
    // Son atış hakkı ölü avcınındır: yaşayan aranırsa bot avcıda oyun donuyordu.
    let shoots = |p: &Player| phase == "hunter-shot" && pending_hunter.as_deref() == Some(p.id.as_str());
    for bot in g(|x| x.players.clone()).into_iter().filter(|p| p.is_bot && (p.alive || shoots(p)) && p.operator_id == me) {
        let role = bot_role_of(&bot.id).unwrap_or_default();
        let done = |a: &str| g(|x| x.actions.single.get(a).is_some_and(|(ac, _)| *ac == bot.id));
        let kind = match phase.as_str() {
            "night" => match role.as_str() {
                "vampire" if !g(|x| x.actions.vampire.contains_key(&bot.id)) => Some("vampire"),
                r @ ("doctor" | "seer" | "oracle" | "fool" | "spy") if !done(r) => Some(r),
                "healer" if !used_h && !done("healer") && !candidates(&bot, "healer").is_empty() => Some("healer"),
                "warrior" if !used_w && !done("warrior") => Some("warrior"),
                _ => None,
            },
            "vote" if !g(|x| x.actions.votes.contains_key(&bot.id)) => Some("vote"),
            "hunter-shot" if pending_hunter.as_deref() == Some(bot.id.as_str()) && !done("hunter") => Some("hunter"),
            _ => None,
        };
        let Some(kind) = kind else { continue };
        let key = format!("{phase}:{round}:{kind}:{}", if kind == "vote" { attempt } else { 0 });
        if b(|x| x.acted_key.get(&bot.id) == Some(&key) || x.busy.contains(&bot.id)) {
            continue;
        }
        work.push((bot, kind.to_string(), key));
    }
    work
}

async fn run_decision(bot: Player, kind: String, key: String) {
    let role = bot_role_of(&bot.id);
    let cands = candidates(&bot, &kind);
    if !cands.is_empty() {
        let user = format!(
            "Görev: {}\nGeçerli hedefler (targetId için SADECE bunlardan birini seçebilirsin; listede hem gerçek oyuncular hem botlar olabilir):\n{}\n{}",
            task_label(&kind),
            cands.iter().map(|p| format!("{} = {}", p.id, p.name)).collect::<Vec<_>>().join("\n"),
            context_text(&bot)
        );
        let unavailable = b(|x| x.ollama.get(&bot.id).is_some_and(|s| s.0 == "error"));
        let decision = if unavailable { None } else { ollama_decide(if bot.model.is_empty() { DEFAULT_MODEL } else { bot.model.as_str() }, &system_prompt(&bot, role.as_deref()), &user).await };
        let optional = kind == "healer" || kind == "warrior";
        if let Some(d) = &decision {
            apply_decision_beliefs(&bot.id, d);
        }
        let mut target = decision.as_ref().and_then(|d| d["targetId"].as_str()).filter(|t| cands.iter().any(|p| p.id == *t)).map(str::to_string);
        let fallback = target.is_none() && (!optional || decision.is_none());
        if fallback {
            target = fallback_target(&bot, &kind, &cands);
        }
        if let Some(t) = decision.as_ref().and_then(|d| d["dusunce"].as_str()).map(str::trim).filter(|t| !t.is_empty()) {
            add_memory(&bot.id, &format!("Düşüncen: {t}"), "dusunce");
        }
        if let Some(t) = &target {
            submit_bot_action(&bot, &kind, t);
            add_memory(&bot.id, &format!("{} → {}{}", task_label(&kind), pname(t), if fallback { " (kanıt ve rol stratejisine göre yedek seçim)" } else { "" }), "karar");
        }
        let chat: String = decision.as_ref().and_then(|d| d["chat"].as_str()).map(|c| c.trim().chars().take(500).collect()).unwrap_or_default();
        if !chat.is_empty() && dom::now() - b(|x| x.last_chat_at.get(&bot.id).copied().unwrap_or(0.0)) > BOT_CHAT_COOLDOWN {
            send_bot_chat(&bot, &chat);
            b(|x| x.last_chat_at.insert(bot.id.clone(), dom::now()));
            add_memory(&bot.id, &format!("Sohbette sen dedin ki: {chat}"), "sohbet");
        }
    }
    b(|x| {
        x.acted_key.insert(bot.id.clone(), key);
        x.busy.remove(&bot.id);
    });
    render();
}

#[derive(Clone)]
struct Addressed {
    id: String,
    name: String,
    text: String,
    accusation: bool,
    baseless: bool,
    targets: Vec<String>,
}

fn fallback_chat(bot: &Player, addr: Option<&Addressed>) -> String {
    let code = bot_lang(bot);
    let known = known_vampires(&bot.id);
    let cands: Vec<Player> = alive().into_iter().filter(|p| p.id != bot.id && !known.contains(&p.id)).collect();
    let suspect = cands.iter().max_by_key(|p| belief(&bot.id, &p.id).score).cloned();
    let sname = suspect.as_ref().map(|p| p.name.clone()).or_else(|| cands.first().map(|p| p.name.clone())).unwrap_or_else(|| "arkadaşlar".into());
    let score = suspect.as_ref().map(|p| belief(&bot.id, &p.id).score).unwrap_or(0);
    let evidence = suspect.as_ref().and_then(|p| belief(&bot.id, &p.id).evidence.iter().rev().find(|(_, s)| !s.contains("gizli")).map(|(r, _)| r.clone()));
    let (lobby, reply, sus, question) = match code.as_str() {
        "en" => ("I am ready. Let us have a good game.".to_string(), "I am here and thinking about what you said. Can you explain a little more?".to_string(), format!("{sname} looks more suspicious to me right now. I want to hear a defense."), format!("{sname}, who do you suspect most this round?")),
        "de" => ("Ich bin bereit. Auf ein gutes Spiel.".into(), "Ich bin da und denke über deine Aussage nach. Kannst du das genauer erklären?".into(), format!("{sname} wirkt für mich gerade verdächtiger. Ich möchte eine Erklärung hören."), format!("{sname}, wen verdächtigst du in dieser Runde am meisten?")),
        "es" => ("Estoy listo. Que tengamos una buena partida.".into(), "Estoy aquí y pensando en lo que dijiste. ¿Puedes explicarlo un poco más?".into(), format!("{sname} me parece más sospechoso ahora. Quiero escuchar su defensa."), format!("{sname}, ¿de quién sospechas más esta ronda?")),
        "fr" => ("Je suis prêt. Faisons une bonne partie.".into(), "Je suis là et je réfléchis à ce que tu as dit. Peux-tu préciser ?".into(), format!("{sname} me paraît plus suspect pour le moment. Je veux entendre sa défense."), format!("{sname}, qui soupçonnes-tu le plus ce tour-ci ?")),
        "pt-BR" => ("Estou pronto. Que seja uma boa partida.".into(), "Estou aqui e pensando no que você disse. Pode explicar melhor?".into(), format!("{sname} parece mais suspeito agora. Quero ouvir a defesa."), format!("{sname}, de quem você mais suspeita nesta rodada?")),
        "ru" => ("Я готов. Пусть игра будет хорошей.".into(), "Я здесь и обдумываю твои слова. Можешь объяснить подробнее?".into(), format!("{sname} сейчас кажется мне подозрительнее. Хочу услышать объяснение."), format!("{sname}, кого ты больше всего подозреваешь в этом раунде?")),
        "ar" => ("أنا جاهز. أتمنى أن تكون لعبة جيدة.".into(), "أنا هنا وأفكر فيما قلته. هل يمكنك التوضيح أكثر؟".into(), format!("{sname} يبدو أكثر إثارة للشك الآن. أريد سماع دفاعه."), format!("{sname}، من تشتبه به أكثر في هذه الجولة؟")),
        "kk" => ("Мен дайынмын. Жақсы ойын болсын.".into(), "Мен осындамын, айтқаныңды ойлап отырмын. Толығырақ түсіндіресің бе?".into(), format!("{sname} қазір маған күмәндірек көрінеді. Оның жауабын тыңдағым келеді."), format!("{sname}, осы айналымда кімнен көбірек күмәнданасың?")),
        "tk" => ("Men taýýar. Gowy oýun bolsun.".into(), "Men şu ýerde, aýdanlaryň hakda pikir edýärin. Has giňişleýin düşündirersiňmi?".into(), format!("{sname} häzir maňa has şübheli görünýär. Jogabyny eşitmek isleýärin."), format!("{sname}, bu tapgyrda kimden has köp şübhelenýärsiň?")),
        "mn" => ("Би бэлэн. Сайхан тоглоцгооё.".into(), "Би энд байна, хэлснийг чинь бодож байна. Илүү тодорхой тайлбарлаж болох уу?".into(), format!("{sname} одоогоор надад илүү сэжигтэй санагдаж байна. Тайлбарыг нь сонсмоор байна."), format!("{sname}, энэ тойрогт хэнийг хамгийн их сэжиглэж байна?")),
        "zh-CN" => ("我准备好了，祝大家玩得开心。".into(), "我在听，也在思考你说的话。能再解释清楚一点吗？".into(), format!("{sname}现在看起来更可疑，我想听听解释。"), format!("{sname}，这一轮你最怀疑谁？")),
        "ja" => ("準備できました。いい試合にしましょう。".into(), "聞いています。もう少し詳しく説明してもらえますか？".into(), format!("{sname}が今は少し怪しく見えます。説明を聞きたいです。"), format!("{sname}、このラウンドで一番疑っているのは誰ですか？")),
        _ => ("Hazırım, güzel bir oyun olsun.".into(), "Buradayım; söylediklerini düşünüyorum, biraz daha açıklar mısın?".into(), format!("{sname} şu an bana daha şüpheli geliyor; savunmasını duymak istiyorum."), format!("{sname}, bu tur en çok kimden şüpheleniyorsun?")),
    };
    if !g(|x| x.started) {
        return lobby;
    }
    if let Some(a) = addr {
        if a.baseless {
            let target = if a.targets.is_empty() { "o oyuncu".into() } else { a.targets.join(", ") };
            return match code.as_str() {
                "tr" => format!("{}, {target} hakkında hangi somut olaya dayanıyorsun? Sadece “bence” demek kanıt değil.", a.name),
                "en" => format!("{}, what concrete event supports your claim about {target}? Saying “I think so” is not evidence.", a.name),
                _ => reply,
            };
        }
        if a.accusation {
            return match code.as_str() {
                "tr" => format!("{}, benden şüpheleniyorsan hangi sözüm veya oyum yüzünden olduğunu söyle. Somut kanıtın ne?", a.name),
                "en" => format!("{}, if you suspect me, say which statement or vote caused it. What is your evidence?", a.name),
                _ => reply,
            };
        }
        return reply;
    }
    if let Some(ev) = evidence.filter(|_| score >= 12) {
        let ev: String = ev.chars().take(135).collect();
        match code.as_str() {
            "tr" => return format!("{sname}'den şüpheleniyorum; gerekçem şu: {ev}. {sname}, buna cevabın ne?"),
            "en" => return format!("I suspect {sname}; my reason is: {ev}. {sname}, how do you answer that?"),
            _ => {}
        }
    }
    if score >= 20 { sus } else { question }
}

async fn run_bot_chat(bot: Player, addr: Option<Addressed>) {
    let role = bot_role_of(&bot.id);
    let started = g(|x| x.started);
    let task = match &addr {
        Some(a) if a.baseless => format!("{}, {} hakkında hiçbir somut gece, oy veya çelişki gerekçesi göstermeden suçlama yaptı: \"{}\"\nBu kanıtsız suçlamaya itiraz et; hangi somut olaya dayandığını sor. Hedefi hemen suçlu kabul etme ve kısa konuş (targetId null olsun).", a.name, if a.targets.is_empty() { "bir oyuncu".into() } else { a.targets.join(", ") }, a.text),
        Some(a) if a.accusation => format!("{} sohbette doğrudan senden şüphelendi veya seni suçladı: \"{}\"\nSuçlamayı görmezden gelme. Kısa ama gerçek bir savunma yap; hangi somut kanıta dayandığını sor ve elindeki açık olaylardan uygunsa bir karşı gerekçe göster. Uydurma olay anlatma (targetId null olsun).", a.name, a.text),
        Some(a) => format!("{} sohbette sana sesleniyor ya da soru soruyor: \"{}\"\nOna kısaca cevap ver (targetId null olsun). İstersen sen de karşı soru sor.", a.name, a.text),
        None if started => "Sohbete kendi başına katıl: şüpheni söyle, birine soru sor, savunma yap ya da bilgi paylaş. Kısa tek bir mesaj yaz (targetId null olsun).".into(),
        None => "Oyun daha başlamadı, lobide bekliyorsunuz. Kısa ve samimi bir lobi mesajı yaz (targetId null olsun).".into(),
    };
    let user = format!("{task}\n{}", context_text(&bot));
    let unavailable = b(|x| x.ollama.get(&bot.id).is_some_and(|s| s.0 == "error"));
    let decision = if unavailable { None } else { ollama_decide(if bot.model.is_empty() { DEFAULT_MODEL } else { bot.model.as_str() }, &system_prompt(&bot, role.as_deref()), &user).await };
    if let Some(d) = &decision {
        apply_decision_beliefs(&bot.id, d);
        if let Some(t) = d["dusunce"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
            add_memory(&bot.id, &format!("Düşüncen: {t}"), "dusunce");
        }
    }
    let generated: String = decision.as_ref().and_then(|d| d["chat"].as_str()).map(|c| c.trim().chars().take(500).collect()).unwrap_or_default();
    let text = if generated.is_empty() { fallback_chat(&bot, addr.as_ref()) } else { generated };
    if !text.is_empty() {
        send_bot_chat(&bot, &text);
        add_memory(&bot.id, &format!("Sohbette sen dedin ki: {text}"), "sohbet");
    }
    b(|x| x.busy.remove(&bot.id));
}

fn addressed_for(bot: &Player) -> Option<Addressed> {
    let now = dom::now();
    let answered = b(|x| x.last_answered.get(&bot.id).cloned());
    let known = known_vampires(&bot.id);
    let chat = g(|x| x.chat.clone());
    let recent: Vec<Addressed> = chat
        .iter()
        .rev()
        .take(5)
        .filter(|m| m.sender_id != bot.id && now - m.sent_at <= 90_000.0 && answered.as_deref() != Some(m.id.as_str()))
        .map(|m| {
            let c = analyze_claim(m);
            let named = mentions_player(&m.text, &bot.name);
            Addressed {
                id: m.id.clone(),
                name: m.name.clone(),
                text: m.text.clone(),
                accusation: named && c.accusation,
                baseless: c.baseless && !named && !known.contains(&m.sender_id),
                targets: c.targets.iter().map(|p| p.name.clone()).collect(),
            }
        })
        .collect();
    recent.iter().find(|a| a.accusation).or_else(|| recent.iter().find(|a| a.baseless)).or_else(|| recent.iter().find(|a| a.text.contains('?') || mentions_player(&a.text, &bot.name))).cloned()
}

fn maybe_bot_chat() {
    let (started, phase, round) = g(|x| (x.started, x.phase.clone(), x.round));
    if started && !(phase == "day" || phase == "vote") {
        return;
    }
    if !started && phase != "lobby" {
        return;
    }
    let key = format!("{}:{round}:{phase}", if started { "game" } else { "lobby" });
    b(|x| {
        if x.chat_phase_key != key {
            x.chat_phase_key = key;
            x.global_chat_at = dom::now() - BOT_GLOBAL_GAP;
            x.chat_cursor = 0;
        }
    });
    let me = me();
    let bots: Vec<Player> = g(|x| x.players.clone()).into_iter().filter(|p| p.is_bot && p.alive && p.operator_id == me && !b(|x| x.busy.contains(&p.id))).collect();
    if bots.is_empty() {
        return;
    }
    let now = dom::now();
    let addressed: Vec<(Player, Addressed)> = bots
        .iter()
        .filter_map(|bt| addressed_for(bt).map(|a| (bt.clone(), a)))
        .filter(|(bt, _)| now - b(|x| x.last_chat_at.get(&bt.id).copied().unwrap_or(0.0)) >= BOT_REPLY_COOLDOWN)
        .collect();
    if !addressed.is_empty() {
        let (bot, msg) = b(|x| {
            let i = x.chat_cursor % addressed.len();
            x.chat_cursor += 1;
            addressed[i].clone()
        });
        b(|x| {
            x.last_answered.insert(bot.id.clone(), msg.id.clone());
            x.global_chat_at = now;
            x.busy.insert(bot.id.clone());
            x.last_chat_at.insert(bot.id.clone(), now);
        });
        dom::spawn(run_bot_chat(bot, Some(msg)));
        return;
    }
    if now - b(|x| x.global_chat_at) < BOT_GLOBAL_GAP {
        return;
    }
    let ready: Vec<Player> = bots.into_iter().filter(|bt| now - b(|x| x.last_chat_at.get(&bt.id).copied().unwrap_or(0.0)) >= BOT_CHAT_COOLDOWN).collect();
    if ready.is_empty() {
        return;
    }
    let bot = b(|x| {
        let i = x.chat_cursor % ready.len();
        x.chat_cursor += 1;
        x.global_chat_at = now;
        x.busy.insert(ready[i].id.clone());
        x.last_chat_at.insert(ready[i].id.clone(), now);
        ready[i].clone()
    });
    dom::spawn(run_bot_chat(bot, None));
}

fn run_bots_if_needed() {
    if !g(|x| x.started) {
        maybe_bot_chat();
        return;
    }
    for (bot, kind, key) in pending_bot_work() {
        if b(|x| !x.busy.insert(bot.id.clone())) {
            continue;
        }
        dom::spawn(run_decision(bot, kind, key));
    }
    maybe_bot_chat();
}

// ---------------------------------------------------------------- rendering

fn target_buttons(action: &str, cands: &[Player], label: &str) -> String {
    if cands.is_empty() {
        return r#"<div class="vv-waiting"><i></i>Bu yetenek için uygun hedef yok.</div>"#.into();
    }
    let icon = match action {
        "vampire" => "◆",
        "doctor" => "✚",
        "seer" => "✦",
        "oracle" => "◉",
        "fool" => "◌",
        "spy" => "◇",
        "healer" => "❋",
        "warrior" => "⚔",
        "vote" => "✓",
        "hunter" => "⌖",
        _ => "•",
    };
    let sel = selected_target(action);
    format!(
        r#"<div class="vv-target-grid">{}</div>"#,
        cands
            .iter()
            .map(|p| {
                let s = sel.as_deref() == Some(p.id.as_str());
                format!(
                    r#"<button class="btn-sec vv-target{}" data-action="{action}" data-target="{}" aria-pressed="{s}"><span class="vv-target-icon">{}</span><span class="vv-target-name">{}</span><small>{}</small></button>"#,
                    if s { " is-selected" } else { "" },
                    esc(&p.id),
                    if s { "✓" } else { icon },
                    esc(&p.name),
                    if s { "Seçildi".into() } else { esc(label) }
                )
            })
            .collect::<String>()
    )
}

fn operator_name(bot: &Player) -> String {
    player(&bot.operator_id).map(|p| p.name).unwrap_or_else(|| "bilinmeyen oyuncu".into())
}

fn bot_editor(bot: &Player) -> String {
    let host = host();
    let lock = if host { "" } else { " disabled" };
    let me = me();
    let ops: String = g(|x| x.players.iter().filter(|p| !p.is_bot).cloned().collect::<Vec<_>>())
        .iter()
        .map(|h| format!(r#"<option value="{}" {}>{}{}</option>"#, esc(&h.id), if bot.operator_id == h.id { "selected" } else { "" }, esc(&h.name), if h.id == me { " (sen)" } else { "" }))
        .collect();
    let status = b(|x| x.ollama.get(&bot.id).cloned());
    let detected = status.as_ref().map(|s| s.2.clone()).unwrap_or_default();
    let model_list = format!("vv-models-{}", bot.id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect::<String>());
    let lang = bot_lang(bot);
    let langs: String = BOT_LANGS
        .iter()
        .map(|c| {
            let flag = crate::i18n::with(|i| i.meta.get(*c).map(|m| m.flag.clone())).unwrap_or_default();
            format!(r#"<option value="{c}" {}>{} {}</option>"#, if lang == *c { "selected" } else { "" }, esc(&flag), esc(&lang_name(c)))
        })
        .collect();
    let mem = memory_lines(&bot.id);
    let mem_html = if bot.operator_id == me {
        if mem.is_empty() {
            r#"<div class="vv-bot-memory-empty">Oyun başlayınca rolü, gizli sonuçları, sohbeti ve kendi kararlarını buraya yazacak.</div>"#.to_string()
        } else {
            mem.iter().rev().take(12).map(|l| format!("<div>• {}</div>", esc(l))).collect()
        }
    } else {
        format!(r#"<div class="vv-bot-memory-empty">Bu botun hafızası {} adlı oyuncunun bilgisayarında tutuluyor.</div>"#, esc(&operator_name(bot)))
    };
    let badge = match status.as_ref().map(|s| s.0.as_str()) {
        None | Some("idle") => r#"<span class="vv-bot-status idle">Kontrol edilmedi</span>"#.to_string(),
        Some("checking") => r#"<span class="vv-bot-status checking">Kontrol ediliyor…</span>"#.to_string(),
        Some("ok") => format!(r#"<span class="vv-bot-status ok">{} Bağlı {}</span>"#, icon_stroke("check", 12, 2.5), esc(&status.as_ref().map(|s| s.1.clone()).unwrap_or_default())),
        _ => format!(r#"<span class="vv-bot-status err">Bağlantı yok {}</span>"#, esc(&status.as_ref().map(|s| s.1.clone()).unwrap_or_default())),
    };
    let id = esc(&bot.id);
    let model_field = if detected.is_empty() {
        format!(r#"<input class="vv-bot-model" data-bot="{id}" type="text" list="{model_list}" value="{}" placeholder="Modeller yükleniyor…"{lock}><datalist id="{model_list}"></datalist>"#, esc(&bot.model))
    } else {
        let mut names = detected.clone();
        if !bot.model.is_empty() && !names.contains(&bot.model) {
            names.push(bot.model.clone());
        }
        format!(r#"<select class="vv-bot-model" data-bot="{id}"{lock}>{}</select>"#, names.iter().map(|n| format!(r#"<option value="{}" {}>{}</option>"#, esc(n), if *n == bot.model { "selected" } else { "" }, esc(n))).collect::<String>())
    };
    format!(
        r#"<div class="vv-bot-inline" data-bot="{id}">
      <input class="vv-bot-name" data-bot="{id}" type="text" maxlength="24" value="{}" placeholder="Bot adı"{lock}>
      <label class="vv-bot-field"><span>Çalıştıran bilgisayar</span><select class="vv-bot-operator" data-bot="{id}"{lock}>{ops}</select></label>
      <label class="vv-bot-field"><span>Model ({} bilgisayarındaki)</span>{model_field}</label>
      <label class="vv-bot-field"><span>Konuşacağı dil</span><select class="vv-bot-language" data-bot="{id}"{lock}>{langs}</select></label>
      <label class="vv-bot-field vv-bot-field-wide"><span>Sistem promptu (karakter)</span><textarea class="vv-bot-persona" data-bot="{id}" rows="3" maxlength="600" placeholder="{}"{lock}>{}</textarea></label>
      {badge}
      <div class="vv-bot-memory"><strong>HAFIZASI</strong>{mem_html}</div>
      <div class="vv-bot-row-actions">
        <button class="btn-sec btn-sm vv-bot-check" data-bot="{id}" type="button">Ollama'yı Kontrol Et</button>
        {}
        <button class="btn-sec btn-sm vv-bot-close" type="button">Kapat</button>
      </div>
    </div>"#,
        esc(&bot.name),
        esc(&operator_name(bot)),
        esc(DEFAULT_PERSONA),
        esc(&bot.persona),
        if host && !g(|x| x.started) { format!(r#"<button class="btn-sec btn-sm vv-bot-remove" data-bot="{id}" type="button">Kaldır</button>"#) } else { String::new() }
    )
}

fn private_intel_html() -> String {
    let intel = g(|x| x.private_intel.clone());
    if intel.is_empty() {
        return String::new();
    }
    format!(
        r#"<section class="vv-private-intel"><header><span>✦</span><div><strong>YALNIZCA SENİN GÖRDÜĞÜN BİLGİLER</strong><small>Bu sonuçlar diğer oyunculara gösterilmez.</small></div></header><div>{}</div></section>"#,
        intel.iter().rev().map(|i| format!("<article><span>{}. GECE</span><p>{}</p></article>", i.round, esc(&i.message))).collect::<String>()
    )
}

fn render_council() {
    let (Some(council), Some(content)) = (el("vv-council"), el("vv-council-content")) else { return };
    let (phase, round, last, vote_attempt, vote_cands, vote_count_remote, votes_local) = g(|x| (x.phase.clone(), x.round, x.last_elimination.clone(), x.vote_attempt, x.vote_candidates.clone(), x.vote_count, x.actions.votes.len()));
    let active = matches!(phase.as_str(), "day" | "vote" | "vote-result");
    dom::toggle_class(&council, "hidden", !active);
    if !active {
        content.set_inner_html("");
        return;
    }
    let host = host();
    if phase == "vote-result" {
        let r = last.unwrap_or(Value::Null);
        let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
        let team = if s("team").is_empty() { "unknown".into() } else { s("team") };
        content.set_inner_html(&format!(
            r#"<div class="vv-exile-screen"><span class="vv-council-kicker">KÖYÜN KARARI</span><div class="vv-exile-avatar" data-team="{t}">{}</div><h2 id="vv-council-title">{} sürgün edildi</h2><p>Kimliği artık gizli değil.</p><div class="vv-exile-role" data-team="{t}"><span>{}</span><strong>{}</strong><small>{}</small></div>{}</div>"#,
            esc(&initials(&s("name"))),
            esc(&if s("name").is_empty() { "Bir oyuncu".to_string() } else { s("name") }),
            esc(role_art(&s("role")).0),
            esc(&if s("roleName").is_empty() { "Bilinmiyor".to_string() } else { s("roleName") }),
            match team.as_str() {
                "vampire" => "VAMPİR TARAFI",
                "village" => "KÖY TARAFI",
                _ => "BAĞIMSIZ",
            },
            if host { r#"<button id="vv-result-continue" class="btn-pri vv-council-primary">Geceye Geç</button>"# } else { r#"<div class="vv-waiting"><i></i>Kurucunun geceyi başlatması bekleniyor.</div>"# },
            t = esc(&team)
        ));
        return;
    }
    let voting = phase == "vote";
    let me = me();
    let allowed: Option<HashSet<String>> = vote_cands.filter(|c| !c.is_empty()).map(|c| c.into_iter().collect());
    let cands: Vec<Player> = alive().into_iter().filter(|p| p.id != me && allowed.as_ref().is_none_or(|a| a.contains(&p.id))).collect();
    let sel = selected_target("vote");
    let roster: String = alive()
        .iter()
        .map(|p| format!(r#"<div class="vv-council-person{}"><span>{}</span><strong>{}</strong><small>{}</small></div>"#, if p.id == me { " is-me" } else { "" }, esc(&initials(&p.name)), esc(&p.name), if p.is_bot { "YAPAY OYUNCU" } else if p.id == me { "SEN" } else { "MECLİSTE" }))
        .collect();
    let cards: String = cands
        .iter()
        .map(|p| {
            let s = sel.as_deref() == Some(p.id.as_str());
            format!(
                r#"<button class="vv-vote-card vv-target{}" data-action="vote" data-target="{}" aria-pressed="{s}"><span class="vv-vote-avatar">{}</span><span class="vv-vote-copy"><strong>{}</strong><small>{}</small></span><i>{}</i></button>"#,
                if s { " is-selected" } else { "" },
                esc(&p.id),
                esc(&initials(&p.name)),
                esc(&p.name),
                if s { "OYUN KAYDEDİLDİ" } else { "OY VERMEK İÇİN SEÇ" },
                if s { "✓" } else { "◇" }
            )
        })
        .collect();
    let vote_count = vote_count_remote.filter(|c| *c > 0).unwrap_or(votes_local);
    let total = alive_count();
    content.set_inner_html(&format!(
        r#"<header class="vv-council-hero"><div><span class="vv-council-kicker">{}</span><h2 id="vv-council-title">{}</h2><p>{}</p></div><div class="vv-council-round"><span>{:02}</span><small>TUR</small></div></header>{}{}<div class="vv-council-admin">{}{}</div>"#,
        if voting { if vote_attempt > 1 { "SON TUR · EŞİTLİK" } else { "ACİL OYLAMA" } } else { "GÜNDÜZ MECLİSİ" },
        if voting { "Şüphelini seç, kararını mühürle" } else { "Konuş. Sorgula. Çelişkileri yakala." },
        if voting { "Her yaşayan oyuncunun tek oyu var. En çok oyu alan kişi sürgün edilir." } else { "Oyun sohbeti yalnızca bu ekranda açık. Botlar da iddialara cevap verir ve birbirlerini sorgular." },
        round,
        private_intel_html(),
        if voting {
            format!(
                r#"<div class="vv-vote-progress"><div><strong>{vote_count}/{total}</strong><span>oy kullanıldı</span></div><i><b style="width:{}%"></b></i></div><div class="vv-vote-grid">{}</div>"#,
                if total > 0 { (vote_count as f64 / total as f64 * 100.0).min(100.0) } else { 0.0 },
                if cards.is_empty() { r#"<div class="vv-waiting"><i></i>Bu turda seçebileceğin aday yok.</div>"#.to_string() } else { cards }
            )
        } else {
            format!(r#"<div class="vv-council-roster">{roster}</div>"#)
        },
        if !voting && host { r#"<button id="vv-vote-open" class="btn-pri vv-council-primary">Oylamayı Başlat</button>"#.to_string() } else { String::new() },
        if voting && host {
            format!(r#"<button id="vv-vote-end" class="btn-pri vv-council-primary" {}>{}</button>"#, if vote_count > 0 { "" } else { "disabled" }, if vote_count < total { format!("Oyları Say · {vote_count}/{total}") } else { "Oyları Say ve Sürgün Et".into() })
        } else {
            String::new()
        }
    ));
}

fn render_endgame() {
    let Some(panel) = el("vv-endgame") else { return };
    let (phase, team, winner_id, revealed_remote) = g(|x| (x.phase.clone(), x.winner_team.clone(), x.winner_id.clone(), x.revealed_roles.clone()));
    let active = phase == "over";
    dom::toggle_class(&panel, "hidden", !active);
    if !active {
        panel.set_inner_html("");
        return;
    }
    let host = host();
    let roles = revealed_remote.unwrap_or_else(|| if host { g(|x| revealed(x)) } else { Vec::new() });
    let winner_name = winner_id.as_deref().map(pname).unwrap_or_default();
    let team = team.unwrap_or_else(|| "village".into());
    let (title, subtitle, seal) = match team.as_str() {
        "vampire" => ("Vampirler kazandı".to_string(), "Köyde karşı koyacak yeterli kişi kalmadı.", "♜"),
        "executioner" => (format!("{} kazandı", if winner_name.is_empty() { "Cellat" } else { &winner_name }), "Gizli hedef oylamayla sürgün edildi.", "†"),
        _ => ("Köylüler kazandı".to_string(), "Son vampir de meclisten silindi.", "⌂"),
    };
    panel.set_inner_html(&format!(
        r#"<div class="vv-winner-seal" data-team="{}">{seal}</div><span class="vv-council-kicker">OYUN SONA ERDİ</span><h2 id="vv-endgame-title">{}</h2><p>{}</p><div class="vv-reveal-roster">{}</div>{}"#,
        esc(&team),
        esc(&title),
        esc(subtitle),
        roles
            .iter()
            .map(|r| {
                let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
                let alive = r["alive"].as_bool().unwrap_or(false);
                format!(
                    r#"<article data-team="{}" class="{}"><span class="vv-end-avatar">{}</span><div><strong>{}</strong><small>{}</small></div><em>{} {}</em></article>"#,
                    esc(&s("team")),
                    if alive { "is-alive" } else { "is-dead" },
                    esc(&initials(&s("name"))),
                    esc(&s("name")),
                    if alive { "HAYATTA KALDI" } else { "ELENDİ" },
                    esc(role_art(&s("role")).0),
                    esc(&s("roleName"))
                )
            })
            .collect::<String>(),
        if host { r#"<button id="vv-restart" class="btn-pri vv-council-primary">Yeni Lobi Kur</button>"# } else { "" }
    ));
}

pub fn render() {
    let (Some(role_el), Some(status), Some(players_el), Some(actions), Some(log_el)) = (el("vampire-role"), el("vampire-status"), el("vampire-players"), el("vampire-actions"), el("vampire-log")) else { return };
    let game = g(|x| x.clone());
    let me_p = mine();
    let me = me();
    let host = host();
    let role = game.local_role.clone();
    if let Some(card) = el("vampire-card") {
        dom::set_attr(&card, "data-phase", &game.phase);
        dom::set_attr(&card, "data-role", role.as_deref().unwrap_or("hidden"));
        dom::toggle_class(&card, "vv-council-mode", matches!(game.phase.as_str(), "day" | "vote" | "vote-result"));
        dom::toggle_class(&card, "vv-endgame-mode", game.phase == "over");
    }
    let talk = game.phase == "day" || game.phase == "vote";
    if let (Some(chat), Some(slot), Some(rail)) = (dom::qs("#vampire-card .vv-lobby-chat"), el("vv-council-chat-slot"), dom::qs("#vampire-card .vv-side-rail")) {
        let _ = if talk { slot.append_child(&chat) } else { rail.append_child(&chat) };
        dom::toggle_class(&chat, "hidden", game.started && !talk);
        dom::set_text_id("vv-lobby-chat-title", if game.started { "MECLİS SOHBETİ" } else { "LOBİ SOHBETİ" });
        if let Some(sub) = dom::qs_in(&chat, ".vv-lobby-chat-head span") {
            dom::set_text(&sub, if game.started { "Yaşayan oyuncular ve botlar burada tartışır" } else { "Yalnızca bu lobinin oyuncuları" });
        }
    }
    role_el.set_inner_html(&if !game.started {
        format!(
            r#"<span class="vv-role-sigil">◈</span><div class="vv-role-copy"><span>MECLİS HAZIRLIĞI</span><strong>{}</strong><p>{}</p></div>"#,
            if host { "Geceyi sen kuruyorsun" } else { "Kurucu hazırlanıyor" },
            if host { "Oyun tarzını, vampir sayısını ve özel rolleri belirle. Denge özeti her seçimin ardından güncellenir." } else { "Kurucu kuralları belirlerken diğer oyuncularla sohbet edebilirsin." }
        )
    } else if let Some(r) = role.as_deref().filter(|r| role_info(r).is_some()) {
        let (glyph, label) = role_art(r);
        format!(
            r#"<span class="vv-role-sigil">{glyph}</span><div class="vv-role-copy"><span>{label} · GİZLİ ROLÜN</span><strong>{}</strong><p>{}</p>{}</div>"#,
            esc(role_name(r)),
            esc(role_desc(r)),
            if game.private_note.is_empty() { String::new() } else { format!("<em>{}</em>", esc(&game.private_note)) }
        )
    } else {
        r#"<span class="vv-role-sigil">◌</span><div class="vv-role-copy"><span>İZLEYİCİ</span><strong>Meclisi dışarıdan izliyorsun</strong><p>Gizli rolün ve oyun aksiyonun bulunmuyor.</p></div>"#.into()
    });
    let phase_label = match game.phase.as_str() {
        "lobby" => "Lobi kuralları".to_string(),
        "night" => format!("{}. gece", game.round),
        "day" => "Gündüz tartışması".into(),
        "vote" => "Köy oylaması".into(),
        "vote-result" => "Sürgün kararı".into(),
        "hunter-shot" => "Avcının son atışı".into(),
        "over" => "Oyun bitti".into(),
        _ => "Hazırlanıyor".into(),
    };
    let vc = game.vote_count.filter(|c| *c > 0).unwrap_or(game.actions.votes.len());
    let base = format!("{phase_label}{}", if game.phase == "vote" { format!(" · Oylar: {vc}/{}", alive_count()) } else { String::new() });
    dom::set_attr(&status, "data-base", &base);
    refresh_timer_label();
    let can_manage_bots = host && game.phase == "lobby" && !game.started;
    let pills: String = game
        .players
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let clickable = p.is_bot && (host || p.operator_id == me);
            let attr = if clickable { format!(r#" data-bot-pill="{}""#, esc(&p.id)) } else { String::new() };
            if p.is_bot {
                return format!(r#"<span class="vv-player-pill vv-player-pill-bot{}"{attr}><span class="u-role-ico" title="Bot">{}</span> {}</span>"#, if p.alive { "" } else { " is-dead" }, icon("bot", 13), esc(&p.name));
            }
            format!(
                r#"<span class="vv-player-pill{}"{attr}><span class="vv-player-avatar">{}</span><span class="vv-player-copy"><strong>{}{}</strong><small>{}</small></span></span>"#,
                if p.alive { "" } else { " is-dead" },
                esc(&initials(&p.name)),
                esc(&p.name),
                if p.id == me { " · Sen" } else { "" },
                if p.alive { format!("Masa {:02}", i + 1) } else { "Elendi".into() }
            )
        })
        .collect();
    let add_pill = if can_manage_bots { format!(r#"<button id="vv-bot-add-pill" class="vv-player-pill vv-bot-add-pill" type="button" {}>+ Yapay oyuncu ekle</button>"#, if game.players.len() >= MAX_PLAYERS { "disabled" } else { "" }) } else { String::new() };
    let selected = SELECTED_BOT.with(|s| s.borrow().clone()).and_then(|id| game.players.iter().find(|p| p.id == id && p.is_bot && (host || p.operator_id == me)).cloned());
    players_el.set_inner_html(&format!("{pills}{add_pill}{}", selected.map(|bt| bot_editor(&bt)).unwrap_or_default()));
    log_el.set_inner_html(&if game.log.is_empty() { "<div>Henüz olay yok.</div>".to_string() } else { game.log.iter().map(|l| format!("<div><span>• </span>{}</div>", esc(l))).collect() });

    let all_alive = alive();
    let mut html = String::new();
    if game.phase == "lobby" {
        if host {
            let (v, special, ignored) = selected_roles(game.players.len(), &game.settings);
            let checks: String = SPECIALS
                .iter()
                .map(|k| format!(r#"<label class="vv-role-toggle" data-role="{k}"><input class="vv-setting" data-key="{k}" type="checkbox" {}><span class="vv-role-check"></span><span>{}</span></label>"#, if game.settings.get(k) { "checked" } else { "" }, role_name(k)))
                .collect();
            let s = &game.settings;
            let sel = |c: bool| if c { "selected" } else { "" };
            html = format!(
                r#"<section class="vv-lobby-settings"><header class="vv-settings-head"><span class="vv-settings-kicker">VAMPİR KÖYLÜ</span><strong>Lobi kuralları</strong><p>Önce oyun tarzını seç, ardından özel rolleri istediğin gibi düzenle.</p></header><div class="vv-setting-grid"><label class="vv-field"><span>Hazır kural paketi</span><select id="vv-preset"><option value="classic" {}>Klasik</option><option value="balanced" {}>Dengeli</option><option value="chaos" {}>Kaos</option></select></label><label class="vv-field"><span>Gece / oylama süresi</span><select id="vv-phase-seconds"><option value="0" {}>Kurucu bitirir</option><option value="60" {}>60 saniye</option><option value="90" {}>90 saniye</option><option value="120" {}>120 saniye</option></select></label><label class="vv-field"><span>Vampir sayısı</span><select id="vv-vampire-count"><option value="auto" {}>Otomatik · {}</option><option value="1" {}>1 vampir</option><option value="2" {}>2 vampir</option><option value="3" {}>3 vampir</option></select></label></div><div class="vv-role-section"><div class="vv-role-section-title"><strong>Özel roller</strong><span>İstediğin rolleri aç</span></div><div class="vv-role-grid">{checks}</div></div><div class="vv-role-summary"><span>DAĞILIM</span><p>{v} Vampir · {} · Köylüler{}</p></div><button id="vampire-start" class="btn-pri vv-start-button" {}>Oyunu Başlat <span>{}/4+</span></button></section>"#,
                sel(s.preset == "classic"),
                sel(s.preset == "balanced"),
                sel(s.preset == "chaos"),
                sel(s.phase_seconds == 0.0),
                sel(s.phase_seconds == 60.0),
                sel(s.phase_seconds == 90.0),
                sel(s.phase_seconds == 120.0),
                sel(s.vampire_count == "auto"),
                recommended_vampires(game.players.len()),
                sel(s.vampire_count == "1"),
                sel(s.vampire_count == "2"),
                sel(s.vampire_count == "3"),
                if special.is_empty() { "Özel rol yok".into() } else { special.iter().map(|k| role_name(k)).collect::<Vec<_>>().join(", ") },
                if ignored.is_empty() { String::new() } else { format!("<em>Yer olmadığı için kapalı: {}</em>", ignored.iter().map(|k| role_name(k)).collect::<Vec<_>>().join(", ")) },
                if game.players.len() < 4 { "disabled" } else { "" },
                game.players.len()
            );
        } else {
            html = r#"<span style="color:#cbbdd5">Kurucunun oyunu başlatmasını bekleyin.</span>"#.into();
        }
    }
    if game.phase == "night" && me_p.as_ref().is_some_and(|m| m.alive) {
        match role.as_deref() {
            Some("vampire") => {
                let mates: HashSet<String> = game.local_teammates.iter().map(|t| t.id.clone()).collect();
                let c: Vec<Player> = all_alive.iter().filter(|p| p.id != me && !mates.contains(&p.id) && (!host || role_of(&p.id).as_deref() != Some("vampire"))).cloned().collect();
                html.push_str(&target_buttons("vampire", &c, "Av seç"));
            }
            Some("doctor") => {
                let prev = last_doctor_target(&me);
                let c: Vec<Player> = all_alive.iter().filter(|p| Some(&p.id) != prev.as_ref()).cloned().collect();
                html.push_str(&target_buttons("doctor", &c, "Koru"));
                if let Some(p) = prev {
                    html.push_str(&format!(r#"<div class="vv-action-rule">Önceki gece koruduğun {} bu gece tekrar seçilemez.</div>"#, esc(&player(&p).map(|x| x.name).unwrap_or_else(|| "oyuncu".into()))));
                }
            }
            Some("seer") => html.push_str(&target_buttons("seer", &all_alive, "Rolünü gör")),
            Some("oracle") => html.push_str(&target_buttons("oracle", &all_alive, "Tarafını sez")),
            Some("fool") => html.push_str(&target_buttons("fool", &all_alive, "İşaret ara")),
            Some("spy") => html.push_str(&target_buttons("spy", &all_alive, "Araştır")),
            Some("healer") if !game.used_healer => html.push_str(&target_buttons("healer", &game.players.iter().filter(|p| !p.alive).cloned().collect::<Vec<_>>(), "Hayata döndür")),
            Some("warrior") if !game.used_warrior => html.push_str(&target_buttons("warrior", &all_alive.iter().filter(|p| p.id != me).cloned().collect::<Vec<_>>(), "Saldır")),
            _ => {}
        }
    }
    if game.phase == "night" && host {
        let missing = required_local_night_action();
        let pending = pending_local_bot_night();
        let text = match (&missing, pending) {
            (Some(m), _) if m == "vampire" => "Önce avını seç".to_string(),
            (Some(_), _) => "Önce gece hedefini seç".into(),
            (None, n) if n > 0 => format!("Bot kararları bekleniyor · {n}"),
            _ => "Geceyi Bitir".into(),
        };
        html.push_str(&format!(r#"<button id="vv-night-end" class="btn-pri" {}>{text}</button>"#, if missing.is_some() || pending > 0 { "disabled" } else { "" }));
    }
    if game.phase == "hunter-shot" && role.as_deref() == Some("hunter") && game.pending_hunter.as_deref() == Some(me.as_str()) {
        html.push_str(&target_buttons("hunter", &all_alive, "Son atış"));
    }
    if game.phase == "hunter-shot" && host && game.actions.single.contains_key("hunter") {
        html.push_str(r#"<button id="vv-hunter-end" class="btn-pri">Avcının Atışını Uygula</button>"#);
    }
    let titles = match game.phase.as_str() {
        "night" => Some(("GECE AKSİYONU", role.as_deref().filter(|r| role_info(r).is_some()).map(|r| format!("{} olarak kararını ver", role_name(r))).unwrap_or_else(|| "Gece sürüyor".into()))),
        "day" => Some(("GÜNDÜZ MECLİSİ", "Sesli kanalda tartışın".into())),
        "vote" => Some(("KÖY KARARI", "Şüphelendiğin kişiye oy ver".into())),
        "hunter-shot" => Some(("SON SÖZ", "Avcının son atışı".into())),
        "over" => Some(("PERDE KAPANDI", "Roller açığa çıktı".into())),
        _ => None,
    };
    if let Some((eyebrow, title)) = titles {
        html = format!(
            r#"<div class="vv-action-intro"><div><span>{eyebrow}</span><strong>{}</strong></div><small>{}</small></div>{html}"#,
            esc(&title),
            if me_p.as_ref().is_some_and(|m| m.alive) { "Kararın diğer oyunculardan gizlidir." } else { "Bu turu izliyorsun." }
        );
    }
    if game.started && !matches!(game.phase.as_str(), "day" | "vote" | "vote-result" | "over") {
        html = format!("{}{html}", private_intel_html());
    }
    actions.set_inner_html(&if html.is_empty() { r#"<div class="vv-waiting"><i></i>Bu aşamada diğer oyuncuların kararları bekleniyor.</div>"#.into() } else { html });
    render_council();
    render_endgame();
    render_chat();
    run_bots_if_needed();
}

// ---------------------------------------------------------------- messages

fn parse_named(v: &Value) -> Vec<Named> {
    v.as_array().map(|a| a.iter().filter_map(|x| serde_json::from_value(x.clone()).ok()).collect()).unwrap_or_default()
}

pub fn handle_message(msg: &Value, peer: &str) {
    let ty = msg["type"].as_str().unwrap_or("");
    let me = me();
    let host_id = g(|x| x.host.clone());
    let from_host = host_id.as_deref() == Some(peer);
    let my_bot = |m: &Value| -> Option<Player> { player(m["botId"].as_str()?).filter(|p| p.is_bot && p.operator_id == me) };
    let s = |k: &str| msg[k].as_str().unwrap_or("").to_string();
    match ty {
        // State, roles and private results come from the elected host only.
        "vv-state" => {
            let Some(h) = msg["host"].as_str() else { return };
            // Kuruculuk devredildiyse lobinin yeni kurucusu da geçerlidir.
            let lobby_host = active_lobby().is_some_and(|l| l["hostId"].as_str() == Some(peer));
            if peer != h || (!lobby_host && host_id.as_ref().is_some_and(|x| x != peer)) {
                return;
            }
            let started = msg["started"].as_bool().unwrap_or(false);
            if !started {
                hide_reveal();
                REVEAL_KEY.with(|k| *k.borrow_mut() = None);
                SELECTIONS.with(|s| s.borrow_mut().clear());
            }
            g(|x| {
                let keep = (x.local_role.take(), std::mem::take(&mut x.local_teammates), x.local_doctor_last.take(), std::mem::take(&mut x.private_intel), std::mem::take(&mut x.chat), std::mem::take(&mut x.private_note));
                *x = blank();
                x.host = Some(h.to_string());
                x.started = started;
                x.phase = msg["phase"].as_str().unwrap_or("lobby").into();
                x.round = msg["round"].as_u64().unwrap_or(0) as u32;
                x.settings = serde_json::from_value(msg["settings"].clone()).unwrap_or_default();
                x.pending_hunter = msg["pendingHunterId"].as_str().map(str::to_string);
                x.phase_ends_at = msg["phaseEndsAt"].as_f64().unwrap_or(0.0);
                x.vote_count = msg["voteCount"].as_u64().map(|v| v as usize);
                x.vote_attempt = msg["voteAttempt"].as_u64().unwrap_or(0) as u32;
                x.vote_candidates = msg["voteCandidates"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect());
                x.last_elimination = Some(msg["lastElimination"].clone()).filter(|v| v.is_object());
                x.winner_id = msg["winnerId"].as_str().map(str::to_string);
                x.winner_team = msg["winnerTeam"].as_str().map(str::to_string);
                x.revealed_roles = msg["revealedRoles"].as_array().cloned();
                x.log = msg["log"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
                x.players = msg["players"].as_array().map(|a| a.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect()).unwrap_or_default();
                (x.local_role, x.local_teammates, x.local_doctor_last, x.private_intel, x.chat, x.private_note) = keep;
            });
            let log = g(|x| x.log.clone());
            remember_public_log(&log);
            open_card();
            render();
        }
        "vv-role" if from_host => {
            let role = s("role");
            let mates = parse_named(&msg["teammates"]);
            let target = s("targetName");
            g(|x| {
                x.local_role = Some(role.clone());
                x.local_teammates = mates.clone();
                if !target.is_empty() {
                    x.private_note = format!("Cellat hedefin: {target}. Hedefin gündüz oylamasıyla sürülürse kazanırsın.");
                }
            });
            render();
            show_reveal(&role, &mates, &target);
        }
        "vv-result" if from_host => {
            receive_private_result(&s("message"));
            render();
        }
        "vv-doctor-history" if from_host => {
            if let Some(t) = msg["targetId"].as_str() {
                g(|x| x.local_doctor_last = Some(t.into()));
                render();
            }
        }
        "vv-bot-doctor-history" if from_host => {
            if let (Some(bt), Some(t)) = (my_bot(msg), msg["targetId"].as_str()) {
                b(|x| x.doctor_last.insert(bt.id, t.into()));
                render();
            }
        }
        "vv-chat-history" => {
            let lobby_host = active_lobby().and_then(|l| l["hostId"].as_str().map(str::to_string));
            if !can_see_chat() || lobby_host.as_deref() != Some(peer) {
                return;
            }
            let Some(list) = msg["messages"].as_array() else { return };
            let chat: Vec<ChatMsg> = list.iter().filter_map(normalize_chat).collect();
            g(|x| x.chat = chat[chat.len().saturating_sub(CHAT_LIMIT)..].to_vec());
            render_chat();
        }
        "vv-chat" => {
            if !can_see_chat() {
                return;
            }
            let sender = s("senderId");
            let (started, talk) = g(|x| (x.started, x.phase == "day" || x.phase == "vote"));
            if started && (!talk || !player(&sender).is_some_and(|p| p.alive)) {
                return;
            }
            if is_bot_id(&sender) {
                if !player(&sender).is_some_and(|p| p.is_bot && p.operator_id == peer) {
                    return;
                }
            } else if !is_lobby_player(peer) || sender != peer {
                return;
            }
            add_chat(msg);
        }
        "vv-action" if host() => {
            if set_action(peer, &s("action"), &s("targetId")) {
                let (phase, round) = g(|x| (x.phase.clone(), x.round));
                rtc::broadcast_to(peer, json!({ "type": "vv-action-ack", "action": s("action"), "targetId": s("targetId"), "phase": phase, "round": round }));
            }
        }
        "vv-action-ack" => {
            let ok = from_host && g(|x| msg["phase"].as_str() == Some(x.phase.as_str()) && msg["round"].as_u64() == Some(x.round as u64));
            if ok {
                SELECTIONS.with(|sl| sl.borrow_mut().insert(selection_key(&s("action")), s("targetId")));
                render();
            }
        }
        "vv-vote" if host() => {
            cast_vote(peer, &s("targetId"));
            let (phase, round) = g(|x| (x.phase.clone(), x.round));
            rtc::broadcast_to(peer, json!({ "type": "vv-action-ack", "action": "vote", "targetId": s("targetId"), "phase": phase, "round": round }));
            publish();
        }
        "vv-bot-action" if host() => {
            if player(&s("botId")).is_some_and(|p| p.is_bot && p.operator_id == peer) {
                set_action(&s("botId"), &s("action"), &s("targetId"));
            }
        }
        "vv-bot-vote" if host() => {
            if player(&s("botId")).is_some_and(|p| p.is_bot && p.operator_id == peer) {
                cast_vote(&s("botId"), &s("targetId"));
                publish();
            }
        }
        "vv-bot-role" if from_host => {
            if let Some(bt) = my_bot(msg) {
                apply_bot_role(&bt.id, &s("role"), &s("targetName"), &parse_named(&msg["teammates"]));
            }
        }
        "vv-bot-note" if from_host => {
            if let Some(bt) = my_bot(msg) {
                let m = s("message");
                add_memory(&bt.id, &format!("Sana özel bilgi: {m}"), "gizli");
                if let Some(t) = msg["intel"]["targetId"].as_str() {
                    let reason = msg["intel"]["reason"].as_str().filter(|r| !r.is_empty()).unwrap_or(&m).to_string();
                    remember_belief(&bt.id, t, msg["intel"]["delta"].as_f64().unwrap_or(0.0), &reason, "doğrulanmış gizli bilgi");
                }
                render();
            }
        }
        "vv-bot-ollama-check" if from_host => {
            if let Some(bt) = my_bot(msg) {
                dom::spawn(run_ollama_check(bt));
            }
        }
        "vv-bot-reward" if from_host => {
            if let Some(bt) = my_bot(msg) {
                let reason: String = s("reason").chars().take(240).collect();
                apply_reward(&bt.id, msg["delta"].as_f64().unwrap_or(0.0), &reason);
                render();
            }
        }
        "vv-bot-ollama-status" => {
            if player(&s("botId")).is_some_and(|p| p.is_bot && p.operator_id == peer) {
                let models: Vec<String> = msg["models"].as_array().map(|a| a.iter().filter_map(|m| m.as_str().map(str::to_string)).collect()).unwrap_or_default();
                b(|x| x.ollama.insert(s("botId"), (if msg["ok"].as_bool().unwrap_or(false) { "ok" } else { "error" }.into(), s("detail"), models)));
                render();
            }
        }
        _ => {}
    }
}

pub fn leave() {
    clear_phase_timer();
    hide_reveal();
    REVEAL_KEY.with(|k| *k.borrow_mut() = None);
    SELECTIONS.with(|s| s.borrow_mut().clear());
    clear_brains();
    g(|x| *x = blank());
    close_local();
}

fn handle_click(e: &web_sys::Event) {
    let Some(t) = dom::closest(e, "button, [data-bot-pill]") else { return };
    match t.id().as_str() {
        "vampire-start" => return start(),
        "vv-night-end" => return resolve_night(false),
        "vv-vote-open" => return open_vote(),
        "vv-vote-end" => return resolve_vote(),
        "vv-result-continue" => return continue_after_vote(),
        "vv-hunter-end" => return hunter_shot(),
        "vv-restart" => return reset_host_lobby(),
        "vv-bot-add-pill" => return add_bot(),
        _ => {}
    }
    if let (Some(action), Some(target)) = (dom::data(&t, "action"), dom::data(&t, "target")) {
        if action == "vote" {
            send_vote(&target);
        } else {
            send_action(&action, &target);
        }
        return;
    }
    if let Some(id) = dom::data(&t, "botPill") {
        let next = SELECTED_BOT.with(|s| {
            let mut s = s.borrow_mut();
            *s = if s.as_deref() == Some(id.as_str()) { None } else { Some(id.clone()) };
            s.clone()
        });
        if let Some(n) = next {
            if !b(|x| x.ollama.contains_key(&n)) {
                request_ollama_check(&n);
            }
        }
        render();
        return;
    }
    let bot = dom::data(&t, "bot").unwrap_or_default();
    if dom::has_class(&t, "vv-bot-check") {
        request_ollama_check(&bot);
    } else if dom::has_class(&t, "vv-bot-remove") {
        SELECTED_BOT.with(|s| *s.borrow_mut() = None);
        remove_bot(&bot);
    } else if dom::has_class(&t, "vv-bot-close") {
        SELECTED_BOT.with(|s| *s.borrow_mut() = None);
        render();
    }
}

fn handle_change(e: &web_sys::Event) {
    let Some(t) = dom::event_target_el(e) else { return };
    let val = dom::el_value(&t);
    match t.id().as_str() {
        "vv-vampire-count" => {
            g(|x| x.settings.vampire_count = val);
            return render();
        }
        "vv-preset" => {
            use_preset(&val);
            return render();
        }
        "vv-phase-seconds" => {
            g(|x| x.settings.phase_seconds = val.parse().unwrap_or(0.0));
            return render();
        }
        _ => {}
    }
    if dom::has_class(&t, "vv-setting") {
        let checked = t.dyn_ref::<web_sys::HtmlInputElement>().is_some_and(|i| i.checked());
        if let Some(k) = dom::data(&t, "key") {
            g(|x| x.settings.set(&k, checked));
        }
        return render();
    }
    let bot = dom::data(&t, "bot").unwrap_or_default();
    if dom::has_class(&t, "vv-bot-name") {
        let n: String = val.trim().chars().take(24).collect();
        set_bot_field(&bot, "name", if n.is_empty() { "Bot" } else { &n });
    } else if dom::has_class(&t, "vv-bot-operator") {
        set_bot_field(&bot, "operatorId", &val);
        request_ollama_check(&bot);
    } else if dom::has_class(&t, "vv-bot-model") {
        let v = if val.trim().is_empty() { default_model() } else { val.trim().to_string() };
        set_bot_field(&bot, "model", &v);
        storage::set(OLLAMA_MODEL_KEY, &v);
    } else if dom::has_class(&t, "vv-bot-language") {
        set_bot_field(&bot, "language", &val);
    } else if dom::has_class(&t, "vv-bot-persona") {
        let p: String = val.trim().chars().take(600).collect();
        set_bot_field(&bot, "persona", &p);
    }
}

pub fn init() {
    dom::on_click("act-vampire", |_| {
        if state::with(|s| s.active_lobby_id.is_some() && !s.is_lobby_host) {
            if state::with(|s| s.spectating) {
                toast::warn("Vampir Köylü lobisine yalnızca oyuncular katılabilir.");
                return;
            }
            open_card();
            render();
        } else {
            reset_host_lobby();
        }
    });
    dom::on_click("vampire-close", |_| {
        if state::with(|s| s.active_lobby_id.is_some()) {
            crate::lobbies::leave_active_lobby();
        }
        close_local();
    });
    dom::on_id("vv-chat-form", "submit", |e| {
        e.prevent_default();
        send_chat();
    });
    dom::on_click("vv-reveal-close", |_| hide_reveal());
    if let Some(card) = el("vampire-card") {
        dom::on_el(&card, "click", |e| {
            if dom::closest(&e, "#vampire-actions, #vampire-players, #vv-council, #vv-endgame").is_some() {
                handle_click(&e);
            }
        });
        dom::on_el(&card, "change", |e| {
            if dom::closest(&e, "#vampire-actions, #vampire-players").is_some() {
                handle_change(&e);
            }
        });
    }
    dom::set_interval(1000, refresh_timer_label);
    dom::set_interval(4000, run_bots_if_needed);
}
