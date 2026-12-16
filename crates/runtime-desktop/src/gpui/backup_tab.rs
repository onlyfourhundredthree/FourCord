//! The Backup / Restore tab: FourCord's settings to one JSON file and back.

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

pub(super) fn render_tab(b: &Builder, root: RawDiv) -> RawDiv {
   let mut card = b.card(12.0, 16.0, 8.0, 0.20);
   card = b.push_div(
      card,
      b.action_row(
         "fourcord-backup-export",
         t("Ayarları Yedekle"),
         t("4Cord ayarlarını, açık/kapalı eklenti listesini, eklenti ayarlarını, tema seçimini \
          ve özel temaları tek bir JSON dosyasına kaydeder."),
         t("Yedekle"),
         BtnVariant::Primary,
         BtnSize::Medium,
         Action::ExportBackup,
      ),
   );
   card = b.push_div(card, b.divider());
   card = b.push_div(
      card,
      b.action_row(
         "fourcord-backup-import",
         t("Yedekten Geri Yükle"),
         t("Daha önce aldığın bir 4Cord yedeğini geri yükler. Önce dosya doğrulanır; \
          bozuksa mevcut ayarlarına dokunulmaz. Mevcut ayarların geri yüklemeden önce \
          otomatik olarak yedeklenir."),
         t("Geri Yükle"),
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::ImportBackup,
      ),
   );
   b.push_div(root, card)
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
