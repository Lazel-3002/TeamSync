const { app, BrowserWindow, ipcMain, desktopCapturer, globalShortcut, Menu, Notification, powerMonitor, powerSaveBlocker, screen, shell, Tray, nativeImage, safeStorage } = require('electron');
// Görünen ad SkyBuddi; bu iç ad BİLEREK eski kalıyor: userData klasörü
// (hesap, anahtarlar, mesaj geçmişi) bundan türüyor. Değişirse herkes sıfırlanır.
app.name = 'TeamSync';
// Donanım hızlandırma tercihi ayarlardan değiştirilebilir (settings.json).
// Varsayılan: AÇIK — backdrop-filter (buzlu cam) yalnızca GPU açıkken çalışır.
// Sadece ayar açıkça false ise kapatılır. Değişiklik yeniden başlatınca etkin olur.
const _diagSettingsPath = require('path').join(app.getPath('userData'), 'settings.json');
let _diagHwAccelEffective = true; // varsayılan açık
try {
  const _fs = require('fs');
  if (_fs.existsSync(_diagSettingsPath)) {
    const _s = JSON.parse(_fs.readFileSync(_diagSettingsPath, 'utf8'));
    if (_s && _s.hardwareAcceleration === false) {
      app.disableHardwareAcceleration();
      _diagHwAccelEffective = false;
    }
  }
} catch (e) { /* ayar okunamazsa varsayılan: donanım hızlandırma açık */ }
// --- ARKA PLAN KISITLAMALARINI KAPAT (alt+tab'da ses bozulmasının kök nedeni) ---
// Chromium bir pencere arka plana düşünce/örtülünce sırasıyla: zamanlayıcıları
// 1 sn'ye kadar kısar (background timer throttling), 5 dk sonra "intensive wake
// up throttling" ile dakikada 1'e indirir, rAF'i tamamen durdurur, renderer
// sürecinin işletim sistemi önceliğini düşürür (renderer backgrounding) ve
// "native window occlusion" hesabıyla çizim hattını kapatır. Sesli sohbette bu,
// gürültü kapısının donmasına ve ses analiz/onarım döngülerinin durmasına yol
// açar. webPreferences.backgroundThrottling:false tek başına YETMEZ; occlusion
// ve renderer-backgrounding ayrı anahtarlarla kapatılmalıdır.
//
// DİKKAT: 'disable-features' TEK bir anahtardır. appendSwitch ikinci kez
// çağrılırsa öncekini sessizce EZER — bu yüzden tüm değerler tek bir virgülle
// ayrılmış listede toplanmak zorunda.
app.commandLine.appendSwitch('disable-features', [
  'WebRtcHideLocalIpsWithMdns',
  'CalculateNativeWinOcclusion',
  'IntensiveWakeUpThrottling',
  'HighEfficiencyModeAvailable'
].join(','));
app.commandLine.appendSwitch('disable-background-timer-throttling');
app.commandLine.appendSwitch('disable-renderer-backgrounding');
app.commandLine.appendSwitch('disable-backgrounding-occluded-windows');
app.commandLine.appendSwitch('allow-loopback-in-peer-connection');

// KALDIRILDI: appendSwitch('disable-async-dns')
// Bu anahtar Chromium'un dahili asenkron çözücüsünü kapatıp TÜM ad çözümlemeyi
// işletim sistemine (getaddrinfo) yıkıyordu. Cloudflare WARP açıkken sistem
// resolver'ı WARP'ın 127.0.2.2 / 127.0.2.3 üzerindeki yerel DNS proxy'sidir;
// o proxy tıkandığında her çözümleme -105 (ERR_NAME_NOT_RESOLVED) veriyor ve
// TURN ana bilgisayar adları hiç çözülemediği için bağlantı tamamen düşüyordu.
// Yerine aşağıdaki applyDnsSettings() gelir: Chromium'un kendi çözücüsü +
// kullanıcının Ayarlar'dan seçtiği DoH sağlayıcısı. WebRTC'nin STUN/TURN ad
// çözümlemesi de (P2PSocketManager::DnsRequest) aynı resolver'dan geçtiği için
// bu ayar TURN'ü de kapsar.

// TEŞHİS: renderer içinde çalışır (executeJavaScript ile enjekte edilir).
// GERÇEKTE yüklenen stylesheet'leri, .dl-btn'in tüm eşleşen kurallarını ve
// canlı bir .dl-btn probe'unun HESAPLANMIŞ stilini toplar. Kapanış (closure)
// yok — tamamen kendine yeten, tarayıcı global'lerini kullanan bir fonksiyon.
async function _diagRendererProbe() {
  const out = {
    href: location.href, userAgent: navigator.userAgent, dpr: window.devicePixelRatio,
    bodyClass: document.body ? document.body.className : '',
    sheets: [], styleLinkHref: '', matchedRules: [], computed: null,
    fetchedCss: null, fetchError: null,
  };
  try { out.sheets = Array.from(document.styleSheets).map(s => s.href || '(inline)'); } catch (e) {}
  try {
    const link = document.querySelector('link[rel="stylesheet"][href*="style.css"]');
    out.styleLinkHref = link ? link.href : '(bulunamadı)';
  } catch (e) {}
  try {
    for (const sheet of Array.from(document.styleSheets)) {
      let rules; try { rules = sheet.cssRules; } catch (e) { continue; }
      if (!rules) continue;
      for (const rule of Array.from(rules)) {
        if (rule.selectorText && rule.selectorText.includes('dl-btn')) {
          out.matchedRules.push({ source: (sheet.href || 'inline').split('/').pop(), text: rule.cssText.slice(0, 300) });
        }
      }
    }
  } catch (e) {}
  try {
    const wrap = document.createElement('div');
    wrap.className = 'img-wrap';
    wrap.style.cssText = 'position:fixed;left:-9999px;top:0;';
    wrap.innerHTML = '<img class="chat-img"><a class="dl-btn"></a>';
    document.body.appendChild(wrap);
    const cs = getComputedStyle(wrap.querySelector('.dl-btn'));
    out.computed = {
      borderRadius: cs.borderRadius, backgroundColor: cs.backgroundColor,
      backgroundImage: cs.backgroundImage,
      backdropFilter: cs.backdropFilter || cs.webkitBackdropFilter || 'none',
      boxShadow: cs.boxShadow, width: cs.width, height: cs.height, border: cs.border,
    };
    document.body.removeChild(wrap);
  } catch (e) { out.computed = { hata: String(e) }; }
  try {
    const link = document.querySelector('link[rel="stylesheet"][href*="style.css"]');
    if (link) out.fetchedCss = await (await fetch(link.href)).text();
  } catch (e) { out.fetchError = String(e); }
  return out;
}
const path = require('path');
const dgram = require('dgram');
const os = require('os');
const { spawn, spawnSync } = require('child_process');
let cloudflaredProcess = null;

const fs = require('fs');
const baseUserData = app.getPath('userData');
const lockFile = path.join(baseUserData, 'teamsync.lock');
let isSecondInstance = false;
// teamsync://invite/... bağlantıları (sunucu davetleri) — electron/deep-link.js
const deepLink = require('./electron/deep-link');
let pendingDeepLink = deepLink.linkFromArgv(process.argv);

// Load .env variables. Bu blok process.env'i modül yüklenirken (pencere/preload
// oluşturulmadan ÖNCE) doldurur; renderer/preload süreçleri bu değerleri kalıtır.
const envPath = path.join(__dirname, '.env');
if (fs.existsSync(envPath)) {
  const envFile = fs.readFileSync(envPath, 'utf8');
  envFile.split('\n').forEach(line => {
    const [key, ...rest] = line.split('=');
    const val = rest.join('=');
    if (key && val) process.env[key.trim()] = val.trim();
  });
}

// Gömülü Supabase yapılandırması (fallback). KURULU sürümde pakete .env
// KONMADIĞI için (electron-builder files: "!.env") .env okuması boş kalır ve
// Supabase istemcisi kurulamazdı → "Sunucu yapılandırması eksik" hatası. Anon
// key public bir anahtardır (JWT role=anon), istemcilere dağıtılmak üzere
// tasarlanmıştır ve veritabanını RLS korur; URL zaten CSP'de açıkça yazılıdır.
// .env varsa (dev) onun değerleri bunları EZER — yukarıdaki blok önce çalışır.
const SUPABASE_DEFAULTS = {
  SUPABASE_URL: 'https://zperyrjpfumtblossyod.supabase.co',
  SUPABASE_ANON_KEY: 'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6InpwZXJ5cmpwZnVtdGJsb3NzeW9kIiwicm9sZSI6ImFub24iLCJpYXQiOjE3ODM5NjU5ODAsImV4cCI6MjA5OTU0MTk4MH0.BwA7IabSS3qySc0EF3XI__a4J8RlBSa5cLf1HhT4Bc4',
};
for (const [k, v] of Object.entries(SUPABASE_DEFAULTS)) {
  if (!process.env[k]) process.env[k] = v;
}

function isPidRunning(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return e.code === 'EPERM';
  }
}

try {
  if (!fs.existsSync(baseUserData)) {
    fs.mkdirSync(baseUserData, { recursive: true });
  }

  if (fs.existsSync(lockFile)) {
    try {
      const lockContent = fs.readFileSync(lockFile, 'utf8').trim();
      const existingPid = parseInt(lockContent, 10);
      if (existingPid && isPidRunning(existingPid)) {
        isSecondInstance = true;
      }
    } catch (e) {
      isSecondInstance = true;
    }
  }

  if (!isSecondInstance) {
    fs.writeFileSync(lockFile, process.pid.toString(), 'utf8');
    global.myAppLock = fs.openSync(lockFile, 'r+');
  } else {
    app.setPath('userData', `${baseUserData}-${process.pid}`);
  }
} catch (e) {
  isSecondInstance = true;
  app.setPath('userData', `${baseUserData}-${process.pid}`);
}

let mainWindow = null;
let discoverySocket = null;
let discoveryInterval = null;
let myPeerId = null;
let currentRoom = '';
let currentName = '';
let remoteControlActive = false;
let remoteControlOwner = 'host';
let remoteParticipantPoint = null;
let hostPassivePoint = null;
let remoteInjectionUntil = 0;
let remoteMoveGuard = null;
let currentScreenShareSourceId = null;
let sharedDisplayBounds = null;
let robot = null;
let uIOhook = null;
let inputHookStarted = false;
let cursorOverlayWindow = null;

let tray = null;
let trayMenuWindow = null;
let isQuitting = false;
let notificationWindow = null;

const DISCOVERY_PORT = 41234;

// ===================== SESLİ OTURUM GÜÇ YÖNETİMİ =====================
// Sorun: kullanıcı alt+tab yapıp başka pencereye geçtiğinde önce GELEN, bir
// süre sonra GİDEN ses bozuluyordu. Sebep katmanlı:
//   1) Chromium arka plan kısıtlamaları  -> yukarıdaki commandLine anahtarları
//   2) Windows güç tasarrufu / uygulama askıya alma -> powerSaveBlocker
//   3) Windows 11 EcoQoS: ön planda olmayan sürecin CPU'su verimlilik
//      çekirdeklerine düşürülür, ses işleme gecikmesi patlar -> süreç önceliği
// Burası (2) ve (3)'ü ele alır. Sadece gerçekten sesli oturumdayken açılır ki
// boştayken pil/CPU tüketimi artmasın.
let voiceSessionActive = false;
let voicePowerBlockerId = null;
let voicePriorityPids = [];

function raiseProcessPriorities(raise) {
  const os = require('os');
  const target = raise ? os.constants.priority.PRIORITY_ABOVE_NORMAL : os.constants.priority.PRIORITY_NORMAL;
  if (raise) {
    voicePriorityPids = [];
    let metrics = [];
    try { metrics = app.getAppMetrics(); } catch (e) { metrics = []; }
    for (const p of metrics) {
      // Sadece ses zincirindeki süreçler: ana süreç, renderer'lar ve ses servisi.
      // GPU/ağ süreçlerini yükseltmek gereksiz, sistemi haksız yere zorlar.
      if (!/^(Browser|Tab|Utility)$/.test(p.type)) continue;
      if (p.type === 'Utility' && !/audio/i.test(p.name || '')) continue;
      try { os.setPriority(p.pid, target); voicePriorityPids.push(p.pid); } catch (e) { /* yetki yoksa yoksay */ }
    }
  } else {
    for (const pid of voicePriorityPids) {
      try { os.setPriority(pid, target); } catch (e) {}
    }
    voicePriorityPids = [];
  }
}

function setVoiceSessionActive(active) {
  active = Boolean(active);
  if (active === voiceSessionActive) return;
  voiceSessionActive = active;
  if (active) {
    try {
      // 'prevent-app-suspension': ekran kapanabilir ama uygulama askıya
      // alınmaz/CPU'su kısılmaz. 'prevent-display-sleep' istemiyoruz —
      // sesli sohbet ekranı açık tutmayı gerektirmez.
      if (voicePowerBlockerId === null || !powerSaveBlocker.isStarted(voicePowerBlockerId)) {
        voicePowerBlockerId = powerSaveBlocker.start('prevent-app-suspension');
      }
    } catch (e) { console.warn('powerSaveBlocker başlatılamadı:', e.message); }
    raiseProcessPriorities(true);
    console.log('🔊 Sesli oturum aktif: güç tasarrufu engellendi, süreç önceliği yükseltildi');
  } else {
    try {
      if (voicePowerBlockerId !== null && powerSaveBlocker.isStarted(voicePowerBlockerId)) {
        powerSaveBlocker.stop(voicePowerBlockerId);
      }
    } catch (e) {}
    voicePowerBlockerId = null;
    raiseProcessPriorities(false);
    console.log('🔇 Sesli oturum bitti: güç tasarrufu engeli kaldırıldı');
  }
}

