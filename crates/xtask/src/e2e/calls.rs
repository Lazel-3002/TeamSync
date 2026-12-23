//! Birebir aramalar ve denetim isteği: iki gerçek uygulama, gerçek ses.

use super::voice_state::{expect_sound, join, leave, DC_OPEN, LIVE_MIC, OUT_OF_ROOM, PC_CONNECTED_NOW};
use super::{cdp::Peer, create_room, friend_row, js, make_friends, report_noise, sleep, Ctx};
use anyhow::{ensure, Result};
use serde_json::Value;
use std::time::Instant;

/// İçinde bulunulan oda; oda dışında boş.
const ROOM: &str = "(document.getElementById('app').classList.contains('hidden') ? '' : (document.getElementById('display-server-id')?.textContent || '').trim())";
/// Açık (kapanma canlandırmasında olmayan) zil kartları.
const CARDS: &str = "document.querySelectorAll('.dc-ring.show').length";
/// "Aranıyor…" sahnesi ekranda (biri katılınca içeriği durur, CSS ile gizlenir).
const RINGING_STAGE: &str = "!!document.querySelector('#call-stage .call-stage-av.is-ringing')?.offsetParent";

/// Bildirim balonları 3 sn'de silinir: hepsi `__e2eToasts` içinde birikir.
const RECORD_TOASTS: &str = "(() => { if (window.__e2eToasts) return true; window.__e2eToasts = []; \
    new MutationObserver(ms => ms.forEach(m => m.addedNodes.forEach(n => window.__e2eToasts.push(n.textContent)))) \
    .observe(document.getElementById('toast-container'), { childList: true, subtree: true }); return true; })()";

/// Uygulamanın o anki dilindeki metin; `{ad}` alanlarından öncesi döner.
fn tr(ctx: &Ctx, p: &mut Peer, key: &str) -> Result<String> {
    let lang = p.eval("document.documentElement.lang")?.as_str().unwrap_or("en").to_string();
    let read = |f: &str| -> Result<Value> { Ok(serde_json::from_str(&std::fs::read_to_string(ctx.root.join("resources/localization").join(f))?)?) };
    let extra = read("extra-strings.json")?;
    let catalog = read(&format!("catalogs/{lang}.json"))?;
    let text = [&extra[&lang][key], &catalog["structured"][key], &catalog["legacy"][key], &extra["en"][key]].into_iter().find_map(|v| v.as_str());
    Ok(text.unwrap_or(key).to_string())
}

fn clear_toasts(p: &mut Peer) -> Result<()> {
    p.eval("window.__e2eToasts.length = 0, true").map(|_| ())
}

