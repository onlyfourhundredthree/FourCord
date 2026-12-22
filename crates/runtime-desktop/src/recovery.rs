//! When a critical patch failed, Discord most likely updated past this
//! FourCord. This asks, through native dialogs that need none of the patches,
//! whether to fetch a newer FourCord, installs its loader over the running one
//! and restarts Discord through the launcher.
//!
//! It also brings the installed launcher up to the site's, for installs from
//! before launchers replaced themselves.

use std::{
   collections::BTreeMap,
   path::Path,
   sync::{
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_runtime::i18n::tf;
use phoenix_runtime::update::{
   self,
   Update,
   VERSION,
};
use phoenix_ui_desktop::{
   alert,
   confirm,
};

use crate::managed;

fn title() -> &'static str {
   phoenix_runtime::i18n::t("4Cord - Yama Hatası")
}

static RUNNING: AtomicBool = AtomicBool::new(false);

/// Runs the recovery dialogs on a thread of their own, once per process.
pub fn start() {
   if RUNNING.swap(true, Ordering::AcqRel) {
      return;
   }
   let _ = std::thread::Builder::new()
      .name("fourcord-recovery".to_owned())
      .spawn(run);
}

fn run() {
   let failed = crate::health::snapshot()
      .critical_failures()
      .iter()
      .map(|patch| {
         format!(
            "- {}: {}",
            patch.name,
            patch.error.as_deref().unwrap_or("failed")
         )
      })
      .collect::<Vec<_>>()
      .join("\n");
   if let managed::Loader::Development(path) = managed::loader() {
      let from = path
         .as_ref()
         .map_or_else(String::new, |path| format!(" ({})", path.display()));
      alert(
         title(),
         &tf(
            "4Cord {} bu Discord sürümünü yamalayamadı:\n\n{}\n\nBu bir geliştirme sürümü{}; \
             4Cord geliştirme sürümlerini güncellemez. Daha yeni bir sürüm derleyin veya \
             Discord'u kurulu 4Cord başlatıcısıyla açın.",
            &[&VERSION, &failed, &from],
         ),
      );
      return;
   }
   // One question per Discord build and FourCord version, not one per start.
   let key = answered_key();
   let home = phoenix_runtime::state().map(|state| state.home.clone());
   if let (Some(home), Some(key)) = (&home, &key)
      && is_answered(home, key)
   {
      log::info!("recovery: already answered for {key}");
      return;
   }
   let remember = || {
      if let (Some(home), Some(key)) = (&home, &key)
         && let Err(err) = record_answered(home, key)
      {
         log::info!("recovery: {ANSWERED}: {err}");
      }
   };
   let asked = tf(
      "4Cord {} bu Discord sürümünü yamalayamadı:\n\n{}\n\nDiscord büyük olasılıkla 4Cord'dan \
       önce güncellendi. 4Cord güncellemesi aranıp şimdi yüklensin mi?",
      &[&VERSION, &failed],
   );
   if !confirm(title(), &asked) {
      log::info!("recovery: update declined");
      remember();
      return;
   }
   let update = match update::check_blocking() {
      Ok(update) => update,
      Err(err) => {
         alert(
            title(),
            &tf(
               "Güncelleme denetimi başarısız oldu: {}\n\nDaha sonra 4Cord tepsi menüsünden \
                tekrar deneyin.",
               &[&err],
            ),
         );
         return;
      },
   };
   let Some((version, update)) = update.and_then(|update| Some((update.loader.clone()?, update)))
   else {
      remember();
      alert(
         title(),
         &tf(
            "4Cord {} zaten en son sürüm. Discord büyük olasılıkla, bu sürüm için bir 4Cord \
             derlemesi yayımlanmadan önce güncellendi.\n\nYayımlanana kadar Discord'u 4Cord \
             yamaları kapalı (--gate-only) başlatın ya da bir güncelleme bekleyin. Bu soru, bu \
             Discord sürümü ve 4Cord sürümü için bir daha sorulmaz.",
            &[&VERSION],
         ),
      );
      return;
   };
   if let Err(err) = install_loader(&version, &update) {
      log::error!("recovery: {err}");
      alert(
         title(),
         &tf("4Cord {} yüklenemedi: {}", &[&version, &err]),
      );
      return;
   }
   let failed_plugins = update::stage_plugins(&version, &update);
   if !failed_plugins.is_empty() {
      log::warn!(
         "recovery: plugins not staged: {}",
         failed_plugins.join("; ")
      );
   }
   // An old Windows launcher ignores `--wait-pid` and would find this
   // Discord still running.
   refresh_launcher();
   log::info!("recovery: installed FourCord {version}, restarting");
   if let Err(err) = restart() {
      alert(
         title(),
         &tf(
            "4Cord {} sürümüne güncellendi ancak Discord yeniden başlatılamadı ({}). Discord'u \
             kapatıp 4Cord'u tekrar açın.",
            &[&version, &err],
         ),
      );
   }
}

/// In FourCord's home, the (Discord build, FourCord version) pairs the update
/// question was answered for, one per line.
const ANSWERED: &str = "recovery-prompt.answered";

fn answered_key() -> Option<String> {
   crate::discord_version::installed().map(|build| format!("{build} {VERSION}"))
}

fn is_answered(home: &Path, key: &str) -> bool {
   std::fs::read_to_string(home.join(ANSWERED))
      .is_ok_and(|text| text.lines().any(|line| line == key))
}

fn record_answered(home: &Path, key: &str) -> std::io::Result<()> {
   use std::io::Write as _;

   let mut file = std::fs::OpenOptions::new()
      .create(true)
      .append(true)
      .open(home.join(ANSWERED))?;
   writeln!(file, "{key}")
}

/// Spawns the launcher to start Discord again once this process exits, then
/// exits. Returns only when it could not.
pub fn restart() -> Result<(), String> {
   let launcher = phoenix_ui_desktop::launcher().ok_or("the 4Cord launcher is not installed")?;
   spawn_after_exit(&launcher, std::process::id())
      .map_err(|err| format!("{}: {err}", launcher.display()))?;
   // Exiting skips the writer thread, so plugin storage it holds goes now.
   phoenix_runtime::flush_storage();
   std::process::exit(0);
}

#[cfg(windows)]
fn spawn_after_exit(launcher: &Path, pid: u32) -> std::io::Result<()> {
   std::process::Command::new(launcher)
      .arg("--wait-pid")
      .arg(pid.to_string())
      .spawn()
      .map(drop)
}

#[cfg(unix)]
fn spawn_after_exit(launcher: &Path, pid: u32) -> std::io::Result<()> {
   use std::{
      os::unix::process::CommandExt as _,
      process::{
         Command,
         Stdio,
      },
   };

   let script = if cfg!(target_os = "macos") {
      r#"while kill -0 "$1" 2>/dev/null; do sleep 0.1; done; exec /usr/bin/open -n -a "$2""#
   } else {
      r#"while kill -0 "$1" 2>/dev/null; do sleep 0.1; done; exec "$2""#
   };
   Command::new("/bin/sh")
      .args(["-c", script, "_"])
      .arg(pid.to_string())
      .arg(launcher)
      .env_remove("LD_PRELOAD")
      .env_remove("DYLD_INSERT_LIBRARIES")
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      // Its own group, so nothing that ends Discord's ends it too.
      .process_group(0)
      .spawn()
      .map(drop)
}

/// [`update_launcher`] with the last check's CRC-32s, only logged.
pub fn refresh_launcher() {
   match update_launcher(&update::launcher_crcs()) {
      Ok(true) => log::info!("launcher: replaced with the site's"),
      Ok(false) => {},
      Err(err) => log::warn!("launcher: {err}"),
   }
}

/// Replaces the installed launcher when the site lists a different one.
/// True when it did. A development build's launcher is left alone.
pub fn update_launcher(crcs: &BTreeMap<String, u32>) -> Result<bool, String> {
   // The background check and recovery may both get here, and they share the
   // temporary file names.
   static ONE: Mutex<()> = Mutex::new(());
   let Some(&expected) = crcs.get(LAUNCHER) else {
      return Ok(false);
   };
   let Some(loader) = managed::managed() else {
      return Ok(false);
   };
   let home = loader
      .parent()
      .ok_or("the loader path has no parent directory")?;
   let launcher = phoenix_ui_desktop::launcher().ok_or("the 4Cord launcher is not installed")?;
   let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
   replace_launcher(home, &launcher, expected)
}

#[cfg(all(windows, target_arch = "x86_64"))]
const LAUNCHER: &str = "fourcord-windows-x86_64.exe";
#[cfg(all(windows, target_arch = "aarch64"))]
const LAUNCHER: &str = "fourcord-windows-aarch64.exe";
#[cfg(target_os = "linux")]
const LAUNCHER: &str = "fourcord-linux.sh";
#[cfg(target_os = "macos")]
const LAUNCHER: &str = "fourcord-macos.sh";

#[cfg(windows)]
fn replace_launcher(_home: &Path, launcher: &Path, expected: u32) -> Result<bool, String> {
   let have =
      std::fs::read(launcher).map_err(|err| format!("read {}: {err}", launcher.display()))?;
   if crc32fast::hash(&have) == expected {
      return Ok(false);
   }
   // From the channel's `dist` path, which lists `expected`: the latest
   // GitHub release can lag or lead it, and its launcher then never matches.
   let bytes = update::download_verified(LAUNCHER, b"MZ", expected)?;
   swap(launcher, &bytes)?;
   // Held only when a launcher still runs; its next start removes it then.
   let _ = std::fs::remove_file(launcher.with_file_name("fourcord.exe.old"));
   Ok(true)
}

/// Runs the site's installer with `--launcher-only`, which rewrites the
/// launcher and records the installer's CRC-32 in `installer.crc`.
#[cfg(unix)]
fn replace_launcher(home: &Path, launcher: &Path, expected: u32) -> Result<bool, String> {
   use std::process::{
      Command,
      Stdio,
   };

   let have = std::fs::read_to_string(home.join("installer.crc")).unwrap_or_default();
   if have.trim() == expected.to_string() {
      return Ok(false);
   }
   let script = if cfg!(target_os = "macos") {
      // FourCord.app in /Applications belongs to the admin who installed it.
      let contents = launcher.join("Contents");
      if !writable(&contents) || !writable(&contents.join("MacOS")) {
         return Ok(false);
      }
      contents.join("MacOS/fourcord")
   } else {
      // A distribution's package owns its launcher.
      if !launcher.parent().is_some_and(writable) {
         return Ok(false);
      }
      launcher.to_path_buf()
   };
   let text = std::fs::read_to_string(&script)
      .map_err(|err| format!("read {}: {err}", script.display()))?;
   let discord = script_value(&text, "discord")
      .ok_or_else(|| format!("{} names no Discord", script.display()))?;
   let bytes = update::download_verified(LAUNCHER, b"#!/bin/sh", expected)?;
   let tmp = home.join(format!("installer.{}.sh", std::process::id()));
   std::fs::write(&tmp, &bytes).map_err(|err| format!("write {}: {err}", tmp.display()))?;
   let mut command = Command::new("/bin/sh");
   command
      .arg(&tmp)
      .arg("--launcher-only")
      .arg(&discord)
      // Not this process's loader in the installer and the tools it runs.
      .env_remove("LD_PRELOAD")
      .env_remove("DYLD_INSERT_LIBRARIES")
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null());
   if let Some(site) = script_value(&text, "site") {
      command.env("FOURCORD_SITE", site);
   }
   let status = command.status();
   let _ = std::fs::remove_file(&tmp);
   match status {
      Ok(status) if status.success() => Ok(true),
      Ok(status) => Err(format!("the launcher installer failed ({status})")),
      Err(err) => Err(format!("run the launcher installer: {err}")),
   }
}

