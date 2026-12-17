//! Backing up and restoring FourCord's settings as one JSON file: the
//! launcher config, which plugins are on, each plugin's own settings, the
//! theme choice and the custom themes. Only these files are read or written,
//! each by a name this module checks, so a backup can't reach anywhere else.

use std::{
   fs,
   path::Path,
   time::{
      SystemTime,
      UNIX_EPOCH,
   },
};

use phoenix_runtime::i18n::{
   t,
   tf,
};
use serde_json::{
   Map,
   Value,
};

const FORMAT: &str = "fourcord-backup";
const VERSION: u64 = 1;
/// A larger file is left out of a backup and refused in one.
const MAX_FILE: usize = 8 * 1024 * 1024;
const MAX_FILES: usize = 2000;

/// The files in FourCord's home a backup holds.
const ROOT_FILES: [&str; 3] = ["launcher.conf", "plugins.json", "themes.json"];
/// The folders in FourCord's home whose files a backup holds.
const FOLDERS: [&str; 2] = ["storage", "themes"];

pub const LAUNCHER_CONF: &str = "launcher.conf";

/// What a restore did.
pub struct Restored {
   pub files:         usize,
   /// The backup's `launcher.conf`, which the running config follows.
   pub launcher_conf: Option<String>,
   /// Where the settings from before the restore went.
   pub saved_to:      String,
}

fn safe_name(name: &str) -> bool {
   !name.is_empty()
      && name.len() <= 128
      && !name.starts_with('.')
      && !name.contains("..")
      && !name
         .chars()
         .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
}

/// Whether `key` names a file a backup may hold.
fn allowed(key: &str) -> bool {
   if ROOT_FILES.contains(&key) {
      return true;
   }
   let Some((folder, name)) = key.split_once('/') else {
      return false;
   };
   FOLDERS.contains(&folder)
      && safe_name(name)
      && (folder != "storage" || name.ends_with(".json"))
}

fn is_json_file(key: &str) -> bool {
   key == "plugins.json" || key == "themes.json" || key.starts_with("storage/")
}

fn now() -> u64 {
   SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |since| since.as_secs())
}

/// The launcher's own config belongs to this computer (login entry, update
/// channel, developer mode), so the cloud never carries it.
const LOCAL_ONLY: [&str; 1] = [LAUNCHER_CONF];
/// `plugins.json` keys that switch on remote access or staff tools. A cloud
/// backup neither holds nor sets them.
const PRIVATE_FLAGS: [&str; 2] = ["staff", "remote_shell"];
/// The message logger's storage file and the key that holds its message log.
const LOGGER_FILE: &str = "storage/message-logger.json";
const LOGGER_LOG: &str = "log";

/// What a backup holds.
#[derive(Clone, Debug, Default)]
pub struct Options {
   /// A cloud backup: leaves out what must not leave this computer, and is
   /// written compact. The default is the whole-settings file the user keeps.
   pub cloud:       bool,
   /// With `cloud`, the plugins' own stored data (`storage/*.json`). Without
   /// it a cloud backup holds only settings. The message log never goes up.
   pub plugin_data: bool,
   /// With `cloud`, the `(plugin, key)` of every secret setting, which stays
   /// off the cloud.
   pub secrets:     Vec<(String, String)>,
}

impl Options {
   #[must_use]
   pub fn cloud(plugin_data: bool, secrets: Vec<(String, String)>) -> Self {
      Self {
         cloud: true,
         plugin_data,
         secrets,
      }
   }
}

/// Whether a setting's name says it holds a credential.
fn secret_name(key: &str) -> bool {
   let key = key.to_ascii_lowercase();
   ["token", "secret", "password", "passwd", "apikey", "api_key", "api-key"]
      .iter()
      .any(|word| key.contains(word))
}