/// `key` metinli balon çıktı mı? `{name}` gibi alanlar her değere uyar.
fn expect_toast(ctx: &Ctx, p: &mut Peer, key: &str) -> Result<()> {
    let text = tr(ctx, p, key)?;
    let parts: Vec<String> = text.split('{').enumerate().map(|(i, s)| if i == 0 { s } else { s.split_once('}').map_or("", |x| x.1) }.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let expr = format!("window.__e2eToasts.some(t => {}.every(x => t.includes(x)))", serde_json::to_string(&parts)?);
    let r = p.wait(&expr, 8, &format!("toast {key} ({text})"));
    if r.is_err() {
        let seen = p.eval("window.__e2eToasts")?;
        eprintln!("    [{}] balonlar: {seen}", p.name);
    }
    r.map(|_| ())
}

fn friends(ctx: &Ctx, ports: (u16, u16)) -> Result<(Peer, Peer, String, String)> {
    let mut a = ctx.peer("Arayan A", ports.0)?;
    let mut b = ctx.peer("Aranan B", ports.1)?;
    let (fa, fb) = make_friends(&mut a, &mut b)?;
    a.wait(&friend_row(&fb, "[data-online=\"1\"]"), 40, "B online on A")?;
    b.wait(&friend_row(&fa, "[data-online=\"1\"]"), 40, "A online on B")?;
    for p in [&mut a, &mut b] {
        p.eval(RECORD_TOASTS)?;
    }
    Ok((a, b, fa, fb))
}

fn open_dm(p: &mut Peer, fid: &str) -> Result<()> {
    p.click(&format!("#friends-list .friend-item[data-fid=\"{fid}\"] [data-act=dm]"))?;
    p.wait("!!document.getElementById('dmh-voice-call')?.offsetParent", 5, "call button in the DM header").map(|_| ())
}

fn room_of(p: &mut Peer) -> Result<String> {
    Ok(p.eval(ROOM)?.as_str().unwrap_or("").to_string())
}

/// DM başlığından arar; karşıda tek kart çalana kadar bekler. Oda kimliğini döndürür.
fn ring(from: &mut Peer, to: &mut Peer, to_fid: &str) -> Result<String> {
    open_dm(from, to_fid)?;
    let t0 = Instant::now();
    from.click("#dmh-voice-call")?;
    let room = from.wait(ROOM, 20, "call room open")?.as_str().unwrap_or("").to_string();
    ensure!(room.starts_with("dc-"), "arama odası dc- ile başlamalı: {room}");
    from.wait(RINGING_STAGE, 5, "\"Calling…\" stage")?;
    to.wait(&format!("{CARDS} === 1"), 20, "incoming call card")?;
    eprintln!("    çalıyor ({} ms)", t0.elapsed().as_millis());
    let card = to.text(".dc-ring.show strong")?;
    ensure!(card.contains(&from.name), "kartta arayanın adı yok: {card:?}");
    Ok(room)
}

/// Karta basılır; kart tıklamayla aynı anda kapanmalıdır (ağ beklenmez).
fn answer(p: &mut Peer, what: &str) -> Result<()> {
    let left = p.eval(&format!("(document.querySelector('.dc-ring.show [data-dc=\"{what}\"]').click(), {CARDS})"))?;
    ensure!(left == 0, "{what}: kart tıklamadan sonra açık kaldı ({left})");
    Ok(())
}

/// İkisi de `room` içinde, ICE bağlı, ses iki yönde duyuluyor.
fn both_talk(a: &mut Peer, b: &mut Peer, room: &str) -> Result<()> {
    let t0 = Instant::now();
    for p in [&mut *a, &mut *b] {
        p.wait(&format!("{ROOM} === {}", js(room)), 30, "in the call room")?;
        p.wait(PC_CONNECTED_NOW, 60, "ICE connected")?;
    }
    eprintln!("    bağlandı ({} ms)", t0.elapsed().as_millis());
    expect_sound(b, true, &format!("{} → {}", a.name, b.name))?;
    expect_sound(a, true, &format!("{} → {}", b.name, a.name))
}

/// `who` kapatır; `other` kendiliğinden aramadan çıkar, mikrofonlar bırakılır.
fn hang_up(who: &mut Peer, other: &mut Peer) -> Result<()> {
    let t0 = Instant::now();
    leave(who)?;
    other.wait(OUT_OF_ROOM, 6, "the call ends on the other side")?;
    eprintln!("    {} kapattı, {} {} ms içinde çıktı", who.name, other.name, t0.elapsed().as_millis());
    other.wait(&format!("!({LIVE_MIC})"), 5, "microphone released on the other side").map(|_| ())
}

fn log_of(p: &mut Peer, fid: &str) -> Result<Vec<Value>> {
    let v = p.eval(&format!("JSON.parse(localStorage.getItem({}) || '[]')", js(&format!("teamsync_call_log_{fid}"))))?;
    Ok(v.as_array().cloned().unwrap_or_default())
}

/// `room` aramasının tek kaydı vardır ve beklenen gibidir.
fn expect_log(p: &mut Peer, me: &str, room: &str, dir: &str, answered: Option<bool>, other: &str) -> Result<()> {
    sleep(1200); // kayıt oda kapandıktan sonra yazılır
    let all = log_of(p, me)?;
    let of_room: Vec<&Value> = all.iter().filter(|e| e["roomId"] == room).collect();
    ensure!(of_room.len() == 1, "[{}] {room} için {} kayıt: {all:?}", p.name, of_room.len());
    let e = of_room[0];
    ensure!(e["kind"] == "direct" && e["dir"] == dir && e["answered"].as_bool() == answered, "[{}] kayıt: beklenen {dir}/{answered:?}, görülen {e}", p.name);
    let people = e["peers"].as_array().map(Vec::len).unwrap_or(0);
    ensure!(people == 1 && e["peers"][0]["fid"] == other, "[{}] kayıtta yalnız {other} olmalı: {e}", p.name);
    if answered == Some(true) {
        ensure!(e["connectedAt"].as_f64() > e["start"].as_f64() && e["end"].as_f64() > e["connectedAt"].as_f64(), "[{}] süreler tutarsız: {e}", p.name);
    }
    eprintln!("    ok [{}] kayıt {dir}, cevaplandı {answered:?}", p.name);
    Ok(())
}

fn finish(mut a: Peer, mut b: Peer) -> Result<()> {
    report_noise(&a);
    report_noise(&b);
    a.assert_clean()?;
    b.assert_clean()
}

// ------------------------------------------------------------- birebir arama

pub fn direct_call(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b, fa, fb) = friends(ctx, (9561, 9562))?;
    let room = ring(&mut a, &mut b, &fb)?;
    ensure!(room_of(&mut b)?.is_empty(), "B kabul etmeden odaya girdi");
    answer(&mut b, "accept")?;
    both_talk(&mut a, &mut b, &room)?;
    a.wait("document.querySelector('#view-call .main').classList.contains('stage-duo')", 10, "two-person stage")?;
    ensure!(a.eval(RINGING_STAGE)? == false, "A hâlâ \"aranıyor\" gösteriyor");
    ensure!(b.eval(CARDS)? == 0, "B'de kart kaldı");

    hang_up(&mut a, &mut b)?;
    expect_log(&mut a, &fa, &room, "out", Some(true), &fb)?;
    expect_log(&mut b, &fb, &room, "in", Some(true), &fa)?;
    expect_toast(ctx, &mut b, "call.ended")?;
    finish(a, b)
}

