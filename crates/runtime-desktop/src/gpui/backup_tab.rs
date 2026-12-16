//! The Bulut Yedekleme tab: the settings backup on the FourCord site, tied to
//! the Discord account, and under "Gelişmiş" the old backup file.

use phoenix_runtime::i18n::{
   t,
   tf,
};
use phoenix_ui_desktop::Pick;

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   RawDiv,
};
use crate::cloud;

pub(super) fn render_tab(b: &Builder, mut root: RawDiv) -> RawDiv {
   let view = cloud::view();
   root = b.push_div(root, cloud_card(b, &view));
   if let Some(label) = b.text_line_weighted(t("Gelişmiş"), b.theme.muted, 13.0, Some(600.0)) {
      root = b.push_div(root, label);
   }
   b.push_div(root, file_card(b))
}

fn cloud_card(b: &Builder, view: &cloud::View) -> RawDiv {
   let mut card = b.card(12.0, 16.0, 8.0, 0.20);
   if !view.connected {
      let row = b.action_row(
         "fourcord-cloud-connect",
         t("Bulut Yedekleme"),
         t("Ayarlarını Discord hesabına bağlı olarak 4Cord sitesinde sakla, başka bir bilgisayarda \
          ya da yeniden kurulumdan sonra geri yükle. Bağlanırken Discord'un kendi izin penceresi \
          açılır; yalnızca kimliğin okunur, Discord oturum anahtarın siteye gitmez."),
         t(if view.busy.is_some() { "Bağlanılıyor…" } else { "Bağlan" }),
         BtnVariant::Primary,
         BtnSize::Medium,
         Action::CloudConnect,
      );
      return b.push_div(card, row);
   }

   // The account, its avatar at the left, and what the cloud holds.
   let mut head = b.h_row(12.0, false);
   if let Some(url) = &view.avatar
      && let Some(mut avatar) = super::image_any(url, 44.0, 44.0, 22.0)
   {
      b.push_any(&mut head, &mut avatar);
   }
   let status = view.busy.map_or_else(|| view.remote.clone(), str::to_owned);
   head = b.push_div(head, b.text_block(&tf("Bağlı: {}", &[&view.name]), &status));
   card = b.push_div(card, head);
   card = b.push_div(card, b.divider());

   let backup = b.action_row(
      "fourcord-cloud-backup",
      t("Şimdi Yedekle"),
      t("Ayarlarını, açık/kapalı eklenti listesini, eklenti ayarlarını, tema seçimini ve özel \
       temaları buluta yükler. Silinen/düzenlenen mesaj günlüğü hiçbir zaman yüklenmez."),
      t("Yedekle"),
      BtnVariant::Primary,
      BtnSize::Medium,
      Action::CloudBackup,
   );
   card = b.push_div(card, backup);
   card = b.push_div(card, b.divider());
   card = b.push_div(
      card,
      b.action_row(
         "fourcord-cloud-restore",
         t("Buluttan Geri Yükle"),
         t("Buluttaki yedeği bu bilgisayara uygular. Önce sorulur; mevcut ayarların geri yüklemeden \
          önce bilgisayarında saklanır. Geçerli olması için Discord'u yeniden başlatman gerekir."),
         t("Geri Yükle"),
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::CloudRestore,
      ),
   );
   card = b.push_div(card, b.divider());
   card = b.push_div(
      card,
      b.switch_row(
         "fourcord-cloud-auto",
         t("Otomatik yedekle"),
         Some(t("Ayarların değiştikten kısa süre sonra buluta yüklenir. Bu bilgisayarın ayarları \
               buluttaki yedeğin yerine geçer.")),
         view.auto,
         Action::CloudAuto,
      ),
   );
   card = b.push_div(card, b.divider());
   card = b.push_div(
      card,
      b.switch_row(
         "fourcord-cloud-plugin-data",
         t("Eklenti verilerini dahil et"),
         Some(t("Eklentilerin kendi depoladığı verileri de yedeğe katar. Varsayılan olarak kapalıdır; \
               mesaj günlüğü açık olsa da yüklenmez.")),
         view.plugin_data,
         Action::CloudPluginData,
      ),
   );
   card = b.push_div(card, b.divider());
   card = b.push_div(
      card,
      b.action_row(
         "fourcord-cloud-delete",
         t("Buluttaki Yedeği Sil"),
         t("Buluttaki yedeği siler. Bağlantın ve bilgisayarındaki ayarlar kalır."),
         t("Yedeği Sil"),
         BtnVariant::Critical,
         BtnSize::Medium,
         Action::CloudDeleteBackup,
      ),
   );
   card = b.push_div(card, b.divider());
   b.push_div(
      card,
      b.action_row(
         "fourcord-cloud-disconnect",
         t("Bağlantıyı Kes"),
         t("Bu bilgisayarın Bulut Yedekleme bağlantısını kaldırır. İstersen buluttaki tüm verilerin \
          de silinir."),
         t("Bağlantıyı Kes"),
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::CloudDisconnect,
      ),
   )
}