#[cfg(unix)]
fn writable(dir: &Path) -> bool {
   use std::os::unix::ffi::OsStrExt as _;

   std::ffi::CString::new(dir.as_os_str().as_bytes()).is_ok_and(|path| {
      // SAFETY: `path` is NUL-terminated and outlives the call.
      unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
   })
}

/// `key`'s value in a launcher `fourcord-{linux,macos}.sh` generated, where
/// it is written single-quoted, with `'\''` for each quote inside.
#[cfg(any(unix, test))]
pub fn script_value(script: &str, key: &str) -> Option<String> {
   let mut rest = script
      .lines()
      .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))?;
   let mut value = String::new();
   while !rest.is_empty() {
      if let Some(after) = rest.strip_prefix("\\'") {
         value.push('\'');
         rest = after;
         continue;
      }
      let inner = rest.strip_prefix('\'')?;
      let end = inner.find('\'')?;
      value.push_str(&inner[..end]);
      rest = &inner[end + 1..];
   }
   Some(value)
}

/// Writes `bytes` beside `dest` and renames it over `dest`. The mapped old
/// file stays valid for this process, since the name now points at a new one.
#[cfg(unix)]
fn swap_in(
   dest: &Path,
   bytes: &[u8],
   prepare: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
   let name = dest.file_name().ok_or("the loader path has no file name")?;
   let tmp = dest.with_file_name(format!(
      "{}.next.{}",
      name.to_string_lossy(),
      std::process::id()
   ));
   std::fs::write(&tmp, bytes).map_err(|err| format!("write {}: {err}", tmp.display()))?;
   let swapped = prepare(&tmp).and_then(|()| {
      std::fs::rename(&tmp, dest).map_err(|err| format!("replace {}: {err}", dest.display()))
   });
   if swapped.is_err() {
      let _ = std::fs::remove_file(&tmp);
   }
   swapped
}