// ------------------------------------------------------------- ret ve vazgeçme

pub fn decline_cancel(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b, fa, fb) = friends(ctx, (9563, 9564))?;

    // B reddeder.
    let room = ring(&mut a, &mut b, &fb)?;
    clear_toasts(&mut a)?;
    let t0 = Instant::now();
    answer(&mut b, "decline")?;
    a.wait(OUT_OF_ROOM, 8, "A leaves after the decline")?;
    eprintln!("    ret: A {} ms içinde çıktı", t0.elapsed().as_millis());
    expect_toast(ctx, &mut a, "call.declined")?;
    a.wait(&format!("!({LIVE_MIC})"), 5, "A's microphone released")?;
    expect_log(&mut b, &fb, &room, "declined", None, &fa)?;
    expect_log(&mut a, &fa, &room, "out", Some(false), &fb)?;

    // A çalarken vazgeçer: ret'ten sonra arama yine çalar.
    let room = ring(&mut a, &mut b, &fb)?;
    let t0 = Instant::now();
    a.click("#leave")?;
    a.click("#leave-confirm")?;
    b.wait(&format!("{CARDS} === 0"), 5, "B's card closes when A gives up")?;
    eprintln!("    vazgeçme: B'nin kartı {} ms içinde kapandı", t0.elapsed().as_millis());
    a.wait(OUT_OF_ROOM, 5, "A left")?;
    a.wait(&format!("!({LIVE_MIC})"), 5, "A's microphone released")?;
    expect_log(&mut b, &fb, &room, "missed", None, &fa)?;
    expect_log(&mut a, &fa, &room, "out", Some(false), &fb)?;

    // Vazgeçmeden sonra da çalar ve bağlanır; bu kez aranan kapatır.
    let room = ring(&mut a, &mut b, &fb)?;
    answer(&mut b, "accept")?;
    both_talk(&mut a, &mut b, &room)?;
    hang_up(&mut b, &mut a)?;
    expect_log(&mut b, &fb, &room, "in", Some(true), &fa)?;
    expect_log(&mut a, &fa, &room, "out", Some(true), &fb)?;
    finish(a, b)
}

