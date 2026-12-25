//! Installs the Discord build that FourCord's Updater tab downloaded and
//! unpacked into `%LOCALAPPDATA%\FourCord\discord\<version>` (or `manual` for
//! an explicit developer manifest install)
//! (`crates/runtime-desktop/src/discord_update.rs`), while Discord is closed.
//! Normal pinned updates never downgrade a newer Discord; an explicit `manual`
//! install swaps in regardless of version or channel.

use std::{
   ffi::c_void,
   fs,
   io,
   path::{
      Path,
      PathBuf,
   },
   ptr,
   slice,
};

// Finding installs and their executables is shared with the runtime, which
// routes shortcuts too.
pub use phoenix_shortcuts::install::{
   app_in,
   client,
   data_dir,
   installs,
   phoenix,
   saved_path,
};

/// Directory name for a developer-picked manifest build that bypasses the
/// downgrade guard.
const MANUAL: &str = "manual";
const MANUAL_LABEL: &str = "manual.label";

/// `exe`'s dotted version, for showing.
pub fn version(exe: &Path) -> Option<String> {
   let parts = installed(exe)?;
   Some(parts.iter().map(ToString::to_string).collect::<Vec<_>>().join("."))
}

/// Moves the newest staged build into `app` when it is newer than the
/// installed Discord, which must be closed. An explicit developer-staged
/// `manual` directory swaps in regardless of version or channel. A failed move
/// puts every file back.
pub fn apply(home: &Path, app: &Path) -> misstep::Result<()> {
   // Discord's own updater owns a channel install's builds.
   if crate::channel::root(app).is_some() {
      return Ok(());
   }
   let dir = home.join("discord");
   let manual = dir.join(MANUAL);
   if manual.is_dir() {
      let old = client(app);
      swap(&manual, app)?;
      if let Some(old) = old
         && client(app).is_some_and(|new| new != old)
      {
         let _ = fs::remove_file(old);
      }
      let _ = fs::remove_dir_all(&manual);
      let _ = fs::remove_file(dir.join(MANUAL_LABEL));
      return carry_login();
   }
   let Some((version, staged)) = newest_staged(&dir) else {
      return Ok(());
   };
   let old = client(app);
   // An unreadable version could be a newer Discord, so it is never replaced.
   if old
      .as_ref()
      .is_none_or(|exe| installed(exe).is_some_and(|installed| installed < version))
   {
      swap(&staged, app)?;
      // A renamed executable leaves the old one, which nothing updates.
      if let Some(old) = old
         && client(app).is_some_and(|new| new != old)
      {
         let _ = fs::remove_file(old);
      }
      let _ = fs::remove_dir_all(&staged);
      return carry_login();
   }
   let _ = fs::remove_dir_all(&staged);
   Ok(())
}

/// `CREDENTIALW`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Credential {
   flags:           u32,
   kind:            u32,
   target_name:     *mut u16,
   comment:         *mut u16,
   last_written:    [u32; 2],
   blob_size:       u32,
   blob:            *mut u8,
   persist:         u32,
   attribute_count: u32,
   attributes:      *mut c_void,
   target_alias:    *mut u16,
   user_name:       *mut u16,
}

const CRED_TYPE_GENERIC: u32 = 1;
const ERROR_NOT_FOUND: i32 = 1168;

#[link(name = "advapi32")]
unsafe extern "system" {
   fn CredEnumerateW(
      filter: *const u16,
      flags: u32,
      count: *mut u32,
      credentials: *mut *mut *mut Credential,
   ) -> i32;
   fn CredReadW(target: *const u16, kind: u32, flags: u32, credential: *mut *mut Credential)
   -> i32;
   fn CredWriteW(credential: *const Credential, flags: u32) -> i32;
   fn CredFree(buffer: *mut c_void);
}

