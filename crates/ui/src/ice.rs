//! ICE configuration: STUN/TURN servers, TURN URL expansion (narrow by
//! default, wide after a failed gathering), DoH resolution of TURN hosts
//! (survives a broken local resolver such as Cloudflare WARP's), TURN shared
//! by room members, WARP / symmetric-NAT / CGNAT detection and diagnosis.

use crate::i18n::t;
use crate::state;
use crate::storage;
use crate::toast::{self, Kind};
use serde_json::{json, Value};
use wasm_bindgen::JsCast;

pub fn custom_turn() -> (String, String, String) {
    (
        storage::get("teamsync_turn_url").unwrap_or_default(),
        storage::get("teamsync_turn_user").unwrap_or_default(),
        storage::get("teamsync_turn_pass").unwrap_or_default(),
    )
}

pub struct TurnHost {
    pub scheme: String,
    pub host: String,
}

pub fn parse_turn_host(url: &str) -> Option<TurnHost> {
    let u = url.trim();
    let (scheme, rest) = if let Some(r) = u.strip_prefix("turns:") {
        ("turns", r)
    } else if let Some(r) = u.strip_prefix("turn:") {
        ("turn", r)
    } else {
        return None;
    };
    let end = rest.find([':', '?', '/']).unwrap_or(rest.len());
    let host = &rest[..end];
    if host.is_empty() {
        return None;
    }
    let tail = &rest[end..];
    // Only ":port" and "?query" may follow.
    if tail.starts_with('/') {
        return None;
    }
    Some(TurnHost { scheme: scheme.into(), host: host.into() })
}

pub fn is_ip_literal(host: &str) -> bool {
    host.contains('[') || {
        let parts: Vec<&str> = host.split('.').collect();
        parts.len() == 4 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
    }
}

fn turn_ip_cache() -> serde_json::Map<String, Value> {
    storage::get_value("teamsync_turn_ip_cache").as_object().cloned().unwrap_or_default()
}

/// URLs to try for ONE TURN host. Narrow mode (default) ≤ 3 URLs: what the
/// user typed, TCP/443 and TLS/443. Wide mode adds :80 variants and cached
/// IP literals (every extra URL costs an Allocate per network interface).
pub fn build_turn_url_list(raw: &str, wide: bool) -> Vec<String> {
    let Some(p) = parse_turn_host(raw) else { return vec![raw.to_string()] };
    if is_ip_literal(&p.host) {
        return vec![raw.to_string()];
    }
    let mut urls = vec![raw.to_string()];
    let mut push = |u: String| {
        if !urls.contains(&u) {
            urls.push(u);
        }
    };
    push(format!("turn:{}:443?transport=tcp", p.host));
    push(format!("turns:{}:443?transport=tcp", p.host));
    if wide {
        push(format!("turn:{}:80?transport=tcp", p.host));
        push(format!("turn:{}:80", p.host));
        push(format!("turn:{}:443", p.host));
        if let Some(ips) = turn_ip_cache().get(&p.host).and_then(|e| e["ips"].as_array().cloned()) {
            for ip in ips.iter().filter_map(|v| v.as_str()).take(2) {
                push(format!("turn:{ip}:443?transport=tcp"));
                push(format!("turn:{ip}:80?transport=tcp"));
            }
        }
    }
    urls
}

/// The RTCIceServer list as JSON (urls may be a string or an array).
pub fn ice_servers() -> Vec<Value> {
    let (custom_url, custom_user, custom_pass) = custom_turn();
    let (wide, dynamic, shared) = state::with(|s| (s.ice_wide_mode, s.dynamic_turn_servers.clone(), s.shared_turn.clone()));
    // Two STUN servers from DIFFERENT providers (real redundancy).
    let mut servers = vec![json!({ "urls": "stun:stun.l.google.com:19302" }), json!({ "urls": "stun:stun.cloudflare.com:3478" })];
    let mut seen: Vec<String> = Vec::new();
    let mut add = |raw: &str, user: &str, pass: &str| {
        if !(raw.starts_with("turn:") || raw.starts_with("turns:")) || user.is_empty() || pass.is_empty() {
            return;
        }
        let key = format!("{}|{user}", parse_turn_host(raw).map(|p| p.host).unwrap_or_else(|| raw.to_string()));
        if seen.contains(&key) {
            return;
        }
        seen.push(key);
        servers.push(json!({ "urls": build_turn_url_list(raw, wide), "username": user, "credential": pass }));
    };
    if !custom_url.is_empty() && !custom_url.starts_with("http") && !custom_user.is_empty() && !custom_pass.is_empty() {
        for u in custom_url.split(',').map(str::trim).filter(|u| !u.is_empty()) {
            add(u, &custom_user, &custom_pass);
        }
    }
    for s in dynamic.iter().chain(shared.iter()) {
        add(s["urls"].as_str().unwrap_or(""), s["username"].as_str().unwrap_or(""), s["credential"].as_str().unwrap_or(""));
    }
    servers
}

