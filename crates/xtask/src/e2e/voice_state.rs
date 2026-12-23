//! Mikrofon durumları: sustur, sağırlaştır, kurucu susturması, Bas-Konuş.
//! Her adımda üç şeye bakılır: kendi düğmesi, giden ses parçası ve karşı
//! tarafa gerçekten ses enerjisi gidip gitmediği.

use super::{cdp::Peer, inbound_bytes, js, report_noise, room_pair, sleep, Ctx, PC_CONNECTED};
use anyhow::{ensure, Result};

/// Mikrofon parçası (ilk ses göndericisi) açık mı, düğme kapalı görünüyor mu?
const SELF_STATE: &str = "(() => { const pc = (window.__e2ePcs || []).find(p => p.connectionState !== 'closed'); \
    const t = pc?.getSenders().find(s => s.track?.kind === 'audio')?.track; \
    return { track: t ? t.enabled : null, off: document.getElementById('mic').classList.contains('off'), \
    deaf: document.getElementById('deaf').classList.contains('off'), ptt: !document.getElementById('ptt').classList.contains('hidden') }; })()";

pub(super) const LIVE_MIC: &str = "(window.__e2eStreams || []).some(s => s.getAudioTracks().some(t => t.readyState === 'live'))";
const IN_ROOM: &str = "!document.getElementById('app').classList.contains('hidden')";
pub(super) const OUT_OF_ROOM: &str = "document.getElementById('app').classList.contains('hidden')";
pub(super) const DC_OPEN: &str = "document.querySelectorAll('#users > *').length >= 2";

fn expect_mic(p: &mut Peer, open: bool, step: &str) -> Result<()> {
    sleep(250);
    let s = p.eval(SELF_STATE)?;
    ensure!(s["track"] == open && s["off"] == !open, "{step}: beklenen mikrofon {open}, görülen {s}");
    eprintln!("    ok {step}");
    Ok(())
}

/// Karşı tarafın gördüğü durum noktası.
fn expect_seen(p: &mut Peer, class: Option<&str>, step: &str) -> Result<()> {
    let dot = "document.querySelector('#users [data-uid]:not([data-uid=\"self\"]) .st')?.classList";
    let expr = match class {
        Some(c) => format!("{dot}?.contains({})", js(c)),
        None => format!("(c => !!c && !c.contains('muted') && !c.contains('deaf'))({dot})"),
    };
    p.wait(&expr, 8, step).map(|_| ())
}

/// `ms` boyunca gelen ses enerjisi.
fn heard(p: &mut Peer, ms: u64) -> Result<f64> {
    let energy = "(async () => { let e = 0; for (const pc of window.__e2ePcs || []) { if (pc.connectionState === 'closed') continue; \
        (await pc.getStats()).forEach(r => { if (r.type === 'inbound-rtp' && r.kind === 'audio') e += r.totalAudioEnergy || 0; }); } return e; })()";
    let before = p.eval(energy)?.as_f64().unwrap_or(0.0);
    sleep(ms);
    Ok(p.eval(energy)?.as_f64().unwrap_or(0.0) - before)
}

pub(super) fn expect_sound(listener: &mut Peer, audible: bool, step: &str) -> Result<()> {
    sleep(900); // yoldaki paketler ve titreşim tamponu boşalsın
    let mut e = heard(listener, 2200)?;
    // Sahte mikrofonlar aynı bip sesini çalar: yankı engelleyici onu ara sıra
    // yankı sayıp kısar. Kapalı mikrofondan ise tam sıfır gelir.
    for _ in 0..4 {
        if !audible || e > 1e-4 {
            break;
        }
        e = heard(listener, 2200)?;
    }
    ensure!(if audible { e > 1e-4 } else { e < 1e-9 }, "{step}: karşıya giden ses enerjisi {e:.6}, beklenen {}", if audible { "ses" } else { "sessizlik" });
    eprintln!("    ok {step} (enerji {e:.6})");
    Ok(())
}

