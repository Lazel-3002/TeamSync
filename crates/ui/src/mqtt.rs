//! Multi-broker MQTT client over WebSocket (replaces mqtt.js and the old
//! `createMultiBrokerClient`).
//!
//! The client connects to ALL signalling brokers at once; every publish goes
//! to every connected broker and the copies arriving from several brokers are
//! de-duplicated. As long as two peers share one live broker they meet. A
//! dropped broker is retried with exponential back-off (2 s → 30 s), reset
//! when the network comes back.
//!
//! Yükler DÜZ JSON'dur. Eski istemcideki `E2EE:` (CryptoJS) sarmalı hiç
//! çalışmıyordu: vendor/mqtt.min.js `connect`'i yalnızca okunabilir dışa
//! aktarır, araya girme ataması sessizce yok sayılır. Yayındaki tüm sürümler
//! düz JSON konuşur; burada sarmak onlarla bağlantıyı tamamen koparırdı.
//! Kişisel olaylar `space/dm_e2ee.rs` zarfıyla ("TS2E:") şifrelenir.

use crate::dom;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
use teamsync_core::mqtt as codec;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{BinaryType, MessageEvent, WebSocket};

pub const SIGNALING_BROKERS: &[&str] = &[
    "wss://broker.emqx.io:8084/mqtt",
    "wss://broker.hivemq.com:8884/mqtt",
    "wss://test.mosquitto.org:8081/mqtt",
];

const DEDUPE_MS: f64 = 2000.0;
const RECONNECT_MIN_MS: i32 = 2000;
const RECONNECT_MAX_MS: i32 = 30000;
const KEEPALIVE_SECS: u16 = 60;
const CONNECT_TIMEOUT_MS: i32 = 6000;

pub type Payload = Rc<Vec<u8>>;

#[derive(Clone, Copy, Default)]
pub struct PubOpts {
    pub qos: u8,
    pub retain: bool,
}

impl PubOpts {
    pub const QOS1: PubOpts = PubOpts { qos: 1, retain: false };
    pub const RETAIN: PubOpts = PubOpts { qos: 0, retain: true };
}

type MsgHandler = Rc<dyn Fn(&str, &Payload)>;
type EvHandler = Rc<dyn Fn()>;

struct Broker {
    url: &'static str,
    ws: RefCell<Option<WebSocket>>,
    decoder: RefCell<codec::Decoder>,
    connected: Cell<bool>,
    retry_delay: Cell<i32>,
    retry_timer: dom::Timer,
    ping_timer: dom::Interval,
    connect_timer: dom::Timer,
    awaiting_pong: Cell<bool>,
    next_id: Cell<u16>,
    /// Publishes queued while no broker was connected.
    offline: RefCell<VecDeque<Vec<u8>>>,
    closures: RefCell<Vec<Closure<dyn FnMut(web_sys::Event)>>>,
}

pub struct Client {
    tag: &'static str,
    make_client_id: Box<dyn Fn() -> String>,
    brokers: Vec<Rc<Broker>>,
    subs: RefCell<Vec<(String, u8)>>,
    seen: RefCell<HashMap<String, f64>>,
    any_connected: Cell<bool>,
    ended: Cell<bool>,
    on_connect: RefCell<Vec<EvHandler>>,
    on_close: RefCell<Vec<EvHandler>>,
    on_message: RefCell<Vec<MsgHandler>>,
    pending_suback: RefCell<HashMap<(usize, u16), Box<dyn FnOnce(bool)>>>,
    /// `online` dinleyicisi; `end()` ile kaldırılır (yoksa her odaya girişte
    /// biten istemciler bellekte kalırdı).
    online: RefCell<Option<Closure<dyn FnMut(web_sys::Event)>>>,
    me: RefCell<Weak<Client>>,
}

