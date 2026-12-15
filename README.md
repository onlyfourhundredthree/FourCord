<p align="center">
  <img src="assets/logo-readme.png" alt="FourCord" width="256" height="256">
</p>

<h1 align="center">FourCord</h1>

<p align="center">Discord Phoenix için Türkçe istemci değiştirme ve eklenti çalışma zamanı.</p>

FourCord, **Discord Phoenix** (Discord'un Rust/GPUI tabanlı yeni masaüstü istemcisi) için
Windows üzerinde çalışan bir istemci değiştirme ve eklenti çalışma zamanıdır. Proje,
[`sunbird-tools/sunbird`](https://github.com/sunbird-tools/sunbird) projesinin bir **fork**'udur.

## sunbird'den farkları

FourCord, sunbird'ün Phoenix enjeksiyon ve çalışma zamanı mimarisini temel alır; bunun
üzerine şu değişiklikler eklenmiştir:

- **Yeniden markalama**: launcher, DLL, pencere başlıkları, günlükler ve tüm kullanıcı
  arayüzü "FourCord" adı altında yeniden markalanmıştır.
- **Tamamen Türkçe arayüz**: ayarlar sayfaları, bildirimler, kurulum/güncelleme
  diyalogları ve geliştirici araçları (konsol, ağ, olaylar, öğe denetçisi) dahil
  kullanıcıya görünen tüm metinler Türkçeye çevrilmiştir.
- **Ayarlar sekmesi konumu**: "FourCord Ayarları" kategorisi, Discord'un Kullanıcı
  Ayarları kenar çubuğunun **en üstünde** görünür, diğer tüm kategorilerin önünde.
- **Sadece GitHub Actions ile derleme**: kullanıcı makinesine Rust, Python veya başka
  bir derleme aracı kurulması gerekmez; tüm derleme ve testler CI üzerinde çalışır.

Alttaki enjeksiyon, sinyal tarama (sigscan) ve çalışma zamanı mimarisi sunbird'den
değiştirilmeden miras alınmıştır.

## Özellikler

- **Eklenti sistemi**: Vencord'daki gibi sabit bir resmi eklenti listesi. Her eklenti
  tek tıkla açılıp kapatılır ve ayarlanır; ilk açılışta GitHub'dan indirilir, sonra
  otomatik güncellenir. FourCord listede olmayan hiçbir eklentiyi yüklemez.
- **Temalar**: dosya tabanlı temalar, özelleştirilebilir parametreler ve canlı önizleme.
- **Yerleşik geliştirici araçları**: konsol, Discord'un kendi API isteklerini izleyen bir
  ağ sekmesi, gateway/HTTP/native olaylarını gösteren bir olaylar sekmesi ve arayüz
  öğelerinin kimliklerini kaydeden bir öğe denetçisi.
- **Güncelleyici**: hem FourCord'un yükleyici/çalışma zamanı sürümü hem de eklentiler
  için üzerinden geçen (over-the-air) güncelleme kontrolü.
- **Discord Phoenix sürüm uyumluluğu**: yüklü Discord Phoenix sürümü test edilen
  sürümden farklıysa uyarır ve destekleniyorsa doğru sürümü indirip kurabilir. Discord'un
  daha yeni bir Phoenix sürümü yayınladığında bildirim gösterir; Phoenix kendini
  güncelledikten sonra bazı FourCord yamaları yeni sürüme uymuyorsa bunu söyler.
- **Yedekle / Geri Yükle**: FourCord ayarlarını, eklenti listesini ve ayarlarını, tema
  seçimini ve özel temaları tek bir JSON dosyasına aktarır; geri yüklemeden önce dosyayı
  doğrular ve mevcut ayarları otomatik yedekler.
- **Phoenix izleme (geliştirici için)**: [`phoenix-watch`](.github/workflows/phoenix-watch.yml)
  iş akışı 6 saatte bir Discord'un Phoenix sürümlerine bakar; yeni sürümde sigscan'i
  çalıştırıp "Yeni Phoenix sürümü: vX - imzalar: uyumlu/uyumsuz" başlıklı bir issue açar.

## Kurulum

1. [**GitHub Actions**](../../actions/workflows/build-desktop.yml) sayfasından en son
   başarılı `build-desktop` çalışmasının `FourCord-windows-x86_64` artifact'ini indirin.
2. `FourCord.exe` ve `FourCord.dll` dosyalarını aynı klasöre çıkarın.
3. `FourCord.exe`'yi çalıştırın — yanındaki `FourCord.dll`'i bulup doğrudan Discord
   Phoenix'e enjekte eder ve gerekirse Discord Phoenix'in kurulumunu kendisi yönetir.

Kurulum ve derleme tamamen CI üzerinden yapılır: bilgisayarınıza Rust, Python ya da
başka bir derleme aracı kurmanıza gerek yoktur.

## Derleme (GitHub Actions)

Derleme ve birim testleri [`.github/workflows/build-desktop.yml`](.github/workflows/build-desktop.yml)
üzerinden `windows-latest` çalıştırıcısında otomatik olarak çalışır:

```sh
cargo test -p phoenix-hook -p phoenix-sigs -p phoenix-themes -p phoenix-ui-desktop
cargo build --release -p phoenix-loader -p phoenix-inject -p sigscan
```

Çıktılar:
- `FourCord.exe` — Windows launcher ve enjektör
- `FourCord.dll` — Enjekte edilen çalışma zamanı kütüphanesi
- `sigscan.exe` — Discord Phoenix için ikili imza tarayıcı

## Lisans ve atıf

Bu proje [`sunbird-tools/sunbird`](https://github.com/sunbird-tools/sunbird)'ün bir
fork'udur; orijinal projenin emeğine ve mimarisine atıfta bulunur. [EUPL-1.2](LICENSE)
lisansı altında dağıtılmaktadır. Discord ile bir bağlantısı veya ortaklığı yoktur.
