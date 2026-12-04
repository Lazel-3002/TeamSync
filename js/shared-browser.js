// Uzaktan gelen gezinmeleri güvenle uygular ve yankı (echo) döngüsünü kırar:
// zaten o adresteysek src'yi yeniden set etmeyiz (yoksa her sb-nav tam sayfa
// reload'a, her reload da yeni sb-nav'a dönüşüp sonsuz yenileme yaratıyordu).
function sbNormUrl(u) {
  return (u || '').replace(/\/+$/, '');
}

function sbCurrentUrl() {
  const wv = document.getElementById('sb-webview');
  if (!wv) return '';
  try { return (typeof wv.getURL === 'function' && wv.getURL()) || wv.src || ''; }
  catch (e) { return wv.src || ''; }
}

// Kapat'a basınca video arka planda çalmaya devam ediyordu: kart önce
// display:none oluyor, SONRA resetSharedBrowserState src'yi değiştirmeye
// çalışıyordu — gizlenmiş webview'de bu gezinme güvenilir değil ve sekme
// arka planda sesiyle birlikte yaşamaya devam edebiliyordu. Bu yüzden
// oynatmayı kart HÂLÂ görünürken, üç ayrı emniyetle durduruyoruz:
// sesi kapat + sayfadaki tüm medyayı boşalt + yüklemeyi durdur.
function sbStopPlayback() {
  const wv = document.getElementById('sb-webview');
  if (!wv) return;
  try { if (typeof wv.setAudioMuted === 'function') wv.setAudioMuted(true); } catch (e) {}
  try {
    // Tek seferlik pause yetmiyor: YouTube oynatıcısı boşaltılan <video>'yu
    // "takıldı" sanıp kendi kendine toparlıyor ve oynatmayı YENİDEN başlatıyordu
    // ("kapattım ama arka planda tekrar başladı"). Bu yüzden sayfa içinde hem
    // YouTube'un resmi API'siyle (pauseVideo) hem medya elemanlarıyla birkaç
    // saniye boyunca tekrar tekrar durduruyoruz — toparlanma her seferinde
    // yeniden ezilir; bu arada sbEnsureParked sayfadan tamamen çıkarır.
    wv.executeJavaScript(`(() => {
      const kill = () => {
        try {
          const p = document.getElementById('movie_player');
          if (p && typeof p.pauseVideo === 'function') p.pauseVideo();
        } catch (e) {}
        document.querySelectorAll('video,audio').forEach(m => {
          try { m.pause(); m.muted = true; m.removeAttribute('src'); m.load(); } catch (e) {}
        });
      };
      kill();
      [400, 1000, 2000, 3500, 5000].forEach(d => setTimeout(kill, d));
    })()`).catch(() => {});
  } catch (e) {}
  try { if (typeof wv.stop === 'function') wv.stop(); } catch (e) {}
}

// Kapatma sonrası webview'in GERÇEKTEN park sayfasına (duckduckgo) gittiğini
// doğrular. Gizli webview'de tek seferlik src ataması her zaman tutmuyor;
// sayfa YouTube'da kaldığı sürece oynatıcı videoyu diriltebiliyor. Park
// edilene kadar 1.2 sn arayla yeniden dener; kart bu arada yeniden açılırsa
// kullanıcıya karışmadan kendini iptal eder.
function sbEnsureParked(attempt) {
  const card = document.getElementById('sb-card');
  if (card && !card.classList.contains('hidden')) return; // tekrar açıldı, dokunma
  const wv = document.getElementById('sb-webview');
  if (!wv) return;
  let cur = '';
  try { cur = (typeof wv.getURL === 'function' && wv.getURL()) || wv.src || ''; }
  catch (e) { cur = wv.src || ''; }
  const parked = !cur || cur === 'about:blank' || /^https?:\/\/([^\/]*\.)?duckduckgo\.com/i.test(cur);
  if (parked) return;
  try { if (typeof wv.setAudioMuted === 'function') wv.setAudioMuted(true); } catch (e) {}
  try {
    wv.executeJavaScript(`document.querySelectorAll('video,audio').forEach(m => { try { m.pause(); m.muted = true; } catch (e) {} })`).catch(() => {});
  } catch (e) {}
  // Park hedefi bilerek about:blank, duckduckgo DEĞİL: uzak bir sitenin
  // yüklenmesi gecikebiliyor ve o gecikmiş yükleme, kullanıcı kartı yeniden
  // açıp başka sayfaya gittikten SONRA commit olup onun gezinmesini ezebiliyordu
  // (misafir yeniden katılınca duckduckgo'ya düşüyordu). about:blank anında
  // commit olur: sayfayı hem kesin öldürür hem böyle bir yarış bırakmaz.
  // Yeniden açılış zaten about:blank'i ele alıyor (host açarken duckduckgo'yu
  // kendisi yükler, misafir kurucunun adresine gider).
  try {
    if (typeof wv.loadURL === 'function') {
      const p = wv.loadURL('about:blank');
      if (p && p.catch) p.catch(() => {});
    } else {
      wv.src = 'about:blank';
    }
  } catch (e) {
    try { wv.src = 'about:blank'; } catch (e2) {}
  }
  if ((attempt || 0) < 8) setTimeout(() => sbEnsureParked((attempt || 0) + 1), 1200);
}

// Kapatırken susturulan webview sesini yeniden açar (kart tekrar açılınca)
function sbResumeAudio() {
  const wv = document.getElementById('sb-webview');
  if (!wv) return;
  try { if (typeof wv.setAudioMuted === 'function') wv.setAudioMuted(false); } catch (e) {}
}

// Webview'i doğrula-ve-yeniden-dene ile gezindirir. Kart display:none'dan
// yeni çıktığında webview guest'i yeniden bağlanır (re-attach) ve o penceredeki
// src ataması SESSİZCE kaybolur — guest, attribute'taki eski about:blank'i
// yükleyip üstüne biner (E2E'de yakalandı: misafir yeniden katılınca boş
// sayfada kalıyordu). Bu yüzden atamadan sonra kontrol edilir: webview hâlâ
// boşsa (hiç gezinmemiş) aynı adres tekrar denenir. Yönlendirme zincirlerine
// karışmamak için SADECE "hiç uygulanmadı" (boş/about:blank) durumunda
// yeniden denenir; bu arada başka bir gezinme istendiyse kendini iptal eder.
function sbNavigateWebview(url, attempt) {
  const wv = document.getElementById('sb-webview');
  if (!wv) return;
  state.sb.desiredUrl = url;
  try { wv.src = url; } catch (e) {}
  const n = attempt || 0;
  if (n >= 10) return;
  setTimeout(() => {
    if (state.sb.desiredUrl !== url) return; // daha yeni bir gezinme istendi
    const card = document.getElementById('sb-card');
    if (!card || card.classList.contains('hidden')) return; // kart kapandı
    let cur = '';
    try { cur = (typeof wv.getURL === 'function' && wv.getURL()) || ''; } catch (e) { cur = ''; }
    if (!cur || cur === 'about:blank') sbNavigateWebview(url, n + 1);
  }, 900);
}