/// Copies Discord's saved logins to the name newer builds read, keeping the
/// old ones for a rollback and never replacing one already there. Build 2498
/// saves `<user id>:token.com.discord.libdiscord.storage`, and 2.0.100825 reads
/// only that name plus `.integrated`, so updating alone signs people out.
pub fn carry_login() -> misstep::Result<()> {
   const OLD: &str = ":token.com.discord.libdiscord.storage";
   const NEW: &str = ".integrated";

   let mut count = 0;
   let mut list = ptr::null_mut();
   // SAFETY: both out pointers are valid; a null filter lists every credential.
   if unsafe { CredEnumerateW(ptr::null(), 0, &raw mut count, &raw mut list) } == 0 {
      let err = io::Error::last_os_error();
      if err.raw_os_error() == Some(ERROR_NOT_FOUND) {
         return Ok(());
      }
      misstep::bail!("4Cord couldn't read Discord's saved login: {err}");
   }
   // SAFETY: CredEnumerateW returned `count` credential pointers at `list`.
   let credentials = unsafe { slice::from_raw_parts(list, count as usize) };
   let result = credentials.iter().try_for_each(|&entry| {
      // SAFETY: every entry points at a credential CredEnumerateW allocated.
      let credential = unsafe { *entry };
      if credential.kind != CRED_TYPE_GENERIC || credential.target_name.is_null() {
         return Ok(());
      }
      // SAFETY: the target name is a NUL-terminated string inside `list`.
      let target = unsafe {
         let mut len = 0;
         while *credential.target_name.add(len) != 0 {
            len += 1;
         }
         slice::from_raw_parts(credential.target_name, len)
      };
      if !String::from_utf16_lossy(target).ends_with(OLD) {
         return Ok(());
      }
      let mut renamed: Vec<u16> = target.iter().copied().chain(NEW.encode_utf16()).collect();
      renamed.push(0);
      let mut existing = ptr::null_mut();
      // SAFETY: `renamed` is NUL-terminated and the out pointer is valid.
      if unsafe { CredReadW(renamed.as_ptr(), CRED_TYPE_GENERIC, 0, &raw mut existing) } != 0 {
         // SAFETY: CredReadW allocated it.
         unsafe { CredFree(existing.cast()) };
         return Ok(());
      }
      let copy = Credential {
         target_name: renamed.as_mut_ptr(),
         ..credential
      };
      // SAFETY: `copy` borrows the listed credential's fields and `renamed`,
      // both alive for the call.
      if unsafe { CredWriteW(&raw const copy, 0) } == 0 {
         return Err(io::Error::last_os_error());
      }
      Ok(())
   });
   // SAFETY: CredEnumerateW allocated `list`, freed once after its last use.
   unsafe { CredFree(list.cast()) };
   result.map_err(|err| {
      misstep::report!(
         "4Cord installed the Discord update but couldn't carry over your login, so Discord may \
          ask you to sign in again: {err}"
      )
   })
}

/// The newest build staged in `dir` and its version. Unpacking writes
/// `<version>.partial`, which doesn't parse.
fn newest_staged(dir: &Path) -> Option<(Vec<u32>, PathBuf)> {
   fs::read_dir(dir)
      .ok()?
      .flatten()
      .filter(|entry| entry.path().is_dir())
      .filter_map(|entry| Some((parts(entry.file_name().to_str()?)?, entry.path())))
      .max_by(|a, b| a.0.cmp(&b.0))
}

/// The Discord build this start runs once [`apply`] is done: a newer staged
/// build, else the installed one. `None` for a developer-picked `manual`
/// build, or when neither version reads, which the newest loader gets.
pub fn effective(home: &Path, app: &Path) -> Option<String> {
   let installed = client(app).and_then(|exe| installed(&exe));
   // `apply` never swaps a staged build into a channel install.
   if crate::channel::root(app).is_some() {
      return installed.map(|version| crate::version_info::display(&version));
   }
   let dir = home.join("discord");
   if dir.join(MANUAL).is_dir() {
      return None;
   }
   let staged = newest_staged(&dir).map(|(version, _)| version);
   let version = match (installed, staged) {
      (Some(installed), Some(staged)) => installed.max(staged),
      (installed, staged) => installed.or(staged)?,
   };
   Some(crate::version_info::display(&version))
}

fn swap(staged: &Path, app: &Path) -> misstep::Result<()> {
   let mut files = Vec::new();
   walk(staged, Path::new(""), &mut files)?;
   // Each moved file, where it went, and the copy it moved aside.
   let mut moved = Vec::<(PathBuf, PathBuf, Option<PathBuf>)>::new();
   let result = files.iter().try_for_each(|rel| -> io::Result<()> {
      let from = staged.join(rel);
      let dest = app.join(rel);
      if let Some(parent) = dest.parent() {
         fs::create_dir_all(parent)?;
      }
      let old = if dest.is_file() {
         let mut old = dest.clone().into_os_string();
         old.push(".fourcord-old");
         let old = PathBuf::from(old);
         let _ = fs::remove_file(&old);
         fs::rename(&dest, &old)?;
         Some(old)
      } else {
         None
      };
      if let Err(err) = fs::rename(&from, &dest) {
         if let Some(old) = &old {
            let _ = fs::rename(old, &dest);
         }
         return Err(err);
      }
      moved.push((from, dest, old));
      Ok(())
   });
   if let Err(err) = result {
      let mut stuck = Vec::new();
      for (from, dest, old) in moved.into_iter().rev() {
         let restored = fs::rename(&dest, &from)
            .and_then(|()| old.map_or(Ok(()), |old| fs::rename(old, &dest)));
         if restored.is_err() {
            stuck.push(dest.display().to_string());
         }
      }
      if !stuck.is_empty() {
         misstep::bail!(
            "4Cord couldn't install the Discord update ({err}) or put these files back, so \
             reinstall Discord: {}",
            stuck.join(", ")
         );
      }
      misstep::bail!("4Cord couldn't install the Discord update: {err}");
   }
   // A helper Discord left running keeps its old copy until it exits.
   for old in moved.into_iter().filter_map(|(_, _, old)| old) {
      let _ = fs::remove_file(old);
   }
   Ok(())
}

/// The files under `dir`, relative to its root.
fn walk(dir: &Path, rel: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
   for entry in fs::read_dir(dir.join(rel))? {
      let entry = entry?;
      let path = rel.join(entry.file_name());
      if entry.file_type()?.is_dir() {
         walk(dir, &path, files)?;
      } else {
         files.push(path);
      }
   }
   Ok(())
}