/// `plugins.json` for the cloud: without the private flags and without secret
/// settings. `None` when it isn't the JSON object it should be.
fn clean_choices(text: &str, secrets: &[(String, String)]) -> Option<String> {
   let Value::Object(mut choices) = serde_json::from_str::<Value>(text).ok()? else {
      return None;
   };
   for flag in PRIVATE_FLAGS {
      choices.remove(flag);
   }
   if let Some(Value::Object(plugins)) = choices.get_mut("settings") {
      for (plugin, settings) in plugins.iter_mut() {
         if let Value::Object(settings) = settings {
            settings.retain(|key, _| {
               !secret_name(key) && !secrets.iter().any(|(own, name)| own == plugin && name == key)
            });
         }
      }
   }
   serde_json::to_string(&Value::Object(choices)).ok()
}

/// A storage file for the cloud: the message logger's keeps everything but
/// its message log, and is left out when nothing else is in it.
fn clean_storage(key: &str, text: &str) -> Option<String> {
   if key != LOGGER_FILE {
      return Some(text.to_owned());
   }
   let Value::Object(mut stored) = serde_json::from_str::<Value>(text).ok()? else {
      return None;
   };
   stored.remove(LOGGER_LOG);
   if stored.is_empty() {
      return None;
   }
   serde_json::to_string(&Value::Object(stored)).ok()
}

fn read_file(path: &Path) -> Option<String> {
   fs::read_to_string(path).ok().filter(|text| text.len() <= MAX_FILE)
}

/// The settings in `home` as a backup file's text, whole: what the user keeps
/// in a file of their own.
pub fn export(home: &Path) -> Result<String, String> {
   export_with(home, &Options::default())
}

/// The settings in `home` as a backup's text, as `options` say.
pub fn export_with(home: &Path, options: &Options) -> Result<String, String> {
   let mut files = Map::new();
   let mut add = |key: String, text: Option<String>| {
      if let Some(text) = text
         && files.len() < MAX_FILES
      {
         files.insert(key, Value::String(text));
      }
   };
   for name in ROOT_FILES {
      if options.cloud && LOCAL_ONLY.contains(&name) {
         continue;
      }
      let text = read_file(&home.join(name));
      let text = match text {
         Some(text) if options.cloud && name == "plugins.json" => clean_choices(&text, &options.secrets),
         other => other,
      };
      add(name.to_owned(), text);
   }
   for folder in FOLDERS {
      if options.cloud && folder == "storage" && !options.plugin_data {
         continue;
      }
      let Ok(entries) = fs::read_dir(home.join(folder)) else {
         continue;
      };
      for entry in entries.flatten() {
         let name = entry.file_name().to_string_lossy().into_owned();
         let key = format!("{folder}/{name}");
         if entry.path().is_file() && allowed(&key) {
            let text = read_file(&entry.path());
            let text = match text {
               Some(text) if options.cloud && folder == "storage" => clean_storage(&key, &text),
               other => other,
            };
            add(key, text);
         }
      }
   }
   if files.is_empty() {
      return Err(t("Yedeklenecek 4Cord ayarı bulunamadı.").to_owned());
   }
   let mut backup = Map::new();
   backup.insert("format".to_owned(), FORMAT.into());
   backup.insert("version".to_owned(), VERSION.into());
   backup.insert("fourcord".to_owned(), env!("CARGO_PKG_VERSION").into());
   backup.insert("created".to_owned(), now().into());
   backup.insert("files".to_owned(), Value::Object(files));
   let value = Value::Object(backup);
   let text = if options.cloud {
      serde_json::to_string(&value)
   } else {
      serde_json::to_string_pretty(&value)
   };
   text.map_err(|err| tf("Yedek oluşturulamadı: {}", &[&err]))
}

/// Lowercase hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
   use std::fmt::Write as _;
   bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
      let _ = write!(out, "{byte:02x}");
      out
   })
}

/// A hash of the files a backup holds, which stays the same while they do:
/// the time it was made is left out. `None` when `text` isn't a backup.
pub fn fingerprint(text: &str) -> Option<String> {
   use sha2::{
      Digest as _,
      Sha256,
   };

   let value: Value = serde_json::from_str(text).ok()?;
   let files = value.get("files")?.as_object()?;
   let sorted: std::collections::BTreeMap<&String, &Value> = files.iter().collect();
   let mut hash = Sha256::new();
   for (key, content) in sorted {
      hash.update(key.as_bytes());
      hash.update([0]);
      hash.update(content.as_str()?.as_bytes());
      hash.update([0]);
   }
   Some(hex(&hash.finalize()))
}

