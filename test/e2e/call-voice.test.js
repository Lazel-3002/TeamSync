// Arkadaş aramalarında ses GERÇEKTEN gidiyor mu? voice-quality.test.js aynı
// ölçümü düz odada yapar; burada aynı konuşma kaydı iki arama yolundan geçer:
//   1) birebir arama (dc- oda): A arar, B zil kartında "Kabul"e basar;
//   2) grup araması (gc- oda): A grupta aramayı başlatır, B katılır.
// Her yolda B'ye ulaşan sesin A'nın ham mikrofonuna benzerliği ve kesinti oranı
// ölçülür; B→A yönünde de ses paketlerinin aktığı denetlenir.
const assert = require('assert');
const { spawnPeer, cleanupPeer, evalJS, waitFor, waitForShell, makeFriends, waitForPeerConnected } = require('./lib/harness');
const { captureExpr, compareLinear, WAV } = require('./voice-quality.test.js');

const q = JSON.stringify;
const sleep = ms => new Promise(r => setTimeout(r, ms));

function inboundAudioBytes(client) {
  return evalJS(client, `(async function() {
    let total = 0;
    for (const p of window.state.peers.values()) {
      if (!p.pc) continue;
      const s = await p.pc.getStats();
      s.forEach(r => { if (r.type === 'inbound-rtp' && r.kind === 'audio') total += r.bytesReceived || 0; });
    }
    return total;
  })()`, true);
}

async function measure(a, b, label) {
  await waitForPeerConnected(a);
  await waitForPeerConnected(b);
  await sleep(3000);
  const [raw, got] = await Promise.all([
    evalJS(a.client, captureExpr('raw'), true),
    evalJS(b.client, captureExpr('incoming'), true),
  ]);
  assert.ok(raw && raw.env, `${label}: ham mikrofon kaydedilemedi ${q(raw)}`);
  assert.ok(got && got.env, `${label}: gelen ses kaydedilemedi ${q(got)}`);
  const r = compareLinear(raw.env, got.env);
  const back1 = await inboundAudioBytes(a.client);
  await sleep(2000);
  const back2 = await inboundAudioBytes(a.client);
  console.log(`${label}:`, q({ ...r, geriYonBayt: back2 - back1 }));
  assert.ok(r.peakDb > -40, `${label}: karşı tarafa ses ulaşmıyor (${r.peakDb} dB)`);
  assert.ok(r.corr >= 0.7, `${label}: gelen ses gönderilene benzemiyor (korelasyon ${r.corr})`);
  assert.ok(r.dropoutPct <= 5, `${label}: konuşmanın %${r.dropoutPct}'i karşıya ulaşmadı`);
  assert.ok(back2 > back1, `${label}: B'den A'ya ses gelmiyor`);
  return r;
}

module.exports = async function run() {
  const a = await spawnPeer({ port: 9350, name: 'Arayan', extraArgs: [`--use-file-for-fake-audio-capture=${WAV}`] });
  const b = await spawnPeer({ port: 9351, name: 'Aranan' });
  try {
    await Promise.all([waitForShell(a), waitForShell(b)]);
    const { fa, fb } = await makeFriends(a, b);
    await waitFor(a.client, `!!(state.friends[${q(fb)}] && state.friends[${q(fb)}].online)`, 20000, 'A, B\'yi çevrimiçi görüyor');

    // 1) Birebir arama.
    await evalJS(a.client, `TSDirectCall.call(${q(fb)}); 1`);
    await waitFor(b.client, `!!document.querySelector('.dc-ring [data-dc="accept"]')`, 20000, 'B zil kartı');
    await evalJS(b.client, `document.querySelector('.dc-ring [data-dc="accept"]').click(); 1`);
    await waitFor(b.client, `String(state.room || '').startsWith('dc-') ? 'yes' : null`, 20000, 'B birebir odada');
    await measure(a, b, 'birebir arama');
    await evalJS(a.client, `disconnectApp(); 1`);
    await waitFor(b.client, `!state.room`, 20000, 'B aramadan çıktı');
    await waitFor(a.client, `!state.room`, 10000, 'A aramadan çıktı');
    await sleep(1500);

    // 2) Grup araması.
    await evalJS(a.client, `TSProfile.request(${q(fb)}, 0, true); 1`);
    await waitFor(a.client, `!!TSCrypto.peerKeys(${q(fb)})`, 20000, 'A, B\'nin anahtarını öğrendi');
    const gid = await evalJS(a.client, `TSGroups.createGroup([${q(fb)}], 'Ses Grubu').then(r => r.gid)`, true);
    await waitFor(b.client, `!!TSGroups.get(${q(gid)})`, 20000, 'B gruba katıldı');
    await evalJS(a.client, `TSGroups.startOrJoinCall(${q(gid)}, { ring: false }).then(() => 1)`, true);
    await waitFor(a.client, `String(state.room || '').startsWith('gc-') ? 'yes' : null`, 20000, 'A grup aramasında');
    await waitFor(b.client, `!!TSGroups.activeCall(${q(gid)})`, 20000, 'B aramayı görüyor');
    await evalJS(b.client, `TSGroups.startOrJoinCall(${q(gid)}).then(() => 1)`, true);
    await waitFor(b.client, `state.room && state.room === ${q(await evalJS(a.client, 'state.room'))} ? 'yes' : null`, 20000, 'B aynı grup odasında');
    await measure(a, b, 'grup araması');
  } finally {
    cleanupPeer(a);
    cleanupPeer(b);
  }
};
