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

const INFO_FILE: &str = "draft-info.json";

/// What a new draft's code starts as. Its `// @` header is FourCord's to
/// write from the draft's [`Info`], never the author's.
pub const TEMPLATE: &str = r#""use strict";

// Rehber: https://4cord.com/gelistirici
// Tam API: phoenix.d.ts (FourCord deposunda crates/runtime/phoenix.d.ts)

phoenix.log.info("eklenti açıldı");

phoenix.onUnload(() => {
   phoenix.log.info("eklenti kapandı");
});
"#;

/// The permissions a community plugin may ask for, as the site accepts them,
/// in the order the info form lists them.
pub const PERMISSIONS: [&str; 8] = [
   "gateway",
   "gateway-send",
   "rewrite",
   "discord",
   "discord-read",
   "discord-write",
   "http",
   "messages",
];

/// What the info form asks about a draft, written into its header. The
/// author is whoever submits it, so it is never asked.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Info {
   pub name:        String,
   pub description: String,
   pub version:     String,
   #[serde(default)]
   pub tags:        Vec<String>,
   #[serde(default)]
   pub permissions: Vec<String>,
}

impl Info {
   /// A new draft's info.
   #[must_use]
   pub fn new(id: &str) -> Self {
      Self {
         name:        id.to_owned(),
         description: String::new(),
         version:     "1.0.0".to_owned(),
         tags:        Vec::new(),
         permissions: Vec::new(),
      }
   }

   /// Read off a header written by hand, for drafts made before the form.
   fn from_header(id: &str, source: &str) -> Self {
      let mut info = Self::new(id);
      for line in header_lines(source) {
         let Some(tag) = line.trim().strip_prefix("//").map(str::trim) else {
            continue;
         };
         let Some(tag) = tag.strip_prefix('@') else {
            continue;
         };
         let (key, value) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
         let value = value.trim();
         match key {
            "name" if !value.is_empty() => value.clone_into(&mut info.name),
            "description" => value.clone_into(&mut info.description),
            "version" if !value.is_empty() => value.clone_into(&mut info.version),
            "tags" => {
               info.tags = value
                  .split(',')
                  .map(str::trim)
                  .filter(|tag| !tag.is_empty())
                  .map(str::to_owned)
                  .collect();
            },
            "permissions" => {
               info.permissions = value.split_whitespace().map(str::to_owned).collect();
            },
            _ => {},
         }
      }
      info
   }

   /// The header FourCord writes ahead of the draft's code.
   #[must_use]
   pub fn header(&self) -> String {
      let one_line = |text: &str| text.replace(['\r', '\n'], " ").trim().to_owned();
      let mut header = format!(
         "// @name {}\n// @description {}\n// @version {}\n",
         one_line(&self.name),
         one_line(&self.description),
         one_line(&self.version),
      );
      if !self.tags.is_empty() {
         header.push_str(&format!("// @tags {}\n", one_line(&self.tags.join(", "))));
      }
      header.push_str("// @platform desktop\n");
      header.push_str(&format!("// @permissions {}\n", self.permissions.join(" ")));
      header
   }

   /// What is wrong with the info before it may be sent, in the site's words.
   #[must_use]
   pub fn problems(&self) -> Vec<String> {
      let mut errors = Vec::new();
      if self.name.trim().is_empty() {
         errors.push(t("Eklentinin adını yaz").to_owned());
      } else if self.name.chars().count() > 40 {
         errors.push(t("Ad en fazla 40 karakter olabilir").to_owned());
      }
      if self.description.trim().is_empty() {
         errors.push(t("Eklentinin ne yaptığını tek cümleyle yaz").to_owned());
      } else if self.description.chars().count() > 200 {
         errors.push(t("Açıklama en fazla 200 karakter olabilir").to_owned());
      }
      let parts = self.version.trim().split('.').collect::<Vec<_>>();
      if parts.len() != 3
         || parts
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()))
      {
         errors.push(t("Sürüm 1.2.3 biçiminde olmalı").to_owned());
      }
      errors
   }
}

/// The `// @key value` lines (and blank lines among them) a source opens with.
fn header_lines(source: &str) -> impl Iterator<Item = &str> {
   source.lines().take_while(|line| {
      let line = line.trim();
      line.is_empty() || line.starts_with("// @")
   })
}

/// `source` without the `// @` header it opens with, nor the blank lines
/// after it: the code the author writes.
#[must_use]
pub fn body(source: &str) -> &str {
   let mut rest = source;
   loop {
      let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
      let trimmed = line.trim();
      if trimmed.is_empty() && !after.is_empty() || trimmed.starts_with("// @") {
         rest = after;
         if rest.is_empty() {
            return rest;
         }
      } else {
         return rest;
      }
   }
}

fn info_path(home: &Path) -> PathBuf {
   home.join(INFO_FILE)
}

fn infos_in(home: &Path) -> BTreeMap<String, Info> {
   std::fs::read(info_path(home))
      .ok()
      .and_then(|body| serde_json::from_slice(&body).ok())
      .unwrap_or_default()
}

