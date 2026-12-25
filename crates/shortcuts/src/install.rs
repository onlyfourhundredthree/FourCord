//! Discord Phoenix installs on this computer: the official installer's
//! `DiscordPhoenix\app` and Discord's channel installs, whose updater adds a
//! `phoenix-<version>` folder per build.

use std::{
   fs,
   path::{
      Path,
      PathBuf,
   },
};

/// Phoenix's executable names before `discord-packaging.json` named it.
/// Package 2.0.2 renamed build 2498's `Discord.exe` to
/// `DiscordDevelopment.exe`.
pub const CLIENTS: [&str; 4] = [
   "Discord.exe",
   "DiscordDevelopment.exe",
   "DiscordCanary.exe",
   "DiscordPTB.exe",
];

/// Where the launcher saves the Discord install it starts, in its home.
pub const DISCORD_FILE: &str = "discord.txt";

/// Whether `path` is Phoenix's executable in `app`, by any of its names.
#[must_use]
pub fn is_client(app: &Path, path: &Path) -> bool {
   let named = path.file_name().is_some_and(|name| {
      CLIENTS.iter().any(|client| name.eq_ignore_ascii_case(client))
         || client(app)
            .and_then(|exe| exe.file_name().map(|exe| exe.eq_ignore_ascii_case(name)))
            .unwrap_or(false)
   });
   named
      && path
         .parent()
         .is_some_and(|dir| dir.as_os_str().eq_ignore_ascii_case(app.as_os_str()))
}

/// Phoenix's executable in `app`: the one its packaging file names, else the
/// higher version of the known names, and the later name on a tie.
#[must_use]
pub fn client(app: &Path) -> Option<PathBuf> {
   packaged(app).or_else(|| {
      CLIENTS
         .iter()
         .map(|name| app.join(name))
         .filter(|exe| exe.is_file())
         .max_by_key(|exe| crate::version_info::of(exe))
   })
}

/// Phoenix's executable in `app`. Electron Discord shares its names, in
/// `app-<version>` and as Squirrel's stub beside `Update.exe`, but keeps its
/// media engine under `modules`, while every Phoenix build (2498 and
/// 100825) has `discord_media.exe` beside the executable.
#[must_use]
pub fn phoenix(app: &Path) -> Option<PathBuf> {
   let marked = app.join("discord_media.exe").is_file()
      || app.join("discord-packaging.json").is_file();
   if !marked || app.join("Update.exe").exists() {
      return None;
   }
   client(app)
}

/// The folder holding Phoenix's executable in `dir`: its `app` for an install
/// folder like the official installer's, `dir` itself, else the current
/// build of a Discord channel install (`%LOCALAPPDATA%\DiscordCanary`).
#[must_use]
pub fn app_in(dir: &Path) -> Option<PathBuf> {
   let app = dir.join("app");
   if phoenix(&app).is_some() {
      Some(app)
   } else if phoenix(dir).is_some() {
      Some(dir.to_owned())
   } else {
      channel_build(dir)
   }
}

/// The newest Phoenix build folder (`phoenix-2.0.101223`) in a channel
/// install. Discord's updater adds a folder per build, so the newest is the
/// one it starts.
fn channel_build(dir: &Path) -> Option<PathBuf> {
   fs::read_dir(dir)
      .ok()?
      .flatten()
      .filter_map(|entry| {
         let version = crate::channel::build_version(entry.file_name().to_str()?)?;
         Some((version, entry.path()))
      })
      .filter(|(_, app)| phoenix(app).is_some())
      .max_by(|a, b| a.0.cmp(&b.0))
      .map(|(_, app)| app)
}

/// Phoenix's data folder for `app`, which holds `store/<account>` and
/// FourCord's home: the channel install's, else the official installer's
/// `%LOCALAPPDATA%\DiscordPhoenix`.
#[must_use]
pub fn data_dir(local: &Path, app: &Path) -> PathBuf {
   crate::channel::data_dir(app).unwrap_or_else(|| local.join("DiscordPhoenix"))
}

/// What to save for `app`: its channel install, whose newest build later
/// starts resolve, else `app` itself.
#[must_use]
pub fn saved_path(app: &Path) -> &Path {
   crate::channel::root(app).unwrap_or(app)
}

