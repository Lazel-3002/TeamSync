// Konuşma / susturma / sağırlaştırma / kurucu susturması / Bas-Konuş durum
// geçişleri: iki gerçek Electron örneği aynı odada. Her adımda hem kendi
// tarafındaki efektif mikrofon durumu (state + gerçek ses parçası enabled)
// hem de karşı tarafın gördüğü durum (veri kanalı 'state' mesajı) denetlenir.
// Ayrıca odadan çıkıp yeniden girince eski susturmanın taşınmadığı denetlenir.
const assert = require('assert');
const { spawnPeer, cleanupPeer, createRoom, joinRoom, waitForPeerConnected, evalJS, waitFor } = require('./lib/harness');

const sleep = ms => new Promise(r => setTimeout(r, ms));

// B'nin kendi tarafı: efektif mikrofon + gerçek parça + düğme görünümü.
function selfState(client) {
  return evalJS(client, `(function() {
    const tr = window.state.localStream && window.state.localStream.getAudioTracks()[0];
    const btn = document.getElementById('mic');
    return {
      mic: window.state.micEnabled,
      self: window.state.selfMicOn,
      deaf: !!window.state.deafened,
      server: !!window.state.serverMuted,
      ptt: !!window.state.pttMode,
      track: tr ? tr.enabled : null,
      btnOff: btn ? btn.classList.contains('off') : null
    };
  })()`);
}

// A'nın gördüğü karşı taraf (tek eş).
function remoteView(client) {
  return evalJS(client, `(function() {
    const p = Array.from(window.state.peers.values())[0];
    return p ? { mic: p.mic, deaf: !!p.deaf } : null;
  })()`);
}

async function expectRemote(client, mic, deaf, label) {
  await waitFor(client, `(function() {
    const p = Array.from(window.state.peers.values())[0];
    return p && p.mic === ${mic} && !!p.deaf === ${deaf} ? 'yes' : null;
  })()`, 8000, label);
}

function assertSelf(s, mic, label) {
  assert.strictEqual(s.mic, mic, `${label}: micEnabled ${JSON.stringify(s)}`);
  assert.strictEqual(s.track, mic, `${label}: ses parçası enabled ${JSON.stringify(s)}`);
  assert.strictEqual(s.btnOff, !mic, `${label}: #mic düğmesi ${JSON.stringify(s)}`);
}

