const { contextBridge, ipcRenderer } = require('electron');
contextBridge.exposeInMainWorld('electronAPI', {
  startCloudflared: (port) => ipcRenderer.invoke('start-cloudflared', port),
  stopCloudflared: () => ipcRenderer.send('stop-cloudflared'),
  getLocalIPs: () => ipcRenderer.invoke('get-local-ips'),
  detectWarp: () => ipcRenderer.invoke('detect-warp'),
  startDiscovery: (peerId, name, room) => ipcRenderer.send('start-discovery', { peerId, name, room }),
  stopDiscovery: () => ipcRenderer.send('stop-discovery'),
  sendUDPSignal: (ip, signal) => ipcRenderer.send('send-udp-signal', { ip, signal }),
  onUDPSignal: (cb) => ipcRenderer.on('udp-signal', (_e, d) => cb(null, d)),
  directConnect: (ip) => ipcRenderer.send('direct-connect', ip),
  getSources: () => ipcRenderer.invoke('get-sources'),
  setScreenShareSource: (id) => ipcRenderer.send('set-screen-share-source', id),
  registerPTT: (key, binding) => ipcRenderer.send('register-ptt', key, binding),
  unregisterPTT: () => ipcRenderer.send('unregister-ptt'),
  onPTT: (cb) => ipcRenderer.on('ptt-trigger', (_e, d) => cb(null, d)),
  // uiohook ile algılanan tuş bırakma (pencere odakta değilken de).
  onPTTRelease: (cb) => ipcRenderer.on('ptt-release', (_e, d) => cb(null, d)),
  notify: (title, body) => ipcRenderer.send('notify', { title, body }),
  setRemoteControl: (active) => ipcRenderer.send('set-remote-control', active),
  updateControlPointer: (data) => ipcRenderer.send('update-control-pointer', data),
  setControlOwner: (owner) => ipcRenderer.invoke('set-control-owner', owner),
  onLocalControlTakeover: (cb) => ipcRenderer.on('local-control-takeover', (_event, data) => cb(data)),
  // Main süreç Ctrl+X x2 kill-switch ile denetimi kapattığında tetiklenir.
  onRemoteControlKilled: (cb) => ipcRenderer.on('remote-control-killed', (_e, d) => cb(null, d)),
  sendRemoteInput: (data) => ipcRenderer.send('remote-input', data),
  onPeerDiscovered: (cb) => ipcRenderer.on('peer-discovered', (_e, d) => cb(null, d)),
  loadAccounts: () => ipcRenderer.invoke('load-accounts'),
  saveAccounts: (accounts) => ipcRenderer.invoke('save-accounts', accounts),
  isSecondInstance: () => ipcRenderer.invoke('is-second-instance'),
  getDeviceCredentials: (slot) => ipcRenderer.invoke('get-device-credentials', slot),
  // Cihaz kimliği ve hesap giriş kodu (başka cihazdan aynı hesaba girmek için).
  getDeviceId: () => ipcRenderer.invoke('get-device-id'),
  getDeviceInfo: () => ipcRenderer.invoke('get-device-info'),
  getAccountCode: (slot) => ipcRenderer.invoke('get-account-code', slot),
  importAccountCode: (code) => ipcRenderer.invoke('import-account-code', code),
  // Ayarlar > Bağlantılar (js/net-settings.js)
  codeRotation: (slot, step) => ipcRenderer.invoke('code-rotation', slot, step),
  getAccountChannelKey: (slot) => ipcRenderer.invoke('get-account-channel-key', slot),
  // Mesaj yedeği anahtarı (js/msg-backup.js): op = 'get' | 'create' | 'set'
  backupKey: (slot, op, value, replace) => ipcRenderer.invoke('backup-key', slot, op, value, !!replace),
  // Hesap kimliği (ECDSA + ECDH özel anahtarları, DPAPI; js/space/crypto.js).
  accountIdentity: (fid, op, value) => ipcRenderer.invoke('account-identity', fid, op, value),
  netDnsCheck: () => ipcRenderer.invoke('net-dns-check'),
  forgetImportedAccount: (slot) => ipcRenderer.invoke('forget-imported-account', slot),
  getEnv: () => ipcRenderer.invoke('get-env'),
  windowMin: () => ipcRenderer.send('window-min'),
  windowMax: () => ipcRenderer.send('window-max'),
  toggleFullscreen: () => ipcRenderer.invoke('toggle-fullscreen'),
  windowClose: () => ipcRenderer.send('window-close'),
  onWindowVisibility: (cb) => ipcRenderer.on('window-visibility', (e, visible) => cb(visible)),
  // Pencere ön planda mı (odak/simge durumu). SADECE görsel işleri askıya almak
  // için; ses işleme yolu bu sinyalle asla durdurulmaz. 'window-visibility'den
  // ayrıdır: o kanal tray'e gizlenince webview sesini susturur.
  onWindowUiActive: (cb) => ipcRenderer.on('window-ui-active', (e, active) => cb(active)),
  // Sesli oturum başladı/bitti. Main süreç powerSaveBlocker'ı ve Windows
  // süreç önceliğini buna göre ayarlar (alt+tab'da ses bozulmasını önler).
  setVoiceSession: (active) => ipcRenderer.send('set-voice-session', active),
  appQuitForce: () => ipcRenderer.send('app-quit-force'),
  // Uygulama sürümü (package.json'dan). Başlangıç menüsünde gösterilir.
  getAppVersion: () => ipcRenderer.invoke('get-app-version'),
  // Donanım hızlandırma tercihi (buzlu cam / performans). Yeniden başlatınca etkin.
  getHardwareAcceleration: () => ipcRenderer.invoke('get-hardware-acceleration'),
  getEffectiveHardwareAcceleration: () => ipcRenderer.invoke('get-effective-hardware-acceleration'),
  setHardwareAcceleration: (enabled) => ipcRenderer.invoke('set-hardware-acceleration', enabled),
  // DNS sağlayıcısı (DoH). WARP/VPN bozuk yerel DNS'i devre dışı bırakmak için.
  // Değerler: 'cloudflare' | 'quad9' | 'google' | 'system'. Anında etkili.
  getDnsProvider: () => ipcRenderer.invoke('get-dns-provider'),
  setDnsProvider: (provider) => ipcRenderer.invoke('set-dns-provider', provider),
  // TEŞHİS: DIAG açık mı? ve canlı DOM'daki indirme butonlarını günlüğe gönder.
  diagEnabled: () => ipcRenderer.invoke('diag-enabled'),
  diagCapture: (info) => ipcRenderer.send('diag-capture', info),
  // Otomatik güncelleme (electron-updater). Durumlar: idle|dev|checking|
  // downloading|downloaded|none|error — bkz. main.js setupAutoUpdater.
  updateCheck: () => ipcRenderer.invoke('update-check'),
  updateGetStatus: () => ipcRenderer.invoke('update-get-status'),
  updateInstall: () => ipcRenderer.send('update-install'),
  onUpdateStatus: (cb) => ipcRenderer.on('update-status', (_e, status) => cb(status)),
  // Kişisel tema seçildiğinde pencerenin native arka planını da günceller
  // (frame:false olduğu için yeniden boyutlandırmada bu renk görünür).
  setWindowTheme: (theme, persist, customBg) => ipcRenderer.send('set-window-theme', theme, persist, customBg),
  // Tepsi menüsü + arka plan bildirimi ayrı pencerelerde çalıştığından dil
  // tercihini localStorage yerine IPC ile main sürecine de iletmemiz gerekir.
  setAppLanguage: (lang) => ipcRenderer.send('set-app-language', lang),
  // İndirmeler main süreçte İndirilenler klasörüne yazılır (bkz. main.js
  // will-download); arayüz sonucu buradan öğrenip bildirim gösterir.
  onDownloadDone: (cb) => ipcRenderer.on('download-done', (_e, info) => cb(info)),
  showInFolder: (filePath) => ipcRenderer.send('show-in-folder', filePath),
  // Durum sistemi: sistem boşta süresi (sn) ve kilit/uyku olayları.
  getSystemIdleTime: () => ipcRenderer.invoke('get-system-idle-time'),
  onPowerEvent: (cb) => ipcRenderer.on('power-event', (_e, name) => cb(name)),
  // teamsync://invite/... bağlantıları (sunucu davetleri)
  takeDeepLink: () => ipcRenderer.invoke('take-deep-link'),
  onDeepLink: (cb) => ipcRenderer.on('deep-link', (_e, link) => cb(link)),
  // Oyun etkinliği (Oynuyor): main süreçteki algılayıcı (electron/activity-detector.js).
  activityGetState: () => ipcRenderer.invoke('activity-get-state'),
  activitySetEnabled: (enabled) => ipcRenderer.invoke('activity-set-enabled', enabled),
  activityListRunning: () => ipcRenderer.invoke('activity-list-running'),
  activityAddCustom: (game) => ipcRenderer.invoke('activity-add-custom', game),
  activityRemoveCustom: (id) => ipcRenderer.invoke('activity-remove-custom', id),
  activitySetHidden: (id, hidden, name) => ipcRenderer.invoke('activity-set-hidden', id, hidden, name),
  activityRescan: () => ipcRenderer.invoke('activity-rescan'),
  onActivityChanged: (cb) => ipcRenderer.on('activity-changed', (_e, activity) => cb(activity)),
  onActivityState: (cb) => ipcRenderer.on('activity-state-changed', (_e, state) => cb(state))
});

