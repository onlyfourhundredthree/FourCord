<p align="center">
  <img src="assets/logo-readme.png" alt="4Cord" width="200" height="200">
</p>

<h1 align="center">4Cord</h1>

<p align="center">
  <b>Discord'un yeni masaüstü uygulaması için eklentiler, temalar ve daha fazlası.</b><br>
  Türkçe ve İngilizce. Kurulumu tek tık.
</p>

<p align="center">
  <a href="https://github.com/onlyfourhundredthree/FourCord/releases/latest"><img alt="Son sürüm" src="https://img.shields.io/github/v/release/onlyfourhundredthree/FourCord?label=s%C3%BCr%C3%BCm&color=5865F2"></a>
  <a href="https://github.com/onlyfourhundredthree/FourCord/actions/workflows/build-desktop.yml"><img alt="Derleme" src="https://img.shields.io/github/actions/workflow/status/onlyfourhundredthree/FourCord/build-desktop.yml?branch=main&label=derleme"></a>
  <a href="LICENSE"><img alt="Lisans" src="https://img.shields.io/badge/lisans-EUPL--1.2-23A55A"></a>
  <a href="https://4cord.com"><img alt="Site" src="https://img.shields.io/badge/site-4cord.com-F0B232"></a>
</p>

<p align="center">
  <a href="https://4cord.com"><b>İndir</b></a> ·
  <a href="https://4cord.com/eklentiler"><b>Eklentiler</b></a> ·
  <a href="https://4cord.com/gelistirici"><b>Eklenti Yaz</b></a> ·
  <a href="https://discord.gg/403"><b>Destek</b></a>
</p>

---

## Nedir?

4Cord, Discord'un Rust ile yazılmış yeni masaüstü uygulamasına (Discord Phoenix) bağlanıp
ona eklenti, tema ve ayar desteği kazandırır. Discord'un kendi dosyalarına dokunmaz:
kaldırdığında Discord eskisi gibi çalışmaya devam eder. Arayüz dili Discord'un dilini izler:
Discord Türkçeyse Türkçe, diğer dillerde İngilizce görünür.

## Özellikler

| | |
|---|---|
| 🧩 **Eklentiler** | 4Cord'un kendi eklentileri tek tıkla açılıp kapatılır ve ayarlanır. Bir eklenti ancak sen açtığında indirilir, sonra kendiliğinden güncel kalır. |
| 🌍 **Topluluk eklentileri** | Ekibimizin tek tek incelediği eklentiler. Her dosya onaylanan sürümle birebir doğrulanır; açmadan önce eklentinin neye eriştiğini görür ve onaylarsın. |
| ✍️ **Kendi eklentini yaz** | Eklentiler sekmesinde **+ Yeni Eklenti Oluştur**'a bas, kodunu yaz, kendi Discord'unda dene ve **Gönder** ile incelemeye yolla. |
| 🎨 **Temalar** | Hazır temalar, renk ve yazı tipi ayarları, canlı önizleme. Kendi temanı dosyadan veya bağlantıdan içe aktar. |
| 🔄 **Otomatik güncelleme** | 4Cord ve eklentileri arka planda güncellenir. Discord yeni bir sürüm çıkardığında uyumluluğu kontrol eder ve seni uyarır. |
| 💾 **Yedekle ve geri yükle** | Tüm ayarlarını, eklentilerini ve temalarını tek bir dosyaya al, başka bir bilgisayara taşı. |
| 🛠️ **Geliştirici araçları** | Konsol, Discord'un isteklerini izleyen ağ sekmesi, olay günlüğü ve arayüz denetçisi. |

## Kurulum