module.exports = async function run() {
  const a = await spawnPeer({ port: 9320, name: 'KurucuAyse' });
  const b = await spawnPeer({ port: 9321, name: 'MisafirCan' });
  try {
    const roomId = await createRoom(a);
    await joinRoom(b, roomId);
    await waitForPeerConnected(a);
    await waitForPeerConnected(b);
    // Veri kanalı açılsın.
    await waitFor(a.client, `(function(){ const p = Array.from(window.state.peers.values())[0]; return p && p.dc && p.dc.readyState === 'open' ? 'yes' : null; })()`, 20000, 'A data channel open');
    await waitFor(b.client, `(function(){ const p = Array.from(window.state.peers.values())[0]; return p && p.dc && p.dc.readyState === 'open' ? 'yes' : null; })()`, 20000, 'B data channel open');
    await sleep(800);

    // 1) Başlangıç: konuşuyor.
    assertSelf(await selfState(b.client), true, 'başlangıç');

    // 2) Kendini sustur / aç.
    await evalJS(b.client, `document.getElementById('mic').click(); 1`);
    assertSelf(await selfState(b.client), false, 'sustur');
    await expectRemote(a.client, false, false, 'A, B\'yi susturulmuş görmeli');
    await evalJS(b.client, `document.getElementById('mic').click(); 1`);
    assertSelf(await selfState(b.client), true, 'susturmayı aç');
    await expectRemote(a.client, true, false, 'A, B\'yi konuşur görmeli');

    // 3) Sağırlaştır: mikrofon da kapanır; kalkınca geri açılır.
    await evalJS(b.client, `document.getElementById('deaf').click(); 1`);
    assertSelf(await selfState(b.client), false, 'sağır');
    await expectRemote(a.client, false, true, 'A, B\'yi sağır görmeli');
    await evalJS(b.client, `document.getElementById('deaf').click(); 1`);
    assertSelf(await selfState(b.client), true, 'sağırlık kalktı');
    await expectRemote(a.client, true, false, 'A, B\'yi tekrar konuşur görmeli');

    // 4) Önce sustur, sonra sağır/aç: susturulmuş kalmalı.
    await evalJS(b.client, `document.getElementById('mic').click(); 1`);
    await evalJS(b.client, `document.getElementById('deaf').click(); 1`);
    await evalJS(b.client, `document.getElementById('deaf').click(); 1`);
    assertSelf(await selfState(b.client), false, 'sustur→sağır→aç');
    await evalJS(b.client, `document.getElementById('mic').click(); 1`);
    assertSelf(await selfState(b.client), true, 'tekrar konuş');

    // 5) Kurucu susturması: B kendi açamaz; kaldırılınca kendi tercihi döner.
    // Kurucu paneldeki düğmeyle aynı yol: susturulanı kendi listesine de yazar
    // (yoksa kurucunun 3 sn'lik hello'su boş listeyle susturmayı geri alır).
    const bId = await evalJS(b.client, `window.state.myId`);
    const founderMute = on => evalJS(a.client, `(function(){
      if (!window.state.serverMutedIds) window.state.serverMutedIds = new Set();
      window.state.serverMutedIds[${on} ? 'add' : 'delete'](${JSON.stringify(bId)});
      broadcast({ type: ${on} ? 'force_mute' : 'force_unmute', targetId: ${JSON.stringify(bId)} });
      return 1;
    })()`);
    await founderMute(true);
    await waitFor(b.client, `window.state.serverMuted ? 'yes' : null`, 8000, 'B kurucu tarafından susturuldu');
    assertSelf(await selfState(b.client), false, 'kurucu susturması');
    await evalJS(b.client, `document.getElementById('mic').click(); 1`);
    assertSelf(await selfState(b.client), false, 'kurucu susturmasında kendi açamaz');
    // Hello döngüsü susturmayı geri almamalı (kurucu listesinde kayıtlı).
    await sleep(4000);
    assertSelf(await selfState(b.client), false, 'kurucu susturması hello sonrasında da sürüyor');
    await founderMute(false);
    await waitFor(b.client, `!window.state.serverMuted ? 'yes' : null`, 8000, 'B susturması kalktı');
    assertSelf(await selfState(b.client), true, 'kurucu susturması kalktı');
    await expectRemote(a.client, true, false, 'A, B\'yi konuşur görmeli (susturma kalktı)');

    // 6) Bas-Konuş: açılınca mikrofon kapanır (tuşa basılana dek); sağırlık
    // kalkınca açılmaz; mikrofon düğmesi Bas-Konuş'u bırakıp konuşturur.
    await evalJS(b.client, `applyPttMode(true); 1`);
    assertSelf(await selfState(b.client), false, 'Bas-Konuş açık (tuş basılı değil)');
    await evalJS(b.client, `document.getElementById('deaf').click(); 1`);
    await evalJS(b.client, `document.getElementById('deaf').click(); 1`);
    assertSelf(await selfState(b.client), false, 'Bas-Konuş: sağırlık kalkınca mikrofon kapalı kalmalı');
    await evalJS(b.client, `document.getElementById('mic').click(); 1`);
    let s = await selfState(b.client);
    assert.strictEqual(s.ptt, false, 'mikrofon düğmesi Bas-Konuş\'u kapatmalı');
    assertSelf(s, true, 'Bas-Konuş bırakıldı, konuşuyor');

    // 7) Kurucu susturmasıyla odadan çık, yeniden gir: kurucu hâlâ susturuyorsa
    // yeniden katılınca da susturulmuş olmalı (çık-gir ile susturmadan kaçılamaz);
    // kurucu kaldırınca konuşabilmeli. Bas-Konuş/kendi tercihi taşınmamalı.
    await founderMute(true);
    await waitFor(b.client, `window.state.serverMuted ? 'yes' : null`, 8000, 'B tekrar susturuldu');
    await evalJS(b.client, `document.getElementById('leave').click(); document.getElementById('leave-confirm').click(); 1`);
    await waitFor(b.client, `!window.state.room ? 'yes' : null`, 10000, 'B odadan çıktı');
    await sleep(1500);
    await joinRoom(b, roomId);
    await waitFor(b.client, `window.state.room === ${JSON.stringify(roomId)} && window.state.localStream ? 'yes' : null`, 20000, 'B yeniden katıldı');
    await waitForPeerConnected(b);
    await sleep(1500);
    await waitFor(b.client, `window.state.serverMuted ? 'yes' : null`, 10000, 'yeniden katılışta kurucu susturması kurucudan yeniden gelmeli');
    s = await selfState(b.client);
    assert.strictEqual(s.ptt, false, 'Bas-Konuş taşınmamalı: ' + JSON.stringify(s));
    assert.strictEqual(s.self, true, 'kendi tercihi (konuşmak) korunmalı: ' + JSON.stringify(s));
    assertSelf(s, false, 'yeniden katılış (kurucu hâlâ susturuyor)');
    await founderMute(false);
    await waitFor(b.client, `!window.state.serverMuted ? 'yes' : null`, 8000, 'yeniden katılışta susturma kalktı');
    assertSelf(await selfState(b.client), true, 'yeniden katılış, susturma kalktı');
    const view = await remoteView(a.client);
    assert.ok(view, 'A, yeniden katılan B\'yi görmeli');
  } finally {
    cleanupPeer(a);
    cleanupPeer(b);
  }
};
