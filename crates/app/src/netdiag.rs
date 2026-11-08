//! `teamsync.exe --diagnose-net [--turn turn:host:3478 --user U --pass P]`
//! (`cargo xtask net-diagnose -- …`) — port of tools/net/diagnose.js, the
//! definitive answer to "why can't we talk on mobile data?". Runs without
//! opening a window. Checks:
//!
//! 1. STUN reachability and public IP
//! 2. NAT type (same local socket against two STUN servers — if the external
//!    port changes per destination the NAT is symmetric and TURN is required)
//! 3. CGNAT (public IP inside 100.64.0.0/10)
//! 4. Cloudflare WARP / tunnel
//! 5. signaling brokers (MQTT over WSS upgrade)
//! 6. a real TURN Allocate against the configured server (UDP and TCP)
//!
//! Exit code 0 when a path for a voice call exists, 1 otherwise. The output
//! stays Turkish like the original tool.

use hmac::{Hmac, Mac};
use md5::{Digest, Md5};
use sha1::Sha1;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

const MAGIC: u32 = 0x2112_A442;
const STUN_BIND_REQ: u16 = 0x0001;
const STUN_BIND_OK: u16 = 0x0101;
const TURN_ALLOC_REQ: u16 = 0x0003;
const TURN_ALLOC_OK: u16 = 0x0103;
const A_USERNAME: u16 = 0x0006;
const A_MSGINT: u16 = 0x0008;
const A_ERRCODE: u16 = 0x0009;
const A_REALM: u16 = 0x0014;
const A_NONCE: u16 = 0x0015;
const A_XOR_RELAY: u16 = 0x0016;
const A_XOR_MAPPED: u16 = 0x0020;
const A_REQ_TRANSPORT: u16 = 0x0019;
const A_SOFTWARE: u16 = 0x8022;

fn pad4(n: usize) -> usize {
    (4 - n % 4) % 4
}

fn attr(ty: u16, val: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(4 + val.len() + pad4(val.len()));
    b.extend_from_slice(&ty.to_be_bytes());
    b.extend_from_slice(&(val.len() as u16).to_be_bytes());
    b.extend_from_slice(val);
    b.resize(b.len() + pad4(val.len()), 0);
    b
}

fn header(ty: u16, len: usize, tid: &[u8; 12]) -> Vec<u8> {
    let mut h = Vec::with_capacity(20);
    h.extend_from_slice(&ty.to_be_bytes());
    h.extend_from_slice(&(len as u16).to_be_bytes());
    h.extend_from_slice(&MAGIC.to_be_bytes());
    h.extend_from_slice(tid);
    h
}

struct Creds<'a> {
    user: &'a str,
    realm: &'a str,
    pass: &'a str,
}

fn build_msg(ty: u16, tid: &[u8; 12], attrs: &[Vec<u8>], creds: Option<&Creds>) -> Vec<u8> {
    let mut body: Vec<u8> = attrs.concat();
    if let Some(c) = creds {
        // MESSAGE-INTEGRITY, long-term credentials (RFC 5389 §15.4): the
        // length field already counts the MESSAGE-INTEGRITY attribute.
        let mut signed = header(ty, body.len() + 24, tid);
        signed.extend_from_slice(&body);
        let key = Md5::digest(format!("{}:{}:{}", c.user, c.realm, c.pass).as_bytes());
        let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&key).expect("hmac key");
        mac.update(&signed);
        body.extend(attr(A_MSGINT, &mac.finalize().into_bytes()));
    }
    let mut out = header(ty, body.len(), tid);
    out.extend(body);
    out
}

struct Msg {
    ty: u16,
    attrs: Vec<(u16, Vec<u8>)>,
}

impl Msg {
    fn get(&self, ty: u16) -> Option<&[u8]> {
        self.attrs.iter().find(|(t, _)| *t == ty).map(|(_, v)| v.as_slice())
    }
}

