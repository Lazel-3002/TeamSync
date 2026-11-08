//! LAN peer discovery and UDP signalling (port 41234), unchanged wire format:
//! every 2 s `{id, name, room, timestamp}` is broadcast to 255.255.255.255 and
//! every interface's directed broadcast; `{..., type:"signal", signal}` carries
//! WebRTC signals directly to a peer's IP.

use parking_lot::Mutex;
use serde_json::{json, Value};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use tauri::AppHandle;
use tokio::net::UdpSocket;

pub const PORT: u16 = 41234;

#[derive(Clone)]
struct Session {
    peer_id: String,
    name: String,
    room: String,
    socket: Arc<UdpSocket>,
    stop: Arc<tokio::sync::Notify>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

#[derive(serde::Serialize, Clone)]
pub struct LocalIp {
    pub name: String,
    pub address: String,
    pub netmask: String,
}

pub fn local_ips() -> Vec<LocalIp> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) => Some(LocalIp { name: i.name.clone(), address: v4.ip.to_string(), netmask: v4.netmask.to_string() }),
            _ => None,
        })
        .collect()
}

fn broadcast_addresses() -> Vec<Ipv4Addr> {
    let mut out = vec![Ipv4Addr::BROADCAST];
    for ip in local_ips() {
        let (Ok(a), Ok(m)) = (ip.address.parse::<Ipv4Addr>(), ip.netmask.parse::<Ipv4Addr>()) else { continue };
        let b = Ipv4Addr::from(u32::from(a) | !u32::from(m));
        if !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

fn bounded(s: &str, max: usize) -> Option<String> {
    (!s.is_empty() && s.chars().count() <= max).then(|| s.to_string())
}

fn make_socket() -> std::io::Result<std::net::UdpSocket> {
    use std::net::UdpSocket as Std;
    let s = Std::bind(("0.0.0.0", PORT)).or_else(|_| Std::bind(("0.0.0.0", 0)))?;
    s.set_broadcast(true)?;
    s.set_nonblocking(true)?;
    Ok(s)
}

pub fn start(app: AppHandle, peer_id: &str, name: &str, room: &str) {
    let (Some(peer_id), Some(name), Some(room)) = (bounded(peer_id, 128), bounded(name, 120), bounded(room, 128)) else {
        return;
    };
    stop();
    let std_sock = match make_socket() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("discovery socket error: {e}");
            return;
        }
    };
    tauri::async_runtime::spawn(async move {
        let socket = match UdpSocket::from_std(std_sock) {
            Ok(s) => Arc::new(s),
            Err(e) => {
                eprintln!("discovery socket error: {e}");
                return;
            }
        };
        let stop_flag = Arc::new(tokio::sync::Notify::new());
        let session = Session { peer_id: peer_id.clone(), name, room, socket: socket.clone(), stop: stop_flag.clone() };
        *SESSION.lock() = Some(session.clone());
        eprintln!("UDP discovery started on port {PORT}");

        let announcer = {
            let s = session.clone();
            async move {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
                loop {
                    tick.tick().await;
                    let msg = json!({ "id": s.peer_id, "name": s.name, "room": s.room, "timestamp": now_ms() }).to_string();
                    for addr in broadcast_addresses() {
                        let _ = s.socket.send_to(msg.as_bytes(), SocketAddr::from((addr, PORT))).await;
                    }
                }
            }
        };
        let receiver = {
            let s = session.clone();
            async move {
                let mut buf = vec![0u8; 65536];
                loop {
                    let Ok((n, from)) = s.socket.recv_from(&mut buf).await else { continue };
                    let Ok(data) = serde_json::from_slice::<Value>(&buf[..n]) else { continue };
                    let id = data["id"].as_str().unwrap_or("");
                    if id.is_empty() || id == s.peer_id || data["room"].as_str() != Some(s.room.as_str()) {
                        continue;
                    }
                    let ip = from.ip().to_string();
                    crate::wins::emit_main(&app, "peer-discovered", json!({ "id": id, "name": data["name"], "ip": ip, "room": data["room"] }));
                    if data["type"].as_str() == Some("signal") {
                        crate::wins::emit_main(&app, "udp-signal", json!({ "id": id, "ip": ip, "signal": data["signal"] }));
                    }
                }
            }
        };
        tokio::select! {
            _ = announcer => {}
            _ = receiver => {}
            _ = stop_flag.notified() => {}
        }
    });
}

pub fn stop() {
    if let Some(s) = SESSION.lock().take() {
        s.stop.notify_one();
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn send_to(ip: &str, payload: Value) {
    let Ok(addr) = ip.parse::<Ipv4Addr>() else { return };
    let Some(s) = SESSION.lock().clone() else { return };
    let msg = payload.to_string();
    if msg.len() > 60 * 1024 {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let _ = s.socket.send_to(msg.as_bytes(), SocketAddr::from((addr, PORT))).await;
    });
}

pub fn send_signal(ip: &str, signal: Value) {
    if !signal.is_object() {
        return;
    }
    let Some(s) = SESSION.lock().clone() else { return };
    send_to(ip, json!({ "id": s.peer_id, "name": s.name, "room": s.room, "type": "signal", "signal": signal }));
}

pub fn direct_connect(ip: &str) {
    let Some(s) = SESSION.lock().clone() else { return };
    send_to(ip, json!({ "id": s.peer_id, "name": s.name, "room": s.room, "timestamp": now_ms() }));
}