/// Downloads loader `version` and puts it over the launcher's copy, stamping
/// the version file the launcher reads. Only the launcher's own copy is
/// replaced: a development build is loaded again from where it is on every
/// restart, so it is left alone.
pub fn install_loader(version: &str, update: &Update) -> Result<(), String> {
   let Some(dest) = managed::managed() else {
      return Err(match managed::loader() {
         managed::Loader::Development(Some(path)) => {
            format!(
               "{} was not installed by the 4Cord launcher, so it is left alone",
               path.display()
            )
         },
         _ => "this loader was not installed by the 4Cord launcher".to_owned(),
      });
   };
   let stamp = dest.with_file_name(managed::STAMP);
   let bytes = update::download_loader(ASSET, MAGIC, version, update)?;
   swap(dest, &bytes)?;
   std::fs::write(&stamp, format!("{version}\n"))
      .map_err(|err| format!("write {}: {err}", stamp.display()))?;
   managed::record_installed(dest, version);
   Ok(())
}

/// Whether the running loader is one a launcher installed, so an in-app
/// update can replace it.
pub fn installs_loader() -> bool {
   managed::managed().is_some()
}

#[cfg(all(windows, target_arch = "x86_64"))]
const ASSET: &str = "phoenix-windows-x86_64.dll";
#[cfg(all(windows, target_arch = "aarch64"))]
const ASSET: &str = "phoenix-windows-aarch64.dll";
#[cfg(windows)]
const MAGIC: &[u8] = b"MZ";

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const ASSET: &str = "libphoenix-linux-x86_64.so";
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
const ASSET: &str = "libphoenix-linux-aarch64.so";
#[cfg(target_os = "linux")]
const MAGIC: &[u8] = b"\x7fELF";

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const ASSET: &str = "libphoenix-macos-arm64.dylib";
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const ASSET: &str = "libphoenix-macos-x86_64.dylib";
/// A 64-bit Mach-O.
#[cfg(target_os = "macos")]
const MAGIC: &[u8] = &[0xCF, 0xFA, 0xED, 0xFE];