1. **[4cord.com](https://4cord.com)** adresinden veya
   [son sürümden](https://github.com/onlyfourhundredthree/FourCord/releases/latest)
   `FourCord.exe`'yi indir.
2. Discord'u kapat ve `FourCord.exe`'yi çalıştır.
3. Açılan pencerede Discord'unu (Stable, PTB veya Canary) seç ve **Kur**'a bas. Discord kurulu
   değilse 4Cord doğru sürümü kendisi indirir.
4. Discord'u her zamanki gibi aç. Kendi kısayolundan, görev çubuğundan ya da Windows açılışında
   başlasa da 4Cord'la birlikte gelir. Ayarlarda en üstte **4Cord Ayarları** bölümünü göreceksin.

Kaldırmak için `FourCord.exe`'yi tekrar çalıştırıp **Kaldır**'a bas. Discord'un kısayolları ve
açılış kaydı eski haline döner.

> [!IMPORTANT]
> **Türkiye'den kullanıyorsan:** Discord erişim engeli nedeniyle SplitWire, WireSock,
> GoodbyeDPI veya benzeri bir araç kullanıyorsan, Discord'un yanında **`FourCord.exe`'yi de**
> izin verilen uygulamalar listesine ekle. Yoksa 4Cord, Discord'u ve güncellemelerini
> indiremez.

**Gereksinimler:** Windows 10 veya 11 (64 bit).

## Eklenti yazmak

4Cord eklentileri tek bir JavaScript dosyasıdır ve 4Cord'un içinden yazılır:

1. **4Cord Ayarları → Eklentiler → + Yeni Eklenti Oluştur**
2. Eklentine bir kimlik ver (`mesaj-sayaci` gibi), açılan düzenleyicide kodunu yaz.
3. **Taslaklarım** bölümünde açıp kapatarak dene.
4. Hazır olunca **Gönder**. Onaylanırsa herkesin listesinde görünür.

```js
// @name Merhaba
// @description Açıldığında günlüğe selam yazar.
// @version 1.0.0

phoenix.log.info("Merhaba 4Cord!");
```

Tüm API ve kurallar için **[Eklenti Yazma Rehberi](https://4cord.com/gelistirici)**'ne bak.
Tam tanımlar [`crates/runtime/phoenix.d.ts`](crates/runtime/phoenix.d.ts) dosyasında.

## Geliştirme

Her şey GitHub Actions'ta derlenir ve test edilir; kullanmak için bilgisayarına hiçbir
geliştirme aracı kurman gerekmez. Kendin derlemek istersen:

```sh
cargo test -p phoenix-hook -p phoenix-sigs -p phoenix-themes -p phoenix-ui-desktop
cargo build --release -p phoenix-loader -p phoenix-inject -p sigscan
```

| Çıktı | Ne işe yarar |
|---|---|
| `FourCord.exe` | Kurulum ve başlatıcı |
| `FourCord.dll` | Discord'a yüklenen 4Cord çalışma zamanı |
| `sigscan.exe` | Yeni Discord sürümlerinde uyumluluğu kontrol eden araç |

```
crates/inject           Kurulum penceresi ve başlatıcı (FourCord.exe)
crates/loader           Discord'a yüklenen kütüphane (FourCord.dll)
crates/runtime          Eklenti çalışma zamanı, güncelleyici, topluluk eklentileri
crates/runtime-desktop  4Cord Ayarları arayüzü ve masaüstü entegrasyonu
official-plugins/       4Cord'un kendi eklentilerinin çevrimdışı yedeği
```

Site ve topluluk eklentilerinin yönetim paneli ayrı bir depoda (`FourCord-Web`) bulunur.

### 4Cord'un kendi eklentileri

4Cord'un resmi eklentileri sitenin yönetim panelinden (`/panel/resmi`) yönetilir; eklenti
eklemek, düzenlemek, kapatmak veya silmek yeni bir 4Cord sürümü gerektirmez. 4Cord listeyi
`<site>/api/official/index.json`, kodu `<site>/api/official/<id>.js` adresinden okur
(`FOURCORD_SITE` ile değiştirilebilir) ve bir dosyayı yalnızca listedeki SHA-256 ile birebir
aynıysa kurar. Panelde kapatılan veya silinen eklenti kullanıcılardan da kaldırılır.

`official-plugins/` altındaki kopya yalnızca ilk çalıştırmada ya da çevrimdışıyken kullanılan
yedektir; 4Cord'un içine gömülür. Bu kopyayı değiştirirsen `powershell -File
scripts/official-index.ps1` komutuyla `index.json`'daki `version` ve `sha256` değerlerini
yeniden yaz; yoksa `cargo test -p phoenix-runtime` başarısız olur.

## Sık sorulanlar

<details>
<summary><b>Hesabım kapatılır mı?</b></summary>

İstemci değiştirmek Discord'un kullanım koşullarına aykırıdır. Bu tür araçlar yüzünden
toplu hesap kapatma bilinmiyor, ama sorumluluk sana aittir.
</details>

<details>
<summary><b>Discord güncellendi, bazı özellikler çalışmıyor.</b></summary>

4Cord her Discord sürümüyle test edilir. Test edilmemiş bir sürüme geçildiyse 4Cord seni
uyarır ve uymayan özellikleri güvenli şekilde kapatır. **4Cord Ayarları → Güncelleyici**
bölümünden test edilmiş sürüme dönebilir veya 4Cord güncellemesini bekleyebilirsin.
</details>

<details>
<summary><b>Discord açılmıyor, ne yapayım?</b></summary>

`FourCord.exe`'yi çalıştırıp **Onar**'a bas. Düzelmezse **Kaldır**'a bas; Discord 4Cord'suz
eski haline döner. Sorun devam ederse
[destek sunucumuza](https://discord.gg/403) yaz.
</details>

---

<p align="center">
  <img src="assets/icon-256.png" alt="" width="48" height="48"><br>
  <sub>4Cord, Discord ile bağlantılı değildir. <a href="LICENSE">EUPL-1.2</a> lisansıyla dağıtılır.</sub>
</p>

> **Not:** 4Cord, [sunbird](https://github.com/sunbird-tools/sunbird) projesi temel alınarak geliştirilmiştir.
