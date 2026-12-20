//! What starts Discord besides the launcher: its shortcuts and its
//! start-at-login entry. A channel install's shortcuts and `Run` value name
//! the stub beside `Update.exe` (`DiscordPTB\DiscordPTB.exe --processStart
//! DiscordPTB.exe`), which starts the newest build without FourCord. Like
//! Vencord, FourCord should come up however Discord starts, so these are
//! pointed at the launcher, and back at Discord when FourCord is removed.

use std::{
   ffi::OsString,
   os::windows::ffi::{
      OsStrExt as _,
      OsStringExt as _,
   },
   path::{
      Path,
      PathBuf,
   },
   ptr,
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
pub fn stub(root: &Path) -> Option<&'static str> {
   crate::discord::CLIENTS
      .iter()
      .copied()
      .find(|name| root.join(name).is_file())
}

fn same(left: &Path, right: &Path) -> bool {
   left.as_os_str().eq_ignore_ascii_case(right.as_os_str())
}

/// Whether `exe` with `args` starts the Discord in `app`.
pub fn starts(app: &Path, exe: &Path, args: &str) -> Option<Start> {
   if crate::discord::is_client(app, exe) {
      return Some(Start::Client);
   }
   let root = crate::channel::root(app)?;
   if !exe.parent().is_some_and(|dir| same(dir, root)) {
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
   crate::discord::CLIENTS
      .iter()
      .any(|client| name.eq_ignore_ascii_case(client))
      .then_some(Start::Stub)
}

/// Whether the updater's `args` ask Discord to start hidden.
pub fn minimized(args: &str) -> bool {
   let args = args.to_ascii_lowercase();
   args.contains("--start-inactive") || args.contains("--start-minimized")
}

/// The launcher's arguments for a start that ran `args`.
pub fn launcher_args(start: Start, args: &str) -> String {
   match start {
      Start::Client => args.to_owned(),
      Start::Stub if minimized(args) => "-- --start-minimized".to_owned(),
      Start::Stub => String::new(),
   }
}

/// A `Run` command split into its executable and the rest.
fn split(command: &str) -> (&str, &str) {
   let command = command.trim_start();
   if let Some(rest) = command.strip_prefix('"') {
      return match rest.find('"') {
         Some(end) => (&rest[..end], rest[end + 1..].trim_start()),
         None => (rest, ""),
      };
   }
   match command.find(' ') {
      Some(end) => (&command[..end], command[end + 1..].trim_start()),
      None => (command, ""),
   }
}

/// `command` sent through `launcher` when it starts the Discord in `app`.
pub fn reroute(command: &str, app: &Path, launcher: &Path) -> Option<String> {
   let (exe, args) = split(command);
   let start = starts(app, Path::new(exe), args)?;
   Some(with_args(launcher, &launcher_args(start, args)))
}

fn with_args(exe: &Path, args: &str) -> String {
   if args.is_empty() {
      format!("\"{}\"", exe.display())
   } else {
      format!("\"{}\" {args}", exe.display())
   }
}

/// What Discord's own entry for `app` reads, starting it hidden or not, or
/// `None` where nothing but the build folder starts it.
pub fn discord_command(app: &Path, minimized: bool) -> Option<(String, String)> {
   let root = crate::channel::root(app)?;
   let stub = stub(root)?;
   let name = stub.trim_end_matches(".exe").to_owned();
   let mut command = format!("{} --processStart {stub}", with_args(&root.join(stub), ""));
   if minimized {
      command.push_str(" --process-start-args \"--start-inactive\"");
   }
   Some((name, command))
}

/// Where a shortcut to `launcher` goes back to: the channel's stub with its
/// `--processStart`, else Phoenix's executable.
pub fn discord_target(app: &Path) -> (PathBuf, String) {
   if let Some(root) = crate::channel::root(app)
      && let Some(stub) = stub(root)
   {
      return (root.join(stub), format!("--processStart {stub}"));
   }
   (
      crate::discord::client(app).unwrap_or_else(|| app.join("Discord.exe")),
      String::new(),
   )
}

/// `HKEY_CURRENT_USER`, a sign-extended predefined handle.
const HKEY_CURRENT_USER: isize = 0x8000_0001_u32.cast_signed() as isize;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// The launcher's own entry, which FourCord's startup setting writes.
const RUN_VALUE: &str = "FourCord";
const KEY_QUERY_SET: u32 = 0x0001 | 0x0002;
const REG_SZ: u32 = 1;
const ERROR_MORE_DATA: i32 = 234;
const ERROR_NO_MORE_ITEMS: i32 = 259;

#[link(name = "advapi32")]
unsafe extern "system" {
   fn RegOpenKeyExW(
      key: isize,
      sub_key: *const u16,
      options: u32,
      desired: u32,
      result: *mut isize,
   ) -> i32;
   fn RegEnumValueW(
      key: isize,
      index: u32,
      name: *mut u16,
      name_len: *mut u32,
      reserved: *mut u32,
      kind: *mut u32,
      data: *mut u8,
      data_len: *mut u32,
   ) -> i32;
   fn RegSetValueExW(
      key: isize,
      name: *const u16,
      reserved: u32,
      kind: u32,
      data: *const u8,
      len: u32,
   ) -> i32;
   fn RegDeleteValueW(key: isize, name: *const u16) -> i32;
   fn RegCloseKey(key: isize) -> i32;
}

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
   text.as_ref().encode_wide().chain([0]).collect()
}