// ------------------------------------------------------------- çapraz arama

/// İkisi de aynı odada; en geç `secs` sn'de. Oda kimliğini döndürür.
fn meet_in_one_room(a: &mut Peer, b: &mut Peer, secs: u64) -> Result<String> {
    let t0 = Instant::now();
    let mut same = None;
    loop {
        let (ra, rb) = (room_of(a)?, room_of(b)?);
        if !ra.is_empty() && ra == rb && same.is_none() {
            same = Some(t0.elapsed().as_millis());
        }
        if !ra.is_empty() && ra == rb && a.eval(PC_CONNECTED_NOW)? == true && b.eval(PC_CONNECTED_NOW)? == true {
            eprintln!("    tek oda {} ms, bağlantı {} ms", same.unwrap_or(0), t0.elapsed().as_millis());
            return Ok(ra);
        }
        ensure!(t0.elapsed().as_secs() < secs, "{secs} sn'de tek odada buluşmadılar: A={ra:?} (kart {}), B={rb:?} (kart {})", a.eval(CARDS)?, b.eval(CARDS)?);
        sleep(300);
    }
}

pub fn crossed(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b, fa, fb) = friends(ctx, (9565, 9566))?;
    // Davetler farklı anlarda karşılaşsın: aynı anda, ötekinin odası açılırken, kart çıkmak üzereyken.
    for (round, delay) in [0, 400, 1200].into_iter().enumerate() {
        eprintln!("    — ikinci tık {delay} ms sonra");
        open_dm(&mut a, &fb)?;
        open_dm(&mut b, &fa)?;
        a.click("#dmh-voice-call")?;
        sleep(delay);
        b.click("#dmh-voice-call")?;
        let room = meet_in_one_room(&mut a, &mut b, 40)?;
        both_talk(&mut a, &mut b, &room)?;
        for p in [&mut a, &mut b] {
            ensure!(p.eval(CARDS)? == 0, "[{}] zil kartı kaldı", p.name);
            ensure!(p.eval(RINGING_STAGE)? == false, "[{}] hâlâ \"aranıyor\"", p.name);
        }
        ensure!(room_of(&mut a)? == room && room_of(&mut b)? == room, "biri sonradan odadan ayrıldı");
        hang_up(&mut a, &mut b)?;
        sleep(1200);
        for (p, me, other) in [(&mut a, &fa, &fb), (&mut b, &fb, &fa)] {
            let all = log_of(p, me)?;
            let calls: Vec<&Value> = all.iter().filter(|e| e["roomId"] == room.as_str()).collect();
            ensure!(calls.len() == 1 && calls[0]["answered"] == true && calls[0]["peers"][0]["fid"] == other.as_str(), "[{}] kayıt: {all:?}", p.name);
            // Terk edilen kendi odası ayrı bir "cevapsız arama" olarak yazılmaz.
            ensure!(all.len() == round + 1, "[{}] {} aramadan sonra {} kayıt: {all:?}", p.name, round + 1, all.len());
        }
        sleep(1500);
    }
    finish(a, b)
}

// ------------------------------------------------------------- denetim isteği