/// A dotted version's numbers, `None` when it is not one.
fn parts(version: &str) -> Option<Vec<u32>> {
   version.split('.').map(|part| part.parse().ok()).collect()
}

/// `exe`'s version, from its version resource's `FileVersion` string.
fn installed(exe: &Path) -> Option<Vec<u32>> {
   crate::version_info::of(exe)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn orders_versions() {
      assert!(parts("0.1.0.2383") < parts("0.1.0.2498"));
      assert!(parts("0.1.1.0") > parts("0.1.0.2498"));
      assert!(parts("2.0.100825") > parts("0.1.0.2498"));
      assert!(parts("2.0.131072") > parts("2.0.100825"));
      assert_eq!(parts("0.1.0.2498.partial"), None);
   }

   #[test]
   fn swaps_in_a_staged_build() {
      let root = std::env::temp_dir().join(format!("fourcord-swap-{}", std::process::id()));
      let (staged, app) = (root.join("staged"), root.join("app"));
      fs::create_dir_all(staged.join("modules")).unwrap();
      fs::create_dir_all(&app).unwrap();
      fs::write(staged.join("Discord.exe"), "new").unwrap();
      fs::write(staged.join("modules").join("a.dll"), "added").unwrap();
      fs::write(app.join("Discord.exe"), "old").unwrap();
      fs::write(app.join("kept.txt"), "kept").unwrap();
      swap(&staged, &app).unwrap();
      assert_eq!(client(&app), Some(app.join("Discord.exe")));
      assert_eq!(fs::read_to_string(app.join("Discord.exe")).unwrap(), "new");
      assert_eq!(
         fs::read_to_string(app.join("modules").join("a.dll")).unwrap(),
         "added"
      );
      assert_eq!(fs::read_to_string(app.join("kept.txt")).unwrap(), "kept");
      assert!(!app.join("Discord.exe.fourcord-old").exists());
      fs::remove_dir_all(root).unwrap();
   }

   #[test]
   fn replaces_a_renamed_client() {
      let root = std::env::temp_dir().join(format!("fourcord-rename-{}", std::process::id()));
      let (home, app) = (root.join("home"), root.join("app"));
      let staged = home.join("discord").join("99.0.0.0");
      fs::create_dir_all(&staged).unwrap();
      fs::create_dir_all(&app).unwrap();
      // kernel32.dll's version resource sits below the staged build's.
      let stand_in = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
         .join("System32")
         .join("kernel32.dll");
      fs::copy(&stand_in, staged.join("DiscordDevelopment.exe")).unwrap();
      fs::copy(&stand_in, app.join("Discord.exe")).unwrap();
      apply(&home, &app).unwrap();
      assert!(!app.join("Discord.exe").exists());
      assert_eq!(client(&app), Some(app.join("DiscordDevelopment.exe")));
      // A later build names its executable.
      fs::write(app.join("DiscordPTB.exe"), "").unwrap();
      fs::write(
         app.join("discord-packaging.json"),
         r#"{"channel": "ptb", "runtime_executable": "DiscordPTB.exe", "version": 1}"#,
      )
      .unwrap();
      assert_eq!(client(&app), Some(app.join("DiscordPTB.exe")));
      fs::write(
         app.join("discord-packaging.json"),
         r#"{"runtime_executable": "..\x.exe"}"#,
      )
      .unwrap();
      assert_eq!(client(&app), Some(app.join("DiscordDevelopment.exe")));
      fs::remove_dir_all(root).unwrap();
   }

   #[test]
   fn manual_build_bypasses_downgrade_guard() {
      let root = std::env::temp_dir().join(format!("fourcord-manual-{}", std::process::id()));
      let (home, app) = (root.join("home"), root.join("app"));
      let staged = home.join("discord").join(MANUAL);
      fs::create_dir_all(&staged).unwrap();
      fs::create_dir_all(&app).unwrap();
      let stand_in = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
         .join("System32")
         .join("kernel32.dll");
      // Existing exe has a real version resource; staged exe is an empty stub
      // (lower/unreadable version) on another channel, which normal `apply`
      // would refuse.
      fs::copy(&stand_in, app.join("DiscordDevelopment.exe")).unwrap();
      fs::write(staged.join("DiscordCanary.exe"), "canary-build").unwrap();
      fs::write(
         staged.join("discord-packaging.json"),
         r#"{"channel": "canary", "runtime_executable": "DiscordCanary.exe"}"#,
      )
      .unwrap();
      fs::write(home.join("discord").join(MANUAL_LABEL), "canary 2.0.100809").unwrap();

      apply(&home, &app).unwrap();

      assert!(!app.join("DiscordDevelopment.exe").exists());
      assert_eq!(client(&app), Some(app.join("DiscordCanary.exe")));
      assert_eq!(
         fs::read_to_string(app.join("DiscordCanary.exe")).unwrap(),
         "canary-build"
      );
      assert!(!staged.exists());
      assert!(!home.join("discord").join(MANUAL_LABEL).exists());
      fs::remove_dir_all(root).unwrap();
   }
}