function sbApplyRemoteNav(url) {
  if (!/^https?:\/\//i.test(url || '')) return; // javascript:/file: gibi şemaları asla yükleme
  const sbUrl = document.getElementById('sb-url');
  if (sbUrl && document.activeElement !== sbUrl) sbUrl.value = url;
  if (sbNormUrl(sbCurrentUrl()) === sbNormUrl(url)) return; // zaten oradayız
  state.sb.appliedRemoteUrl = url;
  state.sb.remoteNavTs = Date.now();
  sbNavigateWebview(url);
}

// ---- Yetkilendirme (kurucu + yetkili kullanıcılar) ----
// Kurucu (host) her zaman tam yetkilidir ve "Yetkilendir" butonuyla diğer
// katılımcılara etkileşim yetkisi verebilir. Yetkisi olmayanlar sayfayı
// sadece izler: tıklayamaz, yazamaz, gezinemez — ama kartı büyütüp
// küçültebilir ve kendi tarafında kapatabilir.
// Uzak bir video senkronu yerel videoyu gerçekten değiştirdiğinde bırakılan
// tek seferlik yankı jetonu: { paused, t, rate, wallTs } = komutun yarattığı
// beklenen durum. Yoklama döngüsü bir değişim gördüğünde bu fonksiyonu
// çağırır; değişim beklenen duruma uyuyorsa yankıdır (true) ve jeton
// tüketilir. Uymuyorsa (ör. senkrondan 300 ms sonra basılan duraklat) false
// döner ve değişim gerçek kullanıcı eylemi olarak yayınlanır. Jeton 4 sn
// sonra kendiliğinden düşer. Döngü riski yok: yankı yanlışlıkla bir kez
// yayınlansa bile karşı taraf zaten o durumda olduğundan uygulama no-op
// olur ya da kendi jetonuyla susturulur — zincir ilk adımda biter.
function sbConsumeRemoteEcho(vState, now) {
  const e = state.sb.remoteEcho;
  if (!e) return false;
  if (now - e.wallTs > 4000) { state.sb.remoteEcho = null; return false; }
  if (!!vState.paused !== e.paused) return false;
  const expectedT = e.paused ? e.t : e.t + ((now - e.wallTs) / 1000) * (e.rate || 1);
  if (Math.abs(vState.currentTime - expectedT) > 3.5) return false;
  state.sb.remoteEcho = null;
  return true;
}

function sbIsHost() {
  return !!state.sb.host && state.sb.host === state.myId;
}

function sbCanInteract() {
  // Oturum yokken (host bilinmiyor) kısıtlama uygulanmaz; kurucu hep serbest
  if (!state.sb.host || sbIsHost()) return true;
  return (state.sb.authorized || []).includes(state.myId);
}

function sbPeerCanInteract(peerId) {
  if (!state.sb.host) return true; // host henüz öğrenilmediyse eski davranış
  if (peerId === state.sb.host) return true;
  return (state.sb.authorized || []).includes(peerId);
}

// Yetki durumuna göre üst çubuğu ve webview kilidini günceller.
// Büyüt (sb-focus) ve Kapat (sb-close) bilerek HİÇ kilitlenmez:
// herkes videoyu büyütüp küçültebilmeli ve kendi kartını kapatabilmeli.
function sbUpdateControlsUI() {
  const isHost = sbIsHost();
  const can = sbCanInteract();

  const wrap = document.getElementById('sb-auth-wrap');
  if (wrap) wrap.style.display = isHost ? 'block' : 'none';
  if (!isHost) {
    const panel = document.getElementById('sb-auth-panel');
    if (panel) panel.classList.add('hidden');
  }

  ['sb-back', 'sb-forward', 'sb-refresh', 'sb-go'].forEach(id => {
    const btn = document.getElementById(id);
    if (btn) {
      btn.disabled = !can;
      btn.style.opacity = can ? '' : '0.35';
    }
  });
  const sbUrl = document.getElementById('sb-url');
  if (sbUrl) sbUrl.disabled = !can;

  const guard = document.getElementById('sb-guard');
  if (guard) guard.classList.toggle('hidden', can);
}

function sbBroadcastAuth() {
  state.sb.authTs = Date.now();
  broadcast({ type: 'sb-auth', list: (state.sb.authorized || []).slice(), ts: state.sb.authTs });
}

function sbRenderAuthPanel() {
  const panel = document.getElementById('sb-auth-panel');
  if (!panel) return;
  panel.innerHTML = '';

  const title = document.createElement('div');
  title.textContent = 'Yetkilendirme';
  title.style.cssText = 'font-size:12px; font-weight:bold; color:#a1a1aa; margin-bottom:8px; text-transform:uppercase; letter-spacing:0.5px;';
  panel.appendChild(title);

  if (state.peers.size === 0) {
    const empty = document.createElement('div');
    empty.textContent = 'Odada başka kimse yok';
    empty.style.cssText = 'font-size:13px; color:#71717a; padding:6px 0;';
    panel.appendChild(empty);
    return;
  }

  state.peers.forEach((peer, id) => {
    const isAuth = (state.sb.authorized || []).includes(id);
    const row = document.createElement('div');
    row.style.cssText = 'display:flex; align-items:center; justify-content:space-between; gap:10px; padding:6px 0; border-bottom:1px solid rgba(255,255,255,0.05);';

    const name = document.createElement('span');
    name.textContent = peer.name || 'Bilinmeyen';
    name.style.cssText = 'font-size:13px; color:#fff; overflow:hidden; text-overflow:ellipsis; white-space:nowrap;';

    const btn = document.createElement('button');
    btn.textContent = isAuth ? 'Yetkili' : 'Yetki Ver';
    btn.style.cssText = 'flex-shrink:0; font-size:12px; padding:4px 10px; border-radius:12px; border:none; cursor:pointer; color:#fff; background:' + (isAuth ? '#22c55e' : 'rgba(255,255,255,0.12)') + ';';
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      if (!sbIsHost()) return;
      if (!Array.isArray(state.sb.authorized)) state.sb.authorized = [];
      if (isAuth) {
        state.sb.authorized = state.sb.authorized.filter(x => x !== id);
        showToast((peer.name || '') + ' yetkisi alındı', 'warn');
      } else {
        state.sb.authorized.push(id);
        showToast((peer.name || '') + ' yetkilendirildi', 'info');
      }
      sbBroadcastAuth();
      sbRenderAuthPanel();
    });

    row.appendChild(name);
    row.appendChild(btn);
    panel.appendChild(row);
  });
}

// Kurucu ayrıldığında oturum HERKES için kapanmaz: yetkililer arasından
// deterministik-rastgele biri yeni kurucu seçilir (tohum = ayrılanın id'si,
// böylece tüm istemciler AYNI kişiyi seçer). Hiç yetkili kalmadıysa odadaki
// herkes aday olur ki kimse atılmasın. Yeni kurucu hemen sb-state yayınlar;
// olası bir görüş ayrılığı da mevcut çift-host çözümüyle kendini onarır.
function sbHandleHostLeft(departedId) {
  if (state.sb.host !== departedId) return;
  state.sb.authorized = (state.sb.authorized || []).filter(id => id !== departedId);

  const connected = (id) => id === state.myId || state.peers.has(id);
  let candidates = state.sb.authorized.filter(connected);
  if (!candidates.length) {
    candidates = [state.myId, ...state.peers.keys()].filter(connected);
  }
  if (!candidates.length) {
    state.sb.host = null;
    sbUpdateControlsUI();
    return;
  }

  candidates.sort();
  let h = 0;
  const seed = String(departedId);
  for (let i = 0; i < seed.length; i++) h = (h * 31 + seed.charCodeAt(i)) >>> 0;
  const successor = candidates[h % candidates.length];

  state.sb.host = successor;
  if (!state.sb.startedAt) state.sb.startedAt = Date.now();

  if (successor === state.myId) {
    const card = document.getElementById('sb-card');
    if (card && !card.classList.contains('hidden') && state.sb.joinedActivity) {
      showToast('Kurucu ayrıldı — Ortak Tarayıcı\'nın yeni kurucusu sensin', 'info');
      broadcast({ type: 'sb-state', host: state.myId, startedAt: state.sb.startedAt, url: sbCurrentUrl(), auth: (state.sb.authorized || []).slice() });
    }
  } else if (state.sb.joinedActivity) {
    const p = state.peers.get(successor);
    showToast('Kurucu ayrıldı — yeni kurucu: ' + (p && p.name ? p.name : 'seçildi'), 'info');
  }
  sbUpdateControlsUI();
}