/// The Discord install the launcher in `home` saved, while it still holds
/// Phoenix.
#[must_use]
pub fn saved_app(home: &Path) -> Option<PathBuf> {
   let saved = PathBuf::from(fs::read_to_string(home.join(DISCORD_FILE)).ok()?.trim());
   if let Some(app) = app_in(&saved) {
      return Some(app);
   }
   // A saved channel install whose builds can't be listed (Windows lets
   // known files open without list access) stays picked, rather than
   // discovering and launching a different install. Any other saved path
   // without Phoenix falls through to discovery.
   saved.join("Update.exe").is_file().then_some(saved)
}

/// Phoenix installs under `local` and `local\Programs`, picking each
/// channel's newest `phoenix-<version>` directory. The official install comes
/// first.
#[must_use]
pub fn installs(local: &Path) -> Vec<PathBuf> {
   let mut found: Vec<PathBuf> = app_in(&local.join("DiscordPhoenix")).into_iter().collect();
   for root in [local.to_owned(), local.join("Programs")] {
      let Ok(entries) = fs::read_dir(&root) else {
         continue;
      };
      for entry in entries.flatten() {
         let dir = entry.path();
         if let Some(app) = app_in(&dir)
            && !found.contains(&app)
         {
            found.push(app);
         }
      }
   }
   found
}

