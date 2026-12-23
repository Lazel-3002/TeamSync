//! Application state (port of js/state.js plus the fields the old renderer
//! attached to `window.state` at runtime).
//!
//! Single-threaded (wasm): one `RefCell` behind `with`/`with_mut`. Borrows
//! must stay short — never call into another module while holding one.
//! Peers live in their own `Rc<RefCell<Peer>>` so async WebRTC code can keep
//! a handle across awaits.

use crate::mqtt;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use web_sys::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Channel {
    Mic,
    Screen,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Channel::Mic => "mic",
            Channel::Screen => "screen",
        }
    }
    pub fn parse(s: &str) -> Channel {
        if s == "screen" {
            Channel::Screen
        } else {
            Channel::Mic
        }
    }
}

/// One audio playback path of a peer (microphone or shared system audio):
/// raw stream → source → gain → limiter → destination → <audio>.
#[derive(Default)]
pub struct AudioChain {
    pub el: Option<HtmlAudioElement>,
    pub raw: Option<MediaStream>,
    pub src: Option<MediaStreamAudioSourceNode>,
    pub gain: Option<GainNode>,
    pub lim: Option<DynamicsCompressorNode>,
    pub dest: Option<MediaStreamAudioDestinationNode>,
    pub pump: Option<HtmlAudioElement>,
}

#[derive(Default)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
    pub friend_id: Option<String>,
    pub joined_at: f64,
    pub ip: String,
    pub is_initiator: bool,
    pub last_seen: f64,
    pub mic: bool,
    pub deaf: bool,
    pub sharing: bool,
    pub screen_audio: bool,
    pub pc: Option<RtcPeerConnection>,
    pub dc: Option<RtcDataChannel>,
    pub video_el: Option<HtmlVideoElement>,
    pub mic_transceiver: Option<RtcRtpTransceiver>,
    pub screen_audio_transceiver: Option<RtcRtpTransceiver>,
    pub ice_queue: Vec<RtcIceCandidate>,
    pub local_candidates: Vec<Value>,
    pub signal_queue: VecDeque<(String, Value)>,
    pub signal_busy: bool,
    pub conn_watchdog: i32,
    pub ping_interval: i32,
    pub checking_since: Option<f64>,
    pub restart_backoff_step: u32,
    pub last_restart_at: f64,
    pub restart_count: u32,
    pub force_relay_next: bool,
    pub voice_report_tick: u32,
    pub last_audio_bytes: Option<f64>,
    pub audio_stall_ticks: u32,
    pub audio_stall_restarts: u32,
    pub jitter_unsupported: bool,
    pub jitter_target_ms: f64,
    pub last_concealed: f64,
    pub last_total_samples: f64,
    pub mic_chain: AudioChain,
    pub screen_chain: AudioChain,
    /// Speaking detection.
    pub media_stream_source: Option<MediaStreamAudioSourceNode>,
    pub analyser: Option<AnalyserNode>,
    pub silent_gain: Option<GainNode>,
    pub latency_ms: Option<f64>,
    /// Hello'daki istemci türü ("android"); masaüstü göndermez.
    pub plat: Option<String>,
    /// Son bağlantı skoru ve geldiği an.
    pub conn_score: Option<(teamsync_core::founder::ConnScore, f64)>,
    pub founder_reply_at: f64,
    /// Veri kanalının açıldığı an; 0 = kapalı.
    pub dc_open_at: f64,
    /// Veri kanalından gelen son mesaj (ping dahil).
    pub last_dc_at: f64,
}

impl Peer {
    pub fn chain(&self, c: Channel) -> &AudioChain {
        match c {
            Channel::Mic => &self.mic_chain,
            Channel::Screen => &self.screen_chain,
        }
    }
    pub fn chain_mut(&mut self, c: Channel) -> &mut AudioChain {
        match c {
            Channel::Mic => &mut self.mic_chain,
            Channel::Screen => &mut self.screen_chain,
        }
    }
}

pub type PeerRef = Rc<RefCell<Peer>>;

/// A friend entry (persisted with the profile). Unknown fields are kept.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Friend {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_hash: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_muted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub temporary: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub last_seen: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FriendRequest {
    pub id: String,
    pub name: String,
}

pub struct IncomingDmFile {
    pub from_id: String,
    pub meta: Value,
    pub chunks: Vec<String>,
    pub received: usize,
    pub last_chunk_at: f64,
}

pub struct RoomFile {
    pub peer_id: String,
    pub from_name: String,
    pub meta: Value,
    pub size: usize,
    pub chunks: Vec<js_sys::Uint8Array>,
    /// MQTT yedeğinde parçalar numaralıdır (kopya ve sıra karışıklığı olur).
    pub parts: std::collections::BTreeMap<u64, js_sys::Uint8Array>,
    pub received: usize,
    pub last_chunk_at: f64,
    /// "Bitti" mesajı son parçalardan önce geldi: kısa süre beklenir.
    pub done_timer: i32,
}