fn parse_msg(buf: &[u8]) -> Option<Msg> {
    if buf.len() < 20 {
        return None;
    }
    let ty = u16::from_be_bytes([buf[0], buf[1]]);
    let end = buf.len().min(20 + u16::from_be_bytes([buf[2], buf[3]]) as usize);
    let mut attrs = Vec::new();
    let mut off = 20;
    while off + 4 <= end {
        let t = u16::from_be_bytes([buf[off], buf[off + 1]]);
        let l = u16::from_be_bytes([buf[off + 2], buf[off + 3]]) as usize;
        let v = buf.get(off + 4..(off + 4 + l).min(buf.len())).unwrap_or_default().to_vec();
        attrs.push((t, v));
        off += 4 + l + pad4(l);
    }
    Some(Msg { ty, attrs })
}

fn xor_addr(v: Option<&[u8]>) -> Option<String> {
    let v = v?;
    if v.len() < 8 || v[1] != 0x01 {
        return None;
    }
    let port = u16::from_be_bytes([v[2], v[3]]) ^ (MAGIC >> 16) as u16;
    let m = MAGIC.to_be_bytes();
    Some(format!("{}.{}.{}.{}:{port}", v[4] ^ m[0], v[5] ^ m[1], v[6] ^ m[2], v[7] ^ m[3]))
}

fn err_text(v: Option<&[u8]>) -> Option<String> {
    let v = v?;
    if v.len() < 4 {
        return None;
    }
    Some(format!("{} {}", v[2] as u32 * 100 + v[3] as u32, String::from_utf8_lossy(&v[4..])))
}

fn tid() -> [u8; 12] {
    let mut t = [0u8; 12];
    let _ = getrandom::fill(&mut t);
    t
}

fn resolve(host: &str, port: u16) -> Result<SocketAddr, String> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .find(SocketAddr::is_ipv4)
        .ok_or_else(|| "adres çözümlenemedi".to_string())
}