/// The old local backup: one JSON file the user saves and loads by hand.
fn file_card(b: &Builder) -> RawDiv {
   let mut card = b.card(12.0, 16.0, 8.0, 0.20);
   card = b.push_div(
      card,
      b.action_row(
         "fourcord-backup-export",
         t("Dosyaya Aktar"),
         t("4Cord ayarlarını, açık/kapalı eklenti listesini, eklenti ayarlarını, tema seçimini \
          ve özel temaları tek bir JSON dosyasına kaydeder."),
         t("Dosyaya Aktar"),
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::ExportBackup,
      ),
   );
   card = b.push_div(card, b.divider());
   b.push_div(
      card,
      b.action_row(
         "fourcord-backup-import",
         t("Dosyadan İçe Aktar"),
         t("Daha önce aldığın bir 4Cord yedek dosyasını geri yükler. Önce dosya doğrulanır; \
          bozuksa mevcut ayarlarına dokunulmaz. Mevcut ayarların geri yüklemeden önce \
          otomatik olarak yedeklenir."),
         t("İçe Aktar"),
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::ImportBackup,
      ),
   )
}

fn home() -> Option<std::path::PathBuf> {
   phoenix_runtime::state().map(|state| state.home.clone())
}

/// Asks where to save, then writes the backup. The dialogs wait for the user,
/// so this runs off Discord's UI thread.
pub(super) fn export() {
   std::thread::spawn(|| {
      let Some(home) = home() else {
         phoenix_ui_desktop::toast(t("4Cord henüz hazır değil, biraz sonra tekrar dene."));
         return;
      };
      let text = match crate::backup::export(&home) {
         Ok(text) => text,
         Err(err) => {
            phoenix_ui_desktop::toast(&err);
            return;
         },
      };
      let Some(path) = phoenix_ui_desktop::save_path(&Pick::BACKUP, "fourcord-yedek.json") else {
         return;
      };
      match std::fs::write(&path, text) {
         Ok(()) => phoenix_ui_desktop::toast(&tf("Yedek kaydedildi: {}", &[&path.display()])),
         Err(err) => {
            log::warn!("fourcord backup: write {}: {err}", path.display());
            phoenix_ui_desktop::toast(&tf("Yedek kaydedilemedi: {}", &[&err]));
         },
      }
   });
}

/// Asks for a backup file, checks it, then restores it.
pub(super) fn import() {
   std::thread::spawn(|| {
      let Some(path) = phoenix_ui_desktop::pick_path(&Pick::BACKUP) else {
         return;
      };
      let Some(home) = home() else {
         phoenix_ui_desktop::toast(t("4Cord henüz hazır değil, biraz sonra tekrar dene."));
         return;
      };
      let too_big = std::fs::metadata(&path).is_ok_and(|meta| meta.len() > 64 * 1024 * 1024);
      let text = if too_big {
         Err(t("Dosya çok büyük, bir 4Cord yedeği olamaz.").to_owned())
      } else {
         std::fs::read_to_string(&path).map_err(|err| tf("Dosya okunamadı: {}", &[&err]))
      };
      match text.and_then(|text| crate::backup::restore(&home, &text)) {
         Ok(restored) => {
            if let Some(conf) = &restored.launcher_conf {
               crate::config::update(|config| *config = crate::config::LauncherConfig::parse(conf));
               crate::config::save_or_report();
            }
            log::info!("fourcord backup: restored {} files from {}", restored.files, path.display());
            phoenix_ui_desktop::toast(&tf(
               "{} dosya geri yüklendi. Değişikliklerin geçerli olması için Discord'u yeniden \
                başlat. Önceki ayarların şuraya yedeklendi: {}",
               &[&restored.files, &restored.saved_to],
            ));
            crate::modal::force_redraw();
         },
         Err(err) => {
            log::warn!("fourcord backup: restore {}: {err}", path.display());
            phoenix_ui_desktop::toast(&err);
         },
      }
   });
}