fn founder_toggle_mute(a: &mut Peer) -> Result<()> {
    a.click("#founder-settings")?;
    a.wait("document.querySelectorAll('#founder-player-list button').length > 0", 5, "founder player list")?;
    // İlk düğme her zaman sustur / sesini aç.
    a.click("#founder-player-list button")?;
    a.click("#founder-settings-close")
}

fn set_ptt(p: &mut Peer, on: bool) -> Result<()> {
    p.click("#settings")?;
    p.eval(&format!("document.getElementById('settings-ptt').checked = {on}, true"))?;
    p.click("#settings-save")
}

pub(super) fn leave(p: &mut Peer) -> Result<()> {
    p.click("#leave")?;
    p.click("#leave-confirm")?;
    p.wait(OUT_OF_ROOM, 10, "left the room")?;
    p.wait(&format!("!({LIVE_MIC})"), 5, "microphone released after leaving")?;
    ensure!(p.eval("document.getElementById('btn-join').disabled")? == false, "Katıl düğmesi çıkıştan sonra kilitli kaldı");
    Ok(())
}

pub(super) fn join(p: &mut Peer, room: &str) -> Result<()> {
    p.set_value("#join-id", room)?;
    p.click("#btn-join")?;
    p.wait(IN_ROOM, 30, "joined again")?;
    p.wait(PC_CONNECTED_NOW, 60, "ICE connected again")?;
    p.wait(DC_OPEN, 15, "sees the other peer")?;
    Ok(())
}

/// Çıkışta kapanan eski bağlantılar sayılmaz.
pub(super) const PC_CONNECTED_NOW: &str = "(window.__e2ePcs || []).some(pc => pc.connectionState !== 'closed' && ['connected', 'completed'].includes(pc.iceConnectionState))";