const SHOWN: fn(&str) -> String = |id| format!("!document.getElementById({}).classList.contains('hidden')", js(id));
/// Paylaşılan görüntünün türü: "monitor" ya da "window".
const SURFACE: &str = "[...document.querySelectorAll('video')].map(v => v.srcObject?.getVideoTracks?.()[0]?.getSettings?.().displaySurface).find(Boolean) || ''";
/// Açılan ekran yakalamaları: paylaşım bitince gerçekten kapandı mı?
const CAPTURE_ENDED: &str = "window.__e2eScreens.length > 0 && window.__e2eScreens.every(s => s.getTracks().every(t => t.readyState === 'ended'))";
const ASK: &str = ".vcard-ctrl-btn:not([disabled])";

fn start_share(p: &mut Peer) -> Result<()> {
    p.click("#share")?;
    p.wait(&format!("{} && !!document.querySelector('#sources > *')", SHOWN("share-modal")), 5, "share dialog")?;
    ensure!(p.eval("document.getElementById('share-audio').checked")? == false, "sistem sesi varsayılan olarak açık");
    p.click("#sources > *")?;
    p.wait("document.getElementById('share').classList.contains('off')", 15, "sharing").map(|_| ())
}

fn stop_share(p: &mut Peer) -> Result<()> {
    p.click("#share")?;
    p.wait("!document.getElementById('share').classList.contains('off')", 10, "stopped sharing")?;
    p.wait(CAPTURE_ENDED, 3, "the screen capture itself ends").map(|_| ())
}

/// İzleyici paylaşımı açar; "Denetle" düğmesi etkinleşir.
fn watch_share(p: &mut Peer) -> Result<()> {
    p.wait(&format!("!!document.querySelector({}) || (document.querySelector('.vcard .inactive-overlay button')?.click(), false)", js(ASK)), 30, "watching the shared screen").map(|_| ())
}

fn offer(ctx: &Ctx, a: &mut Peer) -> Result<()> {
    let label = tr(ctx, a, "Denetim Ver")?;
    a.click("#users [data-uid]:not([data-uid=\"self\"])")?;
    a.wait("!!document.getElementById('user-custom-context-menu')", 3, "user menu")?;
    let hit = a.eval(&format!(
        "(b => (b?.click(), !!b))([...document.querySelectorAll('#user-custom-context-menu button')].find(b => [{}, 'Denetim Ver'].some(x => b.textContent.includes(x))))",
        js(&label)
    ))?;
    ensure!(hit == true, "menüde \"{label}\" yok: {}", a.text("#user-custom-context-menu")?);
    Ok(())
}

/// `room_pair` gibi, ama A "ekran paylaş" deyince tek bir pencere paylaşır.
fn window_sharer_pair(ctx: &Ctx, ports: (u16, u16)) -> Result<(Peer, Peer)> {
    const ARGS: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";
    std::env::set_var(ARGS, "--use-fake-device-for-media-stream=display-media-type=window");
    let a = ctx.peer("Peer A", ports.0);
    std::env::remove_var(ARGS);
    let (mut a, mut b) = (a?, ctx.peer("Peer B", ports.1)?);
    a.login()?;
    b.login()?;
    let room = create_room(&mut a)?;
    join(&mut b, &room)?;
    for p in [&mut a, &mut b] {
        p.wait(PC_CONNECTED_NOW, 60, "ICE connected")?;
        p.wait(DC_OPEN, 15, "sees the other peer")?;
        p.eval(RECORD_TOASTS)?;
    }
    Ok((a, b))
}

