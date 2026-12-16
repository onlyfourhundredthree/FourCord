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
   ("Eklentiler", "Plugins"),
   ("Temalar", "Themes"),
   ("Güncelleyici", "Updater"),
   ("Yedekle / Geri Yükle", "Backup / Restore"),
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
   ("Taslaklarım", "My Drafts"),
   (
      "Kendi eklentini yazmak için + Yeni Eklenti Oluştur'a bas.",
      "Press + Create New Plugin to write your own plugin.",
   ),
   ("Geliştirici Eklentileri", "Developer Plugins"),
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
   ("Gönder", "Submit"),
   ("Sil", "Delete"),
   ("+ Yeni Eklenti Oluştur", "+ Create New Plugin"),
   ("Topluluk Listesini Yenile", "Refresh Community List"),
   ("Klasörü Aç", "Open Folder"),
   ("Tümünü Aç", "Enable All"),
   ("Tümünü Kapat", "Disable All"),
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
      "{} 4Cord ekibine incelemeye gönderilecek. Kodu ve Discord kullanıcı adın gönderiye \
       eklenir. Onaylanırsa eklentin herkesin Topluluk Eklentileri listesinde görünür.",
      "{} will be sent to the 4Cord team for review, with its code and your Discord username. \
       If it is approved, your plugin shows in everyone's Community Plugins list.",
   ),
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
   ("Yetkili Kilidini Aç (Staff Unlock)", "Staff Unlock"),
   (
      "Discord yetkili ayarlarını, deneysel özellikleri ve dahili geliştirici menülerini açar.",
      "Unlocks Discord's staff settings, experiments and internal developer menus.",
   ),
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
}
