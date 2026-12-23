//! Ayarlar > Bağlantılar (js/net-settings.js).
//!
//! 1. Bağlantı durumu ve testi: sinyal sunucuları, doğrudan bağlantı (STUN /
//!    NAT / WARP), aracı sunucu (TURN) ve DNS; aramadayken kişi kişi bağlantı.
//! 2. Hesabın açık olduğu cihazlar: `device_accounts` satırları + "şu an açık"
//!    bilgisi kişisel konudan. Aynı hesabın cihazları arasındaki `acct_dev`
//!    iletileri hesap kodundan türetilen anahtarla AES-GCM şifrelidir:
//!    `{ type:"acct_dev", fromId, d:<base64 iv|şifreli> }`, AAD = KNK kimliği.
//! 3. Yeni cihaz bağlama: giriş kodu + kodu yenileme.
//! 4. Kurucu ayarı (otomatik ev sahibi).

use crate::i18n::{t, tv};
use crate::modals::{self, futures_oneshot};
use crate::shell::ui::{esc, icon};
use crate::{accounts, bridge, dom, ice, js, jsobj, moderation, mqtt, settings, state, storage, supabase, toast, util};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use teamsync_core::mqtt as codec;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::*;

const ONLINE_FRESH_MS: f64 = 45_000.0;
const TICK_MS: i32 = 2000;
/// Kendi cihazlarıma "açık mısın" sorusu: 15 saniyede bir.
const ASK_EVERY_TICKS: u32 = 8;

/// (kimlik, simge, başlık, açıklama)
const CHECKS: [(&str, &str, &str, &str); 4] = [
    ("sig", "server", "net.sigLabel", "net.sigInfo"),
    ("direct", "zap", "net.directLabel", "net.directInfo"),
    ("turn", "shuffle", "net.turnLabel", "net.turnInfo"),
    ("dns", "globe", "net.dnsLabel", "net.dnsInfo"),
];

#[derive(Clone, Default)]
struct Check {
    /// "ok" | "warn" | "bad" | "idle" | "checking"
    state: &'static str,
    verdict: String,
    detail: String,
    symmetric: bool,
    none: bool,
    warp: bool,
}

fn check(state: &'static str, verdict: String, detail: impl Into<String>) -> Check {
    Check { state, verdict, detail: detail.into(), ..Default::default() }
}

#[derive(Clone)]
struct Online {
    at: f64,
    name: String,
    os: String,
}

#[derive(Default)]
struct Mem {
    ticker: i32,
    ticks: u32,
    results: Option<[Check; 4]>,
    last_test: f64,
    running: bool,
    dns: Option<String>,
    /// peerId → (kayıp, gelen) paket sayıları.
    loss_prev: HashMap<String, (f64, f64)>,
    peers_busy: bool,
    device: Option<Value>,
    /// (KNK kimliği, slot, anahtar)
    chan: Option<(String, u32, JsValue)>,
    online: indexmap::IndexMap<String, Online>,
    nonces: HashMap<String, f64>,
    last_hello: f64,
    inbox: Vec<f64>,
    junk: Vec<f64>,
    signing_out: bool,
    /// `device_accounts` satırları; None = okunamadı.
    dev_rows: Option<Vec<Value>>,
    dev_sig: String,
    founder_sig: String,
}

thread_local! {
    static MEM: RefCell<Mem> = RefCell::new(Mem::default());
}