/// The executable `discord-packaging.json` names, when it is a file in `app`.
fn packaged(app: &Path) -> Option<PathBuf> {
   let json = fs::read_to_string(app.join("discord-packaging.json")).ok()?;
   let (_, rest) = json.split_once("\"runtime_executable\"")?;
   let name = rest
      .trim_start()
      .strip_prefix(':')?
      .trim_start()
      .strip_prefix('"')?;
   let name = &name[..name.find('"')?];
   // A bare file name, so the packaging file can't point outside `app`.
   let exe = app.join(name);
   (Path::new(name).file_name() == Some(name.as_ref()) && exe.is_file()).then_some(exe)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn finds_phoenix_installs_only() {
      let local = std::env::temp_dir().join(format!("fourcord-installs-{}", std::process::id()));
      let official = local.join("DiscordPhoenix").join("app");
      let script = local.join("Programs").join("Discord Phoenix");
      let squirrel = local.join("DiscordCanary");
      let electron = squirrel.join("app-1.0.9200");
      let canary = squirrel.join("phoenix-2.0.101333");
      let older_canary = squirrel.join("phoenix-2.0.100825");
      let partial = squirrel.join("phoenix-2.0.101334.partial");
      let development = local.join("DiscordDevelopment").join("phoenix-2.0.101056");
      let stable = local.join("Discord").join("phoenix-2.0.100825");
      let ptb = local
         .join("Programs")
         .join("DiscordPTB")
         .join("phoenix-2.0.101056");
      for dir in [
         &official,
         &script,
         &electron,
         &canary,
         &older_canary,
         &partial,
         &development,
         &stable,
         &ptb,
      ] {
         fs::create_dir_all(dir).unwrap();
      }
      for exe in [
         official.join("Discord.exe"),
         official.join("discord_media.exe"),
         script.join("DiscordDevelopment.exe"),
         script.join("discord-packaging.json"),
         squirrel.join("DiscordCanary.exe"),
         squirrel.join("Update.exe"),
         electron.join("DiscordCanary.exe"),
         canary.join("DiscordCanary.exe"),
         canary.join("discord-packaging.json"),
         older_canary.join("DiscordCanary.exe"),
         older_canary.join("discord_media.exe"),
         partial.join("DiscordCanary.exe"),
         partial.join("discord_media.exe"),
         development.join("DiscordDevelopment.exe"),
         development.join("discord_media.exe"),
         stable.join("Discord.exe"),
         stable.join("discord_media.exe"),
         ptb.join("DiscordPTB.exe"),
         ptb.join("discord_media.exe"),
      ] {
         fs::write(exe, "").unwrap();
      }
      let mut found = installs(&local);
      assert_eq!(found.first(), Some(&official));
      found.sort_unstable();
      let mut expected = [
         official,
         script,
         canary,
         development,
         stable,
         ptb,
      ];
      expected.sort_unstable();
      assert_eq!(found, expected);
      assert_eq!(phoenix(&electron), None);
      assert_eq!(phoenix(&squirrel), None);
      fs::remove_dir_all(local).unwrap();
   }

   #[test]
   fn finds_channel_installs_newest_build() {
      let local = std::env::temp_dir().join(format!("fourcord-channels-{}", std::process::id()));
      let canary = local.join("DiscordCanary");
      let (old, new) = (canary.join("phoenix-2.0.101209"), canary.join("phoenix-2.0.101223"));
      let electron = canary.join("app-1.0.1413");
      let ptb = local.join("DiscordPTB");
      for dir in [&old, &new, &electron, &ptb.join("app-1.0.1237")] {
         fs::create_dir_all(dir).unwrap();
      }
      for file in [
         canary.join("Update.exe"),
         old.join("DiscordCanary.exe"),
         old.join("discord_media.exe"),
         new.join("DiscordCanary.exe"),
         new.join("discord_media.exe"),
         electron.join("DiscordCanary.exe"),
         ptb.join("Update.exe"),
      ] {
         fs::write(file, "").unwrap();
      }
      // An Electron-only channel (PTB here) holds no Phoenix.
      assert_eq!(installs(&local).first(), Some(&new));
      assert_eq!(app_in(&canary), Some(new.clone()));
      assert_eq!(app_in(&new), Some(new.clone()));
      assert_eq!(crate::channel::root(&new), Some(canary.as_path()));
      assert_eq!(saved_path(&new), canary);
      assert_eq!(data_dir(&local, &new), canary.join("phoenix"));
      assert_eq!(
         data_dir(&local, &local.join(r"DiscordPhoenix\app")),
         local.join("DiscordPhoenix")
      );
      // A partial unpack is not a build.
      fs::create_dir_all(canary.join("phoenix-2.0.101300.partial")).unwrap();
      assert_eq!(app_in(&canary), Some(new));
      // A standalone build named like one, with no updater beside it, is
      // not a channel install: saved as is.
      let lone = local.join("phoenix-2.0.1");
      fs::create_dir_all(&lone).unwrap();
      fs::write(lone.join("DiscordCanary.exe"), "").unwrap();
      fs::write(lone.join("discord_media.exe"), "").unwrap();
      assert_eq!(crate::channel::root(&lone), None);
      assert_eq!(saved_path(&lone), lone);
      fs::remove_dir_all(local).unwrap();
   }

   #[test]
   fn follows_an_update_to_the_highest_ready_build() {
      let local = std::env::temp_dir().join(format!("fourcord-update-{}", std::process::id()));
      let _ = fs::remove_dir_all(&local);
      let root = local.join("Discord");
      fs::create_dir_all(&root).unwrap();
      fs::write(root.join("Update.exe"), "").unwrap();
      let build = |name: &str, ready: bool| {
         let dir = root.join(name);
         fs::create_dir_all(&dir).unwrap();
         if ready {
            fs::write(dir.join("Discord.exe"), "").unwrap();
            fs::write(dir.join("discord_media.exe"), "").unwrap();
         }
         dir
      };
      let old = build("phoenix-2.0.99999", true);
      assert_eq!(app_in(&root), Some(old.clone()));
      // Versions compare per number, not as text: 101652 is above 99999.
      let new = build("phoenix-2.0.101652", true);
      assert_eq!(app_in(&root), Some(new.clone()));
      // A pending update still unpacking has no executable yet, so the launch
      // keeps starting the build that runs.
      build("phoenix-2.0.101700", false);
      assert_eq!(app_in(&root), Some(new.clone()));
      // The saved install is the channel's root, so it follows each update.
      assert_eq!(saved_path(&new), root);
      assert_eq!(app_in(saved_path(&new)), Some(new));
      // Discord's updater removes the old build after the switch.
      fs::remove_dir_all(&old).unwrap();
      assert!(app_in(&root).is_some());
      fs::remove_dir_all(local).unwrap();
   }

   #[test]
   fn reads_the_saved_install() {
      let home = std::env::temp_dir().join(format!("fourcord-saved-{}", std::process::id()));
      let _ = fs::remove_dir_all(&home);
      fs::create_dir_all(&home).unwrap();
      assert_eq!(saved_app(&home), None);
      let root = home.join("DiscordPTB");
      let build = root.join("phoenix-2.0.101");
      fs::create_dir_all(&build).unwrap();
      fs::write(root.join("Update.exe"), "").unwrap();
      fs::write(home.join(DISCORD_FILE), format!("{}\n", root.display())).unwrap();
      // A channel install with no build yet stays picked.
      assert_eq!(saved_app(&home), Some(root));
      fs::write(build.join("DiscordPTB.exe"), "").unwrap();
      fs::write(build.join("discord_media.exe"), "").unwrap();
      assert_eq!(saved_app(&home), Some(build));
      fs::remove_dir_all(home).unwrap();
   }
}