/// The `Run` key, or another key under `HKEY_CURRENT_USER`, closed on drop.
struct RunKey(isize);

impl RunKey {
   fn open() -> Option<Self> {
      Self::open_at(RUN_KEY)
   }

   fn open_at(sub_key: &str) -> Option<Self> {
      let mut key = 0;
      // SAFETY: a NUL-terminated path and a slot for the handle.
      let status = unsafe {
         RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(sub_key).as_ptr(),
            0,
            KEY_QUERY_SET,
            &raw mut key,
         )
      };
      (status == 0).then_some(Self(key))
   }

   /// Every string value, by name.
   fn values(&self) -> Vec<(String, String)> {
      let mut values = Vec::new();
      let mut index = 0;
      loop {
         let mut name = vec![0u16; 16_384];
         let mut data = vec![0u16; 8_192];
         let mut name_len = 16_384;
         let mut data_len = 16_384;
         let mut kind = 0;
         // SAFETY: buffers of the lengths passed, in units and bytes.
         let status = unsafe {
            RegEnumValueW(
               self.0,
               index,
               name.as_mut_ptr(),
               &raw mut name_len,
               ptr::null_mut(),
               &raw mut kind,
               data.as_mut_ptr().cast(),
               &raw mut data_len,
            )
         };
         index += 1;
         match status {
            0 if kind == REG_SZ => {
               let name = OsString::from_wide(&name[..name_len as usize]);
               let units = &data[..data_len as usize / 2];
               let units = &units[..units.iter().position(|&u| u == 0).unwrap_or(units.len())];
               if let (Ok(name), Ok(command)) =
                  (name.into_string(), String::from_utf16(units))
               {
                  values.push((name, command));
               }
            },
            0 | ERROR_MORE_DATA => {},
            ERROR_NO_MORE_ITEMS => break,
            _ => break,
         }
      }
      values
   }

   fn set(&self, name: &str, command: &str) {
      let data = wide(command);
      // SAFETY: an open key, a NUL-terminated name and data of the length
      // passed, in bytes with its NUL.
      unsafe {
         RegSetValueExW(
            self.0,
            wide(name).as_ptr(),
            0,
            REG_SZ,
            data.as_ptr().cast(),
            u32::try_from(data.len() * 2).unwrap_or(u32::MAX),
         );
      }
   }

   fn delete(&self, name: &str) {
      // SAFETY: an open key and a NUL-terminated name.
      unsafe { RegDeleteValueW(self.0, wide(name).as_ptr()) };
   }
}

impl Drop for RunKey {
   fn drop(&mut self) {
      // SAFETY: opened by `open`, closed once.
      unsafe { RegCloseKey(self.0) };
   }
}