pub struct State {
    pub my_id: String,
    pub my_name: String,
    pub room: String,
    pub password: String,
    pub peers: IndexMap<String, PeerRef>,
    pub local_stream: Option<MediaStream>,
    pub screen_stream: Option<MediaStream>,
    pub processed_stream: Option<MediaStream>,
    pub audio_ctx: Option<AudioContext>,
    pub remote_audio_ctx: Option<AudioContext>,
    pub mic_volume_gain_node: Option<GainNode>,
    pub rnnoise_filter_node: Option<AudioWorkletNode>,
    pub rnnoise_active: bool,
    pub rnnoise_status: String,
    pub audio_setup_generation: u32,
    pub analyser: Option<AnalyserNode>,
    pub gain_node: Option<GainNode>,
    pub mic_enabled: bool,
    pub self_mic_on: bool,
    pub server_muted: bool,
    pub deafened: bool,
    pub is_sharing: bool,
    pub is_recording: bool,
    pub recording_stream: Option<MediaStream>,
    pub recorder: Option<MediaRecorder>,
    pub recorded_chunks: Vec<Blob>,
    pub rec_start: f64,
    pub ptt_mode: bool,
    pub ptt_active: bool,
    pub ptt_attached: bool,
    pub friend_id: String,
    pub friends: IndexMap<String, Friend>,
    pub nicknames: HashMap<String, String>,
    pub user_volumes: HashMap<String, f64>,
    pub screen_audio_volumes: HashMap<String, f64>,
    pub friend_requests: Vec<FriendRequest>,
    pub global_mqtt: Option<Rc<mqtt::Client>>,
    pub volume: f64,
    pub settings_mic_test_active: bool,
    pub settings_mic_test_owns_stream: bool,
    pub settings_mic_test_request_id: u32,
    pub use_ai: bool,
    /// Controller side: whose desktop I control.
    pub active_control: Option<String>,
    /// Controlled side: who controls me.
    pub controlled_by: Option<String>,
    pub control_owner: String,
    pub pending_control_req: Option<Value>,
    pub pending_control_offer: Option<(String, String)>,
    pub incoming_control_offer: Option<(String, String)>,
    pub speaking_peers: HashMap<String, bool>,
    pub crypto_key: Option<teamsync_core::roomcrypto::RoomKey>,
    pub mic_threshold: f64,
    pub dms: Map<String, Value>,
    pub active_dm: Option<String>,
    pub my_avatar: Option<String>,
    pub my_avatar_hash: Option<String>,
    pub lobbies: Vec<Value>,
    pub active_lobby_id: Option<String>,
    pub is_lobby_host: bool,
    pub spectating: bool,
    pub selected_lobby_activity: Option<String>,
    pub sfw_mode: bool,
    pub sfw_chat_ban_enabled: bool,
    pub sfw_chat_ban_threshold: u32,
    pub chat_banned_ids: HashSet<String>,
    pub chat_violation_counts: HashMap<String, u32>,
    pub game_mode: bool,
    pub audio_bitrate: u32,
    pub moderators: HashSet<String>,
    pub server_muted_ids: HashSet<String>,
    pub banned_ids: HashSet<String>,
    /// `seat`'in aynası; yalnızca moderation.rs yazar.
    pub founder_id: Option<String>,
    pub joined_at: f64,
    pub room_name: Option<String>,
    pub is_room_founder: bool,
    pub is_joining: bool,
    pub join_timeout: i32,
    pub friends_only_mode: bool,
    // ICE / NAT
    pub use_relay: bool,
    pub warp_detected: bool,
    pub symmetric_nat_detected: bool,
    pub cgnat_detected: bool,
    pub srflx_by_local_port: HashMap<String, String>,
    pub ice_wide_mode: bool,
    pub dynamic_turn_servers: Vec<Value>,
    pub shared_turn: Vec<Value>,

    // account
    pub account_kind: String,
    pub account_slot: Option<u32>,
    pub supabase_user_id: Option<String>,
    pub pending_join_target: Option<(String, f64)>,
    pub join_acceptance_room: Option<String>,
    pub last_invite_received_at: HashMap<String, f64>,
    pub incoming_dm_files: HashMap<String, IncomingDmFile>,
    pub room_files: HashMap<String, RoomFile>,
    pub ui_active: bool,
    pub room_presence_of: HashMap<String, Value>,
    pub processed_messages: HashSet<String>,
    // Kurucu koltuğu (moderation.rs)
    pub seat: teamsync_core::founder::Seat,
    pub auto_host: bool,
    pub my_conn_score: Option<teamsync_core::founder::ConnScore>,
    /// Yalnızca E2E testi: bağlantı farkı taklidi (ms).
    pub debug_rtt_bias: f64,
    /// Süren oda açılışının jetonu; çıkışta ve yeni açılışta değişir.
    pub room_start_token: u32,
    /// Odadan kendimiz çıkıyoruz: "ayrıldı" bildirimi ve halef seçimi yok.
    pub leaving_room: bool,
    /// Anahtar yenilendiği için aynı görüşme yeni odaya taşınıyor (groups / servers).
    pub room_hopping: bool,
    /// Benzersiz kullanıcı adı (`state.myUsername`); yerel hesaplarda boş.
    pub my_username: String,
}