try {
  robot = require('@jitsi/robotjs');
  console.log('✅ robotjs yüklendi - uzaktan kontrol aktif');
} catch (e) {
  console.warn('⚠️ robotjs yüklenemedi. Uzaktan kontrol çalışmaz:', e.message);
  console.warn('   Kurulum: Windows için Visual Studio Build Tools gerekebilir.');
}

try {
  ({ uIOhook } = require('uiohook-napi'));
  console.log('✅ Global fare dinleyicisi yüklendi - tıklayarak kontrol devri aktif');
} catch (e) {
  console.warn('⚠️ Global fare dinleyicisi yüklenemedi; paylaşan kişi tıklayarak kontrolü geri alamaz:', e.message);
}

function getControlBounds() {
  return sharedDisplayBounds || screen.getPrimaryDisplay().bounds;
}

function normalizePrimaryPoint(point = screen.getCursorScreenPoint()) {
  const bounds = getControlBounds();
  return {
    x: Math.max(0, Math.min(1, (point.x - bounds.x) / bounds.width)),
    y: Math.max(0, Math.min(1, (point.y - bounds.y) / bounds.height))
  };
}

function validNormalizedPoint(point) {
  return point && Number.isFinite(point.x) && Number.isFinite(point.y)
    ? { x: Math.max(0, Math.min(1, point.x)), y: Math.max(0, Math.min(1, point.y)) }
    : null;
}

function createCursorOverlay() {
  if (cursorOverlayWindow && !cursorOverlayWindow.isDestroyed()) return cursorOverlayWindow;
  const bounds = getControlBounds();
  cursorOverlayWindow = new BrowserWindow({
    ...bounds,
    show: false,
    frame: false,
    transparent: true,
    backgroundColor: '#00000000',
    alwaysOnTop: true,
    skipTaskbar: true,
    focusable: false,
    movable: false,
    resizable: false,
    hasShadow: false,
    enableLargerThanScreen: true,
    webPreferences: {
      preload: path.join(__dirname, 'electron', 'preload-cursor-overlay.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: false,
      backgroundThrottling: false
    }
  });
  cursorOverlayWindow.setIgnoreMouseEvents(true);
  cursorOverlayWindow.setAlwaysOnTop(true, 'screen-saver');
  cursorOverlayWindow.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true });
  // Windows'ta katmanı ekran kaydından çıkarır. Kontrol eden kendi düşük gecikmeli
  // imleçlerini yerel olarak çizer; paylaşan ise bu masaüstü katmanını görür.
  cursorOverlayWindow.setContentProtection(true);
  cursorOverlayWindow.loadFile(path.join(__dirname, 'electron', 'cursor-overlay.html'));
  cursorOverlayWindow.on('closed', () => { cursorOverlayWindow = null; });
  return cursorOverlayWindow;
}

function safeCursorAvatar(value) {
  if (typeof value !== 'string' || value.length > 2_000_000) return '';
  return /^(https?:\/\/|data:image\/)/i.test(value) ? value : '';
}

function cursorProfile(label, avatar) {
  const normalizedLabel = String(label || '').trim();
  if (!normalizedLabel) return null;
  return {
    avatar: safeCursorAvatar(avatar),
    initial: normalizedLabel.charAt(0).toLocaleUpperCase('tr-TR')
  };
}

function renderVirtualCursor(point, options = {}) {
  const normalized = validNormalizedPoint(point);
  const overlay = createCursorOverlay();
  if (!normalized) {
    if (!overlay.isDestroyed()) overlay.webContents.send('cursor-overlay-update', { visible: false });
    return;
  }
  const bounds = getControlBounds();
  if (overlay.getBounds().x !== bounds.x || overlay.getBounds().y !== bounds.y ||
      overlay.getBounds().width !== bounds.width || overlay.getBounds().height !== bounds.height) {
    overlay.setBounds(bounds);
  }
  const update = {
    visible: true,
    x: Math.round(normalized.x * bounds.width),
    y: Math.round(normalized.y * bounds.height),
    label: options.label || '',
    profile: cursorProfile(options.profileLabel, options.avatar),
    activeProfile: null
  };
  const activePoint = options.activeProfile && validNormalizedPoint(options.activeProfile.point);
  if (activePoint) {
    update.activeProfile = {
      x: Math.round(activePoint.x * bounds.width),
      y: Math.round(activePoint.y * bounds.height),
      ...cursorProfile(options.activeProfile.label, options.activeProfile.avatar)
    };
  }
  const show = () => {
    if (!overlay || overlay.isDestroyed()) return;
    overlay.webContents.send('cursor-overlay-update', update);
    overlay.showInactive();
  };
  if (overlay.webContents.isLoadingMainFrame()) overlay.webContents.once('did-finish-load', show);
  else show();
}

function hideVirtualCursor() {
  if (!cursorOverlayWindow || cursorOverlayWindow.isDestroyed()) return;
  cursorOverlayWindow.webContents.send('cursor-overlay-update', { visible: false });
  cursorOverlayWindow.hide();
}

function renderCursorForOwner() {
  if (!remoteControlActive) return hideVirtualCursor();
  if (remoteControlOwner === 'remote') {
    renderVirtualCursor(hostPassivePoint, { label: 'Paylaşan', activeProfile: remoteParticipantPoint });
  } else {
    renderVirtualCursor(remoteParticipantPoint && remoteParticipantPoint.point, {
      label: remoteParticipantPoint && remoteParticipantPoint.label,
      profileLabel: remoteParticipantPoint && remoteParticipantPoint.label,
      avatar: remoteParticipantPoint && remoteParticipantPoint.avatar
    });
  }
}

// Kontrol edenin bastığı ama bırakmadığı tuş/fare düğmeleri. Kontrol ev
// sahibine geçince (yerel tıklama, Ctrl+X acil durdurma, bağlantı kopması)
// kontrol edenin son "up" olayı düşürülür; bırakılmazsa işletim sisteminde
// Shift ya da sol tık basılı kalır.
const remoteHeldKeys = new Set();
const remoteHeldButtons = new Set();
function releaseRemoteHeldInput() {
  if (!robot) { remoteHeldKeys.clear(); remoteHeldButtons.clear(); return; }
  remoteHeldKeys.forEach(key => { try { robot.keyToggle(key, 'up'); } catch (e) {} });
  remoteHeldButtons.forEach(btn => { try { robot.mouseToggle('up', btn); } catch (e) {} });
  remoteHeldKeys.clear();
  remoteHeldButtons.clear();
}

function handleLocalMouseDown() {
  if (!remoteControlActive || remoteControlOwner !== 'remote') return;
  if (Date.now() <= remoteInjectionUntil) return;
  releaseRemoteHeldInput();
  remoteControlOwner = 'host';
  hostPassivePoint = normalizePrimaryPoint();
  renderCursorForOwner();
  if (mainWindow && !mainWindow.isDestroyed()) {
    mainWindow.webContents.send('local-control-takeover', { owner: 'host', hostPoint: hostPassivePoint });
  }
}

function handleLocalMouseMove() {
  if (!remoteControlActive || remoteControlOwner !== 'remote') return;
  const point = normalizePrimaryPoint();
  if (remoteMoveGuard && Date.now() <= remoteMoveGuard.until &&
      Math.abs(point.x - remoteMoveGuard.x) < 0.004 && Math.abs(point.y - remoteMoveGuard.y) < 0.004) {
    return;
  }
  hostPassivePoint = point;
  renderCursorForOwner();
}

// uiohook tek bir yerel kanca; uzak denetim (fare) ve Bas-Konuş (klavye) onu
// paylaşır. Kanca, kullanan kalmayınca durdurulur.
const inputHookUsers = new Set();
let inputHookRunning = false;
function acquireInputHook(user) {
  if (!uIOhook) return false;
  inputHookUsers.add(user);
  if (inputHookRunning) return true;
  try {
    uIOhook.start();
    inputHookRunning = true;
    return true;
  } catch (e) {
    inputHookUsers.delete(user);
    console.error('Yerel giriş kancası başlatılamadı:', e);
    return false;
  }
}
function releaseInputHook(user) {
  inputHookUsers.delete(user);
  if (!uIOhook || !inputHookRunning || inputHookUsers.size) return;
  try { uIOhook.stop(); } catch (e) { console.warn('Yerel giriş kancası durdurulamadı:', e.message); }
  inputHookRunning = false;
}

function startLocalInputHook() {
  if (!uIOhook || inputHookStarted) return;
  try {
    uIOhook.on('mousedown', handleLocalMouseDown);
    uIOhook.on('mousemove', handleLocalMouseMove);
    if (!acquireInputHook('mouse')) {
      uIOhook.removeListener('mousedown', handleLocalMouseDown);
      uIOhook.removeListener('mousemove', handleLocalMouseMove);
      return;
    }
    inputHookStarted = true;
  } catch (e) {
    console.error('Global fare dinleyicisi başlatılamadı:', e);
  }
}

function stopLocalInputHook() {
  if (!uIOhook || !inputHookStarted) return;
  try {
    uIOhook.removeListener('mousedown', handleLocalMouseDown);
    uIOhook.removeListener('mousemove', handleLocalMouseMove);
  } catch (e) {
    console.warn('Global fare dinleyicisi durdurulamadı:', e.message);
  }
  releaseInputHook('mouse');
  inputHookStarted = false;
}

function setRemoteControlEnabled(active) {
  releaseRemoteHeldInput();
  remoteControlActive = Boolean(active);
  remoteControlOwner = 'host';
  remoteParticipantPoint = null;
  hostPassivePoint = normalizePrimaryPoint();
  if (remoteControlActive) startLocalInputHook();
  else {
    stopLocalInputHook();
    hideVirtualCursor();
  }
  syncControlKillSwitch();
}

function getLocalIPs() {
  const interfaces = os.networkInterfaces();
  const ips = [];
  for (const name of Object.keys(interfaces)) {
    for (const iface of interfaces[name]) {
      if (iface.family === 'IPv4' && !iface.internal) {
        ips.push({ name, address: iface.address, netmask: iface.netmask });
      }
    }
  }
  return ips;
}

function getBroadcastAddresses() {
  const ips = getLocalIPs();
  const bcasts = ['255.255.255.255'];
  ips.forEach(ipInfo => {
    if (ipInfo.address && ipInfo.netmask) {
      const ipParts = ipInfo.address.split('.').map(Number);
      const maskParts = ipInfo.netmask.split('.').map(Number);
      const bcastParts = ipParts.map((part, i) => part | (~maskParts[i] & 255));
      const bcast = bcastParts.join('.');
      if (!bcasts.includes(bcast)) bcasts.push(bcast);
    }
  });
  return bcasts;
}

function startDiscovery(peerId, name) {
  myPeerId = peerId;
  if (discoverySocket) {
    try { discoverySocket.close(); } catch (e) {}
  }
  if (discoveryInterval) {
    clearInterval(discoveryInterval);
  }

  discoverySocket = dgram.createSocket({ type: 'udp4', reuseAddr: true });
  discoverySocket.on('error', (err) => {
    console.error('Discovery socket hatası:', err);
  });
  discoverySocket.on('message', (msg, rinfo) => {
    try {
      const data = JSON.parse(msg.toString());
      if (data.id !== myPeerId && mainWindow && !mainWindow.isDestroyed()) {
        if (data.room !== currentRoom) return;

        if (data.type === 'signal') {
          mainWindow.webContents.send('peer-discovered', {
            id: data.id,
            name: data.name,
            ip: rinfo.address,
            room: data.room
          });
          mainWindow.webContents.send('udp-signal', {
            id: data.id,
            ip: rinfo.address,
            signal: data.signal
          });
        } else {
          mainWindow.webContents.send('peer-discovered', {
            id: data.id,
            name: data.name,
            ip: rinfo.address,
            room: data.room
          });
        }
      }
    } catch (e) {}
  });
  discoverySocket.bind(DISCOVERY_PORT, () => {
    try { discoverySocket.setBroadcast(true); } catch (e) {}
    console.log('🔍 UDP keşfi başlatıldı, port:', DISCOVERY_PORT);
  });

  discoveryInterval = setInterval(() => {
    if (!discoverySocket) return;
    const msg = Buffer.from(JSON.stringify({
      id: myPeerId,
      name: currentName,
      room: currentRoom,
      timestamp: Date.now()
    }));

    
    const addresses = getBroadcastAddresses();
    addresses.forEach(addr => {
      try {
        discoverySocket.send(msg, 0, msg.length, DISCOVERY_PORT, addr);
      } catch (e) {}
    });
  }, 2000);
}