/// Draft `id`'s info: what the form last saved, else what its code's own
/// header says.
#[must_use]
pub fn info(id: &str) -> Info {
   let saved = crate::state().and_then(|state| infos_in(&state.home).remove(id));
   saved.unwrap_or_else(|| {
      crate::source(id).map_or_else(|| Info::new(id), |source| Info::from_header(id, &source))
   })
}

/// The code the editor shows for plugin `name`: a draft's without the header
/// FourCord writes, any other plugin's whole.
#[must_use]
pub fn editable(name: &str, source: String) -> String {
   if is_draft(name) {
      body(&source).to_owned()
   } else {
      source
   }
}

/// The file to save for plugin `name` from the editor's `code`: a draft's
/// with its header written from its info.
#[must_use]
pub fn with_header(name: &str, code: &str) -> String {
   if is_draft(name) {
      format!("{}\n{}", info(name).header(), body(code))
   } else {
      code.to_owned()
   }
}

/// Saves draft `id`'s info and rewrites its header from it, which reloads it
/// with the permissions the info asks for.
pub fn set_info(id: &str, info: &Info) -> Result<(), String> {
   let state = crate::state().ok_or(t("4Cord henüz başlamadı"))?;
   if !is_draft_in(&state.home, id) {
      return Err(tf("\"{}\" bir taslak değil", &[&id]));
   }
   let mut infos = infos_in(&state.home);
   infos.insert(id.to_owned(), info.clone());
   let saved = serde_json::to_vec_pretty(&infos).map_err(|err| err.to_string())?;
   atomic_file::replace(&info_path(&state.home), &saved).map_err(|err| err.to_string())?;
   let code = crate::source(id).unwrap_or_else(|| TEMPLATE.to_owned());
   let source = format!("{}\n{}", info.header(), body(&code));
   crate::save_source(id, source).map_err(|err| err.to_string())
}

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
   let info = Info::from_header(id, &start);
   names.push(id.to_owned());
   save(&state.home, names)?;
   if let Err(err) = set_info(id, &info) {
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

/// The signed-in account's id, as last read off the UI thread (in
/// [`refresh_reviews`] or [`submit`]). The Plugins tab asks this instead of
/// reading Discord's store while it draws.
static SIGNED_IN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The signed-in Discord account's id, once a background read has seen it.
#[must_use]
pub fn signed_in() -> Option<u64> {
   match SIGNED_IN.load(std::sync::atomic::Ordering::Relaxed) {
      0 => None,
      id => Some(id),
   }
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
   let info = info(id);
   let errors = info.problems();
   if !errors.is_empty() {
      return Err(errors.join("\n"));
   }
   let code = crate::source(id).ok_or(t("Taslağın kodu okunamadı, önce açıp kaydet"))?;
   // The header is always the info's, whatever the file holds.
   let source = format!("{}\n{}", info.header(), body(&code));
   let (user, username, avatar) = account()
      .ok_or(t("Discord hesabın okunamadı, Discord'a giriş yaptığından emin ol"))?;
   SIGNED_IN.store(user, std::sync::atomic::Ordering::Relaxed);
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

/// Reads the review state of the account's sent drafts in the background. The
/// account is read there too, never while Discord's UI thread draws.
pub fn refresh_reviews() {
   *lock(&ASKED) = Some(std::time::Instant::now());
   std::thread::spawn(|| {
      let Some(user) = crate::account::current_user() else {
         return;
      };
      SIGNED_IN.store(user, std::sync::atomic::Ordering::Relaxed);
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
      let source = format!("{}\n{}", Info::new("yeni").header(), TEMPLATE);
      assert!(source.parse::<crate::permissions::Permissions>().is_ok());
      assert!(source.contains("// @version 1.0.0"));
      assert!(!source.contains("@author"));
   }

   #[test]
   fn the_header_is_written_from_the_info_and_stripped_for_the_editor() {
      let info = Info {
         name:        "Sayaç".to_owned(),
         description: "Mesajları\nsayar".to_owned(),
         version:     "1.2.3".to_owned(),
         tags:        vec!["Araç".to_owned()],
         permissions: vec!["gateway".to_owned(), "http".to_owned()],
      };
      let source = format!("{}\n{}", info.header(), "\"use strict\";\nlet a = 1;\n");
      assert!(source.contains("// @description Mesajları sayar\n"));
      assert!(source.contains("// @permissions gateway http\n"));
      assert_eq!(body(&source), "\"use strict\";\nlet a = 1;\n");
      assert_eq!(Info::from_header("x", &source), Info {
         description: "Mesajları sayar".to_owned(),
         ..info
      });
      assert_eq!(body("// not a tag\ncode"), "// not a tag\ncode");
   }

   #[test]
   fn info_problems_match_the_site() {
      assert!(Info { description: "x".to_owned(), ..Info::new("a") }.problems().is_empty());
      assert_eq!(Info::new("a").problems().len(), 1, "no description");
      let bad = Info {
         description: "x".to_owned(),
         version:     "1.0".to_owned(),
         ..Info::new("a")
      };
      assert_eq!(bad.problems().len(), 1);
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