impl Client {
    pub fn new(tag: &'static str, make_client_id: impl Fn() -> String + 'static) -> Rc<Client> {
        let brokers = SIGNALING_BROKERS
            .iter()
            .map(|url| {
                Rc::new(Broker {
                    url,
                    ws: RefCell::new(None),
                    decoder: RefCell::new(codec::Decoder::new()),
                    connected: Cell::new(false),
                    retry_delay: Cell::new(RECONNECT_MIN_MS),
                    retry_timer: dom::Timer::new(),
                    ping_timer: dom::Interval::new(),
                    connect_timer: dom::Timer::new(),
                    awaiting_pong: Cell::new(false),
                    next_id: Cell::new(1),
                    offline: RefCell::new(VecDeque::new()),
                    closures: RefCell::new(Vec::new()),
                })
            })
            .collect();
        let c = Rc::new(Client {
            tag,
            make_client_id: Box::new(make_client_id),
            brokers,
            subs: RefCell::new(Vec::new()),
            seen: RefCell::new(HashMap::new()),
            any_connected: Cell::new(false),
            ended: Cell::new(false),
            on_connect: RefCell::new(Vec::new()),
            on_close: RefCell::new(Vec::new()),
            on_message: RefCell::new(Vec::new()),
            pending_suback: RefCell::new(HashMap::new()),
            online: RefCell::new(None),
            me: RefCell::new(Weak::new()),
        });
        *c.me.borrow_mut() = Rc::downgrade(&c);
        // Network back: skip the long back-off.
        let weak = Rc::downgrade(&c);
        let online = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            if let Some(c) = weak.upgrade() {
                for b in &c.brokers {
                    if !c.ended.get() && !b.connected.get() && b.retry_timer.active() {
                        b.retry_timer.clear();
                        b.retry_delay.set(RECONNECT_MIN_MS);
                        c.open(b);
                    }
                }
            }
        });
        let _ = dom::window().add_event_listener_with_callback("online", online.as_ref().unchecked_ref());
        *c.online.borrow_mut() = Some(online);
        for b in &c.brokers {
            c.open(b);
        }
        c
    }

    /// Ayarlar > Bağlantılar: hangi sunucuya şu an bağlı olunduğu.
    pub fn brokers(&self) -> Vec<(&'static str, bool)> {
        self.brokers.iter().map(|b| (b.url, !self.ended.get() && b.connected.get())).collect()
    }

    /// Uykudan uyanış: soket çoğu zaman yarı açık kalır ve keepalive fark edene
    /// kadar "bağlı" görünür. Bekleyen deneme iptal edilir, gecikme sıfırlanır
    /// ve bağlı görünen soket de düşürülüp hemen yeniden bağlanılır.
    pub fn nudge(&self) {
        if self.ended.get() {
            return;
        }
        for b in &self.brokers {
            b.retry_timer.clear();
            b.retry_delay.set(RECONNECT_MIN_MS);
            if b.ws.borrow().is_some() {
                self.drop_socket(b);
                self.on_broker_closed(b);
                b.retry_timer.clear();
                b.retry_delay.set(RECONNECT_MIN_MS);
            }
            self.open(b);
        }
    }

    /// Soketin olaylarını söküp kapatır (geç gelen kapanış yeni soketi etkilemesin).
    fn drop_socket(&self, b: &Rc<Broker>) {
        if let Some(ws) = b.ws.borrow_mut().take() {
            ws.set_onopen(None);
            ws.set_onmessage(None);
            ws.set_onclose(None);
            ws.set_onerror(None);
            let _ = ws.close();
        }
    }

    pub fn on_connect(&self, f: impl Fn() + 'static) {
        self.on_connect.borrow_mut().push(Rc::new(f));
    }
    pub fn on_close(&self, f: impl Fn() + 'static) {
        self.on_close.borrow_mut().push(Rc::new(f));
    }
    pub fn on_message(&self, f: impl Fn(&str, &Payload) + 'static) {
        self.on_message.borrow_mut().push(Rc::new(f));
    }

    pub fn connected(&self) -> bool {
        !self.ended.get() && self.brokers.iter().any(|b| b.connected.get())
    }

    fn rc(&self) -> Option<Rc<Client>> {
        self.me.borrow().upgrade()
    }

    fn open(&self, b: &Rc<Broker>) {
        if self.ended.get() {
            return;
        }
        let ws = match WebSocket::new_with_str(b.url, "mqtt") {
            Ok(ws) => ws,
            Err(_) => {
                self.schedule_retry(b);
                return;
            }
        };
        ws.set_binary_type(BinaryType::Arraybuffer);
        *b.decoder.borrow_mut() = codec::Decoder::new();
        b.closures.borrow_mut().clear();
        let weak_c = self.me.borrow().clone();
        let weak_b = Rc::downgrade(b);
        let client_id = (self.make_client_id)();

        let (wc, wb) = (weak_c.clone(), weak_b.clone());
        let ws2 = ws.clone();
        let onopen = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            let _ = ws2.send_with_u8_array(&codec::connect(&client_id, KEEPALIVE_SECS, true));
            let _ = (&wc, &wb);
        });
        let (wc, wb) = (weak_c.clone(), weak_b.clone());
        let onmessage = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
            let (Some(c), Some(b)) = (wc.upgrade(), wb.upgrade()) else { return };
            let e: MessageEvent = e.unchecked_into();
            if let Ok(buf) = e.data().dyn_into::<js_sys::ArrayBuffer>() {
                let bytes = js_sys::Uint8Array::new(&buf).to_vec();
                c.on_bytes(&b, &bytes);
            }
        });
        let (wc, wb) = (weak_c.clone(), weak_b.clone());
        let onclose = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
            if let (Some(c), Some(b)) = (wc.upgrade(), wb.upgrade()) {
                c.on_broker_closed(&b);
            }
        });
        let onerror = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {});
        ws.set_onopen(Some(onopen.as_ref().unchecked_ref()));
        ws.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
        ws.set_onclose(Some(onclose.as_ref().unchecked_ref()));
        ws.set_onerror(Some(onerror.as_ref().unchecked_ref()));
        b.closures.borrow_mut().extend([onopen, onmessage, onclose, onerror]);
        *b.ws.borrow_mut() = Some(ws.clone());
        // connectTimeout: a broker that never answers is closed and retried.
        let wb = weak_b.clone();
        b.connect_timer.set(CONNECT_TIMEOUT_MS, move || {
            if let Some(b) = wb.upgrade() {
                if !b.connected.get() {
                    if let Some(ws) = b.ws.borrow().as_ref() {
                        let _ = ws.close();
                    }
                }
            }
        });
    }

    fn schedule_retry(&self, b: &Rc<Broker>) {
        if self.ended.get() || b.retry_timer.active() {
            return;
        }
        let delay = b.retry_delay.get();
        b.retry_delay.set((delay * 2).min(RECONNECT_MAX_MS));
        let wc = self.me.borrow().clone();
        let wb = Rc::downgrade(b);
        b.retry_timer.set(delay, move || {
            if let (Some(c), Some(b)) = (wc.upgrade(), wb.upgrade()) {
                b.retry_timer.fired();
                if !c.ended.get() && !b.connected.get() {
                    c.open(&b);
                }
            }
        });
    }

    fn on_broker_closed(&self, b: &Rc<Broker>) {
        let was = b.connected.replace(false);
        b.ping_timer.clear();
        b.connect_timer.clear();
        if let Some(ws) = b.ws.borrow_mut().take() {
            ws.set_onopen(None);
            ws.set_onmessage(None);
            ws.set_onclose(None);
            ws.set_onerror(None);
        }
        if self.ended.get() {
            return;
        }
        self.schedule_retry(b);
        if was && self.any_connected.get() && !self.brokers.iter().any(|x| x.connected.get()) {
            self.any_connected.set(false);
            let hs: Vec<EvHandler> = self.on_close.borrow().clone();
            for h in hs {
                h();
            }
        }
    }

    fn send_raw(b: &Broker, bytes: &[u8]) -> bool {
        match b.ws.borrow().as_ref() {
            Some(ws) if b.connected.get() => ws.send_with_u8_array(bytes).is_ok(),
            _ => false,
        }
    }

    fn next_id(b: &Broker) -> u16 {
        let id = b.next_id.get();
        b.next_id.set(if id == u16::MAX { 1 } else { id + 1 });
        id
    }

    fn on_bytes(&self, b: &Rc<Broker>, bytes: &[u8]) {
        b.decoder.borrow_mut().feed(bytes);
        loop {
            let next = b.decoder.borrow_mut().next();
            match next {
                Ok(Some(p)) => self.on_packet(b, p),
                Ok(None) => break,
                Err(_) => {
                    if let Some(ws) = b.ws.borrow().as_ref() {
                        let _ = ws.close();
                    }
                    break;
                }
            }
        }
    }

    fn on_packet(&self, b: &Rc<Broker>, p: codec::Packet) {
        match p {
            codec::Packet::ConnAck { code, .. } => {
                if code != 0 {
                    crate::warn!("MQTT [{}] {} refused the connection (code {code})", self.tag, b.url);
                    if let Some(ws) = b.ws.borrow().as_ref() {
                        let _ = ws.close();
                    }
                    return;
                }
                b.connect_timer.clear();
                b.connected.set(true);
                b.retry_delay.set(RECONNECT_MIN_MS);
                if self.ended.get() {
                    self.end_broker(b);
                    return;
                }
                crate::log!("MQTT [{}] connected: {}", self.tag, b.url);
                // Keep-alive.
                let wb = Rc::downgrade(b);
                b.awaiting_pong.set(false);
                b.ping_timer.set(KEEPALIVE_SECS as i32 * 1000, move || {
                    let Some(b) = wb.upgrade() else { return };
                    if b.awaiting_pong.replace(true) {
                        if let Some(ws) = b.ws.borrow().as_ref() {
                            let _ = ws.close();
                        }
                        return;
                    }
                    Client::send_raw(&b, &codec::pingreq());
                });
                // Eski bağlantının yanıtlanmamış abonelikleri artık gelmez.
                let bi = self.index_of(b);
                self.pending_suback.borrow_mut().retain(|(i, _), _| *i != bi);
                let subs = self.subs.borrow().clone();
                if !subs.is_empty() {
                    let list: Vec<(&str, u8)> = subs.iter().map(|(t, q)| (t.as_str(), *q)).collect();
                    for chunk in list.chunks(64) {
                        let id = Client::next_id(b);
                        Client::send_raw(b, &codec::subscribe(id, chunk));
                    }
                }
                // Flush the offline queue on the first broker that comes up.
                let queued: Vec<Vec<u8>> = self.brokers.iter().flat_map(|x| x.offline.borrow_mut().drain(..).collect::<Vec<_>>()).collect();
                for q in queued {
                    for x in self.brokers.iter().filter(|x| x.connected.get()) {
                        Client::send_raw(x, &q);
                    }
                }
                if !self.any_connected.get() {
                    self.any_connected.set(true);
                    let hs: Vec<EvHandler> = self.on_connect.borrow().clone();
                    for h in hs {
                        h();
                    }
                }
            }
            codec::Packet::Publish { topic, payload, qos, packet_id, .. } => {
                if qos > 0 {
                    if let Some(id) = packet_id {
                        Client::send_raw(b, &codec::puback(id));
                    }
                }
                if self.ended.get() {
                    return;
                }
                if self.is_duplicate(&topic, &payload) {
                    return;
                }
                let payload: Payload = Rc::new(payload);
                let hs: Vec<MsgHandler> = self.on_message.borrow().clone();
                for h in hs {
                    h(&topic, &payload);
                }
            }
            codec::Packet::SubAck { packet_id, granted } => {
                let cb = self.pending_suback.borrow_mut().remove(&(self.index_of(b), packet_id));
                if let Some(cb) = cb {
                    cb(granted.iter().all(|g| *g != 0x80));
                }
            }
            codec::Packet::PingResp => b.awaiting_pong.set(false),
            _ => {}
        }
    }

    fn is_duplicate(&self, topic: &str, payload: &[u8]) -> bool {
        let now = dom::now();
        let mut seen = self.seen.borrow_mut();
        if seen.len() > 500 {
            seen.retain(|_, ts| now - *ts <= DEDUPE_MS);
        }
        let key = codec::dedupe_key(topic, payload);
        if let Some(ts) = seen.get(&key) {
            if now - ts < DEDUPE_MS {
                return true;
            }
        }
        seen.insert(key, now);
        false
    }

    fn index_of(&self, b: &Rc<Broker>) -> usize {
        self.brokers.iter().position(|x| Rc::ptr_eq(x, b)).unwrap_or(0)
    }

    fn encode_publish(b: &Broker, topic: &str, payload: &[u8], opts: PubOpts) -> Vec<u8> {
        let id = if opts.qos > 0 { Client::next_id(b) } else { 0 };
        codec::publish(topic, payload, opts.qos, opts.retain, id)
    }

    /// Publishes text as it is (see the module header: no envelope).
    pub fn publish(&self, topic: &str, message: &str, opts: PubOpts) {
        if self.ended.get() {
            return;
        }
        let live: Vec<&Rc<Broker>> = self.brokers.iter().filter(|b| b.connected.get()).collect();
        if live.is_empty() {
            // Nobody up: queue (mqtt.js' offline queue), sent on reconnect.
            let b = &self.brokers[0];
            let mut q = b.offline.borrow_mut();
            if q.len() < 200 {
                q.push_back(Client::encode_publish(b, topic, message.as_bytes(), opts));
            }
            return;
        }
        for b in live {
            Client::send_raw(b, &Client::encode_publish(b, topic, message.as_bytes(), opts));
        }
    }

    /// Publishes raw bytes (file chunks).
    pub fn publish_bytes(&self, topic: &str, payload: &[u8], opts: PubOpts) {
        if self.ended.get() {
            return;
        }
        for b in self.brokers.iter().filter(|b| b.connected.get()) {
            Client::send_raw(b, &Client::encode_publish(b, topic, payload, opts));
        }
    }

    pub fn subscribe(&self, topic: &str, qos: u8) {
        self.subscribe_cb(topic, qos, None::<fn(bool)>);
    }

    /// The callback (if any) fires once, for the first broker that acknowledges.
    pub fn subscribe_cb(&self, topic: &str, qos: u8, cb: Option<impl FnOnce(bool) + 'static>) {
        {
            let mut subs = self.subs.borrow_mut();
            subs.retain(|(t, _)| t != topic);
            subs.push((topic.to_string(), qos));
        }
        let shared: Rc<RefCell<Option<Box<dyn FnOnce(bool)>>>> = Rc::new(RefCell::new(cb.map(|f| Box::new(f) as Box<dyn FnOnce(bool)>)));
        for b in self.brokers.iter().filter(|b| b.connected.get()) {
            let id = Client::next_id(b);
            if shared.borrow().is_some() {
                let s = shared.clone();
                self.pending_suback.borrow_mut().insert((self.index_of(b), id), Box::new(move |ok| {
                    if let Some(f) = s.borrow_mut().take() {
                        f(ok);
                    }
                }));
            }
            Client::send_raw(b, &codec::subscribe(id, &[(topic, qos)]));
        }
    }

    pub fn unsubscribe(&self, topic: &str) {
        self.subs.borrow_mut().retain(|(t, _)| t != topic);
        for b in self.brokers.iter().filter(|b| b.connected.get()) {
            let id = Client::next_id(b);
            Client::send_raw(b, &codec::unsubscribe(id, &[topic]));
        }
    }

    fn end_broker(&self, b: &Rc<Broker>) {
        b.retry_timer.clear();
        b.ping_timer.clear();
        b.connect_timer.clear();
        if b.connected.get() {
            Client::send_raw(b, &codec::disconnect());
        }
        b.connected.set(false);
        self.drop_socket(b);
        b.closures.borrow_mut().clear();
    }

    pub fn end(&self) {
        if self.ended.replace(true) {
            return;
        }
        if let Some(cb) = self.online.borrow_mut().take() {
            let _ = dom::window().remove_event_listener_with_callback("online", cb.as_ref().unchecked_ref());
        }
        for b in &self.brokers {
            self.end_broker(b);
        }
        self.on_connect.borrow_mut().clear();
        self.on_close.borrow_mut().clear();
        self.on_message.borrow_mut().clear();
        let _ = self.rc();
    }

    pub fn ptr_eq(a: &Rc<Client>, b: &Rc<Client>) -> bool {
        Rc::ptr_eq(a, b)
    }
}

pub fn payload_str(p: &Payload) -> String {
    String::from_utf8_lossy(p).to_string()
}

pub fn payload_json(p: &Payload) -> Option<serde_json::Value> {
    serde_json::from_slice(p).ok()
}
