//! `cargo xtask e2e [test…] [--no-build]` — end-to-end tests that drive real
//! `teamsync.exe` instances over CDP (replaces test/e2e/*.test.js).
//!
//! Two-instance tests talk through the public MQTT brokers, so they need the
//! internet, like the old suite did.

mod calls;
mod cdp;
mod voice_state;

use anyhow::{bail, ensure, Result};
use cdp::Peer;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct Ctx {
    exe: PathBuf,
    root: PathBuf,
}

impl Ctx {
    fn peer(&self, name: &str, port: u16) -> Result<Peer> {
        Peer::launch(&self.exe, &self.root, name, port)
    }
}

type Test = fn(&Ctx) -> Result<()>;

const TESTS: &[(&str, &str, Test)] = &[
    ("shell", "login, views, settings panels, theme preset, English UI, meeting menu", shell),
    ("servers", "PC-hosted server: create, send, menu actions open their dialogs", servers),
    ("voice", "two peers in one room: ICE connects, audio RTP both ways, chat delivered", voice),
    ("mic-states", "mute, deafen, founder mute, push-to-talk, rejoin: button, track and real sound agree", voice_state::mic_states),
    ("direct-call", "friend call from the DM header: ring, accept, real audio both ways, hang-up ends both, one log entry each", calls::direct_call),
    ("call-decline-cancel", "declined call, caller gives up while ringing; each is logged and the next call still rings", calls::decline_cancel),
    ("call-crossed", "both friends call each other at the same moment: one room, audio both ways, no card left", calls::crossed),
    ("screen-control", "control request and offer: deny, accept, take back; refused while a single window is shared", calls::screen_control),
    ("friends-dm", "friend request → accept on the other side → DM delivered", friends_dm),
    ("server-join", "second peer joins a PC-hosted server by invite; messages both ways", server_join),
    ("screen-share", "screen share reaches the other peer as live video RTP; stopping ends it", screen_share),
    ("activities", "poll and whiteboard sync between two peers in a room", activities),
    ("presence", "friend sees online, Do-Not-Disturb, back online, then offline when the app closes", presence),
    ("join-request", "friend asks to join a room from the friend list; host accepts; guest lands in it", join_request),
    ("groups", "friend group: encrypted invite, messages both ways, emoji shortcodes, group call", groups),
    ("sfw-browser", "SFW room: the shared browser hides thumbnails the image model flags", sfw_browser),
    ("shared-browser", "shared browser: a guest joins the host's session and follows its navigation", shared_browser),
    ("games", "lucky wheel (same winner on both) and Uno (lobby, deal, turns) between two peers", games),
    ("vampire", "Vampire-Villager: two humans + two (fake-Ollama) bots, roles dealt, night begins", vampire),
    ("panels", "shortcut rebinding + conflicts, media library import, focus mode layout (sidebar, controls)", panels),
    ("i18n-scan", "English UI: no visible Turkish text in views, settings, dialogs and activity cards", i18n_scan),
];

/// Geçici profiller. İki takım yan yana çalışacaksa her birine ayrı
/// `TEAMSYNC_E2E_SET` adı verilir (başlangıçtaki temizlik ötekine dokunmaz).
pub(crate) fn profiles_dir(root: &Path) -> PathBuf {
    let set: String = std::env::var("TEAMSYNC_E2E_SET").unwrap_or_default().chars().filter(char::is_ascii_alphanumeric).collect();
    root.join("target").join(if set.is_empty() { "e2e".into() } else { format!("e2e-{set}") })
}

pub fn run(root: &Path, exe: &Path, args: &[String]) -> Result<()> {
    let wanted: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    if args.iter().any(|a| a == "--list") {
        for (n, d, _) in TESTS {
            println!("{n:<12} {d}");
        }
        return Ok(());
    }
    for w in &wanted {
        ensure!(TESTS.iter().any(|(n, _, _)| n == w), "unknown e2e test `{w}` (see --list)");
    }
    // Leftover profiles from an interrupted run.
    let _ = std::fs::remove_dir_all(profiles_dir(root));
    let ctx = Ctx { exe: exe.to_path_buf(), root: root.to_path_buf() };
    let mut failed = Vec::new();
    for (name, _, f) in TESTS {
        if !wanted.is_empty() && !wanted.iter().any(|w| w == name) {
            continue;
        }
        let t0 = Instant::now();
        eprintln!("▶ {name}");
        match f(&ctx) {
            Ok(()) => eprintln!("  PASS {name} ({:.1}s)", t0.elapsed().as_secs_f32()),
            Err(e) => {
                eprintln!("  FAIL {name} ({:.1}s): {e:#}", t0.elapsed().as_secs_f32());
                failed.push(*name);
            }
        }
    }
    if !failed.is_empty() {
        bail!("{} e2e test(s) failed: {}", failed.len(), failed.join(", "));
    }
    Ok(())
}

