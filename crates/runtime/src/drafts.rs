//! Plugins the user writes in FourCord: "+ Yeni Eklenti Oluştur" starts one
//! from a template, the user edits and tries it like any plugin, and "Gönder"
//! sends it to the FourCord site's review queue with the signed-in Discord
//! account. An approved draft reaches everyone through the community list.
//!
//! A draft runs only on the machine that wrote it: its name is kept in
//! `home/drafts.json`, which is what lets the loader start it.

use std::{
   collections::BTreeMap,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
};

use crate::{
   atomic_file,
   i18n::{
      t,
      tf,
   },
};

const FILE: &str = "drafts.json";

/// What a new draft starts as.
pub const TEMPLATE: &str = r#"// @name Yeni Eklenti
// @description Bu eklentinin ne yaptığını tek cümleyle yaz.
// @version 1.0.0
// @tags Araç
// @platform desktop
// @permissions

"use strict";

// Rehber: https://4cord.com/gelistirici
// Tam API: phoenix.d.ts (FourCord deposunda crates/runtime/phoenix.d.ts)

phoenix.log.info("eklenti açıldı");

phoenix.onUnload(() => {
   phoenix.log.info("eklenti kapandı");
});
"#;

/// The review state of a sent draft, as the site last told it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct Review {
   pub id:      String,
   pub version: String,
   /// `pending`, `approved` or `rejected`.
   pub status:  String,
   #[serde(default)]
   pub reason:  Option<String>,
}

