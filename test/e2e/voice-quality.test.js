// "Ses gitmiyor / kesik geliyor" için uçtan uca ölçüm.
// A'nın sahte mikrofonu gerçek bir konuşma kaydını (fixtures/konusma.wav,
// Windows konuşma sentezleyicisi) döngüyle çalar. Ses üç noktada ölçülür:
//   1) kaynak dosya,
//   2) A'nın GİDEN akışı (RNNoise + gürültü kapısı + mikrofon kazancı sonrası),
//   3) B'ye ULAŞAN akış.
// Her birinden 10 ms'lik RMS zarfı çıkarılır. Asıl karşılaştırma, AYNI ANDA
// kaydedilen A'nın HAM mikrofonuna göre yapılır (Chromium sahte mikrofonu
// dosyayı tam hızda/aralıksız çalmadığı için dosyaya hizalama kayıyordu):
// en iyi gecikmede korelasyon + "konuşma varken sessiz kalan kare" (kesinti).
// Hem gürültü engelleme AÇIK (varsayılan) hem KAPALI denenir.
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const { spawnPeer, cleanupPeer, createRoom, joinRoom, waitForPeerConnected, evalJS, waitFor } = require('./lib/harness');

const WAV = path.join(__dirname, 'fixtures', 'konusma.wav');
const CAPTURE_MS = 12000;
const sleep = ms => new Promise(r => setTimeout(r, ms));

// --- kaynak zarfı (Node) ---
function wavEnvelope(file) {
  const buf = fs.readFileSync(file);
  let off = 12, fmt = null, data = null;
  while (off + 8 <= buf.length) {
    const id = buf.toString('ascii', off, off + 4);
    const size = buf.readUInt32LE(off + 4);
    if (id === 'fmt ') fmt = { ch: buf.readUInt16LE(off + 10), sr: buf.readUInt32LE(off + 12), bits: buf.readUInt16LE(off + 22) };
    if (id === 'data') { data = buf.subarray(off + 8, off + 8 + size); break; }
    off += 8 + size + (size & 1);
  }
  if (!fmt || !data || fmt.bits !== 16) throw new Error('beklenmeyen WAV biçimi');
  const frame = Math.round(fmt.sr / 100);
  const step = 2 * fmt.ch;
  const env = [];
  let acc = 0, n = 0;
  for (let i = 0; i + 1 < data.length; i += step) {
    const v = data.readInt16LE(i) / 32768;
    acc += v * v;
    if (++n === frame) { env.push(Math.sqrt(acc / frame)); acc = 0; n = 0; }
  }
  return env;
}

// --- sayfada bir akışın zarfını kaydet ---
function captureExpr(which) {
  const pick = which === 'raw'
    ? `window.state.rawMicStream && window.state.rawMicStream.getAudioTracks()[0]`
    : which === 'outgoing'
    ? `window.state.localStream && window.state.localStream.getAudioTracks()[0]`
    : `(function(){ const p = Array.from(window.state.peers.values())[0]; const s = p && (p.rawAudioStream || (p.audioEl && p.audioEl.srcObject)); return s && s.getAudioTracks()[0]; })()`;
  return `(async function() {
    const track = ${pick};
    if (!track) return { err: 'no-track' };
    const ctx = new AudioContext();
    try { await ctx.resume(); } catch (e) {}
    const src = ctx.createMediaStreamSource(new MediaStream([track]));
    const proc = ctx.createScriptProcessor(4096, 1, 1);
    const frame = Math.round(ctx.sampleRate / 100);
    const env = []; let acc = 0, n = 0;
    proc.onaudioprocess = e => {
      const d = e.inputBuffer.getChannelData(0);
      for (let i = 0; i < d.length; i++) { acc += d[i] * d[i]; if (++n === frame) { env.push(Math.sqrt(acc / frame)); acc = 0; n = 0; } }
    };
    const sink = ctx.createGain(); sink.gain.value = 0;
    src.connect(proc); proc.connect(sink); sink.connect(ctx.destination);
    await new Promise(r => setTimeout(r, ${CAPTURE_MS}));
    try { proc.disconnect(); src.disconnect(); } catch (e) {}
    try { await ctx.close(); } catch (e) {}
    return { env: env.map(v => Math.round(v * 1e5) / 1e5), enabled: track.enabled, muted: track.muted, state: track.readyState };
  })()`;
}

