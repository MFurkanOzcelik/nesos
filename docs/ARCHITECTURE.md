# Mimari (taslak)

Durum: **Aşama 4 tamam (araç sayfaları) — arayüz yığını: Slint 1.19.1 (yazılım çizici).** Bu belge kararlar netleştikçe güncellenir.

## Ad: Nesos (2026-12-30'a kadar Adacık)

Kullanıcının gördüğü her yerde ad "Nesos": metinler, `Nesos.exe`, `Programs\Nesos`, kısayollar, kurulum
dosyası, `Resimler\Nesos`, `İndirilenler\Nesos`. Şunlar bilerek eski adda kaldı:
- `com.adacik.app` (bildirim kimliği, açılış ve kaldırma kaydı) ve `%APPDATA%\klon-notch`: ayarlar ve 1.3.0'dan geçiş.
- `X-Adacik` başlığı (Claude ayar dosyasındaki kancalar) ve telefondaki `adacik.dev` kaydı: eşleşmeler.
- `adacik-updater` klasörü. GitHub deposunun adı da `nesos` oldu; 1.3.0 ve 1.4.0 eski adresi (`adacik`) sorar ve GitHub'ın
  yönlendirmesiyle bulur. **`adacik` adıyla yeni depo açılmaz:** yönlendirme biter, o sürümler güncelleme alamaz.
- Crate adları, `ADACIK_*` ortam değişkenleri, pencere sınıfları: yalnız kodda görünür.

Kurulum eski adla kurulmuş sürümü bulursa programı `Programs\Nesos`a taşır (kullanıcının seçtiği klasör
değişmez), eski `Adacik.exe`yi ve kısayolları siler. Eski klasörde başka dosya varsa klasöre dokunulmaz;
`Resimler\Adacık` ve `İndirilenler\Adacık` içindekiler yerinde kalır.

## Karar kaydı: arayüz yığını (2026-12-01)

Aynı yöntemle ölçüldü (release, 15 sn boşta, 3 ölçüm ort.):

| | Win32 + D2D | Slint (software) | Electron 1.3.0 |
|---|---|---|---|
| Kapalı ada private | 5,1 MB | 3,2 MB | 175 MB (helper hariç) |
| Kapalı ada WS | 16,9 MB | 17,4 MB | 376 MB |
| Boşta CPU | ~0 | 0 | – |
| İkili | 0,14 MB | 7,9 MB | – |
| Tek panel kodu | ~950 satır | ~324 satır | – |

**Karar: Slint.** RAM daha düşük; metin kutusu, IME, Türkçe giriş, düzen hazır. Uygulamada onlarca sayfa
var, Win32'de bunları (liste, kaydırma, widget) elle yazmak asıl maliyet olurdu.

**Bilinen riskler / kurallar:**
- `slint = "=1.19.1"` sabit; `unstable-winit-030` API'si (pencere kancası, HWND) küçük sürümde kırılabilir.
  Yükseltme yalnızca ölçüm + deneme ile.
- Feature'lar: `std, compat-1-2, backend-winit, renderer-software, unstable-winit-030`. femtovg/skia yok.
- Erişilebilirlik (AccessKit) kapalı; açılması RAM ölçümüyle ayrıca karara bağlanacak.
- Tıklama geçirme: `SetWindowRgn` dikdörtgen bölge (kapanırken animasyon bitince küçülür); `bRedraw=FALSE`.
  Pencereden `WS_CAPTION/WS_SYSMENU/WS_THICKFRAME` kaldırılır (yoksa bölge atanınca başlık çubuğu çıkıyor).
- Panel içeriği `if open:` ile yalnızca açıkken oluşturulur (tembel yükleme).
- Başlangıç kodu: `spikes/slint-sw/src/main.rs`.

## Karar kaydı: `windows` crate'i (2026-12-02, Aşama 3b)

WinRT, genel medya oturumuna (GSMTC: başlık, kapak, oynat/duraklat) erişmenin tek yolu; Core Audio
geri çağrıları (`IAudioEndpointVolumeCallback`, `IMMNotificationClient`) COM arayüzü uygulamayı
(`#[implement]`) gerektiriyor. `windows-sys` ikisini de vermiyor. Kullanıcı onayıyla yalnızca
`crates/win`'e eklendi: `windows = "0.101"` (varsayılan özellikler: `std` → async `.join()`,
proc-macro'lar yalnızca derleme anında) + `#[implement]`'in yol olarak istediği `windows-core`
(aynı paket ailesi, ek kütüphane değil).

Ölçüm (`spikes/winrt-cost`, RoInitialize MTA + GSMTC yöneticisi + CurrentSessionChanged + endpoint
volume, boşta): private +1,4 MB, WS +10,7 MB, ~+7 iş parçacığı, ikili +13 KB. Uygulamada (Aşama 3b,
kapalı ada, medya yok): 4,05 → 4,62 MB private, 17,8 → 24,3 MB WS.

Aşama 4'te yalnızca özellik eklendi (yeni crate yok): `windows` → `Data_Xml_Dom`, `UI_Notifications`
(zamanlayıcı bildirimi); `windows-sys` → `Win32_Media_Audio` (`PlaySoundW`), `Win32_UI_Input_KeyboardAndMouse`
(renk seçicide Shift). `adacik-ui` artık `adacik-tools` ve (core ile aynı sürüm/özellikte) `serde_json`
kullanıyor.

## Karar kaydı: sıkı düzen — "D · Akıllı düzen" (2026-12-06)

Kullanıcı "ekranda çok yer kaplıyor" dedi, D seçeneğini seçti. **Yazı boyutları aynı**; küçülme boşluk,
iç dolgu, aralık, ikon/kontrol boyutu ve sütun genişliklerinden. Tıklama hedefleri en az eskisi kadar
(çoğu 28 px; zaten daha küçük olan zamanlayıcı kutusu düğmeleri 26×24 kaldı).

| | Önce (Electron ölçüsü) | Sonra |
|---|---|---|
| Ana panel penceresi (hava + 3 satır + medya) | 747×278 | 640×210 |
| Hücre / aralık / panel dolgusu | 76,5×64 / 8 / 16-20 | 66×50 / 6 / 12 |
| Hava kartı / medya sütunu | 150 / 161 | 128 / 138 |
| Kapalı: medya, ses, bildirim, etkinlik | 270×38, 236×38, 320×50, 340×46 | 236×32, 206×32, 280×44, 296×40 |
| Kapalı: bilgi (pil), boşta | 168×30, 140×8 | 146×26, 122×8 |
| Alt sayfalar | en çok 780×646 | en çok 640×360 |

- Izgara ölçüleri tek yerde: `core::grid::geo` (Rust) ve Slint `Board` global'i (aynı değerler);
  kapalı ölçüler `core::closed::size` / `IDLE` / `IDLE_NEAR`, boşta hover bölgeleri bunlardan türer.
- Alt sayfa başlığı 66 yerine 54 px (`ui::PAGE_TOP`); aynı içerik alanı 12 px daha kısa panel.
- Sığmayanlar içeride kayar, ana eylemler sabit kalır: ayarlar (iki sütun kayar, düğme satırı
  altta), bağlı takvimler (besleme listesi kayar),
  hızlı başlat (3 satırdan fazlası kayar), pano ve bildirimler (liste zaten kayıyordu). Hesap makinesi
  yoğunlaştırıldı (38 px tuşlar, 76 px ekran).
