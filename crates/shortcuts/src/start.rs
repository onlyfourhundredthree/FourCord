//! How a shortcut's or a `Run` value's command starts Discord.
//!
//! A channel install's shortcuts and `Run` value name the stub beside
//! `Update.exe` (`DiscordPTB\DiscordPTB.exe --processStart DiscordPTB.exe`),
//! which starts the newest build without FourCord.

use std::path::{
   Path,
   PathBuf,
};

use crate::{
   install,
   same_path,
};

/// How a command starts Discord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
   /// Phoenix's executable in the build folder; its arguments are Discord's.
   Client,
   /// The channel's stub or `Update.exe --processStart`, whose arguments are
   /// the updater's.
   Stub,
}

/// The stub beside `Update.exe` in `root`, by the name Discord gave it.
#[must_use]
pub fn stub(root: &Path) -> Option<&'static str> {
   install::CLIENTS
      .iter()
      .copied()
      .find(|name| root.join(name).is_file())
}

/// Whether `exe` with `args` starts the Discord in `app`.
#[must_use]
pub fn starts(app: &Path, exe: &Path, args: &str) -> Option<Start> {
   if install::is_client(app, exe) {
      return Some(Start::Client);
   }
   let root = crate::channel::root(app)?;
   if !exe.parent().is_some_and(|dir| same_path(dir, root)) {
      return None;
   }
   let name = exe.file_name()?;
   if name.eq_ignore_ascii_case("Update.exe") {
      // `Update.exe --uninstall` and friends stay Discord's.
      return args
         .to_ascii_lowercase()
         .contains("--processstart")
         .then_some(Start::Stub);
   }
   install::CLIENTS
      .iter()
      .any(|client| name.eq_ignore_ascii_case(client))
      .then_some(Start::Stub)
}

/// Whether the updater's `args` ask Discord to start hidden.
#[must_use]
pub fn minimized(args: &str) -> bool {
   let args = args.to_ascii_lowercase();
   args.contains("--start-inactive") || args.contains("--start-minimized")
}

/// The launcher's arguments for a start that ran `args`.
#[must_use]
pub fn launcher_args(start: Start, args: &str) -> String {
   match start {
      Start::Client => args.to_owned(),
      Start::Stub if minimized(args) => "-- --start-minimized".to_owned(),
      Start::Stub => String::new(),
   }
}

/// Where a shortcut to the launcher goes back to: the channel's stub with
/// its `--processStart`, else Phoenix's executable.
#[must_use]
pub fn discord_target(app: &Path) -> (PathBuf, String) {
   if let Some(root) = crate::channel::root(app)
      && let Some(stub) = stub(root)
   {
      return (root.join(stub), format!("--processStart {stub}"));
   }
   (
      install::client(app).unwrap_or_else(|| app.join("Discord.exe")),
      String::new(),
   )
}

/// Lowercased letters and digits only, so `Discord PTB` is `DiscordPTB`.
fn squash(name: &str) -> String {
   name
      .trim_end_matches(".lnk")
      .trim_end_matches(".exe")
      .chars()
      .filter(|c| c.is_alphanumeric())
      .flat_map(char::to_lowercase)
      .collect()
}

/// The install whose channel folder is named `name` (`Discord`,
/// `DiscordPTB`, a shortcut's or a `Run` value's name).
#[must_use]
pub fn owner_by_name<'a>(installs: &'a [PathBuf], name: &str) -> Option<&'a Path> {
   let name = squash(name);
   installs.iter().map(PathBuf::as_path).find(|app| {
      crate::channel::root(app)
         .and_then(Path::file_name)
         .and_then(std::ffi::OsStr::to_str)
         .is_some_and(|dir| squash(dir) == name)
   })
}

/// The install whose channel folder holds `path`.
#[must_use]
pub fn owner_of_path<'a>(installs: &'a [PathBuf], path: &Path) -> Option<&'a Path> {
   let path = path.to_string_lossy().to_ascii_lowercase().replace('/', "\\");
   installs.iter().map(PathBuf::as_path).find(|app| {
      let root = install::saved_path(app)
         .to_string_lossy()
         .to_ascii_lowercase();
      path.strip_prefix(root.trim_end_matches('\\'))
         .is_some_and(|rest| rest.starts_with('\\'))
   })
}

#[cfg(test)]
mod tests {
   use std::fs;

   use super::*;

   #[test]
   fn tells_how_a_command_starts_discord() {
      let root = std::env::temp_dir().join(format!("fourcord-start-{}", std::process::id()));
      let _ = fs::remove_dir_all(&root);
      let app = root.join("phoenix-2.0.101505");
      fs::create_dir_all(&app).unwrap();
      fs::write(root.join("Update.exe"), b"MZ").unwrap();
      fs::write(root.join("DiscordPTB.exe"), b"MZ").unwrap();
      fs::write(app.join("DiscordPTB.exe"), b"MZ").unwrap();
      let update = root.join("Update.exe");
      assert_eq!(starts(&app, &app.join("DiscordPTB.exe"), ""), Some(Start::Client));
      assert_eq!(starts(&app, &root.join("DiscordPTB.exe"), ""), Some(Start::Stub));
      assert_eq!(starts(&app, &update, "--processStart DiscordPTB.exe"), Some(Start::Stub));
      assert_eq!(starts(&app, &update, "--uninstall"), None);
      assert_eq!(starts(&app, Path::new(r"C:\Other\Discord.exe"), ""), None);
      let hidden = "--processStart x --process-start-args \"--start-inactive\"";
      assert_eq!(launcher_args(Start::Stub, hidden), "-- --start-minimized");
      assert_eq!(launcher_args(Start::Client, "--y"), "--y");
      let installs = vec![app.clone()];
      assert_eq!(owner_of_path(&installs, &root.join("DiscordPTB.exe")), Some(app.as_path()));
      assert_eq!(owner_of_path(&installs, Path::new(r"C:\Other\Discord.exe")), None);
      let ptb = root.file_name().unwrap().to_str().unwrap().to_owned();
      assert_eq!(owner_by_name(&installs, &format!("{ptb}.lnk")), Some(app.as_path()));
      assert_eq!(squash("Discord PTB.lnk"), "discordptb");
      fs::remove_dir_all(root).unwrap();
   }
}