static DRAFTS: Mutex<Option<Vec<String>>> = Mutex::new(None);
static REVIEWS: Mutex<BTreeMap<String, Review>> = Mutex::new(BTreeMap::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn path(home: &Path) -> PathBuf {
   home.join(FILE)
}

/// A name a draft may take: what the site accepts as a plugin id.
#[must_use]
pub fn valid_id(id: &str) -> bool {
   !id.is_empty()
      && id.len() <= 48
      && id
         .bytes()
         .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn names_in(home: &Path) -> Vec<String> {
   let mut drafts = lock(&DRAFTS);
   if drafts.is_none() {
      let read = std::fs::read(path(home))
         .ok()
         .and_then(|body| serde_json::from_slice::<Vec<String>>(&body).ok())
         .unwrap_or_default()
         .into_iter()
         .filter(|name| valid_id(name))
         .collect();
      *drafts = Some(read);
   }
   drafts.clone().unwrap_or_default()
}

fn save(home: &Path, names: Vec<String>) -> Result<(), String> {
   let body = serde_json::to_vec_pretty(&names).map_err(|err| err.to_string())?;
   atomic_file::replace(&path(home), &body).map_err(|err| err.to_string())?;
   *lock(&DRAFTS) = Some(names);
   Ok(())
}

/// The user's drafts, in the order they were made.
#[must_use]
pub fn list() -> Vec<String> {
   crate::state().map_or_default(|state| names_in(&state.home))
}

/// Whether `name` is one of the drafts kept in `home`.
#[must_use]
pub fn is_draft_in(home: &Path, name: &str) -> bool {
   names_in(home).iter().any(|draft| draft == name)
}

#[must_use]
pub fn is_draft(name: &str) -> bool {
   crate::state().is_some_and(|state| is_draft_in(&state.home, name))
}

/// Starts draft `id` from [`TEMPLATE`] and turns it on.
pub fn create(id: &str) -> Result<(), String> {
   let state = crate::state().ok_or(t("4Cord henüz başlamadı"))?;
   if !valid_id(id) {
      return Err(t("Kimlik yalnızca küçük harf, rakam ve tire içerebilir (en fazla 48)").to_owned());
   }
   if crate::official::allowed(id) {
      return Err(tf("\"{}\" 4Cord'un kendi eklentisinin adı, başka bir ad seç", &[&id]));
   }
   let mut names = names_in(&state.home);
   if names.iter().any(|name| name == id) {
      return Err(tf("\"{}\" adında bir taslağın zaten var", &[&id]));
   }
   // An approved community plugin of the same id is the user's own one to
   // update: its code is where the draft starts.
   let start = crate::source(id).unwrap_or_else(|| TEMPLATE.to_owned());
   names.push(id.to_owned());
   save(&state.home, names)?;
   if let Err(err) = crate::save_source(id, start) {
      let mut names = names_in(&state.home);
      names.retain(|name| name != id);
      let _ = save(&state.home, names);
      return Err(err.to_string());
   }
   Ok(())
}

/// Deletes draft `id` and its file.
pub fn remove(id: &str) -> Result<(), String> {
   let state = crate::state().ok_or(t("4Cord henüz başlamadı"))?;
   let installed = crate::plugins()
      .iter()
      .any(|plugin| plugin.name == id && plugin.installed);
   if installed {
      crate::uninstall(id).map_err(|err| err.to_string())?;
   }
   let mut names = names_in(&state.home);
   names.retain(|name| name != id);
   save(&state.home, names)?;
   lock(&REVIEWS).remove(id);
   Ok(())
}

/// The site's last word on draft `id`.
#[must_use]
pub fn review(id: &str) -> Option<Review> {
   lock(&REVIEWS).get(id).cloned()
}

/// The signed-in Discord account: its id, the username Phoenix keeps for it
/// (or the id when no name is cached) and its avatar hash, if any.
fn account() -> Option<(u64, String, Option<String>)> {
   let id = crate::account::current_user()?;
   let me = crate::state()
      .and_then(|state| crate::store::database(&state.files_dir()).ok())
      .and_then(|database| crate::store::meta(&database, "me").ok().flatten())
      .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
      .filter(|me| {
         match &me["id"] {
            serde_json::Value::String(text) => text.parse() == Ok(id),
            other => other.as_u64() == Some(id),
         }
      });
   let name = me
      .as_ref()
      .and_then(|me| me["username"].as_str().map(str::to_owned))
      .filter(|name| !name.is_empty())
      .unwrap_or_else(|| id.to_string());
   let avatar = me
      .as_ref()
      .and_then(|me| me["avatar"].as_str().map(str::to_owned))
      .filter(|hash| !hash.is_empty());
   Some((id, name, avatar))
}

#[derive(serde::Deserialize)]
struct Answer {
   ok:       bool,
   #[serde(default)]
   errors:   Vec<String>,
   #[serde(default)]
   replaced: bool,
}

/// What the site answered, as one line for the user.
fn answer(status: i32, body: &[u8]) -> Result<String, String> {
   match serde_json::from_slice::<Answer>(body) {
      Ok(answer) if answer.ok => {
         Ok(crate::i18n::t(if answer.replaced {
            "İncelemeyi bekleyen gönderin yeni kodla güncellendi"
         } else {
            "İncelemeye gönderildi. Sonucu taslağın kartında göreceksin"
         })
         .to_owned())
      },
      Ok(answer) if !answer.errors.is_empty() => Err(answer.errors.join("\n")),
      _ => Err(tf("Site beklenmeyen bir cevap verdi (HTTP {})", &[&status])),
   }
}

/// Sends draft `id` to the review queue with the signed-in account. Blocks
/// on the network, so it runs off the UI thread.
pub fn submit(id: &str) -> Result<String, String> {
   if !is_draft(id) {
      return Err(tf("\"{}\" bir taslak değil", &[&id]));
   }
   let source = crate::source(id).ok_or(t("Taslağın kodu okunamadı, önce açıp kaydet"))?;
   let (user, username, avatar) = account()
      .ok_or(t("Discord hesabın okunamadı, Discord'a giriş yaptığından emin ol"))?;
   let body = serde_json::json!({
      "id": id,
      "source": source,
      "submitter": { "discordId": user.to_string(), "username": username, "avatar": avatar },
   });
   let response = crate::fetch::send(&crate::fetch::Request {
      url:              format!("{}/api/submissions", crate::community::site()),
      method:           "POST".to_owned(),
      headers:          vec![("Content-Type".to_owned(), "application/json".to_owned())],
      body:             Some(body.to_string().into_bytes()),
      follow_redirects: false,
   })
   .map_err(|err| tf("Siteye ulaşılamadı: {}", &[&err]))?;
   let result = answer(response.status, &response.body);
   if result.is_ok() {
      refresh_reviews();
   }
   result
}

/// When the review states were last asked for.
static ASKED: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// [`refresh_reviews`], when there are drafts and none were asked for in the
/// last `max_age`, so a draft approved while Discord runs shows it.
pub fn refresh_reviews_if_stale(max_age: std::time::Duration) {
   let stale = lock(&ASKED).is_none_or(|at| at.elapsed() >= max_age);
   if stale && !list().is_empty() {
      refresh_reviews();
   }
}

/// Reads the review state of the account's sent drafts in the background.
pub fn refresh_reviews() {
   let Some(user) = crate::account::current_user() else {
      return;
   };
   *lock(&ASKED) = Some(std::time::Instant::now());
   std::thread::spawn(move || {
      #[derive(serde::Deserialize)]
      struct Mine {
         #[serde(default)]
         submissions: Vec<Review>,
      }
      let url = format!(
         "{}/api/submissions/mine?discordId={user}",
         crate::community::site()
      );
      match crate::fetch::get(&url)
         .map_err(|err| err.to_string())
         .and_then(|body| serde_json::from_slice::<Mine>(&body).map_err(|err| err.to_string()))
      {
         Ok(mine) => {
            *lock(&REVIEWS) = mine
               .submissions
               .into_iter()
               .map(|review| (review.id.clone(), review))
               .collect();
            crate::refresh_settings();
         },
         Err(err) => log::info!("drafts: reading review states: {err}"),
      }
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn draft_ids_are_plain() {
      assert!(valid_id("mesaj-sayaci2"));
      assert!(!valid_id(""));
      assert!(!valid_id("Upper"));
      assert!(!valid_id("../x"));
      assert!(!valid_id(&"a".repeat(49)));
   }

   #[test]
   fn the_template_parses_as_a_plugin() {
      assert!(TEMPLATE.parse::<crate::permissions::Permissions>().is_ok());
      assert!(TEMPLATE.contains("// @version 1.0.0"));
   }

   #[test]
   fn site_answers_read_as_one_line() {
      assert!(answer(201, br#"{"ok":true,"status":"pending"}"#).is_ok());
      assert!(
         answer(200, br#"{"ok":true,"replaced":true}"#)
            .unwrap()
            .contains("güncellendi")
      );
      assert_eq!(
         answer(400, br#"{"ok":false,"errors":["a","b"]}"#),
         Err("a\nb".to_owned())
      );
      assert!(answer(502, b"<html>").unwrap_err().contains("502"));
   }
}