pub fn entry_has_turn(s: &Value, require_credential: bool) -> bool {
    if require_credential && s["username"].as_str().unwrap_or("").is_empty() {
        return false;
    }
    let is_turn = |u: &Value| u.as_str().is_some_and(|u| u.starts_with("turn:") || u.starts_with("turns:"));
    match &s["urls"] {
        Value::Array(a) => a.iter().any(is_turn),
        v => is_turn(v),
    }
}

pub fn has_turn() -> bool {
    ice_servers().iter().any(|s| entry_has_turn(s, true))
}

/// Initial transport policy: relay right away when the user forces it or a
/// tunnel / symmetric NAT makes direct P2P hopeless (and TURN exists).
pub fn preferred_policy() -> &'static str {
    let (use_relay, warp, sym) = state::with(|s| (s.use_relay, s.warp_detected, s.symmetric_nat_detected));
    if use_relay || ((warp || sym) && has_turn()) {
        "relay"
    } else {
        "all"
    }
}

pub fn rtc_configuration(policy: &str) -> web_sys::RtcConfiguration {
    let cfg = web_sys::RtcConfiguration::new();
    cfg.set_ice_servers(&crate::js::to_js(&ice_servers()));
    crate::js::set(&cfg, "iceTransportPolicy", policy);
    cfg
}

/// Re-applies the server list to every peer that is not connected yet.
pub fn reconfigure_unconnected(restart: bool) {
    for (id, pref) in state::peers() {
        let pc = pref.borrow().pc.clone();
        let Some(pc) = pc else { continue };
        let st = pc.ice_connection_state();
        if matches!(st, web_sys::RtcIceConnectionState::Connected | web_sys::RtcIceConnectionState::Completed) {
            continue;
        }
        if pc.set_configuration_with_configuration(&rtc_configuration(preferred_policy())).is_err() {
            continue;
        }
        if restart {
            {
                let mut p = pref.borrow_mut();
                p.last_restart_at = 0.0;
                p.restart_backoff_step = 0;
            }
            crate::rtc::attempt_ice_restart(&id);
        }
    }
}

// --- NAT behaviour --------------------------------------------------------

/// `candidate:… typ srflx … rport N` → (address, port, rport).
fn parse_srflx(line: &str) -> Option<(String, String, String)> {
    let rest = line.strip_prefix("candidate:")?;
    let parts: Vec<&str> = rest.split(' ').collect();
    if parts.len() < 8 || parts.get(6) != Some(&"typ") || parts.get(7) != Some(&"srflx") {
        return None;
    }
    let addr = parts[4].to_string();
    let port = parts[5].to_string();
    let rport = parts.iter().position(|p| *p == "rport").and_then(|i| parts.get(i + 1)).map(|s| s.to_string()).unwrap_or_default();
    Some((addr, port, rport))
}

pub fn is_cgnat(addr: &str) -> bool {
    let mut it = addr.split('.');
    match (it.next().and_then(|a| a.parse::<u32>().ok()), it.next().and_then(|b| b.parse::<u32>().ok())) {
        (Some(100), Some(b)) => (64..=127).contains(&b),
        _ => false,
    }
}

/// Teredo, link-local and loopback candidates are never useful and can make
/// TURN prune its own allocation; they are dropped both ways.
pub fn is_junk_candidate(candidate_line: &str) -> bool {
    let line = candidate_line.to_lowercase();
    if line.is_empty() {
        return false;
    }
    let addr = line.split(' ').nth(4).unwrap_or("");
    addr.starts_with("127.") || addr == "::1" || addr.starts_with("fe80:") || addr.starts_with("2001:0:") || addr.starts_with("2001:0000:")
}