impl Default for State {
    fn default() -> Self {
        State {
            my_id: crate::util::uuid(),
            my_name: String::new(),
            room: String::new(),
            password: String::new(),
            peers: IndexMap::new(),
            local_stream: None,
            screen_stream: None,
            processed_stream: None,
            audio_ctx: None,
            remote_audio_ctx: None,
            mic_volume_gain_node: None,
            rnnoise_filter_node: None,
            rnnoise_active: false,
            rnnoise_status: "off".into(),
            audio_setup_generation: 0,
            analyser: None,
            gain_node: None,
            mic_enabled: true,
            self_mic_on: true,
            server_muted: false,
            deafened: false,
            is_sharing: false,
            is_recording: false,
            recording_stream: None,
            recorder: None,
            recorded_chunks: Vec::new(),
            rec_start: 0.0,
            ptt_mode: false,
            ptt_active: false,
            ptt_attached: false,
            friend_id: String::new(),
            friends: IndexMap::new(),
            nicknames: HashMap::new(),
            user_volumes: HashMap::new(),
            screen_audio_volumes: HashMap::new(),
            friend_requests: Vec::new(),
            global_mqtt: None,
            volume: 1.0,
            settings_mic_test_active: false,
            settings_mic_test_owns_stream: false,
            settings_mic_test_request_id: 0,
            use_ai: true,
            active_control: None,
            controlled_by: None,
            control_owner: "host".into(),
            pending_control_req: None,
            pending_control_offer: None,
            incoming_control_offer: None,
            speaking_peers: HashMap::new(),
            crypto_key: None,
            mic_threshold: 3.0,
            dms: Map::new(),
            active_dm: None,
            my_avatar: None,
            my_avatar_hash: None,
            lobbies: Vec::new(),
            active_lobby_id: None,
            is_lobby_host: false,
            spectating: false,
            selected_lobby_activity: None,
            sfw_mode: false,
            sfw_chat_ban_enabled: false,
            sfw_chat_ban_threshold: 3,
            chat_banned_ids: HashSet::new(),
            chat_violation_counts: HashMap::new(),
            game_mode: false,
            audio_bitrate: 128,
            moderators: HashSet::new(),
            server_muted_ids: HashSet::new(),
            banned_ids: HashSet::new(),
            founder_id: None,
            joined_at: 0.0,
            room_name: None,
            is_room_founder: false,
            is_joining: false,
            join_timeout: 0,
            friends_only_mode: false,
            use_relay: false,
            warp_detected: false,
            symmetric_nat_detected: false,
            cgnat_detected: false,
            srflx_by_local_port: HashMap::new(),
            ice_wide_mode: false,
            dynamic_turn_servers: Vec::new(),
            shared_turn: Vec::new(),

            account_kind: String::new(),
            account_slot: None,
            supabase_user_id: None,
            pending_join_target: None,
            join_acceptance_room: None,
            last_invite_received_at: HashMap::new(),
            incoming_dm_files: HashMap::new(),
            room_files: HashMap::new(),
            ui_active: true,
            room_presence_of: HashMap::new(),
            processed_messages: HashSet::new(),
            seat: Default::default(),
            auto_host: false,
            my_conn_score: None,
            debug_rtt_bias: 0.0,
            room_start_token: 0,
            leaving_room: false,
            room_hopping: false,
            my_username: String::new(),
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

pub fn with<R>(f: impl FnOnce(&State) -> R) -> R {
    STATE.with(|s| f(&s.borrow()))
}

pub fn with_mut<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn peer(id: &str) -> Option<PeerRef> {
    with(|s| s.peers.get(id).cloned())
}

pub fn has_peer(id: &str) -> bool {
    with(|s| s.peers.contains_key(id))
}

/// Snapshot of all peers (safe to iterate while handlers mutate state).
pub fn peers() -> Vec<(String, PeerRef)> {
    with(|s| s.peers.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
}

pub fn my_id() -> String {
    with(|s| s.my_id.clone())
}

pub fn friend_id() -> String {
    with(|s| s.friend_id.clone())
}

pub fn my_name() -> String {
    with(|s| s.my_name.clone())
}

pub fn global_mqtt() -> Option<Rc<mqtt::Client>> {
    with(|s| s.global_mqtt.clone())
}

pub fn is_friend(id: &str) -> bool {
    with(|s| s.friends.get(id).is_some_and(|f| !f.temporary))
}

/// Publishes JSON on the personal-events topic of another user (encrypted when
/// the friend's account key is known; see `space::dm_e2ee`).
pub fn publish_user_event(target_friend_id: &str, payload: &Value, qos1: bool) {
    crate::space::dm_e2ee::publish(target_friend_id, payload, qos1);
}
