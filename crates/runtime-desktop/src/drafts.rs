//! The Plugins tab's draft buttons: "+ Yeni Eklenti Oluştur", "Gönder" and
//! "Sil" over `phoenix_runtime::drafts`. Network and dialogs run off
//! Discord's UI thread.

use std::sync::Arc;

use phoenix_runtime::{
   ChoiceSpec,
   drafts,
   i18n::{
      t,
      tf,
   },
};

/// Asks for the new plugin's id, starts the draft and opens it in the code
/// editor.
pub fn create() {
   crate::modal::open_prompt(crate::modal::Prompt {
      title:     t("Eklenti kimliği (küçük harf, rakam ve tire, ör. mesaj-sayaci)").to_owned(),
      on_submit: Arc::new(|text| {
         let id = text.trim().to_lowercase();
         match drafts::create(&id) {
            Ok(()) => {
               crate::settings::refresh();
               match phoenix_runtime::source(&id) {
                  Some(source) => crate::modal::open_code_editor(id, source),
                  None => phoenix_ui_desktop::toast(&tf("{} oluşturuldu", &[&id])),
               }
            },
            Err(err) => phoenix_ui_desktop::toast(&tf("Taslak oluşturulamadı: {}", &[&err])),
         }
      }),
   });
}

/// Sends draft `id` for review after the user confirms.
pub fn submit(id: String) {
   std::thread::spawn(move || {
      let Some(platform) = phoenix_runtime::platform() else {
         return;
      };
      let message = tf(
         "{} 4Cord ekibine incelemeye gönderilecek. Kodu ve Discord kullanıcı adın gönderiye \
          eklenir. Onaylanırsa eklentin herkesin Topluluk Eklentileri listesinde görünür.",
         &[&id],
      );
      let picked = platform.choose(
         Some(t("Eklenti gönderilsin mi?")),
         Some(&message),
         &[
            ChoiceSpec::new(t("Gönder"), true),
            ChoiceSpec::new(t("Vazgeç"), false),
         ],
      );
      if !matches!(picked, Ok(Some(0))) {
         return;
      }
      match drafts::submit(&id) {
         Ok(message) => phoenix_ui_desktop::toast(&tf("{}: {}", &[&id, &message])),
         Err(err) => {
            // The site's reasons can be several lines; a dialog shows them all.
            let _ = platform.choose(
               Some(t("Gönderilemedi")),
               Some(&err),
               &[ChoiceSpec::new(t("Tamam"), true)],
            );
         },
      }
      crate::settings::refresh();
   });
}

/// Deletes draft `id` and its file after the user confirms.
pub fn delete(id: String) {
   std::thread::spawn(move || {
      let Some(platform) = phoenix_runtime::platform() else {
         return;
      };
      let picked = platform.choose(
         Some(&tf("{} silinsin mi?", &[&id])),
         Some(t(
            "Taslağın kodu bu bilgisayardan silinir ve geri alınamaz. Siteye gönderdiğin sürümler \
             etkilenmez.",
         )),
         &[
            ChoiceSpec::new(t("Sil"), false),
            ChoiceSpec::new(t("Vazgeç"), true),
         ],
      );
      if !matches!(picked, Ok(Some(0))) {
         return;
      }
      match drafts::remove(&id) {
         Ok(()) => phoenix_ui_desktop::toast(&tf("{} silindi", &[&id])),
         Err(err) => phoenix_ui_desktop::toast(&tf("{} silinemedi: {}", &[&id, &err])),
      }
      crate::settings::refresh();
   });
}

/// The line under a draft's name: where its review stands.
#[must_use]
pub fn review_line(id: &str) -> (String, bool) {
   match drafts::review(id) {
      None => (t("Taslak · henüz gönderilmedi").to_owned(), false),
      Some(review) => {
         match review.status.as_str() {
            "pending" => (tf("Taslak · v{} incelemede", &[&review.version]), false),
            "approved" => (tf("Taslak · v{} onaylandı ve yayında", &[&review.version]), false),
            "rejected" => {
               let reason = review.reason.unwrap_or_default();
               (tf("Taslak · v{} reddedildi: {}", &[&review.version, &reason]), true)
            },
            other => (format!("Taslak · {other}"), false),
         }
      },
   }
}