/// Same local port mapped to two different external ports ⇒ symmetric NAT.
pub fn note_nat_from_candidate(line: &str) {
    let Some((addr, port, rport)) = parse_srflx(line) else { return };
    if is_cgnat(&addr) && !state::with(|s| s.cgnat_detected) {
        state::with_mut(|s| s.cgnat_detected = true);
        crate::log!("Carrier-grade NAT address {addr}: unreachable from outside, port forwarding cannot help");
    }
    if rport.is_empty() || state::with(|s| s.symmetric_nat_detected) {
        return;
    }
    let seen = state::with_mut(|s| {
        let prev = s.srflx_by_local_port.get(&rport).cloned();
        if prev.is_none() {
            s.srflx_by_local_port.insert(rport.clone(), port.clone());
        }
        prev
    });
    match seen {
        None => {}
        Some(p) if p == port => {}
        Some(p) => {
            state::with_mut(|s| s.symmetric_nat_detected = true);
            let turn = has_turn();
            crate::warn!("SYMMETRIC NAT (local port {rport} -> external {p} and {port}); {}", if turn { "TURN relay preferred" } else { "no TURN, connection may fail" });
            toast::show(&t(if turn { "toast.warpDetectedWithTurn" } else { "toast.warpDetectedNoTurn" }), Kind::Warn);
        }
    }
}

// --- TURN over HTTP APIs / DoH ---------------------------------------------

async fn fetch_json(url: &str, accept_dns: bool, timeout_ms: i32) -> Option<Value> {
    let init = web_sys::RequestInit::new();
    if let Ok(signal) = js_sys::Reflect::get(&js_sys::global(), &"AbortSignal".into()) {
        if let Ok(sig) = crate::js::call(&signal, "timeout", &[timeout_ms.into()]) {
            init.set_signal(sig.dyn_ref::<web_sys::AbortSignal>());
        }
    }
    if accept_dns {
        let h = web_sys::Headers::new().ok()?;
        let _ = h.set("accept", "application/dns-json");
        init.set_headers(&h);
    }
    let resp = crate::js::await_promise(crate::dom::window().fetch_with_str_and_init(url, &init)).await.ok()?;
    let resp: web_sys::Response = resp.dyn_into().ok()?;
    let json = crate::js::await_promise(resp.json().ok()?).await.ok()?;
    crate::js::from_js(json)
}

/// Resolves a host through IP-literal DoH endpoints (bypasses local DNS).
pub async fn doh_resolve(host: &str) -> Vec<String> {
    let enc = js_sys::encode_uri_component(host).as_string().unwrap_or_default();
    let endpoints = [
        (format!("https://1.1.1.1/dns-query?name={enc}&type=A"), true),
        (format!("https://8.8.8.8/resolve?name={enc}&type=A"), false),
    ];
    let mut ips: Vec<String> = Vec::new();
    for _round in 0..2 {
        if ips.len() >= 2 {
            break;
        }
        for (url, dns) in &endpoints {
            if let Some(data) = fetch_json(url, *dns, 4000).await {
                for a in data["Answer"].as_array().cloned().unwrap_or_default() {
                    if a["type"].as_i64() == Some(1) {
                        if let Some(ip) = a["data"].as_str().filter(|d| is_ip_literal(d) && !d.contains('[')) {
                            if !ips.contains(&ip.to_string()) {
                                ips.push(ip.to_string());
                            }
                        }
                    }
                }
            }
            if ips.len() >= 4 {
                break;
            }
        }
    }
    ips
}

pub async fn resolve_turn_hosts_via_doh() {
    let mut hosts: Vec<String> = Vec::new();
    let mut collect = |u: &str| {
        if let Some(p) = parse_turn_host(u) {
            if !is_ip_literal(&p.host) && !hosts.contains(&p.host) {
                hosts.push(p.host);
            }
        }
    };
    for u in custom_turn().0.split(',') {
        collect(u);
    }
    let (dynamic, shared) = state::with(|s| (s.dynamic_turn_servers.clone(), s.shared_turn.clone()));
    for s in dynamic.iter().chain(shared.iter()) {
        collect(s["urls"].as_str().unwrap_or(""));
    }
    if hosts.is_empty() {
        return;
    }
    let mut cache = turn_ip_cache();
    let mut changed = false;
    for host in hosts {
        let ips = doh_resolve(&host).await;
        if ips.is_empty() {
            continue;
        }
        let prev: Vec<String> = cache.get(&host).and_then(|e| e["ips"].as_array().cloned()).unwrap_or_default().iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        let mut merged: Vec<String> = Vec::new();
        for ip in ips.into_iter().chain(prev) {
            if !merged.contains(&ip) {
                merged.push(ip);
            }
        }
        merged.truncate(4);
        crate::log!("TURN DoH: {host} -> {}", merged.join(", "));
        cache.insert(host, json!({ "ips": merged, "ts": crate::dom::now() }));
        changed = true;
    }
    if changed {
        storage::set_json("teamsync_turn_ip_cache", &cache);
    }
}

