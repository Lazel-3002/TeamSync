# 🎙️ Kankord

🚀 Discord arayüzü tanıdıklığında, tamamen merkeziyetsiz (P2P) çalışan sunucusuz bir sesli/görüntülü/ekran paylaşımı ve uzaktan kontrol uygulaması. Ortada verilerinizi saklayan şirketler veya sunucu maliyetleri yok; kullanıcılar doğrudan birbirine bağlanır. Güvenli, hafif ve tamamen gizlilik odaklı modern bir alternatif! Sunucusuz ve websiz (tarayıcı gerektirmez) native masaüstü uygulamasıdır.

2.0 sürümüyle uygulama baştan **Rust** ile yazıldı (Tauri 2 + WebAssembly). Görünüm,
özellikler ve ağ protokolü aynı kaldı: 1.x (Electron) kullanıcılarıyla aynı odalarda,
sunucularda ve DM'lerde buluşulur. Ayrıntılar: [RUST_REWRITE.md](RUST_REWRITE.md).

## ⬇️ İndir

**[En son sürümü indir →](https://github.com/Lazel-3002/TeamSync/releases/latest)**

- Windows 64-bit · `Kankord-Setup-<sürüm>.exe`
- Kurulum tek tıkla tamamlanır, yönetici izni gerekmez.
- Uygulama yeni sürümleri kendisi indirip kurar. 1.x sürümleri de 2.0'a kendiliğinden
  geçer; eski Electron kurulumu kaldırılır. Hesaplar aynen kullanılır; arkadaşlar,
  mesajlar, sunucular, ayarlar ve medya ilk açılışta bir kez yeni sürüme aktarılır
  (eski dosyalar silinmez). Yalnızca mikrofon ve hoparlör seçimi yeniden yapılır.

Uygulamanın görünen adı Kankord'dur; eski adları TeamSync ve SkyBuddi'dir. TeamSync iç adlarda bilerek durur
(`TeamSync.exe`, `%APPDATA%\TeamSync`, `teamsync://` bağlantıları, bu depo).

## ⚡ Geliştirme

Gerekenler: [Rust](https://rustup.rs) (stable) ve WebAssembly hedefi.

```bash
rustup target add wasm32-unknown-unknown
cargo xtask run          # derle ve başlat
cargo xtask build        # yalnızca derle (target/debug/teamsync.exe)
cargo xtask dist         # sürüm derlemesi + NSIS kurulum dosyası (cargo install tauri-cli)
```

Arayüzde yapılan her değişiklikten sonra `cargo xtask build` gerekir: arayüz
`teamsync.exe`'nin içine gömülür.

### Testler

```bash
cargo test --workspace --exclude teamsync-ui   # birim testleri (core, app, xtask)
cargo xtask e2e                                # uçtan uca testler (gerçek uygulama örnekleri)
cargo xtask e2e voice friends-dm               # yalnızca seçilenler; liste: --list
cargo xtask i18n-audit                         # 13 dil kataloğunun eksiksiz olduğunu denetler
cargo xtask installer-hooks                    # 1.x → 2.x kurulum geçişi (sahte kurulumla)
```

Uçtan uca testler uygulamayı `target/e2e/` altındaki geçici profillerle, sahte kamera
ve mikrofonla açar ve Chrome DevTools Protocol üzerinden sürer; gerçek profilinize
dokunmaz. İki örnekli testler (ses, arkadaşlık, sunucuya katılma) herkese açık MQTT
brokerları üzerinden konuştuğu için internet gerektirir.

### Bağlantı sorunlarını teşhis etme

Biri bağlanamıyorsa sebebini tahmin etmeye gerek yok:

```bash
cargo xtask net-diagnose
cargo xtask net-diagnose -- --turn turn:sunucu.com:3478 --user AD --pass SIFRE
teamsync.exe --diagnose-net                    # kurulu uygulamayla, pencere açmadan
```

Bu komut STUN erişimini, NAT tipini (simetrik NAT doğrudan P2P'yi öldürür),
CGNAT olup olmadığını (mobil veride tipik, `100.64.0.0/10`), Cloudflare WARP
tünelini, sinyalleşme brokerlarını ve — verilirse — TURN sunucusuna gerçek bir
Allocate isteğini tek tek ölçer ve sonunda o ağda sesin kurulup kurulamayacağını
açıkça söyler.

> **Mobil veri notu:** mobil operatörler CGNAT kullanır. CGNAT adresi dışarıdan
> erişilemez (port yönlendirme işe yaramaz, o bağlantıda relay barındırılamaz),
> ama NAT *cone* tipindeyse giden bağlantıyla delik açma yine de kurulur. Ses
> ancak NAT **simetrikse** kurulamaz; o zaman tek yol TURN relay'dir. Ayarlar >
> Bağlantılar bölümüne çalışan bir TURN sunucusu girilmelidir — odada **tek
> kişinin** girmesi yeterlidir, bilgiler diğer katılımcılara otomatik paylaşılır.

### RNNoise gürültü engelleme

Uygulamadaki RNNoise seçeneği, ücretsiz ve açık kaynak RNNoise modelini
(`nnnoiseless`, Rust'a taşınmış hâli) WebAssembly olarak 48 kHz mono mikrofon
zincirinde bir AudioWorklet içinde çalıştırır. Model uygulamayla birlikte gelir;
hesap, API anahtarı veya internet bağlantısı gerekmez. AudioWorklet başlatılamazsa
çağrı kesilmeden Chromium'un sistem gürültü engellemesine otomatik dönülür.

## Proje Yapısı

- `crates/app` — native kabuk (`teamsync.exe`): pencereler, 1.x verisinin aktarılması, tepsi, kısayollar, uzaktan
  kontrol, güncelleyici, paylaşılan tarayıcı + reklam engelleyici, ağ teşhisi
- `crates/ui` — WebAssembly'ye derlenen arayüz (eski `renderer.js` ve `js/**`)
- `crates/core` — saf mantık: şifreleme, MQTT kodlayıcı, hesap kodları, sunucu durumu,
  küfür filtresi (birim testli)
- `crates/rnnoise` — gürültü engelleme modülü
- `crates/xtask` — derleme, paketleme, uçtan uca testler, i18n denetimi
- `web/` — arayüz işaretlemesi, stiller ve görseller
- `resources/` — dil katalogları, emoji kısa kodları, bilinen oyunlar listesi
- `supabase/` — veritabanı şeması (Supabase SQL düzenleyicisinde bir kez çalıştırılır)
- `docs/` — tanıtım sayfası
- `tools/i18n/` — çeviri taslağı araçları

`target/` yeniden üretilebildiği için Git tarafından izlenmez.

## 📄 Lisans

MIT