function initSharedBrowser() {
  document.getElementById('act-sb').addEventListener('click', () => {
    document.getElementById('activities-modal').classList.add('hidden');
    const sbCard = document.getElementById('sb-card');

    if (state.sb.host && state.sb.host !== state.myId) {
      // Misafir: ev sahibinin tarayıcısına katıl. Kartı burada da görünür yap;
      // eskiden sb-start mesajı beklenirdi ve kaybolursa misafir hiçbir şey görmezdi.
      const btn = sbCard.querySelector('.inactive-overlay button');
      if (btn) { btn.click(); return; }
      closeAllCards(false, 'sb-card');
      state.sb.joinedActivity = true;
      sbCard.classList.remove('hidden');
      makeCardFocusable(sbCard);
      if (!focusedCard) toggleFocus(sbCard);
      sbResumeAudio();
      if (state.sb.lastUrl) sbApplyRemoteNav(state.sb.lastUrl);
      sbUpdateControlsUI();
      // Katılır katılmaz kurucudan anlık pozisyon iste: kurucu 30. saniyedeyse
      // misafir de videoya 30. saniyeden başlasın (3 sn'lik rutin beklemeden)
      broadcast({ type: 'sb-sync-req' });
      return;
    }

    closeAllCards(false, 'sb-card'); // ALWAYS CLOSE ALL CARDS FIRST TO AVOID OVERLAP
    state.sb.joinedActivity = true;
    sbCard.classList.remove('hidden');
    makeCardFocusable(sbCard);
    if (!focusedCard) toggleFocus(sbCard);
    sbResumeAudio();

    // İzleyici (spectate) modu kaldırıldı: katılan herkes tıklayıp gezinebilir.
    state.sb.host = state.myId;
    state.sb.startedAt = Date.now();
    // Yeni oturum: yetki listesi sıfırdan başlar, sadece kurucu tam yetkili
    state.sb.authorized = [];
    state.sb.authTs = Date.now();
    sbUpdateControlsUI();
    // webview'in HTML'de statik bir src'si YOK (bkz. sbWebview.src atamasının
    // hemen altındaki not): kartı ilk kez açan host için varsayılan sayfayı
    // burada, kontrollü bir şekilde biz yüklüyoruz. Statik src eskiden
    // sayfa daha DOM'a girer girmez gerçek bir internet isteği başlatıyordu;
    // biri (host ya da misafir) bu iç yükleme daha bitmeden webview'e farklı
    // bir adrese gitmesini söylerse, gecikmiş "duckduckgo tamamlandı" olayı
    // az sonra bizim gezinmemizin ÜSTÜNE binip onu sessizce geçersiz
    // kılabiliyordu (herkes farklı sayfalarda kalıyordu, hatasız/loglanmadan).
    // Şimdi ilk yükleme SADECE kullanıcı Ortak Tarayıcı'yı gerçekten açtığında,
    // bilerek ve tek seferde başlatılıyor; artık aynı anda yarışan iki
    // gezinme yok.
    if (!sbCurrentUrl() || sbCurrentUrl() === 'about:blank') {
      // sbNavigateWebview: kart yeniden açılırken webview guest'i yeniden
      // bağlanıyor olabilir ve tek seferlik src ataması kaybolabilir
      sbNavigateWebview('https://duckduckgo.com/');
    }
    broadcast({ type: 'sb-start', host: state.myId, interactive: true, startedAt: state.sb.startedAt, url: sbCurrentUrl(), auth: [] });
  });

  // Yetkilendir paneli: sadece kurucuda görünür (sbUpdateControlsUI gizler/gösterir)
  const sbAuthBtn = document.getElementById('sb-auth-btn');
  if (sbAuthBtn) {
    sbAuthBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      if (!sbIsHost()) return;
      const panel = document.getElementById('sb-auth-panel');
      if (!panel) return;
      if (panel.classList.contains('hidden')) {
        sbRenderAuthPanel();
        panel.classList.remove('hidden');
      } else {
        panel.classList.add('hidden');
      }
    });
    // Panel dışına tıklanınca paneli kapat
    document.addEventListener('click', (e) => {
      const panel = document.getElementById('sb-auth-panel');
      if (panel && !panel.classList.contains('hidden') && !e.target.closest('#sb-auth-wrap')) {
        panel.classList.add('hidden');
      }
    });
  }

  // Yetkisiz kullanıcı için webview üstündeki tıklama kilidi: sayfaya
  // tıklamayı/yazmayı engeller ama kart büyütme/kapatma butonlarına dokunmaz
  const sbGuard = document.getElementById('sb-guard');
  if (sbGuard) {
    sbGuard.addEventListener('click', (e) => {
      e.stopPropagation();
      showToast('Etkileşim için kurucudan yetki almalısın', 'warn');
    });
  }

  // Pencere tray'e gizlenince Ortak Tarayıcı sesini sustur, geri gelince aç.
  // (Sesli sohbet bilerek susturulmaz; sadece webview'deki video sesi.)
  if (window.electronAPI && window.electronAPI.onWindowVisibility) {
    window.electronAPI.onWindowVisibility((visible) => {
      const wv = document.getElementById('sb-webview');
      if (wv && typeof wv.setAudioMuted === 'function') {
        // Sesi SADECE kart gerçekten açıkken geri aç. Eskiden pencere her
        // görünür olduğunda koşulsuz unmute ediliyordu; Ortak Tarayıcı
        // kapatıldıktan sonra tray'e gidip geri gelmek, arka planda hâlâ
        // yaşayan sayfanın sesini yeniden açıyordu ("kapattım ama video
        // arka planda yeniden başladı" vakalarından biri buydu).
        const card = document.getElementById('sb-card');
        const cardOpen = card && !card.classList.contains('hidden');
        try { wv.setAudioMuted(!visible || !cardOpen); } catch (e) {}
      }
    });
  }

  const sbWebview = document.getElementById('sb-webview');
  const sbUrl = document.getElementById('sb-url');
  
  document.getElementById('sb-close').addEventListener('click', (e) => {
    e.stopPropagation();
    // Sadece host oturumu herkes için bitirir; misafirin Kapat'ı yalnızca
    // kendisini çıkarır (eskiden herhangi biri kapatınca herkesinki kapanıyordu)
    if (state.sb.host === state.myId) broadcast({ type: 'sb-close' });
    sbStopPlayback(); // kart gizlenmeden ÖNCE: video/ses arka planda kalmasın
    closeAllCards(true); // CLEAN AND RESETS
  });

  document.getElementById('sb-focus').addEventListener('click', (e) => {
    e.stopPropagation();
    if (typeof toggleFocus === 'function') {
      const card = document.getElementById('sb-card');
      if (card) toggleFocus(card);
    }
  });

  // Kullanıcının bilinçli gezinmeleri her zaman yayınlanmalı; uzak gezinme
  // sonrası kurulan yankı-bastırma penceresini temizle
  const clearNavSuppression = () => {
    state.sb.appliedRemoteUrl = '';
    state.sb.remoteNavTs = 0;
  };

  document.getElementById('sb-go').addEventListener('click', (e) => {
    e.stopPropagation();
    if (!sbCanInteract()) { showToast('Gezinmek için kurucudan yetki almalısın', 'warn'); return; }
    let url = sbUrl.value.trim();
    if (!url) return;
    if (!/^https?:\/\//i.test(url)) {
      if (url.includes('.') && !url.includes(' ')) {
        url = 'https://' + url;
      } else {
        url = 'https://duckduckgo.com/?q=' + encodeURIComponent(url);
        if (state.sfwMode) url += '&kp=1'; // AI Aile Dostu Strict SafeSearch
      }
    }

    clearNavSuppression();
    sbWebview.src = url;
  });
  sbUrl.addEventListener('click', () => {
    document.getElementById('sb-webview').blur();
    sbUrl.focus();
  });

  sbUrl.addEventListener('focus', () => {
    document.getElementById('sb-webview').blur();
  });

  sbUrl.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') document.getElementById('sb-go').click();
  });

  document.getElementById('sb-back').addEventListener('click', (e) => {
    e.stopPropagation();
    if (sbWebview.canGoBack()) { clearNavSuppression(); sbWebview.goBack(); }
  });
  document.getElementById('sb-forward').addEventListener('click', (e) => {
    e.stopPropagation();
    if (sbWebview.canGoForward()) { clearNavSuppression(); sbWebview.goForward(); }
  });
  document.getElementById('sb-refresh').addEventListener('click', (e) => {
    e.stopPropagation();
    sbWebview.reload();
  });

  // Webview'e tıklandığında focus'u ver
  sbWebview.addEventListener('focus', () => {
    sbWebview.focus();
  });
  
  // Webview DOM hazır olduğunda keyboard input'u aktif et ve eklentileri yükle
  sbWebview.addEventListener('dom-ready', () => {
    // Adres çubuğunda yazan kullanıcının focus'unu çalma (uzaktan gelen bir
    // gezinme sayfayı yüklerken yazmayı imkânsız hâle getiriyordu)
    if (document.activeElement !== sbUrl) sbWebview.focus();

    // Hızlı sayfa-içi reklam atlatıcı: eski sistem reklamı dışarıdaki 1 sn'lik
    // interval'dan atlıyordu, o yüzden reklam ~1 sn görünür kalıyordu. Artık
    // atlama mantığı sayfanın İÇİNDE 200 ms'de bir çalışıyor ve reklam
    // oynarken video CSS ile tamamen gizleniyor — reklam pratikte hiç görünmez.
    // (Not: Trusted Types uygulayan sitelerde innerHTML ataması hata fırlatır;
    // bu yüzden stil textContent ile basılıyor ve her şey try/catch içinde.)
    sbWebview.executeJavaScript(`
      (() => {
        try {
          if (window.__adskip_injected) return;
          window.__adskip_injected = true;
          const st = document.createElement('style');
          st.textContent = '.ad-showing video, .ad-interrupting video { opacity: 0 !important; } .ad-showing .ytp-ad-player-overlay, .ytp-ad-overlay-slot { opacity: 0 !important; }';
          (document.head || document.documentElement).appendChild(st);
          setInterval(() => {
            try {
              const skipBtn = document.querySelector('.ytp-ad-skip-button, .ytp-skip-ad-button, .ytp-ad-skip-button-modern, .ytp-ad-overlay-close-button');
              if (skipBtn) skipBtn.click();
              const ad = document.querySelector('.ad-showing, .ad-interrupting, .ytp-ad-player-overlay');
              const v = document.querySelector('video');
              if (ad && v) {
                v.muted = true;
                v.playbackRate = 16.0;
                if (!isNaN(v.duration) && v.duration > 0) v.currentTime = v.duration - 0.1;
              } else if (v && v.muted && window.__adskip_muted) {
                v.muted = false;
              }
              window.__adskip_muted = !!(ad && v);
            } catch (e) {}
          }, 200);
        } catch (e) {}
      })();
    `).catch(() => {});

    // Misafir: sayfa yüklendi, kurucudan güncel video pozisyonunu iste —
    // videoya kurucunun bulunduğu saniyeden başlamak için (sb-sync-req)
    if (state.sb.joinedActivity && state.sb.host && state.sb.host !== state.myId) {
      broadcast({ type: 'sb-sync-req' });
    }

    // Aile Dostu (SFW) Yapay Zeka Koruması
    sbWebview.executeJavaScript(`
      (() => {
        try {
        if (window.__sfw_injected) return;
        window.__sfw_injected = true;

        if (window.location.hostname.includes('youtube.com')) {
          document.cookie = "PREF=f2=8000000; domain=.youtube.com; path=/; max-age=31536000";
        }

        const rawBadWords = ['cinsel', 'çıplak', 'porno', 'ifşa', '+18', 'seks', 'şiddet', 'intihar', 'kanlı', 'vahşet', 'kavgası', 'kırmızı balık', 'pepee', 'niloya', 'bebek şarkıları', 'linç', 'utanç verici', 'beni tanıyın', 'kombin', 'benimle hazırlan', 'grwm', 'makyaj', 'dedikodu', 'magazin', 'sevgilim', 'aldatma', 'kışkırtma', 'galaya kaçtım', 'vlog', 'alışveriş', 'sohbet', 'soru cevap', 'rutin', 'cey', 'ceylazuli', 'limonify', 'limonifyclips', 'mido', 'midoburak', 'alfacocukgoko', 'tugbayiilmaaz', 'aydingoksintv', 'manifest', 'tiktok', 'akım', 'gıybet', 'drama', 'bikini', 'mayo', 'plaj', 'frikik', 'roleplay', 'rp', 'hamile', 'ergen', 'esra çelik', 'esrita', 'zeynep atılgan', 'ahlaksız'];
        const badWords = rawBadWords.map(w => w.toLocaleLowerCase('tr-TR'));
        
        const style = document.createElement('style');
        // textContent: innerHTML ataması Trusted Types'lı sitelerde (DuckDuckGo,
        // YouTube) TypeError fırlatıp TÜM scripti öldürüyordu (SFW Error logları)
        style.textContent = \`
          .ai-sfw-blur { filter: blur(30px) !important; pointer-events: none !important; opacity: 0.1 !important; }
          .ai-sfw-hidden { display: none !important; width: 0 !important; height: 0 !important; opacity: 0 !important; pointer-events: none !important; position: absolute !important; }
          #ai-scan-overlay {
            position: fixed; top: 0; left: 0; width: 100%; height: 100%;
            background: rgba(0,0,0,0.98); color: #fff; z-index: 9999999;
            display: flex; flex-direction: column; align-items: center; justify-content: center;
            font-family: sans-serif; font-size: 24px; transition: opacity 0.5s;
          }
          /* Hide top chip bar and specific sidebar items (Music, Podcasts) */
          body.ai-sfw-active ytd-feed-filter-chip-bar-renderer, body.ai-sfw-active yt-chip-cloud-renderer, body.ai-sfw-active yt-related-chip-cloud-renderer { display: none !important; opacity: 0 !important; pointer-events: none !important; height: 0 !important; }
          body.ai-sfw-active ytd-guide-entry-renderer:has(a[title*="Müzik"]), body.ai-sfw-active ytd-guide-entry-renderer:has(a[title*="Music"]),
          body.ai-sfw-active ytd-guide-entry-renderer:has(a[title*="Podcast"]), body.ai-sfw-active ytd-mini-guide-entry-renderer:has(a[title*="Müzik"]),
          body.ai-sfw-active ytd-mini-guide-entry-renderer:has(a[title*="Podcast"]), body.ai-sfw-active a[title*="Müzik"], body.ai-sfw-active a[title*="Podcast"] {
            display: none !important; opacity: 0 !important; pointer-events: none !important; height: 0 !important; margin: 0 !important; padding: 0 !important;
          }
          /* Fix YouTube grid gaps when videos are hidden */
          body.ai-sfw-active ytd-rich-grid-row, body.ai-sfw-active ytd-rich-grid-row > #contents { display: contents !important; }
          body.ai-sfw-active ytd-rich-grid-renderer > #contents { display: flex !important; flex-wrap: wrap !important; justify-content: flex-start !important; }
          body.ai-sfw-active .ai-sfw-hidden { margin: 0 !important; padding: 0 !important; border: none !important; }
        \`;
        document.head.appendChild(style);

        function checkNode(node) {
          if (!document.body.classList.contains('ai-sfw-active')) return;
          try {
            if (!node) return;
            let text = (node.innerText || node.textContent || "").toLocaleLowerCase('tr-TR');
            let html = (node.innerHTML || "").toLocaleLowerCase('tr-TR');
            
            let isBad = badWords.some(w => text.includes(w) || html.includes('/@' + w) || html.includes('"' + w + '"'));
            if (isBad) {
              if (node.tagName && node.tagName.includes('RENDERER')) {
                const del = document.createElement('div');
                del.style.cssText = 'padding:10px;text-align:center;color:#ef4444;font-size:12px;font-weight:bold;';
                del.textContent = 'AI Tarafından Silindi';
                node.replaceChildren(del);
                node.classList.add('ai-sfw-hidden');
              } else {
                node.classList.add('ai-sfw-blur');
              }
            }
          } catch(e) {}
        }

        if (window.location.pathname === '/watch' || window.location.pathname.startsWith('/shorts/')) {
          if (document.body.classList.contains('ai-sfw-active')) {
            const overlay = document.createElement('div');
            overlay.id = 'ai-scan-overlay';
            const mkLine = (txt, css) => { const d = document.createElement('div'); d.style.cssText = css; d.textContent = txt; return d; };
            overlay.appendChild(mkLine('Aile Dostu Yapay Zeka — Analiz Ediyor...', 'margin-bottom:20px; text-align:center;'));
            overlay.appendChild(mkLine('(İçerik Taranıyor)', 'font-size:16px;color:#aaa;'));
            document.body.appendChild(overlay);
            
            setTimeout(() => {
              try {
                const titleNode = document.querySelector('h1, h2.title');
                if (titleNode && titleNode.innerText) {
                   let text = titleNode.innerText.toLocaleLowerCase('tr-TR');
                   if (badWords.some(w => text.includes(w))) {
                     overlay.replaceChildren(
                       mkLine('Bu Video Yapay Zeka Tarafından Engellendi.', 'color:var(--danger); text-align:center;'),
                       mkLine('(Sakıncalı İçerik)', 'font-size:16px;')
                     );
                     const v = document.querySelector('video');
                     if (v) v.remove();
                     return;
                   }
                }
                overlay.style.opacity = '0';
                setTimeout(() => overlay.remove(), 500);
              } catch(e) { overlay.remove(); }
            }, 1500);
          }
        }

        setInterval(() => {
           try {
             document.querySelectorAll('ytd-rich-item-renderer, ytd-video-renderer, ytd-compact-video-renderer, ytd-reel-video-renderer').forEach(checkNode);
           } catch(e) {}
        }, ${state.gameMode ? '4500' : '1500'});
        } catch (e) {}
      })();
    `).catch(e => console.warn("SFW Error", e));

    // YouTube Dislike Eklentisi (Return YouTube Dislike API)
    sbWebview.executeJavaScript(`
      (() => {
        if (!window.location.hostname.includes('youtube.com')) return;
        if (window.__ryd_injected) return;
        window.__ryd_injected = true;

        async function updateDislikes() {
          const urlParams = new URLSearchParams(window.location.search);
          const videoId = urlParams.get('v');
          if (!videoId) return;

          try {
            const res = await fetch('https://returnyoutubedislikeapi.com/votes?videoId=' + videoId);
            const data = await res.json();
            if (!data || !data.dislikes) return;

            // YouTube arayüzündeki dislike butonunu bul
            const formatNumber = (num) => {
              if (num >= 1e9) return (num / 1e9).toFixed(1) + 'B';
              if (num >= 1e6) return (num / 1e6).toFixed(1) + 'M';
              if (num >= 1e3) return (num / 1e3).toFixed(1) + 'K';
              return num.toString();
            };

            const dislikeText = formatNumber(data.dislikes);

            // Klasik veya yeni YouTube arayüzündeki dislike butonu text alanını arayalım
            // Yeni arayüzde dislike butonu genellikle "segmented-like-dislike-button-view-model" içindedir
            const observer = new MutationObserver((mutations, obs) => {
              const buttons = document.querySelectorAll('dislike-button-view-model button');
              if (buttons.length > 0) {
                const dislikeBtn = buttons[0];
                let textEl = dislikeBtn.querySelector('.cbox');
                if (!textEl) {
                  // Yeni tasarım text elemanı ekleyelim
                  const span = document.createElement('span');
                  span.className = 'cbox';
                  span.style.marginLeft = '6px';
                  span.style.fontSize = '1.4rem';
                  span.style.fontWeight = '500';
                  span.style.lineHeight = '2rem';
                  dislikeBtn.appendChild(span);
                  textEl = span;
                }
                textEl.innerText = dislikeText;
                obs.disconnect(); // Bulduk ve yazdık
              }
            });

            observer.observe(document.body, { childList: true, subtree: true });
            
            // Eğer sayfa çoktan yüklendiyse hemen tetikleyelim (observer yakalayamazsa diye)
            setTimeout(() => {
              const buttons = document.querySelectorAll('dislike-button-view-model button');
              if (buttons.length > 0) {
                const dislikeBtn = buttons[0];
                let textEl = dislikeBtn.querySelector('.cbox');
                if (!textEl) {
                  const span = document.createElement('span');
                  span.className = 'cbox';
                  span.style.marginLeft = '6px';
                  span.style.fontSize = '1.4rem';
                  span.style.fontWeight = '500';
                  span.style.lineHeight = '2rem';
                  dislikeBtn.appendChild(span);
                  textEl = span;
                }
                textEl.innerText = dislikeText;
              }
            }, 1000);

          } catch(e) { console.error('RYD Error:', e); }
        }

        // Sayfa değiştiğinde (SPA navigation) tekrar çalıştır
        window.addEventListener('yt-navigate-finish', updateDislikes);
        // İlk yüklemede de çalıştır
        updateDislikes();
      })();
    `).catch(err => console.error("Script injection failed", err));
  });

  sbWebview.addEventListener('did-fail-load', (e) => {
    if (e.errorCode === -3) {
      console.log('Webview load aborted (-3), typically normal when navigating away quickly.');
      return;
    }
  });

  // will-navigate SADECE gerçek kullanıcı/sayfa kaynaklı gezinmede ateşlenir
  // (bir linke tıklama, sayfa içi window.location değişimi); bizim kendi
  // .src= atamalarımızda (hem adres çubuğundan gezinme hem uzaktan gelen
  // senkronu uygulama) HİÇ ateşlenmez (Electron dokümantasyonu). Bu yüzden
  // güvenilir bir "bu gerçek bir kullanıcı tıklaması" imzası olarak kullanılabilir.
  let sbUserGestureNav = false;
  sbWebview.addEventListener('will-navigate', () => { sbUserGestureNav = true; });

  // Tek bir gezinme birden çok did-navigate / did-navigate-in-page olayı
  // üretebilir (yönlendirme zinciri, SPA gezinmesi). Eski tek seferlik
  // ignoreNextNav bayrağı yalnızca ilk olayı susturuyordu; kalanlar karşıya
  // geri yayınlanıp iki taraf arasında sonsuz reload ping-pongu başlatıyordu.
  const onLocalNav = (e) => {
    const isUserGesture = sbUserGestureNav;
    sbUserGestureNav = false;
    state.sb.lastVideoState = null;
    state.sb.remoteEcho = null;
    // Yeni sayfa = yeni video: eylem kalkanı sıfırlanır ki kurucunun rutin
    // drift düzeltmesi (geç katılan senkronu) beklemeden uygulanabilsin
    state.sb.lastActionTs = 0;
    if (document.activeElement !== sbUrl) {
      sbUrl.value = e.url;
    }
    // Uzaktan uygulanan gezinmenin kendisini ve hemen ardındaki yönlendirme
    // zincirini geri yayınlama — AMA bu bastırma yalnızca gerçekten bir
    // uzak-senkron echo'suysa uygulanmalı. Önceden 2.5sn'lik pencere kör bir
    // şekilde HERKESİ (gerçek bir link tıklamasını bile) susturuyordu: biri
    // senkronlanan sayfada bir linke tıklarsa ve bu 2.5sn içine denk gelirse,
    // tıklaması hiç yayınlanmıyor, o kişi sessizce herkesten kopup kendi
    // başına farklı bir sayfada kalıyordu ("biri youtube'da biri google'da").
    // will-navigate ile işaretlenmiş gerçek kullanıcı gezinmeleri bu
    // bastırmayı hep atlar.
    if (!isUserGesture) {
      if (sbNormUrl(e.url) === sbNormUrl(state.sb.appliedRemoteUrl)) return;
      if (Date.now() - (state.sb.remoteNavTs || 0) < 2500) return;
    }
    if (!state.sb.joinedActivity || !state.sb.host) return;
    // Yetkisiz kullanıcının (guard'ı aşan bir yönlendirme vb.) gezinmesi
    // asla yayınlanmaz — oturumu sadece kurucu ve yetkililer yönlendirebilir
    if (!sbCanInteract()) return;
    state.sb.lastUrl = e.url;
    // ts damgası: iki kişi neredeyse aynı anda farklı adreslere gezinirse
    // (host A'ya, misafir B'ye), damgasız sistemde herkes "en son işlediği"
    // mesaja göre karar verir ve iki taraf birbirinin adresine geçip kalıcı
    // olarak TERS senkron (A<->B yer değiştirmiş) kalabilir. En yeni damgayı
    // izleyerek herkesin gerçekten en son yapılan geziye yakınsamasını sağlarız.
    state.sb.lastNavTs = Date.now();
    broadcast({ type: 'sb-nav', url: e.url, ts: state.sb.lastNavTs });
  };
  sbWebview.addEventListener('did-navigate', onLocalNav);
  sbWebview.addEventListener('did-navigate-in-page', onLocalNav);

  sbWebview.addEventListener('new-window', (e) => {
    // Popup veya yeni sekme açmak isteyen linkleri aynı webview içinde aç
    e.preventDefault();
    if (e.url) {
      sbWebview.src = e.url;
    }
  });

  // Shared Browser Video Synchronization & Auto Ad-Skipper
  setInterval(async () => {
    const sbCard = document.getElementById('sb-card');
    if (!sbCard || sbCard.classList.contains('hidden')) return;
    const sbWebview = document.getElementById('sb-webview');
    if (!sbWebview) return;

    // Sync SFW Mode to webview body class dynamically
    try {
      await sbWebview.executeJavaScript(`(() => {
        if (${state.sfwMode}) {
          document.body.classList.add('ai-sfw-active');
        } else {
          document.body.classList.remove('ai-sfw-active');
          document.querySelectorAll('.ai-sfw-blur, .ai-sfw-hidden').forEach(n => {
            n.classList.remove('ai-sfw-blur', 'ai-sfw-hidden');
          });
        }
      })();`);
    } catch(e) {}

    // 1. Automatic Ad-Skipping (Applies to both host and guest)
    try {
      await sbWebview.executeJavaScript(`(() => {
        // Dismiss standard YouTube ad skip button
        const skipBtn = document.querySelector('.ytp-ad-skip-button, .ytp-skip-ad-button, .ytp-ad-overlay-close-button');
        if (skipBtn) skipBtn.click();
        
        // Speed up and skip video ads immediately
        const ad = document.querySelector('.ad-showing, .ad-interrupting, .ytp-ad-player-overlay');
        const v = document.querySelector('video');
        if (ad && v) {
          v.playbackRate = 16.0;
          v.muted = true;
          if (!isNaN(v.duration) && v.duration > 0) {
            v.currentTime = v.duration - 0.1;
          }
        }

        // Cosmetic removal of Shorts ads and sponsored items
        document.querySelectorAll('ytd-reel-video-renderer, ytd-rich-item-renderer, ytd-video-renderer, ytd-promoted-sparkles-web-renderer, ytd-ad-slot-renderer').forEach(el => {
          // Remove obvious ad containers
          if (el.tagName.toLowerCase().includes('ad-slot') || el.tagName.toLowerCase().includes('promoted')) {
            el.remove();
            return;
          }
          // Check for "Sponsorlu" or "Ad" badges
          const badges = el.querySelectorAll('.badge-shape-wiz__text, #ad-badge, .ytd-badge-supported-renderer, [id^="ad-text"]');
          for (let b of badges) {
            const text = b.innerText ? b.innerText.trim().toLowerCase() : '';
            if (text === 'sponsorlu' || text === 'ad' || text === 'reklam') {
              el.remove();
              break;
            }
          }
        });
      })()`);
    } catch (e) {}

    // 2. Video Playback Synchronization — iki ayrı kanal:
    //
    //   a) EYLEM yayını (yetkili herkes): SADECE gerçek bir kullanıcı eylemi
    //      tespit edilince — duraklat/oynat değişimi ya da gerçek bir sarma
    //      (beklenen doğal oynatma pozisyonundan >3.5 sn sapma). Eski kod
    //      video normal oynarken bile ~3 sn'de bir "rutin ilerleme" yayınlıyordu
    //      (mutlak fark >2 sn tetikleniyordu); herkesin bu gevezeliği, gerçek
    //      bir sarma eylemiyle son-yazan-kazanır yarışına giriyor ve daha yeni
    //      damgalı sıradan bir "ben 0:03'teyim" mesajı, senin "5. dakikaya
    //      sardım" eylemini ezebiliyordu ("ileri aldım ama ona alınmadı"
    //      şikayetinin kök nedeni). Ayrıca makineler arası saat kayması,
    //      geride kalan saatli kullanıcının eylemlerini kalıcı olarak "bayat"
    //      gösterip düşürebiliyordu. Eylemler artık nadir olduğundan damga
    //      yarışına girecek rakipleri de kalmadı.
    //
    //   b) RUTİN drift düzeltmesi (SADECE kurucu, 3 sn'de bir): geç katılan
    //      pozisyonu buradan öğrenir, yavaş kaymalar buradan düzelir. Alıcı,
    //      yakın zamanda bir eylem gördüyse rutini uygulamaz (sb-video-sync
    //      handler'ındaki eylem kalkanı) — böylece yoldaki eski bir rutin,
    //      taze bir sarmayı geri çekemez.
    //
    // Sayfadaki GERÇEK kullanıcı eylemlerini (play/pause/seek) damgalayan
    // izleyici. Renderer video durumunu saniyede bir yokluyor; bu gecikme
    // içinde kurucunun 3 sn'lik rutin senkronu gelirse misafirin AZ ÖNCE
    // yaptığı duraklatmayı geri açabiliyor, üstelik bu geri açma yankı
    // kalkanını kurduğu için misafirin eylemi hiç yayınlanmadan yok
    // oluyordu ("durdurdum ama ona yansımadı"). Damga sayfanın içinde,
    // olayın kendi anında tutuluyor: artık yoklama gecikmesi bir şey
    // kaçırmıyor. Gezinmede window sıfırlandığı için kurulum idempotent.
    try {
      await sbWebview.executeJavaScript(`(() => {
        if (window.__sbActionTracker) return;
        window.__sbActionTracker = true;
        window.__sbLastUserAction = 0;
        const mark = () => {
          // Uzaktan uygulanan senkronun kendi tetiklediği olaylar kullanıcı
          // eylemi değildir; __sbApplying damgası onları eler.
          if (Date.now() - (window.__sbApplying || 0) < 400) return;
          window.__sbLastUserAction = Date.now();
        };
        document.addEventListener('play', mark, true);
        document.addEventListener('pause', mark, true);
        document.addEventListener('seeked', mark, true);
      })()`);
    } catch (e) {}

    // Reklam gösterilirken ASLA okuma/yayın yapılmaz (reklam zamanı içerik
    // zamanıyla alakasız); ölçüm sondası (lastVideoState) da sıfırlanır ki
    // reklam bitince "video reklam süresi kadar geri sıçradı" sanılıp sahte
    // bir sarma eylemi yayınlanmasın. Aynı koruma tamponlanma (buffering,
    // readyState<3) için de geçerli: donmuş video "geri sarma" değildir.
    try {
      const adShowing = await sbWebview.executeJavaScript(
        `!!document.querySelector('.ad-showing, .ad-interrupting, .ytp-ad-player-overlay')`
      );
      if (adShowing) {
        state.sb.lastVideoState = null;
      } else {
        const vState = await sbWebview.executeJavaScript(`(() => {
          const v = document.querySelector('video');
          if (!v) return null;
          return {
            paused: v.paused,
            currentTime: v.currentTime,
            rate: v.playbackRate || 1,
            readyState: v.readyState
          };
        })()`);

        if (vState) {
          const now = Date.now();
          if (typeof vState.readyState === 'number' && vState.readyState < 3) {
            // Tamponlanıyor/yükleniyor: zaman ilerlemiyor diye sarma sanma
            state.sb.lastVideoState = null;
          } else {
            const probe = state.sb.lastVideoState;
            // Sonda HER tıkta güncellenir (eski kod sadece yayın anında
            // güncelliyordu; uzak bir senkron uygulandıktan sonra eski sonda
            // "büyük fark var" diye gereksiz geri-yayın kaskadı yaratıyordu)
            state.sb.lastVideoState = { paused: vState.paused, currentTime: vState.currentTime, rate: vState.rate, wallTs: now };

            if (probe && sbCanInteract()) {
              const pausedChanged = probe.paused !== vState.paused;
              const expected = probe.paused
                ? probe.currentTime
                : probe.currentTime + ((now - probe.wallTs) / 1000) * (probe.rate || 1);
              const seeked = Math.abs(vState.currentTime - expected) > 3.5;
              // Az önce UZAKTAN uygulanan senkronun kendi yarattığı değişim
              // yeniden yayınlanmaz — ama bu artık kör bir zaman penceresi
              // değil (eski 1.5 sn'lik pencere, uzak senkrondan hemen sonra
              // basılan GERÇEK bir duraklat/oynat/sarmayı da yutuyordu:
              // misafir durdurur, kimseye gitmez). Yankı jetonu yalnızca
              // uzak komutun beklenen durumuna (paused + yaklaşık konum)
              // uyan İLK değişimi susturur ve tüketilir; uymayan her
              // değişim gerçek bir yerel eylemdir ve yayınlanır.
              const isEcho = (pausedChanged || seeked) && sbConsumeRemoteEcho(vState, now);
              if ((pausedChanged || seeked) && !isEcho) {
                state.sb.remoteEcho = null;
                state.sb.lastVideoSyncTs = now;
                state.sb.lastActionTs = now;
                broadcast({
                  type: 'sb-video-sync',
                  paused: vState.paused,
                  currentTime: vState.currentTime,
                  ts: now
                });
              }
            }

            // Kurucunun rutin drift düzeltme yayını
            if (sbIsHost() && now - (state.sb.lastRoutineSyncTs || 0) >= 3000) {
              state.sb.lastRoutineSyncTs = now;
              broadcast({
                type: 'sb-video-sync',
                routine: true,
                paused: vState.paused,
                currentTime: vState.currentTime,
                ts: now
              });
            }
          }
        }
      }
    } catch (e) {}
  }, 1000);

  // 7/24 katılım beacon'ı: host, oturum açık olduğu sürece kim olduğunu ve
  // güncel adresi 5 sn'de bir yayınlar. sb-start'ı kaçıranlar (QoS 0 MQTT),
  // odaya geç gelenler ve kartı kapatıp geri dönmek isteyenler host'u buradan
  // öğrenir; Aktiviteler > Ortak Tarayıcı her an katılınabilir kalır.
  setInterval(() => {
    const card = document.getElementById('sb-card');
    if (!card || card.classList.contains('hidden')) return;
    if (state.sb.host !== state.myId) return;
    // auth listesi beacon'la taşınır: sb-auth mesajını kaçıranlar ve geç
    // katılanlar yetki durumunu en geç 5 sn'de buradan öğrenir
    broadcast({ type: 'sb-state', host: state.myId, startedAt: state.sb.startedAt, url: sbCurrentUrl(), auth: (state.sb.authorized || []).slice() });
  }, 5000);

  // Advanced Visual AI (Thumbnail Scanner)
  let lastScan = 0;
  setInterval(async () => {
    if (!state.sfwMode || !state.aiModel) return;
    const now = Date.now();
    const delay = state.gameMode ? 6000 : 3000;
    if (now - lastScan < delay) return;
    lastScan = now;

    const sbCard = document.getElementById('sb-card');
    if (!sbCard || sbCard.classList.contains('hidden')) return;
    const sbWebview = document.getElementById('sb-webview');
    if (!sbWebview) return;
    
    try {
      const thumbs = await sbWebview.executeJavaScript(`
        Array.from(document.querySelectorAll('ytd-rich-item-renderer, ytd-video-renderer, ytd-compact-video-renderer, ytd-reel-video-renderer, ytd-shorts')).map(node => {
          if (node.hasAttribute('data-ai-thumb-checked')) return null;
          node.setAttribute('data-ai-thumb-checked', 'true');
          const id = Math.random().toString();
          node.setAttribute('data-ai-id', id);
          const img = node.querySelector('img.yt-core-image');
          if (!img || !img.src || !img.src.startsWith('http')) return null;
          return { id, src: img.src };
        }).filter(Boolean)
      `);

      if (thumbs && thumbs.length > 0) {
        for (const thumb of thumbs) {
          const img = new Image();
          img.crossOrigin = "anonymous";
          img.src = thumb.src;
          img.onload = async () => {
            try {
              const preds = await state.aiModel.classify(img);
              const bad = preds.some(p => (p.className === 'Porn' || p.className === 'Hentai' || p.className === 'Sexy') && p.probability > 0.35);
              if (bad) {
                sbWebview.executeJavaScript(`
                  const badNode = document.querySelector('[data-ai-id="${thumb.id}"]');
                  if (badNode) badNode.classList.add('ai-sfw-hidden');
                `).catch(()=>{});
              }
            } catch(e) {}
          };
        }
      }
    } catch(e) {}
  }, 1000);
}

