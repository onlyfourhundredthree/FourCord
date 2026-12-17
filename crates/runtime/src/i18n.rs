//! The interface language. Turkish is 4Cord's own language and every text in
//! the code is written in it; [`t`] looks a text up in the English table when
//! English is chosen and gives the Turkish back otherwise, or when the table
//! has no entry yet. So screens can move to [`t`] one at a time, and a text
//! nobody translated still shows, in Turkish.
//!
//! A text with values in it is a template with `{}` where each goes, filled in
//! by [`tf`] after the template is translated.

use std::{
   collections::HashMap,
   sync::{
      LazyLock,
      atomic::{
         AtomicU8,
         Ordering,
      },
   },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
   #[default]
   Turkish,
   English,
}

impl Language {
   pub const ALL: [Self; 2] = [Self::Turkish, Self::English];

   /// The code `launcher.conf` keeps.
   #[must_use]
   pub const fn code(self) -> &'static str {
      match self {
         Self::Turkish => "tr",
         Self::English => "en",
      }
   }

   /// The language's own name for itself.
   #[must_use]
   pub const fn label(self) -> &'static str {
      match self {
         Self::Turkish => "Türkçe",
         Self::English => "English",
      }
   }

   #[must_use]
   pub fn parse(code: &str) -> Option<Self> {
      Self::ALL.into_iter().find(|language| language.code() == code.trim())
   }

   /// The language for a locale like `tr`, `tr-TR` or `en-US`: Turkish for
   /// Turkish, English for every other one, since 4Cord has only these two.
   #[must_use]
   pub fn from_locale(locale: &str) -> Self {
      let primary = locale.trim().split(['-', '_']).next().unwrap_or_default();
      if primary.eq_ignore_ascii_case("tr") {
         Self::Turkish
      } else {
         Self::English
      }
   }

   const fn from_u8(value: u8) -> Self {
      match value {
         1 => Self::English,
         _ => Self::Turkish,
      }
   }

   const fn to_u8(self) -> u8 {
      match self {
         Self::Turkish => 0,
         Self::English => 1,
      }
   }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// The language texts show in from now on.
pub fn set(language: Language) {
   CURRENT.store(language.to_u8(), Ordering::Relaxed);
}

#[must_use]
pub fn current() -> Language {
   Language::from_u8(CURRENT.load(Ordering::Relaxed))
}

static ENGLISH: LazyLock<HashMap<&'static str, &'static str>> =
   LazyLock::new(|| ENGLISH_PAIRS.iter().copied().collect());

/// `text` in the chosen language.
#[must_use]
pub fn t(text: &str) -> &str {
   match current() {
      Language::Turkish => text,
      Language::English => ENGLISH.get(text).copied().unwrap_or(text),
   }
}

/// Whether the English table has `text`, for tests that check every text a
/// screen passes to [`t`] is translated.
#[must_use]
pub fn has_english(text: &str) -> bool {
   ENGLISH.contains_key(text)
}

/// Template `template` in the chosen language with each `{}` replaced by the
/// next of `args`, in order.
#[must_use]
pub fn tf(template: &str, args: &[&dyn std::fmt::Display]) -> String {
   fill(t(template), args)
}

fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
   let mut out = String::with_capacity(template.len() + 16);
   let mut args = args.iter();
   let mut rest = template;
   while let Some(at) = rest.find("{}") {
      out.push_str(&rest[..at]);
      match args.next() {
         Some(arg) => out.push_str(&arg.to_string()),
         None => out.push_str("{}"),
      }
      rest = &rest[at + 2..];
   }
   out.push_str(rest);
   out
}

