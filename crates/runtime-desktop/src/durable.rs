//! Keeps FourCord's settings when the folder they live in goes away.
//!
//! They live beside Discord's data, which survives FourCord being removed but
//! not Discord being removed, and which Discord itself moved once (build
//! 101652's `<Root>-PhoenixData`), leaving the newest settings in the old
//! place. So:
//!
//! - every change is mirrored, as a backup file ([`crate::backup`]), to
//!   `%APPDATA%\FourCord\settings\<data folder>.json`, which neither
//!   uninstaller touches;
//! - before anything reads the settings, a home without any takes them from
//!   the folder Discord left behind or from that mirror, and a home with older
//!   ones than that left-behind folder takes those once.
//!
//! Only a new Windows loses the mirror too; the cloud backup covers that.

use std::{
   fs,
   path::{
      Path,
      PathBuf,
   },
   time::{
      Duration,
      SystemTime,
   },
};

/// The file whose time says how new a home's settings are.
const STAMP: &str = "plugins.json";
/// Notes which left-behind folder a home already took settings from.
const ADOPTED: &str = "adopted-from.txt";
/// How often the mirror is brought up to date.
const MIRROR_EVERY: Duration = Duration::from_secs(60);

fn modified(path: &Path) -> Option<SystemTime> {
   fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// The data folder's name, like `Discord-PhoenixData`, which tells channels
/// apart in the mirror.
fn data_name(home: &Path) -> Option<String> {
   Some(home.parent()?.file_name()?.to_string_lossy().into_owned())
}

/// Where `home`'s settings are mirrored.
#[cfg(windows)]
fn mirror_path(home: &Path) -> Option<PathBuf> {
   let roaming = std::env::var_os("APPDATA").filter(|dir| !dir.is_empty())?;
   let name = data_name(home)?;
   Some(PathBuf::from(roaming).join("FourCord").join("settings").join(format!("{name}.json")))
}

#[cfg(not(windows))]
fn mirror_path(home: &Path) -> Option<PathBuf> {
   let base = std::env::var_os("XDG_CONFIG_HOME")
      .filter(|dir| !dir.is_empty())
      .map(PathBuf::from)
      .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
   let name = data_name(home)?;
   Some(base.join("fourcord-settings").join(format!("{name}.json")))
}

/// FourCord homes Discord's data move left behind for `home`
/// (`<Root>-PhoenixData\fourcord`): the old `<Root>\phoenix\fourcord`, and the
/// ones in folders it set aside as `<Root>-PhoenixData.unmerged[-N]`.
fn left_behind(home: &Path) -> Vec<PathBuf> {
   let Some(data) = home.parent() else {
      return Vec::new();
   };
   let Some(name) = data.file_name().map(|name| name.to_string_lossy().into_owned()) else {
      return Vec::new();
   };
   let Some(root_name) = name.strip_suffix("-PhoenixData") else {
      return Vec::new();
   };
   let Some(parent) = data.parent() else {
      return Vec::new();
   };
   let mut found = vec![parent.join(root_name).join("phoenix").join("fourcord")];
   let set_aside = format!("{name}.unmerged");
   if let Ok(entries) = fs::read_dir(parent) {
      for entry in entries.flatten() {
         if entry.file_name().to_string_lossy().starts_with(&set_aside) {
            found.push(entry.path().join("fourcord"));
         }
      }
   }
   found.retain(|dir| dir.join(STAMP).is_file());
   found
}

/// What a home took settings from: the folder and its stamp's time.
fn mark(dir: &Path) -> String {
   let time = modified(&dir.join(STAMP))
      .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
      .map_or(0, |time| time.as_secs());
   format!("{}|{time}", dir.display())
}

/// Fills `home` from the newest settings it is missing, before anything reads
/// them. Runs once at start.
pub fn adopt(home: &Path) {
   let ours = modified(&home.join(STAMP));
   let adopted = fs::read_to_string(home.join(ADOPTED)).unwrap_or_default();
   let newest = left_behind(home)
      .into_iter()
      .filter(|dir| !adopted.lines().any(|line| line == mark(dir)))
      .filter_map(|dir| Some((modified(&dir.join(STAMP))?, dir)))
      .filter(|(time, _)| ours.is_none_or(|ours| *time > ours))
      .max_by_key(|(time, _)| *time);
   if let Some((_, dir)) = newest {
      let restored = crate::backup::export(&dir).and_then(|text| crate::backup::restore(home, &text));
      match restored {
         Ok(restored) => {
            log::info!(
               "settings: took {} files from {}, the ones before went to {}",
               restored.files,
               dir.display(),
               restored.saved_to
            );
            let mut adopted = adopted;
            adopted.push_str(&mark(&dir));
            adopted.push('\n');
            let _ = fs::write(home.join(ADOPTED), adopted);
         },
         Err(err) => log::warn!("settings: couldn't take them from {}: {err}", dir.display()),
      }
      return;
   }
   if ours.is_some() {
      return;
   }
   let Some(mirror) = mirror_path(home) else {
      return;
   };
   let Ok(text) = fs::read_to_string(&mirror) else {
      return;
   };
   match crate::backup::restore(home, &text) {
      Ok(restored) => {
         log::info!("settings: restored {} files from {}", restored.files, mirror.display());
      },
      Err(err) => log::warn!("settings: couldn't restore {}: {err}", mirror.display()),
   }
}

/// Brings the mirror up to date with `home` when its settings changed.
fn mirror(home: &Path, last: &mut Option<String>) {
   let Some(path) = mirror_path(home) else {
      return;
   };
   let Ok(text) = crate::backup::export(home) else {
      return;
   };
   let print = crate::backup::fingerprint(&text);
   if print.is_some() && *last == print {
      return;
   }
   let written = path
      .parent()
      .map_or(Ok(()), fs::create_dir_all)
      .and_then(|()| {
         // Written aside and moved, so the mirror is never half a file.
         let tmp = path.with_extension("json.tmp");
         fs::write(&tmp, &text).and_then(|()| fs::rename(&tmp, &path))
      });
   match written {
      Ok(()) => *last = print,
      Err(err) => log::warn!("settings: couldn't mirror to {}: {err}", path.display()),
   }
}

/// Mirrors `home`'s settings now and then for as long as Discord runs.
pub fn start(home: PathBuf) {
   let _ = std::thread::Builder::new()
      .name("fourcord-settings-mirror".to_owned())
      .spawn(move || {
         let mut last = None;
         loop {
            mirror(&home, &mut last);
            std::thread::sleep(MIRROR_EVERY);
         }
      });
}

#[cfg(test)]
mod tests {
   use super::*;

   fn temp(tag: &str) -> PathBuf {
      let dir = std::env::temp_dir().join(format!("fourcord-durable-{tag}-{}", std::process::id()));
      let _ = fs::remove_dir_all(&dir);
      fs::create_dir_all(&dir).unwrap();
      dir
   }

   #[test]
   fn a_fresh_home_takes_what_the_data_move_left_behind_once() {
      let local = temp("left");
      let old = local.join("Discord").join("phoenix").join("fourcord");
      let home = local.join("Discord-PhoenixData").join("fourcord");
      fs::create_dir_all(&old).unwrap();
      fs::create_dir_all(&home).unwrap();
      fs::write(old.join("plugins.json"), r#"{"enabled":["a"]}"#).unwrap();
      assert_eq!(left_behind(&home), vec![old.clone()]);

      adopt(&home);
      assert_eq!(fs::read_to_string(home.join("plugins.json")).unwrap(), r#"{"enabled":["a"]}"#);

      // Changed here afterwards, the home keeps its own.
      fs::write(home.join("plugins.json"), r#"{"enabled":["b"]}"#).unwrap();
      adopt(&home);
      assert_eq!(fs::read_to_string(home.join("plugins.json")).unwrap(), r#"{"enabled":["b"]}"#);
      let _ = fs::remove_dir_all(&local);
   }

   #[test]
   fn set_aside_folders_count_as_left_behind() {
      let local = temp("unmerged");
      let home = local.join("DiscordCanary-PhoenixData").join("fourcord");
      let aside = local.join("DiscordCanary-PhoenixData.unmerged-2").join("fourcord");
      fs::create_dir_all(&home).unwrap();
      fs::create_dir_all(&aside).unwrap();
      fs::write(aside.join("plugins.json"), "{}").unwrap();
      assert_eq!(left_behind(&home), vec![aside]);
      // An old-layout home has nothing left behind.
      assert!(left_behind(&local.join("Discord").join("phoenix").join("fourcord")).is_empty());
      let _ = fs::remove_dir_all(&local);
   }
}