const toDb = v => Math.max(-60, 20 * Math.log10(v || 1e-9));

// İki kayıt arasında (dairesel olmayan) en iyi gecikme: ±maxLag kare.
function compareLinear(refEnv, gotEnv, maxLag = 80) {
  const R = refEnv.map(toDb), G = gotEnv.map(toDb);
  let best = { corr: -1, lag: 0 };
  for (let lag = -maxLag; lag <= maxLag; lag++) {
    const pairs = [];
    for (let i = 0; i < G.length; i++) { const j = i + lag; if (j >= 0 && j < R.length) pairs.push([R[j], G[i]]); }
    if (pairs.length < 200) continue;
    const mr = pairs.reduce((a, p) => a + p[0], 0) / pairs.length;
    const mg = pairs.reduce((a, p) => a + p[1], 0) / pairs.length;
    let num = 0, dr = 0, dg = 0;
    for (const [r, g] of pairs) { num += (r - mr) * (g - mg); dr += (r - mr) ** 2; dg += (g - mg) ** 2; }
    const corr = dr && dg ? num / Math.sqrt(dr * dg) : 0;
    if (corr > best.corr) best = { corr, lag };
  }
  const rPeak = Math.max(...R);
  let voiced = 0, dropped = 0;
  for (let i = 0; i < G.length; i++) {
    const j = i + best.lag;
    if (j < 0 || j >= R.length) continue;
    // Konuşmanın gövdesi: tepe seviyesinin 20 dB altından yüksek kareler
    // (hece kenarlarındaki 1-2 karelik hiza farkı kesinti sayılmasın).
    // Gerçek boşluk: ±3 karelik (±30 ms) pencerenin TAMAMI sessizse. Ağ
    // tamponu gecikmesi zamanla birkaç kare oynar; tek karelik kayma kesinti değildir.
    if (R[j] > rPeak - 20) {
      voiced++;
      let loud = false;
      for (let k = Math.max(0, i - 3); k <= Math.min(G.length - 1, i + 3); k++) if (G[k] >= -50) { loud = true; break; }
      if (!loud) dropped++;
    }
  }
  return { corr: Math.round(best.corr * 1000) / 1000, lagMs: best.lag * 10, dropoutPct: voiced ? Math.round(dropped * 1000 / voiced) / 10 : 100, peakDb: Math.round(Math.max(...G) * 10) / 10, frames: G.length };
}

// Kaynak döngüyle çaldığı için dairesel hizalama: en iyi korelasyon + o hizada kesinti oranı.
function compare(srcEnv, gotEnv) {
  const S = srcEnv.map(toDb), G = gotEnv.map(toDb);
  const L = S.length, N = G.length;
  const gMean = G.reduce((a, b) => a + b, 0) / N;
  let best = { corr: -1, lag: 0 };
  for (let lag = 0; lag < L; lag++) {
    let sMean = 0;
    for (let i = 0; i < N; i++) sMean += S[(i + lag) % L];
    sMean /= N;
    let num = 0, ds = 0, dg = 0;
    for (let i = 0; i < N; i++) {
      const a = S[(i + lag) % L] - sMean, b = G[i] - gMean;
      num += a * b; ds += a * a; dg += b * b;
    }
    const corr = ds && dg ? num / Math.sqrt(ds * dg) : 0;
    if (corr > best.corr) best = { corr, lag };
  }
  // Konuşma kareleri: kaynakta tepe seviyesinin 30 dB altından yüksek olanlar.
  const sPeak = Math.max(...S);
  let voiced = 0, dropped = 0;
  for (let i = 0; i < N; i++) {
    if (S[(i + best.lag) % L] > sPeak - 30) {
      voiced++;
      if (G[i] < -50) dropped++;
    }
  }
  const gPeak = Math.max(...G);
  return { corr: Math.round(best.corr * 1000) / 1000, dropoutPct: voiced ? Math.round(dropped * 1000 / voiced) / 10 : 100, peakDb: Math.round(gPeak * 10) / 10, frames: N };
}