/// A Metered credential API URL in the TURN field is fetched automatically.
pub async fn refresh_dynamic_turn() {
    let url = custom_turn().0;
    if !url.starts_with("http") {
        return;
    }
    match fetch_json(&url, false, 3000).await {
        Some(Value::Array(list)) => {
            let list: Vec<Value> = list.into_iter().filter(|s| s["urls"].is_string()).take(8).collect();
            crate::log!("TURN API returned {} servers", list.len());
            state::with_mut(|s| s.dynamic_turn_servers = list);
        }
        _ => {
            crate::warn!("TURN API request failed");
            toast::show(&t("toast.turnApiFailed"), Kind::Warn);
        }
    }
}

/// TURN config announced in `hello`, so one member's TURN serves the room.
pub fn shareable_turn() -> Option<Vec<Value>> {
    let (url, user, pass) = custom_turn();
    let mut out: Vec<Value> = Vec::new();
    if !url.is_empty() && !url.starts_with("http") && !user.is_empty() && !pass.is_empty() {
        for u in url.split(',').map(str::trim).filter(|u| !u.is_empty()) {
            out.push(json!({ "urls": u, "username": user, "credential": pass }));
        }
    }
    for s in state::with(|s| s.dynamic_turn_servers.clone()) {
        if s["urls"].as_str().is_some_and(|u| u.starts_with("turn:") || u.starts_with("turns:")) {
            out.push(s);
        }
    }
    if out.is_empty() {
        None
    } else {
        out.truncate(4);
        Some(out)
    }
}

const MAX_SHARED_TURN: usize = 24;
const MAX_SHARED_HOSTS: usize = 6;

/// Odadaki TÜM üyelerin TURN girdileri birleşik tutulur. Tek yuva varken farklı
/// TURN'lü iki üyenin hello'ları birbirini eziyor, bağlanamayan eşler her
/// seferinde yeniden başlatılıyordu. Aynı adres + kullanıcı adı aynı girdidir,
/// şifresi yerinde güncellenir. `None`: yeni bir şey yok.
fn merge_turn(mut merged: Vec<Value>, incoming: &[Value]) -> Option<Vec<Value>> {
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let host = |v: &Value| parse_turn_host(&text(v, "urls")).map(|h| h.host).unwrap_or_else(|| text(v, "urls"));
    let mut hosts: std::collections::HashSet<String> = merged.iter().map(host).collect();
    let mut changed = false;
    for s in incoming {
        let entry = json!({ "urls": text(s, "urls"), "username": text(s, "username"), "credential": text(s, "credential") });
        if let Some(m) = merged.iter_mut().find(|m| m["urls"] == entry["urls"] && m["username"] == entry["username"]) {
            if m["credential"] != entry["credential"] {
                *m = entry;
                changed = true;
            }
            continue;
        }
        // Sınır sunucu başınadır: tek hesap aynı sunucu için birkaç taşıma paylaşır.
        let h = host(&entry);
        if merged.len() >= MAX_SHARED_TURN || (!hosts.contains(&h) && hosts.len() >= MAX_SHARED_HOSTS) {
            continue;
        }
        hosts.insert(h);
        merged.push(entry);
        changed = true;
    }
    changed.then_some(merged)
}

pub fn apply_shared_turn(list: &Value) {
    let Some(arr) = list.as_array() else { return };
    let clean: Vec<Value> = arr
        .iter()
        .filter(|s| {
            s["urls"].as_str().is_some_and(|u| u.starts_with("turn:") || u.starts_with("turns:"))
                && (s["username"].is_null() || s["username"].is_string())
                && (s["credential"].is_null() || s["credential"].is_string())
        })
        .take(4)
        .cloned()
        .collect();
    if clean.is_empty() {
        return;
    }
    let Some(merged) = merge_turn(state::with(|s| s.shared_turn.clone()), &clean) else { return };
    crate::log!("TURN config received from the room: {}", clean.iter().filter_map(|s| s["urls"].as_str()).collect::<Vec<_>>().join(", "));
    state::with_mut(|s| s.shared_turn = merged);
    toast::show(&t("toast.turnInfoReceived"), Kind::Info);
    crate::dom::spawn(async {
        resolve_turn_hosts_via_doh().await;
        reconfigure_unconnected(false);
    });
    reconfigure_unconnected(true);
}

