<img src="docs/media/hero.tr.svg" width="100%" alt="Nesos: gün batımında küçük bir ada. Üstündeki hap sırayla müziğe, Claude iznine, komut çubuğuna ve zamanlayıcıya büyüyor.">

<p align="center">
Windows için. Müziğin, bildirimlerin, panon, telefonun<br>ve sık kullandığın araçlar tek hareket uzağında.
</p>

<p align="center">
<a href="https://github.com/MFurkanOzcelik/nesos/releases/latest"><b>Windows için indir</b></a>
&nbsp;·&nbsp; <a href="README.md">English</a>
&nbsp;·&nbsp; <a href="https://github.com/MFurkanOzcelik/nesos/releases">Yenilikler</a>
</p>

*Nesos*, Yunancada “ada” demek. Uygulamanın eski adı Adacık'tı.

## 175 MB'tan 9 MB'a

<img src="docs/media/memory.tr.svg" width="100%" alt="175 kare, her biri 1 MB bellek. 166 tanesi düşüyor, kalan 9 kare adanın hapı oluyor.">

İlk sürüm Electron ile yazılmıştı. Nesos 1.4, Rust ile sıfırdan yazıldı; içinde tarayıcı motoru yok.

<sub>Aynı bilgisayarda aynı yöntemle ölçüldü: özel bellek (private bytes), ada kapalı, açılıştan 15 saniye sonra. Electron 1.3.0: 175 MB, yardımcı süreci hariç. Nesos 1.4.0: beş ölçümde 8,9–9,5 MB, 1.5.0: üç ölçümde 9,4–9,7 MB. Sayfaları açıp kullandıkça bu değer birkaç MB artar.</sub>

## Neler yapar

<img src="docs/media/tiles.tr.svg" width="100%" alt="Altı kutucuk: müzik, eşzamanlı sözler, zamanlayıcı, pano geçmişi, telefon bağlantısı ve Claude durumu.">

**Kapalıyken** saat, pil ve çalan şarkı görünür. Bildirim, indirme, kulaklık, ses ve parlaklık değişimi, kamera ve mikrofon kullanımı adada kısa süre belirir. Bildirimle gelen giriş kodunu oradan kopyala; adanın üstünde tekerleği çevir, ses değişsin.

**Üstüne gelince** açılır:

- **Müzik:** çalan uygulamayı yönet, sözleri takip et, oynatıcılar arasında geç. Spotify Premium'un varsa bir kez bağla, şarkıyı adadan arayıp çal.
- **Komut çubuğu:** `10 dk çay`, `yarın 15:00 dişçi` ya da bir uygulama adı yaz. Tarih de hesaplar: `bugün + 90`. Yapay zekâ kullanmaz; yazdığın, **Web’de ara** satırını seçmedikçe bilgisayarından çıkmaz.
- **Pano ve ekran görüntüsü:** geçmişte ara, türüne göre süz, sabitle; ekran görüntüsünden metni al ya da telefonuna gönder.
- **Telefon:** QR kodu okut, dosya ve mesaj gönder. Telefona uygulama kurulmaz.
- **Hatırlatma:** ne hatırlatılacağını yaz ya da adaya bir bağlantı, dosya bırak; seçtiğin saatte geri gelsin.
- **Claude Code:** hangi oturum çalışıyor gör, izinleri ve soruları adadan yanıtla.
- **Takvim:** etkinlikten önce hatırlatır; görüntülü görüşmeyse **Katıl** düğmesi çıkar (Meet, Zoom, Teams ve diğerleri).
- **Araçlar:** notlar ve yapılacaklar, takvim, hava durumu, çeviri, döviz ve altın, hesap makinesi, bağlantı ya da Wi-Fi için QR kodu, metin araçları, renk seçici, metin yakalama, dosya rafı, uygulama başına ses, sistem izleyici ve hızlı başlat.

Kutucukları taşıyabilir, boyutlandırabilir ve gizleyebilir, adanın kendisi için dört boyuttan birini seçebilirsin. Camın saydamlığını ve hareketin hızını da sen belirlersin. Koyu ve açık tema var; vurgu rengi Windows'tan ya da duvar kâğıdından gelebilir.