/// Sends Discord's start-at-login entry through `launcher`. Where FourCord's
/// own entry exists, Discord's is removed instead, so login never starts
/// Discord twice.
pub fn route(app: &Path, launcher: &Path) {
   let Some(key) = RunKey::open() else {
      return;
   };
   let values = key.values();
   let ours = values.iter().any(|(name, _)| name.eq_ignore_ascii_case(RUN_VALUE));
   let mut taken = Vec::new();
   for (name, command) in &values {
      if name.eq_ignore_ascii_case(RUN_VALUE) {
         continue;
      }
      if ours && same(Path::new(split(command).0), launcher) {
         key.delete(name);
         continue;
      }
      let Some(rerouted) = reroute(command, app, launcher) else {
         continue;
      };
      if ours || rerouted != *command {
         taken.push((name.clone(), command.clone()));
      }
      if ours {
         key.delete(name);
      } else if rerouted != *command {
         key.set(name, &rerouted);
      }
   }
   if !taken.is_empty() {
      let mut all = read_backup(launcher);
      for entry in taken {
         all.retain(|(name, _)| !name.eq_ignore_ascii_case(&entry.0));
         all.push(entry);
      }
      save_backup(launcher, &all);
   }
}

/// Where Discord's `Run` commands are kept, verbatim, from when 4Cord took
/// them over, so uninstalling gives back exactly what Discord wrote. The
/// launcher and the watcher in Discord (`ui-desktop`'s `claim_startup`) both
/// add to it, as `name|command` lines.
const BACKUP_FILE: &str = "routed-startup.txt";

fn backup_file(launcher: &Path) -> PathBuf {
   launcher.with_file_name(BACKUP_FILE)
}

/// `name|command` lines as names and commands.
fn parse_backup(text: &str) -> Vec<(String, String)> {
   text
      .lines()
      .filter_map(|line| {
         let (name, command) = line.split_once('|')?;
         Some((name.to_owned(), command.to_owned()))
      })
      .collect()
}

fn read_backup(launcher: &Path) -> Vec<(String, String)> {
   parse_backup(&std::fs::read_to_string(backup_file(launcher)).unwrap_or_default())
}

fn save_backup(launcher: &Path, all: &[(String, String)]) {
   let mut text = String::new();
   for (name, command) in all {
      for part in [name.as_str(), "|", command, "\n"] {
         text.push_str(part);
      }
   }
   let _ = std::fs::write(backup_file(launcher), text);
}

/// Discord's arguments in the launcher's `args`: everything after a leading
/// `--`, which only separates the launcher's own arguments.
fn client_args(args: &str) -> &str {
   match args.strip_prefix("--") {
      Some(rest) if rest.is_empty() || rest.starts_with(' ') => rest.trim_start(),
      _ => args,
   }
}

/// A fresh command starting `owner` the way the launcher's `args` did: the
/// channel's updater entry, else Phoenix's executable for an install with no
/// updater (`DiscordPhoenix\app`).
fn fresh_command(owner: &Path, args: &str) -> Option<String> {
   discord_command(owner, minimized(args))
      .map(|(_, command)| command)
      .or_else(|| crate::discord::client(owner).map(|exe| with_args(&exe, client_args(args))))
}

/// The install a `Run` value named `name` belongs to: the one its saved
/// command starts, else, when `app` has a channel folder to tell names
/// apart, the channel the name is, else `app`. An install without an updater
/// may name its value like a channel (`Discord`), so for it the name decides
/// nothing.
fn run_owner<'a>(
   name: &str,
   saved: Option<&str>,
   installs: &'a [PathBuf],
   app: &'a Path,
) -> &'a Path {
   saved
      .and_then(|command| owner_of_path(installs, Path::new(split(command).0)))
      .or_else(|| {
         crate::channel::root(app)
            .is_some()
            .then(|| owner_by_name(installs, name))
            .flatten()
      })
      .unwrap_or(app)
}