#[cfg(target_os = "linux")]
fn swap(dest: &Path, bytes: &[u8]) -> Result<(), String> {
   swap_in(dest, bytes, |_| Ok(()))
}

/// Signed ad hoc like `fourcord-macos.sh` leaves it, or dyld refuses it.
#[cfg(target_os = "macos")]
fn swap(dest: &Path, bytes: &[u8]) -> Result<(), String> {
   swap_in(dest, bytes, |tmp| {
      let signed = std::process::Command::new("/usr/bin/codesign")
         .env_remove("DYLD_INSERT_LIBRARIES")
         .args(["--force", "--sign", "-"])
         .arg(tmp)
         .status()
         .is_ok_and(|status| status.success());
      if signed {
         Ok(())
      } else {
         Err("codesign failed".to_owned())
      }
   })
}

/// Windows lets a loaded DLL be renamed but not overwritten, so it moves
/// aside to `.old`, and back when the new one can't take its place.
#[cfg(windows)]
fn swap(dest: &Path, bytes: &[u8]) -> Result<(), String> {
   let name = dest
      .file_name()
      .ok_or("the loader path has no file name")?
      .to_string_lossy();
   let fresh = dest.with_file_name(format!("{name}.{}.new", std::process::id()));
   let old = dest.with_file_name(format!("{name}.old"));
   std::fs::write(&fresh, bytes).map_err(|err| format!("write {}: {err}", fresh.display()))?;
   let _ = std::fs::remove_file(&old);
   if let Err(err) = std::fs::rename(dest, &old) {
      let _ = std::fs::remove_file(&fresh);
      return Err(format!("move {} aside: {err}", dest.display()));
   }
   if let Err(err) = std::fs::rename(&fresh, dest) {
      let _ = std::fs::remove_file(&fresh);
      let restored = std::fs::rename(&old, dest).is_ok();
      return Err(format!(
         "replace {}: {err}{}",
         dest.display(),
         if restored {
            ""
         } else {
            " (the old loader is at .old)"
         }
      ));
   }
   Ok(())
}