/// Turkish text → English. A text with values keeps its `{}` slots in the
/// same order in both.
const ENGLISH_PAIRS: &[(&str, &str)] = &[
   // Settings tabs and the page header.
   ("Genel", "General"),
   ("Bu profilin kullanıcısı bulunamadı", "Couldn't tell whose profile this is"),
   ("Eklentiler", "Plugins"),
   ("Temalar", "Themes"),
   ("Güncelleyici", "Updater"),
   ("v{} · Henüz eklenti yüklü değil", "v{} · No plugins installed yet"),
   ("v{} · {} / {} eklenti aktif", "v{} · {} / {} plugins enabled"),
   ("Tümünü Yenile", "Reload All"),
   ("Geliştirici Araçları", "Developer Tools"),
   ("Ara...", "Search..."),
   // Filters.
   ("Tümü", "All"),
   ("Etkin Olanlar", "Enabled"),
   ("Devre Dışı Olanlar", "Disabled"),
   // Plugins tab.
   ("Mevcut filtrelere uyan eklenti yok.", "No plugins match the current filters."),
   ("Topluluk listesi alınamadı: {}", "Couldn't load the community list: {}"),
   ("Topluluk eklentileri yükleniyor...", "Loading community plugins..."),
   ("Henüz onaylı topluluk eklentisi yok.", "No approved community plugins yet."),
   (
      "Mevcut filtrelere uyan topluluk eklentisi yok.",
      "No community plugins match the current filters.",
   ),
   ("Topluluk Eklentileri", "Community Plugins"),
   ("Geliştirdiğim Eklentiler", "My Plugins"),
   (
      "Kendi eklentini yazmak için + Yeni Eklenti Oluştur'a bas.",
      "Press + Create New Plugin to write your own plugin.",
   ),
   ("Geliştirici · onaylanmamış", "Developer · not approved"),
   (
      "Denemek istediğin .js dosyasını eklentiler klasörüne koy ve Tümünü Yenile'ye bas.",
      "Put the .js file you want to try in the plugins folder and press Reload All.",
   ),
   ("Topluluk · {} · v{}", "Community · {} · v{}"),
   (" · İzinler: ", " · Permissions: "),
   (" · Hata: ", " · Error: "),
   ("Bu Discord sürümünde çalışmıyor", "Doesn't work on this Discord version"),
   ("Burada bir şey yok", "Nothing here"),
   ("Kodu Düzenle", "Edit Code"),
   // Official plugins' names, which the index lists in Turkish.
   ("Mesaj Kaydedici", "MessageLogger"),
   ("İlişki Bildirici", "RelationshipNotifier"),
   ("Platform Göstergeleri", "PlatformIndicators"),
   ("Rolleri Her Zaman Genişlet", "AlwaysExpandRoles"),
   ("Karakter Sayacı", "CharacterCounter"),
   ("Dosya İçeriğini Kopyala", "CopyFileContents"),
   ("Arama Boşta Kalmayı Kapat", "DisableCallIdle"),
   ("Görsel Kalitesini Düzelt", "FixImagesQuality"),
   ("Oyun Etkinliği Düğmesi", "GameActivityToggle"),
   ("Henüz yüklenmedi, açınca indirilir", "Not installed yet, downloaded when switched on"),
   ("Gönder", "Submit"),
   ("Sil", "Delete"),
   ("+ Yeni Eklenti Oluştur", "+ Create New Plugin"),
   ("Topluluk Listesini Yenile", "Refresh Community List"),
   ("Klasörü Aç", "Open Folder"),
   // Drafts.
   ("Taslak · henüz gönderilmedi", "Draft · not submitted yet"),
   ("Taslak · v{} incelemede", "Draft · v{} in review"),
   ("Taslak · v{} onaylandı ve yayında", "Draft · v{} approved and published"),
   ("Taslak · v{} reddedildi: {}", "Draft · v{} rejected: {}"),
   (
      "Eklenti kimliği (küçük harf, rakam ve tire, ör. mesaj-sayaci)",
      "Plugin id (lowercase letters, digits and dashes, e.g. message-counter)",
   ),
   ("{} oluşturuldu", "{} created"),
   ("Taslak oluşturulamadı: {}", "Couldn't create the draft: {}"),
   ("Eklenti gönderilsin mi?", "Submit the plugin?"),
   (
      "{} 4Cord ekibine incelemeye gönderilecek. Kodu ve Discord hesabın gönderiye eklenir, \
       eklentinin yazarı olarak hesabın görünür. Onaylanırsa eklentin herkesin Topluluk \
       Eklentileri listesinde görünür.",
      "{} will be sent to the 4Cord team for review, with its code and your Discord account, \
       which shows as the plugin's author. If it is approved, your plugin shows in everyone's \
       Community Plugins list.",
   ),
   (
      "Bunlar eklentinin başına 4Cord tarafından yazılır, kodun içine // @ satırı yazman \
       gerekmez. Eklentinin yazarı onu gönderen Discord hesabıdır.",
      "4Cord writes these at the top of the plugin, so the code needs no // @ lines. The \
       plugin's author is the Discord account that sends it.",
   ),
   ("Eksik bilgi", "Missing info"),
   ("Ad", "Name"),
   ("Açıklama (tek cümle)", "Description (one sentence)"),
   ("Sürüm (1.2.3)", "Version (1.2.3)"),
   ("Etiketler (virgülle ayır, en fazla 5)", "Tags (comma separated, up to 5)"),
   ("İzinler", "Permissions"),
   (
      "Eklentinin kullandığı API'lerin izinlerini aç. Gereksiz izin incelemede reddedilir.",
      "Turn on the permissions of the APIs the plugin uses. Review turns down needless ones.",
   ),
   ("Kaydet ve Kodu Aç", "Save and Open Code"),
   ("Kaydet ve Gönder", "Save and Send"),
   ("Bilgiler", "Info"),
   ("{} · Eklenti bilgileri", "{} · Plugin info"),
   ("{} bilgileri kaydedildi", "{} info saved"),
   ("Eklentinin adını yaz", "Write the plugin's name"),
   ("Ad en fazla 40 karakter olabilir", "The name can be at most 40 characters"),
   ("Eklentinin ne yaptığını tek cümleyle yaz", "Say in one sentence what the plugin does"),
   ("Açıklama en fazla 200 karakter olabilir", "The description can be at most 200 characters"),
   ("Sürüm 1.2.3 biçiminde olmalı", "The version must look like 1.2.3"),
   ("Vazgeç", "Cancel"),
   ("Tamam", "OK"),
   ("Gönderilemedi", "Couldn't submit"),
   ("{} silinsin mi?", "Delete {}?"),
   (
      "Taslağın kodu bu bilgisayardan silinir ve geri alınamaz. Siteye gönderdiğin sürümler \
       etkilenmez.",
      "The draft's code is deleted from this computer and can't be brought back. Versions you \
       submitted to the site stay.",
   ),
   ("{} silindi", "{} deleted"),
   ("{} silinemedi: {}", "Couldn't delete {}: {}"),
   ("{}: {}", "{}: {}"),
   (
      "İncelemeye gönderildi. Sonucu taslağın kartında göreceksin",
      "Sent for review. You'll see the result on the draft's card",
   ),
   (
      "İncelemeyi bekleyen gönderin yeni kodla güncellendi",
      "Your submission waiting for review was updated with the new code",
   ),
   // General tab.
   ("Geliştirici", "Developer"),
   ("Başlangıç", "Startup"),
   ("Dil", "Language"),
   ("Projeyi Destekle", "Support the Project"),
   (
      "4Cord'u discord.gg/403 sunucusunda destekleyebilir, geri bildirim ve öneride \
       bulunabilirsin.",
      "Support 4Cord, share feedback and ideas on the discord.gg/403 server.",
   ),
   ("Sunucuya Katıl", "Join the Server"),
   ("Geliştirici Modu", "Developer Mode"),
   (
      "Manifestlerden herhangi bir Windows Discord sürümü yükleme gibi desteklenmeyen \
       seçenekleri açar. Bu mod açıkken destek verilmez.",
      "Unlocks unsupported options such as installing any Windows Discord build from \
       manifests. No support is given while it is on.",
   ),
   (
      "Çalışma Zamanı Konsolu ve Geliştirici Araçları",
      "Runtime Console and Developer Tools",
   ),
   (
      "QuickJS içinde JavaScript çalıştır ve canlı çalışma zamanı kayıtlarını görüntüle ({}).",
      "Run JavaScript in QuickJS and watch the live runtime logs ({}).",
   ),
   ("Geliştirici Araçlarını Aç", "Open Developer Tools"),
   (
      "Bu başlatmada eklentiler kapalı. Tekrar yüklemek için yeniden başlat.",
      "Plugins are off for this launch. Restart to load them again.",
   ),
   ("Normal Yeniden Başlat", "Restart Normally"),
   (
      "Discord'u bir seferlik tüm eklentiler kapalı başlat; çökme veya donmaya yol açan \
       eklentiyi bulmak için kullanılır. Eklenti seçimlerin korunur.",
      "Start Discord once with every plugin off, to find a plugin that crashes or freezes it. \
       Your plugin choices are kept.",
   ),
   ("Eklentisiz Yeniden Başlat", "Restart Without Plugins"),
   ("Güvenli Mod", "Safe Mode"),
   ("Oturum açıldığında 4Cord'u başlat", "Start 4Cord when you sign in"),
   (
      "Bilgisayarda oturum açtığında Discord'u 4Cord ile aç.",
      "Open Discord with 4Cord when you sign in to your computer.",
   ),
   ("Başlangıçta küçültülmüş aç", "Start minimized"),
   (
      "Windows oturum açılışında Discord'u sistem tepsisinde başlat.",
      "Start Discord in the system tray when you sign in to Windows.",
   ),
   ("Başlangıçta 4Cord'u otomatik güncelle", "Update 4Cord automatically at startup"),
   (
      "Başlatıcı Discord'u her açtığında en güncel 4Cord yükleyicisini indir.",
      "Download the newest 4Cord loader each time the launcher opens Discord.",
   ),
   ("Yama Sağlığı", "Patch Health"),
   (
      "Bu Discord sürümünde bazı özellikler bağlanamadı ve kapatıldı: {}. 4Cord'un geri kalanı \
       çalışıyor.",
      "Some features couldn't attach on this Discord version and were turned off: {}. The rest \
       of 4Cord works.",
   ),
   ("Arayüz Dili", "Interface Language"),
   (
      "4Cord ayarlarının dili. Henüz çevrilmemiş metinler Türkçe görünür.",
      "The language of 4Cord's settings. Texts not translated yet show in Turkish.",
   ),
   ("4Cord'un başlangıç ayarları kaydedilemedi: {}", "Couldn't save 4Cord's startup settings: {}"),
   // Updater tab.
   ("4Cord Güncellemeleri", "4Cord Updates"),
   ("4Cord Geliştirici Modu açılsın mı?", "Turn on 4Cord Developer Mode?"),
   ("Bu mod açıkken destek verilmez", "No support is given while this mode is on"),
   (
      "Geliştirici Modu, manifestlerden doğrulanmamış veya eski Discord sürümleri yüklemek gibi \
       desteklenmeyen araçları açar. Bu şekilde yüklenen sürümler 4Cord yamalarını bozabilir veya \
       Discord'u çökertebilir.\n\nAyrıca eklentiler klasörüne koyduğun, onaylanmamış eklenti \
       dosyaları da yüklenir; bunu yalnızca kendi eklentini denemek için kullan.\n\nGeliştirici \
       Modu açıkken destek verilmeyecektir.",
      "Developer Mode unlocks unsupported tools such as installing unverified or old Discord \
       builds from manifests. Builds installed this way can break 4Cord's patches or crash \
       Discord.\n\nUnapproved plugin files you put in the plugins folder load too; use this only \
       to try your own plugin.\n\nNo support is given while Developer Mode is on.",
   ),
   ("Geliştirici Modunu Aç", "Turn On Developer Mode"),
   ("Discord Manifest Sürümleri", "Discord Manifest Builds"),
   (
      "Canlı Discord manifestleri (canary, development, ptb, stable) ve 4Cord'un sabitlediği sürüm \
       alınıyor...",
      "Fetching the live Discord manifests (canary, development, ptb, stable) and the build 4Cord \
       pins...",
   ),
   ("Yükleniyor...", "Loading..."),
   (
      "Geliştirici Modu: Canlı manifestlerden herhangi bir Discord sürümünü seç (sürüm düşürme ve \
       kanal değiştirme dahil) veya özel kanal ve sürüm gir.",
      "Developer Mode: pick any Discord build from the live manifests (downgrades and channel \
       switches included) or enter a custom channel and version.",
   ),
   ("Çalışıyor...", "Working..."),
   ("Yükle", "Install"),
   ("Özel...", "Custom..."),
   ("Yenile", "Refresh"),
   ("Sürüm seç", "Choose a build"),
   ("Zaten bir Discord indirmesi devam ediyor.", "A Discord download is already running."),
   (
      "Kanal ve sürüm (ör. canary 2.0.100809 veya development 2.0.1)",
      "Channel and version (e.g. canary 2.0.100809 or development 2.0.1)",
   ),
   ("Denetleniyor...", "Checking..."),
   ("Tekrar Denetle", "Check Again"),
   ("İndir", "Download"),
   ("İptal", "Cancel"),
   ("Discord'u Yeniden Başlat", "Restart Discord"),
   ("Tekrar Dene", "Try Again"),
   (
      "Kaynak kodunu incele, hata bildir ve yeni sürümleri takip et.",
      "Browse the source code, report bugs and follow new releases.",
   ),
   ("GitHub'ı Aç", "Open GitHub"),
   ("Güncellemeler denetleniyor...", "Checking for updates..."),
   ("4Cord {} hazır. Uygulamak için yeniden başlat.", "4Cord {} is ready. Restart to apply it."),
   ("4Cord'u Yeniden Başlat", "Restart 4Cord"),
   (
      "4Cord {} yüklendi ancak yeniden başlatma yükleyemedi: {}.",
      "4Cord {} was downloaded but the restart couldn't install it: {}.",
   ),
   ("Güncellemeleri Uygula", "Apply Updates"),
   ("Eklenti güncellemeleri hazır: {}", "Plugin updates ready: {}"),
   ("Eklenti güncellemeleri hazır: {} · {}", "Plugin updates ready: {} · {}"),
   (" (uygulamak için yeniden başlat)", " (restart to apply)"),
   (" (güncellemek için yeniden başlat)", " (restart to update)"),
   (
      "Eklenti güncellemeleri hazır: {} · 4Cord {} mevcut{}",
      "Plugin updates ready: {} · 4Cord {} available{}",
   ),
   ("4Cord {} mevcut.", "4Cord {} is available."),
   (
      "4Cord {} mevcut — güncellemek için 4Cord'u yeniden başlat.",
      "4Cord {} is available — restart 4Cord to update.",
   ),
   ("Güncellemeleri Denetle", "Check for Updates"),
   ("4Cord {} güncel (derleme {}).", "4Cord {} is up to date (build {})."),
   ("{}. 4Cord {} (derleme {}).", "{}. 4Cord {} (build {})."),
   ("4Cord Ayarları", "4Cord Settings"),
   // Shared buttons and words.
   ("Aç", "Open"),
   ("Kapat", "Close"),
   ("Kaydet", "Save"),
   ("Düzenle", "Edit"),
   ("Sıfırla", "Reset"),
   ("Kaldır", "Remove"),
   ("Sonra", "Later"),
   ("Güncelle", "Update"),
   ("Yeniden Başlat", "Restart"),
   ("Yeniden Yükle", "Reload"),
   ("Hiçbiri", "None"),
   (" ve ", " and "),
   ("{} ve {} daha", "{} and {} more"),
   ("{} okunamadı: {}", "Couldn't read {}: {}"),
   ("{} yazılamadı: {}", "Couldn't write {}: {}"),
   ("Geliştirici: {}", "Developer: {}"),
   ("Bu mesajın gösterilecek bir yazarı yok", "This message has no author to show"),
   ("{} açıldı", "{} turned on"),
   ("{} açılamadı: {}", "Couldn't turn on {}: {}"),
   // Plugin page.
   ("Hakkında", "About"),
   ("Ayarlar", "Settings"),
   ("Ayarları değiştirmek için eklentiyi etkinleştir.", "Enable the plugin to change its settings."),
   ("v{} · Geliştirici: {}", "v{} · Developer: {}"),
   ("İzin gerekmiyor", "No permissions needed"),
   ("Erişim izinleri: {}", "Permissions: {}"),
   ("Kısmi masaüstü desteği", "Partial desktop support"),
   ("Bu platformda desteklenmiyor", "Not supported on this platform"),
   ("Bu Discord sürümünde çalışmıyor: {}", "Doesn't work on this Discord version: {}"),
   ("Hata: {}", "Error: {}"),
   ("ayarlanmadı", "not set"),
   ("ayarlı", "set"),
   ("{} kaynağı okunamadı", "Couldn't read {}'s source"),
   // Dialogs and the code editor.
   ("Eklenti ara...", "Search plugins..."),
   ("// Eklenti JavaScript kodu...", "// Plugin JavaScript code..."),
   ("Eklenti kodu kopyalandı", "Plugin code copied"),
   ("Kopyalama başarısız: {}", "Copying failed: {}"),
   ("Metin alanı okunamadı", "Couldn't read the text field"),
   ("{} kaydedildi ve yeniden yüklendi", "{} saved and reloaded"),
   ("Kaydedilemedi: {}", "Couldn't save: {}"),
   ("Kaydedilemedi, başlatılamadı: {}", "Couldn't save, it failed to start: {}"),
   ("Kaydetme başarısız: {}", "Saving failed: {}"),
   ("Kayıt alınıyor...", "Recording..."),
   ("Kaydı Durdur", "Stop Recording"),
   ("Tuşu Düzenle", "Edit Keybind"),
   (
      "Bu Discord sürümünde yerel metin alanı çözümlenemedi.",
      "Couldn't resolve the native text area on this Discord version.",
   ),
   (
      "Bu Discord sürümünde yerel metin girişi çözümlenemedi.",
      "Couldn't resolve the native text input on this Discord version.",
   ),
   ("Önizle", "Preview"),
   ("Kodu Kopyala", "Copy Code"),
   ("Kaydet ve Yenile", "Save and Reload"),
   ("Eklentiyi Düzenle · {}", "Edit Plugin · {}"),
   ("Temizlemek için boş bırakın", "Leave empty to clear"),
   // Themes tab.
   ("{} teması açıldı", "Theme {} turned on"),
   ("{} teması kapatıldı", "Theme {} turned off"),
   ("{} teması kapalı", "Theme {} is off"),
   (
      "{} silindi ancak ayarları şimdilik themes.json içinde kaldı: {}",
      "{} was deleted, but its settings stay in themes.json for now: {}",
   ),
   ("İçe aktarılamadı: {}", "Couldn't import: {}"),
   ("{} güncellendi", "{} updated"),
   ("{} içe aktarıldı", "{} imported"),
   ("Tema bağlantısı (https://.../isim.theme.css)", "Theme link (https://.../name.theme.css)"),
   ("Tema bağlantıları https:// ile başlamalıdır", "Theme links must start with https://"),
   (
      "Dosya temalar klasöründen silinir. Geri getirmek için yeniden içe aktar.",
      "The file is deleted from the themes folder. Import it again to bring it back.",
   ),
   (
      "Tema ayarları, Discord'un bu derlemede bulunmayan diyaloglarını ister",
      "Theme settings need Discord dialogs this build doesn't have",
   ),
   (
      "Değişiklikler hemen görünür ve bu temayla kaydedilir.",
      "Changes show right away and are saved with this theme.",
   ),
   (
      "Bir .theme.css dosyası veya bağlantısı içe aktar ya da temalar klasörüne koy.",
      "Import a .theme.css file or link, or put one in the themes folder.",
   ),
   (
      "Aynı anda tek tema görünür. Kapatmak Discord'un kendi renklerini geri getirir.",
      "One theme shows at a time. Turning it off brings back Discord's own colors.",
   ),
   ("+ Dosya", "+ File"),
   (
      "Bu Discord sürümü temaları desteklemiyor; temalar yönetilebilir ancak görünmez.",
      "This Discord version doesn't support themes; they can be managed but won't show.",
   ),
   ("Tema gölgelendiricisi çizmiyor", "The theme shader isn't drawing"),
   (
      "shader-background kapalı ve bu temanın arka plan gölgelendiricisini o çiziyor.",
      "shader-background is off, and it is what draws this theme's background shader.",
   ),
   (
      "shader-background'ın yerel koduna izin verilmedi ve bu temanın arka plan \
       gölgelendiricisini o çiziyor.",
      "shader-background wasn't allowed to run its native code, and it is what draws this \
       theme's background shader.",
   ),
   ("shader-background başlatılamadı: {}", "shader-background failed to start: {}"),
   ("Arka plan gölgelendiricisi çizmeyi durdurdu. {}", "The background shader stopped drawing. {}"),
   (
      "{} Çizene kadar tema yüzeylerini opak gösterir.",
      "{} Theme surfaces show opaque until it draws.",
   ),
   ("Yerel Koda İzin Ver", "Allow Native Code"),
   ("Öğe kuralları kapalı", "Element rules are off"),
   (
      "öğe kuralları, Apple silikonunda macOS veya x86-64 Linux ya da Windows ister",
      "element rules need macOS on Apple silicon, or x86-64 Linux or Windows",
   ),
   ("{}. Temanın renkleri yine de uygulanır.", "{}. The theme's colors still apply."),
   // Backup / Restore tab.
   ("Dosyaya Aktar", "Export to File"),
   (
      "4Cord ayarlarını, açık/kapalı eklenti listesini, eklenti ayarlarını, tema seçimini ve \
       özel temaları tek bir JSON dosyasına kaydeder.",
      "Saves 4Cord's settings, which plugins are on, plugin settings, the theme choice and \
       custom themes to one JSON file.",
   ),
   ("Yedekle", "Back Up"),
   ("Dosyadan İçe Aktar", "Import from File"),
   (
      "Daha önce aldığın bir 4Cord yedek dosyasını geri yükler. Önce dosya doğrulanır; bozuksa \
       mevcut ayarlarına dokunulmaz. Mevcut ayarların geri yüklemeden önce otomatik olarak \
       yedeklenir.",
      "Restores a 4Cord backup file you saved before. The file is checked first; if it is broken \
       your current settings are left alone. Your current settings are backed up \
       automatically before the restore.",
   ),
   ("İçe Aktar", "Import"),
   ("Geri Yükle", "Restore"),
   // Cloud backup.
   ("Gelişmiş", "Advanced"),
   ("Bulut Yedekleme", "Cloud Backup"),
   (
      "Ayarlarını Discord hesabına bağlı olarak 4Cord sitesinde sakla, başka bir bilgisayarda ya \
       da yeniden kurulumdan sonra geri yükle. Bağlanırken Discord'un kendi izin penceresi \
       açılır; yalnızca kimliğin okunur, Discord oturum anahtarın siteye gitmez.",
      "Keep your settings on the 4Cord site, tied to your Discord account, and restore them on \
       another computer or after a reinstall. Linking opens Discord's own permission window; \
       only your identity is read, and your Discord session key never goes to the site.",
   ),
   ("Bağlan", "Connect"),
   ("Bağlı: {}", "Connected: {}"),
   ("Şimdi Yedekle", "Back Up Now"),
   (
      "Ayarlarını, açık/kapalı eklenti listesini, eklenti ayarlarını, tema seçimini ve özel \
       temaları buluta yükler. Silinen/düzenlenen mesaj günlüğü hiçbir zaman yüklenmez.",
      "Uploads your settings, which plugins are on, plugin settings, the theme choice and custom \
       themes to the cloud. The deleted/edited message log is never uploaded.",
   ),
   ("Buluttan Geri Yükle", "Restore from Cloud"),
   (
      "Buluttaki yedeği bu bilgisayara uygular. Önce sorulur; mevcut ayarların geri yüklemeden \
       önce bilgisayarında saklanır. Geçerli olması için Discord'u yeniden başlatman gerekir.",
      "Applies the cloud backup to this computer. You are asked first; your current settings \
       are kept on your computer before the restore. You need to restart Discord for it to \
       take effect.",
   ),
   ("Otomatik yedekle", "Back up automatically"),
   (
      "Ayarların değiştikten kısa süre sonra buluta yüklenir. Bu bilgisayarın ayarları \
       buluttaki yedeğin yerine geçer.",
      "Your settings are uploaded a short while after they change. This computer's settings \
       replace the backup in the cloud.",
   ),
   ("Eklenti verilerini dahil et", "Include plugin data"),
   (
      "Eklentilerin kendi depoladığı verileri de yedeğe katar. Varsayılan olarak kapalıdır; \
       mesaj günlüğü açık olsa da yüklenmez.",
      "Also adds the data plugins store themselves to the backup. Off by default; the message \
       log is never uploaded, even when this is on.",
   ),
   ("Buluttaki Yedeği Sil", "Delete Cloud Backup"),
   (
      "Buluttaki yedeği siler. Bağlantın ve bilgisayarındaki ayarlar kalır.",
      "Deletes the backup in the cloud. Your link and the settings on this computer stay.",
   ),
   ("Yedeği Sil", "Delete Backup"),
   ("Bağlantıyı Kes", "Disconnect"),
   (
      "Bu bilgisayarın Bulut Yedekleme bağlantısını kaldırır. İstersen buluttaki tüm verilerin \
       de silinir.",
      "Removes this computer's Cloud Backup link. If you want, everything in the cloud is \
       deleted too.",
   ),
   ("Bağlantı bilgisi kaydedilemedi: {}", "Couldn't save the link: {}"),
   ("Bulut durumu okunuyor…", "Reading the cloud's state…"),
   ("Bulutta henüz yedek yok.", "There is no backup in the cloud yet."),
   ("Son yedek: {} ({})", "Last backup: {} ({})"),
   ("Bağlanılıyor…", "Connecting…"),
   ("Yedekleniyor…", "Backing up…"),
   ("Geri yükleniyor…", "Restoring…"),
   ("Siliniyor…", "Deleting…"),
   ("Bağlantı kesiliyor…", "Disconnecting…"),
   (
      "Başka bir bulut işlemi sürüyor, bitmesini bekle.",
      "Another cloud operation is running, wait for it to finish.",
   ),
   ("Önce Bulut Yedekleme'ye bağlan.", "Connect to Cloud Backup first."),
   ("Bulut bağlantısı bulunamadı.", "No cloud link found."),
   ("Bulut Yedekleme'ye bağlandı: {}", "Connected to Cloud Backup: {}"),
   (
      "Site bulut bağlantısını açamadı, daha sonra tekrar dene.",
      "The site couldn't start the cloud link, try again later.",
   ),
   ("Bağlanma iptal edildi.", "Linking was canceled."),
   (
      "Discord'da izin verilmedi, bağlanma iptal edildi.",
      "Permission wasn't given in Discord, linking was canceled.",
   ),
   (
      "Discord'un yetkilendirme penceresi açılamadı: {}",
      "Couldn't open Discord's authorize window: {}",
   ),
   (
      "Discord beklenmeyen bir cevap verdi, bağlanma iptal edildi.",
      "Discord gave an unexpected answer, linking was canceled.",
   ),
   (
      "Bağlanan Discord hesabı, önündeki hesapla uyuşmuyor.",
      "The linked Discord account doesn't match the account in front.",
   ),
   ("Ayarların buluta yedeklendi.", "Your settings were backed up to the cloud."),
   (
      "Yedek 4 MB sınırını aşıyor. Eklenti verilerini dahil etmeyi kapat ya da temaları azalt.",
      "The backup is over the 4 MB limit. Turn off including plugin data or reduce your themes.",
   ),
   ("Buluttan geri yüklensin mi?", "Restore from the cloud?"),
   ("Bulutta geri yüklenecek bir yedek yok.", "There is no backup in the cloud to restore."),
   (
      "Bulutta {} tarihli bir yedek var. Geri yüklenirse bu bilgisayarın eklenti, tema ve ayar \
       seçimlerinin yerine geçer. Önceki ayarların bilgisayarında ayrıca saklanır.",
      "There is a backup in the cloud from {}. If restored, it replaces this computer's plugin, \
       theme and setting choices. Your previous settings are kept on your computer.",
   ),
   (
      "Buluttan inen yedek bozuk, geri yükleme iptal edildi.",
      "The backup downloaded from the cloud is broken, so the restore was canceled.",
   ),
   ("Buluttaki yedek silinsin mi?", "Delete the cloud backup?"),
   (
      "Buluttaki yedek silinir. Bu işlem geri alınamaz; bilgisayarındaki ayarlara dokunulmaz.",
      "The backup in the cloud is deleted. This can't be undone; the settings on your computer \
       are left alone.",
   ),
   ("Buluttaki yedek silindi.", "The cloud backup was deleted."),
   ("Bağlantı kesilsin mi?", "Disconnect?"),
   (
      "Bağlantıyı Kes ve Verilerimi Sil: bağlantı kesilir, bu hesaba bağlı tüm cihazlar çıkarılır \
       ve buluttaki yedek dahil her kayıt silinir; geri alınamaz. Yalnızca Bu Bilgisayarda Kes: \
       bağlantı yalnızca bu bilgisayardan kalkar, bulut verisi yerinde kalır.",
      "Disconnect and Delete My Data: the link is cut, every device linked to this account is \
       removed and everything is deleted, the cloud backup included; this can't be undone. Only \
       on This Computer: the link is removed from this computer only and the cloud data stays.",
   ),
   ("Bağlantıyı Kes ve Verilerimi Sil", "Disconnect and Delete My Data"),
   ("Yalnızca Bu Bilgisayarda Kes", "Disconnect Only on This Computer"),
   (
      "Bağlantı kesildi ve buluttaki verilerin silindi.",
      "Disconnected, and your data in the cloud was deleted.",
   ),
   ("Bağlantı bu bilgisayardan kaldırıldı.", "The link was removed from this computer."),
   (
      "Bulutta {} tarihli bir yedek var. Otomatik yedekleme açılırsa bu bilgisayarın ayarları \
       onun yerine geçer. İstersen önce Buluttan Geri Yükle ile o yedeği al.",
      "There is a backup in the cloud from {}. If automatic backup is turned on, this computer's \
       settings replace it. If you like, restore that backup first with Restore from Cloud.",
   ),
   ("Buluttaki yedeğin üzerine yazılsın mı?", "Overwrite the backup in the cloud?"),
   ("Üzerine Yaz", "Overwrite"),
   (
      "Eklenti verileri bir sonraki yedeğe girer. Mesaj günlüğü hiçbir zaman yüklenmez.",
      "Plugin data goes into the next backup. The message log is never uploaded.",
   ),
   ("4Cord henüz hazır değil, biraz sonra tekrar dene.", "4Cord isn't ready yet, try again in a moment."),
   ("Yedek kaydedildi: {}", "Backup saved: {}"),
   ("Yedek kaydedilemedi: {}", "Couldn't save the backup: {}"),
   ("Dosya çok büyük, bir 4Cord yedeği olamaz.", "The file is too big to be a 4Cord backup."),
   ("Dosya okunamadı: {}", "Couldn't read the file: {}"),
   (
      "{} dosya geri yüklendi. Değişikliklerin geçerli olması için Discord'u yeniden başlat. \
       Önceki ayarların şuraya yedeklendi: {}",
      "{} files restored. Restart Discord for the changes to take effect. Your previous \
       settings were backed up to: {}",
   ),
   ("Yedeklenecek 4Cord ayarı bulunamadı.", "No 4Cord settings found to back up."),
   ("Yedek oluşturulamadı: {}", "Couldn't create the backup: {}"),
   (
      "Bu dosya geçerli bir JSON değil, 4Cord yedeği olarak okunamadı.",
      "This file isn't valid JSON, so it couldn't be read as a 4Cord backup.",
   ),
   ("Bu dosya bir 4Cord yedeği değil.", "This file isn't a 4Cord backup."),
   (
      "Bu yedek desteklenmeyen bir sürümde ({}); bu 4Cord yalnızca sürüm {} yedeklerini geri \
       yükleyebilir.",
      "This backup is in an unsupported version ({}); this 4Cord can only restore version {} \
       backups.",
   ),
   ("Yedeğin sürüm bilgisi eksik ya da bozuk.", "The backup's version is missing or broken."),
   ("Yedekte dosya listesi yok.", "The backup has no file list."),
   ("Yedek boş.", "The backup is empty."),
   ("Yedek çok fazla dosya içeriyor.", "The backup holds too many files."),
   ("Yedekte geçersiz bir dosya adı var: {}", "The backup has an invalid file name: {}"),
   ("Yedekteki {} dosyasının içeriği metin değil.", "The backup's {} file isn't text."),
   ("Yedekteki {} dosyası çok büyük.", "The backup's {} file is too big."),
   ("Yedekteki {} dosyası bozuk.", "The backup's {} file is broken."),
   (
      "Mevcut ayarlar yedeklenemedi, geri yükleme iptal edildi: {}",
      "Couldn't back up the current settings, so the restore was canceled: {}",
   ),
   // Page header chips.
   ("Bu Discord sürümünde {} yama devre dışı", "{} patches off on this Discord version"),
   ("Güvenli mod: eklentiler kapalı", "Safe mode: plugins off"),
   ("Uygulamak için yeniden başlat", "Restart to apply"),
   ("Güncelleme mevcut", "Update available"),
   // Discord's own update.
   ("Discord {} kurulu.", "Discord {} is installed."),
   (
      "Discord {} kurulu ve 4Cord {} bu sürümle test edilmiştir.",
      "Discord {} is installed, and 4Cord {} is tested with this build.",
   ),
   (" 4Cord bunun üzerinde {} yükleyicisini çalıştırıyor.", " 4Cord runs its {} loader on it."),
   (
      "Discord {} kurulu. 4Cord {}, {} ile test edilmiştir; bu nedenle bazı özellikler kapalı \
       olabilir.{}",
      "Discord {} is installed. 4Cord {} is tested with {}, so some features may be off.{}",
   ),
   ("4Cord {}, Discord {} ile test edilmiştir.", "4Cord {} is tested with Discord {}."),
   ("Kullanıcı Ayarları -> 4Cord Ayarları -> Güncelleyici", "User Settings -> 4Cord Settings -> Updater"),
   ("4Cord {} için Discord güncellemesi", "Discord update for 4Cord {}"),
   (
      "Discord {} indirilmeye hazır ({} MB). 4Cord bu sürümle test edilmiştir; sonraki yeniden \
       başlatmada kurulur.",
      "Discord {} is ready to download ({} MB). 4Cord is tested with this build; it installs \
       on the next restart.",
   ),
   ("Discord {} indiriliyor", "Downloading Discord {}"),
   ("İlerlemeyi {} bölümünden görebilirsin.", "You can follow the progress in {}."),
   ("{} {} bölümünden indirebilirsin.", "{} You can download it from {}."),
   ("{} hazır", "{} is ready"),
   (
      "4Cord güncellemesiyle birlikte kurmak için Discord'u yeniden başlat. Sonra seçilirse her \
       ikisi de bir sonraki açılışta kurulur.",
      "Restart Discord to install it together with the 4Cord update. With Later, both install \
       on the next launch.",
   ),
   (
      "Kurulum için Discord'u yeniden başlat. Sonra seçilirse bir sonraki açılışta kurulur.",
      "Restart Discord to install it. With Later, it installs on the next launch.",
   ),
   (
      "Kurmak için {} bölümünden Discord'u yeniden başlat.",
      "Restart Discord from {} to install it.",
   ),
   ("Discord güncellemesi başarısız", "Discord update failed"),
   ("Seçili bir manifest derlemesi yok.", "No manifest build is selected."),
   (
      "{}, Discord'un sunucularında mevcut değil (HTTP {})",
      "{} isn't available on Discord's servers (HTTP {})",
   ),
   ("Discord, {} için paket boyutu bildirmedi", "Discord didn't report a package size for {}"),
   (
      "Discord geçersiz bir paket boyutu bildirdi ({} bayt)",
      "Discord reported an invalid package size ({} bytes)",
   ),
   ("Discord yeniden başlatılamadı: {}", "Couldn't restart Discord: {}"),
   (
      "Discord'un kendi güncelleyicisi bu kurulumun derlemelerini seçiyor",
      "Discord's own updater picks this install's builds",
   ),
   ("LOCALAPPDATA tanımsız", "LOCALAPPDATA isn't set"),
   ("iptal edildi", "canceled"),
   (
      "Discord'un sunucusu {} konumunda {} bayt gönderdi",
      "At offset {}, Discord's server sent {} bytes",
   ),
   (
      "Discord paketi beklenen SHA-256 özetiyle eşleşmiyor",
      "The Discord package doesn't match the expected SHA-256",
   ),
   ("Discord paketi açılamadı: {}", "Couldn't unpack the Discord package: {}"),
   (
      "4Cord'un desteklediği Discord sürümü kontrol ediliyor...",
      "Checking the Discord build 4Cord supports...",
   ),
   ("Discord {} güncel.", "Discord {} is up to date."),
   (
      "{} 4Cord, yalnızca `curl -fsSL https://assets.fourcord.tools/plugins/install-discord.sh | \
       sh` ile kurulan Discord'u günceller. AppImage yerinde güncellenemez.",
      "{} 4Cord only updates a Discord installed with `curl -fsSL \
       https://assets.fourcord.tools/plugins/install-discord.sh | sh`. An AppImage can't be \
       updated in place.",
   ),
   (
      "{} Bu kurulumun sürümlerini Discord'un kendi güncelleyicisi seçer; bu yüzden 4Cord test \
       ettiği sürümde tutamaz.",
      "{} Discord's own updater picks this install's builds, so 4Cord can't keep it on the \
       build it tested.",
   ),
   ("{} Discord {} indirmeye hazır ({} MB).", "{} Discord {} is ready to download ({} MB)."),
   ("{} indiriliyor: {} / {} MB ({} MB/sn)", "Downloading {}: {} / {} MB ({} MB/s)"),
   ("Doğrulandı. {} paketi açılıyor...", "Verified. Unpacking {}..."),
   (
      "{} indirildi. Kurmak için Discord'u yeniden başlat.",
      "{} downloaded. Restart Discord to install it.",
   ),
   ("Discord güncellemesi başarısız: {}", "Discord update failed: {}"),
   // Discord build notices.
   (
      "Çalışan sürüm {}, 4Cord {} ile test edildi. {}",
      "The running build is {}, 4Cord is tested with {}. {}",
   ),
   ("Discord, 4Cord'un desteklediğinden daha eski", "Discord is older than 4Cord supports"),
   ("Güncellemek için Discord {} sürümünü kurun.", "Install Discord {} to update."),
   ("Discord'u güncelleyin.", "Update Discord."),
   ("Discord, 4Cord'un desteklediğinden daha yeni", "Discord is newer than 4Cord supports"),
   (
      "Bu derlemede bazı özellikler çalışmayabilir. Test edilen sürüme dönmek için Discord {} \
       sürümünü kurun.",
      "Some features may not work on this build. Install Discord {} to go back to the tested \
       build.",
   ),
   ("Bu derlemede bazı özellikler çalışmayabilir.", "Some features may not work on this build."),
   ("Discord, 4Cord'un desteklediği bir derleme değil", "Discord isn't a build 4Cord supports"),
   ("Bazı özellikler çalışmayabilir.", "Some features may not work."),
   ("{} Kur", "Install {}"),
   ("Bir daha gösterme", "Don't show again"),
   ("Discord Phoenix güncellemesi var", "Discord Phoenix update available"),
   ("Bu Phoenix sürümü henüz desteklenmiyor", "This Phoenix build isn't supported yet"),
   (
      "Discord v{} sürümüne güncellendi ve {} 4Cord yaması çalışmıyor. Bu özellikler kapalı \
       kalacak; 4Cord güncellemesini bekleyin.",
      "Discord updated to v{} and {} 4Cord patches don't work. Those features stay off; wait \
       for a 4Cord update.",
   ),
   // Startup and update notices.
   ("Eklentisiz yeniden başladınız.", "You restarted without plugins."),
   ("Discord art arda iki kez çöktü veya kilitlendi.", "Discord crashed or froze twice in a row."),
   ("4Cord güvenli mod", "4Cord safe mode"),
   (
      "{} Eklentiler bu başlangıç için kapalı. Tekrar yüklemek için Discord'u yeniden başlatın.",
      "{} Plugins are off for this launch. Restart Discord to load them again.",
   ),
   (
      "Kullanıcı Ayarları -> 4Cord'u açın, ya da DevTools için {} tuşuna basın",
      "Open User Settings -> 4Cord, or press {} for DevTools",
   ),
   ("4Cord hazır", "4Cord is ready"),
   ("4Cord {} uygulanamadı: {}", "Couldn't apply 4Cord {}: {}"),
   ("uygulamak için yeniden başlat", "restart to apply"),
   ("4Cord Ayarları'nda uygula", "apply in 4Cord Settings"),
   ("güncellemek için yeniden başlat", "restart to update"),
   ("eklentiler: {}", "plugins: {}"),
   ("Ayarlar -> 4Cord'u açın", "Open Settings -> 4Cord"),
   ("4Cord güncellemesi mevcut", "4Cord update available"),
   ("Yeniden yüklendi: {}", "Reloaded: {}"),
   ("Eklentiler güncellendi", "Plugins updated"),
   ("Yükleyici güncellemesi başarısız: {}", "Loader update failed: {}"),
   ("4Cord yeniden başlatılıyor...", "Restarting 4Cord..."),
   ("4Cord yeniden başlatılamadı: {}", "Couldn't restart 4Cord: {}"),
   (
      "4Cord {} sürümüne güncellendi. Uygulamak için 4Cord'u yeniden başlatın.",
      "4Cord updated to {}. Restart 4Cord to apply it.",
   ),
   ("4Cord {} indiriliyor...", "Downloading 4Cord {}..."),
   ("Eklenti güncellemeleri hazırlanıyor...", "Preparing plugin updates..."),
   // Onboarding.
   ("4Cord'a Hoş Geldin", "Welcome to 4Cord"),
   (
      "4Cord Discord içinde çalışıyor. Nasıl başlayacağını seçebilirsin; bunu istediğin zaman \
       Kullanıcı Ayarları -> 4Cord Ayarları -> Genel bölümünden değiştirebilirsin.",
      "4Cord is running inside Discord. Choose how it starts; you can change this anytime in \
       User Settings -> 4Cord Settings -> General.",
   ),
   (
      "Başlatıcı Discord'u her açtığında en güncel 4Cord sürümünü indir.",
      "Download the newest 4Cord each time the launcher opens Discord.",
   ),
   ("Kaydet ve Devam Et", "Save and Continue"),
   // Community plugins and what they may reach.
   ("İzin Ver", "Allow"),
   (
      "index.json şeması {} bu 4Cord sürümünde okunmuyor, 4Cord'u güncelle",
      "This 4Cord can't read index.json schema {}, update 4Cord",
   ),
   (
      "{} artık onaylı topluluk eklentileri arasında değil, kaldırıldı",
      "{} is no longer an approved community plugin and was removed",
   ),
   ("{} güncellemesine izin verilsin mi?", "Allow the {} update?"),
   ("{} güncellemesi ayrıca şunlara erişmek istiyor:", "The {} update also wants to reach:"),
   ("{} açılsın mı?", "Turn on {}?"),
   ("{} eklentisi şunlara erişmek istiyor:", "{} wants to reach:"),
   (
      "{} ({}) bir topluluk eklentisidir; 4Cord ekibi inceleyip onayladı.\n\n{}\n{}",
      "{} ({}) is a community plugin; the 4Cord team reviewed and approved it.\n\n{}\n{}",
   ),
   ("Discord olaylarını ve mesaj önbelleğini okuma", "Read Discord events and the message cache"),
   ("Discord olaylarını değiştirme veya engelleme", "Change or block Discord events"),
   (
      "Discord'un gönderdiklerini (durum, ses) değiştirme",
      "Change what Discord sends (status, voice)",
   ),
   ("Senin adına Discord API'sinden okuma", "Read from the Discord API as you"),
   ("Senin adına Discord'da değişiklik yapma", "Make changes on Discord as you"),
   ("İnternetteki herhangi bir siteye bağlanma", "Connect to any site on the internet"),
   ("Mesaj ve yazı kutusu metnini okuma/değiştirme", "Read and change message and text box text"),
   ("Tam erişim", "Full access"),
   ("Kendi yerel kodunu çalıştırma", "Run its own native code"),
   // Plugin updates.
   ("İzin Ver ve Güncelle", "Allow and Update"),
   ("Şimdi Değil", "Not Now"),
   (
      "{} güncellemesi ayrıca şunları istiyor: {}. Yalnızca {} eklentisine güveniyorsanız izin \
       verin, aksi halde elinizdeki sürüm çalışmaya devam eder.",
      "The {} update also wants: {}. Allow it only if you trust {}; otherwise the version you \
       have keeps running.",
   ),
   ("Güncellemeler kontrol ediliyor...", "Checking for updates..."),
   ("Güncelleme kontrolü zaten sürüyor...", "An update check is already running..."),
   ("Güncelleme zaten sürüyor...", "An update is already running..."),
   ("4Cord güncel", "4Cord is up to date"),
   ("4Cord {} güncel.", "4Cord {} is up to date."),
   ("Eklentiler güncel", "Plugins are up to date"),
   ("{}. Eklentiler güncel.", "{}. Plugins are up to date."),
   ("Güncelleme kontrolü başarısız: {}", "Update check failed: {}"),
   ("4Cord {} mevcut, {}.", "4Cord {} is available, {}."),
   ("güncellemek için 4Cord'u yeniden başlat", "restart 4Cord to update"),
   ("{} eklenti güncelleniyor...", "Updating {} plugins..."),
   ("Eklenti güncellemesi başarısız: {}", "Plugin update failed: {}"),
   ("Mevcut {} korundu, Güncelle tekrar sorar", "Kept the current {}, Update asks again"),
   ("Discord yeniden başlatılsın mı?", "Restart Discord?"),
   (
      "{} üzerindeki değişiklikleriniz Discord yeniden başladığında uygulanır.",
      "Your changes to {} apply when Discord restarts.",
   ),
   ("Şimdi Yeniden Başlat", "Restart Now"),
   ("Daha Sonra", "Later"),
   // Drafts and the debug report.
   ("4Cord henüz başlamadı", "4Cord hasn't started yet"),
   (
      "Kimlik yalnızca küçük harf, rakam ve tire içerebilir (en fazla 48)",
      "The id can only have lowercase letters, digits and dashes (48 at most)",
   ),
   (
      "\"{}\" 4Cord'un kendi eklentisinin adı, başka bir ad seç",
      "\"{}\" is the name of one of 4Cord's own plugins, pick another name",
   ),
   ("\"{}\" adında bir taslağın zaten var", "You already have a draft named \"{}\""),
   ("Site beklenmeyen bir cevap verdi (HTTP {})", "The site gave an unexpected answer (HTTP {})"),
   ("Kendi Temanı Oluştur", "Make Your Own Theme"),
   ("Hızlı CSS", "Quick CSS"),
   ("Tema oluşturulamadı: {}", "Couldn't make the theme: {}"),
   ("Hızlı CSS kaydedildi", "Quick CSS saved"),
   ("Hızlı CSS'i Düzenle", "Edit Quick CSS"),
   (
      "Bulut yedekleme şu an sitede yayında değil (HTTP 404). Daha sonra tekrar deneyin.",
      "Cloud backup isn't live on the site right now (HTTP 404). Try again later.",
   ),
   ("\"{}\" bir taslak değil", "\"{}\" isn't a draft"),
   ("Taslağın kodu okunamadı, önce açıp kaydet", "Couldn't read the draft's code, open and save it first"),
   (
      "Discord hesabın okunamadı, Discord'a giriş yaptığından emin ol",
      "Couldn't read your Discord account, make sure you're signed in to Discord",
   ),
   ("Siteye ulaşılamadı: {}", "Couldn't reach the site: {}"),
   ("Hata ayıklama raporu gönderildi", "Debug report sent"),
   ("Hata ayıklama raporu gönderilemedi", "Couldn't send the debug report"),
   // The tray, file pickers and other host texts (`phoenix_ui_desktop`).
   ("4Cord — Geliştirici Araçları için Tıkla", "4Cord — Click for Developer Tools"),
   ("Tüm Eklentileri Yenile", "Reload All Plugins"),
   ("Geliştirici URL'sini Kopyala", "Copy Developer URL"),
   ("Eklentiler Klasörünü Aç", "Open Plugins Folder"),
   ("Kopyalandı:", "Copied:"),
   ("4Cord başlatıcısı kurulu değil", "The 4Cord launcher isn't installed"),
   ("4Cord Eklentisi Yükle (.js, .wasm)", "Install a 4Cord Plugin (.js, .wasm)"),
   ("4Cord Eklentileri", "4Cord Plugins"),
   ("4Cord Teması İçe Aktar (.css, .json)", "Import a 4Cord Theme (.css, .json)"),
   ("4Cord Yedeği (.json)", "4Cord Backup (.json)"),
   ("4Cord Yedeği", "4Cord Backup"),
   ("Komut İçin Dosya Seç", "Choose a File for the Command"),
   ("Tüm Dosyalar", "All Files"),
   // Official plugins.
   (
      "{} artık 4Cord'un resmi eklentileri arasında değil, kaldırıldı",
      "{} is no longer an official 4Cord plugin, removed",
   ),
   (
      "Silinen ve düzenlenen mesajları geçici olarak kaydeder.",
      "Temporarily logs deleted and edited messages.",
   ),
   (
      "Arkadaşlıktan çıkarıldığında, sunucudan atıldığında veya gruptan çıkarıldığında bildirir.",
      "Notifies you when a friend, group chat, or server removes you.",
   ),
   (
      "Kullanıcıların hangi platformdan (masaüstü, mobil, web...) bağlı olduğunu gösterir.",
      "Shows which platform (desktop, mobile, web...) users are connected from.",
   ),
   (
      "Profil açılır penceresindeki rol listesini her zaman tamamen açık tutar.",
      "Always keeps the role list in profile popouts fully expanded.",
   ),
   (
      "Mesajın karakter sayısını sınırla karşılaştırır: gönderirken sınırı aşan mesajı uyarıyla durdurur, /charcount ile metni önceden sayar.",
      "Compares a message's character count against the limit: blocks over-limit messages on send with a notice, and /charcount counts a text in advance.",
   ),
   (
      "Metin dosyası eklerinin mesaj menüsüne, dosyanın içeriğini panoya kopyalayan bir satır ekler.",
      "Adds a message-menu row to text file attachments that copies the file's contents to the clipboard.",
   ),
   (
      "Birebir aramada 3 dakika sonra otomatik atılmayı ve AFK sesli kanalına taşınmayı kapatır.",
      "Disables automatically getting kicked from a DM voice call after 3 minutes and being moved to an AFK voice channel.",
   ),
   (
      "Görselleri sohbette daha yüksek çözünürlükte yükler; isteğe bağlı olarak orijinal dosyayı getirir.",
      "Loads images in chat at a higher resolution, optionally fetching the original file.",
   ),
   (
      "Mikrofon ve sağır butonunun yanına oyun etkinliğini açıp kapatan bir buton ekler. /spotifyactivity ile Spotify etkinliği de değiştirilir.",
      "Adds a button next to the mic and deafen buttons to toggle game activity. Use /spotifyactivity to toggle Spotify activity.",
   ),
];

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_table_has_one_entry_per_text_and_keeps_the_slots() {
      let mut seen = std::collections::HashSet::new();
      for (turkish, english) in ENGLISH_PAIRS {
         assert!(seen.insert(turkish), "{turkish:?} is listed twice");
         assert_eq!(
            turkish.matches("{}").count(),
            english.matches("{}").count(),
            "{turkish:?} and {english:?} have different slots"
         );
         assert!(!english.is_empty());
      }
   }

   #[test]
   fn templates_fill_in_order_and_unknown_texts_stay() {
      assert_eq!(fill("v{} · {} / {}", &[&1, &"a", &3]), "v1 · a / 3");
      assert_eq!(fill("{} ve {}", &[&"x"]), "x ve {}");
      assert_eq!(ENGLISH.get("Genel"), Some(&"General"));
      assert_eq!(Language::parse("en"), Some(Language::English));
      assert_eq!(Language::parse("xx"), None);
   }

   #[test]
   fn locales_pick_turkish_or_english() {
      for turkish in ["tr", "tr-TR", "TR_tr"] {
         assert_eq!(Language::from_locale(turkish), Language::Turkish);
      }
      for english in ["en-US", "de", "", "pt-BR"] {
         assert_eq!(Language::from_locale(english), Language::English);
      }
   }
}