async function runVariant(label, noiseSuppression, ports) {
  const extraArgs = [`--use-file-for-fake-audio-capture=${WAV}`];
  const a = await spawnPeer({ port: ports[0], name: 'Konusan', extraArgs });
  const b = await spawnPeer({ port: ports[1], name: 'Dinleyen' });
  try {
    await evalJS(a.client, `localStorage.setItem('teamsync_noise_suppression', ${JSON.stringify(noiseSuppression ? '1' : '0')}); 1`);
    const roomId = await createRoom(a);
    await joinRoom(b, roomId);
    await waitForPeerConnected(a);
    await waitForPeerConnected(b);
    // RNNoise/ses zinciri otursun, RTP aksın.
    if (noiseSuppression) await waitFor(a.client, `(window.state.rnnoiseStatus && window.state.rnnoiseStatus !== 'loading') ? window.state.rnnoiseStatus : null`, 20000, 'rnnoise hazır');
    await sleep(3000);
    const [raw, out, got] = await Promise.all([
      evalJS(a.client, captureExpr('raw'), true),
      evalJS(a.client, captureExpr('outgoing'), true),
      evalJS(b.client, captureExpr('incoming'), true),
    ]);
    const rn = await evalJS(a.client, `window.state.rnnoiseStatus || null`);
    return { label, rnnoise: rn, raw, out, got };
  } finally {
    cleanupPeer(a);
    cleanupPeer(b);
  }
}

module.exports = async function run() {
  assert.ok(fs.existsSync(WAV), 'konuşma kaydı yok: ' + WAV);
  const srcEnv = wavEnvelope(WAV);
  const results = [];
  for (const [label, ns, ports] of [['gürültü engelleme açık', true, [9330, 9331]], ['gürültü engelleme kapalı', false, [9332, 9333]]]) {
    const r = await runVariant(label, ns, ports);
    assert.ok(r.out && r.out.env, `${label}: giden ses kaydedilemedi ${JSON.stringify(r.out)}`);
    assert.ok(r.got && r.got.env, `${label}: gelen ses kaydedilemedi ${JSON.stringify(r.got)}`);
    assert.ok(r.raw && r.raw.env, `${label}: ham mikrofon kaydedilemedi ${JSON.stringify(r.raw)}`);
    results.push({
      label: r.label, rnnoise: r.rnnoise,
      hamMikrofon_kaynakDosyaya: compare(srcEnv, r.raw.env),   // bilgi amaçlı
      giden_hamMikrofona: compareLinear(r.raw.env, r.out.env),
      gelen_hamMikrofona: compareLinear(r.raw.env, r.got.env),
    });
  }
  console.log('Ses aktarım ölçümü:\n' + JSON.stringify(results, null, 2));
  for (const r of results) {
    const out = r.giden_hamMikrofona, got = r.gelen_hamMikrofona;
    assert.ok(out.peakDb > -40, `${r.label}: giden ses neredeyse sessiz (${out.peakDb} dB)`);
    assert.ok(out.dropoutPct <= 5, `${r.label}: ses işleme (gürültü kapısı/RNNoise) konuşmanın %${out.dropoutPct}'ini kesiyor`);
    assert.ok(got.peakDb > -40, `${r.label}: karşı tarafa ses ulaşmıyor (${got.peakDb} dB)`);
    assert.ok(got.corr >= 0.7, `${r.label}: gelen ses gönderilene benzemiyor (korelasyon ${got.corr})`);
    assert.ok(got.dropoutPct <= 5, `${r.label}: konuşmanın %${got.dropoutPct}'i karşıya ulaşmadı (kesinti)`);
  }
};

// Öteki ses testleri (arama yolları) aynı ölçümü kullanır.
module.exports.captureExpr = captureExpr;
module.exports.compareLinear = compareLinear;
module.exports.WAV = WAV;
