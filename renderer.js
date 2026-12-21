const params = (() => {
  return window.__params || { name: '', room: '', password: '' };
})();

// ESKİ "E2EE" SARMALI (CryptoJS, anahtar = konunun 3. parçası). DİKKAT: bu kod
// hiç ÇALIŞMIYOR — vendor/mqtt.min.js `connect`'i yalnızca okunabilir (getter)
// dışa aktarır; aşağıdaki atama sessizce yok sayılır ve tüm MQTT trafiği
// (sürümler arası) DÜZ JSON gider. Çalışsaydı da gizlilik sağlamazdı (anahtar
// herkese açık kimlik). Eski sürümler düz JSON beklediği için "düzeltilmez";
// kişisel olaylar artık js/space/dm-e2ee.js (v2 zarf, "TS2E:") ile şifrelenir.
if (window.mqtt && window.CryptoJS) {
  const originalMqttConnect = window.mqtt.connect;
  window.mqtt.connect = function(url, options) {
      const client = originalMqttConnect.call(window.mqtt, url, options);
      
      const origPublish = client.publish.bind(client);
      client.publish = function(topic, message, opts, cb) {
          if (typeof message === 'string' && message.trim().startsWith('{')) {
              try {
                  const secret = topic.split('/')[2];
                  if (secret) {
                      const encrypted = CryptoJS.AES.encrypt(message, secret).toString();
                      message = 'E2EE:' + encrypted;
                  }
              } catch(e) { console.error("E2EE Encrypt Error", e); }
          }
          return origPublish(topic, message, opts, cb);
      };

      const origOn = client.on.bind(client);
      client.on = function(event, handler) {
          if (event === 'message') {
              return origOn(event, async (topic, message) => {
                  let msgStr = message.toString();
                  if (msgStr.startsWith('E2EE:')) {
                      try {
                          const secret = topic.split('/')[2];
                          if (secret) {
                              const decrypted = CryptoJS.AES.decrypt(msgStr.substring(5), secret);
                              msgStr = decrypted.toString(CryptoJS.enc.Utf8);
                              if (!msgStr) throw new Error("Mismatched key or corrupted data");
                              message = { toString: () => msgStr };
                          }
                      } catch(e) {
                          console.warn('E2EE Decryption failed (ignored)', topic);
                          return;
                      }
                  }
                  return handler(topic, message);
              });
          }
          return origOn(event, handler);
      };
      return client;
  };
}

// Initialize Supabase
let supabaseClient = null;
if (window.supabase && window.electronAPI) {
  window.electronAPI.getEnv().then((envVars) => {
    if (envVars && envVars.E2E_OFFLINE) window.__tsE2EOffline = true;
    if (envVars && envVars.SUPABASE_URL && envVars.SUPABASE_URL !== 'YOUR_SUPABASE_URL_HERE' && envVars.SUPABASE_ANON_KEY) {
      supabaseClient = window.supabase.createClient(envVars.SUPABASE_URL, envVars.SUPABASE_ANON_KEY);
      console.log('Supabase initialized successfully.');
    } else {
      console.warn('Supabase URL or Key missing in .env file');
    }
  }).catch(() => {});
}

const state = window.state;

// ==================== ARKA PLAN / GÜÇ YÖNETİMİ KÖPRÜSÜ ====================
// state.uiActive: pencere ön planda mı? SADECE görsel işleri (VU çubuğu,
// izleyici kilidi taraması gibi) atlamak için kullanılır. Ses işleme yolundaki
// hiçbir şey bu bayrakla durdurulmaz — aksi hâlde alt+tab'da ses bozulur.
state.uiActive = true;
if (window.electronAPI && typeof window.electronAPI.onWindowUiActive === 'function') {
  window.electronAPI.onWindowUiActive((active) => { state.uiActive = active !== false; });
} else {
  // Preload'da kanal açılmamışsa (contextBridge tuzağı) her şey ön plandaymış
  // gibi davranır: performans kazancı kaybolur ama işlevsellik bozulmaz.
  console.warn('onWindowUiActive preload üzerinden gelmedi — arka plan optimizasyonu devre dışı');
}

// Sesli oturum bildirimi: main süreç powerSaveBlocker'ı başlatır ve Windows
// süreç önceliğini yükseltir. Odaya girerken true, çıkarken false gönderilir.
function setVoiceSessionActive(active) {
  try {
    if (window.electronAPI && typeof window.electronAPI.setVoiceSession === 'function') {
      window.electronAPI.setVoiceSession(!!active);
    } else {
      console.warn('setVoiceSession preload üzerinden gelmedi — arka planda ses kısıtlaması önlenemez');
    }
  } catch (e) {}
}

function normalizeFilterText(text) {
  return String(text || '')
    .toLocaleLowerCase('tr-TR')
    .normalize('NFKD')
    .replace(/\p{M}/gu, '')
    // Dotless ı is intentionally preserved: mapping it to i would turn the
    // ordinary Turkish word "sıkıntı" into the profanity substring "sik".
}

const badWordsList = ['amk', 'amq', 'aq', 'oç', 'piç', 'yarak', 'yarrak', 'amcık', 'sik', 'sikerim', 'siktir', 'orospu', 'göt', 'pezevenk', 'fuck', 'shit', 'bitch', 'asshole', 'döl', 'dol', 'meme', 'yarak', 'yarrag', 'yaraq', 'yarraq', 'sg', 'siktir', 'sktir', 'am', 'kaltak', 'sürtük', 'pç'];
const normalizedBadWords = [...new Set(badWordsList.map(normalizeFilterText))];

function isSubsequence(shortText, longText) {
  let i = 0;
  for (const ch of longText) {
    if (ch === shortText[i]) i++;
    if (i === shortText.length) return true;
  }
  return shortText.length > 0 && i === shortText.length;
}

function levenshteinDistance(a, b, limit = 2) {
  if (Math.abs(a.length - b.length) > limit) return limit + 1;
  let previous = Array.from({ length: b.length + 1 }, (_, i) => i);
  for (let i = 1; i <= a.length; i++) {
    const current = [i];
    let rowMinimum = current[0];
    for (let j = 1; j <= b.length; j++) {
      const cost = a[i - 1] === b[j - 1] ? 0 : 1;
      current[j] = Math.min(current[j - 1] + 1, previous[j] + 1, previous[j - 1] + cost);
      rowMinimum = Math.min(rowMinimum, current[j]);
    }
    if (rowMinimum > limit) return limit + 1;
    previous = current;
  }
  return previous[b.length];
}

/** SFW matching intentionally errs on the side of blocking. */
function isProfaneText(text) {
  const normalized = normalizeFilterText(text);
  if (!normalized) return false;
  const compact = normalized.replace(/[^a-z0-9]+/g, '');
  const tokens = normalized.split(/[^a-z0-9]+/g).filter(Boolean);

  return normalizedBadWords.some((badWord) => {
    if (!badWord) return false;
    // Catches a profanity glued to another word or split by spaces/punctuation.
    const compactBadWord = badWord.replace(/[^a-z0-9]/g, '');
    const canMatchShortWord = compactBadWord.length >= 2 && badWord !== 'am';
    if ((badWord.length >= 3 || canMatchShortWord) && compact.includes(compactBadWord)) return true;
    // Keep the ordinary word "ama" clean, but still catch a punctuated "a.m".
    if (badWord === 'am' && /a[^a-z0-9]+m/i.test(normalized)) return true;
    return tokens.some((token) => {
      if (token === badWord) return true;
      // One/two character edits cover common typos and repeated letters.
      if (badWord.length >= 3 && token.length >= 3) {
        const typoLimit = badWord.length >= 6 ? 2 : 1;
        if (levenshteinDistance(token, badWord, typoLimit) <= typoLimit) return true;
      }
      // First/last-letter abbreviations such as "qy" for a longer profanity.
      return badWord.length >= 4 && token.length >= 2 && token.length < badWord.length &&
        token[0] === badWord[0] && token[token.length - 1] === badWord[badWord.length - 1] &&
        isSubsequence(token, badWord);
    });
  });
}

function filterProjection(text) {
  const compact = [];
  const originalIndexes = [];
  for (let i = 0; i < String(text || '').length; i++) {
    const normalizedChar = String(text[i])
      .toLocaleLowerCase('tr-TR')
      .normalize('NFKD')
      .replace(/\p{M}/gu, '');
    for (const ch of normalizedChar) {
      if (/^[a-z0-9]$/i.test(ch)) {
        compact.push(ch);
        originalIndexes.push(i);
      }
    }
  }
  return { compact: compact.join(''), originalIndexes };
}

function maskCensoredSegment(segment) {
  return String(segment || '').replace(/[^\s]/gu, '█');
}

function censorProfaneText(text) {
  if (typeof text !== 'string' || !isProfaneText(text)) return text;

  const ranges = [];
  const projection = filterProjection(text);
  normalizedBadWords.forEach((badWord) => {
    const compactBadWord = badWord.replace(/[^a-z0-9]/g, '');
    if (compactBadWord.length < 2) return;
    let from = 0;
    while (from < projection.compact.length) {
      const found = projection.compact.indexOf(compactBadWord, from);
      if (found === -1) break;
      const first = projection.originalIndexes[found];
      const last = projection.originalIndexes[found + compactBadWord.length - 1];
      const originalSegment = first !== undefined && last !== undefined ? text.slice(first, last + 1) : '';
      const isUnseparatedShortAm = badWord === 'am' && !/[^a-z0-9]/i.test(originalSegment);
      if (first !== undefined && last !== undefined && !isUnseparatedShortAm) {
        let rangeStart = first;
        let rangeEnd = last + 1;
        while (rangeStart > 0 && /[^\p{L}\p{N}\s]/u.test(text[rangeStart - 1])) rangeStart--;
        while (rangeEnd < text.length && /[^\p{L}\p{N}\s]/u.test(text[rangeEnd])) rangeEnd++;
        ranges.push([rangeStart, rangeEnd]);
      }
      from = found + compactBadWord.length;
    }
  });

  // A fuzzy typo/abbreviation may not contain the exact bad-word substring;
  // in that case mask only its original token, not the surrounding sentence.
  const tokenPattern = /[\p{L}\p{N}]+/gu;
  let tokenMatch;
  while ((tokenMatch = tokenPattern.exec(text))) {
    const hasExactRange = ranges.some(([start, end]) =>
      start >= tokenMatch.index && end <= tokenPattern.lastIndex
    );
    if (isProfaneText(tokenMatch[0]) && !hasExactRange) {
      ranges.push([tokenMatch.index, tokenPattern.lastIndex]);
    }
  }

  if (!ranges.length) return text;
  ranges.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const merged = [];
  ranges.forEach(([start, end]) => {
    const previous = merged[merged.length - 1];
    if (previous && start <= previous[1]) previous[1] = Math.max(previous[1], end);
    else merged.push([start, end]);
  });
  let result = text;
  for (let i = merged.length - 1; i >= 0; i--) {
    const [start, end] = merged[i];
    result = result.slice(0, start) + maskCensoredSegment(result.slice(start, end)) + result.slice(end);
  }
  return result;
}

function censoredTextHtml(text) {
  const safeText = escapeHtml(String(text || ''));
  const badge = `<span class="censored-badge" style="color:var(--danger);font-size:11px;font-style:italic;margin-left:6px;display:inline-flex;align-items:center;gap:3px;vertical-align:middle;">${uiIcon('shield', 12)}<span>Sansürlendi</span></span>`;
  return safeText ? `<span class="censored-text">${safeText}</span>${badge}` : badge;
}

// Arayüz simgeleri (emoji yerine): ts-ui.js renderer'dan sonra yüklenir,
// bu yüzden çağrı anında aranır.
function uiIcon(name, size = 16, strokeWidth = 2) {
  return (window.TSUI && typeof window.TSUI.icon === 'function') ? window.TSUI.icon(name, size, strokeWidth) : '';
}

// Oda başlığı: "# ad" düz metin, şifreli odada yanında kilit simgesi (emoji değil).
function setRoomTitle(titleEl) {
  if (!titleEl) return;
  titleEl.textContent = '# ' + state.roomName;
  if (state.cryptoKey) {
    const lock = document.createElement('span');
    lock.className = 'room-title-lock';
    lock.setAttribute('aria-label', t('room.encrypted'));
    lock.title = t('room.encrypted');
    lock.innerHTML = uiIcon('lock', 14);
    titleEl.appendChild(lock);
  }
}

function cleanText(text, isUsername = false) {
  if (!state.sfwMode || !text || typeof text !== 'string') return text;
  if (isProfaneText(text)) {
    if (isUsername) return "Anonim";
    return "Üzgünüm, belirlediğim güvenlik protokolleri gereği bu tür içerikler (küfür, argo veya +18) oluşturamıyorum. Daha nazik veya farklı bir konuda yardımcı olabilirim.";
  }
  return text;
}

async function loadAIFilter() {
  if (state.aiModel) return;
  
  if (window.nsfwjs) {
    state.aiModel = await window.nsfwjs.load();
    return;
  }
  
  return new Promise((resolve) => {
    const s1 = document.createElement('script');
    s1.src = 'https://cdn.jsdelivr.net/npm/@tensorflow/tfjs';
    s1.onload = () => {
      // Load image filter (nsfwjs)
      const s2 = document.createElement('script');
      s2.src = 'https://unpkg.com/nsfwjs';
      s2.onload = async () => {
        try { 
          state.aiModel = await window.nsfwjs.load(); 
          
          // Load text embeddings model
          const s3 = document.createElement('script');
          s3.src = 'https://cdn.jsdelivr.net/npm/@tensorflow-models/universal-sentence-encoder';
          s3.onload = async () => {
             try {
                state.useModel = await window.use.load();
                resolve();
             } catch(e) { resolve(); }
          };
          s3.onerror = resolve;
          document.head.appendChild(s3);
          
        } catch(e) { resolve(); }
      };
      s2.onerror = resolve;
      document.head.appendChild(s2);
    };
    s1.onerror = resolve;
    document.head.appendChild(s1);
  });
}

// Saklanacak değeri (tanımlayıcı / eski adres) döndürür; denetim çözülmüş
// resim üzerinde yapılır. Baytları henüz gelmemiş tanımlayıcı denetlenemez.
async function checkAvatar(base64Str) {
  const safeRef = safeAvatarRef(base64Str);
  const safeAvatar = safeAvatarUrl(safeRef);
  if (!safeRef || !safeAvatar || !state.sfwMode || !state.aiModel) return safeRef;
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = async () => {
      try {
        const preds = await state.aiModel.classify(img);
        const bad = preds.some(p => (p.className === 'Porn' || p.className === 'Hentai' || p.className === 'Sexy') && p.probability > 0.6);
        resolve(bad ? null : safeRef);
      } catch(e) { resolve(safeRef); }
    };
    img.onerror = () => resolve(safeRef);
    img.src = safeAvatar;
  });
}

const CHUNK_SIZE = 64 * 1024;
const MAX_DM_FILE_SIZE = 20 * 1024 * 1024;
// Room transfers have no hard size cap anymore (sender is warned instead, see
// sendFile/LARGE_ROOM_FILE_WARN_THRESHOLD). Receivers keep chunks in memory
// until the final Blob is created, so MAX_PENDING_ROOM_BYTES/FILES remain as
// the real memory-safety net regardless of any single file's size.
const LARGE_ROOM_FILE_WARN_THRESHOLD = 250 * 1024 * 1024;
const ROOM_FILE_WARN_SKIP_KEY = 'teamsync_skip_large_file_warning';
const MAX_PENDING_ROOM_BYTES = 300 * 1024 * 1024;
const MAX_PENDING_ROOM_FILES = 4;
const MAX_PENDING_DM_BYTES = 40 * 1024 * 1024;
const MAX_CONTROL_MESSAGE_SIZE = 512 * 1024;
const fileBuffer = new Map();
// Sohbette paylaşılan dosyaların blob URL'leri: revoke edilmezse dosyanın
// tüm içeriği uygulama kapanana kadar bellekte kalır (sohbet DOM'u
// temizlense bile). Odadan çıkarken topluca serbest bırakılır.
const chatBlobUrls = [];
function releaseChatBlobUrls() {
  chatBlobUrls.forEach(u => {
    try { URL.revokeObjectURL(u); } catch (e) {}
    // Koleksiyon kaydı da düşürülür, aksi halde Blob'lar registry'de asılı kalır.
    window.forgetChatMedia?.(u);
  });
  chatBlobUrls.length = 0;
}

// Bir dosyanın görsel olup olmadığını sağlam biçimde belirler.
// Bazı görseller boş/yanlış MIME ile gelir (panodan yapıştırma, uzantısız
// gönderim, application/octet-stream). Sadece MIME'a bakınca bunlar "dosya"
// sayılıp MOR .text-dl (yuvarlak kare) butonuyla gösteriliyordu; yuvarlak cam
// .dl-btn yerine. Bu yüzden MIME yetersizse dosya adı uzantısına da bakarız.
function isImageFile(name, mime) {
  if (mime && /^image\/(?!svg\+xml\b)/i.test(mime)) return true;
  return /\.(png|jpe?g|jfif|gif|webp|bmp|avif|ico|heic|heif|tiff?)$/i.test(name || '');
}

function isVideoFile(name, mime) {
  if (mime && mime.toLowerCase().startsWith('video/')) return true;
  return /\.(mp4|webm|mov|m4v|ogv)$/i.test(name || '');
}

// isImageFile ile aynı sebepten: Windows'ta dosya seçicisinden gelen
// PDF/metin dosyalarının .type'ı bazen boş gelir, bu yüzden uzantıya da bakılır.
function isPdfFile(name, mime) {
  if (mime && mime.toLowerCase() === 'application/pdf') return true;
  return /\.pdf$/i.test(name || '');
}

function isPreviewableFile(name, mime) {
  if (isPdfFile(name, mime)) return true;
  if (isVideoFile(name, mime)) return true;
  if (mime && /^text\//i.test(mime)) return true;
  return /\.(txt|md|markdown|csv|json|log|xml|ini|cfg|conf|ya?ml|js|mjs|ts|css|html?)$/i.test(name || '');
}

// Dosya kartındaki ikon: emoji yerine uygulamanın geri kalanıyla aynı
// tek renkli (stroke=currentColor) SVG dilini kullanır. Ofis türleri (pdf/
// doc/xls/ppt/metin) renksiz olduğu için ayrı ayrı ayırt edilemez; bu yüzden
// belirgin biçimi olan video/ses/arşiv ayrılır, geri kalanı tek bir "belge"
// ikonuna düşer.
function fileCardIcon(name, mime) {
  if (isVideoFile(name, mime)) {
    return '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2" y="4" width="20" height="16" rx="3"></rect><polygon points="10 8.5 16.5 12 10 15.5 10 8.5" fill="currentColor" stroke="none"></polygon></svg>';
  }
  if ((mime && mime.toLowerCase().startsWith('audio/')) || /\.(mp3|wav|flac|ogg|m4a|aac)$/i.test(name || '')) {
    return '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 18V5l12-2v13"></path><circle cx="6" cy="18" r="3"></circle><circle cx="18" cy="16" r="3"></circle></svg>';
  }
  if (/\.(zip|rar|7z|tar|gz)$/i.test(name || '')) {
    return '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="7" width="18" height="14" rx="2"></rect><path d="M3 7l3-4h5l1 2h6l3 4"></path><line x1="12" y1="7" x2="12" y2="21"></line></svg>';
  }
  return '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path><polyline points="14 2 14 8 20 8"></polyline><line x1="8" y1="13" x2="16" y2="13"></line><line x1="8" y1="17" x2="13" y2="17"></line></svg>';
}

let mqttClient = null;
let internetAnnounceInterval = null;

// Sinyalleşme yalnızca tek bir genel broker'a bağlıydı; o broker down,
// hız-sınırlı veya (kurumsal/ülke) engelli olduğunda hiçbir odaya girilemiyor
// ve reconnectPeriod sonsuza dek aynı ölü broker'ı zorluyordu. Artık sıralı bir
// yedek listesi var: aktif broker üst üste birkaç denemede yanıt vermezse
// otomatik olarak sıradakine geçilir. Tüm eşler AYNI deterministik sırayı
// denediği için tam bir kesintide hepsi aynı yedek broker'da yeniden buluşur.
const SIGNALING_BROKERS = [
  'wss://broker.emqx.io:8084/mqtt',
  'wss://broker.hivemq.com:8884/mqtt',
  'wss://test.mosquitto.org:8081/mqtt'
];
// Her yeni oturum (oda katılımı) bayat istemci geri çağrılarını ve bekleyen
// broker rotasyonlarını geçersiz kılmak için bu kimliği artırır.
let mqttSessionId = 0;

// ÇOKLU BROKER İSTEMCİSİ. Eskiden her istemci listeden TEK broker'a bağlanıyor,
// art arda 3 yeniden bağlanma denemesinde sıradakine geçiyor ve bir daha geri
// dönmüyordu. Broker gerçekten ölmese bile 3-4 saniyelik bir Wi-Fi kopması,
// uyku modu ya da tek seferlik bir zaman aşımı istemciyi kalıcı olarak yedek
// broker'a taşıyordu; karşı taraf ilk broker'da kaldığı için iki kişi FARKLI
// broker'larda kalıyor, ne DM ne arama sinyali (offer/answer/ICE) ulaşıyordu
// ("ikimiz de birbirimizi duymuyoruz, mesajlar da gitmiyor").
// Artık bütün broker'lara aynı anda bağlanılır, her yayın bağlı olan HER
// broker'a gider ve gelen kopyalar ayıklanır. En az bir ortak broker ayakta
// olduğu sürece iki taraf buluşur. Dışarıya mqtt.js istemcisinin kullanılan
// alt kümesi (publish/subscribe/unsubscribe/end/on/connected) sunulur, böylece
// çağıran kod değişmez. 'connect' yalnızca hiç bağlantı yokken ilk broker
// bağlandığında yayılır; sonradan bağlanan broker'lara abonelikler sessizce
// kopyalanır.
const MQTT_DEDUPE_MS = 2000; // oda hello'su 3 sn'de bir aynı içerikle gidiyor; bundan kısa olmalı
// Kopan broker'a yeniden bağlanma aralığı: başarısız her denemede ikiye
// katlanır. Sabit 2 sn'de broker.hivemq.com bir süre sonra bağlantıyı
// "Not authorized" ile reddetmeye başlıyor (hız sınırı) ve o broker oturum
// boyunca bir daha kullanılamıyordu.
const MQTT_RECONNECT_MIN_MS = 2000;
const MQTT_RECONNECT_MAX_MS = 30000;

function createMultiBrokerClient(tag, makeClientId) {
  const handlers = {};
  const subs = new Map();   // konu -> abonelik seçenekleri
  const seen = new Map();   // içerik özeti -> ilk görülme zamanı
  let anyConnected = false;
  let ended = false;

  const emit = (ev, ...args) => (handlers[ev] || []).forEach(fn => {
    try { fn(...args); } catch (e) { console.error(`MQTT [${tag}] ${ev} işleyicisi hata verdi:`, e); }
  });

  // Aynı mesaj her broker'dan bir kez gelir. Konu + baytların FNV-1a özeti ve
  // uzunluk anahtar olarak tutulur; kısa pencerede ikinci kopya yutulur.
  const isDuplicate = (topic, message) => {
    const now = Date.now();
    if (seen.size > 500) seen.forEach((ts, k) => { if (now - ts > MQTT_DEDUPE_MS) seen.delete(k); });
    let h = 2166136261;
    for (let i = 0; i < topic.length; i++) { h ^= topic.charCodeAt(i); h = Math.imul(h, 16777619); }
    const len = message ? message.length : 0;
    for (let i = 0; i < len; i++) { h ^= message[i]; h = Math.imul(h, 16777619); }
    const key = topic.length + ':' + len + ':' + (h >>> 0);
    const ts = seen.get(key);
    if (ts != null && now - ts < MQTT_DEDUPE_MS) return true;
    seen.set(key, now);
    return false;
  };

  const onlineCleanups = [];
  const wakeFns = [];
  const clients = SIGNALING_BROKERS.map((url) => {
    const c = mqtt.connect(url, {
      clientId: makeClientId(),
      keepalive: 60,
      // mqtt.js'in kendi yeniden bağlanması sabit aralıklı bir setInterval;
      // aralık sonradan değiştirilemiyor. Zamanlamayı aşağıda biz yönetiyoruz.
      reconnectPeriod: 0,
      connectTimeout: 6000
    });
    let retryDelay = MQTT_RECONNECT_MIN_MS;
    let retryTimer = null;
    c.on('close', () => {
      if (ended || retryTimer) return;
      retryTimer = setTimeout(() => {
        retryTimer = null;
        if (!ended && !c.connected) { try { c.reconnect(); } catch (e) {} }
      }, retryDelay);
      retryDelay = Math.min(retryDelay * 2, MQTT_RECONNECT_MAX_MS);
    });
    // İnternet geri gelince uzun beklemeyi atla. Dinleyici end() ile kaldırılır
    // (yoksa her odaya girişte biten istemciler bellekte kalıyordu).
    const onOnline = () => {
      if (ended || c.connected || !retryTimer) return;
      clearTimeout(retryTimer);
      retryTimer = null;
      retryDelay = MQTT_RECONNECT_MIN_MS;
      try { c.reconnect(); } catch (e) {}
    };
    window.addEventListener('online', onOnline);
    // Uykudan uyanış: soket çoğu zaman yarı açık kalır ve keepalive fark edene
    // kadar (~90 sn) "bağlı" görünür. Bekleyen denemeyi iptal et, gecikmeyi
    // sıfırla ve bağlıysa soketi düşür (close → hemen yeniden bağlanır).
    wakeFns.push(() => {
      if (ended) return;
      clearTimeout(retryTimer);
      retryTimer = null;
      retryDelay = MQTT_RECONNECT_MIN_MS;
      if (c.connected) { try { c.stream && c.stream.destroy(); } catch (e) {} }
      else { try { c.reconnect(); } catch (e) {} }
    });
    onlineCleanups.push(() => {
      window.removeEventListener('online', onOnline);
      clearTimeout(retryTimer);
      retryTimer = null;
    });
    c.on('connect', () => {
      retryDelay = MQTT_RECONNECT_MIN_MS;
      if (ended) { try { c.end(true); } catch (e) {} return; }
      console.log(`🔗 MQTT [${tag}] bağlandı: ${url}`);
      subs.forEach((opts, topic) => { try { c.subscribe(topic, opts); } catch (e) {} });
      if (!anyConnected) { anyConnected = true; emit('connect'); }
    });
    c.on('close', () => {
      if (ended) return;
      if (anyConnected && !clients.some(x => x.connected)) { anyConnected = false; emit('close'); }
    });
    c.on('error', (err) => {
      if (ended) return;
      console.warn(`MQTT [${tag}] ${url} hatası:`, err && err.message ? err.message : err);
    });
    c.on('message', (topic, message, packet) => {
      if (ended || isDuplicate(topic, message)) return;
      emit('message', topic, message, packet);
    });
    return c;
  });

  const live = () => clients.filter(c => c.connected);

  return {
    get connected() { return !ended && clients.some(c => c.connected); },
    // Ayarlar > Bağlantılar: hangi broker'a şu an bağlı olunduğu.
    brokers() { return SIGNALING_BROKERS.map((url, i) => ({ url, connected: !ended && !!clients[i].connected })); },
    on(ev, fn) { (handlers[ev] = handlers[ev] || []).push(fn); return this; },
    publish(topic, message, opts, cb) {
      if (typeof opts === 'function') { cb = opts; opts = undefined; }
      const targets = live();
      // Hiçbiri bağlı değilse mqtt.js'in çevrimdışı kuyruğuna bırak (eski davranış).
      (targets.length ? targets : clients).forEach(c => { try { c.publish(topic, message, opts || {}); } catch (e) {} });
      if (cb) setTimeout(() => cb(null), 0);
      return this;
    },
    subscribe(topic, opts, cb) {
      if (typeof opts === 'function') { cb = opts; opts = undefined; }
      const list = Array.isArray(topic) ? topic : [topic];
      list.forEach(t => subs.set(t, opts || { qos: 0 }));
      // Geri çağrı ilk onaylayan broker'da bir kez çağrılır. Hiçbiri bağlı
      // değilse çağrılmaz; abonelik bağlanınca uygulanır (çağıranlar zaten
      // zaman aşımıyla bekliyor).
      let done = false;
      const finish = (err, granted) => { if (!done) { done = true; if (cb) cb(err || null, granted); } };
      live().forEach(c => { try { c.subscribe(topic, opts || { qos: 0 }, finish); } catch (e) {} });
      return this;
    },
    unsubscribe(topic, opts, cb) {
      if (typeof opts === 'function') { cb = opts; opts = undefined; }
      const list = Array.isArray(topic) ? topic : [topic];
      list.forEach(t => subs.delete(t));
      live().forEach(c => { try { c.unsubscribe(topic); } catch (e) {} });
      if (cb) setTimeout(() => cb(null), 0);
      return this;
    },
    // Uykudan uyanınca: bağlı olmayan broker'lara beklemeden yeniden bağlan.
    nudge() {
      if (ended) return this;
      wakeFns.forEach(fn => fn());
      return this;
    },
    end(force) {
      ended = true;
      onlineCleanups.splice(0).forEach(fn => fn());
      clients.forEach(c => { try { c.end(force); } catch (e) {} });
      return this;
    }
  };
}

function setupInternetSignaling(roomId, myId, myName) {
  if (mqttClient) { try { mqttClient.end(true); } catch (e) {} }
  const session = ++mqttSessionId;

  const connectBroker = () => {
    if (session !== mqttSessionId) return; // oturum kapandı ya da yenilendi
    const client = createMultiBrokerClient('oda', () => 'sig-' + myId + '-' + Math.random().toString(16).slice(2, 8));
    mqttClient = client;

    client.on('connect', () => {
      if (mqttClient !== client) return; // bayat istemci geri çağrısı yok sayılır
    console.log('🌐 İnternet sunucusuna bağlanıldı (MQTT)');
    // qos:1 istenir: broker, publish tarafında QoS 1 ile gönderilen dosya/GIF
    // chunk'larını (teamsync/room/<id>/file) yine de min(pub,sub) kuralıyla
    // QoS 0'a düşürüp teslim ederdi — abonelik de QoS 1 istemeden publish'teki
    // QoS 1 hiçbir işe yaramaz.
    mqttClient.subscribe(`teamsync/room/${roomId}/#`, { qos: 1 });
    
    if (internetAnnounceInterval) clearInterval(internetAnnounceInterval);
    internetAnnounceInterval = setInterval(() => {
      if (mqttClient && mqttClient.connected) {
        mqttClient.publish(`teamsync/room/${roomId}/${myId}`, JSON.stringify({
          type: 'hello',
          id: myId,
          name: myName,
          // Kalıcı arkadaş kimliği (KNK-...): DM ve arkadaşlık istekleri
          // teamsync/user/<friendId>/events konusuna gider; oda içi oturum
          // UUID'siyle (myId) gönderilirse kimse dinlemediği için ulaşmaz.
          friendId: state.friendId || null,
          avatar: state.myAvatar || null,
          isRoomFounder: state.isRoomFounder,
          isModerator: state.moderators.has(myId),
          // Odaya giriş anı: kurucu ayrılınca halef "en erken giren" kuralıyla
          // seçilir; damga sahibinin kendisinden geldiği için herkeste aynıdır.
          joinedAt: state.joinedAt || 0,
          sfwMode: state.sfwMode,
          sfwChatBanEnabled: state.isRoomFounder ? !!state.sfwChatBanEnabled : undefined,
          sfwChatBanThreshold: state.isRoomFounder ? state.sfwChatBanThreshold : undefined,
          chatBannedIds: state.isRoomFounder ? Array.from(state.chatBannedIds || []) : undefined,
          turn: getShareableTurn(),
          // Yalnızca kurucu otoritesi taşınır: oda adı ve güncel yetkili
          // listesi kurucunun periyodik hello'suyla tüm katılımcılara (geç
          // katılanlar dahil) her 3 saniyede bir yayılır.
          roomName: state.isRoomFounder ? censorProfaneText(state.roomName) : undefined,
          moderators: state.isRoomFounder ? Array.from(state.moderators) : undefined,
          // Geç katılanların da öğrenmesi için kurucu otoritesiyle taşınan diğer
          // sunucu durumu: yasak listesi, susturulanlar ve ses bit hızı.
          bannedIds: state.isRoomFounder ? Array.from(state.bannedIds || []) : undefined,
          serverMutedIds: state.isRoomFounder ? Array.from(state.serverMutedIds || []) : undefined,
          audioBitrate: state.isRoomFounder ? getAudioBitrate() : undefined,
          // Durum + oynanan oyun (oda kutucukları için; eski istemciler yok sayar).
          presence: window.TSStatus ? window.TSStatus.roomPresence() : undefined,
        }));
      }
    }, 3000);

    // Broadcast a lobby-sync-request to get active lobbies from other players immediately!
    setTimeout(() => {
      broadcast({ type: 'lobby-sync-request' });
    }, 1000);
  });

    client.on('message', async (topic, message) => {
    if (mqttClient !== client) return; // bayat broker'dan gelen mesajları yut
    try {
      if (!message || message.length > MAX_CONTROL_MESSAGE_SIZE + CHUNK_SIZE) return;
      if (topic.endsWith('/file')) {
        const buf = new Uint8Array(message);
        let pipeIdx = -1;
        for (let i = 0; i < 100; i++) {
          if (buf[i] === 124) { // '|'
            pipeIdx = i;
            break;
          }
        }
        if (pipeIdx > 0) {
          const headerStr = new TextDecoder().decode(buf.slice(0, pipeIdx));
          const chunk = buf.slice(pipeIdx + 1);
          try {
            const header = JSON.parse(headerStr);
            const f = fileBuffer.get(header.id);
            if (f && header.fromId === f.peerId && chunk.length <= CHUNK_SIZE && f.received + chunk.length <= f.meta.size) {
              f.chunks.push(chunk);
              f.received += chunk.length;
              f.lastChunkAt = Date.now();
              updateFileProgress(header.id, f.received, f.meta.size);
            }
          } catch(err){}
        }
        return;
      }

      const data = JSON.parse(message.toString());
      if (!data || typeof data !== 'object' || Array.isArray(data) || typeof data.type !== 'string' || data.type.length > 64) return;
      if (typeof data.id !== 'string' || !isValidPeerId(data.id)) return;
      if (data.id === myId) return;
      
      if (data.type === 'hello') {
        // Kurucu iddiası doğrulanmadan kabul edilmez (bkz. acceptFounderClaim).
        const founderClaim = !!data.isRoomFounder && acceptFounderClaim(data.id);
        if (founderClaim && data.sfwMode) {
           if (!state.sfwMode) {
               state.sfwMode = true;
               loadAIFilter();
           }
        }
        if (founderClaim) {
          // Kurucunun otoritesi: oda adı ve yetkili listesi her hello'da
          // senkronize edilir — geç katılanlar da en geç 3 saniyede öğrenir.
          state.founderId = data.id;
          refreshUserRoleBadge(data.id);
          if (typeof data.sfwChatBanEnabled === 'boolean') state.sfwChatBanEnabled = data.sfwChatBanEnabled;
          if (Number.isFinite(data.sfwChatBanThreshold)) {
            state.sfwChatBanThreshold = Math.max(1, Math.min(100, Math.floor(data.sfwChatBanThreshold)));
          }
          if (Array.isArray(data.chatBannedIds)) state.chatBannedIds = new Set(data.chatBannedIds.filter(isValidPeerId).slice(0, 200));
          if (!state.isRoomFounder && data.roomName && state.roomName !== data.roomName) {
            state.roomName = state.sfwMode ? censorProfaneText(data.roomName) : data.roomName;
            const titleEl = document.getElementById('room-title');
            setRoomTitle(titleEl);
          }
          if (Array.isArray(data.moderators)) {
            const incoming = new Set(data.moderators.filter(isValidPeerId).slice(0, 200));
            const changed = incoming.size !== state.moderators.size || [...incoming].some(id => !state.moderators.has(id));
            if (changed) {
              const affected = new Set([...incoming, ...state.moderators]);
              state.moderators = incoming;
              affected.forEach(id => refreshUserRoleBadge(id));
              if (state.myId && affected.has(state.myId)) updateFounderMenuVisibility();
            }
          }
          // Yasak listesi (item 3) ve susturulanlar (item 5): kurucu otoritesiyle
          // eşitlenir. Yasaklıysam anında düşürülürüm.
          if (Array.isArray(data.bannedIds)) {
            state.bannedIds = new Set(data.bannedIds.filter(isValidPeerId).slice(0, 200));
            if (state.bannedIds.has(state.myId)) {
              disconnectApp();
              document.getElementById('error-text').textContent = "Bu sunucudan kalıcı olarak yasaklandınız.";
              document.getElementById('error-modal').classList.remove('hidden');
            }
          }
          if (Array.isArray(data.serverMutedIds)) {
            state.serverMutedIds = new Set(data.serverMutedIds.filter(isValidPeerId).slice(0, 200));
            const iAmMuted = state.serverMutedIds.has(state.myId);
            // Kurucu susturması değiştiyse efektif durumu güncelle; kendi
            // tercihim (selfMicOn) korunur, susturma kalkınca geri uygulanır.
            if (iAmMuted !== !!state.serverMuted) {
              state.serverMuted = iAmMuted;
              applyMicState();
            }
          }
          // Ses bit hızı (item 7): kurucu değeriyle eşitlenir ve uygulanır.
          if (typeof data.audioBitrate === 'number' && data.audioBitrate !== state.audioBitrate) {
            state.audioBitrate = data.audioBitrate;
            applyAudioBitrateToPeers();
          }
        }
        applySharedTurn(data.turn);
        handlePeerDiscovered({ id: data.id, name: data.name, ip: 'internet', avatar: data.avatar, isFounder: data.isRoomFounder, isModerator: data.isModerator, friendId: data.friendId, joinedAt: data.joinedAt, plat: data.plat });
        if (data.presence && window.TSStatus) window.TSStatus.ingestRoomPresence(data.id, data.presence);
      } else if (data.type === 'signal' && data.target === myId) {
        let peer = state.peers.get(data.id);
        if (!peer) {
          await handlePeerDiscovered({ id: data.id, name: data.name || 'Bilinmeyen', ip: 'internet', avatar: data.avatar, isFounder: data.isRoomFounder });
          peer = state.peers.get(data.id);
        }
        if (peer) {
          peer.ip = 'internet';
          peer.lastSeen = Date.now();
          handleSignal(data.id, 'internet', data.signal);
        }
      } else if (data.type === 'room-broadcast' || data.type === 'room-private') {
        if (!data.payload || typeof data.payload !== 'object' || Array.isArray(data.payload)
          || (data.type === 'room-private' && data.target !== myId)) return;
        console.log('📥 MQTT Broadcast alındı:', data.id, data.payload.type, data.payload);
        const peer = state.peers.get(data.id);
        if (peer) peer.lastSeen = Date.now();
        handleDataMessage(data.id, data.payload, 'mqtt');
      }
    } catch(e) {}
  });
  };

  connectBroker();
}

// Oda kimliğini bilen herkes (şifreyi bilmese bile) hello'da isRoomFounder:true
// gönderebilir. Eskiden bu iddia koşulsuz kabul ediliyordu: sahte "kurucu" tek
// bir hello ile herkesi yasaklayabiliyor/atabiliyor/susturabiliyordu — gerçek
// kurucunun kendi istemcisi bile founderId'yi saldırgana çeviriyordu.
// Kural: ben kurucuysam başka iddia geçersiz (devir transfer_ownership ile
// olur ve eski kurucu önce kendi bayrağını indirir); henüz kurucu bilinmiyorsa
// ya da iddia eden zaten kurucuysa kabul; bilinen kurucu odadan ayrıldıysa
// (halef seçimi yerelde yapılır, bkz. handleFounderLeft) yeni iddia kabul.
function acceptFounderClaim(id) {
  if (!isValidPeerId(id) || id === state.myId) return false;
  if (state.isRoomFounder) return false;
  if (!state.founderId || state.founderId === id) return true;
  return !state.peers.has(state.founderId);
}

function sendInternetSignal(targetId, signal) {
  if (mqttClient && mqttClient.connected) {
    mqttClient.publish(`teamsync/room/${state.room}/${targetId}`, JSON.stringify({
      type: 'signal',
      id: state.myId,
      name: state.myName,
      target: targetId,
      signal: signal
    }));
  }
}

async function handleSignal(id, ip, signal) {
  if (!id || id === state.myId) return;
  let peer = state.peers.get(id);
  if (!peer) {
    console.log(`📨 Signal received but peer not found, creating peer connection for id=${id}, ip=${ip}`);
    await handlePeerDiscovered({ id: id, name: 'Bilinmeyen Arkadaş', ip: ip });
    peer = state.peers.get(id);
    if (!peer) return;
  }
  // KRİTİK: Aynı sinyal iki kanaldan (UDP + MQTT) neredeyse aynı anda
  // gelebilir. handleSignal async olduğu için iki işleme iç içe girip
  // signalingState'i bozuyor ve answer üretimi InvalidStateError ile
  // çöküyordu. Sinyalleri peer başına SIRAYLA işliyoruz.
  peer.signalChain = (peer.signalChain || Promise.resolve())
    .then(() => processSignal(id, ip, signal))
    .catch(e => console.error('Signal chain error:', e && e.message ? e.message : e));
  return peer.signalChain;
}

// Teredo (2001:0::/32), link-local (fe80::) ve loopback ICE adayları hem
// gönderilirken hem alınırken elenir. Bunlar iki eş arasında gerçek bir yol
// oluşturamaz ama iki ciddi zarar veriyorlar:
//  - TURN CreatePermission bu adreslere izin isteyince sunucu hata (saha
//    loglarında code=600) dönebiliyor ve Chromium hatada TÜM TURN bağlantısını
//    buduyor ("pruned connection") — tek bir çöp aday, WARP altında tek
//    çalışan yol olan kendi relay tahsisimizi öldürüyor (TURN üzerinden
//    inen veri kendi açtığımız soketten geldiği için VPN'in bozduğu
//    dışarıdan-içeri yönünden etkilenmeyen TEK yol relay'dir);
//  - ICE kontrol matrisini şişirip kurulumUu yavaşlatıyorlar (kullanıcıda
//    Radmin/WSL/Teredo gibi bir sürü sanal arayüz var).
function isJunkIceCandidate(cand) {
  const line = ((cand && cand.candidate) || '').toLowerCase();
  if (!line) return false;
  const addr = line.split(' ')[4] || '';
  if (addr.startsWith('127.') || addr === '::1') return true;       // loopback
  if (addr.startsWith('fe80:')) return true;                        // link-local
  if (addr.startsWith('2001:0:') || addr.startsWith('2001:0000:')) return true; // Teredo
  return false;
}

// NAT DAVRANIŞI: relay'in gerçekten ŞART olup olmadığına karar veren ölçüm.
//
// Yalnızca adresin CGNAT aralığında olmasına bakmak YANLIŞ bir ölçüttü:
// taşıyıcı NAT'ların çoğu endpoint-independent (cone) çalışır ve bu
// durumda delik açma (hole punching) gayet kurulur — relay'e zorlamak
// boşuna bant genişliği ve gecikme demekti. Belirleyici olan, aynı yerel
// porttan FARKLI STUN sunucularına çıkarken dış portun DEĞİŞİP değişmediği:
// değişiyorsa NAT simetriktir, karşı taraf bize hiçbir zaman doğru porttan
// ulaşamaz ve tek yol relay olur.
//
// getIceServers() bilerek İKİ FARKLI sağlayıcıdan STUN veriyor; bu yüzden
// tek bir toplama turu ölçüm için yeterli: cone NAT'ta iki sunucu da aynı
// dış adres/portu görür (Chromium ikisini tek adaya indirger), simetrik
// NAT'ta aynı yerel porta (rport) karşılık iki FARKLI dış port çıkar.
function parseSrflxCandidate(line) {
  const m = /^candidate:\S+ \d+ \S+ \d+ (\S+) (\d+) typ srflx(?:.* rport (\d+))?/.exec(line || '');
  if (!m) return null;
  return { address: m[1], port: m[2], rport: m[3] || '' };
}

// 100.64.0.0/10 (RFC 6598) = taşıyıcı sınıfı NAT. Tek başına relay gerekçesi
// DEĞİL (yukarıya bakın), ama tanı mesajlarını isabetli kılar: kullanıcı
// bağlanamadığında sebebin operatör NAT'ı olduğunu söyleyebilelim.
function isCgnatAddress(addr) {
  const m = /^(\d{1,3})\.(\d{1,3})\./.exec(addr || '');
  return !!m && Number(m[1]) === 100 && Number(m[2]) >= 64 && Number(m[2]) <= 127;
}

// Toplanan her srflx adayını yerel portuna göre gruplar. Aynı yerel port
// için iki farklı dış port görülürse NAT simetriktir.
function noteNatBehaviourFromCandidate(cand) {
  const parsed = parseSrflxCandidate((cand && cand.candidate) || '');
  if (!parsed) return;

  if (!state.cgnatDetected && isCgnatAddress(parsed.address)) {
    state.cgnatDetected = true;
    console.log('📶 Taşıyıcı NAT (CGNAT) adresi: ' + parsed.address +
      ' — dışarıdan erişilemez, port yönlendirme işe yaramaz.');
  }

  if (state.symmetricNatDetected || !parsed.rport) return;
  if (!state.srflxByLocalPort) state.srflxByLocalPort = {};
  const seen = state.srflxByLocalPort[parsed.rport];
  if (!seen) {
    state.srflxByLocalPort[parsed.rport] = parsed.port;
    return;
  }
  if (seen === parsed.port) return; // aynı eşleme: cone NAT

  state.symmetricNatDetected = true;
  const hasTurn = getIceServers().some(s => iceEntryHasTurn(s));
  console.warn('🚧 SİMETRİK NAT algılandı (yerel port ' + parsed.rport + ' → dış port ' +
    seen + ' ve ' + parsed.port + ') — doğrudan P2P kurulamaz, ' +
    (hasTurn ? 'TURN relay önceliklendirilecek' : 'TURN YOK, bağlantı kurulamayabilir'));
  showToast(hasTurn ? t('toast.warpDetectedWithTurn') : t('toast.warpDetectedNoTurn'), 'warn');
}

async function processSignal(id, ip, signal) {
  if (!isValidPeerId(id) || !signal || typeof signal !== 'object' || Array.isArray(signal)
      || typeof signal.type !== 'string' || signal.type.length > 32
      || !['offer', 'answer', 'ice', 'restart-req'].includes(signal.type)) return;
  if ((signal.sdp && (typeof signal.sdp !== 'object' || typeof signal.sdp.sdp !== 'string' || signal.sdp.sdp.length > 1_000_000))
      || (signal.candidate && JSON.stringify(signal.candidate).length > 100_000)) return;
  const peer = state.peers.get(id);
  if (!peer || !peer.pc) return;
  peer.lastSeen = Date.now();
  if (!peer.ip) peer.ip = ip;
  if (!peer.iceQueue) peer.iceQueue = [];

  console.log(`📨 Signal received from ${peer.name}: ${signal.type}, ip=${ip}`);

  try {
    if (signal.type === 'offer') {
      // Aynı offer'ın kopyası (iki kanaldan veya karşı tarafın tekrar denemesi):
      // yeniden uygulamak yerine mevcut cevabı (answer) TEKRAR GÖNDER.
      // Karşı taraf ilk cevabı kaçırmış olabilir (MQTT aboneliği geç kuruldu,
      // paket düştü vs.) — sadece atlamak kalıcı kilitlenme yaratıyor.
      if (peer.pc.signalingState === 'stable' && peer.pc.remoteDescription &&
          peer.pc.remoteDescription.sdp === signal.sdp.sdp) {
        if (peer.pc.localDescription && peer.pc.localDescription.type === 'answer') {
          console.log('Duplicate offer: mevcut answer + adaylar tekrar gönderiliyor.');
          sendSignalToPeer(id, { type: 'answer', sdp: peer.pc.localDescription });
          (peer.localCandidates || []).forEach(c => sendSignalToPeer(id, { type: 'ice', candidate: c }));
        }
        return;
      }
      // Update peer IP to the one the signal came from
      peer.ip = ip;
      if (peer.pc.signalingState !== 'stable') {
        console.warn('Received offer but signaling state is:', peer.pc.signalingState, '- rolling back');
        await peer.pc.setLocalDescription({ type: 'rollback' });
      }
      await peer.pc.setRemoteDescription(new RTCSessionDescription(signal.sdp));
      // Karşı taraf ekran sesi için fazladan bir ses m-line'ı gönderdiyse o
      // transceiver burada oluşmuştur; sahipleniyoruz ve 'recvonly'den
      // 'sendrecv'e çekiyoruz (kendi ekran sesimizi de yollayabilelim).
      // Eski sürümden gelen offer'da fazladan m-line YOKTUR → null döner,
      // her şey eskisi gibi çalışmaya devam eder.
      adoptScreenAudioTransceiver(peer);
      const answer = await peer.pc.createAnswer();
      answer.sdp = applyAudioSdpParams(answer.sdp);
      await peer.pc.setLocalDescription(answer);
      sendSignalToPeer(id, { type: 'answer', sdp: answer });
      // Biz zaten ekran paylaşıyorsak sesi yeni kurulan kanala ilet.
      pushScreenAudioIfSharing(peer);
      // Process queued candidates
      while (peer.iceQueue.length) {
        await peer.pc.addIceCandidate(peer.iceQueue.shift());
      }
    } else if (signal.type === 'restart-req') {
      // Initiator olmayan taraf bağlantı kopukluğu fark etti; offer'ı biz üretiriz.
      if (peer.isInitiator) attemptIceRestart(id);
    } else if (signal.type === 'answer') {
      if (peer.pc.signalingState === 'have-local-offer') {
        await peer.pc.setRemoteDescription(new RTCSessionDescription(signal.sdp));
        // Process queued candidates
        while (peer.iceQueue.length) {
          await peer.pc.addIceCandidate(peer.iceQueue.shift());
        }
      } else {
        console.warn('Received answer but signaling state is:', peer.pc.signalingState, '(muhtemelen çift kanal kopyası, atlandı)');
      }
    } else if (signal.type === 'ice') {
      if (signal.candidate) {
        // Skip null end-of-candidate marker to prevent RTCIceCandidate construction errors
        if (signal.candidate.sdpMid === null && signal.candidate.sdpMLineIndex === null && !signal.candidate.candidate) {
          return;
        }
        if (isJunkIceCandidate(signal.candidate)) return; // çöp aday (teredo/loopback/link-local)
        try {
          const iceCand = new RTCIceCandidate(signal.candidate);
          if (peer.pc.remoteDescription && peer.pc.remoteDescription.type) {
            await peer.pc.addIceCandidate(iceCand);
          } else {
            peer.iceQueue.push(iceCand);
          }
        } catch (err) {
          console.warn('Failed to parse candidate:', err, signal.candidate);
        }
      }
    }
  } catch (e) {
    console.error('Signal handle error:', e && e.message ? e.message : e, '(signal:', signal.type + ', state:', peer.pc.signalingState + ')');
  }
}

async function setupCrypto(password) {
  if (!password) return null;
  const enc = new TextEncoder();
  const keyMaterial = await window.crypto.subtle.importKey(
    'raw', enc.encode(password), { name: 'PBKDF2' }, false, ['deriveBits', 'deriveKey']
  );
  return window.crypto.subtle.deriveKey(
    { name: 'PBKDF2', salt: enc.encode('teamsync-salt'), iterations: 100000, hash: 'SHA-256' },
    keyMaterial, { name: 'AES-GCM', length: 256 }, true, ['encrypt', 'decrypt']
  );
}

async function encryptMsg(text, key) {
  if (!key) return null;
  const iv = window.crypto.getRandomValues(new Uint8Array(12));
  const enc = new TextEncoder();
  const cipher = await window.crypto.subtle.encrypt({ name: 'AES-GCM', iv }, key, enc.encode(text));
  return { cipher: Array.from(new Uint8Array(cipher)), iv: Array.from(iv) };
}

async function decryptMsg(data, key) {
  if (!key) return null;
  try {
    const dec = await window.crypto.subtle.decrypt(
      { name: 'AES-GCM', iv: new Uint8Array(data.iv) }, key, new Uint8Array(data.cipher)
    );
    return new TextDecoder().decode(dec);
  } catch (e) { return null; }
}

function getAvatarHash(base64Str) {
  if (!base64Str) return null;
  let hash = 0;
  for (let i = 0; i < base64Str.length; i++) {
    hash = ((hash << 5) - hash) + base64Str.charCodeAt(i);
    hash |= 0;
  }
  return Math.abs(hash).toString(36);
}

// Global Functions for Account Management
window.getAccounts = async function() {
  try {
    const data = await window.electronAPI.loadAccounts();
    return data || [];
  } catch (e) {
    return [];
  }
};

// "Eski tip" (yalnızca bu cihazdaki) hesap listesine girecek kayıtlar: sunucuya
// taşınmış profillerin yedeği ve sunucu hesaplarının yerel yansıması hariç.
window.isListedLegacyAccount = function(acc) {
  return !!(acc && acc.id && !acc.migrated && !acc.cloudMirror);
};

window.saveAccounts = async function(accounts) {
  try {
    await window.electronAPI.saveAccounts(accounts);
  } catch (e) {}
};

window.updateAccountInList = async function(profile) {
  const accounts = await getAccounts();
  const idx = accounts.findIndex(acc => acc.id === profile.id);
  const isDefault = idx !== -1 ? accounts[idx].isDefault : false;
  const accData = { ...profile, isDefault };
  // Sunucuya taşınmış eski profilin işareti korunur (yedek olarak kalır ama
  // "Eski tip" listesinde bir daha görünmez).
  if (idx !== -1 && accounts[idx].migrated) {
    accData.migrated = true;
    accData.migratedAt = accounts[idx].migratedAt;
  }
  // Sunucu hesabının yerel yansıması eski tip hesap değildir; cihaz satırı
  // silinince "Eski tip" diye geri gelmesin.
  if (typeof state !== 'undefined' && state.accountKind === 'cloud') accData.cloudMirror = true;
  else if (idx !== -1 && accounts[idx].cloudMirror && !accData.migrated) accData.cloudMirror = true;
  if (idx !== -1) {
    accounts[idx] = accData;
  } else {
    accounts.push(accData);
  }
  await saveAccounts(accounts);
};

window.deleteAccount = async function(id) {
  let accounts = await getAccounts();
  accounts = accounts.filter(acc => acc.id !== id);
  await saveAccounts(accounts);
  
  // If we deleted the active profile, clear active profile
  const activeProfileStr = localStorage.getItem('teamsync_profile');
  if (activeProfileStr) {
    try {
      const activeProfile = JSON.parse(activeProfileStr);
      if (activeProfile.id === id) {
        localStorage.removeItem('teamsync_profile');
      }
    } catch(e){}
  }

  // Silinen hesap "ana hesap" olarak sabitlenmişse pini de temizle.
  try {
    const pinned = JSON.parse(localStorage.getItem('teamsync_default_account'));
    if (pinned && pinned.type === 'legacy' && pinned.id === id) {
      localStorage.removeItem('teamsync_default_account');
    }
  } catch (e) {}
};

window.loginWithAccount = function(acc) {
  // Eski tip profil: yalnızca bu cihazdaki accounts.json'da yaşar, Supabase
  // hesabı yoktur. Bayrak, profil kaydının bulut hesabına yazılmasını önler.
  state.accountKind = 'legacy';
  state.myUsername = null; // yerel (eski tip) hesapların benzersiz kullanıcı adı yok
  document.getElementById('my-username')?.classList.add('hidden');
  state.deviceSlot = null;
  state.myName = acc.name;
  state.friendId = acc.id;
  switchDMAccount();
  if (window.TSProfile && acc.profileExt) window.TSProfile.importExt(acc.profileExt);
  state.myAvatar = safeAvatarRef(acc.avatar);
  state.myAvatarHash = acc.avatarHash || null;
  state.friends = acc.friends || {};
  state.friendRequests = acc.requests || [];

  // Set in localStorage as active profile
  localStorage.setItem('teamsync_profile', JSON.stringify({
    name: state.myName,
    id: state.friendId,
    avatar: state.myAvatar,
    avatarHash: state.myAvatarHash,
    friends: state.friends,
    requests: state.friendRequests
  }));
  
  document.getElementById('display-name').textContent = state.myName;
  document.getElementById('my-friend-id').textContent = state.friendId;
  
  if (safeAvatarUrl(state.myAvatar)) {
    document.getElementById('my-avatar-img').src = safeAvatarUrl(state.myAvatar);
    document.getElementById('my-avatar-img').style.display = 'block';
    document.getElementById('my-avatar-default').style.display = 'none';
  } else {
    document.getElementById('my-avatar-img').style.display = 'none';
    // 'block' varsayılan SVG'yi sol üste yapıştırıyordu — .profile-avatar'ın
    // flex ortalaması ancak display:flex ile korunur
    document.getElementById('my-avatar-default').style.display = 'flex';
  }
  
  document.getElementById('step-auth').classList.add('hidden');
  document.getElementById('step-accounts').classList.add('hidden');
  document.getElementById('step-name').classList.add('hidden');
  document.getElementById('step-action').classList.remove('hidden');
  document.querySelector('.login-card').classList.add('expanded');

  renderFriends();
  setupGlobalMQTT();
};

window.renderAccountsList = async function() {
  const container = document.getElementById('accounts-list');
  if (!container) return;
  container.innerHTML = '';
  
  const accounts = await getAccounts();
  if (accounts.length === 0) {
    // Show step-name to create first account
    document.getElementById('step-accounts').classList.add('hidden');
    document.getElementById('step-name').classList.remove('hidden');
    document.getElementById('btn-back-accounts').classList.add('hidden');
    return;
  }
  
  accounts.forEach(acc => {
    const row = document.createElement('div');
    row.className = 'account-row';
    
    let avatarHtml = `<div class="account-row-avatar">${uiIcon('user', 20)}</div>`;
    const safeAccountAvatar = safeAvatarUrl(acc.avatar);
    if (safeAccountAvatar) {
      avatarHtml = `<img class="account-row-avatar" src="${escapeHtml(safeAccountAvatar)}" />`;
    }
    
    row.innerHTML = `
      ${avatarHtml}
      <div class="account-row-info">
        <div class="account-row-name">${escapeHtml(acc.name)}</div>
        <div class="account-row-id">${escapeHtml(acc.id)}</div>
      </div>
      <div class="account-row-actions">
        <label class="account-row-checkbox-label" onclick="event.stopPropagation();">
          <input type="checkbox" class="default-chk" ${acc.isDefault ? 'checked' : ''} />
          ${escapeHtml(t('accpick.auto'))}
        </label>
        <button class="account-row-delete-btn" title="${escapeHtml(t('accpick.delete'))}" aria-label="${escapeHtml(t('accpick.delete'))}" onclick="event.stopPropagation();">${uiIcon('trash', 16)}</button>
      </div>
    `;
    
    const accountTrashButton = row.querySelector('.account-row-delete-btn');
    if (accountTrashButton) accountTrashButton.innerHTML = trashIconSvg();

    // Checkbox toggle handler
    const chk = row.querySelector('.default-chk');
    chk.onchange = async (e) => {
      e.stopPropagation();
      const accountsList = await getAccounts();
      accountsList.forEach(a => {
        if (a.id === acc.id) a.isDefault = chk.checked;
        else if (chk.checked) a.isDefault = false; // Only one default account
      });
      await saveAccounts(accountsList);
      await renderAccountsList();
    };
    
    // Delete button handler
    const delBtn = row.querySelector('.account-row-delete-btn');
    delBtn.onclick = async (e) => {
      e.stopPropagation();
      if (await window.showConfirm(t('accpick.delete'), t('accpick.deleteConfirm', { name: acc.name || t('accpick.anon') }))) {
        await deleteAccount(acc.id);
        await renderAccountsList();
      }
    };
    
    // Click row to login
    row.onclick = () => {
      loginWithAccount(acc);
    };
    
    container.appendChild(row);
  });
};

// Aynı hesap iki cihazda açıkken her saveProfile kendi bellekteki arkadaş
// listesini buluta olduğu gibi yazıyordu: dizüstünde eklenen arkadaş, tepside
// açık duran masaüstünün bir sonraki kaydında siliniyordu. Artık son eşitlenen
// liste (taban) hatırlanır ve yazmadan önce buluttaki güncel listeyle üç yönlü
// birleştirilir: öbür cihazın eklediği/çıkardığı korunur, bu cihazın
// eklediği/çıkardığı uygulanır. Her iki yerde olan arkadaşın yerel kaydı geçer.
function mergeFriendMaps(baseIds, server, local) {
  const base = new Set(baseIds || Object.keys(local || {}));
  const out = {};
  Object.keys(local || {}).forEach(id => {
    if (base.has(id) && !(id in server)) return; // öbür cihazda çıkarıldı
    out[id] = local[id];
  });
  Object.keys(server || {}).forEach(id => {
    if (id in out || base.has(id)) return; // bu cihazda çıkarıldı
    out[id] = server[id];                  // öbür cihazda eklendi
  });
  return out;
}
window.setFriendSyncBase = friends => { state.friendSyncBase = Object.keys(friends || {}); };

async function saveProfile() {
  const profileData = {
    name: state.myName,
    id: state.friendId,
    avatar: state.myAvatar,
    avatarHash: state.myAvatarHash,
    friends: state.friends,
    requests: state.friendRequests,
    // Zengin profil (bio, arka plan, çerçeve...): js/profile.js
    profileExt: window.TSProfile ? window.TSProfile.exportExt() : undefined
  };
  localStorage.setItem('teamsync_profile', JSON.stringify(profileData));
  await updateAccountInList(profileData);
  // Eski tip hesap açıkken bulut hesabına ve cihaz hesap listesine yazılmaz:
  // önceki oturumdan kalan Supabase oturumu başka bir hesaba ait olabilir.
  const isCloud = state.accountKind === 'cloud';
  if (isCloud && window.syncActiveDeviceAccount) window.syncActiveDeviceAccount();
  renderFriends();

  if (supabaseClient && isCloud) {
    try {
      const { data: { session } } = await supabaseClient.auth.getSession();
      if (session) {
        try {
          const { data: row } = await supabaseClient.from('profiles')
            .select('friends').eq('id', session.user.id).single();
          if (row && row.friends && typeof row.friends === 'object') {
            const merged = mergeFriendMaps(state.friendSyncBase, row.friends, state.friends);
            const changed = Object.keys(merged).length !== Object.keys(state.friends).length
              || Object.keys(merged).some(id => !(id in state.friends));
            state.friends = merged;
            if (changed) {
              localStorage.setItem('teamsync_profile', JSON.stringify({ ...profileData, friends: merged }));
              renderFriends();
            }
          }
        } catch (e) { console.warn('[profil] buluttaki arkadaş listesi okunamadı', e); }
        // Sunucuya yalnızca metin: avatar = eski kova adresi (eski sürüm
        // arkadaşlar için, resim değişene dek) ya da null. Resim verisi asla.
        await supabaseClient.from('profiles').update(serverSafeProfileRow({
          name: state.myName,
          avatar: window.TSProfileMedia ? window.TSProfileMedia.serverAvatar() : null,
          friends: state.friends,
          requests: state.friendRequests,
          updated_at: new Date().toISOString()
        })).eq('id', session.user.id);
        window.setFriendSyncBase(state.friends);
      }
    } catch (e) {
      console.error("Supabase profile sync error:", e);
    }
  }
}

// Profil görselleri sunucuya YÜKLENMEZ (eski Supabase Storage yüklemesi
// kaldırıldı): bu cihazda saklanır, arkadaşlara P2P gider (js/profile-media.js).
// `profiles` satırına yazılan her şey bu korumadan geçer: data:/blob: ile
// başlayan ya da makul adres uzunluğunu aşan metinler atılır + uyarı.
function serverSafeProfileRow(row) {
  if (window.TSProfileMedia) return window.TSProfileMedia.serverSafe(row, 'profiles');
  const out = { ...row };
  if (typeof out.avatar === 'string' && !/^https:\/\//.test(out.avatar)) out.avatar = null;
  if (out.friends) {
    out.friends = Object.fromEntries(Object.entries(out.friends).map(([id, f]) => [id, f && typeof f === 'object' && typeof f.avatar === 'string' && f.avatar.length > 2048 ? { ...f, avatar: null } : f]));
  }
  return out;
}

// DM geçmişi hesap başına ayrı anahtarda tutulur. Eskiden tek bir
// 'teamsync_dms' anahtarı vardı: aynı cihazdaki ikinci hesap, ortak bir
// arkadaşla olan sohbette ilk hesabın mesajlarını kendi mesajı gibi görüyordu.
const LEGACY_DM_KEY = 'teamsync_dms';
const dmStorageKey = id => `teamsync_dms_${id}`;
let dmsLoadedFor = null;

function loadDMs() {
  const id = state.friendId || '';
  dmsLoadedFor = id;
  state.dms = {};
  if (!id) return;
  let raw = localStorage.getItem(dmStorageKey(id));
  if (raw == null) {
    // Eski ortak geçmiş, onu ilk açan hesaba taşınır.
    const legacy = localStorage.getItem(LEGACY_DM_KEY);
    if (legacy) {
      raw = legacy;
      try {
        localStorage.setItem(dmStorageKey(id), legacy);
        localStorage.removeItem(LEGACY_DM_KEY);
      } catch (e) {}
    }
  }
  if (raw) {
    try { state.dms = JSON.parse(raw) || {}; } catch (e) { state.dms = {}; }
  }
}

// Hesap değişince (giriş, çıkış, yeni hesap) o hesabın geçmişi yüklenir.
function switchDMAccount() {
  if (dmsLoadedFor === (state.friendId || '')) return;
  state.activeDM = null;
  loadDMs();
}
window.switchDMAccount = switchDMAccount;

function saveDMs() {
  // DM geçmişi (base64 dosya içerikleriyle birlikte) sınırsız büyüyordu:
  // hem bellekte hem localStorage'da (~10MB kota). Arkadaş başına son 100
  // mesaj tutulur; kota yine dolarsa en eski dosya/görsel içerikleri
  // düşürülür (metin mesajlarına dokunulmaz).
  // Mesaj yedeği (js/msg-backup.js) geri yüklemesi için metin sınırı 1000'e
  // çıktı (metin küçüktür); dosya/görsel İÇERİĞİ yine yalnızca arkadaş başına
  // en yeni 100 medya mesajında tutulur, daha eskilerin içeriği düşülür.
  const DM_LIMIT = 1000;
  const DM_MEDIA_LIMIT = 100;
  if (!state.friendId) return;
  if (dmsLoadedFor !== state.friendId) {
    // Hesap kimliği yükleme kancası dışında bir yoldan değiştiyse: hesapsız
    // açılışta biriken mesajlar yeni hesabın geçmişine katılır; başka bir
    // hesabın bellekteki geçmişi ise bu hesaba yazılmaz.
    const carry = dmsLoadedFor === '' ? state.dms : {};
    loadDMs();
    Object.keys(carry).forEach(fId => {
      state.dms[fId] = (state.dms[fId] || []).concat(carry[fId] || []);
    });
  }
  Object.keys(state.dms).forEach(fId => {
    if (Array.isArray(state.dms[fId]) && state.dms[fId].length > DM_LIMIT) {
      state.dms[fId] = state.dms[fId].slice(-DM_LIMIT);
    }
    let media = 0;
    const list = state.dms[fId] || [];
    for (let i = list.length - 1; i >= 0; i--) {
      const m = list[i];
      if (!m || m.type === 'text' || !m.content) continue;
      if (++media > DM_MEDIA_LIMIT) { m.content = ''; m.expired = true; }
    }
  });
  if (window.TSBackup) window.TSBackup.noteDmChange();
  // Kota temizliği canlı mesajları bozmamalı. Büyük medya mevcut oturumda
  // görünmeye devam eder; gerekirse yalnızca localStorage'a yazılan kopyadan
  // eski dosya içeriği çıkarılır.
  const persistedDMs = Object.fromEntries(
    Object.entries(state.dms).map(([friendId, messages]) => [
      friendId,
      (messages || []).map(message => ({ ...message }))
    ])
  );
  for (let attempt = 0; attempt < 5; attempt++) {
    try {
      localStorage.setItem(dmStorageKey(state.friendId), JSON.stringify(persistedDMs));
      return;
    } catch (e) {
      const fileMsgs = [];
      Object.values(persistedDMs).forEach(list => (list || []).forEach(m => {
        if ((m.type === 'image' || m.type === 'video' || m.type === 'file') && m.content) fileMsgs.push(m);
      }));
      if (fileMsgs.length === 0) {
        console.warn('DM geçmişi kaydedilemedi (kota):', e && e.message);
        return;
      }
      fileMsgs.sort((a, b) => (a.timestamp || 0) - (b.timestamp || 0));
      fileMsgs.slice(0, Math.max(1, Math.ceil(fileMsgs.length / 2))).forEach(m => {
        m.content = '';
        m.expired = true;
      });
    }
  }
}

function renderFriends() {
  const flist = document.getElementById('friends-list');
  const invitesBadge = document.getElementById('invite-badge');
  const invitesList = document.getElementById('invites-list');
  
  if (!flist || !invitesBadge || !invitesList) return;

  // Badge gösterimi - CSS'de default display:none
  if (state.friendRequests.length > 0) {
    invitesBadge.style.display = 'flex';
    invitesBadge.textContent = state.friendRequests.length;
  } else {
    invitesBadge.style.display = 'none';
  }
  
  // Render Invites
  invitesList.innerHTML = '';
  if (state.friendRequests.length === 0) {
    invitesList.innerHTML = `<li class="muted" style="text-align: center; padding: 12px;">${t('invites.empty')}</li>`;
  } else {
    state.friendRequests.forEach((req, idx) => {
      const li = document.createElement('li');
      li.className = 'invite-item';
      li.innerHTML = `
        <div style="font-size: 13px;"><b>${escapeHtml(req.name)}</b><br><span class="muted">${escapeHtml(req.id)}</span></div>
        <div class="invite-actions">
          <button class="icon-btn sm" style="background: color-mix(in srgb, var(--ok) 18%, transparent); color: var(--ok); border-color: color-mix(in srgb, var(--ok) 35%, transparent);" onclick="acceptInvite(${idx})" title="Kabul Et" aria-label="Kabul Et">${uiIcon('check', 16, 2.5)}</button>
          <button class="icon-btn sm" style="background: color-mix(in srgb, var(--danger) 18%, transparent); color: var(--danger); border-color: color-mix(in srgb, var(--danger) 35%, transparent);" onclick="rejectInvite(${idx})" title="Reddet" aria-label="Reddet">${uiIcon('x', 16, 2.5)}</button>
        </div>
      `;
      invitesList.appendChild(li);
    });
  }
  
  // Render Friends
  flist.innerHTML = '';
  const friendKeys = Object.keys(state.friends);
  if (friendKeys.length === 0) {
    flist.innerHTML = `<li class="muted menu-empty-friends">
      <span data-i18n="menu.noFriends">${escapeHtml(t('menu.noFriends'))}</span>
      <button type="button" class="menu-empty-friends-cta" onclick="document.getElementById('btn-show-add-friend').click()" data-i18n="menu.addFriend">${escapeHtml(t('menu.addFriend'))}</button>
    </li>`;
  } else {
    friendKeys.forEach(fId => {
      const f = state.friends[fId];
      // Görünen durum (js/status.js): çevrimdışı arkadaş hiçbir zaman durum,
      // oyun ya da "Sunucuda" satırı göstermez.
      const status = window.TSStatus ? window.TSStatus.statusOf(fId) : (f.online ? 'online' : 'offline');
      const isOnline = status !== 'offline' ? 'online' : '';
      const presence = window.TSStatus ? window.TSStatus.presenceOf(fId) : null;
      // Oda bilgisi son presence paketinden kalmış olabilir. Çevrimdışı bir
      // arkadaş hiçbir zaman "Sunucuda" veya katılınabilir gösterilmemeli.
      const inRoom = Boolean(f.online && f.room);
      const safeFriendAvatar = safeAvatarUrl(f.avatar);
      const friendArg = safeInlineArg(fId);
      const avatarHtml = safeFriendAvatar
        ? `<img src="${escapeHtml(safeFriendAvatar)}" class="friend-avatar" />`
        : `<div class="friend-avatar friend-avatar-initial" style="background:${window.TSUI ? window.TSUI.colorFromString(fId) : 'rgba(255,255,255,0.1)'};">${escapeHtml(String(f.name || '?').trim().charAt(0).toUpperCase() || '?')}</div>`;
      let subHtml = '';
      if (presence && presence.act) {
        subHtml = `<span class="friend-sub is-activity">${escapeHtml(t('activity.playingLine', { name: presence.act.n }))}</span>`;
      } else if (presence && presence.cs) {
        subHtml = `<span class="friend-sub">${escapeHtml(`${presence.cs.e ? presence.cs.e + ' ' : ''}${presence.cs.t || ''}`)}</span>`;
      } else {
        // Çevrimdışıysa "Son görülme 3 saat önce" (js/teams/shell-teams.js TSLastSeen).
        const seen = status === 'offline' && window.TSLastSeen ? window.TSLastSeen.label(fId) : '';
        const label = seen ? t('presence.lastSeen', { when: seen }) : t(`status.${status}`);
        subHtml = `<span class="friend-sub fs-text s-${escapeHtml(status)}">${escapeHtml(label)}</span>`;
      }

      const li = document.createElement('li');
      li.className = 'friend-item';
      li.dataset.fid = fId;
      li.dataset.online = isOnline ? '1' : '0';
      li.dataset.status = status;
      li.dataset.muted = f.isMuted ? '1' : '0';
      li.dataset.temp = f.temporary ? '1' : '0';
      li.innerHTML = `
        <div class="friend-info" onclick="openDM(${friendArg})" style="cursor:pointer;">
          <div class="friend-avatar-wrap" onclick="event.stopPropagation(); showFriendProfile(${friendArg}, this)" title="${escapeHtml(t('profile.aboutMe'))}">
            ${avatarHtml}
            <div class="friend-status fs-dot s-${status} ${isOnline}" id="${safeDomId('status-', fId)}"></div>
          </div>
          <div class="friend-copy">
            <b class="friend-name">${escapeHtml(f.name)}</b>${f.username ? `<span class="friend-username" title="${escapeHtml(t('uname.label'))}">@${escapeHtml(f.username)}</span>` : ''}${window.TSE2E && window.TSE2E.status(fId).mode === 'changed' ? `<span class="friend-key-tag" title="${escapeHtml(t('e2e.keyChanged', { name: f.name || fId }))}">${window.TSUI && window.TSUI.icon ? window.TSUI.icon('alert', 12) : ''}<span>${escapeHtml(t('e2e.badgeChanged'))}</span></span>` : ''}${f.isMuted ?`<span class="friend-muted-tag" title="${escapeHtml(t('friends.mutedBadge'))}">${window.TSUI && window.TSUI.icon ? window.TSUI.icon('bellOff', 12) : ''}<span>${escapeHtml(t('friends.mutedBadge'))}</span></span>` : ''}
            ${subHtml}
            ${inRoom ? `<div class="friend-presence"><svg width="8" height="8" viewBox="0 0 24 24" fill="currentColor" stroke="none"><circle cx="12" cy="12" r="12"></circle></svg><span>${escapeHtml(t('friends.inVoice'))}</span></div>` : ''}
          </div>
        </div>
        <div class="friend-actions">
          <button class="icon-btn sm friend-action-chat" style="display: flex; align-items: center; justify-content: center;" onclick="openDM(${friendArg})" title="${escapeHtml(t('friends.message'))}">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path></svg>
          </button>
          ${isOnline && !inRoom && fId !== state.friendId && window.TSDM && window.TSDM.callFriend ? (() => {
            // Hızlı sesli arama (js/shell-dm.js). Aramadaki arkadaş için "Katıl" düğmesi var.
            const busy = Boolean(window.TSShell && window.TSShell.inCall && window.TSShell.inCall());
            return `<button type="button" class="icon-btn sm friend-action-call" style="display: flex; align-items: center; justify-content: center;" onclick="event.stopPropagation(); TSDM.callFriend(${friendArg})" title="${escapeHtml(t(busy ? 'chat.callBusy' : 'chat.call'))}" aria-label="${escapeHtml(t('chat.call'))}"${busy ? ' aria-disabled="true"' : ''}>
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7A2 2 0 0 1 22 16.92z"></path></svg>
          </button>`;
          })() : ''}
          ${inRoom ? `<button class="icon-btn sm friend-action-join" style="display: flex; align-items: center; justify-content: center;" onclick="requestJoinRoom(${friendArg})" title="${escapeHtml(t('friends.joinRoom'))}">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="6" width="20" height="12" rx="2"></rect><path d="M6 12h4"></path><path d="M8 10v4"></path><line x1="15" y1="13" x2="15.01" y2="13"></line><line x1="18" y1="11" x2="18.01" y2="11"></line></svg>
          </button>` : ''}
          <button class="icon-btn sm friend-action-mute ${f.isMuted ? 'is-on' : ''}" style="display: flex; align-items: center; justify-content: center;" onclick="toggleMuteFriend(${friendArg})" title="${escapeHtml(t(f.isMuted ? 'profile.unmute' : 'profile.mute'))}">
            ${f.isMuted
              ? `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"></polygon><line x1="23" y1="9" x2="17" y2="15"></line><line x1="17" y1="9" x2="23" y2="15"></line></svg>`
              : `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"></polygon><path d="M19.07 4.93a10 10 0 0 1 0 14.14M15.54 8.46a5 5 0 0 1 0 7.07"></path></svg>`}
          </button>
          <button type="button" class="icon-btn sm friend-action-more" style="display: flex; align-items: center; justify-content: center;" onclick="event.stopPropagation(); window.TSFriends && TSFriends.openRowMenu(${friendArg}, this)" title="${escapeHtml(t('friends.more'))}" aria-label="${escapeHtml(t('friends.more'))}" aria-haspopup="menu">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="5" cy="12" r="1"></circle><circle cx="12" cy="12" r="1"></circle><circle cx="19" cy="12" r="1"></circle></svg>
          </button>
        </div>
      `;
      flist.appendChild(li);
    });
  }
  updateFriendsListCap();
  if (window.TSShell && window.TSShell.onFriendsRendered) window.TSShell.onFriendsRendered();
}

// Arkadaş listesi sabit bir max-height'e kilitliyken, panelde bol yer olsa
// bile ikinci kart ortadan kesiliyordu. Kapak artık kartların gerçek
// yüksekliğinden hesaplanıyor: FRIENDS_VISIBLE_MAX karta kadar liste büyür,
// daha fazlasında kaydırmaya geçer. Kart yüksekliği sabit değil (çevrimdışı /
// "Sunucuda" satırı, dar panelde alta inen aksiyon butonları) — bu yüzden
// ilk kartların gerçek ölçüsü toplanıyor.
const FRIENDS_VISIBLE_MAX = 6;
let friendsPanelObserver = null;
let friendsPanelWidth = 0;

function updateFriendsListCap() {
  const list = document.getElementById('friends-list');
  if (!list) return;
  const items = Array.from(list.querySelectorAll('.friend-item'));
  if (!items.length) {
    list.style.removeProperty('--friends-list-cap');
    return;
  }
  const total = items.slice(0, FRIENDS_VISIBLE_MAX).reduce((sum, item) => {
    const gap = parseFloat(getComputedStyle(item).marginBottom) || 0;
    return sum + item.getBoundingClientRect().height + gap;
  }, 0);
  if (!total) return;
  const next = `${Math.ceil(total)}px`;
  if (list.style.getPropertyValue('--friends-list-cap') !== next) {
    list.style.setProperty('--friends-list-cap', next);
  }
  // Panel daralınca kartlar iki satıra iniyor (container query) ve kapak
  // eskiyor. Yalnızca genişlik değişimini dinliyoruz; yüksekliği dinlemek
  // kendi yazdığımız kapakla ResizeObserver döngüsü yaratırdı.
  if (!friendsPanelObserver && typeof ResizeObserver === 'function') {
    const section = list.closest('.menu-friends-section');
    if (!section) return;
    friendsPanelObserver = new ResizeObserver(entries => {
      const width = entries[0]?.contentRect.width || 0;
      if (Math.abs(width - friendsPanelWidth) < 1) return;
      friendsPanelWidth = width;
      updateFriendsListCap();
    });
    friendsPanelObserver.observe(section);
  }
}

window.showFriendProfile = (fId) => {
  const f = state.friends[fId];
  if (!f) return;
  const badges = [];
  if (f.online && f.room) badges.push({ text: 'Sunucuda', color: 'var(--status-online)', icon: 'volume' });
  else if (f.online) badges.push({ text: 'Çevrimiçi', color: 'var(--status-online)' });
  else badges.push({ text: 'Çevrimdışı', color: 'var(--txt-mut)' });

  window.showProfileModal({
    name: f.name,
    avatar: f.avatar,
    idLabel: `ID: ${fId}`,
    badges,
    actions: [
      { label: t('profile.sendMessage'), onClick: () => openDM(fId) },
      { label: t('friends.removeTitle'), danger: true, onClick: () => window.removeFriend(fId) },
      { label: t('friends.block'), danger: true, onClick: () => window.TSFriends && window.TSFriends.confirmBlock(fId, f.name) }
    ]
  });
};

// Sessize alma yalnızca bildirimleri susturur; kişi arkadaş olarak kalır
// (artık "Engellenenler" sekmesinde görünmez — gerçek engel: js/shell-friends.js TSBlock).
window.toggleMuteFriend = (fId) => {
  if (!state.friends[fId]) return;
  state.friends[fId].isMuted = !state.friends[fId].isMuted;
  saveProfile();
  const name = state.friends[fId].name || fId;
  showToast(t(state.friends[fId].isMuted ? 'friends.mutedToast' : 'friends.unmutedToast', { name }), 'info');
};

// Gönderilen katılma isteği yanıtsız kalırsa kullanıcıya haber ver: karşı taraf
// çevrimdışıysa QoS-0 broker'da istek sessizce kaybolur, "bekleniyor" toast'ı
// sonsuza dek askıda kalmasın. Yanıt (kabul/ret) gelince zamanlayıcı iptal edilir.
let joinReqAnswerTimer = null;
let joinReqRetryTimer = null;

function publishJoinEvent(targetId, payload) {
  if (!isPersistentFriendId(targetId) || !state.globalMqtt || !state.globalMqtt.connected) return false;
  try {
    state.globalMqtt.publish(`teamsync/user/${targetId}/events`, JSON.stringify(payload), { qos: 1 });
    return true;
  } catch (error) {
    console.warn('Join event publish failed:', error && error.message ? error.message : error);
    return false;
  }
}

// Eski sürümlerde odada eklenen arkadaşlıklar kalıcı kimlik (KNK-...) yerine
// oturumluk oda UUID'siyle kaydedilebiliyordu. O konuya yapılan yayın karşıya
// ASLA ulaşmaz (kimse dinlemiyor) — istek/davet sessizce kaybolur. Sessiz
// kayıp yerine kullanıcıya kaydı yenilemesini açıkça söyle.
function isPersistentFriendId(id) {
  if (typeof id !== 'string' || !id) return false;
  // Bilinen-bozuk desen: çıplak UUID = oturumluk oda kimliği (state.myId).
  // KNK-'sız ama UUID olmayan kimlikler engellenmez (çok eski hesap formatı
  // hâlâ geçerli bir abonelik olabilir) — sadece kesin bozuk olanı yakala.
  const bareUuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
  return !bareUuid.test(id);
}
function warnStaleFriendEntry(fId) {
  const f = state.friends[fId];
  showToast(`"${(f && f.name) || fId}" ${t('toast.staleFriendRequest')}`, 'warn');
}

window.requestJoinRoom = (fId) => {
  if (!isPersistentFriendId(fId)) { warnStaleFriendEntry(fId); return; }
  if (state.globalMqtt && state.globalMqtt.connected) {
    const request = {
      type: 'room_join_request',
      id: state.friendId,
      name: state.myName
    };
    clearInterval(joinReqRetryTimer);
    // Yalnızca bu isteğe verilen "kabul" otomatik katılmayı tetikleyebilir.
    state.pendingJoinTarget = { id: fId, at: Date.now() };
    let attempts = 0;
    const publishRequest = () => {
      if (attempts++ >= 8 || !publishJoinEvent(fId, request)) {
        if (attempts >= 8) clearInterval(joinReqRetryTimer);
        return;
      }
    };
    publishRequest();
    joinReqRetryTimer = setInterval(publishRequest, 1500);
    showToast(t('toast.joinRequestSent'), "info");
    clearTimeout(joinReqAnswerTimer);
    joinReqAnswerTimer = setTimeout(() => {
      clearInterval(joinReqRetryTimer);
      state.pendingJoinTarget = null;
      showToast(t('toast.joinRequestNoResponse'), "warn");
    }, 40000);
  } else {
    showToast(t('toast.waitingForConnection'), "warn");
  }
};

// Gelen katılma isteği: ekranı kaplayan modal yerine sağ üstte bildirim kartı
// (uzaktan kontrol isteğiyle aynı desen); kullanıcının o an yaptığı işi
// engellemez. 30 sn yanıtsız kalırsa otomatik ret — gönderen haber alır.
const JOIN_REQ_TIMEOUT_MS = 30000;
let joinReqTimer = null;

function showJoinRequestNote(id, name) {
  state.pendingJoinReq = { id, name };
  const nameEl = document.getElementById('join-req-name');
  if (nameEl) nameEl.textContent = name;
  const note = document.getElementById('join-request-note');
  if (!note) return;
  note.classList.remove('hidden');
  const bar = document.getElementById('join-req-timer-bar');
  if (bar) {
    bar.style.transition = 'none';
    bar.style.width = '100%';
    void bar.offsetWidth;
    bar.style.transition = `width ${JOIN_REQ_TIMEOUT_MS}ms linear`;
    bar.style.width = '0%';
  }
  clearTimeout(joinReqTimer);
  joinReqTimer = setTimeout(() => {
    if (state.pendingJoinReq && state.globalMqtt) {
      publishJoinEvent(state.pendingJoinReq.id, {
        type: 'room_join_declined',
        id: state.friendId,
        name: state.myName
      });
    }
    closeJoinRequestNote();
  }, JOIN_REQ_TIMEOUT_MS);
}

function closeJoinRequestNote() {
  clearTimeout(joinReqTimer);
  joinReqTimer = null;
  const note = document.getElementById('join-request-note');
  if (note) note.classList.add('hidden');
  state.pendingJoinReq = null;
}

window.acceptInvite = (idx) => {
  const req = state.friendRequests[idx];
  // Liste çizildikten sonra değiştiyse (ör. aynı anda yeni istek geldi) bayat
  // indeks undefined'a düşer; req.id erişimi TypeError fırlatıyordu.
  if (!req || !req.id) return;
  state.friends[req.id] = { name: req.name, online: false };
  state.friendRequests.splice(idx, 1);
  saveProfile();
  // Gönderen çevrimdışıysa MQTT kabulünü kaçırır; posta kutusundan öğrenir.
  friendRequestRpc('respond_friend_request', { p_from: req.id, p_accept: true });

  if (state.globalMqtt && state.globalMqtt.connected) {
    state.globalMqtt.publish(`teamsync/user/${req.id}/events`, JSON.stringify({
      type: 'friend_accepted',
      id: state.friendId,
      name: state.myName,
      // Hesap anahtarlarım (ilk görülen sabitlenir — js/space/dm-e2ee.js)
      ...(window.TSE2E ? window.TSE2E.presenceFields() : {})
    }), { qos: 1 });
    state.globalMqtt.subscribe(`teamsync/user/${req.id}/presence`);
  }
  showToast(`${req.name} ${t('toast.becameFriends')}`, 'ok');
};

window.rejectInvite = (idx) => {
  const req = state.friendRequests[idx];
  if (!req) return;
  state.friendRequests.splice(idx, 1);
  saveProfile();
  friendRequestRpc('respond_friend_request', { p_from: req.id, p_accept: false });
};

// Açıkken ikinci bir onay istenirse ilki "hayır" ile kapanmalı: aksi halde
// iki dinleyici de aynı Evet düğmesine bağlı kalıyor, ikinci pencerede Evet'e
// basmak BİRİNCİ (artık görünmeyen) işlemi de onaylıyordu.
let cancelOpenConfirm = null;
// opts: { danger = true, confirmText, cancelText }. Yıkıcı olmayan onaylar
// (yetki ver, engeli kaldır, eski hesabı taşı…) danger:false geçer ve normal
// birincil düğmeyi alır; düğme metinleri her açılışta uygulama dilinden gelir.
window.showConfirm = (title, message, opts = {}) => {
  if (cancelOpenConfirm) cancelOpenConfirm();
  return new Promise((resolve) => {
    let modal = document.getElementById('generic-confirm-modal');
    if (!modal) {
      modal = document.createElement('div');
      modal.id = 'generic-confirm-modal';
      modal.className = 'hidden';
      modal.style.cssText = 'position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: color-mix(in srgb, var(--bg-dark) 82%, transparent); z-index: 10000; display: flex; align-items: center; justify-content: center;';
      modal.innerHTML = `
        <div class="mcard ts-confirm-card" role="alertdialog" aria-modal="true" aria-labelledby="generic-confirm-title" aria-describedby="generic-confirm-message" style="background: var(--bg-card); color: var(--txt-main); border: 1px solid color-mix(in srgb, var(--txt-main) 14%, transparent); border-radius: 8px; box-shadow: none; width: min(400px, calc(100vw - 32px)); padding: 24px; text-align: center;">
          <h3 style="margin: 0 0 12px; font-size: 18px; color: var(--txt-main); display: flex; align-items: center; justify-content: center; gap: 8px;"><span class="ts-confirm-ico" aria-hidden="true" style="display: inline-flex; color: var(--danger);">${uiIcon('alert', 20)}</span><span id="generic-confirm-title">Onay</span></h3>
          <p id="generic-confirm-message" style="margin-bottom: 24px; color: var(--txt-mut); font-size: 14px; line-height: 1.5;">Emin misiniz?</p>
          <div style="display: flex; gap: 12px; justify-content: center;">
            <button id="generic-confirm-yes" class="btn-pri ts-confirm-yes" style="flex: 1; padding: 10px; border-radius: 6px; border: none; font-weight: 600; cursor: pointer; transition: 0.2s;">Evet</button>
            <button id="generic-confirm-no" class="btn-sec" style="flex: 1; padding: 10px; border-radius: 6px; background: var(--bg-hover); border: 1px solid color-mix(in srgb, var(--txt-main) 16%, transparent); color: var(--txt-main); font-weight: 600; cursor: pointer; transition: 0.2s;">İptal</button>
          </div>
        </div>
      `;
      document.body.appendChild(modal);
    }

    // Başlıktaki eski emoji önekleri ("⚠️ Hesabı Sil") metinden atılır; simge ayrı öğede.
    document.getElementById('generic-confirm-title').innerText = String(title || '').replace(/^[\p{Extended_Pictographic}️‍\s]+/u, '') || 'Onay';
    document.getElementById('generic-confirm-message').innerText = message;

    const yesBtn = document.getElementById('generic-confirm-yes');
    const noBtn = document.getElementById('generic-confirm-no');
    const danger = opts.danger !== false;
    yesBtn.classList.toggle('btn-danger', danger);
    modal.querySelector('.ts-confirm-card')?.classList.toggle('is-danger', danger);
    yesBtn.textContent = opts.confirmText || t('confirm.yes');
    noBtn.textContent = opts.cancelText || t('common.cancel');
    modal.classList.remove('hidden');

    const cleanup = () => {
      modal.classList.add('hidden');
      yesBtn.removeEventListener('click', onYes);
      noBtn.removeEventListener('click', onNo);
      if (cancelOpenConfirm === onNo) cancelOpenConfirm = null;
    };

    const onYes = () => { cleanup(); resolve(true); };
    const onNo = () => { cleanup(); resolve(false); };

    yesBtn.addEventListener('click', onYes);
    noBtn.addEventListener('click', onNo);
    cancelOpenConfirm = onNo;
  });
};

// Arkadaş listesinde ve oda içindeki kullanıcı listesinde ortak kullanılan
// profil kartı. Kimlik uzayı (arkadaş kodu vs. oda oturum id'si) çağrı
// yerine göre değiştiği için rozet/aksiyon listesi çağıran tarafından
// verilir; modal yalnızca gösterimden sorumludur.
window.showProfileModal = ({ name, avatar, idLabel, badges = [], actions = [] }) => {
  let modal = document.getElementById('profile-view-modal');
  if (!modal) {
    modal = document.createElement('div');
    modal.id = 'profile-view-modal';
    modal.className = 'hidden';
    modal.style.cssText = 'position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: color-mix(in srgb, var(--bg-dark) 82%, transparent); z-index: 10000; display: flex; align-items: center; justify-content: center;';
    modal.innerHTML = `
      <div class="mcard" style="background: var(--bg-card); color: var(--txt-main); border: 1px solid color-mix(in srgb, var(--txt-main) 14%, transparent); border-radius: 8px; box-shadow: none; width: 320px; padding: 24px; text-align: center;">
        <div style="width: 84px; height: 84px; margin: 0 auto 14px; position: relative;">
          <img id="profile-view-avatar-img" style="display:none; width: 84px; height: 84px; border-radius: 50%; object-fit: cover; border: 3px solid color-mix(in srgb, var(--txt-main) 12%, transparent);" />
          <div id="profile-view-avatar-default" style="width: 84px; height: 84px; border-radius: 50%; background: var(--bg-hover); color: var(--txt-mut); display:flex; align-items:center; justify-content:center; border: 3px solid color-mix(in srgb, var(--txt-main) 12%, transparent);">${uiIcon('user', 36, 1.6)}</div>
        </div>
        <h3 id="profile-view-name" style="margin: 0 0 6px; font-size: 19px; color: var(--txt-main); word-break: break-word;"></h3>
        <div id="profile-view-badges" style="display:flex; gap:6px; justify-content:center; flex-wrap:wrap; margin-bottom: 8px;"></div>
        <div id="profile-view-id" class="muted" style="font-size: 12px; margin-bottom: 18px;"></div>
        <div id="profile-view-actions" style="display:flex; flex-direction:column; gap:8px;"></div>
        <button id="profile-view-close" class="btn-sec" style="width:100%; margin-top:12px; padding:10px; border-radius:6px; background: var(--bg-hover); border: 1px solid color-mix(in srgb, var(--txt-main) 16%, transparent); color: var(--txt-main); cursor:pointer;">Kapat</button>
      </div>
    `;
    document.body.appendChild(modal);
    document.getElementById('profile-view-close').addEventListener('click', () => modal.classList.add('hidden'));
    modal.addEventListener('click', (e) => { if (e.target === modal) modal.classList.add('hidden'); });
  }

  document.getElementById('profile-view-name').textContent = name || 'Bilinmeyen';
  document.getElementById('profile-view-id').textContent = idLabel || '';

  const imgEl = document.getElementById('profile-view-avatar-img');
  const defEl = document.getElementById('profile-view-avatar-default');
  const safeProfileAvatar = safeAvatarUrl(avatar);
  if (safeProfileAvatar) {
    imgEl.src = safeProfileAvatar;
    imgEl.style.display = 'block';
    defEl.style.display = 'none';
  } else {
    imgEl.style.display = 'none';
    defEl.style.display = 'flex';
  }

  const badgesEl = document.getElementById('profile-view-badges');
  badgesEl.innerHTML = '';
  // Rozet: { text, color, icon } — renk bir CSS rengi/teması (var(--...)),
  // simge TSUI adı; metin düz (emoji yok), simge ayrı öğe.
  badges.forEach(({ text, color, icon }) => {
    const b = document.createElement('span');
    const c = color || 'var(--txt-mut)';
    b.style.cssText = `display:inline-flex; align-items:center; gap:4px; font-size: 11px; font-weight: 600; padding: 3px 9px; border-radius: 20px; background: color-mix(in srgb, ${c} 14%, transparent); color: ${c}; border: 1px solid color-mix(in srgb, ${c} 35%, transparent);`;
    if (icon) { const ic = document.createElement('span'); ic.style.display = 'inline-flex'; ic.setAttribute('aria-hidden', 'true'); ic.innerHTML = uiIcon(icon, 12); b.appendChild(ic); }
    const tx = document.createElement('span');
    tx.textContent = String(text || '').replace(/^[\p{Extended_Pictographic}️‍\s]+/u, '');
    b.appendChild(tx);
    badgesEl.appendChild(b);
  });

  const actionsEl = document.getElementById('profile-view-actions');
  actionsEl.innerHTML = '';
  actions.forEach(({ label, danger, onClick }) => {
    const btn = document.createElement('button');
    btn.className = danger ? 'btn-sec' : 'btn-pri';
    btn.style.cssText = danger
      ? 'padding:10px; border-radius:8px; color:#fca5a5; border-color: rgba(239,68,68,0.3); background: rgba(239,68,68,0.1); cursor:pointer;'
      : 'padding:10px; border-radius:8px; cursor:pointer;';
    btn.textContent = label;
    btn.onclick = () => { modal.classList.add('hidden'); onClick(); };
    actionsEl.appendChild(btn);
  });

  modal.classList.remove('hidden');
};

// ===== Lakap (yerel takma ad) ve kişi bazlı ses seviyesi ====================
// İkisi de SADECE bu cihazda localStorage'da tutulur, ağa asla gönderilmez.
// Anahtar kalıcı kullanıcı kimliğidir (cihaz id'si) — kişi odadan çıkıp girse,
// adını değiştirse bile lakap ve ses ayarı korunur. Lakabı yalnızca koyan görür.
const NICKNAMES_KEY = 'teamsync_nicknames';
const USER_VOLUMES_KEY = 'teamsync_user_volumes';
// Ekran paylaşımıyla gelen SİSTEM SESİ (müzik/oyun) mikrofondan BAĞIMSIZ
// ayarlanır: oyunun sesini kısarken kişinin konuşmasını kısmak istemeyiz.
// Bu yüzden ayrı bir localStorage haritası ve ayrı bir gain zinciri var —
// ama aynı yardımcı fonksiyonlar kullanılır, yalnızca "kanal" değişir.
const SCREEN_AUDIO_VOLUMES_KEY = 'teamsync_screen_audio_volumes';

function loadLocalJsonMap(key) {
  try { return JSON.parse(localStorage.getItem(key) || '{}') || {}; }
  catch (e) { return {}; }
}
state.nicknames = loadLocalJsonMap(NICKNAMES_KEY);
state.userVolumes = loadLocalJsonMap(USER_VOLUMES_KEY);
state.screenAudioVolumes = loadLocalJsonMap(SCREEN_AUDIO_VOLUMES_KEY);

// Ses kanalları. 'mic' kişinin mikrofonu, 'screen' ekran paylaşımının sistem
// sesi. Aşağıdaki tüm ses yardımcıları (getUserVolume, ensurePeerBoostChain,
// rampPeerGain, applyPeerLimiter, applyPeerVolume, syncPeerVolumeControls...)
// bu tabloyu okuyarak çalışır; kanal başına kopyalanmış kod YOKTUR.
const AUDIO_CHANNEL_FIELDS = {
  mic: {
    store: 'userVolumes', key: USER_VOLUMES_KEY, label: 'Ses',
    el: 'audioEl', raw: 'rawAudioStream', src: 'gainSrc',
    gain: 'gainNode', lim: 'limiterNode', dest: 'gainDest', pump: 'volPump'
  },
  screen: {
    store: 'screenAudioVolumes', key: SCREEN_AUDIO_VOLUMES_KEY, label: 'Ekran sesi',
    el: 'screenAudioEl', raw: 'screenRawAudioStream', src: 'screenGainSrc',
    gain: 'screenGainNode', lim: 'screenLimiterNode', dest: 'screenGainDest', pump: 'screenVolPump'
  }
};
const AUDIO_CHANNELS = ['mic', 'screen'];
function channelFields(channel) { return AUDIO_CHANNEL_FIELDS[channel] || AUDIO_CHANNEL_FIELDS.mic; }

function getNickname(id) {
  const n = state.nicknames[id];
  return (typeof n === 'string' && n.trim()) ? n.trim() : null;
}

// Ekranda gösterilecek isim: lakap varsa lakap, yoksa gerçek isim.
function displayName(id, realName) {
  return getNickname(id) || realName;
}

function setNickname(id, nick) {
  const clean = (nick || '').trim().slice(0, 32);
  if (clean) state.nicknames[id] = clean;
  else delete state.nicknames[id];
  try { localStorage.setItem(NICKNAMES_KEY, JSON.stringify(state.nicknames)); } catch (e) {}
  refreshUserRowName(id);
}

// Oda listesindeki satırın isim metnini (lakap dahil) canlı günceller.
// Gerçek isim satırın dataset'inde tutulur (bkz: addUser / handlePeerDiscovered).
function refreshUserRowName(id) {
  if (window.TSTiles) window.TSTiles.update(id);
  const li = document.querySelector(`[data-uid="${id}"]`);
  if (!li) return;
  const t = li.querySelector('.uname-text');
  if (t) t.textContent = displayName(id, li.dataset.realName || '?');
}

// Kişi bazlı ses seviyesi: 0.0 – 2.0 (Discord'daki %0–%200 gibi).
// SAKLANAN DEĞER HER ZAMAN GAIN'DİR (doğrusal genlik çarpanı). Kullanıcıya
// gösterilen yüzde ise ALGISAL karşılığıdır: kulak logaritmik duyar, doğrusal
// bir slider'da %50 "yarı yükseklikte" duyulmaz (yalnızca ~3 dB düşer).
//   %0–100  : gain = (yüzde/100)^PERCEPTUAL_EXP  → %50 ≈ -10 dB (algısal yarı)
//   %100–200: doğrusal güçlendirme 1.0 → 2.0 (limiter ile kırpılmaya karşı korunur)
// Eğri her iki uçta sürekli ve monoton; %100 → gain 1.0 (birebir).
const PERCEPTUAL_EXP = 1.66;

function volumePercentToGain(pct) {
  const p = Math.min(Math.max(Number(pct) || 0, 0), 200);
  if (p <= 100) return Math.pow(p / 100, PERCEPTUAL_EXP);
  return 1 + (p - 100) / 100;
}

function volumeGainToPercent(gain) {
  const g = Math.min(Math.max(Number(gain) || 0, 0), 2);
  if (g <= 1) return Math.round(Math.pow(g, 1 / PERCEPTUAL_EXP) * 100);
  return Math.round(100 + (g - 1) * 100);
}

// channel: 'mic' (varsayılan) | 'screen'. Eski çağrılar parametresiz kaldığı
// için varsayılan her zaman mikrofon kanalıdır.
function getUserVolume(id, channel) {
  const F = channelFields(channel);
  const map = state[F.store] || {};
  const v = parseFloat(map[id]);
  if (!Number.isFinite(v)) return 1.0;
  return Math.min(Math.max(v, 0), 2);
}

// Slider'ların konuştuğu birim: algısal yüzde (0–200).
function getUserVolumePercent(id, channel) {
  return volumeGainToPercent(getUserVolume(id, channel));
}

function setUserVolumePercent(id, pct, channel) {
  setUserVolume(id, volumePercentToGain(pct), channel);
}

function setUserVolume(id, vol, channel) {
  const F = channelFields(channel);
  const map = state[F.store] || (state[F.store] = {});
  const v = Math.min(Math.max(vol, 0), 2);
  if (v === 1.0) delete map[id]; // varsayılan değeri saklamaya gerek yok
  else map[id] = v;
  try { localStorage.setItem(F.key, JSON.stringify(map)); } catch (e) {}
  const chan = AUDIO_CHANNEL_FIELDS[channel] ? channel : 'mic';
  applyPeerVolume(id, chan);
  syncPeerVolumeControls(id, chan);
}

// Aynı kişinin sesi iki yerden ayarlanabilir (sağ tık menüsü ve ekran/kamera
// kartındaki slider). Biri değişince diğeri sessizce güncellenir; ikisi de tek
// kaynağı (state.userVolumes) okur, paralel bir ses durumu tutulmaz.
// Her denetim kendi kanalını `data-volchan` ile taşır (yoksa 'mic'). channel
// verilmezse iki kanalın denetimleri de tazelenir.
function syncPeerVolumeControls(id, channel) {
  document.querySelectorAll(`[data-volfor="${id}"]`).forEach((el) => {
    const chan = el.dataset.volchan || 'mic';
    if (channel && chan !== channel) return;
    const pct = getUserVolumePercent(id, chan);
    const label = channelFields(chan).label;
    const role = el.dataset.volrole || (el.tagName === 'INPUT' ? 'slider' : 'value');
    if (role === 'slider') {
      el.value = String(pct); // adım yuvarlaması slider'a da yansısın (snap)
      el.title = pct === 0 ? 'Sessiz' : `${label}: %${pct}`;
    } else if (role === 'icon') {
      el.innerHTML = uiIcon(pct === 0 ? 'volumeMute' : 'volume', 16);
      el.title = pct === 0 ? 'Sesi aç' : 'Sessize al';
    } else if (role === 'wrap') {
      el.classList.toggle('muted', pct === 0);
      return;
    } else {
      el.textContent = pct === 0 ? 'Sessiz' : `%${pct}`;
    }
    el.classList.toggle('is-muted', pct === 0);
    el.classList.toggle('is-boosted', pct > 100);
  });
}

// İnce ayar: Shift basılıyken slider %1'lik, normalde %5'lik adımlarla gider.
// (Adım "input" anında hesaplanır, böylece sürüklerken Shift'e basmak da işler.)
let volumeShiftHeld = false;
window.addEventListener('keydown', (e) => { if (e.key === 'Shift') volumeShiftHeld = true; });
window.addEventListener('keyup', (e) => { if (e.key === 'Shift') volumeShiftHeld = false; });
window.addEventListener('blur', () => { volumeShiftHeld = false; });

function quantizeVolumePercent(pct) {
  const p = Math.min(Math.max(Number(pct) || 0, 0), 200);
  return volumeShiftHeld ? Math.round(p) : Math.round(p / 5) * 5;
}

// Sessize alma: seviyeyi %0 yapar, önceki seviyeyi hatırlar (tekrar basınca
// oraya döner). Ayrı bir "mute" durumu tutulmaz — tek kaynak yine ses seviyesi.
const peerVolumeBeforeMute = new Map();
function togglePeerMute(id, channel) {
  const chan = AUDIO_CHANNEL_FIELDS[channel] ? channel : 'mic';
  const memoKey = `${chan}:${id}`; // mikrofon ve ekran sesi birbirinin hafızasını ezmesin
  const pct = getUserVolumePercent(id, chan);
  if (pct === 0) {
    const prev = peerVolumeBeforeMute.get(memoKey);
    setUserVolumePercent(id, Number.isFinite(prev) && prev > 0 ? prev : 100, chan);
  } else {
    peerVolumeBeforeMute.set(memoKey, pct);
    setUserVolumePercent(id, 0, chan);
  }
  return getUserVolumePercent(id, chan) === 0;
}

// %100 üzeri güçlendirme <audio>.volume ile mümkün değil; WebAudio gain zinciri
// kurulur: rawStream → source → gain → destination → audioEl. audioEl oynatıcı
// olarak kalır, böylece hoparlör seçimi (setSinkId), sağırlaştırma (muted) ve
// ses yolu bekçisi (logVoicePathReport) aynen çalışmaya devam eder.
// Chromium bilinen davranışı: uzak WebRTC akışı bir medya elemanına bağlı
// değilse WebAudio'ya veri akmaz — bu yüzden sessiz bir "pompa" Audio tutulur.
// channel: 'mic' | 'screen' — ikisi de aynı zinciri kurar, yalnızca peer
// üzerindeki alan adları farklıdır (bkz. AUDIO_CHANNEL_FIELDS).
function ensurePeerBoostChain(peer, channel) {
  const F = channelFields(channel);
  if (peer[F.gain] || !peer[F.raw] || !peer[F.el]) return;
  try {
    if (!state.remoteAudioCtx || state.remoteAudioCtx.state === 'closed') state.remoteAudioCtx = new AudioContext();
    const ctx = state.remoteAudioCtx;
    if (ctx.state === 'suspended') ctx.resume().catch(() => {});
    const src = ctx.createMediaStreamSource(peer[F.raw]);
    const gain = ctx.createGain();
    // Yumuşak limiter: %100 üzerinde güçlendirirken tepe noktaları 0 dBFS'i
    // aşıp kırpılmasın (cızırtı/bozulma). ratio=1 & threshold=0 iken tamamen
    // saydamdır; bu yüzden zincirde hep durur, yalnızca parametreleri değişir
    // (düğüm bağlantısını değiştirmek tık sesi üretirdi). bkz. applyPeerLimiter
    const limiter = ctx.createDynamicsCompressor();
    const dest = ctx.createMediaStreamDestination();
    src.connect(gain);
    gain.connect(limiter);
    limiter.connect(dest);
    peer[F.lim] = limiter;
    applyPeerLimiter(peer, 1.0, channel);
    const pump = new Audio();
    pump.srcObject = peer[F.raw];
    pump.muted = true;
    pump.volume = 0;
    pump.play().catch(() => {});
    peer[F.pump] = pump;
    peer[F.src] = src;
    peer[F.gain] = gain;
    peer[F.dest] = dest;
    peer[F.el].srcObject = dest.stream;
    peer[F.el].play().catch(() => {});
  } catch (e) {
    console.warn('Ses güçlendirme zinciri kurulamadı, %100 ile sınırlanacak:', e);
    peer[F.gain] = null;
    peer[F.lim] = null;
  }
}

// gain.value'yu doğrudan atamak örnek sınırında basamak (zipper/klik) sesi
// üretir. ~20 ms'lik üstel yumuşatma ile hedefe gidilir; slider sürüklenirken
// onlarca kez çağrılsa bile çatırtı olmaz.
const PEER_GAIN_RAMP = 0.02;
function rampPeerGain(peer, value, channel) {
  const F = channelFields(channel);
  const node = peer[F.gain];
  const ctx = state.remoteAudioCtx;
  if (!node) return;
  if (!ctx) { node.gain.value = value; return; }
  try {
    const now = ctx.currentTime;
    node.gain.cancelScheduledValues(now);
    node.gain.setTargetAtTime(value, now, PEER_GAIN_RAMP);
  } catch (e) {
    node.gain.value = value;
  }
}

// Limiter yalnızca güçlendirmede (userVol > 1.0) devreye girer; altında
// ratio=1/threshold=0 ile tamamen saydamdır (sesi hiç renklendirmez).
function applyPeerLimiter(peer, userVol, channel) {
  const lim = peer[channelFields(channel).lim];
  if (!lim) return;
  const ctx = state.remoteAudioCtx;
  const now = ctx ? ctx.currentTime : 0;
  const boosting = userVol > 1.0;
  const set = (param, v) => {
    try { param.setValueAtTime(v, now); } catch (e) { try { param.value = v; } catch (e2) {} }
  };
  set(lim.threshold, boosting ? -3 : 0);
  set(lim.knee, boosting ? 3 : 0);
  set(lim.ratio, boosting ? 20 : 1);
  set(lim.attack, 0.003);
  set(lim.release, 0.25);
}

// Tek yetkili ses uygulayıcısı: kişi ayarı × ana ses × sağırlaştırma durumunu
// peer'in oynatıcısına uygular. Sağırlaştırma, ana ses ve kişi slider'ı hep
// bunu çağırır; böylece birbirlerinin ayarını ezmezler.
// channel verilmezse HER İKİ kanal da uygulanır — böylece ana ses / sağırlaştırma
// gibi eski (parametresiz) çağrılar ekran sesini de kapsar.
function applyPeerVolume(peerId, channel) {
  if (!AUDIO_CHANNEL_FIELDS[channel]) {
    AUDIO_CHANNELS.forEach(c => applyPeerVolume(peerId, c));
    return;
  }
  const peer = state.peers.get(peerId);
  const F = channelFields(channel);
  const el = peer && peer[F.el];
  if (!peer || !el) return; // ekran sesi hiç gelmemişse sessizce çık
  const userVol = getUserVolume(peerId, channel);
  if (state.deafened) {
    el.muted = true;
    el.volume = 0.0;
    if (peer[F.gain]) rampPeerGain(peer, 0.0, channel);
    return;
  }
  el.muted = false;
  // Zincir yalnızca güçlendirme için değil, KISMA için de kurulur: <audio>.volume
  // anlık atlar (çatırtı), gain düğümü yumuşak geçer. Kullanıcı sesi hiç
  // ellemediyse (tam %100) fazladan düğüm kurulmaz — varsayılan yol aynen kalır.
  if (userVol !== 1.0) ensurePeerBoostChain(peer, channel);
  const master = Math.min(Math.max(state.volume ?? 1.0, 0), 1);
  if (peer[F.gain]) {
    applyPeerLimiter(peer, userVol, channel);
    rampPeerGain(peer, userVol, channel);
    el.volume = master;
  } else {
    el.volume = Math.min(master * Math.min(userVol, 1.0), 1.0);
  }
}

// Bekçinin (logVoicePathReport) "oynatıcı sustu" tespitinde kullanılır:
// kullanıcı bu kişiyi bilerek %0'a çektiyse ses yolu sağlıklıdır.
function intendedPeerVolumeIsZero(peerId) {
  if (state.deafened) return true;
  const master = Math.min(Math.max(state.volume ?? 1.0, 0), 1);
  return master === 0 || getUserVolume(peerId) === 0;
}

// showConfirm ile aynı görsel dili taşıyan tek satırlık metin giriş modalı.
// Çözülen değer: girilen metin (boş olabilir) ya da iptalse null.
let cancelOpenPrompt = null;
window.showPrompt = (title, message, defaultValue = '', placeholder = '', maxLength = 120) => {
  if (cancelOpenPrompt) cancelOpenPrompt();
  return new Promise((resolve) => {
    let modal = document.getElementById('generic-prompt-modal');
    if (!modal) {
      modal = document.createElement('div');
      modal.id = 'generic-prompt-modal';
      modal.className = 'hidden';
      modal.style.cssText = 'position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: color-mix(in srgb, var(--bg-dark) 82%, transparent); z-index: 10000; display: flex; align-items: center; justify-content: center;';
      modal.innerHTML = `
        <div class="mcard" style="background: var(--bg-card); color: var(--txt-main); border: 1px solid color-mix(in srgb, var(--txt-main) 14%, transparent); border-radius: 8px; box-shadow: none; width: min(400px, calc(100vw - 32px)); padding: 24px; text-align: center;">
          <h3 id="generic-prompt-title" style="margin-top: 0; margin-bottom: 10px; font-size: 18px; color: var(--txt-main);"></h3>
          <p id="generic-prompt-message" style="margin-bottom: 16px; color: var(--txt-mut); font-size: 14px; line-height: 1.5;"></p>
          <input id="generic-prompt-input" type="text" maxlength="120" style="width: 100%; box-sizing: border-box; padding: 10px 12px; margin-bottom: 20px; border-radius: 6px; border: 1px solid color-mix(in srgb, var(--txt-main) 16%, transparent); background: var(--bg-dark); color: var(--txt-main); font-size: 15px; outline: none;" />
          <div style="display: flex; gap: 12px; justify-content: center;">
            <button id="generic-prompt-ok" class="btn-pri" style="flex: 1; padding: 10px; border-radius: 6px; border: none; font-weight: 600; cursor: pointer; transition: 0.2s;"></button>
            <button id="generic-prompt-cancel" class="btn-sec" style="flex: 1; padding: 10px; border-radius: 6px; background: var(--bg-hover); border: 1px solid color-mix(in srgb, var(--txt-main) 16%, transparent); color: var(--txt-main); font-weight: 600; cursor: pointer; transition: 0.2s;"></button>
          </div>
        </div>
      `;
      document.body.appendChild(modal);
    }

    document.getElementById('generic-prompt-title').innerText = title;
    document.getElementById('generic-prompt-message').innerText = message;
    const input = document.getElementById('generic-prompt-input');
    input.value = defaultValue || '';
    input.placeholder = placeholder || '';
    input.maxLength = Number.isInteger(maxLength) && maxLength > 0 ? maxLength : 120;

    const okBtn = document.getElementById('generic-prompt-ok');
    const cancelBtn = document.getElementById('generic-prompt-cancel');
    okBtn.textContent = t('prompt.ok');
    cancelBtn.textContent = t('common.cancel');
    modal.classList.remove('hidden');

    const cleanup = () => {
      modal.classList.add('hidden');
      okBtn.removeEventListener('click', onOk);
      cancelBtn.removeEventListener('click', onCancel);
      input.removeEventListener('keydown', onKey);
      if (cancelOpenPrompt === onCancel) cancelOpenPrompt = null;
    };
    const onOk = () => { cleanup(); resolve(input.value); };
    const onCancel = () => { cleanup(); resolve(null); };
    const onKey = (e) => {
      if (e.key === 'Enter') onOk();
      else if (e.key === 'Escape') onCancel();
    };

    okBtn.addEventListener('click', onOk);
    cancelBtn.addEventListener('click', onCancel);
    input.addEventListener('keydown', onKey);
    cancelOpenPrompt = onCancel;
    setTimeout(() => input.focus(), 50);
  });
};

// Arkadaşlıktan çıkarma: kişi yerel "Çıkarılanlar" listesine düşer (js/shell-friends.js).
// Ortak gruplara DOKUNULMAZ — grup trafiği arkadaşlıktan bağımsızdır (js/space/groups.js).
window.removeFriend = async (id, opts = {}) => {
  const f = state.friends[id];
  if (!f) return false;
  const name = f.name || id;
  if (!opts.skipConfirm) {
    const confirmed = await window.showConfirm(t('friends.removeTitle'), t('friends.removeConfirm', { name }));
    if (!confirmed || !state.friends[id]) return false;
  }
  if (!f.temporary && window.TSFriends && window.TSFriends.recordRemoved) window.TSFriends.recordRemoved(id, name, f.avatar);
  delete state.friends[id];
  saveProfile();
  if (state.globalMqtt) {
    state.globalMqtt.unsubscribe(`teamsync/user/${id}/presence`);
  }
  if (!f.temporary) showToast(t('friends.removedToast', { name }), 'info');
  return true;
};

// Tek giriş noktası: arkadaşlık isteği gönder (Çıkarılanlar > Tekrar ekle, grup
// üyesi > Arkadaş ekle, profil kartı). { ok, key } döner, sonucu toast'la söyler.
window.sendFriendRequestTo = async (rawId, opts = {}) => {
  const id = window.TSFriends && window.TSFriends.normalizeId ? window.TSFriends.normalizeId(rawId) : String(rawId || '').trim().toUpperCase();
  let key = null;
  if (!id || !isValidFriendEventId(id) || id === state.friendId) key = 'friends.errorValidId';
  else if (window.TSBlock && window.TSBlock.isBlocked(id)) key = 'friends.blockedNoAdd';
  else if (state.friends[id] && !state.friends[id].temporary) key = 'friends.errorAlreadyFriend';
  else key = await deliverFriendRequest(id);
  if (!opts.quiet) {
    if (key === 'toast.waitingForConnection') showToast(t('friends.errorOffline'), 'warn');
    else if (key) showToast(t(key), 'warn');
    else showToast(t('toast.friendRequestSent'), 'ok');
  }
  return { ok: !key, key, id };
};

let presenceInterval = null;
let pingInterval = null;

// Masaüstü bildirimi: "Rahatsız Etmeyin" durumunda hiçbiri gösterilmez.
function tsNotify(title, body) {
  if (window.TSStatus && window.TSStatus.isDnd()) return;
  if (window.electronAPI && window.electronAPI.notify) window.electronAPI.notify(title, body);
}

// Kişisel konuya (teamsync/user/<ben>/events) gelen arkadaşlık olaylarının
// doğrulaması: herkese açık broker'da herkes bu konuya yazabilir.
const MAX_PENDING_FRIEND_REQUESTS = 100;
function isValidFriendEventId(id) {
  return typeof id === 'string' && /^[A-Za-z0-9_-]{3,128}$/.test(id);
}
function cleanFriendEventName(name, fallback) {
  const clean = typeof name === 'string' ? name.replace(/[\r\n\t]+/g, ' ').trim().slice(0, 60) : '';
  return clean || fallback;
}

// Kalıcı istek posta kutusu (supabase/friend_requests.sql). MQTT yalnızca
// anlık iletimdir: alıcı o an çevrimdışıysa istek sonsuza dek kayboluyordu ve
// olmayan bir ID'ye gönderilen istek de "gönderildi" diyordu. null dönüşü =
// sunucu/oturum yok ya da fonksiyon kurulmamış; çağıran eski yalnız-MQTT
// akışına düşer.
async function friendRequestRpc(fn, args) {
  if (!supabaseClient || state.accountKind !== 'cloud') return null;
  try {
    const { data, error } = await supabaseClient.rpc(fn, args || {});
    if (error) {
      console.warn(`Arkadaşlık RPC ${fn} başarısız:`, error.message);
      return null;
    }
    return data;
  } catch (e) {
    console.warn(`Arkadaşlık RPC ${fn} başarısız:`, e && e.message ? e.message : e);
    return null;
  }
}

const FRIEND_SEND_ERRORS = {
  not_found: 'friends.errorNotFound',
  self: 'friends.errorValidId',
  already_friends: 'friends.errorAlreadyFriend',
  rate_limited: 'friends.errorRateLimited'
};

// İsteği gönderir. Başarıda null, aksi halde gösterilecek çeviri anahtarı döner.
async function deliverFriendRequest(targetId) {
  if (!isValidFriendEventId(targetId) || targetId === state.friendId) return 'friends.errorValidId';
  const res = await friendRequestRpc('send_friend_request', { p_to: targetId, p_name: state.myName });
  if (FRIEND_SEND_ERRORS[res]) return FRIEND_SEND_ERRORS[res];
  if (state.globalMqtt && state.globalMqtt.connected) {
    // Çevrimiçi alıcıya anında ulaşsın; çevrimdışıysa posta kutusundan alır.
    state.globalMqtt.publish(`teamsync/user/${targetId}/events`, JSON.stringify({
      type: 'friend_request',
      id: state.friendId,
      name: state.myName,
      ...(window.TSE2E ? window.TSE2E.presenceFields() : {})
    }), { qos: 1 });
  } else if (res !== 'ok') {
    return 'toast.waitingForConnection';
  }
  // Giden istek kaydı: karşının "kabul edildi" yanıtı yalnızca bununla eşleşirse
  // arkadaşlığa dönüşür (bkz. global MQTT friend_accepted).
  if (window.TSFriends) window.TSFriends.onFriendRequestSent(targetId);
  return null;
}

// Gönderdiğimiz istek kabul edildi: karşı tarafı arkadaş listesine yaz.
function completeOutgoingFriendship(id, name) {
  const existing = state.friends[id];
  state.friends[id] = { ...(existing || {}), name, online: false };
  delete state.friends[id].temporary;
  state.friendRequests = state.friendRequests.filter(r => r.id !== id);
  saveProfile();
  showToast(`${name} ${t('toast.friendRequestAccepted')}`, 'ok');
  tsNotify('İstek Kabul Edildi', `${name} arkadaşlık isteğini kabul etti!`);
  if (state.globalMqtt) state.globalMqtt.subscribe(`teamsync/user/${id}/presence`);
  renderFriends();
}

window.clearOutgoingFriendRequest = id => friendRequestRpc('clear_friend_request', { p_to: id });

// Posta kutusunu çeker: çevrimdışıyken gelen istekleri listeye ekler, biz
// yokken kabul edilen isteklerimizi arkadaşlığa çevirir.
let friendRequestSyncBusy = false;
async function syncFriendRequests() {
  if (friendRequestSyncBusy || !state.friendId) return;
  friendRequestSyncBusy = true;
  try {
    const rows = await friendRequestRpc('list_friend_requests');
    if (!Array.isArray(rows)) return;
    const me = state.friendId;
    let added = false;
    for (const r of rows) {
      if (r.to_id === me && r.status === 'pending') {
        const existing = state.friends[r.from_id];
        if (existing && !existing.temporary) {
          // Zaten arkadaşız (ör. kabul eski sürümden yalnız MQTT ile gitti):
          // gönderen de öğrensin diye satırı kabul edildi olarak işaretle.
          friendRequestRpc('respond_friend_request', { p_from: r.from_id, p_accept: true });
          continue;
        }
        if (!isValidFriendEventId(r.from_id) || state.friendRequests.some(q => q.id === r.from_id)) continue;
        // Engellenen gönderenin isteği "Bekleyen"e hiç düşmez (posta kutusu yolu).
        if (window.TSBlock && window.TSBlock.isBlocked(r.from_id)) continue;
        if (state.friendRequests.length >= MAX_PENDING_FRIEND_REQUESTS) continue;
        const name = cleanFriendEventName(r.from_name, r.from_id);
        state.friendRequests.push({ id: r.from_id, name });
        showToast(`${name} ${t('toast.friendRequestReceived')}`, 'info');
        added = true;
      } else if (r.from_id === me && isValidFriendEventId(r.to_id)) {
        const existing = state.friends[r.to_id];
        const isFriend = existing && !existing.temporary;
        if (r.status === 'accepted') {
          if (!isFriend) completeOutgoingFriendship(r.to_id, cleanFriendEventName(r.to_name, r.to_id));
          friendRequestRpc('clear_friend_request', { p_to: r.to_id });
        } else if (!isFriend && window.TSFriends) {
          // Başka cihazdan gönderilen istekler de "Bekleyen"de görünsün.
          window.TSFriends.rememberOutgoing(r.to_id, Date.parse(r.created_at) || Date.now(), r.to_name || undefined);
        }
      }
    }
    // Posta kutusundan önce (eski sürümde ya da sunucuya ulaşılamazken)
    // yalnız MQTT ile atılmış giden istekler: sunucuya taşınır ki alıcı
    // çevrimdışıysa da görsün; var olmayan bir ID'ye gitmişse listeden düşer.
    if (window.TSFriends && window.TSFriends.outgoingIds) {
      const onServer = new Set(rows.filter(r => r.from_id === me).map(r => r.to_id));
      for (const id of window.TSFriends.outgoingIds()) {
        if (onServer.has(id)) continue;
        const res = await friendRequestRpc('send_friend_request', { p_to: id, p_name: state.myName });
        if (state.friendId !== me) return; // senkron sırasında hesap değişti
        if (res === 'not_found' || res === 'self' || res === 'already_friends') window.TSFriends.dropOutgoing(id);
      }
    }
    if (added) {
      saveProfile();
      tsNotify('Arkadaşlık İsteği', t('toast.friendRequestReceived'));
    }
  } finally {
    friendRequestSyncBusy = false;
  }
}

let friendRequestSyncTimer = null;
function startFriendRequestSync() {
  syncFriendRequests();
  if (friendRequestSyncTimer) return;
  friendRequestSyncTimer = setInterval(syncFriendRequests, 60000);
  window.addEventListener('focus', () => syncFriendRequests());
}

function markFriendOffline(friend) {
  if (!friend) return;
  friend.online = false;
  friend.room = null;
  friend.lastSeen = 0;
}

function trashIconSvg() {
  return `<svg class="trash-icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
    <path class="trash-icon-lid" d="M4 6.25h16v2H4zM8.2 4.25l.7-2h6.2l.7 2z" />
    <path class="trash-icon-body" d="M6.25 8.25h11.5l-1 13.25H7.25z" />
    <path class="trash-icon-lines" d="M9.5 11v7.25M12 11v7.25M14.5 11v7.25" />
  </svg>`;
}

function starIconSvg(filled) {
  return `<svg class="star-icon" viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" focusable="false" fill="${filled ? 'currentColor' : 'none'}" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
    <polygon points="12 2.5 15.1 8.85 22 9.85 17 14.75 18.18 21.65 12 18.35 5.82 21.65 7 14.75 2 9.85 8.9 8.85" />
  </svg>`;
}

// Kendi çevrimiçi durumumu (ad, oda, avatar URL) arkadaşlara yayınlar.
function publishPresence() {
  if (state.globalMqtt && state.globalMqtt.connected) {
    const base = {
      online: true,
      id: state.friendId,
      name: state.myName,
      // un: benzersiz kullanıcı adı (supabase/usernames.sql). Eski sürümler yok sayar.
      ...(state.myUsername ? { un: state.myUsername } : {}),
      room: state.room || null,
      avatarHash: state.myAvatarHash || null,
      // avatar: eski sürümler için eski Supabase kova adresi (resim değişene
      // dek); avr: yeni istemciler için P2P tanımlayıcısı (js/profile-media.js).
      ...(window.TSProfileMedia ? window.TSProfileMedia.presenceFields() : {}),
      // ak: hesap kimliğinin AÇIK anahtarları (uçtan uca şifreli DM için;
      // js/space/dm-e2ee.js). Eski sürümler alanı yok sayar.
      ...(window.TSE2E ? window.TSE2E.presenceFields() : {})
    };
    // Durum/özel durum/oyun/profil sürümü (js/status.js). Görünmezken null:
    // hiç yayın yapılmaz, arkadaşlar çevrimdışı görür.
    const payload = window.TSStatus ? window.TSStatus.buildPresence(base) : base;
    if (!payload) return;
    state.globalMqtt.publish(`teamsync/user/${state.friendId}/presence`, JSON.stringify(payload));
  }
}

// Arkadaşlık/presence kanalı da oda sinyalleşmesiyle aynı zaafı taşıyordu:
// TEK sabit broker (broker.emqx.io) down/hız-sınırlı/engelli olduğunda
// arkadaşlık isteği, sunucuya katılma isteği ve DM'ler sessizce HİÇ
// iletilmiyordu ("istek atılmıyor" şikayetinin kök nedeni). Oda sinyalleşmesiyle
// aynı çoklu broker istemcisi kullanılır (bkz. createMultiBrokerClient).
let globalMqttSessionId = 0;

// Hangi kimlikle bağlanıldığını tutar. Abonelik konusu (teamsync/user/<id>/
// events) BAĞLANMA ANINDAKİ state.friendId'den kurulur; kimlik sonradan
// değişirse istemci ESKİ konuda dinlemeye devam eder.
let globalMqttIdentity = null;

function setupGlobalMQTT() {
  // Kimliksiz bağlanmak, kimsenin dinlemediği bir konuya abone olmak demektir.
  if (!state.friendId) return;
  // Hesabın yerel resim deposu + eski Supabase resimlerinin bir kerelik taşınması.
  if (window.TSProfileMedia) window.TSProfileMedia.onAccount();

  if (state.globalMqtt) {
    // Aynı kimlik: mevcut bağlantı zaten doğru konuda, dokunma.
    if (globalMqttIdentity === state.friendId) return;

    // KİMLİK DEĞİŞTİ. Eskiden burada koşulsuz "return" vardı; bu yüzden
    // bağlantı kurulduktan SONRA kimliği değişen her oturum (cihaz hesabıyla
    // otomatik girip ardından isim adımından geçmek, ya da çıkış yapmadan
    // hesap değiştirmek) kendi konusuna HİÇ abone olamıyordu: arkadaşlık
    // istekleri, odaya katılma istekleri ve DM'ler o oturum boyunca sessizce
    // kayboluyordu ("istek atıyor ama bana gelmiyor" şikayetinin kök nedeni).
    // Yeni kimlikle baştan bağlanıyoruz.
    console.warn(`🔄 Arkadaşlık kimliği değişti (${globalMqttIdentity} → ${state.friendId}), broker bağlantısı yenileniyor`);
    try { state.globalMqtt.end(true); } catch (e) {}
    state.globalMqtt = null;
    globalMqttSessionId++; // bekleyen broker rotasyonlarını geçersiz kıl
  }

  globalMqttIdentity = state.friendId;
  connectGlobalBroker(++globalMqttSessionId);
  // Broker'a ulaşılamasa bile kalıcı posta kutusundaki istekler gelsin.
  startFriendRequestSync();
}

function connectGlobalBroker(session) {
  if (session !== globalMqttSessionId) return; // çıkış/hesap değişimi: bayat oturum
  const client = createMultiBrokerClient('arkadaşlık', () => 'glob-' + state.friendId + '-' + state.myId);
  // Başkasının kişisel konusuna giden olaylar uçtan uca şifrelenir (v2 zarf).
  if (window.TSE2E) window.TSE2E.attach(client);
  state.globalMqtt = client;

  client.on('connect', () => {
    // Hesap değiştirme yarışı: çıkışta state.globalMqtt null'lanır ama eski
    // istemcinin geciken connect'i hâlâ ateşlenebilir — artık bizim değilse kapat.
    if (state.globalMqtt !== client) {
      try { client.end(true); } catch (e) {}
      return;
    }
    console.log('🔗 Global MQTT (Arkadaşlık) bağlandı');
    // qos:1: dm_file_start/dm_file_chunk publish'leri QoS 1 ile atılıyor;
    // abonelik QoS 0 kalırsa broker teslimde min(pub,sub)=0'a düşürür ve
    // büyük GIF/dosya transferlerinde tek chunk kaybı yine sessizce oluşur.
    client.subscribe(`teamsync/user/${state.friendId}/events`, { qos: 1 });

    // Açılışta eski oturumdan kalan "online" bayrağını sıfırla (yanlış çevrimiçi
    // göstermesin); gerçekten çevrimiçi olanlar en geç 5 sn içinde presence ile
    // yeniden işaretlenir.
    Object.keys(state.friends).forEach(fId => {
      markFriendOffline(state.friends[fId]);
      client.subscribe(`teamsync/user/${fId}/presence`);
    });
    renderFriends();

    // Kendi presence'ımı hemen yayınla ki arkadaşlar beklemeden görsün.
    publishPresence();
    syncFriendRequests();

    if (presenceInterval) clearInterval(presenceInterval);
    presenceInterval = setInterval(publishPresence, 5000);

    // Broker değişiminden sonra grup ve sunucu konularına yeniden abone ol.
    if (window.TSGroups) window.TSGroups.onConnect(client);
    if (window.TSServers) window.TSServers.onConnect(client);

    // Removed global MQTT ping logic for serverless operation
  });
  
  // via: v2 zarfını açan gönderen kimliği (uçtan uca şifreli geldi) ya da null.
  // pre: js/space/dm-e2ee.js'in sıraya koyup çözdüğü/denetlediği olay nesnesi.
  const handleGlobalMessage = (topic, message, via, pre) => {
    if (state.globalMqtt !== client) return; // eski hesabın istemcisi, yok say
    // Arkadaş grupları ve sunucular: şifreli konular (js/space/groups.js,
    // js/space/servers.js); her motor yalnızca kendi konularını tanır.
    if (topic.startsWith('teamsync/s/')) {
      if (window.TSGroups) window.TSGroups.onMqtt(topic, message).catch(() => {});
      if (window.TSServers) window.TSServers.onMqtt(topic, message).catch(() => {});
      return;
    }
    // Sunucu davet buluşma noktaları ve herkese açık sunucu dizini
    if (topic.startsWith('teamsync/inv/') || topic.startsWith('teamsync/dir/')) {
      if (window.TSServers) window.TSServers.onMqtt(topic, message).catch(() => {});
      return;
    }
    // Kendi kişisel konum: her olay sırayla v2 çözme / düşürme denetiminden geçer.
    if (!pre && window.TSE2E && topic === `teamsync/user/${state.friendId}/events`) {
      window.TSE2E.receive(message.toString(), (data, from) => handleGlobalMessage(topic, null, from, data));
      return;
    }
    try {
      const data = pre || JSON.parse(message.toString());
      if (topic.endsWith('/presence')) {
        if (state.friends[data.id]) {
          const wasOnline = state.friends[data.id].online;
          const oldRoom = state.friends[data.id].room;
          const oldAvatarHash = state.friends[data.id].avatarHash;
          const oldAvatar = state.friends[data.id].avatar;

          // Uygulama düzgün kapanırken açıkça online:false yayınlar. Önceki kod
          // her presence paketini çevrimiçi kabul ettiği için bu paket bile
          // arkadaşın yeşil görünmesine neden oluyordu.
          if (data.online === false) {
            markFriendOffline(state.friends[data.id]);
            if (window.TSStatus) window.TSStatus.clearPresence(data.id);
            if (wasOnline || oldRoom) renderFriends();
            return;
          }

          state.friends[data.id].online = true;
          state.friends[data.id].lastSeen = Date.now();
          // Kullanıcı adı değiştirilemez: ilk görüleni sabitlenir; sonradan
          // farklı bir ad iddiası (presence konusu kimlik doğrulamasız) yok sayılır.
          // Yalnızca arkadaşın KENDİ presence konusundan gelen değer kabul edilir.
          if (typeof data.un === 'string' && /^[A-Za-z0-9_.]{3,20}$/.test(data.un) && !state.friends[data.id].username
              && topic === `teamsync/user/${data.id}/presence`) {
            state.friends[data.id].username = data.un;
            renderFriends();
            saveProfile();
          }
          if (data.ak && window.TSE2E) window.TSE2E.onAdvert(data.id, data.ak);
          state.friends[data.id].room = data.room;
          state.friends[data.id].avatarHash = data.avatarHash;

          // Yeni istemci: `avr` P2P tanımlayıcısı (baytlar arkadaştan istenir,
          // gelene dek eski resim kalır — js/profile-media.js). Eski istemci:
          // Supabase kova adresi doğrudan; ikisi de yoksa eski req_avatar akışı.
          let avatarChanged = false;
          const PMx = window.TSProfileMedia;
          const avr = PMx && PMx.isRef(data.avr) && PMx.parse(data.avr).fid === data.id ? data.avr : '';
          if (PMx) PMx.onPeerOnline(data.id);
          if (avr) {
            if (avr !== oldAvatar) PMx.adoptFriendAvatar(data.id, avr);
          } else if (typeof data.avatar === 'string' && /^https:\/\//.test(data.avatar) && safeAvatarRef(data.avatar) && data.avatar !== oldAvatar) {
            state.friends[data.id].avatar = data.avatar;
            avatarChanged = true;
          } else if (data.avatarHash && oldAvatarHash !== data.avatarHash) {
            // Eski istemciler / base64 avatarlar için geri uyumluluk.
            state.globalMqtt.publish(`teamsync/user/${data.id}/events`, JSON.stringify({
              type: 'req_avatar',
              fromId: state.friendId
            }));
          }

          // Durum / özel durum / oyun değiştiyse de liste yeniden çizilir
          // (yalnızca geçen süre değiştiyse ÇİZİLMEZ — sayaç kendi işler).
          const richChanged = window.TSStatus ? window.TSStatus.ingestPresence(data.id, data) : false;
          if (!wasOnline) {
            // Çevrimdışıyken bekleyen DM'ler ve grup davetleri/anahtarları şimdi gider.
            if (window.TSDMX) window.TSDMX.onFriendOnline(data.id);
            if (window.TSGroups) window.TSGroups.onFriendOnline(data.id);
          }
          if (!wasOnline || oldRoom !== data.room || oldAvatarHash !== data.avatarHash || avatarChanged || richChanged) {
            renderFriends();
          } else {
            const dot = document.getElementById(`status-${data.id}`);
            if (dot) dot.classList.add('online');
          }
        }
      } else if (topic.endsWith('/events')) {
        if (!data || typeof data !== 'object') return;
        // __e2e yalnızca yerelde, v2 zarfı açıldıysa konur (karşı taraf koyamaz).
        // Sayılamaz (enumerable:false): imza doğrulamalarına (canonical/spread)
        // ve JSON'a hiç girmez.
        delete data.__e2e;
        if (via) Object.defineProperty(data, '__e2e', { value: via, enumerable: false });
        let senderId = data.id || data.fromId;
        // Engellenen kişi (js/shell-friends.js TSBlock): HİÇBİR işleyici çalışmadan
        // düşürülür — DM/dosya/yazıyor/tepki/onay, arkadaşlık isteği, katılma isteği,
        // oda/arama daveti (server_invite_received, call_cancel/decline), grup daveti,
        // profil isteği. İstisna: ortak grup/sunucu anahtar trafiği (grp_key, srv_*)
        // ve yalnızca bizim isteğimize gelen res_profile — paylaşılan alanlar çalışsın.
        if (window.TSBlock && (window.TSBlock.isBlocked(data.id) || window.TSBlock.isBlocked(data.fromId))) {
          const shared = ['grp_key', 'srv_kreq', 'srv_key', 'srv_gone', 'res_profile'];
          if (!shared.includes(data.type)) return;
        }
        // Arkadaşlıktan çıkarılan (Çıkarılanlar) kişiden DM gelmez.
        if (senderId && !(state.friends[senderId] && !state.friends[senderId].temporary)
          && ['dm_msg', 'dm_file_start', 'dm_file_chunk', 'dm_typing', 'dm_react'].includes(data.type)
          && window.TSFriends && window.TSFriends.wasRemoved && window.TSFriends.wasRemoved(senderId)) {
          return;
        }
        if (senderId && state.friends[senderId] && state.friends[senderId].isMuted) {
          const blockedEvents = ['dm_msg', 'dm_file_start', 'dm_file_chunk', 'room_join_request', 'server_invite_received'];
          if (blockedEvents.includes(data.type)) {
            return;
          }
        }
        
        // ping_latency_req removed for serverless operation

        if (data.type === 'friend_request' || data.type === 'friend_accepted') {
          if (!isValidFriendEventId(data.id) || data.id === state.friendId) return;
          const reqName = cleanFriendEventName(data.name, data.id);
          // Odada DM açılınca oluşan geçici (temporary) kayıt gerçek arkadaşlık
          // değildir: eskiden varlığı yüzünden gelen istek de, karşının kabulü
          // de sessizce yok sayılıyordu (oda içinden eklenen arkadaşlık bir
          // tarafta hiç tamamlanmıyordu).
          const existing = state.friends[data.id];
          if (existing && !existing.temporary) return;
          // "Kabul edildi" yalnızca gerçekten istek gönderdiğimiz birinden kabul
          // edilir. Aksi halde herkese açık broker'da herhangi biri tek bir
          // mesajla kendini arkadaş listene ekleyebiliyordu (ve arkadaşlara
          // açık olan grup davetleri gibi yolları kullanabiliyordu). İstenmemiş
          // bir kabul, onaya düşen normal bir istek olarak gösterilir.
          const requested = window.TSFriends && typeof window.TSFriends.wasRequested === 'function'
            ? window.TSFriends.wasRequested(data.id) : false;
          // Hesap anahtarı: yalnızca henüz sabitlenmiş anahtar yoksa (TOFU) alınır.
          if (data.ak && window.TSE2E && window.TSCrypto && !window.TSCrypto.peerKeys(data.id)) window.TSE2E.onAdvert(data.id, data.ak);
          if (data.type === 'friend_accepted' && requested) {
            completeOutgoingFriendship(data.id, reqName);
            friendRequestRpc('clear_friend_request', { p_to: data.id });
          } else if (!state.friendRequests.find(r => r.id === data.id) && state.friendRequests.length < MAX_PENDING_FRIEND_REQUESTS) {
            state.friendRequests.push({ id: data.id, name: reqName });
            saveProfile();
            showToast(`${reqName} ${t('toast.friendRequestReceived')}`, 'info');
            tsNotify('Arkadaşlık İsteği', `${reqName} sana arkadaşlık isteği gönderdi!`);
            renderFriends();
          }
        } else if (data.type === 'room_join_request') {
          // Katılma isteği yalnızca gerçek (geçici olmayan) bir arkadaştan kabul
          // edilir ve kayıtlı adıyla gösterilir. Eskiden herkes bir arkadaşının
          // adını yazıp "Kabul" ile oda ID + şifresini alabiliyordu; doğrulanmamış
          // id ('#' gibi) ile yanıt konusu da MQTT joker karakterine dönüşüyordu.
          const reqFriend = isValidFriendEventId(data.id) ? state.friends[data.id] : null;
          if (!reqFriend || reqFriend.temporary) return;
          const reqName = cleanFriendEventName(reqFriend.name, data.id);
          if (state.room) {
            showJoinRequestNote(data.id, reqName);
            if (!(window.TSStatus && window.TSStatus.isDnd())) playSound('on');
            tsNotify('Katılma İsteği', `${reqName} odanıza katılmak istiyor.`);
          } else {
            state.globalMqtt.publish(`teamsync/user/${data.id}/events`, JSON.stringify({
              type: 'room_join_declined',
              id: state.friendId,
              name: state.myName
            }), { qos: 1 });
          }
        } else if (data.type === 'room_join_accepted') {
          // Yalnızca BİZİM bu kişiye gönderdiğimiz bekleyen katılma isteğinin
          // yanıtı kabul edilir. Eskiden herhangi biri tek bir mesajla uygulamayı
          // kendi odasına otomatik katılmaya (ve mikrofonu açmaya) zorlayabiliyordu.
          const pendingJoin = state.pendingJoinTarget;
          if (!pendingJoin || pendingJoin.id !== data.id || Date.now() - pendingJoin.at > 60000) return;
          if (typeof data.roomId !== 'string' || !data.roomId.trim() || data.roomId.length > 128) return;
          if (state.joinAcceptanceRoom === data.roomId) return;
          state.pendingJoinTarget = null;
          state.joinAcceptanceRoom = data.roomId;
          clearInterval(joinReqRetryTimer);
          clearTimeout(joinReqAnswerTimer);
          showToast(`${data.name} ${t('toast.requestAcceptedConnecting')}`, 'ok');
          document.getElementById('step-action').classList.add('hidden'); document.querySelector('.login-card').classList.remove('expanded');
          const joinIdInput = document.getElementById('join-id');
          const joinPwInput = document.getElementById('join-password');
          const btnJoin = document.getElementById('btn-join');
          if(joinIdInput && btnJoin) {
             // Route broker-driven joins through the same visible form state
             // as a manual join. This avoids starting getUserMedia and the
             // room operation while the action screen is still mounted.
             document.getElementById('step-join')?.classList.remove('hidden');
             joinIdInput.value = data.roomId;
             if(joinPwInput) joinPwInput.value = data.password || '';
             setTimeout(() => btnJoin.click(), 0);
          }
        } else if (data.type === 'room_join_declined') {
          const pendingJoin = state.pendingJoinTarget;
          if (!pendingJoin || pendingJoin.id !== data.id) return;
          state.pendingJoinTarget = null;
          clearInterval(joinReqRetryTimer);
          clearTimeout(joinReqAnswerTimer);
          showToast(`${data.name} ${t('toast.joinRequestDeclined')}`, 'warn');
        } else if (data.type === 'server_invite_received') {
          // Birebir / toplantı araması (js/teams/direct-call.js): zil çalan kart.
          // Eski istemciler 'call' alanını yok sayıp aşağıdaki davet bildirimini gösterir.
          if (data.call && window.TSDirectCall && window.TSDirectCall.onIncoming(data)) return;
          // Davet yalnızca gerçek bir arkadaştan; ad, sahte olmasın diye kayıtlı addan.
          const invFriend = isValidFriendEventId(data.id) ? state.friends[data.id] : null;
          if (!invFriend || invFriend.temporary) return;
          if (typeof data.roomId !== 'string' || !data.roomId.trim() || data.roomId.length > 128) return;
          // Davet spamı koruması: aynı kişiden 5 sn içinde gelen tekrar davetleri yok say
          const inviteNow = Date.now();
          if (!state.lastInviteReceivedAt) state.lastInviteReceivedAt = {};
          if (inviteNow - (state.lastInviteReceivedAt[data.id] || 0) >= 5000) {
            state.lastInviteReceivedAt[data.id] = inviteNow;
            showServerInviteNotification({ id: data.id, name: cleanFriendEventName(invFriend.name, data.id), roomId: data.roomId, password: typeof data.password === 'string' ? data.password : '' });
          }
        } else if (data.type === 'call_decline' || data.type === 'call_cancel' || data.type === 'call_end' || data.type === 'call_accept') {
          if (window.TSDirectCall) window.TSDirectCall.onEvent(data);
        } else if (data.type === 'req_profile' || data.type === 'res_profile') {
          if (window.TSProfile) window.TSProfile.onEvent(data);
        } else if (data.type === 'acct_dev') {
          // Aynı hesabın öbür cihazları (Ayarlar > Bağlantılar, js/net-settings.js):
          // hesap kodundan türetilen anahtarla şifreli; çözülemeyen yok sayılır.
          if (data.fromId === state.friendId && window.TSNetSettings) window.TSNetSettings.onAccountEvent(data);
        } else if (data.type === 'req_pmedia' || data.type === 'res_pmedia') {
          // Profil görselleri P2P (js/profile-media.js); sunucu hiç görmez.
          if (window.TSProfileMedia) window.TSProfileMedia.onEvent(data);
        } else if (data.type === 'req_avatar') {
          // Eski sürüm istemciler sorar. Resim baytı (base64) artık gönderilmez:
          // yalnızca eski Supabase kova adresi (resim değişmediyse) ya da null →
          // eski istemci baş harfi gösterir. (Eskiden giden base64, eski istemcinin
          // arkadaş listesiyle Supabase'e yazılıyordu.)
          if (state.myAvatar && !(window.TSStatus && window.TSStatus.isInvisible()) && isValidFriendEventId(data.fromId)) {
            state.globalMqtt.publish(`teamsync/user/${data.fromId}/events`, JSON.stringify({
              type: 'res_avatar',
              fromId: state.friendId,
              avatar: window.TSProfileMedia ? (window.TSProfileMedia.legacyAvatar() || null) : null
            }));
          }
        } else if (data.type === 'res_avatar') {
          const cur = state.friends[data.fromId];
          // P2P tanımlayıcısı olan (yeni sürüm) arkadaşın avatarı eski akışla ezilmez.
          if (cur && !(window.TSProfileMedia && window.TSProfileMedia.isRef(cur.avatar))) {
            state.friends[data.fromId].avatar = safeAvatarRef(data.avatar) || null;
            saveProfile();
            // Arkadaş listesini hemen yeniden çiz: yeni gelen profil fotoğrafı
            // uygulamayı yeniden başlatmadan görünür olsun (item 8).
            renderFriends();
          }
        } else if (data.type === 'dm_msg' || data.type === 'dm_file_start' || data.type === 'dm_file_chunk') {
          receiveDM(data.fromId, data);
        } else if (data.type === 'dm_typing') {
          if (window.TSTyping) window.TSTyping.onDmTypingEvent(data);
        } else if (data.type === 'dm_react') {
          if (window.TSDMX) window.TSDMX.onReact(data);
        } else if (data.type === 'dm_ack') {
          if (window.TSDMX) window.TSDMX.onAck(data);
        } else if (data.type === 'grp_invite' || data.type === 'grp_key') {
          if (window.TSGroups) window.TSGroups.onPersonalEvent(data);
        } else if (data.type === 'srv_kreq' || data.type === 'srv_key' || data.type === 'srv_gone') {
          if (window.TSServers) window.TSServers.onPersonalEvent(data).catch(() => {});
        }
      }
    } catch(e) {}
  };
  client.on('message', (topic, message) => handleGlobalMessage(topic, message, null, null));
}

setInterval(() => {
  const now = Date.now();
  let changed = false;
  Object.keys(state.friends).forEach(fId => {
    if (state.friends[fId].online && now - (state.friends[fId].lastSeen || 0) > 15000) {
      markFriendOffline(state.friends[fId]);
      changed = true;
    }
  });

  // Sadece noktayı söndürmek yeterli değil: "Sunucuda" metni ve katıl butonu
  // da DOM'dan kaldırılmalı.
  if (changed) renderFriends();

  // Yarım kalan DM dosya transferleri: gönderen ortada çevrimdışı olursa
  // biriken base64 chunk'lar süresiz bellekte kalıyordu — 2 dk sessiz kalan
  // transfer düşürülür (aktif transferde her chunk lastChunkAt'i tazeler)
  Object.keys(state.incomingDMFiles || {}).forEach(fileId => {
    const f = state.incomingDMFiles[fileId];
    if (f && now - (f.lastChunkAt || 0) > 120000) {
      // Önceden tamamen sessizdi: chunk kaybı yüzünden yarım kalan bir GIF/dosya
      // hiçbir iz bırakmadan yok oluyordu. En azından alıcıya bildiriyoruz.
      const senderName = state.friends[f.fromId]?.name || 'Biri';
      showToast(`${senderName} ${t('toast.transferFailed')}`, 'warn');
      delete state.incomingDMFiles[fileId];
    }
  });

  // Oda dosya transferleri de bağlantı kopunca alınan Uint8Array parçalarını
  // bellekte tutmamalı. Aktif olmayan transferleri süre aşımında düşür.
  fileBuffer.forEach((f, fileId) => {
    if (f && now - (f.lastChunkAt || 0) > 120000) fileBuffer.delete(fileId);
  });
}, 10000);


// Bir RTCIceServer girdisinin TURN taşıyıp taşımadığını söyler. urls hem tek
// bir string hem de dizi olabilir (aşağıda host başına gruplanıyor), bu yüzden
// "typeof s.urls === 'string'" varsayan her kontrol bu yardımcıdan geçmeli.
function iceEntryHasTurn(s, requireCredential = true) {
  if (!s || !s.urls) return false;
  if (requireCredential && !s.username) return false;
  const list = Array.isArray(s.urls) ? s.urls : [s.urls];
  return list.some(u => typeof u === 'string' && /^turns?:/.test(u));
}

// İLK bağlantı için taşıma politikası. Kullanıcı kalıcı relay modundaysa ya da
// bir tünel (WARP) algılandıysa doğrudan relay ile başlanır — WARP altında
// doğrudan P2P neredeyse hiç kurulmadığı için 'all' ile başlamak yalnızca
// onlarca saniye ölü aday denemesi demek. TURN yoksa relay anlamsızdır, o
// durumda 'all' kalır (kilitlenmemek için). Sonraki denemelerde
// applyIceEscalationPolicy devralır ve gerekirse 'all'a geri döner.
function preferredIceTransportPolicy() {
  if (state.useRelay) return 'relay';
  if ((state.warpDetected || state.symmetricNatDetected) && getIceServers().some(s => iceEntryHasTurn(s))) return 'relay';
  return 'all';
}

// TEK bir TURN ana bilgisayarı için denenecek URL listesini üretir.
//
// Neden bu kadar kısıtlı: Chromium her (URL × ağ arayüzü) için ayrı bir
// TurnPort ve ayrı bir Allocate transaction açar. Var olmayan/ulaşılamayan
// her hedef, STUN retransmit zamanlaması yüzünden (250+500+1000+2000+4000+
// 8000×4 ms) ICE toplamayı ~40 SANİYE boyunca "gathering" durumunda tutar.
// Eski kod host başına 6 URL üretiyordu (udp:80, udp:443, tcp:80, tcp:443,
// tls:443 + orijinal) ve buna IP-literal kopyalar ekleniyordu: tek TURN
// hostunda 19 iceServer / 16 TURN URL. Kullanıcının makinesindeki sanal
// adaptörlerle (WSL, Hyper-V, Radmin, WARP tüneli) çarpılınca ~96 Allocate
// isteği ediyordu. Ayrıca W3C spec'i 32'den fazla iceServer girdisini hata
// vermeden SESSİZCE yok sayar.
//
// DAR MOD (varsayılan) — host başına en fazla 3 URL:
//   • kullanıcının kendi yazdığı URL (genelde udp:3478) → UDP açıkken en hızlı
//   • turn:host:443?transport=tcp                        → UDP kapalıyken
//   • turns:host:443?transport=tcp                       → DPI/derin inceleme
//   Bu üçlü, pratikte karşılaşılan ağ durumlarının hepsini kapsar.
//
// GENİŞ MOD (state.iceWideMode) — ilk toplama hiç relay adayı üretemezse
//   açılır: :80 varyantları ve (DNS çözülemiyorsa) IP-literal kopyalar eklenir.
//   Eski kodun dayanıklılığı böylece kaybolmuyor; sadece maliyeti yalnızca
//   gerçekten gerektiğinde ödeniyor.
function buildTurnUrlList(rawUrl, wide) {
  const p = parseTurnHost(rawUrl);
  if (!p || isIpLiteral(p.host)) return [rawUrl];

  const urls = [rawUrl];
  const push = u => { if (!urls.includes(u)) urls.push(u); };

  push(`turn:${p.host}:443?transport=tcp`);
  push(`turns:${p.host}:443?transport=tcp`);

  if (wide) {
    push(`turn:${p.host}:80?transport=tcp`);
    push(`turn:${p.host}:80`);
    push(`turn:${p.host}:443`);
    // DNS bozuksa son çare: önbellekteki IP'lerle doğrudan. turns: (TLS)
    // sertifika ad doğrulaması gerektirdiği için IP'ye çevrilmez.
    const entry = getTurnIpCache()[p.host];
    if (entry && Array.isArray(entry.ips)) {
      entry.ips.slice(0, 2).forEach(ip => {
        push(`turn:${ip}:443?transport=tcp`);
        push(`turn:${ip}:80?transport=tcp`);
      });
    }
  }
  return urls;
}

function getIceServers() {
  const customUrl = localStorage.getItem('teamsync_turn_url') || '';
  const customUser = localStorage.getItem('teamsync_turn_user') || '';
  const customPass = localStorage.getItem('teamsync_turn_pass') || '';
  const wide = !!state.iceWideMode;

  // İki STUN, ama FARKLI SAĞLAYICILARDAN. Eski liste üçtü ve ikisi aynı
  // sağlayıcıydı (stun.l / stun1.l — ikisi de Google), yani gerçek yedeklilik
  // yoktu. STUN portları paralel toplandığı için ikinci sağlayıcı duvar saati
  // maliyeti eklemez; buna karşılık TURN yapılandırmamış kullanıcı (çoğunluk)
  // tek bir sağlayıcının engellenmesine karşı korunmuş olur.
  const servers = [
    { urls: 'stun:stun.l.google.com:19302' },
    { urls: 'stun:stun.cloudflare.com:3478' }
  ];

  // Aynı ana bilgisayar için birden fazla girdi üretmeyi engeller: Metered gibi
  // API'ler aynı hostu udp/tcp/tls olarak ayrı ayrı döndürür, biz zaten o
  // varyantları buildTurnUrlList içinde üretiyoruz.
  const seenHosts = new Set();
  const addTurn = (rawUrl, user, pass) => {
    if (typeof rawUrl !== 'string' || !/^turns?:/.test(rawUrl) || !user || !pass) return;
    const p = parseTurnHost(rawUrl);
    const key = (p ? p.host : rawUrl) + '|' + user;
    if (seenHosts.has(key)) return;
    seenHosts.add(key);
    servers.push({ urls: buildTurnUrlList(rawUrl, wide), username: user, credential: pass });
  };

  // NOT: openrelay.metered.ca (openrelayproject) servisi kapandı; ölü TURN
  // sunucuları ICE toplamayı yavaşlatıp bağlantıyı geciktirdiği için listeden
  // çıkarıldı. CGNAT/simetrik NAT arkasındaki kullanıcılar için ayarlardan
  // kendi TURN bilgilerinizi girin (ör. metered.ca / expressturn.com ücretsiz hesap).
  // TURN URL alanına https://... yazılırsa API'den otomatik çekilir (aşağıya bkz).
  if (customUrl && !customUrl.startsWith('http') && customUser && customPass) {
    // Virgülle ayrılmış birden çok URL desteklenir (aynı kullanıcı adı/şifre ile)
    customUrl.split(',').map(u => u.trim()).filter(Boolean).forEach(u => addTurn(u, customUser, customPass));
  }

  // Metered API'den otomatik çekilen sunucular
  if (Array.isArray(state.dynamicTurnServers)) {
    state.dynamicTurnServers.forEach(s => { if (s) addTurn(s.urls, s.username, s.credential); });
  }

  // Odadaki başka bir üyenin (ör. kurucunun) paylaştığı TURN bilgileri:
  // tek kişinin TURN girmesi odadaki herkesin bağlanabilmesine yeter.
  if (Array.isArray(state.sharedTurn)) {
    state.sharedTurn.forEach(s => { if (s) addTurn(s.urls, s.username, s.credential); });
  }
  return servers;
}

// ---- TURN DNS dayanıklılığı (WARP/VPN/DPI araçlarına karşı) ----
// Cloudflare WARP gibi araçlar yerel DNS'i bozabiliyor (socket_manager
// errorcode -105: TURN sunucu adı çözülemiyor). Bu durumda TURN hiç
// devreye giremediği için bağlantı tamamen düşüyor. Çözüm: sunucu adları
// DoH ile (IP-literal uç noktalar üzerinden, yerel DNS'e hiç dokunmadan)
// çözülüp turn: URL'lerinin IP tabanlı kopyaları listeye eklenir.
// turns: (TLS) sertifika ana bilgisayar adı doğrulaması gerektirdiğinden
// IP'ye çevrilmez; TLS yedeği zaten ad tabanlı girişte duruyor.

function getTurnIpCache() {
  try { return JSON.parse(localStorage.getItem('teamsync_turn_ip_cache') || '{}'); } catch (e) { return {}; }
}

function parseTurnHost(url) {
  const m = /^(turns?):([^:?\/]+)(:\d+)?(\?.*)?$/.exec((url || '').trim());
  if (!m) return null;
  return { scheme: m[1], host: m[2], port: m[3] || '', query: m[4] || '' };
}

function isIpLiteral(host) {
  return /^\d{1,3}(\.\d{1,3}){3}$/.test(host) || host.includes('[');
}

// NOT: expandTurnFamily() ve expandTurnWithIpVariants() kaldırıldı. Yaptıkları
// iş artık buildTurnUrlList() içinde, iki kademeli (dar/geniş) olarak yapılıyor:
// IP-literal kopyalar yalnızca geniş modda, yani ilk toplama relay adayı
// üretemediğinde ekleniyor. getTurnIpCache/parseTurnHost/isIpLiteral hâlâ
// kullanılıyor (yukarıda).

// Ana bilgisayar adını yerel DNS'i atlayarak çözer. Uç noktalar IP-literal
// olduğu için bozuk yerel DNS bu isteği etkileyemez.
async function dohResolve(host) {
  const endpoints = [
    { url: `https://1.1.1.1/dns-query?name=${encodeURIComponent(host)}&type=A`, headers: { accept: 'application/dns-json' } },
    { url: `https://8.8.8.8/resolve?name=${encodeURIComponent(host)}&type=A`, headers: {} }
  ];
  // Metered gibi servislerin DNS'i her sorguda TEK (ve her seferinde farklı)
  // relay düğümü dönebiliyor; düğümlerin sağlığı da birbirinden bağımsız.
  // Tek IP'ye mahkûm kalmamak için iki uçtan da sorup benzersiz IP'leri
  // biriktiriyoruz — bozuk bir düğüme denk gelirsek diğerleri kurtarır.
  const ips = new Set();
  for (let round = 0; round < 2 && ips.size < 2; round++) {
    for (const ep of endpoints) {
      try {
        const res = await fetch(ep.url, { headers: ep.headers, signal: AbortSignal.timeout(4000) });
        const data = await res.json();
        (data.Answer || [])
          .filter(a => a && a.type === 1 && /^\d{1,3}(\.\d{1,3}){3}$/.test(a.data))
          .forEach(a => ips.add(a.data));
      } catch (e) {}
      if (ips.size >= 4) break;
    }
  }
  return [...ips];
}

// Yapılandırılmış tüm TURN ana bilgisayar adlarını DoH ile çözüp önbelleğe
// yazar. Çözüm başarısız olursa eski önbellek (son bilinen IP'ler) kalır.
async function resolveTurnHostsViaDoH() {
  const hosts = new Set();
  // turns: hostları da toplanır: kullanıcı SADECE turns: girmiş olsa bile
  // expandTurnFamily o hosttan turn: (udp/tcp) varyantları üretir ve bunların
  // IP-literal kopyaları için çözülmüş IP gerekir.
  const collect = u => {
    const p = parseTurnHost(u);
    if (p && !isIpLiteral(p.host)) hosts.add(p.host);
  };
  (localStorage.getItem('teamsync_turn_url') || '').split(',').forEach(collect);
  if (Array.isArray(state.dynamicTurnServers)) state.dynamicTurnServers.forEach(s => s && collect(s.urls));
  if (Array.isArray(state.sharedTurn)) state.sharedTurn.forEach(s => s && collect(s.urls));
  if (!hosts.size) return;
  const cache = getTurnIpCache();
  let changed = false;
  for (const host of hosts) {
    const ips = await dohResolve(host);
    if (ips.length) {
      // Eski önbellekteki IP'lerle birleştir (yeniler önde): düğüm sağlığı
      // zamanla değişiyor, bilinen alternatif düğümleri elde tutmak tek
      // bozuk düğüme kilitlenmeyi önler.
      const prev = (cache[host] && Array.isArray(cache[host].ips)) ? cache[host].ips : [];
      const merged = [...new Set([...ips, ...prev])].slice(0, 4);
      cache[host] = { ips: merged, ts: Date.now() };
      changed = true;
      console.log(`🧭 TURN DoH çözümü: ${host} → ${merged.join(', ')}`);
    }
  }
  if (changed) localStorage.setItem('teamsync_turn_ip_cache', JSON.stringify(cache));
}

// TURN URL alanına bir Metered credential API adresi yazılırsa
// (https://ORNEK.metered.live/api/v1/turn/credentials?apiKey=XXX)
// sunucu listesini otomatik indirir.
async function refreshDynamicTurn() {
  const customUrl = localStorage.getItem('teamsync_turn_url') || '';
  if (!customUrl.startsWith('http')) return;
  try {
    // Timeout ŞART: bu istek eskiden sınırsızdı. WARP/VPN DNS'i bozduğunda
    // Chromium'un varsayılan ağ timeout'larına kadar (onlarca saniye) asılı
    // kalıp odaya girişi tamamen durduruyordu.
    const res = await fetch(customUrl, { signal: AbortSignal.timeout(3000) });
    const list = await res.json();
    if (Array.isArray(list)) {
      state.dynamicTurnServers = list.filter(s => s && typeof s.urls === 'string').slice(0, 8);
      console.log('🌍 TURN API üzerinden', state.dynamicTurnServers.length, 'sunucu alındı');
    }
  } catch (e) {
    console.warn('TURN API isteği başarısız:', e && e.message ? e.message : e);
    showToast(t('toast.turnApiFailed'), 'warn');
  }
}

// Paylaşılabilir TURN yapılandırması (hello mesajıyla odaya yayınlanır)
function getShareableTurn() {
  const out = [];
  const customUrl = localStorage.getItem('teamsync_turn_url') || '';
  const customUser = localStorage.getItem('teamsync_turn_user') || '';
  const customPass = localStorage.getItem('teamsync_turn_pass') || '';
  if (customUrl && !customUrl.startsWith('http') && customUser && customPass) {
    customUrl.split(',').map(u => u.trim()).filter(Boolean).forEach(u => {
      out.push({ urls: u, username: customUser, credential: customPass });
    });
  }
  if (Array.isArray(state.dynamicTurnServers)) {
    state.dynamicTurnServers.forEach(s => {
      if (s && typeof s.urls === 'string' && /^turns?:/.test(s.urls)) out.push(s);
    });
  }
  return out.length ? out.slice(0, 4) : null;
}

// Odadaki bir üyeden gelen TURN yapılandırmasını uygula. Kurulmakta olan/
// başarısız bağlantılar yeni sunucularla yeniden denenir.
function applySharedTurn(turnList) {
  if (!Array.isArray(turnList) || !turnList.length) return;
  const clean = turnList.filter(s =>
    s && typeof s.urls === 'string' && /^turns?:/.test(s.urls) &&
    typeof (s.username || '') === 'string' && typeof (s.credential || '') === 'string'
  ).slice(0, 4);
  if (!clean.length) return;
  // Odadaki TÜM üyelerin TURN'leri birleşik ve tekrarsız tutulur. Eskiden tek
  // bir yuva vardı: farklı TURN'lü iki üyenin hello'ları (1.5–3 sn'de bir)
  // birbirini eziyor, her seferinde backoff sıfırlanıp henüz bağlanmamış
  // bağlantılar yeniden başlatılıyordu — relay bağlantısı hiç tamamlanamıyordu.
  // Aynı adres + kullanıcı adı = aynı girdi: şifre (credential) değiştiyse
  // YERİNDE güncellenir. Eskiden yenisi sona ekleniyor, getIceServers ilkini
  // (eski şifreyi) tuttuğu için yenilenen kimlik hiç kullanılmıyordu.
  const slotOf = s => `${s.urls}|${s.username || ''}`;
  const merged = Array.isArray(state.sharedTurn) ? state.sharedTurn.slice() : [];
  // Sınır SUNUCU başınadır, ham girdi başına değil: tek bir Metered hesabı
  // aynı sunucu için 4 taşıma (udp/tcp/tls…) girdisi paylaşır; ham girdi
  // sınırı iki böyle üyeyle dolup üçüncü üyenin farklı TURN'ünü dışarıda
  // bırakıyordu. Kullanıcı adını dönen sağlayıcılar (Cloudflare) da aynı
  // sunucu sayılır.
  const hostOf = s => (parseTurnHost(s.urls) || {}).host || s.urls;
  const hosts = new Set(merged.map(hostOf));
  let added = 0;
  clean.forEach(s => {
    const entry = { urls: s.urls, username: s.username || '', credential: s.credential || '' };
    const idx = merged.findIndex(m => slotOf(m) === slotOf(entry));
    if (idx >= 0) {
      if (merged[idx].credential !== entry.credential) { merged[idx] = entry; added++; }
      return;
    }
    if (merged.length >= 24) return;
    if (!hosts.has(hostOf(entry)) && hosts.size >= 6) return;
    hosts.add(hostOf(entry));
    merged.push(entry);
    added++;
  });
  if (!added) return; // yeni bir sunucu yok: hiçbir şeyi yeniden başlatma
  state.sharedTurn = merged;
  state.sharedTurnSerialized = JSON.stringify(merged);
  console.log('🔁 Odadan TURN yapılandırması alındı:', clean.map(s => s.urls).join(', '));
  showToast(t('toast.turnInfoReceived'), 'info');
  // Paylaşılan sunucu adlarını da DoH ile çöz; tamamlanınca bağlanamayan
  // peer'lara IP varyantlarını da içeren güncel yapılandırma uygulanır.
  resolveTurnHostsViaDoH().then(() => {
    state.peers.forEach((peer, peerId) => {
      const st = peer.pc ? peer.pc.iceConnectionState : null;
      if (st === 'connected' || st === 'completed') return;
      try {
        peer.pc.setConfiguration({
          iceServers: getIceServers(),
          iceTransportPolicy: preferredIceTransportPolicy()
        });
      } catch (e) {}
    });
  }).catch(() => {});
  state.peers.forEach((peer, peerId) => {
    const st = peer.pc ? peer.pc.iceConnectionState : null;
    if (st === 'connected' || st === 'completed') return;
    try {
      peer.pc.setConfiguration({
        iceServers: getIceServers(),
        iceTransportPolicy: preferredIceTransportPolicy()
      });
      peer.lastRestartAt = 0; // hemen denemeye izin ver
      peer.restartBackoffStep = 0; // yeni TURN bilgisi geldi: backoff'u da sıfırla
      attemptIceRestart(peerId);
    } catch (e) {
      console.warn('setConfiguration başarısız:', e && e.message ? e.message : e);
    }
  });
}

// Cloudflare WARP (veya benzeri, trafiği Cloudflare'den geçiren bir tünel)
// açık mı? 1.1.1.1/cdn-cgi/trace IP-literal olduğu için bozuk DNS'ten
// etkilenmez; yanıttaki warp=on/plus alanı isteğin WARP tünelinden çıktığını
// söyler. Amaç: kullanıcıyı erken uyarmak ve tanı mesajlarını isabetli kılmak
// (WARP altında doğrudan P2P neredeyse hep düşer, TURN şart).
async function detectTunnelInterference() {
  try {
    // Ana süreç üzerinden: /cdn-cgi/trace CORS başlığı göndermediği için
    // renderer fetch'i "Failed to fetch" ile düşer, main process düşmez.
    const warp = (window.electronAPI && window.electronAPI.detectWarp)
      ? await window.electronAPI.detectWarp()
      : null;
    if (!warp) { state.warpDetected = false; return; }
    state.warpDetected = true;
    console.warn('🛡️ Cloudflare WARP algılandı (warp=' + warp + ') — doğrudan P2P büyük olasılıkla çalışmaz, TURN yolları önceliklendirilecek');
    const hasTurn = getIceServers().some(s => iceEntryHasTurn(s));
    showToast(hasTurn
      ? t('toast.warpDetectedWithTurn')
      : t('toast.warpDetectedNoTurn'), 'warn');

    // Bu fonksiyon odaya girişi bloklamasın diye await'siz çağrılıyor; sonuç
    // geldiğinde ilk peer bağlantıları çoktan kurulmaya başlamış olabilir ve
    // onlar hâlâ 'all' politikasıyla ölü doğrudan yolları deniyordur. Henüz
    // bağlanmamış olanları hemen relay'e çekiyoruz — yoksa WARP tespitinin
    // pratikte hiçbir etkisi olmuyordu.
    if (!hasTurn) return;
    state.peers.forEach((peer) => {
      if (!peer.pc) return;
      const st = peer.pc.iceConnectionState;
      if (st === 'connected' || st === 'completed') return;
      try {
        peer.pc.setConfiguration({
          iceServers: getIceServers(),
          iceTransportPolicy: preferredIceTransportPolicy()
        });
      } catch (e) {}
    });
  } catch (e) {}
}

// Bağlantı kurulamayınca sebebini kullanıcıya söyle
async function diagnoseIceFailure(peerId) {
  const peer = state.peers.get(peerId);
  if (!peer || !peer.pc) return;
  try {
    const stats = await peer.pc.getStats();
    const types = new Set();
    stats.forEach(r => {
      if (r.type === 'local-candidate' && r.candidateType) types.add(r.candidateType);
    });
    console.log('🩺 ICE tanı — yerel aday türleri:', [...types].join(', ') || 'yok');
    const hasTurnConfigured = getIceServers().some(s => iceEntryHasTurn(s, false));

    // Dar TURN listesi relay adayı üretemedi → GENİŞ MODA GEÇ. Bundan sonraki
    // getIceServers() çağrıları :80 varyantlarını ve (DNS bozuksa) önbellekteki
    // IP-literal kopyaları da içerir. Hızlı yol önce denenir, pahalı yol ancak
    // gerçekten gerektiğinde devreye girer.
    if (hasTurnConfigured && !types.has('relay') && !state.iceWideMode) {
      state.iceWideMode = true;
      console.warn('🧰 ICE geniş moda geçildi: dar TURN listesi relay adayı üretemedi');
    }
    if (!types.has('srflx') && !types.has('relay')) {
      showToast(t('toast.stunBlocked'), 'danger');
    } else if (!hasTurnConfigured) {
      showToast(state.warpDetected
        ? t('toast.p2pFailedWarp')
        : t('toast.p2pFailedNoWarp'), 'danger');
    } else if (!types.has('relay')) {
      showToast(state.warpDetected
        ? t('toast.turnUnreachableWarp')
        : t('toast.turnUnreachable'), 'danger');
    }
  } catch (e) {}
}

let activeRoomOperation = null;

function beginRoomOperation(kind, roomLabel) {
  if (activeRoomOperation) activeRoomOperation.cancelled = true;
  const operation = { kind, roomLabel, cancelled: false };
  activeRoomOperation = operation;

  const modal = document.getElementById('room-operation-modal');
  const title = document.getElementById('room-operation-title');
  const detail = document.getElementById('room-operation-detail');
  const cancel = document.getElementById('room-operation-cancel');
  if (title) title.textContent = kind === 'join'
    ? t('room.joiningTitle', { room: roomLabel })
    : t('room.creatingTitle', { room: roomLabel });
  if (detail) detail.textContent = kind === 'join'
    ? t('room.joiningDetail')
    : t('room.creatingDetail');
  if (modal) modal.classList.remove('hidden');

  if (cancel) cancel.onclick = () => {
    if (activeRoomOperation !== operation) return;
    operation.cancelled = true;
    state.isJoining = false;
    if (state.joinTimeout) {
      clearTimeout(state.joinTimeout);
      state.joinTimeout = null;
    }
    finishRoomOperation(operation);
    disconnectApp();

    const joinButton = document.getElementById('btn-join');
    if (joinButton) {
      joinButton.textContent = t('common.join');
      joinButton.disabled = false;
    }

    // İptalden sonra kullanıcıyı başladığı forma geri getir.
    const action = document.getElementById('step-action');
    const target = document.getElementById(kind === 'join' ? 'step-join' : 'step-create');
    if (action) action.classList.add('hidden');
    if (target) target.classList.remove('hidden');
  };
  return operation;
}

function finishRoomOperation(operation) {
  if (operation && activeRoomOperation !== operation) return;
  const modal = document.getElementById('room-operation-modal');
  if (modal) modal.classList.add('hidden');
  activeRoomOperation = null;
}

function roomOperationWasCancelled(operation) {
  if (!operation || !operation.cancelled) return false;
  // Bu arada YENİ bir oda işlemi başladıysa (ör. katılma beklerken gelen
  // aramayı kabul etmek) eski işlemin geç kalan devamı onu bozmasın.
  if (!activeRoomOperation || activeRoomOperation === operation) disconnectApp();
  return true;
}

window.addEventListener('DOMContentLoaded', async () => {
  // Kayıtlı dil tercihi burada, cihaz kimliği doğrulaması (checkSession/deviceLogin)
  // başlamadan ÖNCE uygulanır. Aksi halde doğrulama ekranı Supabase'e ağ isteği
  // atarken statik HTML'deki varsayılan Türkçe metinler bindUI() çalışana kadar
  // (satırlarca aşağıda, ağ isteği bitene dek) ekranda kalıyordu.
  try { applyUserLanguage(getUserLanguage(), false); } catch (e) {}

  // Başlangıç menüsünün sol altına uygulama sürümünü yaz (package.json'dan).
  try {
    const verEl = document.getElementById('app-version');
    if (verEl && window.electronAPI && window.electronAPI.getAppVersion) {
      Promise.resolve(window.electronAPI.getAppVersion()).then((v) => {
        if (v) verEl.textContent = 'v' + v;
      }).catch(() => {});
    }
  } catch (e) { /* sürüm alınamazsa statik metin kalır */ }

  // Güncelleme butonu (ana menü sol alt). Durumlar main.js setupAutoUpdater'dan
  // 'update-status' ile gelir; 'downloaded' durumunda tıklama sessiz kurulum +
  // otomatik yeniden başlatma yapar (quitAndInstall). Dev modda buton gizli kalır.
  try {
    const upBtn = document.getElementById('update-btn');
    if (upBtn && window.electronAPI && window.electronAPI.updateGetStatus) {
      let upState = { state: 'idle' };
      let upResetTimer = null;
      // Raydaki düğme Ayarlar ile aynı kalıpta: simge + kısa etiket; uzun
      // açıklama ipucunda (title). İndirme sırasında simgenin çevresinde
      // ilerleme halkası döner, güncelleme hazır olunca düğme vurgulanır.
      const UP_ICONS = {
        refresh: '<path d="M21 12a9 9 0 0 1-15.36 6.36L3 16"/><path d="M3 12a9 9 0 0 1 15.36-6.36L21 8"/><polyline points="21 3 21 8 16 8"/><polyline points="3 21 3 16 8 16"/>',
        download: '<path d="M12 4v11"/><polyline points="7 10 12 15 17 10"/><path d="M5 20h14"/>',
        install: '<path d="M12 20V9"/><polyline points="7 13 12 8 17 13"/><path d="M5 4h14"/>',
        check: '<polyline points="5 12.5 10 17.5 19 7"/>',
        alert: '<circle cx="12" cy="12" r="9"/><line x1="12" y1="7.5" x2="12" y2="12.5"/><line x1="12" y1="16.2" x2="12.01" y2="16.2"/>'
      };
      const RING_LEN = 2 * Math.PI * 13; // ilerleme halkasının çevresi (r=13)
      const renderUpdateBtn = () => {
        const s = upState.state;
        if (s === 'dev') { upBtn.classList.add('hidden'); return; }
        upBtn.classList.remove('hidden');
        upBtn.disabled = (s === 'checking' || s === 'downloading');
        upBtn.classList.add('rail-btn', 'rail-app', 'rail-update');
        upBtn.classList.toggle('update-ready', s === 'downloaded');
        upBtn.dataset.state = s;
        const ver = upState.version ? ' v' + upState.version : '';
        const pct = Math.max(0, Math.min(100, upState.percent || 0));
        let icon = 'refresh', label = 'Güncelle', tip = 'Güncellemeleri denetle';
        if (s === 'checking') { label = 'Bakılıyor'; tip = 'Yeni sürüm denetleniyor'; }
        else if (s === 'downloading') { icon = 'download'; label = '%' + pct; tip = 'Yeni sürüm indiriliyor' + ver + ' (%' + pct + ')'; }
        else if (s === 'downloaded') { icon = 'install'; label = 'Yükle'; tip = 'Yeni sürüm hazır' + ver + ' — tıkla, kurup yeniden başlatsın'; }
        else if (s === 'none') { icon = 'check'; label = 'Güncel'; tip = 'En güncel sürümü kullanıyorsun'; }
        else if (s === 'error') { icon = 'alert'; label = 'Tekrar'; tip = 'Güncelleme denetlenemedi — tekrar denemek için tıkla'; }
        const ring = s === 'downloading'
          ? `<svg class="rail-update-ring" viewBox="0 0 32 32" aria-hidden="true"><circle cx="16" cy="16" r="13" class="ring-bg"/><circle cx="16" cy="16" r="13" class="ring-fg" stroke-dasharray="${RING_LEN.toFixed(2)}" stroke-dashoffset="${(RING_LEN * (1 - pct / 100)).toFixed(2)}"/></svg>`
          : '';
        upBtn.innerHTML = `<span class="rail-icon">${ring}<svg class="rail-update-glyph" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${UP_ICONS[icon]}</svg>${s === 'downloaded' ? '<span class="rail-update-dot"></span>' : ''}</span><span class="rail-label">${label}</span>`;
        upBtn.title = tip;
        upBtn.setAttribute('aria-label', tip);
        // "Güncel" bilgisi birkaç saniye görünüp normal etikete dönsün.
        if (upResetTimer) { clearTimeout(upResetTimer); upResetTimer = null; }
        if (s === 'none') {
          upResetTimer = setTimeout(() => { upState = { state: 'idle' }; renderUpdateBtn(); }, 4000);
        }
      };
      const applyStatus = (st) => { if (st && st.state) { upState = st; renderUpdateBtn(); } };
      window.electronAPI.onUpdateStatus(applyStatus);
      window.electronAPI.updateGetStatus().then(applyStatus).catch(() => {});
      upBtn.addEventListener('click', () => {
        if (upState.state === 'downloaded') { window.electronAPI.updateInstall(); return; }
        if (upState.state === 'checking' || upState.state === 'downloading') return;
        window.electronAPI.updateCheck().then(applyStatus).catch(() => {});
      });
      renderUpdateBtn();
    }
  } catch (e) { /* güncelleme UI kurulamazsa uygulama normal çalışmaya devam eder */ }

  // Donanım hızlandırma kapalıysa body'ye 'no-hw-accel' ekle: backdrop-filter
  // çalışmayacağı için cam buton opak nötr zemine düşer (bkz: style.css).
  if (window.electronAPI && window.electronAPI.getEffectiveHardwareAcceleration) {
    window.electronAPI.getEffectiveHardwareAcceleration()
      .then(on => { document.body.classList.toggle('no-hw-accel', !on); })
      .catch(() => {});
  }

  // İndirme bitti bildirimi. Dosyayı main süreç İndirilenler klasörüne yazar
  // (bkz. main.js will-download); burada tıklanınca klasörde gösteren bir
  // bildirim çıkar. Dosya adı ayrı bir düğümde tutulur ki dil değişiminde
  // yalnızca etiketler çevrilsin.
  if (window.electronAPI && window.electronAPI.onDownloadDone) {
    window.electronAPI.onDownloadDone((info) => {
      const container = document.getElementById('toast-container');
      if (!info || !info.ok) { showToast(t('toast.downloadFailed'), 'danger'); return; }
      if (!container) return;
      const toast = document.createElement('div');
      toast.className = 'toast toast-ok toast-download';
      const label = document.createElement('span');
      label.textContent = 'İndirildi';
      const name = document.createElement('span');
      name.className = 'toast-file';
      name.textContent = info.name;
      const hint = document.createElement('span');
      hint.className = 'toast-hint';
      hint.textContent = 'Klasörde göster';
      toast.append(label, name, hint);
      toast.title = info.path;
      toast.addEventListener('click', () => {
        try { window.electronAPI.showInFolder(info.path); } catch (e) {}
      });
      container.appendChild(toast);
      setTimeout(() => toast.classList.add('show'), 10);
      setTimeout(() => {
        toast.classList.remove('show');
        setTimeout(() => toast.remove(), 300);
      }, 6000);
    });
  }

  // TEŞHİS: DIAG açıkken, DOM'a eklenen GERÇEK indirme butonlarını yakalayıp
  // ana sürece yolla (computed renk + hangi eleman). Kullanıcının gördüğü mor
  // butonun kesin kimliğini öğrenmek için — sentetik probe yerine canlı DOM.
  if (window.electronAPI && window.electronAPI.diagEnabled) {
    window.electronAPI.diagEnabled().then(on => {
      if (!on) return;
      const cap = (el) => {
        try {
          const cs = getComputedStyle(el);
          window.electronAPI.diagCapture({
            tag: el.tagName, className: el.className,
            download: el.getAttribute && el.getAttribute('download'),
            parentClass: el.parentElement ? el.parentElement.className : '',
            backgroundColor: cs.backgroundColor, backgroundImage: cs.backgroundImage,
            borderRadius: cs.borderRadius, width: cs.width, height: cs.height,
            outerHTML: (el.outerHTML || '').replace(/\s+/g, ' ').slice(0, 260),
          });
        } catch (e) {}
      };
      const scan = (node) => {
        if (!node || node.nodeType !== 1) return;
        if (node.matches && node.matches('a[download], .dl-btn, .text-dl, .msg-file a')) cap(node);
        if (node.querySelectorAll) node.querySelectorAll('a[download], .dl-btn, .text-dl, .msg-file a').forEach(cap);
      };
      new MutationObserver(muts => muts.forEach(m => m.addedNodes && m.addedNodes.forEach(scan)))
        .observe(document.body, { childList: true, subtree: true });
      scan(document.body);
    }).catch(() => {});
  }

  const stepName = document.getElementById('step-name');
  const stepAction = document.getElementById('step-action');
  const stepJoin = document.getElementById('step-join');
  const stepCreate = document.getElementById('step-create');

  const nameInp = document.getElementById('name');
  const btnNextName = document.getElementById('btn-next-name');
  const displayName = document.getElementById('display-name');

  const btnShowJoin = document.getElementById('btn-show-join');
  const btnShowCreate = document.getElementById('btn-show-create');

  const btnShowUpdates = document.getElementById('btn-show-updates');
  if (btnShowUpdates) {
    btnShowUpdates.addEventListener('click', () => {
      document.getElementById('update-log-modal').classList.remove('hidden');
    });
  }
  const updateLogClose = document.getElementById('update-log-close');
  if (updateLogClose) {
    updateLogClose.addEventListener('click', () => {
      document.getElementById('update-log-modal').classList.add('hidden');
    });
  }

  document.querySelectorAll('.btn-back').forEach(btn => {
    btn.addEventListener('click', () => {
      stepJoin.classList.add('hidden');
      stepCreate.classList.add('hidden');
      stepAction.classList.remove('hidden'); document.querySelector('.login-card').classList.add('expanded');
    });
  });

  const btnJoin = document.getElementById('btn-join');
  const joinId = document.getElementById('join-id');
  const joinPw = document.getElementById('join-password');
  const joinAi = document.getElementById('join-useAI');

  const btnCreate = document.getElementById('btn-create');
  const createName = document.getElementById('create-name');
  const createPw = document.getElementById('create-password');
  const createAi = document.getElementById('create-useAI');

  try {
    const ips = await window.electronAPI.getLocalIPs();
    if (ips.length) {
      // Gerçek IP adresi ekranda gösterilmez (gizlilik); sadece keşif ipucu yazılır.
      document.getElementById('my-ip').innerHTML = `${uiIcon('globe', 14)} ${escapeHtml(t('network.discoveryHint'))}`;
    }
  } catch (e) {}

  // --- Cihaza Bağlı Otomatik Kimlik (Supabase) ---
  // E-posta/şifre formu kaldırıldı. İlk açılışta main süreci 256-bit rastgele
  // bir cihaz gizli anahtarı üretir ve DPAPI ile şifreli saklar; giriş
  // bilgileri o anahtardan türetilir, kullanıcıya hiçbir yerde gösterilmez.
  const authStatusText = document.getElementById('auth-status-text');
  const btnRetryAuth = document.getElementById('btn-retry-auth');
  const authVisual = document.getElementById('auth-visual');

  function setAuthStatus(msg, isError = false) {
    if (authStatusText) {
      // Statik data-i18n kalırsa dil uygulandığında (applyUserLanguage) hata
      // metninin üzerine "Cihaz kimliği doğrulanıyor..." yazılıyordu.
      authStatusText.removeAttribute('data-i18n');
      authStatusText.textContent = msg;
      authStatusText.style.color = isError ? '#f87171' : '';
    }
    if (authVisual) authVisual.classList.toggle('error', isError);
    if (btnRetryAuth) btnRetryAuth.classList.toggle('hidden', !isError);
    const btnAuthAccounts = document.getElementById('btn-auth-accounts');
    if (btnAuthAccounts) btnAuthAccounts.classList.toggle('hidden', !isError);
  }

  // Aynı cihazdaki hesaplar: hepsi tek cihaz kimliğini paylaşır, slot numarası
  // ile ayrılır. Kayıt defteri sadece görünüm içindir (isim/avatar); kimlik
  // bilgileri her zaman main sürecinden türetilir.
  const DEVICE_ACCOUNTS_KEY = 'teamsync_device_accounts';
  const ACTIVE_SLOT_KEY = 'teamsync_active_slot';
  const DEFAULT_ACCOUNT_KEY = 'teamsync_default_account';
  // Bir cihazda en fazla 3 hesap (bu cihazda açılanlar + giriş koduyla
  // eklenenler). Kodla eklenen hesaplar main.js'te 1000 ve sonrası slotlarda.
  const MAX_DEVICE_ACCOUNTS = 3;
  const IMPORTED_SLOT_BASE = 1000;
  const isImportedSlot = slot => slot >= IMPORTED_SLOT_BASE;

  function getDeviceAccounts() {
    try { return JSON.parse(localStorage.getItem(DEVICE_ACCOUNTS_KEY)) || []; } catch (e) { return []; }
  }
  function saveDeviceAccounts(list) {
    localStorage.setItem(DEVICE_ACCOUNTS_KEY, JSON.stringify(list));
  }
  // Bu cihazda şimdiye dek açılmış en yüksek yerel slot. Silinen bir hesabın
  // slotu yeniden verilirse signInWithPassword buluttaki eski hesaba giriyor,
  // "Yeni hesap" diyen kullanıcı silinmiş hesabını (ad, kimlik, arkadaşlar)
  // geri alıyordu. Silinen slotlar asla yeniden kullanılmaz.
  const SLOT_HIGH_KEY = 'teamsync_device_slot_high';
  function rememberSlotUsed(slot) {
    if (!Number.isInteger(slot) || slot < 0 || isImportedSlot(slot)) return;
    const high = parseInt(localStorage.getItem(SLOT_HIGH_KEY), 10);
    if (!(Number.isInteger(high) && high >= slot)) {
      try { localStorage.setItem(SLOT_HIGH_KEY, String(slot)); } catch (e) {}
    }
  }
  function nextFreshSlot(list) {
    const local = list.filter(a => !isImportedSlot(a.slot));
    local.forEach(a => rememberSlotUsed(a.slot));
    const high = parseInt(localStorage.getItem(SLOT_HIGH_KEY), 10);
    return Number.isInteger(high) && high >= 0 ? high + 1 : 0;
  }

  async function deleteDeviceAccount(slot) {
    const accounts = getDeviceAccounts();
    const account = accounts.find(item => item.slot === slot);
    if (!account) return;
    const confirmed = await window.showConfirm(
      t('accpick.delete'),
      t('accpick.deleteConfirm', { name: account.name || t('accpick.anon') })
    );
    if (!confirmed) return;

    rememberSlotUsed(slot);
    const remaining = accounts.filter(item => item.slot !== slot);
    saveDeviceAccounts(remaining);
    if (isImportedSlot(slot) && window.electronAPI.forgetImportedAccount) {
      try { await window.electronAPI.forgetImportedAccount(slot); } catch (e) {}
      // Kodla eklenen hesabın kimlik anahtarları da bu cihazda kalmasın.
      if (account.id && window.electronAPI.accountIdentity && account.id !== state.friendId) {
        try { await window.electronAPI.accountIdentity(account.id, 'delete'); } catch (e) {}
      }
    }
    if (getActiveSlot() === slot) {
      if (remaining.length) {
        remaining.sort((a, b) => a.slot - b.slot);
        localStorage.setItem(ACTIVE_SLOT_KEY, String(remaining[0].slot));
      } else {
        localStorage.removeItem(ACTIVE_SLOT_KEY);
      }
    }
    if (isDefaultAccountRef({ type: 'device', slot })) localStorage.removeItem(DEFAULT_ACCOUNT_KEY);
    await renderDeviceAccounts();
  }
  function getActiveSlot() {
    const s = parseInt(localStorage.getItem(ACTIVE_SLOT_KEY), 10);
    return Number.isInteger(s) && s >= 0 ? s : 0;
  }
  // "Ana hesap": uygulama açılışında otomatik giriş yapılacak sabitlenmiş hesap.
  // Cihaz hesabı ({type:'device', slot}) ya da eski profil ({type:'legacy', id}) olabilir.
  // Ayarlanmamışsa cihaz hesapları için son kullanılan hesaba (getActiveSlot) düşülür.
  function getDefaultAccount() {
    try {
      const v = JSON.parse(localStorage.getItem(DEFAULT_ACCOUNT_KEY));
      if (v && v.type === 'device' && Number.isInteger(v.slot) && v.slot >= 0) return v;
      if (v && v.type === 'legacy' && v.id) return v;
    } catch (e) {}
    return null;
  }
  function isDefaultAccountRef(ref) {
    const current = getDefaultAccount();
    if (!current || current.type !== ref.type) return false;
    return ref.type === 'device' ? current.slot === ref.slot : current.id === ref.id;
  }
  function setDefaultAccount(ref) {
    if (isDefaultAccountRef(ref)) {
      localStorage.removeItem(DEFAULT_ACCOUNT_KEY);
    } else {
      localStorage.setItem(DEFAULT_ACCOUNT_KEY, JSON.stringify(ref));
    }
  }
  function upsertDeviceAccount(slot, patch) {
    const list = getDeviceAccounts();
    const idx = list.findIndex(a => a.slot === slot);
    if (idx !== -1) list[idx] = { ...list[idx], ...patch };
    else list.push({ slot, name: 'Anonim', avatar: null, ...patch });
    list.sort((a, b) => a.slot - b.slot);
    saveDeviceAccounts(list);
  }
  window.syncActiveDeviceAccount = () => {
    // Girişte doğrulanan slot (state.deviceSlot); işaretçi sonradan
    // değişse bile başka bir slotun satırı ezilmez.
    const slot = Number.isInteger(state.deviceSlot) ? state.deviceSlot : getActiveSlot();
    upsertDeviceAccount(slot, { name: state.myName, avatar: state.myAvatar, id: state.friendId });
  };
  // Ayarlar > Hesap ve Cihaz paneli (renderAccountSettings) buradan okur.
  window.TSAccounts = {
    activeSlot: () => getActiveSlot(),
    count: () => getDeviceAccounts().length,
    max: MAX_DEVICE_ACCOUNTS,
    // Bu cihazdaki tüm hesaplar (bulut + eski tip), panelde listelenir.
    async list() {
      const activeSlot = Number.isInteger(state.deviceSlot) ? state.deviceSlot : getActiveSlot();
      const all = getDeviceAccounts().map(a => ({
        slot: a.slot,
        name: a.name || 'Anonim',
        id: a.id || '',
        kind: isImportedSlot(a.slot) ? 'code' : 'local',
        lastUsed: a.lastUsed || 0,
        active: state.accountKind === 'cloud' && a.slot === activeSlot
      }));
      // Aynı kimlik iki slotta görünüyorsa (eski hatanın bıraktığı veri) tek
      // satır gösterilir: etkin olan, yoksa en son kullanılan. Öteki slotun
      // verisine dokunulmaz; o slota bir sonraki girişte satırı düzelir.
      const device = [];
      all.forEach(row => {
        const dupIndex = row.id ? device.findIndex(d => d.id === row.id) : -1;
        if (dupIndex === -1) { device.push(row); return; }
        const kept = device[dupIndex];
        const better = row.active || (!kept.active && row.lastUsed > kept.lastUsed);
        if (better) device[dupIndex] = row;
      });
      let legacy = [];
      try {
        legacy = (await getAccounts())
          .filter(acc => isListedLegacyAccount(acc) && !all.some(d => d.id === acc.id))
          .map(acc => ({ name: acc.name || 'Anonim', id: acc.id, kind: 'legacy', active: state.accountKind === 'legacy' && acc.id === state.friendId }));
      } catch (e) {}
      return [...device, ...legacy];
    },
    migrateLegacy: () => migrateLegacyAccount(),
    // Girişte doğrulanan slot (yoksa son etkin slot).
    currentSlot: () => (Number.isInteger(state.deviceSlot) ? state.deviceSlot : getActiveSlot()),
    isImportedSlot,
    // Kendi başka cihazımdan gelen "bu cihazdan çıkış yap" komutu
    // (js/net-settings.js acct_dev). Hesap bu cihaza kodla eklendiyse kod da
    // unutulur ve listeden düşer; yoksa kod saklı kalır ve tek tıkla yeniden
    // girilebilirdi. Bu cihazda açılmış hesap (yerel slot) yalnızca çıkış yapar.
    async remoteSignOut() {
      const slot = Number.isInteger(state.deviceSlot) ? state.deviceSlot : null;
      // Önce yalnızca BU oturumu kapat: çıkış düğmesinin varsayılan (global)
      // signOut'u, komutu gönderen cihazın oturumunu da düşürürdü.
      if (supabaseClient) { try { await supabaseClient.auth.signOut({ scope: 'local' }); } catch (e) {} }
      if (slot != null && isImportedSlot(slot)) {
        rememberSlotUsed(slot);
        saveDeviceAccounts(getDeviceAccounts().filter(a => a.slot !== slot));
        if (window.electronAPI.forgetImportedAccount) { try { await window.electronAPI.forgetImportedAccount(slot); } catch (e) {} }
        if (state.friendId && window.electronAPI.accountIdentity) { try { await window.electronAPI.accountIdentity(state.friendId, 'delete'); } catch (e) {} }
        if (window.TSCrypto && window.TSCrypto.forgetIdentity) window.TSCrypto.forgetIdentity();
        if (getActiveSlot() === slot) localStorage.removeItem(ACTIVE_SLOT_KEY);
        if (isDefaultAccountRef({ type: 'device', slot })) localStorage.removeItem(DEFAULT_ACCOUNT_KEY);
      }
      document.getElementById('settings-modal')?.classList.add('hidden');
      if (state.room) { try { disconnectApp(); } catch (e) {} }
      document.getElementById('btn-logout')?.click();
    }
  };

  // ESKİ TİP HESABI BULUTA TAŞIMA. Eski profiller yalnızca bu cihazdaki
  // accounts.json'da durur; Supabase hesabı olmadığı için giriş kodu da
  // yoktur. Bu adım hiç kullanılmamış bir cihaz slotunda Supabase hesabı açar
  // ve profilin adını, arkadaş ID'sini ve arkadaş listesini oraya kopyalar.
  // Arkadaş ID'si değişmediği için arkadaşlıklar kopmaz.
  async function migrateLegacyAccount() {
    if (state.accountKind !== 'legacy' || !state.friendId) throw new Error(t('settings.migrateNotLegacy'));
    if (!supabaseClient) throw new Error(t('auth.serverConfigMissing'));
    const list = getDeviceAccounts();
    // Bu kimlik zaten bir sunucu hesabında (bu cihazda): yeniden taşımak
    // 23505 ile ham bir hatayla düşüyordu.
    if (list.some(a => a.id && a.id === state.friendId)) throw new Error(t('settings.migrateAlready'));
    if (list.length >= MAX_DEVICE_ACCOUNTS) throw new Error(t('auth.accountLimit'));
    const legacy = {
      name: state.myName || 'Anonim',
      id: state.friendId,
      avatar: state.myAvatar || null,
      friends: state.friends || {},
      requests: state.friendRequests || [],
      ext: window.TSProfile ? window.TSProfile.exportExt() : undefined
    };
    // Supabase'de hesabı OLMAYAN ilk yerel slot aranır: listeden silinmiş ama
    // bulutta duran bir hesabın profili asla ezilmez.
    const used = new Set(list.map(a => a.slot));
    let slot = -1;
    let userId = null;
    // Arama sırasında açılan oturumlar (boşta duran eski bir slot hesabı ya da
    // yarıda kalan kayıt) taşıma başarısız olursa kapatılır; yoksa bir sonraki
    // açılışta bu oturum yanlış slota yazılabiliyordu.
    // scope 'local': yalnızca bu cihazdaki oturum; aynı hesabın başka
    // cihazlardaki oturumları düşürülmez (varsayılan 'global' hepsini iptal eder).
    const abandonSession = async () => { try { await supabaseClient.auth.signOut({ scope: 'local' }); } catch (e) {} };
    try {
    for (let s = 0; s < 50 && slot < 0; s++) {
      if (used.has(s)) continue;
      const creds = await window.electronAPI.getDeviceCredentials(s);
      const signIn = await supabaseClient.auth.signInWithPassword({ email: creds.email, password: creds.password });
      if (!signIn.error) continue;
      if (isServerUnreachable(signIn.error)) throw new Error(t('auth.serverUnreachable'));
      const signUp = await supabaseClient.auth.signUp({
        email: creds.email,
        password: creds.password,
        options: { data: { display_name: legacy.name } }
      });
      if (signUp.error) throw signUp.error;
      if (!signUp.data.session) throw new Error(t('auth.emailConfirmationPending'));
      slot = s;
      userId = signUp.data.user.id;
    }
    if (slot < 0) throw new Error(t('auth.accountLimit'));

    const row = {
      id: userId,
      name: legacy.name,
      friend_id: legacy.id,
      // Yalnızca eski kova adresi; P2P tanımlayıcısı / base64 sunucuya yazılmaz.
      avatar: window.TSProfileMedia && window.TSProfileMedia.isLegacyUrl(legacy.avatar) ? legacy.avatar : null,
      friends: legacy.friends,
      requests: legacy.requests,
      updated_at: new Date().toISOString()
    };
    if (legacy.ext) row.profile_ext = legacy.ext;
    const { error } = await supabaseClient.from('profiles').upsert(serverSafeProfileRow(row), { onConflict: 'id' });
    if (error) {
      if (error.code === '23505') throw new Error(t('settings.migrateIdTaken'));
      throw error;
    }
    } catch (err) {
      await abandonSession();
      throw err;
    }

    state.accountKind = 'cloud';
    state.deviceSlot = slot;
    localStorage.setItem(ACTIVE_SLOT_KEY, String(slot));
    localStorage.setItem(DEFAULT_ACCOUNT_KEY, JSON.stringify({ type: 'device', slot }));
    upsertDeviceAccount(slot, { name: legacy.name, avatar: legacy.avatar, id: legacy.id, lastUsed: Date.now() });
    // Eski kayıt silinmez (yedek), "taşındı" diye işaretlenir ve listelerde
    // bir daha görünmez; cihaz satırı silinse bile geri gelmez.
    try {
      const stored = await getAccounts();
      const entry = stored.find(acc => acc && acc.id === legacy.id);
      if (entry) {
        entry.migrated = true;
        entry.migratedAt = new Date().toISOString();
        await saveAccounts(stored);
      }
    } catch (e) { console.warn('Eski hesap kaydı işaretlenemedi:', e); }
    await registerDeviceAccount(userId);
    return slot;
  }

  // Hangi hesabın hangi cihazda açıldığı Supabase'de tutulur (public.
  // device_accounts, bkz. supabase/device_accounts.sql). Kayıt başarısız olsa
  // bile giriş etkilenmez.
  async function registerDeviceAccount(userId) {
    if (!supabaseClient || !userId || !window.electronAPI || !window.electronAPI.getDeviceInfo) return;
    try {
      const info = await window.electronAPI.getDeviceInfo();
      if (!info || !info.deviceId) return;
      const { error } = await supabaseClient.from('device_accounts').upsert({
        device_id: info.deviceId,
        user_id: userId,
        friend_id: state.friendId || null,
        account_name: state.myName || null,
        kind: isImportedSlot(getActiveSlot()) ? 'code' : 'local',
        app_version: info.appVersion || null,
        device_name: info.deviceName || null,
        os_name: info.osName || null,
        os_release: info.osRelease || null,
        arch: info.arch || null,
        cpu: info.cpu || null,
        cpu_cores: info.cpuCores || null,
        ram_gb: info.ramGb || null,
        device_first_seen: info.firstSeen || null,
        last_seen: new Date().toISOString()
      }, { onConflict: 'device_id,user_id' });
      if (error) console.warn('Cihaz kaydı yazılamadı:', error.message);
      else console.log('🖥️ Cihaz kaydı Supabase\'e yazıldı:', info.deviceId);
    } catch (e) {
      console.warn('Cihaz kaydı yazılamadı:', e && e.message ? e.message : e);
    }
  }

  // Sunucu kapalıysa (ör. Supabase projesi uykuda) ya da internet yoksa
  // supabase-js ağ hatasını AuthRetryableFetchError / status 0 olarak döner.
  // Bu durumda "hesap yok" sanıp kayıt denemek anlamsız; kullanıcıya da
  // ham "Failed to fetch" yerine anlaşılır bir mesaj gösterilir.
  function isServerUnreachable(err) {
    if (!err) return false;
    if (err.name === 'AuthRetryableFetchError') return true;
    if (typeof err.status === 'number' && (err.status === 0 || err.status >= 500)) return true;
    return /failed to fetch|networkerror|load failed/i.test(String(err.message || ''));
  }

  // auto: açılışta (checkSession / Tekrar Dene) kendiliğinden yapılan giriş.
  // Bu cihazda hiç hesap yoksa yeni hesap SESSİZCE açılmaz; kullanıcıya
  // "yeni hesap mı, diğer cihazdaki hesaba kodla giriş mi" seçtirilir.
  // Aksi halde aynı hesabı ikinci cihazda kullanmak isteyen biri önce boş
  // bir hesaba düşüyor, kod kutusuna da ancak çıkış yapınca ulaşabiliyordu.
  async function deviceLogin(slot, { auto = false } = {}) {
    if (!Number.isInteger(slot) || slot < 0) {
      const defaultAccount = getDefaultAccount();
      slot = (defaultAccount && defaultAccount.type === 'device') ? defaultAccount.slot : getActiveSlot();
    }
    document.getElementById('step-accounts').classList.add('hidden');
    document.getElementById('step-name').classList.add('hidden');
    document.getElementById('step-username').classList.add('hidden');
    document.getElementById('step-auth').classList.remove('hidden');
    if (!supabaseClient) {
      setAuthStatus(t('auth.serverConfigMissing'), true);
      return;
    }
    if (!window.electronAPI || !window.electronAPI.getDeviceCredentials) {
      setAuthStatus(t('auth.deviceApiMissing'), true);
      return;
    }
    setAuthStatus(t('auth.verifyingDevice'));
    try {
      const creds = await window.electronAPI.getDeviceCredentials(slot);
      if (!creds) throw new Error(t('auth.codeInvalid'));
      let { data, error } = await supabaseClient.auth.signInWithPassword({
        email: creds.email,
        password: creds.password
      });
      // Yarıda kalmış giriş kodu yenileme (js/net-settings.js, main.js
      // code-rotation): parola sunucuda değişmiş ama yeni sayaç kaydedilmemiş
      // olabilir. Yeni parola tutarsa kayıt tamamlanır; eski tuttuysa iptal.
      if (creds.pendingPassword && window.electronAPI.codeRotation) {
        if (error && !isServerUnreachable(error)) {
          const retry = await supabaseClient.auth.signInWithPassword({ email: creds.email, password: creds.pendingPassword });
          if (!retry.error) {
            ({ data, error } = retry);
            try { await window.electronAPI.codeRotation(slot, 'commit'); } catch (e) {}
          }
        } else if (!error) {
          try { await window.electronAPI.codeRotation(slot, 'abort'); } catch (e) {}
        }
      }
      if (error) {
        if (isServerUnreachable(error)) throw error;
        // Kodla eklenen hesap başka bir cihaza ait: burada YENİ hesap açmak
        // yanlış olur. Kod geçersizse unutulur, kullanıcı listeye döner.
        if (isImportedSlot(slot)) {
          const known = getDeviceAccounts().some(a => a.slot === slot);
          if (!known && window.electronAPI.forgetImportedAccount) {
            try { await window.electronAPI.forgetImportedAccount(slot); } catch (e) {}
          }
          // Daha önce çalışmış bir kod artık tutmuyorsa büyük olasılıkla
          // kaynak cihazda yenilendi (Ayarlar > Bağlantılar).
          throw new Error(known ? t('net.codeExpired') : t('auth.codeNotFound'));
        }
        if (auto && !getDeviceAccounts().length) {
          let legacyCount = 0;
          try { legacyCount = (await getAccounts()).filter(isListedLegacyAccount).length; } catch (e) {}
          if (!legacyCount) {
            await renderDeviceAccounts();
            return;
          }
        }
        // Bu slotun hesabı henüz yok — bir kez oluşturulur.
        setAuthStatus(t('auth.creatingAccount'));
        const signUpRes = await supabaseClient.auth.signUp({
          email: creds.email,
          password: creds.password,
          options: { data: { display_name: 'Anonim' } }
        });
        if (signUpRes.error) throw signUpRes.error;
        data = signUpRes.data;
        if (!data.session) {
          throw new Error(t('auth.emailConfirmationPending'));
        }
      }
      localStorage.setItem(ACTIVE_SLOT_KEY, String(slot));
      // Oturum bu slotun kimlik bilgileriyle açıldı: profil kesin bu slota yazılır.
      await loadSupabaseProfile(data.user.id, slot);
    } catch (e) {
      console.error('Device login error:', e);
      setAuthStatus(isServerUnreachable(e)
        ? t('auth.serverUnreachable')
        : t('auth.loginFailed') + (e.message || e), true);
    }
  }

  if (btnRetryAuth) btnRetryAuth.addEventListener('click', () => deviceLogin(undefined, { auto: true }));
  // Hata ekranından hesap listesine (ve kodla girişe) dönüş; yoksa kullanıcı
  // yalnızca "Tekrar Dene" ile baş başa kalıyordu.
  document.getElementById('btn-auth-accounts')?.addEventListener('click', () => renderDeviceAccounts());

  // "Hesap Değiştir" ekranı: bu cihazda açılmış hesapların listesi
  async function renderDeviceAccounts() {
    const container = document.getElementById('accounts-list');
    if (!container) return;
    document.getElementById('step-auth').classList.add('hidden');
    document.getElementById('step-name').classList.add('hidden');
    document.getElementById('step-username').classList.add('hidden');
    document.getElementById('step-accounts').classList.remove('hidden');
    container.innerHTML = '';

    const deviceList = getDeviceAccounts();
    updateAccountLimitUi(deviceList.length);
    const legacyList = (await getAccounts()).filter(acc => isListedLegacyAccount(acc) && !deviceList.some(device => device.id === acc.id));
    const list = [
      ...deviceList.map(acc => ({ ...acc, accountType: 'device' })),
      ...legacyList.map(acc => ({ ...acc, accountType: 'legacy' }))
    ];
    if (!list.length) {
      const empty = document.createElement('div');
      empty.className = 'muted';
      empty.style.cssText = 'text-align:center; padding:16px; line-height:1.5;';
      empty.textContent = t('auth.noAccountsHint');
      container.appendChild(empty);
      return;
    }
    const activeSlot = getActiveSlot();
    const defaultAccount = getDefaultAccount();
    list.forEach(acc => {
      const row = document.createElement('div');
      row.className = 'account-row';
      const safeAccountAvatar = safeAvatarUrl(acc.avatar);
      const avatarHtml = safeAccountAvatar
        ? `<img class="account-row-avatar" src="${escapeHtml(safeAccountAvatar)}" />`
        : `<div class="account-row-avatar">${uiIcon('user', 20)}</div>`;
      const defaultRef = acc.accountType === 'device' ? { type: 'device', slot: acc.slot } : { type: 'legacy', id: acc.id };
      const isDefaultAccount = acc.accountType === 'device'
        ? (defaultAccount && defaultAccount.type === 'device' && defaultAccount.slot === acc.slot)
        : (defaultAccount && defaultAccount.type === 'legacy' && defaultAccount.id === acc.id);
      const idSuffixParts = [];
      if (acc.accountType === 'device' && acc.slot === activeSlot) idSuffixParts.push(t('accpick.lastUsed'));
      if (isDefaultAccount) idSuffixParts.push(t('accpick.main'));
      const idSuffix = idSuffixParts.length ? ` · ${idSuffixParts.join(' · ')}` : '';
      const starLabel = t(isDefaultAccount ? 'accpick.mainUnset' : 'accpick.makeMain');
      row.innerHTML = `
        ${avatarHtml}
        <div class="account-row-info">
          <div class="account-row-name">${escapeHtml(acc.name || t('accpick.anon'))}</div>
          <div class="account-row-id">${escapeHtml(acc.accountType === 'device' && isImportedSlot(acc.slot) ? t('accpick.imported') : t('accpick.deviceSlot', { n: acc.slot + 1 }))}${escapeHtml(idSuffix)}</div>
        </div>
        <div class="account-row-actions">
          <button class="account-row-star-btn${isDefaultAccount ? ' is-default' : ''}" type="button" title="${escapeHtml(starLabel)}" aria-label="${escapeHtml(starLabel)}" aria-pressed="${isDefaultAccount}"></button>
          <button class="account-row-delete-btn" type="button" title="${escapeHtml(t('accpick.delete'))}" aria-label="${escapeHtml(t('accpick.delete'))}">${uiIcon('trash', 16)}</button>
        </div>
      `;
      const deviceTrashButton = row.querySelector('.account-row-delete-btn');
      if (deviceTrashButton) deviceTrashButton.innerHTML = trashIconSvg();
      const starButtonEl = row.querySelector('.account-row-star-btn');
      if (starButtonEl) starButtonEl.innerHTML = starIconSvg(isDefaultAccount);
      if (acc.accountType === 'legacy') {
        const idEl = row.querySelector('.account-row-id');
        if (idEl) idEl.textContent = t('accpick.legacy', { id: acc.id }) + idSuffix;
      }
      if (acc.accountType === 'device' && acc.slot === activeSlot) {
        row.style.border = '1px solid var(--acc)';
      }
      if (starButtonEl) {
        starButtonEl.onclick = async event => {
          event.preventDefault();
          event.stopPropagation();
          setDefaultAccount(defaultRef);
          await renderDeviceAccounts();
        };
      }
      const deleteButton = row.querySelector('.account-row-delete-btn');
      deleteButton.onclick = async event => {
        event.preventDefault();
        event.stopPropagation();
        if (acc.accountType === 'legacy') {
          const confirmed = await window.showConfirm(
            t('accpick.delete'),
            t('accpick.deleteConfirm', { name: acc.name || t('accpick.anon') })
          );
          if (!confirmed) return;
          await deleteAccount(acc.id);
          await renderDeviceAccounts();
        } else {
          await deleteDeviceAccount(acc.slot);
        }
      };
      row.onclick = () => acc.accountType === 'legacy' ? loginWithAccount(acc) : deviceLogin(acc.slot);
      container.appendChild(row);
    });
  }

  async function checkSession() {
    const defaultAccount = getDefaultAccount();
    if (defaultAccount && defaultAccount.type === 'legacy') {
      const accounts = await getAccounts();
      const acc = accounts.find(a => a.id === defaultAccount.id && isListedLegacyAccount(a));
      if (acc) {
        loginWithAccount(acc);
        return;
      }
      // Sabitlenmiş eski profil artık yok — bayat pini temizle, normal akışa düş.
      localStorage.removeItem(DEFAULT_ACCOUNT_KEY);
    }
    // getEnv yanıtı henüz gelmediyse çevrimdışı test bayrağını burada öğren.
    if (!supabaseClient && window.__tsE2EOffline === undefined && window.electronAPI) {
      try { const env = await window.electronAPI.getEnv(); window.__tsE2EOffline = !!(env && env.E2E_OFFLINE); } catch (e) {}
    }
    if (!supabaseClient && window.__tsE2EOffline) {
      // E2E çevrimdışı kipi: gerçek hesap yok, klasik ilk açılış (isim adımı).
      document.getElementById('step-auth').classList.add('hidden');
      await renderAccountsList();
      return;
    }
    if (!supabaseClient) {
      console.warn("Supabase client is not initialized.");
      document.getElementById('step-auth').classList.remove('hidden');
      setAuthStatus(t('auth.serverConfigMissing'), true);
      return;
    }
    try {
      let { data: { session }, error } = await supabaseClient.auth.getSession();
      if (error) throw error;
      // Saklı oturum yalnızca yerelde okunur; sunucuda iptal edilmiş olabilir
      // (giriş kodu yenilendi → signOut({scope:'others'}), ya da başka
      // cihazdan çıkış yaptırıldı). Gerçek sunucuda B kapalıyken kod
      // yenilenince B açılışta eski oturumla kabuğa giriyor, getUser 403
      // dönüyor ve her istek anon kalıyordu. Sunucu oturumu tanımıyorsa yerel
      // oturum atılır; deviceLogin saklı kodla dener (kodla eklenen hesapta
      // net.codeExpired). Ağ hatasında oturum korunur (çevrimdışı açılış).
      if (session) {
        let check = null;
        try { check = await supabaseClient.auth.getUser(); } catch (e) { check = { error: e }; }
        if (check && check.error && !isServerUnreachable(check.error)) {
          console.warn('Saklı oturum sunucuda geçersiz, yeniden giriş yapılacak:', check.error.message || check.error);
          try { await supabaseClient.auth.signOut({ scope: 'local' }); } catch (e) {}
          session = null;
        }
      }
      // Sabitlenmiş ana hesap, saklı oturumdan önce gelir: başka bir hesapla
      // girip uygulamayı kapatınca bir sonraki açılış pini yok sayıyordu.
      const pinnedSlot = defaultAccount && defaultAccount.type === 'device' ? defaultAccount.slot : null;
      if (session && pinnedSlot !== null && pinnedSlot !== getActiveSlot()
          && getDeviceAccounts().some(a => a.slot === pinnedSlot)) {
        await deviceLogin(pinnedSlot, { auto: true });
      } else if (session) {
        console.log("Active Supabase session found.");
        // Saklı oturum hangi slota ait? Eskiden "etkin slot" işaretçisine
        // körü körüne yazılıyordu; işaretçi oturumla uyuşmazsa (ör. yarım
        // kalan taşıma, eksik işaretçi → slot 0) aynı hesap iki slotta
        // görünüyordu. Oturumun e-postası slotların kimlik bilgileriyle
        // eşleştirilir; eşleşmezse o slota yeniden giriş yapılır.
        const sessionSlot = await findSlotForSession(session);
        if (sessionSlot === null) await deviceLogin(undefined, { auto: true });
        else await loadSupabaseProfile(session.user.id, sessionSlot);
      } else {
        await deviceLogin(undefined, { auto: true });
      }
    } catch (e) {
      console.error("Session check error:", e);
      await deviceLogin(undefined, { auto: true });
    }
  }

  async function findSlotForSession(session) {
    const email = String(session?.user?.email || '').toLowerCase();
    if (!email || !window.electronAPI?.getDeviceCredentials) return null;
    const slots = [...new Set([getActiveSlot(), ...getDeviceAccounts().map(a => a.slot)])]
      .filter(s => Number.isInteger(s) && s >= 0);
    for (const s of slots) {
      try {
        const creds = await window.electronAPI.getDeviceCredentials(s);
        if (creds && String(creds.email || '').toLowerCase() === email) return s;
      } catch (e) {}
    }
    return null;
  }

  async function loadSupabaseProfile(userId, verifiedSlot) {
    try {
      let { data: profile, error } = await supabaseClient
        .from('profiles')
        .select('*')
        .eq('id', userId)
        .single();
      
      // Retry once if not found (in case database trigger is running)
      if ((error || !profile) && error?.code === 'PGRST116') {
        console.log("Profile not found immediately, retrying in 500ms...");
        await new Promise(resolve => setTimeout(resolve, 500));
        const retryResult = await supabaseClient
          .from('profiles')
          .select('*')
          .eq('id', userId)
          .single();
        if (retryResult.data) {
          profile = retryResult.data;
          error = null;
        }
      }

      if (error || !profile) {
        console.warn("Profile not found in database, creating a default one.");
        const { data: { user } } = await supabaseClient.auth.getUser();
        const nickname = user?.user_metadata?.display_name || user?.email?.split('@')[0] || 'Anonim';
        const newFriendId = `KNK-${crypto.randomUUID().toUpperCase()}`;
        
        const newProfile = {
          id: userId,
          name: nickname,
          friend_id: newFriendId,
          avatar: null,
          friends: {},
          requests: []
        };
        
        const { error: insertError } = await supabaseClient
          .from('profiles')
          .insert([newProfile]);
        
        if (insertError) {
          console.warn("Insert failed, trying one last fetch:", insertError);
          const finalResult = await supabaseClient
            .from('profiles')
            .select('*')
            .eq('id', userId)
            .single();
          if (finalResult.data) {
            await ensureUsernameThenLogin(userId, finalResult.data, verifiedSlot);
            return;
          }
          throw insertError;
        }
        
        await ensureUsernameThenLogin(userId, newProfile, verifiedSlot);
      } else {
        await ensureUsernameThenLogin(userId, profile, verifiedSlot);
      }
    } catch (e) {
      console.error("Load profile error:", e);
      showToast(t('toast.profileLoadError') + e.message, "danger");
      document.getElementById('step-auth').classList.remove('hidden');
      setAuthStatus(t('auth.profileLoadFailed') + e.message, true);
    }
  }

  // ---- Benzersiz kullanıcı adı ("gerçek ad") + takma ad --------------------
  // Bulut hesabının kullanıcı adı yoksa (yeni hesap ya da bu özellikten önce
  // açılmış hesap) giriş tamamlanmadan bir kez sorulur. Benzersizlik sunucuda
  // atomik olarak sağlanır (supabase/usernames.sql: claim_username). Tablo yoksa
  // ya da sunucuya ulaşılamıyorsa giriş ENGELLENMEZ, bir sonraki girişte sorulur.
  const USERNAME_RE = /^[A-Za-z0-9_.]{3,20}$/;
  function hideLoginSteps() {
    ['step-auth', 'step-accounts', 'step-name', 'step-username'].forEach(id => document.getElementById(id)?.classList.add('hidden'));
  }
  async function fetchMyUsername(userId) {
    try {
      const { data, error } = await supabaseClient.from('usernames').select('username').eq('user_id', userId).maybeSingle();
      if (error) return { ok: false, error };
      return { ok: true, username: data && typeof data.username === 'string' ? data.username : null };
    } catch (e) {
      return { ok: false, error: e };
    }
  }
  async function ensureUsernameThenLogin(userId, profile, verifiedSlot) {
    const res = await fetchMyUsername(userId);
    if (res.ok && !res.username) {
      state.myUsername = null;
      showUsernameStep(userId, profile, verifiedSlot);
      return;
    }
    if (!res.ok) console.warn('Kullanıcı adı okunamadı; giriş sürüyor:', res.error && (res.error.message || res.error.code));
    state.myUsername = res.ok ? res.username : null;
    loginWithProfileData(profile, verifiedSlot);
  }
  function suggestUsername(name) {
    const map = { 'ç': 'c', 'ğ': 'g', 'ı': 'i', 'İ': 'i', 'ö': 'o', 'ş': 's', 'ü': 'u', 'Ç': 'c', 'Ğ': 'g', 'Ö': 'o', 'Ş': 's', 'Ü': 'u' };
    const clean = String(name || '').replace(/[çğıİöşüÇĞÖŞÜ]/g, ch => map[ch] || '')
      .replace(/\s+/g, '_').replace(/[^A-Za-z0-9_.]/g, '').slice(0, 20);
    return clean.length >= 3 ? clean : '';
  }
  let unameCtx = null;
  let unameCheckTimer = null;
  let unameCheckSeq = 0;
  function setUnameStatus(text, kind) {
    const el = document.getElementById('uname-status');
    if (!el) return;
    el.textContent = text || '';
    el.className = 'uname-status' + (kind ? ` is-${kind}` : '');
  }
  function checkUsernameSoon() {
    clearTimeout(unameCheckTimer);
    const input = document.getElementById('uname-input');
    const v = (input && input.value || '').trim();
    if (!v) { setUnameStatus('', ''); return; }
    if (!USERNAME_RE.test(v)) { setUnameStatus(t('uname.invalid'), 'bad'); return; }
    setUnameStatus(t('uname.checking'), '');
    const seq = ++unameCheckSeq;
    unameCheckTimer = setTimeout(async () => {
      try {
        const { data, error } = await supabaseClient.rpc('username_available', { p_name: v });
        if (seq !== unameCheckSeq) return;
        if (error) { setUnameStatus('', ''); return; }
        setUnameStatus(data ? t('uname.available') : t('uname.taken'), data ? 'ok' : 'bad');
      } catch (e) {
        if (seq === unameCheckSeq) setUnameStatus('', '');
      }
    }, 400);
  }
  function showUsernameStep(userId, profile, verifiedSlot) {
    unameCtx = { userId, profile, verifiedSlot };
    hideLoginSteps();
    document.getElementById('step-username').classList.remove('hidden');
    const nick = document.getElementById('uname-nick');
    const input = document.getElementById('uname-input');
    const current = profile && typeof profile.name === 'string' && profile.name !== 'Anonim' ? profile.name : '';
    if (nick) nick.value = current;
    if (input) { input.value = suggestUsername(current); input.focus(); }
    setUnameStatus('', '');
    if (input && input.value) checkUsernameSoon();
  }
  let unameBusy = false;
  async function submitUsername() {
    // Enter basılı tutulunca (otomatik tekrar) birden çok istek gitmesin.
    if (!unameCtx || unameBusy) return;
    const btn = document.getElementById('uname-submit');
    const input = document.getElementById('uname-input');
    const nickInput = document.getElementById('uname-nick');
    const uname = (input && input.value || '').trim();
    if (!USERNAME_RE.test(uname)) { setUnameStatus(t('uname.invalid'), 'bad'); input && input.focus(); return; }
    const nick = ((nickInput && nickInput.value) || '').replace(/[\r\n\t]+/g, ' ').trim().slice(0, 20) || uname;
    unameBusy = true;
    if (btn) btn.disabled = true;
    try {
      const { data, error } = await supabaseClient.rpc('claim_username', { p_name: uname });
      if (error) throw error;
      if (data === 'taken') { setUnameStatus(t('uname.taken'), 'bad'); input && input.focus(); return; }
      if (data === 'invalid') { setUnameStatus(t('uname.invalid'), 'bad'); return; }
      if (data !== 'ok' && data !== 'already') throw new Error(String(data || 'unknown'));
      // 'already': aynı hesap başka bir cihazdan az önce almış — gerçek adı oku.
      const { userId, profile, verifiedSlot } = unameCtx;
      const mine = await fetchMyUsername(userId);
      // 'already' ise yazılan değil hesabın GERÇEK adı kullanılır; okunamadıysa
      // hiç yayınlanmaz (arkadaşlar ilk gördüğünü sabitler).
      state.myUsername = (mine.ok && mine.username) || (data === 'ok' ? uname : null);
      if (nick !== profile.name) {
        const { error: upErr } = await supabaseClient.from('profiles').update({ name: nick }).eq('id', userId);
        if (upErr) console.warn('Takma ad kaydedilemedi, sonraki profil kaydında yazılacak:', upErr.message || upErr);
        // Başarısız olsa da yerelde uygulanır; sonraki saveProfile (name: myName) sunucuya yazar.
        profile.name = nick;
      }
      unameCtx = null;
      setUnameStatus('', '');
      loginWithProfileData(profile, verifiedSlot);
    } catch (e) {
      console.error('Kullanıcı adı alınamadı:', e);
      setUnameStatus(isServerUnreachable(e) ? t('auth.serverUnreachable') : t('uname.failed'), 'bad');
    } finally {
      unameBusy = false;
      if (btn) btn.disabled = false;
    }
  }
  // Yanlışlıkla açılan yeni hesap / yanlış kod: kullanıcı adı adımından hesap
  // listesine dönülebilsin (oturum yalnızca bu cihazda kapatılır).
  document.getElementById('uname-back')?.addEventListener('click', async () => {
    unameCtx = null;
    setUnameStatus('', '');
    try { await supabaseClient.auth.signOut({ scope: 'local' }); } catch (e) {}
    await renderDeviceAccounts();
  });
  document.getElementById('uname-input')?.addEventListener('input', checkUsernameSoon);
  document.getElementById('uname-submit')?.addEventListener('click', submitUsername);
  ['uname-input', 'uname-nick'].forEach(id => document.getElementById(id)?.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') { e.preventDefault(); submitUsername(); }
  }));

  function renderMyUsername() {
    const el = document.getElementById('my-username');
    if (!el) return;
    el.textContent = state.myUsername ? `@${state.myUsername}` : '';
    el.classList.toggle('hidden', !state.myUsername);
  }

  function loginWithProfileData(profile, verifiedSlot) {
    // Profil yalnızca oturumu gerçekten açan slota yazılır; doğrulanmış slot
    // gelmediyse (eski çağrı) etkin işaretçiye düşülür.
    const loginSlot = Number.isInteger(verifiedSlot) && verifiedSlot >= 0 ? verifiedSlot : getActiveSlot();
    localStorage.setItem(ACTIVE_SLOT_KEY, String(loginSlot));
    state.deviceSlot = loginSlot;
    state.accountKind = 'cloud';
    state.myName = profile.name;
    state.friendId = profile.friend_id;
    switchDMAccount();
    if (window.TSProfile && profile.profile_ext) window.TSProfile.importExt(profile.profile_ext);
    // Sunucudaki avatar yalnızca eski kova adresi olabilir; güncel P2P
    // tanımlayıcısı profil eklentisinden (avatarRef) gelir (TSProfileMedia.onAccount).
    state.myAvatar = safeAvatarRef(profile.avatar);
    const extAvatar = window.TSProfile && window.TSProfile.mine().avatarRef;
    if (extAvatar && window.TSProfileMedia && window.TSProfileMedia.isRef(extAvatar)) state.myAvatar = extAvatar;
    state.myAvatarHash = null;
    state.friends = profile.friends || {};
    window.setFriendSyncBase(state.friends);
    state.friendRequests = profile.requests || [];

    localStorage.setItem('teamsync_profile', JSON.stringify({
      name: state.myName,
      id: state.friendId,
      avatar: state.myAvatar,
      avatarHash: state.myAvatarHash,
      friends: state.friends,
      requests: state.friendRequests
    }));

    document.getElementById('display-name').textContent = state.myName;
    document.getElementById('my-friend-id').textContent = state.friendId;

    if (safeAvatarUrl(state.myAvatar)) {
      document.getElementById('my-avatar-img').src = safeAvatarUrl(state.myAvatar);
      document.getElementById('my-avatar-img').style.display = 'block';
      document.getElementById('my-avatar-default').style.display = 'none';
    } else {
      document.getElementById('my-avatar-img').style.display = 'none';
      document.getElementById('my-avatar-default').style.display = 'flex';
    }

    hideLoginSteps();
    document.getElementById('step-action').classList.remove('hidden');
    document.querySelector('.login-card').classList.add('expanded');
    renderMyUsername();

    // Kendi kendini onarma: bu slotun satırı, girişin döndürdüğü profille
    // düzeltilir (eskiden yanlış slota yazılmış kimlik burada düzelir).
    upsertDeviceAccount(loginSlot, { name: state.myName, avatar: state.myAvatar, id: state.friendId, lastUsed: Date.now() });
    registerDeviceAccount(profile.id);

    renderFriends();
    setupGlobalMQTT();
    // Şifreli mesaj yedeği: bu cihazda bu hesap için ilk girişse geri yükler.
    if (window.TSBackup) setTimeout(() => window.TSBackup.start(), 0);
  }

  // Start checkSession
  await checkSession();

  btnNextName.addEventListener('click', () => {
    const n = nameInp.value.trim() || 'Anonim';
    state.accountKind = 'legacy';
    state.myUsername = null;
    state.myName = n;
    state.friendId = `KNK-${crypto.randomUUID().toUpperCase()}`;
    switchDMAccount();
    displayName.textContent = n;
    document.getElementById('my-friend-id').textContent = state.friendId;

    saveProfile();
    setupGlobalMQTT();

    stepName.classList.add('hidden');
    stepAction.classList.remove('hidden'); document.querySelector('.login-card').classList.add('expanded');
  });

  function updateAccountLimitUi(count) {
    const full = count >= MAX_DEVICE_ACCOUNTS;
    const note = document.getElementById('accounts-limit-note');
    if (note) note.textContent = t('auth.accountCount', { n: count, max: MAX_DEVICE_ACCOUNTS });
    const newBtn = document.getElementById('btn-new-account');
    if (newBtn) newBtn.classList.toggle('is-limit', full);
  }

  document.getElementById('btn-new-account').addEventListener('click', () => {
    if (supabaseClient) {
      const list = getDeviceAccounts();
      if (list.length >= MAX_DEVICE_ACCOUNTS) {
        showToast(t('auth.accountLimit'), 'warn');
        return;
      }
      // Aynı cihaz kimliği altında yeni slot aç (kodla eklenenler sayılmaz)
      const nextSlot = nextFreshSlot(list);
      rememberSlotUsed(nextSlot);
      deviceLogin(nextSlot);
      return;
    }
    document.getElementById('step-accounts').classList.add('hidden');
    document.getElementById('step-name').classList.remove('hidden');
    document.getElementById('btn-back-accounts').classList.remove('hidden');
  });

  // Kodla giriş: başka cihazdaki bir hesabın Ayarlar > Hesap ve Cihaz'dan
  // kopyalanan giriş kodu yapıştırılır, hesap bu cihaza eklenir.
  const codeBox = document.getElementById('code-login-box');
  const codeInput = document.getElementById('code-login-input');
  const codeError = document.getElementById('code-login-error');
  const showCodeError = (msg) => {
    if (!codeError) return;
    codeError.textContent = msg || '';
    codeError.classList.toggle('hidden', !msg);
  };
  document.getElementById('btn-code-login')?.addEventListener('click', () => {
    if (!codeBox) return;
    const open = codeBox.classList.toggle('hidden') === false;
    showCodeError('');
    if (open && codeInput) codeInput.focus();
  });
  async function submitCodeLogin() {
    if (!codeInput || !window.electronAPI || !window.electronAPI.importAccountCode) return;
    if (!supabaseClient) { showCodeError(t('auth.serverConfigMissing')); return; }
    const code = codeInput.value.replace(/\s+/g, '');
    if (!code) return;
    const res = await window.electronAPI.importAccountCode(code).catch(() => null);
    if (!res || !res.ok) {
      showCodeError(res && res.error === 'storage' ? t('auth.codeStorageFailed') : t('auth.codeInvalid'));
      return;
    }
    const list = getDeviceAccounts();
    if (!list.some(a => a.slot === res.slot) && list.length >= MAX_DEVICE_ACCOUNTS) {
      if (!res.local && window.electronAPI.forgetImportedAccount) {
        try { await window.electronAPI.forgetImportedAccount(res.slot); } catch (e) {}
      }
      showCodeError(t('auth.accountLimit'));
      return;
    }
    codeInput.value = '';
    showCodeError('');
    codeBox.classList.add('hidden');
    await deviceLogin(res.slot);
    // Giriş başarısızsa (kod bulunamadı) hata mesajı auth ekranında görünür;
    // "Tekrar dene" yerine listeye dönebilmesi için hesap listesini göster.
    if (!document.getElementById('step-auth').classList.contains('hidden') &&
        !btnRetryAuth.classList.contains('hidden') && isImportedSlot(res.slot) &&
        !getDeviceAccounts().some(a => a.slot === res.slot)) {
      const msg = authStatusText ? authStatusText.textContent : '';
      await renderDeviceAccounts();
      codeBox.classList.remove('hidden');
      showCodeError(msg);
    }
  }
  document.getElementById('code-login-submit')?.addEventListener('click', submitCodeLogin);
  codeInput?.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); submitCodeLogin(); }
  });

  document.getElementById('btn-back-accounts').addEventListener('click', async () => {
    document.getElementById('step-name').classList.add('hidden');
    document.getElementById('step-accounts').classList.remove('hidden');
    await renderAccountsList();
  });

  document.getElementById('btn-logout').addEventListener('click', async () => {
    if (mqttClient) {
      mqttClient.end();
      mqttClient = null;
    }
    if (internetAnnounceInterval) {
      clearInterval(internetAnnounceInterval);
      internetAnnounceInterval = null;
    }
    if (presenceInterval) {
      clearInterval(presenceInterval);
      presenceInterval = null;
    }
    if (pingInterval) {
      clearInterval(pingInterval);
      pingInterval = null;
    }
    if (state.globalMqtt) {
      try {
        state.globalMqtt.publish(`teamsync/user/${state.friendId}/presence`, JSON.stringify({
          online: false,
          id: state.friendId
        }));
      } catch (e) {}
      state.globalMqtt.end();
      state.globalMqtt = null;
      globalMqttIdentity = null; // sonraki giriş "aynı kimlik" sanıp bağlanmayı atlamasın
      globalMqttSessionId++; // bekleyen broker rotasyonlarını geçersiz kıl
    }
    
    // Supabase Sign Out
    if (supabaseClient) {
      try {
        // Yalnızca bu cihazın oturumu: varsayılan (global) signOut, aynı
        // hesabın diğer cihazlarındaki oturumları da iptal ediyordu. Bütün
        // cihazlardan çıkış Ayarlar > Bağlantılar'daki ayrı düğmede.
        await supabaseClient.auth.signOut({ scope: 'local' });
      } catch (e) {
        console.error("Supabase signOut error:", e);
      }
    }

    localStorage.removeItem('teamsync_profile');

    state.accountKind = '';
    state.deviceSlot = null;
    state.myName = '';
    state.friendId = '';
    switchDMAccount();
    state.myAvatar = null;
    state.myAvatarHash = null;
    state.friends = {};
    state.friendRequests = [];
    
    document.getElementById('step-action').classList.add('hidden');
    document.querySelector('.login-card').classList.remove('expanded');
    // Hesap seçici: bu cihazda açılmış hesaplar listelenir, yenisi oluşturulabilir
    await renderDeviceAccounts();
  });

  document.getElementById('my-friend-id').addEventListener('click', () => {
    navigator.clipboard.writeText(state.friendId).then(() => {
      showToast(t('toast.idCopied'), 'ok');
    });
  });

  document.getElementById('btn-copy-friend-id').addEventListener('click', () => {
    navigator.clipboard.writeText(state.friendId).then(() => {
      showToast(t('toast.idCopied'), 'ok');
    });
  });

  document.getElementById('btn-edit-name').addEventListener('click', () => {
    document.getElementById('edit-name-input').value = state.myName;
    document.getElementById('edit-name-modal').classList.remove('hidden');
    document.getElementById('edit-name-input').focus();
  });

  document.getElementById('edit-name-cancel').addEventListener('click', () => {
    document.getElementById('edit-name-modal').classList.add('hidden');
  });

  document.getElementById('edit-name-save').addEventListener('click', () => {
    const newName = document.getElementById('edit-name-input').value.trim();
    if (newName.length > 0) {
      state.myName = newName;
      document.getElementById('display-name').textContent = state.myName;
      saveProfile();
      showToast(t('toast.nameUpdated'), 'ok');
      document.getElementById('edit-name-modal').classList.add('hidden');
    }
  });

  document.getElementById('btn-show-add-friend').addEventListener('click', () => {
    document.getElementById('step-action').classList.add('hidden'); document.querySelector('.login-card').classList.remove('expanded');
    document.getElementById('step-add-friend').classList.remove('hidden');
  });

  document.getElementById('btn-show-invites').addEventListener('click', () => {
    document.getElementById('invites-modal').classList.remove('hidden');
  });

  document.getElementById('invites-close').addEventListener('click', () => {
    document.getElementById('invites-modal').classList.add('hidden');
  });

  document.getElementById('btn-add-friend').addEventListener('click', async () => {
    const btn = document.getElementById('btn-add-friend');
    const input = document.getElementById('friend-id-input');
    // Yapıştırılan boşluklu / küçük harfli ID de kabul edilir (js/shell-friends.js normalizeId).
    const targetId = window.TSFriends && window.TSFriends.normalizeId ? window.TSFriends.normalizeId(input.value) : input.value.trim().toUpperCase();
    if (window.TSFriends && targetId && input.value !== targetId) input.value = targetId;
    const addFriendError = (key, legacyKey, vars, action) => {
      if (!window.TSFriends) return alert(t(legacyKey || key));
      if (window.TSFriends.showAddMessage) window.TSFriends.showAddMessage(t(key, vars), 'error', action);
      else window.TSFriends.addFriendError(t(key, vars));
      // Sunucu üye kartındaki "Arkadaş ekle" bu düğmeyi gizli formdan tetikler;
      // satır içi mesaj görünmüyorsa hata sessizce kaybolmasın.
      const msg = document.getElementById('add-friend-msg');
      if (!msg || !msg.offsetParent) showToast(t(key, vars), 'warn');
    };
    // Kimlik deseniyle uyuşmayan girdi hiçbir konuya ulaşamaz.
    if (!targetId) return addFriendError('friends.errorEmpty', 'alert.validId');
    if (targetId === state.friendId) return addFriendError('friends.errorSelf', 'alert.validId');
    if (!isValidFriendEventId(targetId)) return addFriendError(/^[A-Za-z0-9_-]*$/.test(targetId) ? 'friends.errorValidId' : 'friends.errorChars', 'alert.validId');
    if (window.TSBlock && window.TSBlock.isBlocked(targetId)) {
      return addFriendError('friends.blockedNoAdd', null, null, { act: 'unblock', fid: targetId, label: t('friends.unblock') });
    }
    if (state.friends[targetId] && !state.friends[targetId].temporary) return addFriendError('friends.errorAlreadyFriend', 'alert.alreadyFriend');
    const incoming = state.friendRequests.find(r => r.id === targetId);
    if (incoming) return addFriendError('friends.errorIncoming', null, { name: incoming.name || targetId }, { act: 'pending', label: t('friends.viewPending') });
    if (btn.disabled) return;

    btn.disabled = true;
    btn.setAttribute('aria-busy', 'true');
    if (window.TSFriends && window.TSFriends.showAddMessage) window.TSFriends.showAddMessage(t('friends.sending'), 'loading');
    let errorKey;
    try {
      errorKey = await deliverFriendRequest(targetId);
    } finally {
      btn.disabled = false;
      btn.removeAttribute('aria-busy');
    }
    if (errorKey === 'toast.waitingForConnection') {
      if (window.TSFriends && window.TSFriends.showAddMessage) window.TSFriends.showAddMessage(t('friends.errorOffline'), 'warn');
      showToast(t(errorKey), "warn");
      return;
    }
    if (errorKey) return addFriendError(errorKey);
    // Gönderildi: satır içi mesaj (onFriendRequestSent) + Bekleyen'e kısa yol.
    if (window.TSFriends && window.TSFriends.showAddMessage) {
      window.TSFriends.showAddMessage(t('friends.requestSentTo', { id: targetId }), 'ok', { act: 'pending', label: t('friends.viewPending') });
    }
    showToast(t('toast.friendRequestSent'), "ok");
    document.getElementById('friend-id-input').value = '';
    document.getElementById('step-add-friend').classList.add('hidden');
    document.getElementById('step-action').classList.remove('hidden'); document.querySelector('.login-card').classList.add('expanded');
  });

  document.querySelectorAll('.btn-back').forEach(btn => {
    btn.addEventListener('click', () => {
      document.getElementById('step-join').classList.add('hidden');
      document.getElementById('step-create').classList.add('hidden');
      document.getElementById('step-add-friend').classList.add('hidden');
      document.getElementById('step-action').classList.remove('hidden'); document.querySelector('.login-card').classList.add('expanded');
    });
  });

  btnShowJoin.addEventListener('click', () => {
    stepAction.classList.add('hidden'); document.querySelector('.login-card').classList.remove('expanded');
    stepJoin.classList.remove('hidden');
  });

  btnShowCreate.addEventListener('click', () => {
    document.getElementById('error-modal').classList.add('hidden');
    stepAction.classList.add('hidden'); document.querySelector('.login-card').classList.remove('expanded');
    stepCreate.classList.remove('hidden');
  });

  const joinReqAcceptBtn = document.getElementById('join-req-accept');
  const joinReqDenyBtn = document.getElementById('join-req-deny');
  
  if (joinReqAcceptBtn) {
    joinReqAcceptBtn.addEventListener('click', () => {
      if (state.pendingJoinReq && state.room && state.globalMqtt) {
        const targetId = state.pendingJoinReq.id;
        const response = {
          type: 'room_join_accepted',
          id: state.friendId,
          name: state.myName,
          roomId: state.room,
          password: state.password || ''
        };
        publishJoinEvent(targetId, response);
        [500, 1500].forEach(delay => setTimeout(() => publishJoinEvent(targetId, response), delay));
      }
      closeJoinRequestNote();
    });
  }

  if (joinReqDenyBtn) {
    joinReqDenyBtn.addEventListener('click', () => {
      clearInterval(joinReqRetryTimer);
      if (state.pendingJoinReq && state.globalMqtt) {
        state.globalMqtt.publish(`teamsync/user/${state.pendingJoinReq.id}/events`, JSON.stringify({
          type: 'room_join_declined',
          id: state.friendId,
          name: state.myName
        }), { qos: 1 });
      }
      closeJoinRequestNote();
    });
  }

  let lastServerInviteSentAt = 0;
  window.sendServerInvite = (fId) => {
    if (!isPersistentFriendId(fId)) { warnStaleFriendEntry(fId); return; }
    // Davet spamı koruması: 5 saniyede bir davet gönderilebilir
    const now = Date.now();
    const remaining = 5000 - (now - lastServerInviteSentAt);
    if (remaining > 0) {
      showToast(`${t('toast.inviteRateLimitedPrefix')} ${Math.ceil(remaining / 1000)} ${t('toast.inviteRateLimitedSuffix')}`, "warn");
      return;
    }
    if (state.globalMqtt && state.globalMqtt.connected) {
      lastServerInviteSentAt = now;
      state.globalMqtt.publish(`teamsync/user/${fId}/events`, JSON.stringify({
        type: 'server_invite_received',
        id: state.friendId,
        name: state.myName,
        roomId: state.room,
        password: state.password
      }));
      showToast(t('toast.inviteSent'), "ok");
    } else {
      showToast(t('toast.connectionIssue'), "warn");
    }
  };

  const renderServerFriends = () => {
    const list = document.getElementById('server-friends-list');
    if (!list) return;
    list.innerHTML = '';
    const onlineFriends = Object.keys(state.friends).filter(fId => state.friends[fId].online && !state.friends[fId].temporary)  // geçici kayıtlar daveti alamaz (alıcı yok sayar);
    
    if (onlineFriends.length === 0) {
      list.innerHTML = '<li class="muted" style="text-align: center; padding: 16px;">Şu an çevrimiçi arkadaşın yok.</li>';
      return;
    }
    
    onlineFriends.forEach(fId => {
      const f = state.friends[fId];
      // Aynı odada olanlara davet atma
      if (f.room === state.room && state.room) return; 

      const li = document.createElement('li');
      li.className = 'friend-item';
      const friendArg = safeInlineArg(fId);
      li.innerHTML = `
        <div class="friend-info">
          <div class="friend-status online"></div>
          <div><b>${escapeHtml(f.name)}</b></div>
        </div>
        <div class="friend-actions">
          <button class="btn-pri btn-sm" style="padding: 6px 12px; border-radius: 6px; cursor:pointer;" onclick="sendServerInvite(${friendArg})">Davet Et</button>
        </div>
      `;
      list.appendChild(li);
    });
    
    if (list.innerHTML === '') {
      list.innerHTML = '<li class="muted" style="text-align: center; padding: 16px;">Davet edilecek arkadaş bulunamadı.</li>';
    }
  };

  const btnShowServerInvites = document.getElementById('btn-show-server-invites');
  if (btnShowServerInvites) {
    btnShowServerInvites.addEventListener('click', () => {
      renderServerFriends();
      document.getElementById('server-invites-modal').classList.remove('hidden');
    });
  }
  
  const serverInvitesClose = document.getElementById('server-invites-close');
  if (serverInvitesClose) {
    serverInvitesClose.addEventListener('click', () => {
      document.getElementById('server-invites-modal').classList.add('hidden');
    });
  }

  const startApp = async (roomId, pw, useAI, pttMode, serverName, isJoining = false, useSFW = false, useGameMode = false, useRelay = false, roomOperation = null) => {
    roomId = roomId.toLowerCase();
    state.useRelay = useRelay;
    if (useRelay) {
      const turnUrl = localStorage.getItem('teamsync_turn_url') || '';
      const hasCustomTurn = turnUrl.startsWith('http') || (turnUrl && localStorage.getItem('teamsync_turn_user') && localStorage.getItem('teamsync_turn_pass'));
      if (!hasCustomTurn) {
        state.useRelay = false;
        showToast(t('toast.relayModeNeedsTurn'), 'warn');
      }
    }
    state.sfwMode = useSFW;
    state.sfwChatBanEnabled = false;
    state.sfwChatBanThreshold = 3;
    state.chatBannedIds = new Set();
    state.chatViolationCounts = new Map();
    state.gameMode = useGameMode;
    if (useSFW) {
       showToast(t('toast.aiModelsLoading'), "info");
       await loadAIFilter();
       if (roomOperationWasCancelled(roomOperation)) return false;
    }
    document.getElementById('login').classList.add('hidden');
    state.room = roomId;
    // Sesli oturum başlıyor: Windows'un uygulamayı arka planda askıya
    // almasını/CPU'sunu kısmasını engelle (alt+tab'da ses bozulması).
    setVoiceSessionActive(true);
    state.password = pw;
    // RNNoise kişisel bir mikrofondur: oda/kurucu ayarından bağımsız olarak
    // yalnızca bu kullanıcının gönderdiği sesi filtreler.
    state.useAI = localStorage.getItem(USER_NOISE_SUPPRESSION_KEY) !== '0';
    // Bas-Konuş'a girmeden önceki kendi mikrofon tercihi (Bas-Konuş kapanınca
    // ona dönülür). applyPttMode(true) aşağıda çağrıldığında pttMode zaten true
    // olduğu için kaydı burada yapılır.
    if (pttMode && !state.pttMode) state.prePttMic = state.selfMicOn !== false;
    state.pttMode = pttMode;
    if (!pttMode) document.getElementById('ptt')?.classList.add('hidden');
    state.isRoomFounder = !isJoining;
    state.friendsOnlyMode = false;
    state.moderators = new Set();
    state.serverMutedIds = new Set();
    // Susturma her odaya özeldir: yeni sunucuya geçince susturma sıfırlanır,
    // aksi halde başka sunucuda da susturulmuş kalıyordunuz.
    state.serverMuted = false;
    // Kurucu, bu odaya ait kalıcı yasak listesini diskten yükler; katılan biri
    // ise liste kurucunun hello mesajıyla senkronize edilir.
    state.bannedIds = state.isRoomFounder ? loadRoomBans(roomId) : new Set();
    state.founderId = state.isRoomFounder ? state.myId : null;
    // Giriş sırası damgası: kurucu düştüğünde halef seçiminde kullanılır.
    state.joinedAt = Date.now();
    // Kurucu dönemi (term), çakışma çözümü ve "bağlantısı en iyi olan kurucu"
    // (bkz. onFounderClaim / evaluateAutoHost). Katılan taraf ayarları kurucudan öğrenir.
    state.founderTerm = 0;
    state.founderConfirmed = state.isRoomFounder;
    state.pendingFounderClaim = null;
    state.autoHost = defaultAutoHost(roomId);
    state.autoHostStreak = null;
    state.lastAutoHandover = Date.now();
    state.lastFounderEval = Date.now();
    state.myConnScore = null;

    updateFounderMenuVisibility();

    try {
      state.cryptoKey = await setupCrypto(state.password);
      if (roomOperationWasCancelled(roomOperation)) return false;
      detectTunnelInterference(); // await yok: girişte bloklamasın, toast async gelsin

      // TURN hazırlığı ARTIK ODAYA GİRİŞİ BEKLETMİYOR.
      // Eskiden bu iki çağrı `await`'liydi ve kullanıcı, mikrofonu bile
      // açılmadan önce en kötü ihtimalle ~50 saniye "odaya katılınıyor"
      // ekranında bekliyordu: refreshDynamicTurn()'ün fetch'inin timeout'u
      // yoktu, resolveTurnHostsViaDoH() ise host başına 2 tur × 2 uç × 4 sn
      // harcıyordu. WARP altında bu süreler garanti ödeniyordu.
      // Artık arka planda koşuyorlar; sonuç geldiğinde getIceServers() zaten
      // taze listeyi döndürür ve henüz bağlanmamış peer'lara uygulanır
      // (applySharedTurn / attemptIceRestart yolları bunu zaten yapıyor).
      // NOT: DoH çözümlemesi main sürecindeki applyDnsSettings() (Chromium'un
      // kendi secure-DoH resolver'ı) sayesinde çoğu kurulumda gereksizdir;
      // yalnızca kullanıcı "Sistem DNS'i" seçtiyse hâlâ işe yarar.
      refreshDynamicTurn().catch(() => {});
      resolveTurnHostsViaDoH().catch(() => {});

      await setupLocalAudio();
      if (roomOperationWasCancelled(roomOperation)) return false;
      if (!state.uiBound) {
        bindUI();
        initFileTransfer();
        setupVUMeter();
        await setupDeviceList();
        if (roomOperationWasCancelled(roomOperation)) return false;
        state.uiBound = true;
      }
      
      if (!isJoining) {
        document.getElementById('login').classList.add('hidden');
        document.getElementById('app').classList.remove('hidden');
        const tb = document.querySelector('.top-bar'); if(tb) tb.style.display = 'flex';
      }
      
      state.roomName = state.sfwMode ? censorProfaneText(serverName) : serverName;
      setRoomTitle(document.getElementById('room-title'));
      document.getElementById('display-server-id').textContent = roomId;

      addUser({ id: 'self', name: `${state.myName} (${t('common.you')})`, mic: true, deaf: false, sharing: false, self: true, avatar: state.myAvatar, isFounder: state.isRoomFounder });
      
      window.electronAPI.startDiscovery(state.myId, state.myName, state.room);
      setupInternetSignaling(state.room, state.myId, state.myName);
      
      if (!state.ipcAttached) {
        window.electronAPI.onPeerDiscovered((event, peer) => {
          handlePeerDiscovered(peer);
        });
        window.electronAPI.onUDPSignal(async (event, { id, ip, signal }) => {
          handleSignal(id, ip, signal);
        });
        state.ipcAttached = true;
      }

      if (pttMode) applyPttMode(true);

      setConnStatus(true);
      return true;
    } catch (err) {
      finishRoomOperation(roomOperation);
      alert(`${t('alert.error')}: ${err.message}`);
      console.error(err);
      disconnectApp();
      return false;
    }
  };

  // Yeni kabuk (js/shell-core.js) ve ileride sunucu ses kanalları odaya bu
  // kapıdan girer; startApp DOMContentLoaded kapanışının içinde yaşıyor.
  window.TSRoom = { start: startApp, claimFounder: claimSoleFounder };

  btnJoin.addEventListener('click', async () => {
    document.getElementById('error-modal').classList.add('hidden');
    const roomId = joinId.value.trim().toLowerCase();
    if (!roomId) return alert(t('alert.serverIdRequired'));
    
    const originalText = btnJoin.textContent;
    btnJoin.textContent = "Aranıyor...";
    btnJoin.disabled = true;

    state.isJoining = true;
    const useRelay = document.getElementById('join-useRelay') ? document.getElementById('join-useRelay').checked : false;
    const pttEnabled = localStorage.getItem('teamsync_ptt_enabled') === '1';
    const roomOperation = beginRoomOperation('join', roomId);
    const started = await startApp(roomId, joinPw.value, joinAi.checked, pttEnabled, "Sunucu " + roomId, true, false, false, useRelay, roomOperation);
    if (!started || roomOperation.cancelled) {
      btnJoin.textContent = originalText;
      btnJoin.disabled = false;
      return;
    }

    // Sunucu var mı kontrolü (15 saniye içinde kimse bulunamazsa iptal et)
    if (state.joinTimeout) clearTimeout(state.joinTimeout);
    state.joinTimeout = setTimeout(() => {
      btnJoin.textContent = originalText;
      btnJoin.disabled = false;
      
      if (!state.isJoining || state.room !== roomId) return;

      // Eğer hiç peer yoksa, sunucu yok demektir (veya boş)
      if (state.peers.size === 0) {
        finishRoomOperation(roomOperation);
        disconnectApp();
        // Birebir arama odası (dc-): arayan vazgeçmiş/kapatmış — "sunucu yok" yanıltıcı.
        document.getElementById('error-text').textContent = String(roomId).startsWith('dc-')
          ? t('call.ended')
          : "Böyle bir sunucu bulunamadı veya bağlantı zaman aşımına uğradı. Lütfen ID'yi kontrol edin.";
        document.getElementById('error-modal').classList.remove('hidden');
      }
    }, 15000);
  });

  btnCreate.addEventListener('click', async () => {
    document.getElementById('error-modal').classList.add('hidden');
    if (state.joinTimeout) clearTimeout(state.joinTimeout);
    state.isJoining = false;
    const sName = createName.value.trim() || 'Oyun Odası';
    
    // Gerçek P2P ID mantığı: Cloudflared tüneline gerek kalmadan eşsiz bir ID üretiyoruz
    const odaId = `ts-${crypto.randomUUID()}`;
    
    const useSFW = document.getElementById('create-useSFW').checked;
    if (useSFW && isProfaneText(sName)) {
      showToast(t('toast.familyFriendlyPartyName'), 'danger');
      return;
    }
    const useGameMode = document.getElementById('create-gameMode') ? document.getElementById('create-gameMode').checked : false;
    const useRelay = document.getElementById('create-useRelay') ? document.getElementById('create-useRelay').checked : false;
    const pttEnabled = localStorage.getItem('teamsync_ptt_enabled') === '1';
    // Sunucu oluştururken seçilen ses bit hızı (item 7). setMediaBitrates bunu
    // ilk bağlantıların SDP'sine uygular.
    const bitrateSel = document.getElementById('create-bitrate');
    state.audioBitrate = bitrateSel ? (parseInt(bitrateSel.value, 10) || 128) : 128;
    const roomOperation = beginRoomOperation('create', sName);
    const started = await startApp(odaId, createPw.value, createAi.checked, pttEnabled, sName, false, useSFW, useGameMode, useRelay, roomOperation);
    if (started && !roomOperation.cancelled) finishRoomOperation(roomOperation);
  });

  document.getElementById('btn-copy-id').addEventListener('click', () => {
    const idText = document.getElementById('display-server-id').textContent;
    navigator.clipboard.writeText(idText).then(() => {
      showToast(t('toast.idCopiedWithValue') + idText, 'ok');
    });
  });
});

function setConnStatus(connected) {
  const dot = document.getElementById('conn');
  if (dot) dot.classList.toggle('on', !!connected);
}

function playNote(actx, freq, startTime, duration) {
  const osc = actx.createOscillator();
  const gain = actx.createGain();
  osc.type = 'sine';
  osc.connect(gain);
  gain.connect(actx.destination);
  
  osc.frequency.setValueAtTime(freq, startTime);
  
  gain.gain.setValueAtTime(0, startTime);
  gain.gain.linearRampToValueAtTime(0.5, startTime + 0.02);
  gain.gain.exponentialRampToValueAtTime(0.001, startTime + duration);
  
  osc.start(startTime);
  osc.stop(startTime + duration + 0.1);
}

function playSound(type) {
  try {
    if (!state.sfxAudioCtx) {
      state.sfxAudioCtx = new (window.AudioContext || window.webkitAudioContext)();
    }
    const actx = state.sfxAudioCtx;
    if (actx.state === 'suspended') actx.resume().catch(console.error);

    const t = actx.currentTime + 0.02;

    if (type === 'on') {
      // Tam Discord Unmute (Açma) Sesi
      playNote(actx, 415, t, 0.08);
      playNote(actx, 554, t + 0.1, 0.08);
    } else if (type === 'off') {
      // Tam Discord Mute (Kapatma) Sesi
      playNote(actx, 415, t, 0.08);
      playNote(actx, 311, t + 0.1, 0.08);
    } else if (type === 'deafOn') {
      // Tam Discord Sağırlaştırma Kapatma (Undeafen)
      playNote(actx, 185, t, 0.08);
      playNote(actx, 233, t + 0.1, 0.08);
      playNote(actx, 277, t + 0.2, 0.08);
    } else if (type === 'deafOff') {
      // Tam Discord Sağırlaştırma (Deafen)
      playNote(actx, 277, t, 0.08);
      playNote(actx, 233, t + 0.1, 0.08);
      playNote(actx, 185, t + 0.2, 0.08);
    }
  } catch(e) {
    console.error("Audio error:", e);
  }
}

// Arama zil sesleri: harici dosya gerekmeden Web Audio ile üretilir.
// 'ring' = gelen arama (çift tonlu zil), 'ringback' = giden arama (uzun bip).
function playRingOnce(kind) {
  const actx = state.sfxAudioCtx || (state.sfxAudioCtx = new (window.AudioContext || window.webkitAudioContext)());
  if (actx.state === 'suspended') actx.resume().catch(() => {});
  const t = actx.currentTime + 0.02;
  if (kind === 'ringback') {
    playNote(actx, 440, t, 0.9);
    playNote(actx, 480, t, 0.9);
  } else {
    [0, 0.25, 0.5, 0.75].forEach((d, i) => playNote(actx, i % 2 ? 659 : 784, t + d, 0.2));
  }
}

// Zil sesi seçimi (Ayarlar > Ses > Arama sesleri) js/call-sounds.js'te:
// TSCallSounds varsa tüm zil çağrıları ona gider, yoksa eski sentezli ses çalar.
let ringLoopTimer = null;
// Zil sahibi: startRingLoop bir jeton döndürür; stopRingLoop(jeton) yalnızca o
// zil hâlâ çalıyorsa durdurur. Eskiden gelen arama kartını kapatmak, kendi
// giden aramanın çalma sesini de susturuyordu. Jetonsuz çağrı her şeyi durdurur.
let ringLoopOwner = 0;
function stopRingLoop(token) {
  if (token !== undefined && token !== ringLoopOwner) return;
  if (ringLoopTimer) { clearInterval(ringLoopTimer); ringLoopTimer = null; }
  if (window.TSCallSounds) window.TSCallSounds.stop();
}
// maxMs sonrası kendiliğinden durur; tekrar çağrılırsa öncekini değiştirir.
function startRingLoop(kind, maxMs = 30000) {
  stopRingLoop();
  const token = ++ringLoopOwner;
  if (window.TSCallSounds) { window.TSCallSounds.start(kind, maxMs); return token; }
  try { playRingOnce(kind); } catch (e) { console.error('Ring error:', e); }
  const period = kind === 'ringback' ? 3000 : 2200;
  const started = Date.now();
  ringLoopTimer = setInterval(() => {
    if (Date.now() - started >= maxMs) { stopRingLoop(); return; }
    try { playRingOnce(kind); } catch (e) { stopRingLoop(); }
  }, period);
  return token;
}
window.startRingLoop = startRingLoop;
window.stopRingLoop = stopRingLoop;

// USB/Bluetooth kulaklık çıkarılınca ya da yeniden bağlanınca mikrofon parçası
// 'ended' olur. Eskiden bunu dinleyen yoktu: seviye göstergesi düz kalıyor,
// karşı taraf hiçbir şey duymuyordu ve kullanıcıya haber verilmiyordu. Artık
// mikrofon zinciri kendiliğinden yeniden kurulur (seçili cihaz yoksa varsayılan
// cihaza düşülür) ve yeni parça tüm bağlantılara replaceTrack ile verilir.
// Not: kendi track.stop() çağrılarımız 'ended' tetiklemez.
// Kayıtlı mikrofon geri takılınca (ve şu an başka bir cihaz kullanılıyorsa)
// ona geri dönülür.
let micReturnTimer = null;
function hookMicDeviceReturn() {
  if (state.micReturnHooked || !navigator.mediaDevices) return;
  state.micReturnHooked = true;
  navigator.mediaDevices.addEventListener('devicechange', () => {
    clearTimeout(micReturnTimer);
    micReturnTimer = setTimeout(async () => {
      if (!state.room || !state.rawMicStream) return;
      const cur = state.rawMicStream.getAudioTracks()[0];
      try {
        // Mikrofon parçası ölü kaldıysa (kopma >~20 sn sürüp otomatik denemeler
        // tükendiyse) cihaz geri gelince yeniden kur.
        if (cur && cur.readyState === 'ended') {
          await setupLocalAudio({ keepSavedMic: true });
          if (typeof setupVUMeter === 'function') setupVUMeter();
          return;
        }
        // setupLocalAudio'nun AÇACAĞI cihazla karşılaştır (Ayarlar önizlemesi
        // kayıtlı değerin önüne geçer); yoksa her devicechange boşuna yeniden
        // kurulum yapıyordu.
        const wanted = getActiveMicDeviceId();
        if (!wanted || wanted === 'default') return;
        const curId = cur && cur.getSettings ? cur.getSettings().deviceId : '';
        if (curId === wanted) return;
        const devices = await navigator.mediaDevices.enumerateDevices();
        if (!devices.some(d => d.kind === 'audioinput' && d.deviceId === wanted)) return;
        await setupLocalAudio({ keepSavedMic: true });
        if (typeof setupVUMeter === 'function') setupVUMeter();
      } catch (e) {
        console.warn('Kayıtlı mikrofona dönülemedi:', e && e.message ? e.message : e);
      }
    }, 1000);
  });
}

function watchMicTrackEnded(raw) {
  hookMicDeviceReturn();
  const track = raw && raw.getAudioTracks()[0];
  if (!track) return;
  track.addEventListener('ended', () => {
    let attempt = 0;
    const retry = () => {
      if (state.rawMicStream !== raw || !state.room) return;
      attempt++;
      console.warn(`Mikrofon kesildi; yeniden açılıyor (deneme ${attempt})`);
      setupLocalAudio({ keepSavedMic: true })
        .then(() => { if (typeof setupVUMeter === 'function') setupVUMeter(); })
        .catch(err => {
          console.warn('Mikrofon yeniden açılamadı:', err && err.message ? err.message : err);
          if (attempt < 5) setTimeout(retry, 2000 * attempt);
        });
    };
    setTimeout(retry, 800);
  }, { once: true });
}

async function setupLocalAudio(options = {}) {
  const generation = ++state.audioSetupGeneration;
  const forceSystemSuppression = options.forceSystemSuppression === true;
  const previousLocalStream = state.localStream;

  if (state.rnnoiseFilterNode && window.RNNoiseSuppression) {
    window.RNNoiseSuppression.releaseFilter(state.rnnoiseFilterNode);
  }
  state.rnnoiseFilterNode = null;
  state.rnnoiseActive = false;
  state.rnnoiseStatus = state.useAI
    ? (forceSystemSuppression ? 'fallback' : 'loading')
    : 'off';

  if (state.gateAudioCtx && state.gateAudioCtx.state !== 'closed') {
    try { state.gateAudioCtx.close(); } catch(e) {}
  }
  if (state.audioCtx && state.audioCtx.state !== 'closed') {
    try { state.audioCtx.close(); } catch(e) {}
  }
  if (state.rawMicStream) {
    state.rawMicStream.getTracks().forEach(t => t.stop());
  }

  const sel = document.getElementById('mic-select');
  // Ayarlar'da henüz kaydedilmemiş bir cihaz seçimi varsa önizleme onu kullanır.
  const selectedMicId = getActiveMicDeviceId(sel && sel.value);
  const deviceId = selectedMicId ? { exact: selectedMicId } : undefined;

  let useRnnoise = !!state.useAI
    && !forceSystemSuppression
    && !!window.RNNoiseSuppression
    && window.RNNoiseSuppression.isSupported();
  if (state.useAI && !useRnnoise && !forceSystemSuppression) {
    state.rnnoiseStatus = 'fallback';
    if (!state.rnnoiseFallbackNotified) {
      state.rnnoiseFallbackNotified = true;
      showToast(t('toast.rnnoiseUnsupported'), 'warn');
    }
  }

  if (generation !== state.audioSetupGeneration) return;

  const audioConstraints = {
    deviceId: deviceId,
    echoCancellation: true,
    // RNNoise kendi AI modelini çalıştırırken Chromium'un gürültü/AGC
    // işlemesini kapat; iki işlemciyi üst üste bindirmek konuşmayı boğar.
    noiseSuppression: { ideal: !!state.useAI && !useRnnoise },
    autoGainControl: { ideal: !!state.useAI && !useRnnoise },
    sampleRate: { ideal: 48000 },
    // Yankı iptali (AEC) Chromium'da yalnızca mono yakalamada güvenilir
    // çalışır; stereo istek AEC'yi sessizce devre dışı bırakabiliyor
    // (crbug 1071108). Sesli sohbet için stereonun bir faydası da yok.
    channelCount: { ideal: 1 }
  };
  let raw;
  try {
    raw = await navigator.mediaDevices.getUserMedia({ audio: audioConstraints });
  } catch (error) {
    if (!selectedMicId) throw error;
    // Kopma sonrası kurtarmada kayıtlı mikrofon SİLİNMEZ: kulaklık geri gelince
    // (devicechange) ona dönülür. Diğer durumlarda eski davranış: cihaz yok.
    if (!options.keepSavedMic) localStorage.removeItem(USER_MIC_DEVICE_KEY);
    delete audioConstraints.deviceId;
    raw = await navigator.mediaDevices.getUserMedia({ audio: audioConstraints });
  }

  if (generation !== state.audioSetupGeneration) {
    raw.getTracks().forEach(track => track.stop());
    return;
  }

  state.rawMicStream = raw;
  watchMicTrackEnded(raw);

  const AudioContextClass = window.AudioContext || window.webkitAudioContext;
  let vuCtx;
  try {
    vuCtx = new AudioContextClass({ sampleRate: 48000, latencyHint: 'interactive' });
  } catch (error) {
    vuCtx = new AudioContextClass();
  }
  if (vuCtx.state === 'suspended') {
    vuCtx.resume().catch(console.error);
  }
  state.gateAudioCtx = vuCtx;
  const vuSrc = vuCtx.createMediaStreamSource(raw);
  
  state.vuAnalyser = vuCtx.createAnalyser();
  state.vuAnalyser.fftSize = 512;
  vuSrc.connect(state.vuAnalyser);

  state.gateGainNode = vuCtx.createGain();
  vuSrc.connect(state.gateGainNode);
  state.micVolumeGainNode = vuCtx.createGain();
  state.micVolumeGainNode.gain.value = readPercentPreference(USER_MIC_VOLUME_KEY) / 100;
  state.gateGainNode.connect(state.micVolumeGainNode);
  
  const dest = vuCtx.createMediaStreamDestination();
  let highpassNode = null, lowpassNode = null, compressorNode = null, gainNodeInst = null;
  let rnnoiseFilterNode = null;

  if (useRnnoise) {
    try {
      rnnoiseFilterNode = await window.RNNoiseSuppression.createNoiseFilter({
        audioContext: vuCtx,
        onError: error => {
          console.error('RNNoise çalışma zamanı hatası:', error);
          // 'loading' da kabul edilir: worklet'in asenkron WASM kurulumu, statü
          // 'active' yazılmadan önce patlayabilir; o hatayı yutarsak filtre
          // sonsuza dek sessizlik üretir ve kimse kimseyi duyamaz.
          if (generation !== state.audioSetupGeneration) return;
          if (state.rnnoiseStatus !== 'active' && state.rnnoiseStatus !== 'loading') return;
          state.rnnoiseStatus = 'fallback';
          showToast(t('toast.rnnoiseStopped'), 'warn');
          setTimeout(() => {
            if (generation === state.audioSetupGeneration) {
              setupLocalAudio({ forceSystemSuppression: true }).catch(console.error);
            }
          }, 0);
        }
      });
      if (generation !== state.audioSetupGeneration) {
        window.RNNoiseSuppression.releaseFilter(rnnoiseFilterNode);
        raw.getTracks().forEach(track => track.stop());
        try { vuCtx.close(); } catch (error) {}
        return;
      }
      state.micVolumeGainNode.connect(rnnoiseFilterNode);
      rnnoiseFilterNode.connect(dest);
      state.rnnoiseFilterNode = rnnoiseFilterNode;
      state.rnnoiseActive = true;
      state.rnnoiseStatus = 'active';
    } catch (error) {
      console.warn('RNNoise filtresi başlatılamadı; sistem gürültü engellemeye dönülüyor:', error);
      raw.getTracks().forEach(track => track.stop());
      try { vuCtx.close(); } catch (closeError) {}
      state.rnnoiseStatus = 'fallback';
      if (!state.rnnoiseFallbackNotified) {
        state.rnnoiseFallbackNotified = true;
        showToast(t('toast.rnnoiseStartFailed'), 'warn');
      }
      if (generation === state.audioSetupGeneration) {
        return setupLocalAudio({ forceSystemSuppression: true });
      }
      return;
    }
  } else if (state.useAI) {
    highpassNode = vuCtx.createBiquadFilter();
    highpassNode.type = 'highpass';
    highpassNode.frequency.value = 80;

    lowpassNode = vuCtx.createBiquadFilter();
    lowpassNode.type = 'lowpass';
    lowpassNode.frequency.value = 12000;

    compressorNode = vuCtx.createDynamicsCompressor();
    compressorNode.threshold.value = -24;
    compressorNode.knee.value = 30;
    compressorNode.ratio.value = 4;
    compressorNode.attack.value = 0.01;
    compressorNode.release.value = 0.25;

    gainNodeInst = vuCtx.createGain();
    gainNodeInst.gain.value = 1.0;

    state.micVolumeGainNode.connect(highpassNode);
    highpassNode.connect(lowpassNode);
    lowpassNode.connect(compressorNode);
    compressorNode.connect(gainNodeInst);
    gainNodeInst.connect(dest);

  } else {
    state.micVolumeGainNode.connect(dest);
  }
  state.processedStream = dest.stream;

  // Prevent Garbage Collection of WebAudio processing nodes by V8
  state.audioNodes = {
    vuSrc,
    vuAnalyser: state.vuAnalyser,
    gateGainNode: state.gateGainNode,
    micVolumeGainNode: state.micVolumeGainNode,
    dest,
    highpassNode,
    lowpassNode,
    compressorNode,
    gainNodeInst,
    rnnoiseFilterNode
  };

  const canvas = document.createElement('canvas');
  canvas.width = 1; canvas.height = 1;
  const blankVideoTrack = canvas.captureStream().getVideoTracks()[0];
  blankVideoTrack.enabled = false;

  const finalStream = new MediaStream();
  state.processedStream.getAudioTracks().forEach(t => finalStream.addTrack(t));
  finalStream.addTrack(blankVideoTrack);
  
  state.localStream = finalStream;

  state.uiAnalyser = vuCtx.createAnalyser();
  state.uiAnalyser.fftSize = 512;
  if (rnnoiseFilterNode) {
    rnnoiseFilterNode.connect(state.uiAnalyser);
  } else if (gainNodeInst) {
    gainNodeInst.connect(state.uiAnalyser);
  } else {
    state.micVolumeGainNode.connect(state.uiAnalyser);
  }

  if (state.peers && state.peers.size > 0) {
    const newAudioTrack = state.localStream.getAudioTracks()[0];
    const replacements = [];
    state.peers.forEach(peer => {
      const sender = peer.pc.getSenders().find(s => s.track?.kind === 'audio');
      if (sender && newAudioTrack) replacements.push(sender.replaceTrack(newAudioTrack));
    });
    await Promise.allSettled(replacements);
  }

  if (previousLocalStream && previousLocalStream !== state.localStream) {
    previousLocalStream.getTracks().forEach(track => track.stop());
  }

  if (state.micEnabled === false) {
    state.localStream.getAudioTracks().forEach(t => t.enabled = false);
    if (state.rawMicStream) state.rawMicStream.getAudioTracks().forEach(t => t.enabled = false);
  }
}

// Kurucu anahtarı değiştiğinde mikrofon işleme zincirini yeniden kurup mevcut
// RTCPeerConnection'ların ses göndericisini replaceTrack ile değiştirir. Böylece
// bağlantı kopmaz. Hızlı art arda değişikliklerde son istek mutlaka uygulanır.
async function applyRoomNoiseSuppression(enabled) {
  state.useAI = !!enabled;
  const founderToggle = document.getElementById('founder-noise-suppression');
  if (founderToggle) founderToggle.checked = state.useAI;

  if (!state.room || !state.localStream) return;
  if (state.noiseSuppressionApplyPromise) return state.noiseSuppressionApplyPromise;

  const applyPromise = (async () => {
    while (state.room && state.localStream) {
      const requestedValue = state.useAI;
      await setupLocalAudio();
      if (requestedValue === state.useAI) break;
    }
  })();

  state.noiseSuppressionApplyPromise = applyPromise;
  try {
    await applyPromise;
  } finally {
    if (state.noiseSuppressionApplyPromise === applyPromise) {
      state.noiseSuppressionApplyPromise = null;
    }
  }
}

function setupVUMeter() {
  if (!state.vuAnalyser) return;
  let data;
  let uiData;
  const vuBar = document.getElementById('vu');
  const vuText = document.getElementById('vu-text');
  // Kirli-kontrol önbellekleri: aynı değeri tekrar yazmak Chromium'da stil
  // yeniden hesabı + düzen + boyama tetikler. Ölçüm: bu döngü saniyede 20 kez
  // koşuyor; her seferinde style.width + textContent yazmak, 23 backdrop-filter
  // ve 215 box-shadow taşıyan bir arayüzde boşuna yeniden boyama demekti.
  let lastBarPct = -1;
  let lastMutedBar = null;
  let lastDbText = '';
  let lastGateTarget = -1;
  let lastGateNode = null;
  let gateHoldUntil = 0;
  let lastMeterPct = -1;
  let lastUiActive = true;

  function update() {
    if (!state.vuAnalyser) return;
    if (!data || data.length !== state.vuAnalyser.frequencyBinCount) {
      data = new Uint8Array(state.vuAnalyser.frequencyBinCount);
    }
    state.vuAnalyser.getByteFrequencyData(data);
    let sum = 0;
    for (let i = 0; i < data.length; i++) sum += data[i] * data[i];
    const rms = Math.sqrt(sum / data.length);
    const db = 20 * Math.log10(rms / 255 || 0.0001);
    const pct = Math.min(100, Math.max(0, (db + 60) * 100 / 60));
    // Ayarlar penceresindeki çubuklu ölçer yalnızca mikrofon testi açıkken
    // anlamlı; kapalıyken her tikte ~20 elemanı dolaşmanın karşılığı yok.
    // Test kapandığı anda bir kez sıfırlanır ki çubuklar dolu kalmasın.
    if (state.settingsMicTestActive) {
      const meterPct = Math.round(pct);
      if (meterPct !== lastMeterPct) { lastMeterPct = meterPct; updateSettingsMicMeter(pct); }
    } else if (lastMeterPct !== -1) {
      lastMeterPct = -1;
      updateSettingsMicMeter(0);
    }

    // Kapı kapanmadan önce ~250 ms bekler: hece sonları ve kısa duraklamalar
    // 50 ms'lik kontrol aralığında kesilmesin.
    if (pct > state.micThreshold) gateHoldUntil = Date.now() + 250;
    const isSpeaking = pct > state.micThreshold || Date.now() < gateHoldUntil;

    // Yankı Kalkanı: karşı taraf konuşurken (sesi bizim hoparlörden çalıp
    // mikrofona geri sızabilirken) mikrofonu kıs. AEC'nin kaçırdığı yankıyı
    // keser; kullanıcı belirgin şekilde yüksek konuşursa (barge-in) kısılmaz.
    const echoDuck = state.echoShield && state.speakingPeers && state.speakingPeers.size > 0 &&
      pct < state.micThreshold + 15;

    if (state.gateGainNode && state.gateAudioCtx && state.gateAudioCtx.state !== 'closed') {
      // Bağlam askıya alınmışsa (Windows arka plan/EcoQoS) currentTime ilerlemez
      // ve kapı son değerinde donar — 0'da donarsa karşı taraf sizi hiç duymaz.
      if (state.gateAudioCtx.state === 'suspended') state.gateAudioCtx.resume().catch(() => {});
      const gateTarget = !isSpeaking ? 0 : (echoDuck ? 0.1 : 1);
      // Ses zinciri yeniden kurulduysa (setupLocalAudio yeni bir gainNode
      // üretir) önbellek geçersizdir; yeni düğüm varsayılan 1 kazançla gelir,
      // kirli-kontrol yüzünden kapalı kalması gereken kapı açık kalabilirdi.
      if (state.gateGainNode !== lastGateNode) { lastGateNode = state.gateGainNode; lastGateTarget = -1; }
      // Hedef değişmediyse yeni bir otomasyon olayı planlamaya gerek yok:
      // setTargetAtTime zaten üstel olarak hedefe yaklaşmayı sürdürür.
      if (gateTarget !== lastGateTarget) {
        lastGateTarget = gateTarget;
        state.gateGainNode.gain.setTargetAtTime(gateTarget, state.gateAudioCtx.currentTime, 0.05);
      }
    }

    let isActuallySpeaking = isSpeaking;
    if (state.uiAnalyser) {
      if (!uiData || uiData.length !== state.uiAnalyser.frequencyBinCount) {
        uiData = new Uint8Array(state.uiAnalyser.frequencyBinCount);
      }
      state.uiAnalyser.getByteFrequencyData(uiData);
      let sumUI = 0;
      for (let i = 0; i < uiData.length; i++) sumUI += uiData[i] * uiData[i];
      const rmsUI = Math.sqrt(sumUI / uiData.length);
      const dbUI = 20 * Math.log10(rmsUI / 255 || 0.0001);
      const pctUI = Math.min(100, Math.max(0, (dbUI + 60) * 100 / 60));
      isActuallySpeaking = pctUI > 2;
    }

    if (isActuallySpeaking) {
      if (!state.isSpeakingLocally) { state.isSpeakingLocally = true; updateUserUI('self'); }
    } else {
      if (state.isSpeakingLocally) { state.isSpeakingLocally = false; updateUserUI('self'); }
    }

    // Görsel kısım: pencere ön planda değilken hiç çizme (ses yolu yukarıda
    // zaten işlendi — burası yalnızca gösterge). Ön plandayken de değer
    // değişmediyse DOM'a dokunma.
    const uiActive = state.uiActive !== false;
    if (uiActive) {
      // Arka plandan dönüldüyse önbellekleri sıfırla ki gösterge bayat kalmasın.
      if (!lastUiActive) { lastBarPct = -1; lastMutedBar = null; lastDbText = ''; }
      if (vuBar) {
        const barPct = Math.round(pct);
        if (barPct !== lastBarPct) { lastBarPct = barPct; vuBar.style.width = barPct + '%'; }
        const mutedBar = !isSpeaking;
        if (mutedBar !== lastMutedBar) {
          lastMutedBar = mutedBar;
          vuBar.classList.toggle('muted-bar', mutedBar);
        }
      }
      if (vuText) {
        const txt = db.toFixed(0) + ' dB';
        if (txt !== lastDbText) { lastDbText = txt; vuText.textContent = txt; }
      }
    }
    lastUiActive = uiActive;
  }

  // DİKKAT: Burada requestAnimationFrame KULLANILMAMALI. Pencere simge durumuna
  // küçültüldüğünde/oyunun arkasında kaldığında rAF durur ve gürültü kapısı
  // (gateGainNode) son değerinde donar; 0'da donarsa karşı taraf sizi hiç
  // duyamaz. setInterval + backgroundThrottling:false ile kapı her zaman işler.
  if (state.vuInterval) clearInterval(state.vuInterval);
  state.vuInterval = setInterval(update, 50);
}

// Seçili ses çıkış cihazını (hoparlör/kulaklık) bir medya elementine uygular.
// Boş id = sistem varsayılanı (setSinkId('') varsayılana döner).
function applySpeakerTo(el) {
  if (!el || typeof el.setSinkId !== 'function') return;
  const id = getActiveSpeakerDeviceId();
  el.setSinkId(id).catch(e => {
    // Kayıtlı cihaz artık yok/değişmiş (cihaz id'leri kalıcı değildir):
    // varsayılana dönmezsek ses "geliyor ama duyulmuyor" gibi görünür.
    console.warn('setSinkId başarısız, varsayılan hoparlöre dönülüyor:', e && e.message ? e.message : e);
    if (id) {
      // Kayıtlı cihaz SİLİNMEZ: Bluetooth kulaklık yeniden bağlanırken kısa süre
      // görünmeyebilir; silinirse geri gelince ses dizüstü hoparlörde kalıyordu.
      // Şimdilik varsayılana dönülür, cihaz geri gelince 'devicechange'
      // applySpeakerToAll() ile kayıtlı cihaz yeniden uygulanır.
      if (settingsPreview.speakerDeviceId === id) settingsPreview.speakerDeviceId = null;
      el.setSinkId('').catch(() => {});
      // Her ses elementi için ayrı uyarı yerine tek bir uyarı.
      const now = Date.now();
      if (now - (state.lastSpeakerMissingToastAt || 0) > 10000) {
        state.lastSpeakerMissingToastAt = now;
        showToast(t('toast.audioDeviceNotFound'), 'warn');
      }
    }
  });
}

function applySpeakerToAll() {
  document.querySelectorAll('audio, video').forEach(applySpeakerTo);
}

async function setupDeviceList() {
  try {
    const devices = await navigator.mediaDevices.enumerateDevices();
    const sel = document.getElementById('mic-select');
    const savedMic = localStorage.getItem(USER_MIC_DEVICE_KEY) || '';
    fillAudioDeviceSelect(sel, devices, 'audioinput', t('settings.defaultMicrophone'), savedMic);
    if (sel) {
      sel.onchange = async () => {
        // Oda içindeki hızlı seçim doğrudan kaydeder (Ayarlar'daki "Kaydet"
        // akışının parçası değildir); bekleyen önizleme varsa onu geçersiz kılar.
        settingsPreview.micDeviceId = null;
        if (sel.value) localStorage.setItem(USER_MIC_DEVICE_KEY, sel.value);
        else localStorage.removeItem(USER_MIC_DEVICE_KEY);
        const settingsSelect = document.getElementById('user-mic-select');
        if (settingsSelect && [...settingsSelect.options].some(option => option.value === sel.value)) settingsSelect.value = sel.value;
        await setupLocalAudio();
        setupVUMeter();
      };
    }

    // Çıkış cihazı seçimi: yankı genelde ses hoparlörden çalıp mikrofona
    // geri girince oluşur; kulaklığı buradan seçmek bunu keser.
    const spk = document.getElementById('speaker-select');
    if (spk) {
      const saved = localStorage.getItem(USER_SPEAKER_DEVICE_KEY) || '';
      fillAudioDeviceSelect(spk, devices, 'audiooutput', t('settings.defaultSpeaker'), saved);
      if (saved && ![...spk.options].some(o => o.value === saved)) localStorage.removeItem(USER_SPEAKER_DEVICE_KEY);
      spk.onchange = () => {
        // Oda içindeki hızlı seçim doğrudan kaydeder; bkz. mic-select.
        settingsPreview.speakerDeviceId = null;
        if (spk.value) localStorage.setItem(USER_SPEAKER_DEVICE_KEY, spk.value);
        else localStorage.removeItem(USER_SPEAKER_DEVICE_KEY);
        const settingsSelect = document.getElementById('user-speaker-select');
        if (settingsSelect && [...settingsSelect.options].some(option => option.value === spk.value)) settingsSelect.value = spk.value;
        applySpeakerToAll();
        showToast(t('settings.deviceChanged'), 'info');
      };
      applySpeakerToAll();
      // Cihaz takılıp çıkarıldığında sink'leri yeniden uygula: kulaklık
      // çekilince element sessizce ölü bir çıkışta kalabiliyor
      if (!state.deviceChangeHooked) {
        state.deviceChangeHooked = true;
        navigator.mediaDevices.addEventListener('devicechange', () => applySpeakerToAll());
      }
    }
    populateSettingsAudioDevices();
  } catch (e) {}
}

// "Sadece arkadaşlar" modu: arkadaşlar KALICI kimlikle (KNK-...) tutulur, oda
// eşleri ise oturum kimliğiyle gelir. Eskiden kontrol oturum kimliğiyle
// yapıldığı için hiçbir eşleşme olmuyor ve mod açıkken herkes atılıyordu.
const friendCheckTimers = new Map();
function isRealFriendPeer(peerId, friendId) {
  const isFriend = id => !!(id && state.friends[id] && !state.friends[id].temporary);
  return isFriend(friendId) || isFriend(peerId);
}

async function handlePeerDiscovered(peer) {
  if (!peer || !isValidPeerId(peer.id) || peer.id === state.myId) return;
  peer.name = typeof peer.name === 'string' ? peer.name.slice(0, 120) : 'Bilinmeyen';
  // Saklanan değer tanımlayıcı/eski adrestir; çizim safeAvatarUrl ile çözülür.
  peer.avatar = safeAvatarRef(peer.avatar);
  if (peer.friendId && !isValidPeerId(peer.friendId)) peer.friendId = null;

  // Kalıcı yasak kontrolü (item 3): yasaklı biri odaya giremez. Kurucu ayrıca
  // yasaklıyı aktif olarak atar (kick), diğer istemciler sadece bağlantı kurmaz.
  if (state.bannedIds && state.bannedIds.has(peer.id)) {
    if (state.isRoomFounder) {
      broadcast({ type: 'ban_peer', targetId: peer.id });
    }
    if (state.peers.has(peer.id)) removePeer(peer.id);
    return;
  }

  if (state.sfwMode) {
    const cleaned = cleanText(peer.name);
    if (cleaned !== peer.name) peer.name = "Anonim";
    if (peer.avatar) peer.avatar = await checkAvatar(peer.avatar);
  }
  
  if (state.peers.has(peer.id)) {
    const existing = state.peers.get(peer.id);
    existing.lastSeen = Date.now();
    // Avatar sonradan gelebilir/değişebilir (ör. peer profil fotoğrafını
    // güncellediğinde yeni announce ile yayılır) — profil kartı bunu okur.
    if (peer.avatar && existing.avatar !== peer.avatar) {
      existing.avatar = peer.avatar;
    }
    // Kalıcı kimlik periyodik hello ile gelir; DM/arkadaşlık isteklerinin
    // doğru konuya gidebilmesi için peer üzerinde güncel tutulur.
    if (peer.friendId) existing.friendId = peer.friendId;
    // Giriş damgası hello ile gelir (keşif anında bilinmeyebilir).
    if (typeof peer.joinedAt === 'number' && peer.joinedAt > 0) existing.joinedAt = peer.joinedAt;
    // Telefon istemcisi hello'da plat:'android' yollar (kurucu olamaz, bkz. canBeFounder).
    if (typeof peer.plat === 'string' && peer.plat) existing.plat = peer.plat.slice(0, 16);
    if (existing.name !== peer.name) {
      existing.name = peer.name;
      // Satırdaki gerçek ismi güncelle; ekranda lakap varsa lakap kalır.
      const li = document.querySelector(`[data-uid="${peer.id}"]`);
      if (li) li.dataset.realName = peer.name;
      refreshUserRowName(peer.id);

      const shown = displayName(peer.id, peer.name);
      const vlbl = document.querySelector(`#vc-${peer.id}-c .vlbl`);
      if (vlbl) vlbl.innerHTML = `<span class="live"></span> ${escapeHtml(shown)} • Kamera`;

      const slbl = document.querySelector(`#vc-${peer.id}-s .vlbl`);
      if (slbl) slbl.innerHTML = `<span class="live"></span> ${escapeHtml(shown)} • Ekran`;
    }
    return;
  }

  console.log('🔍 Peer bulundu:', peer.name, peer.ip);
  
  if (state.isRoomFounder && state.friendsOnlyMode) {
    if (isRealFriendPeer(peer.id, peer.friendId)) {
      console.log('✅ Peer is founder\'s friend, allowing.');
    } else {
      console.log('⏳ Checking if peer is anyone\'s friend...');
      broadcast({ type: 'check_friend', targetId: peer.id });
      // Zamanlayıcı ayrı bir haritada tutulur: `peer` buradaki keşif nesnesidir,
      // state.peers'a createPeerConnection YENİ bir nesne koyar — eskiden
      // friend_confirmed onu bulamadığı için onaylanan arkadaş da atılıyordu.
      clearTimeout(friendCheckTimers.get(peer.id));
      friendCheckTimers.set(peer.id, setTimeout(() => {
        friendCheckTimers.delete(peer.id);
        if (!state.isRoomFounder || !state.friendsOnlyMode) return;
        // Kalıcı kimlik keşiften sonra hello ile gelmiş olabilir.
        const current = state.peers.get(peer.id);
        if (current && isRealFriendPeer(peer.id, current.friendId)) return;
        console.log('❌ Peer is no one\'s friend, kicking:', peer.name);
        broadcast({ type: 'kick_peer', targetId: peer.id, reason: 'Sadece arkadaşlar katılabilir.' });
        removePeer(peer.id);
      }, 5000));
    }
  }

  if (peer.isFounder && acceptFounderClaim(peer.id)) state.founderId = peer.id;
  if (peer.isModerator) state.moderators.add(peer.id);

  addUser({ id: peer.id, name: peer.name, mic: true, deaf: false, sharing: false, ip: peer.ip, avatar: peer.avatar, isFounder: peer.isFounder });
  updateFounderMenuVisibility();
  
  if (state.lobbies && state.lobbies.length > 0) {
    setTimeout(() => {
      syncLobbiesList();
    }, 1500);
  }
  
  if (state.isJoining) {
    state.isJoining = false;
    finishRoomOperation(activeRoomOperation);
    document.getElementById('login').classList.add('hidden');
    document.getElementById('app').classList.remove('hidden');
    const tb = document.querySelector('.top-bar'); if(tb) tb.style.display = 'flex';
    if (state.joinTimeout) {
      clearTimeout(state.joinTimeout);
      state.joinTimeout = null;
    }
    const btnJoin = document.getElementById('btn-join');
    if (btnJoin) {
      btnJoin.textContent = 'Katıl';
      btnJoin.disabled = false;
    }
  }

  const isInitiator = state.myId > peer.id;
  await createPeerConnection(peer.id, peer.name, isInitiator, peer.ip, peer.avatar);
  // createPeerConnection state.peers'a YENİ bir nesne koyar; keşifte gelen
  // kalıcı kimliği (varsa) o nesneye aktar ki ilk hello beklenmesin.
  const created = state.peers.get(peer.id);
  if (created && peer.friendId) created.friendId = peer.friendId;
  if (created && typeof peer.joinedAt === 'number' && peer.joinedAt > 0) created.joinedAt = peer.joinedAt;
  if (created && typeof peer.plat === 'string' && peer.plat) created.plat = peer.plat.slice(0, 16);
  showToast(displayName(peer.id, peer.name) + ' ' + t('toast.peerFound'), 'info');
}

// Uyku/uyanma: bilgisayar uyurken zamanlayıcılar durur; uyanınca ilk taramada
// her eşin lastSeen'i 30 sn'den eski görünüp HEPSİ düşürülüyordu. Uyanınca
// eşlere toparlanma süresi tanınır, ICE backoff'u sıfırlanır ve MQTT beklemeden
// yeniden bağlanır.
function recoverAfterWake() {
  const now = Date.now();
  state.peers.forEach(peer => {
    peer.lastSeen = now;
    peer.lastRestartAt = 0;
    peer.restartBackoffStep = 0;
  });
  try { if (mqttClient && typeof mqttClient.nudge === 'function') mqttClient.nudge(); } catch (e) {}
  try { if (state.globalMqtt && typeof state.globalMqtt.nudge === 'function') state.globalMqtt.nudge(); } catch (e) {}
}
try {
  window.electronAPI?.onPowerEvent?.(name => { if (name === 'resume') recoverAfterWake(); });
} catch (e) {}
let lastPeerSweepAt = Date.now();

setInterval(() => {
  const now = Date.now();
  // Tarama aralığı (5 sn) yerine 30 sn'den uzun boşluk = süreç askıdaydı (uyku).
  // power 'resume' olayı bu taramadan sonra gelebilir; burada da yakalanır.
  const gap = now - lastPeerSweepAt;
  lastPeerSweepAt = now;
  if (gap > 30000) { recoverAfterWake(); return; }
  state.peers.forEach((peer, id) => {
    if (peer.lastSeen && now - peer.lastSeen > 12000) {
      // MQTT geçici koparsa bile WebRTC bağlantısı sağlamsa peer'ı düşürme.
      // Ancak alt+F4/çökme durumunda ICE bir süre daha "connected" görünebiliyor
      // ve hello 3 saniyede bir geldiği için 30 saniyelik sessizlik artık
      // kesin ölümdür — aksi halde kurucu alt+F4 attığında sahiplik devri
      // (handleFounderLeft) hiç tetiklenmiyordu.
      const iceState = peer.pc ? peer.pc.iceConnectionState : null;
      const silentTooLong = now - peer.lastSeen > 30000;
      if (!silentTooLong && (iceState === 'connected' || iceState === 'completed')) return;
      console.log('⏳ Peer zaman aşımına uğradı:', peer.name);
      removePeer(id);
    }
  });
}, 5000);

function removePeer(peerId) {
  const peer = state.peers.get(peerId);
  if (!peer) return;
  if (peer.connWatchdog) clearInterval(peer.connWatchdog);
  if (peer.pingInterval) clearInterval(peer.pingInterval);
  if (peer.pc) peer.pc.close();
  if (peer.dc) peer.dc.close();
  // Merkezi konuşma algılama döngüsünden çıkar (bkz. runSpeakingDetection);
  // son kişi de gidince döngü kendini durdurur.
  if (typeof releaseSpeakingNode === 'function') releaseSpeakingNode(peerId);
  if (peer.mediaStreamSource) { try { peer.mediaStreamSource.disconnect(); } catch(e) {} }
  if (peer.analyser) { try { peer.analyser.disconnect(); } catch(e) {} }
  if (peer.silentGain) { try { peer.silentGain.disconnect(); } catch(e) {} }
  if (peer.audioCtx) { try { peer.audioCtx.close(); } catch(e) {} }
  // Kişi bazlı ses güçlendirme zinciri temizliği (bkz: ensurePeerBoostChain)
  if (peer.gainSrc) { try { peer.gainSrc.disconnect(); } catch(e) {} }
  if (peer.gainNode) { try { peer.gainNode.disconnect(); } catch(e) {} }
  if (peer.limiterNode) { try { peer.limiterNode.disconnect(); } catch(e) {} }
  if (peer.volPump) { try { peer.volPump.srcObject = null; peer.volPump.remove(); } catch(e) {} }
  if (peer.audioEl) { try { peer.audioEl.srcObject = null; peer.audioEl.remove(); } catch(e) {} }
  if (peer.videoEl) { try { peer.videoEl.srcObject = null; peer.videoEl.remove(); } catch(e) {} }
  // Ekran sesi kanalı temizliği (mikrofonunkiyle birebir aynı desen).
  if (peer.screenGainSrc) { try { peer.screenGainSrc.disconnect(); } catch(e) {} }
  if (peer.screenGainNode) { try { peer.screenGainNode.disconnect(); } catch(e) {} }
  if (peer.screenLimiterNode) { try { peer.screenLimiterNode.disconnect(); } catch(e) {} }
  if (peer.screenVolPump) { try { peer.screenVolPump.srcObject = null; peer.screenVolPump.remove(); } catch(e) {} }
  if (peer.screenAudioEl) { try { peer.screenAudioEl.srcObject = null; peer.screenAudioEl.remove(); } catch(e) {} }
  peer.screenGainSrc = peer.screenGainNode = peer.screenLimiterNode = null;
  peer.screenGainDest = peer.screenVolPump = peer.screenAudioEl = null;
  peer.screenRawAudioStream = null;
  peer.screenAudioTransceiver = null;
  peer.micTransceiver = null;
  state.peers.delete(peerId);
  const userEl = document.querySelector(`[data-uid="${peerId}"]`);
  if (userEl) userEl.remove();
  if (window.TSTiles) window.TSTiles.remove(peerId);
  if (state.roomPresenceOf) delete state.roomPresenceOf[peerId];
  removeVideoCard(peerId, false);
  removeVideoCard(peerId, true);
  state.speakingPeers.delete(peerId);
  if (state.activeControl && state.activeControl.hostId === peerId) {
    document.getElementById('remote-stop').click();
  }
  // Beni kontrol eden kişi koptuysa girişleri kapat, pill'i kaldır.
  if (state.controlledBy === peerId) stopBeingControlled(false);
  // Bekleyen denetim teklifleri (her iki yön) peer gidince düşer.
  if (state.pendingControlOffer && state.pendingControlOffer.peerId === peerId) clearControlOffer();
  if (state.incomingControlOffer && state.incomingControlOffer.peerId === peerId) closeCtrlOfferNote();
  // Ayrılan peer'ın bekleyen denetim isteği de düşer: kart açık kalıp
  // "Kabul" denirse olmayan bir peer'a denetim veriliyordu.
  if (state.pendingControlReq && state.pendingControlReq.peerId === peerId) closeCtrlModal();
  if (state.leavingRoom) return;
  showToast(displayName(peerId, peer.name) + ' ' + t('toast.peerLeft'), 'warn');
  updateEmptyGrid();

  // Lobby cleanup on peer disconnect
  let lobbyChanged = false;
  // Boş kalan lobiler döngüden SONRA silinir: forEach içinde splice bir sonraki
  // lobiyi atlatıyor, ayrılan kişi orada hayalet olarak kalıyordu.
  const emptiedLobbies = new Set();
  state.lobbies.forEach((lob) => {
    const wasPlayer = lob.players.some(p => p.id === peerId);
    const wasSpectator = lob.spectators.some(s => s.id === peerId);
    
    if (wasPlayer || wasSpectator) {
      lob.players = lob.players.filter(p => p.id !== peerId);
      lob.spectators = lob.spectators.filter(s => s.id !== peerId);
      lobbyChanged = true;
      
      if (lob.hostId === peerId) {
        const nextPlayer = lob.players[0]; // first remaining player
        if (nextPlayer) {
          lob.hostId = nextPlayer.id;
          lob.hostName = nextPlayer.name;
          
          if (nextPlayer.id === state.myId) {
            state.isLobbyHost = true;
          }
        } else {
          emptiedLobbies.add(lob);
        }
      }
    }
  });
  if (emptiedLobbies.size) state.lobbies = state.lobbies.filter(lob => !emptiedLobbies.has(lob));

  if (lobbyChanged) {
    updateActivityCounts();
    if (state.selectedLobbyActivity) {
      renderLobbiesList(state.selectedLobbyActivity);
    }
    syncLobbiesList();
  }

  // Vampir Köylü: ayrılan kişi bir botun operatörüyse kurucu botu devralsın.
  if (typeof window.vampireVillagerPeerLeft === 'function') window.vampireVillagerPeerLeft(peerId);

  // Ortak Tarayıcı: bağlantısı kopan kurucuysa halef seç (kimseyi atmadan),
  // değilse sadece yetki listesinden düş
  if (state.sb && state.sb.host === peerId) {
    if (typeof sbHandleHostLeft === 'function') sbHandleHostLeft(peerId);
  } else if (state.sb && Array.isArray(state.sb.authorized) && state.sb.authorized.includes(peerId)) {
    state.sb.authorized = state.sb.authorized.filter(id => id !== peerId);
    if (state.sb.host === state.myId && typeof sbBroadcastAuth === 'function') sbBroadcastAuth();
  }

  if (typeof unoHandlePeerLeft === 'function') unoHandlePeerLeft(peerId);

  // Ayrılan peer kurucuysa sahiplik boşta kalmasın diye halef (moderatör) seç.
  // (item 4) Not: state.peers.delete(peerId) yukarıda çalıştığı için aday
  // filtresi ayrılan kurucuyu doğru şekilde hariç tutar.
  if (peerId === state.founderId) {
    handleFounderLeft(peerId);
  }
}

// Ses bit hızı (kbps) kurucu tarafından ayarlanabilir; SDP içindeki Opus
// fmtp satırına maxaveragebitrate olarak yazılır. Varsayılan 128 kbps. (item 7)
function getAudioBitrate() {
  const v = parseInt(state.audioBitrate, 10);
  return (Number.isFinite(v) && v >= 8 && v <= 512) ? v : 128;
}

// Opus için yüksek kalite fmtp parametreleri. Not: Opus payload numarası her
// zaman 111 değildir — SDP'den dinamik bulunur, yoksa fmtp satırı eklenir.
// cbr=1 (sabit bit hızı) kaldırıldı; VBR daha iyi ses/oran verir. useinbandfec
// paket kaybında sesi netleştirir, maxplaybackrate 48kHz tam bant sağlar.
// ---- Adaptif jitter buffer (ses gecikmesinin ana kaynağı) -------------------
// Chromium'un NetEq tamponu ağ jitter'ına göre kendini büyütür ama koşullar
// düzeldiğinde kendiliğinden yeterince geri inmez. WARP/VPN veya TURN relay
// gibi yüksek jitter'lı bir yolda 200-500 ms'e çıkıp orada kalıyor — kullanıcının
// "ses geç gidiyor" dediği gecikmenin büyük kısmı tam olarak budur. Bu kod
// tamponu aşağı çeker, ama KÖRLEMESİNE DEĞİL: sabit 80 ms dayatmak yüksek
// jitter'da sesi cızırtılı yapar. Kapalı döngü kuruyoruz — gizlenen örnek
// (concealed: kayıp paket yerine uydurulan ses) oranı düşükken hedefi indir,
// yükselince geri aç.
//
// API notu: jitterBufferTarget (ms) güncel standart, Chrome 123+ ve
// Electron 43 = Chromium 150 olduğu için burada mevcut. playoutDelayHint
// (saniye) eski adı; yine de yedek olarak deneniyor.
const JITTER_MIN_MS = 60;
const JITTER_MAX_MS = 400;
const JITTER_START_MS = 120;
const JITTER_CONCEAL_LIMIT = 0.02;   // %2'yi aşarsa duyulur bozulma başlıyor

function setReceiverJitterTarget(receiver, ms) {
  try {
    if ('jitterBufferTarget' in receiver) { receiver.jitterBufferTarget = ms; return true; }
    if ('playoutDelayHint' in receiver) { receiver.playoutDelayHint = ms / 1000; return true; }
  } catch (e) {}
  return false;
}

// concealed/total KÜMÜLATİF sayaçlardır; oranı mutlak değerden hesaplamak
// yanlış olur (oturumun başındaki bir kayıp sonsuza dek oranı bozar). Bu yüzden
// tick'ler arası FARK kullanılıyor. silentConcealed çıkarılıyor: sessizlik
// sırasında gizlenen örnekler bir kalite sorunu değil.
function tuneJitterBuffer(pp, pc, concealed, silentConcealed, total) {
  if (pp.jitterUnsupported) return;   // bir kez öğrendik, her tick deneme
  const dConcealed = Math.max(0, (concealed - silentConcealed) - (pp.lastConcealed || 0));
  const dTotal = Math.max(0, total - (pp.lastTotalSamples || 0));
  pp.lastConcealed = concealed - silentConcealed;
  pp.lastTotalSamples = total;
  if (dTotal <= 0) return;                    // henüz ses akmıyor

  const ratio = dConcealed / dTotal;
  const cur = pp.jitterTargetMs || JITTER_START_MS;
  const next = ratio > JITTER_CONCEAL_LIMIT
    ? Math.min(cur + 40, JITTER_MAX_MS)       // bozuldu: tamponu hızlı aç
    : Math.max(cur - 10, JITTER_MIN_MS);      // iyi: yavaşça indir
  if (next === cur) return;

  const receivers = pc.getReceivers().filter(r => r.track && r.track.kind === 'audio');
  if (!receivers.length) return;
  let applied = false;
  receivers.forEach(r => { if (setReceiverJitterTarget(r, next)) applied = true; });
  if (!applied) { pp.jitterUnsupported = true; return; }   // tarayıcı desteklemiyor
  pp.jitterTargetMs = next;
}

function setMediaBitrates(sdp) {
  if (!sdp) return sdp;
  const bps = getAudioBitrate() * 1000;
  const m = sdp.match(/a=rtpmap:(\d+)\s+opus/i);
  if (!m) return sdp;
  const pt = m[1];
  // stereo=0: sesli sohbette stereo hem kodlayıcı gecikmesini artırıyor hem de
  // bant genişliğini ikiye katlıyor. Full-mesh'te her peer'a AYRI akış
  // gönderildiği için maliyet (n-1) kat; WARP/TURN relay gibi dar bir yolda bu
  // doğrudan bufferbloat, yani gecikme demek. Mikrofon zaten mono.
  // usedtx=0 bilinçli: DTX sessizlikte bant genişliği kazandırır ama konuşma
  // başlangıcında duyulur bir artefakt/kesinti yaratıyor.
  const opusParams =
    `maxaveragebitrate=${bps};maxplaybackrate=48000;sprop-maxcapturerate=48000;` +
    `stereo=0;sprop-stereo=0;useinbandfec=1;usedtx=0`;
  const fmtpRe = new RegExp(`a=fmtp:${pt} ([^\\r\\n]*)`);
  if (fmtpRe.test(sdp)) {
    // Mevcut satırdan çakışan Opus parametrelerini temizleyip yenilerini ekle.
    return sdp.replace(fmtpRe, (full, existing) => {
      const cleaned = existing.split(';')
        .filter(p => p && !/^(maxaveragebitrate|maxplaybackrate|sprop-maxcapturerate|stereo|sprop-stereo|useinbandfec|usedtx|cbr)=/i.test(p.trim()))
        .join(';');
      return `a=fmtp:${pt} ${cleaned ? cleaned + ';' : ''}${opusParams}`;
    });
  }
  // fmtp satırı yoksa Opus rtpmap satırının hemen ardına ekle.
  return sdp.replace(new RegExp(`(a=rtpmap:${pt}\\s+opus[^\\r\\n]*)`), `$1\r\na=fmtp:${pt} ${opusParams}`);
}

// Mevcut (kurulu) bağlantılara ses bit hızını yeniden anlaşma olmadan uygular:
// her peer'ın ses göndericisinin encodings.maxBitrate değeri güncellenir. Yeni
// bağlantılar için ise setMediaBitrates SDP üzerinden çalışır. (item 7)
async function applyAudioBitrateToPeers() {
  const maxBitrate = getAudioBitrate() * 1000;
  for (const [, peer] of state.peers) {
    if (!peer.pc) continue;
    const sender = peer.pc.getSenders().find(s => s.track && s.track.kind === 'audio');
    if (!sender) continue;
    try {
      const params = sender.getParameters();
      if (!params.encodings || params.encodings.length === 0) params.encodings = [{}];
      params.encodings[0].maxBitrate = maxBitrate;
      await sender.setParameters(params);
    } catch (e) {
      console.warn('Ses bit hızı uygulanamadı:', e);
    }
  }
}

function getVideoSender(pc) {
  if (!pc) return null;
  let sender = pc.getSenders().find(s => s.track && s.track.kind === 'video');
  if (!sender) {
    const transceiver = pc.getTransceivers().find(t => t.receiver && t.receiver.track && t.receiver.track.kind === 'video');
    if (transceiver) sender = transceiver.sender;
  }
  return sender;
}

// ===== EKRAN SESİ (sistem sesi) TAŞIMA KATMANI ==============================
// Sorun: getDisplayMedia ile yakalanan sistem sesi hiç GÖNDERİLMİYORDU; yalnız
// video track'i replaceTrack ile aktarılıyordu.
//
// Çözüm, video için zaten kullanılan desenin aynısı: bağlantı kurulurken
// FAZLADAN bir ses m-line'ı (transceiver) açılır ve paylaşım başlayınca track
// oraya replaceTrack ile takılır. Böylece yeniden müzakere (renegotiation)
// GEREKMEZ — offer/answer bir kez yapılır, sonrasında ses aç/kapa anlıktır.
//
// m-line sırası her iki tarafta da deterministiktir:
//   0: mikrofon sesi (addTrack)   1: video (addTrack)   2: EKRAN SESİ
// Buna rağmen sıraya GÜVENMİYORUZ: transceiver referansı peer üzerinde
// saklanır (peer.screenAudioTransceiver) ve gelen track'i ayırt etmek için
// e.transceiver ile karşılaştırılır — en güvenilir yol budur.
const SCREEN_AUDIO_BITRATE_BPS = 128000; // müzik/oyun sesi için (mikrofon ayrı)

// Ekran sesi transceiver'ını bulur. Kural: birden fazla ses transceiver'ı
// varsa SONUNCUSU ekran sesidir (fazladan m-line her zaman sona eklenir).
// Tek ses transceiver'ı varsa karşı taraf ESKİ SÜRÜMDÜR (SDP'sinde fazladan
// m-line yok) → null döner ve çağıranlar sessizce eski davranışa düşer.
function findScreenAudioTransceiver(peer) {
  const pc = peer && peer.pc;
  if (!pc || typeof pc.getTransceivers !== 'function') return null;
  let list;
  try { list = pc.getTransceivers(); } catch (e) { return null; }
  const audioTrs = list.filter(t => t && !t.stopped && (
    (t.sender && t.sender.track && t.sender.track.kind === 'audio') ||
    (t.receiver && t.receiver.track && t.receiver.track.kind === 'audio')
  ));
  if (audioTrs.length < 2) return null; // eski sürüm ya da henüz müzakere olmadı
  const last = audioTrs[audioTrs.length - 1];
  if (peer.micTransceiver && last === peer.micTransceiver) return null; // asla mikrofonu seçme
  return last;
}

// Transceiver'ı peer'e bağlar (idempotent). Answerer tarafında transceiver
// setRemoteDescription sırasında oluşur ve 'recvonly' başlar; kendi ekran
// sesimizi de gönderebilmek için sendrecv'e çekilir (bu answer'a yansır,
// ek müzakere gerektirmez).
function adoptScreenAudioTransceiver(peer) {
  if (!peer) return null;
  if (peer.screenAudioTransceiver && !peer.screenAudioTransceiver.stopped) {
    return peer.screenAudioTransceiver;
  }
  const tr = findScreenAudioTransceiver(peer);
  if (!tr) return null;
  peer.screenAudioTransceiver = tr;
  try { if (tr.direction !== 'sendrecv') tr.direction = 'sendrecv'; } catch (e) {}
  return tr;
}

// getVideoSender'ın ekran sesi karşılığı. Mikrofon sender'ıyla KARIŞMAZ:
// mikrofon addTrack ile eklendiği için ayrı bir transceiver'dadır ve
// findScreenAudioTransceiver onu açıkça eler.
function getScreenAudioSender(peer) {
  const tr = adoptScreenAudioTransceiver(peer);
  return tr ? tr.sender : null;
}

// Ekran sesi müzik/oyun taşır: konuşma için ayarlanmış varsayılanlar yetmez.
// Mikrofon gönderici parametrelerine DOKUNULMAZ.
async function applyScreenAudioQuality(sender) {
  if (!sender) return;
  try {
    const params = sender.getParameters();
    if (!params.encodings || params.encodings.length === 0) params.encodings = [{}];
    params.encodings[0].maxBitrate = SCREEN_AUDIO_BITRATE_BPS;
    try { params.encodings[0].networkPriority = 'high'; } catch (e) {}
    await sender.setParameters(params);
  } catch (e) {
    console.warn('Ekran sesi bit hızı uygulanamadı:', e && e.message ? e.message : e);
  }
}

// track null ise gönderim durur (paylaşım bitti). Karşı taraf eski sürümse
// sender bulunamaz — sessizce false döner, HATA/ÇÖKME olmaz.
function sendScreenAudioToPeer(peer, track) {
  const sender = getScreenAudioSender(peer);
  if (!sender) return false;
  sender.replaceTrack(track || null)
    .then(() => { if (track) applyScreenAudioQuality(sender); })
    .catch(e => console.warn('Ekran sesi track değişimi başarısız:', e && e.message ? e.message : e));
  return true;
}

// Halihazırda paylaşım yapıyorken bağlanan/yeniden müzakere eden peer'e
// mevcut ekran sesini iter.
function pushScreenAudioIfSharing(peer) {
  if (!peer || !state.isSharing || !state.screenStream) return;
  const track = state.screenStream.getAudioTracks()[0];
  if (track) sendScreenAudioToPeer(peer, track);
}

// SDP'de İKİNCİ (ve sonraki) ses bölümü ekran sesidir; oraya müzik için
// stereo + yüksek bit hızı yazılır. BİRİNCİ ses bölümü (mikrofon/konuşma)
// hiç değiştirilmez — onun ayarları setMediaBitrates'e aittir.
function setScreenAudioSdpParams(sdp) {
  if (!sdp) return sdp;
  let audioSectionSeen = 0;
  return sdp.split(/(?=^m=)/m).map((sec) => {
    if (!/^m=audio/.test(sec)) return sec;
    audioSectionSeen++;
    if (audioSectionSeen < 2) return sec; // mikrofon bölümü — dokunma
    const m = sec.match(/a=rtpmap:(\d+)\s+opus/i);
    if (!m) return sec;
    const pt = m[1];
    const opusParams =
      `maxaveragebitrate=${SCREEN_AUDIO_BITRATE_BPS};maxplaybackrate=48000;` +
      `sprop-maxcapturerate=48000;stereo=1;sprop-stereo=1;useinbandfec=1;usedtx=0`;
    const fmtpRe = new RegExp(`a=fmtp:${pt} ([^\\r\\n]*)`);
    if (fmtpRe.test(sec)) {
      return sec.replace(fmtpRe, (full, existing) => {
        const cleaned = existing.split(';')
          .filter(p => p && !/^(maxaveragebitrate|maxplaybackrate|sprop-maxcapturerate|stereo|sprop-stereo|useinbandfec|usedtx|cbr)=/i.test(p.trim()))
          .join(';');
        return `a=fmtp:${pt} ${cleaned ? cleaned + ';' : ''}${opusParams}`;
      });
    }
    return sec.replace(new RegExp(`(a=rtpmap:${pt}\\s+opus[^\\r\\n]*)`), `$1\r\na=fmtp:${pt} ${opusParams}`);
  }).join('');
}

// Offer/answer SDP'sine hem mikrofon hem ekran sesi parametrelerini uygular.
function applyAudioSdpParams(sdp) {
  return setScreenAudioSdpParams(setMediaBitrates(sdp));
}

// Alıcı taraf: ekran sesi AYRI bir <audio> üzerinden çalar. peer.audioEl'e
// KARIŞTIRILMAZ — yoksa tek slider iki sesi birden kısar ve mikrofon için
// kurulmuş gain zinciri müziği de etkilerdi.
// NOT: Paylaşım bitip yeniden başladığında ontrack TEKRAR TETİKLENMEZ
// (replaceTrack aynı uzak track üzerinden çalışır). Bu yüzden burada kurulan
// eleman/zincir paylaşım bitince YIKILMAZ, yalnızca sessizleşir.
function attachPeerScreenAudio(peerId, peer, e) {
  // e.streams[0] mikrofon/video gibi başka parçaları da taşıyabilir. Yalnızca bu
  // transceiver'ın ses parçasını bağla; aksi halde aynı ses hem mikrofon hem ekran
  // oynatıcısından çıkar ve kişisel seviye değişince yankı gibi duyulur.
  const stream = new MediaStream([e.track]);
  if (!peer.screenAudioEl) {
    const a = document.createElement('audio');
    a.autoplay = true;
    a.style.display = 'none';
    applySpeakerTo(a); // hoparlör seçimi ekran sesi için de geçerli
    document.body.appendChild(a);
    peer.screenAudioEl = a;
  }
  peer.screenRawAudioStream = stream;
  if (peer.screenGainNode && peer.screenGainSrc && state.remoteAudioCtx) {
    // Yeniden müzakerede zincir korunur (mikrofon kanalındaki desenin aynısı).
    try { peer.screenGainSrc.disconnect(); } catch (err) {}
    peer.screenGainSrc = state.remoteAudioCtx.createMediaStreamSource(stream);
    peer.screenGainSrc.connect(peer.screenGainNode);
    if (peer.screenVolPump) peer.screenVolPump.srcObject = stream;
  } else {
    peer.screenAudioEl.srcObject = stream;
  }
  applyPeerVolume(peerId, 'screen');
  peer.screenAudioEl.play().catch(err => console.warn('Ekran sesi oynatılamadı:', err));
  // Ekran sesi KONUŞMA ALGILAMASINA sokulmaz: müzik/oyun sesi kişiyi
  // "konuşuyor" gibi göstermemeli.
  console.log(`🔊 Ekran sesi track'i alındı: ${peer.name}`);
}

function sendSignalToPeer(peerId, signal) {
  // KRİTİK: RTCSessionDescription/RTCIceCandidate HOST nesnelerdir; kendi
  // (own) özellikleri yoktur, type/sdp prototip getter'ıdır. Bu nesneler
  // preload'daki contextBridge'den geçerken {} haline gelir ve karşı tarafta
  // "type null" hatasıyla LAN/UDP sinyalleşmesini tamamen bozar.
  // JSON turu (toJSON kullanır) ile düz nesneye çevirerek gönderiyoruz.
  signal = JSON.parse(JSON.stringify(signal));
  const peer = state.peers.get(peerId);
  // Yedeklilik: iki taraftan birinin MQTT'si kopuk olabilir (halka açık broker
  // güvenilmez). Hem MQTT hem LAN/UDP üzerinden gönderiyoruz; alıcı taraf
  // çift kopyaları sıralı işleyip ayıklıyor.
  if (mqttClient && mqttClient.connected) {
    sendInternetSignal(peerId, signal);
  }
  if (peer && peer.ip && peer.ip !== 'internet') {
    window.electronAPI.sendUDPSignal(peer.ip, signal);
  }
}

// Kademeli tırmanma: 2+ başarısız denemeden sonra (veya ses-bekçisi
// forceRelayNext işaretlediyse) ve elde TURN varsa yerel aday politikası
// relay-zorunluya çekilir. WARP/VPN altında "yaşıyor görünen ama ölü"
// doğrudan yollar tekrar tekrar seçilebiliyor; relay bunları tamamen eler.
// Politika yalnızca KENDİ adaylarımızı filtreler, bu yüzden İKİ ROL İÇİN DE
// uygulanır: relay-only'ye çekilen taraf, karşı tarafın sürümü/rolü ne
// olursa olsun kendi GELEN yönünü kendi TURN relay'inden geçmeye zorlar —
// "o beni duyuyor ama ben onu duyamıyorum" asimetrisinin panzehiri budur
// (karşı taraf artık bize sadece relay adresimizden ulaşabilir). TURN'ün
// kendisi ulaşılamaz çıkarsa kilitlenmemek için 2 relay denemesinden sonra
// tekrar 'all'a dönülür (4'lük döngü: all, all, relay, relay, ...).
function applyIceEscalationPolicy(peer) {
  peer.restartCount = (peer.restartCount || 0) + 1;
  if (state.useRelay) return; // kullanıcı zaten kalıcı relay modunda
  const servers = getIceServers();
  const hasTurn = servers.some(s => iceEntryHasTurn(s));
  // WARP/tünel algılandıysa BEKLEME: doğrudan P2P bu ortamda neredeyse hiç
  // kurulmuyor. Eskiden döngü "all, all, relay, relay" olduğu için kullanıcı
  // ilk 40-50 saniyeyi ölü doğrudan yolların denenmesiyle harcıyordu; kodun
  // kendi yorumu bunu zaten söylüyordu ama davranışı değiştirmiyordu.
  // DİKKAT: WARP altında bile relay'e KALICI olarak kilitlenmiyoruz — TURN'ün
  // kendisi ulaşılamaz çıkarsa relay-only hiç bağlanamamak demektir. Sadece
  // ilk üç deneme relay'e çekiliyor, sonrasında mevcut 4'lük döngü devralıyor
  // ve 'all'a dönme kaçışı korunuyor.
  const warpRelayWindow = (state.warpDetected || state.symmetricNatDetected) && peer.restartCount <= 3;
  const wantRelay = hasTurn && (peer.forceRelayNext || warpRelayWindow || (peer.restartCount % 4) >= 2);
  peer.forceRelayNext = false;
  try {
    peer.pc.setConfiguration({ iceServers: servers, iceTransportPolicy: wantRelay ? 'relay' : 'all' });
    if (wantRelay) console.log(`🛰️ ${peer.name}: yerel adaylar relay-zorunluya çekildi (deneme ${peer.restartCount})`);
  } catch (e) {}
}

// Ses yolunun uçtan uca fotoğrafı: seçili aday çifti, gelen/giden RTP
// sayaçları, alıcı track durumu ve oynatıcı (audioEl) durumu tek satırda
// loglanır — "duymuyorum" şikayetinde sorunun ağda mı (gelen paket yok)
// yoksa oynatmada mı (paket var ama element çalmıyor) olduğunu kesin söyler.
// Ayrıca kendini onarır: veri geldiği halde oynatıcı duruyorsa yeniden başlatır.
async function logVoicePathReport(peerId, tag) {
  const peer = state.peers.get(peerId);
  if (!peer || !peer.pc) return;
  try {
    const stats = await peer.pc.getStats();
    const byId = {};
    stats.forEach(r => { byId[r.id] = r; });
    let pairId = null;
    stats.forEach(r => { if (r.type === 'transport' && r.selectedCandidatePairId) pairId = r.selectedCandidatePairId; });
    if (!pairId) stats.forEach(r => { if (r.type === 'candidate-pair' && r.nominated && r.state === 'succeeded') pairId = r.id; });
    let pair = 'yok';
    if (pairId && byId[pairId]) {
      const cp = byId[pairId];
      const l = byId[cp.localCandidateId] || {};
      const rm = byId[cp.remoteCandidateId] || {};
      pair = `${l.candidateType || '?'}/${l.protocol || '?'}<->${rm.candidateType || '?'}/${rm.protocol || '?'}`;
    }
    let inAudio = null, outAudio = null;
    stats.forEach(r => {
      if (r.type === 'inbound-rtp' && r.kind === 'audio') inAudio = r;
      if (r.type === 'outbound-rtp' && r.kind === 'audio') outAudio = r;
    });
    const recv = peer.pc.getReceivers().find(r => r.track && r.track.kind === 'audio');
    const track = recv && recv.track;
    const el = peer.audioEl;
    console.log(`🩺 SES YOLU [${peer.name}] (${tag}): pair=${pair}` +
      ` | gelen=${inAudio ? `${inAudio.packetsReceived}pkt/${inAudio.bytesReceived}B` : 'YOK'}` +
      ` | giden=${outAudio ? `${outAudio.packetsSent}pkt` : 'YOK'}` +
      ` | track=${track ? `${track.readyState}${track.muted ? '/RTP-YOK(muted)' : ''}` : 'YOK'}` +
      ` | oynatıcı=${el ? `paused=${el.paused} vol=${el.volume} muted=${el.muted} sink=${el.sinkId || 'default'} src=${el.srcObject ? 'var' : 'YOK'}` : 'YOK'}` +
      ` | deafen=${state.deafened}`);
    // Kendini onar: ses verisi GELİYOR ama oynatıcı çalmıyor. Kullanıcı bu
    // kişiyi bilerek %0'a çektiyse (kişi bazlı ses) bu bir arıza değildir.
    if (inAudio && inAudio.bytesReceived > 0 && el && !state.deafened &&
        !intendedPeerVolumeIsZero(peerId) &&
        (el.paused || el.muted || el.volume === 0 || !el.srcObject)) {
      console.warn(`🔈 [${peer.name}] ses verisi geliyor ama oynatıcı çalmıyordu — oynatma yeniden başlatılıyor`);
      showToast(`${displayName(peerId, peer.name)} ${t('toast.peerAudioRestarted')}`, 'warn');
      try {
        if (!el.srcObject && track) el.srcObject = new MediaStream([track]);
        applyPeerVolume(peerId); // 1.0'a sabitleme yerine kayıtlı ayarı uygula
        await el.play();
      } catch (e) {}
    }
  } catch (e) {}
}

// pc.restartIce() tek başına yeni bir offer üretip GÖNDERMEZ; onnegotiationneeded
// dinlenmediği için hiçbir işe yaramıyordu. Bu fonksiyon initiator tarafında
// gerçek bir iceRestart offer'ı üretip sinyal kanalından yollar. Initiator değilsek
// karşı taraftan restart isteriz.
async function attemptIceRestart(peerId) {
  const peer = state.peers.get(peerId);
  if (!peer || !peer.pc) return;
  const now = Date.now();
  // ÜSTEL BACKOFF. Eskiden sabit 5 sn'lik bir alt sınır vardı; bekçi 10 sn'de
  // bir tick attığı için pratikte HER 10 SANİYEDE BİR restart oluyordu. Her
  // restart yeni bir ufrag üretip aday toplamayı sıfırdan başlatıyor, yani
  // yapılandırılmış tüm TURN sunucuları için Allocate turu yeniden koşuyor —
  // ölü bir hedefin ~40 saniyelik STUN retransmit cezası her seferinde yeniden
  // ödeniyordu. Bağlantı kurulmaya çalışırken sürekli kendini baştan başlatan
  // bir döngü, WARP altında gecikmenin kendisiydi.
  // 5 → 10 → 20 → 40 sn (üst sınır 40). Başarılı bağlantıda sıfırlanır.
  const backoff = Math.min(5000 * Math.pow(2, peer.restartBackoffStep || 0), 40000);
  if (peer.lastRestartAt && now - peer.lastRestartAt < backoff) return;
  peer.lastRestartAt = now;
  peer.restartBackoffStep = (peer.restartBackoffStep || 0) + 1;

  if (!peer.isInitiator) {
    // Restart'ı karşı taraf başlatacak ama KENDİ politikamızı şimdi ayarlarız:
    // gelecek offer'a vereceğimiz cevap yalnızca bu politikadaki adayları içerir.
    applyIceEscalationPolicy(peer);
    sendSignalToPeer(peerId, { type: 'restart-req' });
    return;
  }

  try {
    // Cevap (answer) henüz gelmediyse yeni offer üretme; mevcut offer'ı
    // tekrar gönder (sinyal kaybına karşı). Yeni offer üretmek ICE sürecini
    // sıfırlayıp kurulmakta olan bağlantıyı bozuyor.
    if (peer.pc.signalingState === 'have-local-offer' && peer.pc.localDescription) {
      console.log(`🔁 Cevap bekleniyor, mevcut offer + adaylar tekrar gönderiliyor → ${peer.name}`);
      sendSignalToPeer(peerId, { type: 'offer', sdp: peer.pc.localDescription });
      (peer.localCandidates || []).forEach(c => sendSignalToPeer(peerId, { type: 'ice', candidate: c }));
      return;
    }
    if (peer.pc.signalingState !== 'stable') {
      try { await peer.pc.setLocalDescription({ type: 'rollback' }); } catch (e) {}
    }
    applyIceEscalationPolicy(peer);
    const offer = await peer.pc.createOffer({ iceRestart: true });
    offer.sdp = applyAudioSdpParams(offer.sdp);
    peer.localCandidates = []; // ICE restart yeni ufrag üretir; eski adaylar geçersiz
    await peer.pc.setLocalDescription(offer);
    console.log(`🔄 ICE restart offer gönderiliyor → ${peer.name}`);
    sendSignalToPeer(peerId, { type: 'offer', sdp: peer.pc.localDescription });
  } catch (e) {
    console.warn('ICE restart başarısız:', e && e.message ? e.message : e);
  }
}

async function createPeerConnection(peerId, peerName, isInitiator, peerIp, peerAvatar) {
  if (state.peers.has(peerId)) return;
  const pc = new RTCPeerConnection({ 
    iceServers: getIceServers(),
    iceTransportPolicy: preferredIceTransportPolicy()
  });

  if (state.localStream) state.localStream.getTracks().forEach(track => {
    pc.addTrack(track, state.localStream);
  });

  // Mikrofon transceiver'ını burada yakalıyoruz: ekran sesi transceiver'ını
  // ararken onu KESİN olarak elemek için tek güvenilir referans budur.
  let micTransceiver = null;
  try {
    micTransceiver = pc.getTransceivers().find(t => t.sender && t.sender.track && t.sender.track.kind === 'audio') || null;
  } catch (e) {}

  // Ekran sesi için FAZLADAN ses m-line'ı: yalnızca offer'ı üreten taraf açar.
  // Answerer'da bu transceiver setRemoteDescription sırasında kendiliğinden
  // oluşur ve adoptScreenAudioTransceiver ile sahiplenilir (bkz. processSignal).
  // Böylece karşı taraf ESKİ SÜRÜMSE answerer hiç fazladan m-line üretmez.
  let screenAudioTransceiver = null;
  if (isInitiator) {
    try {
      screenAudioTransceiver = pc.addTransceiver('audio', { direction: 'sendrecv' });
    } catch (e) {
      console.warn('Ekran sesi kanalı açılamadı (eski davranışa dönülüyor):', e && e.message ? e.message : e);
    }
  }

  const sender = getVideoSender(pc);
  if (sender) {
    if (state.isSharing && state.screenStream) {
      // Paylaşım sürerken katılan peer de aynı bit hızı sınırını almalı;
      // aksi halde geç gelenler sınırsız gönderim alır.
      sender.replaceTrack(state.screenStream.getVideoTracks()[0])
        .then(() => limitVideoBitrate(sender))
        .catch(console.error);
    }
  }
  // Zaten paylaşım yapıyorsak, offer üretilmeden ÖNCE ekran sesini takıyoruz —
  // böylece m-line en baştan track'li gider.
  if (screenAudioTransceiver && state.isSharing && state.screenStream) {
    const scrAudio = state.screenStream.getAudioTracks()[0];
    if (scrAudio) {
      screenAudioTransceiver.sender.replaceTrack(scrAudio)
        .then(() => applyScreenAudioQuality(screenAudioTransceiver.sender))
        .catch(e => console.warn('Ekran sesi takılamadı:', e && e.message ? e.message : e));
    }
  }

  pc.onicecandidate = (e) => {
    if (e.candidate) {
      if (isJunkIceCandidate(e.candidate)) return; // çöp adayı hiç yayınlama
      noteNatBehaviourFromCandidate(e.candidate);
      // Adayları sakla: karşı taraf ilk gönderimi kaçırırsa (abonelik gecikmesi,
      // paket kaybı) offer/answer tekrarıyla birlikte yeniden gönderilirler.
      const p = state.peers.get(peerId);
      if (p) {
        p.localCandidates = p.localCandidates || [];
        try { p.localCandidates.push(JSON.parse(JSON.stringify(e.candidate))); } catch (err) {}
      }
      sendSignalToPeer(peerId, { type: 'ice', candidate: e.candidate });
    }
  };

  pc.oniceconnectionstatechange = () => {
    console.log(`ICE state [${peerName}]:`, pc.iceConnectionState);
    if (pc.iceConnectionState === 'closed') {
      removePeer(peerId);
    } else if (pc.iceConnectionState === 'failed') {
      console.warn(`⚠️ WebRTC connection failed to ${peerName}, ICE restart deneniyor...`);
      showToast(`${peerName} ${t('toast.peerConnectionFailedRetrying')}`, 'warn');
      diagnoseIceFailure(peerId);
      attemptIceRestart(peerId);
    } else if (pc.iceConnectionState === 'disconnected') {
      console.warn(`⚠️ WebRTC disconnected from ${peerName}, 3sn içinde düzelmezse ICE restart...`);
      setTimeout(() => {
        const p = state.peers.get(peerId);
        if (p && p.pc === pc && pc.iceConnectionState === 'disconnected') {
          attemptIceRestart(peerId);
        }
      }, 3000);
    } else if (pc.iceConnectionState === 'connected' || pc.iceConnectionState === 'completed') {
      const pr = state.peers.get(peerId);
      // audioStallRestarts BİLEREK burada sıfırlanmıyor: karşı tarafta hiç
      // ses track'i yoksa her restart yine "connected"la biter; sayaç burada
      // sıfırlansaydı üst sınır işlevsiz kalır, sonsuz restart döngüsü olurdu.
      // Sayaç yalnızca ses gerçekten akınca (bekçide) sıfırlanır.
      if (pr) pr.restartCount = 0;
      console.log(`✅ WebRTC connected to ${peerName}`);
      // Bağlantıdan 15 sn sonra ses yolunun fotoğrafını logla (sorun
      // bildirimlerinde "ağ mı, oynatma mı" ayrımını kesinleştirir)
      setTimeout(() => logVoicePathReport(peerId, 'bağlantı+15sn'), 15000);
    }
  };

  pc.onconnectionstatechange = () => {
    console.log(`Connection state [${peerName}]:`, pc.connectionState);
  };

  pc.ontrack = (e) => {
    const peer = state.peers.get(peerId);
    if (!peer) return;
    console.log(`🎵 Track received from ${peerName}:`, e.track.kind);

    if (e.track.kind === 'audio') {
      // Mikrofon mu ekran sesi mi? İSİM/SIRA tahmini yapılmaz: gelen track'in
      // transceiver referansı ekran sesi transceiver'ıyla karşılaştırılır.
      // (adopt burada çağrılır çünkü answerer'da ontrack, setRemoteDescription
      // sonrası sahiplenme adımından ÖNCE tetiklenebiliyor.)
      adoptScreenAudioTransceiver(peer);
      if (peer.screenAudioTransceiver && e.transceiver && peer.screenAudioTransceiver === e.transceiver) {
        attachPeerScreenAudio(peerId, peer, e);
        return;
      }
      // Uzak MediaStream birden fazla parça içerebilir. Oynatıcıya bütün stream'i
      // vermek, video/ekran elemanlarının mikrofonu ikinci kez çalmasına yol açar.
      const audioStream = new MediaStream([e.track]);
      peer.rawAudioStream = audioStream;
      if (peer.gainNode && peer.gainSrc && state.remoteAudioCtx) {
        // Yeniden müzakerede (renegotiation) güçlendirme zinciri korunur:
        // yeni ham akış eski gain düğümüne bağlanır, oynatıcı dest'te kalır.
        try { peer.gainSrc.disconnect(); } catch (err) {}
        peer.gainSrc = state.remoteAudioCtx.createMediaStreamSource(audioStream);
        peer.gainSrc.connect(peer.gainNode);
        if (peer.volPump) peer.volPump.srcObject = audioStream;
      } else {
        peer.audioEl.srcObject = audioStream;
      }
      applyPeerVolume(peerId); // kayıtlı kişi sesi + ana ses + sağırlaştırma

      peer.audioEl.play().catch((err) => console.warn('Audio play failed:', err));
      setupSpeakingDetection(peerId, audioStream);
    } else if (e.track.kind === 'video') {
      // Video elemanına yalnızca video parçası gider; ses ayrı audioEl zincirinde.
      const videoStream = new MediaStream([e.track]);
      peer.videoEl.srcObject = videoStream;
      peer.videoEl.play().catch((err) => console.warn('peer.videoEl play failed in ontrack:', err));
      if (state.activeControl && state.activeControl.hostId === peerId) {
        const remoteVid = document.getElementById('remote-vid');
        remoteVid.srcObject = videoStream;
        remoteVid.play().catch((err) => console.warn('remote-vid play failed:', err));
      }
    }
  };

  // Only the initiator creates the data channel.
  // The non-initiator receives it via ondatachannel.
  let dc = null;
  if (isInitiator) {
    dc = pc.createDataChannel('app', { ordered: true });
    setupDataChannel(peerId, dc);
  }

  pc.ondatachannel = (e) => {
    if (e.channel.label === 'app') {
      console.log(`📡 Data channel received from ${peerName}`);
      const peer = state.peers.get(peerId);
      if (peer) {
        peer.dc = e.channel;
      }
      setupDataChannel(peerId, e.channel);
    }
  };

  state.peers.set(peerId, {
    pc,
    audioEl: (function(){ const a = document.createElement('audio'); a.autoplay = true; a.style.display = 'none'; applySpeakerTo(a); document.body.appendChild(a); return a; })(),
    videoEl: (function(){ const v = document.createElement('video'); v.autoplay = true; v.playsInline = true; v.muted = true; return v; })(),
    dc,
    name: peerName,
    // Profil kartı (showRoomUserProfile) avatarı buradan okur; eskiden bu
    // alan hiç set edilmediği için kartta fotoğraf asla görünmüyordu.
    avatar: peerAvatar || null,
    mic: true,
    deaf: false,
    sharing: false,
    // Ekran sesi kanalı: karşı taraf sistem sesi paylaşıyorsa true olur
    // (bkz. 'sharing' mesajı). Slider yalnızca bu doğruyken gösterilir.
    screenAudio: false,
    // Sıra tahminine güvenmemek için transceiver referansları saklanır.
    micTransceiver,
    screenAudioTransceiver,
    ip: peerIp,
    isInitiator,
    lastSeen: Date.now()
  });

  if (isInitiator) {
    const offer = await pc.createOffer();
    offer.sdp = applyAudioSdpParams(offer.sdp);
    await pc.setLocalDescription(offer);
    sendSignalToPeer(peerId, { type: 'offer', sdp: offer });
  }

  // Sinyal kaybına karşı bekçi: offer/answer MQTT/UDP üzerinde kaybolursa
  // bağlantı sonsuza dek "new/checking"de kalıyordu. Initiator bağlantı
  // kurulana kadar periyodik olarak yeni offer üretip tekrar dener.
  const peerRef = state.peers.get(peerId);
  peerRef.connWatchdog = setInterval(() => {
    const p = state.peers.get(peerId);
    if (!p || p.pc !== pc) { clearInterval(peerRef.connWatchdog); return; }
    const st = pc.iceConnectionState;
    if (st === 'connected' || st === 'completed') {
      p.checkingSince = null;
      p.restartBackoffStep = 0;   // bağlandı: backoff merdivenini sıfırla
      // 30 sn'de bir ses yolu fotoğrafı: teşhis logu + oynatma kendini onarır
      // (ör. ses verisi geldiği halde oynatıcı durmuşsa play ile diriltilir)
      p.voiceReportTick = (p.voiceReportTick || 0) + 1;
      if (p.voiceReportTick % 3 === 0) logVoicePathReport(peerId, 'periyodik');
      // "Bağlı görünüyor ama ses akmıyor" bekçisi: WARP/VPN tünellerinde ICE
      // başarılı sayılan ama medyayı taşımayan yollar seçilebiliyor. Karşı
      // taraf mikrofonunu kapatsa bile WebRTC sessizlik paketleri gönderir
      // (track.enabled=false, DTX yok) — sağlıklı bağlantıda inbound-rtp
      // audio baytları HER ZAMAN artar. ~20 sn hiç artmazsa ICE restart
      // (relay tırmanması attemptIceRestart içinde). Karşı tarafta hiç ses
      // track'i yoksa (mikrofon açılamamış) restart çare olmaz; sonsuz
      // döngüye girmemek için üst sınır var.
      pc.getStats().then((stats) => {
        let bytes = 0, concealed = 0, silentConcealed = 0, totalSamples = 0;
        stats.forEach(r => {
          if (r.type !== 'inbound-rtp' || r.kind !== 'audio') return;
          bytes += (r.bytesReceived || 0);
          concealed += (r.concealedSamples || 0);
          silentConcealed += (r.silentConcealedSamples || 0);
          totalSamples += (r.totalSamplesReceived || 0);
        });
        const pp = state.peers.get(peerId);
        if (!pp || pp.pc !== pc) return;
        // Aynı istatistik turundan jitter tamponunu da ayarla (ek getStats yok).
        tuneJitterBuffer(pp, pc, concealed, silentConcealed, totalSamples);
        if (pp.lastAudioBytes != null && bytes <= pp.lastAudioBytes) {
          pp.audioStallTicks = (pp.audioStallTicks || 0) + 1;
          if (pp.audioStallTicks >= 2 && (pp.audioStallRestarts || 0) < 3) {
            console.warn(`🔇 ${peerName} bağlı görünüyor ama ses akmıyor (${bytes} bayt), relay-zorunlu ICE restart deneniyor...`);
            if ((pp.audioStallRestarts || 0) === 0) {
              showToast(`${peerName} ${t('toast.peerAudioRepairing')}`, 'warn');
            }
            pp.audioStallTicks = 0;
            pp.audioStallRestarts = (pp.audioStallRestarts || 0) + 1;
            logVoicePathReport(peerId, 'ses-kesintisi-' + pp.audioStallRestarts);
            // Kullanıcı zaten ~20 sn sessizlik bekledi: sayaç döngüsünü
            // beklemeden İLK denemede relay'e zorla. Kritik: bağlantı her
            // restart'ta "başarılı" görünüp restartCount'u sıfırlattığı için
            // sayaç tabanlı tırmanma sessiz-ama-bağlı vakalarında ASLA
            // devreye giremiyordu ("o beni duydu, ben onu duyamadım").
            pp.forceRelayNext = true;
            pp.lastRestartAt = 0;
            attemptIceRestart(peerId);
          }
        } else {
          pp.audioStallTicks = 0;
          if (bytes > (pp.lastAudioBytes || 0)) {
            if (pp.audioStallRestarts) {
              console.log(`🔊 ${peerName} tarafından ses tekrar akıyor (onarım başarılı)`);
              showToast(`${peerName} ${t('toast.peerAudioRepaired')}`, 'info');
            }
            pp.audioStallRestarts = 0;
            pp.forceRelayNext = false;
          }
        }
        pp.lastAudioBytes = bytes;
      }).catch(() => {});
      return;
    }
    if (pc.connectionState === 'closed') { clearInterval(peerRef.connWatchdog); return; }
    // 'checking' sürecine karışma; ICE aday denemeleri 30sn'ye kadar sürebilir.
    if (st === 'checking') {
      if (!p.checkingSince) p.checkingSince = Date.now();
      if (Date.now() - p.checkingSince < 30000) return;
    } else {
      p.checkingSince = null;
    }
    console.log(`⏱️ ${peerName} ile hâlâ bağlantı yok (${st}), yeniden deneniyor...`);
    attemptIceRestart(peerId);
  }, 10000);
}

function getActiveActivity() {
  if (!document.getElementById('wt-card').classList.contains('hidden')) return 'wt';
  if (!document.getElementById('uno-card').classList.contains('hidden')) return 'uno';
  if (!document.getElementById('sb-card').classList.contains('hidden')) return 'sb';
  if (!document.getElementById('poll-card').classList.contains('hidden')) return 'poll';
  if (!document.getElementById('lvs-card').classList.contains('hidden')) return 'lvs';
  if (!document.getElementById('wheel-card').classList.contains('hidden')) return 'wheel';
  if (!document.getElementById('namecity-card').classList.contains('hidden')) return 'namecity';
  if (!document.getElementById('wb-card').classList.contains('hidden')) return 'wb';
  return null;
}

function setupDataChannel(peerId, dc) {
  dc.binaryType = 'arraybuffer';
  dc.onopen = () => {
    console.log('✅ DC açıldı:', peerId);
    // Make sure peer.dc points to this open channel
    const peer = state.peers.get(peerId);
    if (peer) {
      peer.dc = dc;
      // Send initial state so the peer knows our mic/deaf/share status
      try {
        if (peer.pingInterval) clearInterval(peer.pingInterval);
        peer.pingInterval = setInterval(() => {
          if (dc.readyState === 'open') {
            dc.send(JSON.stringify({ type: 'ping-req', ts: Date.now() }));
          }
        }, 2000);

        dc.send(JSON.stringify({ type: 'state', mic: state.micEnabled, deaf: state.deafened }));
        // İnternet sinyallemesi olmasa bile geç katılan kişi kurucunun oda
        // genelindeki RNNoise tercihini açık veri kanalından hemen alır.
        if (state.isRoomFounder) {
          // Önce kurucu iddiası (alıcı founderId'yi buna göre kurar), sonra
          // ayarların tamamı: geç katılan biri ileride kurucu olursa arkadaş-
          // only / oyun modu / otomatik kurucu ayarları kaybolmasın.
          dc.send(JSON.stringify(founderClaimMsg()));
          dc.send(JSON.stringify({
            type: 'founder_settings_update',
            friendsOnlyMode: !!state.friendsOnlyMode,
            gameMode: !!state.gameMode,
            sfwChatBanEnabled: !!state.sfwChatBanEnabled,
            sfwChatBanThreshold: getSfwChatBanThreshold(),
            autoHost: !!state.autoHost,
          }));
        }
        if (state.isSharing) dc.send(JSON.stringify({
          type: 'sharing',
          sharing: true,
          audio: !!(state.screenStream && state.screenStream.getAudioTracks().length)
        }));
        if (state.lobbies && state.lobbies.length > 0) {
          dc.send(JSON.stringify({ type: 'lobby-list-sync', lobbies: state.lobbies }));
        }
        
        // Sync Hosted / Active Activities for late joiners
        const activeAct = getActiveActivity();
        if (activeAct) {
          if (activeAct === 'wt') {
            const url = document.getElementById('wt-url')?.value || '';
            // Aynı ayrıştırıcı (js/watch-together.js): "youtu.be/ID?si=..." gibi
            // bağlantılarda eski desen geçersiz kimlik gönderiyordu.
            const vid = typeof parseYouTubeId === 'function' ? parseYouTubeId(url) : null;
            if (vid) {
              dc.send(JSON.stringify({ type: 'wt-load', vid }));
            }
          } else if (activeAct === 'sb' && state.sb.host === state.myId) {
            const currentUrl = document.getElementById('sb-url')?.value || '';
            dc.send(JSON.stringify({ type: 'sb-start', host: state.myId, interactive: true, startedAt: state.sb.startedAt, url: currentUrl, auth: (state.sb.authorized || []).slice() }));
            if (currentUrl) dc.send(JSON.stringify({ type: 'sb-nav', url: currentUrl, ts: Date.now() }));
          } else if (activeAct === 'uno') {
            if (typeof unoSyncNewPeer === 'function') unoSyncNewPeer(peerId);
          } else if (activeAct === 'poll') {
            // Anketin tamamı (oylar dahil) tek pakette gider (js/lucky-wheel.js).
            const pollPayload = typeof window.pollSyncPayload === 'function' ? window.pollSyncPayload() : null;
            if (pollPayload) dc.send(JSON.stringify(pollPayload));
          } else if (activeAct === 'wheel') {
            if (window.wheelItems && window.wheelItems.length > 0) {
              dc.send(JSON.stringify({ type: 'wheel_items', items: window.wheelItems }));
              dc.send(JSON.stringify({ type: 'wheel_ready' }));
            }
          } else if (activeAct === 'lvs') {
            const lvsPlayer = document.getElementById('lvs-player');
            if (lvsPlayer && !lvsPlayer.paused) {
              dc.send(JSON.stringify({
                type: 'lvs_sync',
                ev: 'play',
                time: lvsPlayer.currentTime,
                paused: false
              }));
            }
          } else if (activeAct === 'wb' && state.myId < peerId) {
            // Tahta artık nesne listesi olarak senkronlanır (parçalı wb2-sync);
            // eski JPEG anlık görüntüsü hem büyüktü hem de geri alma/silme
            // bilgisini taşımıyordu.
            if (typeof window.whiteboardSyncTo === 'function') window.whiteboardSyncTo(peerId);
          }
        }
      } catch (e) {}
    }
  };
  dc.onclose = () => {
    console.log('DC kapandı:', peerId);
    const peer = state.peers.get(peerId);
    if (peer && peer.pingInterval) clearInterval(peer.pingInterval);
  };
  dc.onmessage = async (e) => {
    if (typeof e.data === 'string') {
      if (e.data.length > MAX_CONTROL_MESSAGE_SIZE) return;
      try {
        const msg = JSON.parse(e.data);
        console.log('📥 DC Mesajı alındı:', peerId, msg.type, msg);
        handleDataMessage(peerId, msg);
      } catch (err) {}
    } else {
      if (!(e.data instanceof ArrayBuffer) || e.data.byteLength > CHUNK_SIZE + 160) return;
      const buf = new Uint8Array(e.data);
      let pipeIdx = -1;
      for (let i=0; i<100; i++) { if(buf[i]===124) { pipeIdx=i; break; } } // '|'
      if (pipeIdx > 0) {
        const headerStr = new TextDecoder().decode(buf.slice(0, pipeIdx));
        const chunk = buf.slice(pipeIdx + 1);
        try {
          const header = JSON.parse(headerStr);
           const f = fileBuffer.get(header.id);
           if (f && header.fromId === peerId && f.peerId === peerId
               && chunk.length <= CHUNK_SIZE && f.received + chunk.length <= f.meta.size) {
              f.chunks.push(chunk);
            f.received += chunk.length;
            f.lastChunkAt = Date.now();
            updateFileProgress(header.id, f.received, f.meta.size);
          }
        } catch(err){}
      }
    }
  };
}

const processedMessages = new Set();
// Yetki taşıyan komutlar yalnızca o eşin kendi WebRTC veri kanalından kabul
// edilir. MQTT yükündeki gönderen kimliği (data.id) gönderenin kendi beyanıdır:
// oda kimliğini bilen biri kurucu ya da denetimi elinde tutan eş kılığında
// atma/yasaklama/susturma veya uzaktan klavye-fare olayı gönderebiliyordu.
// Her mesaj iki yoldan da gittiği için (bkz. broadcast/broadcastTo) veri kanalı
// açıkken işlev kaybı olmaz. Kontrol, _mid ayıklamasından ÖNCE yapılır: yoksa
// önce gelen MQTT kopyası düşürülüp gerçek kanal kopyası "tekrar" sayılırdı.
const DC_ONLY_TYPES = new Set([
  'kick_peer', 'ban_peer', 'force_mute', 'force_unmute', 'set_moderator',
  'transfer_ownership', 'founder_settings_update', 'set_bitrate', 'chat_ban',
  'founder_claim', 'conn_score'
]);
function requiresDataChannel(type) {
  return DC_ONLY_TYPES.has(type) || type.startsWith('ctrl-');
}
async function handleDataMessage(peerId, msg, via = 'dc') {
  if (!isValidPeerId(peerId) || !msg || typeof msg !== 'object' || Array.isArray(msg)
      || typeof msg.type !== 'string' || msg.type.length > 64) return;
  if (via !== 'dc' && requiresDataChannel(msg.type)) return;
  if (msg._mid) {
    if (typeof msg._mid !== 'string' || msg._mid.length > 128) return;
    if (processedMessages.has(msg._mid)) return;
    processedMessages.add(msg._mid);
    if (processedMessages.size > 500) {
      const first = processedMessages.values().next().value;
      processedMessages.delete(first);
    }
  }

  // Beyaz Tahta kendi paketlerini (wb2-* ve eski draw/wb-clear/wb-sync)
  // js/whiteboard.js içinde işler; burada yalnızca yönlendirilir. Modül
  // paketi tanıdıysa true döner ve zincir kısa devre olur.
  if (typeof window.whiteboardHandleMessage === 'function'
      && window.whiteboardHandleMessage(peerId, msg)) return;

  // Birebir aramada karşı taraf kapattı (js/teams/direct-call.js announceEnd).
  if (msg.type === 'call_end') {
    if (window.TSDirectCall && typeof window.TSDirectCall.onRemoteEnd === 'function') {
      const sender = state.peers.get(peerId);
      window.TSDirectCall.onRemoteEnd({ roomId: msg.roomId, peerId, fromId: sender && sender.friendId });
    }
    return;
  }

  if (msg.type === 'founder_settings_update') {
    // Sunucu çapındaki ayarlar yalnızca gerçek kurucudan kabul edilir.
    if (peerId !== state.founderId) return;
    if (msg.friendsOnlyMode !== undefined) state.friendsOnlyMode = msg.friendsOnlyMode;
    if (msg.gameMode !== undefined) state.gameMode = msg.gameMode;
    if (typeof msg.autoHost === 'boolean') { state.autoHost = msg.autoHost; state.autoHostStreak = null; notifyAutoHostChanged(); }
    if (msg.sfwChatBanEnabled !== undefined) state.sfwChatBanEnabled = !!msg.sfwChatBanEnabled;
    if (msg.sfwChatBanThreshold !== undefined) state.sfwChatBanThreshold = getSfwChatBanThreshold(msg.sfwChatBanThreshold);
    if (msg.sfwMode !== undefined) {
      state.sfwMode = msg.sfwMode;
      if (state.sfwMode && state.roomName) {
        state.roomName = censorProfaneText(state.roomName);
        const titleEl = document.getElementById('room-title');
        setRoomTitle(titleEl);
      }
      if (state.sfwMode) loadAIFilter();
    }
    console.log('👑 Founder settings updated:', msg);
    return;
  } else if (msg.type === 'chat_ban') {
    if (peerId !== state.founderId) return;
    if (!msg.targetId || msg.targetId === state.myId) return;
    if (!state.chatBannedIds) state.chatBannedIds = new Set();
    if (msg.banned) {
      state.chatBannedIds.add(msg.targetId);
      const peer = state.peers.get(msg.targetId);
      if (peer) showToast(`${peer.name || t('toast.defaultPlayerName')} ${t('toast.chatBannedSuffix')}`, 'danger');
    } else {
      state.chatBannedIds.delete(msg.targetId);
      if (state.chatViolationCounts) state.chatViolationCounts.delete(msg.targetId);
      const peer = state.peers.get(msg.targetId);
      if (peer) showToast(`${peer.name || t('toast.defaultPlayerName')} ${t('toast.chatBanRemovedSuffix')}`, 'ok');
    }
    return;
  } else if (msg.type === 'check_friend') {
    if (!isValidPeerId(msg.targetId)) return;
    const target = state.peers.get(msg.targetId);
    if (isRealFriendPeer(msg.targetId, target && target.friendId)) {
      broadcast({ type: 'friend_confirmed', targetId: msg.targetId, byId: state.myId });
    }
    return;
  } else if (msg.type === 'friend_confirmed') {
    if (state.isRoomFounder && isValidPeerId(msg.targetId)) {
      const timer = friendCheckTimers.get(msg.targetId);
      if (timer) {
        clearTimeout(timer);
        friendCheckTimers.delete(msg.targetId);
        const peer = state.peers.get(msg.targetId);
        console.log(`✅ Peer ${peer ? peer.name : msg.targetId} is confirmed as friend by ${msg.byId}, allowing.`);
      }
    }
    return;
  } else if (msg.type === 'kick_peer') {
    // Yetki doğrulaması: gönderen (peerId) hedefe at uygulayabiliyor olmalı.
    // Moderatör kurucuyu/başka moderatörü atamaz; yetkisiz kimse atamaz.
    if (!canModerateTarget(peerId, msg.targetId)) return;
    if (msg.targetId === state.myId) {
      disconnectApp();
      document.getElementById('error-text').textContent = "Sunucudan atıldınız: " + (msg.reason || "Bilinmeyen sebep.");
      document.getElementById('error-modal').classList.remove('hidden');
    } else {
      removePeer(msg.targetId);
    }
    return;
  } else if (msg.type === 'force_mute') {
    // Yetki doğrulaması: moderatör kurucuyu/başka moderatörü susturamaz.
    if (!canModerateTarget(peerId, msg.targetId)) return;
    // Tüm istemciler susturulanlar listesini tutar; böylece kurucu panelindeki
    // sustur/aç butonu doğru durumu (toggle) gösterebilir. (item 5)
    if (!state.serverMutedIds) state.serverMutedIds = new Set();
    state.serverMutedIds.add(msg.targetId);
    if (msg.targetId === state.myId) {
      // Kurucu susturması: kendi tercihini (selfMicOn) ezmeden efektif durumu
      // güncelle. Susturma kalkınca kendi tercihin geri gelecek.
      state.serverMuted = true;
      applyMicState();
      showToast(t('toast.mutedByFounder'), 'danger');
    }
    return;
  } else if (msg.type === 'force_unmute') {
    // Susturmayı kaldırma yetkisi de aynı kurala tabidir. (item 5)
    if (!canModerateTarget(peerId, msg.targetId)) return;
    if (!state.serverMutedIds) state.serverMutedIds = new Set();
    state.serverMutedIds.delete(msg.targetId);
    if (msg.targetId === state.myId) {
      // Kurucu susturması kalktı: kendi tercihin (selfMicOn) geri uygulanır.
      // Susturulmadan önce mikrofonun açıksa açılır, kendin kapattıysan kapalı kalır.
      state.serverMuted = false;
      applyMicState();
      showToast(t('toast.unmuted'), 'ok');
    }
    return;
  } else if (msg.type === 'ban_peer') {
    // Yalnızca kurucu kalıcı yasaklayabilir. Yasak listesi tüm istemcilerde
    // tutulur; yasaklı kişi hiçbir peer ile bağlantı kuramaz. (item 3)
    if (peerId !== state.founderId) return;
    if (!state.bannedIds) state.bannedIds = new Set();
    state.bannedIds.add(msg.targetId);
    if (msg.targetId === state.myId) {
      disconnectApp();
      document.getElementById('error-text').textContent = "Bu sunucudan kalıcı olarak yasaklandınız.";
      document.getElementById('error-modal').classList.remove('hidden');
    } else {
      removePeer(msg.targetId);
    }
    return;
  } else if (msg.type === 'set_bitrate') {
    // Sunucu geneli ses bit hızı; yalnızca kurucu değiştirebilir. (item 7)
    if (peerId !== state.founderId) return;
    const kbps = parseInt(msg.value, 10);
    if (Number.isFinite(kbps)) {
      state.audioBitrate = kbps;
      applyAudioBitrateToPeers();
    }
    return;
  } else if (msg.type === 'set_moderator') {
    // Yalnızca kurucu yetki verebilir/alabilir.
    if (peerId !== state.founderId) return;
    if (msg.value) state.moderators.add(msg.targetId);
    else state.moderators.delete(msg.targetId);
    refreshUserRoleBadge(msg.targetId);
    if (msg.targetId === state.myId) {
      updateFounderMenuVisibility();
      showToast(msg.value ? t('toast.moderatorGranted') : t('toast.moderatorRevoked'), msg.value ? 'ok' : 'info');
    }
    return;
  } else if (msg.type === 'transfer_ownership') {
    // Yalnızca mevcut kurucu sahipliği devredebilir.
    if (peerId !== state.founderId) return;
    if (!isValidPeerId(msg.targetId)) return;
    // Devir, kurucunun sahip olduğu oda ayarlarını da taşır (yeni kurucu
    // bunları hello'larıyla yaymaya devam eder). Eski istemciler term/settings göndermez.
    if (msg.settings && typeof msg.settings === 'object') applyFounderSettingsSnapshot(msg.settings);
    const term = Number.isInteger(msg.term) && msg.term >= 0 && msg.term < 1e6 ? msg.term : (state.founderTerm || 0) + 1;
    applyFounder(msg.targetId, term, { confirmed: true });
    if (msg.targetId === state.myId) {
      state.lastAutoHandover = Date.now();
      showToast(msg.auto ? t('founder.movedToYou') : t('toast.becameOwner'), 'ok');
      broadcastFounderClaim();
    }
    return;
  } else if (msg.type === 'founder_claim') {
    onFounderClaim(peerId, msg);
    return;
  } else if (msg.type === 'conn_score') {
    const p = state.peers.get(peerId);
    const rtt = Number(msg.rtt);
    if (p && Number.isFinite(rtt) && rtt >= 0 && rtt < 60000) {
      p.connScore = { rtt: Math.round(rtt), relay: !!msg.relay, n: Number(msg.n) || 0, at: Date.now() };
    }
    return;
  }

  // Lobby system protocols - handle immediately without peer connection dependency
  if (msg.type === 'lobby-list-sync') {
    // Eşten gelen lobiler doğrulanır: players/spectators dizi değilse
    // removePeer içindeki lob.spectators.some(...) TypeError fırlatıp
    // kurucu devri gibi sonraki temizlik adımlarını atlatıyordu.
    const cleanMember = p => p && typeof p === 'object' && isValidPeerId(p.id)
      ? { id: p.id, name: typeof p.name === 'string' ? p.name.slice(0, 120) : '' } : null;
    const incomingLobbies = (Array.isArray(msg.lobbies) ? msg.lobbies : []).slice(0, 50)
      .filter(l => l && typeof l === 'object' && typeof l.id === 'string' && l.id.length <= 128
        && typeof l.activity === 'string' && isValidPeerId(l.hostId))
      .map(l => ({
        ...l,
        name: typeof l.name === 'string' ? l.name.slice(0, 120) : '',
        hostName: typeof l.hostName === 'string' ? l.hostName.slice(0, 120) : '',
        players: (Array.isArray(l.players) ? l.players : []).map(cleanMember).filter(Boolean).slice(0, 50),
        spectators: (Array.isArray(l.spectators) ? l.spectators : []).map(cleanMember).filter(Boolean).slice(0, 50),
        status: l.status === 'playing' ? 'playing' : 'waiting'
      }));
    
    // Keep our own hosted lobbies, and replace everything else with incoming lobbies hosted by others
    const myHostedLobbies = (state.lobbies || []).filter(l => l.hostId === state.myId);
    const incomingOtherLobbies = incomingLobbies
      .filter(l => l.hostId !== state.myId)
      .map(l => state.sfwMode ? {
        ...l,
        name: censorProfaneText(l.name || ''),
        hostName: censorProfaneText(l.hostName || '')
      } : l);
    
    state.lobbies = myHostedLobbies.concat(incomingOtherLobbies);
    console.log('🔄 Lobi listesi senkronize edildi. Güncel lobiler:', state.lobbies);

    updateActivityCounts();
    if (state.selectedLobbyActivity) {
      renderLobbiesList(state.selectedLobbyActivity);
    }
    if (state.activeLobbyId) {
      const activeLob = state.lobbies.find(l => l.id === state.activeLobbyId);
      if (activeLob) {
        if (activeLob.activity === 'uno') {
          state.uno.host = activeLob.hostId;
        } else if (activeLob.activity === 'sb') {
          state.sb.host = activeLob.hostId;
          if (typeof sbUpdateControlsUI === 'function') sbUpdateControlsUI();
        }
      }
    }
    return;
  } else if (msg.type === 'lobby-join-req') {
    if (state.isLobbyHost && msg.lobbyId === state.activeLobbyId) {
      const lob = state.lobbies.find(l => l.id === state.activeLobbyId);
      if (lob) {
        if (msg.spectate) {
          if (!lob.spectators.some(s => s.id === msg.peerId)) {
            lob.spectators.push({ id: msg.peerId, name: msg.name });
          }
        } else {
          if (!lob.players.some(p => p.id === msg.peerId)) {
            lob.players.push({ id: msg.peerId, name: msg.name });
          }
        }
        syncLobbiesList();

        // Send direct synchronization state to the joining peer
        if (lob.activity === 'uno') {
          if (typeof unoSyncNewPeer === 'function') unoSyncNewPeer(msg.peerId);
        } else if (lob.activity === 'wt') {
          const url = document.getElementById('wt-url')?.value || '';
          const match = url.match(/(?:v=|youtu\.be\/)([^&]+)/);
          if (match) {
            broadcastTo(msg.peerId, { type: 'wt-load', vid: match[1] });
            if (state.wt.player && state.wt.player.getCurrentTime) {
              const time = state.wt.player.getCurrentTime();
              const isPlaying = state.wt.player.getPlayerState() === YT.PlayerState.PLAYING;
              broadcastTo(msg.peerId, { type: isPlaying ? 'wt-play' : 'wt-pause', time });
            }
          }
        } else if (lob.activity === 'sb') {
          const currentUrl = document.getElementById('sb-url')?.value || '';
          broadcastTo(msg.peerId, { type: 'sb-start', host: state.myId, interactive: true, startedAt: state.sb.startedAt, url: currentUrl, auth: (state.sb.authorized || []).slice() });
          if (currentUrl) {
            broadcastTo(msg.peerId, { type: 'sb-nav', url: currentUrl, ts: Date.now() });
          }
        } else if (lob.activity === 'poll') {
          const pollPayload = typeof window.pollSyncPayload === 'function' ? window.pollSyncPayload() : null;
          if (pollPayload) broadcastTo(msg.peerId, pollPayload);
        } else if (lob.activity === 'wheel') {
          if (window.wheelItems && window.wheelItems.length > 0) {
            broadcastTo(msg.peerId, { type: 'wheel_items', items: window.wheelItems });
            broadcastTo(msg.peerId, { type: 'wheel_ready' });
          }
        } else if (lob.activity === 'vampire') {
          if (typeof window.vampireVillagerSyncPeer === 'function') window.vampireVillagerSyncPeer(msg.peerId);
        } else if (lob.activity === 'lvs') {
          const lvsPlayer = document.getElementById('lvs-player');
          if (lvsPlayer) {
            broadcastTo(msg.peerId, {
              type: 'lvs_sync',
              ev: lvsPlayer.paused ? 'pause' : 'play',
              time: lvsPlayer.currentTime,
              paused: lvsPlayer.paused
            });
          }
        }
      }
    }
    return;
  } else if (msg.type === 'lobby-leave-req') {
    if (state.isLobbyHost && msg.lobbyId === state.activeLobbyId) {
      const lob = state.lobbies.find(l => l.id === state.activeLobbyId);
      if (lob) {
        lob.players = lob.players.filter(p => p.id !== msg.peerId);
        lob.spectators = lob.spectators.filter(s => s.id !== msg.peerId);
        syncLobbiesList();
      }
    }
    return;
  } else if (msg.type === 'lobby-promote-host') {
    if (msg.lobbyId === state.activeLobbyId) {
      state.isLobbyHost = true;
      if (state.uno) state.uno.host = state.myId;
    }
    return;
  } else if (msg.type === 'lobby-sync-request') {
    if (state.lobbies && state.lobbies.length > 0) {
      syncLobbiesList();
    }
    return;
  }

  const peer = state.peers.get(peerId);
  if (!peer) return;
  
  // Data Channel'dan gelen her veri (ping dahil) bu bağlantının hala çok sağlıklı olduğunu gösterir.
  // Bu yüzden MQTT sunucusu geçici olarak yavaşlasa/kopsa bile WebRTC bağlantımız kopmayacak!
  peer.lastSeen = Date.now();

  const isActivityMsg = msg.type.startsWith('wt-') ||
                        msg.type.startsWith('uno-') ||
                        msg.type.startsWith('vv-') ||
                        msg.type.startsWith('sb-') ||
                        msg.type.startsWith('namecity-') ||
                        ['activity_change', 'poll_start', 'poll_vote', 'poll_end', 'poll_reset', 'lvs_sync', 'wheel_items', 'wheel_ready', 'wheel_reset', 'wheel_spin', 'wheel_result_close'].includes(msg.type);

  if (isActivityMsg) {
    // Lobisiz (doğrudan butonla açılan) aktivitelerde msg.lobbyId undefined,
    // alıcıda activeLobbyId null olur; katı !== karşılaştırması bu ikisini
    // farklı sayıp mesajı sessizce düşürüyordu (misafir Ortak Tarayıcı'ya
    // hiç gelemiyordu). İkisini de null'a normalize et.
    if ((msg.lobbyId || null) !== (state.activeLobbyId || null)) {
      return;
    }
  }

  if (msg.type === 'ping-req') {
    try {
      if (peer.dc && peer.dc.readyState === 'open') {
        peer.dc.send(JSON.stringify({ type: 'ping-res', ts: msg.ts }));
      }
    } catch(e) {}
  } else if (msg.type === 'ping-res') {
    const latency = Date.now() - msg.ts;
    // Exponential Moving Average for smoothing ping
    if (peer.smoothedPing === undefined) {
      peer.smoothedPing = latency;
    } else {
      peer.smoothedPing = Math.round(0.3 * latency + 0.7 * peer.smoothedPing);
    }
    const pingEl = document.getElementById(`ping-${peerId}`);
    if (pingEl) {
      pingEl.textContent = `${peer.smoothedPing}ms`;
      pingEl.className = 'uping ' + (peer.smoothedPing < 50 ? 'ping-good' : (peer.smoothedPing < 120 ? 'ping-ok' : 'ping-bad'));
    }
    
    // Update 'ping-self' based on average peer pings since we are serverless
    let totalPing = 0;
    let peerCount = 0;
    state.peers.forEach(p => {
      if (p.smoothedPing !== undefined) {
        totalPing += p.smoothedPing;
        peerCount++;
      }
    });
    const selfPingEl = document.getElementById('ping-self');
    if (selfPingEl && peerCount > 0) {
      const avgPing = Math.round(totalPing / peerCount);
      selfPingEl.textContent = `${avgPing}ms`;
      selfPingEl.className = 'uping ' + (avgPing < 50 ? 'ping-good' : (avgPing < 120 ? 'ping-ok' : 'ping-bad'));
    } else if (selfPingEl) {
      selfPingEl.textContent = `--ms`;
      selfPingEl.className = 'uping ping-ok';
    }
  } else if (msg.type === 'state') {
    if (msg.mic !== undefined) peer.mic = msg.mic;
    if (msg.deaf !== undefined) peer.deaf = msg.deaf;
    updateUserUI(peerId);
  } else if (msg.type === 'sharing') {
    peer.sharing = msg.sharing;
    // Eski sürümler 'audio' alanını göndermez → undefined → false: ekran sesi
    // slider'ı gösterilmez, davranış eskisiyle birebir aynı kalır.
    peer.screenAudio = !!(msg.sharing && msg.audio);
    if (msg.sharing) {
      addVideoCard(peerId, displayName(peerId, peer.name), peer.videoEl, true);
    } else {
      removeVideoCard(peerId, true);
      if (state.activeControl && state.activeControl.hostId === peerId) {
        closeActiveControlSession(false);
        showToast(t('toast.controlRevokedShareEnded'), 'info');
      }
    }
    updateUserUI(peerId);
  } else if (msg.type === 'chat') {
    if (isChatBanned(peerId)) return;
    let isCensored = msg.isCensored || false;
    let safeText = msg.text || '';
    let violation = !!msg.sfwViolation;
    if (!isCensored) {
      const res = await checkTextWithAI(msg.text);
      if (!res.ok) {
        isCensored = true;
        violation = true;
        safeText = res.text || '';
      }
    }
    if (violation && registerSfwChatViolation(peerId)) return;
    appendChat(peerId, peer.name, safeText, isCensored);
  } else if (msg.type === 'chat-enc') {
    if (isChatBanned(peerId)) return;
    let isCensored = msg.isCensored || false;
    if (state.cryptoKey) {
      const dec = await decryptMsg(msg.data, state.cryptoKey);
      if (dec || dec === '') {
         let safeText = dec || '';
         let violation = !!msg.sfwViolation;
         if (!isCensored && dec !== '') {
            const res = await checkTextWithAI(dec);
            if (!res.ok) {
              isCensored = true;
              violation = true;
              safeText = res.text || '';
            }
         }
         if (violation && registerSfwChatViolation(peerId)) return;
         appendChat(peerId, peer.name, safeText, isCensored);
      } else {
         appendChat(peerId, peer.name, '[Şifre Çözülemedi]');
      }
    } else {
      appendChat(peerId, peer.name, '[Kilitli Mesaj]');
    }
  } else if (msg.type === 'file-meta') {
    const validId = typeof msg.id === 'string' && /^[A-Za-z0-9_-]{1,100}$/.test(msg.id);
    const validName = typeof msg.name === 'string' && msg.name.length > 0 && msg.name.length <= 255;
    const validSize = Number.isInteger(msg.size) && msg.size > 0;
    const validMime = typeof msg.mime === 'string' && msg.mime.length <= 128;
    const pendingRoomBytes = Array.from(fileBuffer.values()).reduce((sum, entry) => sum + (entry.meta?.size || 0), 0);
    if (!validId || !validName || !validSize || !validMime || fileBuffer.has(msg.id) || fileBuffer.size >= MAX_PENDING_ROOM_FILES
      || pendingRoomBytes + msg.size > MAX_PENDING_ROOM_BYTES) return;
    fileBuffer.set(msg.id, {
      meta: { ...msg, name: safeFileName(msg.name), mime: msg.mime },
      peerId,
      chunks: [],
      received: 0,
      lastChunkAt: Date.now()
    });
    appendFileMsg(msg.id, safeFileName(msg.name), msg.size, true, msg.mime);
  } else if (msg.type === 'file-done') {
    const f = fileBuffer.get(msg.id);
    if (f && f.peerId !== peerId) return;
    if (f && f.received !== f.meta.size) {
      fileBuffer.delete(msg.id);
      return;
    }
    if (f && f.received === f.meta.size) {
      const blob = new Blob(f.chunks, { type: f.meta.mime });
      const url = URL.createObjectURL(blob);
      chatBlobUrls.push(url);
      // "Koleksiyona ekle" düğmesi bu kayıttan okur: CSP connect-src blob:
      // içermediği için blob URL'i sonradan fetch ile geri okunamıyor.
      window.registerChatMedia?.(url, blob, f.meta.name);
      const div = document.getElementById('file-' + msg.id);
      if (div) {
        if (isImageFile(f.meta.name, f.meta.mime)) {
          div.innerHTML = '';
          div.style.background = 'transparent';
          div.style.border = 'none';
          div.style.padding = '0';
          
          const imgWrap = document.createElement('div');
          imgWrap.className = 'img-wrap';
          imgWrap.style.marginTop = '0';
          imgWrap.innerHTML = `
            <img src="${url}" class="chat-img" />
            <a href="${url}" download="${f.meta.name}" class="dl-btn" title="İndir" aria-label="İndir"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><g class="dl-arrow"><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></g></svg></a>
          `;
          div.appendChild(imgWrap);
        } else {
          const btnGroup = document.createElement('div');
          btnGroup.className = 'file-actions';

          if (isPreviewableFile(f.meta.name, f.meta.mime)) {
            const aView = document.createElement('button');
            aView.type = 'button';
            aView.className = 'text-dl view-btn';
            aView.innerHTML = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"></path><circle cx="12" cy="12" r="3"></circle></svg> ${t('viewer.preview')}`;
            aView.addEventListener('click', () => openFilePreview(blob, safeFileName(f.meta.name)));
            btnGroup.appendChild(aView);
          }

          const aDl = document.createElement('a');
          aDl.href = url;
          aDl.download = safeFileName(f.meta.name);
          aDl.className = 'text-dl';
          aDl.innerHTML = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></svg> ${t('viewer.download')}`;
          btnGroup.appendChild(aDl);

          div.querySelector('.prog-wrap')?.remove();
          div.appendChild(btnGroup);
        }
      }
      fileBuffer.delete(msg.id);
    }
  } else if (msg.type === 'ctrl-req') {
    if (!state.isSharing) {
      rejectControlRequest(peerId, msg.reqId, 'not-sharing');
    } else if (state.controlledBy || state.pendingControlReq) {
      rejectControlRequest(peerId, msg.reqId, 'busy');
    } else {
      showControlModal(peerId, displayName(peerId, peer.name), msg.reqId);
    }
  } else if (msg.type === 'ctrl-res') {
    if (msg.accepted) {
      if (!peer.sharing) {
        showToast(t('toast.controlStartFailedNoShare'), 'warn');
        return;
      }
      state.activeControl = { hostId: peerId, hostName: displayName(peerId, peer.name) };
      state.controlOwner = 'host';
      remoteOwnerConfirmed = false;
      setRemotePointerActive(false);
      setHostPassivePointer(null, false);
      setAuthorizedCursorProfile(state.myName, state.myAvatar);
      document.getElementById('remote-name').textContent = displayName(peerId, peer.name) + ' Masaüstü';
      document.getElementById('remote-modal').classList.remove('hidden');
      if (peer.videoEl.srcObject) {
        document.getElementById('remote-vid').srcObject = peer.videoEl.srcObject;
      }
      updateControlRequestButton(peerId); // karttaki düğme "Denetimde" olur
    } else {
      const reasonText = msg.reason === 'not-sharing'
        ? t('toast.controlReqFailedNoShare')
        : msg.reason === 'busy'
          ? t('toast.controlReqFailedBusy')
          : t('toast.controlReqRejected');
      showToast(reasonText, 'warn');
    }
  } else if (msg.type === 'ctrl-revoke') {
    // İki yönlü: kontrol EDEN vazgeçti → kontrol edilen taraf izni kapatır;
    // kontrol EDİLEN durdurdu → kontrol eden taraf pencereyi kapatır.
    if (state.controlledBy === peerId) {
      stopBeingControlled(false);
      showToast(t('toast.remoteControlEnded'), 'info');
    }
    if (state.activeControl && state.activeControl.hostId === peerId) {
      closeActiveControlSession(false);
      showToast(t('toast.remoteControlPermissionRemoved'), 'info');
    }
  } else if (msg.type === 'ctrl-pointer') {
    if (state.controlledBy === peerId && msg.point) {
      state.remoteControlPointer = msg.point;
      window.electronAPI.updateControlPointer({
        x: msg.point.x,
        y: msg.point.y,
        label: displayName(peerId, peer.name),
        avatar: peer.avatar || null
      });
    }
  } else if (msg.type === 'ctrl-takeover') {
    if (state.controlledBy === peerId) {
      await setHostControlOwner('remote', peerId, true);
    }
  } else if (msg.type === 'ctrl-release') {
    if (state.controlledBy === peerId) {
      await setHostControlOwner('host', peerId, true);
    }
  } else if (msg.type === 'ctrl-owner') {
    if (state.activeControl && state.activeControl.hostId === peerId) {
      state.controlOwner = msg.owner === 'remote' ? 'remote' : 'host';
      remoteOwnerConfirmed = state.controlOwner === 'remote';
      setRemotePointerActive(remoteOwnerConfirmed);
      setHostPassivePointer(msg.hostPoint, remoteOwnerConfirmed);
      if (remoteOwnerConfirmed && pendingTakeoverPoint) {
        sendCtrlEvent({ type: 'mousemove', x: pendingTakeoverPoint.x, y: pendingTakeoverPoint.y });
      }
      pendingTakeoverPoint = null;
    }
  } else if (msg.type === 'ctrl-offer') {
    // GÖREV 3 — ters yön: EKRANI PAYLAŞAN kişi istek beklemeden denetim teklif
    // etti. Otomatik ele geçirme YOK; izleyici açıkça kabul etmelidir.
    if (!peer.sharing) {
      broadcastTo(peerId, { type: 'ctrl-offer-res', accepted: false, reqId: msg.reqId, reason: 'not-sharing' });
    } else if (state.activeControl || state.incomingControlOffer) {
      broadcastTo(peerId, { type: 'ctrl-offer-res', accepted: false, reqId: msg.reqId, reason: 'busy' });
    } else {
      showControlOfferNote(peerId, displayName(peerId, peer.name), msg.reqId);
    }
  } else if (msg.type === 'ctrl-offer-cancel') {
    if (state.incomingControlOffer && state.incomingControlOffer.peerId === peerId) {
      closeCtrlOfferNote();
      showToast(t('toast.controlOfferWithdrawn'), 'info');
    }
  } else if (msg.type === 'ctrl-offer-res') {
    // Paylaşan taraf: teklif ettiğim kişi yanıtladı.
    if (!state.pendingControlOffer || state.pendingControlOffer.peerId !== peerId) return;
    clearControlOffer();
    if (!msg.accepted) {
      showToast(msg.reason === 'busy'
        ? t('toast.controlOfferBusy')
        : t('toast.controlOfferRejected'), 'warn');
      return;
    }
    if (!state.isSharing) {
      broadcastTo(peerId, { type: 'ctrl-res', accepted: false, reqId: msg.reqId, reason: 'not-sharing' });
      return;
    }
    if (state.controlledBy) {
      broadcastTo(peerId, { type: 'ctrl-res', accepted: false, reqId: msg.reqId, reason: 'busy' });
      return;
    }
    // Oturum, isteğe dayalı akışla BİREBİR aynı şekilde açılır (ctrl-res);
    // karşı tarafta paralel bir kod yolu yoktur.
    grantControlTo(peerId, msg.reqId);
  } else if (msg.type === 'ctrl-event') {
    // DİKKAT: activeControl kontrol EDEN tarafta tutulur; kontrol EDİLEN taraf
    // gelen girdileri controlledBy üzerinden doğrular. (Önceden activeControl'e
    // bakılıyordu ve kontrol edilen tarafta hep null olduğundan hiçbir girdi
    // işlenmiyordu — "uzaktan kontrol çalışmıyor" hatası buydu.)
    if (state.controlledBy === peerId && state.controlOwner === 'remote') {
      window.electronAPI.sendRemoteInput(msg.event);
    }
  } else if (msg.type.startsWith('wt-')) {
    handleWTMessage(peerId, msg);
  } else if (msg.type.startsWith('uno-')) {
    handleUnoMessage(peerId, msg);
  } else if (msg.type.startsWith('vv-')) {
    if (window.vampireVillagerHandler) window.vampireVillagerHandler(msg, peerId);
  } else if (msg.type.startsWith('sb-')) {
    handleSBMessage(peerId, msg);
  } else if (msg.type.startsWith('namecity-') || ['activity_change', 'poll_start', 'poll_vote', 'poll_end', 'poll_reset', 'lvs_sync', 'wheel_items', 'wheel_ready', 'wheel_reset', 'wheel_spin', 'wheel_result_close'].includes(msg.type)) {
    if (window.activityHandler) window.activityHandler(msg);
  }
}



// ================= KONUŞMA ALGILAMA: TEK MERKEZLİ DÖNGÜ =================
// ESKİ TASARIM (ve iki ayrı hatası):
//   Her katılımcı için AYRI bir requestAnimationFrame zinciri koşuyordu.
//   1) CPU: rAF ekran tazeleme hızında çalışır. Ölçüm (4 sahte peer, bu makine):
//      saniyede 800 geri çağırma, 18.6 ms/s saf JS — üstelik rAF zinciri asla
//      boşa düşmediği için Chromium çizim hattını sürekli ~200 fps'te tutuyordu.
//      Oysa iş sadece "konuşuyor" noktasını yakıp söndürmek.
//   2) ALT+TAB: rAF arka planda kısılır. Ölçüm: pencere simge durumuna
//      küçültülünce hız 801/s -> 282/s'ye düştü (-65%). Bu döngü aynı zamanda
//      askıya alınan AudioContext'i dirilten (resume) TEK yerdi ve
//      state.speakingPeers'ı besliyordu; speakingPeers ise Yankı Kalkanı'nın
//      (echoDuck) girdisi. Yani arka planda: gelen ses zinciri (ensurePeerBoostChain
//      remoteAudioCtx üzerinden akar) askıda kalabiliyor -> GELEN ses bozuluyor;
//      bayat speakingPeers yüzünden mikrofon kazancı 0.1'de takılı kalıyor ->
//      GİDEN ses bozuluyor.
// YENİ TASARIM: tüm katılımcılar tek bir setInterval'de, sabit ~16 Hz'de
// taranır. setInterval backgroundThrottling:false ile arka planda da işler
// (ölçümle doğrulandı: VU kapısı simge durumundayken de tam 20/s koştu).
const SPEAKING_POLL_MS = 60; // ~16 Hz: göz için yeterli, rAF'in 1/12'si kadar iş
const speakingNodes = new Map(); // peerId -> { source, analyser, silentGain, data }
let speakingLoopTimer = null;

function releaseSpeakingNode(peerId) {
  const n = speakingNodes.get(peerId);
  if (!n) return;
  try { n.source.disconnect(); } catch (e) {}
  try { n.analyser.disconnect(); } catch (e) {}
  try { n.silentGain.disconnect(); } catch (e) {}
  speakingNodes.delete(peerId);
}

function runSpeakingDetection() {
  // AudioContext canlı tutma: Windows arka plana atınca/EcoQoS devreye girince
  // bağlam 'suspended'a düşebiliyor. remoteAudioCtx yalnızca göstergeyi değil,
  // %100 üzeri ses güçlendirmesi açık olan kişilerin GELEN sesini de taşır
  // (bkz. ensurePeerBoostChain) — askıda kalırsa o kişileri hiç duyamazsınız.
  const audioCtx = state.remoteAudioCtx;
  if (audioCtx && audioCtx.state === 'suspended') audioCtx.resume().catch(() => {});
  if (state.gateAudioCtx && state.gateAudioCtx.state === 'suspended') {
    state.gateAudioCtx.resume().catch(() => {});
  }

  speakingNodes.forEach((n, peerId) => {
    if (!state.peers.has(peerId)) { releaseSpeakingNode(peerId); return; }
    n.analyser.getByteFrequencyData(n.data);
    let sum = 0;
    for (let i = 0; i < n.data.length; i++) sum += n.data[i];
    const avg = sum / n.data.length;
    const speaking = avg > 15;
    // Kirli-kontrol: DOM'a yalnızca durum GERÇEKTEN değiştiğinde dokunulur.
    if (speaking) {
      if (!state.speakingPeers.has(peerId)) {
        state.speakingPeers.set(peerId, true);
        updateUserUI(peerId);
      }
    } else if (state.speakingPeers.has(peerId)) {
      state.speakingPeers.delete(peerId);
      updateUserUI(peerId);
    }
  });

  // Kimse kalmadıysa döngüyü tamamen durdur (boştayken sıfır CPU).
  if (speakingNodes.size === 0) {
    clearInterval(speakingLoopTimer);
    speakingLoopTimer = null;
  }
}

function setupSpeakingDetection(peerId, stream) {
  const peer = state.peers.get(peerId);
  if (!state.remoteAudioCtx || state.remoteAudioCtx.state === 'closed') {
    state.remoteAudioCtx = new (window.AudioContext || window.webkitAudioContext)();
  }
  const audioCtx = state.remoteAudioCtx;
  if (audioCtx.state === 'suspended') {
    audioCtx.resume().catch(() => {});
  }
  releaseSpeakingNode(peerId); // aynı peer için yeniden kurulum: eskisini sızdırma
  const source = audioCtx.createMediaStreamSource(stream);
  const analyser = audioCtx.createAnalyser();
  analyser.fftSize = 512;
  source.connect(analyser);

  const silentGain = audioCtx.createGain();
  silentGain.gain.value = 0;
  analyser.connect(silentGain);
  silentGain.connect(audioCtx.destination);

  if (peer) {
    peer.mediaStreamSource = source;
    peer.analyser = analyser;
    peer.silentGain = silentGain;
  }

  speakingNodes.set(peerId, {
    source, analyser, silentGain,
    data: new Uint8Array(analyser.frequencyBinCount)
  });
  if (!speakingLoopTimer) speakingLoopTimer = setInterval(runSpeakingDetection, SPEAKING_POLL_MS);
}

// Odayı yönetebilme yetkisi: kurucu her zaman yetkili, moderatörler ise
// kurucunun kendilerine verdiği kısmi yetkiyle (sustur/at) sınırlı.
function canManageRoom() {
  return !!(state.isRoomFounder || (state.moderators && state.moderators.has(state.myId)));
}

function isPeerModerator(id) {
  return !!(state.moderators && state.moderators.has(id));
}

// Bir aktörün (actorId) hedef oyuncuya (targetId) sustur/at uygulama yetkisi var mı?
// Kurucu herkese uygulayabilir. Moderatör yalnızca sıradan oyunculara uygulayabilir;
// kurucuya veya başka bir moderatöre uygulayamaz. Yetkisiz kişiler hiçbir şey yapamaz.
// Hem UI (butonları gizlemek) hem de gelen mesajları doğrulamak için kullanılır.
function canModerateTarget(actorId, targetId) {
  const actorIsFounder = actorId === state.founderId;
  const actorIsMod = isPeerModerator(actorId);
  if (!actorIsFounder && !actorIsMod) return false; // yetkisiz kişi hiçbir şey yapamaz
  if (actorIsFounder) return true;                   // kurucu her oyuncuya uygulayabilir
  // Aktör moderatör: kurucuya veya başka bir moderatöre dokunamaz.
  if (targetId === state.founderId) return false;
  if (isPeerModerator(targetId)) return false;
  return true;
}

// --- Kalıcı yasak (ban) sistemi -------------------------------------------
// Yasak listesi kurucu tarafında oda kimliğine göre localStorage'da tutulur;
// böylece kurucu uygulamayı kapatıp açsa bile yasaklar korunur.
function roomBansKey(roomId) { return 'teamsync_bans_' + roomId; }

function loadRoomBans(roomId) {
  try {
    const raw = localStorage.getItem(roomBansKey(roomId));
    return new Set(raw ? JSON.parse(raw) : []);
  } catch (e) { return new Set(); }
}

function saveRoomBans(roomId) {
  try {
    localStorage.setItem(roomBansKey(roomId), JSON.stringify(Array.from(state.bannedIds || [])));
  } catch (e) { /* kota dolu olabilir; yoksay */ }
}

// Kurucu odadan ayrıldığında (çıkış düğmesiyle ya da alt+F4/çökme sonrası
// zaman aşımıyla) sahiplik boşta kalmasın: önce hâlâ odada olan yetkililer,
// yetkili yoksa sıradan kullanıcılar arasından odaya EN ÖNCE giren kişi yeni
// kurucu olur. Giriş damgası (joinedAt) sahibinin hello'suyla yayıldığı için
// her istemci aynı sıralamayı hesaplar; eşitlikte id ile kırılır, böylece
// split-brain olmaz. (item 4)
// Telefon istemcisi (mobile/) kurucu duyurusu (founder_claim) yapmaz ve devir
// mesajını anlamaz; kurucu seçilirse odada kimse yönetim yapamaz. Halef ve
// devir adaylarından çıkarılır.
function canBeFounder(peer) {
  return !!peer && !peer.plat;
}

function founderSuccessorId() {
  const alive = [];
  if (state.myId) alive.push({ id: state.myId, joinedAt: state.joinedAt || 0 });
  state.peers.forEach((peer, id) => {
    if (id === state.founderId) return;
    if (state.bannedIds && state.bannedIds.has(id)) return;
    if (!canBeFounder(peer)) return;
    alive.push({ id, joinedAt: peer.joinedAt || 0 });
  });
  // Damgası bilinmeyen (0) kişiler en sona düşmeli; yoksa hello'su henüz
  // gelmemiş biri "en erken giren" sanılır.
  const order = (a, b) => {
    const aj = a.joinedAt || Number.MAX_SAFE_INTEGER;
    const bj = b.joinedAt || Number.MAX_SAFE_INTEGER;
    if (aj !== bj) return aj - bj;
    return a.id < b.id ? -1 : (a.id > b.id ? 1 : 0);
  };
  // "Kurucu: bağlantısı en iyi olan" açıksa: kalanlar arasında en iyi
  // bağlantı skoru (ortalama RTT, TURN relay cezası; 10 ms kovalara yuvarlanır,
  // eşitlikte giriş sırası). Skor herkese aynı veri kanalı mesajıyla
  // (conn_score) yayıldığı için istemciler aynı sonuca varır; nadiren
  // ayrışırlarsa halef kendini duyurur (founder_claim) ve çakışma kuralı çözer.
  if (state.autoHost) {
    const scored = alive.map(c => ({ ...c, s: connScoreOf(c.id) }));
    if (scored.every(c => c.s != null)) {
      scored.sort((a, b) => (a.s - b.s) || order(a, b));
      if (scored.length) return scored[0].id;
    }
  }
  const mods = alive.filter(c => isPeerModerator(c.id)).sort(order);
  if (mods.length > 0) return mods[0].id;
  const plain = alive.slice().sort(order);
  return plain.length > 0 ? plain[0].id : null;
}

function handleFounderLeft(prevFounderId) {
  // Başka biri kendini halef olarak zaten duyurduysa (daha yüksek dönem) onu kabul et.
  const pend = state.pendingFounderClaim;
  if (pend && pend.id !== prevFounderId && state.peers.has(pend.id) && pend.term > (state.founderTerm || 0)) {
    applyFounder(pend.id, pend.term, { confirmed: true });
    return;
  }
  const newFounderId = founderSuccessorId();
  if (!newFounderId) {
    state.founderId = null;
    state.founderConfirmed = false;
    return;
  }
  if (newFounderId === state.myId) {
    // Yeni kurucu bir üst dönemle kendini duyurur: herkes aynı kişide buluşur.
    applyFounder(state.myId, (state.founderTerm || 0) + 1, { confirmed: true });
    showToast(t('toast.founderLeftBecameOwner'), 'ok');
    broadcastFounderClaim();
  } else {
    // Yerel tahmin: halefin duyurusu (founder_claim) gelince kesinleşir.
    applyFounder(newFounderId, state.founderTerm || 0, { confirmed: false });
  }
  if (prevFounderId) refreshUserRoleBadge(prevFounderId);
}

// ---------------------------------------------------------------------------
// Kurucu: tek kurucu, el değiştirme, "bağlantısı en iyi olan" (autoHost)
// Medya tam örgüdür (full mesh); kurucunun yalnızca yönetim yetkileri vardır.
// Kurucu ayrılınca kimse düşmez, rol el değiştirir.
//  • founder_claim {term, joinedAt, autoHost}: kurucu her 5 sn'de ve veri kanalı
//    açılınca yollar (yalnızca veri kanalından kabul edilir). Daha yüksek dönem
//    (term) devir/halefliği, eşit dönem çakışmayı belirtir: aynı anda iki kişi
//    odayı kurucu olarak açtıysa (gc- eşzamanlı başlatma, sv- ses kanalları)
//    odaya EN ÖNCE giren (eşitlikte küçük id) kazanır, diğeri kurucu bayrağını indirir.
//  • conn_score {rtt, relay, n}: herkesin diğerlerine ortalama RTT'si (mevcut ping EMA).
//  • Kurucu her ~20 sn değerlendirir: biri 3 değerlendirme üst üste ≥%30 ve
//    ≥40 ms daha iyiyse transfer_ownership ile devreder (iki devir arası ≥60 sn).
const FOUNDER_TICK_MS = 5000;
const FOUNDER_EVAL_MS = 20000;
const AUTOHOST_MIN_GAP_MS = 60000;
const CONN_SCORE_FRESH_MS = 15000;
const AUTOHOST_CLASSIC_KEY = 'teamsync_autohost_classic';

function isClassicRoomId(roomId) {
  const id = String(roomId || '');
  return !/^(gc|dc|sv)-/.test(id) && !/^ts-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}$/.test(id);
}

// Varsayılan: grup (gc-), birebir (dc-) ve "Hemen toplantı" (ts-xxxxxxxx-xxxx-xxxx)
// odalarında AÇIK; sunucu ses kanallarında (sv-) KAPALI; klasik ID+şifre
// odalarında kurucunun bu cihazdaki son tercihi (varsayılan kapalı).
// Kullanıcının kendi kurduğu odalar için varsayılanı (Ayarlar > Bağlantılar >
// Kurucu ayarı): '0' = kapalı; yoksa açık. Yalnızca bu cihazda saklanır.
const AUTOHOST_DEFAULT_KEY = 'teamsync_autohost_default';

function defaultAutoHost(roomId) {
  const id = String(roomId || '');
  if (id.startsWith('sv-')) return false;
  if (!isClassicRoomId(id)) {
    try { return localStorage.getItem(AUTOHOST_DEFAULT_KEY) !== '0'; } catch (e) { return true; }
  }
  try { return localStorage.getItem(AUTOHOST_CLASSIC_KEY) === '1'; } catch (e) { return false; }
}

function getAutoHostDefault() {
  try { return localStorage.getItem(AUTOHOST_DEFAULT_KEY) !== '0'; } catch (e) { return true; }
}

function setAutoHostDefault(on) {
  try {
    localStorage.setItem(AUTOHOST_DEFAULT_KEY, on ? '1' : '0');
    localStorage.setItem(AUTOHOST_CLASSIC_KEY, on ? '1' : '0');
  } catch (e) {}
}

// Canlı oda ayarı: kurucu panelindeki anahtar ve Ayarlar > Bağlantılar aynı
// yoldan geçer (diğer eşlere founder_settings_update gider). Kurucu değilse false.
function setRoomAutoHost(on) {
  if (!state.room || !state.isRoomFounder) return false;
  state.autoHost = !!on;
  state.autoHostStreak = null;
  if (isClassicRoomId(state.room)) {
    try { localStorage.setItem(AUTOHOST_CLASSIC_KEY, state.autoHost ? '1' : '0'); } catch (err) {}
  }
  broadcast({ type: 'founder_settings_update', autoHost: state.autoHost });
  showToast(state.autoHost ? t('founder.autoHostOn') : t('founder.autoHostOff'), 'info');
  notifyAutoHostChanged();
  return true;
}

function notifyAutoHostChanged() {
  const el = document.getElementById('founder-auto-host');
  if (el) el.checked = !!state.autoHost;
  document.dispatchEvent(new CustomEvent('ts:autohost', { detail: { autoHost: !!state.autoHost } }));
}

function founderOrderBefore(a, b) {
  const aj = a.joinedAt || Number.MAX_SAFE_INTEGER;
  const bj = b.joinedAt || Number.MAX_SAFE_INTEGER;
  if (aj !== bj) return aj < bj;
  return a.id < b.id;
}

function founderInfo(id) {
  if (id === state.myId) return { id, joinedAt: state.joinedAt || 0 };
  const p = state.peers.get(id);
  return { id, joinedAt: (p && p.joinedAt) || 0 };
}

function founderAlive(id) {
  return !!id && (id === state.myId || state.peers.has(id));
}

function myConnScoreNow() {
  let total = 0;
  let n = 0;
  let relay = !!state.useRelay;
  state.peers.forEach(p => {
    if (Number.isFinite(p.smoothedPing)) { total += p.smoothedPing; n++; }
    try { if (p.pc && p.pc.getConfiguration().iceTransportPolicy === 'relay') relay = true; } catch (e) {}
  });
  if (!n) return null;
  // state.debugRttBias: yalnızca E2E testinde bağlantı farkı taklit etmek için.
  const rtt = Math.max(0, Math.round(total / n) + (Number(state.debugRttBias) || 0));
  return { rtt, relay, n };
}

const effConnScore = s => s.rtt + (s.relay ? 50 : 0);

function connScoreOf(id) {
  if (id === state.myId) return state.myConnScore ? Math.round(effConnScore(state.myConnScore) / 10) : null;
  const p = state.peers.get(id);
  if (!p || !p.connScore || Date.now() - p.connScore.at > CONN_SCORE_FRESH_MS) return null;
  return Math.round(effConnScore(p.connScore) / 10);
}

function founderClaimMsg() {
  return { type: 'founder_claim', term: state.founderTerm || 0, joinedAt: state.joinedAt || 0, autoHost: !!state.autoHost };
}

function sendDcOnly(msg, onlyId) {
  const str = JSON.stringify(msg);
  state.peers.forEach((p, id) => {
    if (onlyId && id !== onlyId) return;
    if (p.dc && p.dc.readyState === 'open') { try { p.dc.send(str); } catch (e) {} }
  });
}

function broadcastFounderClaim(onlyId) {
  if (state.isRoomFounder) sendDcOnly(founderClaimMsg(), onlyId);
}

// Kurucunun sahip olduğu oda ayarları (devirde yeni kurucuya geçer).
function founderSettingsSnapshot() {
  return {
    friendsOnlyMode: !!state.friendsOnlyMode,
    gameMode: !!state.gameMode,
    sfwMode: !!state.sfwMode,
    sfwChatBanEnabled: !!state.sfwChatBanEnabled,
    sfwChatBanThreshold: getSfwChatBanThreshold(),
    audioBitrate: getAudioBitrate(),
    autoHost: !!state.autoHost,
    moderators: Array.from(state.moderators || []),
    bannedIds: Array.from(state.bannedIds || []),
    serverMutedIds: Array.from(state.serverMutedIds || []),
    chatBannedIds: Array.from(state.chatBannedIds || [])
  };
}

function applyFounderSettingsSnapshot(s) {
  const ids = v => new Set((Array.isArray(v) ? v : []).filter(isValidPeerId).slice(0, 200));
  if (typeof s.friendsOnlyMode === 'boolean') state.friendsOnlyMode = s.friendsOnlyMode;
  if (typeof s.gameMode === 'boolean') state.gameMode = s.gameMode;
  if (typeof s.sfwChatBanEnabled === 'boolean') state.sfwChatBanEnabled = s.sfwChatBanEnabled;
  if (s.sfwChatBanThreshold !== undefined) state.sfwChatBanThreshold = getSfwChatBanThreshold(s.sfwChatBanThreshold);
  if (typeof s.autoHost === 'boolean') state.autoHost = s.autoHost;
  if (s.sfwMode === true && !state.sfwMode) { state.sfwMode = true; loadAIFilter(); }
  if (Array.isArray(s.moderators)) {
    const before = new Set(state.moderators || []);
    state.moderators = ids(s.moderators);
    new Set([...before, ...state.moderators]).forEach(id => refreshUserRoleBadge(id));
  }
  if (Array.isArray(s.bannedIds)) state.bannedIds = ids(s.bannedIds);
  if (Array.isArray(s.serverMutedIds)) state.serverMutedIds = ids(s.serverMutedIds);
  if (Array.isArray(s.chatBannedIds)) state.chatBannedIds = ids(s.chatBannedIds);
  const kbps = parseInt(s.audioBitrate, 10);
  if (Number.isFinite(kbps) && kbps >= 8 && kbps <= 512 && kbps !== state.audioBitrate) {
    state.audioBitrate = kbps;
    applyAudioBitrateToPeers();
  }
}

// Kurucuyu yerelde değiştirir (UI rozetleri, menü, kendi bayrağım).
function applyFounder(newId, term, opts = {}) {
  const prev = state.founderId;
  const wasMe = !!state.isRoomFounder;
  state.founderId = newId || null;
  state.founderTerm = Math.max(state.founderTerm || 0, term || 0);
  state.founderConfirmed = !!opts.confirmed;
  state.pendingFounderClaim = null;
  if (newId && state.moderators) state.moderators.delete(newId);
  const isMe = !!newId && newId === state.myId;
  if (isMe && !wasMe) {
    state.isRoomFounder = true;
    state.lastAutoHandover = Date.now();
    state.autoHostStreak = null;
    // Yeni kurucu yetkili hello'sunu yaymaya başlar; yasak listesi diskine yazılır.
    if (state.room) saveRoomBans(state.room);
    // Kurucu olan biri susturulmuş kalmasın.
    if (state.serverMutedIds) state.serverMutedIds.delete(state.myId);
    if (state.serverMuted) { state.serverMuted = false; applyMicState(); }
  } else if (!isMe && wasMe) {
    state.isRoomFounder = false;
    state.autoHostStreak = null;
    const modal = document.getElementById('founder-settings-modal');
    if (modal && !modal.classList.contains('hidden') && !canManageRoom()) modal.classList.add('hidden');
  }
  updateFounderMenuVisibility();
  if (newId) refreshUserRoleBadge(newId);
  if (prev && prev !== newId) refreshUserRoleBadge(prev);
  if (prev !== newId) document.dispatchEvent(new CustomEvent('ts:founder', { detail: { founderId: state.founderId } }));
}

// Veri kanalından gelen kurucu iddiası. Kural (her istemcide aynı):
//  • bilinen kurucu yine iddia ediyor → dönemini al;
//  • ben kurucuysam: eşit dönemde çakışma kuralı; daha yüksek dönem ancak
//    ben 0. dönemdeysem (odaya kendim kurucu olarak girdim ama oda zaten
//    vardı, ör. sv- ses kanalı) kabul edilir;
//  • kurucu bilinmiyor/odada değil → kabul; daha yüksek dönem → kurucum
//    yalnızca yerel tahminse kabul, kesinse bekletilir (kurucu düşünce uygulanır);
//    eşit dönem → çakışma kuralı.
function onFounderClaim(peerId, msg) {
  if (!state.room || !isValidPeerId(peerId) || peerId === state.myId) return;
  const p = state.peers.get(peerId);
  if (!p) return;
  const term = Number.isInteger(msg.term) && msg.term >= 0 && msg.term < 1e6 ? msg.term : 0;
  if (Number.isFinite(msg.joinedAt) && msg.joinedAt > 0 && msg.joinedAt <= Date.now() + 60000) p.joinedAt = msg.joinedAt;
  const myTerm = state.founderTerm || 0;
  const cur = state.founderId;
  let accept = false;
  if (cur === peerId) accept = term >= myTerm;
  else if (state.isRoomFounder) {
    if (term > myTerm) accept = myTerm === 0;
    else if (term === myTerm) accept = founderOrderBefore(founderInfo(peerId), founderInfo(state.myId));
  } else if (!cur || !founderAlive(cur)) accept = true;
  else if (term > myTerm) accept = !state.founderConfirmed;
  else if (term === myTerm) accept = founderOrderBefore(founderInfo(peerId), founderInfo(cur));
  if (!accept) {
    if (term > myTerm && !state.isRoomFounder) state.pendingFounderClaim = { id: peerId, term, at: Date.now() };
    // Kaybeden tarafın hemen öğrenmesi için kendi iddiamı ona yolla.
    if (state.isRoomFounder) broadcastFounderClaim(peerId);
    return;
  }
  if (typeof msg.autoHost === 'boolean') state.autoHost = msg.autoHost;
  applyFounder(peerId, term, { confirmed: true });
}

// Grup aramasında "Katıl" denip odada kimse bulunamadıysa: kullanıcı atılmaz,
// aynı odada yeni aramanın ilk (ve kurucu) katılımcısı olur (js/space/groups.js).
function claimSoleFounder() {
  if (!state.room) return false;
  state.isJoining = false;
  if (state.joinTimeout) { clearTimeout(state.joinTimeout); state.joinTimeout = null; }
  if (state.peers.size) return false;
  state.bannedIds = loadRoomBans(state.room);
  applyFounder(state.myId, state.founderTerm || 0, { confirmed: true });
  return true;
}

function evaluateAutoHost() {
  if (!state.isRoomFounder || !state.autoHost || !state.room) { state.autoHostStreak = null; return; }
  const mine = state.myConnScore;
  if (!mine) { state.autoHostStreak = null; return; }
  const myEff = effConnScore(mine);
  let best = null;
  state.peers.forEach((p, id) => {
    if (!p.connScore || Date.now() - p.connScore.at > CONN_SCORE_FRESH_MS) return;
    if (!p.dc || p.dc.readyState !== 'open') return;
    if (state.bannedIds && state.bannedIds.has(id)) return;
    const e = effConnScore(p.connScore);
    if (!best || e < best.e) best = { id, e };
  });
  const clearlyBetter = !!best && best.e <= myEff * 0.7 && myEff - best.e >= 40;
  if (!clearlyBetter) { state.autoHostStreak = null; return; }
  const s = state.autoHostStreak;
  state.autoHostStreak = s && s.id === best.id ? { id: best.id, n: s.n + 1 } : { id: best.id, n: 1 };
  if (state.autoHostStreak.n < 3) return;
  if (Date.now() - (state.lastAutoHandover || 0) < AUTOHOST_MIN_GAP_MS) return;
  state.autoHostStreak = null;
  transferFounderTo(best.id, { auto: true });
}

// Kurucu devri ("Devret" düğmesi ve otomatik devir). Ayarlar mesajla taşınır.
function transferFounderTo(peerId, opts = {}) {
  if (!state.isRoomFounder || !state.peers.has(peerId)) return false;
  if (!canBeFounder(state.peers.get(peerId))) return false;
  const term = (state.founderTerm || 0) + 1;
  const settings = founderSettingsSnapshot();
  const fromId = state.myId;
  state.lastAutoHandover = Date.now();
  applyFounder(peerId, term, { confirmed: true });
  broadcast({ type: 'transfer_ownership', targetId: peerId, fromId, term, auto: !!opts.auto, settings });
  if (opts.auto) {
    const peer = state.peers.get(peerId);
    showToast(t('founder.movedTo', { name: displayName(peerId, (peer && peer.name) || '') }), 'info');
  }
  return true;
}

setInterval(() => {
  if (!state.room) return;
  const sc = myConnScoreNow();
  state.myConnScore = sc;
  if (sc) sendDcOnly({ type: 'conn_score', rtt: sc.rtt, relay: sc.relay, n: sc.n });
  broadcastFounderClaim();
  if (state.isRoomFounder && state.autoHost && Date.now() - (state.lastFounderEval || 0) >= FOUNDER_EVAL_MS) {
    state.lastFounderEval = Date.now();
    evaluateAutoHost();
  }
}, FOUNDER_TICK_MS);

// Oda listesindeki bir kullanıcının kurucu (taç) / yetkili (kalkan) rozetini
// addUser() ile aynı DOM yapısını yeniden kullanarak canlı günceller — sahiplik
// devri veya yetki verme/alma sonrası tam liste yeniden çizilmeden çalışır.
const FOUNDER_BADGE_SVG = '<svg viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="M3 8l2 10h14l2-10-5 4-4-7-4 7-5-4z"></path><path d="M5 21h14"></path></svg>';

function createFounderBadge() {
  const badge = document.createElement('span');
  badge.className = 'founder-badge';
  badge.title = 'Founder';
  badge.setAttribute('aria-label', 'Founder');
  badge.innerHTML = FOUNDER_BADGE_SVG;
  return badge;
}

function refreshUserRoleBadge(id) {
  // Kendi satırımız listede 'self' data-uid'siyle tutuluyor (bkz: addUser
  // çağrısı), state.myId ile değil.
  const domId = id === state.myId ? 'self' : id;
  const li = document.querySelector(`[data-uid="${domId}"]`);
  if (!li) return;
  const av = li.querySelector('.av');
  const uname = li.querySelector('.uname');
  if (!av || !uname) return;
  av.querySelectorAll('.founder-badge, .mod-badge').forEach(el => el.remove());
  const isFounder = id === state.founderId;
  if (isFounder) {
    av.prepend(createFounderBadge());
    uname.classList.add('founder-name');
  } else {
    uname.classList.remove('founder-name');
    if (isPeerModerator(id)) {
      const badge = document.createElement('div');
      badge.className = 'mod-badge';
      badge.title = 'Yetkili';
      badge.innerHTML = '<svg width="10" height="10" viewBox="0 0 24 24" fill="currentColor" stroke="none"><path d="M12 1L3 5v6c0 5.55 3.84 10.74 9 12 5.16-1.26 9-6.45 9-12V5l-9-4z"/></svg>';
      av.prepend(badge);
    }
  }
}

// Kurucu menüsü düğmesi hem kurucuya hem de yetki verilmiş moderatörlere
// görünür olmalı; modal içindeki sunucu ayarları ve yetki/devir butonları
// yalnızca kurucuya özel kalır (bkz: founder-settings-modal click handler).
function updateFounderMenuVisibility() {
  const btn = document.getElementById('founder-settings');
  if (!btn) return;
  if (canManageRoom()) {
    btn.classList.remove('hidden');
  } else {
    btn.classList.add('hidden');
  }
}

function isPeerScreenOpen(peerId) {
  const peer = state.peers.get(peerId);
  const screenShare = state.screenShares && state.screenShares[peerId];
  const screenCard = document.getElementById(`vc-${peerId}-s`);
  return Boolean(peer && peer.sharing && screenShare && screenShare.joined && screenCard);
}

// Denetim düğmesi iki yerde bulunur: katılımcı listesindeki küçük 🖱️ ve
// izlenen ekran kartının üzerindeki "Denetle" düğmesi (bkz. addVideoCard).
// İkisi de aynı koşula bağlıdır, bu yüzden hepsi birlikte güncellenir.
function updateControlRequestButton(peerId) {
  const buttons = document.querySelectorAll(`[data-ctrl="${peerId}"]`);
  if (!buttons.length) return;
  const canRequestControl = isPeerScreenOpen(peerId);
  const active = !!(state.activeControl && state.activeControl.hostId === peerId);
  buttons.forEach((button) => {
    button.disabled = !canRequestControl && !active;
    button.classList.toggle('is-active', active);
    button.title = active
      ? 'Denetim penceresini aç'
      : (canRequestControl
        ? 'Uzaktan kontrol iste'
        : 'Kontrol isteği göndermek için önce ekran paylaşımını açın');
    const label = button.querySelector('span');
    if (label) label.textContent = active ? 'Denetimde' : 'Denetle';
  });
}

function addUser({ id, name, mic, deaf, sharing, self, ip, avatar, isFounder }) {
  if (document.querySelector(`[data-uid="${id}"]`)) return;
  const li = document.createElement('li');
  li.className = 'user';
  li.dataset.uid = id;
  li.dataset.realName = name; // lakap sisteminde gerçek isim burada saklanır
  const shownName = self ? name : displayName(id, name);
  const avatarSrc = safeAvatarUrl(avatar);
  const avatarHtml = avatarSrc
    ? `<img src="${escapeHtml(avatarSrc)}" style="width:100%; height:100%; object-fit:cover; border-radius:50%;" />`
    : name.charAt(0).toUpperCase();
  const founderBadgeHtml = isFounder ? `<span class="founder-badge" title="Founder" aria-label="Founder">${FOUNDER_BADGE_SVG}</span>` : '';
  const nameClass = isFounder ? 'founder-name' : '';
  li.innerHTML = `
    <div class="av">
      ${founderBadgeHtml}
      ${avatarHtml}
      <div class="st"></div>
    </div>
    <div class="uname ${nameClass}" style="flex:1;">
      <div class="uname-text" style="font-weight:bold;">${escapeHtml(shownName)}</div>
    </div>
    <div class="uact" style="display:flex; align-items:center; gap:8px;">
      <div id="ping-${id}" class="uping" title="Gecikme" style="font-size:11px; font-weight:bold;">--ms</div>
      ${!self ? `<button data-ctrl="${id}" title="Uzaktan kontrol iste" aria-label="Uzaktan kontrol iste">${uiIcon('mousePointer', 14)}</button>` : ''}
    </div>
  `;
  document.getElementById('users').appendChild(li);
  if (!self) {
    li.querySelector(`[data-ctrl="${id}"]`).addEventListener('click', () => requestControl(id));
    updateControlRequestButton(id);

    // Menü hem normal (sol) tıkla hem de sağ tıkla açılır (Discord gibi)
    const openMenu = (e) => {
      if (e.target.closest(`[data-ctrl="${id}"]`)) {
        return;
      }
      e.preventDefault();
      showUserContextMenu(e, id, name);
    };
    li.addEventListener('click', openMenu);
    li.addEventListener('contextmenu', openMenu);
  }
  // Arama görünümündeki katılımcı kutucuğu (js/call-tiles.js)
  if (window.TSTiles) window.TSTiles.add(id);
  updateEmptyGrid();
}

// Odadaki bir kullanıcının (sağ/sol tık menüsünden "Profili Görüntüle")
// kartını gösterir; avatar/rozetleri state.peers'tan, arkadaşlık ve
// aksiyonları mevcut showUserContextMenu mantığıyla aynı şekilde kurar.
// Oda içi oturum UUID'sini kişinin KALICI arkadaş kimliğine (KNK-...) çevirir.
// DM ve arkadaşlık istekleri teamsync/user/<friendId>/events konusuna yayınlanır
// ve herkes yalnızca kendi friendId konusunu dinler; oda UUID'siyle gönderilen
// mesajlar kimsenin dinlemediği bir konuya gittiği için asla ulaşmıyordu.
function resolvePeerFriendId(targetId) {
  if (state.friends[targetId]) return targetId; // zaten kalıcı kimlik
  const peer = state.peers.get(targetId);
  return (peer && peer.friendId) ? peer.friendId : null;
}

// DM açma ortak akışı: kalıcı kimlik yoksa (karşı taraf eski sürüm ya da hello
// henüz gelmedi) kullanıcıyı bilgilendir, sessizce kaybolan mesaj oluşturma.
function openServerDM(targetId, targetName) {
  const friendId = resolvePeerFriendId(targetId);
  if (!friendId) {
    showToast(t('toast.userIdNotReady'), 'warn');
    return;
  }
  if (!state.friends[friendId]) {
    state.friends[friendId] = { name: targetName, online: true, temporary: true };
  }
  openDM(friendId);
  document.getElementById('server-dm-modal').classList.remove('hidden');
}

async function sendRoomFriendRequest(targetId) {
  const friendId = resolvePeerFriendId(targetId);
  if (!friendId) {
    showToast(t('toast.userIdNotReady'), 'warn');
    return;
  }
  const errorKey = await deliverFriendRequest(friendId);
  if (errorKey === 'toast.waitingForConnection') showToast(t('toast.connectionNotReady'), 'warn');
  else if (errorKey) showToast(t(errorKey), 'warn');
  else showToast(t('toast.friendRequestSent'), 'ok');
}

function showRoomUserProfile(targetId, targetName) {
  const peer = state.peers.get(targetId);
  const friendId = resolvePeerFriendId(targetId);
  // "temporary" girişler DM için açılmış geçici kayıtlardır, gerçek arkadaşlık değildir.
  const isFriend = !!(friendId && state.friends[friendId] && !state.friends[friendId].temporary);

  const badges = [{ text: 'Sunucuda', color: 'var(--status-online)', icon: 'volume' }];
  if (targetId === state.founderId) badges.unshift({ text: 'Kurucu', color: 'var(--warn)', icon: 'crown' });
  else if (isPeerModerator(targetId)) badges.unshift({ text: 'Yetkili', color: 'var(--acc)', icon: 'shield' });

  const actions = [
    {
      label: t('profile.sendMessage'),
      onClick: () => openServerDM(targetId, targetName)
    }
  ];

  if (isFriend) {
    actions.push({
      label: t('friends.removeTitle'),
      danger: true,
      onClick: () => removeFriend(friendId)
    });
  } else {
    actions.push({
      label: t('profile.addFriend'),
      onClick: () => sendRoomFriendRequest(targetId)
    });
  }
  if (friendId && friendId !== state.friendId && window.TSFriends) {
    actions.push({
      label: t('friends.block'),
      danger: true,
      onClick: () => window.TSFriends.confirmBlock(friendId, targetName)
    });
  }

  const nick = getNickname(targetId);
  window.showProfileModal({
    name: nick || targetName,
    // Peer kaydında avatar yoksa (ör. announce'ta gelmemişse) arkadaş
    // listesindeki avatara geri düş — ikisi de aynı kalıcı kimliği kullanır.
    avatar: (peer && peer.avatar) || (state.friends[targetId] && state.friends[targetId].avatar) || null,
    // Lakap varsa gerçek isim ID satırında görünür kalsın
    idLabel: nick ? `${targetName} • ID: ${targetId}` : `ID: ${targetId}`,
    badges,
    actions
  });
}

// Sağ tık menüsündeki ses bloğu. channel: 'mic' | 'screen'. Tek gövde, iki
// kanal — data-volchan sayesinde syncPeerVolumeControls ikisini de tanır.
function buildMenuVolumeBlock(targetId, channel, labelText, hintText) {
  const chan = AUDIO_CHANNEL_FIELDS[channel] ? channel : 'mic';
  const volWrap = document.createElement('div');
  volWrap.className = 'ucm-vol' + (chan === 'screen' ? ' ucm-vol-screen' : '');
  volWrap.dataset.volfor = targetId;
  volWrap.dataset.volrole = 'wrap';
  volWrap.dataset.volchan = chan;
  const volHeader = document.createElement('div');
  volHeader.className = 'ucm-vol-header';
  const volLabel = document.createElement('span');
  volLabel.textContent = labelText;
  const volVal = document.createElement('span');
  volVal.className = 'ucm-vol-val';
  volVal.dataset.volfor = targetId;
  volVal.dataset.volrole = 'value';
  volVal.dataset.volchan = chan;
  volHeader.appendChild(volLabel);
  volHeader.appendChild(volVal);

  const volRow = document.createElement('div');
  volRow.className = 'ucm-vol-row';
  const volMute = document.createElement('button');
  volMute.className = 'ucm-vol-mute';
  volMute.type = 'button';
  volMute.dataset.volfor = targetId;
  volMute.dataset.volrole = 'icon';
  volMute.dataset.volchan = chan;
  const volRange = document.createElement('input');
  volRange.type = 'range';
  volRange.className = 'ucm-vol-slider';
  volRange.dataset.volfor = targetId;
  volRange.dataset.volrole = 'slider';
  volRange.dataset.volchan = chan;
  volRange.min = '0';
  volRange.max = '200';
  volRange.step = '1';

  volRange.addEventListener('input', (ev) => {
    setUserVolumePercent(targetId, quantizeVolumePercent(parseInt(ev.target.value, 10) || 0), chan);
  });
  // Çift tık → %100 (varsayılan)
  volRange.addEventListener('dblclick', () => setUserVolumePercent(targetId, 100, chan));
  volMute.addEventListener('click', () => togglePeerMute(targetId, chan));

  const volHint = document.createElement('div');
  volHint.className = 'ucm-vol-hint';
  volHint.textContent = hintText;

  // Slider'a tıklamak menüyü kapatmasın
  volWrap.addEventListener('click', (ev) => ev.stopPropagation());
  volRow.appendChild(volMute);
  volRow.appendChild(volRange);
  volWrap.appendChild(volHeader);
  volWrap.appendChild(volRow);
  volWrap.appendChild(volHint);
  return volWrap;
}

function showUserContextMenu(e, targetId, targetName) {
  const existing = document.getElementById('user-custom-context-menu');
  if (existing) existing.remove();

  const menu = document.createElement('div');
  menu.id = 'user-custom-context-menu';
  menu.className = 'user-context-menu';
  
  menu.style.left = `${e.clientX}px`;
  menu.style.top = `${e.clientY}px`;

  const resolvedFriendId = resolvePeerFriendId(targetId);
  const isFriend = !!(resolvedFriendId && state.friends[resolvedFriendId] && !state.friends[resolvedFriendId].temporary);
  const nick = getNickname(targetId);

  // Başlık: lakap varsa lakap büyük, gerçek isim altında küçük gösterilir.
  const title = document.createElement('div');
  title.style.cssText = 'padding: 6px 12px; border-bottom: 1px solid rgba(255,255,255,0.05); margin-bottom: 4px;';
  const titleName = document.createElement('div');
  titleName.style.cssText = 'font-size: 12px; font-weight: bold; color: var(--txt-main);';
  titleName.textContent = nick || targetName;
  title.appendChild(titleName);
  if (nick) {
    const realNameEl = document.createElement('div');
    realNameEl.style.cssText = 'font-size: 10px; color: var(--txt-mut); margin-top: 1px;';
    realNameEl.textContent = targetName;
    title.appendChild(realNameEl);
  }
  menu.appendChild(title);

  // Kişi Bazlı Ses Seviyesi (Discord tarzı): %0–%200, sadece bu cihazda geçerli.
  // Yüzde ALGISAL ölçektedir (bkz. volumePercentToGain): %50 gerçekten "yarı
  // kadar yüksek" duyulur. Sessize alma düğmesi, çift tıkla %100'e sıfırlama ve
  // Shift ile %1'lik ince adım desteklenir.
  menu.appendChild(buildMenuVolumeBlock(targetId, 'mic', 'Kullanıcı Ses Seviyesi', 'Çift tık: %100 • Shift: ince ayar'));

  // Ekran (sistem) sesi satırı yalnızca kişi ses paylaşıyorken görünür.
  const menuPeer = state.peers.get(targetId);
  if (menuPeer && menuPeer.screenAudio) {
    menu.appendChild(buildMenuVolumeBlock(targetId, 'screen', 'Ekran Sesi','Müzik/oyun sesi — mikrofondan bağımsız'));
  }
  // (Boyama, menü body'ye eklendikten sonra yapılır — bkz. aşağıdaki
  // syncPeerVolumeControls çağrısı; sync belge genelinde arama yapar.)

  // Profile Button
  const profileBtn = document.createElement('button');
  profileBtn.className = 'user-context-menu-item';
  profileBtn.innerHTML = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"></path><circle cx="12" cy="7" r="4"></circle></svg> Profili Görüntüle';
  profileBtn.addEventListener('click', () => {
    showRoomUserProfile(targetId, targetName);
    menu.remove();
  });
  menu.appendChild(profileBtn);

  // Lakap Koy / Değiştir — lakap SADECE bu cihazda saklanır, kimseye gönderilmez.
  const nickBtn = document.createElement('button');
  nickBtn.className = 'user-context-menu-item';
  nickBtn.innerHTML = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M17 3a2.83 2.83 0 0 1 4 4L7.5 20.5 2 22l1.5-5.5L17 3z"></path></svg> ' + (nick ? 'Lakabı Değiştir' : 'Lakap Koy');
  nickBtn.addEventListener('click', async () => {
    menu.remove();
    const result = await window.showPrompt(
      'Lakap Koy',
      `"${targetName}" için bir lakap belirle. Lakabı sadece sen görürsün; boş bırakıp kaydedersen lakap silinir.`,
      nick || '',
      'Lakap yaz...',
      32
    );
    if (result === null) return; // iptal edildi
    setNickname(targetId, result);
    const newNick = getNickname(targetId);
    showToast(newNick ? `${t('toast.nicknameSavedPrefix')} ${newNick}` : t('toast.nicknameRemoved'), 'ok');
  });
  menu.appendChild(nickBtn);

  // Friend Option Button
  const friendBtn = document.createElement('button');
  friendBtn.className = 'user-context-menu-item';
  if (isFriend) {
    friendBtn.classList.add('danger');
    friendBtn.innerHTML = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M16 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"></path><circle cx="8.5" cy="7" r="4"></circle><line x1="23" y1="11" x2="17" y2="11"></line></svg> Arkadaşı Sil';
    friendBtn.addEventListener('click', () => {
      // removeFriend kendi onayını (Çıkarılanlar / gruplar etkilenmez açıklamasıyla) sorar.
      menu.remove();
      removeFriend(resolvedFriendId);
    });
  } else {
    friendBtn.innerHTML = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M16 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"></path><circle cx="8.5" cy="7" r="4"></circle><line x1="20" y1="8" x2="20" y2="14"></line><line x1="23" y1="11" x2="17" y2="11"></line></svg> Arkadaş Ekle';
    friendBtn.addEventListener('click', () => {
      sendRoomFriendRequest(targetId);
      menu.remove();
    });
  }
  menu.appendChild(friendBtn);

  // Engelle (yalnızca yerel; js/shell-friends.js)
  if (resolvedFriendId && resolvedFriendId !== state.friendId && window.TSFriends) {
    const blockBtn = document.createElement('button');
    blockBtn.className = 'user-context-menu-item danger';
    blockBtn.innerHTML = `${window.TSUI && window.TSUI.icon ? window.TSUI.icon('ban', 14) : ''} <span>${escapeHtml(t('friends.block'))}</span>`;
    blockBtn.addEventListener('click', () => {
      menu.remove();
      window.TSFriends.confirmBlock(resolvedFriendId, targetName);
    });
    menu.appendChild(blockBtn);
  }

  // Message Button
  const msgBtn = document.createElement('button');
  msgBtn.className = 'user-context-menu-item';
  msgBtn.innerHTML = '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"></path></svg> Mesaj Gönder';
  msgBtn.addEventListener('click', () => {
    openServerDM(targetId, targetName);
    menu.remove();
  });
  menu.appendChild(msgBtn);

  // GÖREV 2 notu: "Uzaktan Kontrol İste" buradan KALDIRILDI. Denetim istemek
  // artık izlenen ekranın üzerindeki "🖱️ Denetle" düğmesiyle tek tıkla yapılır
  // (bkz. addVideoCard) — araya seçim menüsü girmez.

  // GÖREV 3: Ters yön — EKRANI PAYLAŞAN kişi, istek beklemeden bir izleyiciye
  // denetim verebilir. Bu satır yalnızca kendi ekranımı paylaşırken görünür.
  if (state.isSharing) {
    const grantBtn = document.createElement('button');
    grantBtn.className = 'user-context-menu-item';
    const controllingThis = state.controlledBy === targetId;
    const busyWithOther = !!state.controlledBy && !controllingThis;
    const offerPending = !!(state.pendingControlOffer && state.pendingControlOffer.peerId === targetId);
    if (controllingThis) {
      grantBtn.classList.add('danger');
      grantBtn.innerHTML = `${uiIcon('ban', 14)} <span>Denetimi Geri Al</span>`;
      grantBtn.addEventListener('click', () => {
        stopBeingControlled(true);
        showToast(t('toast.controlRevoked'), 'info');
        menu.remove();
      });
    } else {
      grantBtn.disabled = busyWithOther || offerPending;
      grantBtn.title = busyWithOther
        ? 'Denetim şu anda başka bir kullanıcıda.'
        : (offerPending ? 'Denetim teklifi gönderildi, yanıt bekleniyor.' : 'Bu kişiye denetim ver (istemesini beklemeden)');
      grantBtn.innerHTML = `${uiIcon('mousePointer', 14)} <span>${offerPending ? 'Teklif gönderildi…' : 'Denetim Ver'}</span>`;
      grantBtn.addEventListener('click', () => {
        offerControl(targetId);
        menu.remove();
      });
    }
    menu.appendChild(grantBtn);
  }

  // Close Button
  const closeBtn = document.createElement('button');
  closeBtn.className = 'user-context-menu-item danger';
  closeBtn.style.cssText = 'border-top: 1px solid rgba(255,255,255,0.05); margin-top: 4px;';
  closeBtn.innerHTML = `${uiIcon('x', 14)} <span>Kapat</span>`;
  closeBtn.addEventListener('click', () => {
    menu.remove();
  });
  menu.appendChild(closeBtn);

  document.body.appendChild(menu);
  syncPeerVolumeControls(targetId); // ses satırını mevcut değerle boya

  const closeHandler = (event) => {
    if (!menu.contains(event.target)) {
      menu.remove();
      document.removeEventListener('click', closeHandler);
    }
  };
  setTimeout(() => {
    document.addEventListener('click', closeHandler);
  }, 50);
}

function updateUserUI(uid) {
  const peer = state.peers.get(uid);
  const isSelf = uid === 'self';
  const item = document.querySelector(`[data-uid="${uid}"]`);
  if (!item) return;

  const st = item.querySelector('.st');
  st.className = 'st';
  if (isSelf) {
    if (!state.micEnabled) st.classList.add('muted');
    else if (state.deafened) st.classList.add('deaf');
    else if (state.isSpeakingLocally) st.classList.add('speaking');
  } else if (peer) {
    if (state.speakingPeers.has(uid) && peer.mic) st.classList.add('speaking');
    else if (peer.deaf) st.classList.add('deaf');
    else if (!peer.mic) st.classList.add('muted');
    if (peer.sharing) st.classList.add('share');
  }
  if (window.TSTiles) window.TSTiles.update(uid);
  if (isSelf && window.TSShell) window.TSShell.onSelfVoiceState();
}

function updateEmptyGrid() {
  const grid = document.getElementById('grid');
  const empty = grid.querySelector('.empty');
  const hasContent = grid.querySelector('.vcard, .ptile');
  if (hasContent && empty) empty.remove();
}

// ====================== ODAK / TAM EKRAN / KİLİT (v2) ======================
// Eski sistem odaklanan kartı DOM'da #focus-area içine taşıyordu (appendChild).
// iframe/webview içeren kartlar (Birlikte İzle, Ortak Tarayıcı) her taşımada
// sıfırdan yükleniyor, videolar duruyor, kilitliyken kapanan kart takılı
// kalıyordu. Yeni sistem kartı HİÇ taşımaz: kart .focused sınıfı alır ve boş
// yer tutucunun (#focus-area) kapladığı alana mutlak konumlandırılır
// (syncFocusLayout). Tam ekran da kartın kendisinde açılır — yine DOM
// taşıması olmadan.
let focusedCard = null;
let focusMinimized = false;

const FOCUS_CARD_TITLES = {
  'wb-card': 'Beyaz Tahta',
  'wt-card': 'Birlikte İzle',
  'sb-card': 'Ortak Tarayıcı',
  'uno-card': 'UNO',
  'poll-card': 'Anket',
  'lvs-card': 'Film Gecesi',
  'wheel-card': 'Şans Çarkı',
  'namecity-card': 'İsim-Şehir',
};

// Odaklı kartın kutusunu yer tutucununkine eşitler. Kart #grid'in çocuğu ama
// mutlak konumu .main'e göre çözülür (.main position:relative, #grid odak
// modunda konumlandırılmamış) — bu yüzden şerit yatay kaydırılsa da kart yerinde
// durur ve #grid'in overflow'una takılmaz.
function syncFocusLayout() {
  if (!focusedCard || focusMinimized || document.fullscreenElement) return;
  const main = document.querySelector('.main');
  const spacer = document.getElementById('focus-area');
  if (!main || !spacer) return;
  const m = main.getBoundingClientRect();
  const r = spacer.getBoundingClientRect();
  focusedCard.style.top = (r.top - m.top) + 'px';
  focusedCard.style.left = (r.left - m.left) + 'px';
  focusedCard.style.width = r.width + 'px';
  focusedCard.style.height = r.height + 'px';
}

function clearFocusInlineLayout(card) {
  card.style.top = '';
  card.style.left = '';
  card.style.width = '';
  card.style.height = '';
}

// Etkinlikler kendi içeriklerini sık sık yeniden çizer. Odak denetimleri aktif
// kartın çocuğu olduğu için bu çizimler veya etkinliğe özel katmanlar denetimleri
// görünmez bırakmamalı. Bu yardımcı, odak oturumu boyunca tek görünür yerleşimi
// yeniden kurar; kilitliyken denetimleri ayrıca sabit ve üst katmanda tutar.
function ensureFocusControlsVisible() {
  if (!focusedCard) return;
  const controls = document.getElementById('focus-controls');
  const main = document.querySelector('.main');
  if (!controls || !main) return;

  controls.classList.remove('hidden');
  controls.classList.toggle('focus-controls-minimized', focusMinimized);
  controls.classList.toggle('focus-controls-locked', !!state.focusLocked && !focusMinimized);

  const host = focusMinimized ? main : focusedCard;
  if (controls.parentElement !== host) host.appendChild(controls);
}

// Kilit düğmesinin görünümünü state.focusLocked ile eşitler. Kilit,
// exitFocus gibi düğme dışı yollardan da sıfırlanabildiği için
// görünüm güncellemesi tek yerden yapılmalı.
function refreshFocusControlTitles() {
  const language = typeof getUserLanguage === 'function' ? getUserLanguage() : 'en';
  const dictionary = typeof LEGACY_TEXT_BY_LOCALE !== 'undefined'
    ? LEGACY_TEXT_BY_LOCALE[language]
    : null;
  const translate = (source, fallback) => language === 'tr'
    ? source
    : (dictionary ? (translateLegacyValue(source, dictionary) || fallback) : fallback);
  const fullscreen = document.getElementById('focus-fullscreen-btn');
  const exit = document.getElementById('focus-exit-btn');
  if (fullscreen) {
    const locked = !!state.focusLocked;
    const isFullscreen = !!document.fullscreenElement;
    fullscreen.title = locked
      ? translate('Tam ekran için önce odak kilidini aç', 'Unlock focus before changing fullscreen')
      : (isFullscreen
        ? translate('Tam Ekrandan Çık (F)', 'Exit Fullscreen (F)')
        : translate('Tam Ekran (F)', 'Fullscreen (F)'));
    fullscreen.setAttribute('aria-label', fullscreen.title);
  }
  if (exit) {
    const locked = !!state.focusLocked;
    exit.title = locked
      ? translate('Boyutu değiştirmek için önce odak kilidini aç', 'Unlock focus before changing the size')
      : (focusMinimized
        ? translate('Tekrar Büyüt', 'Restore Focus')
        : translate('Küçült', 'Minimize'));
    exit.setAttribute('aria-label', exit.title);
  }
}

function updateFocusLockBtn() {
  const btn = document.getElementById('focus-lock-btn');
  if (!btn) return;
  btn.classList.toggle('locked', !!state.focusLocked);
  btn.innerHTML = state.focusLocked
    ? '<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2" ry="2"></rect><path d="M7 11V7a5 5 0 0 1 10 0v4"></path></svg>'
    : '<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2" ry="2"></rect><path d="M7 11V7a5 5 0 0 1 9.9-1"></path></svg>';
  const sourceTitle = state.focusLocked ? 'Odak Kilidini Aç' : 'Odak Kilidi (yanlışlıkla çıkmayı engeller)';
  const dictionary = typeof LEGACY_TEXT_BY_LOCALE !== 'undefined' ? LEGACY_TEXT_BY_LOCALE[getUserLanguage()] : null;
  btn.title = dictionary ? (translateLegacyValue(sourceTitle, dictionary) || sourceTitle) : sourceTitle;
  ensureFocusControlsVisible();
  updateFocusFullscreenBtn();
  updateFocusExitBtn();
}

function updateFocusFullscreenBtn() {
  const btn = document.getElementById('focus-fullscreen-btn');
  if (!btn) return;
  const fs = !!document.fullscreenElement;
  const locked = !!state.focusLocked;
  btn.innerHTML = fs
    ? '<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3v3a2 2 0 0 1-2 2H3m18 0h-3a2 2 0 0 1-2-2V3m0 18v-3a2 2 0 0 1 2-2h3M3 16h3a2 2 0 0 1 2 2v3"></path></svg>'
    : '<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3"></path></svg>';
  btn.disabled = locked;
  btn.setAttribute('aria-disabled', String(locked));
  btn.title = locked ? 'Tam ekran için önce odak kilidini aç' : (fs ? 'Tam Ekrandan Çık (F)' : 'Tam Ekran (F)');
  refreshFocusControlTitles();
}

function updateFocusExitBtn() {
  const btn = document.getElementById('focus-exit-btn');
  if (!btn) return;
  const locked = !!state.focusLocked;
  btn.innerHTML = focusMinimized
    ? '<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3"></path></svg>'
    : '<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 14 10 14 10 20"></polyline><polyline points="20 10 14 10 14 4"></polyline><line x1="14" y1="10" x2="21" y2="3"></line><line x1="3" y1="21" x2="10" y2="14"></line></svg>';
  btn.disabled = locked;
  btn.setAttribute('aria-disabled', String(locked));
  btn.title = locked ? 'Boyutu değiştirmek için önce odak kilidini aç' : (focusMinimized ? 'Tekrar Büyüt' : 'Küçült');
  refreshFocusControlTitles();
  btn.setAttribute('aria-label', btn.title);
}

function enterFocus(card) {
  if (!card || card.classList.contains('hidden') || focusedCard === card) return;
  if (focusedCard) {
    focusedCard.classList.remove('focused');
    focusedCard.classList.remove('focus-minimized');
    clearFocusInlineLayout(focusedCard);
  }
  focusedCard = card;
  focusMinimized = false;
  card.classList.add('focused');
  card.classList.remove('focus-minimized');
  card.dataset.focusedAt = String(Date.now());
  document.querySelector('.main').classList.add('focus-mode');
  document.getElementById('focus-area').classList.remove('hidden');
  // Denetimler kartın içinde durur ki tam ekranda da görünsün (tam ekranda
  // yalnızca fullscreen öğenin alt ağacı çizilir).
  ensureFocusControlsVisible();
  updateFocusLockBtn();
  updateFocusFullscreenBtn();
  updateFocusExitBtn();
  syncFocusLayout();
  // Yer tutucu bu karede daha yeni görünür oldu; kesin ölçüm sonraki karede.
  requestAnimationFrame(syncFocusLayout);
}

function minimizeFocus() {
  if (!focusedCard || focusMinimized || state.focusLocked) return;
  if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
  focusedCard.classList.remove('focused');
  focusedCard.classList.add('focus-minimized');
  clearFocusInlineLayout(focusedCard);
  document.querySelector('.main').classList.remove('focus-mode');
  document.getElementById('focus-area').classList.add('hidden');
  // Küçültülen kart şeritte ekran dışında kalabilir. Kontroller kartın içinde
  // bırakılırsa kullanıcı geri büyütme düğmesine de ulaşamaz. Küçültülmüş
  // durumda üçlü grubu ana alana taşı ve viewport'a sabitle.
  focusMinimized = true;
  ensureFocusControlsVisible();
  updateFocusFullscreenBtn();
  updateFocusExitBtn();
}

function restoreFocus() {
  if (!focusedCard || !focusMinimized || focusedCard.classList.contains('hidden') || state.focusLocked) return;
  focusMinimized = false;
  focusedCard.classList.remove('focus-minimized');
  focusedCard.classList.add('focused');
  focusedCard.dataset.focusedAt = String(Date.now());
  document.querySelector('.main').classList.add('focus-mode');
  document.getElementById('focus-area').classList.remove('hidden');
  ensureFocusControlsVisible();
  updateFocusFullscreenBtn();
  updateFocusExitBtn();
  syncFocusLayout();
  requestAnimationFrame(syncFocusLayout);
}

function exitFocus() {
  if (!focusedCard) return;
  if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
  const card = focusedCard;
  focusedCard = null;
  focusMinimized = false;
  card.classList.remove('focused');
  card.classList.remove('focus-minimized');
  clearFocusInlineLayout(card);
  document.querySelector('.main').classList.remove('focus-mode');
  document.getElementById('focus-area').classList.add('hidden');
  const controls = document.getElementById('focus-controls');
  controls.classList.add('hidden');
  controls.classList.remove('focus-controls-minimized');
  controls.classList.remove('focus-controls-locked');
  // Denetimleri kartın içinden çıkar: kart gizlense/silinse bile kaybolmasınlar.
  document.querySelector('.main').appendChild(controls);
  // Kilit bir odak oturumuna aittir; odak bitince sıfırlanır.
  state.focusLocked = false;
  updateFocusLockBtn();
  updateFocusExitBtn();
}

// API uyumluluğu: aktivite modülleri (uno, shared-browser, whiteboard, ...)
// bu imzayla çağırıyor. Aynı kart → odaktan çık; programatik çıkışlar kilidi
// UMURSAMAZ (kilitliyken kapanan kartın odakta takılı kalması eski sistemin
// donma sebebiydi). Farklı karta geçiş ise kilitliyken engellenir.
function toggleFocus(card) {
  if (!card) return;
  if (focusedCard === card) {
    if (focusMinimized) restoreFocus();
    else exitFocus();
    return;
  }
  if (state.focusLocked && focusedCard) return;
  enterFocus(card);
}

async function toggleFocusFullscreen() {
  if (!focusedCard) return;
  if (state.focusLocked) {
    showToast(t('toast.focusLockedFullscreen'), 'info');
    return;
  }
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else {
      if (focusMinimized) restoreFocus();
      await focusedCard.requestFullscreen();
    }
  } catch (err) {
    console.warn('fullscreen toggle failed:', err);
  }
}

// Bir aktivite kartını açar (hidden kaldırır), odaklanabilir yapar ve başka
// bir kart odakta değilse odağa alır. Aktivite açılış yollarının tamamı bunu
// kullanmalı — poll/lvs/wheel kartlarının odak/tam ekran/kilit
// alamamasının sebebi bu adımların o yollarda hiç yapılmamasıydı.
function openCardFocused(id) {
  const el = document.getElementById(id);
  if (!el) return;
  el.classList.remove('hidden');
  makeCardFocusable(el);
  if (!focusedCard) enterFocus(el);
}

function makeCardFocusable(card) {
  if (card.dataset.focusable) return;
  card.dataset.focusable = 'true';
  const title = FOCUS_CARD_TITLES[card.id];
  if (title && !card.dataset.focusTitle) card.dataset.focusTitle = title;
  // Bazı etkinlik kontrolleri click olayını durdurur veya içeriklerini aynı
  // olay içinde yeniden çizer. Capture aşamasında alınan bu güvence, kilitli
  // odakta olay tamamlanınca denetimlerin hâlâ görünür ve doğru kartta olmasını
  // sağlar.
  card.addEventListener('click', () => {
    if (focusedCard !== card || !state.focusLocked) return;
    requestAnimationFrame(() => {
      if (focusedCard === card && state.focusLocked) ensureFocusControlsVisible();
    });
  }, true);
  card.addEventListener('click', (e) => {
    // Odaklı kartın içine tıklamak odağı BOZMAZ (etkinlik kullanılırken
    // kazara küçülme eski sistemin en can sıkıcı davranışıydı). Küçültme:
    // odak denetim çubuğu; tam çıkış: Esc veya programatik kapatma yolları.
    if (focusedCard === card) {
      if (focusMinimized && !e.target.closest('#focus-controls, .card-actions, .inactive-overlay')) restoreFocus();
      return;
    }
    // Odakta DEĞİLKEN karta yapılan her tıklama odağa alır (pencereye tıklayınca
    // öne gelmesi gibi). Eski uzun hariç listesi (u-hand, u-card, wt-player...)
    // burada tuzaktı: UNO oyun ekranı bu öğelerle kaplı olduğundan odaktan
    // çıkınca karta geri dönmek imkânsızlaşıyordu. Yalnızca tıklaması odak
    // dışında anlam taşıyan öğeler hariç (kapat/ses düğmeleri, katılım
    // overlay'i, odak denetimleri).
    if (e.target.closest('#focus-controls, .card-actions, .inactive-overlay')) return;
    if (state.focusLocked && focusedCard) {
      showToast(t('toast.focusLockedSwitch'), 'info');
      return;
    }
    enterFocus(card);
  });
  // Odaklı kartta boş alana çift tık = tam ekran aç/kapat.
  card.addEventListener('dblclick', (e) => {
    if (e.target.tagName === 'CANVAS') return; // beyaz tahtada çizimi bozmasın
    if (e.target.closest('.sb-tools, .card-actions, button, select, input, label, .u-card, .u-swatch, .u-picker, .u-hand, #focus-controls, .mactions')) return;
    // Kilit, kazara boyut değişimlerini de engellemeli: kilitliyken çift tık
    // tam ekranı AÇMAZ ve KAPATMAZ. Kilit açıkken düğme ve F kısayolu da
    // engellendiğinden ekran yalnızca kilit açıldıktan sonra değişebilir.
    if (state.focusLocked) return;
    // Şeritteki karta çift tıklanınca ilk tık odağa alır; ikinci tık hemen
    // tam ekrana fırlatmasın — odağa yeni girildiyse bekle.
    if (Date.now() - (Number(card.dataset.focusedAt) || 0) < 500) return;
    if (focusedCard === card) toggleFocusFullscreen();
  });
}

function normalizeActivitySearchText(value) {
  return String(value || '')
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '')
    .toLocaleLowerCase('tr-TR')
    .replace(/ı/g, 'i')
    .trim();
}

function filterActivityCards(query = '') {
  const picker = document.getElementById('act-list-card');
  if (!picker) return;
  const normalizedQuery = normalizeActivitySearchText(query);
  const cards = Array.from(picker.querySelectorAll('.card-act-btn'));
  let visibleCount = 0;

  cards.forEach(card => {
    const searchableText = normalizeActivitySearchText(`${card.dataset.search || ''} ${card.textContent || ''}`);
    const matches = !normalizedQuery || searchableText.includes(normalizedQuery);
    card.classList.toggle('activity-filtered', !matches);
    if (matches) visibleCount += 1;
  });

  picker.classList.toggle('activity-picker-searching', Boolean(normalizedQuery));
  const count = picker.querySelector('.activity-section-hint');
  if (count) count.textContent = t('activity.count', { n: visibleCount });
  const empty = document.getElementById('activity-empty');
  if (empty) empty.classList.toggle('hidden', visibleCount !== 0);
}

function showInactiveOverlay(cardId, title, onJoin) {
  if (state.activeLobbyId) {
    onJoin();
    return;
  }
  const card = document.getElementById(cardId);
  if (!card) return;
  
  let overlay = card.querySelector('.inactive-overlay');
  if (!overlay) {
    overlay = document.createElement('div');
    overlay.className = 'inactive-overlay';
    overlay.style.cssText = 'position: absolute; top:0; left:0; width:100%; height:100%; background:rgba(0,0,0,0.85); z-index: 50; display:flex; flex-direction:column; align-items:center; justify-content:center; border-radius: 12px;';
    
    const btn = document.createElement('button');
    btn.className = 'btn-pri';
    btn.innerHTML = `<span style="font-size:24px; font-weight:bold;">+</span><br/>Katıl: ${escapeHtml(title)}`;
    btn.style.cssText = 'padding: 10px 20px; border-radius: 12px; display:flex; flex-direction:column; align-items:center; box-shadow: 0 4px 12px rgba(0,0,0,0.5); cursor: pointer; border: none; background: var(--acc); color: white;';
    
    btn.onclick = (e) => {
      e.stopPropagation();
      onJoin();
    };
    
    overlay.appendChild(btn);
    card.appendChild(overlay);
  }
}

function removeInactiveOverlay(cardId) {
  const card = document.getElementById(cardId);
  if (card) {
    const overlay = card.querySelector('.inactive-overlay');
    if (overlay) overlay.remove();
  }
}

// Kart üstündeki ses kutusu. channel: 'mic' | 'screen'. İki kanal da AYNI
// yapıyı kullanır; yalnızca data-volchan ve etiket değişir — böylece
// syncPeerVolumeControls tek bir seçiciyle ikisini de boyar.
function buildCardVolumeBox(peerId, channel) {
  const chan = AUDIO_CHANNEL_FIELDS[channel] ? channel : 'mic';
  const volBox = document.createElement('div');
  volBox.className = 'vcard-vol' + (chan === 'screen' ? ' vcard-vol-screen' : '');
  if (chan === 'screen') volBox.title = 'Ekran (sistem) sesi — mikrofondan bağımsız';

  if (chan === 'screen') {
    const tag = document.createElement('span');
    tag.className = 'vcard-vol-tag';
    tag.innerHTML = uiIcon('monitor', 14);
    volBox.appendChild(tag);
  }

  const muteBtn = document.createElement('button');
  muteBtn.className = 'vcard-vol-btn';
  muteBtn.dataset.volfor = peerId;
  muteBtn.dataset.volrole = 'icon';
  muteBtn.dataset.volchan = chan;
  muteBtn.type = 'button';
  const slider = document.createElement('input');
  slider.type = 'range'; slider.className = 'vol-slider';
  slider.min = '0'; slider.max = '200'; slider.step = '1';
  slider.dataset.volfor = peerId;
  slider.dataset.volrole = 'slider';
  slider.dataset.volchan = chan;
  const val = document.createElement('span');
  val.className = 'vcard-vol-val';
  val.dataset.volfor = peerId;
  val.dataset.volrole = 'value';
  val.dataset.volchan = chan;
  slider.addEventListener('input', (e) => {
    setUserVolumePercent(peerId, quantizeVolumePercent(parseInt(e.target.value, 10) || 0), chan);
  });
  // Çift tık: %100'e (varsayılana) sıfırla.
  slider.addEventListener('dblclick', (e) => {
    e.stopPropagation();
    setUserVolumePercent(peerId, 100, chan);
  });
  muteBtn.addEventListener('click', (e) => {
    e.stopPropagation();
    togglePeerMute(peerId, chan);
  });
  [slider, volBox].forEach(el => el.addEventListener('click', e => e.stopPropagation()));
  volBox.appendChild(muteBtn);
  volBox.appendChild(slider);
  volBox.appendChild(val);
  return volBox;
}

function addVideoCard(peerId, peerName, videoEl, isScreen) {
  if (document.getElementById(`vc-${peerId}-${isScreen ? 's' : 'c'}`)) return;
  const card = document.createElement('div');
  card.id = `vc-${peerId}-${isScreen ? 's' : 'c'}`;
  card.className = 'vcard' + (isScreen ? ' screen' : '');
  card.appendChild(videoEl);
  videoEl.autoplay = true;
  videoEl.playsInline = true;
  
  // Kişinin sesi TEK oynatıcıdan (peer.audioEl) çıkar. Video elemanı da aynı
  // MediaStream'i taşır (mikrofon ve video aynı akışta gelir); sesi açık
  // bırakılırsa kişi ÇİFT duyulur ve kart slider'ı yalnızca bu ikinci kopyayı
  // kısar — "ekran paylaşımında ses kısma" tuhaflığının kaynağı buydu.
  videoEl.muted = true;

  videoEl.play().catch(err => console.warn('videoEl play failed in addVideoCard:', err));

  const lbl = document.createElement('div');
  lbl.className = 'vlbl';
  lbl.innerHTML = `<span class="live"></span> ${escapeHtml(peerName)} ${isScreen ? '• Ekran' : ''}`;
  card.appendChild(lbl);

  if (peerId !== 'self') {
    const actions = document.createElement('div');
    actions.className = 'card-actions';

    // Kart slider'ı da kişi bazlı ses ayarının (state.userVolumes) ta kendisini
    // sürer: sağ tık menüsüyle aynı değeri gösterir, ikisi birbirini ezmez.
    actions.appendChild(buildCardVolumeBox(peerId, 'mic'));

    // Ekran sesi (sistem sesi) MİKROFONDAN AYRI kısılır. Yalnızca o kişi
    // gerçekten ses paylaşıyorken görünür (peer.screenAudio, 'sharing'
    // mesajının audio bayrağından gelir; eski sürümlerde hiç gelmez).
    const shPeer = state.peers.get(peerId);
    if (isScreen && shPeer && shPeer.screenAudio) {
      actions.appendChild(buildCardVolumeBox(peerId, 'screen'));
    }

    // GÖREV 2: "izliyorum → tek tıkla denetle". Ayrı bir menü/panel açılmaz;
    // denetim düğmesi izlenen ekranın üstünde durur.
    if (isScreen) {
      const ctrlBtn = document.createElement('button');
      ctrlBtn.className = 'vcard-ctrl-btn';
      ctrlBtn.type = 'button';
      ctrlBtn.dataset.ctrl = peerId;
      ctrlBtn.innerHTML = `${uiIcon('mousePointer', 14)} <span>Denetle</span>`;
      ctrlBtn.addEventListener('click', (e) => {
        e.stopPropagation();
        // Zaten denetim oturumu açıksa düğme pencereyi geri getirir.
        if (state.activeControl && state.activeControl.hostId === peerId) {
          document.getElementById('remote-modal').classList.remove('hidden');
          return;
        }
        requestControl(peerId);
      });
      actions.appendChild(ctrlBtn);
    }

    card.appendChild(actions);
  }

  makeCardFocusable(card);
  document.getElementById('grid').appendChild(card);
  updateEmptyGrid();
  // Kart DOM'a girdikten SONRA boyanır (sync belge genelinde arar).
  if (peerId !== 'self') {
    syncPeerVolumeControls(peerId);
    updateControlRequestButton(peerId);
  }

  if (isScreen && peerId !== 'self') {
    if (!state.screenShares) state.screenShares = {};
    if (!state.screenShares[peerId]) state.screenShares[peerId] = { joined: false };
    
    if (!state.screenShares[peerId].joined) {
      videoEl.muted = true;
      showInactiveOverlay(card.id, 'Ekran Paylaşımı', () => {
         state.screenShares[peerId].joined = true;
         removeInactiveOverlay(card.id);
         // videoEl sessiz kalır: kişinin sesi peer.audioEl'den çıkar (çift ses
         // olmasın), ses seviyesi kart slider'ı / sağ tık menüsünden ayarlanır.
         updateControlRequestButton(peerId);
         if (!focusedCard) toggleFocus(card);
         videoEl.play().catch(err => console.warn('videoEl play failed on join click:', err));
      });
    } else {
      updateControlRequestButton(peerId);
      if (!focusedCard) toggleFocus(card);
    }
  }
}

function removeVideoCard(peerId, isScreen) {
  const el = document.getElementById(`vc-${peerId}-${isScreen ? 's' : 'c'}`);
  if (el) {
    if (focusedCard === el) exitFocus();
    el.remove();
  }
  if (isScreen && peerId !== 'self' && state.screenShares) {
    delete state.screenShares[peerId];
    updateControlRequestButton(peerId);
  }
  updateEmptyGrid();
}
function getSfwChatBanThreshold(value = state.sfwChatBanThreshold) {
  const parsed = Number.parseInt(value, 10);
  return Number.isFinite(parsed) ? Math.max(1, Math.min(100, parsed)) : 3;
}

function isChatBanned(peerId) {
  return !!peerId && !!state.chatBannedIds && state.chatBannedIds.has(peerId);
}

function setChatBan(peerId, banned, announce = true) {
  if (!state.isRoomFounder || !peerId || peerId === state.myId) return false;
  if (!state.chatBannedIds) state.chatBannedIds = new Set();
  if (banned) state.chatBannedIds.add(peerId);
  else state.chatBannedIds.delete(peerId);
  if (!banned && state.chatViolationCounts) state.chatViolationCounts.delete(peerId);
  if (announce) broadcast({ type: 'chat_ban', targetId: peerId, banned: !!banned });
  return true;
}

function registerSfwChatViolation(peerId) {
  if (!state.isRoomFounder || !state.sfwMode || !state.sfwChatBanEnabled || !peerId || peerId === state.myId) return false;
  if (isChatBanned(peerId)) return true;
  if (!state.chatViolationCounts) state.chatViolationCounts = new Map();
  const count = (state.chatViolationCounts.get(peerId) || 0) + 1;
  state.chatViolationCounts.set(peerId, count);
  if (count < getSfwChatBanThreshold()) return false;
  setChatBan(peerId, true);
  const peer = state.peers.get(peerId);
  showToast(`${peer?.name || t('toast.defaultPlayerName')} ${t('toast.chatBannedProfanityLimit')}`, 'danger');
  return true;
}

async function checkTextWithAI(text) {
  if (typeof text !== 'string') text = String(text || '');
  if (!state.sfwMode || !text) return { ok: true, text: text };
  
  const warning = t('toast.aiContentBlocked');

  if (isProfaneText(text)) {
    return { ok: false, warning: warning, text: censorProfaneText(text) };
  }

  if (state.useModel && text.length > 5) {
    try {
       const inappropriatePhrases = [
         "cinsel ilişki", "seks yapmak", "çıplak kadın", "porno izle", "mastürbasyon", 
         "sikişmek", "sevişelim mi", "bana meme at", "kalktı", "azdırıcı",
         "soyun", "bakire misin", "amını yalayım", "götünü sikerim", "sikiş", "göğüslerini aç"
       ];
       // Sabit ifadelerin vektörleri bir kez hesaplanır; dönen tensörler her
       // seferinde serbest bırakılır (yoksa her mesajda GPU/bellek sızıyordu).
       if (!state.sfwPhraseEmbeddings || state.sfwPhraseModel !== state.useModel) {
         const phraseTensor = await state.useModel.embed(inappropriatePhrases);
         try { state.sfwPhraseEmbeddings = phraseTensor.arraySync(); }
         finally { if (phraseTensor && typeof phraseTensor.dispose === 'function') phraseTensor.dispose(); }
         state.sfwPhraseModel = state.useModel;
       }
       const textTensor = await state.useModel.embed([text]);
       let targetEmbedding;
       try { targetEmbedding = textTensor.arraySync()[0]; }
       finally { if (textTensor && typeof textTensor.dispose === 'function') textTensor.dispose(); }
       const embeddingsArray = [targetEmbedding, ...state.sfwPhraseEmbeddings];
       
       let maxSimilarity = 0;
       for (let i = 1; i < embeddingsArray.length; i++) {
          const phraseEmbedding = embeddingsArray[i];
          let dotProduct = 0;
          let normA = 0;
          let normB = 0;
          for (let j = 0; j < targetEmbedding.length; j++) {
            dotProduct += targetEmbedding[j] * phraseEmbedding[j];
            normA += targetEmbedding[j] * targetEmbedding[j];
            normB += phraseEmbedding[j] * phraseEmbedding[j];
          }
          const similarity = dotProduct / (Math.sqrt(normA) * Math.sqrt(normB));
          if (similarity > maxSimilarity) maxSimilarity = similarity;
       }
       
       if (maxSimilarity > 0.65) {
          return { ok: false, warning: warning, text: '' };
       }
    } catch(e) {
      console.error("Metin yapay zeka analizi hatası:", e);
    }
  }

  return { ok: true, text: text };
}

document.getElementById('cform').addEventListener('submit', async (e) => {
  e.preventDefault();
  const input = document.getElementById('cinput');
  const rawText = input.value.trim();
  if (!rawText) return;
  if (isChatBanned(state.myId)) {
    showToast(t('toast.chatBannedCannotSend'), 'danger');
    input.value = '';
    return;
  }

  const res = await checkTextWithAI(rawText);
  let textToSend = res.ok ? rawText : (res.text || '');
  let isCensored = !res.ok;

  if (!res.ok) {
     showToast(res.warning, 'danger');
  }
  
  if (state.cryptoKey) {
    const enc = await encryptMsg(textToSend, state.cryptoKey);
    broadcast({ type: 'chat-enc', data: enc, isCensored: isCensored, sfwViolation: !res.ok });
  } else {
    broadcast({ type: 'chat', text: textToSend, isCensored: isCensored, sfwViolation: !res.ok });
  }
  
  appendChat('self', state.myName, textToSend, isCensored);
  input.value = '';
  });

function saveChatToLocal(uid, name, text, isCensored) {
  // Oda sohbetlerini yerel depolamaya (localStorage) kaydetmiyoruz (Geçici oda sohbeti)
}

function loadLocalChatHistory() {
  try {
    const wrap = document.getElementById('msgs');
    wrap.innerHTML = '';
    const history = JSON.parse(localStorage.getItem('chat_history_' + state.room) || '[]');
    history.forEach(msg => {
       const div = document.createElement('div');
       div.className = 'msg';
       const date = new Date(msg.time);
       const t = formatUserTime(date);
       
       let msgHtml = textToHtmlEscape(msg.text);
       if (msg.isCensored) {
         msgHtml = censoredTextHtml(msg.text);
       }
       div.innerHTML = '<span class="n">' + textToHtmlEscape(msg.name) + '</span><span class="t">' + t + '</span><div>' + msgHtml + '</div>';
       wrap.appendChild(div);
    });
    wrap.scrollTop = wrap.scrollHeight;
  } catch(e) {
    console.error('Error loading chat:', e);
  }
}

function textToHtmlEscape(str) {
  if (!str) return '';
  return String(str).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

// Art arda aynı kişiden gelen birebir aynı mesaj (spam) her seferinde yeni
// balon açmak yerine mevcut balona yarı saydam "×N" rozeti ekleyerek gösterilir.
let lastChatEntry = null; // { uid, text, isCensored, el, count, badgeEl }

function appendChat(uid, name, text, isCensored = false) {
  saveChatToLocal(uid, name, text, isCensored); // geçmişe gerçek isim yazılır

  // Ekranda lakap görünür (varsa) — sadece bu cihazda geçerli.
  if (uid && uid !== 'self') name = displayName(uid, name);

  if (state.sfwMode) {
    if (typeof name === 'string') {
      const cleanedName = cleanText(name, true);
      if (cleanedName !== name) name = "Anonim";
    }
    if (!isCensored && typeof text === 'string') text = cleanText(text);
  }
  const wrap = document.getElementById('msgs');
  const t = formatUserTime(new Date());

  let notifyText = typeof text === 'string' ? text : String(text || '');
  if (isCensored) notifyText = "[Yapay Zeka Tarafından Sansürlendi]";

  if (lastChatEntry && lastChatEntry.uid === uid && lastChatEntry.text === text && lastChatEntry.isCensored === isCensored && wrap.contains(lastChatEntry.el)) {
    lastChatEntry.count++;
    if (!lastChatEntry.badgeEl) {
      const badge = document.createElement('span');
      badge.className = 'msg-repeat-badge';
      lastChatEntry.el.querySelector('.t').insertAdjacentElement('afterend', badge);
      lastChatEntry.badgeEl = badge;
    }
    lastChatEntry.badgeEl.textContent = `×${lastChatEntry.count}`;
    lastChatEntry.el.querySelector('.t').textContent = t;
    wrap.scrollTop = wrap.scrollHeight;
  } else {
    const div = document.createElement('div');
    div.className = 'msg';

    let msgHtml = escapeHtml(text);
    if (isCensored) {
      msgHtml = `<span style="color: #f87171; font-style: italic; font-weight: 500; background: rgba(239, 68, 68, 0.1); padding: 2px 6px; border-radius: 4px; border: 1px solid rgba(239, 68, 68, 0.2); display: inline-flex; align-items: center; gap: 4px;"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/><line x1="9" y1="9" x2="15" y2="15"/><line x1="15" y1="9" x2="9" y2="15"/></svg> Sansürlendi</span>`;
    }

    if (isCensored) msgHtml = censoredTextHtml(text);
    div.innerHTML = `<span class="n">${escapeHtml(name)}</span><span class="t">${t}</span><div>${msgHtml}</div>`;
    wrap.appendChild(div);
    wrap.scrollTop = wrap.scrollHeight;
    lastChatEntry = { uid, text, isCensored, el: div, count: 1, badgeEl: null };
  }

  if (uid !== 'self') {
    tsNotify(name, notifyText);
    // Sağ panel (sohbet) kapalıyken okunmamış rozeti
    if (window.TSShell && window.TSShell.onRoomChat) window.TSShell.onRoomChat();
  }
}

function broadcast(msg) {
  if (state.activeLobbyId) {
    msg.lobbyId = state.activeLobbyId;
    
    // Automatically transition lobby status to playing on match start messages.
    // sb-start (Ortak Tarayıcı) HARİÇ: paylaşımlı tarayıcı her an katılınabilir
    // olacak şekilde tasarlandı (host beacon, 7/24 katılım), "maç başladı"
    // kavramı yok — dahil edilirse lobi oluşturulur oluşturulmaz Katıl butonu
    // kayboluyordu (status hemen 'playing' oluyordu).
    if (state.isLobbyHost && (msg.type === 'wt-load' || msg.type === 'uno-state' || msg.type === 'poll_start' || msg.type === 'wheel_ready')) {
      const lob = state.lobbies.find(l => l.id === state.activeLobbyId);
      if (lob && lob.status === 'waiting') {
        lob.status = 'playing';
        setTimeout(() => syncLobbiesList(), 100);
      }
    }
  }
  
  if (!msg._mid) {
    msg._mid = crypto.randomUUID();
  }

  if (mqttClient && mqttClient.connected && state.room) {
    try {
      mqttClient.publish(`teamsync/room/${state.room}/broadcast`, JSON.stringify({
        type: 'room-broadcast',
        id: state.myId,
        payload: msg
      }));
    } catch (e) {
      console.warn('MQTT broadcast failed:', e);
    }
  }

  const msgStr = JSON.stringify(msg);
  state.peers.forEach((peer, id) => {
    if (peer.dc && peer.dc.readyState === 'open') {
      try {
        console.log('📤 DC Broadcast gönderiliyor:', id, msg.type, msg);
        peer.dc.send(msgStr);
      } catch (e) {
        console.warn('Broadcast send error to', id, e);
      }
    } else {
      console.warn('DC not open for peer:', id, 'state:', peer.dc ? peer.dc.readyState : 'null');
    }
  });
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, c => ({ '&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;' }[c]));
}

// DM dosya balonları data: URL olarak saklanır (bkz. sendDMFile). Önizleme
// modalı bir Blob bekliyor; CSP connect-src blob: içermediği için fetch()
// yerine base64'ü elle çözeriz (aynı yaklaşım js/media-collect.js'te de var).
function dataUrlToBlob(dataUrl) {
  const match = /^data:([^,;]*)(;base64)?,([\s\S]*)$/.exec(dataUrl || '');
  if (!match) return null;
  const mime = match[1] || 'application/octet-stream';
  try {
    const raw = match[2] ? atob(match[3]) : decodeURIComponent(match[3]);
    const bytes = Uint8Array.from(raw, c => c.charCodeAt(0));
    return new Blob([bytes], { type: mime });
  } catch (e) {
    return null;
  }
}

function dataUrlByteSize(dataUrl) {
  const comma = (dataUrl || '').indexOf(',');
  if (comma === -1) return 0;
  const data = dataUrl.slice(comma + 1);
  const padding = data.endsWith('==') ? 2 : data.endsWith('=') ? 1 : 0;
  return Math.max(0, Math.round((data.length * 3) / 4) - padding);
}

function formatFileSize(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return '';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function isValidPeerId(value) {
  return typeof value === 'string' && /^[A-Za-z0-9_-]{1,128}$/.test(value);
}

function safeInlineArg(value) {
  return escapeHtml(JSON.stringify(String(value)));
}

function safeDomId(prefix, value) {
  return `${prefix}${String(value).replace(/[^A-Za-z0-9_-]/g, '_').slice(0, 128)}`;
}

// Avatar ÇİZİM çözücüsü (tek giriş noktası, js/profile-media.js): P2P
// tanımlayıcısı (tsm:…) → bu cihazdaki blob: adresi (yoksa getirilir, o sırada
// ''), eski Supabase "avatars" kovası adresi, yerelde duran eski base64 avatar.
// Rastgele uzak adresler kabul edilmez. Saklamak için safeAvatarRef kullanılır.
function safeAvatarUrl(value) {
  if (typeof value !== 'string' || value.length > 2 * 1024 * 1024) return '';
  return window.TSProfileMedia ? window.TSProfileMedia.src(value) : '';
}

// Saklanabilir avatar değeri (state / arkadaş kaydı / oda peer'i): çözülmez.
function safeAvatarRef(value) {
  if (typeof value !== 'string' || value.length > 2 * 1024 * 1024) return '';
  return window.TSProfileMedia ? window.TSProfileMedia.safeRef(value) : '';
}

function safeFileName(value) {
  return String(value || 'dosya').replace(/[\u0000-\u001f\\/:*?"<>|]/g, '_').slice(0, 255) || 'dosya';
}

function safeMediaUrl(value, type) {
  if (typeof value !== 'string' || value.length > 30 * 1024 * 1024) return '';
  if (type === 'image' && /^data:image\/svg\+xml/i.test(value)) return '';
  if (/^blob:/i.test(value)) return value;
  const prefix = type === 'image' ? 'data:image/' : type === 'video' ? 'data:video/' : 'data:';
  if (!value.toLowerCase().startsWith(prefix)) return '';
  if (type === 'file' && /^data:(?:text\/html|text\/javascript|application\/javascript|image\/svg\+xml)/i.test(value)) return '';
  return value;
}

const USER_LANGUAGE_KEY = 'teamsync_language';
const USER_TIME_FORMAT_KEY = 'teamsync_time_format';
const USER_THEME_KEY = 'teamsync_theme';
const USER_SIMPLE_UI_KEY = 'teamsync_simple_ui';
// Hareketli süsler (yanıp sönen ışıklar, açılış animasyonları, üzerine gelince
// kalkan kartlar). İlk açılışta yapay/abartılı görünmesin diye varsayılan KAPALI;
// yalnızca kullanıcı ayarlardan açarsa '1' yazılır.
const USER_MOTION_FX_KEY = 'teamsync_motion_fx';
const USER_QUALITY_KEY = 'teamsync_media_quality';
const USER_MIC_DEVICE_KEY = 'teamsync_mic_device_id';
const USER_NOISE_SUPPRESSION_KEY = 'teamsync_noise_suppression';
const USER_MIC_VOLUME_KEY = 'teamsync_mic_volume';
const USER_SPEAKER_VOLUME_KEY = 'teamsync_speaker_volume';
const USER_STREAM_PREVIEWS_KEY = 'teamsync_stream_previews';
const USER_STREAM_FPS_KEY = 'teamsync_stream_fps';
// v2: eski anahtar varsayılan AÇIK'tı ve Ayarlar'da her Kaydet '1' yazıyordu;
// yankı düzeltmesinin (varsayılan KAPALI) mevcut kullanıcılara da ulaşması için
// yeni anahtar. Kullanıcı bilerek açarsa yeni anahtara '1' yazılır.
const USER_SHARE_SYSTEM_AUDIO_KEY = 'teamsync_share_system_audio_v2';
const USER_SPEAKER_DEVICE_KEY = 'teamsync_speaker_id';

// ---- Ayarlar önizleme durumu ---------------------------------------------
// Ayarlar penceresindeki hiçbir değişiklik anında kaydedilmez: yalnızca canlı
// önizlenir ve Kaydet'e basılınca localStorage'a yazılır (bkz.
// saveUserSettings). Aşağıdaki geçici değerler önizleme sürerken "etkin"
// değer olarak okunur; pencere kaydedilmeden kapatılırsa
// revertUnsavedSettingsPreview() bunları temizleyip kayıtlı değerlere döner.
// null = "bekleyen seçim yok", '' = "sistem varsayılanı seçildi" (ikisi farklı).
const settingsPreview = { micDeviceId: null, speakerDeviceId: null, language: null, timeFormat: null, dirty: false };

function clearSettingsPreview() {
  settingsPreview.micDeviceId = null;
  settingsPreview.speakerDeviceId = null;
  settingsPreview.language = null;
  settingsPreview.timeFormat = null;
  settingsPreview.dirty = false;
}

// Tema ve sade görünüm önizlemesi ayrı bir değişkende tutulmuyor (doğrudan
// DOM'a uygulanıyor), bu yüzden "kaydedilmemiş değişiklik var mı" sorusunun
// tek cevabı bu bayrak.
function markSettingsDirty() {
  settingsPreview.dirty = true;
}

function getActiveMicDeviceId(fallback = '') {
  if (settingsPreview.micDeviceId !== null) return settingsPreview.micDeviceId;
  return localStorage.getItem(USER_MIC_DEVICE_KEY) || fallback || '';
}

function getActiveSpeakerDeviceId() {
  if (settingsPreview.speakerDeviceId !== null) return settingsPreview.speakerDeviceId;
  return localStorage.getItem(USER_SPEAKER_DEVICE_KEY) || '';
}

function getSavedTimeFormat() {
  return localStorage.getItem(USER_TIME_FORMAT_KEY) || 'auto';
}
// A locale is selectable only when its complete, reviewed catalogue is
// available. Do not expose a partly translated locale and silently replace
// the rest of its interface with English: that produces a mixed-language UI
// and misrepresents the level of support.
const SUPPORTED_LANGUAGES = ['tr', 'en', 'de', 'es', 'fr', 'pt-BR', 'ru', 'ar', 'kk', 'tk', 'mn', 'zh-CN', 'ja'];
// Türkçe ve İngilizce her sürümde elle bakımı yapılan, tam çevrilmiş diller.
// Diğerleri topluluk katalog dosyalarından geliyor ve her güncellemede aynı
// özenle gözden geçirilmeyebiliyor — Ayarlar'da bu ikisi ayrı gruplanır.
const DEVELOPED_LANGUAGES = ['tr', 'en'];
const LANGUAGE_META = {
  tr: { flag: '🇹🇷', name: 'Türkçe', native: 'Turkish', locale: 'tr-TR' },
  en: { flag: '🇬🇧', name: 'English', native: 'İngilizce', locale: 'en-GB' },
  de: { flag: '🇩🇪', name: 'Deutsch', native: 'German', locale: 'de-DE' },
  es: { flag: '🇪🇸', name: 'Español', native: 'Spanish', locale: 'es-ES' },
  fr: { flag: '🇫🇷', name: 'Français', native: 'French', locale: 'fr-FR' },
  'pt-BR': { flag: '🇧🇷', name: 'Português (Brasil)', native: 'Brazilian Portuguese', locale: 'pt-BR' },
  ru: { flag: '🇷🇺', name: 'Русский', native: 'Russian', locale: 'ru-RU' },
  ar: { flag: '🇸🇦', name: 'العربية', native: 'Arabic', locale: 'ar' },
  kk: { flag: '🇰🇿', name: 'Қазақша', native: 'Kazakh', locale: 'kk-KZ' },
  tk: { flag: '🇹🇲', name: 'Türkmençe', native: 'Turkmen', locale: 'tk-TM' },
  mn: { flag: '🇲🇳', name: 'Монгол', native: 'Mongolian', locale: 'mn-MN' },
  'zh-CN': { flag: '🇨🇳', name: '简体中文', native: 'Simplified Chinese', locale: 'zh-CN' },
  ja: { flag: '🇯🇵', name: '日本語', native: 'Japanese', locale: 'ja-JP' }
};

const I18N = {
  tr: {
    'common.settings': 'Ayarlar',
    'common.settingsShort': 'Ayar',
    'common.close': 'Kapat',
    'common.save': 'Kaydet',
    'common.back': 'Geri',
    'common.cancel': 'İptal',
    'common.send': 'Gönder',
    'common.sendFile': 'Dosya Gönder',
    'common.join': 'Katıl',
    'common.create': 'Oluştur',
    'common.optional': '(opsiyonel)',
    'common.you': 'sen',
    'common.messagePlaceholder': 'Mesaj yaz...',
    'auth.verifyingDevice': 'Cihaz kimliği doğrulanıyor...',
    'auth.retry': 'Tekrar Dene',
    'auth.serverConfigMissing': 'Sunucu yapılandırması eksik (.env dosyasını kontrol edin).',
    'auth.deviceApiMissing': 'Cihaz kimliği API bulunamadı (preload güncel değil).',
    'auth.creatingAccount': 'Bu cihaz için yeni hesap oluşturuluyor...',
    'auth.emailConfirmationPending': "Sunucu şu anda yeni hesap onayı bekliyor. Lütfen daha sonra tekrar dene.",
    'auth.loginFailed': 'Giriş yapılamadı: ',
    'auth.serverUnreachable': 'Sunucuya ulaşılamıyor. İnternet bağlantınızı kontrol edip birazdan tekrar deneyin.',
    'auth.codeLogin': "Kodla Giriş Yap",
    'auth.codePlaceholder': "Diğer cihazdaki hesap giriş kodunu yapıştır (TS2-…)",
    'auth.codeSubmit': "Giriş Yap",
    'auth.codeInvalid': "Bu kod geçerli değil. Kodu eksiksiz kopyaladığından emin ol.",
    'auth.codeNotFound': "Bu koda ait bir hesap bulunamadı.",
    'auth.noAccountsHint': "Bu cihazda henüz hesap yok. Yeni bir hesap oluştur ya da başka cihazındaki hesaba geçmek için oradaki Ayarlar > Hesap ve Cihaz'dan kopyaladığın giriş kodunu \"Kodla Giriş Yap\" ile yapıştır.",
    'auth.toAccounts': 'Hesaplar / Kodla Giriş',
    'auth.codeStorageFailed': "Kod bu cihaza kaydedilemedi.",
    'auth.accountLimit': "Bu cihazda en fazla 3 hesap olabilir. Yeni hesap eklemek için önce birini sil.",
    'auth.accountCount': "Bu cihazdaki hesaplar: {n}/{max}",
    'settings.account': "Hesap ve Cihaz",
    'settings.accountLead': "Bu cihazın kimliği ve hesabına başka cihazlardan girmek için kullanılan giriş kodu.",
    'settings.deviceId': "Cihaz Kimliği",
    'settings.deviceIdDesc': "Bu bilgisayara özel kimlik. Destek isterken gönderebilirsin; tek başına hesabına giriş sağlamaz.",
    'settings.loginCode': "Hesap Giriş Kodu",
    'settings.loginCodeDesc': "Bu hesaba başka bir cihazdan girmenin tek yolu: diğer cihazda hesap seçme ekranında \"Kodla Giriş Yap\"a yapıştır. Kodu alan herkes hesabına girebilir; yalnızca kendi cihazlarında kullan.",
    'settings.show': "Göster",
    'settings.hide': "Gizle",
    'settings.copy': "Kopyala",
    'settings.copied': "Panoya kopyalandı.",
    'settings.copyFailed': "Kopyalanamadı.",
    'settings.thisDevice': "Bu Cihaz",
    'settings.deviceName': "Cihaz adı",
    'settings.os': "İşletim sistemi",
    'settings.cpu': "İşlemci",
    'settings.cpuCores': "{n} çekirdek",
    'settings.ram': "Bellek",
    'settings.appVersion': "Uygulama sürümü",
    'settings.firstSeen': "İlk kurulum",
    'settings.cloudStatus': "Sunucu kaydı",
    'settings.cloudRegistered': "Sunucuda kayıtlı · son giriş {time}",
    'settings.cloudNotRegistered': "Kayıtlı değil",
    'settings.cloudLegacy': "Kayıtlı değil — eski tip hesap",
    'settings.copyAll': "Tüm cihaz bilgilerini kopyala",
    'settings.accountsOnDevice': "Bu cihazdaki hesaplar",
    'settings.accountKindLocal': "Bu cihazda açıldı",
    'settings.accountKindCode': "Kodla eklendi",
    'settings.accountKindLegacy': "Eski tip · yalnızca bu cihazda",
    'settings.accountActive': "Etkin",
    'settings.legacyCodeDesc': "Bu hesap eski tip: yalnızca bu bilgisayarda saklanıyor, bu yüzden giriş kodu yok. Sunucuya taşırsan adın, KNK kimliğin ve arkadaş listen korunur; sonra başka cihazlarda kodla girebilirsin.",
    'settings.migrateLegacy': "Hesabı Sunucuya Taşı",
    'settings.migrateConfirm': "{name} ({id}) sunucuya taşınacak:\n• Adın, KNK kimliğin, profil ayrıntıların, arkadaş listen ve bekleyen arkadaşlık isteklerin sunucudaki yeni hesabına kopyalanır; böylece hesabı başka cihazlarda giriş koduyla açabilirsin.\n• Profil resimlerin sunucuya yüklenmez: bu cihazda kalır ve arkadaşlarına doğrudan gönderilir.\n• KNK kimliğin aynı kalır, arkadaşlıkların kopmaz.\n• Mesaj geçmişin, grupların ve ayarların sunucuya yüklenmez; bu bilgisayarda kalır.\n• Bu cihazdaki 3 hesap yerinden biri kullanılır ve hemen yeni hesaba geçersin.\n• Eski yerel kayıt silinmez; yedek olarak saklanır ama listede gizlenir.\nDevam edilsin mi?",
    'settings.migrateDone': "Hesap sunucuya taşındı. Giriş kodun hazır.",
    'settings.migrateFailed': "Hesap taşınamadı: ",
    'settings.migrateIdTaken': "Bu KNK kimliği sunucuda zaten bir hesaba ait. Hesap daha önce taşınmış olabilir: o hesabı giriş koduyla açabilirsin.",
    'settings.migrateNotLegacy': "Açık hesap eski tip değil.",
    'settings.migrateAlready': "Bu hesap zaten sunucuya taşınmış. Hesap değiştir ekranından sunucu hesabını açabilirsin.",
    'settings.accountsServer': "Sunucu hesapları",
    'settings.accountsServerCount': "Sunucu hesapları {n}/{max}",
    'settings.accountsLegacyHead': "Yalnızca bu cihazdaki eski hesaplar",
    'settings.copyAccountId': "Kimliği kopyala",
    'settings.pttKey': "Bas-Konuş tuşu",
    'settings.pttKeyHint': "Değiştirmek için tuşa tıkla, sonra yeni tuşa bas. Esc iptal eder.",
    'auth.profileLoadFailed': 'Profil yüklenemedi: ',
    'room.creatingTitle': '{room} Odası Oluşturuluyor',
    'room.joiningTitle': '{room} Odasına Katılıyor',
    'room.creatingDetail': 'Oda ve ses bağlantısı hazırlanıyor…',
    'room.joiningDetail': 'Oda aranıyor ve güvenli bağlantı hazırlanıyor…',
    'menu.join': 'Sunucuya Katıl',
    'menu.joinDesc': 'Bir odaya giriş yap',
    'menu.create': 'Sunucu Oluştur',
    'menu.createDesc': 'Kendi odanı kur',
    'menu.friends': 'Arkadaşlar',
    'menu.noFriends': 'Henüz hiç arkadaşın yok.',
    'menu.switchAccount': 'Hesap Değiştir',
    'menu.changeName': 'Takma Adı Değiştir',
    'menu.copyId': "ID'yi Kopyala",
    'menu.invites': 'Davetler',
    'menu.addFriend': 'Arkadaş Ekle',
    'menu.selectFriend': 'Mesajlaşmaya başlamak için bir arkadaş seç.',
    'menu.friendId': "Arkadaşının ID'si",
    'menu.sendFriendRequest': 'Arkadaşlık İsteği Gönder',
    'menu.serverId': 'Sunucu ID',
    'menu.serverName': 'Sunucu Adı',
    'menu.myServer': 'Benim Sunucum',
    'menu.gameRoom': 'Oyun Odası',
    'menu.noiseSuppression': 'RNNoise Gürültü Engelleme',
    'menu.noiseSuppressionDesc': 'Ücretsiz, açık kaynak RNNoise AI ile arka plan seslerini temizler.',
    'menu.relay': 'Sunucu Bilgisayarınız Olsun (Röle)',
    'menu.relayDesc': 'WebRTC bağlanmıyorsa bunu açın.',
    'menu.familyFriendly': 'Aile Dostu (Yapay Zeka Koruması)',
    'menu.familyFriendlyDesc': 'Küfürleri ve +18 içerikleri yapay zekayla engeller.',
    'menu.gameMode': 'Oyun Modu (Hafif Sürüm)',
    'menu.gameModeDesc': 'RAM/CPU kullanımını azaltır (15 FPS kilit, yavaş tarama). Oyun arkasında önerilir.',
    'menu.audioQuality': 'Ses Kalitesi (Bitrate)',
    'menu.audioQualityDesc': 'Yüksek değer daha net ses ve daha fazla internet kullanımı demektir.',
    'room.users': 'KULLANICILAR',
    'room.voiceTest': 'SES TESTİ',
    'room.chat': 'SOHBET',
    'room.waiting': 'Bağlantı Bekleniyor',
    'room.waitingDesc': 'Aynı oda anahtarını yazan biri bağlanınca burada görünecek.',
    // Sohbet/DM görsel önizleme (lightbox) katmanı
    'viewer.title': 'Görsel Önizleme',
    'viewer.download': 'İndir',
    'viewer.preview': 'Önizle',
    'viewer.copy': 'Panoya Kopyala',
    'viewer.copied': 'Görsel panoya kopyalandı.',
    'viewer.copyFailed': 'Görsel panoya kopyalanamadı.',
    'viewer.zoomIn': 'Yakınlaştır',
    'viewer.zoomOut': 'Uzaklaştır',
    'viewer.rotateLeft': 'Sola Döndür',
    'viewer.rotateRight': 'Sağa Döndür',
    'viewer.prev': 'Önceki Görsel',
    'viewer.next': 'Sonraki Görsel',
    'viewer.fit': 'Sığdır',
    'viewer.actualSize': 'Gerçek Boyut',
    'viewer.toggleSize': 'Gerçek Boyut / Sığdır',
    'share.chooseSource': 'Ekran / Pencere Seç',
    'share.systemAudio': 'Sistem Sesini de Paylaş',
    'toolbar.voice': 'Ses',
    'toolbar.deafen': 'Sağır',
    'toolbar.ptt': 'Bas',
    'toolbar.screen': 'Ekran',
    'toolbar.board': 'Tahta',
    'toolbar.activity': 'Etkinlik',
    'toolbar.record': 'Kayıt',
    'toolbar.volume': 'Düzey',
    'toolbar.founder': 'Kurucu',
    'toolbar.voiceTitle': 'Mikrofon (M)',
    'toolbar.deafenTitle': 'Sağırlaştır (D)',
    'toolbar.screenTitle': 'Ekran Paylaş (S)',
    'toolbar.boardTitle': 'Beyaz Tahta (W)',
    'toolbar.activityTitle': 'Etkinlikler (E)',
    'toolbar.recordTitle': 'Kayıt (R)',
    'toolbar.volumeTitle': 'Ses Seviyesi',
    'toolbar.founderTitle': 'Kurucu Ayarları',
    'settings.personal': 'Kişisel Ayarlar',
    'settings.userSettings': 'KULLANICI AYARLARI',
    'settings.appSettings': 'UYGULAMA AYARLARI',
    'settings.general': 'Genel',
    'settings.generalLead': "SkyBuddi'nin görünümünü ve performansını yönet.",
    'settings.simpleUi': 'Sade görünüm',
    'settings.simpleUiDesc': 'Gradyanları, renk karışımlarını ve parlama efektlerini kaldırarak yalnızca seçili renk paletini kullanır.',
    'settings.motionFx': "Animasyonlar ve ışık efektleri",
    'settings.motionFxDesc': "Yanıp sönen ışıkları, açılış animasyonlarını ve üzerine gelince hareket eden kartları açar. Konuşma göstergesi, yükleniyor simgeleri ve oyunlar bu ayardan etkilenmez.",
    'login.yourName': "Adın",
    'login.next': "İleri",
    'login.backToAccounts': "Hesap Seçimine Dön",
    'settings.appearance': 'GÖRÜNÜM',
    'settings.backgroundTheme': 'Arka plan teması',
    'settings.backgroundThemeDesc': 'Kendine en rahat gelen görünümü seç. Tercihin yalnızca bu cihazda saklanır.',
    'settings.personalPreference': 'Kişisel tercih',
    'settings.themeAurora': 'Mevcut Mor',
    'settings.themeAuroraDesc': 'Canlı ve yumuşak',
    'settings.themeBlack': 'Gece Siyahı',
    'settings.themeBlackDesc': 'Saf ve dikkat dağıtmayan',
    'settings.themeNavy': 'Derin Lacivert',
    'settings.themeNavyDesc': 'Sakin ve odaklı',
    'settings.themeWhite': 'Temiz Beyaz',
    'settings.themeWhiteDesc': 'Aydınlık ve ferah',
    'settings.themeViolet': 'Mor & Beyaz',
    'settings.themeVioletDesc': 'Açık zemin, canlı mor',
    'settings.themeCustom': 'Kendi Teman',
    'settings.themeCustomDesc': 'Renkleri sen seç',
    'settings.themeCustomBg': 'Arka plan rengi',
    'settings.themeCustomAccent': 'Vurgu rengi',
    'settings.themeCustomButton': 'Buton rengi',
    'settings.themeCustomPresets': 'Hazır presetler:',
    'settings.themeSavedPalettes': 'Kaydedilmiş paletlerim:',
    'settings.themeSavePalette': 'Paleti kaydet',
    'settings.themePaletteName': 'Palet adı',
    'settings.themePaletteSaved': 'kaydedildi',
    'settings.themePaletteFallback': 'Palet',
    'settings.themeFavorite': 'Favorilere ekle',
    'settings.themeUnfavorite': 'Favorilerden çıkar',
    'settings.themeDeletePalette': 'Paleti sil',
    'settings.themeUsePalette': 'renk paletini kullan',
    'settings.themeHint': 'Seçimini önizleyebilir, Kaydet ile kalıcı hale getirebilirsin.',
    'settings.voice': 'Ses',
    'settings.voiceLead': 'Mikrofon ve hoparlör cihazlarını, ses seviyelerini ve konuşma biçimini ayarla.',
    'settings.microphone': 'Mikrofon',
    'settings.speaker': 'Konuşmacı',
    'settings.defaultMicrophone': 'Windows Varsayılanı',
    'settings.defaultSpeaker': 'Windows Varsayılanı',
    'settings.micVolume': 'Mikrofon Ses Seviyesi',
    'settings.speakerVolume': 'Hoparlör Ses Seviyesi',
    'settings.micTest': 'Mikrofon Testi',
    'settings.stopMicTest': 'Testi Durdur',
    'settings.micMeter': 'Canlı mikrofon ses seviyesi',
    'settings.micTestHelp': 'Test sırasında konuş; çubuklar mikrofonundan gelen gerçek ses seviyesini gösterir.',
    'settings.micPermissionError': 'Mikrofon testi başlatılamadı. Mikrofon iznini ve aygıtı kontrol et.',
    'settings.broadcast': 'Yayın',
    'settings.broadcastLead': 'Ekran paylaşımının önizleme ve kalite davranışını ayarla.',
    'settings.showPreviews': 'Yayın Ön İzlemelerini göster',
    'settings.showPreviewsDesc': 'Paylaşacağın ekranı seçerken pencere önizlemelerini gösterir.',
    'settings.advancedBroadcast': 'Gelişmiş Yayın Ayarlarını Göster',
    'settings.advancedBroadcastDesc': 'Yayın kalitesi, kare hızı ve sistem sesi',
    'settings.frameRate': 'Yayın Kare Hızı',
    'settings.shareSystemAudio': 'Sistem sesini varsayılan olarak paylaş',
    'settings.shareSystemAudioDesc': 'Ekran paylaşım penceresi açıldığında sistem sesi seçeneğini açık getirir.',
    'settings.previewHidden': 'Önizleme gizli',
    'settings.deviceChanged': 'Ses cihazı değiştirildi.',
    'settings.connections': 'Bağlantılar',
    'settings.networkLead': 'Kısıtlı ağlarda bağlantı kurmak için özel TURN sunucusu kullan.',
    'settings.mediaLibrary': 'GIF ve Medya',
    'settings.mediaLibraryLead': 'Sık kullandığın GIF, fotoğraf ve kısa videoları bu cihazda sakla.',
    'settings.addMedia': 'Medya Ekle',
    'settings.dropMedia': 'GIF, fotoğraf veya videonu buraya bırak',
    'settings.dropMediaDesc': 'Dosya seçmek için tıklayabilirsin · Dosya başına en fazla 20 MB',
    'settings.mediaLocalTitle': 'Yalnızca bu bilgisayarda',
    'settings.mediaLocalDesc': 'Kütüphanendeki GIF, fotoğraf ve videolar yerel olarak saklanır; buluta yüklenmez.',
    'settings.savedMedia': 'kayıtlı medya',
    'settings.mediaAll': 'Tümü',
    'settings.mediaImages': 'Fotoğraflar',
    'settings.mediaVideos': 'Videolar',
    'settings.mediaEmpty': 'Kütüphanen henüz boş',
    'settings.mediaEmptyDesc': 'Eklediğin GIF ve görseller ataç menüsündeki “Kendi medyanı kullan” bölümünde görünecek.',
    'mediaPicker.title': 'Kendi medyanı kullan',
    'mediaPicker.lead': 'Kaydettiğin bir GIF, fotoğraf veya videoyu seçip gönder.',
    'mediaPicker.search': 'Ad veya #etiket ara...',
    'mediaPicker.empty': 'Gönderebileceğin kayıtlı medya yok',
    'mediaPicker.emptyDesc': 'Ayarlar → GIF ve Medya bölümünden kütüphanene içerik ekleyebilirsin.',
    'mediaPicker.openSettings': 'Medya Ayarlarını Aç',
    'mediaPicker.sendHint': 'Göndermek için bir medyaya tıkla',
    'mediaPicker.sent': 'Kayıtlı medya gönderildi.',
    'attach.title': 'Ne göndermek istiyorsun?',
    'attach.limit': 'En fazla 20 MB',
    'attach.external': 'Dışarıdan dosya seç',
    'attach.externalDesc': 'Fotoğraf, GIF, video veya dosya ekle',
    'attach.library': 'Kendi medyanı kullan',
    'attach.libraryDesc': 'Ayarlarda kaydettiğin GIF ve fotoğraflardan seç',
    'attach.selectFriend': 'Önce mesaj göndereceğin bir arkadaş seç.',
    'mediaLibrary.deleteTitle': 'Medyayı sil',
    'mediaLibrary.deleteConfirm': 'Bu medya kütüphanenden kalıcı olarak silinsin mi?',
    'mediaLibrary.deleted': 'Medya kütüphaneden silindi.',
    'mediaLibrary.delete': 'Sil',
    'mediaLibrary.added': 'Medya bu bilgisayardaki kütüphanene eklendi.',
    'mediaLibrary.duplicate': 'Bu medya zaten kütüphanende.',
    'mediaLibrary.tooLarge': 'Dosya 20 MB sınırını aşıyor.',
    'mediaLibrary.unsupported': 'Bu dosya fotoğraf, GIF veya desteklenen bir video değil.',
    'mediaLibrary.emptyFile': 'Dosya boş veya okunamıyor.',
    'mediaLibrary.storageError': 'Dosya bu bilgisayara kaydedilemedi. Boş disk alanını kontrol et.',
    'mediaLibrary.edit': 'İsim ve etiketleri düzenle',
    'mediaLibrary.send': 'Gönder',
    'mediaDetail.titleNew': 'Medyanı adlandır',
    'mediaDetail.titleEdit': 'İsim ve etiketleri düzenle',
    'mediaDetail.lead': 'Bir ad ve #etiket ver; kütüphanende saniyede bulursun.',
    'mediaDetail.nameLabel': 'Ad',
    'mediaDetail.namePlaceholder': 'Örn: dans eden kedi',
    'mediaDetail.tagsLabel': 'Etiketler',
    'mediaDetail.tagsPlaceholder': '#kedi #komik',
    'mediaDetail.tagsHint': 'Enter veya boşluk ile ekle · en fazla 8 etiket',
    'mediaDetail.suggested': 'Sık kullandıkların',
    'mediaDetail.skip': 'Atla',
    'mediaDetail.saveNext': 'Kaydet ve devam',
    'mediaDetail.saved': 'Medya bilgileri güncellendi.',
    'mediaDetail.tagLimit': 'En fazla 8 etiket ekleyebilirsin.',
    'mediaDetail.removeTag': 'Etiketi kaldır',
    'dm.fileTooLarge': 'DM üzerinden en fazla 20 MB dosya gönderebilirsin.',
    'dm.notConnected': 'Dosya göndermek için çevrimiçi bir arkadaş seç.',
    'settings.languageTime': 'Dil ve Zaman',
    'settings.languageLead': 'Arayüz dilini ve mesaj saatlerinin gösterimini seç.',
    'settings.hwaccel': 'Donanım Hızlandırma',
    'settings.hwaccelDesc': 'Daha akıcı arayüz ve efektler için GPU kullanır. Değişiklik yeniden başlatınca uygulanır.',
    'settings.ptt': 'Bas-Konuş',
    'settings.pttDesc': 'Yalnızca {key} tuşuna basılıyken ses iletir.',
    'settings.quality': 'Ekran Kalitesi',
    'settings.qualityHigh': 'Yüksek (1080p)',
    'settings.qualityMedium': 'Orta (720p)',
    'settings.qualityLow': 'Düşük (480p)',
    'settings.turnUrl': 'TURN URL / Credentials API',
    'settings.username': 'Kullanıcı Adı',
    'settings.password': 'Şifre',
    'settings.turnHelp': 'Bir kişinin TURN bilgisi girmesi yeterlidir; odadaki diğer katılımcılarla otomatik paylaşılır.',
    'settings.chooseLanguage': 'Bir dil seç',
    'settings.languageDevelopedGroup': 'Geliştirilen diller',
    'settings.languageOtherGroup': 'Güncelleme almayan diller — hata olabilir',
    'settings.timeFormat': 'Zaman formatı',
    'settings.timeAuto': 'Otomatik',
    'settings.time12': '12 saatlik',
    'settings.time24': '24 saatlik',
    'settings.preview': 'Önizleme',
    'settings.savedLocally': 'Tercihler bu cihazda saklanır.',
    'settings.saved': 'Ayarlar kaydedildi!',
    'settings.hwSaved': 'Donanım hızlandırma tercihi kaydedildi. Yeniden başlatınca etkin olacak.'
  },
  en: {
    'common.settings': 'Settings',
    'common.settingsShort': 'Settings',
    'common.close': 'Close',
    'common.save': 'Save Changes',
    'common.back': 'Back',
    'common.cancel': 'Cancel',
    'common.send': 'Send',
    'common.sendFile': 'Send File',
    'common.join': 'Join',
    'common.create': 'Create',
    'common.optional': '(optional)',
    'common.you': 'you',
    'common.messagePlaceholder': 'Write a message...',
    'auth.verifyingDevice': 'Verifying device identity...',
    'auth.retry': 'Retry',
    'auth.serverConfigMissing': 'Server configuration is missing (check the .env file).',
    'auth.deviceApiMissing': 'Device identity API not found (preload is outdated).',
    'auth.creatingAccount': 'Creating a new account for this device...',
    'auth.emailConfirmationPending': "The server is waiting to confirm new accounts right now. Please try again later.",
    'auth.loginFailed': 'Login failed: ',
    'auth.serverUnreachable': "Can't reach the server. Check your internet connection and try again in a moment.",
    'auth.codeLogin': "Sign in with code",
    'auth.codePlaceholder': "Paste the account sign-in code from your other device (TS2-…)",
    'auth.codeSubmit': "Sign in",
    'auth.codeInvalid': "This code isn't valid. Make sure you copied all of it.",
    'auth.codeNotFound': "No account was found for this code.",
    'auth.noAccountsHint': "There are no accounts on this device yet. Create a new account, or to use your account from another device, paste the login code from Settings > Account & Device there using \"Log in with code\".",
    'auth.toAccounts': 'Accounts / Log in with code',
    'auth.codeStorageFailed': "The code couldn't be saved on this device.",
    'auth.accountLimit': "A device can have at most 3 accounts. Remove one before adding another.",
    'auth.accountCount': "Accounts on this device: {n}/{max}",
    'settings.account': "Account & Device",
    'settings.accountLead': "This device's ID and the sign-in code that opens your account on other devices.",
    'settings.deviceId': "Device ID",
    'settings.deviceIdDesc': "An ID unique to this computer. You can share it when asking for support; it can't be used to sign in.",
    'settings.loginCode': "Account sign-in code",
    'settings.loginCodeDesc': "The only way to open this account on another device: paste it under \"Sign in with code\" on that device's account screen. Anyone with the code can sign in as you, so use it only on your own devices.",
    'settings.show': "Show",
    'settings.hide': "Hide",
    'settings.copy': "Copy",
    'settings.copied': "Copied to the clipboard.",
    'settings.copyFailed': "Couldn't copy.",
    'settings.thisDevice': "This device",
    'settings.deviceName': "Device name",
    'settings.os': "Operating system",
    'settings.cpu': "Processor",
    'settings.cpuCores': "{n} cores",
    'settings.ram': "Memory",
    'settings.appVersion': "App version",
    'settings.firstSeen': "First installed",
    'settings.cloudStatus': "Server record",
    'settings.cloudRegistered': "Registered on the server · last sign-in {time}",
    'settings.cloudNotRegistered': "Not registered",
    'settings.cloudLegacy': "Not registered — legacy account",
    'settings.copyAll': "Copy all device info",
    'settings.accountsOnDevice': "Accounts on this device",
    'settings.accountKindLocal': "Created on this device",
    'settings.accountKindCode': "Added with code",
    'settings.accountKindLegacy': "Legacy · this device only",
    'settings.accountActive': "Active",
    'settings.legacyCodeDesc': "This is a legacy account: it is stored only on this computer, so it has no sign-in code. Move it to the server to keep your name, KNK ID and friends list, then sign in on other devices with a code.",
    'settings.migrateLegacy': "Move account to server",
    'settings.migrateConfirm': "{name} ({id}) will be moved to the server:\n• Your name, KNK ID, profile details, friends list and pending friend requests are copied to your new server account, so you can open it on other devices with the sign-in code.\n• Your profile pictures are not uploaded to the server: they stay on this device and are sent directly to your friends.\n• Your KNK ID stays the same, so you keep your friends.\n• Your message history, groups and settings are not uploaded; they stay on this computer.\n• One of the 3 account slots on this device is used and you switch to the new account right away.\n• The old local entry is not deleted; it is kept as a backup but hidden from the list.\nContinue?",
    'settings.migrateDone': "Account moved to the server. Your sign-in code is ready.",
    'settings.migrateFailed': "Couldn't move the account: ",
    'settings.migrateIdTaken': "This KNK ID already belongs to an account on the server. It may have been moved before: open that account with its sign-in code.",
    'settings.migrateNotLegacy': "The open account is not a legacy account.",
    'settings.migrateAlready': "This account has already been moved to the server. Open the server account from the account switcher.",
    'settings.accountsServer': "Server accounts",
    'settings.accountsServerCount': "Server accounts {n}/{max}",
    'settings.accountsLegacyHead': "Legacy accounts on this device only",
    'settings.copyAccountId': "Copy ID",
    'settings.pttKey': "Push to Talk key",
    'settings.pttKeyHint': "Click the key, then press a new one. Esc cancels.",
    'auth.profileLoadFailed': 'Failed to load profile: ',
    'room.creatingTitle': '{room} — Creating Room',
    'room.joiningTitle': '{room} — Joining Room',
    'room.creatingDetail': 'Setting up room and voice connection…',
    'room.joiningDetail': 'Searching for the room and preparing a secure connection…',
    'menu.join': 'Join a Server',
    'menu.joinDesc': 'Enter an existing room',
    'menu.create': 'Create a Server',
    'menu.createDesc': 'Start your own room',
    'menu.friends': 'Friends',
    'menu.noFriends': 'You do not have any friends yet.',
    'menu.switchAccount': 'Switch Account',
    'menu.changeName': 'Change Nickname',
    'menu.copyId': 'Copy ID',
    'menu.invites': 'Invites',
    'menu.addFriend': 'Add Friend',
    'menu.selectFriend': 'Select a friend to start messaging.',
    'menu.friendId': "Your friend's ID",
    'menu.sendFriendRequest': 'Send Friend Request',
    'menu.serverId': 'Server ID',
    'menu.serverName': 'Server Name',
    'menu.myServer': 'My Server',
    'menu.gameRoom': 'Game Room',
    'menu.noiseSuppression': 'RNNoise Noise Suppression',
    'menu.noiseSuppressionDesc': 'Removes background noise with free, open-source RNNoise AI.',
    'menu.relay': 'Use Your Computer as Relay',
    'menu.relayDesc': 'Enable this when WebRTC cannot connect.',
    'menu.familyFriendly': 'Family Friendly (AI Protection)',
    'menu.familyFriendlyDesc': 'Uses AI to block profanity and adult content.',
    'menu.gameMode': 'Game Mode (Lightweight)',
    'menu.gameModeDesc': 'Reduces RAM/CPU use (15 FPS cap and slower scans). Recommended behind games.',
    'menu.audioQuality': 'Audio Quality (Bitrate)',
    'menu.audioQualityDesc': 'Higher values provide clearer audio and use more bandwidth.',
    'room.users': 'USERS',
    'room.voiceTest': 'VOICE TEST',
    'room.chat': 'CHAT',
    'room.waiting': 'Waiting for Connection',
    'room.waitingDesc': 'Anyone entering the same room key will appear here.',
    // Chat/DM image preview (lightbox) layer
    'viewer.title': 'Image Preview',
    'viewer.download': 'Download',
    'viewer.preview': 'Preview',
    'viewer.copy': 'Copy to Clipboard',
    'viewer.copied': 'Image copied to the clipboard.',
    'viewer.copyFailed': 'The image could not be copied.',
    'viewer.zoomIn': 'Zoom In',
    'viewer.zoomOut': 'Zoom Out',
    'viewer.rotateLeft': 'Rotate Left',
    'viewer.rotateRight': 'Rotate Right',
    'viewer.prev': 'Previous Image',
    'viewer.next': 'Next Image',
    'viewer.fit': 'Fit',
    'viewer.actualSize': 'Actual Size',
    'viewer.toggleSize': 'Actual Size / Fit',
    'share.chooseSource': 'Choose a Screen / Window',
    'share.systemAudio': 'Share System Audio',
    'toolbar.voice': 'Voice',
    'toolbar.deafen': 'Deafen',
    'toolbar.ptt': 'Talk',
    'toolbar.screen': 'Screen',
    'toolbar.board': 'Board',
    'toolbar.activity': 'Activity',
    'toolbar.record': 'Record',
    'toolbar.volume': 'Volume',
    'toolbar.founder': 'Owner',
    'toolbar.voiceTitle': 'Microphone (M)',
    'toolbar.deafenTitle': 'Deafen (D)',
    'toolbar.screenTitle': 'Share Screen (S)',
    'toolbar.boardTitle': 'Whiteboard (W)',
    'toolbar.activityTitle': 'Activities (E)',
    'toolbar.recordTitle': 'Record (R)',
    'toolbar.volumeTitle': 'Volume Level',
    'toolbar.founderTitle': 'Owner Settings',
    'settings.personal': 'Personal Settings',
    'settings.userSettings': 'USER SETTINGS',
    'settings.appSettings': 'APP SETTINGS',
    'settings.general': 'General',
    'settings.generalLead': 'Manage the appearance and performance of SkyBuddi.',
    'settings.simpleUi': 'Simple appearance',
    'settings.simpleUiDesc': 'Uses only the selected color palette by removing gradients, mixed colors, and glow effects.',
    'settings.motionFx': "Animations and light effects",
    'settings.motionFxDesc': "Turns on blinking lights, opening animations and cards that move on hover. The speaking indicator, loading icons and games are not affected.",
    'login.yourName': "Your name",
    'login.next': "Next",
    'login.backToAccounts': "Back to account selection",
    'settings.appearance': 'APPEARANCE',
    'settings.backgroundTheme': 'Background theme',
    'settings.backgroundThemeDesc': 'Choose the look that feels most comfortable. Your preference is stored only on this device.',
    'settings.personalPreference': 'Personal preference',
    'settings.themeAurora': 'Current Purple',
    'settings.themeAuroraDesc': 'Vibrant and soft',
    'settings.themeBlack': 'Midnight Black',
    'settings.themeBlackDesc': 'Pure and distraction-free',
    'settings.themeNavy': 'Deep Navy',
    'settings.themeNavyDesc': 'Calm and focused',
    'settings.themeWhite': 'Clean White',
    'settings.themeWhiteDesc': 'Bright and airy',
    'settings.themeViolet': 'Violet & White',
    'settings.themeVioletDesc': 'Light background, vivid violet',
    'settings.themeCustom': 'Custom Theme',
    'settings.themeCustomDesc': 'Pick your own colors',
    'settings.themeCustomBg': 'Background color',
    'settings.themeCustomAccent': 'Accent color',
    'settings.themeCustomButton': 'Button color',
    'settings.themeCustomPresets': 'Ready-made presets:',
    'settings.themeSavedPalettes': 'My saved palettes:',
    'settings.themeSavePalette': 'Save palette',
    'settings.themePaletteName': 'Palette name',
    'settings.themePaletteSaved': 'saved',
    'settings.themePaletteFallback': 'Palette',
    'settings.themeFavorite': 'Add to favorites',
    'settings.themeUnfavorite': 'Remove from favorites',
    'settings.themeDeletePalette': 'Delete palette',
    'settings.themeUsePalette': 'color palette, apply',
    'settings.themeHint': 'Preview your choice, then select Save to keep it.',
    'settings.voice': 'Voice',
    'settings.voiceLead': 'Choose microphone and speaker devices, volume levels, and voice behavior.',
    'settings.microphone': 'Microphone',
    'settings.speaker': 'Speaker',
    'settings.defaultMicrophone': 'Windows Default',
    'settings.defaultSpeaker': 'Windows Default',
    'settings.micVolume': 'Microphone Volume',
    'settings.speakerVolume': 'Speaker Volume',
    'settings.micTest': 'Mic Test',
    'settings.stopMicTest': 'Stop Test',
    'settings.micMeter': 'Live microphone level',
    'settings.micTestHelp': 'Speak during the test; the bars show the real level coming from your microphone.',
    'settings.micPermissionError': 'The microphone test could not start. Check microphone permission and your device.',
    'settings.broadcast': 'Broadcast',
    'settings.broadcastLead': 'Configure screen-share preview and quality behavior.',
    'settings.showPreviews': 'Show Broadcast Previews',
    'settings.showPreviewsDesc': 'Shows window previews while choosing the screen you want to share.',
    'settings.advancedBroadcast': 'Show Advanced Broadcast Settings',
    'settings.advancedBroadcastDesc': 'Broadcast quality, frame rate, and system audio',
    'settings.frameRate': 'Broadcast Frame Rate',
    'settings.shareSystemAudio': 'Share system audio by default',
    'settings.shareSystemAudioDesc': 'Opens the system-audio option enabled in the screen-share picker.',
    'settings.previewHidden': 'Preview hidden',
    'settings.deviceChanged': 'Audio device changed.',
    'settings.connections': 'Connections',
    'settings.networkLead': 'Use a custom TURN server to connect through restricted networks.',
    'settings.mediaLibrary': 'GIF & Media',
    'settings.mediaLibraryLead': 'Keep your favorite GIFs, photos, and short videos on this device.',
    'settings.addMedia': 'Add Media',
    'settings.dropMedia': 'Drop a GIF, photo, or video here',
    'settings.dropMediaDesc': 'Click to choose files · Up to 20 MB per file',
    'settings.mediaLocalTitle': 'Only on this computer',
    'settings.mediaLocalDesc': 'GIFs, photos, and videos in your library stay local and are not uploaded to the cloud.',
    'settings.savedMedia': 'saved items',
    'settings.mediaAll': 'All',
    'settings.mediaImages': 'Photos',
    'settings.mediaVideos': 'Videos',
    'settings.mediaEmpty': 'Your library is empty',
    'settings.mediaEmptyDesc': 'GIFs and photos you add will appear under “Use your media” in the attachment menu.',
    'mediaPicker.title': 'Use your media',
    'mediaPicker.lead': 'Choose and send a GIF, photo, or video you have saved.',
    'mediaPicker.search': 'Search by name or #tag...',
    'mediaPicker.empty': 'No saved media is ready to send',
    'mediaPicker.emptyDesc': 'Add content from Settings → GIF & Media.',
    'mediaPicker.openSettings': 'Open Media Settings',
    'mediaPicker.sendHint': 'Click an item to send it',
    'mediaPicker.sent': 'Saved media sent.',
    'attach.title': 'What would you like to send?',
    'attach.limit': 'Up to 20 MB',
    'attach.external': 'Choose an external file',
    'attach.externalDesc': 'Add a photo, GIF, video, or file',
    'attach.library': 'Use your media',
    'attach.libraryDesc': 'Choose from GIFs and photos saved in Settings',
    'attach.selectFriend': 'Select a friend before sending a message.',
    'mediaLibrary.deleteTitle': 'Delete media',
    'mediaLibrary.deleteConfirm': 'Permanently remove this item from your media library?',
    'mediaLibrary.deleted': 'Media removed from your library.',
    'mediaLibrary.delete': 'Delete',
    'mediaLibrary.added': 'Media added to this computer’s library.',
    'mediaLibrary.duplicate': 'This media is already in your library.',
    'mediaLibrary.tooLarge': 'The file exceeds the 20 MB limit.',
    'mediaLibrary.unsupported': 'This file is not a photo, GIF, or supported video.',
    'mediaLibrary.emptyFile': 'The file is empty or unreadable.',
    'mediaLibrary.storageError': 'The file could not be saved on this computer. Check free disk space.',
    'mediaLibrary.edit': 'Edit name and tags',
    'mediaLibrary.send': 'Send',
    'mediaDetail.titleNew': 'Name your media',
    'mediaDetail.titleEdit': 'Edit name and tags',
    'mediaDetail.lead': 'Give it a name and #tags so you can find it instantly.',
    'mediaDetail.nameLabel': 'Name',
    'mediaDetail.namePlaceholder': 'e.g. dancing cat',
    'mediaDetail.tagsLabel': 'Tags',
    'mediaDetail.tagsPlaceholder': '#cat #funny',
    'mediaDetail.tagsHint': 'Press Enter or space to add · up to 8 tags',
    'mediaDetail.suggested': 'Frequently used',
    'mediaDetail.skip': 'Skip',
    'mediaDetail.saveNext': 'Save and continue',
    'mediaDetail.saved': 'Media details updated.',
    'mediaDetail.tagLimit': 'You can add up to 8 tags.',
    'mediaDetail.removeTag': 'Remove tag',
    'dm.fileTooLarge': 'You can send files up to 20 MB in direct messages.',
    'dm.notConnected': 'Select an online friend before sending a file.',
    'settings.languageTime': 'Language & Time',
    'settings.languageLead': 'Choose the interface language and message time display.',
    'settings.hwaccel': 'Hardware Acceleration',
    'settings.hwaccelDesc': 'Uses the GPU for smoother visuals and effects. Applied after restarting the app.',
    'settings.ptt': 'Push to Talk',
    'settings.pttDesc': 'Transmits your voice only while {key} is held.',
    'settings.quality': 'Screen Quality',
    'settings.qualityHigh': 'High (1080p)',
    'settings.qualityMedium': 'Medium (720p)',
    'settings.qualityLow': 'Low (480p)',
    'settings.turnUrl': 'TURN URL / Credentials API',
    'settings.username': 'Username',
    'settings.password': 'Password',
    'settings.turnHelp': 'Only one person needs to enter TURN details; they are shared automatically with the room.',
    'settings.chooseLanguage': 'Choose a language',
    'settings.languageDevelopedGroup': 'Developed languages',
    'settings.languageOtherGroup': "Languages that don't receive updates — may have errors",
    'settings.timeFormat': 'Time format',
    'settings.timeAuto': 'Automatic',
    'settings.time12': '12-hour',
    'settings.time24': '24-hour',
    'settings.preview': 'Preview',
    'settings.savedLocally': 'Preferences are stored on this device.',
    'settings.saved': 'Settings saved!',
    'settings.hwSaved': 'Hardware acceleration preference saved. It will apply after restart.'
  }
};

// Eski ekranların tamamını tek seferde yeniden yazmadan dil değişimine dahil
// etmek için yalnızca sabit arayüz metinlerinde çalışan uyumluluk sözlüğü.
// Sohbet, arkadaş listesi ve kullanıcı adları özellikle kapsam dışıdır.
Object.assign(I18N.tr, {
  'app.subtitle': "P2P • Sunucusuz • Aynı Wi-Fi'da otomatik bulur, internetten bağlanılabilir",
  'network.connected': 'İnternet üzerinden bağlantı aktif',
  'network.yourIp': 'Senin IP',
  'network.discoveryHint': 'aynı ağdaki arkadaşın otomatik bulur',
  'invites.title': 'Gelen Arkadaşlık Davetleri',
  'invites.lead': 'Sana gelen arkadaşlık istekleri burada görünür.',
  'invites.empty': 'Bekleyen davet yok.',
  'alert.validId': 'Geçerli bir ID girin.',
  'alert.alreadyFriend': 'Bu kişi zaten arkadaşın!',
  'alert.error': 'Hata',
  'alert.serverIdRequired': 'Lütfen bir Sunucu ID girin!'
});
Object.assign(I18N.en, {
  'app.subtitle': 'P2P • Serverless • Finds people automatically on the same Wi-Fi and can connect over the internet',
  'network.connected': 'Internet connection is active',
  'network.yourIp': 'Your IP',
  'network.discoveryHint': 'friends on the same network find you automatically',
  'invites.title': 'Incoming Friend Requests',
  'invites.lead': 'Friend requests you receive appear here.',
  'invites.empty': 'No pending invitations.',
  'alert.validId': 'Enter a valid ID.',
  'alert.alreadyFriend': 'This person is already your friend!',
  'alert.error': 'Error',
  'alert.serverIdRequired': 'Enter a Server ID!'
});

// Ayarlar → Kısayollar paneli ve merkezi bastırma kapısının metinleri.
Object.assign(I18N.tr, {
  'settings.dnsProvider': 'Şifreli DNS (DoH)',
  'settings.dnsCloudflare': 'Cloudflare — 1.1.1.1 (önerilen)',
  'settings.dnsQuad9': 'Quad9 — 9.9.9.9 (zararlı site engelli)',
  'settings.dnsGoogle': 'Google — 8.8.8.8',
  'settings.dnsSystem': 'Sistem DNS\'i (kapalı)',
  'settings.dnsDescCloudflare': 'Sorguların Cloudflare\'e şifreli gider. Kayıt tutmama politikası bağımsız denetimden geçmiş. Çoğu kullanıcı için en dengeli seçim.',
  'settings.dnsDescQuad9': 'İsviçre merkezli, kâr amacı gütmeyen vakıf. Kayıt tutmaz ve bilinen zararlı/oltalama alan adlarını ayrıca engeller. Biraz daha yavaş olabilir.',
  'settings.dnsDescGoogle': 'En yüksek erişilebilirlik ve hız; kısıtlı ağlarda genelde ayakta kalır. Karşılığında çözdüğün alan adlarını Google görür.',
  'settings.dnsDescSystem': 'İşletim sisteminin (veya VPN\'inin) DNS\'i kullanılır. Cloudflare WARP gibi araçlar açıkken bağlantı kurulamama ve uzun bekleme sorunları yaşayabilirsin.',
  'toast.dnsApplied': 'DNS ayarı uygulandı.',
  'settings.dnsHelp': 'VPN, WARP veya kısıtlı bir ağ kullanıyorsan bu ayar bağlantı kurulamama ve uzun bekleme sorunlarını çözer. Değişiklik anında geçerli olur, yeniden başlatma gerekmez.',
  'settings.shortcuts': 'Kısayollar',
  'settings.shortcutsLead': 'Klavye kısayollarını aç, kapat veya yeniden ata.',
  'settings.shortcutsMaster': 'Kısayolları Etkinleştir',
  'settings.shortcutsMasterDesc': 'Kapatıldığında uygulamanın tüm klavye kısayolları devre dışı kalır.',
  'settings.shortcutsListTitle': 'Kısayol listesi',
  'settings.shortcutsResetAll': 'Tümünü varsayılana döndür',
  'settings.shortcutRebind': 'Değiştirmek için tıkla',
  'settings.shortcutListening': 'Tuşa basın…',
  'settings.shortcutReset': 'Varsayılana döndür',
  'settings.shortcutConflict': 'Bu tuş başka bir kısayolda kullanılıyor',
  'settings.shortcutUpdated': 'Kısayol güncellendi.',
  'settings.shortcutUnassigned': 'Atanmadı',
  'settings.shortcutsSafetyTitle': 'Her zaman açık güvenlik kısayolları',
  'settings.shortcutsSafetyDesc': 'Bu kısayollar kapatılamaz ve hiçbir durumda bastırılmaz.',
  'settings.shortcutsKillSwitch': 'Ctrl+X ×2 — uzaktan denetimi anında kes',
  'settings.shortcutsEscape': 'Esc — denetimden ve odak modundan çık',
  'settings.shortcutsPaused': 'Kısayollar duraklatıldı',
  'settings.shortcutsPausedDesc': 'Denetim, etkinlik ve yazı yazarken kısayollar otomatik olarak duraklatılır.',
  'settings.shortcutsPttNote': 'Aç/kapat: Ses sekmesi',
  'settings.shortcutsAllOn': 'Kısayollar açıldı.',
  'settings.shortcutsAllOff': 'Kısayollar kapatıldı.',
  'shortcut.mic': 'Mikrofonu aç/kapat',
  'shortcut.micDesc': 'Kendi mikrofonunu susturur veya açar.',
  'shortcut.deafen': 'Sağırlaştır',
  'shortcut.deafenDesc': 'Tüm sesleri kapatır ve mikrofonunu susturur.',
  'shortcut.camera': 'Kamera',
  'shortcut.cameraDesc': 'Kamerayı açar veya kapatır.',
  'shortcut.share': 'Ekran paylaşımı',
  'shortcut.shareDesc': 'Ekran paylaşımını başlatır veya durdurur.',
  'shortcut.record': 'Kayıt',
  'shortcut.recordDesc': 'Oturum kaydını başlatır veya durdurur.',
  'shortcut.fullscreen': 'Tam ekran',
  'shortcut.fullscreenDesc': 'Odaktaki kartı tam ekrana alır veya geri döndürür.',
  'shortcut.ptt': 'Bas-Konuş tuşu',
  'shortcut.pttDesc': 'Basılı tutulduğu sürece mikrofonu açar.'
});
Object.assign(I18N.en, {
  'settings.dnsProvider': 'Encrypted DNS (DoH)',
  'settings.dnsCloudflare': 'Cloudflare — 1.1.1.1 (recommended)',
  'settings.dnsQuad9': 'Quad9 — 9.9.9.9 (blocks malicious sites)',
  'settings.dnsGoogle': 'Google — 8.8.8.8',
  'settings.dnsSystem': 'System DNS (off)',
  'settings.dnsDescCloudflare': 'Queries go to Cloudflare encrypted. Its no-logging policy has been independently audited. The most balanced choice for most people.',
  'settings.dnsDescQuad9': 'Swiss non-profit foundation. Keeps no logs and additionally blocks known malicious and phishing domains. May be slightly slower.',
  'settings.dnsDescGoogle': 'Highest availability and speed; usually stays up on restricted networks. In exchange, Google sees the domains you resolve.',
  'settings.dnsDescSystem': 'Uses your operating system (or VPN) DNS. With tools like Cloudflare WARP active you may hit connection failures and long waits.',
  'toast.dnsApplied': 'DNS setting applied.',
  'settings.dnsHelp': 'If you use a VPN, WARP or a restricted network, this setting fixes connection failures and long waits. Takes effect immediately, no restart needed.',
  'settings.shortcuts': 'Shortcuts',
  'settings.shortcutsLead': 'Turn keyboard shortcuts on or off, or assign new keys.',
  'settings.shortcutsMaster': 'Enable shortcuts',
  'settings.shortcutsMasterDesc': 'When turned off, every keyboard shortcut in the app is disabled.',
  'settings.shortcutsListTitle': 'Shortcut list',
  'settings.shortcutsResetAll': 'Reset all to defaults',
  'settings.shortcutRebind': 'Click to change',
  'settings.shortcutListening': 'Press a key…',
  'settings.shortcutReset': 'Reset to default',
  'settings.shortcutConflict': 'That key is already used by another shortcut',
  'settings.shortcutUpdated': 'Shortcut updated.',
  'settings.shortcutUnassigned': 'Unassigned',
  'settings.shortcutsSafetyTitle': 'Always-on safety shortcuts',
  'settings.shortcutsSafetyDesc': 'These shortcuts can never be disabled or suppressed.',
  'settings.shortcutsKillSwitch': 'Ctrl+X ×2 — instantly cut remote control',
  'settings.shortcutsEscape': 'Esc — leave remote control and focus mode',
  'settings.shortcutsPaused': 'Shortcuts paused',
  'settings.shortcutsPausedDesc': 'Shortcuts pause automatically while controlling a screen, during activities and while typing.',
  'settings.shortcutsPttNote': 'On/off: Voice tab',
  'settings.shortcutsAllOn': 'Shortcuts enabled.',
  'settings.shortcutsAllOff': 'Shortcuts disabled.',
  'shortcut.mic': 'Toggle microphone',
  'shortcut.micDesc': 'Mutes or unmutes your own microphone.',
  'shortcut.deafen': 'Deafen',
  'shortcut.deafenDesc': 'Mutes every incoming sound and your microphone.',
  'shortcut.camera': 'Camera',
  'shortcut.cameraDesc': 'Turns your camera on or off.',
  'shortcut.share': 'Screen share',
  'shortcut.shareDesc': 'Starts or stops screen sharing.',
  'shortcut.record': 'Recording',
  'shortcut.recordDesc': 'Starts or stops the session recording.',
  'shortcut.fullscreen': 'Full screen',
  'shortcut.fullscreenDesc': 'Sends the focused card to full screen and back.',
  'shortcut.ptt': 'Push-to-talk key',
  'shortcut.pttDesc': 'Opens your microphone while the key is held down.'
});

// Locales deliberately inherit English rather than Turkish.  That guarantees
// a complete readable interface while a translated locale is being expanded;
// an untranslated key can never silently fall back to Turkish.
const makeLocale = overrides => ({ ...I18N.en, ...overrides });
I18N.de = makeLocale({
  'common.settings': 'Einstellungen', 'common.settingsShort': 'Einstellungen', 'common.close': 'Schließen', 'common.save': 'Änderungen speichern', 'common.back': 'Zurück', 'common.cancel': 'Abbrechen', 'common.send': 'Senden', 'common.join': 'Beitreten', 'common.create': 'Erstellen',
  'menu.join': 'Server beitreten', 'menu.joinDesc': 'Einem bestehenden Raum beitreten', 'menu.create': 'Server erstellen', 'menu.createDesc': 'Eigenen Raum starten', 'menu.friends': 'Freunde', 'menu.addFriend': 'Freund hinzufügen', 'menu.sendFriendRequest': 'Freundschaftsanfrage senden', 'menu.serverId': 'Server-ID',
  'room.users': 'BENUTZER', 'room.voiceTest': 'SPRACHTEST', 'room.chat': 'CHAT', 'toolbar.voice': 'Sprache', 'toolbar.deafen': 'Stummschalten', 'toolbar.screen': 'Bildschirm', 'toolbar.activity': 'Aktivität', 'toolbar.record': 'Aufnehmen', 'toolbar.volume': 'Lautstärke',
  'settings.languageTime': 'Sprache & Zeit', 'settings.languageLead': 'Wähle die Sprache der Oberfläche und die Zeitanzeige.', 'settings.chooseLanguage': 'Sprache auswählen', 'settings.timeFormat': 'Zeitformat', 'settings.timeAuto': 'Automatisch', 'settings.preview': 'Vorschau',
  'settings.general': 'Allgemein', 'settings.voice': 'Sprache', 'settings.broadcast': 'Übertragung', 'settings.connections': 'Verbindungen', 'settings.mediaLibrary': 'GIFs & Medien'
});
I18N.es = makeLocale({
  'common.settings': 'Ajustes', 'common.settingsShort': 'Ajustes', 'common.close': 'Cerrar', 'common.save': 'Guardar cambios', 'common.back': 'Volver', 'common.cancel': 'Cancelar', 'common.send': 'Enviar', 'common.join': 'Unirse', 'common.create': 'Crear',
  'menu.join': 'Unirse a un servidor', 'menu.joinDesc': 'Entrar a una sala existente', 'menu.create': 'Crear un servidor', 'menu.createDesc': 'Iniciar tu propia sala', 'menu.friends': 'Amigos', 'menu.addFriend': 'Añadir amigo', 'menu.sendFriendRequest': 'Enviar solicitud de amistad', 'menu.serverId': 'ID del servidor',
  'room.users': 'USUARIOS', 'room.voiceTest': 'PRUEBA DE VOZ', 'room.chat': 'CHAT', 'toolbar.voice': 'Voz', 'toolbar.deafen': 'Ensordecer', 'toolbar.screen': 'Pantalla', 'toolbar.activity': 'Actividad', 'toolbar.record': 'Grabar', 'toolbar.volume': 'Volumen',
  'settings.languageTime': 'Idioma y hora', 'settings.languageLead': 'Elige el idioma de la interfaz y el formato de hora.', 'settings.chooseLanguage': 'Elige un idioma', 'settings.timeFormat': 'Formato de hora', 'settings.timeAuto': 'Automático', 'settings.preview': 'Vista previa',
  'settings.general': 'General', 'settings.voice': 'Voz', 'settings.broadcast': 'Transmisión', 'settings.connections': 'Conexiones', 'settings.mediaLibrary': 'GIF y medios'
});
I18N.fr = makeLocale({
  'common.settings': 'Paramètres', 'common.settingsShort': 'Paramètres', 'common.close': 'Fermer', 'common.save': 'Enregistrer les modifications', 'common.back': 'Retour', 'common.cancel': 'Annuler', 'common.send': 'Envoyer', 'common.join': 'Rejoindre', 'common.create': 'Créer',
  'menu.join': 'Rejoindre un serveur', 'menu.joinDesc': 'Entrer dans une salle existante', 'menu.create': 'Créer un serveur', 'menu.createDesc': 'Créer votre propre salle', 'menu.friends': 'Amis', 'menu.addFriend': 'Ajouter un ami', 'menu.sendFriendRequest': 'Envoyer une demande d’ami', 'menu.serverId': 'ID du serveur',
  'room.users': 'UTILISATEURS', 'room.voiceTest': 'TEST VOCAL', 'room.chat': 'CHAT', 'toolbar.voice': 'Voix', 'toolbar.deafen': 'Assourdir', 'toolbar.screen': 'Écran', 'toolbar.activity': 'Activité', 'toolbar.record': 'Enregistrer', 'toolbar.volume': 'Volume',
  'settings.languageTime': 'Langue et heure', 'settings.languageLead': 'Choisissez la langue de l’interface et le format de l’heure.', 'settings.chooseLanguage': 'Choisir une langue', 'settings.timeFormat': 'Format de l’heure', 'settings.timeAuto': 'Automatique', 'settings.preview': 'Aperçu',
  'settings.general': 'Général', 'settings.voice': 'Voix', 'settings.broadcast': 'Diffusion', 'settings.connections': 'Connexions', 'settings.mediaLibrary': 'GIF et médias'
});
I18N.pt = makeLocale({
  'common.settings': 'Configurações', 'common.settingsShort': 'Configurações', 'common.close': 'Fechar', 'common.save': 'Salvar alterações', 'common.back': 'Voltar', 'common.cancel': 'Cancelar', 'common.send': 'Enviar', 'common.join': 'Entrar', 'common.create': 'Criar',
  'menu.join': 'Entrar em um servidor', 'menu.joinDesc': 'Entrar em uma sala existente', 'menu.create': 'Criar um servidor', 'menu.createDesc': 'Iniciar sua própria sala', 'menu.friends': 'Amigos', 'menu.addFriend': 'Adicionar amigo', 'menu.sendFriendRequest': 'Enviar pedido de amizade', 'menu.serverId': 'ID do servidor',
  'room.users': 'USUÁRIOS', 'room.voiceTest': 'TESTE DE VOZ', 'room.chat': 'CHAT', 'toolbar.voice': 'Voz', 'toolbar.deafen': 'Silenciar', 'toolbar.screen': 'Tela', 'toolbar.activity': 'Atividade', 'toolbar.record': 'Gravar', 'toolbar.volume': 'Volume',
  'settings.languageTime': 'Idioma e hora', 'settings.languageLead': 'Escolha o idioma da interface e o formato da hora.', 'settings.chooseLanguage': 'Escolha um idioma', 'settings.timeFormat': 'Formato da hora', 'settings.timeAuto': 'Automático', 'settings.preview': 'Prévia',
  'settings.general': 'Geral', 'settings.voice': 'Voz', 'settings.broadcast': 'Transmissão', 'settings.connections': 'Conexões', 'settings.mediaLibrary': 'GIFs e mídia'
});
I18N.ru = makeLocale({
  'common.settings': 'Настройки', 'common.settingsShort': 'Настройки', 'common.close': 'Закрыть', 'common.save': 'Сохранить изменения', 'common.back': 'Назад', 'common.cancel': 'Отмена', 'common.send': 'Отправить', 'common.join': 'Войти', 'common.create': 'Создать',
  'menu.join': 'Войти на сервер', 'menu.joinDesc': 'Войти в существующую комнату', 'menu.create': 'Создать сервер', 'menu.createDesc': 'Создать свою комнату', 'menu.friends': 'Друзья', 'menu.addFriend': 'Добавить друга', 'menu.sendFriendRequest': 'Отправить запрос в друзья', 'menu.serverId': 'ID сервера',
  'room.users': 'ПОЛЬЗОВАТЕЛИ', 'room.voiceTest': 'ПРОВЕРКА ГОЛОСА', 'room.chat': 'ЧАТ', 'toolbar.voice': 'Голос', 'toolbar.deafen': 'Отключить звук', 'toolbar.screen': 'Экран', 'toolbar.activity': 'Активность', 'toolbar.record': 'Запись', 'toolbar.volume': 'Громкость',
  'settings.languageTime': 'Язык и время', 'settings.languageLead': 'Выберите язык интерфейса и формат времени.', 'settings.chooseLanguage': 'Выберите язык', 'settings.timeFormat': 'Формат времени', 'settings.timeAuto': 'Автоматически', 'settings.preview': 'Предпросмотр',
  'settings.general': 'Общие', 'settings.voice': 'Голос', 'settings.broadcast': 'Трансляция', 'settings.connections': 'Подключения', 'settings.mediaLibrary': 'GIF и медиа'
});

const LEGACY_TEXT_EN = {
  'İptal': 'Cancel',
  'Kapat': 'Close',
  'Bağlan': 'Connect',
  'Kopyala': 'Copy',
  'Uygula': 'Apply',
  'Gönder': 'Send',
  'Reddet': 'Deny',
  'Kabul Et': 'Accept',
  'Durdur': 'Stop',
  'Kontrolü Bırak': 'Release Control',
  'Manuel Bağlantı': 'Manual Connection',
  "Arkadaşının IP adresi (veya SDP teklifi/cevabı)": "Your friend's IP address (or SDP offer/answer)",
  'Çapraz Ağ Bağlantısı': 'Cross-Network Connection',
  'Aynı ağda değilseniz SDP alışverişi yapın.': 'Exchange SDP details when you are not on the same network.',
  'Senin Teklifin (arkadaşına gönder):': 'Your Offer (send to your friend):',
  'Arkadaşının Cevabı:': "Your Friend's Answer:",
  'Uzaktan Kontrol İsteği': 'Remote Control Request',
  'Sunucu Katılma İsteği': 'Server Join Request',
  'sunucuna katılmak istiyor.': 'wants to join your server.',
  'Birisi bilgisayarınızı kontrol etmek istiyor.': 'Someone wants to control your computer.',
  'Bilgisayarınız kontrol ediliyor': 'Your computer is being controlled',
  'Acil kapatma: Ctrl+X ×2': 'Emergency stop: Ctrl+X ×2',
  'Uzak Masaüstü': 'Remote Desktop',
  'Siyah imleci hareket ettirin. Kontrolü almak için ekrana tıklayın; bırakmak için ESC.': 'Move the dark cursor. Click the screen to take control; press ESC to release it.',
  'İzleme modu — kontrol için tıklayın': 'View mode — click to control',
  'Paylaşan': 'Sharer',
  'Kurucu Ayarları': 'Owner Settings',
  'Sadece sunucuyu kuran kişi bu ayarları görebilir.': 'Only the person who created the server can view these settings.',
  'Sadece Arkadaşlar Katılabilir': 'Friends Only',
  'Yapay Zeka Koruması (+18/Küfür Engelleyici)': 'AI Protection (Adult Content / Profanity)',
  'Oyun Modu (Hafif Sürüm)': 'Game Mode (Lightweight)',
  'Ses Kalitesi (Bitrate)': 'Audio Quality (Bitrate)',
  'Oyuncu Yönetimi': 'Player Management',
  'Sunucuda kimse yok.': 'No one is in the server.',
  'Sistem Sesini de Paylaş': 'Share System Audio',
  'Ekran / Pencere Seç': 'Choose a Screen / Window',
  'Beyaz Tahta': 'Whiteboard',
  'Fırça': 'Brush',
  'Dikdörtgen': 'Rectangle',
  'Çember': 'Circle',
  'Yazı': 'Text',
  'Temizle': 'Clear',
  // Beyaz Tahta v2 araç rayı ve denetimleri (bkz. js/whiteboard.js). Başlıklar
  // kısayol harfini taşıdığı için tam dize olarak çevrilir; parça eşleşmesine
  // bırakılırsa "Fırça (P)" gibi başlıklar yarı Türkçe kalabiliyor.
  'Seç (V)': 'Select (V)',
  'Fırça (P)': 'Brush (P)',
  'Fosforlu (H)': 'Highlighter (H)',
  'Silgi (E)': 'Eraser (E)',
  'Çizgi (L)': 'Line (L)',
  'Ok (A)': 'Arrow (A)',
  'Dikdörtgen (R)': 'Rectangle (R)',
  'Çember (O)': 'Circle (O)',
  'Yazı (T)': 'Text (T)',
  'Kaydır (Boşluk)': 'Pan (Space)',
  'Renk ve Kalınlık': 'Color and Thickness',
  'Renk': 'Color',
  'Kalınlık': 'Thickness',
  'Özel renk': 'Custom color',
  'Geri Al': 'Undo',
  'Yinele': 'Redo',
  'Izgara': 'Grid',
  'Zemin': 'Background',
  'PNG İndir': 'Download PNG',
  'Uzaklaştır': 'Zoom Out',
  'Yakınlaştır': 'Zoom In',
  'Sığdır': 'Fit',
  'Gerçek Boyut': 'Actual Size',
  'Tahta temizlendi — Ctrl+Z ile geri alabilirsin': 'Board cleared — press Ctrl+Z to undo',
  'Döndür': 'Rotate',
  'Seçimi döndürmek için sürükle': 'Drag to rotate the selection',
  'Fotoğraf Ekle': 'Add Photo',
  'Fotoğraf çok büyük': 'Photo is too large',
  'Fotoğraf yüklenemedi': 'Photo could not be loaded',
  // İndirme bildirimi (main.js will-download → renderer toast)
  'İndirildi': 'Downloaded',
  'Klasörde göster': 'Show in folder',
  'İndirme tamamlanamadı': 'Download could not be completed',
  'Etkinlikler': 'Activities',
  'Hızlı Anket': 'Quick Poll',
  'Şans Çarkı': 'Lucky Wheel',
  'Kelime Tahmin': 'Word Guess',
  'Henüz mesaj yok.': 'No messages yet.',
  'Arkadaş Seçin': 'Select a Friend',
  'Dosya Gönder': 'Send File',
  'Adı Değiştir': 'Change Name',
  "ID'yi Kopyala": 'Copy ID',
  'Davetler': 'Invites',
  'Arkadaş Ekle': 'Add Friend',
  'Güncelleme Günlüğü': 'Update Log',
  'İnternet Sunucusu Gecikmesi': 'Internet Server Latency',
  'Odak Kilidi (yanlışlıkla çıkmayı engeller)': 'Focus Lock (prevents accidental exit)',
  'Tam Ekran (F)': 'Fullscreen (F)',
  'Küçült': 'Minimize'
};
Object.assign(LEGACY_TEXT_EN, {
  'P2P • Sunucusuz • Aynı Wi-Fi’da otomatik bulur, internetten bağlanılabilir': 'P2P • Serverless • Finds people automatically on the same Wi-Fi and can connect over the internet',
  "P2P • Sunucusuz • Aynı Wi-Fi'da otomatik bulur, internetten bağlanılabilir": 'P2P • Serverless • Finds people automatically on the same Wi-Fi and can connect over the internet',
  'İnternet üzerinden bağlantı aktif': 'Internet connection is active',
  'Senin IP:': 'Your IP:',
  '(aynı ağdaki arkadaşın otomatik bulur)': '(friends on the same network find you automatically)',
  'Sana gelen arkadaşlık istekleri burada görünür.': 'Friend requests you receive appear here.',
  'Bekleyen davet yok.': 'No pending invitations.',
  'Gelen Arkadaşlık Davetleri': 'Incoming Friend Requests',
  'Mesajlar': 'Messages',
  'Mesajlaşmaya başlamak için bir arkadaş seç.': 'Select a friend to start messaging.',
  'Şu an çevrimiçi arkadaşın yok.': 'You do not have any friends online right now.',
  'Sadece çevrimiçi arkadaşların mesajlaşabilir.': 'Only online friends can be messaged.',
  'Arkadaşlar / Davet Et': 'Friends / Invite',
  'Sunucu ID:': 'SERVER ID:',
  'Çıkış': 'Output',
  '0 (Hep Açık)': '0 (Always Open)',
  'Ses Eşiği': 'Voice Threshold',
  'Yankı Kalkanı': 'Echo Shield',
  '(hoparlörden dinliyorsan)': '(when listening through speakers)',
  'Tüm ekran': 'Entire screen',
  'Ortak Tarayıcı': 'Shared Browser',
  'Birlikte web’de gezin': 'Browse the web together',
  "Birlikte web'de gezin": 'Browse the web together',
  'Video Oynatıcı': 'Video Player',
  'Senkron izleme odası': 'Synchronized watch room',
  'Hızlı Anket': 'Quick Poll',
  'Birlikte karar verin': 'Make a decision together',
  'Şans Çarkı': 'Lucky Wheel',
  'Rastgele kazanan seçin': 'Pick a random winner',
  'Vampir Köylü': 'Vampire Villager',
  'Gece hayatta kal, gündüz oylayın': 'Survive the night, vote by day',
  'Klasik kart oyunu': 'Classic card game',
  'Element arenası': 'Element arena',
  'SAVAŞLARI': 'BATTLES',
  'Geri': 'Back',
  'Lobilere Göz At': 'Browse Lobbies',
  'Katılmak için bir lobi seçin veya yeni bir tane oluşturun.': 'Choose a lobby to join or create a new one.',
  'Aktif Lobi: 0 • Toplam Oyuncu: 0': 'Active Lobbies: 0 • Total Players: 0',
  'Yeni Lobi Oluştur': 'Create New Lobby',
  'Henüz aktif lobi yok. İlk lobiyi siz oluşturun!': 'There are no active lobbies yet. Create the first one!',
  'Oyuncu': 'Player',
  'Oyuncu:': 'Player:',
  'Toplam Oyuncu': 'Total Players',
  'Lobi:': 'Lobby:',
  'Lobi': 'Lobby',
  'Lobiler': 'Lobbies',
  'Lobileri': 'Lobbies',
  'Lobi kuralları': 'Lobby rules',
  'Yeni Lobi Kur': 'Create New Lobby',
  'Lobi hazırlanıyor…': 'Preparing lobby…',
  'Oyuncular bekleniyor': 'Waiting for players',
  'Lobi sohbeti hazır. İlk mesajı sen yaz.': 'Lobby chat is ready. Write the first message.',
  'Lobi mesajı': 'Lobby message',
  'Lobine mesaj yaz…': 'Write a message to your lobby…',
  'Oyunu Başlat': 'Start Game',
  'Başlat': 'Start',
  'Odadan Çık': 'Leave Room',
  'Kurallar': 'Rules',
  'UNO — Bekleme Salonu': 'UNO — Waiting Room',
  'Kaç kişilik?': 'How many players?',
  '+ Bot Ekle': '+ Add Bot',
  'Başlatınca boşlukları botla doldur': 'Fill empty seats with bots when starting',
  'En az 2 oyuncu gerekli. Arkadaşlarının katılmasını bekle…': 'At least 2 players are required. Waiting for friends to join…',
  'HIZLI ANKET': 'QUICK POLL',
  'SKYBUDDI KARAR ALANI': 'SKYBUDDI DECISION SPACE',
  'CANLI ÖNİZLEME': 'LIVE PREVIEW',
  'HAZIRLANIYOR': 'PREPARING',
  'Oylar oda içinde canlı ve eş zamanlı güncellenir.': 'Votes update live and simultaneously in the room.',
  'Oylama tamamlandı': 'Voting is complete',
  'Sonuçlar artık değiştirilemez.': 'Results can no longer be changed.',
  'CANLI SONUÇLAR': 'LIVE RESULTS',
  'ŞU AN ÖNDE': 'CURRENTLY LEADING',
  'Oylamayı bitir': 'End poll',
  'Yeni anket': 'New poll',
  '01 · SORUNU HAZIRLA': '01 · PREPARE THE QUESTION',
  'Soruyu yaz, seçenekleri belirle ve odadaki herkesin fikrini saniyeler içinde gör.': 'Write the question, set the options, and see everyone’s opinion in seconds.',
  'Hazır anketler': 'Ready-made polls',
  'Akşam planı': 'Evening plans',
  'Buluşma zamanı': 'Meeting time',
  'Hızlı karar': 'Quick decision',
  'Anket sorusu': 'Poll question',
  'Örn. Bu akşam ne oynayalım?': 'For example, what should we play tonight?',
  'Seçenekler': 'Options',
  'Seçenek ekle': 'Add option',
  'Oy değiştirilebilir': 'Votes can be changed',
  'Katılımcılar kararını güncelleyebilir.': 'Participants can update their decision.',
  'Anketi başlat': 'Start poll',
  'Canlı önizleme': 'Live preview',
  'Sorunu yazmaya başla': 'Start writing your question',
  'Sence en iyi seçenek hangisi?': 'Which option do you think is best?',
  'İlk seçenek': 'First option',
  'İkinci seçenek': 'Second option',
  'Anket sorusunu yazmalısın.': 'Enter a poll question.',
  'En az iki dolu seçenek gerekli.': 'At least two options are required.',
  'Seçeneklerin birbirinden farklı olmalı.': 'Options must be different from one another.',
  'Henüz oy yok': 'No votes yet',
  'oy': 'vote',
  ' oy': ' votes',
  'katılımcı': 'participant',
  'OYLAMA BİTTİ': 'VOTING ENDED',
  'OYLAMA AÇIK': 'VOTING OPEN',
  'Kesin sonuçlar': 'Final results',
  'Bir seçeneğe dokunarak oy ver': 'Choose an option to vote',
  'Oyunu değiştirebilirsin': 'You can change your vote',
  'Oyun kaydedildi': 'Vote recorded',
  'Bu anketin kesin sonuçları gösteriliyor.': 'The final results of this poll are shown.',
  'Oyunu sonuçlanana kadar değiştirebilirsin.': 'You can change your vote until the poll ends.',
  'Her katılımcının tek oy hakkı var.': 'Each participant has one vote.',
  'Sonuç bekleniyor': 'Waiting for results',
  'İlk sonuç burada görünecek.': 'The first result will appear here.',
  'SKYBUDDI OYUNU': 'SKYBUDDI GAME',
  '01 · ÇARKI HAZIRLA': '01 · PREPARE THE WHEEL',
  'Kararı çarka bırak. En az 2, en fazla 15 seçenek kullanabilirsin.': 'Leave the decision to the wheel. You can use at least 2 and at most 15 options.',
  'Takımlar': 'Teams',
  'Başlamak için en az 2 seçenek ekle.': 'Add at least 2 options to begin.',
  'Odadaki herkes aynı dönüşü ve aynı sonucu görür.': 'Everyone in the room sees the same spin and result.',
  '02 · ŞANSINI DENE': '02 · TRY YOUR LUCK',
  'Hazır olduğunda çevir': 'Spin when you are ready',
  'Çark hazır': 'Wheel ready',
  'ÇARKI ÇEVİR': 'SPIN THE WHEEL',
  'SEÇENEKLER': 'OPTIONS',
  'SONUÇ GEÇMİŞİ': 'RESULT HISTORY',
  'Seçenekleri düzenle': 'Edit options',
  'ÇARKIN SEÇİMİ': 'THE WHEEL’S PICK',
  'Şans bugün bu seçenekten yana.': 'Luck favors this option today.',
  'Sonucu kapat': 'Close result',
  'Tekrar çevir': 'Spin again',
  'Çarkın henüz boş': 'The wheel is still empty',
  'Yukarıdan bir seçenek ekle veya hazır bir liste seç.': 'Add an option above or choose a ready-made list.',
  'Seçeneklerini ekle': 'Add your options',
  'Yeni seçenek': 'New option',
  'Ekle': 'Add',
  'Çarkı hazırla': 'Prepare wheel',
  'Çarkı döndür': 'Spin the wheel',
  'Kazanan': 'Winner',
  'Seçenek bekleniyor': 'Waiting for options',
  'Savaştan Çekil': 'Withdraw from Battle',
  'Arena Bekleme Salonu': 'Arena Waiting Room',
  'Buraya Katıl': 'Join this slot',
  'Bot Ekle': 'Add Bot',
  'Rastgele Yetenekler (AÇIK)': 'Random Abilities (ON)',
  'Savaşı Başlat': 'Start Battle',
  'Savaşı Baslat': 'Start Battle',
  'SEÇ • GELİŞTİR • SAVAŞ': 'CHOOSE • EVOLVE • BATTLE',
  'OYUNCU 1...': 'PLAYER 1...',
  'OYUNCU 2...': 'PLAYER 2...',
  'TÜR': 'TYPE',
  'CAN': 'HP',
  'SALDIRI': 'ATTACK',
  'SAVUNMA': 'DEFENSE',
  'HIZ': 'SPEED',
  'ÖZEL GÜÇ': 'SPECIAL POWER',
  'Savaş başlıyor...': 'The battle is starting...',
  'TÜR REHBERİ': 'TYPE GUIDE',
  'Saldırı Seç': 'Choose an attack',
  'Saldırı 1': 'Attack 1',
  'Saldırı 2': 'Attack 2',
  'Saldırı 3': 'Attack 3',
  'Saldırı 4': 'Attack 4',
  'Savaşı Bitirmek İstiyorum (Pes Et)': 'I Want to End the Battle (Surrender)',
  'Rakip pes etmek istiyor:': 'Your opponent wants to surrender:',
  'Affet': 'Accept surrender',
  'TEKRAR OYNA': 'PLAY AGAIN',
  'Sıradaki tur bekleniyor...': 'Waiting for the next round...',
  'Rakip Seçimini Yapıyor...': 'Opponent is choosing...',
  'Geri Dön': 'Go back',
  'Hangi Formla Savaşacaksın?': 'Which form will you battle with?',
  'Seçtiğin formun gerçek türleri, özellikleri ve öğrenebildiği saldırılar savaşa uygulanır.': 'The selected form’s real types, abilities, and learnable attacks are used in battle.',
  'Rakip Evrimini Seçiyor...': 'Opponent is choosing an evolution...',
  'Saldırılarını Seç': 'Choose your attacks',
  'Onayla': 'Confirm',
  'Rakip Bekleniyor...': 'Waiting for opponent...',
  'Güç:': 'Power:',
  'Hız:': 'Speed:',
  'Oyuncu 1 Bekleniyor...': 'Waiting for Player 1...',
  'Oyuncu 2 Bekleniyor...': 'Waiting for Player 2...',
  'Savaş alanı kuruluyor...': 'Preparing the battlefield...',
  'Senin sıran! Bir saldırı seç!': 'Your turn! Choose an attack!',
  'Saldırılar gerçekleşiyor...': 'Attacks are being resolved...',
  'Öncelik:': 'Priority:',
  'Durum': 'Status',
  'ETKİSİZ': 'NO EFFECT',
  'AŞIRI ETKİLİ': 'EXTREMELY EFFECTIVE',
  'SÜPER ETKİLİ': 'SUPER EFFECTIVE',
  'ÇOK AZ ETKİLİ': 'BARELY EFFECTIVE',
  'ETKİSİ AZ': 'NOT VERY EFFECTIVE',
  'NORMAL ETKİ': 'NORMAL EFFECT',
  'Geçerli bir ID girin.': 'Enter a valid ID.',
  'Bu kişi zaten arkadaşın!': 'This person is already your friend!',
  'Lütfen bir Sunucu ID girin!': 'Enter a Server ID!',
  'SkyBuddi\'den ayrılmak istermisiniz?': 'Do you want to leave SkyBuddi?',
  'Emin misiniz?': 'Are you sure?',
  'metered.ca\'dan ücretsiz hesap açıp buraya TURN bilgilerinizi girin. Kolay yol: Metered panelindeki "credentials API" adresini (https://...metered.live/api/v1/turn/credentials?apiKey=...) URL alanına yapıştırın, kullanıcı adı/şifre boş kalabilir. Odada TEK kişinin girmesi yeterli — diğerlerine otomatik paylaşılır.': 'Create a free account at metered.ca and enter your TURN details here. The easiest way is to paste the credentials API URL from the Metered panel (https://...metered.live/api/v1/turn/credentials?apiKey=...) into the URL field; username and password may be left blank. Only one person in the room needs to enter it — it is shared automatically with everyone else.'
});
// Labels rendered after the initial page load by activities and owner controls.
// Keep these in the same source dictionary so every locale catalog is audited
// against them and dynamic cards cannot silently remain in Turkish.
Object.assign(LEGACY_TEXT_EN, {
  'Botu Kaldır': 'Remove Bot',
  'Savaş formatı': 'Battle format',
  'Kurucu seçer': 'Chosen by the host',
  'Manuel Takım Seçimi (KAPALI)': 'Manual Team Selection (OFF)',
  'OYUNCU 1': 'PLAYER 1',
  'OYUNCU 2': 'PLAYER 2',
  'Takımı Confirm': 'Confirm Team',
  'Takımı Onayla': 'Confirm Team',
  'Seçtiğin saldırılar': 'Selected attacks',
  'Henüz seçilmedi': 'Not selected yet',
  'SUNUCU ID:': 'SERVER ID:',
  '32 kbps (Düşük)': '32 kbps (Low)',
  '64 kbps': '64 kbps',
  '96 kbps': '96 kbps',
  '128 kbps (Önerilen)': '128 kbps (Recommended)',
  '192 kbps': '192 kbps',
  '256 kbps (Yüksek)': '256 kbps (High)',
  'Arkadaşlarını Davet Et': 'Invite Your Friends',
  'Çevrimiçi arkadaşlarını bu sunucuya davet et.': 'Invite your online friends to this server.',
  'Yeni': 'New',
  'UNO Lobileri': 'UNO Lobbies',
  '(sen)': '(you)',
  'koltuk dolu': 'seats filled',
  'Herkes hazır olduğunda "Başlat"a bas.': 'Press "Start" when everyone is ready.',
  'Kurucunun oyunu başlatması bekleniyor…': 'Waiting for the host to start the game…',
  'Sıra sende!': 'Your turn!',
  'Sıra sende! +': 'Your turn! +',
  'Sıra:': 'Turn:',
  'Çektiğin kart oynanabilir — at ya da beklet!': 'The card you drew can be played — play it or keep it!',
  'Renk seç': 'Choose a color',
  'Kırmızı': 'Red',
  'Sarı': 'Yellow',
  'Yeşil': 'Green',
  'Mavi': 'Blue',
  'Kart çek': 'Draw card',
  'Çektiğin kart oynanabilir!': 'The card you drew can be played!',
  'Oyna': 'Play',
  'Beklet': 'Keep',
  'Tekrar Oyna': 'Play Again',
  'Oyun Kuralları': 'Game Rules',
  'Kombo (Yığma)': 'Stacking',
  '+2/+4 yediğinde çekmek yerine elindeki +2 veya +4\'ü üstüne atabilirsin; ceza katlanarak sıradakine geçer. İstersen desteye tıklayıp cezayı normal çekersin.': 'When you receive a +2 or +4, you may play a +2 or +4 instead of drawing; the penalty stacks for the next player. You can still click the deck to draw the penalty normally.',
  'Bloklama': 'Blocking',
  '+2/+4 yiyeceğin sırada elinde Engel (⊘) varsa onu atıp cezayı bloklarsın; kart çekmezsin ve sıra düzgünce bir sonrakine geçer — Engel, cezayı savmak için kullanılmış olur.': 'If you hold a Block (⊘) when receiving a +2 or +4, play it to block the penalty. You do not draw and play continues to the next player.',
  'Başlangıç Kartı': 'Starting Cards',
  'Her oyuncunun oyuna kaç kartla başlayacağını belirler.': 'Sets how many cards each player starts with.',
  'Açık': 'On',
  'Kapalı': 'Off',
  'kart': 'cards',
  'Kurucu olarak kuralları buradan değiştirebilirsin.': 'As host, you can change the rules here.',
  'Kurallar oyun sırasında değiştirilemez.': 'Rules cannot be changed during a game.',
  'Kuralları yalnızca kurucu değiştirebilir.': 'Only the host can change the rules.',
  'Yetkilendir': 'Authorize',
  'Yetkilendirme': 'Authorization',
  'Ekranı Büyült': 'Enlarge Screen',
  'Yenile': 'Refresh',
  'Git': 'Go',
  'Odada başka kimse yok': 'There is nobody else in the room.',
  'Yetki Ver': 'Grant Access',
  'Yetkili': 'Authorized',
  'Geçerli bir YouTube linki girin': 'Enter a valid YouTube link.',
  'Mysal için Bu gece name oynayalım?': 'For example, what should we play tonight?',
  '1. zorunlu seçenek': '1st required option',
  '2. zorunlu seçenek': '2nd required option',
  '3. seçenek (isteğe bağlı)': '3rd option (optional)',
  '4. seçenek (isteğe bağlı)': '4th option (optional)',
  'Örn. Film izleyelim': 'For example, watch a movie',
  'Film izleyelim': 'Watch a movie',
  'Oyun oynayalım': 'Play a game',
  'Sohbet edelim': 'Chat',
  'Müzik dinleyelim': 'Listen to music',
  'Lobi hazıralanıyor…': 'Preparing lobby…',
  'Lobi hazırlanıyor…': 'Preparing lobby…',
  'VAMPİR KÖYLÜ': 'VAMPIRE VILLAGER',
  'SOSYAL ÇIKARIM OYUNU': 'SOCIAL DEDUCTION GAME',
  'Lobi kurucususun. Rolleri ve vampir sayısını aşağıdan ayarla.': 'You are the lobby host. Set the roles and vampire count below.',
  'Lobi kurucusunun kuralları ayarlamasını bekliyorsun.': 'Waiting for the lobby host to configure the rules.',
  'Gizli rolün:': 'Your secret role:',
  'İzleyici modundasın; gizli rolün yok.': 'You are spectating; you have no secret role.',
  'Lobi kuralları': 'Lobby rules',
  'Önce oyun tarzını seç, ardından özel rolleri istediğin gibi düzenle.': 'Choose a game style first, then tailor the special roles as you like.',
  'Hazır kural paketi': 'Rule preset',
  'Klasik': 'Classic',
  'Dengeli': 'Balanced',
  'Kaos': 'Chaos',
  'Yeni Lobi Kur': 'Create New Lobby',
  'Bu aşamada bekleyin.': 'Please wait during this phase.',
  'NORMAL': 'NORMAL', 'ATEŞ': 'FIRE', 'SU': 'WATER', 'ELEKTRİK': 'ELECTRIC', 'ÇİMEN': 'GRASS', 'BUZ': 'ICE',
  'DÖVÜŞ': 'FIGHTING', 'ZEHİR': 'POISON', 'TOPRAK': 'GROUND', 'UÇAN': 'FLYING', 'PSİŞİK': 'PSYCHIC', 'BÖCEK': 'BUG',
  'KAYA': 'ROCK', 'HAYALET': 'GHOST', 'EJDERHA': 'DRAGON', 'KARANLIK': 'DARK', 'ÇELİK': 'STEEL', 'PERİ': 'FAIRY',
  'OYUNCU 1...': 'PLAYER 1...', 'OYUNCU 2...': 'PLAYER 2...', 'HAZIRLANIYOR...': 'PREPARING...',
  'Tür çarpanları çift türlerde birleşir: Örneğin Ateş saldırısı Çimen/Böcek rakibe 4×, Su/Ejderha rakibe 0.25× etki eder.': 'Type multipliers combine for dual types: for example, a Fire attack deals 4× damage to a Grass/Bug opponent and 0.25× damage to a Water/Dragon opponent.',
  'Hasar Verir (2x)': 'Deals Damage (2x)',
  'Zayıf Vurur (0.5x)': 'Deals Reduced Damage (0.5x)',
  'Etki Etmez (0x)': 'No Effect (0x)',
  'Kişiye': 'None',
  'Tüm katılımcıların mikrofonunda RNNoise\'u açar veya kapatır. Değişiklik bağlantıyı kesmeden anında uygulanır.': 'Turns RNNoise on or off for every participant\'s microphone. The change applies instantly without disconnecting.',
  'Tüm katılımcıların ses bit hızını belirler. Yüksek değer daha net ses, daha fazla internet kullanımı demektir. Değişiklik anında herkese uygulanır.': 'Sets the audio bitrate for all participants. Higher values provide clearer audio but use more bandwidth. The change applies to everyone instantly.',
  'Aktif olduğunda, yalnızca şu an sunucuda bulunan herhangi bir kişinin arkadaş listesinde olanlar katılabilir. Yabancıların bağlantısı anında reddedilir.': 'When enabled, only people who are friends with someone currently in this server can join. Unknown connections are rejected immediately.',
  'Tüm katılımcıların sohbet mesajları ve profil fotoğrafları AI ile denetlenir.': 'All participants’ chat messages and profile photos are checked by AI.',
  'RAM/CPU kullanımını minimize eder (Ekran paylaşımlarını 15 FPS’e kilitler ve AI taramasını yavaşlatır).': 'Minimizes RAM/CPU usage (locks screen sharing to 15 FPS and slows AI scanning).',
  'Lobi: 0 • Oyuncu: 0': 'Lobby: 0 • Players: 0',
  'Lobi:': 'Lobby:',
  'Oyuncu:': 'Player:', 'Oyuncu': 'Player', 'oyuncu': 'player',
  'En az 2 oyuncu gerekli. Arkadaşların katılmasını bekle…': 'At least 2 players are required. Waiting for friends to join…',
  'ceza iptal': 'penalty blocked',
  'Odak kilidi açıldı': 'Focus lock unlocked',
  'Odak kilitlendi — tıklamalar odağı değiştirmez': 'Focus locked — clicks will not change focus',
  'Sıra sende değil.': 'It is not your turn.',
  'Kazandın!': 'You won!',
  'RAM/CPU kullanımını minimize eder (Ekran paylaşımlarını 15 FPS\'e kilitler ve AI taramasını yavaşlatır).': 'Minimizes RAM/CPU usage (locks screen sharing to 15 FPS and slows AI scanning).',
  'POPÜLER': 'POPULAR', 'KLASİK': 'CLASSIC', 'YENİ': 'NEW', 'SENKRON': 'SYNCED', 'ARENA': 'ARENA', 'PARTİ': 'PARTY', 'SOSYAL': 'SOCIAL',
  'YouTube Linki': 'YouTube URL',
  'Aç': 'Open',
  'Başlamak için 2 seçenek daha ekle.': 'Add 2 more options to begin.',
  'Başlamak için 1 seçenek daha ekle.': 'Add 1 more option to begin.',
  'Çark dönüyor': 'Wheel is spinning',
  'Sonuç:': 'Result:',
  'Odadan Ayrıl': 'Leave Room',
  'Takımı Bırakmam!': 'Keep My Team!',
  'Evet, Ayrıl': 'Yes, Leave',
  'Dosya Seç': 'Choose File',
  'Dosya seçilmedi': 'No file selected',
  'Seçili Videoyu Aç': 'Open Selected Video',
  '(Sadece play/pause/süre senkronize olur)': '(Only play/pause/time is synchronized)',
  'Lütfen bilgisayarınızdan aynı filmi seçin.': 'Please choose the same video file from your computer.',
  'Mor Gece': 'Purple Night', 'Kızıl Ateş': 'Crimson Fire', 'Orman Yeşili': 'Forest Green', 'Gün Batımı': 'Sunset', 'Okyanus Mavisi': 'Ocean Blue', 'Pembe Rüya': 'Pink Dream', 'Altın Çöl': 'Golden Desert', 'Buz Beyazı': 'Ice White', 'Mor & Beyaz': 'Purple & White'
});

const LEGACY_TEXT_TR = Object.fromEntries(Object.entries(LEGACY_TEXT_EN).map(([tr, en]) => [en, tr]));
// A locale must provide its own complete legacy dictionary before it can be
// exposed in settings.  Keeping the dictionaries explicit makes a fallback
// visible during review instead of silently turning a UI into another language.
const LEGACY_TEXT_BY_LOCALE = {
  tr: { ...Object.fromEntries(Object.keys(LEGACY_TEXT_EN).map(key => [key, key])), ...LEGACY_TEXT_TR },
  en: LEGACY_TEXT_EN
};

// Complete build-time catalogs are loaded before this renderer. They are kept
// separate from the application code so native reviewers can work in JSON and
// every supported language has an explicit structured + legacy dictionary.
Object.entries(window.TeamSyncLocaleCatalogs || {}).forEach(([locale, catalog]) => {
  if (!SUPPORTED_LANGUAGES.includes(locale)) return;
  I18N[locale] = { ...I18N.en, ...catalog.structured };
  LEGACY_TEXT_BY_LOCALE[locale] = catalog.legacy;
});

// Yeni kabuk metinleri (resources/localization/shell-strings.js). Katalog
// birleştirmesinden SONRA uygulanır: yoksa tr kataloğu bu anahtarları
// İngilizce yedekle ezerdi. Diğer diller çevrilene kadar İngilizce görür.
(function mergeShellStrings() {
  const extra = window.TeamSyncExtraStrings || {};
  const en = extra.en || {};
  Object.keys(I18N).forEach(locale => {
    const source = extra[locale] || {};
    Object.keys(en).forEach(key => {
      if (!Object.prototype.hasOwnProperty.call(I18N[locale], key)) {
        I18N[locale][key] = source[key] !== undefined ? source[key] : en[key];
      }
    });
  });
})();

function translateLegacyValue(value, dictionary) {
  if (dictionary[value]) return dictionary[value];
  // Activity UIs commonly decorate labels with icons, counters or a user's
  // name (for example "🌐 Senin IP: 192…" and "1 / 4 koltuk dolu").  Exact
  // matching leaves those rows in Turkish after switching languages.  Replace
  // one substantial known fragment only, while chat/user content remains excluded
  // by translateLegacyStaticUI.
  let embeddedValue = value;
  let embeddedChanged = false;
  const candidates = Object.entries(dictionary)
    .filter(([source, target]) => source.length > 1 && source !== target)
    .sort(([a], [b]) => b.length - a.length);
  const hasDynamicNumericContext = /\d/.test(embeddedValue);
  for (const [source, target] of candidates) {
      if (!embeddedValue.includes(source)) continue;
      // A short label embedded in a whole sentence is usually dynamic game or
      // user content. Translating just that label produced mixed strings such
      // as "Your secret role: Büyücü". Keep the original coherent instead.
      if (source.length / Math.max(embeddedValue.length, 1) < 0.45 && !hasDynamicNumericContext) continue;
      // Do not turn a short standalone word such as "oy" (vote) into the
      // middle of a longer Turkish word such as "oyuncu" (player).
      if (/^[\p{L}\p{N}]+$/u.test(source)) {
        const escaped = source.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
        const wholeWord = new RegExp(`(?<![\\p{L}\\p{N}])${escaped}(?![\\p{L}\\p{N}])`, 'gu');
        if (!wholeWord.test(embeddedValue)) continue;
        embeddedValue = embeddedValue.replace(wholeWord, target);
      } else {
        embeddedValue = embeddedValue.split(source).join(target);
      }
      embeddedChanged = true;
  }
  return embeddedChanged ? embeddedValue : null;
}

function translateLegacyStaticUI(language, root = document.body) {
  if (!root) return;
  // Kullanıcı içeriği taşıyan kaplar (DM listesi, profil kartı...) hiç
  // taranmaz: her eklenen düğümde tüm sözlüğü dolaşmak pahalı ve anlamsız.
  const rootEl = root.nodeType === Node.ELEMENT_NODE ? root : root.parentElement;
  if (rootEl && rootEl !== document.body && rootEl.closest && rootEl.closest('[data-i18n-ignore]')) return;
  // Dynamic cards are authored in Turkish.  Any non-Turkish locale first
  // receives the complete English safety net so a language switch cannot
  // produce a mixed Turkish interface.
  const dictionary = LEGACY_TEXT_BY_LOCALE[language] || LEGACY_TEXT_EN;
  const excludedSelector = '[data-i18n], [data-i18n-title], [data-i18n-placeholder], [data-i18n-ignore], script, style, #chat, #dm-messages, #server-dm-messages, #friends-list, #users, #img-lightbox, .chat-msg, .dm-message, .msg-file .name, .uname-text, .vtitle, .vv-bot-memory';
  const visitText = node => {
    const parent = node.parentElement;
    if (!parent || parent.closest(excludedSelector)) return;
    const trimmed = node.nodeValue.trim();
    if (!state.legacyI18nText) state.legacyI18nText = new WeakMap();
    const sourceText = state.legacyI18nText.get(node) || trimmed;
    state.legacyI18nText.set(node, sourceText);
    const translated = translateLegacyValue(sourceText, dictionary);
    if (!translated) return;
    node.nodeValue = node.nodeValue.replace(trimmed, translated);
  };
  if (root.nodeType === Node.TEXT_NODE) {
    visitText(root);
  } else {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) visitText(node);
  }
  const elements = root.nodeType === Node.ELEMENT_NODE
    ? [root, ...root.querySelectorAll('[title], [placeholder]')]
    : [];
  elements.forEach(element => {
    if (element.closest(excludedSelector)) return;
    ['title', 'placeholder'].forEach(attribute => {
      const value = element.getAttribute(attribute);
      const translated = value && dictionary[value];
      // setAttribute emits an attribute mutation even when the value is unchanged.
      // The observer below processes title/placeholder mutations, so writing the
      // same Turkish value here used to schedule itself indefinitely on a locale
      // switch and freeze the renderer.
      if (translated && translated !== value) element.setAttribute(attribute, translated);
    });
  });
}

// Kapak görsellerindeki metinler normal arayüz metinlerinden ayrı tutulur:
// bunlar kart çiziminin bir parçası olduğu için legacy çeviri taraması bunları
// güvenilir biçimde güncelleyemez. Başkent örnekleri, ilgili dilin en yaygın
// kullanım ülkesinin başkenti olacak şekilde seçilir.
const ACTIVITY_COVER_LOCALES = {
  tr: { poll: 'OYLA!', wheel: 'ÇEVİR!', watchParty: 'İZLEME PARTİSİ', vampireTitle: 'VAMPİR KÖYLÜ', vampireNight: 'GECE BAŞLAR', nameCityVote: 'OYLA', nameCityCity: 'ANKARA', nameCityWord: 'KELİME' },
  en: { poll: 'VOTE!', wheel: 'SPIN!', watchParty: 'WATCH PARTY', vampireTitle: 'VAMPIRE VILLAGER', vampireNight: 'NIGHT BEGINS', nameCityVote: 'VOTE', nameCityCity: 'WASHINGTON, D.C.', nameCityWord: 'WORD' },
  de: { poll: 'VOTE!', wheel: 'DREH!', watchParty: 'WATCH-PARTY', vampireTitle: 'VAMPIRDORF', vampireNight: 'DIE NACHT BEGINNT', nameCityVote: 'ABSTIMMEN', nameCityCity: 'BERLIN', nameCityWord: 'WORT' },
  es: { poll: 'VOTA!', wheel: 'GIRA!', watchParty: 'FIESTA DE CINE', vampireTitle: 'VAMPIRO ALDEANO', vampireNight: 'EMPIEZA LA NOCHE', nameCityVote: 'VOTAR', nameCityCity: 'MADRID', nameCityWord: 'PALABRA' },
  fr: { poll: 'VOTE!', wheel: 'TOURNE!', watchParty: 'SOIRÉE FILM', vampireTitle: 'VILLAGE VAMPIRE', vampireNight: 'LA NUIT COMMENCE', nameCityVote: 'VOTE', nameCityCity: 'PARIS', nameCityWord: 'MOT' },
  'pt-BR': { poll: 'VOTE!', wheel: 'GIRE!', watchParty: 'SESSÃO EM GRUPO', vampireTitle: 'VILA DOS VAMPIROS', vampireNight: 'A NOITE COMEÇA', nameCityVote: 'VOTE', nameCityCity: 'BRASÍLIA', nameCityWord: 'PALAVRA' },
  ru: { poll: 'ГОЛОСУЙ!', wheel: 'КРУТИ!', watchParty: 'КИНОВЕЧЕР', vampireTitle: 'ВАМПИРЫ И ЖИТЕЛИ', vampireNight: 'НОЧЬ НАЧИНАЕТСЯ', nameCityVote: 'ГОЛОСУЙ', nameCityCity: 'МОСКВА', nameCityWord: 'СЛОВО' },
  ar: { poll: 'صَوِّت!', wheel: 'لُفّ!', watchParty: 'حفلة مشاهدة', vampireTitle: 'قرية مصاصي الدماء', vampireNight: 'يبدأ الليل', nameCityVote: 'صَوِّت', nameCityCity: 'القاهرة', nameCityWord: 'كلمة' },
  kk: { poll: 'ДАУЫС!', wheel: 'АЙНАЛ!', watchParty: 'БІРГЕ КӨРУ', vampireTitle: 'ВАМПИР АУЫЛЫ', vampireNight: 'ТҮН БАСТАЛДЫ', nameCityVote: 'ДӘУІС', nameCityCity: 'АСТАНА', nameCityWord: 'СӨЗ' },
  tk: { poll: 'SES BER!', wheel: 'ÖWÜR!', watchParty: 'BILELIKDE GÖRÜŞ', vampireTitle: 'WAMPIR OBASY', vampireNight: 'GIJE BAŞLANÝAR', nameCityVote: 'SES BER', nameCityCity: 'AŞGABAT', nameCityWord: 'SÖZ' },
  mn: { poll: 'САНАЛ!', wheel: 'ЭРГҮҮЛ!', watchParty: 'ХАМТДАА ҮЗЭХ', vampireTitle: 'ЦУС СОРОГЧИЙН ТОСГОН', vampireNight: 'ШӨНӨ ЭХЭЛЛЭЭ', nameCityVote: 'САНАЛ', nameCityCity: 'УЛААНБААТАР', nameCityWord: 'ҮГ' },
  'zh-CN': { poll: '投票!', wheel: '旋转!', watchParty: '一起看', vampireTitle: '吸血鬼村庄', vampireNight: '夜幕降临', nameCityVote: '投票', nameCityCity: '北京', nameCityWord: '单词' },
  ja: { poll: '投票!', wheel: '回して!', watchParty: 'ウォッチパーティー', vampireTitle: '吸血鬼の村', vampireNight: '夜が始まる', nameCityVote: '投票', nameCityCity: '東京', nameCityWord: '言葉' }
};

function refreshActivityCoverLocale() {
  const language = typeof getUserLanguage === 'function' ? getUserLanguage() : 'en';
  const labels = ACTIVITY_COVER_LOCALES[language] || ACTIVITY_COVER_LOCALES.en;
  document.querySelectorAll('[data-activity-cover-label]').forEach(element => {
    const value = labels[element.dataset.activityCoverLabel];
    if (value) element.textContent = value;
  });
  const city = String(labels.nameCityCity || '').trim();
  const letter = document.querySelector('[data-activity-cover-letter]');
  if (letter) letter.textContent = city ? city.slice(0, 1).toLocaleUpperCase(LANGUAGE_META[language]?.locale || 'en-US') : 'A';

  const vampireImage = document.querySelector('[data-activity-cover-image]');
  if (vampireImage) {
    const isTurkish = language === 'tr';
    const source = isTurkish ? 'assets/vampire-villager-cover-v3.png' : 'assets/vampire-villager-cover-v2.png';
    if (vampireImage.dataset.coverSource !== source) {
      vampireImage.src = source;
      vampireImage.dataset.coverSource = source;
    }
    const title = document.querySelector('.activity-vampire-cover-title');
    if (title) title.hidden = isTurkish;
  }
}

const APP_THEMES = new Set(['aurora', 'black', 'navy', 'white', 'violet', 'custom']);
const CUSTOM_BG_KEY = 'teamsync_custom_bg';
const CUSTOM_ACCENT_KEY = 'teamsync_custom_accent';
const CUSTOM_BUTTON_KEY = 'teamsync_custom_button';
const CUSTOM_THEME_DEFAULTS = { bg: '#1a1130', accent: '#a855f7', button: '#8b5cf6' };
// Kendi tema paletini oluştururken hazır seçim sunmak için: her preset bir
// arka plan + o arka planla kontrast oluşturan bir vurgu rengi + buton rengi
// üçlüsü. Presetlerde vurgu ve buton rengi aynı tonda başlar; kullanıcı
// istediğinde butonu vurgudan bağımsız olarak ayrıca değiştirebilir.
const CUSTOM_THEME_PRESETS = [
  { id: 'blurple', name: 'Blurple', bg: '#1e1f22', accent: '#5865f2', button: '#4752c4' },
  { id: 'night', name: 'Gece', bg: '#2b2d31', accent: '#7289da', button: '#5865f2' },
  { id: 'light', name: 'Açık', bg: '#f2f3f5', accent: '#5865f2', button: '#4752c4' },
  { id: 'violetNeon', name: 'Mor Neon', bg: '#21152f', accent: '#a855f7', button: '#8b5cf6' },
  { id: 'berry', name: 'Berry Glow', bg: '#2a1628', accent: '#eb459e', button: '#d9428a' },
  { id: 'ocean', name: 'Okyanus', bg: '#102a43', accent: '#00b0f4', button: '#3ba7ff' },
  { id: 'mint', name: 'Mint Status', bg: '#102b24', accent: '#23a55a', button: '#1a8a4a' },
  { id: 'amber', name: 'Amber Club', bg: '#321b12', accent: '#f0a61a', button: '#e87924' },
  { id: 'rose', name: 'Rose Quartz', bg: '#321720', accent: '#f23f42', button: '#d83b43' },
  { id: 'graphite', name: 'Grafit', bg: '#18191c', accent: '#b5bac1', button: '#4e5058' },
  { id: 'lavender', name: 'Lavanta Açık', bg: '#f4f1fb', accent: '#7c5cff', button: '#6c4df6' },
  { id: 'aqua', name: 'Aqua Glass', bg: '#e9f7f6', accent: '#00a8a8', button: '#0e7490' },
  { id: 'forest', name: 'Orman Gece', bg: '#0d211c', accent: '#34d399', button: '#059669' },
  { id: 'sunset', name: 'Sunset Club', bg: '#2b1621', accent: '#ff6b9d', button: '#f97316' }
];

const BUILT_IN_THEME_PRESETS = [
  // bg/accent/button = style.css :root[data-theme="…"] içindeki --bg-dark /
  // --acc / --acc-btn; kart neyi gösteriyorsa arayüz onu uygular
  // (test/e2e/theme-presets.test.js).
  { id: 'aurora', theme: 'aurora', nameKey: 'settings.themeAurora', bg: '#20162b', accent: '#d05ca8', button: '#4f5fe0' },
  { id: 'black', theme: 'black', nameKey: 'settings.themeBlack', bg: '#0a0a0c', accent: '#8b8d98', button: '#a5a7b3' },
  { id: 'navy', theme: 'navy', nameKey: 'settings.themeNavy', bg: '#081426', accent: '#3b82f6', button: '#2563eb' },
  { id: 'white', theme: 'white', nameKey: 'settings.themeWhite', bg: '#f3f6fb', accent: '#2563eb', button: '#2563eb' },
  { id: 'violet', theme: 'violet', nameKey: 'settings.themeViolet', bg: '#f6f4fc', accent: '#8b5cf6', button: '#7c3aed' },
  { id: 'custom', theme: 'custom', nameKey: 'settings.themeCustom', bg: '#1a1130', accent: '#a855f7', button: '#8b5cf6', editor: true }
];

const THEME_PRESET_LABELS = {
  tr: { blurple: 'Blurple', night: 'Gece', light: 'Açık', violetNeon: 'Mor Neon', berry: 'Berry Parıltısı', ocean: 'Okyanus', mint: 'Nane', amber: 'Amber Kulüp', rose: 'Gül Kuvars', graphite: 'Grafit', lavender: 'Açık Lavanta', aqua: 'Aqua Cam', forest: 'Orman Gecesi', sunset: 'Gün Batımı' },
  en: { blurple: 'Blurple', night: 'Midnight', light: 'Light', violetNeon: 'Neon Violet', berry: 'Berry Glow', ocean: 'Ocean', mint: 'Mint', amber: 'Amber Club', rose: 'Rose Quartz', graphite: 'Graphite', lavender: 'Light Lavender', aqua: 'Aqua Glass', forest: 'Forest Night', sunset: 'Sunset Club' },
  de: { blurple: 'Blurple', night: 'Nacht', light: 'Hell', violetNeon: 'Neon-Violett', berry: 'Beerenlicht', ocean: 'Ozean', mint: 'Minze', amber: 'Bernstein', rose: 'Rosenquarz', graphite: 'Graphit', lavender: 'Helles Lavendel', aqua: 'Aqua-Glas', forest: 'Waldnacht', sunset: 'Sonnenuntergang' },
  es: { blurple: 'Blurple', night: 'Noche', light: 'Claro', violetNeon: 'Violeta Neón', berry: 'Brillo Baya', ocean: 'Océano', mint: 'Menta', amber: 'Club Ámbar', rose: 'Cuarzo Rosa', graphite: 'Grafito', lavender: 'Lavanda Clara', aqua: 'Cristal Aqua', forest: 'Noche de Bosque', sunset: 'Atardecer' },
  fr: { blurple: 'Blurple', night: 'Nuit', light: 'Clair', violetNeon: 'Violet Néon', berry: 'Éclat Baie', ocean: 'Océan', mint: 'Menthe', amber: 'Club Ambre', rose: 'Quartz Rose', graphite: 'Graphite', lavender: 'Lavande Claire', aqua: 'Verre Aqua', forest: 'Nuit Forêt', sunset: 'Coucher de soleil' },
  'pt-BR': { blurple: 'Blurple', night: 'Noite', light: 'Claro', violetNeon: 'Violeta Neon', berry: 'Brilho de Frutas', ocean: 'Oceano', mint: 'Menta', amber: 'Clube Âmbar', rose: 'Quartzo Rosa', graphite: 'Grafite', lavender: 'Lavanda Clara', aqua: 'Vidro Aqua', forest: 'Noite na Floresta', sunset: 'Pôr do Sol' },
  ru: { blurple: 'Blurple', night: 'Ночь', light: 'Светлая', violetNeon: 'Неоновый фиолетовый', berry: 'Ягодное сияние', ocean: 'Океан', mint: 'Мята', amber: 'Янтарь', rose: 'Розовый кварц', graphite: 'Графит', lavender: 'Светлая лаванда', aqua: 'Аква-стекло', forest: 'Лесная ночь', sunset: 'Закат' },
  ar: { blurple: 'Blurple', night: 'ليل', light: 'فاتح', violetNeon: 'بنفسجي نيون', berry: 'توهج التوت', ocean: 'المحيط', mint: 'نعناع', amber: 'عنبر', rose: 'كوارتز وردي', graphite: 'جرافيت', lavender: 'لافندر فاتح', aqua: 'زجاج مائي', forest: 'ليلة الغابة', sunset: 'غروب الشمس' },
  kk: { blurple: 'Blurple', night: 'Түн', light: 'Ашық', violetNeon: 'Неон күлгін', berry: 'Жидек жарқылы', ocean: 'Мұхит', mint: 'Жалбыз', amber: 'Кәріптас', rose: 'Раушан кварцы', graphite: 'Графит', lavender: 'Ашық лаванда', aqua: 'Аква шыны', forest: 'Орман түні', sunset: 'Күн батуы' },
  tk: { blurple: 'Blurple', night: 'Gije', light: 'Açyk', violetNeon: 'Neon gyrmyzy', berry: 'Miwe ýalkymy', ocean: 'Okean', mint: 'Nanä', amber: 'Amber', rose: 'Gül kwarsy', graphite: 'Grafit', lavender: 'Açyk lawanda', aqua: 'Aqua aýna', forest: 'Tokaý gijesi', sunset: 'Gün ýaşmagy' },
  mn: { blurple: 'Blurple', night: 'Шөнө', light: 'Цайвар', violetNeon: 'Неон ягаан', berry: 'Жимсний туяа', ocean: 'Далай', mint: 'Гаа', amber: 'Хув', rose: 'Ягаан кварц', graphite: 'Графит', lavender: 'Цайвар лаванда', aqua: 'Аква шил', forest: 'Ойн шөнө', sunset: 'Нар жаргах' },
  'zh-CN': { blurple: 'Blurple', night: '夜色', light: '浅色', violetNeon: '霓虹紫', berry: '莓果光', ocean: '海洋', mint: '薄荷', amber: '琥珀', rose: '玫瑰石英', graphite: '石墨', lavender: '浅薰衣草', aqua: '水光玻璃', forest: '森林之夜', sunset: '日落' },
  ja: { blurple: 'ブループル', night: 'ナイト', light: 'ライト', violetNeon: 'ネオンバイオレット', berry: 'ベリーグロー', ocean: 'オーシャン', mint: 'ミント', amber: 'アンバークラブ', rose: 'ローズクォーツ', graphite: 'グラファイト', lavender: 'ライトラベンダー', aqua: 'アクアグラス', forest: 'フォレストナイト', sunset: 'サンセット' }
};

function getUserTheme() {
  const saved = localStorage.getItem(USER_THEME_KEY);
  return APP_THEMES.has(saved) ? saved : 'aurora';
}

function getSimpleUiEnabled() {
  return localStorage.getItem(USER_SIMPLE_UI_KEY) !== '0';
}

function getMotionFxEnabled() {
  return localStorage.getItem(USER_MOTION_FX_KEY) === '1';
}

function applyMotionFx(enabled, persist = false) {
  const active = enabled === true;
  document.documentElement.dataset.motionFx = active ? '1' : '0';
  const input = document.getElementById('user-settings-motion-fx');
  if (input) input.checked = active;
  if (persist) localStorage.setItem(USER_MOTION_FX_KEY, active ? '1' : '0');
  return active;
}

function applySimpleUi(enabled, persist = false) {
  const active = enabled !== false;
  document.documentElement.dataset.simpleUi = active ? '1' : '0';
  const input = document.getElementById('user-settings-simple-ui');
  if (input) input.checked = active;
  if (persist) localStorage.setItem(USER_SIMPLE_UI_KEY, active ? '1' : '0');
  return active;
}

// Ayarlar penceresindeki tüm değişiklikler (tema, özel renkler, sade görünüm,
// ses seviyeleri, ses cihazları, dil, saat formatı, donanım hızlandırma)
// Kaydet'e basılmadan sadece önizleme olarak canlı uygulanır; localStorage'a
// yazılmaz. Pencere Kaydet'e basılmadan kapatılırsa burada son kaydedilmiş
// değerlere dönülür — aksi hâlde önizleme kalıcıymış gibi görünürdü
// (bkz. settings-v2-close ve Escape).
function revertUnsavedSettingsPreview() {
  // Hiç dokunulmadıysa geri alacak bir şey de yok: dil geri yükleme tüm
  // belgeyi tarıdığı için Ayarlar'ı her kapatışta bedava çalıştırmayalım.
  if (!settingsPreview.dirty) return;
  const hadMicPreview = settingsPreview.micDeviceId !== null;
  const hadSpeakerPreview = settingsPreview.speakerDeviceId !== null;
  const hadLanguagePreview = settingsPreview.language !== null;
  clearSettingsPreview();

  applySimpleUi(getSimpleUiEnabled());
  applyMotionFx(getMotionFxEnabled());
  const savedTheme = applyUserTheme(getUserTheme());
  if (savedTheme === 'custom') applyCustomThemeColors(getCustomThemeColors());

  applyMicrophoneVolume(readPercentPreference(USER_MIC_VOLUME_KEY), false);
  applySpeakerVolume(readPercentPreference(USER_SPEAKER_VOLUME_KEY), false);

  syncAudioDeviceSelects();
  if (hadSpeakerPreview) applySpeakerToAll();
  // Mikrofon önizlemesi akışı gerçekten değiştirdiği için kayıtlı cihaza
  // dönmek de akışı yeniden kurmayı gerektirir.
  if (hadMicPreview && (state.room || state.rawMicStream)) {
    setupLocalAudio().then(() => setupVUMeter()).catch(() => {});
  }

  if (hadLanguagePreview) applyUserLanguage(getSavedLanguage(), false);
  syncSettingsTimeFormatSelection();
  syncHardwareAccelerationCheckbox();
}

// Kayıtlı cihaz seçimlerini hem Ayarlar hem oda içindeki listelere yansıtır.
function syncAudioDeviceSelects() {
  const savedMic = localStorage.getItem(USER_MIC_DEVICE_KEY) || '';
  const savedSpeaker = localStorage.getItem(USER_SPEAKER_DEVICE_KEY) || '';
  [['user-mic-select', savedMic], ['mic-select', savedMic],
   ['user-speaker-select', savedSpeaker], ['speaker-select', savedSpeaker]].forEach(([id, value]) => {
    const select = document.getElementById(id);
    if (select && [...select.options].some(option => option.value === value)) select.value = value;
  });
}

function syncSettingsTimeFormatSelection() {
  const radio = document.querySelector(`input[name="settings-time-format"][value="${getSavedTimeFormat()}"]`);
  if (radio) radio.checked = true;
  updateSettingsTimePreview();
}

function syncHardwareAccelerationCheckbox() {
  const hwEl = document.getElementById('user-settings-hwaccel');
  if (!hwEl) return;
  delete hwEl.dataset.pendingValue;
  if (!window.electronAPI?.getHardwareAcceleration) return;
  window.electronAPI.getHardwareAcceleration().then(on => { hwEl.checked = !!on; }).catch(() => {});
}

function syncThemeSelection(theme = getUserTheme()) {
  const selected = APP_THEMES.has(theme) ? theme : 'aurora';
  const input = document.querySelector(`input[name="settings-theme"][value="${selected}"]`);
  if (input) input.checked = true;
  document.getElementById('settings-theme-custom-editor')?.classList.toggle('hidden', selected !== 'custom');
  if (typeof markActiveThemePreset === 'function') markActiveThemePreset(selected);
}

function hexLuminance(hex) {
  const c = (hex || '').replace('#', '');
  if (c.length !== 6) return 0;
  const chan = v => { const x = parseInt(v, 16) / 255; return x <= 0.04045 ? x / 12.92 : Math.pow((x + 0.055) / 1.055, 2.4); };
  return 0.2126 * chan(c.slice(0, 2)) + 0.7152 * chan(c.slice(2, 4)) + 0.0722 * chan(c.slice(4, 6));
}

function getCustomThemeColors() {
  const bg = localStorage.getItem(CUSTOM_BG_KEY) || CUSTOM_THEME_DEFAULTS.bg;
  const accent = localStorage.getItem(CUSTOM_ACCENT_KEY) || CUSTOM_THEME_DEFAULTS.accent;
  const button = localStorage.getItem(CUSTOM_BUTTON_KEY) || CUSTOM_THEME_DEFAULTS.button;
  return { bg, accent, button };
}

const CUSTOM_COLOR_SWATCHES = {
  bg: ['#071f1a', '#0b2a23', '#102b24', '#143b32', '#1a1130', '#21152f', '#2b1621', '#f2f3f5'],
  accent: ['#10b981', '#14b8a6', '#22c55e', '#34d399', '#06b6d4', '#3b82f6', '#a855f7', '#eb459e'],
  button: ['#059669', '#0d9488', '#16a34a', '#0f766e', '#0891b2', '#2563eb', '#8b5cf6', '#d946ef']
};

function syncCustomColorSwatchState(colors = getCustomThemeColors()) {
  document.querySelectorAll('[data-custom-swatches-for]').forEach(wrap => {
    const value = String(colors[wrap.dataset.customSwatchesFor] || '').toLowerCase();
    wrap.querySelectorAll('.settings-theme-color-swatch').forEach(swatch => {
      swatch.classList.toggle('active', swatch.dataset.color.toLowerCase() === value);
    });
  });
}

function renderCustomColorSwatches() {
  document.querySelectorAll('[data-custom-swatches-for]').forEach(wrap => {
    const role = wrap.dataset.customSwatchesFor;
    const colors = CUSTOM_COLOR_SWATCHES[role] || [];
    wrap.replaceChildren();
    colors.forEach(color => {
      const swatch = document.createElement('button');
      swatch.type = 'button';
      swatch.className = 'settings-theme-color-swatch';
      swatch.dataset.color = color;
      swatch.style.backgroundColor = color;
      swatch.title = color.toUpperCase();
      swatch.setAttribute('aria-label', color.toUpperCase());
      swatch.addEventListener('click', () => {
        const input = document.getElementById(`settings-custom-${role}`);
        if (!input) return;
        input.value = color;
        input.dispatchEvent(new Event('input', { bubbles: true }));
      });
      wrap.appendChild(swatch);
    });
  });
  syncCustomColorSwatchState();
}

// Renkleri :root'a canlı olarak uygular (önizleme dahil); persist=true iken
// localStorage'a yazar. Metin rengi arka planın luminansına göre otomatik
// seçilir, böylece açık bir arka plan seçilse bile yazılar okunaklı kalır.
// Buton rengi vurgu renginden bağımsız: butonlar üzerinden CSS var(--acc-btn)
// üzerinden okunur, diğer vurgular var(--acc) kullanmaya devam eder.
function applyCustomThemeColors({ bg, accent, button }, persist = false) {
  const root = document.documentElement.style;
  root.setProperty('--custom-bg', bg);
  root.setProperty('--custom-accent', accent);
  if (button) root.setProperty('--custom-button', button);
  const isLight = hexLuminance(bg) > 0.5;
  root.setProperty('--custom-text-main', isLight ? '#172033' : '#f5f5f5');
  root.setProperty('--custom-text-mut', isLight ? '#5b6472' : '#b7b2c4');
  root.setProperty('--custom-status-online', isLight ? '#2f7d62' : '#91bca5');
  syncCustomColorSwatchState({ bg, accent, button });
  if (persist) {
    localStorage.setItem(CUSTOM_BG_KEY, bg);
    localStorage.setItem(CUSTOM_ACCENT_KEY, accent);
    if (button) localStorage.setItem(CUSTOM_BUTTON_KEY, button);
  }
}

// Önizleme sırasında tema henüz localStorage'a yazılmamış olabilir; seçili
// kartı işaretlerken kaydedilmiş değeri değil, o an ekranda uygulanan temayı
// esas al.
function getActiveTheme() {
  const live = document.documentElement.dataset.theme;
  return APP_THEMES.has(live) ? live : getUserTheme();
}

// Aynı şekilde renkler de kaydedilmeden önce sadece editördeki inputlarda
// durur; kart eşleştirmesi bu canlı değerlerle yapılmalı.
function getEditorColors() {
  const stored = getCustomThemeColors();
  const read = (id, fallback) => {
    const value = document.getElementById(id)?.value;
    return PALETTE_HEX_RE.test(value || '') ? value.toLowerCase() : fallback.toLowerCase();
  };
  return {
    bg: read('settings-custom-bg', stored.bg),
    accent: read('settings-custom-accent', stored.accent),
    button: read('settings-custom-button', stored.button)
  };
}

function getThemePresetLabel(preset) {
  if (preset.nameKey) return t(preset.nameKey);
  const language = getUserLanguage();
  return THEME_PRESET_LABELS[language]?.[preset.id] || THEME_PRESET_LABELS.en[preset.id] || preset.name;
}

function getAllThemePresets() {
  const colors = getCustomThemeColors();
  return [
    ...BUILT_IN_THEME_PRESETS.map(preset => preset.id === 'custom' ? { ...preset, ...colors } : preset),
    ...CUSTOM_THEME_PRESETS
  ];
}

// Kullanıcının kendi kaydettiği paletler ve favoriye alınan palet kimlikleri.
// Favoriler hem hazır preset ızgarasında hem de kayıtlı paletlerde en öne alınır.
const SAVED_PALETTES_KEY = 'teamsync_saved_palettes';
const FAVORITE_PALETTES_KEY = 'teamsync_favorite_palettes';
const SAVED_PALETTES_MAX = 60;
const PALETTE_HEX_RE = /^#[0-9a-f]{6}$/i;

function readStoredList(key) {
  try {
    const parsed = JSON.parse(localStorage.getItem(key) || '[]');
    return Array.isArray(parsed) ? parsed : [];
  } catch { return []; }
}

function writeStoredList(key, list) {
  try { localStorage.setItem(key, JSON.stringify(list)); } catch { /* kota dolabilir, sessiz geç */ }
}

function getSavedPalettes() {
  return readStoredList(SAVED_PALETTES_KEY).filter(palette => palette
    && typeof palette.id === 'string'
    && PALETTE_HEX_RE.test(palette.bg || '')
    && PALETTE_HEX_RE.test(palette.accent || '')
    && PALETTE_HEX_RE.test(palette.button || ''));
}

function getFavoritePalettes() {
  return readStoredList(FAVORITE_PALETTES_KEY).filter(id => typeof id === 'string');
}

function isFavoritePalette(id) {
  return getFavoritePalettes().includes(id);
}

// Favori dizisinin kendi sırası korunur: en son favorilenen en başa geçer,
// favori olmayanlar kendi aralarındaki özgün sırayla arkada kalır.
function sortPalettesByFavorite(list) {
  const favorites = getFavoritePalettes();
  const rank = id => {
    const index = favorites.indexOf(id);
    return index === -1 ? Number.MAX_SAFE_INTEGER : index;
  };
  return list
    .map((preset, index) => ({ preset, index }))
    .sort((a, b) => rank(a.preset.id) - rank(b.preset.id) || a.index - b.index)
    .map(item => item.preset);
}

function toggleFavoritePalette(id) {
  // Kartlar baştan kurulduğu için klavyeyle yıldızlayan kullanıcının odağı
  // kaybolmasın: aynı paletin yıldızına geri veriyoruz.
  const active = document.activeElement;
  const keepFocus = active?.classList.contains('settings-theme-preset-star')
    && active.closest('.settings-theme-preset-swatch')?.dataset.presetId === id;
  const favorites = getFavoritePalettes();
  writeStoredList(FAVORITE_PALETTES_KEY, favorites.includes(id)
    ? favorites.filter(item => item !== id)
    : [id, ...favorites]);
  renderSavedPalettes();
  renderCustomThemePresets();
  if (keepFocus) {
    document.querySelector(`.settings-theme-preset-swatch[data-preset-id="${CSS.escape(id)}"] .settings-theme-preset-star`)?.focus();
  }
}

// Düzenleyicideki güncel renkleri isimlendirilmiş bir palet olarak saklar.
function saveCurrentPalette(rawName) {
  const current = getCustomThemeColors();
  const colors = {
    bg: document.getElementById('settings-custom-bg')?.value || current.bg,
    accent: document.getElementById('settings-custom-accent')?.value || current.accent,
    button: document.getElementById('settings-custom-button')?.value || current.button
  };
  const list = getSavedPalettes();
  const name = String(rawName || '').trim().slice(0, 24) || `${t('settings.themePaletteFallback')} ${list.length + 1}`;
  const palette = {
    id: `saved-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
    name,
    ...colors,
    savedAt: Date.now()
  };
  writeStoredList(SAVED_PALETTES_KEY, [palette, ...list].slice(0, SAVED_PALETTES_MAX));
  renderSavedPalettes();
  return palette;
}

function deleteSavedPalette(id) {
  writeStoredList(SAVED_PALETTES_KEY, getSavedPalettes().filter(palette => palette.id !== id));
  const favorites = getFavoritePalettes();
  if (favorites.includes(id)) writeStoredList(FAVORITE_PALETTES_KEY, favorites.filter(item => item !== id));
  renderSavedPalettes();
  renderCustomThemePresets();
}

// Bir paleti düzenleyiciye yazar, canlı uygular ve özel temaya geçer.
function applyPaletteToEditor({ bg, accent, button }) {
  const setValue = (id, value) => { const el = document.getElementById(id); if (el) el.value = value; };
  setValue('settings-custom-bg', bg);
  setValue('settings-custom-accent', accent);
  setValue('settings-custom-button', button);
  setValue('settings-custom-bg-hex', bg.toUpperCase());
  setValue('settings-custom-accent-hex', accent.toUpperCase());
  setValue('settings-custom-button-hex', button.toUpperCase());
  applyCustomThemeColors({ bg, accent, button });
  applyUserTheme('custom');
}

// Hazır preset / kayıtlı palet kartlarına basınca tema "custom"a geçtiği için
// eskiden "Kendi Temam" kartı seçili görünüyordu. Doğrusu: özel temadayken
// renkleri birebir tutan palet kartı seçili olsun; hiçbiri tutmuyorsa (kullanıcı
// renkleri elle değiştirmişse) seçim "Kendi Temam" kartına düşsün.
function markActiveThemePreset(theme = getActiveTheme()) {
  const colors = getEditorColors();
  const cards = Array.from(document.querySelectorAll('#settings-theme-presets .settings-theme-preset-swatch, #settings-saved-palettes .settings-theme-preset-swatch'));
  const matchesColors = card => card.dataset.presetBg === colors.bg
    && card.dataset.presetAccent === colors.accent
    && card.dataset.presetButton === colors.button;
  const paletteMatch = theme === 'custom'
    ? cards.find(card => card.dataset.presetKind !== 'builtin' && matchesColors(card))
    : null;
  cards.forEach(card => {
    const active = card.dataset.presetKind === 'builtin'
      ? card.dataset.presetTheme === theme && (theme !== 'custom' || !paletteMatch)
      : card === paletteMatch;
    card.classList.toggle('active', active);
  });
}

// Dil değişince preset adları, yıldız ve silme rozetlerinin ipuçları da
// yeniden çevrilmeli; kartları baştan kurmak tek elden en tutarlısı.
function refreshCustomThemePresetLabels() {
  renderCustomThemePresets();
  renderSavedPalettes();
}

// Kart içindeki rozetler (yıldız, çöp kutusu) <button> içinde yer aldığı için
// span + role="button" olarak kuruluyor; iç içe <button> geçersiz olurdu.
function createPaletteBadge({ className, icon, label, pressed, onActivate }) {
  const badge = document.createElement('span');
  badge.className = className;
  badge.innerHTML = uiIcon(icon, className.includes('-del') ? 11 : 13);
  badge.setAttribute('role', 'button');
  badge.tabIndex = 0;
  badge.title = label;
  badge.setAttribute('aria-label', label);
  if (pressed !== undefined) badge.setAttribute('aria-pressed', String(pressed));
  const activate = event => {
    event.preventDefault();
    event.stopPropagation();   // kartın "paleti uygula" tıklaması tetiklenmesin
    onActivate();
  };
  badge.addEventListener('click', activate);
  badge.addEventListener('keydown', event => {
    if (event.key === 'Enter' || event.key === ' ') activate(event);
  });
  return badge;
}

// Hazır presetler, yerleşik temalar ve kullanıcının kaydettiği paletler aynı
// kartı paylaşır; tek fark kaydedilmiş paletlerin silme rozeti olması.
function createPaletteCard(preset, kind) {
  const label = kind === 'saved' ? preset.name : getThemePresetLabel(preset);
  const btn = document.createElement('button');
  btn.type = 'button';
  btn.className = 'settings-theme-preset-swatch';
  btn.title = label;
  btn.setAttribute('aria-label', `${label} ${t('settings.themeUsePalette')}`);
  btn.dataset.presetId = preset.id;
  btn.dataset.presetKind = kind;
  if (preset.theme) btn.dataset.presetTheme = preset.theme;
  btn.dataset.presetBg = preset.bg.toLowerCase();
  btn.dataset.presetAccent = preset.accent.toLowerCase();
  btn.dataset.presetButton = preset.button.toLowerCase();

  const dot = document.createElement('span');
  dot.className = 'settings-theme-preset-dot';
  dot.style.background = `linear-gradient(135deg, ${preset.bg} 0 52%, ${preset.accent} 52% 77%, ${preset.button} 77%)`;

  const name = document.createElement('span');
  name.className = 'settings-theme-preset-name';
  name.textContent = label;

  const favorite = isFavoritePalette(preset.id);
  const star = createPaletteBadge({
    className: `settings-theme-preset-star${favorite ? ' active' : ''}`,
    icon: favorite ? 'starFilled' : 'star',
    label: t(favorite ? 'settings.themeUnfavorite' : 'settings.themeFavorite'),
    pressed: favorite,
    onActivate: () => toggleFavoritePalette(preset.id)
  });

  btn.append(dot, name, star);

  if (kind === 'saved') {
    btn.append(createPaletteBadge({
      className: 'settings-theme-preset-del',
      icon: 'x',
      label: t('settings.themeDeletePalette'),
      onActivate: () => deleteSavedPalette(preset.id)
    }));
  }

  btn.addEventListener('click', () => {
    markSettingsDirty();
    // "Kendi Temam" kartı kayıtlı özel renkleri gösterir; yalnızca temayı
    // "custom"a çevirmek, az önce önizlenen paletin renklerini bırakıyordu
    // (kart başka, ekran başka renk). Kartın renkleri düzenleyiciye yazılır.
    if (preset.theme && preset.theme !== 'custom') {
      applyUserTheme(preset.theme);
      return;
    }
    applyPaletteToEditor({ bg: preset.bg, accent: preset.accent, button: preset.button });
  });
  return btn;
}

function renderCustomThemePresets() {
  const wrap = document.getElementById('settings-theme-presets');
  if (!wrap) return;
  wrap.replaceChildren(...sortPalettesByFavorite(getAllThemePresets())
    .map(preset => createPaletteCard(preset, preset.theme ? 'builtin' : 'custom')));
  markActiveThemePreset();
}

function renderSavedPalettes() {
  const wrap = document.getElementById('settings-saved-palettes');
  if (!wrap) return;
  const palettes = sortPalettesByFavorite(getSavedPalettes());
  wrap.replaceChildren(...palettes.map(palette => createPaletteCard(palette, 'saved')));
  const block = document.getElementById('settings-saved-block');
  if (block) block.hidden = palettes.length === 0;
  markActiveThemePreset();
}

function initCustomThemeEditor() {
  renderCustomThemePresets();
  renderSavedPalettes();
  renderCustomColorSwatches();
  const { bg, accent, button } = getCustomThemeColors();
  const bgInput = document.getElementById('settings-custom-bg');
  const accentInput = document.getElementById('settings-custom-accent');
  const buttonInput = document.getElementById('settings-custom-button');
  const bgHex = document.getElementById('settings-custom-bg-hex');
  const accentHex = document.getElementById('settings-custom-accent-hex');
  const buttonHex = document.getElementById('settings-custom-button-hex');
  if (bgInput) bgInput.value = bg;
  if (accentInput) accentInput.value = accent;
  if (buttonInput) buttonInput.value = button;
  if (bgHex) bgHex.value = bg.toUpperCase();
  if (accentHex) accentHex.value = accent.toUpperCase();
  if (buttonHex) buttonHex.value = button.toUpperCase();
  applyCustomThemeColors({ bg, accent, button });
  markActiveThemePreset();

  const HEX_RE = /^#[0-9a-f]{6}$/i;
  const sync = () => {
    markSettingsDirty();
    const colors = { bg: bgInput?.value || bg, accent: accentInput?.value || accent, button: buttonInput?.value || button };
    applyCustomThemeColors(colors);
    if (getUserTheme() === 'custom' || document.documentElement.dataset.theme === 'custom') applyUserTheme('custom');
    else markActiveThemePreset();
  };
  bgInput?.addEventListener('input', () => { if (bgHex) bgHex.value = bgInput.value.toUpperCase(); sync(); });
  accentInput?.addEventListener('input', () => { if (accentHex) accentHex.value = accentInput.value.toUpperCase(); sync(); });
  buttonInput?.addEventListener('input', () => { if (buttonHex) buttonHex.value = buttonInput.value.toUpperCase(); sync(); });
  bgHex?.addEventListener('input', () => {
    const v = bgHex.value.trim();
    if (HEX_RE.test(v)) { if (bgInput) bgInput.value = v; sync(); }
  });
  accentHex?.addEventListener('input', () => {
    const v = accentHex.value.trim();
    if (HEX_RE.test(v)) { if (accentInput) accentInput.value = v; sync(); }
  });
  buttonHex?.addEventListener('input', () => {
    const v = buttonHex.value.trim();
    if (HEX_RE.test(v)) { if (buttonInput) buttonInput.value = v; sync(); }
  });

  const paletteName = document.getElementById('settings-palette-name');
  const paletteSave = document.getElementById('settings-palette-save');
  const storePalette = () => {
    const palette = saveCurrentPalette(paletteName?.value);
    if (paletteName) paletteName.value = '';
    showToast(`${palette.name} · ${t('settings.themePaletteSaved')}`, 'info');
  };
  paletteSave?.addEventListener('click', storePalette);
  paletteName?.addEventListener('keydown', event => {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    storePalette();
  });
}

function applyUserTheme(theme, persist = false) {
  const selected = APP_THEMES.has(theme) ? theme : 'aurora';
  document.documentElement.dataset.theme = selected;
  if (persist) {
    localStorage.setItem(USER_THEME_KEY, selected);
    if (selected === 'custom') {
      const bgInput = document.getElementById('settings-custom-bg');
      const accentInput = document.getElementById('settings-custom-accent');
      const buttonInput = document.getElementById('settings-custom-button');
      const current = getCustomThemeColors();
      applyCustomThemeColors({ bg: bgInput?.value || current.bg, accent: accentInput?.value || current.accent, button: buttonInput?.value || current.button }, true);
    }
  }
  syncThemeSelection(selected);
  // Önizlemede pencere zemini de düzenleyicideki (henüz kaydedilmemiş) renge uysun.
  const customBg = selected === 'custom' ? (persist ? getCustomThemeColors().bg : getEditorColors().bg) : null;
  window.electronAPI?.setWindowTheme?.(selected, persist, customBg);
  return selected;
}

function getSavedLanguage() {
  const saved = localStorage.getItem(USER_LANGUAGE_KEY);
  return SUPPORTED_LANGUAGES.includes(saved) ? saved : getSystemLanguage();
}

// Kayıtlı tercih yoksa (ilk açılış) sistem dilini kullan: Türkçe Windows'ta
// uygulama Türkçe açılsın. Önce tam eşleşme (pt-BR), sonra ana dil (pt-PT → pt-BR,
// es-MX → es); desteklenmiyorsa İngilizce.
function getSystemLanguage() {
  try {
    const wanted = (navigator.languages && navigator.languages.length ? navigator.languages : [navigator.language]).filter(Boolean);
    for (const tag of wanted) {
      const exact = SUPPORTED_LANGUAGES.find(lang => lang.toLowerCase() === String(tag).toLowerCase());
      if (exact) return exact;
      const base = String(tag).toLowerCase().split('-')[0];
      const byBase = SUPPORTED_LANGUAGES.find(lang => lang.toLowerCase().split('-')[0] === base);
      if (byBase) return byBase;
    }
  } catch (_) {}
  return 'en';
}

// Ayarlar'da seçilen dil Kaydet'e basılana kadar yalnızca önizlemedir; t() ve
// dili okuyan diğer her yer bu geçici değeri görmeli, yoksa arayüzün bir kısmı
// yeni, bir kısmı eski dilde kalırdı.
function getUserLanguage() {
  return settingsPreview.language || getSavedLanguage();
}

function hasCompleteLocaleCatalog(language) {
  const structured = I18N[language];
  const legacy = LEGACY_TEXT_BY_LOCALE[language];
  if (!structured || !legacy) return false;
  const hasOwn = (object, key) => Object.prototype.hasOwnProperty.call(object, key);
  const structuredComplete = Object.keys(I18N.en).every(key => hasOwn(structured, key));
  // Turkish is restored from the English display value after a language switch;
  // all other locales translate the original Turkish display value.
  const legacySource = Object.keys(LEGACY_TEXT_EN);
  const legacyComplete = legacySource.every(key => hasOwn(legacy, key));
  return structuredComplete && legacyComplete;
}

function t(key, vars) {
  const lang = getUserLanguage();
  const value = (I18N[lang] && I18N[lang][key]) || I18N.en[key] || I18N.tr[key] || key;
  if (!vars) return value;
  return Object.entries(vars).reduce((text, [name, replacement]) => text.replaceAll(`{${name}}`, String(replacement)), value);
}

function renderLanguageOptions() {
  const container = document.querySelector('.language-options');
  if (!container) return;
  const activeLanguage = getUserLanguage();
  const fragment = document.createDocumentFragment();

  const buildOption = (language) => {
    const meta = LANGUAGE_META[language];
    const label = document.createElement('label');
    label.className = 'language-option';
    const input = document.createElement('input');
    input.type = 'radio';
    input.name = 'settings-language';
    input.value = language;
    input.checked = language === activeLanguage;
    // renderLanguageOptions() re-runs (and replaces these nodes) every time the
    // language changes, so the change listener is bound here rather than once
    // at startup — otherwise clicking a language a second time would no-op.
    input.addEventListener('change', () => {
      if (!input.checked) return;
      // Önizleme; kalıcı yazma Kaydet'te (bkz. saveUserSettings).
      markSettingsDirty();
      applyUserLanguage(input.value, false);
    });
    const flag = document.createElement('span');
    flag.className = 'language-flag';
    flag.textContent = String(language).split('-')[0].toUpperCase(); // bayrak emojisi yerine dil kodu
    const copy = document.createElement('span');
    const name = document.createElement('strong');
    name.textContent = meta.name;
    const native = document.createElement('small');
    native.textContent = meta.native;
    copy.append(name, native);
    const mark = document.createElement('i');
    mark.innerHTML = (window.TSUI && window.TSUI.icon) ? window.TSUI.icon('check', 14, 2.5) : '';
    label.append(input, flag, copy, mark);
    return label;
  };

  const buildGroupTitle = (key, extraClass = '') => {
    const title = document.createElement('div');
    title.className = `language-group-title${extraClass ? ` ${extraClass}` : ''}`;
    title.textContent = t(key);
    return title;
  };

  const otherLanguages = SUPPORTED_LANGUAGES.filter(language => !DEVELOPED_LANGUAGES.includes(language));

  fragment.append(buildGroupTitle('settings.languageDevelopedGroup'));
  DEVELOPED_LANGUAGES.forEach(language => fragment.append(buildOption(language)));

  if (otherLanguages.length) {
    fragment.append(buildGroupTitle('settings.languageOtherGroup', 'language-group-title-warn'));
    otherLanguages.forEach(language => fragment.append(buildOption(language)));
  }

  container.replaceChildren(fragment);
}

function applyUserLanguage(language, persist = true) {
  const lang = SUPPORTED_LANGUAGES.includes(language) ? language : 'en';
  if (persist) {
    localStorage.setItem(USER_LANGUAGE_KEY, lang);
    settingsPreview.language = null;
  } else {
    settingsPreview.language = lang === getSavedLanguage() ? null : lang;
  }
  document.documentElement.lang = lang;
  document.querySelectorAll('[data-i18n]').forEach(el => {
    const value = (I18N[lang] && I18N[lang][el.dataset.i18n]) || I18N.en[el.dataset.i18n] || I18N.tr[el.dataset.i18n];
    if (value) el.textContent = value;
  });
  document.querySelectorAll('[data-i18n-placeholder]').forEach(el => {
    const value = (I18N[lang] && I18N[lang][el.dataset.i18nPlaceholder]) || I18N.en[el.dataset.i18nPlaceholder] || I18N.tr[el.dataset.i18nPlaceholder];
    if (value) el.placeholder = value;
  });
  document.querySelectorAll('[data-i18n-title]').forEach(el => {
    const value = (I18N[lang] && I18N[lang][el.dataset.i18nTitle]) || I18N.en[el.dataset.i18nTitle] || I18N.tr[el.dataset.i18nTitle];
    if (value) {
      el.title = value;
      el.setAttribute('aria-label', value);
    }
  });
  translateLegacyStaticUI(lang);
  // Tepsi menüsü / arka plan bildirimi renderer'ın localStorage'ını göremez.
  try { window.electronAPI?.setAppLanguage?.(lang); } catch (e) {}
  if (typeof refreshCustomThemePresetLabels === 'function') refreshCustomThemePresetLabels();
  // Bas-Konuş açıklaması gerçek tuşu adıyla içerir ({key}); data-i18n ile değil buradan yazılır.
  if (typeof syncPttKeyUi === 'function') syncPttKeyUi();
  refreshActivityCoverLocale();
  if (typeof window.refreshNameCityLocale === 'function') window.refreshNameCityLocale();
  // Focus controls are moved in and out of the DOM, so refresh their titles
  // after every locale change instead of leaving the previous locale behind.
  if (typeof updateFocusLockBtn === 'function') updateFocusLockBtn();
  if (typeof updateFocusFullscreenBtn === 'function') updateFocusFullscreenBtn();
  if (typeof updateFocusExitBtn === 'function') updateFocusExitBtn();
  if (typeof refreshFocusControlTitles === 'function') refreshFocusControlTitles();
  renderLanguageOptions();
  const createName = document.getElementById('create-name');
  if (createName && Object.values(I18N).map(locale => locale['menu.gameRoom']).includes(createName.value)) {
    createName.value = t('menu.gameRoom');
  }
  const selfName = document.querySelector('[data-uid="self"] .uname-text');
  if (selfName && state.myName) selfName.textContent = `${state.myName} (${t('common.you')})`;
  updateSettingsTimePreview();
  setMicTestButtonState(!!state.settingsMicTestActive);
  populateSettingsAudioDevices();
  refreshAudioDeviceDefaultLabels();
  window.TeamSyncMediaLibrary?.refresh();
  // Kabuk listeleri (sohbet listesi, Kişiler) metinlerini çizerken t() ile
  // yazar; dil değişince yeniden çizilmezse eski dilde kalıyorlardı.
  try { window.TSDM?.renderList?.(); window.TSFriends?.render?.(); window.TSCallSounds?.render?.(); } catch (e) { console.warn('[i18n] kabuk yeniden çizilemedi', e); }
}

// Oda içindeki cihaz listeleri (#mic-select / #speaker-select) odaya girilirken
// setupDeviceList() ile bir kez doldurulur ve dil değişiminde yeniden
// doldurulmaz; "Windows Varsayılanı" seçeneği bu yüzden sunucu kurulduğu andaki
// dilde takılı kalıyordu. Cihaz adları işletim sisteminden geldiği için sadece
// bu çevrilebilir seçeneğin metni tazelenir — liste ve seçim korunur.
function refreshAudioDeviceDefaultLabels() {
  [
    ['mic-select', 'settings.defaultMicrophone'],
    ['user-mic-select', 'settings.defaultMicrophone'],
    ['speaker-select', 'settings.defaultSpeaker'],
    ['user-speaker-select', 'settings.defaultSpeaker']
  ].forEach(([id, key]) => {
    const option = document.getElementById(id)?.querySelector('option[value=""]');
    if (option) option.textContent = t(key);
  });
}

function formatUserTime(value, formatOverride) {
  const date = value instanceof Date ? value : new Date(value);
  const lang = getUserLanguage();
  const format = formatOverride || getSavedTimeFormat();
  const options = { hour: '2-digit', minute: '2-digit' };
  if (format === '12') options.hour12 = true;
  if (format === '24') options.hour12 = false;
  const locale = format === 'auto' ? undefined : (LANGUAGE_META[lang]?.locale || LANGUAGE_META.en.locale);
  return date.toLocaleTimeString(locale, options);
}

function updateSettingsTimePreview() {
  const preview = document.getElementById('settings-time-preview');
  // Önizleme, henüz kaydedilmemiş seçimi gösterir; sohbetteki saatler
  // Kaydet'e basılana kadar eski formatta kalır.
  if (preview) preview.textContent = formatUserTime(new Date(), settingsPreview.timeFormat || getSavedTimeFormat());
}

function readPercentPreference(key, fallback = 100) {
  const stored = localStorage.getItem(key);
  if (stored === null || stored === '') return fallback;
  const value = Number(stored);
  return Number.isFinite(value) ? Math.min(100, Math.max(0, Math.round(value))) : fallback;
}

function updateSettingsRange(id, value) {
  const input = document.getElementById(id);
  const output = document.getElementById(`${id}-value`);
  const safeValue = Math.min(100, Math.max(0, Math.round(Number(value) || 0)));
  if (input) {
    input.value = String(safeValue);
    input.style.setProperty('--range-progress', `${safeValue}%`);
  }
  if (output) output.value = `${safeValue}%`;
}

function applyMicrophoneVolume(value, persist = true) {
  const percent = Math.min(100, Math.max(0, Math.round(Number(value) || 0)));
  if (persist) localStorage.setItem(USER_MIC_VOLUME_KEY, String(percent));
  updateSettingsRange('user-mic-volume', percent);
  if (state.micVolumeGainNode && state.gateAudioCtx && state.gateAudioCtx.state !== 'closed') {
    state.micVolumeGainNode.gain.setTargetAtTime(percent / 100, state.gateAudioCtx.currentTime, 0.02);
  }
}

function applySpeakerVolume(value, persist = true) {
  const percent = Math.min(100, Math.max(0, Math.round(Number(value) || 0)));
  if (persist) localStorage.setItem(USER_SPEAKER_VOLUME_KEY, String(percent));
  state.volume = percent / 100;
  updateSettingsRange('user-speaker-volume', percent);
  const roomSlider = document.getElementById('volslider');
  const roomValue = document.getElementById('volval');
  if (roomSlider) roomSlider.value = String(percent);
  if (roomValue) roomValue.textContent = `${percent}%`;
  state.peers.forEach((peer, peerId) => applyPeerVolume(peerId));
}

function fillAudioDeviceSelect(select, devices, kind, defaultLabel, savedValue) {
  if (!select) return;
  select.innerHTML = '';
  const defaultOption = document.createElement('option');
  defaultOption.value = '';
  defaultOption.textContent = defaultLabel;
  select.appendChild(defaultOption);
  devices.filter(device => device.kind === kind && device.deviceId && device.deviceId !== 'default').forEach((device, index) => {
    const option = document.createElement('option');
    option.value = device.deviceId;
    option.textContent = device.label || `${kind === 'audioinput' ? t('settings.microphone') : t('settings.speaker')} ${index + 1}`;
    select.appendChild(option);
  });
  if (savedValue && [...select.options].some(option => option.value === savedValue)) select.value = savedValue;
}

async function populateSettingsAudioDevices() {
  if (!navigator.mediaDevices || !navigator.mediaDevices.enumerateDevices) return;
  try {
    const devices = await navigator.mediaDevices.enumerateDevices();
    // Bekleyen (henüz kaydedilmemiş) seçim varsa liste yenilendiğinde de o korunur.
    const savedMic = getActiveMicDeviceId(document.getElementById('mic-select')?.value);
    const savedSpeaker = settingsPreview.speakerDeviceId !== null
      ? settingsPreview.speakerDeviceId
      : (localStorage.getItem(USER_SPEAKER_DEVICE_KEY) || document.getElementById('speaker-select')?.value || '');
    fillAudioDeviceSelect(document.getElementById('user-mic-select'), devices, 'audioinput', t('settings.defaultMicrophone'), savedMic);
    fillAudioDeviceSelect(document.getElementById('user-speaker-select'), devices, 'audiooutput', t('settings.defaultSpeaker'), savedSpeaker);
  } catch (error) {
    console.warn('Ayarlar ses cihazları listelenemedi:', error);
  }
}

function updateSettingsMicMeter(percent = 0) {
  const meter = document.getElementById('user-mic-meter');
  if (!meter) return;
  const safePercent = state.settingsMicTestActive ? Math.min(100, Math.max(0, percent)) : 0;
  const bars = meter.children;
  const activeCount = Math.round((safePercent / 100) * bars.length);
  // Kirli-kontrol: yanan çubuk sayısı değişmediyse hiçbir DOM yazımı yapma.
  // Bu fonksiyon VU döngüsünden saniyede 20 kez çağrılıyordu ve her çağrıda
  // tüm çubukları dolaşıp iki classList.toggle + bir setAttribute yazıyordu.
  if (meter.__lastActiveCount === activeCount) return;
  meter.__lastActiveCount = activeCount;
  const hotFrom = Math.round(bars.length * 0.82);
  for (let index = 0; index < bars.length; index++) {
    const bar = bars[index];
    bar.classList.toggle('active', index < activeCount);
    bar.classList.toggle('hot', index < activeCount && index >= hotFrom);
  }
  meter.setAttribute('aria-valuenow', String(Math.round(safePercent)));
}

function setMicTestButtonState(active) {
  const button = document.getElementById('user-mic-test');
  if (!button) return;
  button.classList.toggle('testing', active);
  button.textContent = t(active ? 'settings.stopMicTest' : 'settings.micTest');
}

function stopSettingsMicTest() {
  state.settingsMicTestRequestId = (state.settingsMicTestRequestId || 0) + 1;
  state.settingsMicTestActive = false;
  setMicTestButtonState(false);
  updateSettingsMicMeter(0);
  if (!state.settingsMicTestOwnsStream) return;
  state.settingsMicTestOwnsStream = false;
  // Test oda dışında başlatılmış ama bu arada bir odaya/aramaya girilmişse
  // akış artık aramanın mikrofonudur: kapatılırsa kullanıcı aramanın geri
  // kalanında herkese sessiz kalıyordu.
  if (state.room) return;
  state.audioSetupGeneration++;
  if (state.rawMicStream) state.rawMicStream.getTracks().forEach(track => track.stop());
  if (state.localStream) state.localStream.getTracks().forEach(track => track.stop());
  if (state.gateAudioCtx && state.gateAudioCtx.state !== 'closed') {
    try { state.gateAudioCtx.close(); } catch (error) {}
  }
  if (state.vuInterval) clearInterval(state.vuInterval);
  state.vuInterval = null;
  state.rawMicStream = null;
  state.localStream = null;
  state.processedStream = null;
  state.vuAnalyser = null;
  state.uiAnalyser = null;
  state.gateGainNode = null;
  state.micVolumeGainNode = null;
}

async function toggleSettingsMicTest() {
  if (state.settingsMicTestActive) {
    stopSettingsMicTest();
    return;
  }
  const ownedStream = !state.room && !state.rawMicStream;
  const requestId = (state.settingsMicTestRequestId || 0) + 1;
  state.settingsMicTestRequestId = requestId;
  state.settingsMicTestOwnsStream = ownedStream;
  try {
    if (!state.vuAnalyser) await setupLocalAudio();
    if (state.settingsMicTestRequestId !== requestId) return;
    state.settingsMicTestActive = true;
    setMicTestButtonState(true);
    setupVUMeter();
  } catch (error) {
    if (state.settingsMicTestRequestId !== requestId) return;
    state.settingsMicTestOwnsStream = false;
    showToast(t('settings.micPermissionError'), 'warn');
  }
}

function setSettingsPanel(name) {
  document.querySelectorAll('[data-settings-panel]').forEach(button => {
    button.classList.toggle('active', button.dataset.settingsPanel === name);
  });
  document.querySelectorAll('[data-settings-content]').forEach(panel => {
    panel.classList.toggle('active', panel.dataset.settingsContent === name);
  });
  if (name !== 'voice' && state.settingsMicTestActive) stopSettingsMicTest();
  if (name === 'media') window.TeamSyncMediaLibrary?.renderSettings();
  else window.releaseMediaLibrarySettingsUrls?.();
  if (name === 'profile') window.TSProfile?.renderEditor();
  if (name === 'activity') window.TSActivity?.renderSettings();
  if (name === 'account') renderAccountSettings();
  if (name === 'network') window.TSNetSettings?.open();
}

// Ayarlar > Hesap ve Cihaz: cihazın ayrıntıları, bulut kaydı, bu cihazdaki
// hesaplar ve etkin hesabın giriş kodu. Kod varsayılan olarak gizli durur.
let accountCodeCache = null;
let deviceInfoText = '';

function formatUserDateTime(value) {
  const date = value instanceof Date ? value : new Date(value);
  if (isNaN(date.getTime())) return '—';
  const locale = LANGUAGE_META[getUserLanguage()]?.locale || undefined;
  return `${date.toLocaleDateString(locale, { day: 'numeric', month: 'long', year: 'numeric' })} ${formatUserTime(date)}`;
}

// 40 haneli kimliği okunur dörtlü gruplara böler (kopyalama ham hâliyle yapılır).
function groupDeviceId(id) {
  return String(id || '').replace(/(.{4})(?=.)/g, '$1 ');
}

async function renderAccountSettings() {
  const api = window.electronAPI;
  const idEl = document.getElementById('settings-device-id');
  const codeEl = document.getElementById('settings-login-code');
  if (!idEl || !codeEl || !api || !api.getDeviceInfo) return;
  const accounts = window.TSAccounts;
  const isLegacy = (typeof state !== 'undefined') && state.accountKind === 'legacy';

  // Cihaz ayrıntıları
  let info = null;
  try { info = await api.getDeviceInfo(); } catch (e) {}
  const set = (id, text) => { const el = document.getElementById(id); if (el) el.textContent = text || '—'; };
  if (info) {
    idEl.dataset.raw = info.deviceId;
    idEl.textContent = groupDeviceId(info.deviceId);
    set('settings-device-name', info.deviceName);
    set('settings-device-os', [info.osName, info.osRelease && `(${info.osRelease})`, info.arch].filter(Boolean).join(' '));
    set('settings-device-cpu', info.cpu ? `${info.cpu} · ${t('settings.cpuCores', { n: info.cpuCores })}` : '');
    set('settings-device-ram', info.ramGb ? `${info.ramGb} GB` : '');
    set('settings-device-app', `${info.appVersion}${info.electronVersion ? ' · Electron ' + info.electronVersion : ''}`);
    set('settings-device-first', info.firstSeen ? formatUserDateTime(info.firstSeen) : '');
  }

  // Bulut kaydı: Supabase'deki satır gerçekten okunarak gösterilir.
  const cloudEl = document.getElementById('settings-device-cloud');
  let cloudText = t('settings.cloudNotRegistered');
  let cloudOk = false;
  if (isLegacy) {
    cloudText = t('settings.cloudLegacy');
  } else if (info && typeof supabaseClient !== 'undefined' && supabaseClient) {
    try {
      const { data } = await supabaseClient.from('device_accounts')
        .select('last_seen').eq('device_id', info.deviceId).order('last_seen', { ascending: false }).limit(1);
      if (data && data[0]) {
        cloudOk = true;
        cloudText = t('settings.cloudRegistered', { time: formatUserDateTime(data[0].last_seen) });
      }
    } catch (e) {}
  }
  if (cloudEl) {
    cloudEl.textContent = cloudText;
    cloudEl.classList.toggle('is-ok', cloudOk);
    cloudEl.classList.toggle('is-warn', !cloudOk);
  }

  deviceInfoText = info ? [
    `${t('settings.deviceId')}: ${info.deviceId}`,
    `${t('settings.deviceName')}: ${info.deviceName}`,
    `${t('settings.os')}: ${info.osName} (${info.osRelease}) ${info.arch}`,
    `${t('settings.cpu')}: ${info.cpu} (${t('settings.cpuCores', { n: info.cpuCores })})`,
    `${t('settings.ram')}: ${info.ramGb} GB`,
    `${t('settings.appVersion')}: ${info.appVersion} (Electron ${info.electronVersion})`,
    `${t('settings.firstSeen')}: ${info.firstSeen || '—'}`,
    `${t('settings.cloudStatus')}: ${cloudText}`
  ].join('\n') : '';

  // Bu cihazdaki hesaplar
  const listEl = document.getElementById('settings-device-accounts-list');
  const countEl = document.getElementById('settings-device-accounts');
  // Sayaç yalnızca sunucu hesabı yerlerini (en çok 3) sayar; eski tip
  // hesaplar bu sınıra dahil değildir ve ayrı başlık altında listelenir.
  if (countEl && accounts) countEl.textContent = t('settings.accountsServerCount', { n: accounts.count(), max: accounts.max });
  if (listEl && accounts) {
    const rows = await accounts.list().catch(() => []);
    listEl.innerHTML = '';
    const copyIcon = () => (window.TSUI && typeof window.TSUI.icon === 'function' && window.TSUI.icon('copy', 14))
      || '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>';
    const renderRow = acc => {
      const row = document.createElement('div');
      row.className = 'settings-device-account' + (acc.active ? ' is-active' : '');
      if (acc.active) row.setAttribute('aria-current', 'true');
      const main = document.createElement('div');
      main.className = 'settings-device-account-main';
      const name = document.createElement('strong');
      name.textContent = acc.name;
      const id = document.createElement('code');
      id.className = 'settings-device-account-id';
      id.textContent = acc.id || '—';
      id.title = acc.id || '';
      main.append(name, id);
      const badges = document.createElement('div');
      badges.className = 'settings-device-account-badges';
      if (acc.active) {
        const active = document.createElement('span');
        active.className = 'settings-account-active';
        active.textContent = t('settings.accountActive');
        badges.append(active);
      }
      const badge = document.createElement('span');
      badge.className = 'settings-account-kind kind-' + acc.kind;
      badge.textContent = t(acc.kind === 'code' ? 'settings.accountKindCode' : acc.kind === 'legacy' ? 'settings.accountKindLegacy' : 'settings.accountKindLocal');
      badges.append(badge);
      const copy = document.createElement('button');
      copy.type = 'button';
      copy.className = 'settings-icon-button settings-device-account-copy';
      copy.title = t('settings.copyAccountId');
      copy.setAttribute('aria-label', `${t('settings.copyAccountId')}: ${acc.id}`);
      copy.innerHTML = copyIcon();
      copy.disabled = !acc.id;
      copy.addEventListener('click', () => copySettingsText(acc.id));
      row.append(main, badges, copy);
      return row;
    };
    const group = (titleKey, items) => {
      if (!items.length) return;
      const head = document.createElement('div');
      head.className = 'settings-device-accounts-group';
      head.textContent = t(titleKey);
      listEl.append(head, ...items.map(renderRow));
    };
    group('settings.accountsServer', rows.filter(acc => acc.kind !== 'legacy'));
    group('settings.accountsLegacyHead', rows.filter(acc => acc.kind === 'legacy'));
  }

  // Giriş kodu: eski tip hesapta kod yoktur, yerine buluta taşıma sunulur.
  document.getElementById('settings-login-code-cloud')?.classList.toggle('hidden', isLegacy);
  document.getElementById('settings-login-code-legacy')?.classList.toggle('hidden', !isLegacy);
  accountCodeCache = null;
  codeEl.classList.add('is-masked');
  codeEl.textContent = '•'.repeat(32);
  const toggle = document.getElementById('settings-login-code-toggle');
  if (toggle) { toggle.setAttribute('data-i18n', 'settings.show'); toggle.textContent = t('settings.show'); }
  if (!isLegacy && accounts) {
    try { accountCodeCache = await api.getAccountCode(accounts.currentSlot()); } catch (e) { accountCodeCache = null; }
  }
  // Mesaj yedeği kartı (js/msg-backup.js).
  if (window.TSBackup) window.TSBackup.renderCard();
}

// Giriş kodu: Hesap ve Cihaz ile Bağlantılar > Yeni cihaz bağlama aynı önbelleği
// ve aynı göster/gizle mantığını kullanır (js/net-settings.js).
async function loadAccountCode() {
  accountCodeCache = null;
  const api = window.electronAPI;
  if (!api || !api.getAccountCode || !window.TSAccounts || state.accountKind !== 'cloud') return false;
  try { accountCodeCache = await api.getAccountCode(window.TSAccounts.currentSlot()); } catch (e) { accountCodeCache = null; }
  return !!accountCodeCache;
}

function setLoginCodeVisible(codeEl, button, show) {
  if (!codeEl) return;
  const visible = !!show && !!accountCodeCache;
  codeEl.classList.toggle('is-masked', !visible);
  codeEl.textContent = visible ? accountCodeCache : '•'.repeat(32);
  if (button) {
    const key = visible ? 'settings.hide' : 'settings.show';
    button.setAttribute('data-i18n', key);
    button.textContent = t(key);
  }
}

window.TSAccountCode = {
  load: loadAccountCode,
  has: () => !!accountCodeCache,
  copy: () => copySettingsText(accountCodeCache),
  setVisible: setLoginCodeVisible,
  toggle: (codeEl, button) => setLoginCodeVisible(codeEl, button, !!codeEl && codeEl.classList.contains('is-masked'))
};

function copySettingsText(text) {
  if (!text) return;
  navigator.clipboard.writeText(text)
    .then(() => showToast(t('settings.copied'), 'ok'))
    .catch(() => showToast(t('settings.copyFailed'), 'danger'));
}

function initAccountSettings() {
  document.getElementById('settings-device-id-copy')?.addEventListener('click', () => {
    const raw = document.getElementById('settings-device-id')?.dataset.raw || '';
    if (/^[0-9a-f]{40}$/.test(raw)) copySettingsText(raw);
  });
  document.getElementById('settings-device-copy-all')?.addEventListener('click', () => copySettingsText(deviceInfoText));
  document.getElementById('settings-migrate-legacy')?.addEventListener('click', async (e) => {
    const btn = e.currentTarget;
    const pending = window.showConfirm(t('settings.migrateLegacy'),
      t('settings.migrateConfirm', { name: state.myName || 'Anonim', id: state.friendId || '—' }), { danger: false });
    // Madde madde açıklama ortalanınca okunmuyor; yalnızca bu onay için sola hizala.
    const confirmMsg = document.getElementById('generic-confirm-message');
    if (confirmMsg) confirmMsg.style.textAlign = 'left';
    const ok = await pending;
    if (confirmMsg) confirmMsg.style.textAlign = '';
    if (!ok || !window.TSAccounts) return;
    btn.disabled = true;
    try {
      await window.TSAccounts.migrateLegacy();
      showToast(t('settings.migrateDone'), 'ok');
      await renderAccountSettings();
    } catch (err) {
      showToast(t('settings.migrateFailed') + (err && err.message ? err.message : err), 'danger');
    } finally {
      btn.disabled = false;
    }
  });
  document.getElementById('settings-login-code-copy')?.addEventListener('click', () => copySettingsText(accountCodeCache));
  document.getElementById('settings-login-code-toggle')?.addEventListener('click', (e) => {
    const codeEl = document.getElementById('settings-login-code');
    if (!codeEl || !accountCodeCache) return;
    window.TSAccountCode.toggle(codeEl, e.currentTarget);
  });
}

function openUserSettings(panel = 'general') {
  const modal = document.getElementById('settings-modal');
  if (!modal) return;
  // Pencere Kaydet'e basılmadan başka bir yoldan kapatıldıysa önizleme hâlâ
  // ekranda olabilir; her açılışta kayıtlı değerlerden başla.
  if (settingsPreview.dirty) revertUnsavedSettingsPreview();
  modal.classList.remove('hidden');
  setSettingsPanel(panel);

  const profileName = document.getElementById('settings-profile-name');
  const profile = (() => {
    try { return JSON.parse(localStorage.getItem('teamsync_profile') || '{}'); } catch (e) { return {}; }
  })();
  if (profileName) profileName.textContent = (typeof state !== 'undefined' && state.myName) || profile.name || 'SkyBuddi';

  document.getElementById('user-turn-url').value = localStorage.getItem('teamsync_turn_url') || '';
  document.getElementById('user-turn-user').value = localStorage.getItem('teamsync_turn_user') || '';
  document.getElementById('user-turn-pass').value = localStorage.getItem('teamsync_turn_pass') || '';
  syncDnsProviderSelect();
  document.getElementById('user-settings-ptt').checked = localStorage.getItem('teamsync_ptt_enabled') === '1';
  if (typeof syncPttKeyUi === 'function') syncPttKeyUi();
  const noiseSuppressionEl = document.getElementById('user-settings-noise-suppression');
  if (noiseSuppressionEl) noiseSuppressionEl.checked = localStorage.getItem(USER_NOISE_SUPPRESSION_KEY) !== '0';
  document.getElementById('user-quality-select').value = localStorage.getItem(USER_QUALITY_KEY) || document.getElementById('quality-select').value || 'medium';
  document.getElementById('user-stream-fps').value = localStorage.getItem(USER_STREAM_FPS_KEY) || '30';
  document.getElementById('user-stream-previews').checked = localStorage.getItem(USER_STREAM_PREVIEWS_KEY) !== '0';
  document.getElementById('user-share-system-audio').checked = localStorage.getItem(USER_SHARE_SYSTEM_AUDIO_KEY) === '1';
  applyMicrophoneVolume(readPercentPreference(USER_MIC_VOLUME_KEY), false);
  applySpeakerVolume(readPercentPreference(USER_SPEAKER_VOLUME_KEY), false);
  populateSettingsAudioDevices();

  const language = getUserLanguage();
  const languageRadio = document.querySelector(`input[name="settings-language"][value="${language}"]`);
  if (languageRadio) languageRadio.checked = true;
  applySimpleUi(getSimpleUiEnabled());
  applyMotionFx(getMotionFxEnabled());
  syncThemeSelection();
  syncAudioDeviceSelects();
  syncSettingsTimeFormatSelection();
  syncHardwareAccelerationCheckbox();
}

// --- Şifreli DNS (DoH) seçicisi ----------------------------------------------
// Ayar main sürecinde settings.json'da tutulur (localStorage değil), çünkü
// app.configureHostResolver() main süreçte ve renderer açılmadan önce
// uygulanmalı. Seçim anında geçerli olur; yeniden başlatma gerekmez.
const DNS_PROVIDER_DESC_KEYS = {
  cloudflare: 'settings.dnsDescCloudflare',
  quad9: 'settings.dnsDescQuad9',
  google: 'settings.dnsDescGoogle',
  system: 'settings.dnsDescSystem'
};

function updateDnsProviderDesc() {
  const sel = document.getElementById('user-dns-provider');
  const desc = document.getElementById('dns-provider-desc');
  if (!sel || !desc) return;
  desc.textContent = t(DNS_PROVIDER_DESC_KEYS[sel.value] || DNS_PROVIDER_DESC_KEYS.cloudflare);
}

function syncDnsProviderSelect() {
  const sel = document.getElementById('user-dns-provider');
  if (!sel) return;
  if (!sel.dataset.bound) {
    sel.dataset.bound = '1';
    sel.addEventListener('change', () => {
      updateDnsProviderDesc();
      if (!window.electronAPI?.setDnsProvider) return;
      window.electronAPI.setDnsProvider(sel.value)
        .then(ok => { if (ok) showToast(t('toast.dnsApplied'), 'info'); })
        .catch(() => {});
    });
  }
  if (window.electronAPI?.getDnsProvider) {
    window.electronAPI.getDnsProvider()
      .then(p => { if (p) sel.value = p; updateDnsProviderDesc(); })
      .catch(() => updateDnsProviderDesc());
  } else {
    updateDnsProviderDesc();
  }
}

async function saveUserSettings() {
  const turnUrl = document.getElementById('user-turn-url').value.trim();
  const turnUser = document.getElementById('user-turn-user').value.trim();
  const turnPass = document.getElementById('user-turn-pass').value.trim();
  const pttEnabled = document.getElementById('user-settings-ptt').checked;
  const noiseSuppressionEnabled = document.getElementById('user-settings-noise-suppression')?.checked !== false;
  const quality = document.getElementById('user-quality-select').value;
  const streamFps = document.getElementById('user-stream-fps').value;
  const showStreamPreviews = document.getElementById('user-stream-previews').checked;
  const shareSystemAudio = document.getElementById('user-share-system-audio').checked;
  const theme = document.querySelector('input[name="settings-theme"]:checked')?.value || getUserTheme();
  const simpleUi = document.getElementById('user-settings-simple-ui')?.checked !== false;
  const motionFx = document.getElementById('user-settings-motion-fx')?.checked === true;

  localStorage.setItem('teamsync_turn_url', turnUrl);
  localStorage.setItem('teamsync_turn_user', turnUser);
  localStorage.setItem('teamsync_turn_pass', turnPass);
  localStorage.setItem('teamsync_ptt_enabled', pttEnabled ? '1' : '0');
  localStorage.setItem(USER_NOISE_SUPPRESSION_KEY, noiseSuppressionEnabled ? '1' : '0');
  localStorage.setItem(USER_QUALITY_KEY, quality);
  localStorage.setItem(USER_STREAM_FPS_KEY, streamFps);
  localStorage.setItem(USER_STREAM_PREVIEWS_KEY, showStreamPreviews ? '1' : '0');
  localStorage.setItem(USER_SHARE_SYSTEM_AUDIO_KEY, shareSystemAudio ? '1' : '0');
  applySimpleUi(simpleUi, true);
  applyMotionFx(motionFx, true);
  applyUserTheme(theme, true);
  applyMicrophoneVolume(document.getElementById('user-mic-volume').value, true);
  applySpeakerVolume(document.getElementById('user-speaker-volume').value, true);

  // Ses cihazları, dil ve saat formatı da yalnızca burada kalıcı olur;
  // pencere açıkken yapılan seçimler o ana kadar sadece önizlemeydi.
  // Listeler henüz doldurulmadıysa (enumerateDevices tamamlanmadan Kaydet'e
  // basılırsa) boş bir değer yazıp kayıtlı cihazı silmeyelim.
  const micSelect = document.getElementById('user-mic-select');
  const speakerSelect = document.getElementById('user-speaker-select');
  if (micSelect?.options.length) {
    if (micSelect.value) localStorage.setItem(USER_MIC_DEVICE_KEY, micSelect.value);
    else localStorage.removeItem(USER_MIC_DEVICE_KEY);
  }
  if (speakerSelect?.options.length) {
    if (speakerSelect.value) localStorage.setItem(USER_SPEAKER_DEVICE_KEY, speakerSelect.value);
    else localStorage.removeItem(USER_SPEAKER_DEVICE_KEY);
  }

  const timeFormat = document.querySelector('input[name="settings-time-format"]:checked')?.value || getSavedTimeFormat();
  localStorage.setItem(USER_TIME_FORMAT_KEY, timeFormat);
  const language = document.querySelector('input[name="settings-language"]:checked')?.value || getUserLanguage();

  // Donanım hızlandırma main sürecinde (settings.json) tutulur.
  const hwEl = document.getElementById('user-settings-hwaccel');
  const hwPending = hwEl && hwEl.dataset.pendingValue;
  if (hwPending && window.electronAPI?.setHardwareAcceleration) {
    window.electronAPI.setHardwareAcceleration(hwPending === '1');
    delete hwEl.dataset.pendingValue;
    showToast(t('settings.hwSaved'), 'info');
  }

  clearSettingsPreview();
  // Seçilen dil, DEĞİŞMEMİŞ GÖRÜNSE BİLE açıkça kaydedilir. getSavedLanguage()
  // kayıt yokken sistem dilini döndürüyor; bu yüzden hiç dil seçmemiş bir kullanıcı
  // Ayarlar'dan o dili seçip Kaydet'e bastığında karşılaştırma eşit çıkıyor
  // ve tercih localStorage'a HİÇ yazılmıyordu: seçim, varsayılanın değiştiği ilk
  // gün (başka bir cihaz/sürüm, farklı sistem dili) sessizce kayboluyordu.
  // Belgeyi yeniden çevirmek ise pahalı; o yalnızca dil gerçekten değiştiyse yapılır.
  if (language !== getSavedLanguage()) applyUserLanguage(language, true);
  else localStorage.setItem(USER_LANGUAGE_KEY, language);
  syncAudioDeviceSelects();
  applySpeakerToAll();
  updateSettingsTimePreview();

  // Oda içindeki eski çalışma yolları bu alanları kullanıyor; görünür ayar
  // merkezindeki değerlerle eşit tutarak mevcut ses/ağ davranışını koru.
  document.getElementById('turn-url').value = turnUrl;
  document.getElementById('turn-user').value = turnUser;
  document.getElementById('turn-pass').value = turnPass;
  document.getElementById('settings-ptt').checked = pttEnabled;
  document.getElementById('quality-select').value = quality;
  if (typeof state !== 'undefined' && state.room) applyPttMode(pttEnabled);
  await applyRoomNoiseSuppression(noiseSuppressionEnabled);

  const status = document.getElementById('settings-save-status');
  if (status) {
    status.textContent = t('settings.saved');
    setTimeout(() => {
      if (status) status.textContent = t('settings.savedLocally');
    }, 1800);
  }
  // Ayarlar onayı seçili temanın vurgu rengini kullanır: sabit yeşil "ok"
  // çubuğu mor/beyaz gibi temalarda arayüzden kopuk duruyordu.
  showToast(t('settings.saved'), 'info');
  // Kaydedince pencere kapanır. Önizlemeler artık kalıcı olduğundan
  // revertUnsavedSettingsPreview çağrılmaz; yalnızca mikrofon testi ve medya
  // önizleme adresleri serbest bırakılır (Kapat düğmesiyle aynı temizlik).
  stopSettingsMicTest();
  window.releaseMediaLibrarySettingsUrls?.();
  document.getElementById('settings-modal')?.classList.add('hidden');
}

function initUserSettings() {
  // Ayarlar hem ana menüden hem oda içinden açılır. Modal başlangıçta #app
  // altında tanımlı; #app ana menüde gizli olduğundan body'ye portal edilmelidir.
  const settingsModal = document.getElementById('settings-modal');
  if (settingsModal && settingsModal.parentElement !== document.body) document.body.appendChild(settingsModal);
  state.useAI = localStorage.getItem(USER_NOISE_SUPPRESSION_KEY) !== '0';
  // RNNoise artık sunucu/oda politikası değil, kişisel ses ayarıdır.
  // Eski kurulumlardan kalan oda ve katıl ekranı kontrollerini göstermeyip
  // tek kaynağı normal Ayarlar > Ses panelinde tutuyoruz.
  ['join-useAI', 'create-useAI'].forEach(id => {
    const input = document.getElementById(id);
    const option = input?.closest('.premium-option');
    // DOM dışına çıkarmıyoruz; eski olay bağlayıcıları bu referansları
    // kullanıyor. Görsel olarak gizleyip kişisel ayarı tek kaynak tutuyoruz.
    if (option) option.style.display = 'none';
  });
  const legacyFounderNoise = document.getElementById('founder-noise-suppression');
  if (legacyFounderNoise) {
    const row = legacyFounderNoise.closest('div[style*="justify-content"]');
    if (row) {
      row.style.display = 'none';
      if (row.nextElementSibling) row.nextElementSibling.style.display = 'none';
    }
  }
  renderLanguageOptions();
  initCustomThemeEditor();
  applySimpleUi(getSimpleUiEnabled());
  applyMotionFx(getMotionFxEnabled());
  applyUserTheme(getUserTheme());
  applyUserLanguage(getUserLanguage(), false);
  const quality = localStorage.getItem(USER_QUALITY_KEY);
  if (quality && document.getElementById('quality-select')) document.getElementById('quality-select').value = quality;
  applyMicrophoneVolume(readPercentPreference(USER_MIC_VOLUME_KEY), false);
  applySpeakerVolume(readPercentPreference(USER_SPEAKER_VOLUME_KEY), false);

  document.querySelectorAll('[data-settings-panel]').forEach(button => {
    button.addEventListener('click', () => setSettingsPanel(button.dataset.settingsPanel));
  });
  document.getElementById('menu-settings')?.addEventListener('click', () => openUserSettings('general'));
  document.getElementById('settings')?.addEventListener('click', () => openUserSettings('general'));
  document.getElementById('settings-v2-close')?.addEventListener('click', () => {
    stopSettingsMicTest();
    window.releaseMediaLibrarySettingsUrls?.();
    revertUnsavedSettingsPreview();
    document.getElementById('settings-modal').classList.add('hidden');
  });
  document.getElementById('settings-v2-save')?.addEventListener('click', saveUserSettings);
  initAccountSettings();
  document.getElementById('user-mic-test')?.addEventListener('click', toggleSettingsMicTest);
  // Aşağıdaki kontroller yalnızca canlı önizleme yapar; kalıcı yazma
  // saveUserSettings() içindedir (bkz. settingsPreview).
  document.getElementById('user-mic-volume')?.addEventListener('input', event => {
    markSettingsDirty();
    applyMicrophoneVolume(event.target.value, false);
  });
  document.getElementById('user-speaker-volume')?.addEventListener('input', event => {
    markSettingsDirty();
    applySpeakerVolume(event.target.value, false);
  });
  document.getElementById('user-mic-select')?.addEventListener('change', async event => {
    markSettingsDirty();
    settingsPreview.micDeviceId = event.target.value;
    if (state.room || state.rawMicStream) {
      await setupLocalAudio();
      setupVUMeter();
    }
  });
  document.getElementById('user-speaker-select')?.addEventListener('change', event => {
    markSettingsDirty();
    settingsPreview.speakerDeviceId = event.target.value;
    applySpeakerToAll();
  });
  document.getElementById('user-broadcast-advanced-toggle')?.addEventListener('click', event => {
    const button = event.currentTarget;
    const expanded = button.getAttribute('aria-expanded') !== 'true';
    button.setAttribute('aria-expanded', String(expanded));
    document.getElementById('user-broadcast-advanced')?.classList.toggle('hidden', !expanded);
  });

  // Not: settings-language radio'larının change dinleyicisi artık
  // renderLanguageOptions() içinde her oluşturulduklarında bağlanıyor (bkz.
  // buildOption) — applyUserLanguage() dil değişiminde bu düğümleri yeniden
  // oluşturduğu için burada tek seferlik bağlama eskiyen düğümlere kalırdı.
  document.querySelectorAll('input[name="settings-time-format"]').forEach(radio => {
    radio.addEventListener('change', () => {
      if (!radio.checked) return;
      markSettingsDirty();
      settingsPreview.timeFormat = radio.value;
      updateSettingsTimePreview();
    });
  });
  document.querySelectorAll('input[name="settings-theme"]').forEach(radio => {
    radio.addEventListener('change', () => {
      if (!radio.checked) return;
      markSettingsDirty();
      applyUserTheme(radio.value);
    });
  });
  document.getElementById('user-settings-simple-ui')?.addEventListener('change', event => {
    markSettingsDirty();
    applySimpleUi(event.target.checked);
  });
  document.getElementById('user-settings-motion-fx')?.addEventListener('change', event => {
    markSettingsDirty();
    applyMotionFx(event.target.checked);
  });

  const hwEl = document.getElementById('user-settings-hwaccel');
  if (hwEl && window.electronAPI && window.electronAPI.setHardwareAcceleration) {
    // Donanım hızlandırma main sürecinde saklanır; kutuyu işaretlemek tek
    // başına yazmaz, seçim Kaydet'e kadar burada bekletilir.
    hwEl.addEventListener('change', e => {
      markSettingsDirty();
      hwEl.dataset.pendingValue = e.target.checked ? '1' : '0';
    });
  }
  if (navigator.mediaDevices && !state.settingsDeviceChangeHooked) {
    state.settingsDeviceChangeHooked = true;
    navigator.mediaDevices.addEventListener('devicechange', populateSettingsAudioDevices);
  }
  if (!state.legacyI18nObserver) {
    state.legacyI18nObserver = new MutationObserver(mutations => {
      const language = getUserLanguage();
      mutations.forEach(mutation => {
        if (mutation.type === 'attributes') {
          translateLegacyStaticUI(language, mutation.target);
          return;
        }
        mutation.addedNodes.forEach(node => translateLegacyStaticUI(language, node));
      });
    });
    state.legacyI18nObserver.observe(document.body, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ['title', 'placeholder']
    });
  }
  document.addEventListener('keydown', e => {
    if (e.code === 'Escape' && !document.getElementById('settings-modal')?.classList.contains('hidden')) {
      stopSettingsMicTest();
      window.releaseMediaLibrarySettingsUrls?.();
      revertUnsavedSettingsPreview();
      document.getElementById('settings-modal').classList.add('hidden');
    }
  });
}

window.t = t;
window.applyUserLanguage = applyUserLanguage;
window.formatUserTime = formatUserTime;
window.openUserSettings = openUserSettings;
document.addEventListener('DOMContentLoaded', initUserSettings);
// Oda dosya kartlarına bağlıydı ama DM önizlemesi (sohbete hiç katılmadan
// arkadaşa dosya göndermek) de aynı modalı kullanıyor; bu yüzden odadan
// bağımsız, uygulama açılışında bir kez kurulur.
document.addEventListener('DOMContentLoaded', initFilePreviewModal);

function bindUI() {
  const mic = document.getElementById('mic');
  const deaf = document.getElementById('deaf');
  const share = document.getElementById('share');
  const rec = document.getElementById('rec');
  const vol = document.getElementById('vol');
  const volpop = document.getElementById('volpop');
  const volslider = document.getElementById('volslider');
  const volval = document.getElementById('volval');
  const leave = document.getElementById('leave');

  const micThresh = document.getElementById('mic-thresh');
  if (micThresh) {
    // Kaydırıcı gerçek eşikten başlar (eskiden 20 gösterip eşik 3'tü: ilk
    // dokunuşta eşik 3→~20 sıçrayıp sessiz konuşmayı kesiyordu) ve kaydedilir.
    const savedThresh = parseInt(localStorage.getItem('teamsync_mic_threshold'), 10);
    if (Number.isFinite(savedThresh) && savedThresh >= 0 && savedThresh <= 100) state.micThreshold = savedThresh;
    micThresh.value = String(state.micThreshold);
    micThresh.addEventListener('input', e => {
      const v = parseInt(e.target.value, 10);
      if (!Number.isFinite(v)) return;
      state.micThreshold = v;
      try { localStorage.setItem('teamsync_mic_threshold', String(v)); } catch (err) {}
    });
  }

  const echoShield = document.getElementById('echo-shield');
  if (echoShield) {
    state.echoShield = localStorage.getItem('teamsync_echo_shield') === '1';
    echoShield.checked = state.echoShield;
    echoShield.onchange = () => {
      state.echoShield = echoShield.checked;
      localStorage.setItem('teamsync_echo_shield', state.echoShield ? '1' : '0');
      showToast(state.echoShield
        ? t('toast.echoShieldOn')
        : t('toast.echoShieldOff'), 'info');
    };
  }

  mic.addEventListener('click', () => {
    if (state.serverMuted) {
      // Kurucu kendi susturmasını kaldırabilir (örn. susturulup sonra kurucu
      // yapılan biri). Sıradan oyuncu kaldıramaz.
      if (state.isRoomFounder) {
        state.serverMuted = false;
        if (state.serverMutedIds) state.serverMutedIds.delete(state.myId);
        broadcast({ type: 'force_unmute', targetId: state.myId });
        applyMicState();
        playSound('on');
        showToast(t('toast.selfUnmuted'), 'ok');
        return;
      }
      showToast(t('toast.mutedByFounderCannotUnmute'), 'danger');
      return;
    }

    if (state.pttMode) {
      // Bas-Konuş'tayken mikrofon düğmesi = "Bas-Konuş'u bırak ve konuş".
      // Eskiden sonuç Bas-Konuş öncesi tercihe göre bazen açık bazen kapalıydı.
      applyPttMode(false);
      if (state.micEnabled) { playSound('on'); return; }
    }
    
    if (state.deafened) {
      state.preDeafenMic = true;
      document.getElementById('deaf').click();
      return;
    }
    
    const enabled = !state.micEnabled;
    setMicEnabled(enabled);
    playSound(enabled ? 'on' : 'off');
  });

  deaf.addEventListener('click', () => {
    state.deafened = !state.deafened;
    
    if (state.deafened) {
      state.preDeafenMic = state.micEnabled;
      if (state.micEnabled) {
        setMicEnabled(false);
      }
    } else {
      // Bas-Konuş'ta mikrofon yalnızca tuşla açılır; sağırlık kalkınca açılmaz.
      if (state.preDeafenMic && !state.pttMode) {
        setMicEnabled(true);
      }
    }
    
    // Sağırlaştır/aç: kayıtlı kişi bazlı ses + ana ses tek yerden uygulanır.
    state.peers.forEach((peer, peerId) => applyPeerVolume(peerId));

    deaf.classList.toggle('off', state.deafened);
    broadcast({ type: 'state', deaf: state.deafened });
    updateUserUI('self');
    playSound(state.deafened ? 'deafOff' : 'deafOn');
  });

  share.addEventListener('click', async () => {
    if (state.isSharing) {
      stopScreenShare();
      playSound('off');
    } else {
      if (state.shareStarting) return;
      await showShareModal();
      playSound('on');
    }
  });

  rec.addEventListener('click', () => {
    if (state.isRecording) {
      stopRecording();
      playSound('off');
    } else {
      startRecording();
      playSound('on');
    }
  });

  vol.addEventListener('click', () => volpop.classList.toggle('hidden'));
  volslider.addEventListener('input', (e) => {
    applySpeakerVolume(e.target.value, true);
  });

  const shareCancel = document.getElementById('share-cancel');
  if (shareCancel) {
    shareCancel.addEventListener('click', () => {
      document.getElementById('share-modal').classList.add('hidden');
    });
  }

  document.getElementById('settings').addEventListener('click', () => {
    document.getElementById('settings-modal').classList.remove('hidden');
    document.getElementById('turn-url').value = localStorage.getItem('teamsync_turn_url') || '';
    document.getElementById('turn-user').value = localStorage.getItem('teamsync_turn_user') || '';
    document.getElementById('turn-pass').value = localStorage.getItem('teamsync_turn_pass') || '';
    document.getElementById('settings-ptt').checked = localStorage.getItem('teamsync_ptt_enabled') === '1';
    // Donanım hızlandırma tercihini main sürecinden (settings.json) oku.
    const hwEl = document.getElementById('settings-hwaccel');
    if (hwEl && window.electronAPI && window.electronAPI.getHardwareAcceleration) {
      window.electronAPI.getHardwareAcceleration().then(on => { hwEl.checked = !!on; }).catch(() => {});
    }
  });

  // Donanım hızlandırma anahtarı: tercihi kaydeder; yeniden başlatınca etkin olur.
  const hwAccelEl = document.getElementById('settings-hwaccel');
  if (hwAccelEl && window.electronAPI && window.electronAPI.setHardwareAcceleration) {
    hwAccelEl.addEventListener('change', (e) => {
      window.electronAPI.setHardwareAcceleration(e.target.checked);
      showToast(t('settings.hwSaved'), 'info');
    });
  }

  const refreshSfwChatBanSettings = () => {
    const panel = document.getElementById('founder-sfw-chat-ban-settings');
    if (panel) panel.classList.toggle('hidden', !state.isRoomFounder || !state.sfwMode);
    const enabledEl = document.getElementById('founder-sfw-chat-ban');
    if (enabledEl) enabledEl.checked = !!state.sfwChatBanEnabled;
    const thresholdEl = document.getElementById('founder-sfw-chat-ban-threshold');
    if (thresholdEl) thresholdEl.value = String(getSfwChatBanThreshold());
  };

  document.getElementById('founder-settings').addEventListener('click', () => {
    document.getElementById('founder-settings-modal').classList.remove('hidden');
    document.getElementById('founder-friends-only').checked = state.friendsOnlyMode || false;
    document.getElementById('founder-sfw-mode').checked = state.sfwMode || false;
    refreshSfwChatBanSettings();
    document.getElementById('founder-game-mode').checked = state.gameMode || false;
    const autoHostEl = document.getElementById('founder-auto-host');
    if (autoHostEl) autoHostEl.checked = !!state.autoHost;
    document.getElementById('founder-noise-suppression').checked = !!state.useAI;
    const bitrateEl = document.getElementById('founder-bitrate');
    if (bitrateEl) bitrateEl.value = String(getAudioBitrate());

    // Sunucu çapındaki ayarlar (arkadaş-only/AI koruması/oyun modu) ve devir/yetki
    // butonları yalnızca kurucuya özel; moderatörler yalnızca sustur/at yapabilir.
    const ownerOnly = document.getElementById('founder-owner-only-settings');
    ownerOnly.classList.toggle('hidden', !state.isRoomFounder);
    document.getElementById('founder-modal-title-text').textContent = state.isRoomFounder ? 'Kurucu Ayarları' : 'Oyuncu Yönetimi (Yetkili)';
    document.getElementById('founder-modal-subtitle').textContent = state.isRoomFounder
      // Kurucu rolü devredilebilir / otomatik geçebilir: "kuran kişi" değil, şu anki kurucu.
      ? t('founder.panelHint')
      : 'Kurucu tarafından sana yetki verildi: oyuncuları susturabilir veya atabilirsin.';

    // Populate Player List
    const listEl = document.getElementById('founder-player-list');
    listEl.innerHTML = '';

    // NOT: state.peers'taki peer objeleri kendi id'sini içermez (yalnızca
    // Map anahtarı olarak tutulur) — entries() ile alıp peerId'yi ayrıca
    // taşımak gerekiyor, yoksa targetId undefined gider.
    const peersArray = Array.from(state.peers.entries());
    if (peersArray.length === 0) {
      listEl.innerHTML = '<div class="muted" style="text-align: center; font-size: 13px;">Sunucuda kimse yok.</div>';
    } else {
      peersArray.forEach(([peerId, peer]) => {
        const div = document.createElement('div');
        div.style.display = 'flex';
        div.style.alignItems = 'center';
        div.style.justifyContent = 'space-between';
        div.style.background = 'rgba(255,255,255,0.05)';
        div.style.padding = '8px 12px';
        div.style.borderRadius = '6px';
        div.style.flexWrap = 'wrap';
        div.style.gap = '6px';

        const nameSpan = document.createElement('span');
        const roleTag = isPeerModerator(peerId) ? ' <span style="color:#60a5fa; font-size:11px; font-weight:normal;">(Yetkili)</span>' : '';
        nameSpan.innerHTML = escapeHtml(displayName(peerId, peer.name || 'Bilinmeyen')) + roleTag;
        nameSpan.style.fontWeight = '500';

        const actionsDiv = document.createElement('div');
        actionsDiv.style.display = 'flex';
        actionsDiv.style.gap = '8px';
        actionsDiv.style.flexWrap = 'wrap';

        // Sustur/Sesini Aç toggle: kişi hâlihazırda susturulmuşsa buton "Sesini
        // Aç" olur ve force_unmute gönderir; değilse "Sustur" olup force_mute
        // gönderir. (item 5)
        const isMuted = state.serverMutedIds && state.serverMutedIds.has(peerId);
        const muteBtn = document.createElement('button');
        muteBtn.className = 'btn-sec btn-sm';
        const muteIcon = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><line x1="1" y1="1" x2="23" y2="23"></line><path d="M9 9v3a3 3 0 0 0 5.12 2.12"></path><path d="M15 9.34V4a3 3 0 0 0-5.94-.6"></path><path d="M17 16.95A7 7 0 0 1 5 12v-2"></path><path d="M19 10v2a7 7 0 0 1-.11 1.23"></path><line x1="12" y1="19" x2="12" y2="23"></line><line x1="8" y1="23" x2="16" y2="23"></line></svg>';
        const unmuteIcon = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z"></path><path d="M19 10v2a7 7 0 0 1-14 0v-2"></path><line x1="12" y1="19" x2="12" y2="23"></line><line x1="8" y1="23" x2="16" y2="23"></line></svg>';
        muteBtn.innerHTML = isMuted ? unmuteIcon + ' Sesini Aç' : muteIcon + ' Sustur';
        muteBtn.style.padding = '4px 8px';
        muteBtn.style.fontSize = '12px';
        muteBtn.onclick = () => {
          if (isMuted) {
            broadcast({ type: 'force_unmute', targetId: peerId });
            if (state.serverMutedIds) state.serverMutedIds.delete(peerId);
            showToast(`${peer.name} ${t('toast.peerUnmutedByFounder')}`, 'info');
          } else {
            broadcast({ type: 'force_mute', targetId: peerId });
            if (!state.serverMutedIds) state.serverMutedIds = new Set();
            state.serverMutedIds.add(peerId);
            showToast(`${peer.name} ${t('toast.peerMutedByFounder')}`, 'info');
          }
          // Butonu güncellemek için paneli tazele.
          document.getElementById('founder-settings').dispatchEvent(new Event('click'));
        };

        const kickBtn = document.createElement('button');
        kickBtn.className = 'btn-sec btn-sm';
        kickBtn.innerHTML = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"></path><polyline points="16 17 21 12 16 7"></polyline><line x1="21" y1="12" x2="9" y2="12"></line></svg> At';
        kickBtn.style.padding = '4px 8px';
        kickBtn.style.fontSize = '12px';
        kickBtn.style.color = 'var(--danger)';
        kickBtn.style.borderColor = 'rgba(239, 68, 68, 0.3)';
        kickBtn.onclick = async () => {
          if (!(await window.showConfirm('Oyuncuyu At', `"${peer.name}" sunucudan atılsın mı?`))) return;
          broadcast({ type: 'kick_peer', targetId: peerId });
          showToast(`${peer.name} ${t('toast.peerKicked')}`, 'info');
        };

        // Moderatörler kurucuyu veya başka moderatörü susturup atamaz —
        // bu durumda sustur/at butonları hiç gösterilmez. Kurucu için her
        // zaman gösterilir. (Sunucu tarafı doğrulama için bkz: canModerateTarget
        // kullanımı, kick_peer/force_mute mesaj işleyicileri.)
        if (canModerateTarget(state.myId, peerId)) {
          actionsDiv.appendChild(muteBtn);
          actionsDiv.appendChild(kickBtn);
        } else {
          const protectedNote = document.createElement('span');
          protectedNote.style.cssText = 'font-size:11px; color:var(--txt-mut);';
          protectedNote.textContent = 'Korumalı';
          actionsDiv.appendChild(protectedNote);
        }

        // Yetki verme/alma ve sahiplik devri yalnızca kurucuya özel.
        if (state.isRoomFounder) {
          const modBtn = document.createElement('button');
          modBtn.className = 'btn-sec btn-sm';
          const nowMod = isPeerModerator(peerId);
          modBtn.innerHTML = `<span style="display:inline-flex;align-items:center;gap:4px;">${uiIcon('shield', 13)}<span>${nowMod ? 'Yetkiyi Al' : 'Yetki Ver'}</span></span>`;
          modBtn.style.padding = '4px 8px';
          modBtn.style.fontSize = '12px';
          modBtn.onclick = async () => {
            const confirmMsg = nowMod
              ? `"${peer.name}" adlı kişinin yetkilisi (moderatör) yetkisi alınsın mı?`
              : `"${peer.name}" adlı kişiye yetkili (moderatör) yetkisi verilsin mi? Bu kişi oyuncuları susturabilir ve atabilir.`;
            if (!(await window.showConfirm(nowMod ? 'Yetkiyi Al' : 'Yetki Ver', confirmMsg, { danger: !!nowMod }))) return;
            if (nowMod) state.moderators.delete(peerId); else state.moderators.add(peerId);
            broadcast({ type: 'set_moderator', targetId: peerId, value: !nowMod });
            refreshUserRoleBadge(peerId);
            showToast(nowMod ? `${peer.name} ${t('toast.moderatorRevokedName')}` : `${peer.name} ${t('toast.moderatorGrantedName')}`, 'info');
            // Listeyi tazele
            document.getElementById('founder-settings').dispatchEvent(new Event('click'));
          };

          const transferBtn = document.createElement('button');
          transferBtn.className = 'btn-sec btn-sm';
          transferBtn.style.padding = '4px 8px';
          transferBtn.style.fontSize = '12px';
          transferBtn.style.color = 'var(--warn)';
          transferBtn.style.borderColor = 'rgba(251, 191, 36, 0.3)';
          transferBtn.innerHTML = `<span style="display:inline-flex;align-items:center;gap:4px;">${uiIcon('crown', 13)}<span>Devret</span></span>`;
          transferBtn.onclick = async () => {
            if (!(await window.showConfirm('Sahipliği Devret',`Sunucu sahipliğini "${peer.name}" adlı kişiye devretmek istediğine emin misin? Bu işlemden sonra kurucu yetkisini kaybedeceksin.`))) return;
            // Dönem + oda ayarlarıyla devir (bkz. transferFounderTo).
            if (!transferFounderTo(peerId)) return;
            document.getElementById('founder-settings-modal').classList.add('hidden');
            showToast(`${t('toast.ownershipTransferredPrefix')} ${peer.name} ${t('toast.ownershipTransferredSuffix')}`, 'info');
          };

          // Kalıcı yasak butonu (yalnızca kurucu). Yasaklanan kişi bu odaya bir
          // daha giremez. (item 3)
          const banBtn = document.createElement('button');
          banBtn.className = 'btn-sec btn-sm';
          banBtn.style.padding = '4px 8px';
          banBtn.style.fontSize = '12px';
          banBtn.style.color = 'var(--danger)';
          banBtn.style.borderColor = 'rgba(239, 68, 68, 0.3)';
          banBtn.innerHTML = `<span style="display:inline-flex;align-items:center;gap:4px;">${uiIcon('ban', 13)}<span>Yasakla</span></span>`;
          banBtn.onclick = async () => {
            if (!(await window.showConfirm('Kalıcı Yasakla',`"${peer.name}" bu sunucudan kalıcı olarak yasaklansın mı? Bu kişi bir daha bu odaya giremez.`))) return;
            if (!state.bannedIds) state.bannedIds = new Set();
            state.bannedIds.add(peerId);
            if (state.room) saveRoomBans(state.room);
            broadcast({ type: 'ban_peer', targetId: peerId });
            removePeer(peerId);
            showToast(`${peer.name} ${t('toast.peerBannedPermanently')}`, 'info');
            document.getElementById('founder-settings').dispatchEvent(new Event('click'));
          };

          const chatBanned = isChatBanned(peerId);
          const chatBanBtn = document.createElement('button');
          chatBanBtn.className = 'btn-sec btn-sm';
          chatBanBtn.style.padding = '4px 8px';
          chatBanBtn.style.fontSize = '12px';
          chatBanBtn.style.color = chatBanned ? 'var(--ok)' : 'var(--warn)';
          chatBanBtn.style.borderColor = chatBanned ? 'rgba(74,222,128,0.3)' : 'rgba(251,191,36,0.3)';
          chatBanBtn.innerHTML = `<span style="display:inline-flex;align-items:center;gap:4px;">${uiIcon('messageCircle', 13)}<span>${chatBanned ? 'Sohbet yasağını kaldır' : 'Sohbetten yasakla'}</span></span>`;
          chatBanBtn.onclick = async () => {
            const action = chatBanned ? 'sohbet yasağı kaldırılsın mı?' : 'sohbetten yasaklansın mı?';
            if (!(await window.showConfirm('Sohbet Moderasyonu',`"${peer.name}" ${action}`))) return;
            setChatBan(peerId, !chatBanned);
            showToast(chatBanned ? `${peer.name} ${t('toast.chatBanRemovedSuffix')}` : `${peer.name} ${t('toast.chatBannedSuffix')}`, 'info');
            document.getElementById('founder-settings').dispatchEvent(new Event('click'));
          };

          actionsDiv.appendChild(modBtn);
          if (canBeFounder(peer)) actionsDiv.appendChild(transferBtn);
          actionsDiv.appendChild(banBtn);
          actionsDiv.appendChild(chatBanBtn);
        }

        div.appendChild(nameSpan);
        div.appendChild(actionsDiv);
        listEl.appendChild(div);
      });
    }
  });

  document.getElementById('founder-settings-close').addEventListener('click', () => {
    document.getElementById('founder-settings-modal').classList.add('hidden');
  });

  document.getElementById('founder-friends-only').addEventListener('change', (e) => {
    state.friendsOnlyMode = e.target.checked;
    broadcast({ type: 'founder_settings_update', friendsOnlyMode: state.friendsOnlyMode });
    showToast(state.friendsOnlyMode ? t('toast.friendsOnlyOn') : t('toast.friendsOnlyOff'), 'info');
  });

  document.getElementById('founder-sfw-mode').addEventListener('change', (e) => {
    if (!state.isRoomFounder) {
      e.target.checked = !!state.sfwMode;
      return;
    }
    state.sfwMode = e.target.checked;
    if (state.sfwMode && state.roomName) {
      state.roomName = censorProfaneText(state.roomName);
      const titleEl = document.getElementById('room-title');
      setRoomTitle(titleEl);
    }
    if (state.sfwMode) loadAIFilter();
    refreshSfwChatBanSettings();
    broadcast({
      type: 'founder_settings_update',
      sfwMode: state.sfwMode,
      sfwChatBanEnabled: !!state.sfwChatBanEnabled,
      sfwChatBanThreshold: getSfwChatBanThreshold()
    });
    showToast(state.sfwMode ? t('toast.aiProtectionOn') : t('toast.aiProtectionOff'), 'info');
  });

  document.getElementById('founder-sfw-chat-ban')?.addEventListener('change', (e) => {
    if (!state.isRoomFounder) return;
    state.sfwChatBanEnabled = !!e.target.checked;
    broadcast({ type: 'founder_settings_update', sfwChatBanEnabled: state.sfwChatBanEnabled });
    showToast(state.sfwChatBanEnabled ? t('toast.autoChatBanOn') : t('toast.autoChatBanOff'), 'info');
  });

  document.getElementById('founder-sfw-chat-ban-threshold')?.addEventListener('change', (e) => {
    if (!state.isRoomFounder) return;
    state.sfwChatBanThreshold = getSfwChatBanThreshold(e.target.value);
    e.target.value = String(state.sfwChatBanThreshold);
    broadcast({ type: 'founder_settings_update', sfwChatBanThreshold: state.sfwChatBanThreshold });
  });

  document.querySelectorAll('[data-sfw-chat-ban-step]').forEach((button) => {
    button.addEventListener('click', () => {
      if (!state.isRoomFounder) return;
      const input = document.getElementById('founder-sfw-chat-ban-threshold');
      if (!input) return;
      const step = Number.parseInt(button.dataset.sfwChatBanStep, 10) || 0;
      input.value = String(getSfwChatBanThreshold(Number(input.value) + step));
      input.dispatchEvent(new Event('change', { bubbles: true }));
    });
  });

  // "Kurucu: bağlantısı en iyi olan" anahtarı (index.html'e dokunmadan
  // kurucu panelinin başına eklenir; metinler teams-strings.js'te).
  (function mountAutoHostSwitch() {
    const host = document.getElementById('founder-owner-only-settings');
    if (!host || document.getElementById('founder-auto-host')) return;
    const row = document.createElement('div');
    row.className = 'founder-autohost-row';
    row.style.cssText = 'margin-top:20px; display:flex; align-items:center; justify-content:space-between; gap:12px;';
    row.innerHTML = `<label for="founder-auto-host" style="font-weight:bold; display:flex; align-items:center; gap:8px;">${window.TSUI && window.TSUI.icon ? window.TSUI.icon('crown', 16) : ''}<span data-i18n="founder.autoHost">${escapeHtml(t('founder.autoHost'))}</span></label>
      <label class="switch"><input type="checkbox" id="founder-auto-host"><span class="slider round"></span></label>`;
    const desc = document.createElement('p');
    desc.className = 'muted';
    desc.style.cssText = 'margin-top:10px; font-size:12px;';
    desc.setAttribute('data-i18n', 'founder.autoHostDesc');
    desc.textContent = t('founder.autoHostDesc');
    host.prepend(desc);
    host.prepend(row);
    document.getElementById('founder-auto-host').addEventListener('change', (e) => {
      if (!setRoomAutoHost(e.target.checked)) e.target.checked = !!state.autoHost;
    });
  })();

  document.getElementById('founder-game-mode').addEventListener('change', (e) => {
    state.gameMode = e.target.checked;
    broadcast({ type: 'founder_settings_update', gameMode: state.gameMode });
    showToast(state.gameMode ? t('toast.gameModeOn') : t('toast.gameModeOff'), 'info');
  });

  document.getElementById('founder-noise-suppression').addEventListener('change', async (e) => {
    if (true) {
      e.target.checked = !!state.useAI;
      return;
    }

    const enabled = e.target.checked;
    e.target.disabled = true;
    try {
      await applyRoomNoiseSuppression(enabled);
      showToast(enabled
        ? t('toast.roomRnnoiseOn')
        : t('toast.roomRnnoiseOff'), 'ok');
    } catch (error) {
      console.error('RNNoise sunucu ayarı uygulanamadı:', error);
      e.target.checked = !enabled;
      await applyRoomNoiseSuppression(!enabled).catch(console.error);
      showToast(t('toast.rnnoiseSettingFailed'), 'error');
    } finally {
      e.target.disabled = false;
    }
  });

  // Ses bit hızı değişince: kendi göndericine anında uygula ve tüm katılımcılara
  // yayınla; herkes kendi göndericisine uygular. (item 7)
  const founderBitrateEl = document.getElementById('founder-bitrate');
  if (founderBitrateEl) {
    founderBitrateEl.addEventListener('change', (e) => {
      const kbps = parseInt(e.target.value, 10) || 128;
      state.audioBitrate = kbps;
      applyAudioBitrateToPeers();
      broadcast({ type: 'set_bitrate', value: kbps });
      showToast(`${t('toast.audioQualitySetPrefix')} ${kbps} ${t('toast.audioQualitySetSuffix')}`, 'ok');
    });
  }
  
  document.getElementById('settings-save').addEventListener('click', () => {
    localStorage.setItem('teamsync_turn_url', document.getElementById('turn-url').value.trim());
    localStorage.setItem('teamsync_turn_user', document.getElementById('turn-user').value.trim());
    localStorage.setItem('teamsync_turn_pass', document.getElementById('turn-pass').value.trim());
    const pttEnabled = document.getElementById('settings-ptt').checked;
    localStorage.setItem('teamsync_ptt_enabled', pttEnabled ? '1' : '0');
    // Odadaysak canlı uygula: bir sonraki sunucuya katılmayı beklemeye gerek yok
    if (state.room) applyPttMode(pttEnabled);
    showToast(t('settings.saved'), 'ok');
    document.getElementById('settings-modal').classList.add('hidden');
  });
  document.getElementById('settings-close').addEventListener('click', () => {
    document.getElementById('settings-modal').classList.add('hidden');
  });

  leave.addEventListener('click', () => {
    document.getElementById('leave-modal').classList.remove('hidden');
  });

  document.getElementById('leave-cancel').addEventListener('click', () => {
    document.getElementById('leave-modal').classList.add('hidden');
  });

  document.getElementById('leave-confirm').addEventListener('click', () => {
    document.getElementById('leave-modal').classList.add('hidden');
    disconnectApp();
  });

  document.getElementById('error-ok').addEventListener('click', () => {
    document.getElementById('error-modal').classList.add('hidden');
  });


  document.addEventListener('keydown', (e) => {
    if (e.target.tagName === 'INPUT' || e.target.tagName === 'TEXTAREA') return;
    if (e.code === 'KeyM') document.getElementById('mic')?.click();
    if (e.code === 'KeyD') document.getElementById('deaf')?.click();
    if (e.code === 'KeyC') document.getElementById('cam')?.click();
    if (e.code === 'KeyS') document.getElementById('share')?.click();
    if (e.code === 'KeyR') document.getElementById('rec')?.click();
    if (e.code === 'KeyF' && focusedCard) toggleFocusFullscreen();
    // Esc: tam ekrandayken tarayıcı zaten çıkarır; değilken (ve açık bir modal
    // yokken) odak modundan çıkar. Kilitliyse çıkmaz.
    if (e.code === 'Escape' && focusedCard && !document.fullscreenElement) {
      if (document.querySelector('.modal:not(.hidden)')) return;
      if (state.focusLocked) {
        showToast(t('toast.focusLockedExit'), 'info');
        return;
      }
      exitFocus();
    }
  });

  document.getElementById('act-btn').addEventListener('click', () => {
    broadcast({ type: 'lobby-sync-request' });
    updateActivityCounts();
    const search = document.getElementById('activity-search');
    if (search) search.value = '';
    filterActivityCards('');
    document.getElementById('activities-modal').classList.remove('hidden');
    requestAnimationFrame(() => search?.focus({ preventScroll: true }));
  });
  document.getElementById('act-close').addEventListener('click', () => {
    document.getElementById('activities-modal').classList.add('hidden');
  });
  
  // e.detail > 1: çift tıklamanın ikinci click'i. Yutulmazsa çift tıklama
  // "aç + kapa" olup net etkisiz kalıyor — kullanıcı kilide çift tıklayınca
  // kilit tutmamış gibi görünüyordu. Üç düğmede de çift tık = tek işlem.
  document.getElementById('focus-lock-btn').addEventListener('click', (e) => {
    e.stopPropagation();
    if (e.detail > 1) return;
    state.focusLocked = !state.focusLocked;
    updateFocusLockBtn();
    showToast(state.focusLocked ? t('toast.focusLockedOn') : t('toast.focusLockedOff'), 'info');
  });

  document.getElementById('focus-fullscreen-btn').addEventListener('click', (e) => {
    e.stopPropagation();
    if (e.detail > 1) return;
    toggleFocusFullscreen();
  });

  document.getElementById('focus-exit-btn').addEventListener('click', (e) => {
    e.stopPropagation();
    if (e.detail > 1) return;
    if (state.focusLocked) {
      showToast(t('toast.focusLockedExit'), 'info');
      return;
    }
    if (focusMinimized) restoreFocus();
    else minimizeFocus();
  });

  // ESC ile tam ekrandan çıkış tarayıcı tarafından yapılır; buton görünümünü
  // ve kart yerleşimini her iki yönde de burada eşitleriz. (Eski sistemde bu
  // dinleyici yoktu — ESC sonrası durum bozuk kalıyordu.)
  document.addEventListener('fullscreenchange', () => {
    updateFocusFullscreenBtn();
    if (!document.fullscreenElement) {
      syncFocusLayout();
      requestAnimationFrame(syncFocusLayout);
    }
  });

  window.addEventListener('resize', syncFocusLayout);
  const focusSpacerRO = new ResizeObserver(() => syncFocusLayout());
  focusSpacerRO.observe(document.getElementById('focus-area'));
  focusSpacerRO.observe(document.querySelector('.main'));

  // Statik aktivite kartlarının tamamı baştan odaklanabilir olsun — hangi
  // yoldan açılırsa açılsın tıkla-büyüt çalışır. Ayrıca hepsi #grid'in İÇİNDE
  // kuralları uygulanmayınca 620px'lik kart, başka bir kart odaklanınca yer
  // tutucuyu eziyor ve düzeni ekran dışına taşırıyordu. (Kartlar bu aşamada
  // gizli ve iframe'siz — taşımak güvenli.)
  const focusGrid = document.getElementById('grid');
  Object.keys(FOCUS_CARD_TITLES).forEach(id => {
    const el = document.getElementById(id);
    if (!el) return;
    if (el.parentElement !== focusGrid) focusGrid.appendChild(el);
    makeCardFocusable(el);
  });

  initActivitiesUI();
}

// Push-to-Talk artık kişisel bir kullanıcı ayarı (ayarlar modalı) — oda
// başlarken VEYA oda içindeyken ayar değiştirildiğinde bu fonksiyon çağrılır.
function applyPttMode(enabled) {
  const wasPtt = !!state.pttMode;
  state.pttMode = enabled;
  const pttBtn = document.getElementById('ptt');
  if (enabled) {
    // Bas-Konuş açılınca mikrofon tuşa basılana dek KAPALI olmalı. Eskiden
    // yalnızca tuş kaydediliyordu; ilk bas-bırak'a kadar mikrofon açık kalıyor,
    // herkes kullanıcıyı duyuyordu.
    if (!wasPtt) state.prePttMic = state.selfMicOn !== false;
    if (!state.pttActive) setMicEnabled(false);
    // Tuş artık Ayarlar → Kısayollar panelinden değiştirilebilir; varsayılan Space.
    window.electronAPI.registerPTT(window.getPttAccelerator ? window.getPttAccelerator() : 'Space',
      window.getPttHookBinding ? window.getPttHookBinding() : null);
    if (pttBtn) pttBtn.classList.remove('hidden');
    if (!state.pttAttached) {
      window.electronAPI.onPTT((_event, info) => {
        if (!state.pttMode) return;
        // uiohook yolu tuşu yutmaz: SkyBuddi odaktayken bir yazı alanına
        // Bas-Konuş tuşu yazılıyorsa (ör. Space ile mesaj yazmak) mikrofon
        // açılmaz, tuş normal yazılır. globalShortcut yedeği tuşu zaten
        // yuttuğu için orada eski davranış (her durumda konuş) korunur.
        if (info && info.source === 'hook' && document.hasFocus()
            && window.isShortcutTypingTarget && window.isShortcutTypingTarget(document.activeElement)) return;
        if (state.deafened) return; // sağırken konuşma gönderilmez
        // globalShortcut yedeği (uiohook yok): yalnızca basış gelir, bırakış
        // gelmez. SkyBuddi arka plandayken (oyun) ilk basış mikrofonu oturum
        // boyunca açık bırakıyordu. Her basışta (otomatik tekrarlar dahil)
        // yenilenen bir zamanlayıcı, tuş bırakılınca mikrofonu kapatır.
        if (!info || info.source !== 'hook') {
          clearTimeout(state.pttFallbackTimer);
          state.pttFallbackTimer = setTimeout(() => {
            if (!state.pttMode || !state.pttActive) return;
            state.pttActive = false;
            document.getElementById('ptt').classList.remove('active');
            setMicEnabled(false);
          }, 1100);
        }
        if (state.pttActive) return; // basılı tutarken gelen tekrarlar
        state.pttActive = true;
        document.getElementById('ptt').classList.add('active');
        setMicEnabled(true);
      });
      // Tuş bırakıldı (main süreç uiohook): pencere odakta olmasa da çalışır.
      window.electronAPI.onPTTRelease?.(() => {
        if (!state.pttMode || !state.pttActive) return;
        state.pttActive = false;
        document.getElementById('ptt').classList.remove('active');
        setMicEnabled(false);
      });
      document.addEventListener('keyup', (e) => {
        const isPttKey = window.matchesPttReleaseKey ? window.matchesPttReleaseKey(e) : e.code === 'Space';
        if (isPttKey && state.pttMode) {
          state.pttActive = false;
          document.getElementById('ptt').classList.remove('active');
          setMicEnabled(false);
        }
      });
      state.pttAttached = true;
    }
  } else {
    window.electronAPI.unregisterPTT();
    if (pttBtn) { pttBtn.classList.add('hidden'); pttBtn.classList.remove('active'); }
    state.pttActive = false;
    // Yalnızca Bas-Konuş'tan ÇIKARKEN mikrofonu aç. Eskiden Ayarlar'da her
    // "Kaydet" (Bas-Konuş zaten kapalıyken) kendini susturmuş kullanıcının
    // mikrofonunu açıyordu.
    // Bas-Konuş'tan önce kendini susturmuşsa susturulmuş kalır.
    clearTimeout(state.pttFallbackTimer);
    if (wasPtt && state.micEnabled === false && !state.deafened && state.prePttMic !== false) setMicEnabled(true);
  }
}

// Kullanıcının KENDİ mikrofon tercihini ayarlar (self-mute). Kurucu susturması
// bu tercihi ezmez; yalnızca efektif duruma etki eder. Böylece kurucu susturmayı
// kaldırınca kullanıcı susturulmadan önce mikrofonu açıksa geri açılır, kendisi
// kapatmışsa kapalı kalır.
function setMicEnabled(enabled) {
  state.selfMicOn = !!enabled;
  applyMicState();
}

// İki bağımsız değişkeni birleştirip efektif mikrofon durumunu uygular:
//   efektif = selfMicOn (kendi tercihi) && !serverMuted (kurucu susturması).
function applyMicState() {
  const active = !!state.selfMicOn && !state.serverMuted;
  state.micEnabled = active; // efektif durum — diğer kod bunu okur
  if (state.localStream) {
    state.localStream.getAudioTracks().forEach(t => t.enabled = active);
  }
  if (state.rawMicStream) {
    state.rawMicStream.getAudioTracks().forEach(t => t.enabled = active);
  }
  const micBtn = document.getElementById('mic');
  if (micBtn) micBtn.classList.toggle('off', !active);
  broadcast({ type: 'state', mic: active });
  updateUserUI('self');
}

function attachVideo(stream) {
  const v = document.createElement('video');
  v.srcObject = stream;
  v.autoplay = true;
  v.muted = true;
  v.playsInline = true;
  return v;
}

async function showShareModal() {
  const sources = await window.electronAPI.getSources();
  const wrap = document.getElementById('sources');
  const showPreviews = localStorage.getItem(USER_STREAM_PREVIEWS_KEY) !== '0';
  const shareAudio = document.getElementById('share-audio');
  // Varsayılan KAPALI: Windows'ta sistem sesi (loopback) SkyBuddi'nin çaldığı
  // diğer katılımcıların seslerini de yakalar; açıkken herkes kendi sesini ekran
  // sesi kanalından yankı olarak duyuyordu. Kullanıcı bilerek açabilir.
  if (shareAudio) shareAudio.checked = localStorage.getItem(USER_SHARE_SYSTEM_AUDIO_KEY) === '1';
  wrap.innerHTML = '';
  sources.forEach(s => {
    const div = document.createElement('div');
    div.className = `src${showPreviews ? '' : ' preview-hidden'}`;
    div.innerHTML = showPreviews
      ? `<img src="${s.thumbnail}" alt="" /><div>${escapeHtml(s.name)}</div>`
      : `<div class="source-preview-placeholder"><span>▣</span><small>${escapeHtml(t('settings.previewHidden'))}</small></div><div>${escapeHtml(s.name)}</div>`;
    div.addEventListener('click', () => {
      document.getElementById('share-modal').classList.add('hidden');
      startScreenShare(s.id);
    });
    wrap.appendChild(div);
  });
  document.getElementById('share-modal').classList.remove('hidden');
}

async function startScreenShare(sourceId) {
  // Paylaşım başlarken (getDisplayMedia bekleniyor) ikinci bir başlatma
  // isteği yok sayılır: eskiden ikinci akış screenStream'i eziyor, ilki hiç
  // durdurulmuyordu (yakalama göstergesi açık kalıyor, öksüz akış bitince
  // yeni paylaşımı da kesiyordu).
  if (state.shareStarting) return;
  const shareRoom = state.room;
  state.shareStarting = true;
  if (state.screenStream) {
    try { state.screenStream.getTracks().forEach(t => { t.onended = null; t.stop(); }); } catch (e) {}
    state.screenStream = null;
  }
  try {
    const consts = getVideoConstraints();
    const shareAudio = document.getElementById('share-audio').checked;
    const preferredFps = Number(localStorage.getItem(USER_STREAM_FPS_KEY)) || consts.frameRate.ideal || 30;
    const frameRate = state.gameMode ? 15 : Math.min(60, Math.max(15, preferredFps));
    if (window.electronAPI && window.electronAPI.setScreenShareSource) {
      window.electronAPI.setScreenShareSource(sourceId);
    }
    state.screenStream = await navigator.mediaDevices.getDisplayMedia({
      // restrictOwnAudio: destekleyen Chromium'larda bu sayfanın kendi çaldığı
      // sesi (katılımcı sesleri) yakalamadan çıkarır → yankıyı önler.
      // Desteklemeyen sürüm bilinmeyen kısıtı yok sayar.
      audio: shareAudio ? { restrictOwnAudio: true } : false,
      video: {
        width: consts.width,
        height: consts.height,
        frameRate: { ideal: frameRate, max: frameRate }
      }
    });
    // getDisplayMedia beklenirken odadan çıkıldıysa yakalamayı hemen bırak:
    // yoksa oda dışında "paylaşılıyor" kalıyor, sonraki odada herkese gidiyordu.
    if (!state.room || state.room !== shareRoom) {
      state.screenStream.getTracks().forEach(t => t.stop());
      state.screenStream = null;
      return;
    }
    const track = state.screenStream.getVideoTracks()[0];
    // Kullanıcı paylaşım penceresinde sesi paylaşmamayı seçmiş olabilir —
    // o zaman hiç ses track'i gelmez ve bu adım sessizce atlanır.
    const screenAudioTrack = state.screenStream.getAudioTracks()[0] || null;
    state.peers.forEach(peer => {
      const sender = getVideoSender(peer.pc);
      if (sender) {
        // limitVideoQuality DEĞİL: burada eskiden tanımsız bir applyVideoQuality
        // çağrılıyordu ve hata .catch içinde yutulduğu için kalite ayarı
        // (Yüksek/Orta/Düşük) gönderici bit hızına HİÇ uygulanmıyordu.
        sender.replaceTrack(track).then(() => limitVideoBitrate(sender)).catch(console.error);
      }
      // Ses için de aynı "önceden açılmış sender + replaceTrack" deseni:
      // yeniden müzakere YOK. Karşı taraf eski sürümse false döner, atlanır.
      if (screenAudioTrack) sendScreenAudioToPeer(peer, screenAudioTrack);
    });
    state.isSharing = true;
    document.getElementById('share').classList.add('off');
    // audio bayrağı: alıcı tarafta "Ekran Sesi" slider'ının görünürlüğünü
    // belirler. Eski sürümler bu alanı görmezden gelir.
    broadcast({ type: 'sharing', sharing: true, audio: !!screenAudioTrack });
    // Paylaşan kendi sistem sesini zaten hoparlöründen duyar; attachVideo
    // muted:true olduğu için burada YEREL OLARAK TEKRAR ÇALINMAZ (yankı olmaz).
    addVideoCard('self', `${state.myName} (${t('common.you')})`, attachVideo(state.screenStream), true);
    const ownStream = state.screenStream;
    // Yalnızca HÂLÂ etkin olan paylaşımın bitişi paylaşımı durdurur.
    track.onended = () => { if (state.screenStream === ownStream) stopScreenShare(); };
  } catch (err) {
    alert('Ekran paylaşım hatası: ' + err.message);
  } finally {
    state.shareStarting = false;
  }
}

function stopScreenShare() {
  if (state.screenStream) {
    state.screenStream.getTracks().forEach(t => t.stop());
  }
  state.peers.forEach(peer => {
    const sender = getVideoSender(peer.pc);
    if (sender) {
      const blankTrack = state.localStream ? state.localStream.getVideoTracks()[0] : null;
      sender.replaceTrack(blankTrack || null);
    }
    // Ekran sesi gönderimini durdur. Transceiver (m-line) YERİNDE KALIR —
    // tekrar paylaşınca yeniden müzakere gerekmesin diye.
    sendScreenAudioToPeer(peer, null);
  });
  state.screenStream = null;
  state.isSharing = false;
  if (state.pendingControlReq) {
    rejectControlRequest(state.pendingControlReq.peerId, state.pendingControlReq.reqId, 'not-sharing');
    closeCtrlModal();
  }
  // Paylaşım biterse bekleyen "denetim ver" teklifi de düşer.
  if (state.pendingControlOffer) {
    broadcastTo(state.pendingControlOffer.peerId, { type: 'ctrl-offer-cancel', reqId: state.pendingControlOffer.reqId });
    clearControlOffer();
  }
  if (state.controlledBy) stopBeingControlled(true);
  document.getElementById('share').classList.remove('off');
  broadcast({ type: 'sharing', sharing: false });
  removeVideoCard('self', true);
}

function startRecording() {
  if (!state.localStream) return;
  // MediaRecorder bir akıştaki YALNIZCA İLK ses parçasını kaydeder. Eskiden
  // mikrofon + tüm katılımcıların parçaları tek MediaStream'e konuyordu; kayıtta
  // sadece kendi mikrofonun vardı, diğerlerinin sesi hiç yoktu. Sesler önce bir
  // AudioContext'te tek parçaya karıştırılır.
  let mixCtx = null;
  let stream;
  try {
    mixCtx = new (window.AudioContext || window.webkitAudioContext)();
    const dest = mixCtx.createMediaStreamDestination();
    const addTrack = track => {
      try { mixCtx.createMediaStreamSource(new MediaStream([track])).connect(dest); } catch (e) {}
    };
    state.localStream.getAudioTracks().forEach(addTrack);
    state.peers.forEach(peer => {
      const src = peer.rawAudioStream || (peer.audioEl && peer.audioEl.srcObject);
      if (src) src.getAudioTracks().forEach(addTrack);
    });
    stream = dest.stream;
  } catch (e) {
    if (mixCtx) { try { mixCtx.close(); } catch (err) {} mixCtx = null; }
    stream = new MediaStream(state.localStream.getAudioTracks());
  }
  state.recordingStream = stream;
  state.recordingMixCtx = mixCtx;

  try {
    state.recorder = new MediaRecorder(stream, { mimeType: 'audio/webm;codecs=opus' });
    state.recordedChunks = [];
    state.recorder.ondataavailable = (e) => {
      if (e.data.size > 0) state.recordedChunks.push(e.data);
    };
    state.recorder.onstop = () => {
      const blob = new Blob(state.recordedChunks, { type: 'audio/webm' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `record-${Date.now()}.webm`;
      a.click();
      // İndirme blob'u eşzamansız okur; hemen revoke edilirse dosya boş inebilir.
      setTimeout(() => URL.revokeObjectURL(url), 60000);
      // Kayıt indirildi; chunk'lar tutulursa kaydın tamamı bellekte kalır
      state.recordedChunks = [];
      state.recorder = null;
      state.recordingStream = null;
      if (state.recordingMixCtx) { try { state.recordingMixCtx.close(); } catch (e) {} state.recordingMixCtx = null; }
    };
    state.recorder.start(1000);
    state.isRecording = true;
    document.getElementById('rec').classList.add('rec');
  } catch (e) {
    if (state.recordingMixCtx) { try { state.recordingMixCtx.close(); } catch (err) {} state.recordingMixCtx = null; }
    alert('Kayıt başlatılamadı: ' + e.message);
  }
}

function stopRecording() {
  if (state.recorder && state.isRecording) {
    state.recorder.stop();
    state.isRecording = false;
    document.getElementById('rec').classList.remove('rec');
  }
}

function requestControl(peerId) {
  const peer = state.peers.get(peerId);
  if (!peer || !peer.sharing) {
    showToast(t('toast.controlOnlyWhileSharing'), 'warn');
    return false;
  }
  if (!isPeerScreenOpen(peerId)) {
    showToast(t('toast.controlReqNeedsShare'), 'warn');
    return false;
  }
  broadcastTo(peerId, { type: 'ctrl-req', reqId: 'req-' + Date.now() });
  showToast(t('toast.controlReqSent'), 'info');
  return true;
}

function rejectControlRequest(peerId, reqId, reason) {
  broadcastTo(peerId, { type: 'ctrl-res', accepted: false, reqId, reason });
}

// İstek, ekranı kaplayan modal yerine sağ üstte bildirim kartı olarak gösterilir;
// kullanıcının o an yaptığı işi engellemez. 30 sn yanıtsız kalırsa otomatik ret.
const CTRL_REQ_TIMEOUT_MS = 30000;
let ctrlReqTimer = null;

function showControlModal(peerId, peerName, reqId) {
  if (!state.isSharing) {
    rejectControlRequest(peerId, reqId, 'not-sharing');
    return false;
  }
  if (state.controlledBy || state.pendingControlReq) {
    rejectControlRequest(peerId, reqId, 'busy');
    return false;
  }
  state.pendingControlReq = { peerId, reqId };
  document.getElementById('ctrl-text').textContent = `${peerName} bilgisayarınızı kontrol etmek istiyor.`;
  const note = document.getElementById('ctrl-modal');
  note.classList.remove('hidden');
  const bar = document.getElementById('ctrl-timer-bar');
  if (bar) {
    bar.style.transition = 'none';
    bar.style.width = '100%';
    void bar.offsetWidth;
    bar.style.transition = `width ${CTRL_REQ_TIMEOUT_MS}ms linear`;
    bar.style.width = '0%';
  }
  clearTimeout(ctrlReqTimer);
  ctrlReqTimer = setTimeout(() => {
    if (state.pendingControlReq) {
      rejectControlRequest(state.pendingControlReq.peerId, state.pendingControlReq.reqId, 'timeout');
    }
    closeCtrlModal();
  }, CTRL_REQ_TIMEOUT_MS);
  return true;
}

document.getElementById('ctrl-accept').addEventListener('click', () => {
  if (state.pendingControlReq) {
    const request = state.pendingControlReq;
    if (!state.isSharing) {
      rejectControlRequest(request.peerId, request.reqId, 'not-sharing');
      closeCtrlModal();
      return;
    }
    if (state.controlledBy) {
      rejectControlRequest(request.peerId, request.reqId, 'busy');
      closeCtrlModal();
      return;
    }
    // İsteyen bu arada ayrıldıysa hayalet bir kimliğe denetim verilmez.
    if (!state.peers.has(request.peerId)) {
      closeCtrlModal();
      return;
    }
    // Kabul: gelen ctrl-event'lerin işleneceği kaynak burada kaydedilir.
    grantControlTo(request.peerId, request.reqId);
  }
  closeCtrlModal();
});

// Denetimi fiilen başlatan TEK nokta: hem "izleyen istedi → kabul ettim"
// akışı hem de "paylaşan denetim verdi → izleyici kabul etti" akışı buradan
// geçer. Böylece controlledBy/controlOwner ve main süreç bildirimleri tek
// yerde kalır (paralel bir denetim sistemi kurulmaz).
function grantControlTo(peerId, reqId) {
  state.controlledBy = peerId;
  state.controlOwner = 'host';
  broadcastTo(peerId, { type: 'ctrl-res', accepted: true, reqId });
  window.electronAPI.setRemoteControl(true);
  window.electronAPI.setControlOwner('host');
  const pill = document.getElementById('ctrl-active-pill');
  updateHostControlPill();
  if (pill) pill.classList.remove('hidden');
}
document.getElementById('ctrl-deny').addEventListener('click', () => {
  if (state.pendingControlReq) {
    rejectControlRequest(state.pendingControlReq.peerId, state.pendingControlReq.reqId, 'denied');
  }
  closeCtrlModal();
});
function closeCtrlModal() {
  clearTimeout(ctrlReqTimer);
  ctrlReqTimer = null;
  document.getElementById('ctrl-modal').classList.add('hidden');
  state.pendingControlReq = null;
}

// ===== GÖREV 3: Paylaşan taraf istek beklemeden denetim verir ===============
// Akış:  paylaşan "Denetim Ver"  →(ctrl-offer)→  izleyicide kabul kartı
//        izleyici "Kabul Et"     →(ctrl-offer-res)→ paylaşan grantControlTo()
//        paylaşan               →(ctrl-res accepted)→ izleyicide oturum açılır
// İzleyici tarafında oturumun açılması, istek akışıyla AYNI ctrl-res koduyla
// olur. Kabul zorunludur: kimsenin ekranı habersiz ele geçirilemez.
let ctrlOfferTimer = null;   // paylaşan taraf: yanıt bekleme süresi
let ctrlOfferNoteTimer = null; // izleyici tarafı: kabul kartının süresi

function offerControl(peerId) {
  const peer = state.peers.get(peerId);
  if (!peer) return false;
  if (!state.isSharing) {
    showToast(t('toast.controlGrantNeedsShare'), 'warn');
    return false;
  }
  if (state.controlledBy) {
    showToast(t('toast.controlInUse'), 'warn');
    return false;
  }
  if (state.pendingControlOffer) {
    showToast(t('toast.controlOfferPending'), 'warn');
    return false;
  }
  const reqId = 'offer-' + Date.now();
  state.pendingControlOffer = { peerId, reqId };
  broadcastTo(peerId, { type: 'ctrl-offer', reqId });
  showToast(`${displayName(peerId, peer.name)} ${t('toast.controlOfferedTo')}`, 'info');
  clearTimeout(ctrlOfferTimer);
  ctrlOfferTimer = setTimeout(() => {
    if (state.pendingControlOffer && state.pendingControlOffer.reqId === reqId) {
      broadcastTo(peerId, { type: 'ctrl-offer-cancel', reqId });
      clearControlOffer();
      showToast(t('toast.controlOfferNoResponse'), 'warn');
    }
  }, CTRL_REQ_TIMEOUT_MS);
  return true;
}

function clearControlOffer() {
  clearTimeout(ctrlOfferTimer);
  ctrlOfferTimer = null;
  state.pendingControlOffer = null;
}

function showControlOfferNote(peerId, peerName, reqId) {
  const note = document.getElementById('ctrl-offer-modal');
  if (!note) return false;
  state.incomingControlOffer = { peerId, reqId };
  const text = document.getElementById('ctrl-offer-text');
  if (text) text.textContent = `${peerName} size kendi bilgisayarının denetimini vermek istiyor.`;
  note.classList.remove('hidden');
  const bar = document.getElementById('ctrl-offer-timer-bar');
  if (bar) {
    bar.style.transition = 'none';
    bar.style.width = '100%';
    void bar.offsetWidth;
    bar.style.transition = `width ${CTRL_REQ_TIMEOUT_MS}ms linear`;
    bar.style.width = '0%';
  }
  clearTimeout(ctrlOfferNoteTimer);
  ctrlOfferNoteTimer = setTimeout(() => {
    if (state.incomingControlOffer) {
      broadcastTo(state.incomingControlOffer.peerId, {
        type: 'ctrl-offer-res', accepted: false, reqId: state.incomingControlOffer.reqId, reason: 'timeout'
      });
    }
    closeCtrlOfferNote();
  }, CTRL_REQ_TIMEOUT_MS);
  return true;
}

function closeCtrlOfferNote() {
  clearTimeout(ctrlOfferNoteTimer);
  ctrlOfferNoteTimer = null;
  const note = document.getElementById('ctrl-offer-modal');
  if (note) note.classList.add('hidden');
  state.incomingControlOffer = null;
}

const ctrlOfferAcceptBtn = document.getElementById('ctrl-offer-accept');
if (ctrlOfferAcceptBtn) {
  ctrlOfferAcceptBtn.addEventListener('click', () => {
    const offer = state.incomingControlOffer;
    closeCtrlOfferNote();
    if (!offer) return;
    broadcastTo(offer.peerId, { type: 'ctrl-offer-res', accepted: true, reqId: offer.reqId });
  });
}
const ctrlOfferDenyBtn = document.getElementById('ctrl-offer-deny');
if (ctrlOfferDenyBtn) {
  ctrlOfferDenyBtn.addEventListener('click', () => {
    const offer = state.incomingControlOffer;
    closeCtrlOfferNote();
    if (!offer) return;
    broadcastTo(offer.peerId, { type: 'ctrl-offer-res', accepted: false, reqId: offer.reqId, reason: 'denied' });
  });
}

function updateHostControlPill() {
  if (!state.controlledBy) return;
  const peer = state.peers.get(state.controlledBy);
  const name = peer ? displayName(state.controlledBy, peer.name) : 'Diğer kullanıcı';
  const text = document.getElementById('ctrl-pill-text');
  if (text) {
    text.textContent = state.controlOwner === 'remote'
      ? `${name} kontrol ediyor — tıklayarak geri alın`
      : `Kontrol sizde — ${name} siyah imleçle izliyor`;
  }
}

async function setHostControlOwner(owner, peerId, notifyPeer) {
  if (!state.controlledBy || state.controlledBy !== peerId) return;
  const requestedOwner = owner === 'remote' ? 'remote' : 'host';
  const result = await window.electronAPI.setControlOwner(requestedOwner);
  state.controlOwner = result && result.owner === 'remote' ? 'remote' : 'host';
  updateHostControlPill();
  if (notifyPeer) {
    broadcastTo(peerId, {
      type: 'ctrl-owner',
      owner: state.controlOwner,
      hostPoint: result && result.hostPoint ? result.hostPoint : null
    });
  }
}

// Kontrol edilen tarafın izni kapatması (pill'deki Durdur veya karşı tarafın revoke'u).
function stopBeingControlled(notifyPeer) {
  if (notifyPeer && state.controlledBy) {
    broadcastTo(state.controlledBy, { type: 'ctrl-revoke' });
  }
  state.controlledBy = null;
  state.controlOwner = 'host';
  state.remoteControlPointer = null;
  window.electronAPI.setRemoteControl(false);
  const pill = document.getElementById('ctrl-active-pill');
  if (pill) pill.classList.add('hidden');
}

document.getElementById('ctrl-pill-stop').addEventListener('click', () => stopBeingControlled(true));

// GÜVENLİK kill-switch'i: denetim aktifken Ctrl+X'e iki kez basılınca main süreç
// (globalShortcut, pencere odakta olmasa bile) denetimi zaten kapatmıştır; burada
// UI temizlenir ve karşı tarafa ctrl-revoke gönderilir.
if (window.electronAPI.onRemoteControlKilled) {
  window.electronAPI.onRemoteControlKilled(() => {
    if (state.controlledBy) {
      stopBeingControlled(true);
      showToast(t('toast.controlEndedShortcut'), 'info');
    }
  });
}

if (window.electronAPI.onLocalControlTakeover) {
  window.electronAPI.onLocalControlTakeover((data) => {
    if (!state.controlledBy) return;
    state.controlOwner = 'host';
    updateHostControlPill();
    broadcastTo(state.controlledBy, {
      type: 'ctrl-owner',
      owner: 'host',
      hostPoint: data && data.hostPoint ? data.hostPoint : null
    });
  });
}

function closeActiveControlSession(notifyHost) {
  if (notifyHost && state.activeControl) {
    broadcastTo(state.activeControl.hostId, { type: 'ctrl-revoke' });
  }
  remoteOwnerConfirmed = false;
  setRemotePointerActive(false);
  setHostPassivePointer(null, false);
  document.getElementById('remote-modal').classList.add('hidden');
  const formerHost = state.activeControl ? state.activeControl.hostId : null;
  state.activeControl = null;
  window.electronAPI.setRemoteControl(false);
  if (formerHost) updateControlRequestButton(formerHost); // düğme "Denetle"ye döner
}

document.getElementById('remote-stop').addEventListener('click', () => {
  closeActiveControlSession(true);
});

const remoteVid = document.getElementById('remote-vid');
const remoteWrap = remoteVid.closest('.rwrap');
const remotePointer = document.getElementById('remote-pointer');
const remotePointerAvatar = document.getElementById('remote-pointer-avatar');
const remotePointerAvatarFallback = document.getElementById('remote-pointer-avatar-fallback');
const remoteControlState = document.getElementById('remote-control-state');
const remoteControlStateText = document.getElementById('remote-control-state-text');
const remoteControlHelp = document.getElementById('remote-control-help');
const hostPassivePointer = document.getElementById('host-passive-pointer');
let remotePointerActive = false;
let remoteOwnerConfirmed = false;
let pendingTakeoverPoint = null;
let lastRemotePoint = null;
const remotePressedButtons = new Set();
const remotePressedKeys = new Set();

function safeCursorAvatar(value) {
  if (typeof value !== 'string' || value.length > 2_000_000) return '';
  // Kendi avatarım P2P tanımlayıcısıysa yerel blob: adresine çözülür.
  if (window.TSProfileMedia && window.TSProfileMedia.isRef(value)) return safeAvatarUrl(value);
  return /^(https?:\/\/|data:image\/)/i.test(value) ? value : '';
}

function setAuthorizedCursorProfile(name, avatar) {
  if (remotePointerAvatarFallback) {
    remotePointerAvatarFallback.textContent = String(name || 'K').trim().charAt(0).toLocaleUpperCase('tr-TR') || 'K';
  }
  if (!remotePointerAvatar) return;
  const safeAvatar = safeCursorAvatar(avatar);
  if (safeAvatar) remotePointerAvatar.src = safeAvatar;
  else remotePointerAvatar.removeAttribute('src');
}

if (remotePointerAvatar) {
  remotePointerAvatar.addEventListener('error', () => remotePointerAvatar.removeAttribute('src'));
}

function setRemotePointerActive(active) {
  const nextActive = Boolean(active && state.activeControl);
  if (remotePointerActive && !nextActive && state.activeControl) {
    if (lastRemotePoint) {
      remotePressedButtons.forEach(button => {
        sendCtrlEvent({ type: 'mouseup', x: lastRemotePoint.x, y: lastRemotePoint.y, button });
      });
    }
    remotePressedKeys.forEach(key => sendCtrlEvent({ type: 'keyup', key }));
  }
  remotePointerActive = nextActive;
  remotePressedButtons.clear();
  remotePressedKeys.clear();
  if (remotePointer) remotePointer.classList.toggle('active', remotePointerActive);
  if (remoteControlState) remoteControlState.classList.toggle('active', remotePointerActive);
  if (remoteControlStateText) {
    remoteControlStateText.textContent = remotePointerActive
      ? 'Kontrol sizde — bırakmak için ESC'
      : 'İzleme modu — kontrol için tıklayın';
  }
  if (remoteControlHelp) {
    remoteControlHelp.textContent = remotePointerActive
      ? 'Beyaz imleç uzaktaki bilgisayarı kontrol ediyor. İzleme moduna dönmek için ESC.'
      : 'Siyah imleci hareket ettirin. Kontrolü almak için ekrana tıklayın; bırakmak için ESC.';
  }
}

function normalizedPointToOverlay(point) {
  if (!point || !remoteVid.videoWidth || !remoteVid.videoHeight) return null;
  const rect = remoteVid.getBoundingClientRect();
  const scale = Math.min(rect.width / remoteVid.videoWidth, rect.height / remoteVid.videoHeight);
  const pictureWidth = remoteVid.videoWidth * scale;
  const pictureHeight = remoteVid.videoHeight * scale;
  const pictureLeft = rect.left + (rect.width - pictureWidth) / 2;
  const pictureTop = rect.top + (rect.height - pictureHeight) / 2;
  const wrapRect = remoteWrap.getBoundingClientRect();
  return {
    overlayX: pictureLeft - wrapRect.left + Math.max(0, Math.min(1, point.x)) * pictureWidth,
    overlayY: pictureTop - wrapRect.top + Math.max(0, Math.min(1, point.y)) * pictureHeight
  };
}

function setHostPassivePointer(point, visible) {
  if (!hostPassivePointer) return;
  const overlayPoint = normalizedPointToOverlay(point);
  if (!visible || !overlayPoint) {
    hostPassivePointer.classList.remove('visible');
    return;
  }
  hostPassivePointer.style.transform = `translate3d(${overlayPoint.overlayX - 3}px, ${overlayPoint.overlayY - 3}px, 0)`;
  hostPassivePointer.classList.add('visible');
}

// Return coordinates inside the actual video picture. object-fit: contain can add
// letterboxing, so the element's full rectangle can map to the wrong screen point.
function remoteVideoPoint(e) {
  const rect = remoteVid.getBoundingClientRect();
  const sourceWidth = remoteVid.videoWidth || rect.width;
  const sourceHeight = remoteVid.videoHeight || rect.height;
  const scale = Math.min(rect.width / sourceWidth, rect.height / sourceHeight);
  const pictureWidth = sourceWidth * scale;
  const pictureHeight = sourceHeight * scale;
  const pictureLeft = rect.left + (rect.width - pictureWidth) / 2;
  const pictureTop = rect.top + (rect.height - pictureHeight) / 2;
  const localX = e.clientX - pictureLeft;
  const localY = e.clientY - pictureTop;
  if (localX < 0 || localY < 0 || localX > pictureWidth || localY > pictureHeight) return null;
  const wrapRect = remoteWrap.getBoundingClientRect();
  return {
    x: Math.max(0, Math.min(1, localX / pictureWidth)),
    y: Math.max(0, Math.min(1, localY / pictureHeight)),
    overlayX: e.clientX - wrapRect.left,
    overlayY: e.clientY - wrapRect.top
  };
}

function positionRemotePointer(point) {
  if (!remotePointer || !point) return;
  lastRemotePoint = point;
  remotePointer.style.transform = `translate3d(${point.overlayX - 3}px, ${point.overlayY - 3}px, 0)`;
  remotePointer.classList.add('visible');
}

const sendRemoteMove = throttle(point => {
  if (!state.activeControl || !point) return;
  broadcastTo(state.activeControl.hostId, { type: 'ctrl-pointer', point: { x: point.x, y: point.y } });
  if (remotePointerActive && remoteOwnerConfirmed) {
    sendCtrlEvent({ type: 'mousemove', x: point.x, y: point.y });
  } else if (remotePointerActive) {
    pendingTakeoverPoint = { x: point.x, y: point.y };
  }
}, 16);

remoteVid.addEventListener('mouseenter', e => {
  const point = remoteVideoPoint(e);
  if (point) positionRemotePointer(point);
});
remoteVid.addEventListener('mouseleave', () => {
  if (remotePointer) remotePointer.classList.remove('visible');
});
remoteVid.addEventListener('mousemove', e => {
  const point = remoteVideoPoint(e);
  if (!point) {
    if (remotePointer) remotePointer.classList.remove('visible');
    return;
  }
  positionRemotePointer(point);
  sendRemoteMove(point);
});
remoteVid.addEventListener('mousedown', e => {
  const point = remoteVideoPoint(e);
  if (!remotePointerActive || !remoteOwnerConfirmed || !point) return;
  e.preventDefault();
  remotePressedButtons.add(e.button);
  sendCtrlEvent({ type: 'mousedown', x: point.x, y: point.y, button: e.button });
});
remoteVid.addEventListener('mouseup', e => {
  const point = remoteVideoPoint(e);
  if (!remotePointerActive || !remoteOwnerConfirmed || !point || !remotePressedButtons.has(e.button)) return;
  e.preventDefault();
  remotePressedButtons.delete(e.button);
  sendCtrlEvent({ type: 'mouseup', x: point.x, y: point.y, button: e.button });
});
document.addEventListener('mouseup', e => {
  if (!remotePointerActive || !remotePressedButtons.has(e.button) || !lastRemotePoint) return;
  remotePressedButtons.delete(e.button);
  sendCtrlEvent({ type: 'mouseup', x: lastRemotePoint.x, y: lastRemotePoint.y, button: e.button });
});
remoteVid.addEventListener('click', e => {
  if (remotePointerActive || e.button !== 0) return;
  const point = remoteVideoPoint(e);
  if (!point) return;
  e.preventDefault();
  // Activation only takes control; it must not click an app remotely. Moving
  // aligns the real white system cursor with the black preview cursor.
  pendingTakeoverPoint = { x: point.x, y: point.y };
  remoteOwnerConfirmed = false;
  setRemotePointerActive(true);
  broadcastTo(state.activeControl.hostId, { type: 'ctrl-takeover', point: pendingTakeoverPoint });
});
remoteVid.addEventListener('wheel', e => {
  e.preventDefault();
  if (remotePointerActive && remoteOwnerConfirmed) sendCtrlEvent({ type: 'scroll', deltaX: e.deltaX, deltaY: e.deltaY });
}, { passive: false });
remoteVid.addEventListener('contextmenu', e => e.preventDefault());

document.addEventListener('keydown', e => {
  if (document.activeElement && document.activeElement.tagName === 'WEBVIEW') return;
  if (e.key === 'Escape' && state.activeControl && remotePointerActive) {
    e.preventDefault();
    broadcastTo(state.activeControl.hostId, { type: 'ctrl-release' });
    remoteOwnerConfirmed = false;
    setRemotePointerActive(false);
    setHostPassivePointer(null, false);
    return;
  }
  if (state.activeControl && remotePointerActive && remoteOwnerConfirmed && !e.repeat) {
    e.preventDefault();
    remotePressedKeys.add(e.key);
    sendCtrlEvent({ type: 'keydown', key: e.key });
  }
});
document.addEventListener('keyup', e => {
  if (document.activeElement && document.activeElement.tagName === 'WEBVIEW') return;
  if (state.activeControl && remotePointerActive && remoteOwnerConfirmed) {
    e.preventDefault();
    remotePressedKeys.delete(e.key);
    sendCtrlEvent({ type: 'keyup', key: e.key });
  }
});

function sendCtrlEvent(event) {
  if (!state.activeControl) return;
  broadcastTo(state.activeControl.hostId, { type: 'ctrl-event', event });
}

function broadcastTo(peerId, msg) {
  if (state.activeLobbyId) {
    msg.lobbyId = state.activeLobbyId;
  }
  if (!msg._mid) {
    msg._mid = crypto.randomUUID();
  }
  if (mqttClient && mqttClient.connected && state.room) {
    try {
      mqttClient.publish(`teamsync/room/${state.room}/private/${peerId}`, JSON.stringify({
        type: 'room-private',
        id: state.myId,
        target: peerId,
        payload: msg
      }));
    } catch (e) {
      console.warn('MQTT unicast failed:', e);
    }
  }

  const peer = state.peers.get(peerId);
  if (peer && peer.dc && peer.dc.readyState === 'open') {
    try {
      console.log('📤 DC Private gönderiliyor:', peerId, msg.type, msg);
      peer.dc.send(JSON.stringify(msg));
    } catch (e) {
      console.warn('Private WebRTC send error to', peerId, e);
    }
  }
}

// Aynı mesaj (ör. "X sana mesaj gönderdi") art arda spam gibi gelirse her
// seferinde yeni bir toast yığmak yerine görünürdeki toast'ı "(N)" sayacıyla
// güncelleyip zamanlayıcısını sıfırlıyoruz.
let lastToast = null; // { msg, type, el, count, hideTimeout, removeTimeout }

function showToast(msg, type = 'info') {
  const container = document.getElementById('toast-container');
  if (!container) return;

  if (lastToast && lastToast.msg === msg && lastToast.type === type && document.body.contains(lastToast.el)) {
    // Zamanlayıcılar bu girdiyi yakalamalı: `lastToast` sonradan başka bir
    // toast'a dönerse eski kod YENİ toast'ı erken kapatıyor, bu toast'ı ise
    // ekranda sonsuza dek bırakıyordu.
    const entry = lastToast;
    entry.count++;
    entry.el.textContent = `${msg} (${entry.count})`;
    entry.el.classList.remove('show');
    void entry.el.offsetWidth; // reflow: tekrar tetiklemek için animasyonu sıfırla
    entry.el.classList.add('show');
    clearTimeout(entry.hideTimeout);
    clearTimeout(entry.removeTimeout);
    entry.hideTimeout = setTimeout(() => {
      entry.el.classList.remove('show');
      entry.removeTimeout = setTimeout(() => entry.el.remove(), 300);
    }, 3000);
    return;
  }

  const toast = document.createElement('div');
  toast.className = `toast toast-${type}`;
  toast.textContent = msg;
  container.appendChild(toast);
  setTimeout(() => toast.classList.add('show'), 10);

  const entry = { msg, type, el: toast, count: 1, hideTimeout: null, removeTimeout: null };
  entry.hideTimeout = setTimeout(() => {
    toast.classList.remove('show');
    entry.removeTimeout = setTimeout(() => toast.remove(), 300);
  }, 3000);
  lastToast = entry;
}

// Gelen sunucu davetini tam ekran modal yerine sağ altta bildirim kartı olarak gösterir.
// Aynı anda tek davet bildirimi durur; 15 sn içinde yanıtlanmazsa kendiliğinden kapanır.
let activeInviteToast = null;
function showServerInviteNotification(invite) {
  const container = document.getElementById('toast-container');
  if (!container) return;

  // Önceki davet bildirimi hâlâ açıksa kaldır, yenisi onun yerine geçsin
  if (activeInviteToast) {
    clearTimeout(activeInviteToast.timeout);
    activeInviteToast.el.remove();
    activeInviteToast = null;
  }

  const toast = document.createElement('div');
  toast.className = 'toast toast-info invite-toast';
  toast.innerHTML = `
    <div class="invite-toast-text"><b>${escapeHtml(invite.name || 'Arkadaşın')}</b> seni sunucusuna davet ediyor.</div>
    <div class="invite-toast-actions">
      <button class="btn-sec btn-sm invite-toast-deny">Reddet</button>
      <button class="btn-pri btn-sm invite-toast-accept">Katıl</button>
    </div>
  `;
  container.appendChild(toast);
  setTimeout(() => toast.classList.add('show'), 10);

  const dismiss = () => {
    clearTimeout(entry.timeout);
    toast.classList.remove('show');
    setTimeout(() => toast.remove(), 300);
    if (activeInviteToast && activeInviteToast.el === toast) activeInviteToast = null;
  };

  toast.querySelector('.invite-toast-accept').addEventListener('click', () => {
    dismiss();
    acceptServerInvite(invite);
  });
  toast.querySelector('.invite-toast-deny').addEventListener('click', dismiss);

  const entry = { el: toast, timeout: setTimeout(dismiss, 15000) };
  activeInviteToast = entry;
}

// Daveti kabul et: odadaysa çık, giriş formunu doldurup katıl butonunu tetikle
function acceptServerInvite(invite) {
  if (state.room) disconnectApp();

  document.getElementById('step-action').classList.add('hidden');
  document.querySelector('.login-card').classList.remove('expanded');

  const joinIdInput = document.getElementById('join-id');
  const joinPwInput = document.getElementById('join-password');
  const btnJoin = document.getElementById('btn-join');
  if (joinIdInput && btnJoin) {
    joinIdInput.value = invite.roomId;
    if (joinPwInput) joinPwInput.value = invite.password || '';
    // Başka bir katılma hâlâ bekliyorsa (15 sn'lik bekleme) Katıl düğmesi
    // kilitliydi: click() hiçbir şey yapmıyor, kabul edilen arama boşa gidiyor,
    // "Katılınıyor" penceresi de ekranda kalıyordu. Bekleyen işlemi bitir.
    if (btnJoin.disabled) {
      if (activeRoomOperation) { activeRoomOperation.cancelled = true; finishRoomOperation(activeRoomOperation); }
      if (state.joinTimeout) { clearTimeout(state.joinTimeout); state.joinTimeout = null; }
      state.isJoining = false;
      btnJoin.disabled = false;
      btnJoin.textContent = t('common.join');
    }
    btnJoin.click();
  }
}

// Ortak Tarayıcı durumunu ve webview'i tamamen sıfırlar. Hem kart kapanışında
// (closeAllCards) hem odadan çıkışta (disconnectApp) çağrılır: webview src'si
// sıfırlanmazsa kart gizli kalsa bile içindeki video sesi çalmaya devam ediyor.
function resetSharedBrowserState() {
  if (!state.sb) return;
  state.sb.joinedActivity = false;
  state.sb.host = null;
  state.sb.startedAt = 0;
  state.sb.lastUrl = '';
  state.sb.lastNavTs = 0;
  state.sb.lastVideoSyncTs = 0;
  state.sb.remoteVideoSyncTs = 0;
  state.sb.remoteEcho = null;
  state.sb.lastVideoState = null;
  state.sb.lastActionTs = 0;
  state.sb.lastRoutineSyncTs = 0;
  state.sb.authorized = [];
  state.sb.authTs = 0;
  // Reset gezinmesi yayınlanmasın diye "uzaktan uygulanmış" say
  state.sb.appliedRemoteUrl = 'https://duckduckgo.com';
  state.sb.remoteNavTs = Date.now();
  const sbWebview = document.getElementById('sb-webview');
  if (sbWebview) {
    // Önce çalan medyayı kesin durdur: kart bu noktada çoktan display:none
    // olabiliyor ve gizli webview'de src ataması güvenilir değil — eskiden
    // video arka planda sesiyle birlikte çalmaya devam edebiliyordu.
    if (typeof sbStopPlayback === 'function') sbStopPlayback();
    // Park hedefi about:blank (duckduckgo değil): anında commit olur, sayfayı
    // kesin öldürür ve gecikmiş bir uzak yüklemenin, kullanıcının sonraki
    // gezinmesini ezmesi gibi bir yarış bırakmaz. Host kartı yeniden açarken
    // duckduckgo'yu zaten kendisi yükler (act-sb handler'ındaki about:blank
    // kontrolü), misafir de kurucunun adresine gider.
    try { sbWebview.src = 'about:blank'; } catch (e) {}
    // Gezinmenin gerçekten tuttuğunu doğrula; tutmadıysa park edene dek dene
    // (gizli webview'de src ataması sessizce başarısız olabiliyor ve YouTube
    // oynatıcısı arka planda videoyu yeniden başlatabiliyordu)
    if (typeof sbEnsureParked === 'function') setTimeout(() => sbEnsureParked(0), 800);
  }
  if (typeof sbUpdateControlsUI === 'function') sbUpdateControlsUI();
}

function closeAllCards(leaveLobby = false, except = null) {
  if (leaveLobby) {
    leaveActiveLobby();
  }
  
  if (document.activeElement) {
    try { document.activeElement.blur(); } catch(e){}
  }

  ['wb-card', 'wt-card', 'sb-card', 'uno-card', 'poll-card', 'lvs-card', 'wheel-card', 'namecity-card'].forEach(id => {
    if (id === except) return;
    const el = document.getElementById(id);
    if (el) el.classList.add('hidden');
    // exitFocus tam ekranı da bırakır ve kilidi sıfırlar — kilitli/tam ekran
    // karttaki eski donma senaryoları burada kendiliğinden çözülür.
    if (focusedCard && focusedCard.id === id) exitFocus();
  });

  // Her şey kapanıyorsa odakta kalan başka ne varsa (ör. video kartı) onu da
  // bırak. Eski sistem burada kartı gizli #focus-area içinde yetim bırakıp
  // ekran paylaşımı kartını kaybediyordu; v2'de kart zaten #grid'de kalır.
  if (!except && focusedCard) exitFocus();

  if (state.wt && except !== 'wt-card') {
    if (state.wt.player && state.wt.player.stopVideo) {
      try { state.wt.player.stopVideo(); } catch(e){}
    }
    state.wt.joinedActivity = false;
  }
  if (state.sb && except !== 'sb-card') {
    resetSharedBrowserState();
  }
  if (state.uno && except !== 'uno-card') {
    state.uno.host = null;
    state.uno.started = false;
    state.uno.joinedActivity = false;
    state.uno.players = [];
    state.uno.hand = [];
    state.uno.hands = {};
    state.uno.winnerId = null;
    const g = document.getElementById('uno-game'); if (g) g.classList.add('hidden');
    const ov = document.getElementById('uno-over'); if (ov) ov.classList.add('hidden');
    const lb = document.getElementById('uno-lobby'); if (lb) lb.classList.remove('hidden');
  }

  const empty = document.getElementById('empty-state');
  if (empty) empty.classList.add('hidden');
}

function throttle(fn, wait) {
  let last = 0;
  return (...args) => {
    const now = Date.now();
    if (now - last >= wait) { last = now; fn(...args); }
  };
}

function getVideoConstraints() {
  const q = document.getElementById('quality-select').value;
  if (q === 'high') return { width: { ideal: 1920 }, height: { ideal: 1080 }, frameRate: { ideal: 60 } };
  if (q === 'low') return { width: { ideal: 854 }, height: { ideal: 480 }, frameRate: { ideal: 15 } };
  return { width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 30 } };
}

function limitVideoBitrate(sender) {
  try {
    const params = sender.getParameters();
    if (!params.encodings) params.encodings = [{}];
    
    const q = document.getElementById('quality-select').value;
    let maxBitrate = 1500000; // default 1.5 Mbps
    if (q === 'high') maxBitrate = 4000000; // 4 Mbps
    if (q === 'low') maxBitrate = 500000; // 500 kbps
    
    params.encodings[0].maxBitrate = maxBitrate;
    sender.setParameters(params);
  } catch (e) {
    console.warn("Bitrate limit error:", e);
  }
}

function disconnectApp() {
  // Birebir aramada karşı tarafa "kapattım" de (eşler aşağıda silinmeden önce).
  if (window.TSDirectCall && typeof window.TSDirectCall.announceEnd === 'function') {
    try { window.TSDirectCall.announceEnd(); } catch (e) { console.warn('[leave] call_end gönderilemedi', e); }
  }
  // Katılım zaman aşımı odadan çıkınca da durmalı; yoksa sonraki odada/ana
  // ekranda eski "katılamadı" akışı tetikleniyordu.
  if (state.joinTimeout) { clearTimeout(state.joinTimeout); state.joinTimeout = null; }
  // Odadan çıkarken Ortak Tarayıcı'yı sıfırla — kart aşağıda sadece
  // GİZLENİYOR; webview boşaltılmazsa izlenen videonun sesi odadan
  // çıktıktan sonra da arka planda çalmaya devam ediyordu.
  resetSharedBrowserState();
  // Ekran paylaşımı sürerken çıkılırsa yalnızca izleri durdurmak yetmiyordu:
  // isSharing/screenStream/düğme/kart kalıyor, sonraki odada yeni gelenlere
  // siyah bir paylaşım kartı gidiyordu. Paylaşımı gerçek yoldan kapat.
  if (state.isSharing || state.screenStream) {
    try { stopScreenShare(); } catch (e) { console.warn('[leave] paylaşım kapatılamadı', e); }
  }
  // Etkinlik lobisinden çıkılmazsa eski activeLobbyId sonraki odada gelen
  // tüm etkinlik mesajlarını düşürüyor, gidenleri ölü lobi kimliğiyle
  // damgalıyordu.
  if (state.activeLobbyId && typeof window.leaveActiveLobby === 'function') {
    try { window.leaveActiveLobby(); } catch (e) { console.warn('[leave] lobi kapatılamadı', e); }
  }
  state.lobbies = [];
  // Odadan alınan TURN listesi o odaya aittir; sonraki odaya taşınmasın.
  state.sharedTurn = null;
  state.sharedTurnSerialized = null;
  state.activeLobbyId = null;
  state.isLobbyHost = false;
  state.spectating = false;
  // Kayıt sürüyorsa önce düzgünce bitir: aksi halde izler durduruluyor ama
  // MediaRecorder hiç stop edilmediği için kayıt dosyası asla inmiyordu.
  if (state.isRecording) stopRecording();
  if (window.electronAPI && window.electronAPI.stopCloudflared) window.electronAPI.stopCloudflared();
  if (state.localStream) state.localStream.getTracks().forEach(t => t.stop());
  const tb = document.querySelector('.top-bar'); if(tb) tb.style.display = 'none';
  if (state.screenStream) state.screenStream.getTracks().forEach(t => t.stop());
  if (state.processedStream) state.processedStream.getTracks().forEach(t => t.stop());
  if (state.rawMicStream) { state.rawMicStream.getTracks().forEach(t => t.stop()); state.rawMicStream = null; }
  if (state.rnnoiseFilterNode && window.RNNoiseSuppression) {
    window.RNNoiseSuppression.releaseFilter(state.rnnoiseFilterNode);
  }
  state.rnnoiseFilterNode = null;
  state.rnnoiseActive = false;
  state.rnnoiseStatus = 'off';
  if (state.audioCtx && state.audioCtx.state !== 'closed') state.audioCtx.close();
  if (state.gateAudioCtx && state.gateAudioCtx.state !== 'closed') state.gateAudioCtx.close();
  if (state.remoteAudioCtx && state.remoteAudioCtx.state !== 'closed') {
    try { state.remoteAudioCtx.close(); } catch(e) {}
  }
  // Kapanan bağlam referansı kalırsa bir sonraki aramada ses yükseltme
  // zinciri ölü bağlama kuruluyor ve karşı taraf hiç duyulmuyordu.
  state.remoteAudioCtx = null;
  
  if (window.electronAPI.stopDiscovery) {
    window.electronAPI.stopDiscovery();
  }
  
  // Kendi çıkışımızda peer'ları sessizce temizle: "X ayrıldı" bildirimleri ve
  // kurucu halefi seçimi (bizi yanlışlıkla yeni sahip yapıyordu) çalışmasın.
  state.leavingRoom = true;
  try {
    for (const id of Array.from(state.peers.keys())) {
      removePeer(id);
    }
  } finally {
    state.leavingRoom = false;
  }
  state.peers.clear();
  state.speakingPeers.clear();
  
  document.getElementById('users').innerHTML = '';
  document.getElementById('msgs').innerHTML = '';
  if (window.TSTiles) window.TSTiles.clear();
  if (state.roomPresenceOf) state.roomPresenceOf = {};
  lastChatEntry = null;
  releaseChatBlobUrls();
  fileBuffer.clear();
  state.incomingDMFiles = {};
  
  const grid = document.getElementById('grid');
  // Beyaz Tahta da kapanır ve içeriği silinir: eskiden açık bırakılıyordu ve
  // bir sonraki odaya girildiğinde önceki odanın çizimleri wb2-sync ile
  // karşı tarafa gidiyordu.
  document.querySelectorAll('.vcard').forEach(el => el.classList.add('hidden'));
  if (typeof window.whiteboardReset === 'function') window.whiteboardReset();
  if (!document.getElementById('empty-state')) {
    const empty = document.createElement('div');
    empty.id = 'empty-state';
    empty.className = 'empty';
    empty.innerHTML = `<h2><svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-3px;"><circle cx="12" cy="12" r="2"></circle><path d="M16.24 7.76a6 6 0 0 1 0 8.49"></path><path d="M7.76 16.24a6 6 0 0 1 0-8.49"></path><path d="M19.07 4.93a10 10 0 0 1 0 14.14"></path><path d="M4.93 19.07a10 10 0 0 1 0-14.14"></path></svg> <span data-i18n="room.waiting">${escapeHtml(t('room.waiting'))}</span></h2><p data-i18n="room.waitingDesc">${escapeHtml(t('room.waitingDesc'))}</p>`;
    grid.prepend(empty);
  }
  
  if (state.pttMode) {
    window.electronAPI.unregisterPTT();
  }
  
  if (mqttClient) {
    mqttClient.end();
    mqttClient = null;
  }
  if (internetAnnounceInterval) {
    clearInterval(internetAnnounceInterval);
    internetAnnounceInterval = null;
  }

  state.room = null;
  // Sesli oturum bitti: güç tasarrufu engeli ve yükseltilmiş süreç önceliği
  // kaldırılsın (boştayken pil/CPU tüketimini artırmasın).
  setVoiceSessionActive(false);
  state.pendingJoinReq = null;
  state.joinAcceptanceRoom = null;
  clearInterval(joinReqRetryTimer);
  state.moderators = new Set();
  state.serverMutedIds = new Set();
  state.bannedIds = new Set();
  // Sunucudan çıkınca susturma da kalkar (odaya özel).
  state.serverMuted = false;
  // Mikrofon durumu bir sonraki odaya taşınmasın: Bas-Konuş'un tuşlar arası
  // "kapalı"sı ve kurucu susturması kullanıcının kendi tercihi değildir.
  // Eskiden sonraki odaya istemeden susturulmuş giriliyor, uygulama yeniden
  // açılınca da bu durum "kendini susturdu" diye kaydediliyordu.
  if (state.pttMode) {
    state.selfMicOn = state.prePttMic !== false;
    // Bas-Konuş kısayolu oda dışında kayıtlı kalmasın (yedek yolda Space
    // sistem genelinde yutuluyordu); sonraki odada startApp yeniden kurar.
    state.pttMode = false;
    try { window.electronAPI && window.electronAPI.unregisterPTT && window.electronAPI.unregisterPTT(); } catch (e) {}
    const pttBtnEl = document.getElementById('ptt');
    if (pttBtnEl) { pttBtnEl.classList.add('hidden'); pttBtnEl.classList.remove('active'); }
  }
  state.pttActive = false;
  clearTimeout(state.pttFallbackTimer);
  // Sağırken mikrofon kapalı kalmalı; sağırlık kalkınca kendi tercihine dönülür.
  if (state.deafened) {
    state.preDeafenMic = state.selfMicOn !== false;
    state.selfMicOn = false;
  }
  state.micEnabled = state.selfMicOn !== false && !state.deafened;
  // Düğme gerçek durumu göstersin (eskiden 'off' sınıfı eski odadan kalıyordu).
  document.getElementById('mic')?.classList.toggle('off', !state.micEnabled);
  state.founderId = null;
  state.isRoomFounder = false;
  state.founderTerm = 0;
  state.pendingFounderClaim = null;
  // Katılırken (kimseye ulaşmadan) çıkılırsa bayrak kalıp sonraki odayı bozuyordu.
  state.isJoining = false;
  document.getElementById('founder-settings').classList.add('hidden');

  document.getElementById('app').classList.add('hidden');
  document.getElementById('login').classList.remove('hidden');
  
  // Sadece step-action'ı göster
  document.getElementById('step-name').classList.add('hidden');
  document.getElementById('step-join').classList.add('hidden');
  document.getElementById('step-create').classList.add('hidden');
  document.getElementById('step-add-friend').classList.add('hidden');
  document.getElementById('step-action').classList.remove('hidden'); document.querySelector('.login-card').classList.add('expanded');
  
  // Arkadaş listesini güncelle (sunucudan çıktığımızı bildir)
  renderFriends();
}



function initFileTransfer() {
  const dropOverlay = document.getElementById('drop-overlay');
  
  document.addEventListener('dragover', e => { e.preventDefault(); dropOverlay.classList.add('active'); });
  document.addEventListener('dragleave', e => { if(e.target === dropOverlay) dropOverlay.classList.remove('active'); });
  document.addEventListener('drop', e => {
    e.preventDefault(); dropOverlay.classList.remove('active');
    if (!e.dataTransfer.files.length) return;
    // Kabukta hangi görünüm açıksa dosya oraya gider: DM'deyken odaya değil
    // arkadaşa, arkadaş listesindeyken hiçbir yere.
    const shellView = window.TSShell && window.TSShell.isActive() ? window.TSShell.view() : 'call';
    if (shellView === 'dm') { if (typeof window.sendDMFile === 'function') window.sendDMFile(e.dataTransfer.files[0]); }
    else if (shellView === 'call') sendFile(e.dataTransfer.files[0]);
  });
  
  document.getElementById('fbtn').addEventListener('click', event => {
    if (typeof window.openDMAttachmentMenu === 'function') window.openDMAttachmentMenu(event.currentTarget, 'finput', 'room');
    else document.getElementById('finput').click();
  });
  document.getElementById('finput').addEventListener('change', (e) => {
    if (e.target.files.length) sendFile(e.target.files[0]);
  });
}

// Sohbetteki "Önizle" butonu için uygulama içi modal: paylaşılan .txt/.pdf
// dosyasını yeni bir pencere açmadan aynı ekranda gösterir.
// NOT: CSP connect-src blob: içermediği için fetch(blobUrl) çalışmaz
// (bkz. js/media-collect.js) — Blob/File nesnesi doğrudan alınır, .text()
// ile okunur ve önizleme için kendi blob URL'i burada üretilir.
let fpRawText = '';
let fpHits = [];
let fpHitIndex = -1;
let fpSearchDebounce = 0;
let fpCaseSensitive = false;

// "aaaa...a" gibi milyonlarca eşleşmesi olan bir dosyada tüm eşleşmeleri
// <mark> ile sarmak yüz binlerce DOM elemanı üretip arayüzü kilitliyordu.
// İlk N eşleşme vurgulanır, geri kalan metin düz kalır ama görünür/kaydırılabilir
// olmaya devam eder.
const FP_MAX_HIGHLIGHTS = 500;
// Çok büyük bir metin dosyasının tamamını .textContent'e basmak da (yükleme
// anında, arama olmadan bile) donmaya sebep olabiliyordu; önizleme belli bir
// boyuttan sonra kesilir, tam içerik için indirme kullanılır.
const FP_MAX_PREVIEW_BYTES = 4 * 1024 * 1024;

function fpEscapeRegExp(s) { return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'); }

// Metin önizlemesinde arama: eşleşmeleri <mark> ile sarar, escapeHtml() ile
// XSS'e kapalı tutar (bkz. satır ~7004).
function fpRenderHighlights(query) {
  const textEl = document.getElementById('fp-text');
  const countEl = document.getElementById('fp-search-count');
  fpHits = [];
  fpHitIndex = -1;
  if (!query) {
    textEl.textContent = fpRawText;
    if (countEl) countEl.textContent = '';
    return;
  }
  const re = new RegExp(fpEscapeRegExp(query), fpCaseSensitive ? 'g' : 'gi');
  let html = '';
  let lastIndex = 0;
  let match;
  let n = 0;
  let truncated = false;
  while ((match = re.exec(fpRawText)) !== null) {
    if (n >= FP_MAX_HIGHLIGHTS) { truncated = true; break; }
    html += escapeHtml(fpRawText.slice(lastIndex, match.index));
    html += `<mark class="fp-hit" data-hit="${n}">${escapeHtml(match[0])}</mark>`;
    lastIndex = match.index + match[0].length;
    n++;
    if (match[0].length === 0) re.lastIndex++;
  }
  html += escapeHtml(fpRawText.slice(lastIndex));
  textEl.innerHTML = html;
  fpHits = Array.from(textEl.querySelectorAll('.fp-hit'));
  if (countEl) countEl.textContent = fpHits.length ? `0/${fpHits.length}${truncated ? '+' : ''}` : '0/0';
  if (fpHits.length) fpGoToHit(0);
}

function fpGoToHit(index) {
  if (!fpHits.length) return;
  if (fpHitIndex >= 0 && fpHits[fpHitIndex]) fpHits[fpHitIndex].classList.remove('fp-hit-active');
  fpHitIndex = ((index % fpHits.length) + fpHits.length) % fpHits.length;
  const hit = fpHits[fpHitIndex];
  hit.classList.add('fp-hit-active');
  hit.scrollIntoView({ block: 'center' });
  const countEl = document.getElementById('fp-search-count');
  if (countEl) countEl.textContent = `${fpHitIndex + 1}/${fpHits.length}`;
}

function openFilePreview(blob, name) {
  const modal = document.getElementById('file-preview-modal');
  if (!modal) return;

  const previewUrl = URL.createObjectURL(blob);
  modal.dataset.previewUrl = previewUrl;

  document.getElementById('fp-name').textContent = name;
  const dl = document.getElementById('fp-download');
  dl.href = previewUrl;
  dl.download = name;

  const textEl = document.getElementById('fp-text');
  const frameEl = document.getElementById('fp-frame');
  const videoEl = document.getElementById('fp-video');
  const searchBar = document.getElementById('fp-search');
  const searchInput = document.getElementById('fp-search-input');
  textEl.classList.add('hidden');
  frameEl.classList.add('hidden');
  videoEl.classList.add('hidden');
  textEl.textContent = '';
  frameEl.removeAttribute('src');
  videoEl.pause();
  videoEl.removeAttribute('src');
  videoEl.load();
  searchBar.classList.add('hidden');
  searchInput.value = '';
  window.clearTimeout(fpSearchDebounce);
  fpRawText = ''; fpHits = []; fpHitIndex = -1;
  fpCaseSensitive = false;
  document.getElementById('fp-search-case')?.setAttribute('aria-pressed', 'false');

  if (isVideoFile(name, blob.type)) {
    videoEl.src = previewUrl;
    videoEl.classList.remove('hidden');
  } else if (isPdfFile(name, blob.type)) {
    frameEl.src = previewUrl;
    frameEl.classList.remove('hidden');
  } else {
    searchBar.classList.remove('hidden');
    textEl.classList.remove('hidden');
    const isTruncated = blob.size > FP_MAX_PREVIEW_BYTES;
    const readTarget = isTruncated ? blob.slice(0, FP_MAX_PREVIEW_BYTES) : blob;
    readTarget.text().then(txt => {
      fpRawText = txt;
      textEl.textContent = txt;
      if (isTruncated) {
        showToast(`Dosya büyük, yalnızca ilk ${formatFileSize(FP_MAX_PREVIEW_BYTES)} gösteriliyor. Tamamı için indir.`, 'info');
      }
    }).catch(() => {});
  }

  modal.classList.remove('hidden');
  modal.setAttribute('aria-hidden', 'false');
}

function closeFilePreview() {
  const modal = document.getElementById('file-preview-modal');
  if (!modal || modal.classList.contains('hidden')) return;
  modal.classList.add('hidden');
  modal.setAttribute('aria-hidden', 'true');
  document.getElementById('fp-frame')?.removeAttribute('src');
  const videoEl = document.getElementById('fp-video');
  if (videoEl) { videoEl.pause(); videoEl.removeAttribute('src'); videoEl.load(); }
  if (modal.dataset.previewUrl) {
    URL.revokeObjectURL(modal.dataset.previewUrl);
    delete modal.dataset.previewUrl;
  }
  fpRawText = ''; fpHits = []; fpHitIndex = -1;
  window.clearTimeout(fpSearchDebounce);
}

function initFilePreviewModal() {
  const modal = document.getElementById('file-preview-modal');
  if (!modal) return;
  document.getElementById('fp-close').addEventListener('click', closeFilePreview);

  // DM dosya balonları renderDMs() ile her mesajda yeniden çiziliyor, bu yüzden
  // doğrudan addEventListener yerine delegasyon kullanılır.
  document.addEventListener('click', (e) => {
    const btn = e.target instanceof Element ? e.target.closest('[data-dm-preview]') : null;
    if (!btn) return;
    const blob = dataUrlToBlob(btn.dataset.dmPreview);
    if (blob) openFilePreview(blob, btn.dataset.dmPreviewName || 'dosya');
  });
  modal.addEventListener('click', (e) => { if (e.target === modal) closeFilePreview(); });

  const searchInput = document.getElementById('fp-search-input');
  searchInput.addEventListener('input', (e) => {
    // Büyük dosyalarda her tuşta yeniden vurgulamak gereksiz iş demek;
    // yazma bitene kadar kısa bir gecikmeyle ertelenir.
    const value = e.target.value;
    window.clearTimeout(fpSearchDebounce);
    fpSearchDebounce = window.setTimeout(() => fpRenderHighlights(value), 150);
  });
  searchInput.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      window.clearTimeout(fpSearchDebounce);
      fpRenderHighlights(searchInput.value);
      fpGoToHit(fpHitIndex + (e.shiftKey ? -1 : 1));
    } else if (e.key === 'Escape') { e.stopPropagation(); searchInput.blur(); }
  });
  document.getElementById('fp-search-next').addEventListener('click', () => fpGoToHit(fpHitIndex + 1));
  document.getElementById('fp-search-prev').addEventListener('click', () => fpGoToHit(fpHitIndex - 1));

  const caseBtn = document.getElementById('fp-search-case');
  caseBtn.addEventListener('click', () => {
    fpCaseSensitive = !fpCaseSensitive;
    caseBtn.setAttribute('aria-pressed', String(fpCaseSensitive));
    fpRenderHighlights(searchInput.value);
  });

  document.addEventListener('keydown', (e) => {
    if (modal.classList.contains('hidden')) return;
    if (e.key === 'Escape') { closeFilePreview(); return; }
    // Metin önizlemesindeyken Ctrl/Cmd+F tarayıcı aramasını değil, kendi arama kutumuzu açsın.
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f' && !document.getElementById('fp-search').classList.contains('hidden')) {
      e.preventDefault();
      searchInput.focus();
      searchInput.select();
    }
  });
}

function appendFileMsg(fileId, name, size, incoming, mime) {
  const wrap = document.getElementById('msgs');
  const div = document.createElement('div');
  div.className = 'msg-file';
  div.id = 'file-' + fileId;
  div.innerHTML = `
    <div class="icon">${fileCardIcon(name, mime)}</div>
    <div class="info">
      <div class="name">${escapeHtml(name)}</div>
      <div class="muted">${(size/1024/1024).toFixed(2)} MB</div>
      <div class="prog-wrap"><div class="prog" id="prog-${fileId}"></div></div>
    </div>
  `;
  wrap.appendChild(div);
  wrap.scrollTop = wrap.scrollHeight;
}

function removeFileProgress(fileId) {
  document.querySelector(`#file-${fileId} .prog-wrap`)?.remove();
}

function updateFileProgress(fileId, received, total) {
  const progress = document.getElementById(`prog-${fileId}`);
  if (!progress || !Number.isFinite(total) || total <= 0) return;
  const percent = Math.min(100, Math.max(0, received / total * 100));
  progress.style.width = `${percent}%`;
  if (percent >= 100) progress.parentElement?.remove();
}

// Büyük dosyalarda göndermeyi engellemek yerine kullanıcıyı uyarıp onayına
// bırakır. "Bir daha gösterme" işaretlenirse tercih localStorage'da kalıcı
// olarak saklanır ve bir sonraki büyük dosyada uyarı tekrar gösterilmez.
function confirmLargeFileSend(file) {
  return new Promise((resolve) => {
    if (localStorage.getItem(ROOM_FILE_WARN_SKIP_KEY) === '1') { resolve(true); return; }

    let modal = document.getElementById('large-file-warn-modal');
    if (!modal) {
      modal = document.createElement('div');
      modal.id = 'large-file-warn-modal';
      modal.className = 'hidden';
      modal.style.cssText = 'position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: color-mix(in srgb, var(--bg-dark) 82%, transparent); z-index: 10000; display: flex; align-items: center; justify-content: center;';
      modal.innerHTML = `
        <div class="mcard" style="background: var(--bg-card); color: var(--txt-main); border: 1px solid color-mix(in srgb, var(--txt-main) 14%, transparent); border-radius: 8px; box-shadow: none; width: min(400px, calc(100vw - 32px)); padding: 24px; text-align: center;">
          <h3 style="margin: 0 0 12px; font-size: 18px; color: var(--txt-main); display: flex; align-items: center; justify-content: center; gap: 8px;"><span aria-hidden="true" style="display: inline-flex; color: var(--warn);">${uiIcon('alert', 20)}</span><span id="large-file-warn-title"></span></h3>
          <p id="large-file-warn-message" style="margin-bottom: 18px; color: var(--txt-mut); font-size: 14px; line-height: 1.5;"></p>
          <label style="display: flex; align-items: center; gap: 8px; margin-bottom: 20px; color: var(--txt-mut); font-size: 13px; cursor: pointer; justify-content: center;">
            <input type="checkbox" id="large-file-warn-skip" style="width: 16px; height: 16px; cursor: pointer;" />
            <span id="large-file-warn-skip-label"></span>
          </label>
          <div style="display: flex; gap: 12px; justify-content: center;">
            <button id="large-file-warn-yes" class="btn-pri btn-danger" style="flex: 1; padding: 10px; border-radius: 8px; border: none; font-weight: bold; cursor: pointer; transition: 0.2s;"></button>
            <button id="large-file-warn-no" class="btn-sec" style="flex: 1; padding: 10px; border-radius: 8px; background: var(--bg-hover); border: 1px solid color-mix(in srgb, var(--txt-main) 16%, transparent); color: var(--txt-main); font-weight: bold; cursor: pointer; transition: 0.2s;"></button>
          </div>
        </div>
      `;
      document.body.appendChild(modal);
    }

    document.getElementById('large-file-warn-title').textContent = t('largeFile.title');
    document.getElementById('large-file-warn-skip-label').textContent = t('largeFile.skip');
    document.getElementById('large-file-warn-yes').textContent = t('largeFile.send');
    document.getElementById('large-file-warn-no').textContent = t('common.cancel');
    document.getElementById('large-file-warn-message').innerText =
      t('largeFile.body', { name: file.name, size: (file.size / 1024 / 1024).toFixed(1) });
    const skipBox = document.getElementById('large-file-warn-skip');
    skipBox.checked = false;
    modal.classList.remove('hidden');

    const yesBtn = document.getElementById('large-file-warn-yes');
    const noBtn = document.getElementById('large-file-warn-no');

    const cleanup = () => {
      modal.classList.add('hidden');
      yesBtn.removeEventListener('click', onYes);
      noBtn.removeEventListener('click', onNo);
    };

    const onYes = () => {
      if (skipBox.checked) localStorage.setItem(ROOM_FILE_WARN_SKIP_KEY, '1');
      cleanup();
      resolve(true);
    };
    const onNo = () => { cleanup(); resolve(false); };

    yesBtn.addEventListener('click', onYes);
    noBtn.addEventListener('click', onNo);
  });
}

async function sendFile(file) {
  if (!file) return;
  if (file.size > LARGE_ROOM_FILE_WARN_THRESHOLD) {
    const proceed = await confirmLargeFileSend(file);
    if (!proceed) return;
  }
  const fileId = crypto.randomUUID();
  appendFileMsg(fileId, file.name, file.size, false, file.type);

  const activePeers = Array.from(state.peers.values()).filter(p => p.dc && p.dc.readyState === 'open');
  
  if (activePeers.length > 0) {
    // Send via WebRTC Data Channels
    const metaMsg = JSON.stringify({ type: 'file-meta', id: fileId, name: file.name, size: file.size, mime: file.type });
    activePeers.forEach(peer => {
      try { peer.dc.send(metaMsg); } catch(e) {}
    });

    let offset = 0;
    while (offset < file.size) {
      const slice = file.slice(offset, offset + CHUNK_SIZE);
      const chunk = new Uint8Array(await slice.arrayBuffer());
      const header = new TextEncoder().encode(JSON.stringify({ id: fileId, fromId: state.myId }) + '|');
      const msgBuf = new Uint8Array(header.length + chunk.length);
      msgBuf.set(header);
      msgBuf.set(chunk, header.length);

      for (const peer of activePeers) {
        if (peer.dc && peer.dc.readyState === 'open') {
          while (peer.dc.bufferedAmount > 2 * 1024 * 1024) {
            await new Promise(r => setTimeout(r, 50));
          }
          try { peer.dc.send(msgBuf); } catch(e){}
        }
      }
      
      offset += chunk.length;
      updateFileProgress(fileId, offset, file.size);
    }

    const doneMsg = JSON.stringify({ type: 'file-done', id: fileId });
    activePeers.forEach(peer => {
      try { peer.dc.send(doneMsg); } catch(e) {}
    });
  } else if (mqttClient && mqttClient.connected && state.room) {
    // Fallback to MQTT (safe for small files, warning printed for larger files)
    if (file.size > 2 * 1024 * 1024) {
      showToast(t('toast.largeFileMqttWarning'), "warn");
    }
    broadcast({ type: 'file-meta', id: fileId, name: file.name, size: file.size, mime: file.type });

    let offset = 0;
    while (offset < file.size) {
      const slice = file.slice(offset, offset + CHUNK_SIZE);
      const chunk = new Uint8Array(await slice.arrayBuffer());
      const header = new TextEncoder().encode(JSON.stringify({ id: fileId, fromId: state.myId }) + '|');
      const msgBuf = new Uint8Array(header.length + chunk.length);
      msgBuf.set(header);
      msgBuf.set(chunk, header.length);

      try {
        // QoS 1: DM medya transferindeki aynı sessiz-chunk-kaybı riskini taşıyor.
        mqttClient.publish(`teamsync/room/${state.room}/file`, msgBuf, { qos: 1 });
      } catch (e) {
        console.warn('MQTT file send failed:', e);
      }
      
      offset += chunk.length;
      updateFileProgress(fileId, offset, file.size);
      
      await new Promise(r => setTimeout(r, 15)); // avoid flooding
    }
    broadcast({ type: 'file-done', id: fileId });
  }

  const div = document.getElementById('file-' + fileId);
  if (div) {
    removeFileProgress(fileId);
    const url = URL.createObjectURL(file);
    chatBlobUrls.push(url);
    window.registerChatMedia?.(url, file, file.name);
    if (isImageFile(file.name, file.type)) {
      div.innerHTML = '';
      div.style.background = 'transparent';
      div.style.border = 'none';
      div.style.padding = '0';
      
      const imgWrap = document.createElement('div');
      imgWrap.className = 'img-wrap';
      imgWrap.style.marginTop = '0';
      imgWrap.innerHTML = `
        <img src="${url}" class="chat-img" />
        <a href="${url}" download="${file.name}" class="dl-btn" title="İndir" aria-label="İndir"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><g class="dl-arrow"><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></g></svg></a>
      `;
      div.appendChild(imgWrap);
    } else {
      const btnGroup = document.createElement('div');
      btnGroup.className = 'file-actions';

      if (isPreviewableFile(file.name, file.type)) {
        const aView = document.createElement('button');
        aView.type = 'button';
        aView.className = 'text-dl view-btn';
        aView.innerHTML = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"></path><circle cx="12" cy="12" r="3"></circle></svg> ${t('viewer.preview')}`;
        aView.addEventListener('click', () => openFilePreview(file, file.name));
        btnGroup.appendChild(aView);
      }

      const aDl = document.createElement('a');
      aDl.href = url;
      aDl.download = file.name;
      aDl.className = 'text-dl';
      aDl.innerHTML = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></svg> ${t('viewer.download')}`;
      btnGroup.appendChild(aDl);

      div.appendChild(btnGroup);
    }
  }
}



function initActivitiesUI() {
  if (typeof initWhiteboard === 'function') initWhiteboard();
  if (typeof initWatchTogether === 'function') initWatchTogether();
  if (typeof initSharedBrowser === 'function') initSharedBrowser();
  if (typeof initUno === 'function') initUno();
  if (typeof initVampireVillager === 'function') initVampireVillager();
  if (typeof initLuckyWheel === 'function') initLuckyWheel();
}


// --- DIRECT MESSAGING LOGIC ---

window.openDM = (friendId) => {
  if (!state.friends[friendId]) return;
  state.activeDM = friendId;
  
  // Show DM panel in main menu
  document.getElementById('step-action').classList.add('dm-open'); document.querySelector('.login-card').classList.add('dm-open');
  
  // Also update server DM modal active name
  document.getElementById('dm-active-name').textContent = state.friends[friendId].name;
  document.getElementById('server-dm-active-name').textContent = state.friends[friendId].name;
  
  // Show input area in server modal
  const serverInputArea = document.getElementById('server-dm-input-area');
  if (serverInputArea) serverInputArea.style.display = 'flex';
  
  if (!state.dms[friendId]) state.dms[friendId] = [];
  
  renderDMs();
};

window.closeDM = () => {
  state.activeDM = null;
  document.getElementById('step-action').classList.remove('dm-open'); document.querySelector('.login-card').classList.remove('dm-open');
  
  document.getElementById('server-dm-active-name').textContent = 'Arkadaş Seçin';
  const serverInputArea = document.getElementById('server-dm-input-area');
  if (serverInputArea) serverInputArea.style.display = 'none';
  
  document.getElementById('dm-messages').innerHTML = '<div class="muted" style="text-align:center; margin-top:50px;">Mesajlaşmaya başlamak için bir arkadaş seç.</div>';
  document.getElementById('server-dm-messages').innerHTML = '<div class="muted" style="text-align:center; margin-top:50px;">Mesajlaşmaya başlamak için bir arkadaş seç.</div>';
};

// Tek bir DM mesajının içerik HTML'i (metin / görsel / video / dosya).
// Saftır: mesaj nesnesini değiştirmez. Hem yeni DM görünümü (gruplanmış) hem
// oda içi DM penceresi (baloncuk) bunu kullanır.
function dmContentHtml(m) {
  let contentHtml = escapeHtml(m.content || '');
  if (m.isCensored) {
    contentHtml = censoredTextHtml(m.content);
  } else if (m.restored && m.type !== 'text') {
    // Mesaj yedeğinden (js/msg-backup.js) gelen kayıt: dosya/görsel içeriği
    // sunucuya hiç yüklenmediği için yalnızca adı ve zamanı bilinir.
    contentHtml = `<span class="dm-restored-stub">${escapeHtml(t('backup.stubMedia', { name: m.fileName || t('backup.stubFile') }))}</span>`;
  } else if (m.expired) {
    // saveDMs kota budaması içeriği düşürmüş: kırık <img> yerine bilgi ver
    contentHtml = `<span style="color: #94a3b8; font-style: italic;">${escapeHtml(m.fileName || 'Dosya')} — eski dosya, yer açmak için kaldırıldı</span>`;
  } else if (m.type === 'image') {
    const src = escapeHtml(safeMediaUrl(m.content, 'image'));
    const name = safeFileName(m.fileName || 'Gorsel');
    // data-media-name: "Koleksiyona ekle" dosyayı özgün adıyla kaydetsin.
    contentHtml = `
        <div class="img-wrap">
          <img src="${src}" class="chat-img" alt="${escapeHtml(name || 'Görsel')}" data-media-name="${escapeHtml(name || '')}" />
          <a href="${src}" download="${escapeHtml(name || 'gorsel')}" class="dl-btn" title="İndir" aria-label="İndir"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><g class="dl-arrow"><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></g></svg></a>
        </div>`;
  } else if (m.type === 'video') {
    const src = escapeHtml(safeMediaUrl(m.content, 'video'));
    const name = safeFileName(m.fileName || 'Video');
    contentHtml = `
        <div class="img-wrap">
          <video src="${src}" controls playsinline preload="metadata" aria-label="${escapeHtml(name || 'Video')}" data-media-name="${escapeHtml(name || '')}"></video>
          <a href="${src}" download="${escapeHtml(name || 'video')}" class="dl-btn" title="İndir" aria-label="İndir"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><g class="dl-arrow"><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></g></svg></a>
        </div>`;
  } else if (m.type === 'file') {
    const rawDataUrl = safeMediaUrl(m.content, 'file');
    const safeName = safeFileName(m.fileName || 'dosya');
    const href = escapeHtml(rawDataUrl);
    const sizeLabel = formatFileSize(dataUrlByteSize(rawDataUrl));
    const previewable = isPreviewableFile(safeName, '');
    contentHtml = `
        <div class="msg-file">
          <div class="icon">${fileCardIcon(safeName, '')}</div>
          <div class="info">
            <div class="name">${escapeHtml(safeName)}</div>
            <div class="muted">${sizeLabel}</div>
          </div>
          <div class="file-actions">
            ${previewable ? `<button type="button" class="text-dl view-btn" data-dm-preview="${escapeHtml(rawDataUrl)}" data-dm-preview-name="${escapeHtml(safeName)}"><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"></path><circle cx="12" cy="12" r="3"></circle></svg> ${t('viewer.preview')}</button>` : ''}
            <a href="${href}" download="${escapeHtml(safeName)}" class="text-dl"><svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="vertical-align:-2px;"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path><polyline points="7 10 12 15 17 10"></polyline><line x1="12" y1="15" x2="12" y2="3"></line></svg> ${t('viewer.download')}</a>
          </div>
        </div>`;
  }
  if (m.type === 'text' && !m.isCensored && window.TSEmoji && window.TSEmoji.isJumbo(m.content)) {
    contentHtml = `<span class="emoji-jumbo">${contentHtml}</span>`;
  }
  if (m.count > 1) {
    contentHtml += `<span class="msg-repeat-badge">×${m.count}</span>`;
  }
  // Sunucu davet bağlantısı → "Katıl" kartı (js/ui/server-view.js doldurur)
  if (m.type === 'text' && !m.isCensored && window.TSServerUI) contentHtml += window.TSServerUI.inviteCardHtml(m.content);
  if (window.TSDMX) contentHtml += window.TSDMX.reactionsHtml(m);
  return contentHtml;
}

window.renderDMs = () => {
  if (!state.activeDM) return;
  const friendId = state.activeDM;
  const messages = state.dms[friendId] || [];
  const rendered = messages.map(m => ({ m, html: dmContentHtml(m) }));
  const bubbles = rendered.map(({ m, html }) => `<div class="dm-msg ${m.sender === 'me' ? 'sent' : 'recv'}">${html}</div>`).join('');
  const emptyHtml = '<div class="muted" style="text-align:center; margin-top:50px;">Henüz mesaj yok.</div>';

  // Ana DM görünümü: Discord tarzı gruplanmış mesajlar (js/shell-dm.js).
  const container = document.getElementById('dm-messages');
  if (container) {
    container.innerHTML = window.TSDM ? window.TSDM.groupedHtml(friendId, rendered) : (bubbles || emptyHtml);
    container.scrollTop = container.scrollHeight;
  }

  // Oda içi DM penceresi: eski baloncuklar.
  const serverContainer = document.getElementById('server-dm-messages');
  if (serverContainer) {
    serverContainer.innerHTML = bubbles || emptyHtml;
    serverContainer.scrollTop = serverContainer.scrollHeight;
  }
  // Yan sütundaki DM listesi son mesaja göre sıralanır.
  if (window.TSDM) window.TSDM.renderList();
};

window.renderServerDMFriends = () => {
  const list = document.getElementById('server-dm-friend-list');
  if (!list) return;
  list.innerHTML = '';
  // Çevrimdışı arkadaşlar da listelenir: eski mesajlara bakmak ya da yeni
  // mesaj yazmak (karşı taraf tekrar bağlandığında iletilir) için filtrelemeye
  // gerek yok; sadece durumu online/offline noktasıyla ayırt ediyoruz.
  const friendIds = Object.keys(state.friends);

  if (friendIds.length === 0) {
    list.innerHTML = '<li class="muted" style="text-align: center; padding: 16px;">Henüz arkadaşın yok.</li>';
    return;
  }

  friendIds
    .sort((a, b) => (state.friends[b].online ? 1 : 0) - (state.friends[a].online ? 1 : 0))
    .forEach(fId => {
      const f = state.friends[fId];
      const isActive = state.activeDM === fId;
      const isOnline = !!f.online;
      const li = document.createElement('li');
      li.className = `server-dm-friend${isActive ? ' active' : ''}${isOnline ? '' : ' offline'}`;
      li.innerHTML = `<div class="friend-status ${isOnline ? 'online' : ''}"></div> <b>${escapeHtml(f.name)}</b>`;
      li.onmouseover = () => { if (!isActive) li.classList.add('hover'); };
      li.onmouseout = () => { if (!isActive) li.classList.remove('hover'); };
      li.onclick = () => { openDM(fId); renderServerDMFriends(); };
      list.appendChild(li);
    });
};

// Aynı kişiden/bize art arda gelen birebir aynı metin mesajı (spam) yeni bir
// balon olarak eklenmez; son mesajın tekrar sayacı (×N) artırılır.
function pushDmMessage(friendId, entry) {
  const list = state.dms[friendId];
  const last = list[list.length - 1];
  if (last && entry.type === 'text' && last.type === 'text' && last.sender === entry.sender && last.content === entry.content && !!last.isCensored === !!entry.isCensored) {
    last.count = (last.count || 1) + 1;
    last.timestamp = entry.timestamp;
    // Birleştirilen mesajın kimliği de hatırlanır: QoS 1 çift teslimi ×N'i şişirmesin.
    if (entry.id) last.mergedIds = (last.mergedIds || []).concat(entry.id).slice(-50);
  } else {
    list.push(entry);
  }
}

window.sendDMText = async (text) => {
  // Bağlantı yokken de mesaj kaybolmaz: kaydedilir, kuyruğa alınır ve
  // bağlantı/arkadaş geri gelince gönderilir (js/dm-extras.js).
  if (!state.activeDM || !text.trim()) return;
  const friendId = state.activeDM;
  if (window.TSBlock && window.TSBlock.isBlocked(friendId)) { showToast(t('friends.blockedNoDm'), 'warn'); return; }
  // :thumbsup: → 👍 (js/ui/emoji.js); yazıyor göstergesi sıfırlanır.
  if (window.TSEmoji) text = window.TSEmoji.replaceShortcodes(text);
  if (window.TSTyping) window.TSTyping.localSent(`dm:${friendId}`);

  const res = await checkTextWithAI(text);
  let textToSend = res.ok ? text : (res.text || '');
  let isCensored = !res.ok;

  if (!res.ok) {
     showToast(res.warning, 'danger');
  }

  // Local store
  if (!state.dms[friendId]) state.dms[friendId] = [];
  // mid: alıcının QoS-1 çift teslimleri ayıklayabilmesi için mesaj kimliği
  // (eski istemciler alanı yok sayar).
  const mid = crypto.randomUUID();
  // Arkadaşın hesap anahtarı yoksa (eski sürüm) eski sarmalla gider: işaretlenir.
  const plainSend = !(window.TSE2E && window.TSE2E.canEncryptTo(friendId));
  pushDmMessage(friendId, { id: mid, sender: 'me', type: 'text', content: textToSend, isCensored: isCensored, timestamp: Date.now(), ...(plainSend ? { plain: true } : {}) });
  saveDMs();
  renderDMs();

  // NOT: DM metinleri Supabase'e (eski 'mesaj' tablosu) düz metin olarak
  // YAZILMAZ. Yalnızca uçtan uca şifreli yedek (js/msg-backup.js, saveDMs
  // kancası) gider; anahtarı sunucu görmez (bkz. HANDOFF.md).

  // MQTT send
  const dmPayload = {
    type: 'dm_msg',
    fromId: state.friendId,
    fromName: state.myName, // alıcı bizi arkadaş listesinde tanımıyorsa isim buradan gelir
    msgType: 'text',
    content: textToSend,
    isCensored: isCensored,
    mid
  };
  let published = false;
  if (state.globalMqtt && state.globalMqtt.connected) {
    try { state.globalMqtt.publish(`teamsync/user/${friendId}/events`, JSON.stringify(dmPayload)); published = true; } catch (e) {}
  }
  // Güvenilir teslim (js/dm-extras.js): onay gelene kadar "bekliyor".
  if (window.TSDMX && window.TSDMX.track(friendId, dmPayload, { unsent: !published })) {
    const sent = state.dms[friendId].find(m => m.id === mid);
    if (sent) { sent.pending = true; saveDMs(); renderDMs(); }
  }
};

// Açık DM'yi değiştirmeden belirli bir arkadaşa metin DM'si (sunucu davetleri).
window.sendDMTextTo = async (friendId, text) => {
  if (!state.friends[friendId]) return false;
  const prev = state.activeDM;
  state.activeDM = friendId;
  try { await window.sendDMText(text); } finally { state.activeDM = prev; renderDMs(); }
  return true;
};

window.sendDMFile = async (file) => {
  if (!state.activeDM || !state.globalMqtt || !state.globalMqtt.connected) {
    showToast(t('dm.notConnected'), 'warn');
    return false;
  }
  const friendId = state.activeDM;
  if (window.TSBlock && window.TSBlock.isBlocked(friendId)) { showToast(t('friends.blockedNoDm'), 'warn'); return false; }

  if (file.size > MAX_DM_FILE_SIZE) {
    showToast(t('dm.fileTooLarge'), 'warn');
    return false;
  }

  let base64Data;
  try {
    base64Data = await new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = event => resolve(event.target.result);
      reader.onerror = () => reject(reader.error || new Error('FileReader failed'));
      reader.readAsDataURL(file);
    });
  } catch (error) {
    console.error('DM file read error:', error);
    return false;
  }

  const isImage = isImageFile(file.name, file.type);
  const isVideo = isVideoFile(file.name, file.type);
  const msgType = isImage ? 'image' : (isVideo ? 'video' : 'file');

  if (!state.dms[friendId]) state.dms[friendId] = [];
  const plainFile = !(window.TSE2E && window.TSE2E.canEncryptTo(friendId));
  state.dms[friendId].push({ id: crypto.randomUUID(), sender: 'me', type: msgType, content: base64Data, fileName: file.name, timestamp: Date.now(), ...(plainFile ? { plain: true } : {}) });
  saveDMs();
  renderDMs();

  // Fotoğraf/GIF/video kalıcı olarak kullanıcının kendi cihazında tutulur.
  // Büyük base64 içeriğini Supabase'e yüklemiyoruz.

  const dmChunkSize = 60000;
  const totalChunks = Math.ceil(base64Data.length / dmChunkSize);
  const fileId = crypto.randomUUID();

  // QoS 1 (en az bir kez teslim): dosya/GIF transferi onlarca-yüzlerce chunk'a
  // bölünüyor, varsayılan QoS 0'da tek bir chunk'ın broker'da sessizce
  // düşmesi (özellikle büyük GIF'lerde chunk sayısı arttıkça daha olası)
  // transferi hiçbir hata göstermeden tamamlanamaz bırakıyor ve karşı taraf
  // medyayı asla görmüyordu (bkz. 2dk'lık sessiz temizleme, aşağıda).
  state.globalMqtt.publish(`teamsync/user/${friendId}/events`, JSON.stringify({
    type: 'dm_file_start',
    fromId: state.friendId,
    fromName: state.myName,
    fileId,
    msgType,
    fileName: file.name,
    totalChunks
  }), { qos: 1 });

  for (let i = 0; i < totalChunks; i++) {
    const chunk = base64Data.substr(i * dmChunkSize, dmChunkSize);
    state.globalMqtt.publish(`teamsync/user/${friendId}/events`, JSON.stringify({
      type: 'dm_file_chunk',
      fromId: state.friendId,
      fileId,
      chunkIndex: i,
      data: chunk
    }), { qos: 1 });
    await new Promise(resolve => setTimeout(resolve, 15));
  }
  return true;
};

state.incomingDMFiles = {};

window.receiveDM = async (fromId, data) => {
  if (typeof fromId !== 'string' || fromId.length > 128 || !data || typeof data !== 'object') return;
  if (!state.dms[fromId]) state.dms[fromId] = [];

  // Sunucudan (arkadaş olmayan birinden) gelen DM: gönderen listede yoksa
  // geçici bir kayıt aç ki mesaj görünür ve yanıtlanabilir olsun.
  if (!state.friends[fromId] && data.fromName) {
    state.friends[fromId] = { name: data.fromName, online: true, temporary: true };
    if (typeof renderFriends === 'function') renderFriends();
    if (typeof renderServerDMFriends === 'function') renderServerDMFriends();
  }

  if (data.type === 'dm_msg') {
    if (!['text', 'image', 'video', 'file'].includes(data.msgType) || typeof data.content !== 'string' || data.content.length > (data.msgType === 'text' ? 20_000 : 30 * 1024 * 1024)) return;
    let isCensored = data.isCensored || false;
    let safeContent = data.content;
    // Yalnızca metin denetlenir: base64 görsel/dosya içeriği küfür filtresinden
    // geçirilince rastgele harf dizileri ("aq", "sg"...) eşleşip medya
    // "sansürlü" metne dönüşüyordu.
    if (!isCensored && data.content && data.msgType === 'text') {
       const res = await checkTextWithAI(data.content);
       if (!res.ok) {
         isCensored = true;
         safeContent = res.text || '';
       }
    }
    
    const mid = typeof data.mid === 'string' && /^[A-Za-z0-9-]{8,64}$/.test(data.mid) ? data.mid : null;
    if (mid && window.TSDMX) window.TSDMX.sendAck(fromId, mid); // tekrar gelse de onayla
    if (window.TSTyping) window.TSTyping.remoteStopped(`dm:${fromId}`, fromId);
    if (mid && state.dms[fromId].some(m => m.id === mid || (m.mergedIds && m.mergedIds.includes(mid)))) return; // QoS 1 çift teslim
    pushDmMessage(fromId, { id: mid || undefined, sender: 'them', type: data.msgType, content: safeContent, isCensored: isCensored, timestamp: Date.now(), ...(data.__e2e ? {} : { plain: true }) });
    saveDMs();
    const viewing = window.TSDM ? window.TSDM.isViewing(fromId) : state.activeDM === fromId;
    if (state.activeDM === fromId) renderDMs();
    if (!viewing && !(window.TSStatus && window.TSStatus.isDnd())) showToast(`${state.friends[fromId]?.name || t('toast.defaultSomeone')} ${t('toast.friendSentMessage')}`, 'info');
    if (window.TSDM) window.TSDM.onReceived(fromId);
    // Gelen DM de buluta kopyalanmaz (bkz. sendDMText notu).
  }
  else if (data.type === 'dm_file_start') {
    const maxChunks = Math.ceil(MAX_DM_FILE_SIZE * 1.4 / 60000);
    const pendingDmBytes = Object.values(state.incomingDMFiles).reduce((sum, file) =>
      sum + (file.totalChunks || 0) * 60000, 0);
    if (typeof data.fileId !== 'string' || !/^[A-Za-z0-9_-]{1,100}$/.test(data.fileId)
      || data.fromId !== fromId || !['image', 'video', 'file'].includes(data.msgType)
      || typeof data.fileName !== 'string' || data.fileName.length === 0 || data.fileName.length > 255
      || !Number.isInteger(data.totalChunks) || data.totalChunks < 1 || data.totalChunks > maxChunks
      || Object.keys(state.incomingDMFiles).length >= 4
      || pendingDmBytes + data.totalChunks * 60000 > MAX_PENDING_DM_BYTES) return;
    state.incomingDMFiles[data.fileId] = {
      fromId: data.fromId,
      msgType: data.msgType,
      fileName: safeFileName(data.fileName),
      totalChunks: data.totalChunks,
      chunks: [],
      receivedChunks: 0,
      lastChunkAt: Date.now(),
      plain: !data.__e2e
    };
  }
  else if (data.type === 'dm_file_chunk') {
    const fileData = state.incomingDMFiles[data.fileId];
    if (fileData && data.fromId === fromId && Number.isInteger(data.chunkIndex)
      && data.chunkIndex >= 0 && data.chunkIndex < fileData.totalChunks
      && typeof data.data === 'string' && data.data.length > 0 && data.data.length <= 90_000) {
      fileData.lastChunkAt = Date.now();
      if (!data.__e2e) fileData.plain = true;
      if (!fileData.chunks[data.chunkIndex]) {
        fileData.chunks[data.chunkIndex] = data.data;
        fileData.receivedChunks++;
      }
      if (fileData.receivedChunks === fileData.totalChunks) {
        const fullBase64 = fileData.chunks.join('');
        state.dms[fromId].push({ sender: 'them', type: fileData.msgType, content: fullBase64, fileName: fileData.fileName, timestamp: Date.now(), ...(fileData.plain ? { plain: true } : {}) });
        saveDMs();
        delete state.incomingDMFiles[data.fileId];
        
        const viewingFile = window.TSDM ? window.TSDM.isViewing(fromId) : state.activeDM === fromId;
        if (state.activeDM === fromId) renderDMs();
        if (!viewingFile && !(window.TSStatus && window.TSStatus.isDnd())) showToast(`${state.friends[fromId]?.name || t('toast.defaultSomeone')} ${t('toast.friendSentFile')}`, 'info');
        if (window.TSDM) window.TSDM.onReceived(fromId);

        // Gelen medya da bulut veritabanına kopyalanmaz; yalnızca bu cihazdaki
        // sohbet durumu ve yerel kütüphane kullanılır.
      }
    }
  }
};

document.addEventListener('DOMContentLoaded', () => {
  loadDMs(); // Load saved DM history
  
  const addEvt = (id, evt, handler) => {
    const el = document.getElementById(id);
    if (el) el.addEventListener(evt, handler);
  };
  
  // Custom Titlebar Events
  addEvt('tb-min', 'click', () => window.electronAPI && window.electronAPI.windowMin());
  addEvt('tb-max', 'click', () => window.electronAPI && window.electronAPI.windowMax());
  addEvt('tb-close', 'click', () => window.electronAPI && window.electronAPI.windowClose());
  addEvt('tb-forcequit', 'click', () => window.electronAPI && window.electronAPI.appQuitForce());

  addEvt('dm-close-btn', 'click', closeDM);
  addEvt('server-dm-close', 'click', () => {
    document.getElementById('server-dm-modal').classList.add('hidden');
    closeDM();
  });
  
  addEvt('dm-btn-send', 'click', () => {
    const inp = document.getElementById('dm-input');
    sendDMText(inp.value);
    inp.value = '';
  });
  addEvt('dm-input', 'keypress', (e) => {
    if (e.key === 'Enter') {
      sendDMText(e.target.value);
      e.target.value = '';
    }
  });

  addEvt('server-dm-btn-send', 'click', () => {
    const inp = document.getElementById('server-dm-input');
    sendDMText(inp.value);
    inp.value = '';
  });
  addEvt('server-dm-input', 'keypress', (e) => {
    if (e.key === 'Enter') {
      sendDMText(e.target.value);
      e.target.value = '';
    }
  });

  addEvt('dm-btn-file', 'click', event => window.openDMAttachmentMenu?.(event.currentTarget, 'dm-file-input'));
  addEvt('dm-file-input', 'change', async (e) => {
    if (e.target.files.length) await sendDMFile(e.target.files[0]);
    e.target.value = '';
  });

  addEvt('server-dm-btn-file', 'click', event => window.openDMAttachmentMenu?.(event.currentTarget, 'server-dm-file-input'));
  addEvt('server-dm-file-input', 'change', async (e) => {
    if (e.target.files.length) await sendDMFile(e.target.files[0]);
    e.target.value = '';
  });

  addEvt('btn-edit-avatar', 'click', () => {
    document.getElementById('my-avatar-input').click();
  });
  
  // Profil fotoğrafı bu cihazda işlenir (256 px WebP) ve yerel depoda saklanır;
  // sunucuya hiçbir bayt gitmez, arkadaşlar P2P alır (js/profile-media.js).
  addEvt('my-avatar-input', 'change', async (e) => {
    const file = e.target.files[0];
    e.target.value = '';
    if (!file || !window.TSProfileMedia) return;
    try {
      await window.TSProfileMedia.setOwnAvatarFromFile(file);
      showToast(t('profile.avatarSaved'), 'ok');
    } catch (err) {
      showToast(window.TSProfileMedia.errorText(err), err && err.code === 'sfw' ? 'danger' : 'warn');
    }
  });

  addEvt('btn-show-server-dms', 'click', () => {
    document.getElementById('server-dm-modal').classList.remove('hidden');
    renderServerDMFriends();
  });

  window.addEventListener('click', () => {
    if (state.sfxAudioCtx && state.sfxAudioCtx.state === 'suspended') {
      state.sfxAudioCtx.resume().catch(() => {});
    }
    if (state.remoteAudioCtx && state.remoteAudioCtx.state === 'suspended') {
      state.remoteAudioCtx.resume().then(() => console.log('🔊 Remote AudioContext resumed via user click.'));
    }
    if (state.audioCtx && state.audioCtx.state === 'suspended') {
      state.audioCtx.resume();
    }
    if (state.gateAudioCtx && state.gateAudioCtx.state === 'suspended') {
      state.gateAudioCtx.resume();
    }
  });

  // --- LOBBY SYSTEM UI BINDINGS ---
  const activities = ['wt', 'uno', 'sb', 'poll', 'lvs', 'wheel', 'vampire', 'namecity'];
  const activitySearch = document.getElementById('activity-search');
  if (activitySearch) {
    activitySearch.addEventListener('input', () => filterActivityCards(activitySearch.value));
  }
  document.querySelectorAll('[data-activity-shortcut]').forEach(shortcut => {
    shortcut.addEventListener('click', () => {
      const card = document.getElementById(`card-act-${shortcut.dataset.activityShortcut}`);
      if (card) card.click();
    });
  });
  activities.forEach(act => {
    const card = document.getElementById(`card-act-${act}`);
    if (card) {
      card.addEventListener('click', () => {
        state.selectedLobbyActivity = act;
        
        // Show Lobbies Panel, Hide Activities List Panel
        document.getElementById('act-list-card').classList.add('hidden');
        document.getElementById('act-lobby-card').classList.remove('hidden');
        
        // Update Title
        const names = { uno: 'UNO', sb: 'Ortak Tarayıcı', poll: 'Hızlı Anket', lvs: 'Video Oynatıcı', wheel: 'Şans Çarkı', vampire: 'Vampir Köylü', namecity: window.nameCityText ? window.nameCityText('title') : 'İsim-Şehir' };
        document.getElementById('act-lobby-title').textContent = act === 'namecity' && window.nameCityText ? window.nameCityText('lobbies') : `${names[act]} Lobileri`;
        
        renderLobbiesList(act);
      });
      card.addEventListener('keydown', (event) => {
        if (event.key !== 'Enter' && event.key !== ' ') return;
        event.preventDefault();
        card.click();
      });
    }

    const arrow = document.getElementById(`arrow-act-${act}`);
    if (arrow) {
      arrow.addEventListener('click', (e) => {
        e.stopPropagation(); // Prevent duplicate trigger
        state.selectedLobbyActivity = act;
        
        // Show Lobbies Panel, Hide Activities List Panel
        document.getElementById('act-list-card').classList.add('hidden');
        document.getElementById('act-lobby-card').classList.remove('hidden');
        
        // Update Title
        const names = { uno: 'UNO', sb: 'Ortak Tarayıcı', poll: 'Hızlı Anket', lvs: 'Video Oynatıcı', wheel: 'Şans Çarkı', vampire: 'Vampir Köylü', namecity: window.nameCityText ? window.nameCityText('title') : 'İsim-Şehir' };
        document.getElementById('act-lobby-title').textContent = act === 'namecity' && window.nameCityText ? window.nameCityText('lobbies') : `${names[act]} Lobileri`;
        
        renderLobbiesList(act);
      });
    }
  });

  // Back Button inside Lobbies Panel
  document.getElementById('act-lobby-back').addEventListener('click', () => {
    state.selectedLobbyActivity = null;
    document.getElementById('act-lobby-card').classList.add('hidden');
    document.getElementById('act-list-card').classList.remove('hidden');
  });

  // Close Button inside Lobbies Panel
  document.getElementById('act-lobby-close').addEventListener('click', () => {
    state.selectedLobbyActivity = null;
    document.getElementById('activities-modal').classList.add('hidden');
    document.getElementById('act-lobby-card').classList.add('hidden');
    document.getElementById('act-list-card').classList.remove('hidden');
  });

  // Create New Lobby Button
  document.getElementById('btn-create-new-lobby').addEventListener('click', () => {
    const act = state.selectedLobbyActivity;
    if (!act) return;
    
    // Create new lobby
    const names = { uno: 'UNO', sb: 'Ortak Tarayıcı', poll: 'Hızlı Anket', lvs: 'Video Oynatıcı', wheel: 'Şans Çarkı', vampire: 'Vampir Köylü', namecity: window.nameCityText ? window.nameCityText('title') : 'İsim-Şehir' };
    const newLobby = {
      id: `LOB-${crypto.randomUUID()}`,
      activity: act,
      name: act === 'namecity' && window.nameCityText
        ? window.nameCityText('lobbyName', { name: state.myName })
        : state.sfwMode ? censorProfaneText(`${state.myName}'in ${names[act]} Lobisi`) : `${state.myName}'in ${names[act]} Lobisi`,
      hostId: state.myId,
      hostName: state.myName,
      players: [{ id: state.myId, name: state.myName }],
      spectators: [],
      status: 'waiting'
    };
    
    state.lobbies.push(newLobby);
    state.activeLobbyId = newLobby.id;
    state.isLobbyHost = true;
    state.spectating = false;
    
    // Set the host in the state immediately before clicking the legacy button!
    if (act === 'uno') {
      state.uno.host = state.myId;
      state.uno.joinedActivity = true;
    } else if (act === 'wt') {
      state.wt.joinedActivity = true;
    } else if (act === 'sb') {
      state.sb.host = state.myId;
      state.sb.joinedActivity = true;
      state.sb.authorized = [];
      state.sb.authTs = Date.now();
      if (typeof sbUpdateControlsUI === 'function') sbUpdateControlsUI();
    }

    updateActivityCounts();
    syncLobbiesList();
    
    // Close activities modal and launch the activity
    document.getElementById('activities-modal').classList.add('hidden');
    document.getElementById('act-lobby-card').classList.add('hidden');
    document.getElementById('act-list-card').classList.remove('hidden');
    
    // Programmatically click the hidden original activity button to trigger the modular initialization
    const legacyBtn = document.getElementById(`act-${act}`);
    if (legacyBtn) legacyBtn.click();
  });
});

// --- LOBBY SYSTEM GLOBAL FUNCTIONS ---
window.updateActivityCounts = function() {
  const counts = {
    wt: { l: 0, p: 0 },
    uno: { l: 0, p: 0 },
    sb: { l: 0, p: 0 },
    poll: { l: 0, p: 0 },
    lvs: { l: 0, p: 0 },
    wheel: { l: 0, p: 0 },
    vampire: { l: 0, p: 0 },
    namecity: { l: 0, p: 0 }
  };
  
  state.lobbies.forEach(lob => {
    if (counts[lob.activity] !== undefined) {
      counts[lob.activity].l += 1;
      counts[lob.activity].p += lob.players.length;
    }
  });

  // Update UI badges
  Object.keys(counts).forEach(act => {
    const badge = document.getElementById(`act-${act}-count`);
    if (badge) {
      const info = counts[act];
      badge.textContent = `Lobi: ${info.l} • Oyuncu: ${info.p}`;
      badge.classList.remove('hidden');
      if (info.l > 0) {
        badge.classList.add('vibrant');
      } else {
        badge.classList.remove('vibrant');
      }
    }
  });
};

window.syncLobbiesList = function() {
  broadcast({ type: 'lobby-list-sync', lobbies: state.lobbies });
};

window.renderLobbiesList = function(activity) {
  const container = document.getElementById('lobby-items-container');
  if (!container) return;
  container.innerHTML = '';

  const list = state.lobbies.filter(l => l.activity === activity);
  
  // Update stats display
  const totalLobbies = list.length;
  const totalPlayers = list.reduce((sum, lob) => sum + lob.players.length, 0);
  const statsEl = document.getElementById('act-lobby-stats');
  if (statsEl) {
    statsEl.textContent = `Aktif Lobi: ${totalLobbies} • Toplam Oyuncu: ${totalPlayers}`;
  }

  if (list.length === 0) {
    container.innerHTML = '<div class="muted" style="text-align:center; padding: 20px;">Henüz aktif lobi yok. İlk lobiyi siz oluşturun!</div>';
    return;
  }

  list.forEach(lob => {
    const row = document.createElement('div');
    row.className = 'lobby-row';
    row.style.cssText = 'display:flex; justify-content:space-between; align-items:center; padding:10px 12px; border-radius:8px;';
    
    const maxPlayers = 10;
    const playerCount = lob.players.length;
    const specCount = lob.spectators.length;
    
    const lobbyName = state.sfwMode ? censorProfaneText(lob.name || '') : (lob.name || '');
    const lobbyHostName = state.sfwMode ? censorProfaneText(lob.hostName || '') : (lob.hostName || '');
    const infoText = `Kurucu: ${escapeHtml(lobbyHostName)} • Oyuncular: ${playerCount}/${maxPlayers} ${specCount > 0 ? `(${specCount} İzleyici)` : ''}`;
    const statusText = lob.status === 'playing' ? 'Devam Ediyor' : 'Bekliyor';
    const statusColor = lob.status === 'playing' ? 'var(--warn)' : 'var(--ok)';

    row.innerHTML = `
      <div>
        <div style="font-weight:bold; color:var(--txt-main);">${escapeHtml(lobbyName)}</div>
        <div style="font-size:11px; color:var(--txt-mut); margin-top:2px;">${infoText}</div>
        <div style="font-size:10px; font-weight:bold; color:${statusColor}; margin-top:4px;">${statusText}</div>
      </div>
      <div style="display:flex; gap:8px;">
        ${lob.status === 'waiting' && playerCount < maxPlayers ? `<button class="btn-pri btn-sm join-btn" style="padding:4px 10px; font-size:12px;">Katıl</button>` : ''}
        ${lob.activity !== 'sb' ? `<button class="btn-sec btn-sm spectate-btn" style="padding:4px 10px; font-size:12px;">İzle</button>` : ''}
      </div>
    `;

    // Join Button handler
    const joinBtn = row.querySelector('.join-btn');
    if (joinBtn) {
      joinBtn.addEventListener('click', () => {
        joinLobby(lob.id, false);
      });
    }

    // Spectate Button handler
    const spectateBtn = row.querySelector('.spectate-btn');
    if (spectateBtn) {
      spectateBtn.addEventListener('click', () => {
        joinLobby(lob.id, true);
      });
    }

    container.appendChild(row);
  });
};

window.joinLobby = function(lobbyId, spectate = false) {
  state.activeLobbyId = lobbyId;
  state.spectating = spectate;
  
  const lob = state.lobbies.find(l => l.id === lobbyId);
  if (!lob) return;

  state.isLobbyHost = (lob.hostId === state.myId);

  // Set the host in the state immediately before clicking the legacy button!
  if (lob.activity === 'uno') {
    state.uno.host = lob.hostId;
    state.uno.joinedActivity = true;
  } else if (lob.activity === 'wt') {
    state.wt.joinedActivity = true;
  } else if (lob.activity === 'sb') {
    state.sb.host = lob.hostId;
    state.sb.joinedActivity = true;
    if (typeof sbUpdateControlsUI === 'function') sbUpdateControlsUI();
    // Host'un video senkron döngüsü yalnızca oynatma durumu değiştiğinde yayın
    // yapar; lobi üzerinden katılan bir misafir de aynı "geç katılan hiç
    // senkronlanamıyor" sorununu yaşamasın diye host'a haber ver.
    broadcast({ type: 'sb-joined' });
  }

  broadcast({
    type: 'lobby-join-req',
    lobbyId,
    peerId: state.myId,
    name: state.myName,
    spectate
  });

  document.getElementById('activities-modal').classList.add('hidden');
  document.getElementById('act-lobby-card').classList.add('hidden');
  document.getElementById('act-list-card').classList.remove('hidden');

  const legacyBtn = document.getElementById(`act-${lob.activity}`);
  if (legacyBtn) legacyBtn.click();
};

window.leaveActiveLobby = function() {
  if (!state.activeLobbyId) return;
  const lobbyId = state.activeLobbyId;
  const lob = state.lobbies.find(l => l.id === lobbyId);
  
  if (lob) {
    if (lob.activity === 'uno') {
      broadcast({ type: 'uno-leave' });
    } else if (lob.activity === 'wt') {
      broadcast({ type: 'wt-leave' });
    } else if (lob.activity === 'sb') {
      broadcast({ type: 'sb-leave' });
    }
    if (lob.activity === 'vampire' && typeof window.vampireVillagerLeave === 'function') {
      window.vampireVillagerLeave();
    }
  }

  state.activeLobbyId = null;
  state.spectating = false;

  if (state.isLobbyHost) {
    state.isLobbyHost = false;
    const lobIdx = state.lobbies.findIndex(l => l.id === lobbyId);
    if (lobIdx !== -1) {
      const currentLob = state.lobbies[lobIdx];
      const nextPlayer = currentLob.players.find(p => p.id !== state.myId);
      if (nextPlayer) {
        currentLob.hostId = nextPlayer.id;
        currentLob.hostName = nextPlayer.name;
        currentLob.players = currentLob.players.filter(p => p.id !== state.myId);
        broadcastTo(nextPlayer.id, { type: 'lobby-promote-host', lobbyId });
      } else {
        state.lobbies.splice(lobIdx, 1);
      }
    }
  } else {
    if (lob) {
      broadcastTo(lob.hostId, { type: 'lobby-leave-req', lobbyId, peerId: state.myId });
    }
  }
  syncLobbiesList();
};

window.checkSpectatorUI = function() {
  const isSpec = state.spectating;
  
  // WatchTogether
  const wtUrl = document.getElementById('wt-url');
  const wtLoad = document.getElementById('wt-load');
  const wtContainer = document.getElementById('wt-player-container');
  if (wtUrl) wtUrl.disabled = isSpec;
  if (wtLoad) wtLoad.classList.toggle('hidden', isSpec);
  if (wtContainer) wtContainer.style.pointerEvents = isSpec ? 'none' : 'auto';
  
  // Shared Browser: izleyici (spectate) modu kaldırıldı — katılan herkes
  // etkileşimli olduğundan burada hiçbir sb kontrolü kilitlenmez.

  // Poll
  const pollSetup = document.getElementById('poll-setup');
  const pollEnd = document.getElementById('poll-end');
  const pollNew = document.getElementById('poll-new');
  if (pollSetup && isSpec) pollSetup.classList.add('hidden');
  if (isSpec) {
    if (pollEnd) pollEnd.classList.add('hidden');
    if (pollNew) pollNew.classList.add('hidden');
  } else if (typeof window.syncPollHostControls === 'function') {
    window.syncPollHostControls();
  }
  const pollContainer = document.getElementById('poll-opts-container');
  if (pollContainer) pollContainer.style.pointerEvents = isSpec ? 'none' : 'auto';
  
  // Lucky Wheel
  const wheelSetup = document.getElementById('wheel-setup');
  const wheelSpin = document.getElementById('wheel-spin-btn');
  const wheelSpinAgain = document.getElementById('wheel-spin-again');
  const wheelReset = document.getElementById('wheel-reset-btn');
  if (wheelSetup && isSpec) wheelSetup.classList.add('hidden');
  if (wheelSpin) wheelSpin.classList.toggle('hidden', isSpec);
  if (wheelSpinAgain) wheelSpinAgain.classList.toggle('hidden', isSpec);
  if (wheelReset) wheelReset.classList.toggle('hidden', isSpec);
  
  // Yerel Film (LVS)
  const lvsFile = document.getElementById('lvs-file');
  const lvsLoad = document.getElementById('lvs-load');
  const lvsPlayer = document.getElementById('lvs-player');
  if (lvsFile) lvsFile.classList.toggle('hidden', isSpec);
  if (lvsLoad) lvsLoad.classList.toggle('hidden', isSpec);
  if (lvsPlayer) {
    lvsPlayer.style.pointerEvents = isSpec ? 'none' : 'auto';
    if (isSpec) {
      lvsPlayer.removeAttribute('controls');
    } else {
      lvsPlayer.setAttribute('controls', 'true');
    }
  }
};

// İzleyici kilitlerini sürekli zorla.
// ESKİ: koşulsuz her 300 ms. Ölçüm: çağrı başına 0.15 ms ve ~25 getElementById
// + ~20 classList/style yazımı; 2300 düğümlü DOM'da saniyede 3.3 kez stil
// yeniden hesabı — kullanıcı hiçbir etkinliğe girmemiş olsa bile.
// YENİ: yalnızca bir etkinlik/lobi aktifken koş (zaten kilitlenecek bir şey
// ancak o zaman var). Lobiden çıkışta kilitleri kaldırmak için bir kez daha
// koşar, sonra tamamen susar. Pencere ön planda değilken de gereksiz.
let _specEnforceWasActive = false;
setInterval(() => {
  const active = !!state.activeLobbyId;
  if (!active && !_specEnforceWasActive) return; // aktivite yok: hiçbir iş yapma
  const runOnceMore = !active && _specEnforceWasActive;
  _specEnforceWasActive = active;
  if (!runOnceMore && state.uiActive === false) return; // arka planda çizmeye gerek yok
  window.checkSpectatorUI();
}, 500);



/* ===========================================================================
   SOHBET GÖRSEL ÖNİZLEME (LIGHTBOX)

   Kapsanan yollar:
   - Oda sohbeti: appendFileMsg() sonrası oluşan `.img-wrap > img.chat-img`
     (hem 'file-done' ile gelen hem de sendFile() ile giden görseller).
   - DM'ler: renderDMs() içindeki `.dm-msg img` (ana menü #dm-messages ve
     sunucu içi #server-dm-messages).

   Dinleyici, olay devri (event delegation) ile document üzerinde durur;
   sohbet listeleri innerHTML ile sürekli yeniden çizildiği için her görsele
   tek tek handler bağlamak güvenilir olmaz.
   =========================================================================== */

// Lightbox'ı açan görseller. Oda sohbetinde .chat-img sınıfı garanti;
// DM baloncuklarındaki <img>'lerin sınıfı yok, kapsayıcıdan yakalanır.
const LB_IMG_SELECTOR = 'img.chat-img, .dm-msg img';
// Ok tuşlarıyla gezilecek "aynı mesaj listesi"nin sınırı.
const LB_LIST_SELECTOR = '#msgs, #dm-messages, #server-dm-messages';
const LB_MIN_SCALE = 0.05;
const LB_MAX_SCALE = 24;
const LB_WHEEL_STEP = 1.0015; // deltaY başına çarpan (satır/sayfa modu normalize edilir)
const LB_BTN_STEP = 1.25;

const lb = {
  wired: false,
  open: false,
  root: null, stage: null, img: null,
  nameEl: null, counterEl: null, pctEl: null, fitEl: null,
  prevBtn: null, nextBtn: null, dlBtn: null,
  items: [], index: -1,
  scale: 1, fitScale: 1, rot: 0, tx: 0, ty: 0,
  natW: 0, natH: 0,
  dragging: false, moved: false, pointerId: null,
  dragX: 0, dragY: 0, dragTx: 0, dragTy: 0,
  lastFocus: null
};

function lbEnsure() {
  if (!lb.root) {
    lb.root = document.getElementById('img-lightbox');
    if (!lb.root) return false;
    lb.stage = document.getElementById('ilb-stage');
    lb.img = document.getElementById('ilb-img');
    lb.nameEl = document.getElementById('ilb-name');
    lb.counterEl = document.getElementById('ilb-counter');
    lb.pctEl = document.getElementById('ilb-zoom-pct');
    lb.fitEl = document.getElementById('ilb-fit-state');
    lb.prevBtn = document.getElementById('ilb-prev');
    lb.nextBtn = document.getElementById('ilb-next');
    lb.dlBtn = document.getElementById('ilb-download');
  }
  if (!lb.root || !lb.stage || !lb.img) return false;
  if (lb.wired) return true;
  lb.wired = true;

  // Boşluğa tıklayınca kapanır. Sürükleme sonrası gelen click yutulur.
  lb.root.addEventListener('click', (e) => {
    if (lb.moved) { lb.moved = false; return; }
    if (e.target === lb.root || e.target === lb.stage) lbClose();
  });
  lb.img.addEventListener('click', (e) => e.stopPropagation());
  lb.img.addEventListener('dblclick', (e) => {
    e.preventDefault();
    lbToggleActualSize(e.clientX, e.clientY);
  });
  lb.stage.addEventListener('dblclick', (e) => {
    if (e.target === lb.img) return;
    e.preventDefault();
    lbToggleActualSize(e.clientX, e.clientY);
  });

  // Fare tekerleği: imleç konumunu sabit tutarak yakınlaştırır.
  lb.stage.addEventListener('wheel', (e) => {
    e.preventDefault();
    e.stopPropagation();
    let delta = e.deltaY;
    if (e.deltaMode === 1) delta *= 16;       // satır
    else if (e.deltaMode === 2) delta *= 400; // sayfa
    const factor = Math.pow(LB_WHEEL_STEP, -delta);
    lbZoomTo(lb.scale * factor, e.clientX, e.clientY, false);
  }, { passive: false });

  // Sürükleyerek gezinme (pan).
  lb.img.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    lb.dragging = true;
    lb.moved = false;
    lb.pointerId = e.pointerId;
    lb.dragX = e.clientX; lb.dragY = e.clientY;
    lb.dragTx = lb.tx; lb.dragTy = lb.ty;
    lb.img.classList.remove('ilb-anim');
    lb.img.classList.add('ilb-grabbing');
    try { lb.img.setPointerCapture(e.pointerId); } catch (err) {}
  });
  lb.img.addEventListener('pointermove', (e) => {
    if (!lb.dragging || e.pointerId !== lb.pointerId) return;
    const dx = e.clientX - lb.dragX;
    const dy = e.clientY - lb.dragY;
    if (Math.abs(dx) > 3 || Math.abs(dy) > 3) lb.moved = true;
    lb.tx = lb.dragTx + dx;
    lb.ty = lb.dragTy + dy;
    lbApply();
  });
  const endDrag = (e) => {
    if (!lb.dragging || (e && e.pointerId !== lb.pointerId)) return;
    lb.dragging = false;
    lb.pointerId = null;
    lb.img.classList.remove('ilb-grabbing');
    try { if (e) lb.img.releasePointerCapture(e.pointerId); } catch (err) {}
  };
  lb.img.addEventListener('pointerup', endDrag);
  lb.img.addEventListener('pointercancel', endDrag);

  const bind = (id, handler) => {
    const el = document.getElementById(id);
    if (el) el.addEventListener('click', (e) => { e.preventDefault(); e.stopPropagation(); handler(e); });
  };
  bind('ilb-close', () => lbClose());
  bind('ilb-prev', () => lbStep(-1));
  bind('ilb-next', () => lbStep(1));
  bind('ilb-zoom-in', () => lbZoomTo(lb.scale * LB_BTN_STEP, null, null, true));
  bind('ilb-zoom-out', () => lbZoomTo(lb.scale / LB_BTN_STEP, null, null, true));
  bind('ilb-zoom-label', () => lbToggleActualSize(null, null));
  bind('ilb-rotate-left', () => lbRotate(-90));
  bind('ilb-rotate-right', () => lbRotate(90));
  bind('ilb-copy', () => lbCopyImage());
  // İndirme, sohbetteki .dl-btn ile aynı mekanizmadır: <a download> + blob/data
  // URL. preventDefault edilmemeli, bu yüzden bind() kullanılmaz.
  if (lb.dlBtn) lb.dlBtn.addEventListener('click', (e) => e.stopPropagation());

  lb.img.addEventListener('load', () => {
    lb.natW = lb.img.naturalWidth || 1;
    lb.natH = lb.img.naturalHeight || 1;
    lbFit(false);
  });

  window.addEventListener('resize', () => { if (lb.open) lbFit(false); });
  return true;
}

function lbStageSize() {
  const r = lb.stage.getBoundingClientRect();
  return {
    w: r.width || window.innerWidth,
    h: r.height || window.innerHeight,
    cx: r.left + r.width / 2,
    cy: r.top + r.height / 2
  };
}

// Döndürme sonrası ekranda kapladığı kutu (0/90/180/270 için basit takas).
function lbRotatedSize() {
  const swapped = (Math.abs(lb.rot) % 180) === 90;
  return swapped ? { w: lb.natH, h: lb.natW } : { w: lb.natW, h: lb.natH };
}

function lbComputeFitScale() {
  const s = lbStageSize();
  const r = lbRotatedSize();
  if (!r.w || !r.h) return 1;
  // Üst/alt çubuklar ve yan oklar görseli örtmesin diye pay bırakılır.
  const padX = Math.min(120, s.w * 0.22);
  const padY = Math.min(150, s.h * 0.28);
  const availW = Math.max(80, s.w - padX);
  const availH = Math.max(80, s.h - padY);
  // Küçük görseller büyütülmez: "sığdır" en fazla gerçek boyuta kadar çıkar.
  return Math.max(LB_MIN_SCALE, Math.min(1, availW / r.w, availH / r.h));
}

function lbClamp() {
  const s = lbStageSize();
  const r = lbRotatedSize();
  const limX = Math.max(0, (r.w * lb.scale) / 2 - s.w / 2);
  const limY = Math.max(0, (r.h * lb.scale) / 2 - s.h / 2);
  lb.tx = limX === 0 ? 0 : Math.max(-limX, Math.min(limX, lb.tx));
  lb.ty = limY === 0 ? 0 : Math.max(-limY, Math.min(limY, lb.ty));
}

function lbApply() {
  lbClamp();
  lb.img.style.transform = 'translate(' + lb.tx + 'px, ' + lb.ty + 'px) rotate(' + lb.rot + 'deg) scale(' + lb.scale + ')';
  lb.img.classList.toggle('ilb-pannable', lb.scale > lb.fitScale + 0.001);
  lbUpdateUI();
}

function lbUpdateUI() {
  if (lb.pctEl) lb.pctEl.textContent = Math.round(lb.scale * 100) + '%';
  if (lb.fitEl) {
    // Gösterge MEVCUT durumu söyler: %100'de "Gerçek Boyut", sığdırıldığında
    // "Sığdır", serbest bir yakınlaştırmada boş kalır.
    const atActual = Math.abs(lb.scale - 1) < 0.005;
    const atFit = Math.abs(lb.scale - lb.fitScale) < 0.005;
    lb.fitEl.textContent = atActual ? t('viewer.actualSize') : (atFit ? t('viewer.fit') : '');
  }
}

function lbFit(animate) {
  lb.fitScale = lbComputeFitScale();
  lb.scale = lb.fitScale;
  lb.tx = 0;
  lb.ty = 0;
  lb.img.classList.toggle('ilb-anim', !!animate);
  lbApply();
}

// Yakınlaştırma. anchorX/anchorY verilirse o ekran noktası sabit kalır.
// Döndürme matrisi hesapta sadeleştiği için formül açıdan bağımsızdır.
function lbZoomTo(nextScale, anchorX, anchorY, animate) {
  const clamped = Math.max(LB_MIN_SCALE, Math.min(LB_MAX_SCALE, nextScale));
  if (Math.abs(clamped - lb.scale) < 1e-6) return;
  const s = lbStageSize();
  const ax = (anchorX == null) ? s.cx : anchorX;
  const ay = (anchorY == null) ? s.cy : anchorY;
  const k = clamped / lb.scale;
  lb.tx = (ax - s.cx) - k * ((ax - s.cx) - lb.tx);
  lb.ty = (ay - s.cy) - k * ((ay - s.cy) - lb.ty);
  lb.scale = clamped;
  lb.img.classList.toggle('ilb-anim', !!animate);
  lbApply();
}

// Çift tıklama / gösterge düğmesi: %100 <-> sığdır.
// Küçük görsellerde "sığdır" zaten %100 olduğundan geçişin görünür bir etkisi
// olsun diye o durumda %200'e çıkılır.
function lbToggleActualSize(anchorX, anchorY) {
  const atFit = Math.abs(lb.scale - lb.fitScale) < 0.005;
  if (!atFit) { lbFit(true); return; }
  const target = Math.abs(lb.fitScale - 1) < 0.005 ? 2 : 1;
  lbZoomTo(target, anchorX, anchorY, true);
}

function lbRotate(deg) {
  lb.rot = (((lb.rot + deg) % 360) + 360) % 360;
  lbFit(true);
}

// Görselin indirilebilir adı ve kaynağı. Oda sohbetinde zaten var olan
// .dl-btn bağlantısı yeniden kullanılır (doğru dosya adı oradadır).
function lbSourceInfo(el) {
  const wrap = el.closest('.img-wrap');
  const anchor = wrap ? wrap.querySelector('a.dl-btn[download]') : null;
  const name = (anchor && anchor.getAttribute('download')) || el.getAttribute('alt') || 'gorsel.png';
  const href = (anchor && anchor.getAttribute('href')) || el.currentSrc || el.src;
  return { name: name, href: href };
}

function lbShow(index, animate) {
  if (!lb.items.length) return;
  lb.index = Math.max(0, Math.min(lb.items.length - 1, index));
  const source = lb.items[lb.index];
  const info = lbSourceInfo(source);
  lb.rot = 0;
  lb.natW = 0;
  lb.natH = 0;
  lb.img.classList.remove('ilb-anim');
  lb.img.style.transform = 'translate(0px, 0px) rotate(0deg) scale(1)';
  lb.img.alt = info.name;
  lb.img.src = info.href;
  if (lb.nameEl) lb.nameEl.textContent = info.name;
  if (lb.counterEl) lb.counterEl.textContent = lb.items.length > 1 ? (lb.index + 1) + ' / ' + lb.items.length : '';
  if (lb.dlBtn) {
    lb.dlBtn.href = info.href;
    lb.dlBtn.setAttribute('download', info.name);
  }
  const many = lb.items.length > 1;
  if (lb.prevBtn) lb.prevBtn.classList.toggle('hidden', !many);
  if (lb.nextBtn) lb.nextBtn.classList.toggle('hidden', !many);
  // Önbellekten gelen görselde 'load' tetiklenmeyebilir.
  if (lb.img.complete && lb.img.naturalWidth) {
    lb.natW = lb.img.naturalWidth;
    lb.natH = lb.img.naturalHeight;
    lbFit(!!animate);
  }
}

function lbStep(dir) {
  if (lb.items.length < 2) return;
  const next = (lb.index + dir + lb.items.length) % lb.items.length;
  lbShow(next, false);
}

async function lbCopyImage() {
  // CSP connect-src blob:/data: içermediği için fetch() kullanılamaz; görsel
  // canvas üzerinden PNG'ye çevrilir (pano yalnızca PNG kabul eder).
  try {
    if (!lb.img || !lb.img.naturalWidth) throw new Error('image not ready');
    const canvas = document.createElement('canvas');
    canvas.width = lb.img.naturalWidth;
    canvas.height = lb.img.naturalHeight;
    canvas.getContext('2d').drawImage(lb.img, 0, 0);
    const blob = await new Promise((resolve, reject) => {
      canvas.toBlob(b => (b ? resolve(b) : reject(new Error('toBlob failed'))), 'image/png');
    });
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
    showToast(t('viewer.copied'), 'ok');
  } catch (err) {
    console.warn('Lightbox kopyalama başarısız:', err);
    showToast(t('viewer.copyFailed'), 'danger');
  }
}

function lbKeyHandler(e) {
  if (!lb.open) return;
  let handled = true;
  switch (e.key) {
    case 'Escape': lbClose(); break;
    case 'ArrowLeft': lbStep(-1); break;
    case 'ArrowRight': lbStep(1); break;
    case '+': case '=': lbZoomTo(lb.scale * LB_BTN_STEP, null, null, true); break;
    case '-': case '_': lbZoomTo(lb.scale / LB_BTN_STEP, null, null, true); break;
    case '0': lbFit(true); break;
    case '1': lbZoomTo(1, null, null, true); break;
    case 'r': case 'R': lbRotate(e.shiftKey ? -90 : 90); break;
    default: handled = false;
  }
  if (!handled) return;
  // Uygulamanın genel kısayolları (M/D/S/W/E/R, Escape ile odak/modal kapatma,
  // uzak denetim tuş aktarımı) bu tuşları görmemeli.
  e.preventDefault();
  e.stopPropagation();
}

function openImageLightbox(imgEl) {
  if (!imgEl || !lbEnsure()) return;
  const list = imgEl.closest(LB_LIST_SELECTOR);
  const scope = list || imgEl.parentElement || document.body;
  const found = Array.from(scope.querySelectorAll(LB_IMG_SELECTOR));
  lb.items = found.length ? found : [imgEl];
  const at = lb.items.indexOf(imgEl);
  lb.lastFocus = document.activeElement;
  lb.open = true;
  lb.root.classList.remove('hidden');
  lb.root.setAttribute('aria-hidden', 'false');
  lb.root.setAttribute('aria-label', t('viewer.title'));
  document.addEventListener('keydown', lbKeyHandler, true);
  lbShow(at < 0 ? 0 : at, false);
  const closeBtn = document.getElementById('ilb-close');
  if (closeBtn) closeBtn.focus({ preventScroll: true });
}

function lbClose() {
  if (!lb.root) return;
  lb.open = false;
  lb.dragging = false;
  lb.root.classList.add('hidden');
  lb.root.setAttribute('aria-hidden', 'true');
  document.removeEventListener('keydown', lbKeyHandler, true);
  // Kaynak görsel listede kalmaya devam eder; burada yalnızca büyük çözülmüş
  // görüntü bellekten düşürülür (blob URL'i revoke EDİLMEZ).
  lb.img.removeAttribute('src');
  lb.items = [];
  lb.index = -1;
  if (lb.lastFocus && document.contains(lb.lastFocus)) {
    try { lb.lastFocus.focus({ preventScroll: true }); } catch (err) {}
  }
  lb.lastFocus = null;
}

window.openImageLightbox = openImageLightbox;
window.closeImageLightbox = lbClose;

// Sohbet listeleri innerHTML ile yeniden çizildiği için olay devri kullanılır.
document.addEventListener('click', (e) => {
  const target = e.target;
  if (!target || target.tagName !== 'IMG') return;
  if (target.closest('#img-lightbox')) return;
  if (!target.matches(LB_IMG_SELECTOR)) return;
  e.preventDefault();
  openImageLightbox(target);
});

/* ===========================================================================
 * KISAYOL MERKEZİ — Ayarlar → Kısayollar paneli + tek bastırma kapısı
 * ---------------------------------------------------------------------------
 * Tasarım notları (değiştirmeden önce oku):
 *
 * 1) Bu blok DOSYANIN SONUNDA durmak ZORUNDA. keydown dinleyicisi kabarma
 *    (bubble) fazında document'e bağlanır ve kayıt SIRASI davranışı belirler:
 *      - uzak denetimde tuşları karşı tarafa ileten dinleyici DAHA ÖNCE
 *        kayıtlıdır → önce o çalışır, tuş iletimi asla bozulmaz;
 *      - bindUI() içindeki ESKİ kısayol dinleyicisi odaya girerken, yani DAHA
 *        SONRA kayıtlanır → stopImmediatePropagation() ile susturulabilir.
 *    Blok yukarı taşınırsa bu sıra bozulur.
 *
 * 2) Eski dinleyici M/D/C/S/R/F tuşlarını modifier'a bakmadan işliyor. Yeniden
 *    atama ve tek tek kapatmanın anlamlı olması için bu tuşlar HER DURUMDA
 *    burada yutulur; eylemi yalnızca bu kapı yürütür.
 *
 * 3) GÜVENLİK İSTİSNALARI — bastırılmaz, kapatılamaz, yeniden atanamaz:
 *      - Ctrl+X ×2 kill-switch: main.js globalShortcut ile yönetilir, bu dosya
 *        ona hiç dokunmaz (bkz. main.js syncControlKillSwitch).
 *      - Escape: denetimi bırakma / odak modundan çıkış / modal kapatma yolu.
 *        Bu kapı Escape'i ASLA yutmaz ve ASLA bastırmaz.
 *      - Bas-Konuş (ptt): sesi kesmek güvenlik değil erişilebilirlik sorunu
 *        yaratır; bastırma kapısından muaftır, yalnızca yeniden atanabilir.
 * =========================================================================== */

const SHORTCUTS_ENABLED_KEY = 'teamsync_shortcuts_enabled';
const SHORTCUTS_BINDINGS_KEY = 'teamsync_shortcut_bindings';

// Eski dinleyicinin sahiplendiği tuşlar — bkz. tasarım notu (2).
const LEGACY_SHORTCUT_CODES = new Set(['KeyM', 'KeyD', 'KeyC', 'KeyS', 'KeyR', 'KeyF']);

// Bastırmadan muaf kısayollar (güvenlik/erişilebilirlik). Bkz. tasarım notu (3).
const SHORTCUT_SUPPRESSION_EXEMPT = new Set(['ptt']);

// Etkinlik/oyun kartları. Bunlardan biri önplandayken uygulama kısayolları
// tetiklenmez; modüller kendi klavye girdilerini kullanıyor.
const ACTIVITY_CARD_IDS = [
  'wb-card', 'wt-card', 'sb-card', 'uno-card', 'poll-card',
  'lvs-card', 'wheel-card', 'vampire-card', 'namecity-card'
];

const SHORTCUT_DEFS = [
  {
    id: 'mic', nameKey: 'shortcut.mic', descKey: 'shortcut.micDesc',
    // Kabukta kullanıcı panelindeki düğmeye gider: odadaysan #mic'e, değilsen
    // katılım öncesi tercihe uygulanır.
    def: { code: 'KeyM' }, run: () => document.getElementById(window.TSShell && window.TSShell.isActive() ? 'up-mic' : 'mic')?.click()
  },
  {
    id: 'deafen', nameKey: 'shortcut.deafen', descKey: 'shortcut.deafenDesc',
    def: { code: 'KeyD' }, run: () => document.getElementById(window.TSShell && window.TSShell.isActive() ? 'up-deaf' : 'deaf')?.click()
  },
  {
    id: 'camera', nameKey: 'shortcut.camera', descKey: 'shortcut.cameraDesc',
    def: { code: 'KeyC' }, run: () => document.getElementById('cam')?.click()
  },
  {
    id: 'share', nameKey: 'shortcut.share', descKey: 'shortcut.shareDesc',
    def: { code: 'KeyS' }, run: () => { if (!window.TSShell || window.TSShell.isCallVisible()) document.getElementById('share')?.click(); }
  },
  {
    id: 'record', nameKey: 'shortcut.record', descKey: 'shortcut.recordDesc',
    def: { code: 'KeyR' }, run: () => { if (!window.TSShell || window.TSShell.isCallVisible()) document.getElementById('rec')?.click(); }
  },
  {
    id: 'fullscreen', nameKey: 'shortcut.fullscreen', descKey: 'shortcut.fullscreenDesc',
    def: { code: 'KeyF' },
    run: () => { if (typeof focusedCard !== 'undefined' && focusedCard) toggleFocusFullscreen(); }
  },
  // Bas-Konuş main süreçte globalShortcut ile kayıtlı; burada yalnızca tuşu
  // saklanır. Aç/kapat anahtarı Ses sekmesindeki "Bas-Konuş"tur.
  {
    id: 'ptt', nameKey: 'shortcut.ptt', descKey: 'shortcut.pttDesc',
    def: { code: 'Space' }, global: true, toggleable: false, run: null
  }
];

function shortcutDef(id) {
  return SHORTCUT_DEFS.find(def => def.id === id) || null;
}

function getShortcutsMasterEnabled() {
  return localStorage.getItem(SHORTCUTS_ENABLED_KEY) !== '0';
}

function readShortcutBindings() {
  try {
    const parsed = JSON.parse(localStorage.getItem(SHORTCUTS_BINDINGS_KEY) || '{}');
    return parsed && typeof parsed === 'object' ? parsed : {};
  } catch (e) {
    return {};
  }
}

function writeShortcutBindings(map) {
  try { localStorage.setItem(SHORTCUTS_BINDINGS_KEY, JSON.stringify(map)); } catch (e) {}
}

// Kaydedilmiş değer + varsayılan birleşimi. Kayıt yoksa varsayılan döner.
function getShortcutBinding(id) {
  const def = shortcutDef(id);
  if (!def) return null;
  const saved = readShortcutBindings()[id] || {};
  return {
    id,
    code: typeof saved.code === 'string' && saved.code ? saved.code : def.def.code,
    ctrl: 'ctrl' in saved ? !!saved.ctrl : !!def.def.ctrl,
    alt: 'alt' in saved ? !!saved.alt : !!def.def.alt,
    shift: 'shift' in saved ? !!saved.shift : !!def.def.shift,
    enabled: def.toggleable === false ? true : saved.enabled !== false
  };
}

function shortcutComboFromEvent(event) {
  return {
    code: event.code,
    ctrl: !!(event.ctrlKey || event.metaKey),
    alt: !!event.altKey,
    shift: !!event.shiftKey
  };
}

function shortcutBindingMatches(binding, combo) {
  if (!binding || !binding.code || !combo) return false;
  return binding.code === combo.code
    && !!binding.ctrl === !!combo.ctrl
    && !!binding.alt === !!combo.alt
    && !!binding.shift === !!combo.shift;
}

const SHORTCUT_KEY_LABELS = {
  Space: 'Space', Escape: 'Esc', Enter: 'Enter', NumpadEnter: 'Num Enter', Tab: 'Tab',
  Backspace: 'Backspace', Delete: 'Delete', Insert: 'Insert', Home: 'Home', End: 'End',
  PageUp: 'PgUp', PageDown: 'PgDn', ArrowUp: '↑', ArrowDown: '↓', ArrowLeft: '←',
  ArrowRight: '→', Minus: '-', Equal: '=', BracketLeft: '[', BracketRight: ']',
  Backslash: '\\', Semicolon: ';', Quote: '\'', Comma: ',', Period: '.', Slash: '/',
  Backquote: '`', CapsLock: 'CapsLock'
};

function shortcutKeyLabel(code) {
  if (!code) return '';
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^Numpad[0-9]$/.test(code)) return 'Num ' + code.slice(6);
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
  return SHORTCUT_KEY_LABELS[code] || code;
}

function shortcutComboLabel(binding) {
  if (!binding || !binding.code) return t('settings.shortcutUnassigned');
  const parts = [];
  if (binding.ctrl) parts.push('Ctrl');
  if (binding.alt) parts.push('Alt');
  if (binding.shift) parts.push('Shift');
  parts.push(shortcutKeyLabel(binding.code));
  return parts.join(' + ');
}

// Electron accelerator biçimi (main.js globalShortcut.register bunu bekler).
function shortcutAcceleratorKey(code) {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^Numpad[0-9]$/.test(code)) return 'num' + code.slice(6);
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
  const map = {
    Space: 'Space', Escape: 'Escape', Enter: 'Return', NumpadEnter: 'Return', Tab: 'Tab',
    Backspace: 'Backspace', Delete: 'Delete', Insert: 'Insert', Home: 'Home', End: 'End',
    PageUp: 'PageUp', PageDown: 'PageDown', ArrowUp: 'Up', ArrowDown: 'Down',
    ArrowLeft: 'Left', ArrowRight: 'Right', Minus: '-', Equal: '=', BracketLeft: '[',
    BracketRight: ']', Backslash: '\\', Semicolon: ';', Quote: '\'', Comma: ',',
    Period: '.', Slash: '/', Backquote: '`'
  };
  return map[code] || null;
}

function shortcutAccelerator(binding) {
  if (!binding) return null;
  const key = shortcutAcceleratorKey(binding.code);
  if (!key) return null;
  const parts = [];
  if (binding.ctrl) parts.push('CommandOrControl');
  if (binding.alt) parts.push('Alt');
  if (binding.shift) parts.push('Shift');
  parts.push(key);
  return parts.join('+');
}

/* --------------------------------------------------------------------------
 * BASTIRMA KAPISI — tüm kısayol kararları buradan geçer.
 * -------------------------------------------------------------------------- */

// Uzak denetim: hem denetleyen (activeControl) hem denetlenen (controlledBy)
// taraf. Bayraklar yalnızca OKUNUR.
function isRemoteControlEngaged() {
  try {
    if (typeof state !== 'undefined' && state && (state.activeControl || state.controlledBy)) return true;
  } catch (e) {}
  try {
    if (typeof remotePointerActive !== 'undefined' && remotePointerActive) return true;
  } catch (e) {}
  return false;
}

function isShortcutTypingTarget(node) {
  const el = node && node.nodeType === 1 ? node : null;
  if (!el) return false;
  const tag = el.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true;
  // Gömülü içerik (webview/iframe) tuşları kendi işler.
  if (tag === 'WEBVIEW' || tag === 'IFRAME') return true;
  return !!el.isContentEditable;
}

// Etkinlik/oyun önplanda mı? Odaklanmış kart bir etkinlik kartıysa ya da
// klavye odağı görünür bir etkinlik kartının içindeyse önplandadır.
function isActivityForeground() {
  // Arama görünümü arka plandaysa (DM/Arkadaşlar sayfası) etkinlik kartı
  // önplanda sayılmaz; yoksa M/D kısayolları DM sayfasında da susardı.
  if (window.TSShell && !window.TSShell.isCallVisible()) return false;
  try {
    if (typeof focusedCard !== 'undefined' && focusedCard && ACTIVITY_CARD_IDS.includes(focusedCard.id)) return true;
  } catch (e) {}
  const active = document.activeElement;
  for (const id of ACTIVITY_CARD_IDS) {
    const card = document.getElementById(id);
    if (!card || card.classList.contains('hidden')) continue;
    // Vampir Köylü tüm ekranı kaplar; görünür olması önplan demektir.
    if (id === 'vampire-card') return true;
    if (active && card.contains(active)) return true;
  }
  return false;
}

// Görsel önizleyici veya herhangi bir modal açıkken kısayollar durur.
function isShortcutOverlayForeground() {
  const lightbox = document.getElementById('img-lightbox');
  if (lightbox && !lightbox.classList.contains('hidden')) return true;
  return !!document.querySelector('.modal:not(.hidden)');
}

// Bastırma nedeni: 'control' | 'typing' | 'activity' | 'overlay' | null
function shortcutSuppressionReason(event) {
  if (isRemoteControlEngaged()) return 'control';
  if (isShortcutTypingTarget(event && event.target)) return 'typing';
  if (isShortcutTypingTarget(document.activeElement)) return 'typing';
  if (isActivityForeground()) return 'activity';
  if (isShortcutOverlayForeground()) return 'overlay';
  return null;
}

function isShortcutSuppressed(event) {
  return shortcutSuppressionReason(event) !== null;
}

// TEK KARAR NOKTASI. Her kısayol handler'ı bunu çağırır.
function shortcutsAllowed(id, event) {
  const binding = getShortcutBinding(id);
  if (!binding) return false;
  // Bkz. tasarım notu (3): muaf kısayollar ana anahtardan da bastırmadan da etkilenmez.
  if (SHORTCUT_SUPPRESSION_EXEMPT.has(id)) return true;
  if (!getShortcutsMasterEnabled()) return false;
  if (!binding.enabled) return false;
  return !isShortcutSuppressed(event);
}

/* --------------------------------------------------------------------------
 * KAPI DİNLEYİCİSİ
 * -------------------------------------------------------------------------- */

let shortcutRebindState = null;

function handleShortcutGateKeydown(event) {
  // Yeniden atama sürüyorsa tuşu window-capture dinleyicisi zaten yakaladı.
  if (shortcutRebindState) return;
  // Escape hiçbir zaman yutulmaz — güvenlik çıkış yolu (tasarım notu 3).
  if (event.code === 'Escape') return;
  const tag = event.target && event.target.tagName;
  // Eski dinleyici de bunları yok sayıyor; yutmak metin alanlarını bozar.
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;

  const combo = shortcutComboFromEvent(event);
  const match = SHORTCUT_DEFS.find(def => def.run && shortcutBindingMatches(getShortcutBinding(def.id), combo));
  const swallow = !!match || LEGACY_SHORTCUT_CODES.has(event.code);
  if (!swallow) return;

  // Eski kısayol dinleyicisi (bindUI) bu tuşu görmemeli; yorumu burada yapılır.
  event.stopImmediatePropagation();
  if (!match) return;
  if (!shortcutsAllowed(match.id, event)) return;
  try { match.run(event); } catch (e) { console.warn('Kısayol çalıştırılamadı:', match.id, e); }
}

document.addEventListener('keydown', handleShortcutGateKeydown);

/* --------------------------------------------------------------------------
 * BAS-KONUŞ SENKRONU (main.js register-ptt)
 * -------------------------------------------------------------------------- */

function getPttAccelerator() {
  return shortcutAccelerator(getShortcutBinding('ptt')) || 'Space';
}

// applyPttMode() içindeki keyup karşılaştırması bunu kullanır.
function matchesPttReleaseKey(event) {
  const binding = getShortcutBinding('ptt');
  return !!binding && event.code === binding.code;
}

// Tuş değişince main süreçteki globalShortcut kaydını tazeler. PTT kapalıysa
// (state.pttMode false) hiçbir şey yapılmaz; açılınca applyPttMode kaydeder.
function applyPttShortcut() {
  try {
    if (typeof state === 'undefined' || !state || !state.pttMode || !state.room) return;
    if (!window.electronAPI?.registerPTT) return;
    window.electronAPI.registerPTT(getPttAccelerator(), getPttHookBinding());
  } catch (e) {
    console.warn('PTT kısayolu güncellenemedi:', e);
  }
}

// main süreç uiohook ile tuşun basılmasını VE bırakılmasını uygulama odakta
// değilken de görür; bunun için DOM tuş kodunu ve değiştiricileri ister.
function getPttHookBinding() {
  const binding = getShortcutBinding('ptt');
  if (!binding) return null;
  return { code: binding.code, ctrl: !!binding.ctrl, alt: !!binding.alt, shift: !!binding.shift };
}

// Ses sekmesindeki Bas-Konuş tuşu satırı ve açıklaması. Kısayollar sayfasıyla
// aynı kaydı (teamsync_shortcut_bindings.ptt) ve aynı kaydediciyi kullanır;
// iki yerden biri değişince ikisi de buradan tazelenir.
function syncPttKeyUi() {
  // Dil, betik başında (kısayol tabloları tanımlanmadan) uygulanabiliyor;
  // o anda sessizce çık, DOMContentLoaded'daki init yeniden çağırır.
  try { if (!SHORTCUT_DEFS) return; } catch (e) { return; }
  const binding = getShortcutBinding('ptt');
  const label = shortcutComboLabel(binding);
  const desc = t('settings.pttDesc', { key: label });
  ['user-settings-ptt-desc', 'settings-ptt-desc'].forEach(id => {
    const el = document.getElementById(id);
    if (el) el.textContent = desc;
  });
  const button = document.getElementById('user-ptt-key');
  const enabled = !!document.getElementById('user-settings-ptt')?.checked;
  document.getElementById('user-ptt-key-row')?.classList.toggle('is-disabled', !enabled);
  if (button) {
    let listening = false;
    try { listening = !!shortcutRebindState && shortcutRebindState.button === button; } catch (e) {}
    if (!listening) button.textContent = label;
    button.disabled = !enabled;
    button.title = t('settings.shortcutRebind');
    button.setAttribute('aria-label', `${t('settings.pttKey')}: ${label} — ${t('settings.shortcutRebind')}`);
  }
  const reset = document.getElementById('user-ptt-key-reset');
  if (reset) {
    const def = shortcutDef('ptt');
    const isDefault = !!def && shortcutBindingMatches(binding, { ...def.def, ctrl: !!def.def.ctrl, alt: !!def.def.alt, shift: !!def.def.shift });
    reset.disabled = !enabled || isDefault;
  }
  if (!enabled) setPttKeyMessage('');
}

function setPttKeyMessage(text, tone = 'warn') {
  const msg = document.getElementById('user-ptt-key-msg');
  if (!msg) return;
  msg.textContent = text || '';
  msg.classList.toggle('hidden', !text);
  msg.dataset.tone = tone;
}

// Kısayol kaydı değişti: iki ekran da aynı anda güncellenir.
function refreshShortcutUis() {
  renderShortcutSettings();
  syncPttKeyUi();
}

/* --------------------------------------------------------------------------
 * AYARLAR PANELİ
 * -------------------------------------------------------------------------- */

function setShortcutEnabled(id, enabled) {
  const map = readShortcutBindings();
  map[id] = Object.assign({}, map[id], { enabled: !!enabled });
  writeShortcutBindings(map);
  renderShortcutSettings();
}

function resetShortcut(id) {
  const def = shortcutDef(id);
  if (!def) return;
  const map = readShortcutBindings();
  delete map[id];
  writeShortcutBindings(map);
  refreshShortcutUis();
  if (id === 'ptt') { setPttKeyMessage(''); applyPttShortcut(); }
}

function resetAllShortcuts() {
  try {
    localStorage.removeItem(SHORTCUTS_BINDINGS_KEY);
    localStorage.removeItem(SHORTCUTS_ENABLED_KEY);
  } catch (e) {}
  refreshShortcutUis();
  applyPttShortcut();
  showToast(t('settings.shortcutUpdated'), 'ok');
}

const SHORTCUT_MODIFIER_CODES = new Set([
  'ControlLeft', 'ControlRight', 'AltLeft', 'AltRight',
  'ShiftLeft', 'ShiftRight', 'MetaLeft', 'MetaRight'
]);

function cancelShortcutRebind() {
  if (!shortcutRebindState) return;
  const { button, previousLabel } = shortcutRebindState;
  shortcutRebindState = null;
  window.removeEventListener('keydown', onShortcutRebindKey, true);
  if (button) {
    button.classList.remove('listening');
    button.textContent = previousLabel;
  }
}

function onShortcutRebindKey(event) {
  if (!shortcutRebindState) return;
  // Yakalama fazında window'a bağlı: görsel önizleyici dahil hiçbir dinleyici
  // bu tuşu görmemeli, ayarlar modalı da Escape ile kapanmamalı.
  event.preventDefault();
  event.stopImmediatePropagation();
  if (SHORTCUT_MODIFIER_CODES.has(event.code)) return; // sadece modifier: beklemeye devam
  if (event.code === 'Escape') { cancelShortcutRebind(); return; } // Escape ayrılmış

  const id = shortcutRebindState.id;
  const combo = shortcutComboFromEvent(event);
  if (!shortcutAcceleratorKey(combo.code)) { cancelShortcutRebind(); return; }
  const clash = SHORTCUT_DEFS.find(def => def.id !== id && shortcutBindingMatches(getShortcutBinding(def.id), combo));
  if (clash) {
    cancelShortcutRebind();
    const message = `${t('settings.shortcutConflict')}: ${t(clash.nameKey)}`;
    if (id === 'ptt') setPttKeyMessage(message, 'warn');
    showToast(message, 'warn');
    return;
  }
  const map = readShortcutBindings();
  map[id] = Object.assign({}, map[id], {
    code: combo.code, ctrl: combo.ctrl, alt: combo.alt, shift: combo.shift
  });
  writeShortcutBindings(map);
  cancelShortcutRebind();
  refreshShortcutUis();
  if (id === 'ptt') { setPttKeyMessage(''); applyPttShortcut(); }
  showToast(t('settings.shortcutUpdated'), 'ok');
}

function beginShortcutRebind(id, button) {
  cancelShortcutRebind();
  shortcutRebindState = { id, button, previousLabel: button.textContent };
  button.classList.add('listening');
  button.textContent = t('settings.shortcutListening');
  window.addEventListener('keydown', onShortcutRebindKey, true);
  window.addEventListener('blur', cancelShortcutRebind, { once: true });
}

function renderShortcutSettings() {
  const list = document.getElementById('user-shortcuts-list');
  if (!list) return;
  cancelShortcutRebind();
  const master = getShortcutsMasterEnabled();
  const masterEl = document.getElementById('user-shortcuts-enabled');
  if (masterEl) masterEl.checked = master;
  list.classList.toggle('shortcuts-list-off', !master);

  const fragment = document.createDocumentFragment();
  SHORTCUT_DEFS.forEach(def => {
    const binding = getShortcutBinding(def.id);
    const row = document.createElement('div');
    row.className = 'shortcut-row';
    row.dataset.shortcutId = def.id;

    const info = document.createElement('div');
    info.className = 'shortcut-info';
    const name = document.createElement('strong');
    name.textContent = t(def.nameKey);
    const desc = document.createElement('p');
    desc.textContent = t(def.descKey);
    info.append(name, desc);

    const keyBtn = document.createElement('button');
    keyBtn.type = 'button';
    keyBtn.className = 'shortcut-key';
    keyBtn.textContent = shortcutComboLabel(binding);
    keyBtn.title = t('settings.shortcutRebind');
    keyBtn.setAttribute('aria-label', `${t(def.nameKey)} — ${t('settings.shortcutRebind')}`);
    keyBtn.addEventListener('click', () => beginShortcutRebind(def.id, keyBtn));

    const resetBtn = document.createElement('button');
    resetBtn.type = 'button';
    resetBtn.className = 'shortcut-reset';
    resetBtn.textContent = '⟲';
    resetBtn.title = t('settings.shortcutReset');
    resetBtn.setAttribute('aria-label', t('settings.shortcutReset'));
    resetBtn.addEventListener('click', () => resetShortcut(def.id));

    row.append(info, keyBtn, resetBtn);

    if (def.toggleable === false) {
      const note = document.createElement('span');
      note.className = 'shortcut-note';
      note.textContent = t('settings.shortcutsPttNote');
      row.append(note);
    } else {
      const label = document.createElement('label');
      label.className = 'switch';
      const checkbox = document.createElement('input');
      checkbox.type = 'checkbox';
      checkbox.checked = binding.enabled;
      checkbox.addEventListener('change', () => setShortcutEnabled(def.id, checkbox.checked));
      const slider = document.createElement('span');
      slider.className = 'slider round';
      label.append(checkbox, slider);
      row.append(label);
      row.classList.toggle('shortcut-row-off', !binding.enabled);
    }
    fragment.append(row);
  });
  list.replaceChildren(fragment);
}

/* --------------------------------------------------------------------------
 * "Kısayollar duraklatıldı" rozeti (denetim sırasında)
 * -------------------------------------------------------------------------- */

let shortcutsPausedBadgeVisible = null;

function updateShortcutsPausedBadge() {
  const badge = document.getElementById('shortcuts-paused-badge');
  if (!badge) return;
  const show = getShortcutsMasterEnabled() && isRemoteControlEngaged();
  if (show === shortcutsPausedBadgeVisible) return;
  shortcutsPausedBadgeVisible = show;
  badge.classList.toggle('hidden', !show);
}

function initShortcutSettings() {
  const masterEl = document.getElementById('user-shortcuts-enabled');
  if (masterEl) {
    masterEl.addEventListener('change', () => {
      localStorage.setItem(SHORTCUTS_ENABLED_KEY, masterEl.checked ? '1' : '0');
      renderShortcutSettings();
      updateShortcutsPausedBadge();
      showToast(masterEl.checked ? t('settings.shortcutsAllOn') : t('settings.shortcutsAllOff'), 'info');
    });
  }
  document.getElementById('user-shortcuts-reset-all')?.addEventListener('click', resetAllShortcuts);
  // Panel her açılışta yeniden çizilir: dil değişimi ve dışarıdan yapılan
  // değişiklikler böylece görünür olur.
  document.querySelector('[data-settings-panel="shortcuts"]')?.addEventListener('click', renderShortcutSettings);
  // Ses > Bas-Konuş tuşu: Kısayollar sayfasındaki ptt satırıyla aynı kaydedici.
  const pttKeyBtn = document.getElementById('user-ptt-key');
  pttKeyBtn?.addEventListener('click', () => {
    if (pttKeyBtn.disabled) return;
    setPttKeyMessage('');
    beginShortcutRebind('ptt', pttKeyBtn);
  });
  document.getElementById('user-ptt-key-reset')?.addEventListener('click', () => resetShortcut('ptt'));
  document.getElementById('user-settings-ptt')?.addEventListener('change', () => {
    if (shortcutRebindState && shortcutRebindState.button === pttKeyBtn) cancelShortcutRebind();
    syncPttKeyUi();
  });
  document.querySelector('[data-settings-panel="voice"]')?.addEventListener('click', syncPttKeyUi);
  renderShortcutSettings();
  syncPttKeyUi();
  updateShortcutsPausedBadge();
  setInterval(updateShortcutsPausedBadge, 700);
}

document.addEventListener('DOMContentLoaded', initShortcutSettings);

window.shortcutsAllowed = shortcutsAllowed;
window.isShortcutSuppressed = isShortcutSuppressed;
window.getPttAccelerator = getPttAccelerator;
window.getPttHookBinding = getPttHookBinding;
window.syncPttKeyUi = syncPttKeyUi;
window.matchesPttReleaseKey = matchesPttReleaseKey;
window.renderShortcutSettings = renderShortcutSettings;
window.isShortcutTypingTarget = isShortcutTypingTarget;

/* --------------------------------------------------------------------------
 * İSİM-ŞEHİR — gerçek etkinlik modalı için ortak oyun akışı
 * -------------------------------------------------------------------------- */
(function initNameCityModule() {
  const catalogs = {
    tr: { locale: 'tr-TR', name: 'Türkçe', letters: 'ABCÇDEFGHIİJKLMNOÖPRSŞTUÜVYZ'.split(''), categories: [['name','İsim'],['city','Şehir'],['animal','Hayvan'],['food','Yemek'],['object','Eşya'],['country','Ülke']] },
    en: { locale: 'en-US', name: 'English', letters: 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'.split(''), categories: [['name','Name'],['city','City'],['animal','Animal'],['food','Food'],['object','Object'],['country','Country']] },
    de: { locale: 'de-DE', name: 'Deutsch', letters: 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'.split(''), categories: [['name','Name'],['city','Stadt'],['animal','Tier'],['food','Essen'],['object','Gegenstand'],['country','Land']] },
    es: { locale: 'es-ES', name: 'Español', letters: 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'.split(''), categories: [['name','Nombre'],['city','Ciudad'],['animal','Animal'],['food','Comida'],['object','Objeto'],['country','País']] },
    fr: { locale: 'fr-FR', name: 'Français', letters: 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'.split(''), categories: [['name','Prénom'],['city','Ville'],['animal','Animal'],['food','Nourriture'],['object','Objet'],['country','Pays']] },
    it: { locale: 'it-IT', name: 'Italiano', letters: 'ABCDEFGHIJKLMNOPQRSTUVWXYZ'.split(''), categories: [['name','Nome'],['city','Città'],['animal','Animale'],['food','Cibo'],['object','Oggetto'],['country','Paese']] }
  };
  const NC_UI = {
    en: { voteBadge: 'VOTE', title: 'Name City', cardDesc: 'Pick a letter, answer, vote together', lobbies: 'Name City Lobbies', exit: 'Leave room', setupKicker: 'VOTE · WORD GAME', intro: 'Every answer is accepted or rejected by the room vote.', host: 'You are the host', waiting: 'Waiting for the host', language: 'Language', rounds: 'Rounds', duration: 'Answer time', players: 'Players', minimum: 'Minimum 2', recommended: 'Recommended 3+', start: 'Start game', needPlayers: 'At least 2 players required', rule: 'Use the same letter. Empty, duplicate or wrong-letter answers score zero.', round: 'ROUND {round} / {total}', timeLeft: 'Time left:', lockHelp: 'Lock your answers while the timer is running.', lock: 'Lock answers', locked: 'Answers locked', reviewKicker: 'REVIEW ANSWERS', reviewTitle: 'Vote on every answer', reviewDeadline: 'Voting ends in: {seconds}s · Ties reject the answer.', duplicate: '{count} duplicate answers were automatically excluded.', noAnswers: 'There are no answers to vote on.', accept: 'Accept', reject: 'Reject', accepted: 'Accepted by vote', rejected: 'Rejected by vote', gameOver: 'GAME OVER', result: 'ROUND {round} RESULT', winner: 'The winner is decided', roundLabel: 'Round', totalLabel: 'Total', next: 'Next round', showResults: 'Show results', waitingNext: 'Waiting for the host to open the next round.', lobbyName: "{name}'s Name City lobby", hostLabel: 'Host:', playersLabel: 'Players:', spectators: 'Spectators', preparing: 'Preparing lobby…' },
    tr: { voteBadge: 'OYLA', title: 'İsim-Şehir', cardDesc: 'Harf seç, cevapla, birlikte oyla', lobbies: 'İsim-Şehir Lobileri', exit: 'Odadan çık', setupKicker: 'OYLA · KELİME OYUNU', intro: 'Her cevap odadaki oylamayla kabul edilir veya reddedilir.', host: 'Kurucu sensin', waiting: 'Kurucu bekleniyor', language: 'Dil', rounds: 'Tur sayısı', duration: 'Cevap süresi', players: 'Oyuncular', minimum: 'Minimum 2', recommended: 'Önerilen 3+', start: 'Oyunu başlat', needPlayers: 'En az 2 oyuncu gerekli', rule: 'Aynı harfle cevap verilir. Boş, tekrar veya yanlış harfli cevap puanlanmaz.', round: 'TUR {round} / {total}', timeLeft: 'Kalan süre:', lockHelp: 'Cevaplarını süre bitmeden kilitle.', lock: 'Cevapları kilitle', locked: 'Cevaplar kilitlendi', reviewKicker: 'CEVAPLARI DEĞERLENDİR', reviewTitle: 'Her cevap için oy ver', reviewDeadline: 'Oylama bitişi: {seconds}s · Eşitlikte cevap reddedilir.', duplicate: '{count} tekrar cevap otomatik olarak puan dışı bırakıldı.', noAnswers: 'Oylanacak dolu cevap yok.', accept: 'Kabul', reject: 'Ret', accepted: 'Oylamayla kabul', rejected: 'Oylamayla reddedildi', gameOver: 'OYUN BİTTİ', result: 'TUR {round} SONUCU', winner: 'Kazanan belli oldu', roundLabel: 'Tur', totalLabel: 'Toplam', next: 'Sonraki tur', showResults: 'Sonuçları göster', waitingNext: 'Kurucunun sonraki turu açması bekleniyor.', lobbyName: "{name}'in İsim-Şehir Lobisi", hostLabel: 'Kurucu:', playersLabel: 'Oyuncular:', spectators: 'İzleyici', preparing: 'Lobi hazırlanıyor…' },
    de: { voteBadge: 'ABSTIMMEN', title: 'Stadt-Land-Fluss', cardDesc: 'Buchstabe wählen, antworten und abstimmen', lobbies: 'Stadt-Land-Fluss-Lobbys', exit: 'Raum verlassen', setupKicker: 'ABSTIMMEN · WORTSPIEL', intro: 'Jede Antwort wird durch die Abstimmung des Raums angenommen oder abgelehnt.', host: 'Du bist der Host', waiting: 'Warten auf den Host', language: 'Sprache', rounds: 'Runden', duration: 'Antwortzeit', players: 'Spieler', minimum: 'Mindestens 2', recommended: 'Empfohlen: 3+', start: 'Spiel starten', needPlayers: 'Mindestens 2 Spieler erforderlich', rule: 'Mit demselben Buchstaben antworten. Leere, doppelte oder falsche Antworten geben keine Punkte.', round: 'RUNDE {round} / {total}', timeLeft: 'Verbleibende Zeit:', lockHelp: 'Antworten vor Ablauf der Zeit sperren.', lock: 'Antworten sperren', locked: 'Antworten gesperrt', reviewKicker: 'ANTWORTEN PRÜFEN', reviewTitle: 'Über jede Antwort abstimmen', reviewDeadline: 'Abstimmung endet in: {seconds}s · Bei Gleichstand wird abgelehnt.', duplicate: '{count} doppelte Antworten wurden ausgeschlossen.', noAnswers: 'Keine Antworten zum Abstimmen.', accept: 'Annehmen', reject: 'Ablehnen', accepted: 'Angenommen', rejected: 'Abgelehnt', gameOver: 'SPIEL VORBEI', result: 'ERGEBNIS RUNDE {round}', winner: 'Der Gewinner steht fest', roundLabel: 'Runde', totalLabel: 'Gesamt', next: 'Nächste Runde', showResults: 'Ergebnisse anzeigen', waitingNext: 'Warten auf den Host für die nächste Runde.', lobbyName: 'Stadt-Land-Fluss-Lobby von {name}', hostLabel: 'Host:', playersLabel: 'Spieler:', spectators: 'Zuschauer', preparing: 'Lobby wird vorbereitet…' },
    es: { voteBadge: 'VOTAR', title: 'Nombre-Ciudad', cardDesc: 'Elige una letra, responde y votad juntos', lobbies: 'Salas de Nombre-Ciudad', exit: 'Salir de la sala', setupKicker: 'VOTA · JUEGO DE PALABRAS', intro: 'Cada respuesta se acepta o rechaza mediante la votación de la sala.', host: 'Eres el anfitrión', waiting: 'Esperando al anfitrión', language: 'Idioma', rounds: 'Rondas', duration: 'Tiempo de respuesta', players: 'Jugadores', minimum: 'Mínimo 2', recommended: 'Recomendado: 3+', start: 'Iniciar partida', needPlayers: 'Se necesitan al menos 2 jugadores', rule: 'Responde con la misma letra. Las respuestas vacías, repetidas o con otra letra no puntúan.', round: 'RONDA {round} / {total}', timeLeft: 'Tiempo restante:', lockHelp: 'Bloquea tus respuestas antes de que termine el tiempo.', lock: 'Bloquear respuestas', locked: 'Respuestas bloqueadas', reviewKicker: 'REVISAR RESPUESTAS', reviewTitle: 'Vota cada respuesta', reviewDeadline: 'La votación termina en: {seconds}s · Los empates se rechazan.', duplicate: 'Se excluyeron {count} respuestas repetidas.', noAnswers: 'No hay respuestas para votar.', accept: 'Aceptar', reject: 'Rechazar', accepted: 'Aceptada por votación', rejected: 'Rechazada por votación', gameOver: 'PARTIDA TERMINADA', result: 'RESULTADO DE LA RONDA {round}', winner: 'Ya hay ganador', roundLabel: 'Ronda', totalLabel: 'Total', next: 'Siguiente ronda', showResults: 'Ver resultados', waitingNext: 'Esperando al anfitrión para abrir la siguiente ronda.', lobbyName: 'Sala de Nombre-Ciudad de {name}', hostLabel: 'Anfitrión:', playersLabel: 'Jugadores:', spectators: 'Espectadores', preparing: 'Preparando la sala…' },
    fr: { voteBadge: 'VOTE', title: 'Petit Bac', cardDesc: 'Choisissez une lettre, répondez et votez ensemble', lobbies: 'Salons de Petit Bac', exit: 'Quitter la salle', setupKicker: 'VOTE · JEU DE MOTS', intro: 'Chaque réponse est acceptée ou refusée par le vote du salon.', host: 'Vous êtes l’hôte', waiting: 'En attente de l’hôte', language: 'Langue', rounds: 'Manches', duration: 'Temps de réponse', players: 'Joueurs', minimum: 'Minimum 2', recommended: 'Recommandé : 3+', start: 'Démarrer la partie', needPlayers: 'Au moins 2 joueurs sont nécessaires', rule: 'Répondez avec la même lettre. Les réponses vides, répétées ou avec une autre lettre ne rapportent aucun point.', round: 'MANCHE {round} / {total}', timeLeft: 'Temps restant :', lockHelp: 'Verrouillez vos réponses avant la fin du temps.', lock: 'Verrouiller les réponses', locked: 'Réponses verrouillées', reviewKicker: 'VÉRIFIER LES RÉPONSES', reviewTitle: 'Votez pour chaque réponse', reviewDeadline: 'Fin du vote dans : {seconds}s · En cas d’égalité, la réponse est refusée.', duplicate: '{count} réponses en double ont été exclues.', noAnswers: 'Aucune réponse à voter.', accept: 'Accepter', reject: 'Refuser', accepted: 'Acceptée par vote', rejected: 'Refusée par vote', gameOver: 'PARTIE TERMINÉE', result: 'RÉSULTAT DE LA MANCHE {round}', winner: 'Le gagnant est connu', roundLabel: 'Manche', totalLabel: 'Total', next: 'Manche suivante', showResults: 'Voir les résultats', waitingNext: 'En attente de l’hôte pour ouvrir la prochaine manche.', lobbyName: 'Salon de Petit Bac de {name}', hostLabel: 'Hôte :', playersLabel: 'Joueurs :', spectators: 'Spectateurs', preparing: 'Préparation du salon…' },
    it: { voteBadge: 'VOTA', title: 'Nomi e Città', cardDesc: 'Scegli una lettera, rispondi e votate insieme', lobbies: 'Lobby di Nomi e Città', exit: 'Esci dalla stanza', setupKicker: 'VOTA · GIOCO DI PAROLE', intro: 'Ogni risposta viene accettata o rifiutata dal voto della stanza.', host: 'Sei il coordinatore', waiting: 'In attesa del coordinatore', language: 'Lingua', rounds: 'Round', duration: 'Tempo per rispondere', players: 'Giocatori', minimum: 'Minimo 2', recommended: 'Consigliati: 3+', start: 'Avvia partita', needPlayers: 'Servono almeno 2 giocatori', rule: 'Rispondi con la stessa lettera. Risposte vuote, duplicate o con una lettera diversa non fanno punti.', round: 'ROUND {round} / {total}', timeLeft: 'Tempo rimasto:', lockHelp: 'Blocca le risposte prima della fine del tempo.', lock: 'Blocca risposte', locked: 'Risposte bloccate', reviewKicker: 'REVISIONE RISPOSTE', reviewTitle: 'Vota ogni risposta', reviewDeadline: 'Voto termina tra: {seconds}s · In caso di parità la risposta è rifiutata.', duplicate: '{count} risposte duplicate escluse.', noAnswers: 'Nessuna risposta da votare.', accept: 'Accetta', reject: 'Rifiuta', accepted: 'Accettata dal voto', rejected: 'Rifiutata dal voto', gameOver: 'PARTITA FINITA', result: 'RISULTATO ROUND {round}', winner: 'Il vincitore è deciso', roundLabel: 'Round', totalLabel: 'Totale', next: 'Round successivo', showResults: 'Mostra risultati', waitingNext: 'In attesa del coordinatore per il prossimo round.', lobbyName: 'Lobby Nomi e Città di {name}', hostLabel: 'Coordinatore:', playersLabel: 'Giocatori:', spectators: 'Spettatori', preparing: 'Preparazione lobby…' }
  };
  const nc = { game: null, draft: {}, timer: null };
  const languageKey = () => typeof getUserLanguage === 'function' ? getUserLanguage() : 'en';
  const ui = () => NC_UI[languageKey()] || NC_UI.en;
  const text = (key, vars = {}) => Object.entries(vars).reduce((value, [name, replacement]) => value.replaceAll(`{${name}}`, String(replacement)), ui()[key] || NC_UI.en[key] || key);
  const unitText = (kind, number) => {
    const n = Number(number);
    const language = languageKey();
    if (language === 'tr') return kind === 'round' ? `${n} tur` : `${n} saniye`;
    if (language === 'de') return kind === 'round' ? `${n} Runde${n === 1 ? '' : 'n'}` : `${n} Sekunde${n === 1 ? '' : 'n'}`;
    if (language === 'es') return kind === 'round' ? `${n} ronda${n === 1 ? '' : 's'}` : `${n} segundo${n === 1 ? '' : 's'}`;
    if (language === 'fr') return kind === 'round' ? `${n} manche${n === 1 ? '' : 's'}` : `${n} seconde${n === 1 ? '' : 's'}`;
    if (language === 'it') return kind === 'round' ? `${n} round` : `${n} second${n === 1 ? 'o' : 'i'}`;
    return kind === 'round' ? `${n} round${n === 1 ? '' : 's'}` : `${n} second${n === 1 ? '' : 's'}`;
  };
  window.nameCityText = (key, vars) => text(key, vars);
  const root = () => document.getElementById('namecity-root');
  const esc = value => typeof escapeHtml === 'function' ? escapeHtml(String(value ?? '')) : String(value ?? '').replace(/[&<>"']/g, ch => ({ '&':'&amp;', '<':'&lt;', '>':'&gt;', '"':'&quot;', "'":'&#39;' }[ch]));
  const id = (prefix = 'nc') => `${prefix}-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  const catalog = game => catalogs[game?.language] || catalogs.tr;
  const upper = (value, game) => String(value || '').trim().toLocaleUpperCase(catalog(game).locale);
  const norm = (value, game) => upper(value, game).normalize('NFD').replace(/[\u0300-\u036f]/g, '');
  const startsWithLetter = (value, letter, game) => upper(value, game).startsWith(upper(letter, game));
  const localPlayerId = () => state.myId;
  const playerName = pid => {
    if (pid === state.myId) return state.myName || 'Sen';
    const peer = state.peers?.get(pid);
    return peer?.name || nc.game?.players?.find(p => p.id === pid)?.name || 'Oyuncu';
  };
  const players = game => Array.isArray(game?.players) ? game.players : [{ id: state.myId, name: state.myName || 'Sen' }];
  const randomLetter = game => {
    const letters = catalog(game).letters;
    return letters[Math.floor(Math.random() * letters.length)];
  };
  const emptyScores = game => Object.fromEntries(players(game).map(p => [p.id, 0]));
  const copyScores = scores => Object.fromEntries(Object.entries(scores || {}));

  function challengeEntries(game) {
    return Object.values(game?.challenges || {});
  }

  function makeChallenges(game, submissions) {
    const challenges = {};
    const duplicates = {};
    for (const category of game.categories) {
      const seen = new Map();
      for (const p of players(game)) {
        const answer = String(submissions?.[p.id]?.[category] || '').trim();
        if (!answer) continue;
        const key = norm(answer, game);
        if (seen.has(key)) {
          duplicates[`${p.id}:${category}`] = true;
          continue;
        }
        seen.set(key, p.id);
        const challengeId = `${game.round}:${category}:${p.id}`;
        challenges[challengeId] = { id: challengeId, category, ownerId: p.id, answer, votes: {}, resolved: false, accepted: false };
      }
    }
    return { challenges, duplicates };
  }

  function apply(event) {
    if (!event || typeof event !== 'object') return;
    if (event.type === 'namecity-start') {
      nc.game = event.game;
      nc.draft = {};
      openNameCityActivity(false);
    } else if (!nc.game) {
      return;
    } else if (event.type === 'namecity-submit' && event.round === nc.game.round) {
      nc.game.submissions = nc.game.submissions || {};
      nc.game.submissions[event.playerId] = event.answers || {};
    } else if (event.type === 'namecity-reveal' && event.round === nc.game.round) {
      nc.game.submissions = event.submissions || {};
      nc.game.challenges = event.challenges || {};
      nc.game.duplicates = event.duplicates || {};
      nc.game.votingDeadlineAt = event.votingDeadlineAt;
      nc.game.phase = 'review';
    } else if (event.type === 'namecity-vote' && event.round === nc.game.round) {
      const challenge = nc.game.challenges?.[event.challengeId];
      if (challenge && !challenge.resolved) challenge.votes[event.voterId] = Boolean(event.accept);
    } else if (event.type === 'namecity-resolve' && event.round === nc.game.round) {
      const challenge = nc.game.challenges?.[event.challengeId];
      if (challenge) { challenge.resolved = true; challenge.accepted = Boolean(event.accepted); }
    } else if (event.type === 'namecity-round-result' && event.round === nc.game.round) {
      nc.game.roundScores = event.roundScores || {};
      nc.game.scores = event.scores || nc.game.scores;
      nc.game.phase = 'result';
    } else if (event.type === 'namecity-next') {
      nc.game = event.game;
      nc.draft = {};
    } else if (event.type === 'namecity-finish') {
      nc.game.scores = event.scores || nc.game.scores;
      nc.game.phase = 'finished';
    }
    renderNameCity();
  }

  function emit(type, payload) {
    const event = { type, ...payload };
    apply(event);
    broadcast(event);
  }

  function gamePlayersForStart() {
    const list = [{ id: state.myId, name: state.myName || 'Sen' }];
    state.peers?.forEach((peer, peerId) => {
      if (peerId !== state.myId) list.push({ id: peerId, name: peer.name || `Oyuncu ${peerId.slice(0, 4)}` });
    });
    return list;
  }

  function startGame() {
    if (!state.isLobbyHost) return;
    const lobbyPlayers = gamePlayersForStart();
    if (lobbyPlayers.length < 2) {
      showToast(`${text('needPlayers')} · ${text('recommended')}`, 'info');
      updateSetupPlayerGate();
      return;
    }
    const language = document.getElementById('nc-language')?.value || 'tr';
    const selected = [...document.querySelectorAll('#namecity-root input[name="nc-category"]:checked')].map(input => input.value);
    const rounds = Math.max(1, Math.min(10, Number(document.getElementById('nc-rounds')?.value) || 3));
    const seconds = Math.max(30, Math.min(180, Number(document.getElementById('nc-seconds')?.value) || 90));
    const fallback = catalogs[language].categories.slice(0, 4).map(item => item[0]);
    const game = {
      id: id('namecity-game'), hostId: state.myId, language, rounds, seconds,
      categories: selected.length ? selected : fallback, round: 1,
      letter: randomLetter({ language }), phase: 'writing',
      deadlineAt: Date.now() + seconds * 1000, submissions: {}, challenges: {}, duplicates: {},
      scores: {}, roundScores: {}, players: lobbyPlayers
    };
    game.scores = emptyScores(game);
    emit('namecity-start', { game });
  }

  function submitAnswers() {
    if (!nc.game || nc.game.phase !== 'writing') return;
    const answers = {};
    for (const category of nc.game.categories) answers[category] = nc.draft[category] || '';
    emit('namecity-submit', { round: nc.game.round, playerId: state.myId, answers });
    const button = document.getElementById('nc-submit');
    if (button) { button.disabled = true; button.textContent = 'Cevapların kilitlendi'; }
  }

  function revealRound() {
    if (!nc.game || nc.game.phase !== 'writing' || nc.game.hostId !== state.myId) return;
    const submissions = { ...(nc.game.submissions || {}) };
    for (const p of players(nc.game)) submissions[p.id] = submissions[p.id] || {};
    const built = makeChallenges(nc.game, submissions);
    emit('namecity-reveal', { round: nc.game.round, submissions, challenges: built.challenges, duplicates: built.duplicates, votingDeadlineAt: Date.now() + 30000 });
    if (!Object.keys(built.challenges).length) finishRound();
  }

  function allPlayersVoted(challenge) {
    return players(nc.game).every(p => Object.prototype.hasOwnProperty.call(challenge.votes || {}, p.id));
  }

  function resolveChallenge(challenge) {
    if (!nc.game || challenge.resolved || nc.game.hostId !== state.myId) return;
    const values = Object.values(challenge.votes || {});
    const yes = values.filter(Boolean).length;
    const no = values.length - yes;
    emit('namecity-resolve', { round: nc.game.round, challengeId: challenge.id, accepted: yes > no });
  }

  function calculateRoundScores() {
    const result = emptyScores(nc.game);
    for (const challenge of challengeEntries(nc.game)) {
      if (challenge.resolved && challenge.accepted && startsWithLetter(challenge.answer, nc.game.letter, nc.game)) result[challenge.ownerId] = (result[challenge.ownerId] || 0) + 1;
    }
    return result;
  }

  function finishRound() {
    if (!nc.game || nc.game.hostId !== state.myId || nc.game.phase === 'result' || nc.game.phase === 'finished') return;
    const roundScores = calculateRoundScores();
    const scores = copyScores(nc.game.scores);
    for (const [pid, points] of Object.entries(roundScores)) scores[pid] = (scores[pid] || 0) + points;
    emit('namecity-round-result', { round: nc.game.round, roundScores, scores });
  }

  function nextRound() {
    if (!nc.game || nc.game.hostId !== state.myId || nc.game.phase !== 'result') return;
    if (nc.game.round >= nc.game.rounds) {
      emit('namecity-finish', { scores: nc.game.scores });
      return;
    }
    const next = { ...nc.game, round: nc.game.round + 1, letter: randomLetter(nc.game), phase: 'writing', deadlineAt: Date.now() + nc.game.seconds * 1000, submissions: {}, challenges: {}, duplicates: {}, roundScores: {} };
    emit('namecity-next', { game: next });
  }

  function tick() {
    if (!nc.game) {
      updateSetupPlayerGate();
      return;
    }
    if (nc.game.phase === 'writing') {
      const submitted = players(nc.game).every(p => nc.game.submissions?.[p.id]);
      if (nc.game.hostId === state.myId && (submitted || Date.now() >= nc.game.deadlineAt)) revealRound();
      updateTimer();
    } else if (nc.game.phase === 'review' && nc.game.hostId === state.myId) {
      const timedOut = Date.now() >= nc.game.votingDeadlineAt;
      challengeEntries(nc.game).forEach(challenge => { if (!challenge.resolved && (timedOut || allPlayersVoted(challenge))) resolveChallenge(challenge); });
      if (challengeEntries(nc.game).length && challengeEntries(nc.game).every(challenge => challenge.resolved)) finishRound();
      updateTimer();
    }
  }

  function updateTimer() {
    const element = document.getElementById('nc-timer-value');
    if (!element || !nc.game) return;
    const deadline = nc.game.phase === 'review' ? nc.game.votingDeadlineAt : nc.game.deadlineAt;
    const left = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
    element.textContent = `${left}s`;
  }

  function updateSetupPlayerGate() {
    if (nc.game) return;
    const count = gamePlayersForStart().length;
    const countEl = document.getElementById('nc-player-count');
    const button = document.getElementById('nc-start');
    if (countEl) countEl.textContent = String(count);
    if (!button) return;
    const canStart = state.isLobbyHost && count >= 2;
    button.disabled = !canStart;
    button.textContent = !state.isLobbyHost
      ? text('waiting')
      : count < 2 ? text('needPlayers') : text('start');
  }

  function bindCloseButton() {
    document.getElementById('nc-close-top')?.addEventListener('click', closeNameCity);
  }

  function renderHeader(game) {
    return `<header class="namecity-header"><button id="nc-close-top" class="namecity-exit" type="button">Odadan çık</button><div><span class="namecity-kicker">SKYBUDDI · ${esc(catalog(game).name.toUpperCase())}</span><h2>İsim-Şehir</h2><p>Harf aynı, cevaplar farklı. Geçerli olup olmadığına oda karar verir.</p></div><div class="namecity-players">${players(game).map(p => `<span class="namecity-player-pill">${esc(p.name)}</span>`).join('')}</div></header>`;
  }

  function renderSetup() {
    const language = languageKey();
    const current = catalogs[language] ? language : 'en';
    const categories = catalogs[current].categories;
    root().innerHTML = `<div class="namecity-shell"><header class="namecity-header"><button id="nc-close-top" class="namecity-exit" type="button">Odadan çık</button><div><span class="namecity-kicker">OYLA · KELİME OYUNU</span><h2>İsim-Şehir</h2><p>Bir kelimeyi kabul etmek veya reddetmek odadaki oyuncuların oyuyla belirlenir.</p></div><span class="namecity-chip">${state.isLobbyHost ? 'Kurucu sensin' : 'Kurucu bekleniyor'}</span></header><section class="namecity-panel"><div class="namecity-form-grid"><label class="namecity-field">Dil<select id="nc-language">${Object.entries(catalogs).map(([key, value]) => `<option value="${key}" ${key === current ? 'selected' : ''}>${esc(value.name)}</option>`).join('')}</select></label><label class="namecity-field">Tur sayısı<select id="nc-rounds"><option value="1">1 tur</option><option value="3" selected>3 tur</option><option value="5">5 tur</option><option value="10">10 tur</option></select></label><label class="namecity-field">Cevap süresi<select id="nc-seconds"><option value="45">45 saniye</option><option value="90" selected>90 saniye</option><option value="120">120 saniye</option></select></label></div><div class="namecity-category-grid">${categories.map(([key, label], index) => `<label class="namecity-category"><input type="checkbox" name="nc-category" value="${key}" ${index < 4 ? 'checked' : ''}> ${esc(label)}</label>`).join('')}</div><p class="namecity-player-rule">Oyuncular: <strong id="nc-player-count">1</strong> · Minimum 2 · Önerilen 3+</p><button id="nc-start" class="namecity-primary">Oyunu başlat</button><p class="namecity-muted">Her turda aynı harfle cevap verilir. Boş, tekrar veya yanlış harfli cevap puanlanmaz.</p></section></div>`;
    document.getElementById('nc-start')?.addEventListener('click', startGame);
    bindCloseButton();
    updateSetupPlayerGate();
  }

  function renderWriting(game) {
    const labels = Object.fromEntries(catalog(game).categories);
    root().innerHTML = `<div class="namecity-shell">${renderHeader(game)}<section class="namecity-panel"><div class="namecity-roundbar"><div><span class="namecity-kicker">TUR ${game.round} / ${game.rounds}</span><div class="namecity-timer">Kalan süre: <strong id="nc-timer-value">--</strong></div></div><div class="namecity-letter">${esc(game.letter)}</div></div><div class="namecity-answer-grid">${game.categories.map(category => `<label>${esc(labels[category] || category)}<input data-nc-category="${category}" maxlength="40" autocomplete="off" value="${esc(nc.draft[category] || '')}" placeholder="${esc(game.letter)} ile başlayan cevap"></label>`).join('')}</div><div style="display:flex;align-items:center;justify-content:space-between;gap:12px;margin-top:18px"><span class="namecity-muted">Cevaplarını kilitledikten sonra diğer oyuncuların gönderimleri beklenir.</span><button id="nc-submit" class="namecity-primary">Cevapları kilitle</button></div></section></div>`;
    root().querySelectorAll('[data-nc-category]').forEach(input => input.addEventListener('input', event => { nc.draft[event.target.dataset.ncCategory] = event.target.value; }));
    document.getElementById('nc-submit')?.addEventListener('click', submitAnswers);
    bindCloseButton();
    updateTimer();
  }

  function renderReview(game) {
    const labels = Object.fromEntries(catalog(game).categories);
    const rows = challengeEntries(game).map(challenge => {
      const values = Object.values(challenge.votes || {});
      const yes = values.filter(Boolean).length;
      const no = values.length - yes;
      const ownVote = challenge.votes?.[state.myId];
      return `<div class="namecity-review-row"><div><div class="namecity-review-answer">${esc(challenge.answer)}</div><div class="namecity-review-meta">${esc(labels[challenge.category] || challenge.category)} · ${esc(playerName(challenge.ownerId))}</div></div><div class="namecity-review-meta">Kabul: ${yes} · Ret: ${no} ${challenge.accepted ? '· Geçti' : challenge.resolved ? '· Reddedildi' : ''}</div><div class="namecity-vote-actions"><button class="accept ${ownVote === true ? 'selected' : ''}" data-nc-vote="yes" data-nc-challenge="${esc(challenge.id)}" ${challenge.resolved ? 'disabled' : ''}>Kabul</button><button class="reject ${ownVote === false ? 'selected' : ''}" data-nc-vote="no" data-nc-challenge="${esc(challenge.id)}" ${challenge.resolved ? 'disabled' : ''}>Ret</button></div></div>`;
    }).join('');
    const duplicates = Object.keys(game.duplicates || {}).length;
    root().innerHTML = `<div class="namecity-shell">${renderHeader(game)}<section class="namecity-panel"><div class="namecity-roundbar"><div><span class="namecity-kicker">CEVAPLARI DEĞERLENDİR</span><h3 style="margin:5px 0">Her cevap için oy ver</h3><span class="namecity-muted">Oylama bitişi: <strong id="nc-timer-value">--</strong> · Eşitlikte cevap reddedilir.</span></div><div class="namecity-letter">${esc(game.letter)}</div></div>${duplicates ? `<p class="namecity-muted">${duplicates} tekrar cevap otomatik olarak puan dışı bırakıldı.</p>` : ''}<div class="namecity-review-list">${rows || '<p class="namecity-muted">Oylanacak dolu cevap yok.</p>'}</div></section></div>`;
    root().querySelectorAll('[data-nc-vote]').forEach(button => button.addEventListener('click', () => emit('namecity-vote', { round: game.round, challengeId: button.dataset.ncChallenge, voterId: state.myId, accept: button.dataset.ncVote === 'yes' })));
    bindCloseButton();
    updateTimer();
  }

  function renderResult(game, finished = false) {
    const scoreRows = [...players(game)].sort((a, b) => (game.scores[b.id] || 0) - (game.scores[a.id] || 0)).map((p, index) => `<tr><td>${index + 1}. ${esc(p.name)}</td><td>+${game.roundScores?.[p.id] || 0}</td><td>${game.scores?.[p.id] || 0}</td></tr>`).join('');
    root().innerHTML = `<div class="namecity-shell">${renderHeader(game)}<section class="namecity-panel"><span class="namecity-kicker">${finished ? 'OYUN BİTTİ' : `TUR ${game.round} SONUCU`}</span><h3>${finished ? 'Kazanan belli oldu' : 'Bu turun puanları'}</h3><table class="namecity-score-table"><thead><tr><th>Oyuncu</th><th>Tur</th><th>Toplam</th></tr></thead><tbody>${scoreRows}</tbody></table><div style="display:flex;gap:10px;justify-content:flex-end;margin-top:18px"><button id="nc-close" class="namecity-secondary">Odadan çık</button>${!finished && game.hostId === state.myId ? `<button id="nc-next" class="namecity-primary">${game.round >= game.rounds ? 'Sonuçları göster' : 'Sonraki tur'}</button>` : ''}</div></section></div>`;
    document.getElementById('nc-next')?.addEventListener('click', nextRound);
    document.getElementById('nc-close')?.addEventListener('click', closeNameCity);
    bindCloseButton();
  }

  function localizeNameCityDom() {
    const container = root();
    if (!container) return;
    const exact = new Map([
      ['İsim-Şehir', text('title')], ['Odadan çık', text('exit')], ['OYLA · KELİME OYUNU', text('setupKicker')],
      ['Bir kelimeyi kabul etmek veya reddetmek odadaki oyuncuların oyuyla belirlenir.', text('intro')],
      ['Kurucu sensin', text('host')], ['Kurucu bekleniyor', text('waiting')], ['Dil', text('language')], ['Tur sayısı', text('rounds')], ['Cevap süresi', text('duration')],
      ['Oyunu başlat', text('start')], ['En az 2 oyuncu gerekli', text('needPlayers')], ['Her turda aynı harfle cevap verilir. Boş, tekrar veya yanlış harfli cevap puanlanmaz.', text('rule')],
      ['Harf aynı, cevaplar farklı. Geçerli olup olmadığına oda karar verir.', text('intro')], ['Cevaplarını süre bitmeden kilitle.', text('lockHelp')], ['Cevapları kilitle', text('lock')], ['Cevaplar kilitlendi', text('locked')],
      ['CEVAPLARI DEĞERLENDİR', text('reviewKicker')], ['Her cevap için oy ver', text('reviewTitle')], ['Oylanacak dolu cevap yok.', text('noAnswers')], ['Kabul', text('accept')], ['Ret', text('reject')],
      ['OYUN BİTTİ', text('gameOver')], ['Kazanan belli oldu', text('winner')], ['Tur', text('roundLabel')], ['Toplam', text('totalLabel')], ['Sonraki tur', text('next')], ['Sonuçları göster', text('showResults')],
      ['Odadan çık', text('exit')], ['Oylamayla kabul', text('accepted')], ['Oylamayla reddedildi', text('rejected')]
    ]);
    const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT);
    const nodes = [];
    while (walker.nextNode()) nodes.push(walker.currentNode);
    nodes.forEach(node => {
      let value = node.nodeValue;
      if (!value.trim()) return;
      const trimmed = value.trim();
      if (exact.has(trimmed)) {
        node.nodeValue = value.replace(trimmed, exact.get(trimmed));
        return;
      }
      value = value.replace(/^TUR (\d+) \/ (\d+)$/, (_, round, total) => text('round', { round, total }));
      value = value.replace(/^Kalan süre:\s*/, `${text('timeLeft')} `);
      value = value.replace(/^(\d+) saniye$/, (_, seconds) => unitText('second', seconds));
      value = value.replace(/^(\d+) tur$/, (_, rounds) => unitText('round', rounds));
      value = value.replace(/^(\d+) tekrar cevap otomatik olarak puan dışı bırakıldı\.$/, (_, count) => text('duplicate', { count }));
      value = value.replace(/^Oylama bitişi: (\d+)s · Eşitlikte cevap reddedilir\.$/, (_, seconds) => text('reviewDeadline', { seconds }));
      value = value.replace(/^Kabul:\s*/, `${text('accept')}: `).replace(/^Ret:\s*/, `${text('reject')}: `);
      if (value !== node.nodeValue) node.nodeValue = value;
    });
    const playerRule = container.querySelector('.namecity-player-rule');
    const playerCount = container.querySelector('#nc-player-count');
    if (playerRule && playerCount) {
      playerRule.innerHTML = `${esc(text('players'))}: <strong id="nc-player-count">${esc(playerCount.textContent)}</strong> · ${esc(text('minimum'))} · ${esc(text('recommended'))}`;
    }
  }

  function renderNameCity() {
    if (!root()) return;
    if (!nc.game) renderSetup();
    else if (nc.game.phase === 'writing') renderWriting(nc.game);
    else if (nc.game.phase === 'review') renderReview(nc.game);
    else renderResult(nc.game, nc.game.phase === 'finished');
    localizeNameCityDom();
  }

  function openNameCityActivity(shouldBroadcast = true) {
    closeAllCards(false, 'namecity-card');
    document.getElementById('activities-modal')?.classList.add('hidden');
    openCardFocused('namecity-card');
    renderNameCity();
    if (shouldBroadcast) broadcast({ type: 'activity_change', activity: 'namecity' });
  }

  function closeNameCity() {
    closeAllCards(true);
    broadcast({ type: 'activity_change', activity: 'none' });
    nc.game = null;
    nc.draft = {};
  }

  window.nameCityHandleMessage = message => apply(message);
  window.openNameCityActivity = openNameCityActivity;
  window.refreshNameCityLocale = () => {
    document.querySelectorAll('[data-namecity-label]').forEach(element => {
      element.textContent = text(element.dataset.namecityLabel);
    });
    if (state.selectedLobbyActivity === 'namecity') {
      const lobbyTitle = document.getElementById('act-lobby-title');
      if (lobbyTitle) lobbyTitle.textContent = text('lobbies');
    }
    if (document.getElementById('namecity-card') && !document.getElementById('namecity-card').classList.contains('hidden')) renderNameCity();
  };

  function initNameCity() {
    document.getElementById('act-namecity')?.addEventListener('click', () => openNameCityActivity(true));
    setInterval(tick, 250);
    renderNameCity();
  }
  document.addEventListener('DOMContentLoaded', initNameCity);
})();
