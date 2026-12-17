//! The Plugins tab's draft buttons: "+ Yeni Eklenti Oluştur", "Gönder" and
//! "Sil" over `phoenix_runtime::drafts`. Network and dialogs run off
//! Discord's UI thread.

use std::sync::{
   Arc,
   Mutex,
   MutexGuard,
   PoisonError,
};

use crate::modal::{
   ModalButton,
   ModalSection,
   PageModalSpec,
};
use phoenix_runtime::{
   ChoiceSpec,
   drafts,
   i18n::{
      t,
      tf,
   },
};

/// Asks for the new plugin's id, starts the draft and asks for its info, then
/// opens it in the code editor.
pub fn create() {
   crate::modal::open_prompt(crate::modal::Prompt {
      title:     t("Eklenti kimliği (küçük harf, rakam ve tire, ör. mesaj-sayaci)").to_owned(),
      on_submit: Arc::new(|text| {
         let id = text.trim().to_lowercase();
         match drafts::create(&id) {
            Ok(()) => {
               crate::settings::refresh();
               edit_info(id, After::Code);
            },
            Err(err) => phoenix_ui_desktop::toast(&tf("Taslak oluşturulamadı: {}", &[&err])),
         }
      }),
   });
}

/// What the info form's main button does once the info is saved.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum After {
   Save,
   /// Opens the draft's code, for a new draft.
   Code,
   /// Sends the draft for review.
   Submit,
}

/// The info form while it is open.
struct Form {
   id:     String,
   info:   drafts::Info,
   after:  After,
   page:   u64,
   /// Why the last press was refused.
   errors: Vec<String>,
}

type Shared = Arc<Mutex<Form>>;

fn lock(form: &Shared) -> MutexGuard<'_, Form> {
   form.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens draft `id`'s info form: the header FourCord writes ahead of its code.
/// The author is whoever submits it, so it isn't asked.
pub fn edit_info(id: String, after: After) {
   let form = Arc::new(Mutex::new(Form {
      info: drafts::info(&id),
      id,
      after,
      page: 0,
      errors: Vec::new(),
   }));
   let page = crate::modal::open_page(spec(&form));
   lock(&form).page = page;
}

fn redraw(form: &Shared) {
   let page = lock(form).page;
   crate::modal::replace_page(page, spec(form));
}

fn spec(form: &Shared) -> PageModalSpec {
   let state = lock(form);
   let id = state.id.clone();
   let info = state.info.clone();
   let mut sections = vec![ModalSection::Text {
      title: None,
      text:  t(
         "Bunlar eklentinin başına 4Cord tarafından yazılır, kodun içine // @ satırı yazman \
          gerekmez. Eklentinin yazarı onu gönderen Discord hesabıdır.",
      )
      .to_owned(),
   }];
   if !state.errors.is_empty() {
      sections.push(ModalSection::Notice {
         title:  t("Eksik bilgi").to_owned(),
         text:   state.errors.join("\n"),
         danger: true,
      });
   }
   let after = state.after;
   drop(state);

   let field = |key: &str, label: &str, initial: String, multiline: bool, set: fn(&mut drafts::Info, String)| {
      let form = Arc::clone(form);
      ModalSection::Field {
         id: format!("fourcord-draft-{id}-{key}"),
         label: t(label).to_owned(),
         description: None,
         initial,
         multiline,
         on_change: Arc::new(move |text| set(&mut lock(&form).info, text)),
      }
   };
   sections.push(field("name", "Ad", info.name.clone(), false, |info, text| info.name = text));
   sections.push(field(
      "description",
      "Açıklama (tek cümle)",
      info.description.clone(),
      true,
      |info, text| info.description = text,
   ));
   sections.push(field("version", "Sürüm (1.2.3)", info.version.clone(), false, |info, text| {
      info.version = text.trim().to_owned();
   }));
   sections.push(field(
      "tags",
      "Etiketler (virgülle ayır, en fazla 5)",
      info.tags.join(", "),
      false,
      |info, text| {
         info.tags = text
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .take(5)
            .map(str::to_owned)
            .collect();
      },
   ));

   sections.push(ModalSection::Text {
      title: Some(t("İzinler").to_owned()),
      text:  t("Eklentinin kullandığı API'lerin izinlerini aç. Gereksiz izin incelemede reddedilir.")
         .to_owned(),
   });
   for name in drafts::PERMISSIONS {
      let form_ref = Arc::clone(form);
      let description = format!("// @permissions {name}\n")
         .parse::<phoenix_runtime::permissions::Permissions>()
         .ok()
         .and_then(|parsed| parsed.declared().first().copied())
         .map(|permission| phoenix_runtime::community::describe(permission).to_owned());
      sections.push(ModalSection::Switch {
         id: format!("fourcord-draft-{id}-perm-{name}"),
         label: name.to_owned(),
         description,
         checked: info.permissions.iter().any(|held| held == name),
         on_toggle: Arc::new(move |on| {
            {
               let mut state = lock(&form_ref);
               let held = &mut state.info.permissions;
               held.retain(|held| held != name);
               if on {
                  held.push(name.to_owned());
                  // Keep the order the site lists them in.
                  held.sort_by_key(|held| drafts::PERMISSIONS.iter().position(|known| known == held));
               }
            }
            redraw(&form_ref);
         }),
      });
   }

   let label = match after {
      After::Save => t("Kaydet"),
      After::Code => t("Kaydet ve Kodu Aç"),
      After::Submit => t("Kaydet ve Gönder"),
   };
   let saver = Arc::clone(form);
   sections.push(ModalSection::Footer(vec![ModalButton {
      label:    label.to_owned(),
      danger:   false,
      primary:  true,
      on_press: Arc::new(move || save(&saver)),
   }]));
   PageModalSpec {
      title: tf("{} · Eklenti bilgileri", &[&id]),
      sections,
   }
}

/// Saves the form's info into the draft, then does what the form was for.
fn save(form: &Shared) {
   let (id, info, after, page) = {
      let state = lock(form);
      (state.id.clone(), state.info.clone(), state.after, state.page)
   };
   let mut errors = info.problems();
   if errors.is_empty()
      && let Err(err) = drafts::set_info(&id, &info)
   {
      errors.push(tf("Kaydedilemedi: {}", &[&err]));
   }
   if !errors.is_empty() {
      lock(form).errors = errors;
      redraw(form);
      return;
   }
   crate::modal::close_page(page);
   crate::settings::refresh();
   match after {
      After::Save => phoenix_ui_desktop::toast(&tf("{} bilgileri kaydedildi", &[&id])),
      After::Code => {
         if let Some(source) = phoenix_runtime::source(&id) {
            crate::modal::open_code_editor(id.clone(), drafts::editable(&id, source));
         }
      },
      After::Submit => send(id),
   }
}

/// Opens the info form, whose button sends draft `id` for review.
pub fn submit(id: String) {
   edit_info(id, After::Submit);
}

/// Sends draft `id` for review after the user confirms.
fn send(id: String) {
   std::thread::spawn(move || {
      let Some(platform) = phoenix_runtime::platform() else {
         return;
      };
      let message = tf(
         "{} 4Cord ekibine incelemeye gönderilecek. Kodu ve Discord hesabın gönderiye eklenir, \
          eklentinin yazarı olarak hesabın görünür. Onaylanırsa eklentin herkesin Topluluk \
          Eklentileri listesinde görünür.",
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
