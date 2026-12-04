// Ekran paylaşımı + uzaktan kontrol isteği, GERÇEK düğmelerle ve gerçek
// ekran yakalamasıyla (sahte "isSharing = true" değil):
//   1) A "Ekran Paylaş" → kaynak seçer; B kartı açar ("Katıl").
//   2) B'de görüntü gerçekten oynar: boyut > 0, kareler artar, piksel boş/siyah değil.
//   3) Paylaşım sürerken ses iki yönde de akmaya devam eder.
//   4) B "Denetle" düğmesiyle kontrol ister; A bildirimde "Kabul"e basar; B
//      denetimi alır. (Gerçek fare/klavye olayı gönderilmez: test makinesinin
//      masaüstüne tıklamasın.)
//   5) A paylaşımı kapatır → denetim düşer; yeniden paylaşır → B görüntüyü
//      yeniden alır (yeniden paylaşımda ontrack tetiklenmez, zor yol).
const assert = require('assert');
const { spawnPeer, cleanupPeer, createRoom, joinRoom, waitForPeerConnected, evalJS, waitFor } = require('./lib/harness');

const sleep = ms => new Promise(r => setTimeout(r, ms));

function rtp(client, kind, dir = 'inbound-rtp') {
  return evalJS(client, `(async function() {
    const peer = Array.from(window.state.peers.values())[0];
    if (!peer || !peer.pc) return null;
    const stats = await peer.pc.getStats();
    let out = null;
    stats.forEach(r => { if (r.type === ${JSON.stringify(dir)} && r.kind === ${JSON.stringify(kind)}) {
      const v = { bytes: r.bytesReceived != null ? r.bytesReceived : r.bytesSent, frames: r.framesDecoded || 0 };
      if (!out || v.bytes > out.bytes) out = v;
    } });
    return out;
  })()`, true);
}

// B'deki ekran kartının videosundan bir kare çizip piksel çeşitliliğini ölç.
function sampleScreen(client, aId) {
  return evalJS(client, `(async function() {
    const card = document.getElementById(${JSON.stringify('vc-' + aId + '-s')});
    const v = card && card.querySelector('video');
    if (!v) return { err: 'no-video' };
    if (!v.videoWidth) return { err: 'no-size', ready: v.readyState };
    const c = document.createElement('canvas');
    c.width = 160; c.height = 90;
    const g = c.getContext('2d');
    g.drawImage(v, 0, 0, 160, 90);
    const d = g.getImageData(0, 0, 160, 90).data;
    let sum = 0, sum2 = 0, n = 0;
    for (let i = 0; i < d.length; i += 4) { const y = (d[i] + d[i + 1] + d[i + 2]) / 3; sum += y; sum2 += y * y; n++; }
    const mean = sum / n;
    return { w: v.videoWidth, h: v.videoHeight, paused: v.paused, mean: Math.round(mean), std: Math.round(Math.sqrt(Math.max(0, sum2 / n - mean * mean))) };
  })()`, true);
}

async function expectPicture(b, aId, label) {
  await waitFor(b.client, `(function(){ const c = document.getElementById(${JSON.stringify('vc-' + aId + '-s')}); const v = c && c.querySelector('video'); return v && v.videoWidth > 0 ? 'yes' : null; })()`, 20000, label + ': video boyutu');
  const f1 = await rtp(b.client, 'video');
  await sleep(2000);
  const f2 = await rtp(b.client, 'video');
  assert.ok(f1 && f2 && f2.frames > f1.frames, `${label}: kareler artmıyor ${JSON.stringify([f1, f2])}`);
  const px = await sampleScreen(b.client, aId);
  assert.ok(px && !px.err, `${label}: görüntü örneklenemedi ${JSON.stringify(px)}`);
  assert.ok(px.std > 3, `${label}: görüntü düz/boş (siyah ekran?) ${JSON.stringify(px)}`);
  return { frames: f2.frames, px };
}

async function audioStillFlowing(x, y, label) {
  const a1 = await rtp(x.client, 'audio'), b1 = await rtp(y.client, 'audio');
  await sleep(2000);
  const a2 = await rtp(x.client, 'audio'), b2 = await rtp(y.client, 'audio');
  assert.ok(a1 && a2 && a2.bytes > a1.bytes, `${label}: A'ya ses gelmiyor ${JSON.stringify([a1, a2])}`);
  assert.ok(b1 && b2 && b2.bytes > b1.bytes, `${label}: B'ye ses gelmiyor ${JSON.stringify([b1, b2])}`);
}

async function shareViaUi(a) {
  await evalJS(a.client, `document.getElementById('share').click(); 1`);
  await waitFor(a.client, `!document.getElementById('share-modal').classList.contains('hidden') && document.querySelector('#sources .src') ? 'yes' : null`, 15000, 'kaynak seçici');
  // İlk kaynak = ekran (Electron ekranları pencerelerden önce listeler).
  await evalJS(a.client, `document.querySelector('#sources .src').click(); 1`);
  await waitFor(a.client, `window.state.isSharing ? 'yes' : null`, 15000, 'A paylaşıyor');
}