/// Cloudflare WARP (1.1.1.1/cdn-cgi/trace says warp=on|plus).
pub async fn detect_tunnel_interference() {
    let Some(_warp) = crate::bridge::detect_warp().await else {
        state::with_mut(|s| s.warp_detected = false);
        return;
    };
    state::with_mut(|s| s.warp_detected = true);
    crate::warn!("Cloudflare WARP detected: direct P2P will most likely fail, TURN paths preferred");
    let turn = has_turn();
    toast::show(&t(if turn { "toast.warpDetectedWithTurn" } else { "toast.warpDetectedNoTurn" }), Kind::Warn);
    if turn {
        reconfigure_unconnected(false);
    }
}

/// Explains why a connection failed (and widens the TURN list if needed).
pub async fn diagnose_failure(peer_id: &str) {
    let Some(pc) = state::peer(peer_id).and_then(|p| p.borrow().pc.clone()) else { return };
    let Ok(stats) = crate::js::await_promise(pc.get_stats()).await else { return };
    let mut types: Vec<String> = Vec::new();
    crate::rtc::for_each_stat(&stats, |r| {
        if crate::js::get_str(r, "type").as_deref() == Some("local-candidate") {
            if let Some(t) = crate::js::get_str(r, "candidateType") {
                if !types.contains(&t) {
                    types.push(t);
                }
            }
        }
    });
    crate::log!("ICE diagnosis - local candidate types: {}", if types.is_empty() { "none".into() } else { types.join(", ") });
    let configured = ice_servers().iter().any(|s| entry_has_turn(s, false));
    let has = |t: &str| types.iter().any(|x| x == t);
    if configured && !has("relay") && !state::with(|s| s.ice_wide_mode) {
        state::with_mut(|s| s.ice_wide_mode = true);
        crate::warn!("ICE wide mode: the narrow TURN list produced no relay candidate");
    }
    let warp = state::with(|s| s.warp_detected);
    if !has("srflx") && !has("relay") {
        toast::show(&t("toast.stunBlocked"), Kind::Danger);
    } else if !configured {
        toast::show(&t(if warp { "toast.p2pFailedWarp" } else { "toast.p2pFailedNoWarp" }), Kind::Danger);
    } else if !has("relay") {
        toast::show(&t(if warp { "toast.turnUnreachableWarp" } else { "toast.turnUnreachable" }), Kind::Danger);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn turn_urls() {
        assert_eq!(build_turn_url_list("turn:relay.example.com:3478", false), vec![
            "turn:relay.example.com:3478".to_string(),
            "turn:relay.example.com:443?transport=tcp".into(),
            "turns:relay.example.com:443?transport=tcp".into(),
        ]);
        assert_eq!(build_turn_url_list("turn:1.2.3.4:3478", true), vec!["turn:1.2.3.4:3478".to_string()]);
        assert!(is_junk_candidate("candidate:1 1 udp 1 127.0.0.1 5000 typ host"));
        assert!(!is_junk_candidate("candidate:1 1 udp 1 192.168.1.2 5000 typ host"));
        assert_eq!(parse_srflx("candidate:2 1 udp 99 5.6.7.8 4000 typ srflx raddr 0.0.0.0 rport 51000").map(|x| x.2), Some("51000".into()));
        assert!(is_cgnat("100.70.1.1") && !is_cgnat("100.200.1.1"));
    }

    #[test]
    fn shared_turn_merge() {
        let e = |u: &str, c: &str| json!({ "urls": u, "username": "k", "credential": c });
        let a = merge_turn(vec![], &[e("turn:a.example:3478", "1")]).unwrap();
        // Diğer üyenin sunucusu eklenir, ilkini ezmez.
        let b = merge_turn(a, &[e("turn:b.example:3478", "2")]).unwrap();
        assert_eq!(b.len(), 2);
        assert!(merge_turn(b.clone(), &[e("turn:a.example:3478", "1")]).is_none());
        let c = merge_turn(b, &[e("turn:a.example:3478", "9")]).unwrap();
        assert_eq!((c.len(), c[0]["credential"].as_str()), (2, Some("9")));
        let many: Vec<Value> = (0..10).map(|i| e(&format!("turn:h{i}.example:3478"), "x")).collect();
        assert_eq!(merge_turn(vec![], &many).unwrap().len(), MAX_SHARED_HOSTS);
    }
}
