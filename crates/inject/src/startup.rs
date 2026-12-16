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

/// The `Run` key, closed on drop.
struct RunKey(isize);

impl RunKey {
   fn open() -> Option<Self> {
      let mut key = 0;
      // SAFETY: a NUL-terminated path and a slot for the handle.
      let status = unsafe {
         RegOpenKeyExW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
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
      if ours {
         key.delete(name);
      } else if rerouted != *command {
         key.set(name, &rerouted);
      }
   }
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
/// `launcher` go back to Discord: each to the install its own name is, else
/// `app`; and the one FourCord's own entry stood in for. With `keep`, that
/// install's entries stay routed.
fn restored(
   values: &[(String, String)],
   app: &Path,
   launcher: &Path,
   installs: &[PathBuf],
   keep: Option<&Path>,
) -> Vec<(String, String)> {
   let mut sets = Vec::new();
   for (name, command) in values {
      if name.eq_ignore_ascii_case(RUN_VALUE) {
         continue;
      }
      let (exe, args) = split(command);
      if !same(Path::new(exe), launcher) {
         continue;
      }
      let owner = owner_by_name(installs, name).unwrap_or(app);
      if keep.is_some_and(|keep| {
         crate::discord::saved_path(keep) == crate::discord::saved_path(owner)
      }) {
         continue;
      }
      if let Some((_, original)) = discord_command(owner, minimized(args)) {
         sets.push((name.clone(), original));
      }
   }
   let ours = values
      .iter()
      .find(|(name, _)| name.eq_ignore_ascii_case(RUN_VALUE));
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
   for (name, command) in restored(&key.values(), app, launcher, installs, None) {
      key.set(&name, &command);
   }
}

/// Gives the entries routed through `launcher` that don't belong to `keep`
/// back to their own Discord, for when the saved install moves to `keep`.
pub fn release_others(keep: &Path, launcher: &Path, installs: &[PathBuf]) {
   let Some(key) = RunKey::open() else {
      return;
   };
   for (name, command) in restored(&key.values(), keep, launcher, installs, Some(keep)) {
      key.set(&name, &command);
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
      let sets = restored(&values, &installs[1], launcher, &installs, None);
      assert_eq!(sets.len(), 2);
      assert!(sets[0].1.contains(&format!("{}\\Discord.exe", root.join("Discord").display())));
      assert!(sets[1].1.contains("DiscordCanary.exe\" --processStart DiscordCanary.exe"));
      // Keeping Canary routed releases only Stable.
      let sets = restored(&values, &installs[1], launcher, &installs, Some(&installs[1]));
      assert_eq!(sets.len(), 1);
      assert_eq!(sets[0].0, "Discord");
      fs::remove_dir_all(root).unwrap();
   }
}