function handleSBMessage(peerId, msg) {
  const couldInteractBefore = sbCanInteract();
  if (msg.type === 'sb-start' || msg.type === 'sb-state') {
    if (msg.host === state.myId) return;
    // Host yalnızca kendini duyurabilir: misafir, host alanına kendi id'sini
    // yazıp gerçek host'u devirip gezinme/yetki komutları gönderebiliyordu.
    if (msg.host !== peerId) return;

    // Çift-host çakışması (ikisi de aynı anda açtıysa / sb-start kaybolduysa):
    // daha erken başlayan kazanır, kaybeden misafire döner. Host'un 5 sn'lik
    // sb-state beacon'ı sayesinde bu kendini en geç 5 sn'de onarır.
    if (state.sb.host === state.myId && state.sb.joinedActivity) {
      const theirStart = Number(msg.startedAt) || 0;
      if (!theirStart || (state.sb.startedAt || 0) <= theirStart) return; // ben kazandım
      state.sb.host = msg.host;
      state.sb.startedAt = 0;
      if (Array.isArray(msg.auth)) state.sb.authorized = msg.auth.filter(x => typeof x === 'string');
      if (msg.url) { state.sb.lastUrl = msg.url; sbApplyRemoteNav(msg.url); }
      sbUpdateControlsUI();
      return;
    }

    state.sb.host = msg.host;
    // startedAt saklanır: kurucu ayrılırsa halef, oturumun orijinal başlangıç
    // damgasını devralır (çift-host çözümünde "en erken başlayan kazanır")
    if (msg.startedAt) state.sb.startedAt = Number(msg.startedAt) || 0;
    if (Array.isArray(msg.auth)) state.sb.authorized = msg.auth.filter(x => typeof x === 'string');
    if (msg.url && !state.sb.joinedActivity) state.sb.lastUrl = msg.url;

    // Yetki durumum değiştiyse haber ver (sb-auth kaybolsa bile beacon getirir)
    const canNow = sbCanInteract();
    if (state.sb.joinedActivity && canNow !== couldInteractBefore) {
      showToast(canNow ? 'Ortak Tarayıcı\'da yetkilendirildin' : 'Ortak Tarayıcı yetkin alındı', canNow ? 'info' : 'warn');
    }
    sbUpdateControlsUI();

    // Beacon kartı zorla açmaz: kullanıcı kartı kapattıysa rahatsız etmeyiz,
    // ama host/adres bilgisi güncel kalır — Aktiviteler'den her an katılabilir.
    if (msg.type === 'sb-state') return;

    closeAllCards(false, 'sb-card'); // ALWAYS CLOSE ALL CARDS FIRST TO AVOID OVERLAP
    const sbCard = document.getElementById('sb-card');
    sbCard.classList.remove('hidden');
    makeCardFocusable(sbCard);

    if (!state.sb.joinedActivity) {
      showInactiveOverlay('sb-card', 'Ortak Tarayıcı', () => {
         state.sb.joinedActivity = true;
         removeInactiveOverlay('sb-card');
         if (!focusedCard) toggleFocus(sbCard);
         sbResumeAudio();
         if (state.sb.lastUrl) sbApplyRemoteNav(state.sb.lastUrl);
         sbUpdateControlsUI();
         // Kurucunun anlık video pozisyonunu hemen iste (geç katılan senkronu)
         broadcast({ type: 'sb-sync-req' });
      });
    }
  } else if (msg.type === 'sb-auth') {
    // Yetki listesini SADECE mevcut kurucu değiştirebilir
    if (peerId !== state.sb.host) return;
    const ts = Number(msg.ts) || 0;
    if (ts && state.sb.authTs && ts < state.sb.authTs) return; // eski liste, yok say
    state.sb.authTs = ts || Date.now();
    if (Array.isArray(msg.list)) state.sb.authorized = msg.list.filter(x => typeof x === 'string');
    const canNow = sbCanInteract();
    if (state.sb.joinedActivity && canNow !== couldInteractBefore) {
      showToast(canNow ? 'Ortak Tarayıcı\'da yetkilendirildin — artık tıklayıp yazabilirsin' : 'Ortak Tarayıcı yetkin alındı', canNow ? 'info' : 'warn');
    }
    sbUpdateControlsUI();
  } else if (msg.type === 'sb-nav') {
    // Sadece kurucu ve yetkililerin gezinmesi uygulanır
    if (!sbPeerCanInteract(peerId)) return;
    // Eş-zamanlı gezinme yarışı: iki kişi aynı anda farklı adreslere giderse
    // (host A'ya, misafir B'ye) damgasız eski kod her ikisinin de karşısının
    // adresine geçmesine izin verip kalıcı ters-senkrona yol açabiliyordu.
    // En yeni damgalı gezinme her zaman kazanır, böylece tüm istemciler aynı
    // (gerçekten en son yapılan) adrese yakınsar.
    const navTs = Number(msg.ts) || 0;
    if (navTs && state.sb.lastNavTs && navTs < state.sb.lastNavTs) return; // eski/geride kalmış gezinme, yok say
    state.sb.lastNavTs = navTs || Date.now();
    state.sb.lastUrl = msg.url;
    if (!state.sb.joinedActivity) return;
    sbApplyRemoteNav(msg.url);
  } else if (msg.type === 'sb-video-sync') {
    // Önceden sadece host'tan (peerId===state.sb.host) gelen video-sync kabul
    // ediliyordu; artık HERKES yayınlayabildiği için (yukarıdaki interval'a
    // bakın — misafirin durdur/oynat/atlaması artık başkalarına da gidiyor)
    // bu kısıtlama kaldırıldı. ts damgalı son-yazan-kazanır hangi eylemin
    // gerçekten en son olduğuna karar verir (sb-nav'daki desenle aynı),
    // böylece iki kişi neredeyse aynı anda oynat/duraklat yaparsa kalıcı
    // bir çelişki değil, tek bir tutarlı sonuç oluşur.
    if (!sbPeerCanInteract(peerId)) return; // yetkisizin video eylemi uygulanmaz
    if (state.sb.joinedActivity) {
      const currentTime = Number(msg.currentTime);
      const ts = Number(msg.ts) || 0;
      const paused = !!msg.paused;
      const isRoutine = !!msg.routine;
      if (!Number.isFinite(currentTime)) return;

      if (isRoutine) {
        // Rutin drift düzeltmesi SADECE kurucudan kabul edilir; yakın zamanda
        // bir eylem görüldüyse (yerel ya da uzak) uygulanmaz — yoldaki eski
        // bir rutin "ben 0:03'teyim" mesajı, az önce yapılan "5. dakikaya
        // sar" eylemini geri çekemesin. Rutinler eylem saat damgalarını da
        // ASLA günceller/kıyaslamaz: makineler arası saat kayması, gerçek
        // eylemlerin "bayat" sanılıp düşürülmesine yol açmasın.
        if (peerId !== state.sb.host) return;
        if (Date.now() - (state.sb.lastActionTs || 0) < 12000) return;
      } else {
        if (ts && state.sb.lastVideoSyncTs && ts < state.sb.lastVideoSyncTs) return; // eski/geride kalmış eylem, yok say
        state.sb.lastVideoSyncTs = ts || Date.now();
        state.sb.lastActionTs = Date.now();
      }

      // Hedef zamanda makineler-arası saat-damgası telafisi bilerek YOK:
      // (Date.now() - ts) farklı makinelerin duvar saatlerini kıyaslıyordu ve
      // birkaç saniyelik saat kayması her hedefi o kadar kaydırıyordu. P2P
      // iletim gecikmesi (<1 sn) toleransların zaten içinde. Rutin için
      // tolerans daha geniş: ufak doğal kaymalar için sürekli mikro-sıçrama yok.
      //
      // YENİDEN DENEME: eskiden sayfa daha yüklenirken (video yok) ya da
      // reklam oynarken gelen senkron sessizce kayboluyordu — geç katılan
      // misafir bir sonraki rutini 3 sn bekliyordu, reklam yiyen misafir hiç
      // yakalayamayabiliyordu. Artık hedef saklanır ve video hazır olana dek
      // 1 sn arayla tekrar denenir; oynayan video için geçen süre SADECE yerel
      // saatle telafi edilir (saat kayması sorunu yok). Daha yeni bir senkron
      // gelirse eskisinin denemeleri seq kontrolüyle kendini iptal eder.
      const tolerance = isRoutine ? 3.5 : 2;
      const recvWall = Date.now();
      state.sb.syncApplySeq = (state.sb.syncApplySeq || 0) + 1;
      const mySeq = state.sb.syncApplySeq;
      const applySync = (attempt) => {
        if (state.sb.syncApplySeq !== mySeq) return; // daha yeni senkron geldi
        const sbWebview = document.getElementById('sb-webview');
        const sbCard = document.getElementById('sb-card');
        if (!sbWebview || !sbCard || sbCard.classList.contains('hidden')) return;
        const elapsed = paused ? 0 : (Date.now() - recvWall) / 1000;
        const targetTime = currentTime + elapsed;
        // Rutin için: yoklama döngüsünün son gördüğü durum. Video bundan
        // sapmışsa (duraklatıldı/oynatıldı/sarıldı) yerelde HENÜZ yayınlanmamış
        // bir eylem var demektir; rutin onu ezip yok etmesin. Sayfanın
        // play/pause olayı yoksa ya da geç geliyorsa da çalışır.
        const pr = isRoutine ? state.sb.lastVideoState : null;
        const probe = (pr && Number.isFinite(pr.currentTime) && Number.isFinite(pr.wallTs))
          ? { paused: !!pr.paused, currentTime: pr.currentTime, rate: Number(pr.rate) || 1, wallTs: pr.wallTs }
          : null;
        // currentTime/paused/tolerance are sanitized above (finite numbers /
        // boolean) and re-serialized with JSON.stringify so they can only
        // ever appear as safe literals here, never as injected script.
        const syncScript = `(() => {
          // Reklam gösterilirken kendi videomuzu göndericinin GERÇEK içerik
          // zamanına zorlamaya çalışmayalım: reklam genelde seek edilemez
          // (no-op/hata) ve reklam süresi zaten gönderenin İÇERİK zamanıyla
          // alakasız bir referans olurdu. Reklamda 'retry' dönüp bekleriz.
          if (document.querySelector('.ad-showing, .ad-interrupting, .ytp-ad-player-overlay')) return 'retry';
          const v = document.querySelector('video');
          if (!v) return 'retry';
          // RUTİN, taze bir yerel eylemin üstüne YAZMAZ. Kurucunun 3 sn'lik
          // drift turu, misafirin yarım saniye önce bastığı duraklat/sarmayı
          // geri alırsa o eylem hiçbir yere ulaşmadan kaybolur. Gerçek
          // eylemler zaten rutin DEĞİL olarak yayınlanır; onlar bu kalkandan
          // etkilenmez ve karşı tarafa normal şekilde uygulanır.
          if (${JSON.stringify(isRoutine)} && Date.now() - (window.__sbLastUserAction || 0) < 6000) return false;
          const probe = ${JSON.stringify(probe)};
          if (probe) {
            if (v.paused !== probe.paused) return false;
            const exp = probe.paused ? probe.currentTime
              : probe.currentTime + ((Date.now() - probe.wallTs) / 1000) * probe.rate;
            if (Math.abs(v.currentTime - exp) > 3.5) return false;
          }
          // Bundan sonraki play/pause/seek olayları BİZİM ürettiğimizdir;
          // izleyici bunları kullanıcı eylemi saymasın.
          window.__sbApplying = Date.now();
          let changed = false;
          const targetTime = ${JSON.stringify(targetTime)};
          if (Math.abs(v.currentTime - targetTime) > ${JSON.stringify(tolerance)}) {
            v.currentTime = targetTime;
            changed = true;
          }
          if (${JSON.stringify(paused)} && !v.paused) { v.pause(); changed = true; }
          if (!${JSON.stringify(paused)} && v.paused) { v.play().catch(e => {}); changed = true; }
          if (!changed) return false;
          return { paused: !!v.paused, t: Number(v.currentTime), rate: v.playbackRate || 1 };
        })()`;
        // Yankı jetonu SADECE uzak senkron gerçekten bir şey değiştirdiyse
        // bırakılır ve komutun yarattığı durumu taşır (sbConsumeRemoteEcho).
        sbWebview.executeJavaScript(syncScript).then((res) => {
          if (res && typeof res === 'object' && Number.isFinite(res.t)) {
            state.sb.remoteVideoSyncTs = Date.now();
            state.sb.remoteEcho = { paused: !!res.paused, t: res.t, rate: Number(res.rate) || 1, wallTs: Date.now() };
          } else if (res === 'retry' && attempt < 15) setTimeout(() => applySync(attempt + 1), 1000);
        }).catch(e => {});
      };
      applySync(0);
    }
  } else if (msg.type === 'sb-sync-req') {
    // Geç katılan misafir güncel video pozisyonunu istiyor: kurucu 3 sn'lik
    // rutin turunu beklemeden HEMEN bir rutin senkron yayınlar — misafir
    // böylece videoya kurucunun bulunduğu saniyeden başlar.
    if (!sbIsHost() || !state.sb.joinedActivity) return;
    const reqWv = document.getElementById('sb-webview');
    if (!reqWv) return;
    try {
      reqWv.executeJavaScript(`(() => {
        if (document.querySelector('.ad-showing, .ad-interrupting, .ytp-ad-player-overlay')) return null;
        const v = document.querySelector('video');
        if (!v || (typeof v.readyState === 'number' && v.readyState < 3)) return null;
        return { paused: v.paused, currentTime: v.currentTime };
      })()`).then((vs) => {
        if (!vs || !Number.isFinite(Number(vs.currentTime))) return;
        state.sb.lastRoutineSyncTs = Date.now();
        broadcast({
          type: 'sb-video-sync',
          routine: true,
          paused: !!vs.paused,
          currentTime: Number(vs.currentTime),
          ts: Date.now()
        });
      }).catch(() => {});
    } catch (e) {}
  } else if (msg.type === 'sb-close') {
    // Kurucunun çıkışı artık oturumu HERKES için bitirmez: kalanlar arasından
    // yeni bir kurucu seçilir ve tarayıcı açık kalır. Misafirin kapatması
    // (artık yayınlanmıyor ama eski istemciler için) yok sayılır.
    if (peerId === state.sb.host) sbHandleHostLeft(peerId);
  }
}