fn udp_tx(sock: &UdpSocket, host: &str, port: u16, msg: &[u8], timeout: Duration) -> Result<Msg, String> {
    let to = resolve(host, port)?;
    sock.send_to(msg, to).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; 2048];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("zaman asimi".into());
        }
        let _ = sock.set_read_timeout(Some(left));
        match sock.recv_from(&mut buf) {
            // Same transaction id only (a late answer from an earlier server
            // must not be read as this one's).
            Ok((n, _)) if n >= 20 && buf[8..20] == msg[8..20] => return parse_msg(&buf[..n]).ok_or_else(|| "beklenmeyen yanit".into()),
            Ok(_) => continue,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err("zaman asimi".into()),
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn udp_once(host: &str, port: u16, msg: &[u8]) -> Result<Msg, String> {
    let s = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    udp_tx(&s, host, port, msg, Duration::from_secs(3))
}

fn tcp_tx(host: &str, port: u16, msg: &[u8]) -> Result<Msg, String> {
    let to = resolve(host, port)?;
    let timeout = Duration::from_secs(6);
    let mut s = TcpStream::connect_timeout(&to, timeout).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(timeout));
    s.write_all(msg).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => return Err("baglanti kapandi".into()),
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() >= 20 && buf.len() >= 20 + u16::from_be_bytes([buf[2], buf[3]]) as usize {
                    return parse_msg(&buf).ok_or_else(|| "beklenmeyen yanit".into());
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err("zaman asimi".into()),
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn stun_bind(sock: &UdpSocket, host: &str, port: u16) -> Result<Option<String>, String> {
    let msg = build_msg(STUN_BIND_REQ, &tid(), &[attr(A_SOFTWARE, b"teamsync-diag")], None);
    let r = udp_tx(sock, host, port, &msg, Duration::from_secs(3))?;
    if r.ty != STUN_BIND_OK {
        return Err("beklenmeyen yanit".into());
    }
    Ok(xor_addr(r.get(A_XOR_MAPPED)))
}

struct Alloc {
    relay: Option<String>,
}

fn turn_allocate(host: &str, port: u16, user: &str, pass: &str, tcp: bool) -> Result<Alloc, String> {
    let tx = |m: &[u8]| if tcp { tcp_tx(host, port, m) } else { udp_once(host, port, m) };
    let req_transport = attr(A_REQ_TRANSPORT, &[17, 0, 0, 0]); // UDP relay
    let first = tx(&build_msg(TURN_ALLOC_REQ, &tid(), std::slice::from_ref(&req_transport), None))?;
    let (Some(realm_b), Some(nonce_b)) = (first.get(A_REALM), first.get(A_NONCE)) else {
        return Err(format!("sunucu realm/nonce vermedi ({})", err_text(first.get(A_ERRCODE)).unwrap_or_else(|| "TURN sunucusu degil".into())));
    };
    let realm = String::from_utf8_lossy(realm_b).into_owned();
    let second = tx(&build_msg(
        TURN_ALLOC_REQ,
        &tid(),
        &[req_transport.clone(), attr(A_USERNAME, user.as_bytes()), attr(A_REALM, realm_b), attr(A_NONCE, nonce_b)],
        Some(&Creds { user, realm: &realm, pass }),
    ))
    .map_err(|e| format!("{e} (realm {realm})"))?;
    if second.ty == TURN_ALLOC_OK {
        return Ok(Alloc { relay: xor_addr(second.get(A_XOR_RELAY)) });
    }
    Err(err_text(second.get(A_ERRCODE)).unwrap_or_else(|| "reddedildi".into()))
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(8))
        .build()
        .expect("http client")
}

/// WebSocket upgrade handshake (MQTT subprotocol): 101 = reachable.
async fn ws_probe(c: &reqwest::Client, host: &str, port: u16, path: &str) -> Result<u128, String> {
    let t0 = Instant::now();
    let mut key = [0u8; 16];
    let _ = getrandom::fill(&mut key);
    use base64::Engine as _;
    let r = c
        .get(format!("https://{host}:{port}{path}"))
        .header("Upgrade", "websocket")
        .header("Connection", "Upgrade")
        .header("Sec-WebSocket-Key", base64::engine::general_purpose::STANDARD.encode(key))
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Protocol", "mqtt")
        .send()
        .await
        .map_err(|e| {
            let mut s = e.to_string();
            let mut src = std::error::Error::source(&e);
            while let Some(inner) = src {
                s = inner.to_string();
                src = inner.source();
            }
            s
        })?;
    if r.status().as_u16() == 101 {
        Ok(t0.elapsed().as_millis())
    } else {
        Err(format!("HTTP {}", r.status().as_u16()))
    }
}

async fn detect_warp(c: &reqwest::Client) -> Option<String> {
    let body = c.get("https://1.1.1.1/cdn-cgi/trace").timeout(Duration::from_secs(5)).send().await.ok()?.text().await.ok()?;
    body.lines().find_map(|l| l.strip_prefix("warp=")).filter(|v| *v == "on" || *v == "plus").map(str::to_string)
}

/// 100.64.0.0/10 (RFC 6598, carrier-grade NAT).
fn is_cgnat(ip: &str) -> bool {
    let p: Vec<u32> = ip.split('.').filter_map(|x| x.parse().ok()).collect();
    p.len() == 4 && p[0] == 100 && (64..=127).contains(&p[1])
}

/// `turn:host[:port][?transport=udp|tcp]` → (host, port).
fn parse_turn_url(u: &str) -> Option<(String, u16)> {
    let u = u.trim();
    let (scheme, rest) = u.split_once(':')?;
    let tls = match scheme.to_ascii_lowercase().as_str() {
        "turn" => false,
        "turns" => true,
        _ => return None,
    };
    let rest = rest.split('?').next()?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().ok()?),
        None => (rest, if tls { 5349 } else { 3478 }),
    };
    if host.is_empty() || host.contains('/') {
        return None;
    }
    Some((host.to_string(), port))
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn line() {
    println!("{}", "-".repeat(64));
}

/// Attaches stdout to the launching console (release builds use the GUI
/// subsystem and have none of their own).
fn attach_console() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