function createWindow() {
  mainWindow = new BrowserWindow({
    width: 1280,
    height: 820,
    minWidth: 850,
    minHeight: 600,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webviewTag: true,
      webRTCIPHandlingPolicy: 'default_public_and_private_interfaces',
      autoplayPolicy: 'no-user-gesture-required',
      // Pencere arka planda/simge durumundayken zamanlayıcılar kısılırsa
      // ses kapısı ve sinyalleşme aksar; sesli sohbet uygulaması için kapalı olmalı.
      backgroundThrottling: false,
      // Sohbetteki dosya önizleme modalı PDF'leri bir <iframe> içinde gösterir;
      // Chromium'un yerleşik PDF eklentisi plugins:true olmadan sessizce boş kalır.
      plugins: true
    },
    backgroundColor: (() => {
      const s = readSettings();
      if (s.theme === 'custom' && /^#[0-9a-f]{6}$/i.test(s.customBg || '')) return s.customBg;
      return THEME_BG_COLORS[s.theme] || '#1e1f22';
    })(),
    title: 'SkyBuddi - P2P',
    icon: path.join(__dirname, 'assets', 'icon.png'),
    autoHideMenuBar: true,
    webSecurity: true,
    frame: false
  });
  
  // webPreferences.backgroundThrottling bazı Electron/Chromium sürümlerinde
  // sadece ilk yüklemede uygulanıyor; her yeniden yüklemede de garanti altına al.
  try { mainWindow.webContents.setBackgroundThrottling(false); } catch (e) {}
  mainWindow.webContents.on('did-finish-load', () => {
    try { mainWindow.webContents.setBackgroundThrottling(false); } catch (e) {}
  });

  // Pencere ön planda mı? Renderer bu bilgiyle SADECE görsel işleri (VU çubuğu,
  // konuşma göstergesi çizimi) askıya alır — ses işleme yolu asla durdurulmaz.
  // NOT: 'window-visibility' kanalı ayrı bir iş yapıyor (tray'e gizlenince
  // webview sesini susturmak); alt+tab'da onu tetiklemek videoyu susturur.
  const sendUiActive = (active) => {
    try {
      if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send('window-ui-active', active);
    } catch (e) {}
  };
  mainWindow.on('minimize', () => sendUiActive(false));
  mainWindow.on('restore', () => sendUiActive(true));
  mainWindow.on('blur', () => sendUiActive(false));
  mainWindow.on('focus', () => sendUiActive(true));

  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    // Do not hand file:, javascript: or custom protocols to the OS just because
    // a page (or an embedded page) asked to open a new window.
    if (/^(https?:|mailto:)/i.test(url)) shell.openExternal(url).catch(() => {});
    return { action: 'deny' };
  });

  mainWindow.webContents.on('will-navigate', (event, url) => {
    const allowed = process.env.REACT_DEV === 'true'
      ? /^http:\/\/localhost:5173(?:\/|$)/.test(url)
      : url === mainWindow.webContents.getURL();
    if (!allowed) event.preventDefault();
  });

  // Defense-in-depth: renderer tarafında <webview> etiketine yazılan güvenlik
  // özniteliklerine güvenmek yerine, main process'te de zorla uyguluyoruz.
  // Böylece render sürecindeki bir hata/açık, webview'e Node.js erişimi
  // sızdıramaz.
  mainWindow.webContents.on('will-attach-webview', (event, webPreferences, params) => {
    if (params.src && !/^https?:\/\//i.test(params.src) && params.src !== 'about:blank') {
      event.preventDefault();
      return;
    }
    delete webPreferences.preload;
    delete webPreferences.preloadURL;
    webPreferences.nodeIntegration = false;
    webPreferences.contextIsolation = true;
    webPreferences.sandbox = true;
    webPreferences.webSecurity = true;
  });

  mainWindow.webContents.on('console-message', (event, level, message, line, sourceId) => {
    console.log(`[Renderer ${level}] ${message} (${line})`);
  });

  mainWindow.webContents.on('did-attach-webview', (_event, guestWebContents) => {
    guestWebContents.setWindowOpenHandler(({ url }) => {
      if (/^https?:\/\//i.test(url)) guestWebContents.loadURL(url).catch(() => {});
      return { action: 'deny' };
    });
    guestWebContents.on('will-navigate', (event, url) => {
      if (!/^https?:\/\//i.test(url) && url !== 'about:blank') event.preventDefault();
    });
  });

  const _indexPath = path.join(__dirname, 'index.html');
  const _loadTarget = process.env.REACT_DEV === 'true' ? 'http://localhost:5173' : _indexPath;
  if (process.env.REACT_DEV === 'true') {
    mainWindow.loadURL('http://localhost:5173').catch((err) => {
      console.error('[SkyBuddi] Geliştirme arayüzü yüklenemedi:', err.message);
    });
    // mainWindow.webContents.openDevTools();
  } else {
    mainWindow.loadFile(_indexPath).catch((err) => {
      console.error('[SkyBuddi] Üretim arayüzü yüklenemedi:', err.message);
    });
  }
  Menu.setApplicationMenu(null);

  // --- TEŞHİS GÜNLÜĞÜ (opt-in: DIAG=1 veya settings.diagnosticLog) ---
  try {
    const diagnostics = require('./diagnostics');
    const diagInfo = diagnostics.init(app, {
      settingsPath: _diagSettingsPath,
      effectiveHardwareAccel: _diagHwAccelEffective,
      loadedTarget: _loadTarget + ' (çözümlenen: ' + require('path').join(app.getAppPath(), 'index.html') + ')',
    });
    if (diagInfo && diagInfo.enabled) {
      // Renderer yüklendiğinde tarayıcı tarafını da toplayıp aynı dosyaya ekle.
      mainWindow.webContents.on('did-finish-load', () => {
        mainWindow.webContents.executeJavaScript(`(${_diagRendererProbe.toString()})()`, true)
          .then(data => diagnostics.appendRenderer(data))
          .catch(err => diagnostics.appendRenderer({ error: String(err) }));
      });
    }
  } catch (e) { console.warn('[DIAG] başlatılamadı:', e.message); }

  if (!app.isPackaged) {
    try {
      require('./tools/dev/yapaydenetleyici.js')(mainWindow);
    } catch (e) {
      console.warn("Yapay denetleyici başlatılamadı:", e);
    }
  }

  let hasShownHideNotification = false;
  mainWindow.on('close', (event) => {
    if (!isQuitting) {
      event.preventDefault();
      mainWindow.hide();
      if (!hasShownHideNotification) {
        hasShownHideNotification = true;
        const hideNotif = new Notification({
          title: mainT('hideNotifTitle'),
          body: mainT('hideNotifBody'),
          silent: true
        });
        hideNotif.show();
        setTimeout(() => {
          hideNotif.close();
        }, 1500);
      }
      return false;
    }
  });

  // Pencere tray'e gizlenince renderer haber alsın: Ortak Tarayıcı'daki video
  // sesi pencere kapalıyken de çalmaya devam ediyordu — renderer bu sinyalle
  // webview sesini susturur (sesli sohbete dokunulmaz), pencere dönünce açar.
  mainWindow.on('hide', () => {
    try { mainWindow.webContents.send('window-visibility', false); } catch (e) {}
  });
  mainWindow.on('show', () => {
    try { mainWindow.webContents.send('window-visibility', true); } catch (e) {}
  });

  mainWindow.on('closed', () => {
    mainWindow = null;
  });
}

function isMainWindowSender(event) {
  return Boolean(mainWindow && !mainWindow.isDestroyed() && event && event.sender === mainWindow.webContents);
}

ipcMain.handle('get-env', (event) => {
  if (!isMainWindowSender(event)) return null;
  // E2E testleri (test/e2e/lib/harness.js) bu bayrakla başlatır: gerçek
  // Supabase projesinde her koşuda onlarca atılık hesap oluşmasın diye
  // uygulama çevrimdışı "ilk açılış" akışıyla (isim adımı) çalışır.
  if (process.env.TEAMSYNC_E2E_OFFLINE === '1') return { SUPABASE_URL: null, SUPABASE_ANON_KEY: null, E2E_OFFLINE: true };
  return {
    SUPABASE_URL: process.env.SUPABASE_URL || null,
    SUPABASE_ANON_KEY: process.env.SUPABASE_ANON_KEY || null
  };
});

ipcMain.handle('get-app-version', (event) => {
  return isMainWindowSender(event) ? app.getVersion() : null;
});

function boundedString(value, maxLength) {
  return typeof value === 'string' && value.length <= maxLength ? value : null;
}

function validIPv4(value) {
  return typeof value === 'string' && require('net').isIP(value) === 4;
}

function sanitizeRemoteInput(data) {
  if (!data || typeof data !== 'object' || typeof data.type !== 'string') return null;
  const type = data.type;
  if (type === 'mousemove' || type === 'mousedown' || type === 'mouseup' || type === 'click') {
    if (!Number.isFinite(data.x) || !Number.isFinite(data.y)) return null;
    return {
      type,
      x: Math.max(0, Math.min(1, data.x)),
      y: Math.max(0, Math.min(1, data.y)),
      button: data.button === 2 ? 2 : data.button === 1 ? 1 : 0,
    };
  }
  if (type === 'keydown' || type === 'keyup') {
    const key = boundedString(data.key, 32);
    return key ? { type, key } : null;
  }
  if (type === 'scroll') {
    if (!Number.isFinite(data.deltaX || 0) || !Number.isFinite(data.deltaY || 0)) return null;
    return {
      type,
      deltaX: Math.max(-1000, Math.min(1000, data.deltaX || 0)),
      deltaY: Math.max(-1000, Math.min(1000, data.deltaY || 0)),
    };
  }
  return null;
}

// Renderer odaya girince true, odadan çıkınca/uygulama kapanınca false gönderir.
// Bkz. setVoiceSessionActive: powerSaveBlocker + Windows süreç önceliği.
ipcMain.on('set-voice-session', (event, active) => {
  if (!isMainWindowSender(event)) return;
  setVoiceSessionActive(active);
});

ipcMain.handle('get-local-ips', (event) => isMainWindowSender(event) ? getLocalIPs() : []);

// Cloudflare WARP tespiti: 1.1.1.1/cdn-cgi/trace yanıtındaki warp=on/plus
// alanı, isteğin WARP tünelinden çıktığını söyler. Renderer'dan fetch ile
// yapılamıyor (endpoint CORS başlığı göndermiyor); ana süreç CORS'a tabi
// değil. IP-literal olduğu için WARP'ın bozabileceği DNS'e de bağımlı değil.
ipcMain.handle('detect-warp', (event) => {
  if (!isMainWindowSender(event)) return null;
  return new Promise((resolve) => {
    const req = require('https').get({ host: '1.1.1.1', path: '/cdn-cgi/trace', timeout: 5000 }, (res) => {
      let data = '';
      res.on('data', (c) => { data += c; });
      res.on('end', () => {
        const m = /(?:^|\n)warp=(on|plus)(?:\n|$)/.exec(data);
        resolve(m ? m[1] : null);
      });
    });
    req.on('timeout', () => { req.destroy(); resolve(null); });
    req.on('error', () => resolve(null));
  });
});

ipcMain.handle('toggle-fullscreen', (event) => {
  if (!isMainWindowSender(event)) return false;
  if (mainWindow) {
    const isFull = mainWindow.isFullScreen();
    mainWindow.setFullScreen(!isFull);
    return !isFull;
  }
  return false;
});

ipcMain.handle('load-accounts', (event) => {
  if (!isMainWindowSender(event)) return [];
  const filePath = path.join(baseUserData, 'accounts.json');
  if (fs.existsSync(filePath)) {
    try {
      return JSON.parse(fs.readFileSync(filePath, 'utf8'));
    } catch (e) {
      return [];
    }
  }
  return [];
});

ipcMain.handle('save-accounts', (event, accounts) => {
  if (!isMainWindowSender(event) || !Array.isArray(accounts) || accounts.length > 20) return false;
  const filePath = path.join(baseUserData, 'accounts.json');
  try {
    fs.writeFileSync(filePath, JSON.stringify(accounts, null, 2), 'utf8');
    return true;
  } catch (e) {
    return false;
  }
});

// --- Uygulama ayarları (settings.json) — donanım hızlandırma tercihi ----------
function readSettings() {
  try {
    const fp = path.join(baseUserData, 'settings.json');
    if (fs.existsSync(fp)) return JSON.parse(fs.readFileSync(fp, 'utf8')) || {};
  } catch (e) {}
  return {};
}
function writeSettings(obj) {
  try {
    fs.writeFileSync(path.join(baseUserData, 'settings.json'), JSON.stringify(obj, null, 2), 'utf8');
    return true;
  } catch (e) {
    return false;
  }
}

// --- DNS sağlayıcısı (DoH) ---------------------------------------------------
// Uç noktalar BİLEREK IP-literal yazılmıştır. Ad tabanlı bir uç nokta
// (ör. https://cloudflare-dns.com/dns-query) kullanılsaydı Chromium önce o adı
// çözmek zorunda kalırdı — ve bunu bozuk olan sistem resolver'ıyla yapardı;
// tavuk-yumurta problemi. IP-literal uçlar bu zinciri tamamen kesiyor.
// Üç sağlayıcının da sertifikaları kendi IP'lerini SAN olarak taşır.
const DNS_PROVIDERS = {
  cloudflare: ['https://1.1.1.1/dns-query', 'https://1.0.0.1/dns-query'],
  quad9:      ['https://9.9.9.9/dns-query', 'https://149.112.112.112/dns-query'],
  google:     ['https://8.8.8.8/dns-query', 'https://8.8.4.4/dns-query'],
  system:     null   // configureHostResolver hiç çağrılmaz, Electron varsayılanı
};
const DEFAULT_DNS_PROVIDER = 'cloudflare';

function getDnsProvider() {
  const v = readSettings().dnsProvider;
  return Object.prototype.hasOwnProperty.call(DNS_PROVIDERS, v) ? v : DEFAULT_DNS_PROVIDER;
}

// app.whenReady() SONRASINDA çağrılmalıdır (Electron kısıtı). Ayar değiştiğinde
// yeniden çağrılabilir; NetworkService tek bir host resolver manager tuttuğu
// için değişiklik mevcut oturumlara da anında yansır, yeniden başlatma gerekmez.
function applyDnsSettings() {
  const provider = getDnsProvider();
  const servers = DNS_PROVIDERS[provider];
  try {
    if (!servers) {
      // 'system': işletim sistemi resolver'ına dön. disable-async-dns artık
      // kapalı olduğu için bu bile eski davranıştan iyi durumda.
      app.configureHostResolver({ enableBuiltInResolver: false, secureDnsMode: 'automatic' });
      console.log('🔐 DNS: sistem resolver\'ı (DoH kapalı)');
      return true;
    }
    app.configureHostResolver({
      // Windows'ta varsayılan false. Kapalı bırakılırsa Chromium getaddrinfo'ya
      // düşer ve WARP'ın loopback proxy'sine geri bağımlı oluruz.
      enableBuiltInResolver: true,
      secureDnsMode: 'secure',
      secureDnsServers: servers
    });
    console.log(`🔐 DNS: ${provider} (DoH, secure) → ${servers.join(', ')}`);
    return true;
  } catch (e) {
    console.warn('configureHostResolver başarısız:', e && e.message ? e.message : e);
    return false;
  }
}

ipcMain.handle('get-dns-provider', (event) => isMainWindowSender(event) ? getDnsProvider() : null);
ipcMain.handle('set-dns-provider', (event, provider) => {
  if (!isMainWindowSender(event)) return false;
  if (!Object.prototype.hasOwnProperty.call(DNS_PROVIDERS, provider)) return false;
  const s = readSettings();
  s.dnsProvider = provider;
  if (!writeSettings(s)) return false;
  return applyDnsSettings();   // anında etkili, yeniden başlatma yok
});
// --- Ana süreç lokalizasyonu (tepsi menüsü + arka plan bildirimi) -------------
// Tepsi menüsü ve "arka planda çalışıyor" bildirimi ayrı pencere/işlemlerde
// çalışır ve renderer'ın localStorage'ındaki dil tercihine erişemez; bu yüzden
// renderer applyUserLanguage() her çağrıldığında dili buraya da IPC ile yazar.
// Sadece TR/EN tam çevrilir (Ayarlar'daki "geliştirilen diller" ile tutarlı);
// başka bir dil seçiliyse bu iki pencere İngilizce'ye düşer.
const MAIN_I18N = {
  tr: {
    trayShow: 'Uygulamayı Göster',
    trayQuit: 'Tamamen Çıkış Yap',
    hideNotifTitle: 'SkyBuddi Arka Planda',
    hideNotifBody: 'Uygulama tamamen kapatılmadı. Sağ alt köşedeki simgeye sağ tıklayarak çıkış yapabilirsiniz.'
  },
  en: {
    trayShow: 'Show App',
    trayQuit: 'Quit Completely',
    hideNotifTitle: 'SkyBuddi is running in the background',
    hideNotifBody: 'The app was not fully closed. Right-click the tray icon to quit completely.'
  }
};
let currentAppLanguage = readSettings().appLanguage === 'tr' ? 'tr' : 'en';
function mainT(key) {
  return (MAIN_I18N[currentAppLanguage] && MAIN_I18N[currentAppLanguage][key]) || MAIN_I18N.en[key];
}
function getTrayStrings() {
  return { show: mainT('trayShow'), quit: mainT('trayQuit') };
}
ipcMain.on('set-app-language', (event, lang) => {
  if (!isMainWindowSender(event)) return;
  const next = lang === 'tr' ? 'tr' : 'en';
  if (next === currentAppLanguage) return;
  currentAppLanguage = next;
  const s = readSettings();
  s.appLanguage = currentAppLanguage;
  writeSettings(s);
  if (trayMenuWindow && !trayMenuWindow.isDestroyed()) {
    trayMenuWindow.webContents.send('tray-set-strings', getTrayStrings());
  }
});
ipcMain.handle('tray-get-strings', () => getTrayStrings());

ipcMain.handle('get-hardware-acceleration', (event) => isMainWindowSender(event) && readSettings().hardwareAcceleration !== false);
ipcMain.handle('get-effective-hardware-acceleration', (event) => isMainWindowSender(event) ? _diagHwAccelEffective : false);
ipcMain.handle('set-hardware-acceleration', (event, enabled) => {
  if (!isMainWindowSender(event)) return false;
  const s = readSettings();
  s.hardwareAcceleration = !!enabled;
  return writeSettings(s);
});

// Kişisel arka plan temaları — style.css'teki --bg-dark değerleriyle eşleşir.
// Pencere çerçevesiz (frame:false) olduğundan yeniden boyutlandırma/maksimize
// sırasında Chromium'un native arka planı görünür; tema değişiminde bunu da
// güncellemezsek pencere kenarları eski (koyu) renkte kalır.
const THEME_BG_COLORS = {
  aurora: '#20162b', // style.css :root[data-theme="aurora"] --bg-dark
  black: '#0a0a0c',
  navy: '#081426',
  white: '#f3f6fb',
  violet: '#f6f4fc'
};
const HEX_COLOR_RE = /^#[0-9a-f]{6}$/i;
ipcMain.on('set-window-theme', (event, theme, persist, customBg) => {
  if (!isMainWindowSender(event)) return;
  const isCustom = theme === 'custom' && HEX_COLOR_RE.test(customBg || '');
  const color = isCustom ? customBg : (THEME_BG_COLORS[theme] || THEME_BG_COLORS.aurora);
  if (persist) {
    const s = readSettings();
    s.theme = isCustom ? 'custom' : (THEME_BG_COLORS[theme] ? theme : 'aurora');
    if (isCustom) s.customBg = customBg;
    writeSettings(s);
  }
  if (mainWindow && !mainWindow.isDestroyed()) mainWindow.setBackgroundColor(color);
});

ipcMain.handle('is-second-instance', (event) => {
  if (!isMainWindowSender(event)) return false;
  return isSecondInstance;
});

// Durum sistemi (Aktif/Boşta): kullanıcı klavye/fareye dokunmadığı süre.
// Renderer bunu 30 sn'de bir sorar; eşik aşılınca otomatik "Boşta" olur.
ipcMain.handle('get-system-idle-time', (event) => {
  if (!isMainWindowSender(event)) return 0;
  try { return powerMonitor.getSystemIdleTime(); } catch (e) { return 0; }
});

function forwardPowerEvent(name) {
  if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send('power-event', name);
}

// --- TEŞHİS: renderer'ın canlı DOM'dan yakaladığı indirme butonlarını günlükle ---
ipcMain.handle('diag-enabled', (event) => {
  if (!isMainWindowSender(event)) return false;
  try { return require('./diagnostics').isEnabled(); } catch (e) { return false; }
});
ipcMain.on('diag-capture', (e, info) => {
  if (!isMainWindowSender(e)) return;
  try { require('./diagnostics').appendCapture(info); } catch (err) {}
});

// ─── Cihaz Kimliği ───────────────────────────────────────────────────────────
// İlk açılışta bir kez üretilir: 256-bit kriptografik rastgele gizli anahtar.
// Dosya safeStorage (Windows DPAPI) ile şifrelenir; yalnızca bu Windows
// kullanıcı hesabı çözebilir. Ham anahtar renderer'a hiç verilmez — Supabase
// giriş bilgileri SHA-256 ile tek yönlü türetilip IPC üzerinden döner.
const nodeCrypto = require('crypto');
const deviceIdentityFile = path.join(baseUserData, 'device-identity.bin');

function loadOrCreateDeviceSecret() {
  try {
    if (fs.existsSync(deviceIdentityFile)) {
      const raw = fs.readFileSync(deviceIdentityFile);
      return safeStorage.isEncryptionAvailable()
        ? safeStorage.decryptString(raw)
        : raw.toString('utf8');
    }
  } catch (e) {
    console.error('Cihaz kimliği çözülemedi, yenisi üretilecek:', e.message);
  }
  const secret = nodeCrypto.randomBytes(32).toString('hex');
  const payload = safeStorage.isEncryptionAvailable()
    ? safeStorage.encryptString(secret)
    : Buffer.from(secret, 'utf8');
  // Windows'ta gizli (+h) dosyanın üzerine writeFileSync EPERM verir —
  // yazmadan önce gizliliği kaldır, yazınca geri koy.
  try { spawnSync('attrib', ['-h', deviceIdentityFile]); } catch (e) {}
  fs.writeFileSync(deviceIdentityFile, payload);
  try { spawnSync('attrib', ['+h', deviceIdentityFile]); } catch (e) {}
  return secret;
}

// slot: aynı cihazda birden çok hesap. Hepsi aynı cihaz kimliğini (deviceId)
// paylaşır; slot 0'ın türetimi ilk sürümle birebir aynı kalmalı (geriye uyum).
//
// HESAP GİRİŞ KODU. Bir hesabı başka bir cihazda açmanın tek yolu: kod,
// hesabın Supabase giriş bilgilerini (kaynak cihaz kimliği + slot + parola
// özeti) taşır: TS1-<40 hex cihaz kimliği>-<slot>-<43 karakter base64url>.
// Başka cihazdan alınan kodlar IMPORTED_SLOT_BASE ve sonrasındaki slotlarda,
// cihaz kimliği gibi DPAPI ile şifreli bir dosyada saklanır; renderer hesap
// listesinde onları da sıradan slotlar gibi kullanır.
const IMPORTED_SLOT_BASE = 1000;
const importedAccountsFile = path.join(baseUserData, 'imported-accounts.bin');
// TS2 = TS1 + "-<43 karakter base64url mesaj yedeği anahtarı K>" (js/msg-backup.js).
// K sunucuya hiç gitmez; kodla yeni cihaza taşınır. TS1 kodları hâlâ geçerlidir
// (K'sız eklenir; K sonra açık bir cihazdan acct_dev ile istenir).
const ACCOUNT_CODE_RE = /^TS([12])-([0-9a-f]{40})-(\d{1,3})-([A-Za-z0-9_-]{43})(?:-([A-Za-z0-9_-]{43}))?$/;

function deriveDeviceId(secret) {
  return nodeCrypto.createHash('sha256').update('teamsync-device-id:' + secret).digest('hex').slice(0, 40);
}

function credentialsFor(deviceId, slot, password) {
  const emailLocal = slot === 0 ? 'd-' + deviceId : 'd-' + deviceId + '-' + slot;
  return { email: emailLocal + '@device.teamsync.app', password, deviceId, slot };
}

// GİRİŞ KODUNU YENİLEME (Ayarlar > Bağlantılar). Kod süresizdir; yenilemek
// için slot başına bir sayaç tutulur (DPAPI ile şifreli, cihaz kimliği gibi).
// Sayaç 0 iken türetim ilk sürümle birebir aynıdır (geriye uyum). Güvenli sıra:
// begin (yeni sayaç "pending" olarak diske yazılır) → renderer Supabase
// parolasını değiştirir → commit (pending, cur olur) ya da abort. Arada çökme
// olursa deviceLogin önce cur, olmazsa pending parolayla dener; kullanıcı kendi
// hesabından asla kilitlenmez.
const codeRotationFile = path.join(baseUserData, 'account-rotation.bin');

function loadCodeRotation() {
  try {
    if (!fs.existsSync(codeRotationFile)) return {};
    const raw = fs.readFileSync(codeRotationFile);
    const text = safeStorage.isEncryptionAvailable() ? safeStorage.decryptString(raw) : raw.toString('utf8');
    const data = JSON.parse(text);
    return data && typeof data === 'object' ? data : {};
  } catch (e) {
    console.error('Kod yenileme kaydı okunamadı:', e.message);
    return {};
  }
}

function saveCodeRotation(map) {
  const text = JSON.stringify(map);
  const payload = safeStorage.isEncryptionAvailable() ? safeStorage.encryptString(text) : Buffer.from(text, 'utf8');
  fs.writeFileSync(codeRotationFile, payload);
}

function rotationOf(slot) {
  const r = loadCodeRotation()[String(slot)] || {};
  const cur = Number.isInteger(r.cur) && r.cur > 0 ? r.cur : 0;
  const pending = Number.isInteger(r.pending) && r.pending > cur ? r.pending : null;
  return { cur, pending };
}

function localPassword(secret, slot, n) {
  const base = slot === 0
    ? 'teamsync-device-pw:' + secret
    : 'teamsync-device-pw:' + slot + ':' + secret;
  const pwSource = n > 0 ? base + ':r' + n : base;
  return nodeCrypto.createHash('sha256').update(pwSource).digest('base64');
}

function localCredentials(slot) {
  const secret = loadOrCreateDeviceSecret();
  const { cur } = rotationOf(slot);
  return credentialsFor(deriveDeviceId(secret), slot, localPassword(secret, slot, cur));
}

// Hesap kodundan türetilen "kendi cihazlarım" kanal anahtarı: aynı hesabın
// bütün cihazlarında (kod aynı olduğu için) aynıdır, başka kimse üretemez.
// Ham kod renderer'a bu yoldan verilmez; yalnızca tek yönlü türetilmiş anahtar.
function accountCodeFor(slot) {
  if (slot >= IMPORTED_SLOT_BASE) {
    const parsed = parseAccountCode(loadImportedAccounts()[String(slot)]);
    return parsed ? parsed.code : null;
  }
  const creds = localCredentials(slot);
  const pw = Buffer.from(creds.password, 'base64').toString('base64url');
  return `TS1-${creds.deviceId}-${slot}-${pw}`;
}

function loadImportedAccounts() {
  try {
    if (!fs.existsSync(importedAccountsFile)) return {};
    const raw = fs.readFileSync(importedAccountsFile);
    const text = safeStorage.isEncryptionAvailable() ? safeStorage.decryptString(raw) : raw.toString('utf8');
    const data = JSON.parse(text);
    return data && typeof data === 'object' ? data : {};
  } catch (e) {
    console.error('Kodla eklenen hesaplar okunamadı:', e.message);
    return {};
  }
}

function saveImportedAccounts(map) {
  const text = JSON.stringify(map);
  const payload = safeStorage.isEncryptionAvailable() ? safeStorage.encryptString(text) : Buffer.from(text, 'utf8');
  fs.writeFileSync(importedAccountsFile, payload);
}

// code: her zaman TS1 biçimi (kanal anahtarı ve kayıt bunun üzerinden; K
// değişse de aynı kalır). backupKey: TS2 kodunda taşınan 32 bayt K (hex).
function parseAccountCode(code) {
  const m = ACCOUNT_CODE_RE.exec(String(code || '').replace(/\s+/g, ''));
  if (!m) return null;
  const ver = m[1];
  if ((ver === '2') !== !!m[5]) return null;
  const slot = parseInt(m[3], 10);
  if (slot >= IMPORTED_SLOT_BASE) return null;
  const password = Buffer.from(m[4], 'base64url').toString('base64');
  let backupKey = null;
  if (m[5]) {
    const k = Buffer.from(m[5], 'base64url');
    if (k.length !== 32) return null;
    backupKey = k.toString('hex');
  }
  return { code: `TS1-${m[2]}-${m[3]}-${m[4]}`, deviceId: m[2], slot, password, backupKey };
}

// ─── Mesaj yedeği anahtarı (K) ───────────────────────────────────────────────
// Sunucu hesabı başına rastgele 256 bit; DPAPI ile şifreli dosyada. Anahtar,
// hesabın kalıcı kimliğiyle eşlenir: kaynak cihaz kimliği + slot (= sunucudaki
// e-posta, dolayısıyla tek bir user id). Kod yenilemede değişmez; eski
// yedekler okunur kalır. Sunucu K'yı ya da onu türetebileceği hiçbir şeyi görmez.
const backupKeysFile = path.join(baseUserData, 'backup-keys.bin');

function loadBackupKeys() {
  try {
    if (!fs.existsSync(backupKeysFile)) return {};
    const raw = fs.readFileSync(backupKeysFile);
    const text = safeStorage.isEncryptionAvailable() ? safeStorage.decryptString(raw) : raw.toString('utf8');
    const data = JSON.parse(text);
    return data && typeof data === 'object' ? data : {};
  } catch (e) {
    console.error('Yedek anahtarları okunamadı:', e.message);
    return {};
  }
}

function saveBackupKeys(map) {
  const text = JSON.stringify(map);
  const payload = safeStorage.isEncryptionAvailable() ? safeStorage.encryptString(text) : Buffer.from(text, 'utf8');
  fs.writeFileSync(backupKeysFile, payload);
}

function accountRefOf(deviceId, slot) { return `${deviceId}:${slot}`; }

function accountRefFor(slot) {
  if (slot >= IMPORTED_SLOT_BASE) {
    const parsed = parseAccountCode(loadImportedAccounts()[String(slot)]);
    return parsed ? accountRefOf(parsed.deviceId, parsed.slot) : null;
  }
  return accountRefOf(deriveDeviceId(loadOrCreateDeviceSecret()), slot);
}

const BACKUP_KEY_RE = /^[0-9a-f]{64}$/;
function backupKeyFor(slot) {
  const ref = accountRefFor(slot);
  const k = ref ? loadBackupKeys()[ref] : null;
  return typeof k === 'string' && BACKUP_KEY_RE.test(k) ? k : null;
}

function displayCodeFor(slot) {
  const code = accountCodeFor(slot);
  if (!code) return null;
  const k = backupKeyFor(slot);
  return k ? `TS2${code.slice(3)}-${Buffer.from(k, 'hex').toString('base64url')}` : code;
}

ipcMain.handle('get-device-credentials', (event, slot) => {
  if (!isMainWindowSender(event)) return null;
  const s = Number.isInteger(slot) && slot > 0 ? slot : 0;
  if (s >= IMPORTED_SLOT_BASE) {
    const parsed = parseAccountCode(loadImportedAccounts()[String(s)]);
    if (!parsed) return null;
    return { ...credentialsFor(parsed.deviceId, parsed.slot, parsed.password), slot: s, imported: true };
  }
  const creds = localCredentials(s);
  // Yarıda kalmış kod yenileme: deviceLogin cur başarısız olursa bunu dener.
  const { pending } = rotationOf(s);
  if (pending) creds.pendingPassword = localPassword(loadOrCreateDeviceSecret(), s, pending);
  return creds;
});

// Kod yenileme adımları (yalnızca bu cihazda açılmış hesaplar; kodla eklenen
// hesabın parolası kaynak cihazın sırrından türer, burada yenilenemez).
ipcMain.handle('code-rotation', (event, slot, step) => {
  if (!isMainWindowSender(event) || !Number.isInteger(slot) || slot < 0 || slot >= IMPORTED_SLOT_BASE) return null;
  const map = loadCodeRotation();
  const key = String(slot);
  const r = rotationOf(slot);
  try {
    if (step === 'begin') {
      const next = Math.max(r.cur, r.pending || 0) + 1;
      map[key] = { cur: r.cur, pending: next };
      saveCodeRotation(map);
      return { password: localPassword(loadOrCreateDeviceSecret(), slot, next) };
    }
    if (step === 'commit') {
      if (!r.pending) return { ok: false };
      map[key] = { cur: r.pending };
      saveCodeRotation(map);
      return { ok: true };
    }
    if (step === 'abort') {
      if (r.pending) { map[key] = { cur: r.cur }; saveCodeRotation(map); }
      return { ok: true };
    }
  } catch (e) {
    console.error('Kod yenileme kaydı yazılamadı:', e.message);
    return null;
  }
  return null;
});

ipcMain.handle('get-account-channel-key', (event, slot) => {
  if (!isMainWindowSender(event) || !Number.isInteger(slot) || slot < 0) return null;
  const code = accountCodeFor(slot);
  if (!code) return null;
  return nodeCrypto.createHmac('sha256', 'teamsync-own-devices-v1').update(code).digest('hex');
});

// Ayarlar > Bağlantılar "DNS" satırı: seçili DoH sağlayıcısıyla (Chromium'un
// uygulamanın kullandığı çözücüsü) gerçek bir ad çözümlemesi, önbelleksiz.
ipcMain.handle('net-dns-check', async (event) => {
  if (!isMainWindowSender(event)) return null;
  const provider = getDnsProvider();
  const t0 = Date.now();
  try {
    const { net } = require('electron');
    const res = await Promise.race([
      net.resolveHost('broker.emqx.io', { cacheUsage: 'disallowed' }),
      new Promise((_, rej) => setTimeout(() => rej(new Error('timeout')), 5000))
    ]);
    const n = res && Array.isArray(res.endpoints) ? res.endpoints.length : 0;
    return { provider, ok: n > 0, ms: Date.now() - t0, error: n ? null : 'empty' };
  } catch (e) {
    return { provider, ok: false, ms: Date.now() - t0, error: String(e && e.message || e).slice(0, 120) };
  }
});

ipcMain.handle('get-device-id', (event) => {
  if (!isMainWindowSender(event)) return null;
  return deriveDeviceId(loadOrCreateDeviceSecret());
});

// Ayarlar > Hesap ve Cihaz ile Supabase device_accounts tablosu için cihazın
// ayrıntıları. Donanım seri numarası gibi kalıcı tanımlayıcılar BİLEREK
// toplanmaz; kimlik yalnızca uygulamanın ürettiği deviceId'dir.
ipcMain.handle('get-device-info', (event) => {
  if (!isMainWindowSender(event)) return null;
  const deviceId = deriveDeviceId(loadOrCreateDeviceSecret());
  const cpus = os.cpus() || [];
  let firstSeen = null;
  try {
    const st = fs.statSync(deviceIdentityFile);
    firstSeen = (st.birthtimeMs ? st.birthtime : st.mtime).toISOString();
  } catch (e) {}
  let osName = os.type();
  try { osName = os.version() || osName; } catch (e) {}
  return {
    deviceId,
    deviceName: os.hostname(),
    osName,
    osRelease: os.release(),
    arch: os.arch(),
    cpu: cpus.length ? String(cpus[0].model || '').replace(/\s+/g, ' ').trim() : '',
    cpuCores: cpus.length,
    ramGb: Math.round(os.totalmem() / (1024 ** 3) * 10) / 10,
    appVersion: app.getVersion(),
    electronVersion: process.versions.electron,
    firstSeen
  };
});

ipcMain.handle('get-account-code', (event, slot) => {
  if (!isMainWindowSender(event)) return null;
  const s = Number.isInteger(slot) && slot > 0 ? slot : 0;
  return displayCodeFor(s);
});

// Mesaj yedeği anahtarı (js/msg-backup.js). op: 'get' → hex | null;
// 'create' → yoksa üretir, varsa mevcut olanı döner; 'set' → başka cihazdan
// (acct_dev) gelen K'yı yazar (replace:true ise mevcut olanın üzerine).
ipcMain.handle('backup-key', (event, slot, op, value, replace) => {
  if (!isMainWindowSender(event) || !Number.isInteger(slot) || slot < 0) return null;
  const ref = accountRefFor(slot);
  if (!ref) return null;
  try {
    const map = loadBackupKeys();
    const cur = typeof map[ref] === 'string' && BACKUP_KEY_RE.test(map[ref]) ? map[ref] : null;
    if (op === 'get') return cur;
    if (op === 'create') {
      if (cur) return cur;
      map[ref] = nodeCrypto.randomBytes(32).toString('hex');
      saveBackupKeys(map);
      return map[ref];
    }
    if (op === 'set') {
      if (typeof value !== 'string' || !BACKUP_KEY_RE.test(value)) return null;
      if (cur && !replace) return cur;
      map[ref] = value;
      saveBackupKeys(map);
      return value;
    }
  } catch (e) {
    console.error('Yedek anahtarı yazılamadı:', e.message);
  }
  return null;
});

// ─── Hesap kimliği (uçtan uca şifreli DM + grup imzaları) ────────────────────
// Hesap başına TEK kimlik: ECDSA P-256 (imza) + ECDH P-256 (anahtar anlaşması).
// Özel anahtarlar (PKCS#8) yalnızca burada, DPAPI ile şifreli dosyada durur;
// renderer açılışta alır, DIŞA AKTARILAMAZ CryptoKey olarak içe aktarır ve ham
// baytı bırakır. Kendi diğer cihazlara yalnızca şifreli mesaj yedeği (K ile) ya
// da şifreli acct_dev kanalıyla gider. Anahtar: arkadaşlık kimliği (fid) —
// eski tip hesaplar ve sunucu hesapları için aynı kalır.
const accountIdentityFile = path.join(baseUserData, 'account-identity.bin');
const AID_FID_RE = /^[A-Za-z0-9_-]{3,128}$/;
const AID_B64_RE = /^[A-Za-z0-9+/=]{80,400}$/;

function loadAccountIdentities() {
  try {
    if (!fs.existsSync(accountIdentityFile)) return {};
    const raw = fs.readFileSync(accountIdentityFile);
    const text = safeStorage.isEncryptionAvailable() ? safeStorage.decryptString(raw) : raw.toString('utf8');
    const data = JSON.parse(text);
    return data && typeof data === 'object' ? data : {};
  } catch (e) {
    console.error('Hesap kimlikleri okunamadı:', e.message);
    return {};
  }
}

function saveAccountIdentities(map) {
  const text = JSON.stringify(map);
  const payload = safeStorage.isEncryptionAvailable() ? safeStorage.encryptString(text) : Buffer.from(text, 'utf8');
  fs.writeFileSync(accountIdentityFile, payload);
}

function validAccountIdentity(v, fid) {
  if (!v || typeof v !== 'object' || v.v !== 1 || v.fid !== fid) return false;
  if (!['sk', 'dk', 'ik', 'ek'].every(k => typeof v[k] === 'string' && AID_B64_RE.test(v[k]))) return false;
  if (v.mig != null) {
    if (typeof v.mig !== 'object' || typeof v.mig.ik !== 'string' || !AID_B64_RE.test(v.mig.ik) || typeof v.mig.sig !== 'string' || !/^[A-Za-z0-9+/=]{40,200}$/.test(v.mig.sig)) return false;
  }
  return true;
}

// op: 'get' → kayıt | null; 'set' → yoksa yazar (varsa mevcut olanı döner);
// 'delete' → siler (hesap bu cihazdan çıkarıldığında).
ipcMain.handle('account-identity', (event, fid, op, value) => {
  if (!isMainWindowSender(event) || typeof fid !== 'string' || !AID_FID_RE.test(fid)) return null;
  try {
    const map = loadAccountIdentities();
    const cur = validAccountIdentity(map[fid], fid) ? map[fid] : null;
    if (op === 'get') return cur;
    if (op === 'set') {
      if (cur) return cur;
      if (!validAccountIdentity(value, fid)) return null;
      const rec = { v: 1, fid, sk: value.sk, dk: value.dk, ik: value.ik, ek: value.ek, at: Date.now() };
      if (value.mig) rec.mig = { ik: value.mig.ik, sig: value.mig.sig };
      map[fid] = rec;
      saveAccountIdentities(map);
      return rec;
    }
    if (op === 'delete') {
      if (map[fid]) { delete map[fid]; saveAccountIdentities(map); }
      return true;
    }
  } catch (e) {
    console.error('Hesap kimliği yazılamadı:', e.message);
  }
  return null;
});

// Dönüş: { ok, slot, local } — kod bu cihazın kendi hesabıysa yerel slot,
// daha önce eklenmişse aynı slot döner; aksi halde yeni slot ayrılır.
ipcMain.handle('import-account-code', (event, code) => {
  if (!isMainWindowSender(event)) return { ok: false, error: 'invalid' };
  const parsed = parseAccountCode(code);
  if (!parsed) return { ok: false, error: 'invalid' };
  if (parsed.deviceId === deriveDeviceId(loadOrCreateDeviceSecret())) {
    return { ok: true, slot: parsed.slot, local: true };
  }
  // TS2: kodun taşıdığı yedek anahtarı (kaynak cihazdaki güncel K) yazılır.
  const storeKey = () => {
    if (!parsed.backupKey) return;
    try {
      const keys = loadBackupKeys();
      keys[accountRefOf(parsed.deviceId, parsed.slot)] = parsed.backupKey;
      saveBackupKeys(keys);
    } catch (e) { console.error('Yedek anahtarı yazılamadı:', e.message); }
  };
  const map = loadImportedAccounts();
  const existing = Object.keys(map).find(k => map[k] === parsed.code);
  if (existing) { storeKey(); return { ok: true, slot: parseInt(existing, 10), local: false, backupKey: !!parsed.backupKey }; }
  let slot = IMPORTED_SLOT_BASE;
  while (map[String(slot)]) slot++;
  map[String(slot)] = parsed.code;
  try { saveImportedAccounts(map); } catch (e) { return { ok: false, error: 'storage' }; }
  storeKey();
  return { ok: true, slot, local: false, backupKey: !!parsed.backupKey };
});

ipcMain.handle('forget-imported-account', (event, slot) => {
  if (!isMainWindowSender(event) || !Number.isInteger(slot) || slot < IMPORTED_SLOT_BASE) return false;
  const map = loadImportedAccounts();
  if (!map[String(slot)]) return false;
  const parsed = parseAccountCode(map[String(slot)]);
  delete map[String(slot)];
  try { saveImportedAccounts(map); } catch (e) { return false; }
  // Bu cihazdan çıkış yaptırılan hesabın yedek anahtarı da burada kalmasın.
  if (parsed) {
    try {
      const keys = loadBackupKeys();
      const ref = accountRefOf(parsed.deviceId, parsed.slot);
      if (keys[ref]) { delete keys[ref]; saveBackupKeys(keys); }
    } catch (e) {}
  }
  return true;
});

ipcMain.handle('start-cloudflared', async (event, port) => {
  if (!isMainWindowSender(event) || !Number.isInteger(port) || port < 1 || port > 65535) {
    throw new Error('Geçersiz yerel port');
  }
  if (cloudflaredProcess) return null;
  return new Promise((resolve, reject) => {
    const exePath = path.join(app.getAppPath(), 'vendor', 'cloudflared', 'cloudflared.exe');
    cloudflaredProcess = spawn(exePath, ['tunnel', '--url', `localhost:${port}`]);

    cloudflaredProcess.stderr.on('data', (data) => {
      const output = data.toString();
      const match = output.match(/https:\/\/(.*?)\.trycloudflare\.com/);
      if (match && match[1]) {
        resolve(match[1]);
      }
    });

    cloudflaredProcess.on('error', (err) => {
      reject(err);
    });

    setTimeout(() => {
      reject(new Error("Cloudflare tünel adresi oluşturulamadı."));
    }, 15000);
  });
});

ipcMain.on('stop-cloudflared', (event) => {
  if (!isMainWindowSender(event)) return;
  if (cloudflaredProcess) {
    cloudflaredProcess.kill();
    cloudflaredProcess = null;
  }
});

// Custom titlebar handlers
ipcMain.on('window-min', (event) => {
  if (!isMainWindowSender(event)) return;
  if (mainWindow) mainWindow.minimize();
});
ipcMain.on('window-max', (event) => {
  if (!isMainWindowSender(event)) return;
  if (mainWindow) {
    if (mainWindow.isMaximized()) {
      mainWindow.unmaximize();
    } else {
      mainWindow.maximize();
    }
  }
});
ipcMain.on('window-close', (event) => {
  if (!isMainWindowSender(event)) return;
  if (mainWindow) mainWindow.close();
});
function forceQuit() {
  // İndirilmiş bir güncelleme varsa: electron-updater "çıkışta kur"u app'in
  // 'quit' olayına bağlıyor, ama aşağıdaki app.exit()+process.exit() o olay
  // gelmeden süreci bitiriyordu — tepsiden "Tamamen Çıkış" yapan kullanıcıda
  // güncelleme hiç kurulmuyordu. Bu durumda sessiz kurulumu doğrudan başlat;
  // normal çıkış (will-quit) temizliği yapar. Takılırsa 8 sn sonra zorla çık.
  if (autoUpdater && updateStatus.state === 'downloaded' && !forceQuit.installing) {
    forceQuit.installing = true;
    isQuitting = true;
    try {
      autoUpdater.quitAndInstall(true, false);
      setTimeout(forceQuit, 8000);
      return;
    } catch (e) {
      console.warn('Güncelleme çıkışta kurulamadı:', e && e.message);
    }
  }
  if (cloudflaredProcess) {
    try { cloudflaredProcess.kill(); } catch (e) {}
  }
  if (discoveryInterval) clearInterval(discoveryInterval);
  if (discoverySocket) { try { discoverySocket.close(); } catch (e) {} }
  if (global.myAppLock) { try { fs.closeSync(global.myAppLock); } catch(e) {} }
  try { if (!isSecondInstance && fs.existsSync(lockFile)) fs.unlinkSync(lockFile); } catch(e) {}
  
  app.exit(0);
  process.exit(0);
}

ipcMain.on('app-quit-force', (event) => {
  if (!isMainWindowSender(event)) return;
  forceQuit();
});

// ---- OTOMATİK GÜNCELLEME (electron-updater + GitHub Releases) ----
// Paketli (kurulu) sürümde açılışta güncelleme denetlenir, varsa arka planda
// indirilir; renderer'a 'update-status' olaylarıyla durum bildirilir. Kurulum
// yalnızca kullanıcı ana menüdeki butona basınca yapılır (quitAndInstall).
// Dev modda (app.isPackaged=false) tamamen devre dışı — dev-app-update.yml yok.
let autoUpdater = null;
let updateStatus = { state: 'idle' };

function sendUpdateStatus(payload) {
  updateStatus = payload;
  if (mainWindow && !mainWindow.isDestroyed()) {
    try { mainWindow.webContents.send('update-status', payload); } catch (e) {}
  }
}

function setupAutoUpdater() {
  if (!app.isPackaged) return;
  try {
    ({ autoUpdater } = require('electron-updater'));
  } catch (e) {
    console.warn('electron-updater yüklenemedi:', e.message);
    return;
  }
  autoUpdater.autoDownload = true;
  autoUpdater.autoInstallOnAppQuit = true; // buton kaçırılsa bile çıkışta kurulur
  autoUpdater.on('checking-for-update', () => sendUpdateStatus({ state: 'checking' }));
  autoUpdater.on('update-available', (info) => sendUpdateStatus({ state: 'downloading', version: info.version, percent: 0 }));
  autoUpdater.on('update-not-available', () => sendUpdateStatus({ state: 'none' }));
  autoUpdater.on('download-progress', (p) => sendUpdateStatus({ state: 'downloading', percent: Math.round(p.percent || 0) }));
  autoUpdater.on('update-downloaded', (info) => sendUpdateStatus({ state: 'downloaded', version: info.version }));
  autoUpdater.on('error', (err) => sendUpdateStatus({ state: 'error', message: (err && err.message || '').slice(0, 200) }));
  autoUpdater.checkForUpdates().catch(() => {});
  // Uygulama açık kaldıkça 4 saatte bir yeniden denetle.
  setInterval(() => { autoUpdater.checkForUpdates().catch(() => {}); }, 4 * 3600 * 1000);
}

ipcMain.handle('update-check', async (event) => {
  if (!isMainWindowSender(event)) return { state: 'denied' };
  if (!autoUpdater) return { state: app.isPackaged ? 'error' : 'dev' };
  try { await autoUpdater.checkForUpdates(); } catch (e) {}
  return updateStatus;
});
ipcMain.handle('update-get-status', (event) => {
  if (!isMainWindowSender(event)) return { state: 'denied' };
  return autoUpdater ? updateStatus : { state: app.isPackaged ? 'idle' : 'dev' };
});
ipcMain.on('update-install', (event) => {
  if (!isMainWindowSender(event)) return;
  if (!autoUpdater) return;
  // close→tray davranışı quitAndInstall'un pencereyi kapatmasını engellemesin.
  isQuitting = true;
  autoUpdater.quitAndInstall(true, true); // sessiz kur + otomatik yeniden başlat
});

ipcMain.handle('get-sources', async (event) => {
  if (!isMainWindowSender(event)) return [];
  try {
    const sources = await desktopCapturer.getSources({
      types: ['window', 'screen'],
      thumbnailSize: { width: 320, height: 180 }
    });
    return sources.map(s => ({
      id: s.id,
      name: s.name,
      thumbnail: s.thumbnail.toDataURL()
    }));
  } catch (e) {
    return [];
  }
});
ipcMain.on('start-discovery', (event, payload = {}) => {
  if (!isMainWindowSender(event)) return;
  const peerId = boundedString(payload.peerId, 128);
  const name = boundedString(payload.name, 120);
  const room = boundedString(payload.room, 128);
  if (!peerId || !name || !room) return;
  currentRoom = room;
  currentName = name;
  startDiscovery(peerId, name);
});

ipcMain.on('stop-discovery', (event) => {
  if (!isMainWindowSender(event)) return;
  if (discoveryInterval) { clearInterval(discoveryInterval); discoveryInterval = null; }
  if (discoverySocket) { try { discoverySocket.close(); } catch (e) {} discoverySocket = null; }
});

ipcMain.on('send-udp-signal', (event, payload = {}) => {
  if (!isMainWindowSender(event)) return;
  const { ip, signal } = payload;
  if (!validIPv4(ip) || !signal || typeof signal !== 'object' || Array.isArray(signal)) return;
  if (!discoverySocket || !myPeerId) return;
  const msg = Buffer.from(JSON.stringify({
    id: myPeerId,
    name: currentName,
    room: currentRoom,
    type: 'signal',
    signal: signal
  }));
  if (msg.length > 60 * 1024) return;
  try {
    discoverySocket.send(msg, 0, msg.length, DISCOVERY_PORT, ip);
  } catch (e) {}
});

ipcMain.on('direct-connect', (event, ip) => {
  if (!isMainWindowSender(event) || !validIPv4(ip)) return;
  if (!discoverySocket || !myPeerId) return;
  const msg = Buffer.from(JSON.stringify({
    id: myPeerId,
    name: currentName,
    room: currentRoom,
    timestamp: Date.now()
  }));
  try {
    discoverySocket.send(msg, 0, msg.length, DISCOVERY_PORT, ip);
    console.log(`📡 Direct UDP ping sent to ${ip}`);
  } catch (e) {
    console.error('Direct connect error:', e);
  }
});

// --- Bas-Konuş: uiohook ile basma + BIRAKMA ---------------------------------
// globalShortcut yalnızca basmayı bildirir (bırakma olayı yoktur) ve tuşu tüm
// sistemde yutar: SkyBuddi arka plandayken tuş bırakılınca mikrofon açık
// kalıyor, Space atanmışsa başka uygulamalarda boşluk yazılamıyordu. uiohook
// varsa tuş yutulmadan izlenir: ilk basışta 'ptt-trigger' {source:'hook'},
// bırakınca 'ptt-release' gönderilir (otomatik tekrarlar yok sayılır).
// uiohook yoksa ya da tuş eşlenemezse eski globalShortcut yoluna düşülür.
const PTT_HOOK_KEYS = (() => {
  let K = null;
  try { K = require('uiohook-napi').UiohookKey; } catch (e) { return {}; }
  const map = {
    Space: K.Space, Enter: K.Enter, NumpadEnter: K.NumpadEnter, Tab: K.Tab, Backspace: K.Backspace,
    Delete: K.Delete, Insert: K.Insert, Home: K.Home, End: K.End, PageUp: K.PageUp, PageDown: K.PageDown,
    ArrowUp: K.ArrowUp, ArrowDown: K.ArrowDown, ArrowLeft: K.ArrowLeft, ArrowRight: K.ArrowRight,
    Minus: K.Minus, Equal: K.Equal, BracketLeft: K.BracketLeft, BracketRight: K.BracketRight,
    Backslash: K.Backslash, Semicolon: K.Semicolon, Quote: K.Quote, Comma: K.Comma, Period: K.Period,
    Slash: K.Slash, Backquote: K.Backquote, CapsLock: K.CapsLock,
    // Kancanın tanımadığı tuş globalShortcut yedeğine düşer; orada tuş
    // bırakma olayı yoktur. Bas-Konuş'ta sık seçilen tuşlar da kancadan geçsin.
    NumpadMultiply: K.NumpadMultiply, NumpadAdd: K.NumpadAdd, NumpadSubtract: K.NumpadSubtract,
    NumpadDecimal: K.NumpadDecimal, NumpadDivide: K.NumpadDivide,
    ScrollLock: K.ScrollLock, PrintScreen: K.PrintScreen, NumLock: K.NumLock, Escape: K.Escape
  };
  for (let c = 65; c <= 90; c++) { const l = String.fromCharCode(c); map['Key' + l] = K[l]; }
  for (let d = 0; d <= 9; d++) { map['Digit' + d] = K[d]; map['Numpad' + d] = K['Numpad' + d]; }
  for (let f = 1; f <= 24; f++) map['F' + f] = K['F' + f];
  Object.keys(map).forEach(k => { if (typeof map[k] !== 'number') delete map[k]; });
  return map;
})();
let pttHook = null; // { keycode, ctrl, alt, shift, down }
function pttHookKeydown(e) {
  if (!pttHook || e.keycode !== pttHook.keycode) return;
  if (pttHook.down) return; // basılı tutarken gelen otomatik tekrar
  if (!!e.ctrlKey !== pttHook.ctrl || !!e.altKey !== pttHook.alt || !!e.shiftKey !== pttHook.shift) return;
  pttHook.down = true;
  if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send('ptt-trigger', { source: 'hook' });
}
function pttHookKeyup(e) {
  if (!pttHook || e.keycode !== pttHook.keycode || !pttHook.down) return;
  pttHook.down = false;
  if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send('ptt-release', { source: 'hook' });
}
function stopPttHook() {
  if (!pttHook) return;
  try {
    uIOhook.removeListener('keydown', pttHookKeydown);
    uIOhook.removeListener('keyup', pttHookKeyup);
  } catch (e) {}
  const wasDown = pttHook.down;
  pttHook = null;
  releaseInputHook('ptt');
  if (wasDown && mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send('ptt-release', { source: 'hook' });
}
function startPttHook(binding) {
  stopPttHook();
  if (!uIOhook || !binding || typeof binding.code !== 'string') return false;
  const keycode = PTT_HOOK_KEYS[binding.code];
  if (typeof keycode !== 'number') return false;
  if (!acquireInputHook('ptt')) return false;
  pttHook = { keycode, ctrl: !!binding.ctrl, alt: !!binding.alt, shift: !!binding.shift, down: false };
  uIOhook.on('keydown', pttHookKeydown);
  uIOhook.on('keyup', pttHookKeyup);
  return true;
}

ipcMain.on('register-ptt', (event, key, binding) => {
  if (!isMainWindowSender(event) || typeof key !== 'string' || key.length > 64) return;
  globalShortcut.unregisterAll();
  if (startPttHook(binding && typeof binding === 'object' ? binding : null)) {
    // Kanca yolu: tuş yutulmaz, globalShortcut kaydı yapılmaz.
    syncControlKillSwitch();
    return;
  }
  // Tuş artık kullanıcı tarafından yeniden atanabiliyor (Ayarlar → Kısayollar).
  // Geçersiz/başka uygulamaca kapılmış bir accelerator gelirse register() atar
  // ya da false döner; her iki durumda Space'e düşülür ki bas-konuş ölmesin.
  const fire = () => {
    if (mainWindow && !mainWindow.isDestroyed()) {
      mainWindow.webContents.send('ptt-trigger');
    }
  };
  const tryRegister = (accelerator) => {
    if (!accelerator) return false;
    try {
      return globalShortcut.register(accelerator, fire) !== false;
    } catch (e) {
      console.error('PTT kayıt hatası:', accelerator, e);
      return false;
    }
  };
  const requested = key || 'Space';
  if (!tryRegister(requested) && requested !== 'Space') {
    console.warn('PTT kısayolu kaydedilemedi, Space kullanılıyor:', requested);
    tryRegister('Space');
  }
  // unregisterAll kill-switch'i de sildiği için geri yükle
  syncControlKillSwitch();
});
ipcMain.on('unregister-ptt', (event) => {
  if (!isMainWindowSender(event)) return;
  stopPttHook();
  globalShortcut.unregisterAll();
  // unregisterAll kill-switch'i de sildiği için geri yükle
  syncControlKillSwitch();
});

// Bildirim penceresi şeffaf ve hep üstte; notification.html kartı 3 sn sonra
// yalnızca CSS ile gizliyor. Pencere açık kalırsa ekranın sağ altında görünmez
// bir alan kalıcı olarak üstte durur — bu yüzden kart kaybolunca pencere de
// gizlenir (3 sn gösterim + 0.4 sn çıkış animasyonu + pay).
const NOTIFICATION_HIDE_MS = 3600;
let notificationHideTimer = null;
ipcMain.on('notify', (event, payload = {}) => {
  if (!isMainWindowSender(event)) return;
  const title = boundedString(payload.title, 200);
  const body = boundedString(payload.body, 2_000);
  if (!title || !body) return;
  try {
    if (notificationWindow && !notificationWindow.isDestroyed()) {
      notificationWindow.showInactive();
      notificationWindow.webContents.send('show-notification', { title, body });
      clearTimeout(notificationHideTimer);
      notificationHideTimer = setTimeout(() => {
        try { if (notificationWindow && !notificationWindow.isDestroyed()) notificationWindow.hide(); } catch (e) {}
      }, NOTIFICATION_HIDE_MS);
    }
  } catch (e) {}
});

// Not: tray-action-show / tray-action-quit dinleyicileri whenReady içinde
// kayıtlı (tray kurulumuyla birlikte); burada ikinci kez kaydedilmemeli.

// GÜVENLİK — Denetim kill-switch'i: denetim aktifken Ctrl+X'e kısa aralıkla İKİ KEZ
// basılırsa denetim anında kapatılır. globalShortcut şart, çünkü denetim sırasında
// pencere odakta olmayabilir (karşı taraf tüm masaüstünü yönetiyor). Kısayol yalnızca
// denetim süresince kayıtlıdır; bu sürede tek Ctrl+X (kes) sistem genelinde yutulur —
// güvenlik için bilinçli ödünleşim. Karşı tarafın robotjs ile bastırdığı Ctrl+X de
// OS seviyesinde aynı kısayolu tetikler; bu da güvenli yönde (oturum kapanır).
const CTRL_KILL_ACCEL = 'CommandOrControl+X';
const CTRL_KILL_WINDOW_MS = 1500;
let ctrlKillLastPress = 0;

function syncControlKillSwitch() {
  if (remoteControlActive) {
    if (globalShortcut.isRegistered(CTRL_KILL_ACCEL)) return;
    ctrlKillLastPress = 0;
    try {
      globalShortcut.register(CTRL_KILL_ACCEL, () => {
        const now = Date.now();
        if (now - ctrlKillLastPress <= CTRL_KILL_WINDOW_MS) {
          setRemoteControlEnabled(false);
          console.log('Uzaktan kontrol: Ctrl+X x2 kill-switch ile KAPATILDI');
          if (mainWindow && !mainWindow.isDestroyed()) {
            mainWindow.webContents.send('remote-control-killed');
          }
        } else {
          ctrlKillLastPress = now;
        }
      });
    } catch (e) {
      console.error('Kill-switch kayıt hatası:', e);
    }
  } else {
    try { globalShortcut.unregister(CTRL_KILL_ACCEL); } catch (e) {}
  }
}

ipcMain.on('set-remote-control', (event, active) => {
  if (!isMainWindowSender(event)) return;
  setRemoteControlEnabled(active);
  console.log('Uzaktan kontrol:', remoteControlActive ? 'AKTİF' : 'KAPALI');
});

ipcMain.on('update-control-pointer', (event, data) => {
  if (!isMainWindowSender(event)) return;
  if (!remoteControlActive) return;
  const point = validNormalizedPoint(data);
  if (!point) return;
  remoteParticipantPoint = {
    point,
    label: String(data.label || 'Kontrol eden').slice(0, 40),
    avatar: safeCursorAvatar(data.avatar)
  };
  if (remoteControlOwner === 'host') renderCursorForOwner();
});

ipcMain.handle('set-control-owner', (event, requestedOwner) => {
  if (!isMainWindowSender(event)) return { owner: 'host', hostPoint: normalizePrimaryPoint() };
  if (!remoteControlActive) return { owner: 'host', hostPoint: normalizePrimaryPoint() };
  if (requestedOwner === 'remote') {
    hostPassivePoint = normalizePrimaryPoint();
    remoteControlOwner = 'remote';
  } else {
    releaseRemoteHeldInput();
    remoteControlOwner = 'host';
  }
  renderCursorForOwner();
  return { owner: remoteControlOwner, hostPoint: hostPassivePoint };
});

ipcMain.on('remote-input', (event, data) => {
  if (!isMainWindowSender(event) || !data || typeof data !== 'object') return;
  if (!remoteControlActive || remoteControlOwner !== 'remote') return;
  data = sanitizeRemoteInput(data);
  if (!data) return;

  if (!robot) {
    // Fallback to Electron's native webContents.sendInputEvent if robotjs is missing
    if (mainWindow && !mainWindow.isDestroyed()) {
      if (data.type === 'keydown' || data.type === 'keyup') {
        let keyCode = data.key;
        if (keyCode === 'Space') keyCode = 'Space';
        else if (keyCode === ' ') keyCode = 'Space';
        
        mainWindow.webContents.sendInputEvent({
          type: data.type === 'keydown' ? 'keyDown' : 'keyUp',
          keyCode: keyCode
        });
        
        if (data.type === 'keydown' && data.key.length === 1) {
          mainWindow.webContents.sendInputEvent({
            type: 'char',
            keyCode: data.key
          });
        }
      } else if (data.type === 'mousemove' || data.type === 'mousedown' || data.type === 'mouseup') {
        const bounds = mainWindow.getContentBounds();
        const x = Math.round(data.x * bounds.width);
        const y = Math.round(data.y * bounds.height);
        let evType = 'mouseMove';
        if (data.type === 'mousedown') evType = 'mouseDown';
        if (data.type === 'mouseup') evType = 'mouseUp';
        
        let button = 'left';
        if (data.button === 2) button = 'right';
        else if (data.button === 1) button = 'middle';
        
        mainWindow.webContents.sendInputEvent({
          type: evType,
          x: x,
          y: y,
          button: button,
          clickCount: 1
        });
      } else if (data.type === 'scroll') {
        mainWindow.webContents.sendInputEvent({
          type: 'mouseWheel',
          x: 0, y: 0,
          deltaX: data.deltaX || 0,
          deltaY: data.deltaY || 0
        });
      }
    }
    return;
  }

  const displayBounds = getControlBounds();
  const { width: sw, height: sh, x: displayX, y: displayY } = displayBounds;

  try {
    if (data.type === 'mousemove' || data.type === 'mousedown' || data.type === 'mouseup' || data.type === 'click') {
      const x = displayX + Math.max(0, Math.min(sw - 1, Math.round(data.x * sw)));
      const y = displayY + Math.max(0, Math.min(sh - 1, Math.round(data.y * sh)));
      remoteMoveGuard = { x: data.x, y: data.y, until: Date.now() + 90 };
      robot.moveMouse(x, y);

      if (data.type === 'mousedown') {
        remoteInjectionUntil = Date.now() + 180;
        robot.mouseToggle('down', mapButton(data.button));
        remoteHeldButtons.add(mapButton(data.button));
      }
      else if (data.type === 'mouseup') {
        robot.mouseToggle('up', mapButton(data.button));
        remoteHeldButtons.delete(mapButton(data.button));
      }
      else if (data.type === 'click') {
        remoteInjectionUntil = Date.now() + 180;
        robot.mouseClick(mapButton(data.button));
      }
    } else if (data.type === 'keydown' || data.type === 'keyup') {
      const key = normalizeKey(data.key);
      if (key) {
        robot.keyToggle(key, data.type === 'keydown' ? 'down' : 'up');
        if (data.type === 'keydown') remoteHeldKeys.add(key); else remoteHeldKeys.delete(key);
      }
    } else if (data.type === 'scroll') {
      robot.scrollMouse(data.deltaX || 0, data.deltaY || 0);
    }
  } catch (e) {
    console.error('Input hatası:', e);
  }
});

function mapButton(b) {
  if (b === 2) return 'right';
  if (b === 1) return 'middle';
  return 'left';
}

function normalizeKey(key) {
  if (!key) return null;
  const map = {
    'Enter': 'enter', 'Backspace': 'backspace', 'Tab': 'tab',
    'Escape': 'escape', ' ': 'space', 'Space': 'space',
    'ArrowUp': 'up', 'ArrowDown': 'down', 'ArrowLeft': 'left', 'ArrowRight': 'right',
    'Shift': 'shift', 'Control': 'control', 'Alt': 'alt', 'Meta': 'command',
    'CapsLock': 'capslock', 'Delete': 'delete', 'Insert': 'insert',
    'Home': 'home', 'End': 'end', 'PageUp': 'pageup', 'PageDown': 'pagedown',
    'PrintScreen': 'printscreen'
  };
  if (map[key]) return map[key];
  // robotjs yalnızca küçük harfli adları tanır: F1..F12 → f1..f12.
  if (/^F([1-9]|1[0-2])$/.test(key)) return key.toLowerCase();
  // Tek karakterli ASCII tuşlar; ş/ğ gibi robotjs'in tanımadığı karakterler
  // ve bilinmeyen çok harfli adlar gönderilmez (her seferinde hata atıyordu).
  if (key.length === 1 && key.charCodeAt(0) >= 32 && key.charCodeAt(0) < 127) return key.toLowerCase();
  return null;
}

// Davet bağlantısını renderer'a teslim eder (pencere hazır değilse bekletir).
function deliverDeepLink(link) {
  pendingDeepLink = link;
  if (!mainWindow || mainWindow.isDestroyed()) return;
  try {
    if (mainWindow.isMinimized()) mainWindow.restore();
    if (!mainWindow.isVisible()) mainWindow.show();
    mainWindow.focus();
    mainWindow.webContents.send('deep-link', link);
  } catch (e) {}
}

ipcMain.handle('take-deep-link', (event) => {
  if (!isMainWindowSender(event)) return null;
  const link = pendingDeepLink;
  pendingDeepLink = null;
  return link;
});

// Windows görev çubuğunda uygulamayı electron.exe'den ayrı tanıt; geliştirme
// modunda (npm start) Electron atom simgesi yerine pencere simgesi görünsün.
if (process.platform === 'win32') app.setAppUserModelId('com.TeamSync.voice');

app.whenReady().then(async () => {
  // Davet bağlantısıyla açılan ikinci örnek: bağlantıyı çalışan örneğe verip
  // kapanır (yoksa bu örnek bağlantıyı kendisi açar).
  if (isSecondInstance && pendingDeepLink && await deepLink.forwardToPrimary(pendingDeepLink)) {
    app.exit(0);
    return;
  }
  if (!isSecondInstance) {
    deepLink.listen(deliverDeepLink);
    deepLink.register(app);
  }

  // İLK İŞ: DNS. Bundan sonraki her ad çözümlemesi (Supabase, sinyalleşme
  // broker'ı, CDN'ler ve WebRTC'nin TURN hostları) seçili yoldan gider.
  applyDnsSettings();

  // Kilit ekranı / uyku: durum sistemi bunlarla anında "Boşta"ya geçer.
  ['lock-screen', 'unlock-screen', 'suspend', 'resume'].forEach(name => {
    try { powerMonitor.on(name, () => forwardPowerEvent(name)); } catch (e) {}
  });

  // "Oynuyor" algılayıcısı: Steam/Epic kütüphanesi + bilinen oyunlar listesi.
  try {
    require('./electron/activity-detector').initActivityDetector({
      app, ipcMain, powerMonitor,
      getWindow: () => mainWindow,
      isMainWindowSender
    });
  } catch (e) {
    console.warn('Oyun algılayıcı yüklenemedi:', e.message);
  }

  app.userAgentFallback = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36';
  const { session } = require('electron');
  session.defaultSession.webRequest.onBeforeSendHeaders(
    { urls: ['*://*.youtube.com/*', '*://*.ytimg.com/*'] },
    (details, callback) => {
      details.requestHeaders['Referer'] = 'https://www.youtube.com/';
      details.requestHeaders['Origin'] = 'https://www.youtube.com';
      callback({ requestHeaders: details.requestHeaders });
    }
  );

  // Reklam engelleme kuralı (Ortak Tarayıcı'da reklamları bloklamak için)
  try {
    const { ElectronBlocker } = require('@ghostery/adblocker-electron');
    const fetch = require('cross-fetch');
    ElectronBlocker.fromPrebuiltAdsAndTracking(fetch).then((blocker) => {
      // disable cosmetic filtering to avoid session.registerPreloadScript missing error
      if (blocker.config) {
        blocker.config.loadCosmeticFilters = false;
      } else {
        blocker.config = { loadCosmeticFilters: false, loadNetworkFilters: true };
      }
      blocker.enableBlockingInSession(session.defaultSession);
      // Ortak Tarayıcı webview'i AYRI bir oturumda yaşıyor (persist:teamsync-ai).
      // Engelleyici sadece defaultSession'a takılıydı; webview'deki YouTube
      // reklamları bu yüzden ağ seviyesinde HİÇ engellenmiyordu.
      try {
        blocker.enableBlockingInSession(session.fromPartition('persist:teamsync-ai'));
      } catch (e) {
        console.warn('Adblocker webview oturumuna takılamadı:', e.message);
      }
      console.log("Adblocker ağı seviyesinde başarıyla aktif edildi.");
    }).catch((err) => {
      console.error('Adblocker yüklenirken hata oluştu:', err);
    });
  } catch (e) {
    console.warn('Adblocker modülü yüklenemedi, atlanıyor:', e.message);
  }

  // --- İNDİRMELER ---
  // Uygulamada hiç 'will-download' dinleyicisi yoktu; Electron bu durumda
  // kendi "Farklı Kaydet" penceresini açmaya çalışıyor ve çerçevesiz ana
  // pencerede bu iletişim kutusu kullanıcıya ulaşmıyordu — beyaz tahta PNG'si,
  // sohbet dosyaları ve ses kaydı sessizce hiçbir yere inmiyordu. Artık
  // dosyalar doğrudan Windows İndirilenler klasörüne yazılır (tarayıcı
  // davranışı) ve arayüze bildirilir.
  const downloadDir = () => {
    try { return app.getPath('downloads'); } catch (e) { return app.getPath('temp'); }
  };
  const uniqueDownloadPath = (name) => {
    const dir = downloadDir();
    const ext = path.extname(name);
    const base = path.basename(name, ext) || 'dosya';
    let candidate = path.join(dir, base + ext);
    let n = 1;
    while (fs.existsSync(candidate)) candidate = path.join(dir, `${base} (${n++})${ext}`);
    return candidate;
  };
  session.defaultSession.on('will-download', (event, item, webContents) => {
    let target;
    try {
      target = uniqueDownloadPath(item.getFilename() || 'dosya');
      item.setSavePath(target);
    } catch (e) {
      console.warn('İndirme yolu ayarlanamadı:', e.message);
      return;
    }
    item.once('done', (_e, state) => {
      if (!mainWindow || mainWindow.isDestroyed()) return;
      mainWindow.webContents.send('download-done', {
        ok: state === 'completed',
        path: target,
        name: path.basename(target)
      });
    });
  });
  // Bildirimdeki "Klasörü aç" için: yalnızca gerçekten var olan bir dosyayı
  // gösterir, keyfi yol açtırılamaz.
  ipcMain.on('show-in-folder', (event, filePath) => {
    if (!isMainWindowSender(event) || typeof filePath !== 'string') return;
    try { if (fs.existsSync(filePath)) shell.showItemInFolder(filePath); } catch (e) {}
  });

  // --- WEBRTC MEDYA VE EKRAN PAYLAŞIMI İZİNLERİ ---
  // Webview content uses a separate, sandboxed session and must never inherit
  // microphone, camera or display permissions from the application shell.
  const trustedMainContents = webContents => Boolean(mainWindow && !mainWindow.isDestroyed() && webContents === mainWindow.webContents);
  const trustedMainFrame = frame => Boolean(mainWindow && !mainWindow.isDestroyed() && frame === mainWindow.webContents.mainFrame);
  // 'clipboard-sanitized-write': navigator.clipboard.writeText/write (ID ve
  // resim kopyalama). Pano OKUMA izni bilerek verilmiyor.
  const MAIN_WINDOW_PERMISSIONS = ['media', 'display-capture', 'clipboard-sanitized-write'];
  session.defaultSession.setPermissionCheckHandler((webContents, permission) =>
    trustedMainContents(webContents) && MAIN_WINDOW_PERMISSIONS.includes(permission)
  );
  session.defaultSession.setPermissionRequestHandler((webContents, permission, callback) => {
    callback(trustedMainContents(webContents) && MAIN_WINDOW_PERMISSIONS.includes(permission));
  });

  ipcMain.on('set-screen-share-source', (event, id) => {
    if (!isMainWindowSender(event) || typeof id !== 'string' || id.length > 512) return;
    currentScreenShareSourceId = id;
  });

  session.defaultSession.setDisplayMediaRequestHandler((request, callback) => {
    desktopCapturer.getSources({ types: ['window', 'screen'] }).then((sources) => {
      const selectedSource = trustedMainFrame(request.frame)
        ? sources.find(s => s.id === currentScreenShareSourceId)
        : null;
      if (selectedSource) {
        if (selectedSource.id.startsWith('screen:')) {
          const selectedDisplay = screen.getAllDisplays().find(display => String(display.id) === String(selectedSource.display_id));
          sharedDisplayBounds = selectedDisplay ? selectedDisplay.bounds : screen.getPrimaryDisplay().bounds;
        } else {
          sharedDisplayBounds = screen.getPrimaryDisplay().bounds;
        }
        callback({ video: selectedSource, audio: 'loopback' });
      } else {
        callback();
      }
      currentScreenShareSourceId = null;
    }).catch(err => {
      console.error('Ekran kaynakları alınamadı:', err);
      callback();
    });
  });

  createWindow();
  setupAutoUpdater();

  tray = new Tray(nativeImage.createFromPath(path.join(__dirname, 'assets', 'icon.png')).resize({ width: 32, height: 32 })); // Bayrak üretilene dek logo
  tray.setToolTip('SkyBuddi');

  // Custom CSS Tray Menu Window
  trayMenuWindow = new BrowserWindow({
    width: 220,
    height: 100,
    show: false,
    frame: false,
    transparent: true,
    alwaysOnTop: true,
    skipTaskbar: true,
    resizable: false,
    webPreferences: {
      preload: path.join(__dirname, 'electron', 'preload-tray.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true
    }
  });
  trayMenuWindow.loadFile(path.join(__dirname, 'electron', 'tray-menu.html'));
  trayMenuWindow.on('blur', () => {
    trayMenuWindow.hide();
  });

  const showTrayMenu = () => {
    if (!tray || !trayMenuWindow) return;
    const bounds = tray.getBounds();
    const { width, height } = screen.getPrimaryDisplay().workAreaSize;
    let x = bounds.x - 110 + (bounds.width / 2);
    let y = bounds.y - 110;
    
    // Boundary checks
    if (x < 0) x = 0;
    if (x + 220 > width) x = width - 220;
    if (y < 0) y = bounds.y + bounds.height + 10;
    
    trayMenuWindow.setBounds({ x: Math.round(x), y: Math.round(y), width: 220, height: 100 });
    trayMenuWindow.show();
    trayMenuWindow.focus();
  };

  tray.on('click', showTrayMenu);
  tray.on('right-click', showTrayMenu);

  // Not: sistem tepsisinde eskiden burada üretilen kırmızı-yeşil "Osmanlı
  // bayrağı" ikonu tray oluşturulduktan hemen sonra üzerine yazılıyordu —
  // küçük boyutta bulanık/dağınık görünüyordu ve diğer uygulama ikonlarının
  // yanında düzensiz duruyordu. Kaldırıldı; tray artık kalıcı olarak temiz
  // uygulama logosunu (assets/icon.png) kullanıyor.

  ipcMain.on('tray-action-show', () => {
    if (mainWindow) {
      mainWindow.show();
      mainWindow.focus();
    }
    if (trayMenuWindow) trayMenuWindow.hide();
  });

  ipcMain.on('tray-action-quit', () => {
    forceQuit();
  });

  notificationWindow = new BrowserWindow({
    width: 350,
    height: 120,
    show: false,
    frame: false,
    transparent: true,
    alwaysOnTop: true,
    resizable: false,
    movable: false,
    skipTaskbar: true,
    focusable: false,
    webPreferences: {
      preload: path.join(__dirname, 'electron', 'preload-notification.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true
    }
  });

  // Bildirim tıklanabilir bir şey içermiyor; şeffaf pencere altındaki
  // uygulamaların tıklamalarını yutmasın.
  notificationWindow.setIgnoreMouseEvents(true);

  // Calculate position: bottom right corner, slightly above taskbar.
  // workArea'nın x/y'si de hesaba katılır (görev çubuğu solda/üstteyse
  // workAreaSize tek başına yanlış köşeyi verir).
  const primaryDisplay = screen.getPrimaryDisplay();
  const { x: workX, y: workY, width, height } = primaryDisplay.workArea;
  notificationWindow.setPosition(workX + width - 360, workY + height - 130);

  notificationWindow.loadFile(path.join(__dirname, 'electron', 'notification.html'));

  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});

// Gerçek çıkış isteği (güncelleme kurulumu dahil) close→tray engeline takılmasın.
app.on('before-quit', () => { isQuitting = true; });

app.on('will-quit', () => {
  setVoiceSessionActive(false);
  if (cloudflaredProcess) cloudflaredProcess.kill();
  stopPttHook();
  stopLocalInputHook();
  if (cursorOverlayWindow && !cursorOverlayWindow.isDestroyed()) cursorOverlayWindow.destroy();
  globalShortcut.unregisterAll();
  if (discoveryInterval) clearInterval(discoveryInterval);
  if (discoverySocket) {
    try { discoverySocket.close(); } catch (e) {}
  }
  
  if (global.myAppLock) {
    try { fs.closeSync(global.myAppLock); } catch (e) {}
  }

  if (!isSecondInstance) {
    try {
      if (fs.existsSync(lockFile)) {
        fs.unlinkSync(lockFile);
      }
    } catch (e) {}
  } else {
    try {
      const tempPath = app.getPath('userData');
      fs.rmSync(tempPath, { recursive: true, force: true });
    } catch (e) {}
  }
});

app.on('window-all-closed', () => {
  if (process.platform !== 'darwin') app.quit();
});

