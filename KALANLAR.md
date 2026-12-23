# Kankord Rust sürümü: ne yapıldı, ne kaldı

Hedef: JavaScript sürümündeki (1.0.20 ve sonrasındaki hata düzeltmeleri) her şeyi bu
Rust sürümüne (2.0.0) taşımak. Bundan sonra yeni kod yalnızca burada yazılır.

Son güncelleme: 23 Aralık 2026

> Kodun tamamı bu dalda. Kurulum dosyası GitHub'da **deneme sürümü** olarak duruyor:
> `v2.0.0-beta.1` (Kankord). Eski uygulamadaki "Güncel" düğmesi deneme sürümünü
> görmez; herkes 1.0.20'de kalır.

## Yapıldı ve çalışan uygulamada denendi

- Ses iki yönde. Sustur, sağırlaştır, Bas-Konuş: kapalıyken karşıya hiç ses gitmediği
  ölçüldü.
- **1.0.20 ile birlikte, iki yönde:** oda (ses, susturma, sohbet, kurucunun susturması,
  kurucu çıkınca yetkinin geçmesi), arkadaşlık isteği, uçtan uca şifreli özel mesaj,
  birebir arama (açma, reddetme, vazgeçme, kapatma), grup, grup araması, sunucu
  (davet, mesaj, atma), sunucu ses kanalı, ekran paylaşımı, profil resmi.
- 1.x'ten geçiş: dolu bir 1.0.20 deneme profili eksiksiz taşındı; eski dosyalar
  değişmedi. İkinci kez açınca boş hesap açılmıyor, çalışan pencere öne geliyor.
- Birebir arama, aynı anda arama, uzaktan kontrol izni, ekran paylaşımı.
- Çevrimiçi durumu, odaya katılma isteği, kısayollar, ayar panelleri.
- Etkinlikler: anket, beyaz tahta, çark, oyunlar, Vampir Köylü, ortak tarayıcı ve
  güvenli mod.
- İngilizce arayüzde Türkçe metin kalmadığı taraması.
- Yeni ad (Kankord) ve yeni tilki simgesi (tanıtım sitesinde simge hâlâ eski).

## Düzeltilen önemli hatalar

- [x] Odadan çıkınca mikrofon, paylaşım durunca ekran yakalaması kapanmıyordu (eski
      Rust kodunda da vardı). İkisinin de kapandığını artık test ölçüyor. Aynı hata
      geri gelmesin diye `clippy.toml` denetimi eklendi:
      `cargo clippy -p teamsync-ui --target wasm32-unknown-unknown -- -A clippy::all -D clippy::disallowed_methods`
- [x] Uygulama ikinci kez açılınca boş bir hesapla başlıyordu.
- [x] Eski sürümü kaldıran kurulum adımı 1.0.20'yi bulamıyordu.
- [x] Oyun listesi kurulum paketine girmiyordu; artık exe'nin içinde.
- [x] Aynı anda aramada fazladan "cevapsız" kaydı kalıyordu.

## Yapıldı, henüz çalışırken denenmedi

- Üç MQTT sunucusundan biri kesilince konuşmanın sürmesi.
- Kurucu: bağlantısı en iyi olana geçiş, devir, yasaklama ve kaldırma.
- Mikrofon çıkıp takılınca geri gelme; mikrofonsuz odaya girme.
- Ses kaydı, arama sesleri, Bağlantılar sayfası, oda QR kodu, temalar.
- Hesaplar gerçek Supabase ile: giriş, hesap değiştirme, kullanıcı adı, giriş kodu,
  mesaj yedeği.
- Engelleme, grup anahtarı yenileme, sunucu ses kanalında anahtar yenilenmesi, ses
  kanalı değiştirince adın eski kanaldan silinmesi.
- Bas-Konuş tuşu ve uzaktan kontrol gerçek klavye, fare ve ikinci ekranla.

## Sırada

- [x] Kurulum dosyası üretildi, içinden çıkan uygulama açılıyor.
- [ ] Kurulum dosyasını gerçek bir bilgisayarda 1.0.20 üzerine kurmak: hesap, eski
      mesajlar ve sesli konuşma yerinde mi?
- [ ] Ardından uygulama içinden güncelleme denemesi.
- [ ] 1.0.20 ile UNO, lobiler ve birlikte izleme denemesi.
- [ ] Yeni testler: arama sesleri, mesaj yedeği, grup çoklu cihaz, oda dosyası, tema,
      etkinlikte kurucu değişimi.
- [ ] Pencere arkadayken mesaj ve grup araması bildirimi.
- [ ] Telefon sürümü: yetkilinin susturma ve atma komutu telefonda işlemiyor.

## Yayınlamadan önce

- [ ] Yukarıdaki kurulum denemesi bitmeli: hesaplar kaybolmamalı.
- [ ] Herkese güncelleme: `Cargo.toml` sürümünü `2.0.0` yapıp `main` dalına göndermek.
      Bu, herkesin uygulamasını kendiliğinden günceller; yalnızca istenince yapılır.
- [ ] Tanıtım sitesindeki ad ve simge.