/// What the routed value `name` (whose launcher arguments are `args`) goes
/// back to, and its owner: the saved command, verbatim, while what it starts
/// is still there, else a fresh one for its owner.
fn give_back<'a>(
   name: &str,
   args: &str,
   backup: &[(String, String)],
   installs: &'a [PathBuf],
   app: &'a Path,
) -> (&'a Path, Option<String>) {
   let saved = backup
      .iter()
      .find(|(saved, _)| saved.eq_ignore_ascii_case(name))
      .map(|(_, command)| command.as_str());
   let owner = run_owner(name, saved, installs, app);
   let command = saved
      .filter(|command| Path::new(split(command).0).is_file())
      .map(str::to_owned)
      .or_else(|| fresh_command(owner, args));
   (owner, command)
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
pub fn owner_of_path<'a>(installs: &'a [PathBuf], path: &Path) -> Option<&'a Path> {
   let path = path.to_string_lossy().to_ascii_lowercase().replace('/', "\\");
   installs.iter().map(PathBuf::as_path).find(|app| {
      let root = crate::discord::saved_path(app)
         .to_string_lossy()
         .to_ascii_lowercase();
      path.strip_prefix(root.trim_end_matches('\\'))
         .is_some_and(|rest| rest.starts_with('\\'))
   })
}

/// What `values` of the `Run` key become when the entries routed through
/// `launcher` go back to Discord: each to its command in `backup`, else a
/// fresh one for the install it belongs to ([`run_owner`]); and the ones
/// 4Cord's own entry stood in for, which `route` deleted. With `keep`,
/// that install's entries stay routed.
fn restored(
   values: &[(String, String)],
   backup: &[(String, String)],
   app: &Path,
   launcher: &Path,
   installs: &[PathBuf],
   keep: Option<&Path>,
) -> Vec<(String, String)> {
   let kept = |owner: &Path| {
      keep.is_some_and(|keep| {
         crate::discord::saved_path(keep) == crate::discord::saved_path(owner)
      })
   };
   let mut sets = Vec::new();
   for (name, command) in values {
      if name.eq_ignore_ascii_case(RUN_VALUE) {
         continue;
      }
      let (exe, args) = split(command);
      if !same(Path::new(exe), launcher) {
         continue;
      }
      let (owner, original) = give_back(name, args, backup, installs, app);
      if kept(owner) {
         continue;
      }
      if let Some(original) = original {
         sets.push((name.clone(), original));
      }
   }
   let ours = values
      .iter()
      .find(|(name, _)| name.eq_ignore_ascii_case(RUN_VALUE));
   if ours.is_some() {
      // A value Discord wrote again since stays as it is.
      for (name, saved) in backup {
         if values.iter().any(|(other, _)| other.eq_ignore_ascii_case(name))
            || sets.iter().any(|(other, _)| other.eq_ignore_ascii_case(name))
         {
            continue;
         }
         let (owner, original) = give_back(name, split(saved).1, backup, installs, app);
         if !kept(owner)
            && let Some(original) = original
         {
            sets.push((name.clone(), original));
         }
      }
   }
   if keep.is_none()
      && let Some((_, command)) = ours
      && sets.is_empty()
      && let Some((name, original)) = discord_command(app, minimized(command))
      && !values.iter().any(|(other, _)| other.eq_ignore_ascii_case(&name))
   {
      sets.push((name, original));
   }
   sets
}

/// Gives Discord its start-at-login entry back: the entries routed through
/// `launcher`, and the one FourCord's own entry stood in for.
pub fn restore(app: &Path, launcher: &Path, installs: &[PathBuf]) {
   let Some(key) = RunKey::open() else {
      return;
   };
   let backup = read_backup(launcher);
   for (name, command) in restored(&key.values(), &backup, app, launcher, installs, None) {
      key.set(&name, &command);
   }
}

/// Gives the entries routed through `launcher` that don't belong to `keep`
/// back to their own Discord, for when the saved install moves to `keep`.
pub fn release_others(keep: &Path, launcher: &Path, installs: &[PathBuf]) {
   let Some(key) = RunKey::open() else {
      return;
   };
   let mut backup = read_backup(launcher);
   let sets = restored(&key.values(), &backup, keep, launcher, installs, Some(keep));
   for (name, command) in &sets {
      key.set(name, command);
   }
   if !sets.is_empty() {
      backup.retain(|(name, _)| !sets.iter().any(|(done, _)| done.eq_ignore_ascii_case(name)));
      save_backup(launcher, &backup);
   }
}