pub fn screen_control(ctx: &Ctx) -> Result<()> {
    let (mut a, mut b) = window_sharer_pair(ctx, (9567, 9568))?;

    // A tek pencere paylaşır: istek kart açmadan reddedilir, teklif hiç gitmez.
    start_share(&mut a)?;
    watch_share(&mut b)?;
    ensure!(a.eval(SURFACE)? == "window", "A pencere paylaşmıyor: {}", a.eval(SURFACE)?);
    b.click(ASK)?;
    expect_toast(ctx, &mut b, "toast.controlReqFailedWindow")?;
    expect_toast(ctx, &mut a, "toast.controlReqWhileWindow")?;
    ensure!(a.eval(&SHOWN("ctrl-modal"))? == false, "pencere paylaşılırken istek kartı açıldı");
    offer(ctx, &mut a)?;
    expect_toast(ctx, &mut a, "toast.controlNeedsFullScreen")?;
    sleep(1500);
    ensure!(b.eval(&SHOWN("ctrl-offer-modal"))? == false, "pencere paylaşılırken teklif gitti");
    ensure!(a.eval(&SHOWN("ctrl-active-pill"))? == false && b.eval(&SHOWN("remote-modal"))? == false, "denetim başladı");
    eprintln!("    ok pencere: istek ve teklif engellendi");
    stop_share(&mut a)?;

    // B tüm ekranını paylaşır: istek → ret, istek → kabul, geri alma.
    start_share(&mut b)?;
    watch_share(&mut a)?;
    ensure!(b.eval(SURFACE)? == "monitor", "B tüm ekranı paylaşmıyor: {}", b.eval(SURFACE)?);
    a.click(ASK)?;
    b.wait(&SHOWN("ctrl-modal"), 8, "control request card")?;
    let text = b.text("#ctrl-text")?;
    ensure!(text.contains("Peer A"), "istek kartında ad yok: {text:?}");
    b.click("#ctrl-deny")?;
    expect_toast(ctx, &mut a, "toast.controlReqRejected")?;
    ensure!(b.eval(&SHOWN("ctrl-modal"))? == false && a.eval(&SHOWN("remote-modal"))? == false, "ret sonrası pencere açık");
    eprintln!("    ok tüm ekran: istek → ret");

    // Yalnız oturum açılıp kapatılır; uzak görüntüye tıklanmaz (gerçek fareyi oynatırdı).
    a.click(ASK)?;
    b.wait(&SHOWN("ctrl-modal"), 8, "second control request")?;
    b.click("#ctrl-accept")?;
    a.wait(&SHOWN("remote-modal"), 8, "remote window on A")?;
    ensure!(b.eval(&SHOWN("ctrl-active-pill"))? == true && b.eval(&SHOWN("ctrl-modal"))? == false, "B'de denetim rozeti yok");
    ensure!(a.text("#remote-name")?.contains("Peer B"), "uzak pencerede ad yok");
    b.click("#ctrl-pill-stop")?;
    a.wait(&format!("!({})", SHOWN("remote-modal")), 8, "remote window closes when B stops it")?;
    expect_toast(ctx, &mut a, "toast.remoteControlPermissionRemoved")?;
    ensure!(b.eval(&SHOWN("ctrl-active-pill"))? == false, "rozet açık kaldı");
    eprintln!("    ok tüm ekran: istek → kabul → geri alma");

    offer(ctx, &mut b)?;
    a.wait(&SHOWN("ctrl-offer-modal"), 8, "control offer card")?;
    a.click("#ctrl-offer-deny")?;
    expect_toast(ctx, &mut b, "toast.controlOfferRejected")?;
    eprintln!("    ok tüm ekran: teklif → ret");

    // İsteyen yanıt beklerken ayrılır: kart kapanır, kimseye denetim verilmez.
    a.click(ASK)?;
    b.wait(&SHOWN("ctrl-modal"), 8, "control request before A leaves")?;
    leave(&mut a)?;
    b.wait(&format!("!({})", SHOWN("ctrl-modal")), 10, "request card closes when A leaves")?;
    ensure!(b.eval(&SHOWN("ctrl-active-pill"))? == false, "ayrılan kişiye denetim verildi");
    eprintln!("    ok isteyen ayrılınca kart kapandı");
    stop_share(&mut b)?;
    finish(a, b)
}