fn sleep(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

fn js(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

fn report_noise(p: &Peer) {
    for n in p.noise().iter().take(5) {
        eprintln!("    [{}] {}", p.name, n.chars().take(160).collect::<String>());
    }
}

// ------------------------------------------------------------------ shell

fn shell(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("Shell Tester", 9501)?;
    let fid = a.login()?;
    ensure!(fid.starts_with("KNK-"), "friend id {fid}");

    for (rail, view) in [("rail-calls", "calls"), ("rail-brand", "friends")] {
        a.click(&format!("#{rail}"))?;
        a.wait(&format!("document.body.dataset.view === {}", js(view)), 5, view)?;
    }

    // Settings: every panel switches, a theme preset applies.
    a.click("#rail-settings")?;
    a.wait("!document.getElementById('settings-modal').classList.contains('hidden')", 5, "settings open")?;
    let langs = a.eval("document.querySelectorAll('.language-option').length")?;
    ensure!(langs == 13, "language options: {langs}");
    for p in ["voice", "media", "profile", "activity", "account", "general"] {
        a.click(&format!("[data-settings-panel=\"{p}\"]"))?;
        a.wait(&format!("document.querySelector('[data-settings-content=\"{p}\"]')?.classList.contains('active')"), 3, &format!("panel {p}"))?;
    }
    let preset = a.eval(
        "(async () => { const before = document.documentElement.dataset.theme; \
         const s = [...document.querySelectorAll('#settings-theme-presets .settings-theme-preset-swatch')].find(x => x.dataset.presetTheme && x.dataset.presetTheme !== before); \
         s.click(); await new Promise(r => setTimeout(r, 300)); \
         return document.documentElement.dataset.theme === s.dataset.presetTheme && s.classList.contains('active'); })()",
    )?;
    ensure!(preset == Value::Bool(true), "theme preset did not apply");

    // English UI (i18n coverage): structured keys and the legacy dictionary.
    let en: Value = serde_json::from_str(&std::fs::read_to_string(ctx.root.join("resources/localization/catalogs/en.json"))?)?;
    a.click("#settings-modal [data-settings-panel=\"general\"]")?;
    a.click(".language-option input[value=\"en\"], .language-option[data-lang=\"en\"], input[name=\"settings-language\"][value=\"en\"]")?;
    a.wait("document.documentElement.lang === 'en'", 5, "lang=en")?;
    let subtitle = a.text("[data-i18n=\"app.subtitle\"]")?;
    ensure!(subtitle == en["structured"]["app.subtitle"].as_str().unwrap_or("?"), "subtitle not English: {subtitle:?}");
    let leak = a.eval(
        "(() => { const lines = []; \
         for (const r of document.querySelectorAll('#settings-modal [data-settings-panel], #settings-modal [data-settings-content].active')) { \
           const c = r.cloneNode(true); c.querySelectorAll('.language-options, input, textarea, select, [data-i18n-ignore]').forEach(n => n.remove()); \
           lines.push(...c.textContent.split(/\\n+/)); } \
         return lines.map(l => l.trim()).filter(l => /[çğıöşüÇĞİÖŞÜ]/.test(l)).slice(0, 5).join(' | '); })()",
    )?;
    ensure!(!cdp::truthy(&leak), "Turkish text in the English settings UI: {leak}");
    a.click("#settings-v2-close")?;
    sleep(300);

    // Toplantı: takvim ve planlama yok, doğrudan görüşme açılır ya da katılınır.
    ensure!(a.eval("!document.getElementById('rail-calendar')")? == true, "takvim düğmesi hâlâ duruyor");
    a.click("#rail-meet")?;
    a.wait("!!document.querySelector('.ts-popover')", 3, "meeting menu")?;
    a.click("#rail-meet")?;

    report_noise(&a);
    a.assert_clean()
}

// ---------------------------------------------------------------- servers

/// Creates a server from the rail "+" menu; returns its invite link (the
/// invite dialog that opens after creating is closed again).
fn create_server(a: &mut Peer, name: &str) -> Result<String> {
    a.click("[data-rail-add], #rail-add, .rail-add")?;
    a.wait("!!document.querySelector('.ts-popover [data-srv=create]')", 3, "add menu")?;
    a.click(".ts-popover [data-srv=create]")?;
    a.wait("!!document.querySelector('.srv-create-modal')", 3, "create dialog")?;
    a.set_value(".srv-create-modal .srv-create-name", name)?;
    a.click(".srv-create-modal .srv-create-go")?;
    let link = a.wait(
        "(v => v && v.startsWith('teamsync://invite/') ? v : '')(document.querySelector('.srv-invite-modal .srv-invite-link input')?.value || '')",
        20,
        "invite link",
    )?;
    a.eval("document.querySelectorAll('.srv-modal-overlay').forEach(o => o.querySelector('[data-close]')?.click()), true")?;
    a.wait("!document.querySelector('.srv-modal-overlay')", 3, "invite dialog closed")?;
    Ok(link.as_str().unwrap_or("").to_string())
}

fn send_server_message(p: &mut Peer, text: &str) -> Result<()> {
    p.wait("!!document.getElementById('srv-input') && !document.getElementById('srv-input').disabled", 15, "composer")?;
    p.set_value("#srv-input", text)?;
    p.eval("document.getElementById('srv-input').dispatchEvent(new KeyboardEvent('keypress', { key: 'Enter', bubbles: true })), true")?;
    Ok(())
}

fn server_message_shown(text: &str) -> String {
    format!("[...document.querySelectorAll('#srv-messages .dmx-msg')].some(m => m.textContent.includes({}) && !m.classList.contains('is-pending'))", js(text))
}

fn servers(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("Server Owner", 9505)?;
    a.login()?;
    let link = create_server(&mut a, "E2E Server")?;
    eprintln!("    invite {link}");

    send_server_message(&mut a, "first message")?;
    a.wait(&server_message_shown("first message"), 10, "message stored")?;

    // Regression: dataset-style keys (`data-srv-menu`) were read wrongly and
    // every menu action silently did nothing.
    for (item, sel) in [("invite", ".srv-modal-overlay .srv-invite-link"), ("channel", ".srv-modal-overlay input"), ("settings", ".srv-settings"), ("hosting", ".srv-settings")] {
        a.click("#ss-header")?;
        a.wait(&format!("!!document.querySelector('.srv-menu-pop [data-srv-menu={item}]')"), 3, "server menu")?;
        a.click(&format!(".srv-menu-pop [data-srv-menu={item}]"))?;
        a.wait(&format!("!!document.querySelector({})", js(sel)), 3, &format!("menu → {item}"))?;
        a.eval("document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })), true")?;
        a.wait("!document.querySelector('.srv-modal-overlay, .srv-settings')", 3, &format!("{item} closed"))?;
    }
    let tabs = a.eval(
        "(async () => { const w = ms => new Promise(r => setTimeout(r, ms)); document.getElementById('ss-header').click(); await w(200); \
         document.querySelector('.srv-menu-pop [data-srv-menu=settings]').click(); await w(400); \
         const tabs = [...document.querySelectorAll('.srv-settings [data-tab]')].map(t => t.dataset.tab); \
         for (const t of tabs) { document.querySelector('.srv-settings [data-tab=' + t + ']').click(); await w(150); } \
         document.querySelector('.srv-settings [data-set-close]')?.click(); await w(200); return tabs.length; })()",
    )?;
    ensure!(tabs.as_u64().unwrap_or(0) >= 5, "server settings tabs: {tabs}");

    report_noise(&a);
    a.assert_clean()
}

// ------------------------------------------------------------------ voice

const PC_CONNECTED: &str = "(window.__e2ePcs || []).some(pc => pc.iceConnectionState === 'connected' || pc.iceConnectionState === 'completed')";

fn inbound_bytes(p: &mut Peer, kind: &str) -> Result<u64> {
    let v = p.eval(&format!(
        "(async () => {{ let b = 0; for (const pc of window.__e2ePcs || []) {{ if (pc.connectionState === 'closed') continue; \
         (await pc.getStats()).forEach(r => {{ if (r.type === 'inbound-rtp' && r.kind === {}) b += r.bytesReceived || 0; }}); }} return b; }})()",
        js(kind)
    ))?;
    Ok(v.as_u64().unwrap_or(0))
}

/// Creates a room from the quick-call card; returns the room id.
fn create_room(a: &mut Peer) -> Result<String> {
    a.click("#btn-show-create")?;
    sleep(300);
    a.set_value("#create-name", "E2E Room")?;
    a.click("#btn-create")?;
    let room = a.wait("!document.getElementById('app').classList.contains('hidden') && document.getElementById('display-server-id')?.textContent?.trim()", 20, "room created")?;
    let room = room.as_str().unwrap_or("").to_string();
    eprintln!("    room {room}");
    Ok(room)
}

/// Two signed-in peers in one room (A creates, B joins by id), ICE connected.
fn room_pair(ctx: &Ctx, ports: (u16, u16)) -> Result<(Peer, Peer)> {
    let mut a = ctx.peer("Peer A", ports.0)?;
    let mut b = ctx.peer("Peer B", ports.1)?;
    a.login()?;
    b.login()?;

    let room = create_room(&mut a)?;

    b.click("#btn-show-join")?;
    sleep(300);
    b.set_value("#join-id", &room)?;
    b.click("#btn-join")?;
    b.wait("!document.getElementById('app').classList.contains('hidden')", 30, "B in room")?;

    a.wait(PC_CONNECTED, 60, "A ICE connected")?;
    b.wait(PC_CONNECTED, 60, "B ICE connected")?;
    Ok((a, b))
}

fn voice(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b) = room_pair(ctx, (9511, 9512))?;

    // "We couldn't hear each other": live audio RTP must flow both ways.
    let deadline = Instant::now() + Duration::from_secs(20);
    let (mut ra, mut rb) = (0, 0);
    while Instant::now() < deadline {
        ra = inbound_bytes(&mut a, "audio")?;
        rb = inbound_bytes(&mut b, "audio")?;
        if ra > 0 && rb > 0 {
            break;
        }
        sleep(1000);
    }
    ensure!(ra > 0 && rb > 0, "audio RTP: A received {ra} B, B received {rb} B");
    eprintln!("    audio A←{ra} B  B←{rb} B");

    // RNNoise must be in the chain — and must not turn the mic into digital
    // silence (a broken worklet once kept RTP flowing at ~3 B/packet while
    // nobody could hear anyone).
    for p in [&mut a, &mut b] {
        p.wait("(window.__e2eWorklets || []).includes('teamsync-rnnoise')", 15, "RNNoise worklet in the mic chain")?;
    }
    sleep(3000);
    for (name, p) in [("A", &mut a), ("B", &mut b)] {
        let src = p.eval(
            "(async () => { const out = []; for (const pc of window.__e2ePcs || []) { if (pc.connectionState === 'closed') continue;              (await pc.getStats()).forEach(r => { if (r.type === 'media-source' && r.kind === 'audio') out.push([r.audioLevel, r.totalAudioEnergy, r.totalSamplesDuration]); }); }              return { sources: out, worklets: window.__e2eWorklets || [] }; })()",
        )?;
        eprintln!("    {name} sends: {src}");
    }
    for (from, to) in [("A", &mut b), ("B", &mut a)] {
        let st = to.eval(
            "(async () => { let bytes = 0, packets = 0, energy = 0; for (const pc of window.__e2ePcs || []) { if (pc.connectionState === 'closed') continue;              (await pc.getStats()).forEach(r => { if (r.type === 'inbound-rtp' && r.kind === 'audio') { bytes += r.bytesReceived || 0; packets += r.packetsReceived || 0; energy += r.totalAudioEnergy || 0; } }); }              return { bytes, packets, energy }; })()",
        )?;
        let (bytes, packets, energy) = (st["bytes"].as_f64().unwrap_or(0.0), st["packets"].as_f64().unwrap_or(0.0), st["energy"].as_f64().unwrap_or(0.0));
        let per = if packets > 0.0 { bytes / packets } else { 0.0 };
        eprintln!("    audio from {from}: {packets} packets, {per:.1} B/packet, energy {energy:.6}");
        ensure!(packets > 50.0 && per > 4.0 && energy > 0.0, "audio from {from} looks like digital silence: {st}");
    }

    a.wait("document.querySelectorAll('#users > *').length >= 2", 15, "A sees B in the user list")?;
    a.set_value("#cinput", "hello from A")?;
    a.eval("document.getElementById('cform').requestSubmit(), true")?;
    b.wait("[...document.querySelectorAll('#msgs > *')].some(m => m.textContent.includes('hello from A'))", 15, "chat on B")?;

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ------------------------------------------------------------- friends-dm

/// Friend request A → B, accepted on B; returns (A's id, B's id).
fn make_friends(a: &mut Peer, b: &mut Peer) -> Result<(String, String)> {
    let fa = a.login()?;
    let fb = b.login()?;

    // Lower-case on purpose: ids are normalized.
    a.set_value("#friend-id-input", &fb.to_lowercase())?;
    a.click("#btn-add-friend")?;
    b.wait("!!document.querySelector('#pending-list .pending-item[data-dir=\"in\"] [data-accept]')", 40, "request on B")?;
    let badge = b.text("#ftab-pending-badge")?;
    ensure!(badge == "1", "pending badge {badge:?}");
    b.click("#pending-list .pending-item[data-dir=\"in\"] [data-accept]")?;

    a.wait(&friend_row(&fb, ""), 40, "B in A's friend list")?;
    b.wait(&friend_row(&fa, ""), 20, "A in B's friend list")?;
    a.wait("!document.querySelector('#pending-list .pending-item[data-dir=\"out\"]')", 10, "outgoing request cleared")?;
    Ok((fa, fb))
}

/// `#friends-list` row of `fid` exists (and matches `extra`, e.g. `[data-online="1"]`).
fn friend_row(fid: &str, extra: &str) -> String {
    format!("!!document.querySelector({})", js(&format!("#friends-list .friend-item[data-fid=\"{fid}\"]{extra}")))
}

fn friends_dm(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("Sender A", 9521)?;
    let mut b = ctx.peer("Receiver B", 9522)?;
    let (fa, fb) = make_friends(&mut a, &mut b)?;

    a.click(&format!("#friends-list .friend-item[data-fid=\"{fb}\"] [data-act=dm]"))?;
    a.wait("getComputedStyle(document.getElementById('server-dm-input-area')).display !== 'none'", 5, "DM composer")?;
    a.set_value("#server-dm-input", "hi B, this is a DM")?;
    a.click("#server-dm-btn-send")?;
    a.wait("[...document.querySelectorAll('.dm-msg.sent')].some(m => m.textContent.includes('this is a DM'))", 10, "DM sent")?;
    b.click(&format!("#friends-list .friend-item[data-fid=\"{fa}\"] [data-act=dm]"))?;
    b.wait("[...document.querySelectorAll('.dm-msg.recv')].some(m => m.textContent.includes('this is a DM'))", 30, "DM on B")?;

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ------------------------------------------------------------ server-join

fn server_join(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("Host A", 9531)?;
    let mut b = ctx.peer("Member B", 9532)?;
    a.login()?;
    b.login()?;
    let link = create_server(&mut a, "E2E Shared")?;

    // Not friends: the invite alone (PBKDF2 rendezvous + key wrap) must do.
    b.click("[data-rail-add], #rail-add, .rail-add")?;
    b.wait("!!document.querySelector('.ts-popover [data-srv=join]')", 3, "add menu")?;
    b.click(".ts-popover [data-srv=join]")?;
    b.wait("!!document.querySelector('.srv-join-input')", 3, "join dialog")?;
    b.set_value(".srv-join-input", &link)?;
    b.wait("!document.querySelector('.srv-join-go')?.hasAttribute('disabled')", 40, "invite preview")?;
    let preview = b.text(".srv-join-preview")?;
    ensure!(preview.contains("E2E Shared"), "preview {preview:?}");
    b.click(".srv-join-go")?;
    b.wait("document.body.dataset.view === 'server' && document.querySelectorAll('#ss-scroll .ss-ch').length === 2", 40, "B inside the server")?;
    b.wait("!document.querySelector('.srv-modal-overlay')", 10, "join dialog closed")?;

    send_server_message(&mut b, "hello host :thumbsup:")?;
    b.wait(&server_message_shown("hello host"), 20, "B's message accepted")?;
    a.wait(&server_message_shown("hello host"), 20, "B's message on A")?;
    send_server_message(&mut a, "welcome B")?;
    b.wait(&server_message_shown("welcome B"), 20, "A's message on B")?;
    for p in [&mut a, &mut b] {
        p.wait("document.querySelectorAll('#srv-members-panel .srv-member').length === 2", 15, "two members listed")?;
    }

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ----------------------------------------------------------- screen-share

fn screen_share(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b) = room_pair(ctx, (9541, 9542))?;
    let before = inbound_bytes(&mut b, "video")?;
    a.click("#share")?;
    a.wait("!document.getElementById('share-modal')?.classList.contains('hidden') && !!document.querySelector('#sources > *')", 5, "share dialog")?;
    a.click("#sources > *")?;
    a.wait("document.getElementById('share').classList.contains('off')", 15, "A sharing")?;

    // Renegotiation over the signaling channel, then live video on B.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut got = 0;
    while Instant::now() < deadline {
        got = inbound_bytes(&mut b, "video")?;
        if got > before + 5_000 {
            break;
        }
        sleep(1000);
    }
    ensure!(got > before + 5_000, "B received {got} B of screen video (before: {before})");
    eprintln!("    screen video on B: {got} B");
    b.wait("[...document.querySelectorAll('video')].some(v => v.srcObject && v.srcObject.getVideoTracks().some(t => t.readyState === 'live') && v.videoWidth > 0)", 15, "B renders the shared screen")?;

    a.click("#share")?;
    a.wait("!document.getElementById('share').classList.contains('off')", 10, "A stopped sharing")?;
    let live = a.eval("[(window.__e2eScreens || []).length, (window.__e2eScreens || []).some(s => s.getTracks().some(t => t.readyState === 'live'))]")?;
    ensure!(live[0].as_u64() > Some(0) && live[1] == false, "paylaşım durdu ama ekran yakalaması açık: {live}");

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ------------------------------------------------------------- activities

const WB_CHECKSUM: &str = "(() => { const c = document.getElementById('wb-canvas'); if (!c || !c.width) return null; \
    const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data; let h = 0; \
    for (let i = 0; i < d.length; i += 16) h = (h * 31 + d[i] + d[i + 1] * 3 + d[i + 3] * 7) >>> 0; return h; })()";

fn activities(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b) = room_pair(ctx, (9551, 9552))?;

    // Poll: A creates from a template, B gets it, votes; A sees the tally.
    a.click("#act-poll")?;
    a.wait("!document.getElementById('poll-card').classList.contains('hidden')", 5, "poll card")?;
    a.click(".poll-template[data-question^=\"Ne zaman\"]")?;
    a.wait("!document.getElementById('poll-create').disabled", 3, "poll ready")?;
    a.click("#poll-create")?;
    a.wait("!document.getElementById('poll-view').classList.contains('hidden')", 5, "poll live on A")?;
    let q = a.text("#poll-view-q")?;
    b.wait(
        &format!("!document.getElementById('poll-card').classList.contains('hidden') && document.getElementById('poll-view-q').textContent === {} && document.querySelectorAll('#poll-opts-container .poll-opt').length === 3", js(&q)),
        15,
        "poll on B",
    )?;
    b.eval("document.querySelectorAll('#poll-opts-container .poll-opt')[1].click(), true")?;
    a.wait("document.getElementById('poll-donut-total').textContent.trim() === '1'", 10, "B's vote counted on A")?;
    let pct = a.eval("[...document.querySelectorAll('#poll-opts-container .poll-opt .poll-opt-metric strong')].map(e => e.textContent.trim()).join(',')")?;
    ensure!(pct == "0,100,0", "percentages on A: {pct}");
    a.click("#poll-end")?;
    b.wait("!document.getElementById('poll-finished-banner').classList.contains('hidden')", 10, "poll ended on B")?;
    a.click("#poll-close")?;
    b.click("#poll-close")?;

    // Whiteboard: A's stroke must change B's canvas.
    for p in [&mut a, &mut b] {
        p.click("#wb-btn")?;
        p.wait("!document.getElementById('wb-card').classList.contains('hidden') && document.getElementById('wb-canvas')?.width > 0", 5, "whiteboard open")?;
    }
    sleep(500);
    let before = b.eval(WB_CHECKSUM)?;
    a.eval(
        "(async () => { const c = document.getElementById('wb-canvas'); const r = c.getBoundingClientRect(); \
         const ev = (t, x, y) => c.dispatchEvent(new PointerEvent(t, { bubbles: true, clientX: r.left + r.width * x, clientY: r.top + r.height * y, button: 0, buttons: 1, pointerId: 1, pointerType: 'mouse', isPrimary: true })); \
         ev('pointerdown', 0.3, 0.4); for (let i = 1; i <= 20; i++) { ev('pointermove', 0.3 + i * 0.015, 0.4 + i * 0.008); await new Promise(r => setTimeout(r, 16)); } \
         window.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerId: 1, pointerType: 'mouse', isPrimary: true })); return true; })()",
    )?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut after = before.clone();
    while Instant::now() < deadline {
        after = b.eval(WB_CHECKSUM)?;
        if after != before {
            break;
        }
        sleep(300);
    }
    ensure!(after != before, "B's whiteboard did not change after A drew (checksum {before})");
    // The live preview is replaced by the committed stroke; it must stay.
    sleep(1500);
    let settled = b.eval(WB_CHECKSUM)?;
    ensure!(settled != before, "A's stroke vanished from B's whiteboard after the live preview");

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// --------------------------------------------------------------- presence

fn set_status(p: &mut Peer, status: &str) -> Result<()> {
    p.click("#up-profile")?;
    p.wait("!!document.querySelector('.ts-self-pop [data-set-status]')", 5, "status menu")?;
    p.click(&format!(".ts-self-pop [data-set-status=\"{status}\"]"))?;
    Ok(())
}

fn presence(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("Status A", 9561)?;
    let mut b = ctx.peer("Watcher B", 9562)?;
    let (fa, _fb) = make_friends(&mut a, &mut b)?;
    b.wait(&friend_row(&fa, "[data-online=\"1\"]"), 30, "A online on B")?;

    set_status(&mut a, "dnd")?;
    b.wait(&friend_row(&fa, "[data-status=\"dnd\"]"), 20, "Do Not Disturb on B")?;
    set_status(&mut a, "online")?;
    b.wait(&friend_row(&fa, "[data-status=\"online\"]"), 20, "back online on B")?;

    report_noise(&a);
    a.assert_clean()?;
    drop(a); // kills the app
    b.wait(&friend_row(&fa, "[data-online=\"0\"]"), 120, "A offline on B after the app closed")?;

    report_noise(&b);
    b.assert_clean()
}

// ----------------------------------------------------------- join-request

fn join_request(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("Host A", 9571)?;
    let mut b = ctx.peer("Guest B", 9572)?;
    let (fa, _fb) = make_friends(&mut a, &mut b)?;
    let room = create_room(&mut a)?;

    // A's presence carries the room: B's friend row offers "join".
    b.wait(&friend_row(&fa, " [data-act=\"join\"]"), 30, "join button on B")?;
    b.click(&format!("#friends-list .friend-item[data-fid=\"{fa}\"] [data-act=\"join\"]"))?;
    a.wait("!document.getElementById('join-request-note')?.classList.contains('hidden')", 20, "join request note on A")?;
    let note = a.text("#join-request-note")?;
    ensure!(note.contains("Guest B"), "request note: {note:?}");
    a.click("#join-req-accept")?;

    b.wait(&format!("!document.getElementById('app').classList.contains('hidden') && document.getElementById('display-server-id')?.textContent?.trim() === {}", js(&room)), 30, "B in A's room")?;
    a.wait(PC_CONNECTED, 60, "A ICE connected")?;
    b.wait(PC_CONNECTED, 60, "B ICE connected")?;

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ----------------------------------------------------------------- groups

fn send_group_message(p: &mut Peer, text: &str) -> Result<()> {
    p.set_value("#grp-input", text)?;
    p.eval("document.getElementById('grp-input').dispatchEvent(new KeyboardEvent('keypress', { key: 'Enter', bubbles: true })), true")?;
    Ok(())
}

fn group_message_shown(text: &str) -> String {
    format!("[...document.querySelectorAll('#grp-messages .dmx-msg')].some(m => m.textContent.includes({}))", js(text))
}

fn groups(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("Group A", 9581)?;
    let mut b = ctx.peer("Group B", 9582)?;
    let (_fa, fb) = make_friends(&mut a, &mut b)?;

    a.click("#side-new-dm")?;
    a.wait(&format!("!!document.querySelector('.grp-pick-pop input[type=checkbox][data-fid=\"{fb}\"]')"), 5, "group dialog lists B")?;
    a.click(&format!(".grp-pick-pop input[type=checkbox][data-fid=\"{fb}\"]"))?;
    a.set_value(".grp-pick-pop .grp-pick-name-input", "E2E Group")?;
    a.click(".grp-pick-pop .grp-pick-go")?;
    a.wait("document.body.dataset.view === 'group'", 20, "group view on A")?;
    let gid = a.wait("document.querySelector('#dm-list [data-gid].active, #dm-list [data-gid]')?.dataset.gid || ''", 10, "group row on A")?;
    let gid = gid.as_str().unwrap_or("").to_string();

    send_group_message(&mut a, "group hello :smile:")?;
    a.wait(&group_message_shown("group hello 😄"), 10, "message on A (shortcode → emoji)")?;

    let row = format!("#dm-list [data-gid=\"{gid}\"]");
    b.wait(&format!("!!document.querySelector({})", js(&row)), 40, "group appears on B")?;
    b.click(&row)?;
    b.wait("document.body.dataset.view === 'group'", 5, "group view on B")?;
    b.wait(&group_message_shown("group hello 😄"), 30, "A's message on B")?;
    send_group_message(&mut b, "hi group")?;
    a.wait(&group_message_shown("hi group"), 30, "B's message on A")?;

    // Group call: a quiet meeting from A's header, B joins from the same header.
    a.click("#grp-call [data-grp-call=\"meet\"]")?;
    let room = a.wait("!document.getElementById('app').classList.contains('hidden') && document.getElementById('display-server-id')?.textContent?.trim()", 20, "A in the call room")?;
    b.wait("!!document.querySelector('#grp-call [data-grp-call=\"join\"]')", 30, "join button on B")?;
    b.click("#grp-call [data-grp-call=\"join\"]")?;
    b.wait(&format!("!document.getElementById('app').classList.contains('hidden') && document.getElementById('display-server-id')?.textContent?.trim() === {}", room), 30, "B in the same call room")?;
    a.wait(PC_CONNECTED, 60, "A connected in the call")?;
    b.wait(PC_CONNECTED, 60, "B connected in the call")?;

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ------------------------------------------------------------ sfw-browser

/// Runs `script` inside the shared browser's native view (returns its value).
fn in_shared_browser(script: &str) -> String {
    // Raced against a timer: a stuck IPC call must not stall the CDP session.
    format!(
        "Promise.race([window.__TAURI__.core.invoke('sb_eval', {{ script: {} }}), new Promise(r => setTimeout(() => r(null), 8000))])",
        js(script)
    )
}

fn sfw_browser(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("SFW Host", 9591)?;
    a.login()?;
    create_room(&mut a)?;
    // Stand-in for nsfwjs (no explicit images in tests): flags URLs tagged
    // "e2e=bad". Defined before SFW is switched on, so the app loads it
    // instead of the CDN model.
    a.eval(
        "window.nsfwjs = { load: async () => ({ classify: async img => /e2e=bad/.test(img.src) \
         ? [{ className: 'Porn', probability: 0.9 }, { className: 'Neutral', probability: 0.1 }] \
         : [{ className: 'Neutral', probability: 0.99 }] }) }, true",
    )?;
    a.eval("(() => { const c = document.getElementById('founder-sfw-mode'); c.checked = true; c.dispatchEvent(new Event('change', { bubbles: true })); return true; })()")?;

    a.click("#act-sb")?;
    a.wait("!document.getElementById('sb-card').classList.contains('hidden')", 5, "shared browser")?;
    a.wait(&in_shared_browser("location.hostname.endsWith('duckduckgo.com') && document.readyState === 'complete'"), 40, "start page loaded")?;
    // Regression: the child webview made the main window a two-webview
    // window — every `WebviewWindow` command failed and native → UI events
    // stopped (creating it in a sync command also froze all IPC).
    let ipc = a.eval("Promise.race([window.__TAURI__.core.invoke('get_app_version').then(v => 'ok', e => 'error: ' + e), new Promise(r => setTimeout(() => r('no answer'), 4000))])")?;
    ensure!(ipc == "ok", "native IPC with the shared browser open: {ipc}");
    a.wait("(document.getElementById('sb-url')?.value || '').includes('duckduckgo.com')", 10, "sb-navigated event reached the UI")?;
    a.eval(&in_shared_browser(
        "(() => { for (const f of ['bad', 'ok']) { const n = document.createElement('ytd-rich-item-renderer'); n.id = 'e2e-' + f; \
         const i = document.createElement('img'); i.className = 'yt-core-image'; i.src = 'https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg?e2e=' + f; \
         n.appendChild(i); document.body.appendChild(n); } return true; })()",
    ))?;
    a.wait(
        &in_shared_browser("document.body.classList.contains('ai-sfw-active') && !!document.getElementById('e2e-bad')?.classList.contains('ai-sfw-hidden')"),
        25,
        "flagged thumbnail hidden",
    )?;
    let ok = a.eval(&in_shared_browser("(() => { const n = document.getElementById('e2e-ok'); return n.hasAttribute('data-ai-thumb-checked') && !n.classList.contains('ai-sfw-hidden'); })()"))?;
    ensure!(ok == Value::Bool(true), "clean thumbnail was not scanned, or was hidden: {ok}");

    report_noise(&a);
    a.assert_clean()
}

// --------------------------------------------------------- shared-browser

fn sb_go(p: &mut Peer, url: &str) -> Result<()> {
    p.set_value("#sb-url", url)?;
    p.click("#sb-go")
}

fn sb_on(host: &str) -> String {
    in_shared_browser(&format!("location.hostname === {} && document.readyState === 'complete'", js(host)))
}

fn shared_browser(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b) = room_pair(ctx, (9601, 9602))?;
    a.click("#act-sb")?;
    a.wait(&in_shared_browser("location.hostname.endsWith('duckduckgo.com') && document.readyState === 'complete'"), 40, "host start page")?;
    sb_go(&mut a, "https://example.com/")?;
    a.wait(&sb_on("example.com"), 30, "host on example.com")?;

    // The guest joins the running session and lands on the host's page.
    b.click("#act-sb")?;
    b.wait("!document.getElementById('sb-card').classList.contains('hidden')", 10, "guest card")?;
    b.wait(&sb_on("example.com"), 40, "guest follows to example.com")?;

    // Later navigation by the host is mirrored.
    sb_go(&mut a, "https://example.org/")?;
    a.wait(&sb_on("example.org"), 30, "host on example.org")?;
    b.wait(&sb_on("example.org"), 30, "guest follows to example.org")?;

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ------------------------------------------------------------------ games

const UNO_HAND: &str = "document.querySelectorAll('#uno-hand [data-uno-card]').length";
const UNO_MY_TURN: &str = "!!document.getElementById('uno-hand')?.classList.contains('my-turn')";

fn games(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b) = room_pair(ctx, (9611, 9612))?;

    // Lucky wheel: A sets it up and spins; both land on the same winner.
    a.click("#act-wheel")?;
    a.wait("!document.getElementById('wheel-card').classList.contains('hidden')", 5, "wheel card")?;
    a.click("[data-wheel-items=\"Film|Dizi|Oyun|Müzik\"]")?;
    a.wait("!document.getElementById('wheel-ready').disabled", 3, "wheel ready")?;
    a.click("#wheel-ready")?;
    a.wait("!document.getElementById('wheel-play').classList.contains('hidden')", 5, "wheel play view")?;
    b.wait(
        "!document.getElementById('wheel-card').classList.contains('hidden') && !document.getElementById('wheel-play').classList.contains('hidden') && document.querySelectorAll('.wheel-play-item').length === 4",
        15,
        "wheel on B",
    )?;
    a.click("#wheel-spin-btn")?;
    let winner_shown = "(() => { const o = document.getElementById('wheel-winner-overlay'); return o && !o.classList.contains('hidden') ? document.getElementById('wheel-winner-text').textContent.trim() : ''; })()";
    let wa = a.wait(winner_shown, 20, "winner on A")?;
    let wb = b.wait(winner_shown, 20, "winner on B")?;
    ensure!(wa == wb, "different winners: A {wa}, B {wb}");
    ensure!(["Film", "Dizi", "Oyun", "Müzik"].iter().any(|w| wa.as_str().unwrap_or("").contains(w)), "winner {wa} is not one of the items");
    eprintln!("    wheel winner on both: {wa}");
    for p in [&mut a, &mut b] {
        p.eval("document.getElementById('wheel-winner-close')?.click(), document.getElementById('wheel-close')?.click(), true")?;
    }
    sleep(500);

    // Uno: A hosts, B joins the lobby, A deals; turns alternate.
    a.click("#act-uno")?;
    a.wait("!document.getElementById('uno-card').classList.contains('hidden') && !document.getElementById('uno-lobby').classList.contains('hidden')", 10, "Uno lobby on A")?;
    sleep(1000);
    b.click("#act-uno")?;
    a.wait("document.querySelectorAll('#uno-players .u-lobby-player').length === 2", 20, "B in A's Uno lobby")?;
    a.click("#uno-start")?;
    for p in [&mut a, &mut b] {
        p.wait(&format!("!document.getElementById('uno-game').classList.contains('hidden') && {UNO_HAND} === 7"), 15, "dealt 7 cards")?;
    }
    let a_turn = a.eval(UNO_MY_TURN)? == Value::Bool(true);
    let b_turn = b.eval(UNO_MY_TURN)? == Value::Bool(true);
    ensure!(a_turn != b_turn, "turn marker: A {a_turn}, B {b_turn}");
    let (mover, other) = if a_turn { (&mut a, &mut b) } else { (&mut b, &mut a) };
    // The player on turn draws; keeping a playable drawn card also ends the turn.
    mover.click("#uno-deck")?;
    sleep(800);
    mover.eval("(() => { const c = document.getElementById('uno-draw-choice'); if (c && !c.classList.contains('hidden')) document.getElementById('uno-draw-keep').click(); return true; })()")?;
    mover.wait(&format!("{UNO_HAND} === 8"), 10, "drawn card in hand")?;
    other.wait(UNO_MY_TURN, 10, "turn passed to the other player")?;
    mover.wait(&format!("!({UNO_MY_TURN})"), 10, "turn left the drawing player")?;

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ---------------------------------------------------------------- vampire

/// Bots think through the operator's local Ollama; tests answer for it.
const FAKE_OLLAMA: &str = "(() => { const real = window.fetch.bind(window); window.fetch = (input, init) => { const url = String(input && input.url || input); \
    if (!url.includes(':11434')) return real(input, init); \
    const body = url.includes('/api/tags') ? { models: [{ name: 'e2e-model' }] } : { message: { role: 'assistant', content: '{}' } }; \
    return Promise.resolve(new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })); }; return true; })()";

/// Visible lines of the Vampire-Villager card that still contain Turkish
/// letters (player names excluded), joined with " | ".
const TURKISH_IN_VV: &str = r#"(() => { const c = document.getElementById('vampire-card'); if (!c || c.classList.contains('hidden')) return '';
  const names = new Set([...document.querySelectorAll('#vampire-players .vv-player-name, #vampire-players strong')].map(e => e.textContent.trim()));
  const lines = c.innerText.split('\n').map(l => l.trim()).filter(l => l && !names.has(l) && /[çğıöşüÇĞİÖŞÜ]/.test(l));
  return [...new Set(lines)].join(' | '); })()"#;

fn vampire(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b) = room_pair(ctx, (9621, 9622))?;
    a.eval(FAKE_OLLAMA)?;
    let phase = |p: &str| format!("document.getElementById('vampire-card')?.dataset.phase === {}", js(p));

    // The real flow: activity card → lobby panel → create / join.
    a.click("#card-act-vampire")?;
    a.wait("!document.getElementById('act-lobby-card').classList.contains('hidden')", 5, "lobby panel on A")?;
    a.click("#btn-create-new-lobby")?;
    a.wait(&format!("!document.getElementById('vampire-card').classList.contains('hidden') && {}", phase("lobby")), 10, "VV lobby on A")?;
    b.click("#card-act-vampire")?;
    b.wait("!!document.querySelector('#lobby-items-container .lobby-row .join-btn')", 20, "A's lobby listed on B")?;
    b.click("#lobby-items-container .lobby-row .join-btn")?;
    if let Err(e) = a.wait("(document.getElementById('vampire-start')?.textContent || '').includes('2/4')", 20, "B in A's lobby") {
        let dump = "JSON.stringify({ start: document.getElementById('vampire-start')?.textContent, players: document.getElementById('vampire-players')?.innerText.slice(0, 200), card: !document.getElementById('vampire-card').classList.contains('hidden'), phase: document.getElementById('vampire-card').dataset.phase, actions: document.getElementById('vampire-actions')?.innerText.slice(0, 120), lobbyPanel: !document.getElementById('act-lobby-card').classList.contains('hidden') })";
        let (da, db) = (a.eval(dump).unwrap_or_default(), b.eval(dump).unwrap_or_default());
        bail!("{e:#}
    A: {da}
    B: {db}");
    }
    for n in 3..=4 {
        a.click("#vv-bot-add-pill")?;
        a.wait(&format!("(document.getElementById('vampire-start')?.textContent || '').includes('{n}/4')"), 10, &format!("{n} players"))?;
    }
    a.wait("!document.getElementById('vampire-start').disabled", 5, "start enabled")?;
    // English UI: nothing Turkish left on the card (1.x never translated it).
    for (stage, p) in [("lobby host", &mut a), ("lobby guest", &mut b)] {
        let leak = p.eval(TURKISH_IN_VV)?;
        ensure!(!cdp::truthy(&leak), "Turkish text in the {stage} view: {leak}");
    }
    a.click("#vampire-start")?;
    for p in [&mut a, &mut b] {
        p.wait(&phase("night"), 15, "night phase")?;
        let role = match p.wait("!document.getElementById('vv-role-reveal').classList.contains('hidden') && document.getElementById('vv-reveal-title').textContent.trim()", 10, "role reveal") {
            Ok(r) => r,
            Err(e) => {
                let d = p.eval("JSON.stringify({ role: document.getElementById('vampire-card').dataset.role, revealHidden: document.getElementById('vv-role-reveal').classList.contains('hidden'), title: document.getElementById('vv-reveal-title').textContent, roleBox: document.getElementById('vampire-role').innerText.slice(0, 160), players: document.getElementById('vampire-players').innerText.slice(0, 200) })").unwrap_or_default();
                bail!("{e:#}
    {d}");
            }
        };
        eprintln!("    [{}] role: {role}", p.name);
        p.eval("document.getElementById('vv-reveal-close')?.click(), true")?;
        sleep(300);
        let leak = p.eval(TURKISH_IN_VV)?;
        ensure!(!cdp::truthy(&leak), "Turkish text in {}'s night view: {leak}", p.name);
    }

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ----------------------------------------------------------------- panels

fn shortcut_key(id: &str) -> String {
    format!("document.querySelector('.shortcut-row[data-shortcut-id=\"{id}\"] .shortcut-key')")
}

const CTRL_SHIFT_K: &str = "window.dispatchEvent(new KeyboardEvent('keydown', { code: 'KeyK', key: 'K', ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true })), true";

/// Visible box: rendered, non-zero size, inside the viewport.
fn visible_box(sel_expr: &str) -> String {
    format!(
        "(e => {{ if (!e) return false; const cs = getComputedStyle(e), r = e.getBoundingClientRect(); return cs.display !== 'none' && cs.visibility !== 'hidden' && r.width > 0 && r.height > 0 && r.right <= innerWidth + 1 && r.bottom <= innerHeight + 1 && r.left >= -1; }})({sel_expr})"
    )
}

fn panels(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("Panels Tester", 9631)?;
    a.login()?;

    // Shortcuts: rebind, conflict rejected, reset.
    a.click("#rail-settings")?;
    a.wait("!document.getElementById('settings-modal').classList.contains('hidden')", 5, "settings open")?;
    a.click("[data-settings-panel=\"shortcuts\"]")?;
    a.wait("document.querySelector('[data-settings-content=\"shortcuts\"]')?.classList.contains('active') && document.querySelectorAll('#user-shortcuts-list .shortcut-row').length >= 5", 5, "shortcut rows")?;
    a.eval(&format!("{}.click(), true", shortcut_key("mic")))?;
    a.wait(&format!("{}.classList.contains('listening')", shortcut_key("mic")), 3, "listening for keys")?;
    a.eval(CTRL_SHIFT_K)?;
    a.wait(&format!("{}.textContent.trim() === 'Ctrl + Shift + K'", shortcut_key("mic")), 3, "mic rebound")?;
    let stored = a.eval("JSON.parse(localStorage.getItem('teamsync_shortcut_bindings') || '{}').mic || null")?;
    ensure!(stored == serde_json::json!({ "code": "KeyK", "ctrl": true, "alt": false, "shift": true }), "stored mic binding {stored}");
    let deafen_before = a.eval(&format!("{}.textContent.trim()", shortcut_key("deafen")))?;
    a.eval(&format!("{}.click(), true", shortcut_key("deafen")))?;
    a.eval(CTRL_SHIFT_K)?;
    sleep(300);
    let clash = a.eval(&format!("{}.textContent.trim() + '|' + (JSON.parse(localStorage.getItem('teamsync_shortcut_bindings') || '{{}}').deafen ? 'stored' : 'none')", shortcut_key("deafen")))?;
    ensure!(clash == format!("{}|none", deafen_before.as_str().unwrap_or("")), "conflicting binding was accepted: {clash}");
    a.click("#user-shortcuts-reset-all")?;
    a.wait("!JSON.parse(localStorage.getItem('teamsync_shortcut_bindings') || '{}').mic", 3, "bindings reset")?;

    // Media library: import a GIF; it is listed and stored in IndexedDB.
    a.click("[data-settings-panel=\"media\"]")?;
    a.wait("document.querySelector('[data-settings-content=\"media\"]')?.classList.contains('active')", 5, "media panel")?;
    a.eval(
        "(() => { const bytes = Uint8Array.from(atob('R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw=='), c => c.charCodeAt(0)); \
         const dt = new DataTransfer(); dt.items.add(new File([bytes], 'spark.gif', { type: 'image/gif', lastModified: 1770000000000 })); \
         const i = document.getElementById('settings-media-input'); i.files = dt.files; i.dispatchEvent(new Event('change', { bubbles: true })); return true; })()",
    )?;
    a.wait("document.querySelectorAll('#settings-media-grid .media-library-card').length === 1", 10, "library card")?;
    let name = a.text("#settings-media-grid .media-library-card .media-library-info strong")?;
    ensure!(name.contains("spark"), "card name {name:?}");
    let stored = a.eval(
        "new Promise(res => { const r = indexedDB.open('teamsync-media-library'); r.onsuccess = () => { const c = r.result.transaction('items').objectStore('items').count(); c.onsuccess = () => res(c.result); c.onerror = () => res(-1); }; r.onerror = () => res(-1); })",
    )?;
    ensure!(stored == 1, "IndexedDB items: {stored}");
    a.click("#settings-v2-close")?;

    // Focus mode: the room sidebar and the bottom bar stay; minimizing keeps
    // the floating controls on screen (narrow window).
    create_room(&mut a)?;
    // The call's side panel (people + chat) opens from the toolbar.
    a.click("#btn-call-chat")?;
    a.wait(&visible_box("document.querySelector('.sidebar')"), 5, "side panel open")?;
    a.click("#wb-btn")?;
    a.wait("document.querySelector('.main').classList.contains('focus-mode') && !!document.querySelector('#wb-card.focused, .vcard.focused')", 5, "whiteboard focused")?;
    for (label, sel) in [("sidebar", "document.querySelector('.sidebar')"), ("chat input", "document.getElementById('cinput')"), ("bottom bar", "document.querySelector('.bar')")] {
        if a.eval(&visible_box(sel))? != Value::Bool(true) {
            let d = a.eval(&format!("(e => {{ if (!e) return 'missing'; const cs = getComputedStyle(e), r = e.getBoundingClientRect(); return JSON.stringify({{ display: cs.display, visibility: cs.visibility, x: r.left, y: r.top, w: r.width, h: r.height, vw: innerWidth, vh: innerHeight }}); }})({sel})"))?;
            bail!("{label} hidden in focus mode: {d}");
        }
    }
    a.cdp.call("Emulation.setDeviceMetricsOverride", serde_json::json!({ "width": 342, "height": 720, "deviceScaleFactor": 1, "mobile": false }))?;
    sleep(300);
    a.click("#focus-exit-btn")?;
    a.wait("document.getElementById('wb-card').classList.contains('focus-minimized')", 5, "focus minimized")?;
    for id in ["mic", "deaf", "share", "leave"] {
        a.wait(&visible_box(&format!("document.getElementById('{id}')")), 3, &format!("#{id} on screen at 342 px"))?;
    }
    a.wait(&visible_box("document.getElementById('focus-controls')"), 3, "floating focus controls")?;
    a.cdp.call("Emulation.clearDeviceMetricsOverride", serde_json::json!({}))?;

    report_noise(&a);
    a.assert_clean()
}

// -------------------------------------------------------------- i18n-scan

/// Visible text lines with Turkish letters, outside user content (names,
/// messages, `data-i18n-ignore` subtrees that hold user data are skipped by
/// class), as a JSON array.
const TURKISH_LINES: &str = r#"(() => {
  const skip = '.friend-name, .dmx-msg, .chat-msg, #msgs, .msg, .dm-msg, .u-lobby-player, #vampire-players, .lobby-row, .user-name, .vcard-name, .ptile-name, #room-title, #my-name, .language-option, #nc-language, .srv-member, .ss-name, #ss-name, script, style';
  const out = new Set();
  const walk = el => {
    if (el.matches && el.matches(skip)) return;
    const cs = el.nodeType === 1 ? getComputedStyle(el) : null;
    if (cs && (cs.display === 'none' || cs.visibility === 'hidden')) return;
    for (const n of el.childNodes) {
      if (n.nodeType === 3) { const t = n.textContent.trim(); if (t && /[çğıöşüÇĞİÖŞÜ]/.test(t)) out.add(t.slice(0, 160)); }
      else if (n.nodeType === 1) walk(n);
    }
    if (el.nodeType === 1) for (const a of ['placeholder', 'title', 'aria-label']) { const v = el.getAttribute(a); if (v && /[çğıöşüÇĞİÖŞÜ]/.test(v)) out.add('@' + a + ': ' + v.slice(0, 160)); }
  };
  walk(document.body);
  return JSON.stringify([...out]);
})()"#;

fn collect(p: &mut Peer, stage: &str, all: &mut std::collections::BTreeMap<String, String>) -> Result<()> {
    sleep(400);
    let v = p.eval(TURKISH_LINES)?;
    let lines: Vec<String> = serde_json::from_str(v.as_str().unwrap_or("[]")).unwrap_or_default();
    for l in lines {
        all.entry(l).or_insert_with(|| stage.to_string());
    }
    Ok(())
}

fn i18n_scan(ctx: &Ctx) -> Result<()> {
    let mut a = ctx.peer("Scan Tester", 9641)?;
    a.login()?;
    a.wait("document.documentElement.lang === 'en'", 5, "English UI")?;
    let mut all = std::collections::BTreeMap::new();
    for (rail, view) in [("rail-brand", "friends"), ("rail-calls", "calls")] {
        a.click(&format!("#{rail}"))?;
        collect(&mut a, view, &mut all)?;
    }
    a.click("#rail-settings")?;
    for p in ["general", "voice", "media", "profile", "activity", "account", "shortcuts"] {
        a.eval(&format!("document.querySelector('[data-settings-panel=\"{p}\"]')?.click(), true"))?;
        collect(&mut a, &format!("settings/{p}"), &mut all)?;
    }
    a.click("#settings-v2-close")?;
    a.click("#rail-meet")?;
    collect(&mut a, "meeting menu", &mut all)?;
    a.click("#rail-meet")?;
    create_server(&mut a, "Scan Server")?;
    collect(&mut a, "server view", &mut all)?;
    a.click("#ss-header")?;
    collect(&mut a, "server menu", &mut all)?;
    a.click(".srv-menu-pop [data-srv-menu=settings]")?;
    let tabs: Vec<String> = serde_json::from_value(a.eval("[...document.querySelectorAll('.srv-settings [data-tab]')].map(t => t.dataset.tab)")?).unwrap_or_default();
    for t in tabs {
        a.eval(&format!("document.querySelector('.srv-settings [data-tab=\"{t}\"]')?.click(), true"))?;
        collect(&mut a, &format!("server settings/{t}"), &mut all)?;
    }
    a.eval("document.querySelector('.srv-settings [data-set-close]')?.click(), true")?;
    create_room(&mut a)?;
    collect(&mut a, "room", &mut all)?;
    a.click("#act-btn")?;
    collect(&mut a, "activities list", &mut all)?;
    for act in ["poll", "wheel", "lvs", "uno", "wt", "namecity", "vampire"] {
        a.eval("document.getElementById('act-close')?.click(), true")?;
        a.click(&format!("#act-{act}"))?;
        collect(&mut a, &format!("activity/{act}"), &mut all)?;
    }
    a.click("#card-act-uno")?;
    collect(&mut a, "lobby list", &mut all)?;
    eprintln!("    {} Turkish lines in the English UI", all.len());
    for (l, stage) in &all {
        eprintln!("      [{stage}] {l}");
    }
    ensure!(all.is_empty(), "{} untranslated lines (listed above)", all.len());
    a.assert_clean()
}