/// The files a backup's `text` holds, checked, or what is wrong with it.
pub fn parse(text: &str) -> Result<Vec<(String, String)>, String> {
   let value: Value = serde_json::from_str(text)
      .map_err(|_| t("Bu dosya geçerli bir JSON değil, 4Cord yedeği olarak okunamadı.").to_owned())?;
   if value.get("format").and_then(Value::as_str) != Some(FORMAT) {
      return Err(t("Bu dosya bir 4Cord yedeği değil.").to_owned());
   }
   match value.get("version").and_then(Value::as_u64) {
      Some(VERSION) => {},
      Some(other) => {
         return Err(tf(
            "Bu yedek desteklenmeyen bir sürümde ({}); bu 4Cord yalnızca sürüm {} \
             yedeklerini geri yükleyebilir.",
            &[&other, &VERSION],
         ));
      },
      None => return Err(t("Yedeğin sürüm bilgisi eksik ya da bozuk.").to_owned()),
   }
   let files = value
      .get("files")
      .and_then(Value::as_object)
      .ok_or(t("Yedekte dosya listesi yok."))?;
   if files.is_empty() {
      return Err(t("Yedek boş.").to_owned());
   }
   if files.len() > MAX_FILES {
      return Err(t("Yedek çok fazla dosya içeriyor.").to_owned());
   }
   let mut out = Vec::new();
   for (key, content) in files {
      if !allowed(key) {
         return Err(tf("Yedekte geçersiz bir dosya adı var: {}", &[key]));
      }
      let text = content
         .as_str()
         .ok_or_else(|| tf("Yedekteki {} dosyasının içeriği metin değil.", &[key]))?;
      if text.len() > MAX_FILE {
         return Err(tf("Yedekteki {} dosyası çok büyük.", &[key]));
      }
      if is_json_file(key) && serde_json::from_str::<Value>(text).is_err() {
         return Err(tf("Yedekteki {} dosyası bozuk.", &[key]));
      }
      out.push((key.clone(), text.to_owned()));
   }
   Ok(out)
}

/// Writes `files` over the settings in `home`, after saving the current ones
/// to `home/backups`. Nothing is written when the current settings can't be
/// saved first.
pub fn restore(home: &Path, text: &str) -> Result<Restored, String> {
   restore_with(home, text, false)
}

/// What a cloud backup may change on this computer: never the launcher's
/// config, never the private flags in `plugins.json` (this computer's own
/// stay), and never the message log (this computer's own stays).
fn for_cloud(home: &Path, files: Vec<(String, String)>) -> Vec<(String, String)> {
   let local = |name: &str| {
      fs::read_to_string(home.join(name))
         .ok()
         .and_then(|text| serde_json::from_str::<Value>(&text).ok())
         .and_then(|value| value.as_object().cloned())
   };
   files
      .into_iter()
      .filter(|(key, _)| !LOCAL_ONLY.contains(&key.as_str()))
      .filter_map(|(key, text)| {
         let keep = |value: Option<&Map<String, Value>>, names: &[&str], from: &mut Map<String, Value>| {
            for name in names {
               match value.and_then(|own| own.get(*name)) {
                  Some(own) => from.insert((*name).to_owned(), own.clone()),
                  None => from.remove(*name),
               };
            }
         };
         let names: &[&str] = match key.as_str() {
            "plugins.json" => &PRIVATE_FLAGS,
            LOGGER_FILE => &[LOGGER_LOG],
            _ => return Some((key, text)),
         };
         let Value::Object(mut incoming) = serde_json::from_str::<Value>(&text).ok()? else {
            return None;
         };
         keep(local(&key).as_ref(), names, &mut incoming);
         let text = serde_json::to_string(&Value::Object(incoming)).ok()?;
         Some((key, text))
      })
      .collect()
}

/// [`restore`], for a backup that came from the cloud when `cloud` is set.
/// How many of the settings saved before a restore are kept, newest first.
const KEEP_BEFORE_RESTORE: usize = 10;