| Kısayol | Ne yapar |
|---|---|
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>K</kbd> | Komut çubuğu |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>V</kbd> | Pano geçmişi |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>O</kbd> | Ekranın bir bölümündeki metni al |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>R</kbd> | Ekrandan renk seç |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>H</kbd> | Yeni hatırlatma |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>M</kbd> | Yeni not |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>C</kbd> | Çeviri |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>Z</kbd> | Zamanlayıcı |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>F</kbd> | Dosya rafı |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>S</kbd> | Şarkı ara (Spotify bağlıysa) |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>D</kbd> | Rahatsız etmeyi aç ya da kapat |
| <kbd>Ctrl</kbd> <kbd>Alt</kbd> <kbd>N</kbd> | Paneli açık tut |

Her biri ayarlardan tek tek kapatılabilir.

## Kurulum

1. [Son sürümden](https://github.com/MFurkanOzcelik/nesos/releases/latest) `Nesos-Setup` dosyasını indir ve çalıştır.
2. Fareyi ekranın üst ortasındaki adaya götür.
3. Windows sorarsa bildirim erişimine izin ver; bildirimler adada ancak böyle görünür.

Kurulum dosyası imzalı değil. Windows SmartScreen uyarırsa **Ek bilgi → Yine de çalıştır** de.

Adacık kullanıyorsan Nesos'u kur, eski sürümü kaldırmayı sorarsa **Evet** de. Ayarların ve notların kalır. Yeni sürümler arka planda iner; bunu Ayarlar'dan kapatabilirsin.

Windows 11'de geliştirildi ve denendi. Windows 10'da denenmedi. Arayüz Türkçe ve İngilizce.

## Gizlilik

Hesap, telemetri ve reklam yok. Ayarların, notların, pano ve bildirim geçmişin bilgisayarında, `%APPDATA%\klon-notch` klasöründe durur.

Telefon bağlantısı yalnız kendi ağında çalışır ve uçtan uca şifrelidir. Her telefonun ayrı anahtarı vardır.

<details>
<summary><b>İnternete çıkan özellikler ve gönderdikleri</b></summary>
<br>

| Özellik | Hizmet | Giden bilgi |
|---|---|---|
| Hava durumu | [Open-Meteo](https://open-meteo.com) | Şehrinin koordinatı; şehir ararken yazdığın ad |
| Otomatik konum | [ipwho.is](https://ipwho.is), yedeği [GeoJS](https://www.geojs.io) | IP adresin; şehir seçersen kullanılmaz |
| Şarkı sözleri (başta kapalı) | [LRCLIB](https://lrclib.net) | Şarkının adı, sanatçısı ve süresi |
| Şarkı arama (bağlarsan) | [Spotify](https://developer.spotify.com) | Aradığın kelimeler ve çalma komutları |
| Döviz | [ExchangeRate-API](https://www.exchangerate-api.com), altın ve günlük değişim için [currency-api](https://github.com/fawazahmed0/exchange-api) (jsDelivr) | Yalnız günlük kur isteği |
| Çeviri | Google Çeviri, [MyMemory](https://mymemory.translated.net) | Çevirdiğin metin |
| Takvim bağlantıları | Eklediğin bağlantının sunucusu | Takvim isteği |
| Hızlı başlat simgeleri | Eklediğin sitenin kendisi | Sayfa ve simge isteği |
| Komut çubuğunun web satırı | Google ya da adını yazdığın site, tarayıcında | O satırı seçersen yazdığın kelimeler |
| Güncelleme | GitHub | Sürüm ve indirme isteği |

Claude durumu açılınca Claude Code'un ayar dosyasına kancalar eklenir. Bu kancalar yalnız kendi bilgisayarındaki Nesos'a haber verir.

</details>

Güvenlik açığı bulursan lütfen herkese açık kayıt açma, [özel olarak bildir](https://github.com/MFurkanOzcelik/nesos/security/advisories/new).

## Kaynaktan derleme

Windows ve [Rust](https://rustup.rs) 1.95 ya da üstü gerekir.

```powershell
git clone https://github.com/MFurkanOzcelik/nesos.git
cd nesos
cargo build --release
.\target\release\adacik.exe
```

Arayüz Slint'in yazılım çizicisiyle çizilir; Windows'a doğrudan Win32 ve WinRT ile bağlanır. Modüller ve kararlar [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) içinde.

## Lisans

Nesos özgür yazılımdır: [GNU GPL sürüm 3](LICENSE). Kullanabilir, inceleyebilir ve değiştirebilirsin; değiştirip dağıtırsan kaynağını da aynı lisansla açman gerekir.

Telefon sayfasında [TweetNaCl.js](https://github.com/dchest/tweetnacl-js) kullanılır.

<a href="https://slint.dev"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/media/made-with-slint-dark.svg"><img src="docs/media/made-with-slint-light.svg" height="60" alt="Made with Slint"></picture></a>
