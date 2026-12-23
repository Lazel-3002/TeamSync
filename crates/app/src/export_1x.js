// SkyBuddi 1.x verisini (IndexedDB + localStorage) JSON parçalarına çevirir.
// Gizli bir WebView2'de, eski profilin geçici kopyası üzerinde çalışır;
// parçaları migrate.rs __tsTake() ile çeker, ui/src/migration.rs geri kurar.
(() => {
  'use strict';
  const CHUNK = 768 * 1024; // 3'ün katı: base64 parçaları dolgusuz birleşir
  const HIGH = 8e6;
  const TAKE = 2e6;
  const queue = [];
  let size = 0;
  let wake = null;
  let finished = false;
  let failure = null;

  window.__tsTake = () => {
    const frames = [];
    let n = 0;
    while (queue.length && (!n || n + queue[0].length < TAKE)) {
      const s = queue.shift();
      n += s.length;
      frames.push(s);
    }
    size -= n;
    if (wake && size < HIGH) { const w = wake; wake = null; w(); }
    return { frames, done: finished && !queue.length, error: failure };
  };

  async function put(frame) {
    const s = JSON.stringify(frame);
    queue.push(s);
    size += s.length;
    while (size >= HIGH) await new Promise(r => { wake = r; });
  }

  function b64(bytes) {
    if (typeof bytes.toBase64 === 'function') return bytes.toBase64();
    let s = '';
    for (let i = 0; i < bytes.length; i += 32768) s += String.fromCharCode.apply(null, bytes.subarray(i, i + 32768));
    return btoa(s);
  }

  // Structured clone değerleri JSON'a: özel türler {"$": tür, …} olur. İkili
  // içerik ayrı "bin" parçalarıyla, kaydın kendisinden önce gönderilir (jobs).
  let nextBin = 1;
  function enc(v, jobs, depth) {
    if (depth > 100) throw new Error('value too deep');
    if (v === undefined) return { $: 'u' };
    if (v === null || typeof v === 'string' || typeof v === 'boolean') return v;
    if (typeof v === 'number') {
      if (Object.is(v, -0)) return { $: 'n', v: '-0' };
      return Number.isFinite(v) ? v : { $: 'n', v: String(v) };
    }
    if (typeof v === 'bigint') return { $: 'i', v: String(v) };
    if (v instanceof Date) return { $: 'd', v: v.getTime() };
    if (v instanceof ArrayBuffer || ArrayBuffer.isView(v)) {
      const bytes = v instanceof ArrayBuffer ? new Uint8Array(v) : new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
      const id = nextBin++;
      jobs.push(async () => {
        for (let o = 0; o < bytes.length; o += CHUNK) await put({ t: 'bin', id, d: b64(bytes.subarray(o, o + CHUNK)) });
      });
      return { $: 'b', c: v.constructor.name, id, n: bytes.length };
    }
    if (v instanceof Blob) {
      const id = nextBin++;
      jobs.push(async () => {
        for (let o = 0; o < v.size; o += CHUNK) {
          await put({ t: 'bin', id, d: b64(new Uint8Array(await v.slice(o, o + CHUNK).arrayBuffer())) });
        }
      });
      const out = { $: 'f', id, n: v.size, type: v.type };
      if (v instanceof File) { out.name = v.name; out.lm = v.lastModified; }
      return out;
    }
    if (v instanceof CryptoKey) {
      const a = v.algorithm;
      const out = { $: 'k', type: v.type, ext: v.extractable, usages: [...v.usages], alg: { name: a.name } };
      if (a.namedCurve) out.alg.namedCurve = a.namedCurve;
      if (a.hash) out.alg.hash = a.hash.name || a.hash;
      if (a.length) out.alg.length = a.length;
      if (v.extractable) {
        out.fmt = v.type === 'public' ? 'spki' : v.type === 'private' ? 'pkcs8' : 'raw';
        jobs.push(async () => { out.d = b64(new Uint8Array(await crypto.subtle.exportKey(out.fmt, v))); });
      }
      return out;
    }
    if (Array.isArray(v)) return Array.from(v, x => enc(x, jobs, depth + 1));
    if (v instanceof Map) return { $: 'm', v: [...v].map(([k, x]) => [enc(k, jobs, depth + 1), enc(x, jobs, depth + 1)]) };
    if (v instanceof Set) return { $: 's', v: [...v].map(x => enc(x, jobs, depth + 1)) };
    const proto = Object.getPrototypeOf(v);
    if (proto !== Object.prototype && proto !== null) throw new Error('unsupported type ' + (v.constructor && v.constructor.name));
    const entries = Object.keys(v).map(k => [k, enc(v[k], jobs, depth + 1)]);
    if (entries.some(([k]) => k === '$' || k === '__proto__')) return { $: 'o', v: entries };
    return Object.fromEntries(entries);
  }

  const result = r => new Promise((ok, no) => {
    r.onsuccess = () => ok(r.result);
    r.onerror = e => { e.preventDefault(); no(r.error || new Error('request failed')); };
  });
  const text = e => String((e && (e.name && e.message ? e.name + ': ' + e.message : e.message)) || e).slice(0, 200);

  async function record(inline, key, value) {
    try {
      const jobs = [];
      const frame = { t: 'rec', v: enc(value, jobs, 0) };
      if (!inline) frame.k = enc(key, jobs, 0);
      for (const j of jobs) await j();
      await put(frame);
    } catch (e) {
      await put({ t: 'lost', m: text(e) });
    }
  }

  async function exportStore(db, name) {
    const inline = db.transaction(name).objectStore(name).keyPath !== null;
    let last;
    let count = 8;
    for (;;) {
      const range = last === undefined ? null : IDBKeyRange.lowerBound(last, true);
      const os = db.transaction(name).objectStore(name);
      const wantKeys = result(os.getAllKeys(range, count));
      const wantValues = result(os.getAll(range, count)).catch(() => null);
      const keys = await wantKeys;
      let values = await wantValues;
      if (!keys.length) return;
      const before = performance.now();
      for (let i = 0; i < keys.length; i++) {
        let v;
        if (values) v = values[i];
        else {
          // Gruptaki bir kayıt okunamıyor: tek tek dene, yalnızca o kayıp olsun.
          try { v = await result(db.transaction(name).objectStore(name).get(keys[i])); } catch (e) { await put({ t: 'lost', m: text(e) }); continue; }
        }
        await record(inline, keys[i], v);
      }
      last = keys[keys.length - 1];
      if (keys.length < count) return;
      const took = performance.now() - before;
      count = took < 50 ? Math.min(256, count * 2) : took > 500 ? Math.max(4, count >> 1) : count;
    }
  }

  async function exportDb(name) {
    const db = await new Promise((ok, no) => {
      const r = indexedDB.open(name);
      r.onsuccess = () => ok(r.result);
      r.onerror = () => no(r.error || new Error('open failed'));
      r.onblocked = () => no(new Error('blocked'));
    });
    const names = [...db.objectStoreNames];
    const stores = names.map(n => {
      const s = db.transaction(n).objectStore(n);
      return {
        name: n,
        keyPath: s.keyPath,
        autoIncrement: s.autoIncrement,
        indexes: [...s.indexNames].map(i => { const x = s.index(i); return { name: i, keyPath: x.keyPath, unique: x.unique, multiEntry: x.multiEntry }; })
      };
    });
    await put({ t: 'db', name, version: db.version, stores });
    for (const n of names) {
      await put({ t: 'store', name: n });
      await exportStore(db, n);
    }
    db.close();
  }

  (async () => {
    // Veritabanları açılamasa da arkadaşlar ve mesajlar (localStorage) taşınsın.
    let list = [];
    try { list = await indexedDB.databases(); } catch (e) { await put({ t: 'err', db: 'IndexedDB', m: text(e) }); }
    for (const { name } of list) {
      if (!name) continue;
      try { await exportDb(name); } catch (e) { await put({ t: 'err', db: name, m: text(e) }); }
    }
    for (let i = 0; i < localStorage.length; i++) {
      const k = localStorage.key(i);
      await put({ t: 'ls', k, v: localStorage.getItem(k) });
    }
    await put({ t: 'end' });
  })().then(() => { finished = true; }, e => { failure = text(e); finished = true; });
})();