/// Removes all but the newest [`KEEP_BEFORE_RESTORE`] `before-restore-*.json`
/// files in `backups`, so restores don't pile them up. Other files there,
/// the user's own, are left alone.
fn prune_before_restore(backups: &Path) {
   let Ok(entries) = fs::read_dir(backups) else {
      return;
   };
   let mut saved: Vec<(u64, std::path::PathBuf)> = entries
      .flatten()
      .filter_map(|entry| {
         let name = entry.file_name().to_string_lossy().into_owned();
         let stamp = name.strip_prefix("before-restore-")?.strip_suffix(".json")?.parse().ok()?;
         Some((stamp, entry.path()))
      })
      .collect();
   saved.sort_unstable_by(|a, b| b.0.cmp(&a.0));
   for (_, path) in saved.into_iter().skip(KEEP_BEFORE_RESTORE) {
      let _ = fs::remove_file(path);
   }
}

pub fn restore_with(home: &Path, text: &str, cloud: bool) -> Result<Restored, String> {
   let mut files = parse(text)?;
   if cloud {
      files = for_cloud(home, files);
      if files.is_empty() {
         return Err(t("Yedek boş.").to_owned());
      }
   }
   let backups = home.join("backups");
   let saved_to = backups.join(format!("before-restore-{}.json", now()));
   // With no settings yet there is nothing to lose.
   if let Ok(current) = export(home) {
      fs::create_dir_all(&backups)
         .and_then(|()| fs::write(&saved_to, current))
         .map_err(|err| tf("Mevcut ayarlar yedeklenemedi, geri yükleme iptal edildi: {}", &[&err]))?;
      prune_before_restore(&backups);
   }
   let mut launcher_conf = None;
   for (key, content) in &files {
      let path = home.join(key);
      if let Some(parent) = path.parent() {
         fs::create_dir_all(parent).map_err(|err| tf("{} yazılamadı: {}", &[key, &err]))?;
      }
      // Written aside and moved, so a crash never leaves a half-written file.
      let tmp = path.with_extension("restore.tmp");
      fs::write(&tmp, content)
         .and_then(|()| fs::rename(&tmp, &path))
         .map_err(|err| tf("{} yazılamadı: {}", &[key, &err]))?;
      if key == LAUNCHER_CONF {
         launcher_conf = Some(content.clone());
      }
   }
   Ok(Restored {
      files: files.len(),
      launcher_conf,
      saved_to: saved_to.display().to_string(),
   })
}

#[cfg(test)]
mod tests {
   use std::sync::atomic::{
      AtomicU32,
      Ordering,
   };

   use super::*;

   fn temp() -> std::path::PathBuf {
      static NEXT: AtomicU32 = AtomicU32::new(0);
      let dir = std::env::temp_dir().join(format!(
         "fourcord-backup-test-{}-{}",
         std::process::id(),
         NEXT.fetch_add(1, Ordering::Relaxed)
      ));
      fs::create_dir_all(&dir).unwrap();
      dir
   }

   #[test]
   fn only_the_newest_saved_settings_are_kept() {
      let backups = temp();
      for stamp in 1..=13 {
         fs::write(backups.join(format!("before-restore-{stamp}.json")), "{}").unwrap();
      }
      fs::write(backups.join("my-own.json"), "{}").unwrap();
      prune_before_restore(&backups);
      assert!(!backups.join("before-restore-3.json").exists());
      assert!(backups.join("before-restore-4.json").exists());
      assert!(backups.join("before-restore-13.json").exists());
      assert!(backups.join("my-own.json").exists());
      let _ = fs::remove_dir_all(&backups);
   }

