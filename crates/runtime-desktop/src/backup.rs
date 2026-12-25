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
/// Which plugins `home/plugins` holds, by name only: a backup never carries
/// plugin code. A restore puts back the ones this loader has a built-in copy
/// of, so a data move that loses the folder doesn't uninstall them all.
const INSTALLED: &str = "installed.json";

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
   if ROOT_FILES.contains(&key) || key == INSTALLED {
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
   key == "plugins.json" || key == "themes.json" || key == INSTALLED || key.starts_with("storage/")
}

/// A name the runtime takes as a plugin's: letters, digits, `-` and `_`.
fn plugin_name(name: &str) -> bool {
   !name.is_empty()
      && name.len() <= 128
      && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The plugins installed in `home/plugins`, sorted, as [`INSTALLED`]'s text.
fn installed(home: &Path) -> Option<String> {
   let mut names: Vec<String> = fs::read_dir(home.join("plugins"))
      .ok()?
      .flatten()
      .filter(|entry| entry.path().is_file())
      .filter_map(|entry| {
         let path = entry.path();
         let ext = path.extension()?.to_str()?;
         if !matches!(ext, "js" | "wasm") {
            return None;
         }
         let stem = path.file_stem()?.to_str()?;
         plugin_name(stem).then(|| stem.to_owned())
      })
      .collect();
   names.sort_unstable();
   names.dedup();
   if names.is_empty() {
      return None;
   }
   serde_json::to_string(&names).ok()
}

/// Puts back each plugin `list` names that `home/plugins` lacks and this
/// loader has a built-in copy of. The rest (community plugins, ones this
/// loader no longer ships) are only logged: they come from the store again.
fn reinstall(home: &Path, list: &str) -> usize {
   let names: Vec<String> = serde_json::from_str(list).unwrap_or_default();
   let dir = home.join("plugins");
   let mut put_back = 0;
   for name in names.iter().filter(|name| plugin_name(name)) {
      if dir.join(format!("{name}.js")).is_file() || dir.join(format!("{name}.wasm")).is_file() {
         continue;
      }
      let source = phoenix_runtime::official::built_in(name)
         .then(|| phoenix_runtime::official::compiled(name))
         .flatten();
      let Some(source) = source else {
         log::info!("settings: {name} was installed but has no built-in copy; install it from the store again");
         continue;
      };
      let path = dir.join(format!("{name}.js"));
      let tmp = path.with_extension("restore.tmp");
      let written = fs::create_dir_all(&dir)
         .and_then(|()| fs::write(&tmp, source))
         .and_then(|()| fs::rename(&tmp, &path));
      match written {
         Ok(()) => put_back += 1,
         Err(err) => log::warn!("settings: couldn't put back {name}: {err}"),
      }
   }
   if put_back > 0 {
      log::info!("settings: put back {put_back} installed plugins from their built-in copies");
   }
   put_back
}

fn now() -> u64 {
   SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |since| since.as_secs())
}

fn read_file(path: &Path) -> Option<String> {
   fs::read_to_string(path).ok().filter(|text| text.len() <= MAX_FILE)
}

/// The settings in `home` as a backup file's text, whole: what the user keeps
/// in a file of their own.
pub fn export(home: &Path) -> Result<String, String> {
   // Plugin storage written behind its plugin reaches the files read here.
   phoenix_runtime::flush_storage();
   let mut files = Map::new();
   let mut add = |key: String, text: Option<String>| {
      if let Some(text) = text
         && files.len() < MAX_FILES
      {
         files.insert(key, Value::String(text));
      }
   };
   for name in ROOT_FILES {
      add(name.to_owned(), read_file(&home.join(name)));
   }
   for folder in FOLDERS {
      let Ok(entries) = fs::read_dir(home.join(folder)) else {
         continue;
      };
      for entry in entries.flatten() {
         let name = entry.file_name().to_string_lossy().into_owned();
         let key = format!("{folder}/{name}");
         if entry.path().is_file() && allowed(&key) {
            add(key, read_file(&entry.path()));
         }
      }
   }
   add(INSTALLED.to_owned(), installed(home));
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
   serde_json::to_string_pretty(&value).map_err(|err| tf("Yedek oluşturulamadı: {}", &[&err]))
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

/// Writes `files` over the settings in `home`, after saving the current ones
/// to `home/backups`. Nothing is written when the current settings can't be
/// saved first.
pub fn restore(home: &Path, text: &str) -> Result<Restored, String> {
   let files = parse(text)?;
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
      if key == INSTALLED {
         reinstall(home, content);
         continue;
      }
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
   fn a_backup_names_the_installed_plugins_without_their_code() {
      let home = temp();
      let plugins = home.join("plugins");
      fs::create_dir_all(&plugins).unwrap();
      fs::write(plugins.join("message-logger.js"), "code").unwrap();
      fs::write(plugins.join("mine.wasm"), b"\0asm").unwrap();
      fs::write(plugins.join("notes.txt"), "not a plugin").unwrap();
      let files = parse(&export(&home).unwrap()).unwrap();
      let listed = files.iter().find(|(key, _)| key == INSTALLED).map(|(_, text)| text.as_str());
      assert_eq!(listed, Some(r#"["message-logger","mine"]"#));
      assert!(files.iter().all(|(key, _)| !key.starts_with("plugins/")));
      let _ = fs::remove_dir_all(&home);
   }

   #[test]
   fn a_restore_puts_back_the_built_in_plugins_it_names() {
      let id = "message-logger";
      let built_in = phoenix_runtime::official::compiled(id).expect("message-logger is built in");
      let home = temp();
      let plugins = home.join("plugins");
      fs::create_dir_all(&plugins).unwrap();
      fs::write(plugins.join("platform-indicators.js"), "kept").unwrap();
      let text = format!(
         r#"{{"format":"{FORMAT}","version":{VERSION},"files":{{"{INSTALLED}":"[\"{id}\",\"platform-indicators\",\"someones-own\"]"}}}}"#
      );
      restore(&home, &text).unwrap();
      assert_eq!(fs::read_to_string(plugins.join(format!("{id}.js"))).unwrap(), built_in);
      // One already there is left as it is; one with no built-in copy is not made up.
      assert_eq!(fs::read_to_string(plugins.join("platform-indicators.js")).unwrap(), "kept");
      assert!(!plugins.join("someones-own.js").exists());
      assert!(!home.join(INSTALLED).exists());
      let _ = fs::remove_dir_all(&home);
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

   #[test]
   fn the_fingerprint_follows_the_files_not_the_clock() {
      let home = temp();
      seed(&home);
      let first = export(&home).unwrap();
      let again = export(&home).unwrap();
      assert_eq!(fingerprint(&first), fingerprint(&again));
      assert!(fingerprint(&first).is_some());
      fs::write(home.join("plugins.json"), r#"{"a":false}"#).unwrap();
      assert_ne!(fingerprint(&first), fingerprint(&export(&home).unwrap()));
      assert_eq!(fingerprint("not json"), None);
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