/// `discord://` links' command key, which the watcher in Discord
/// (`ui-desktop`'s `claim_links`) points at the launcher.
const LINK_KEY: &str = r"Software\Classes\discord\shell\open\command";

/// Discord's link command from before the watcher took it over, verbatim,
/// beside the launcher. `ui-desktop` writes it.
const LINK_BACKUP_FILE: &str = "routed-link.txt";

/// What the link command `current` goes back to when it names `launcher`:
/// the `saved` one while what it starts is still there, else `client` with
/// the arguments the launcher passed on. `None` leaves it alone.
fn link_command(
   current: &str,
   saved: Option<&str>,
   launcher: &Path,
   client: Option<&Path>,
) -> Option<String> {
   let launcher = launcher.to_string_lossy().to_lowercase();
   if !current.to_lowercase().contains(&launcher) {
      return None;
   }
   saved
      .map(str::trim)
      .filter(|saved| !saved.is_empty() && Path::new(split(saved).0).is_file())
      .map(str::to_owned)
      .or_else(|| client.map(|exe| format!("\"{}\" --url -- \"%1\"", exe.display())))
}

/// Gives `discord://` links back to Discord in `app` when they open
/// `launcher`.
pub fn restore_links(app: &Path, launcher: &Path) {
   let Some(key) = RunKey::open_at(LINK_KEY) else {
      return;
   };
   let Some((_, current)) = key.values().into_iter().find(|(name, _)| name.is_empty()) else {
      return;
   };
   let saved = std::fs::read_to_string(launcher.with_file_name(LINK_BACKUP_FILE)).ok();
   let client = crate::discord::client(app);
   if let Some(command) = link_command(&current, saved.as_deref(), launcher, client.as_deref()) {
      key.set("", &command);
   }
}

#[cfg(test)]
mod tests {
   use std::fs;

   use super::*;

   /// A channel install in a temp folder: `<root>\Update.exe`, the stub, and
   /// one build holding the client.
   fn channel(name: &str) -> (PathBuf, PathBuf) {
      let root = std::env::temp_dir().join(format!(
         "fourcord-startup-{name}-{}",
         std::process::id()
      ));
      let app = root.join("phoenix-2.0.101505");
      fs::create_dir_all(&app).unwrap();
      fs::write(root.join("Update.exe"), b"MZ").unwrap();
      fs::write(root.join("DiscordPTB.exe"), b"MZ").unwrap();
      fs::write(app.join("DiscordPTB.exe"), b"MZ").unwrap();
      (root, app)
   }