#[cfg(test)]
mod tests {
   #[test]
   fn answer_is_remembered_per_build_and_version() {
      let home = std::env::temp_dir().join(format!("fourcord-recovery-{}", std::process::id()));
      std::fs::create_dir_all(&home).unwrap();
      let _ = std::fs::remove_file(home.join(super::ANSWERED));
      assert!(!super::is_answered(&home, "1.0 0.5"));
      super::record_answered(&home, "1.0 0.5").unwrap();
      assert!(super::is_answered(&home, "1.0 0.5"));
      assert!(!super::is_answered(&home, "1.1 0.5"));
      assert!(!super::is_answered(&home, "1.0 0.6"));
      super::record_answered(&home, "1.1 0.5").unwrap();
      assert!(super::is_answered(&home, "1.0 0.5"));
      assert!(super::is_answered(&home, "1.1 0.5"));
      let _ = std::fs::remove_dir_all(&home);
   }

   #[test]
   fn reads_values_from_generated_launchers() {
      let linux = "#!/bin/sh\nhome='/home/a/.local/share/fourcord'\nsite='https://assets.fourcord.tools'\n\
                   fetch() { curl; }\ndiscord='/home/a/Apps/it'\\''s Discord.AppImage'\npids= fourcord=\n";
      assert_eq!(
         super::script_value(linux, "discord").as_deref(),
         Some("/home/a/Apps/it's Discord.AppImage")
      );
      assert_eq!(
         super::script_value(linux, "site").as_deref(),
         Some("https://assets.fourcord.tools")
      );
      let macos = "#!/bin/sh\nhome='/Users/a/Library/Application \
                   Support/FourCord'\ndiscord='/Applications/Discord \
                   Phoenix.app'\ncopy=\"$home/FourCord.app\"\n      source=$discord\n";
      assert_eq!(
         super::script_value(macos, "discord").as_deref(),
         Some("/Applications/Discord Phoenix.app")
      );
      assert_eq!(super::script_value(macos, "missing"), None);
      assert_eq!(
         super::script_value("discord=$(q \"$discord\")\n", "discord"),
         None
      );
   }
}