module.exports = async function run() {
  const a = await spawnPeer({ port: 9340, name: 'Paylasan' });
  const b = await spawnPeer({ port: 9341, name: 'Izleyen' });
  try {
    const roomId = await createRoom(a);
    await joinRoom(b, roomId);
    await waitForPeerConnected(a);
    await waitForPeerConnected(b);
    await waitFor(b.client, `(function(){ const p = Array.from(window.state.peers.values())[0]; return p && p.dc && p.dc.readyState === 'open' ? 'yes' : null; })()`, 20000, 'veri kanalı');
    const aId = await evalJS(a.client, `window.state.myId`);
    await sleep(1500);
    await audioStillFlowing(a, b, 'paylaşım öncesi');

    // 1-2) Paylaş, izle.
    await shareViaUi(a);
    await waitFor(b.client, `document.querySelector(${JSON.stringify('#vc-' + aId + '-s .inactive-overlay button')}) ? 'yes' : null`, 20000, 'B: paylaşım kartı');
    await evalJS(b.client, `document.querySelector(${JSON.stringify('#vc-' + aId + '-s .inactive-overlay button')}).click(); 1`);
    const first = await expectPicture(b, aId, 'ilk paylaşım');

    // 3) Paylaşım sürerken ses.
    await audioStillFlowing(a, b, 'paylaşım sırasında');

    // 4) Kontrol isteği → kabul.
    await waitFor(b.client, `(function(){ const btn = document.querySelector(${JSON.stringify('[data-ctrl="' + aId + '"]')}); return btn && !btn.disabled ? 'yes' : null; })()`, 10000, 'B: Denetle düğmesi etkin');
    await evalJS(b.client, `document.querySelector(${JSON.stringify('[data-ctrl="' + aId + '"]')}).click(); 1`);
    await waitFor(a.client, `!document.getElementById('ctrl-modal').classList.contains('hidden') ? 'yes' : null`, 10000, 'A: kontrol isteği bildirimi');
    const reqText = await evalJS(a.client, `document.getElementById('ctrl-text').textContent`);
    assert.ok(/Izleyen/.test(reqText), 'istek bildirimi isteyeni adıyla göstermeli: ' + reqText);
    await evalJS(a.client, `document.getElementById('ctrl-accept').click(); 1`);
    await waitFor(b.client, `window.state.activeControl && window.state.activeControl.hostId === ${JSON.stringify(aId)} ? 'yes' : null`, 10000, 'B: denetim verildi');
    const bId = await evalJS(b.client, `window.state.myId`);
    assert.strictEqual(await evalJS(a.client, `window.state.controlledBy`), bId, 'A, B tarafından denetleniyor olmalı');
    // Denetim sırasında görüntü ve ses sürmeli.
    await expectPicture(b, aId, 'denetim sırasında');
    await audioStillFlowing(a, b, 'denetim sırasında');

    // 5) Paylaşımı kapat → denetim düşer.
    await evalJS(a.client, `document.getElementById('share').click(); 1`);
    await waitFor(a.client, `!window.state.isSharing && !window.state.controlledBy ? 'yes' : null`, 10000, 'A: paylaşım ve denetim kapandı');
    await waitFor(b.client, `!window.state.activeControl ? 'yes' : null`, 10000, 'B: denetim kapandı');
    await waitFor(b.client, `(function(){ const p = Array.from(window.state.peers.values())[0]; return p && !p.sharing ? 'yes' : null; })()`, 10000, 'B: paylaşım bitti görünüyor');
    await audioStillFlowing(a, b, 'paylaşım bittikten sonra');

    // Yeniden paylaş → B tekrar görür.
    await sleep(1000);
    await shareViaUi(a);
    await waitFor(b.client, `(function(){ const p = Array.from(window.state.peers.values())[0]; return p && p.sharing ? 'yes' : null; })()`, 15000, 'B: yeniden paylaşım bildirimi');
    const overlayBtn = `#vc-${aId}-s .inactive-overlay button`;
    await sleep(1500);
    await evalJS(b.client, `(function(){ const x = document.querySelector(${JSON.stringify(overlayBtn)}); if (x) x.click(); return 1; })()`);
    const second = await expectPicture(b, aId, 'yeniden paylaşım');
    await audioStillFlowing(a, b, 'yeniden paylaşım sırasında');

    console.log('Ekran paylaşımı ölçümü:', JSON.stringify({ first, second }));
    await evalJS(a.client, `document.getElementById('share').click(); 1`);
  } finally {
    cleanupPeer(a);
    cleanupPeer(b);
  }
};