   #[test]
   fn splits_run_commands() {
      assert_eq!(split(r#""C:\a b\x.exe" --y "z""#), (r"C:\a b\x.exe", r#"--y "z""#));
      assert_eq!(split(r"C:\x.exe --y"), (r"C:\x.exe", "--y"));
      assert_eq!(split(r#""C:\x.exe""#), (r"C:\x.exe", ""));
   }

   #[test]
   fn routes_every_way_discord_starts() {
      let (root, app) = channel("route");
      let launcher = Path::new(r"C:\Users\u\AppData\Local\FourCord\FourCord.exe");
      let stub = root.join("DiscordPTB.exe");
      let update = root.join("Update.exe");
      let client = app.join("DiscordPTB.exe");
      let quoted = |exe: &Path, args: &str| format!("\"{}\" {args}", exe.display());

      assert_eq!(
         reroute(
            &quoted(
               &stub,
               r#"--processStart DiscordPTB.exe --process-start-args "--start-inactive""#
            ),
            &app,
            launcher
         ),
         Some(format!("\"{}\" -- --start-minimized", launcher.display()))
      );
      assert_eq!(
         reroute(&quoted(&update, "--processStart DiscordPTB.exe"), &app, launcher),
         Some(format!("\"{}\"", launcher.display()))
      );
      assert_eq!(
         reroute(&quoted(&client, "--start-minimized"), &app, launcher),
         Some(format!("\"{}\" --start-minimized", launcher.display()))
      );
      // The updater's other jobs and other installs stay Discord's.
      assert_eq!(reroute(&quoted(&update, "--uninstall"), &app, launcher), None);
      assert_eq!(
         reroute(r#""C:\Other\Discord\Discord.exe" --processStart Discord.exe"#, &app, launcher),
         None
      );
      fs::remove_dir_all(root).unwrap();
   }

   #[test]
   fn gives_discord_its_own_commands_back() {
      let (root, app) = channel("restore");
      let stub = root.join("DiscordPTB.exe");
      assert_eq!(
         discord_command(&app, true),
         Some((
            "DiscordPTB".to_owned(),
            format!(
               "\"{}\" --processStart DiscordPTB.exe --process-start-args \"--start-inactive\"",
               stub.display()
            )
         ))
      );
      assert_eq!(
         discord_target(&app),
         (stub, "--processStart DiscordPTB.exe".to_owned())
      );
      // The official installer's folder has no updater to go back to.
      let lone = root.join("lone");
      fs::create_dir_all(&lone).unwrap();
      assert_eq!(discord_command(&lone, false), None);
      fs::remove_dir_all(root).unwrap();
   }

   #[test]
   fn login_entries_go_back_to_their_own_channel() {
      let root = std::env::temp_dir().join(format!("fourcord-run-{}", std::process::id()));
      let _ = fs::remove_dir_all(&root);
      let mut installs = Vec::new();
      for (dir, exe) in [("Discord", "Discord.exe"), ("DiscordCanary", "DiscordCanary.exe")] {
         let app = root.join(dir).join("phoenix-2.0.100");
         fs::create_dir_all(&app).unwrap();
         fs::write(root.join(dir).join("Update.exe"), b"MZ").unwrap();
         fs::write(root.join(dir).join(exe), b"MZ").unwrap();
         fs::write(app.join(exe), b"MZ").unwrap();
         installs.push(app);
      }
      let launcher = Path::new(r"C:\Users\u\AppData\Local\FourCord\FourCord.exe");
      let routed = format!("\"{}\"", launcher.display());
      let values = vec![
         ("Discord".to_owned(), routed.clone()),
         ("DiscordCanary".to_owned(), routed.clone()),
      ];
      // The picked install is Canary, yet Stable's entry goes back to Stable.
      let sets = restored(&values, &[], &installs[1], launcher, &installs, None);
      assert_eq!(sets.len(), 2);
      assert!(sets[0].1.contains(&format!("{}\\Discord.exe", root.join("Discord").display())));
      assert!(sets[1].1.contains("DiscordCanary.exe\" --processStart DiscordCanary.exe"));
      // Keeping Canary routed releases only Stable.
      let sets = restored(&values, &[], &installs[1], launcher, &installs, Some(&installs[1]));
      assert_eq!(sets.len(), 1);
      assert_eq!(sets[0].0, "Discord");
      fs::remove_dir_all(root).unwrap();
   }

   /// The official installer's `DiscordPhoenix\app` and a Stable channel
   /// install beside it, in a temp folder, and a launcher in `FourCord`.
   fn lone_and_stable(name: &str) -> (PathBuf, Vec<PathBuf>, PathBuf) {
      let root = std::env::temp_dir().join(format!(
         "fourcord-run-{name}-{}",
         std::process::id()
      ));
      let _ = fs::remove_dir_all(&root);
      let lone = root.join("DiscordPhoenix").join("app");
      let stable = root.join("Discord").join("phoenix-2.0.100");
      for dir in [&lone, &stable] {
         fs::create_dir_all(dir).unwrap();
         fs::write(dir.join("Discord.exe"), b"MZ").unwrap();
         fs::write(dir.join("discord_media.exe"), b"").unwrap();
      }
      fs::write(root.join("Discord").join("Update.exe"), b"MZ").unwrap();
      fs::write(root.join("Discord").join("Discord.exe"), b"MZ").unwrap();
      let launcher = root.join("FourCord").join("FourCord.exe");
      fs::create_dir_all(launcher.parent().unwrap()).unwrap();
      (root, vec![lone, stable], launcher)
   }

   #[test]
   fn backs_up_run_commands_beside_the_launcher() {
      let (root, _, launcher) = lone_and_stable("backup");
      assert_eq!(read_backup(&launcher), Vec::new());
      let all = vec![
         ("Discord".to_owned(), r#""C:\a b\Discord.exe" --start-minimized"#.to_owned()),
         ("DiscordPTB".to_owned(), r#""C:\x\Update.exe" --processStart "a|b""#.to_owned()),
      ];
      save_backup(&launcher, &all);
      assert!(root.join("FourCord").join(BACKUP_FILE).is_file());
      assert_eq!(read_backup(&launcher), all);
      assert_eq!(parse_backup("no separator\n"), Vec::new());
      fs::remove_dir_all(root).unwrap();
   }

   #[test]
   fn restores_the_saved_run_command_verbatim() {
      let (root, installs, launcher) = lone_and_stable("verbatim");
      let lone = &installs[0];
      let routed = format!("\"{}\" --start-minimized", launcher.display());
      let original = format!("\"{}\" --start-minimized --x", lone.join("Discord.exe").display());
      let values = vec![("Discord".to_owned(), routed)];
      let backup = vec![("Discord".to_owned(), original.clone())];

      // The value named like the Stable channel goes back to the lone
      // install it came from, exactly as Discord wrote it.
      let sets = restored(&values, &backup, lone, &launcher, &installs, None);
      assert_eq!(sets, vec![("Discord".to_owned(), original.clone())]);
      // Keeping the lone install routed keeps its value, backup or not.
      assert_eq!(restored(&values, &backup, lone, &launcher, &installs, Some(lone)), Vec::new());
      assert_eq!(restored(&values, &[], lone, &launcher, &installs, Some(lone)), Vec::new());

      // Without a backup, the lone install's own exe, not Stable's updater.
      let sets = restored(&values, &[], lone, &launcher, &installs, None);
      assert_eq!(
         sets,
         vec![(
            "Discord".to_owned(),
            format!("\"{}\" --start-minimized", lone.join("Discord.exe").display())
         )]
      );

      // A value FourCord's own entry stood in for comes back from the backup.
      let ours = vec![("FourCord".to_owned(), format!("\"{}\"", launcher.display()))];
      let sets = restored(&ours, &backup, lone, &launcher, &installs, None);
      assert_eq!(sets, vec![("Discord".to_owned(), original)]);
      fs::remove_dir_all(root).unwrap();
   }

   #[test]
   fn a_saved_command_whose_exe_is_gone_starts_its_owner_afresh() {
      let (root, installs, launcher) = lone_and_stable("gone");
      let stable = &installs[1];
      let old = stable.with_file_name("phoenix-2.0.99").join("Discord.exe");
      let backup = vec![("Discord".to_owned(), format!("\"{}\"", old.display()))];
      let values = vec![("Discord".to_owned(), format!("\"{}\"", launcher.display()))];
      let sets = restored(&values, &backup, &installs[0], &launcher, &installs, None);
      // The removed build was Stable's, so Stable's updater starts it now.
      assert_eq!(
         sets,
         vec![(
            "Discord".to_owned(),
            format!(
               "\"{}\" --processStart Discord.exe",
               root.join("Discord").join("Discord.exe").display()
            )
         )]
      );
      fs::remove_dir_all(root).unwrap();
   }

   #[test]
   fn gives_discord_links_back() {
      let (root, installs, launcher) = lone_and_stable("links");
      let client = installs[0].join("Discord.exe");
      let ours = format!("\"{}\" -- --url -- \"%1\"", launcher.display());
      let saved = format!("\"{}\" --url -- \"%1\"", client.display());
      let gone = r#""C:\nowhere\Discord.exe" --url -- "%1""#;
      assert_eq!(link_command(&ours, Some(&saved), &launcher, None), Some(saved.clone()));
      assert_eq!(
         link_command(&ours, Some(gone), &launcher, Some(&client)),
         Some(saved.clone())
      );
      assert_eq!(link_command(&ours, None, &launcher, None), None);
      // Another app's registration stays.
      assert_eq!(link_command(gone, Some(&saved), &launcher, Some(&client)), None);
      fs::remove_dir_all(root).unwrap();
   }
}