pub fn run(args: &[String]) -> i32 {
    attach_console();
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("runtime: {e}");
            return 1;
        }
    };
    let http = client();
    println!();
    println!("TeamSync ağ tanılaması");
    line();

    // 1) STUN + public IP
    println!();
    println!("[1/5] STUN sunucuları ve genel IP");
    let mut mapped: Vec<String> = Vec::new();
    match UdpSocket::bind("0.0.0.0:0") {
        Ok(sock) => {
            for (h, p) in [("stun.l.google.com", 19302), ("stun.cloudflare.com", 3478), ("stun.nextcloud.com", 443)] {
                match stun_bind(&sock, h, p) {
                    Ok(m) => {
                        println!("   OK   {h}:{p} -> {}", m.as_deref().unwrap_or("?"));
                        mapped.extend(m);
                    }
                    Err(e) => println!("   HATA {h}:{p} -> {e}"),
                }
            }
        }
        Err(e) => println!("   HATA UDP soketi açılamadı: {e}"),
    }
    if mapped.is_empty() {
        println!();
        println!("   !! Hiçbir STUN sunucusuna ulaşılamadı: UDP tamamen kapalı görünüyor.");
        println!("      Bu ağda ses yalnızca TCP/TLS taşıyan bir TURN sunucusuyla kurulabilir.");
    }

    // 2) NAT type — same local socket, different servers
    println!();
    println!("[2/5] NAT tipi");
    let ports: BTreeSet<&str> = mapped.iter().filter_map(|m| m.split(':').nth(1)).collect();
    let public_ip = mapped.first().and_then(|m| m.split(':').next()).map(str::to_string);
    let mut symmetric = false;
    if mapped.len() < 2 {
        println!("   ?  Yeterli yanıt yok, NAT tipi belirlenemedi.");
    } else if ports.len() == 1 {
        println!("   OK   Cone NAT (endpoint-independent) — genel adres {}:{}", public_ip.as_deref().unwrap_or("?"), ports.iter().next().unwrap());
        println!("        Doğrudan P2P bu ağda genelde kurulur.");
    } else {
        symmetric = true;
        println!("   !!   SİMETRİK NAT — her hedef için farklı port ({})", ports.iter().copied().collect::<Vec<_>>().join(", "));
        println!("        Doğrudan P2P bu ağda çalışmaz; TURN relay ZORUNLU.");
    }
    if let Some(ip) = public_ip.as_deref().filter(|ip| is_cgnat(ip)) {
        println!("   !!   CGNAT: {ip} operatörün taşıyıcı NAT aralığında (RFC 6598).");
        println!("        Bu bağlantı dışarıdan adreslenemez: port yönlendirme işe yaramaz,");
        println!("        burada relay/sunucu BARINDIRAMAZSIN. NAT cone ise (yukarıya bakın)");
        println!("        giden bağlantıyla delik açma yine de çalışır.");
    }

    // 3) Tunnel
    println!();
    println!("[3/5] Tünel / VPN");
    let warp = rt.block_on(detect_warp(&http));
    match &warp {
        Some(w) => println!("   !!   Cloudflare WARP açık (warp={w}) — doğrudan P2P neredeyse hep düşer, TURN gerekir."),
        None => println!("   OK   Cloudflare WARP kapalı."),
    }

    // 4) Signaling brokers
    println!();
    println!("[4/5] Sinyalleşme brokerları (MQTT over WSS)");
    let mut broker_ok = 0;
    for (h, p, path) in [("broker.emqx.io", 8084, "/mqtt"), ("broker.hivemq.com", 8884, "/mqtt"), ("test.mosquitto.org", 8081, "/mqtt")] {
        match rt.block_on(ws_probe(&http, h, p, path)) {
            Ok(ms) => {
                broker_ok += 1;
                println!("   OK   wss://{h}:{p}{path} ({ms} ms)");
            }
            Err(e) => println!("   HATA wss://{h}:{p}{path} — {e}"),
        }
    }
    if broker_ok == 0 {
        println!("   !!   Hiçbir brokera ulaşılamadı: bu ağda oda/arkadaş sinyalleşmesi hiç çalışmaz.");
    }

    // 5) TURN
    println!();
    println!("[5/5] TURN relay");
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let turn_url = arg(args, "--turn").or_else(|| env("TEAMSYNC_TURN_URL")).unwrap_or_default();
    let turn_user = arg(args, "--user").or_else(|| env("TEAMSYNC_TURN_USER")).unwrap_or_default();
    let turn_pass = arg(args, "--pass").or_else(|| env("TEAMSYNC_TURN_PASS")).unwrap_or_default();
    let mut turn_ok = false;
    if turn_url.is_empty() || turn_user.is_empty() || turn_pass.is_empty() {
        println!("   ?    TURN yapılandırılmadı.");
        println!("        Test etmek için:");
        println!("        cargo xtask net-diagnose -- --turn turn:sunucu.com:3478 --user AD --pass SIFRE");
    } else if let Some((host, port)) = parse_turn_url(&turn_url) {
        // UDP and TCP separately: mobile networks often block UDP and only
        // the ?transport=tcp path survives.
        for tcp in [false, true] {
            let tr = if tcp { "tcp" } else { "udp" };
            match turn_allocate(&host, port, &turn_user, &turn_pass, tcp) {
                Ok(a) => {
                    turn_ok = true;
                    println!("   OK   {turn_url} ({tr}) -> relay {}", a.relay.as_deref().unwrap_or("?"));
                }
                Err(e) => println!("   HATA {turn_url} ({tr}) -> {e}"),
            }
        }
    } else {
        println!("   HATA TURN URL çözümlenemedi: {turn_url}");
    }

    // Verdict
    println!();
    line();
    println!();
    println!("SONUÇ");
    // CGNAT alone is NOT a reason for a relay: most carrier NATs behave as
    // cone NATs and hole punching works. Symmetric NAT and tunnels decide.
    let needs_relay = symmetric || warp.is_some();
    if broker_ok == 0 {
        println!("   !! Sinyalleşme yok: bu ağda uygulama hiç bağlanamaz (brokerlar engelli).");
    } else if turn_ok {
        println!("   OK TURN relay çalışıyor — mobil veri ve simetrik NAT dahil her ağda ses kurulabilir.");
    } else if needs_relay {
        println!("   !! Bu ağ TURN relay olmadan çalışmaz (simetrik NAT veya tünel).");
        println!("      Ayarlar > Bağlantılar bölümüne çalışan bir TURN sunucusu girin.");
        println!("      Odada TEK kişinin girmesi yeterli; bilgiler diğerlerine otomatik paylaşılır.");
    } else {
        println!("   OK Doğrudan P2P bu ağda kurulabilir.");
        println!("   !! Ama karşı taraf mobil veride / simetrik NAT arkasındaysa TURN yine gerekir.");
    }
    println!();
    let _ = std::io::stdout().flush();
    if broker_ok > 0 && (turn_ok || !needs_relay) {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xor_mapped_roundtrip() {
        // 192.0.2.1:32853 encoded as XOR-MAPPED-ADDRESS (RFC 5769 §2.2 sample).
        let v = [0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43];
        assert_eq!(xor_addr(Some(&v)).as_deref(), Some("192.0.2.1:32853"));
    }

    #[test]
    fn message_layout_and_integrity() {
        let t = [7u8; 12];
        let plain = build_msg(STUN_BIND_REQ, &t, &[attr(A_SOFTWARE, b"abc")], None);
        assert_eq!(plain.len(), 20 + 8);
        assert_eq!(&plain[2..4], &[0, 8]);
        let m = parse_msg(&plain).unwrap();
        assert_eq!(m.ty, STUN_BIND_REQ);
        assert_eq!(m.get(A_SOFTWARE), Some(&b"abc"[..]));
        let signed = build_msg(TURN_ALLOC_REQ, &t, &[attr(A_USERNAME, b"u")], Some(&Creds { user: "u", realm: "r", pass: "p" }));
        let m = parse_msg(&signed).unwrap();
        assert_eq!(m.get(A_MSGINT).map(<[u8]>::len), Some(20));
        // Recompute: header with final length, body without MSGINT.
        let body_len = signed.len() - 20 - 24;
        let mut h = header(TURN_ALLOC_REQ, body_len + 24, &t);
        h.extend_from_slice(&signed[20..20 + body_len]);
        let key = Md5::digest(b"u:r:p");
        let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(&key).unwrap();
        mac.update(&h);
        assert_eq!(m.get(A_MSGINT).unwrap(), &mac.finalize().into_bytes()[..]);
    }

    #[test]
    fn helpers() {
        assert!(is_cgnat("100.64.0.1") && is_cgnat("100.127.255.1") && !is_cgnat("100.128.0.1") && !is_cgnat("10.0.0.1"));
        assert_eq!(parse_turn_url("turn:example.com:3478?transport=tcp"), Some(("example.com".into(), 3478)));
        assert_eq!(parse_turn_url("turns:example.com"), Some(("example.com".into(), 5349)));
        assert_eq!(parse_turn_url("stun:example.com"), None);
    }
}