- Hava kartı yalnızca 3 satırda dikey (2 satırda tek satır düzeni; 106 px'e dikey içerik sığmıyor).
- Kutu düzenleme panosu aynı hücrelerle: 600 → 502 → **360 px** (2026-12-07; diğer sayfalarla aynı sınır).
  Pano bir sayfa kutusunu ve sonrakinin üst 48 px'ini gösterir (248 px), tekerlekle ve sürüklerken
  kenarda kayar; görünen sonraki sayfa bırakma hedefi olarak da kullanılır.

## Karar kaydı: yazı tipi — Segoe UI Variable (2026-12-27)

Kullanıcı 2026-12-07'de seçtiği Inter'i Smooth uyumu için bıraktı. `default-font-family: "Segoe UI Variable
Text"`: Windows 11'in kendi yazı tipi, ikiliye hiçbir şey gömülmez. Windows 10'da bu aile yoktur; Slint
sistemin yazı tipine (Segoe UI) düşer. Arayüz 400/500/600 kullanır.

- **Eşit genişlikli rakamlar (`Num`):** Segoe'nun "1"i öteki rakamlardan dardır, Slint 1.19'da
  `font-feature` olmadığı için `tnum` istenemez. Ekranda akan sayılar (saat, zamanlayıcı, kronometre,
  ses, medya konumu, işlemci/bellek) `Text` ile değil `Num` ile yazılır: her rakam "0" genişliğinde bir
  hücrede durur. Sabit sayılar (derece, tarih, pil) `Text` kalır.
- **Optik boy:** Smooth 18 px ve üstünde "Display" kesimini kullanır. Slint (fontique) yazı tipinin `opsz`
  eksenini ayarlamaz, bu yüzden büyük yazılar da "Text" kesimiyledir; fark harf aralığındadır.
- **Ölçü:** boyutlar aynı kaldı. Segoe'nun satırı Inter'inkinden yüksektir (1,33'e 1,21); iki satırla
  sınırlanan şarkı adlarının yüksekliği buna göre ayarlandı.
- **Bilinen sınır (önceden de vardı):** renkli emoji (😀) yazılım çizicide görünmüyor; tek renkli semboller
  (✓ ★ → ⌘) ve CJK yedekten çiziliyor.

## İlkeler

- **Lisans:** GPL-3.0 (kullanıcı kararı, 2026-12-30). Yeni bağımlılığın lisansı bununla uyumlu olmalı.

1. **Tek süreç.** C# yardımcı süreci yok; Windows bağlantıları aynı süreçte, kendi iş parçacığında.
2. **Olay güdümlü.** UI iş parçacığı yalnızca bir olay geldiğinde uyanır (pencere mesajı, kanal + `PostMessage`
   ile uyandırma). Animasyon yalnızca oynarken kare ister; boştayken zamanlayıcı çalışmaz.
3. **Tembel yükleme.** Panel/sayfa açılmadan onun kaynakları (görsel, font önbelleği, ağ istemcisi) yüklenmez;
   kapanınca büyük önbellekler bırakılır.
4. **Uyumlu veri.** `%APPDATA%\klon-notch\state.json` okunur/yazılır (atomik yazma: geçici dosya + rename).

## Crate'ler

| Crate | Sorumluluk | Bağımlı olabileceği |
|---|---|---|
| `core` | Durum modeli, ayarlar (serde ile mevcut JSON), `Event`/`Command` türleri | — |
| `tools` | Saf mantık: hesap makinesi, metin araçları, kur ayrıştırma, ICS, QR, komut çubuğunun cümle çözücüsü | `core` |
| `win` | Win32/WinRT: medya oturumu, ses/parlaklık, bildirimler (WNF tetikli), kamera/mikrofon, indirmeler, Bluetooth, Rahatsız etme, pano dinleyici, OCR, ikon çıkarma | `core` |
| `net` | Hava, kur, çeviri, şarkı sözü, ICS indirme, güncelleme kontrolü (engelleyici, küçük HTTP istemcisi) | `core` |
| `phone` | Yerel ağ HTTP sunucusu, XSalsa20-Poly1305, eşleştirme, dosya kuyruğu | `core` (+ `windows-sys`: sistem RNG, bağdaştırıcı listesi; `crypto_secretbox`) |
| `ui` | Pencere, çizim, animasyon, düzen, giriş (yığın Aşama 0'da seçilecek) | `core` |
| `adacik` (bin) | Bağlar: iş parçacıklarını başlatır, olayları UI'a yönlendirir | hepsi |

`ui` dışındaki crate'ler UI yığınını bilmez. Aralarındaki tek sözleşme `core` içindeki türlerdir.

## İş parçacığı modeli

```
 win-thread(ler)  ─┐
 net-worker       ─┼─> mpsc<Event> ──> UI thread (PostMessage ile uyandırılır)
 phone-server     ─┘                     │
                                         └─> mpsc<Command> ──> ilgili worker
```

- **Uyandırma (Aşama 2):** `core::event::channel()` → `EventSender`/`EventReceiver`. Worker `mpsc`'ye yazar;
  bekleyen uyandırma yoksa UI'ın verdiği waker çağrılır (patlamada tek uyandırma). Waker
  `slint::invoke_from_event_loop` — winit bunu kendi iş parçacığı penceresine `PostMessageW` ile iletir; yani
  ayrı bir `PostMessage` + alt sınıf yerine aynı mekanizma, HWND oluşmadan önce de kuyruklar. Boşta maliyet 0.
- **Kayıt:** tek `adacik-saver` iş parçacığı (`core::store::Saver`), `Command::SaveSettings` ile 300 ms
  debounce (Electron `saveStore`), çıkışta bekleyen kayıt yazılır. Bellekte yalnızca `settings` tutulur;
  yazarken dosya yeniden okunup diğer anahtarlar korunur. Okunamayan dosyada kayıt kapalıdır (dosyaya dokunulmaz).
  Deneme/test için `ADACIK_STATE` ortam değişkeni dosya yolunu değiştirir.
- **Sistem izleyici (Aşama 3a):** `adacik-sys` iş parçacığı (`win::spawn_system_watch`), gizli üst düzey
  pencere (yalnız-mesaj penceresi yayın mesajlarını almıyor) + `GetMessageW`. Pil
  (`RegisterPowerSettingNotification` AC/DC + yüzde, `PBT_APMPOWERSTATUSCHANGE`), ekran açık/kapalı ve
  oturum kilidi (`ScreenActive`), `WM_TIMECHANGE`/uyanma (`TimeChanged`), tam ekran (WinEvent:
  `EVENT_SYSTEM_FOREGROUND` + yalnızca ön plandaki sürece bağlı `EVENT_OBJECT_LOCATIONCHANGE` +
  `WM_DISPLAYCHANGE`). Rahatsız etme: WNF aboneliği (`RtlSubscribeWnfStateChangeNotification`, ntdll'den
  dinamik); geri çağrı ntdll iş parçacığında, doğrudan `EventSender`'a yazar. 3 sn süzgeç UI'da.
- **Saat:** UI'da tek `slint::Timer`, dakika (saniye gösteriliyorsa saniye) sınırının 40 ms sonrasına tek atış; yalnızca info hapı
  görünürken (ekran açık, kilitsiz, tam ekranda gizli değil) kurulur.
- **Medya + ses (Aşama 3b):** `adacik-media` iş parçacığı (MTA), kanalda uyur. GSMTC olayları ve
  `IMMNotificationClient` yalnızca kanala mesaj atar; ses düzeyi geri çağrısı doğrudan UI'a yazar.
  Kapak Windows codec'iyle (BitmapDecoder) 128 px kareye kırpılıp ölçeklenir; tam boy görüntü yığına
  girmez. **Kapak kopyaları (`ui::art`):** yazılım çizici görüntüyü en yakın komşuyla ölçekliyor ve
  görüntü kırpmasında köşe yarıçapını yok sayıyor; bu yüzden UI parça başına bir kez (ve ölçek
  çarpanı değişince) her yer için fiziksel piksel boyutunda kopya üretir: hap 22/6, sayfa 108/12
  (duraklatınca 100 px; Electron'un .93'ü yerine 100/108, iki boyut da tam piksel kalsın diye)
  mantıksal px/yarıçap. **Medya kutucuğu (2026-12-08):** kapak kutucuğun tamamını kaplar
  (`art::tile_cover`: kareden kutucuk oranında ortadan kırpılır, köşe yarıçapı kutucuğunki, 12 px);
  boyut ızgaraya bağlı olduğu için kutucuk kendi mantıksal boyutunu ve tasarımını
  `Media.tile-size` ile bildirir, kopya yalnız panel içeriği bağlıyken tutulur (138×162'de ~90 KB),
  içerik kaldırılınca bırakılır. Alt kısım kopyaya pişirilmiş bir gölgeyle koyulaşır: metin
  bandındaki en parlak %1 dışı pikselin bağıl parlaklığı 0,12'ye inecek kadar (beyaz başlıkta
  ≥6:1, %82 beyaz sanatçıda ≥4,5:1), en az 0,7 çarpan. Büyük tasarım: başlık en çok 2 satır, sanatçı,
  sade önceki/oynat/sonraki (oynat yarı saydam beyaz daire, Electron'un dolu vurgu dairesi yerine);
  geniş tasarım: başlık + sanatçı, başlık tek satıra sığmazsa iki satır ve sanatçı gizlenir.
  Electron'un bulanık `.mbg` arka planı (`glow::tile`) kaldırıldı. Küçültme ayrılabilir üçgen süzgeç (küçültürken alan
  ortalaması, büyütürken çift doğrusal), köşeler alfa kanalında kenar yumuşatmalı. Hap ve kutucukta
  üstte 1 fiziksel px saç teli (koyu temada %10 beyaz, açıkta %10 siyah); sayfa kopyası yalnız sayfa
  açıkken tutulur ve kenarlarından kenarın %18'i boyunca alfa sönümüyle arkadaki bulanık kapağa erir
  (`art::PAGE_MELT`; 0 yapılırsa saç teli + hafif gölgeli düz yuvarlak köşeye döner). Yeni kapak iki
  yuva (`a`/`b`) arasında 250 ms ease-out çapraz geçişle gelir (hareket azaltmada anında); gizlenen
  yuva 300 ms'lik tek atışlık zamanlayıcıyla boşaltılır. Kaynak kapak Rust'ta tutulur (64 KB; parıltı
  da ondan hesaplanır). Test: `ADACIK_TEST_COVER=1` gerçek oturum yerine iki parçalı sahte oynatıcı. Tek zamanlı uyanma: parça değişince kapak 5 sn ve 12 sn sonra yeniden okunur (bazı
  oynatıcılar kapağı olay göndermeden geç koyuyor; Electron 20 sn boyunca ~2 sn'de bir okuyordu).
  UI → medya: `win::MediaControl` (`core::event::MediaCommand`).
- **Bas dalgası (2026-12-08):** kapalı mini hapta, hap görünür + çalıyor + `settings.bass` (varsayılan
  kapalı, kullanıcı kararı 2027-01-01) + hareket azaltma kapalıyken (`Island.wants-bass`) `win::BassWatch` bir `adacik-bass` iş
  parçacığı açar; koşul bozulunca durdurma olayı tetiklenir, iş parçacığı çıkar. WASAPI loopback
  (varsayılan çıkış, `eRender/eMultimedia`, paylaşımlı mod, `AUDCLNT_STREAMFLAGS_EVENTCALLBACK`):
  `WaitForMultipleObjects` paket olayı + durdurma + "varsayılan aygıt değişti" (`IMMNotificationClient`)
  üzerinde uyur; ses yokken motor paket göndermez. Tek zamanlı bekleme: açılış hatasında 5 sn sonra
  yeniden deneme (aygıt yok / özel modda meşgul). Örnekler `core::bass::BassMeter`'dan geçer
  (mono → 2×2. derece Butterworth alçak geçiren, 120 Hz → hızlı atak 6 ms / yavaş bırakma 180 ms
  zarf → 4 sn'lik otomatik kazanç → 0..1) ve bırakılır; yalnız bir `AtomicU32` (son okumadan beri en
  yüksek düzey) paylaşılır. Ses saklanmaz, diske/ağa gitmez. UI düzeyi ayrı uyandırma olmadan
  zaten çalışan 30 fps `Ticker` karesinde alır (`bass::smooth`, kare başına ×0,82 sönüm), değişmediyse
  yazmaz. Görsel: hapın içinde, alt %42'sinde kapağın baskın renginde (`art::tint`; gri kapakta vurgu
  rengi) yükselen soluk bir bant; metnin üstüne binmez. Hapın gölgesini renklendirmek denendi:
  kapalı hapın pencere bölgesi dar olduğu için gölgenin kare kenarı göründü, bırakıldı. Hareket
  azaltmada atmaz, sabit hafif ışık. Hatalar veri içermeden loglanır (HRESULT). Test:
  `ADACIK_TEST_BASS=1` yakalama yerine 120 bpm sahte vuruş.
- **Bildirimler (Aşama 3c):** `adacik-notif` iş parçacığı (MTA), kanalda uyur. Kaynak
  `UserNotificationListener` (paketsiz uygulamada Windows "Bildirim erişimi" genel gizlilik
  anahtarına bakar; bu makinede `Allowed`). Okuma, kabuğun iki toast WNF durumuna
  (`0x0D83063EA3BD0035`, `0x0D83063EA3BC1035`) `RtlSubscribeWnfStateChangeNotification` ile
  abonelikle tetiklenir: sinyalde hemen bir okuma + 400 ms sonra bir tekrar (toast henüz
  kaydedilmemiş olabilir). Yoklama yok (helper ~3x/s damga okuyup 10 sn'de bir güvenlik okuması
  yapıyordu). Görülen kimlikler yalnızca Eylem Merkezi'ndekiler kadar tutulur. İkon: toastun logosu
  (`notifIcons[app]`) ve Uygulamalar klasöründen `IShellItemImageFactory` 64 px (`appIcons[aid]`),
  ikisi de `norm_icon` ile kırpılıp 64 px PNG base64 olarak saklanır. Bellekte yalnızca geçmiş
  (≤150) ve ikon anahtar adları durur; ikonlar sayfa açılınca dosyadan **yalnızca istenen anahtarlar**
  ayrıştırılarak (`notif::read_icons`, diğer değerler `IgnoredAny`) okunur, en çok 48 adet 64 px RGBA
  (≤0,75 MB), panel kapanınca adadaki hariç bırakılır. Kayıt: `Command::Patch` (`Set` /
  `MapInsert`), Saver aynı 300 ms debounce ile dosyayı yeniden okuyup uygular.
  Giriş kodu (`notif::login_code`): "kod, doğrulama, code…" kelimesine yakın 4–8 hane adada kopyalama düğmesi olur,
  bildirim 12 sn kalır, geçmiş kartında da durur. Kod ayrıca saklanmaz ve loga yazılmaz. `notifMute`: seçilen
  uygulamanın bildirimi adada çıkmaz, geçmişe yazılır; anahtarı uygulama süzülünce sayfanın üstündedir.
  Ölçüm (release, kapalı, medya çalarken, 2 tur A/B): private +0,85 MB, WS +2,7 MB, +2-3 iş parçacığı.
- **Pencere boyutu sayfaya göre:** her sayfanın kendi panel ölçüsü var (`ui::page_size`; aşağıdaki
  "Sıkı düzen" kararıyla en çok 640×360; tablosu olmayan sayfa ana ızgaranınkini). Pencere sabit
  640×210 yerine o sayfa açıkken büyür (önce
  pencere, sonra panel), panel küçülme animasyonu bitince geri döner; yazılım çizicinin tamponu yalnızca
  gerektiği sürece büyük. Genişleyen pencere (QR: 768) tek `SetWindowPos` ile hem taşınır hem büyür
  (`win::place_window`), ada ekranda kaymaz.
- **Araç sayfaları (Aşama 4):** mantık `adacik-tools`'ta, `ui::tools` yalnızca değerleri Slint
  global'lerine (`Calc`, `TextTool`, `Colors`, `Tmr`, `Qr`) taşır. Kayıt: `calcHist`, `colors` üst
  düzey anahtar → `Command::Patch`; `settings.timer`, `settings.qr`, `settings.rad` tipli ayarların
  parçası → bellekteki `Settings` güncellenip `Command::SaveSettings` (Patch ile yazılsaydı sonraki bir
  ayar kaydı eski kopyayı geri yazardı). Sayılar `JSON.stringify` gibi yazılır (tam sayı ".0"suz,
  NaN/Infinity `null`).
  - **Zamanlayıcı:** tek `slint::Timer`, tek atış. Süre ekranda görünürken (adanın yanındaki balon, ana ızgara,
    zamanlayıcı sayfası) bir sonraki saniye sınırına (+20 ms), görünmüyorsa yalnızca bitiş anına
    kurulur; çalışmıyorsa hiç kurulmaz (Electron 250 ms'de bir yokluyordu). Kronometre sayfasının
    salise göstergesi ve bitince sallanma 30 fps `Ticker` ile, yalnızca görünürken. Bitince: ses
    (`win::chime`: üç notalı sinüs bellekte WAV olarak üretilip kısa ömürlü bir iş parçacığında
    `PlaySoundW` ile çalınır, iş parçacığıyla bırakılır), sessiz Windows bildirimi (bildirim iş
    parçacığında `ToastNotificationManager`, AUMID `com.adacik.app`; dinleyici kendi bildirimimizi
    almaz); balon ayardan kapalıysa ya da süre yeniden başladıysa adada kısa mesaj (toast). Kapalıyken toast için pencere bölgesi 1,7 sn hapın altına uzar.
  - **Metin araçları** (2027-01-01): sayfa düzenlenebilir bir alandır, açılınca kopyalanan metin içindedir
    (≤50 KB); on araç üç grupta, her biri alandaki metni değiştirir, "Geri al" en çok 20 adım döner. Elle
    yazılan metin oturum boyunca kalır, yalnız bakılan kalmaz. Pano yalnız "Kopyala" ile yazılır.
  - **Renk seçici:** `win::pick_color` kendi iş parçacığında: imlecin olduğu ekran bir kez `BitBlt`
    ile dondurulur, en üstte tam ekran bir pencere onu ve 11×11 piksellik büyüteci GDI ile çizer;
    yalnızca fare/ok tuşu hareketinde iki büyüteç dikdörtgeni yeniden boyanır. Ada çekimden önce boş
    pencere bölgesiyle gizlenir (gizlemek ön planı başka uygulamaya verir, seçici klavyeyi alamaz).
    Ekran kopyası (1920×1080'de 8 MB) seçici kapanınca bırakılır.
  - **QR:** önce tür seçilir (bağlantı, Wi-Fi, kişi, metin), kodun metnini `qr::payload` kurar: Wi-Fi
    `WIFI:T:WPA;S:…;P:…;;`, kişi vCard 3.0, şemasız adrese `https://`. Yazılanlar yalnız bellekte durur
    (Wi-Fi parolası hiçbir yere kaydedilmez). Desen, köşe, arka plan ve alt yazı renk satırının sonundaki düğmenin
    altında. `qr_svg` → `Image::load_from_svg_data` (Slint'in `svg` özelliği arka uçla zaten açık; ek
    bağımlılık yok). Görüntü yalnızca sayfa açıkken tutulur. Kopyala/PNG aynı SVG'yi 1024 piksel
    genişlikte çizer; PNG'ye çevirme arayüz iş parçacığı dışında (pano iş parçacığı / kısa ömürlü iş parçacığı).
  - Ölçüm (release, 15 sn boşta, 3 örnek ort.): kapalı ada açılışta 5,4 MB private / 27,7 MB WS
    (Aşama 3 ile aynı). Bir sayfa açılıp kapandıktan 15 sn sonra: hesap 6,9 MB, QR 7,1–7,8 MB
    (bütçe ±3 MB içinde; kalan ~1,6 MB her sayfada görülüyor, QR'ye özgü ek ~0,2–0,7 MB).
- **Referanstan bilinçli sapma (tam ekran):** başlık çubuğu olan büyütülmüş pencere tam ekran sayılmaz.
  Otomatik gizlenen görev çubuğunda çalışma alanı tüm ekran olduğundan helper.cs kuralı her büyütülmüş
  pencerede adayı gizliyordu; gerçek tam ekran (Chromium F11/video, oyunlar) başlığı kaldırır.
- **Ağ (Aşama 5a):** `adacik-net`, yeni crate eklenmeden Windows WinHTTP ile (`windows-sys` +
  `Win32_Networking_WinHttp`): engelleyici HTTPS GET + JSON, `WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`
  (sistem proxy/PAC), TLS Schannel, yalnızca gzip açma (deflate kapalı: Open-Meteo "deflate"
  gönderince WinHTTP çözemiyor, `WinHttpReadData` E_ABORT). Zaman aşımı her adıma ve tüm okumaya
  (hava 8 sn, kur 12 sn; Electron AbortController). URL loga yazılmaz (şehir adı taşıyabilir).
  İş parçacığı: her iş kendi kısa ömürlü `adacik-net` iş parçacığında (256 KB yığın), sonucu
  `Event::Weather` / `WeatherSearch` / `Rates` ile bildirir ve biter; kalıcı worker yok (istekler
  seyrek ve kullanıcı eylemiyle başlıyor). UI aynı türden tek iş tutar (Electron `busy`).
  - **Hava:** `core::weather` (`weather` önbelleği, mevcut biçim; 20 dk TTL, otomatik konum 24 sa).
    Konum: `settings.weatherLoc` > geçerli otomatik konum > ipwho.is, olmazsa get.geojs.io; adı en
    yakın Open-Meteo arama sonucuyla Türkçeleştirilir. Yalnızca kart/sayfa görünürken istenir; ana
    ızgara ya da hava sayfası açıkken 10 dk'da bir yeniden sorar (`slint::Timer`, panel kapalı ya da
    ekran kapalı / kilitliyken durur — `ScreenActive`). İkonlar ve sayfadaki eğri Rust'ta üretilen SVG,
    yalnızca panel açıkken.
    - Tahmin 7 günlük saatlerle gelir (`WeatherData.hours`, günde 24, ilk günün gece yarısından; durum
      dosyasında ~5 KB sayı listesi) ve yerin saat farkını taşır (`offset`). İkisi de eski dosyalarda
      yoktur: öyle bir önbellek taze sayılmaz.
    - Tutarlılık kuralları `core::weather`'dadır ve ekrandaki her özet oradan çıkar (`outlook`): gün
      simgesi servisin günlük kodu değil (o günün en kötü anıdır) saatlerin çoğudur; yağış simgesi
      varsa yüzde de vardır, %50'den sonra simge yağıştır; "Bugün" yerin kendi tarihidir, sırası değil;
      bugünün simgesi ve yağışı kalan saatlerindir; ölçüm bir saatten eskiyse "şimdi" o saatin
      tahminidir ve kaç saatlik olduğu yazar.
  - **Döviz:** `core::rates` (`fxCache`, 6 sa TTL), open.er-api.com; çevirici `adacik_tools::fx`.
    Altın ve düne göre değişim bu kaynakta yok; ikisi jsDelivr'deki açık `currency-api` günlük
    dosyalarından gelir (anahtarsız, tarihle istenir). Kurlar hemen, bu ekler ikinci bir `Event::Rates` ile
    gelir; ekler alınamazsa altın satırı ve oklar görünmez. Değişim aynı kaynağın iki gününden hesaplanır
    (`fxCache.days`: kod → [son gün, önceki gün]), iki kaynak karıştırılmaz. Altın tabloda `GAU` (gram)
    adıyla durur ve ons fiyatından gelir; kuyumcu fiyatı değildir. "5 gram altın kaç tl" komut çubuğunda da çalışır.
    Kur tablosu (HashMap) yalnızca sayfa açıkken kurulur. Hesap makinesi Electron'da da kur
    kullanmıyor, bağlanmadı.
  - Ölçüm (release, aynı yöntem): kapalı boşta değişiklik yok (5,3–5,5 MB private, 2 tur A/B).
    Panel bir kez açılıp kapandıktan 15 sn sonra: önbellek taze (ağ yok) 6,0–6,1 MB, istekli
    7,7–8,1 MB; ~90 sn sonra 7,3 MB. Kalıcı fark ~+1,2 MB private, +1–2 iş parçacığı (WinHTTP iç
    havuzu), WS +38 MB (Schannel/kripto DLL sayfaları, paylaşılabilir). İkili +0,3 MB.
- **Çeviri, şarkı sözleri, takvim (Aşama 5b):** yeni crate yok.
  - **Çeviri:** `net::translate` (translate.googleapis → olmazsa MyMemory, 10 sn, metin loga
    yazılmaz). `ui::translate` Electron `TR` nesnesini oturum boyunca tutar (metin ≤800, kendi geri
    al/yinele geçmişi ≤100); dil seçimi `settings.tr` (`{from,to}`, tipli ayar → `SaveSettings`).
    Debounce `slint::Timer` tek atış (yazınca 450, metin değişince 150, dil 100, takas 50 ms);
    istekler sıra numarasıyla, eskisinin cevabı atılır. Sayfadan çıkınca bekleyen istek gönderilmez.
  - **Şarkı sözleri:** `net::lyrics` (lrclib get → 3 arama, Electron eşleştirme kuralları; 404
    sessiz, URL loglanmaz). Söz yalnızca çalan şarkı için tutulur, parça değişince bırakılır;
    sayfanın satır modeli yalnızca medya sayfası açıkken kurulur. Konum: medya iş parçacığı
    `TimelinePropertiesChanged` aboneliğiyle **yalnızca konum sıçradığında** (`>0,75 sn` sapma,
    oynat/duraklat, parça başı) `Event::MediaTimeline` yollar; UI `Instant` ile ileri hesaplar
    (Electron `mpos`). Satır vurgusu, süre ve mini haptaki söz satırı `Ticker` (30 fps) ile, yalnızca
    medya sayfası açık + çalıyorken ya da mini hap görünür + çalıyor + senkron söz varken.
    Satıra/çubuğa tıklama → `MediaCommand::Seek(ms)` (`TryChangePlaybackPositionAsync`). Parça
    değişince söz isteği konum raporunu (süre için) bekler, gelmezse 1 sn sonra süresiz sorar.
    Medya sayfasında kapak bulanıklığı paneli boyar (`#shell.glow`): `ui::glow` 96 px kapağı CSS ile
    aynı oranda (60 px / 1,7× panel) Gauss bulanıklığından geçirir, `saturate(1.7) brightness(.85)`
    ve .78 opaklığı uygular, panelin görünen kısmını panelin 1/3 çözünürlüğünde (760×364 → 254×122,
    ~120 KB) çift doğrusal örnekler, gürültüyle (IGN) bantlaşmayı önler. Parça ve panel boyutu başına
    bir kez hesaplanır, yalnızca medya sayfası açıkken tutulur; üstündeki gölge kapak parlaklığından
    (`--glow-dim`). Karo arka planı aynı yolla 96 px (blur 18 px, saturate 1.5). Sözlerin kenar
    sönümü yazılım çizicide maske/gradyan yazı olmadığından satır başına opaklıkla yapılır (panel
    renginde bant çizmek sözleri ayrı bir kutu gibi gösteriyordu).
    Ölçüm (release, medya sayfası açık + sözler, 15 sn, 3 örnek, 4 tur A/B, ses kaydırıcısı dahil):
    önce 9,2–9,3 MB → sonra 9,5–9,9 MB private (her iki ikilide birer ~11,3–11,5 MB aykırı tur).
  - **Ses kaydırıcısı:** medya sayfasında (`MediaCommand::Volume`/`Mute`, medya iş parçacığındaki
    `IAudioEndpointVolume`). Sürüklerken en çok 50 ms'de bir gönderilir; kendi değişikliğimizin
    geri bildirimi 1,2 sn göstergeyi açmaz ve kaydırıcıyı geri çekmez (Electron `V.hold`). Electron'dan
    fark: sessizdeyken ses ayarlamak sesi de açar (Electron arayüzde açık gösterip aygıtı sessiz
    bırakıyordu).
  - **Takvime düz yazıyla ekleme (`core::when`):** Electron yalnız baştaki "14:30"u okuyup seçili güne
    ekliyordu. Şimdi gün ve saat metnin başından ya da sonundan okunur ("yarın 15:00 dişçi", "cuma akşam
    8'de maç", "dişçi 15 ocak"); ortadaki sözcükler ada aittir. Gün yazılmadıysa seçili gün kullanılır,
    yazıldıysa takvim o güne geçer. Bugünün adı (pazar günü "pazar") gelecek haftayı, "bu pazar" bugünü
    gösterir; "saat 3" 15:00'tir, "03:00" yazıldığı gibidir. Tekrarlayan etkinlik ve bitiş saati yoktur.
    Geriye ad kalmazsa eklenmez, yazı kutuda durur.
  - **Takvim:** türler `core::calendar` (`calCache`, `calsync`, `events` mevcut biçim; `Event`
    içinde taşındığı için `tools`'tan buraya). Eşitleme tek kısa ömürlü `adacik-net` iş parçacığında
    (1 MB yığın): Windows takvimi **süreç içinde WinRT** `AppointmentStore` (`AllCalendarsReadOnly`,
    yalnızca okuma, her çağrı 15 sn sınırlı; Electron `calendar.ps1` ile PowerShell başlatıyordu),
    ICS beslemeleri aynı anda ayrı kısa ömürlü iş parçacıklarında (`Promise.all`, 256 KB yığın,
    20 sn, gövde ≤16 MB, yerel `.ics` yolu diskten), birleştirme `tools::ics::sync_all`. Sonuç
    `Event::Calendar` → `calCache` `Patch` ile yazılır. Zamanlama: açılıştan 6 sn sonra, sonra her
    eşitleme bitişinden 15 dk sonra tek atış; ekran kapalı/kilitliyken atlanır, ekran açılınca
    kaçırılan eşitleme hemen yapılır. Eşitleme sürerken gelen istek bittiğinde bir kez daha çalışır.
  - **Hatırlatıcı:** Electron 20 sn'de bir yokluyordu; burada `core::calendar::reminders_due` bir
    sonraki hatırlatma anını verir, tek bir `slint::Timer` o ana kurulur; olaylar, kaynaklar, süre,
    saat değişimi (`TimeChanged`) ve ekran açılışında yeniden hesaplanır. Panel açıksa adada kısa
    mesaj, kapalıysa ada bildirimi (`to: "calendar"`).
  - **Görüntülü görüşme** (Electron'da yok): `calendar::call`, etkinliğin yerinde, açıklamasında ya da
    `X-GOOGLE-CONFERENCE` gibi alanlarında bilinen bir servisin `https` adresini arar (Meet, Zoom, Teams, Webex,
    Whereby, Jitsi). Adres `loc` alanının sonunda saklanır, ekranda servis adı yazılır (`place`). Hatırlatmada ve
    takvim satırında "Katıl" düğmesi çıkar; listede olmayan adres açılmaz, çünkü daveti başkası yazar.
  - **Sapmalar:** (1) hatırlatma yoklama yerine tek atış; (2) eşitleme ekran kapalıyken yapılmıyor;
    (3) eşitleme sırasında gelen istek Electron'daki gibi süren sonuca bağlanmıyor, ardından yeniden
    çalışıyor (yeni eklenen beslemenin sonucu doğru bildirilsin diye); (4) `net::http` artık `http://`
    ve port da destekliyor (ICS bağlantıları için); (5) bildirimdeki "Aç" (`to`) yalnızca burada olan
    sayfalara gider (`calendar`, `phone`), diğerlerinde
    "Uygulamayı aç"; (6) ay değişiminde eski ay 260 ms ease-out ile ters yöne kayıp söner (Electron
    160 ms ease-in), hareket azaltmada animasyon yok.
  - Ölçüm (release, müzik çalarken, 15 sn boşta, 3 örnek ort., 5a ikilisiyle A/B): kapalı boşta
    5a 6,2–6,6 MB → 5b 7,7–7,8 MB private (+~1,3 MB: ~0,9 MB Windows takvim deposu — 6. sn
    eşitlemesi, iş parçacığı bittikten sonra kalan WinRT kitaplıkları; ~0,4 MB söz isteğinin WinHTTP
    payı; Windows takvimi + sözler kapalıyken 6,1–6,3 MB, 5a ile aynı). Takvim sayfası açılıp
    kapandıktan 15 sn sonra 5a 8,2–8,7 → 5b 9,5 MB. İş parçacığı sayısı aynı (kalıcı yeni iş
    parçacığı yok).
- **Ayarlar sayfası:** `ui::prefs` + Slint `Prefs` global'i / `SettingsPage` (app.js vSettings:
  aynı ayarlar). Yerleşim Nesos'undur (kullanıcı seçimi "A · Yan menü", 2026-12-31): solda bölümler (Görünüm, Cam,
  Ada, Kapalı ada, Medya, Bildirimler, Genel, Kısayollar; Smooth çalışırken onunla ilgili dört satır Genel'dedir), sağda seçilenin satırları; bir bölüm kaydırmadan sığar, bu
  yüzden en çok 8 satırdır. Bütün adayı etkileyen dört iş sağ altta ikon düğmesidir (`CornerBtn`); geri
  alınamayan ikisi (düzeni sıfırla, panoyu temizle) ikinci basışta çalışır. Her değişiklik
  `Ctx::update_settings` ile anında uygulanır ve `Command::SaveSettings` ile kaydedilir (Saver 300 ms
  debounce + dosyayı yeniden okuyup birleştirme). Yeni crate yok; `windows-sys` özelliği
  `Win32_UI_Controls_Dialogs` eklendi (`ChooseColorW`).
  - **Bağlı:** tema, vurgu rengi (Windows / Özel: Windows renk iletişim kutusu, Chromium'un
    `<input type="color">` için açtığıyla aynı — kendi kısa ömürlü iş parçacığında, sahibi ada
    penceresi), görünüm şekli, konum (pencere taşınır; panel 2,5 sn açık kalır, Electron
    `ui.keepUntil`), üzerine gelince aç, her zaman göster, hava durumu kartı, her zaman üstte, çalan
    şarkıyı göster, senkron sözler, tam ekranda gizle, bildirimleri göster, Windows rahatsız etme
    izleme, ses göstergesi, medyayı sağa sabitle, zamanlayıcıyı adada göster, düzeni sıfırla, çıkış.
  - **Dil** (Electron'da yok): `language` = `system` / `tr` / `en` (`core::lang`; varsayılan `system`: Windows
    Türkçeyse Türkçe, değilse İngilizce). Çeviri tablosu ve yeni bağımlılık yok, iki metin yan yana yazılır:
    Rust'ta `say!("Bugün", "Today")` ve `sayf!`, arayüzde `Lang.en ? "Today" : "Bugün"`. Biri eksikse kod
    derlenmez. Dil değişince arayüz kendiliğinden, Rust'ın yazdığı ana ekran kutuları
    `Ctx::language_changed` ile yenilenir; sayfalar açılırken yazıldığı için ek iş yoktur.
    - Dosyadaki değerler dile bağlı değildir ("Tüm gün" her dilde öyle saklanır, yalnız gösterimi değişir).
      Metinle karşılaştırma yapılmaz; ekranda görünen yazıya bakan bir koşul öteki dilde bozulur.
    - İngilizcede sayılar "1,234.5" yazılır ve öyle okunur (`js::marks` satırı okuyucuların bildiği biçime
      çevirir); para, Windows bölgesinin para birimine çevrilir (`lang::home_money`, Türkçede hep TRY).
    - İngilizce yazılan tarih ve süreler ("tomorrow 3 pm", "in half an hour") `core::english` ile Türkçe
      okuyucunun sözcüklerine çevrilir; kararı yine `core::when` verir. Bu yüzden Türkçe yazmak İngilizce
      arayüzde de çalışır. İngilizce sözcükler Türkçe arayüzde okunmaz.
    - Telefon sayfası adanın dilinde sunulur (`{{Türkçe|English}}`, `phone::page`; betik `lang` özniteliğine
      bakar). Kurulum penceresi Windows'un diline uyar.
  - **Görünüm ve Cam** (Electron'da yok; Smooth'un görünüm ayarlarının karşılığı, değerler `core::look`):
    - `islandSize` = `small` / `normal` / `large` / `larger` (%88 / 100 / 114 / 130), Windows ölçeğinin
      üstüne çarpan.
    - `glass` = `live` (arkadaki pencereler) / `wallpaper` / `solid`. Duvar kâğıdının bulanık kopyasını
      Windows tutar (Mica'nın kullandığı fırça, `TryCreateBlurredWallpaperBackdropBrush`): ada resim yüklemez.
      Windows 10'da bu fırça yoktur, canlı cama döner. Windows'ta saydamlık kapalıysa panel hep düzdür.
    - `transparency` = 0–100: renk katmanının bulanıklığı örtme payı %95'ten %62'ye iner. Smooth %30'a kadar
      iner; orada açık yazı beyaz bir pencerenin üstünde okunmuyor. Açık temada pay daha yüksektir.
    - `shadows`, `corners` = 0–100 (alışılmışın yüzdesi, 5'er adım), `border` = `off` / `normal` / `clear`
      (`look::border`); değerler Smooth 0.7.1'inkilerdir. Gölge 0'da hiç çizilmez. Köşe payı yalnız adanın,
      balonların, panellerin, açılan menülerin ve ipucunun köşesine uygulanır (`Theme.round`); içerideki
      kartlar yuvarlak kalır. Kenarlık camın ışık çizgisidir: belirgin olanı koyuda beyaz, açıkta siyahtır.
    - `accent`: Windows'un rengi, duvar kâğıdının rengi, `look::ACCENTS`'teki sekiz renk ya da kullanıcının
      kendi rengi. Hazır renkler de dosyada `accentMode` = `custom` + `accent` olarak durur (1.3.0 okuyabilir).
    - `font`: yüklü bir yazı tipinin aile adı, boş = Windows'unki. Liste yalnızca açıkken bellektedir;
      arayüzü yazamayan (Türkçe harfi ya da ₺ olmayan) yazı tipleri listelenmez (`win::font_families`).
    - `motionStyle` = `springy` / `calm`, `motionSpeed` = `relaxed` / `normal` / `snappy`.
    - `marquee` (kapalı adada uzun şarkı adı kayar) ve `albumColour` (ses çubukları ve bas dalgası kapağın
      renginde; kapalıyken vurgu renginde) Medya bölümündedir.
    - `distance` = 0–24 px (6): kapsülün ekran kenarından uzaklığı. Çentik kenara yapışık kaldığı için ayar
      onda kapalıdır. Kapsülün paneli de aynı yerden açılır (`closed::open_top`). İmleci tutan bölge kapsülün
      en çok 6 px üstünden başlar: daha aşağıdaki kapsülün üstünde kalan pencereler tıklanabilir.
    - Eski dosyalardaki `glass` = `off` / `low` / `normal` / `high` ve `motion` okunurken yeni anahtarlara
      çevrilir (`Settings::older_look`), görünüm değişmez.
  - **Kapalı ada** (kendi bölümü; "Her zaman göster" de buradadır): `clock12`, `clockSeconds`, `clockDate` =
    `off` / `short` / `full`, `batteryNumber` = `always` / `low` / `never`. Yazılar `closed::clock_text` ve
    `closed::date_text`'ten gelir; hap, çizilen saatin genişliği (`clock-w`) kadar uzar. Saniye açıkken saat
    dakikada bir yerine saniyede bir uyanır. Pil yazısı gizliyken halkanın içinde pil, şarjda şimşek durur;
    yüzde erişilebilir adda kalır.
    - `hiddenLine`: "Her zaman göster" kapalıyken gizli adanın yerini 28 px'lik bir çizgi gösterir. Bildirim gelince
      96 px'e uzar ve sararır; panel açılınca eski hâline döner. Rahatsız etmede ve bildirimi Smooth
      gösterdiğinde de sararır (sessizdir).
    - `wheelVolume`: kapalı ada üstünde tekerlek sesi %2 değiştirir (`Ctx::wheel`), göstergeyi kendimiz açarız;
      ses aygıtının kendi bildirimi `VOL_HOLD` boyunca sayılmaz.
    - `songLine`: çalan şarkı ilerledikçe kapalı adanın kenarı dolar. Yol
      `closed::outline`'dan gelir (kapsülde üst ortadan saat yönünde, çentikte soldan sağa) ve yaklaşık bir
      piksellik adımlarla yenilenir. Süresini bildirmeyen oynatıcıda çizilmez.
    - `restDate`, `restWeather`, `restText` (en çok 24 karakter, `closed::rest_words`): ada yalnız saatini
      gösterirken (`closed::resting`) yanında duran ortak baloncuk. Hepsi kapalı ya da boşsa baloncuk yoktur.
      Şarkı, bildirim ya da açık panelde çekilir. Ada ortadayken solunda durur (kullanıcı kararı); ada ekranın
      kenarındayken sırada zamanlayıcı ve Claude'dan sonra gelir, onları oynatmaz. Hava baloncuktayken kendi zamanlayıcısıyla yenilenir (`Side::wx_timer`, kartınki gibi 10 dakikada
      bir bakar, 20 dakikadan eskiyse ağa sorar); baloncuk yokken ve ekran kapalıyken durur. Tarihe tıklamak
      takvimi, havaya tıklamak hava sayfasını, yazıya tıklamak paneli açar.
  - **Başlangıçta aç:** Electron `setLoginItemSettings` eşdeğeri (`win::set_login_item`):
    `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` değeri `com.adacik.app` = `"<exe yolu>"`,
    açarken `Explorer\StartupApproved\Run` içindeki aynı adlı değer silinir; kapatırken ikisi de
    silinir. `ADACIK_RUN_KEY` ortam değişkeni iki anahtarı da `HKCU\<değer>\…` altına taşır (deneme).
    Ayar açıkken kayıt yoksa ya da silinmiş bir programı gösteriyorsa ada açılışta kaydı yeniden yazar
    (`win::repair_login_item`); Görev Yöneticisi'nde kapatılmışsa kapalı kalır.
  - **Bağlanmadı (değer gösterilir ve kaydedilir, davranış yok):** vurgu "Duvar kağıdı" (Windows
    rengi kullanılır), kamera/mikrofon göstergesi, indirme/kopyalama ilerlemesi, Bluetooth kulaklık
    bilgisi (closed mantığı ayara bakıyor ama veri kaynağı yok), kopyalama bildirimi, ekran görüntüsü
    kısayolları, otomatik güncelle. Başlıktaki güncelleme düğmesi yok, yalnızca sürüm yazısı.
    "Kutuları düzenle" ve "Panoyu temizle" Aşama 6'dan beri bağlı.
  - Satırların `title` açıklamaları ipucu balonuyla (aşağıda "İpuçları") gösterilir.
- **Notlar, pano geçmişi, hızlı başlat, kutu düzenleme (Aşama 6):** yeni crate yok;
  `windows-sys` özelliği `Win32_UI_Shell` eklendi (`ShellExecuteW`).
  - **Notlar** (`core::notes`, `ui::notes`; 2027-01-01'den beri liste + sayfa): solda arama ve notlar
    (başlık, tarih, kısa özet), sağda açık not: başlık, satırlar, altta işaretli satır, sabitle, kopyala,
    sil. Kayıt `notes` anahtarında `[{id, text, pin?, at?}]`; `text` eski biçimde düz metindir (ilk satır
    başlık), işaretli satırlar `[ ] ` / `[x] ` ile başlar, `pin` ve `at` (son değişiklik, ms) yalnız varsa
    yazılır, yani eski sürüm de okuyabilir. Açık not `open`/`close` ile satır satır bölünür; Enter satırı
    böler, satır başında Geri tuşu önce işareti, sonra satır sonunu siler. Değişen not kendi grubunun
    (sabitler, ötekiler) başına çıkar. Boş not saklanmaz. Sil iki basış ister. Esc önce nottan çıkar.
  - **Pano geçmişi:** `win::spawn_clip_watch` → `adacik-clip` iş parçacığı, yalnız-mesaj penceresi +
    `AddClipboardFormatListener`; `GetMessageW`'de uyur, `WM_CLIPBOARDUPDATE` gelince okur (yoklama
    yok; Electron helper'ın sıra numarasını + 1,5 sn'de bir metni yokluyordu). Sıra numarasıyla tekrar
    süzülür. Pano sahibinin süreç adı değişiklik **anında** okunur (Ekran Alıntısı Aracı sahipliği
    hemen bırakıyor): `SnippingTool`/`ScreenClippingHost`/`ScreenSketch` ise 3 sn içindeki görsel
    "ekran görüntüsü" sayılır (ekran görüntüsü adası taşınmadığı için şimdilik yalnızca geçmişe
    girer). Metin görselden önce gelir, boş metin atlanır; 1e6 karakterden (UTF-16) uzun metin, 40
    sabitlenmemiş öğe / en çok 15 görsel sınırı `core::clips::add` ile aynı. Görsel: "PNG" biçimi,
    yoksa `CF_DIB` → Windows codec'iyle çözülür; dosya `<state klasörü>\clips\<hash>.png` (PNG geldiyse
    baytları olduğu gibi), ≤240×180 küçük resim data URL. **Sapmalar:** (1) parola yöneticilerinin
    gizli işaretlediği içerik (`ExcludeClipboardContentFromMonitorProcessing`, `Clipboard Viewer
    Ignore`, `CanIncludeInClipboardHistory`=0) hiç okunmaz; (2) görsel adı PNG baytlarının SHA-1'i
    değil, boyut + piksellerin FNV-1a'sı (16 hex; aynı resim kodlayıcıdan bağımsız aynı ada çıkar,
    eski dosyalar adlarıyla okunmaya devam eder); (3) 64 MP'den büyük görsel alınmaz.
    Bellek: liste yalnızca metin + görsel adı tutar; küçük resimler bellekte **tutulmaz** — yeni
    görselin küçük resmi yalnızca bir sonraki kayda `Patch::SetCarry{key:"clips", by:"hash",
    carry:"thumb"}` ile biner, Saver dosyadaki eski `thumb`'ları hash'e göre taşır. Sayfa açılınca
    görünen (≤60 öğe) görsellerin küçük resmi pano iş parçacığında dosyadan (`clips::read_thumbs`, yalnız
    `clips` ayrıştırılır) ya da PNG'den çözülür, sayfa kapanınca bırakılır. Panoya geri kopyalama:
    metin UI'da, görsel pano iş parçacığında (PNG + `CF_DIB`). Durum dosyası yoksa (okunamadı /
    %APPDATA% yok) izleyici başlamaz (yazılan görseller tutulmayan bir listeye düşmesin).
    Sayfa (2027-01-01): üstte tür süzgeci (`clips::Kind`: metin, bağlantı, görsel, renk, kod; bir de
    sabitler), solda liste, sağda seçilen öğenin önizlemesi. Önizleme başlıktaki düğmeyle kapanır
    (`clipPreview`); o zaman satıra tıklamak kopyalar, açıkken çift tıklama ya da Enter. Tür metinden
    o an bulunur, saklanmaz. Büyük görsel (en çok 600 piksel) yalnız seçilince, pano iş parçacığında açılır
    (`Event::ClipPicture`) ve seçim değişince bırakılır.
  - **Başlat** (`core::start`, `win::start_apps` / `start_icons`, `ui::start`): `shell:AppsFolder`
    içindeki programlar (kısayollar ve paketli uygulamalar; kaldırıcı, kılavuz ve web bağlantıları elenir),
    üstte sayfadan en çok açılan 6 uygulama (`startUsed`: `{ "<id>": { n, at } }`). Liste sayfa açılınca
    okunur, kapanınca bırakılır. Yalnız görünen kısmın çevresindeki satırlar öğe olarak vardır ve yalnız
    onların simgesi istenir (`Start.scrolled`). Simge iş parçacığı STA olmalı: MTA'da kabuk `.url`
    kısayollarına boş sayfa simgesi verir.
  - **Ses** (`core::mixer`, `win::Mixer`, `ui::mixer`; Electron'da yok): üstte ana ses (`Media.vol`), altında
    ses oturumu açık her program için bir çubuk. Oturumlar yalnız sayfa açıkken, sayfa başına bir
    `adacik-mixer` iş parçacığında izlenir (MTA; oturum olayları STA'da gelmez); yoklama yok, olaylar yalnız
    kanala ileti bırakır. Bir programın bütün oturumları tek satırdır (anahtar: program yolu). Kendi
    yazdığımız değişiklik olay bağlamı GUID'iyle tanınıp yok sayılır. Çubuk sürüklenirken gelen liste
    bekletilir, yoksa satırlar parmağın altında yer değiştirebilirdi. `ADACIK_TEST_MIXER=1` sahte liste
    verir. Gerçek oturum testi: `cargo test -p adacik-win --lib mixer -- --ignored`.
  - **Akıllı kopya** (`core::smart`, `core::when::mention`, `ui::smart`, `closed::Mode::Offer`; Electron'da yok):
    kopyalanan metin tarih, bağlantı, yabancı para, renk ya da yabancı dilde cümle ise kapalı ada "kopyalandı"
    notu yerine 5 sn tek düğme gösterir (imleç üstündeyken bekler). Tanıma tümüyle bilgisayarda yapılır ve
    dardır: metin o şeyin kendisi olmalı. Ağa yalnız düğmeyle çıkılır (çeviri); fiyat için kur tablosu
    istenir, fiyatın kendisi gönderilmez. Pilin genişliği yazının ölçüsünden gelir (`smart-w`). Gizli
    işaretli kopyalar pano dinleyicisinden zaten geçmez. Rahatsız etme açıkken, panel açıkken ve kendi
    yazdığımız kopyada çıkmaz; ayarı `smartCopy`. `ADACIK_TEST_COPY=<metin>` panoya dokunmadan dener.
  - **Şarkı arama** (`core::spotify`, `net::spotify`, `ui::song`; Electron'da yok): Medya sayfasında sözlerin
    yerinde açılan arama ve aynı aramanın Ctrl+Alt+S çubuğu (`song` görünümü; odak gidince ya da çalınca
    kapanır). İkisi de yalnız Spotify bağlıyken vardır. Kullanıcı Spotify'da kendi ücretsiz uygulama kaydını
    açar ve Client ID'sini Ayarlar > Spotify sayfasına yapıştırır; bizim bir sırrımız ya da hesabımız yok.
    Giriş PKCE ile tarayıcıda, Spotify'ın sayfasında olur; yanıt yalnız giriş süresince (en çok 5 dk) açık
    olan rastgele bir `127.0.0.1` kapısına gelir ve `state` eşleşmezse yok sayılır. Yenileme belirteci DPAPI
    ile mühürlenip `spotify: { client, token }` olarak saklanır, erişim belirteci yalnız bellektedir. Yetkili
    istekler yönlendirme izlemez. Yazma 400 ms durunca aranır (istekler kullanıcının kotasından düşer).
    Çalma: şarkı albümü bağlamında başlatılır ki müzik sürsün; etkin aygıt yoksa bu bilgisayar seçilir,
    Spotify kapalıysa açılıp aygıt listesi saniyede bir, en çok 15 kez sorulur (bunun olayı yok). Spotify
    Premium gerekir. Test: `ADACIK_SPOTIFY=http://127.0.0.1:<kapı>` iki sunucunun yerine geçer (başka
    adres kabul edilmez) ve o kipte tarayıcı ya da Spotify açılmaz.
    - **Sıra** (kullanıcı seçimi "A", 2026-12-29): Medya sayfasının üst çubuğundaki ikinci Spotify düğmesi
      sıradaki şarkıları aramanın yerinde gösterir (`Song.panel`). Yalnız bakmak içindir: Web API'nin sıra ucu
      çıkarma ya da yer değiştirme sunmaz, elle eklenenle albümden geleni de ayırmaz. Açılınca ve şarkı
      değişince (1,2 sn sonra) okunur. İzin kapsamı sonradan genişledi: eski bağlantı reddedilirse sayfadaki
      "İzin ver" kayıtlı Client ID ile girişi yeniden açar.
  - **Komut çubuğu** (`tools::command`, `ui::command`; Electron'da yok, kullanıcı seçimi "B"): Ctrl+Alt+K ile
    açılan tek satır (`cmd` görünümü, ayarı `commandKey`). Yazılan satır belli kalıplarla okunur, yapay zekâ
    yoktur; ağa yalnız kur tablosu için, eldeki tablo eskiyse gidilir.
    `command::read` sıralı `Hit` listesi verir: uygulama, hesap ya da kur (kopyalanır), zamanlayıcı,
    müzik komutu, hatırlatma, takvim, not. Ad tutmazsa bir harfi yanlış uygulama adı da bulunur. Her satır Enter'ın ne yapacağını yazar; hesap ve "… aç" dışında son satır metni
    not olarak saklamayı önerir. Ondan önce web satırı gelir: adres, `yt`/`gh`/`harita` ile sitede arama, hiçbir şey
    anlaşılmadıysa Google'da arama. Yazılan bilgisayardan yalnız bu satır seçilince, kullanıcının tarayıcısıyla çıkar.
    "bugün + 90", "3 hafta sonra", "1 mayısa kaç gün var" tarih hesabıdır (`days`). Tarihi `core::when` okur; konuşma dilindeki saatler ("akşam yedide", "9da")
    önce onun anladığı biçime çevrilir. Uygulama listesi Başlat sayfasınınkiyle aynı kaynaktan her açılışta
    okunur; liste gelmeden basılan Enter gelince işlenir. Odak gidince kapanma şarkı çubuğuyla ortaktır
    (`ui::keys::bar`).
  - **Oynatıcılar arası geçiş** (`core::players`, `win::media`, `ui::players`; Electron'da yok, kullanıcı seçimi
    "2"): Windows birden çok medya oturumu bildirince Medya sayfasının üst çubuğunda uygulama simgeleri
    çıkar (en çok dört). Seçilen oynatıcı her yerde (kapalı ada, düğmeler, sözler) gösterilir; başka biri
    çalmaya başlayınca ona geçilir, oynatıcı kapanınca yine Windows'un seçtiği izlenir. İki şarkı
    arasındaki kısa susma (2 sn'den az) başlama sayılmaz. Aynı programın oturumları tek sayılır. Test:
    `ADACIK_TEST_COVER=two`.
  - **Şarkının çaldığı yere gitme** (`ui::players`, `win::player`, `core::players::tab_fit`; Electron'da yok):
    Medya sayfasında kapağa tıklanınca (klavyede Enter / boşluk) panel kapanır ve şarkı kendi yerinde açılır.
    - Spotify uygulaması: çalan şarkının sayfası (`/v1/me/player/currently-playing`, ek izin istemez).
      Bağlantı yoksa ya da Spotify başka bir ad verirse uygulamada şarkının araması açılır.
    - Tarayıcı: pencere öne gelir, çalan sekmeye geçilir. Sekme adında şarkının adı aranır; yoksa ses
      işareti, o da yoksa bilinen müzik sitesi. Sekmeler yalnız tıklanınca, UI Automation ile ve yalnız
      tarayıcının kendi denetimlerinden okunur; sayfanın içine bakılmaz.
    - Diğerleri: uygulamanın penceresi; penceresi yoksa uygulama Başlat kaydından yeniden çağrılır.
    - Sekme "bas" (`DoDefaultAction`) ile seçilir: Edge `Select`'e 2 sn'de, buna 10 ms'de yanıt verdi.
      Panel pencere öne geldikten sonra kapanır; önce kapansa ada pencereyi öne getirme hakkını yitirirdi.
  - **Claude durumu** (`core::claude`, `net::claude`, `ui::claude`; Electron'da yok): Claude Code çalışırken
    adanın yanında ayrı bir balon (dönen halka; birden çok oturumda sayı). İzin istenince balonun altında
    komutun tamamı ve "Reddet" / "İzin ver" düğmeleriyle bir kart iner; bitince oturumun adı 5 sn görünür.
    - **Biten iş** (kullanıcı kararı, 2026-12-29): tik kendiliğinden kaybolmaz. O oturuma geçilince, satırdaki
      çarpıyla (ya da Delete) kaldırılınca veya orada yeni iş başlayınca gider; en çok son altı biten tutulur
      (`core::claude::KEPT`), Nesos yeniden açılınca unutulur. Başka iş sürerken tik halkanın yanında durur.
    - **Arkada süren iş:** Claude, yanıtı bitince arkada bir komut ya da ajan sürse de `Stop` gönderir. Hâlâ süren
      iş varsa (`background_tasks`) tik değil halka görünür, listede "arka planda" yazar; iş bitince Claude kendisi
      yeni bir tur başlatır. İşi kullanıcı durdurursa ya da iş hiç bitmezse (sunucu) haber gelmez, bu yüzden halka
      en çok 30 dk döner (`core::claude::BEHIND_MAX`), sonra tik olur.
    - **Oturuma geçme:** listedeki satır ve "Claude'da aç", `claude://code/continue?session=local_…` bağlantısını
      açar (uygulamanın kendi görev çubuğu listesinin kullandığı bağlantı; belgelenmemiştir, değişebilir). Kimlik
      `~/.claude/sessions` dosyasındaki `hostSessionId` alanıdır ve biçimi denetlenmeden bağlantıya girmez.
      Terminalde çalışan oturumda bu alan yoktur, penceresi öne gelir.
    - Kaynak, Claude Code'un HTTP kancalarıdır: altı olay `127.0.0.1:8322/claude` adresine gelir. Ayarlar >
      "Claude durumu" anahtarı kancaları `~/.claude/settings.json` dosyasına ekler ve çıkarır; dosyanın geri
      kalanı ve sırası değişmez, eklemeden önce `settings.json.adacik-yedek` yazılır. Anahtarın durumu bizim
      ayarlarımızda değil o dosyadadır. Kancadaki rastgele gizli anahtar (`X-Adacik`) ve `Host` tutmayan
      istek 403 alır. Nesos kapalıyken Claude izni kendi uygulamasında sorar, gecikme olmaz.
    - İzin isteğinin bağlantısı yanıta kadar açık tutulur (en çok 10 dk). Yanıt Claude'un uygulamasında
      verilirse Claude bağlantıyı kapatmaz; bu yüzden istek varken, yalnız o sürece, `~/.claude/sessions`
      klasörünün değişim bildirimi dinlenir ve oturum "waiting" durumundan çıkınca kart kapanır. Oturumun adı
      da o dosyalardan gelir. Süreci bekleyen bir iş parçacığı, çöken Claude'un balonunu kaldırır.
    - Nesos hiçbir şeye kendiliğinden izin vermez. Kart ilk 600 ms tıklama almaz (tık, az önce
      orada duran şey içindi); 6000 karakterden uzun istek adadan onaylanamaz; görünmeyen ve yön değiştiren
      karakterler görünür işaretle değiştirilir. İletiler saklanmaz.
    - **Sorular** (`AskUserQuestion`) aynı `PermissionRequest` kancasıyla gelir ve kartta yanıtlanır: yanıt,
      Claude'un girdisine `answers` (soru metni → etiketler) eklenip `updatedInput` olarak döner. Tek
      seçimde tık yanıttır; çok seçimde, önizlemeli soruda ve kendi yanıtını yazınca "Gönder" beklenir. En
      çok dört soru sırayla sorulur, hepsi sonda birlikte gider. Metin önizlemesi eşit genişlikli yazıyla
      gösterilir; HTML ya da resim önizlemesi adada çizilmez, "Görseli Claude'da gör" Claude'un penceresini
      öne getirir (`win::show_program`: oturumun süreci ya da onu başlatan en yakın pencereli program).
      Tümü gösterilemeyecek kadar uzun ya da beklenmedik biçimdeki soru ve plan onayı (`ExitPlanMode`)
      yalnız haber verilir. Claude'un işini bitirip yazdığı sorular kanca göndermez, adada görünmez.
    - Plan sınırı gösterilmez: yerelde duran tek kayıt saatlerce eski olabiliyor (kullanıcı kararı).
    - Balon ve paneli adanın penceresindedir; `win_side` yalnız gerektiğinde ek genişlik açar (ada sağ
      kenardaysa solda). Pencere bölgesi üç dikdörtgendir (`Region`), camı `glass`ın 1. ve 2. parçasıdır.
      Test: `CLAUDE_CONFIG_DIR` başka bir klasörü gösterir.
  - **Hatırlatmalar** (`core::remind`, `win::watch_drops`, `ui::remind`; Electron'da yok): adaya bırakılan
    bağlantı ya da dosya seçilen zamanda geri gelir. Durum anahtarı `reminders`:
    `[{ id, target, name, note, at }]` (`at` UTC ms; `target` yalnız http(s) adresi, tam yol ya da boş, başkası
    okunurken atılır; boş olan komut çubuğundan gelir, açılacak bir şeyi yoktur). `remcard` sayfası bırakma kartı ve düzenleme, `remind` sayfası güne göre liste.
    Zamanı gelince `closed::Mode::Remind` kartı yanıtlanana kadar kalır; kısa ömürlü modların (Osd, Shot,
    Notif, Act) altında, Rahatsız etme açıkken gizli. Yoklama yok: sıradaki için tek atışlık zamanlayıcı;
    açılışta, ekran geri gelince ve saat değişince yeniden bakılır. Yazılan zaman takvimin
    düz yazı okuyucusundan (`core::when`) geçer. Sayfanın alanına yazılan düz söz de karta geçer (açılacak şeyi olmayan hatırlatma). Cevapsız bırakılan kartta dosya rafa eklenir.
    Bırakma hedefi bizim `IDropTarget`'ımız (UI iş parçacığında, winit'inkinin yerine): winit yalnız dosya
    alıyor; bizimki `CF_HDROP` yanında tarayıcı biçimlerini de okur (`UniformResourceLocatorW`,
    `text/x-moz-url`, adres olan düz metin). Taşıma hiç kabul edilmez. `ADACIK_TEST_DROP=<adres|yol>|<ad>`
    denemede 4 sn sonra sahte bir sürükleme yapar.
  - **Hızlı başlat:** `core::launch` (`launch` anahtarı, `null` = varsayılanlar, eski İngilizce
    adlar çevrilir). Çalıştırma `win::launch`: kısa ömürlü iş parçacığında `ShellExecuteW("open")`
    (Electron `shell.openPath` / `openExternal` / `cmd /c start`; üçünü tek çağrı karşılar,
    `%downloads%` gibi adlar `SHGetKnownFolderPath` ile). İkonlar sayfa açılınca kısa ömürlü iş
    parçacığında, yalnızca sayfa açıkken; ayrıntı: "Karar kaydı: hızlı başlat ad ve ikonları".
    "Gözat" `IFileOpenDialog` klasör seçici (Electron'un Windows'ta açtığıyla aynı), panel arkada
    açık kalır. **Sapma:** sayfaya dosya sürükleyip bırakma yok; ipucu satırı (`.qhint`) gösterilmiyor
    (yerine konan metin yalnızca alanın yer tutucusunu tekrarlıyordu), sayfa 30 px daha kısa; üç
    satır artık kaymadan sığıyor (352 px).
  - **Kutu düzenleme:** `core::grid` (`layout`, `move_tile`, `hide_tile`, `resize_tile`, `pack_with`,
    `edit_pages`; app.js `layout/moveTile/hideTile/startResize` ile aynı kurallar, `pages`/`hidden`/
    `sizes` mevcut biçim). Ayarlardaki "Kutuları düzenle" ya da sayfa noktalarının altındaki kalem
    açar; tüm sayfalar tek kaydırılan panoda (iki sayfa görünür, sonda boş "Yeni sayfa"), "−" kutuyu
    "Kaldırılanlar" tepsisine alır, tepsideki çip görünen sayfaya ekler, sürükle-bırak başka yere /
    sayfaya taşır (kenara yaklaşınca pano yalnızca imleç hareket ettikçe kayar, zamanlayıcı yok),
    sağ/alt kenar ve köşe hücre hücre boyutlandırır (etiket "w × h", sığmazsa kehribar, sığmayan
    kutular soluk). Tutulan model satır satır güncellenir (kutular yeni yerine kayar, `flipTiles`
    gibi). "Bitti" ya da panelin kapanması `layout()` + kayıt. **Sapmalar:** tepsi çipleri
    sürüklenmez, tıklanır (Electron ikisini de yapıyordu); Pano ve Zamanlayıcı 1×1'e de iner
    (Electron'da en küçükleri 2×1; medyanınki hâlâ öyle) ve etiket kutunun en küçük boyunun altını
    göstermez; sayfa noktalarına bırakma yok (düzenleme
    kipinde noktalar gizli, pano kaydırılıyor).
  - (Aşama 6'da eksik kalan kopyalama bildirimi ve ekran görüntüsü adası Aşama 7'de geldi.)
  - Ölçüm (release, 15 sn boşta, 3 örnek ort., 2 tur A/B, aynı durum kopyası; önceki ikilide pano
    sayfası "henüz hazır değil" yer tutucusuydu): kapalı boşta önce 7,82 → sonra 7,49–7,54 MB
    private (pano iş parçacığı dahil artış yok); pano sayfası açık 8,50–8,68 → 9,12–9,32 MB; sayfa
    kapandıktan 15 sn sonra 8,67–8,85 → 8,56–8,98 MB (fark yok). İkili 11,05 → 11,70 MB.
- **Aşama 7 — ekran görüntüsü, metin yakalama, dosya rafı, kapalı ada eksikleri:**
  - **Ekran görüntüsü adası** (`ui::shot`, `core::shot`, `win::shot`): pano izleyicisi Ekran
    Alıntısı Aracı görselini `shot` işaretiyle bildirir; `shotIsland` açıksa UI kopyalama notu
    göstermez, `ClipControl::shot(hash)` ister. Kısa ömürlü iş parçacığı Ekran görüntüleri klasöründe
    (`FOLDERID_Screenshots`) son 6 sn'lik PNG'yi **sınırlı** arar (6 × 300 ms, sürekli yoklama değil),
    yoksa görseli `<state klasörü>\shots\Ekran görüntüsü YYYY-AA-GG SSDDss.png` olarak kopyalar (3
    günden eskiler başlangıçtan 30 sn sonra silinir), 240×156 küçük resimle `Event::Shot` yollar.
    Kapalı ada 292+küçük resim × 90 (sıkı düzen); 6 sn kalır, altındaki çubuk Slint `animate` ile
    doğrusal iner (tik yok); üstüne gelince durur, ayrılınca 3 sn. Düğmeler: Metni çıkar (OCR →
    panoya + "Metin panoya kopyalandı" bandı, tıklayınca Metin yakala sayfası), Rafa ekle, Telefona,
    Kaydet/Aç; küçük resim tıklanınca açılır; adanın geri kalanına tıklamak paneli açmaz. Ekran
    Alıntısı Aracı'nın 15 sn içindeki kendi "kopyalandı" bildirimi yalnızca geçmişe gider (`snipEcho`).
  - **Ekran görüntüsü / Metin yakala kutuları** (`win::capture`): renk seçici gibi GDI kaplama —
    ekran bir kez dondurulur, %42 gölge, sürükleyerek alan, tıklama = tüm ekran, Esc/sağ tık/odak
    kaybı iptal. Ada boş pencere bölgesiyle gizlenir (260 ms sonra kaplama). Ekran görüntüsü PNG +
    `CF_DIB` panoya (sahibi kaplama penceresi), `Resimler\Nesos\Screenshot <UTC>.png`, rafa başa
    eklenir. Metin yakala sonucu panoya yazılır, panel "Metin yakala" sayfasında açılır (düzenlenebilir
    alan, "Yeniden yakala", "Kopyala").
  - **OCR** (`win::ocr`): `Windows.Media.Ocr` süreç içinde (Electron her okumada PowerShell
    başlatıyordu); `TryCreateFromUserProfileLanguages` — Türkçe paketi yoksa profildeki sonraki dil
    (ör. İngilizce), hiç motor yoksa boş sonuç (referansla aynı). Yeni crate yok, yalnızca `windows`
    özellikleri `Media_Ocr`, `Globalization`, `Win32_System_Ole`.
  - **Dosya rafı** (`ui::shelf`, `core::shelf`, `shelf` anahtarı `[{name, path}]`; 2026-12-08'den
    yeni girdilerde ek `added` ms, 1.3.0 yok sayar): solda liste (Windows simgesi / resimde küçük
    görsel, "Tür · boyut"), sağda seçili dosyanın bilgi paneli (önizleme, Boyut, Değiştirilme, Rafa
    eklendi, Çözünürlük, Konum; Aç / Konumu aç / Telefona gönder / Raftan kaldır). Tek tık seçer,
    çift tık açar, ↑/↓ Enter Delete panelin tuş işleyicisinden. Bilgi ve simgeler `win::ShelfLook`
    iş parçacığında (STA COM; MTA'da apartman iş parçacıklı işleyiciler için kalıcı bir ana STA
    iş parçacığı doğardı) yalnız sayfa açıkken okunur, dosya başına bir `Event::ShelfFile`;
    önizleme seçim değişince istenir (sırada yalnız en yenisi). Görseller fiziksel boyutta
    üretilir (`shelf::fit`, kabuğun büyük döndürdüğü küçük resimler alan ortalamasıyla küçültülür);
    sayfadan çıkınca iş parçacığı biter, her şey bırakılır. Sayfa yüksekliği `PAGE_TOP + 300`.
    Sürükleyince dosya dışarı taşınır (`SHDoDragDrop` + kabuğun kendi
    `IDataObject`'i: `CF_HDROP` ve kabuk biçimleri, yalnızca kopyala/bağlantı). Dosya bırakma:
    `win::watch_drops` (bkz. Hatırlatmalar). Kapalı adanın üstüne dosya gelince ada hatırlatma kartıyla
    açılır; tek dosyada kart sorar ("Rafa koy" / "Hatırlat"), birden çok dosya doğrudan rafa gider. Raf
    sayfası açıkken bırakılanlar sormadan eklenir
    ("Rafa eklendi" / "N dosya rafa eklendi"). Kendi sürüklediğimiz dosya kendi penceremize bırakılmaz.
  - **Kapalı ada:** banner (`#act`, genişlik `core::closed::banner_w`, 36 px), kopyalama notu
    (`copyNote`; panel kapalı, Rahatsız etme kapalı, liste değiştiyse; içerik değil yalnızca boyut),
    "Rahatsız etme kapandı · N bildirim" (kapalıyken gelen bildirim varsa, tıklayınca bildirimler),
    bildirimler kutusunda okunmamış rozeti (`notifSeen`'den yeni, 99+).
    Bir sayfayla ilgili bantta (not, takvim, hatırlatma, raf, kopyalama notu → Pano) üzerine gelmek de
    tıklamak da paneli o sayfada açar (`banner_page`). Dosya gösteren ve güncelleme kuran bant ise
    tıklanmayı bekler: imleç üstündeyken süresi durur, panel açılmaz, ayrılınca 1,5 sn sonra söner
    (`banner_hover`).
  - **Küçük vurgulu yazı ve ikon:** `Theme.ink` (`core::accent::ink`). Koyu temada vurgunun kendisi; açık
    temada, siyah pencere üstündeki en koyu camda ve seçili tuşta 4,5:1 olana dek koyulaştırılmışı.
    Dolgu ve çizgiler `Theme.accent` kullanır. Açık temanın durum renkleri de aynı ölçüye göre seçildi.
  - **Karaoke:** yazılım çizici metne gradyan dolgu çizmiyor; söylenen satır aynı metnin iki kopyası
    (alt `sub`, üst `txt`) ve üsttekinin `Lyr.p` genişliğinde kırpılmasıyla gösterilir.
  - **Sapmalar:** (1) adanın kendi pano yazımları (yakalama, OCR metni) 1,5 sn kopyalama notu
    göstermez (Electron'da not OCR bandının üstüne biniyordu); (2) yerine geçti: "Telefona" bantları
    Aşama 9'da Electron'daki gibi bağlandı (alt satır, tıklanınca telefon sayfası); (3) OCR, motorun `MaxImageDimension`'ından büyük görseli önce küçültür (betik
    başarısız oluyordu); (4) kendi kopyamızın adı yerel tarih/saatle (Electron tarihi UTC, saati
    yerel alıyordu); (5) raf bırakma bölgesi sayfanın tamamı (Electron'da `#dz` ve sayfa aynı
    sonucu veriyordu); (6) deneme kancaları: `ADACIK_PICTURES` (Resimler yerine), `ADACIK_TEST_SNIP`
    (her kopyalanan görsel ekran görüntüsü sayılır) — kullanıcı klasörlerine yazmadan denemek için.
  - Yakalama sırasında pencere bölgesi boş olduğu için o arada çizilen kareler ekrana çıkmaz; bitince
    `Island.flush` iki kez artırılıp bütün pencere yeniden çizilir (yoksa kısmi çizici eski panel
    piksellerini bırakıyordu).
  - Ölçüm (release, aynı durum kopyası, 2 tur A/B, 3 örnek ort.): kapalı boşta önce 5,99–6,00 →
    sonra 5,74–6,01 MB private; ekran görüntüsü adası + "Metni çıkar" + Metin yakala kutusu sonrası
    15 sn: önce 9,58–9,77 (aynı girdiler; özellikler yoktu) → sonra 9,95–10,06 MB. WinRT iş parçacığı
    havuzu OCR sonrası 2–3 iş parçacığı bırakıyor. İkili 11,17 → 11,39 MiB.
- **Aşama 8 — sistem izleyici, kamera/mikrofon, aktarımlar, kulaklık, parlaklık:**
  - **Sistem izleyici** (`core::sysmon`, `win::sysinfo`, `ui::sysmon`): WMI yok, ek iş parçacığı yok;
    UI iş parçacığında düz Win32 çağrıları: `GetSystemTimes` (CPU), `GlobalMemoryStatusEx`,
    `GetDiskFreeSpaceExW` (yalnız yerleşik sürücüler), `GetIfTable2` (yalnız donanım, filtre olmayan
    arabirimler; `netstat -e` karşılığı), `NtQuerySystemInformation(SystemProcessInformation)` tek
    anlık görüntü (süreç açılmaz, yalnız listedekilerin yolu simge için sorulur; ad gruplaması `Get-Process | Group-Object` gibi). **Zorunlu
    yoklama** (bu sayaçların değişim bildirimi yok), Electron'la aynı aralıklar: sayfa açıkken 1 sn,
    süreç listesi 3 sn; ızgarada izleyici kutusu görünürken 1,5 sn (yalnız CPU + bellek). Panel
    kapanınca / sayfa değişince `slint::Timer`'lar durur; sayfanın listesi, simgeleri ve grafikleri
    bırakılır. Kutucuk her boyutta gösterge (dış halka CPU vurgu, iç halka bellek `SysMon.teal`;
    sayfadaki renklerle aynı), genişte açıklama.
    - **Sayfa (kullanıcının seçtiği "B · Seç ve incele"):** solda dört bölüm (`SysMon.sel`), sağda
      seçilenin son 40 saniyesi; işlemci ve bellekte altında en çok kullanan 5 uygulama. Ağda
      uygulama listesi yok: uygulama başına trafik okunmuyor.
    - **Bellek sayısı süreçlerin özel çalışma kümesidir** (Görev Yöneticisi'nin gösterdiği).
      Toplam çalışma kümesi ortak sayfaları her süreçte yeniden sayar.
    - **Eski değer "şimdi" diye gösterilmez:** yük ve hız iki okumanın farkıdır; ekrana her gelişte
      sayaçlar yeniden başlar, ilk gerçek değer 0,4 sn sonra gelir (o ana kadar "—"), uygulama
      listesi 1 sn sonra. Grafik yalnız izlenen saniyeleri çizer, sağ kenardan dolar.
    - Dosya adı anlaşılmayan süreçlerin adları `core::sysmon::known`'da; Windows'un parçaları
      simge yerine pencere işareti alır. Sürücü boyutları Gezgin'in birimiyle (1024 tabanı).
  - **Kamera/mikrofon** (`win::privacy`, `privacy` ayarı): `adacik-priv` iş parçacığı, ConsentStore
    `webcam` / `microphone` anahtarlarında `RegNotifyChangeKeyValue` (alt ağaç, ad + değer) +
    `WaitForMultipleObjects`; ateşlenince 150 ms bekleyip okur (helper.cs ile aynı), yoklama yok.
    `LastUsedTimeStart != 0 && LastUsedTimeStop == 0` = kullanımda. Ad: paketli uygulamada
    AppModel deposundaki `DisplayName` (`ms-resource:` → `SHLoadIndirectString`), masaüstünde dosya
    açıklaması, yoksa aile adından kesit; önbellekli. Kapalı adada nokta (kamera Theme.ok, yalnız
    mikrofon Theme.warn, 8 px ışık), yeni başlayana bant ("Kamera kullanılıyor" / "Mikrofon
    kullanılıyor" + adlar, 2,6 sn).
  - **İndirme/kopyalama** (`win::transfers`, `progress` ayarı): `adacik-xfer` iş parçacığı, gizli
    üst düzey pencere + `MsgWaitForMultipleObjectsEx`. İndirmeler klasöründe örtüşmeli
    `ReadDirectoryChangesW` (yalnız ad değişimi): geçici uzantılı dosya (`.crdownload`, `.part`, …)
    görünür/silinir/kalıcı ada döner (= bitti). Kopyalama: `RegisterShellHookWindow`
    (`OperationStatusWindow` oluştu / yeniden çizildi / yok oldu). **Zorunlu yoklama:** indirmenin
    büyüklüğü ve kopya penceresinin başlığı 1 sn'de bir (helper.cs gibi), yalnızca geçici dosya ya da
    kopya penceresi varken; yoksa zamanlayıcı yok. Explorer kopyalar arasında gizli bir eski pencere
    tutar ve yenisini gizli açıp sonra gösterir: gizli kalan pencere 5 tikten sonra bırakılır.
    Aynı anda birden çok kopya penceresi izlenir. Açılışta klasörde bulunan geçici dosya büyüdüğü
    görülünce indirme sayılır (tarayıcıların bıraktığı artıklar gösterilmez); 10 tik büyümezse
    zamanlayıcıyı açık tutmaz.
    Bant: "Dosyalar kopyalanıyor %N" dolan çubuk / indirmede akan çubuk (Ticker, yalnız görünürken),
    bitince "Kopyalama tamamlandı" ya da "ad · İndirildi · boyut · göstermek için tıkla" (tıklayınca
    Gezgin'de gösterir).
  - **Bluetooth kulaklık** (`win::headset`, `btInfo` ayarı): `adacik-bt` (MTA) — WinRT
    `DeviceWatcher` (eşli klasik BT ilişkilendirme uç noktaları, `IsConnected`, `Cod.Major`,
    `ContainerId`); bağlı ses aygıtı için kabındaki aygıt düğümlerinde ikinci izleyici pil
    özelliğini (`{104EA319-…} 2`) ve düğümün gerçekten bağlı olduğunu (`{83DA6326-…} 15`) `Updated`
    olayıyla izler. Kulaklık yalnız ikisi de "bağlı" diyorsa gösterilir: Bluetooth ya da bilgisayar
    kulaklık bağlıyken kapanınca Windows uç noktayı "bağlı" bırakıyor, yeniden başlatınca da öyle. helper.cs pili 10/60 sn'de bir
    yokluyordu; burada yoklama yok. Bilgi hapında kulaklık + %, ≤%15 kırmızı; bağlandı (pil halkası),
    kesildi, bağlantı başına bir kez "Pil azaldı" bantları. `windows` crate'ine yalnız
    `Devices_Enumeration` özelliği eklendi.
  - **Parlaklık** (`win::system`): aynı `adacik-sys` penceresinde
    `RegisterPowerSettingNotification(GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS)`; ilk değer taban
    çizgisi, sonraki her değişiklik OSD (güneş ikonu) — Electron'daki WMI yoklamasının (≈1 sn) yerine.
    Yalnız parlaklığı Windows'un yönettiği ekranlarda (dizüstü panel) gelir.
  - İzleyiciler ayarla yönetilir (`Ctx::sync_watchers`, `apply_settings` içinde): kapalı ayarın
    iş parçacığı hiç başlamaz, kapatılınca durdurulur ve bildirdikleri unutulur.
  - **Deneme kancaları:** `ADACIK_PRIV_ROOT` (ConsentStore yerine `HKCU\<değer>`),
    `ADACIK_DOWNLOADS` (İndirilenler yerine), `ADACIK_TEST_BT=1` (sahte kulaklık: bağlan %80, %12,
    kesil), `ADACIK_TEST_BRIGHT=<n>` (4 sn sonra sahte parlaklık değişimi).
  - **Sapmalar:** (1) `#pdot`'un `title` balonu yok (kapalı adada balon yok; üstüne gelmek paneli
    açar) — metin noktanın erişilebilir adı; (2) süreç listesinin önceki okuması sayfa kapanınca
    bırakılır: yeniden açınca ilk 3 sn CPU sütunu %0 (Electron'da main süreçte kalıyordu);
    (3) geniş kutucukta gösterge 38 px (sıkı düzen hücresi dar); (4) "En çok kullananlar" satırları
    26 px (Electron 34); (5) Depolama kartında sürücü adı ve açıklama alt alta (orta sütun dar).
  - **Ölçüm** (release, private bytes, 3 örnek ortalaması, tüm ayarlar açık, tek seferlik kaba
    ölçüm): kapalı boşta Aşama 7 ikilisi 7,2–8,0 MB / Aşama 8 8,9 MB; panel açılıp kapandıktan
    15 sn sonra 8,2–8,4 / 10,1–10,4 MB. Farkın çoğu kulaklık izleyicisi (WinRT DeviceWatcher):
    `btInfo` kapalıyken kapalı boşta 7,25 MB. İzleyici sayfası açıkken CPU tek çekirdeğin %0,8'i.
    İkili 13.323.776 → 13.657.088 bayt.
- **Aşama 9 — telefon bağlantısı** (`adacik-phone`, `core::phone`, `ui::phone`; phone.js,
  phone-page.js, app.js `vPhone`):
  - **Protokol birebir:** QR bağlantısı `http://<ip>:<port>/#p=<tek kullanımlık sır>`; telefon kendi
    32 baytlık anahtarını sırla mühürleyip `/pair`'e yollar, sır hemen yenilenir. Sonraki her istek
    `?i=<cihaz>&a=<mühürlü {p, t, n}>` (yol + ±2 dk + tek kullanımlık rastgele; kullanılan jetonlar 5 dk
    hatırlanır), gövdeler ve yanıtlar cihaz anahtarıyla mühürlü, dosyalar 256 KiB mühürlü parçalar
    (`[4 bayt uzunluk][nonce ‖ kutu]`). Biçim tweetnacl `secretbox`: `base64url(nonce24 ‖ etiket16 ‖
    şifreli)`. Telefon sayfası (`assets/page.html`, `assets/p.js` = phone-page.js, `assets/nacl-fast.min.js`
    = tweetnacl 1.0.3, kamu malı) `include_str!` ile gömülü, değiştirilmeden sunulur; CSP ve güvenlik
    başlıkları aynı.
  - **Şifreleme:** RustCrypto `crypto_secretbox` 0.1.1 (`default-features = false`, yalnız `salsa20` +
    `alloc`; getrandom/rand_core yok). Nonce ve sırlar `BCryptGenRandom` (sistem RNG). Uyum kanıtı:
    `crypto::tests::same_bytes_as_tweetnacl` — tweetnacl 1.0.3 ile üretilmiş kutu bayt bayt aynı, ve
    tweetnacl'ın mühürlediği açılıyor. Yeni bağımlılık zinciri: crypto_secretbox, salsa20, poly1305,
    aead, cipher, universal-hash, crypto-common, generic-array, typenum, inout, opaque-debug, subtle,
    zeroize, cpufeatures (hepsi saf Rust, küçük).
  - **Sunucu:** `std::net` + elle yazılmış en küçük HTTP/1.1 (istek başına bir bağlantı,
    `Connection: close`; yalnız `Content-Length` gövdeleri). `adacik-phone` iş parçacığı `accept`'te
    uyur (64 KB yığın); her istek kısa ömürlü bir iş parçacığında (256 KB yığın, en çok 32 eşzamanlı,
    20 sn okuma/yazma zaman aşımı, başlık ≤16 KB, gövde sınırları Electron'unkiler: eşleştirme 4 KB,
    mesaj 64 KB, parça 512 KB+64). Bağlı her telefonun olay akışı (SSE) kendi iş parçacığında `read`'de
    uyur; **zorunlu yoklama:** 20 sn'lik okuma zaman aşımında `ping` yazar (Electron'daki aralık;
    telefon/yönlendirici boştaki bağlantıyı düşürüyor ve kaybolan telefon ancak yazma hatasıyla
    anlaşılıyor). Kullanılmış jeton / yarım kalmış yükleme temizliği ayrı zamanlayıcı yerine bu ping'de
    ve her yeni jetonda yapılır. Durdurma: bayrak + `CancelIoEx` ile `accept`'i uyandırma (adres
    gitmiş olsa da çalışır).
  - **Ne zaman çalışır:** ayar satırı yok (Electron'da da yok). Eşli telefon varsa açılışta, yoksa
    yalnız "Bağlan"a basılınca başlar; son telefon kaldırılınca durur ve sır yenilenir (Electron ile
    aynı). Ağ sonradan gelirse ya da adres değişirse (`NotifyUnicastIpAddressChange`, yoklama yok)
    çalışması istenen sunucu aynı kapıyla yeni adrese kurulur. Eşli telefon yokken hiçbir iş parçacığı yok. Durum kaydedilemiyorsa (`state.json`
    okunamadı) telefon bağlantısı hiç kurulmaz.
  - **Güvenlik:** dinleme yalnız yerel ağ adresinde (özel IPv4: 10/8, 172.16/12, 192.168/16);
    jeton/anahtar doğrulaması sunucuda; alınan dosya adı `core::phone::safe_name` ile temizlenir
    (ayraç, `: * ? " < > |`, denetim karakterleri, baştaki noktalar, sondaki nokta/boşluk, CON/NUL/COM1
    gibi aygıt adları) ve yalnız `İndirilenler\Nesos` içine `create_new` ile `.part` olarak yazılır,
    bitince çakışmayan ada taşınır; dosya başına 4 GiB sınırı (Electron'da yoktu). Yerel yol ve başka
    telefonun kimliği telefona hiç gitmez (`item_value(.., false)`). Sır, anahtar ve jetonlar loglanmaz.
    Windows güvenlik duvarı kuralı eklenmez: Windows ilk dinlemede kendisi sorar (sayfada "yalnızca
    Özel ağlar" uyarısı, Electron ile aynı).
  - **Arayüz:** `Telefon bağlantısı` sayfası 640×360 (Electron 820×496): bağlı değil (Bağlan, ağ
    denetimleri), QR (beyaz kart, `tools::qr` "square" biçimi, tek kullanımlık açıklaması, İptal/Geri,
    Bağlantıyı kopyala), bağlı (sol sütun: cihaz çipleri, telefon çizimi, ad — tıklayınca alan, Enter /
    odak kaybı kaydeder, Esc vazgeçer —, durum, Telefon ekle, iki tıkla kaldır; sağ: "aynı telefon mu?"
    sorusu, bırakma alanı + Dosya seç + Panoyu gönder, mesaj alanı, liste). Başlıkta gelen dosyalar
    klasörü. Sayfaya bırakılan dosyalar seçili telefona gider (raf bırakma olayı yeniden kullanılır).
    Ekran görüntüsü adasındaki "Telefona" en son görülen telefona yollar (bağlı yoksa "Bağlı telefon
    yok · Bir telefon bağlamak için tıkla" → sayfa). Telefondan gelen mesaj/dosya sayfa açık değilse
    ada bildirimi olur (`to: "phone"`, "Aç" sayfaya götürür). Anlık görüntü yalnız sayfa açıkken
    tutulur; "Uzakta · N dk önce" 30 sn'de bir yalnız sayfa uzaktaki bir telefonu gösterirken yenilenir.
  - **Raf: "Telefona gönder"** (`adacik_phone::Share`, main.js `share:start`): kart üstündeki telefon
    düğmesi tek dosyayı eşleşmesiz, şifresiz sunar (bağlantının kendisi sır: 9 rastgele baytlık yol,
    1.3.0 ile aynı). Kendi `adacik-share` iş parçacığı `accept`'te uyur, indirme başına kısa ömürlü bir
    iş parçacığı (en çok 8); yalnız tam yol eşleşirse dosya, yoksa 404. Panel kapansa da sürer; Durdur,
    başka dosya ya da 10 dk (UI'da tek atışlık zamanlayıcı → "Paylaşım süresi doldu") ile `Share`
    düşürülür ve sunucu durur. Pencere: QR ("rounded"/"round"), ad · boyut, indirme sayısı, güvenlik
    duvarı notu, Bağlantıyı kopyala, Durdur.
  - **Deneme kancaları:** `ADACIK_PHONE_LOCAL=1` (LAN yerine 127.0.0.1; güvenlik duvarı sorusu çıkmaz),
    `ADACIK_DOWNLOADS` (İndirilenler yerine; gelen dosyalar `<değer>\Nesos`).
  - **Sapmalar:** (1) LAN adresi: Electron ilk özel IPv4'ü alıyordu; burada açık bağdaştırıcılardan
    varsayılan ağ geçidi olan öne alınır (Hyper-V/VirtualBox adresine düşmesin); (2) keep-alive yok,
    istek başına bağlantı; (3) dosya başına 4 GiB sınırı; (4) sayfa ölçüleri sıkı düzene göre küçük, QR
    ekranı yan yana düzen; (5) cihaz simgesi apple/android çizgisi, Electron'daki gibi.
- **Aşama 10 — güncelleyici** (`core::update`, `adacik_net::update`, `ui::update`; updater.js,
  app.js `paintUpd`, electron-updater GitHub sağlayıcısı):
  - **Akış:** `api.github.com/repos/MFurkanOzcelik/nesos/releases/latest` (taslak/ön sürüm
    alınmaz) → varlıklardan `latest.yml` (electron-builder biçimi: `version`, `files[].url/sha512/size`,
    eski `path/sha512`) → sürüm semver ile karşılaştırılır (yalnız kesin yeni ve ön sürüm olmayan) →
    ilk `.exe` dosyası indirilir. **Bütünlük:** electron-updater gibi boyut + `latest.yml`'deki
    base64 SHA-512 eşleşmezse dosya silinir, durum "Denetlenemedi" (araç ipucunda hata). SHA-512
    Windows CNG ile (`BCRYPT_SHA512_ALG_HANDLE`, akışla; hash crate'i yok). Dosya adı yalnız düz ad
    olarak kabul edilir (`safe_file_name`), 1 GiB üstü reddedilir.
  - **İş parçacığı:** denetim başına kısa ömürlü `adacik-update` (256 KB yığın), indirmeyi 8 KB
    parçalarla dosyaya yazar (bellekte tutmaz; `http::Client::get_stream`), yüzde değiştikçe
    `Event::Update`. Arada iş parçacığı yok. **Zamanlama** Electron'la aynı: UI'da tek
    `slint::Timer`, açılıştan 60 sn sonra, sonra 6 saatte bir (açılışı yormamak ve GitHub API
    sınırına takılmamak için updater.js'teki aralık); `autoUpdate` kapanınca durur. Aynı anda iki
    denetim olmaz (denetlenirken/inerken/hazırken atlanır).
  - **İndirme klasörü:** `%LOCALAPPDATA%\adacik-updater\pending` (`.part` → doğrulanınca ad);
    önceki çalıştırmadan kalan doğrulanmış dosya yeniden kullanılır; eski `.exe`/`.part` silinir.
  - **Kurulum:** "Şimdi kur" ya da kapalı adadaki "Nesos x hazır" bandı → `<kurulum> /S --updated
    --force-run` başlatılır ve uygulama kapanır; kurulmadan çıkılırsa `main` çıkışta `/S --updated`
    ile başlatır (`autoInstallOnAppQuit`). Komut satırı electron-updater'ın NSIS sözleşmesi.
  - **Arayüz:** Ayarlar başlığında sürümün yanında düğme (`updLabel` metinleri birebir; hazırken
    vurgu renginde, denetlenir/inerken pasif, hata araç ipucunda); hazır olunca sürüm başına bir kez
    panel açıksa toast, kapalıysa 8 sn'lik bant. "Otomatik güncelle" satırı zamanlamayı açar/kapar.
  - **Geliştirme sürümü:** güncelleyici yalnız `ADACIK_UPDATER=1` ortamıyla derlenen ikilide
    açıktır (Electron `app.isPackaged`); aksi halde denetim "Geliştirme sürümü" der, ağa çıkmaz.
    Neden: geliştirme ikilisi kendi kendine güncellenmesin (yayın ikilisi `installer/build.ps1` ile
    bayrakla derlenir).
  - **Deneme kancaları:** `ADACIK_UPDATE_FEED=<klasör | http://127.0.0.1:port>` (`KLON_UPDATE_URL`
    karşılığı; `latest.yml` + kurulum dosyası) — derleme bayrağı olmadan da açar, indirir, doğrular
    ama kurulumu **başlatmaz**, yalnız loglar. `ADACIK_UPDATE_DIR` indirme klasörünü değiştirir
    (orada temizlik yapılmaz).
  - **Uygulama simgesi:** `installer/nesos.ico` (logo "Palmiye": README'nin gün batımından turuncu
    güneş ve palmiyeli ada; `python installer/icon.py` çizer, 24 px ve altı için sadeleştirilmiş
    ayrı çizim); `crates/app/build.rs` onu derlerken exe'nin içine de
    koyar (kaynak dosyasını kendi yazar: ek crate ve `rc.exe` gerekmez).
  - **Kurulum paketi (2026-12-08, NSIS 3.13):** `installer/nesos.nsi` + `installer/build.ps1`
    (sürüm çalışma alanından; `ADACIK_UPDATER=1` ile derler; `dist\Nesos-Setup-<sürüm>.exe` ve
    electron-updater'ın `latest.yml`'i: base64 SHA-512 + boyut). Kullanıcı başına, yönetici izni yok:
    `%LOCALAPPDATA%\Programs\Nesos\Nesos.exe`, kaldırma kaydı HKCU `Uninstall\com.adacik.app`,
    kaldırıcı `Kaldır.exe`. `/S` (NSIS), `--updated` (masaüstü kısayolu yalnız varsa yenilenir),
    `--force-run`/`--updated` sessiz kurulumdan sonra adayı başlatır. Başlat menüsü/masaüstü kısayolunu
    program yazar (`adacik.exe --shortcut <lnk>`, `win::make_shortcut`): bildirim balonu için kısayolda
    AppUserModelID gerekir ve NSIS bunu ek eklentisiz yazamaz. Çalışan ada (`Nesos.exe`, eski adla ve 1.3.0'da `Adacik.exe`)
    önce kapatılır (taskkill, 1,5 sn sonra /F),
    sonra dosyanın kilidi en çok 10 sn beklenir (`unlock.nsh`); açılmazsa hiçbir şey değiştirilmeden
    durulur (sessizde çıkış kodu 2, `--force-run` ile eski ada yeniden açılır; değilse "Yeniden dene"). 1.3.0 (Electron) kuruluysa (`Uninstall9356685-…`,
    HKLM ya da HKCU) sorulur (sessizde sorulmaz) ve kendi kaldırıcısı `ExecShellWait` ile çalışır
    (herkes için kurulumda yönetici onayı ister); `%APPDATA%\klon-notch` ikisinde de silinmez.
    "Windows ile başlat": `electron.app.Adacık` ya da `com.adacik.app` değeri varsa yeni yola yazılır.
    Kaldırma yalnız kendi Run değerini (yolu eşleşirse) ve `%LOCALAPPDATA%dacik-updater`'ı siler.
- Async çalışma zamanı (tokio) varsayılan değil; gerekirse ölçüm + gerekçe ile beyin karar verir.
- Ağ işleri kısa ömürlü iş parçacığında ya da tek bir worker'da kuyrukla yapılır.

## Karar kaydı: kapalı zamanlayıcı hapı ve ipuçları (2026-12-07)

- **Zamanlayıcı hapı kalktı, yerine balon geldi** (kullanıcı kararı, 2026-12-29, "Halka ve süre"). Geri sayım
  ve kronometre artık kapalı hapın bir kipi değil: adanın yanında kendi balonu var (`SideBubble`, `ui::side`),
  şarkı ya da saat yerinde kalır. Sıra: ada, zamanlayıcı, Claude; ada sağ kenardaysa aynalanır. Halka kalan
  süredir; duraklatılınca iki çubuk, bitince yeşil işaret ve "Süre doldu". Duraklatılmış süre de görünür
  (Electron'da görünmezdi). Tıklayınca kart iner: süre, ad, bitiş saati, +1 dk, +5 dk, Bitir, Duraklat.
  Kart, imleç ayrılınca kapanır; Claude'un paneliyle aynı anda açık olmaz (aynı yere inerler).
  Zamanlayıcı sayfası açıkken balon gizlenir. Ayar aynı anahtardır (`timerPill`).
- **İpuçları (Electron `title`):** Slint'te yok; tek `Tip` global'i + her denetimde `Tipper`
  (ebeveyn boyunda, girdi almaz): üzerine gelince ya da klavye odağında 500 ms sonra pencerenin en
  üstünde tek balon. Gecikme Island'daki tek Slint `Timer` (yalnız beklerken çalışır, yoklama yok);
  bir balon kapandıktan sonraki 400 ms içinde yenisi beklemeden açılır (Windows'taki gibi).
  Basınca hemen kapanır, imleç çıkıp girene kadar dönmez. Balon yalnız panel açıkken ve panelin
  içinde kalır (pencere bölgesi paneli kadar): denetimin altında, sığmazsa üstünde, yanlarda içe
  itilir; 260 px'ten uzun metin kaydırılır. Sayfa/görünüm/sayfa noktası değişince, panel açılıp
  kapanınca ve düzenleme kipine geçince unutulur (kaybolan denetim çıkış bildirmez). Kapalı adada
  (ekran görüntüsü hapı dahil) balon yok. Hareket azaltmada solma yok.
- **Küçük kutucuklar:** Electron gibi yalnız ikon (`TILES[id].icon`, 20 px); üzerine gelince (ve
  klavye odağında) ikon 6 px yukarı kayar, ad alt kenarda solarak belirir (.18 s). Takvim küçükken
  adını göstermeye devam eder (Electron'da gün/tarih; henüz taşınmadı); ayrıca ad balonu yok
  (aynı adı iki kez göstermemek için).

## RAM bütçesi (hedef, ölçümle güncellenecek)

| Durum | Hedef (private working set) |
|---|---|
| Kapalı ada, boşta | ≤ 15 MB |
| Panel açık | ≤ 35 MB |
| Panel kapandıktan 10 sn sonra | kapalı ada değerine geri döner (±3 MB) |

Karşılaştırma (özel bellek, `PrivateMemorySize64`, ada kapalı, 15 sn boşta): Electron 1.3.0 175 MB (2026-12-01,
helper hariç), Nesos 1.4.0 ort. 9,2 MB (2026-12-30, 5 ayrı başlatma: 9,02 / 9,29 / 9,12 / 9,53 / 8,89; ekran
kilitliyken). Aynı anda private working set 6,3–6,6 MB. Nesos 1.5.0: 9,41 / 9,51 / 9,71 MB (2027-01-01, 3 başlatma; private working set 6,9–7,1 MB). README'deki "175 → 9 MB" bu iki sayıdır; değişirse
`docs/media/make.py` içindeki `OLD_MB`/`NEW_MB`, README metinleri ve görseller birlikte güncellenir.

**Ölçüm yöntemi:** `Get-Process` → `PrivateMemorySize64` ve `WorkingSet64`, süreç ve tüm alt süreçleri
toplamı; başlatıp 15 sn boşta bekledikten sonra 3 ölçümün ortalaması. Release derlemesi.

## Aşama 0 — yığın denemesi

İki bağımsız deneme `spikes/` altında, aynı kapsamla:

- `spikes/win32-d2d` — `windows` crate, katmanlı pencere, Direct2D + DirectWrite.
- `spikes/slint-sw` — Slint, yazılım çizici (software renderer).

Kapsam (ikisinde aynı):
1. Ekranın üst ortasında şeffaf, her zaman üstte, görev çubuğunda görünmeyen pencere.
2. Kapalı ada: saat + pil yüzdesi, yuvarlak köşeli koyu hap.
3. Fare üstüne gelince akıcı (~300 ms, ease-out) büyüyüp tek bir panel açılması; çıkınca kapanması.
4. Panelde bir metin kutusu (Türkçe karakter girişi: ğ, ş, İ) ve bir düğme.
5. Ada dışındaki şeffaf alanda tıklamalar alttaki pencereye geçer.

Karar ölçütleri: boşta RAM, panel açıkken RAM, boşta CPU, ikili boyut, yazı kalitesi (Türkçe alt
uzantılar kesilmiyor mu), animasyon akıcılığı, kod karmaşıklığı.

## Karar kaydı: geçiş animasyonları (2026-12-08)

- Pencere genişliği sabit `WIN_W = PAGE_MAX_W + 2*OPEN_SIDE` (668 px): sayfaya göre değişen genişlikte
  `SetWindowPos` pencereyi Slint yeni kareyi çizmeden kaydırıyor, ada bir kare 14 px atlıyordu. Bedel:
  ~25 KB pencere tamponu.
- Kabuk köşesi 0..1 arası `shut` değeriyle 26 px'ten kapalı yarıçapa geçer ("999px"e canlandırmak paneli
  açılış boyunca stadyum biçiminde tutuyordu). Kapalı hap içeriği hapın kendi boyutundaki kutuda durur.
- (Alt ışık 2026-12-27'de kaldırıldı.) Alt ışık kabuğun canlanan alt kenarına bağlı ve her zaman var (solarak gelir/gider); `if` ile yaratılan
  öğede `init` geçişi oynamadığı için parlıyordu. Kapak parıltısı iki yuvalı, sayfadan çıkınca 350 ms sonra
  bırakılır.
- Parça geçişi tek zaman çizelgesiyle: `Media.xf` (bir kez çevrilir) + `xdur` 500 ms ease-in-out; kapak,
  kutucuk, mini satır, parıltı ve gölgesi, sayfadaki ilerleme/süre/sözler hep onu izler, yazılar `|2k-1|`
  ile solup geri gelir. Yeni parça ve ilerlemesi, yeni kapak gelene kadar (en çok 1,5 sn, `COVER_WAIT`)
  bekletilir; sonra kapak ve `xf` birlikte çevrilir. Parıltı panel gradyanının üstüne opak çizilir
  (`glow::page(.., base)`), böylece çapraz geçiş gerçek karışım olur. Zıt renklerde karışımın ortası kısa
  süre gri-kahveye kayar (doğrusal karışım).
- Bildirim kartı eylem kutusu kartın `TouchArea`sının çocuğu (kardeşken hover döngüsüyle titriyordu);
  `acts-k` ile 150 ms solarak gelir, yalnız görünürken yaratılır.
## Karar kaydı: panel arka planı ve bildirim ikonları (2026-12-08)

- Slint yazılım çizicisi gradyanı yalnız 16 bitlik hedefte titreştirir (dither); 8 bitlik tamponda koyu
  panelin 11 renk basamağı ~34 px'lik bantlar oluşturuyordu. Panel gradyanı artık `glow::panel_strip`:
  64x512 dither'lı şerit (~128 KB, temaya göre bir kez), yatayda `repeat`, dikeyde `round` ile her
  boyuta esner. Şerit opak: %96-97 saydamlıkta arkadaki pencerenin yazıları panelden sızıyordu.
- Çizici küçültürken yalnız en yakın 2x2 kaynak pikseli örnekler; 64 px ikon 32 px'te pikselli
  görünüyordu. İkonlar `notif::shrink` (alan ortalaması) ile çizildikleri fiziksel boyuta (32/26/16 px x
  ölçek) bir kez küçültülür. Bildirimin kendi logosu 64 px istenir.

## Karar kaydı: hızlı başlat ad ve ikonları (2026-12-08, C7)

- **Ad:** `shell:AppsFolder\<AUMID>` kısayolu eklenince önce `!` sonrası (`core::launch::name_for`),
  sonra ikon iş parçacığı `IShellItem::GetDisplayName(SIGDN_NORMALDISPLAY)` ile Başlat menüsündeki
  adı bildirir. Ad yalnız otomatikse (`is_auto_name`: `name_for` ya da eski sürümlerin yazdığı tam
  AUMID) değiştirilir; kullanıcının verdiği ad korunur.
- **Yeniden adlandırma:** düzenleme kipinde ad, alan görünümlü bir kutuda durur; kutucuğa tıklama
  (ya da Enter/Boşluk/F2) satır içi metin kutusu açar (telefon adıyla aynı kalıp). Enter/odak kaybı
  kaydeder, Esc vazgeçer, boş ad otomatik ada döner, en çok 60 karakter. Düzenleme kipi kapanınca,
  başka kutucuk kaldırılınca ya da sayfa kapanınca yazılan ad (`Launch.draft`) kaydedilir. Klavyede
  Delete kaldırır (önceden düzenleme kipinde Enter da kaldırıyordu). Kayıt mevcut `name` alanına
  (1.3.0 da aynı alanı okur).
- **İkonlar fiziksel boyutta:** 36 px × ölçek (`ICON_LOGICAL`); dosya/klasör ve AppsFolder ikonları
  `shell_image_fit` (kabuk tam boyutta üretir), web ikonları Windows'un Fant süzgeciyle; çizici 1:1
  çizer. Model satırları yerinde güncellenir: geç gelen ikon kutucukları yeniden yaratmaz (giriş
  animasyonu tekrar oynamaz, yazılan ad kaybolmaz).
- **Favicon:** yalnız bağlantının kendi sitesinden (`net::favicon`): sayfa `</head>`'e kadar
  (≤512 KB) okunur, `<link rel="icon"/"apple-touch-icon">` adaylarından en büyük bitmap (≤256 px)
  önce, en çok 3 aday, sonra `/favicon.ico`. Başka host'taki ikon bağlantıları atlanır (aynı host ya
  da `www.` atılmış sitenin alt alanı sayılır); SVG atlanır (Windows çözemez). WinHTTP sitenin kendi
  yönlendirmelerini izler (yönlendirme başka host'a gidebilir). Sonuç 96 px PNG olarak `launchIcons`
  haritasında (`origin` → base64 PNG; `""` = sitede kullanılabilir ikon yok, bir daha sorulmaz)
  `Patch::MapInsert` ile saklanır; siteye ulaşılamazsa saklanmaz, sonraki ziyarette yeniden denenir.
  Bellekte tutulmaz: sayfa açılınca `notif::read_icons` yalnız istenen anahtarları dosyadan okur.
- **İş parçacığı:** aynı anda tek `adacik-icons` iş parçacığı (`LaunchState.busy`); önce yerel ve
  saklı ikonlar (bir olay), gerekiyorsa siteler sırayla indirilir (ikinci olay, `done`). Ağ işi bu
  iş parçacığında yapılır (`adacik-net` değil); `win` crate'i `net`'e bağımlı olmasın diye indirme
  işlevi `FaviconFetch` olarak UI'dan verilir. Yoklama yok; sayfa kapanınca ikonlar ve model bırakılır.

## Karar kaydı: genel kısayollar, açık sabitleme, hızlı not (2026-12-09, C2 + C6)

- **Kısayol altyapısı (`win::hotkey`):** `RegisterHotKey` adanın kendi penceresine (Ctrl+Alt+<harf>,
  `MOD_NOREPEAT`); `WM_HOTKEY`, `watch_system_settings`'in pencere alt sınıfında yakalanır ve
  `on_hotkey` geri çağrısı `invoke_from_event_loop` ile UI'a geçer. Kanca, iş parçacığı, yoklama yok.
  Yeni crate/özellik yok (`windows-sys` `Win32_UI_Input_KeyboardAndMouse` zaten açıktı). Hangi
  kısayolların olduğu ve ayarın hangisini istediği `core::hotkey::Hotkey`'de; kayıt/bırakma
  `ui::keys::hotkeys_sync` (pencere oluşunca ve ayar değişince), çıkışta `hotkeys_off`
  (`ui.run()` döndükten sonra). Kayıt başarısızsa (tuş başka uygulamada) log'a uyarı, ada çalışır;
  bir sonraki eşitlemede yeniden denenir.
- **Ctrl+Alt+N — açık sabitleme (Electron `setPinned`):** her zaman kayıtlı. Başlığın ortasında
  sabitle düğmesi (üst kenardan panelin 12 px içine kadar tıklama alanı; sabitken vurgu rengi ve
  -30° eğik ikon — yazılım çizici yolu döndüremediği için eğik ikon önceden döndürülmüş ikinci bir
  yol, `Ic6.pin-tilt`, çapraz geçişle). Sabitken imleç çıkınca, tam ekran uygulama gelince (pencere
  gizlenir, panel açık kalır) ve renk seçimi bitince panel kapanmaz (`held_open`). Kaldırınca imleç
  üstünde değilse kapanır. Izgarada Esc sessizce kaldırıp kapatır. Ekran görüntüsü / metin yakalama
  sabitlemeyi geçici kaldırıp sonunda geri koyar (panel yeniden açılır); Electron'dan farkı: metin
  yakalama hata verince de geri konur. Kaydedilmez (Electron gibi).
- **Ctrl+Alt+M — hızlı not (yeni):** `settings.quickNoteKey` (varsayılan açık; 1.3.0 dosyasında yok →
  açık, bilinmeyen alanlar korunur). Panel Notlar sayfasında açılır, pencere öne alınır
  (`win::take_focus`) ve "Yeni not" ile aynı işlev (`notes_add`) çağrılır. Sayfa henüz ekranda
  değilse ekleme 60 ms'lik tek atışlık zamanlayıcıyla yapılır (düzenleyici o zaman var olur, odak
  isteği kaybolmaz). Düzenleme kipindeyken önce kip kapanır; tam ekranda gizliyken ya da yakalama
  sürerken hiçbir şey yapmaz (klavye görünmeyen pencereye gitmesin).
- **Ctrl+Alt+S ve Ctrl+Alt+K — çubuklar (sonradan):** şarkı arama yalnız Spotify bağlıyken, komut çubuğu
  `settings.commandKey` (varsayılan açık) ile kayıtlı.
- **Sekiz kısayol daha (2026-12-31):** V pano, O ekrandan metin, R ekrandan renk, D rahatsız etme,
  H hatırlatma, C çeviri, Z zamanlayıcı, F dosya rafı. Türkçe klavyede AltGr = Ctrl+Alt olduğundan AltGr ile
  karakter yazan harfler (Q, E, T, A) alınmaz.
  - Hepsi ayarlardaki "Kısayollar" bölümünden tek tek kapanır, N ve S dahil. Kapatılanların adı
    `settings.keysOff` listesindedir; `quickNoteKey` ve `commandKey` eski dosyalar için kendi alanlarında kalır.
    Başka uygulamanın aldığı tuş (`Ctx::hotkeys_taken`) o bölümde yazar ve sayfa açılınca yeniden istenir.
  - **Sayfa açanlar** (`Ctx::key_page`, `Island.key-page`): ikinci basış ve Esc paneli kapatır (ana sayfaya
    dönmez), klavye başka pencereye geçince panel de gider. Dosya rafı kalır, çünkü dosyalar ona başka
    pencereden sürüklenir. Pano sayfası yazmaya hazır açılır, Enter ilk öğeyi kopyalar; kopyalayınca panel
    kapanır ve klavye gelinen uygulamaya döner.
  - **Ctrl+Alt+H** komut çubuğunun aynısıdır, yalnız hatırlatma üretir (`Cmd.remind`,
    `command::read_reminder`). Zaman yazılmazsa olağan üç zamanı önerir; yalnız zaman yazılmışsa bir şey önermez.
  - O, R ve D tam ekran uygulamanın altında çalışmaz: ada ne yaptığını gösteremez.

## Karar kaydı: cam zemin ve Smooth uyumu (2026-12-27)

Seçilen görünüm "A · Cam ada" (`docs/PLAN_SMOOTH.md`).

- **Cam ayrı bir penceredir** (`win::glass`). Slint'in yazılım çizicisi GDI yüzeyine çizer; aynı pencereye
  bağlanan bir birleştirme ağacı yüzeyin üstünde görünür, altında değil. Bu yüzden adanın hemen altında,
  pikseli olmayan (`WS_EX_NOREDIRECTIONBITMAP`) ve tıklamayı geçiren ikinci bir pencere durur. Bulanıklığı
  Windows yapar (`HostBackdropBrush` + doygunluk); süreçte grafik aygıtı ve resim tamponu yoktur.
- **Eşzamanlılık:** pencereyi `follow` izler (adanın `WM_WINDOWPOSCHANGED` iletisi), biçimi Slint kabuğunun
  her kare bildirdiği `shell-moved`. Slint bu adımı kareyi çizmeden önce bildirir; cam o anda taşınınca
  ekrana içerikten bir kare önce ya da sonra çıkıyor, camla gölge sekiyordu (ölçülen: açılırken 14 px önde,
  kapanırken 5 px geride). Bu yüzden yeni biçim bekletilir ve pikseller basıldıktan hemen sonra uygulanır
  (`WM_PAINT` → `glass::painted`). Kabuk hareket ederken her kare `DwmFlush` ile ekran yenilemesinin başına
  hizalanır; kareler 16,5 ms'de bir gelir, içerikle cam arasındaki fark en çok 1 px'tir. Bedeli: hareket
  bir kare geç başlar.
- **Altı parça cam** (`PANES`): kabuk, Claude balonu ve paneli, zamanlayıcı balonu ve kartı, boştaki adanın baloncuğu. Hepsi aynı pencerededir; gölgeler ayrı ve
  altta durur, yoksa bir parçanın gölgesi komşusunu karartırdı. Balonların ve panellerin parçaları ilk
  göründüklerinde kurulur, kaybolunca kaldırılır.
- **Gölge ve kenar çizgisi Smooth'unkidir** (`glass::Shadow`, `glass::Rim`; kullanıcı kararı, 2026-12-27).
  Gölge bulanıklaştırılmış resim (`DropShadow`) değil, sekiz renk geçişidir: kenarlar doğrusal, köşeler
  dairesel; koyuluk kenardan uzaklığın formülüdür (`shade`), her karede kabuğun yeri ve köşeleriyle yeniden
  kurulur. Parçalar tam piksele oturur, yoksa aralarında dikiş görünür. Doğrulama: beyaz zeminde açılış,
  kapanış ve sayfa geçişinin her karesi formülle karşılaştırıldı (çentik ve kapsül, %88 ve %114).
  Çizgi 1 px beyazdır, üstte %16, altta %5. Ada ekranın kenarına yapışıkken o kenardaki çizgi çizilmez.
  Çizginin keskin kalması için kabuğun duran ölçüleri tam piksele yuvarlanır.
- Cam yokken gölgeyi ve çizgiyi Slint çizer. Pencere bölgesi dar olduğu için gölge orada daha kısadır;
  kapalı ada bölgesini tam doldurduğundan gölgesizdir.
- Windows'ta "Saydamlık efektleri" ya da adanın "Saydamlık" ayarı kapalıysa veya cam kurulamazsa
  eski opak dither'lı zemin kullanılır. `ADACIK_TEST_GLASS=0` camı denemede kapatır.
- Cam açıkken medya parıltısı 0,6 opaklıkla çizilir. İki yuvanın opaklıkları, toplam örtme her an aynı
  kalacak biçimde hesaplanır; çizici opaklığı her resme ayrı uygular.
- Panelin alt kenarındaki vurgu ışığı ve ona ayrılan 12 px kaldırıldı.
- **Hareket:** Smooth'un yayları eğriye uyduruldu (`Ease`, hata %1'in altında), süreler `Theme.d-*`. Sakin tarz
  aşmayı kaldırır, hız `Theme.speed` ile bölünür. Hareket azaltma hepsini 1 ms yapar.
- **Smooth ayarları** (`core::smooth`, `win::smooth`, `ui::smooth`): `%LOCALAPPDATA%\Smooth\config.toml` yalnız
  okunur ve yalnız ses tuşları, bildirim, ekran görüntüsü ve rahatsız etme anahtarlarına bakılır. Klasör değişimi Windows'un bekleme havuzuyla izlenir (kendi iş parçacığımız ve yoklama
  yok); klasör 400 ms sessiz kalınca okunur. `ADACIK_TEST_SMOOTH` denemede başka klasör gösterir.
- **Görünüm Nesos'undur** (kullanıcı kararı, 2026-12-31): ada artık Smooth'un görünümünü izlemez, oradan gelen
  görünüm varsayılan oldu. 1.4.0 dosyasında `smoothLook` açıksa ve Smooth kuruluysa `smooth::adopt` o görünümü
  ilk açılışta bir kez kendi ayarlarımıza yazar (en yakın basamağa); anahtar dosyadan kalkar.
- **Ayar anahtarları:** `smoothDnd` (varsayılan açık), `smoothOsd`, `smoothNotifs`, `smoothShots` (varsayılan
  kapalı: Smooth çalışırken aynı bilgi adada ikinci kez çıkmaz). Smooth kurulu değilse ayar grubu görünmez.
- Susturma, gösterilecek anda `SmoothShell` penceresi aranarak yapılır. Susturulan bildirim geçmişe yazılır.
  Takvim ve telefon bildirimleri ile parlaklık göstergesi susturulmaz; onları Smooth göstermez.
- **Smooth'un rahatsız etme modu** yalnız Smooth çalışırken sayılır; her sorulduğunda pencere yeniden aranır.
  Hangi modun izlendiği `closed::dnd_by` ile adlandırılır ("Windows", "Smooth").
- **Smooth'un yazdığı pano** (panonun sahibi `smooth.exe`) geçmişe girer ama "Kopyalandı" bandı açmaz:
  listesinden seçilen bir öğe yapıştırmadır, kopyalama değil.
- **Boyut** (`islandSize`) Windows'un ölçeğiyle çarpılır (`Ctx::scale`) ve Slint'e ölçek
  değişimi olarak bildirilir (`Ctx::rescale`). `SLINT_SCALE_FACTOR`
  kullanılmadı: süreç boyunca sabittir ve adadan açılan programlara da geçerdi.
- winit mantıksal boyutu yalnız Windows'un ölçeğiyle piksele çevirir. Bu yüzden pencerenin boyutunu
  `win::place_window` belirler, başka istekler `WM_WINDOWPOSCHANGING`'de o boyuta çekilir.
- Yazılım çizici çerçeve kalınlığını tam piksele aşağı yuvarlar; %100'ün altında `1px` hiç çizilmez. 1 px
  çerçeveler `Theme.hair` kullanır.
- **Listeler `Scroller` ile kayar.** Kenarın kestiği satır bütün olarak solar; yazılım çizicide degrade maske
  yoktur, satırların üstüne boyanan degrade ise camda bant gibi görünürdü.