   fn seed(home: &Path) {
      fs::write(home.join("launcher.conf"), "auto_start=false\n").unwrap();
      fs::write(home.join("plugins.json"), r#"{"a":true}"#).unwrap();
      fs::create_dir_all(home.join("storage")).unwrap();
      fs::write(home.join("storage").join("a.json"), r#"{"x":1}"#).unwrap();
      fs::create_dir_all(home.join("themes")).unwrap();
      fs::write(home.join("themes").join("mine.theme.css"), "body{}").unwrap();
   }

   #[test]
   fn a_backup_restores_what_it_held() {
      let (from, to) = (temp(), temp());
      seed(&from);
      let text = export(&from).unwrap();
      let restored = restore(&to, &text).unwrap();
      assert_eq!(restored.files, 4);
      assert_eq!(restored.launcher_conf.as_deref(), Some("auto_start=false\n"));
      assert_eq!(fs::read_to_string(to.join("plugins.json")).unwrap(), r#"{"a":true}"#);
      assert_eq!(fs::read_to_string(to.join("themes").join("mine.theme.css")).unwrap(), "body{}");
   }

   #[test]
   fn a_restore_saves_the_current_settings_first() {
      let (from, to) = (temp(), temp());
      seed(&from);
      fs::write(to.join("plugins.json"), r#"{"old":true}"#).unwrap();
      let restored = restore(&to, &export(&from).unwrap()).unwrap();
      let saved = fs::read_to_string(&restored.saved_to).unwrap();
      assert!(saved.contains("old"));
   }

   #[test]
   fn files_that_are_not_backups_are_refused() {
      assert!(parse("not json").is_err());
      assert!(parse(r#"{"format":"other","version":1,"files":{}}"#).is_err());
      assert!(parse(r#"{"format":"fourcord-backup","version":9,"files":{"plugins.json":"{}"}}"#).is_err());
      assert!(parse(r#"{"format":"fourcord-backup","files":{"plugins.json":"{}"}}"#).is_err());
      assert!(parse(r#"{"format":"fourcord-backup","version":1,"files":{}}"#).is_err());
   }

   #[test]
   fn names_outside_the_settings_are_refused() {
      for key in [
         "../plugins.json",
         "themes/../x.css",
         "themes/a/b.css",
         "storage/x.txt",
         "plugins/evil.wasm",
         "C:/x.json",
         "storage/..json",
         "themes/.hidden",
      ] {
         assert!(!allowed(key), "{key}");
      }
      assert!(allowed("storage/a.json"));
      assert!(allowed("themes/mine.theme.css"));
   }

   fn files_of(text: &str) -> Map<String, Value> {
      serde_json::from_str::<Value>(text).unwrap()["files"].as_object().unwrap().clone()
   }

   fn seed_cloud(home: &Path) {
      seed(home);
      fs::write(
         home.join("plugins.json"),
         r#"{"enabled":["a"],"staff":true,"remote_shell":true,"settings":{"p":{"mode":"x","apiKey":"k","hidden":"s"}}}"#,
      )
      .unwrap();
      fs::write(
         home.join("storage").join("message-logger.json"),
         r#"{"log":[{"id":"1","content":"private"}],"keep":1}"#,
      )
      .unwrap();
   }

   #[test]
   fn the_cloud_leaves_out_what_must_stay_here() {
      let home = temp();
      seed_cloud(&home);
      let secrets = vec![("p".to_owned(), "hidden".to_owned())];
      let text = export_with(&home, &Options::cloud(false, secrets.clone())).unwrap();
      assert!(!text.contains("private"));
      let files = files_of(&text);
      assert!(!files.contains_key("launcher.conf"));
      assert!(files.keys().all(|key| !key.starts_with("storage/")));
      let choices: Value = serde_json::from_str(files["plugins.json"].as_str().unwrap()).unwrap();
      assert!(choices.get("staff").is_none() && choices.get("remote_shell").is_none());
      assert_eq!(choices["settings"]["p"]["mode"], "x");
      assert!(choices["settings"]["p"].get("apiKey").is_none());
      assert!(choices["settings"]["p"].get("hidden").is_none());
      assert!(files.contains_key("themes/mine.theme.css"));
      assert!(!text.contains('\n'), "cloud backups are written compact");
   }

   #[test]
   fn plugin_data_goes_up_only_when_asked_and_never_the_message_log() {
      let home = temp();
      seed_cloud(&home);
      let text = export_with(&home, &Options::cloud(true, Vec::new())).unwrap();
      assert!(!text.contains("private"), "{text}");
      let files = files_of(&text);
      assert!(files.contains_key("storage/a.json"));
      let logger: Value = serde_json::from_str(files["storage/message-logger.json"].as_str().unwrap()).unwrap();
      assert!(logger.get("log").is_none());
      assert_eq!(logger["keep"], 1);

      // With nothing but the log in it, the file is not sent at all.
      fs::write(home.join("storage").join("message-logger.json"), r#"{"log":[1]}"#).unwrap();
      let text = export_with(&home, &Options::cloud(true, Vec::new())).unwrap();
      assert!(!files_of(&text).contains_key("storage/message-logger.json"));
      assert!(!text.contains("message-logger"));
   }

   #[test]
   fn the_whole_settings_file_is_unchanged() {
      let home = temp();
      seed_cloud(&home);
      let files = files_of(&export(&home).unwrap());
      assert!(files.contains_key("launcher.conf"));
      assert!(files["plugins.json"].as_str().unwrap().contains("remote_shell"));
      assert!(files["storage/message-logger.json"].as_str().unwrap().contains("private"));
   }

   #[test]
   fn the_fingerprint_follows_the_files_not_the_clock() {
      let home = temp();
      seed(&home);
      let options = Options::cloud(true, Vec::new());
      let first = export_with(&home, &options).unwrap();
      let again = export_with(&home, &options).unwrap();
      assert_eq!(fingerprint(&first), fingerprint(&again));
      assert!(fingerprint(&first).is_some());
      fs::write(home.join("plugins.json"), r#"{"a":false}"#).unwrap();
      assert_ne!(fingerprint(&first), fingerprint(&export_with(&home, &options).unwrap()));
      assert_eq!(fingerprint("not json"), None);
   }

   #[test]
   fn a_cloud_restore_keeps_this_computers_private_state() {
      let (from, to) = (temp(), temp());
      seed_cloud(&from);
      fs::write(from.join("launcher.conf"), "developer_mode=true\n").unwrap();
      let text = export_with(&from, &Options::cloud(true, Vec::new())).unwrap();
      // A hostile or older file may carry what the client leaves out.
      let mut doc: Value = serde_json::from_str(&text).unwrap();
      doc["files"]["launcher.conf"] = Value::String("developer_mode=true\n".to_owned());
      doc["files"]["plugins.json"] =
         Value::String(r#"{"enabled":["a"],"staff":true,"remote_shell":true}"#.to_owned());
      doc["files"]["storage/message-logger.json"] = Value::String(r#"{"log":["theirs"],"keep":2}"#.to_owned());
      fs::write(to.join("launcher.conf"), "developer_mode=false\n").unwrap();
      fs::write(to.join("plugins.json"), r#"{"remote_shell":false}"#).unwrap();
      fs::create_dir_all(to.join("storage")).unwrap();
      fs::write(to.join("storage").join("message-logger.json"), r#"{"log":["mine"]}"#).unwrap();

      let restored = restore_with(&to, &doc.to_string(), true).unwrap();
      assert!(restored.launcher_conf.is_none());
      assert_eq!(fs::read_to_string(to.join("launcher.conf")).unwrap(), "developer_mode=false\n");
      let choices: Value = serde_json::from_str(&fs::read_to_string(to.join("plugins.json")).unwrap()).unwrap();
      assert_eq!(choices["remote_shell"], false);
      assert!(choices.get("staff").is_none());
      assert_eq!(choices["enabled"][0], "a");
      let logger: Value =
         serde_json::from_str(&fs::read_to_string(to.join("storage").join("message-logger.json")).unwrap()).unwrap();
      assert_eq!(logger["log"][0], "mine");
      assert_eq!(logger["keep"], 2);
   }

   #[test]
   fn secret_looking_names_are_caught() {
      for name in ["apiKey", "API_KEY", "authToken", "webhook-secret", "Password"] {
         assert!(secret_name(name), "{name}");
      }
      assert!(!secret_name("mode"));
   }

   #[test]
   fn a_broken_file_leaves_the_settings_alone() {
      let home = temp();
      fs::write(home.join("plugins.json"), r#"{"keep":true}"#).unwrap();
      let bad = r#"{"format":"fourcord-backup","version":1,"files":{"plugins.json":"{not json"}}"#;
      assert!(restore(&home, bad).is_err());
      assert_eq!(fs::read_to_string(home.join("plugins.json")).unwrap(), r#"{"keep":true}"#);
      assert!(!home.join("backups").exists());
   }
}