pub fn mic_states(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b) = room_pair(ctx, (9701, 9702))?;
    let room = a.text("#display-server-id")?;
    a.wait(PC_CONNECTED, 5, "A connected")?;
    for p in [&mut a, &mut b] {
        p.wait(DC_OPEN, 15, "sees the other peer")?;
    }
    sleep(2500);
    ensure!(inbound_bytes(&mut a, "audio")? > 0, "A, B'yi hiç duymuyor");
    expect_mic(&mut b, true, "başlangıç: konuşuyor")?;
    expect_sound(&mut a, true, "başlangıç: ses gidiyor")?;

    b.click("#mic")?;
    expect_mic(&mut b, false, "susturuldu")?;
    expect_seen(&mut a, Some("muted"), "A, B'yi susturulmuş görür")?;
    expect_sound(&mut a, false, "susturulmuşken sessizlik")?;
    b.click("#mic")?;
    expect_mic(&mut b, true, "susturma kalktı")?;
    expect_seen(&mut a, None, "A, B'yi konuşur görür")?;

    b.click("#deaf")?;
    expect_mic(&mut b, false, "sağır: mikrofon da kapalı")?;
    expect_seen(&mut a, Some("deaf"), "A, B'yi sağır görür")?;
    b.click("#deaf")?;
    expect_mic(&mut b, true, "sağırlık kalktı")?;
    expect_sound(&mut a, true, "sağırlık kalkınca ses gidiyor")?;

    b.click("#mic")?;
    b.click("#deaf")?;
    b.click("#deaf")?;
    expect_mic(&mut b, false, "sustur, sağır, aç: susturulmuş kalır")?;
    b.click("#mic")?;
    expect_mic(&mut b, true, "yeniden konuşuyor")?;

    // Kurucu susturması: kendi açamaz, 3 sn'lik hello geri almaz.
    founder_toggle_mute(&mut a)?;
    b.wait("document.getElementById('mic').classList.contains('off')", 8, "founder mute reaches B")?;
    b.click("#mic")?;
    expect_mic(&mut b, false, "kurucu susturması: kendi açamaz")?;
    sleep(4000);
    expect_mic(&mut b, false, "kurucu susturması sürüyor")?;

    // Susturma sağırken kalkarsa mikrofon açılmaz.
    b.click("#deaf")?;
    founder_toggle_mute(&mut a)?;
    sleep(1500);
    expect_mic(&mut b, false, "sağırken susturma kalktı: hâlâ kapalı")?;
    expect_sound(&mut a, false, "sağırken ses gitmez")?;
    b.click("#deaf")?;
    expect_mic(&mut b, true, "sağırlık kalkınca kendi tercihi döner")?;

    // Bas-Konuş: tuş basılmadan ses gitmez; mikrofon düğmesi modu bırakır.
    set_ptt(&mut b, true)?;
    expect_mic(&mut b, false, "Bas-Konuş: tuş basılı değil")?;
    b.click("#deaf")?;
    b.click("#deaf")?;
    expect_mic(&mut b, false, "Bas-Konuş: sağırlık kalkınca da kapalı")?;
    expect_sound(&mut a, false, "Bas-Konuş: tuşsuz ses gitmez")?;
    b.click("#mic")?;
    expect_mic(&mut b, true, "mikrofon düğmesi Bas-Konuş'u bırakır")?;
    ensure!(b.eval(SELF_STATE)?["ptt"] == false, "Bas-Konuş düğmesi görünür kaldı");
    set_ptt(&mut b, false)?;

    // Susturulmuşken çık-gir: kurucunun susturması yeniden gelir.
    founder_toggle_mute(&mut a)?;
    b.wait("document.getElementById('mic').classList.contains('off')", 8, "founder mute reaches B again")?;
    leave(&mut b)?;
    sleep(1500);
    join(&mut b, &room)?;
    b.wait("document.getElementById('mic').classList.contains('off')", 12, "founder mute returns after rejoining")?;
    expect_mic(&mut b, false, "yeniden katılış: susturma sürüyor")?;
    founder_toggle_mute(&mut a)?;
    b.wait("!document.getElementById('mic').classList.contains('off')", 8, "founder unmute")?;
    expect_sound(&mut a, true, "yeniden katılış: ses gidiyor")?;

    // Hemen çıkılsa da "Katıl" düğmesi kilitli kalmaz (leave bunu denetler).
    leave(&mut b)?;

    // Aramadan sonra Ayarlar'daki mikrofon testi mikrofonu gerçekten açar ve bırakır.
    b.click("#user-mic-test")?;
    b.wait(LIVE_MIC, 8, "microphone test opens the microphone")?;
    b.click("#user-mic-test")?;
    b.wait(&format!("!({LIVE_MIC})"), 5, "microphone test releases it")?;
    join(&mut b, &room)?;
    expect_mic(&mut b, true, "mikrofon testinden sonra katılış")?;
    sleep(3000);
    expect_sound(&mut a, true, "mikrofon testinden sonra ses gidiyor")?;

    // Yarıda kesilen oda açılışı mikrofonu açık bırakmaz, odayı geri açmaz.
    leave(&mut b)?;
    b.set_value("#join-id", "ts-yarim-kalan-oda")?;
    let shown = b.eval(
        "(async () => { document.getElementById('btn-join').click(); const m = document.getElementById('room-operation-modal'); \
         for (let i = 0; i < 50 && m.classList.contains('hidden'); i++) await new Promise(r => setTimeout(r, 5)); \
         const shown = !m.classList.contains('hidden'); document.getElementById('room-operation-cancel').click(); return shown; })()",
    )?;
    ensure!(shown == true, "katılma penceresi açılmadı");
    sleep(3500);
    ensure!(b.eval(OUT_OF_ROOM)? == true, "iptal edilen katılma odayı açtı");
    ensure!(b.eval(LIVE_MIC)? == false, "iptal edilen katılma mikrofonu açık bıraktı");

    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}