fn mem<R>(f: impl FnOnce(&mut Mem) -> R) -> R {
    MEM.with(|m| f(&mut m.borrow_mut()))
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

fn is_device_id(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_cloud() -> bool {
    state::with(|s| s.account_kind == "cloud")
}

/// İşi HEMEN başlatır; `ms` içinde bitmezse `fallback` döner.
fn with_timeout<T: Clone + 'static>(f: impl Future<Output = T> + 'static, ms: i32, fallback: T) -> impl Future<Output = T> {
    let (tx, rx) = futures_oneshot::<T>();
    let tx = Rc::new(RefCell::new(Some(tx)));
    let (t2, f2) = (tx.clone(), fallback.clone());
    dom::spawn(async move {
        let v = f.await;
        let tx = tx.borrow_mut().take();
        if let Some(tx) = tx {
            tx(v);
        }
    });
    dom::set_timeout(ms, move || {
        let tx = t2.borrow_mut().take();
        if let Some(tx) = tx {
            tx(f2);
        }
    });
    async move { rx.await.unwrap_or(fallback) }
}

// --------------------------------------------------------------- görünürlük

pub fn is_open() -> bool {
    dom::by_id("settings-modal").is_some_and(|m| !dom::has_class(&m, "hidden")) && dom::qs("[data-settings-content=\"network\"]").is_some_and(|p| dom::has_class(&p, "active"))
}

/// Sayfa gösterildi: bölümleri çizer ve açık kaldıkça tazeler.
pub fn open() {
    build_checks();
    build_peers_info();
    render_checks();
    render_peers();
    render_founder(true);
    render_new_device();
    dom::spawn(load_devices());
    ask_own_devices();
    if mem(|m| m.ticker == 0) {
        let id = dom::set_interval(TICK_MS, on_tick);
        mem(|m| m.ticker = id);
    }
}

fn on_tick() {
    if !is_open() {
        let id = mem(|m| {
            m.loss_prev.clear();
            std::mem::take(&mut m.ticker)
        });
        dom::clear_interval(id);
        return;
    }
    let (ticks, running) = mem(|m| {
        m.ticks = m.ticks.wrapping_add(1);
        (m.ticks, m.running)
    });
    if !running {
        render_checks();
    }
    render_peers();
    render_founder(false);
    render_devices(false);
    if ticks % ASK_EVERY_TICKS == 0 {
        ask_own_devices();
    }
}

/// "Bu ne demek?" düğmesi ve açılır açıklaması.
fn info_toggle(id: &str, key: &str) -> (HtmlElement, HtmlElement) {
    let btn = dom::create_with("button", "net-info-btn", &format!("{}<span>{}</span>", icon("helpCircle", 14), esc(&t("net.whatIs"))));
    dom::set_attr(&btn, "type", "button");
    dom::set_attr(&btn, "aria-expanded", "false");
    dom::set_attr(&btn, "aria-controls", &format!("net-info-{id}"));
    let panel = dom::create_with("div", "net-info", &format!("<p>{}</p>", esc(&t(key))));
    panel.set_id(&format!("net-info-{id}"));
    panel.set_hidden(true);
    let (b2, p2) = (btn.clone(), panel.clone());
    dom::on_el(&btn, "click", move |_| {
        let show = p2.hidden();
        p2.set_hidden(!show);
        dom::set_attr(&b2, "aria-expanded", if show { "true" } else { "false" });
    });
    (btn, panel)
}

fn append(root: &Element, items: &(HtmlElement, HtmlElement)) {
    let _ = root.append_child(&items.0);
    let _ = root.append_child(&items.1);
}

// -------------------------------------------------------------- 1) durum/test

fn build_checks() {
    if let Some(list) = dom::by_id("net-checks") {
        list.set_inner_html("");
        for (id, ico, label, info) in CHECKS {
            let li = dom::create_with(
                "li",
                "net-check",
                &format!(
                    r#"<span class="net-dot" aria-hidden="true"></span>
        <span class="net-check-icon" aria-hidden="true">{}</span>
        <div class="net-check-body">
          <div class="net-check-top"><strong>{}</strong><span class="net-state-label"></span></div>
          <p class="net-verdict"></p>
          <p class="net-detail"></p>
        </div>"#,
                    icon(ico, 18),
                    esc(&t(label))
                ),
            );
            dom::set_attr(&li, "data-check", id);
            dom::set_attr(&li, "data-state", "idle");
            if let Some(body) = dom::qs_in(&li, ".net-check-body") {
                append(&body, &info_toggle(id, info));
            }
            let _ = list.append_child(&li);
        }
    }
    set_test_button();
}

fn set_test_button() {
    let Some(btn) = dom::by_id_as::<HtmlButtonElement>("net-test-btn") else { return };
    let (running, tested) = mem(|m| (m.running, m.results.is_some()));
    let key = if running {
        "net.testRunning"
    } else if tested {
        "net.testAgain"
    } else {
        "net.testRun"
    };
    btn.set_disabled(running);
    dom::set_attr(&btn, "aria-busy", if running { "true" } else { "false" });
    dom::set_attr(&btn, "data-i18n", key);
    dom::set_text(&btn, &t(key));
}

fn turn_entries() -> Vec<Value> {
    ice::ice_servers().into_iter().filter(|e| ice::entry_has_turn(e, true)).collect()
}

fn stun_entries() -> Vec<Value> {
    ice::ice_servers().into_iter().filter(|e| !ice::entry_has_turn(e, false)).collect()
}

fn provider_name(p: &str) -> String {
    match p {
        "cloudflare" => "Cloudflare".into(),
        "quad9" => "Quad9".into(),
        "google" => "Google".into(),
        _ => t("net.dnsProviderSystem"),
    }
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', ':']).next().unwrap_or(url).to_string()
}

/// Test yapılmadıysa satırlar uygulamanın şu anki durumundan doldurulur.
fn live_checks() -> [Check; 4] {
    let brokers = state::global_mqtt().map(|c| c.brokers()).unwrap_or_default();
    let up: Vec<String> = brokers.iter().filter(|b| b.1).map(|b| host_of(&b.0)).collect();
    let sig = if up.is_empty() {
        check(if brokers.is_empty() { "idle" } else { "bad" }, t("net.sigLiveNone"), "")
    } else {
        check("ok", tv("net.sigLive", &[("n", &up.len().to_string()), ("total", &brokers.len().to_string())]), up.join(" · "))
    };
    let (warp, sym, shared) = state::with(|s| (s.warp_detected, s.symmetric_nat_detected, !s.shared_turn.is_empty()));
    let direct = match (warp, sym) {
        (true, _) => check("warn", t("net.directWarp"), ""),
        (_, true) => check("warn", t("net.directSym"), ""),
        _ => check("idle", t("net.directIdle"), ""),
    };
    let turns = turn_entries().len();
    let turn = if turns > 0 {
        check("idle", tv("net.turnConfigured", &[("n", &turns.to_string())]), if shared { t("net.turnShared") } else { String::new() })
    } else if warp || sym {
        check("warn", t("net.turnNoneNeeded"), "")
    } else {
        check("idle", t("net.turnNone"), "")
    };
    let provider = mem(|m| m.dns.clone()).unwrap_or_else(|| "cloudflare".into());
    let dns = if provider == "system" { t("net.dnsSystem") } else { tv("net.dnsLive", &[("provider", &provider_name(&provider))]) };
    [sig, direct, turn, check("idle", dns, "")]
}

fn render_checks() {
    let Some(list) = dom::by_id("net-checks") else { return };
    if mem(|m| m.dns.is_none()) {
        dom::spawn(async {
            let p = bridge::get_dns_provider().await.unwrap_or_else(|| "cloudflare".into());
            mem(|m| m.dns = Some(p));
        });
    }
    let (running, results, last_test) = mem(|m| (m.running, m.results.clone(), m.last_test));
    let rows = if running {
        std::array::from_fn(|_| check("checking", t("net.testRunning"), ""))
    } else {
        results.clone().unwrap_or_else(live_checks)
    };
    for ((id, ..), r) in CHECKS.iter().zip(&rows) {
        let Some(li) = dom::qs_in(&list, &format!("[data-check=\"{id}\"]")) else { continue };
        dom::set_attr(&li, "data-state", r.state);
        let label = match r.state {
            "ok" => "net.stateOk",
            "warn" => "net.stateWarn",
            "bad" => "net.stateBad",
            "checking" => "net.stateChecking",
            _ => "net.stateIdle",
        };
        for (sel, text) in [(".net-state-label", &t(label)), (".net-verdict", &r.verdict), (".net-detail", &r.detail)] {
            if let Some(el) = dom::qs_in(&li, sel) {
                // aria-live: aynı metni yeniden yazmak ekran okuyucuyu konuşturur.
                if dom::text_of(&el) != *text {
                    dom::set_text(&el, text);
                }
                if sel == ".net-detail" {
                    el.set_hidden(text.is_empty());
                }
            }
        }
    }
    let summary = if running {
        t("net.summaryRunning")
    } else if results.is_none() {
        t("net.summaryIdle")
    } else {
        let issues = rows.iter().any(|r| matches!(r.state, "bad" | "warn"));
        let time = crate::i18n::format_time(last_test, None);
        format!("{} {}", t(if issues { "net.summaryIssues" } else { "net.summaryOk" }), tv("net.summaryTime", &[("time", &time)]))
    };
    if let Some(el) = dom::by_id("net-test-summary") {
        if dom::text_of(&el) != summary {
            dom::set_text(&el, &summary);
        }
    }
}

#[derive(Clone)]
struct Probe {
    url: &'static str,
    ok: bool,
    ms: Option<f64>,
}

/// Geçici bir bağlantıyla kendi konusuna yazdığı mesajın dönüş süresini ölçer.
async fn probe_broker(url: &'static str) -> Probe {
    let failed = Probe { url, ok: false, ms: None };
    let Ok(ws) = WebSocket::new_with_str(url, "mqtt") else { return failed };
    ws.set_binary_type(BinaryType::Arraybuffer);
    let topic = format!("teamsync/diag/{}{:x}", util::rand_hex(7), dom::now() as u64);
    let connected = Rc::new(Cell::new(false));
    let (tx, rx) = futures_oneshot::<Probe>();
    let tx = RefCell::new(Some(tx));
    let finish: Rc<dyn Fn(bool, Option<f64>)> = Rc::new(move |ok, ms| {
        let tx = tx.borrow_mut().take();
        if let Some(tx) = tx {
            tx(Probe { url, ok, ms });
        }
    });
    let on_open = {
        let ws = ws.clone();
        Closure::<dyn FnMut(Event)>::new(move |_| {
            let _ = ws.send_with_u8_array(&codec::connect(&format!("diag-{}", util::rand_hex(4)), 30, true));
        })
    };
    let on_message = {
        let (ws, finish, connected) = (ws.clone(), finish.clone(), connected.clone());
        let mut decoder = codec::Decoder::new();
        let mut sent_at = 0.0;
        Closure::<dyn FnMut(Event)>::new(move |e: Event| {
            let Ok(buf) = js::get(&e, "data").dyn_into::<js_sys::ArrayBuffer>() else { return };
            decoder.feed(&js_sys::Uint8Array::new(&buf).to_vec());
            while let Ok(Some(packet)) = decoder.next() {
                match packet {
                    codec::Packet::ConnAck { code: 0, .. } => {
                        connected.set(true);
                        let _ = ws.send_with_u8_array(&codec::subscribe(1, &[(topic.as_str(), 0)]));
                    }
                    codec::Packet::ConnAck { .. } => finish(false, None),
                    codec::Packet::SubAck { granted, .. } if granted.iter().any(|g| *g >= 0x80) => finish(true, None),
                    codec::Packet::SubAck { .. } => {
                        sent_at = dom::perf_now();
                        let _ = ws.send_with_u8_array(&codec::publish(&topic, br#"{"p":1}"#, 0, false, 0));
                    }
                    codec::Packet::Publish { topic: tp, .. } if tp == topic => finish(true, Some((dom::perf_now() - sent_at).round())),
                    _ => {}
                }
            }
        })
    };
    let on_fail = {
        let (finish, connected) = (finish.clone(), connected.clone());
        Closure::<dyn FnMut(Event)>::new(move |_| {
            if !connected.get() {
                finish(false, None);
            }
        })
    };
    ws.set_onopen(Some(on_open.as_ref().unchecked_ref()));
    ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    ws.set_onerror(Some(on_fail.as_ref().unchecked_ref()));
    ws.set_onclose(Some(on_fail.as_ref().unchecked_ref()));
    let timer = dom::set_timeout(9000, move || finish(connected.get(), None));
    let result = rx.await.unwrap_or(failed);
    dom::clear_timeout(timer);
    ws.set_onopen(None);
    ws.set_onmessage(None);
    ws.set_onerror(None);
    ws.set_onclose(None);
    if ws.ready_state() == WebSocket::OPEN {
        let _ = ws.send_with_u8_array(&codec::disconnect());
    }
    let _ = ws.close();
    result
}

async fn test_signalling() -> Check {
    let probes: Vec<_> = mqtt::SIGNALING_BROKERS.iter().copied().map(|url| with_timeout(probe_broker(url), 9500, Probe { url, ok: false, ms: None })).collect();
    let mut res = Vec::new();
    for p in probes {
        res.push(p.await);
    }
    let ok = res.iter().filter(|r| r.ok).count();
    let detail = res
        .iter()
        .map(|r| {
            let text = match (r.ok, r.ms) {
                (true, Some(ms)) => format!("{ms} ms"),
                (true, None) => "OK".into(),
                _ => t("net.sigNoAnswer"),
            };
            format!("{}: {text}", host_of(r.url))
        })
        .collect::<Vec<_>>()
        .join(" · ");
    if ok == 0 {
        check("bad", t("net.sigNone"), detail)
    } else if ok < res.len() {
        check("warn", tv("net.sigSome", &[("n", &ok.to_string()), ("total", &res.len().to_string())]), detail)
    } else {
        check("ok", t("net.sigOk"), detail)
    }
}

/// Tek kullanımlık bir RTCPeerConnection ile ICE adaylarını toplar; `stop_at`
/// geçen bir aday gelince ya da `ms` dolunca biter.
async fn gather(config: Value, ms: i32, stop_at: Option<&'static str>) -> Vec<String> {
    let Ok(pc) = RtcPeerConnection::new_with_configuration(js::to_js(&config).unchecked_ref()) else { return Vec::new() };
    let _channel = pc.create_data_channel("diag");
    let lines: Rc<RefCell<Vec<String>>> = Rc::default();
    let (tx, rx) = futures_oneshot::<()>();
    let tx = RefCell::new(Some(tx));
    let finish: Rc<dyn Fn()> = Rc::new(move || {
        let tx = tx.borrow_mut().take();
        if let Some(tx) = tx {
            tx(());
        }
    });
    let on_candidate = {
        let (lines, finish) = (lines.clone(), finish.clone());
        Closure::<dyn FnMut(RtcPeerConnectionIceEvent)>::new(move |e: RtcPeerConnectionIceEvent| match e.candidate() {
            None => finish(),
            Some(c) => {
                let line = c.candidate();
                let hit = stop_at.is_some_and(|x| line.contains(x));
                lines.borrow_mut().push(line);
                if hit {
                    finish();
                }
            }
        })
    };
    let on_state = {
        let (pc, finish) = (pc.clone(), finish.clone());
        Closure::<dyn FnMut()>::new(move || {
            if pc.ice_gathering_state() == RtcIceGatheringState::Complete {
                finish();
            }
        })
    };
    pc.set_onicecandidate(Some(on_candidate.as_ref().unchecked_ref()));
    pc.set_onicegatheringstatechange(Some(on_state.as_ref().unchecked_ref()));
    if let Ok(offer) = js::call_async(&pc, "createOffer", &[]).await {
        if js::call_async(&pc, "setLocalDescription", &[offer]).await.is_ok() {
            let timer = dom::set_timeout(ms, move || finish());
            rx.await;
            dom::clear_timeout(timer);
        }
    }
    pc.set_onicecandidate(None);
    pc.set_onicegatheringstatechange(None);
    pc.close();
    let out = lines.borrow().clone();
    out
}

/// srflx adayı → (dış adres, dış port, yerel soket "adres:port").
fn srflx(line: &str) -> Option<(String, String, Option<String>)> {
    let p: Vec<&str> = line.split_whitespace().collect();
    if p.len() < 8 || !p[0].to_ascii_lowercase().starts_with("candidate:") || p[6] != "typ" || p[7] != "srflx" {
        return None;
    }
    let after = |k: &str| p.iter().position(|x| *x == k).and_then(|i| p.get(i + 1)).copied();
    let base = after("raddr").zip(after("rport")).filter(|(_, port)| *port != "0").map(|(a, port)| format!("{a}:{port}"));
    Some((p[4].into(), p[5].into(), base))
}

async fn test_direct() -> Check {
    let warp = with_timeout(bridge::detect_warp(), 6000, None);
    let lines = gather(json!({ "iceServers": stun_entries() }), 7000, None).await;
    let warp = warp.await.is_some_and(|w| !w.is_empty());
    let found: Vec<_> = lines.iter().filter_map(|l| srflx(l)).collect();
    // Aynı yerel soketten iki farklı dış port = simetrik NAT (ice.rs ile aynı ölçüt).
    let mut ports: HashMap<&str, &str> = HashMap::new();
    let mut symmetric = false;
    for (_, port, base) in &found {
        if let Some(base) = base {
            symmetric |= *ports.entry(base).or_insert(port) != port;
        }
    }
    let cgnat = found.iter().any(|(ip, ..)| ice::is_cgnat(ip));
    if symmetric {
        state::with_mut(|s| s.symmetric_nat_detected = true);
    }
    let detail = if cgnat { t("net.directCgnat") } else { String::new() };
    let none = found.is_empty();
    let (st, key) = match (none, warp, symmetric) {
        (true, ..) => ("bad", "net.directNone"),
        (_, true, _) => ("warn", "net.directWarp"),
        (_, _, true) => ("warn", "net.directSym"),
        _ => ("ok", "net.directOk"),
    };
    Check { symmetric, none, warp, ..check(st, t(key), detail) }
}

async fn test_turn() -> Check {
    let url = storage::get("teamsync_turn_url").unwrap_or_default();
    if url.starts_with("http") && state::with(|s| s.dynamic_turn_servers.is_empty()) {
        with_timeout(ice::refresh_dynamic_turn(), 3500, ()).await;
    }
    let servers = turn_entries();
    if servers.is_empty() {
        return Check { none: true, ..check("idle", t("net.turnNone"), "") };
    }
    let lines = gather(json!({ "iceServers": servers, "iceTransportPolicy": "relay" }), 9000, Some(" typ relay ")).await;
    let shared = if state::with(|s| s.shared_turn.is_empty()) { String::new() } else { t("net.turnShared") };
    if lines.iter().any(|l| l.contains(" typ relay ")) {
        check("ok", t("net.turnOk"), shared)
    } else {
        check("bad", t("net.turnBad"), shared)
    }
}

async fn test_dns() -> Check {
    let r = with_timeout(bridge::net_dns_check(), 7000, None).await.unwrap_or_default();
    let provider = r["provider"].as_str().map(str::to_string).or_else(|| mem(|m| m.dns.clone())).unwrap_or_else(|| "cloudflare".into());
    mem(|m| m.dns = Some(provider.clone()));
    let name = provider_name(&provider);
    if r["ok"] == json!(true) {
        let ms = r["ms"].as_f64().unwrap_or(0.0).round().to_string();
        return check("ok", tv("net.dnsOk", &[("provider", &name), ("ms", &ms)]), if provider == "system" { t("net.dnsSystem") } else { String::new() });
    }
    check("bad", tv("net.dnsBad", &[("provider", &name)]), s(&r, "error"))
}

fn run_test() {
    if mem(|m| std::mem::replace(&mut m.running, true)) {
        return;
    }
    set_test_button();
    render_checks();
    dom::spawn(async {
        let fail = |key: &str| check("bad", t(key), "");
        // Dördü birden başlar, her birinin kendi süre sınırı var.
        let sig = with_timeout(test_signalling(), 14_000, fail("net.sigNone"));
        let direct = with_timeout(test_direct(), 14_000, fail("net.directNone"));
        let turn = with_timeout(test_turn(), 14_000, fail("net.turnBad"));
        let dns_name = provider_name(&mem(|m| m.dns.clone()).unwrap_or_else(|| "cloudflare".into()));
        let dns = with_timeout(test_dns(), 14_000, check("bad", tv("net.dnsBad", &[("provider", &dns_name)]), ""));
        let (sig, mut direct, mut turn, dns) = (sig.await, direct.await, turn.await, dns.await);
        // İnternet hiç yoksa "doğrudan bağlantı yok" yanıltıcı olur: sebep ağın kendisi.
        if sig.state == "bad" && direct.none {
            direct.verdict = t("net.directNoNet");
        } else if turn.none && (direct.symmetric || direct.warp || direct.none) {
            turn.state = "warn";
            turn.verdict = t("net.turnNoneNeeded");
        }
        mem(|m| {
            m.results = Some([sig, direct, turn, dns]);
            m.last_test = dom::now();
            m.running = false;
        });
        set_test_button();
        render_checks();
    });
}

// -------------------------------------------------------------- 1b) aramadakiler

fn build_peers_info() {
    let Some(card) = dom::by_id("net-peers").and_then(|p| dom::closest_el(&p, ".net-card")) else { return };
    let Some(head) = dom::qs_in(&card, ".net-card-head") else { return };
    for old in dom::qsa_in(&card, ".net-info-btn, .net-info") {
        old.remove();
    }
    let (btn, panel) = info_toggle("call", "net.callInfo");
    let _ = head.append_child(&btn);
    let _ = card.append_child(&panel);
}

struct PeerStats {
    kind: &'static str,
    rtt: Option<f64>,
    loss: Option<f64>,
}

async fn peer_stats(id: &str, pc: Option<RtcPeerConnection>, ping: Option<f64>) -> PeerStats {
    let mut out = PeerStats { kind: "connecting", rtt: None, loss: None };
    let Some(pc) = pc else { return out };
    let Ok(stats) = js::call_async(&pc, "getStats", &[]).await else { return out };
    let mut by_id: HashMap<String, JsValue> = HashMap::new();
    let (mut selected, mut nominated, mut audio) = (None, None, None);
    crate::rtc::for_each_stat(&stats, |r| {
        let id = js::get_str(r, "id").unwrap_or_default();
        match js::get_str(r, "type").as_deref() {
            Some("transport") => selected = js::get_str(r, "selectedCandidatePairId").or(selected.take()),
            Some("candidate-pair") if js::get_bool(r, "nominated") == Some(true) && js::get_str(r, "state").as_deref() == Some("succeeded") => nominated = Some(id.clone()),
            Some("inbound-rtp") if js::get_str(r, "kind").as_deref() == Some("audio") => {
                let (lost, recv) = audio.unwrap_or((0.0, 0.0));
                audio = Some((lost + js::get_f64(r, "packetsLost").unwrap_or(0.0), recv + js::get_f64(r, "packetsReceived").unwrap_or(0.0)));
            }
            _ => {}
        }
        by_id.insert(id, r.clone());
    });
    if let Some(pair) = selected.or(nominated).and_then(|p| by_id.get(&p)) {
        let relay = |key: &str| js::get_str(pair, key).and_then(|c| by_id.get(&c)).and_then(|c| js::get_str(c, "candidateType")).as_deref() == Some("relay");
        out.kind = if relay("localCandidateId") || relay("remoteCandidateId") { "relay" } else { "direct" };
        out.rtt = js::get_f64(pair, "currentRoundTripTime").filter(|x| x.is_finite()).map(|x| (x * 1000.0).round());
    }
    out.rtt = out.rtt.or(ping.filter(|p| p.is_finite()).map(f64::round));
    if let Some((lost, recv)) = audio {
        let prev = mem(|m| m.loss_prev.insert(id.to_string(), (lost, recv)));
        let (pl, pr) = prev.unwrap_or((0.0, 0.0));
        let (dl, dr) = (lost - pl, recv - pr);
        if dl + dr > 0.0 {
            out.loss = Some(((dl / (dl + dr) * 1000.0).round() / 10.0).max(0.0));
        } else if prev.is_some() {
            out.loss = Some(0.0);
        }
    }
    out
}

fn render_peers() {
    let Some(host) = dom::by_id("net-peers") else { return };
    if mem(|m| m.peers_busy) {
        return;
    }
    let peers: Vec<_> = state::peers()
        .into_iter()
        .map(|(id, p)| {
            let p = p.borrow();
            (id, p.name.clone(), p.pc.clone(), p.latency_ms)
        })
        .collect();
    let in_room = state::with(|s| !s.room.is_empty());
    if !in_room || peers.is_empty() {
        if !in_room {
            mem(|m| m.loss_prev.clear());
        }
        let html = format!(r#"<p class="settings-help net-empty">{}</p>"#, esc(&t(if in_room { "net.callAlone" } else { "net.callNone" })));
        if host.inner_html() != html {
            host.set_inner_html(&html);
        }
        return;
    }
    mem(|m| m.peers_busy = true);
    dom::spawn(async move {
        let mut html = String::new();
        for (id, name, pc, ping) in peers {
            let x = peer_stats(&id, pc, ping).await;
            let name = Some(crate::volume::display_name(&id, &name)).filter(|n| !n.is_empty()).unwrap_or_else(|| "—".into());
            let (rtt, loss) = (x.rtt.unwrap_or(0.0), x.loss.unwrap_or(0.0));
            let quality = if x.kind == "connecting" {
                "idle"
            } else if rtt > 300.0 || loss > 5.0 {
                "bad"
            } else if rtt > 150.0 || loss > 2.0 || x.kind == "relay" {
                "warn"
            } else {
                "ok"
            };
            let (label, ico) = match x.kind {
                "relay" => ("net.callRelay", "shuffle"),
                "direct" => ("net.callDirect", "zap"),
                _ => ("net.callConnecting", "clock"),
            };
            let metric = |key: &str, var: &str, v: Option<f64>| v.map(|v| esc(&tv(key, &[(var, &v.to_string())]))).unwrap_or_default();
            html += &format!(
                r#"<div class="net-peer" data-state="{quality}" data-type="{}">
          <span class="net-dot" aria-hidden="true"></span>
          <strong class="net-peer-name">{}</strong>
          <span class="net-peer-type">{}<span>{}</span></span>
          <span class="net-peer-metric">{}</span>
          <span class="net-peer-metric">{}</span>
        </div>"#,
                x.kind,
                esc(&name),
                icon(ico, 14),
                esc(&t(label)),
                metric("net.callPing", "ms", x.rtt),
                metric("net.callLoss", "p", x.loss)
            );
        }
        mem(|m| m.peers_busy = false);
        host.set_inner_html(&html);
    });
}

// ------------------------------------------------ 2) kendi cihazlarım (P2P)

async fn my_device() -> Option<Value> {
    if let Some(d) = mem(|m| m.device.clone()) {
        return Some(d);
    }
    let d = bridge::get_device_info().await.filter(Value::is_object)?;
    mem(|m| m.device = Some(d.clone()));
    Some(d)
}

/// Aynı kodu taşıyan cihazların ortak anahtarı (yerel kabuk koddan türetir).
async fn channel_key() -> Option<JsValue> {
    let fid = state::friend_id();
    if fid.is_empty() || !is_cloud() {
        return None;
    }
    let slot = accounts::current_slot();
    if let Some(k) = mem(|m| m.chan.as_ref().filter(|(f, n, _)| *f == fid && *n == slot).map(|(.., k)| k.clone())) {
        return Some(k);
    }
    let raw = bridge::get_account_channel_key(slot).await.and_then(|h| hex::decode(h).ok()).filter(|r| r.len() == 32)?;
    let key = crate::space::crypto::aes_key(&STANDARD.encode(raw)).await.ok()?;
    mem(|m| m.chan = Some((fid, slot, key.clone())));
    Some(key)
}

/// AES-GCM (`op`: "encrypt" | "decrypt"), AAD = kendi KNK kimliğim.
async fn aes(op: &str, key: &JsValue, iv: &[u8], fid: &str, data: &[u8]) -> Option<Vec<u8>> {
    let subtle = dom::window().crypto().ok()?.subtle();
    let bytes = |b: &[u8]| js_sys::Uint8Array::from(b);
    let params = jsobj! { "name" => "AES-GCM", "iv" => bytes(iv), "additionalData" => bytes(fid.as_bytes()) };
    let out = js::call_async(&subtle, op, &[params, key.clone(), bytes(data).into()]).await.ok()?;
    Some(js_sys::Uint8Array::new(&out).to_vec())
}

/// Aynı hesabın diğer cihazlarına ileti gönderir; `false`: gönderilemedi.
pub async fn send_own_now(inner: Value) -> bool {
    if !state::global_mqtt().is_some_and(|c| c.connected()) {
        return false;
    }
    let (Some(key), Some(me)) = (channel_key().await, my_device().await) else { return false };
    let device = s(&me, "deviceId");
    if !is_device_id(&device) || !inner.is_object() {
        return false;
    }
    let fid = state::friend_id();
    let mut body = inner;
    body["dv"] = json!(device);
    body["ts"] = json!(dom::now_ms());
    body["n"] = json!(util::rand_hex(5));
    let iv = util::random_bytes(12);
    let Some(ct) = aes("encrypt", &key, &iv, &fid, body.to_string().as_bytes()).await else { return false };
    let d = STANDARD.encode([&iv[..], &ct[..]].concat());
    state::publish_user_event(&fid, &json!({ "type": "acct_dev", "fromId": fid, "d": d }), true);
    true
}

/// `send_own_now`, sonucu beklemeden.
pub fn send_own(body: &Value) {
    let body = body.clone();
    dom::spawn(async move {
        send_own_now(body).await;
    });
}

fn hello(me: &Value, ask: bool) -> Value {
    let mut h = json!({ "k": "hello", "nm": s(me, "deviceName"), "os": s(me, "osName") });
    if ask {
        h["q"] = json!(1);
    }
    h
}

pub fn ask_own_devices() {
    dom::spawn(async {
        if let Some(me) = my_device().await {
            send_own_now(hello(&me, true)).await;
        }
    });
}

/// Aynı hesabın diğer cihazlarından gelen kişisel konu olayı (`acct_dev`).
pub fn on_account_event(data: &Value) {
    let Some(d) = data["d"].as_str().filter(|d| d.len() <= 4000) else { return };
    let d = d.to_string();
    dom::spawn(async move {
        let _ = receive(d).await;
    });
}

async fn receive(d: String) -> Option<()> {
    let now = dom::now();
    // Sınır iki ayrı sayaçla: çözülemeyen (çöp) mesajlar kendi kotasını tüketir;
    // yoksa kimliğimi bilen biri çöp yollayarak kendi cihazlarımın gerçek
    // çıkış/yedek/kimlik iletilerini düşürebilirdi.
    let limited = mem(|m| {
        m.junk.retain(|x| now - x < 60_000.0);
        m.inbox.retain(|x| now - x < 60_000.0);
        m.junk.len() > 600 || m.inbox.len() > 60
    });
    if limited {
        return None;
    }
    let key = channel_key().await?;
    let fid = state::friend_id();
    let body = match STANDARD.decode(&d).ok().filter(|b| b.len() >= 13) {
        Some(all) => aes("decrypt", &key, &all[..12], &fid, &all[12..]).await,
        None => None,
    };
    // Başka hesabın / eski kodun anahtarı: yok say.
    let Some(body) = body.and_then(|p| serde_json::from_slice::<Value>(&p).ok()) else {
        mem(|m| m.junk.push(now));
        return None;
    };
    let (dv, nonce) = (s(&body, "dv"), body["n"].as_str()?.to_string());
    let fresh = mem(|m| {
        m.inbox.push(now);
        if !is_device_id(&dv) || body["ts"].as_f64().is_none_or(|ts| (now - ts).abs() > 120_000.0) || m.nonces.contains_key(&nonce) {
            return false;
        }
        m.nonces.insert(nonce, now);
        if m.nonces.len() > 300 {
            m.nonces.retain(|_, at| now - *at <= 130_000.0);
        }
        true
    });
    let me = my_device().await?;
    let my_id = s(&me, "deviceId");
    if !fresh || dv == my_id {
        return None;
    }
    match body["k"].as_str()? {
        "hello" => {
            let short = |k: &str| s(&body, k).chars().take(80).collect::<String>();
            let asks = !matches!(body["q"], Value::Null | Value::Bool(false)) && body["q"] != json!(0);
            let reply = mem(|m| {
                m.online.insert(dv, Online { at: now, name: short("nm"), os: short("os") });
                let reply = asks && now - m.last_hello > 3000.0;
                if reply {
                    m.last_hello = now;
                }
                reply
            });
            if reply {
                send_own(&hello(&me, false));
            }
            if is_open() {
                render_devices(false);
            }
        }
        "signout" => {
            let to = s(&body, "to");
            if (to != "*" && to != my_id) || mem(|m| std::mem::replace(&mut m.signing_out, true)) {
                return None;
            }
            dom::set_timeout(5000, || mem(|m| m.signing_out = false));
            accounts::remote_sign_out().await;
            dom::set_timeout(400, || toast::warn(&t("net.devRemoteSignedOut")));
        }
        // Mesaj yedeği anahtarı, hesap kimliği, grup anahtar dönemleri.
        "bkreq" | "bkkey" => crate::msg_backup::on_own_device(&body, &my_id),
        "idreq" | "idkey" => crate::space::dm_e2ee::on_own_device(&body, &my_id),
        "gkreq" => crate::space::groups::on_own_device_epochs(&body["g"]),
        _ => {}
    }
    Some(())
}

// ----------------------------------------------------- 2) cihaz listesi (UI)

async fn load_devices() {
    my_device().await;
    mem(|m| m.dev_rows = None);
    if is_cloud() && supabase::available() {
        if let Some(uid) = with_timeout(supabase::user_id(), 5000, None).await {
            let query = async move {
                supabase::from("device_accounts")
                    .eq("user_id", &uid)
                    .order("last_seen", false)
                    .limit(20)
                    .select("device_id, device_name, os_name, last_seen, kind")
                    .await
                    .ok()
            };
            let rows = with_timeout(query, 8000, None).await.and_then(|v| v.as_array().cloned());
            mem(|m| m.dev_rows = rows);
        }
    }
    render_devices(true);
}

struct Row {
    id: String,
    name: String,
    os: String,
    last: String,
    on: bool,
}

fn go_account_button() -> String {
    format!(r#"<button type="button" class="settings-test-button net-go-account">{}<span>{}</span></button>"#, icon("devices", 15), esc(&t("net.goAccount")))
}

fn note(key: &str, ico: &str, cls: &str) -> String {
    format!(r#"<div class="settings-callout {cls}" role="note">{}<p>{}</p></div>"#, icon(ico, 18), esc(&t(key)))
}

fn device_row(d: &Row, mine: bool) -> String {
    let last = if !mine && !d.last.is_empty() { tv("net.devLastLogin", &[("time", &settings::format_user_date_time(&json!(d.last)))]) } else { String::new() };
    let sub = [d.os.clone(), last].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    let sign_out = if mine {
        String::new()
    } else {
        format!(
            r#"<button type="button" class="settings-test-button net-signout-btn" data-signout="{}" {}>{}<span>{}</span></button>"#,
            esc(&d.id),
            if d.on { String::new() } else { format!(r#"disabled title="{}""#, esc(&t("net.devOfflineHint"))) },
            icon("logOut", 14),
            esc(&t("net.devSignOut"))
        )
    };
    format!(
        r#"<div class="net-device{}" data-device="{}" data-state="{}">
        <span class="net-device-icon" aria-hidden="true">{}</span>
        <div class="net-device-main">
          <div class="net-device-top"><strong>{}</strong>{}</div>
          <span class="net-device-sub">{}</span>
        </div>
        <span class="net-device-status"><span class="net-dot" aria-hidden="true"></span><span>{}</span></span>
        {sign_out}
      </div>"#,
        if mine { " is-this" } else { "" },
        esc(&d.id),
        if d.on { "ok" } else { "idle" },
        icon("monitor", 18),
        esc(&if d.name.is_empty() { t("net.devUnnamed") } else { d.name.clone() }),
        if mine { format!(r#"<span class="settings-account-active">{}</span>"#, esc(&t("net.devThis"))) } else { String::new() },
        esc(&sub),
        esc(&t(if d.on { "net.devOnline" } else { "net.devOffline" }))
    )
}

fn render_devices(force: bool) {
    let Some(host) = dom::by_id("net-devices") else { return };
    let cloud = is_cloud();
    let kind = state::with(|s| s.account_kind.clone());
    let now = dom::now();
    let (me, rows, online) = mem(|m| (m.device.clone().unwrap_or_default(), m.dev_rows.clone(), m.online.clone()));
    let my_id = s(&me, "deviceId");
    let is_on = |id: &str| online.get(id).is_some_and(|o| now - o.at < ONLINE_FRESH_MS);
    let mut list: Vec<Row> = Vec::new();
    if cloud {
        for r in rows.iter().flatten() {
            let id = s(r, "device_id");
            if !is_device_id(&id) || id == my_id {
                continue;
            }
            let o = online.get(&id);
            let or = |v: String, alt: Option<&String>| if v.is_empty() { alt.cloned().unwrap_or_default() } else { v };
            list.push(Row { name: or(s(r, "device_name"), o.map(|o| &o.name)), os: or(s(r, "os_name"), o.map(|o| &o.os)), last: s(r, "last_seen"), on: is_on(&id), id });
        }
        for (id, o) in &online {
            if is_on(id) && *id != my_id && !list.iter().any(|d| d.id == *id) {
                list.push(Row { id: id.clone(), name: o.name.clone(), os: o.os.clone(), last: String::new(), on: true });
            }
        }
        list.sort_by(|a, b| b.on.cmp(&a.on).then_with(|| b.last.cmp(&a.last)));
    }
    let sig = json!([kind, rows.is_some(), my_id, list.iter().map(|d| json!([d.id, d.on, d.last, d.name])).collect::<Vec<_>>()]).to_string();
    if !force && mem(|m| m.dev_sig == sig) {
        return;
    }
    mem(|m| m.dev_sig = sig);
    let mine = Row { id: my_id, name: s(&me, "deviceName"), os: s(&me, "osName"), last: String::new(), on: true };
    let mut html = format!(r#"<div class="net-devices">{}{}</div>"#, device_row(&mine, true), list.iter().map(|d| device_row(d, false)).collect::<String>());
    if !cloud {
        html += &note("net.devLegacy", "info", "net-callout");
        html += &go_account_button();
    } else {
        if rows.is_none() {
            html += &format!(r#"<p class="settings-help">{}</p>"#, esc(&t("net.devServerUnreachable")));
        } else if list.is_empty() {
            html += &format!(r#"<p class="settings-help">{}</p>"#, esc(&t("net.devNoOthers")));
        }
        html += &format!(
            r#"<div class="net-actions"><button type="button" id="net-signout-all" class="settings-test-button net-danger-btn">{}<span>{}</span></button></div>"#,
            icon("logOut", 15),
            esc(&t("net.devSignOutAll"))
        );
    }
    host.set_inner_html(&html);
    append(&host, &info_toggle("devices", "net.devInfo"));
}

async fn sign_out_device(id: String) {
    if !is_device_id(&id) {
        return;
    }
    let name = mem(|m| {
        let row = m.dev_rows.iter().flatten().find(|r| r["device_id"].as_str() == Some(id.as_str())).map(|r| s(r, "device_name"));
        row.filter(|n| !n.is_empty()).or_else(|| m.online.get(&id).map(|o| o.name.clone()).filter(|n| !n.is_empty()))
    })
    .unwrap_or_else(|| t("net.devUnnamed"));
    if !modals::confirm_with(&t("net.devSignOutTitle"), &tv("net.devSignOutConfirm", &[("name", &name)]), true, &t("net.devSignOut")).await {
        return;
    }
    if send_own_now(json!({ "k": "signout", "to": id })).await {
        toast::ok(&t("net.devSent"));
        mem(|m| m.online.shift_remove(&id));
        render_devices(true);
    } else {
        toast::danger(&t("net.devSendFailed"));
    }
}

async fn sign_out_all() {
    if !modals::confirm_with(&t("net.devSignOutAllTitle"), &t("net.devSignOutAllConfirm"), true, &t("net.devSignOutAll")).await {
        return;
    }
    let sent = send_own_now(json!({ "k": "signout", "to": "*" })).await;
    let server = supabase::available() && supabase::sign_out_others().await;
    if sent || server {
        toast::ok(&t("net.devSentAll"));
    } else {
        toast::danger(&t("net.devSendFailed"));
    }
    if sent {
        mem(|m| m.online.clear());
        render_devices(true);
    }
}

// ------------------------------------------------------ 3) yeni cihaz bağla

fn render_new_device() {
    let Some(host) = dom::by_id("net-newdev") else { return };
    if !is_cloud() {
        host.set_inner_html(&format!("{}{}", note("net.newLegacy", "info", "net-callout"), go_account_button()));
        return;
    }
    let imported = accounts::is_imported_slot(accounts::current_slot());
    // Mesaj yedeği açıksa DM geçmişi, gruplar ve sunucu listesi de gelir.
    let backup = crate::msg_backup::is_active();
    let steps: String = ["net.newStep1", "net.newStep2", "net.newStep3"]
        .iter()
        .enumerate()
        .map(|(i, k)| format!(r#"<li><span class="net-step-num" aria-hidden="true">{}</span><span>{}</span></li>"#, i + 1, esc(&t(k))))
        .collect();
    let e = |k: &str| esc(&t(k));
    let slots = tv("net.newSlots", &[("n", &accounts::device_accounts().len().to_string()), ("max", &accounts::MAX_DEVICE_ACCOUNTS.to_string())]);
    let backup_line = if backup {
        format!(r#"<p class="net-moves-backup" data-backup="on">{}<span>{}</span></p>"#, icon("shield", 13), e("net.newMovesBackup"))
    } else {
        String::new()
    };
    let rotate = if imported {
        String::new()
    } else {
        format!(r#"<button id="net-rotate-btn" class="settings-test-button net-danger-btn" type="button">{}<span>{}</span></button>"#, icon("refresh", 14), e("net.newRotate"))
    };
    host.set_inner_html(&format!(
        r#"<ol class="net-steps">{steps}</ol>
      <label class="settings-field-label" for="net-login-code">{}</label>
      <div class="settings-code-row">
        <code id="net-login-code" class="settings-code is-masked" tabindex="0">{}</code>
        <button id="net-login-code-toggle" class="settings-test-button" type="button">{}</button>
        <button id="net-login-code-copy" class="settings-test-button" type="button">{}</button>
      </div>
      <p id="net-login-code-missing" class="settings-help" hidden>{}</p>
      {}
      <p class="settings-help">{}</p>
      <div class="net-moves">
        <div><strong>{}<span>{}</span></strong><p>{}</p><p>{}</p><p class="net-moves-keys">{}<span>{}</span></p>{backup_line}</div>
        <div><strong>{}<span>{}</span></strong><p>{}</p></div>
      </div>
      <div class="net-rotate">
        <div><strong>{}</strong><p>{}</p></div>
        {rotate}
      </div>"#,
        e("net.newCodeLabel"),
        "•".repeat(32),
        e("settings.show"),
        e("settings.copy"),
        e("net.newNoCode"),
        note("net.newWarn", "alert", "is-warn"),
        esc(&slots),
        icon("check", 14),
        e("net.newMovesTitle"),
        e("net.newMoves"),
        e("net.newMovesAvatar"),
        icon("lock", 13),
        e(if backup { "net.newMovesKeysBackup" } else { "net.newMovesKeys" }),
        icon("monitor", 14),
        e("net.newStaysTitle"),
        e(if backup { "net.newStaysBackup" } else { "net.newStays" }),
        e("net.newRotate"),
        e(if imported { "net.newRotateImported" } else { "net.newRotateDesc" }),
    ));
    dom::spawn(async {
        let has = settings::load_account_code().await;
        for id in ["net-login-code-toggle", "net-login-code-copy"] {
            if let Some(b) = dom::by_id_as::<HtmlButtonElement>(id) {
                b.set_disabled(!has);
            }
        }
        if let Some(p) = dom::by_id("net-login-code-missing") {
            p.set_hidden(has);
        }
    });
}

/// Giriş kodunu yenileme: açık cihazlara (eski anahtarla) çıkış komutu → yeni
/// sayaç "bekliyor" diye diske → sunucu parolası → onay. Ağ hatasında bekleyen
/// sayaç bırakılır: girişte önce eski, olmazsa yeni parola denenir; sahibi
/// kendi hesabından kilitlenmez.
async fn rotate_code() {
    let slot = accounts::current_slot();
    if accounts::is_imported_slot(slot) {
        return;
    }
    if !supabase::available() {
        toast::danger(&t("net.newRotateFailed"));
        return;
    }
    if !modals::confirm_with(&t("net.newRotateTitle"), &t("net.newRotateConfirm"), true, &t("net.newRotate")).await {
        return;
    }
    let set_busy = |on: bool| {
        if let Some(b) = dom::by_id_as::<HtmlButtonElement>("net-rotate-btn") {
            b.set_disabled(on);
        }
    };
    set_busy(true);
    send_own_now(json!({ "k": "signout", "to": "*" })).await;
    let begin = bridge::code_rotation(slot, "begin").await.unwrap_or_default();
    let res = match begin["password"].as_str().filter(|p| !p.is_empty()) {
        None => Err("storage".to_string()),
        Some(password) => match supabase::update_password(password).await {
            Ok(()) => Ok(()),
            Err(e) => {
                if !e.is_unreachable() {
                    bridge::code_rotation(slot, "abort").await;
                }
                Err(e.message)
            }
        },
    };
    if let Err(e) = res {
        toast::danger(&format!("{}{e}", t("net.newRotateFailed")));
        set_busy(false);
        return;
    }
    bridge::code_rotation(slot, "commit").await;
    supabase::sign_out_others().await;
    mem(|m| {
        m.chan = None;
        m.online.clear();
    });
    toast::ok(&t("net.newRotateDone"));
    render_new_device();
    render_devices(true);
}

// ---------------------------------------------------------------- 4) kurucu

fn render_founder(force: bool) {
    let Some(host) = dom::by_id("net-founder") else { return };
    let (in_room, mine) = state::with(|s| (!s.room.is_empty(), !s.room.is_empty() && s.is_room_founder));
    let sig = format!("{in_room}|{mine}");
    if force || mem(|m| m.founder_sig != sig) || dom::by_id("net-autohost-default").is_none() {
        mem(|m| m.founder_sig = sig);
        let e = |k: &str| esc(&t(k));
        let room_row = if in_room {
            format!(
                r#"<div class="settings-row net-switch-row">
          <div><strong id="net-autohost-room-label">{}</strong><p id="net-autohost-room-desc">{}</p></div>
          <label class="switch"><input type="checkbox" id="net-autohost-room" aria-labelledby="net-autohost-room-label" aria-describedby="net-autohost-room-desc" {}><span class="slider round"></span></label>
        </div>"#,
                e("net.founderRoom"),
                e(if mine { "net.founderRoomMine" } else { "net.founderRoomOther" }),
                if mine { "" } else { "disabled" }
            )
        } else {
            String::new()
        };
        host.set_inner_html(&format!(
            r#"<div class="net-card-head"><strong>{}<span>{}</span></strong></div>
        <p class="settings-help net-founder-text">{}</p>
        <p class="settings-help net-founder-text">{}</p>
        <div class="settings-row net-switch-row">
          <div><strong id="net-autohost-default-label">{}</strong><p>{}</p></div>
          <label class="switch"><input type="checkbox" id="net-autohost-default" aria-labelledby="net-autohost-default-label"><span class="slider round"></span></label>
        </div>
        {room_row}"#,
            icon("crown", 16),
            e("net.founderLabel"),
            e("net.founderWhat"),
            e("net.founderAuto"),
            e("net.founderDefault"),
            e("net.founderDefaultDesc"),
        ));
        append(&host, &info_toggle("founder", "net.founderOff"));
    }
    dom::set_checked("net-autohost-default", moderation::auto_host_default());
    dom::set_checked("net-autohost-room", moderation::room_auto_host());
}

fn on_founder_change(e: &Event) {
    let Some(input) = dom::event_target_el(e).and_then(|x| x.dyn_into::<HtmlInputElement>().ok()) else { return };
    match input.id().as_str() {
        "net-autohost-default" => {
            moderation::set_auto_host_default(input.checked());
            if state::with(|s| !s.room.is_empty() && s.is_room_founder) {
                moderation::set_room_auto_host(input.checked());
            }
            render_founder(false);
        }
        "net-autohost-room" => {
            if !moderation::set_room_auto_host(input.checked()) {
                input.set_checked(moderation::room_auto_host());
            }
        }
        _ => {}
    }
}

/// Bir kez, sayfa yüklenince: bölümler yeniden çizilse de dinleyiciler kalır.
pub fn init() {
    dom::on_click("net-test-btn", |_| run_test());
    dom::on_click("net-devices", |e| {
        if let Some(b) = dom::closest(&e, "[data-signout]") {
            dom::spawn(sign_out_device(dom::data(&b, "signout").unwrap_or_default()));
        } else if dom::closest(&e, "#net-signout-all").is_some() {
            dom::spawn(sign_out_all());
        } else if dom::closest(&e, ".net-go-account").is_some() {
            settings::set_settings_panel("account");
        }
    });
    dom::on_click("net-newdev", |e| {
        if dom::closest(&e, "#net-login-code-toggle").is_some() {
            settings::toggle_login_code("net-login-code", "net-login-code-toggle");
        } else if dom::closest(&e, "#net-login-code-copy").is_some() {
            settings::copy_account_code();
        } else if dom::closest(&e, "#net-rotate-btn").is_some() {
            dom::spawn(rotate_code());
        } else if dom::closest(&e, ".net-go-account").is_some() {
            settings::set_settings_panel("account");
        }
    });
    dom::on_id("net-founder", "change", |e| on_founder_change(&e));
    dom::on_click("net-advanced-toggle", |e| {
        let (Some(btn), Some(body)) = (dom::closest(&e, "#net-advanced-toggle"), dom::by_id("net-advanced")) else { return };
        let show = dom::has_class(&body, "hidden");
        dom::toggle_class(&body, "hidden", !show);
        dom::set_attr(&btn, "aria-expanded", if show { "true" } else { "false" });
    });
    for event in ["ts:autohost", "ts:founder"] {
        dom::on_el(dom::document().as_ref(), event, |_| {
            if is_open() {
                render_founder(false);
            }
        });
    }
}
