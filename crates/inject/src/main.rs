//! `fourcord.exe`, the Windows launcher, also `phoenix-inject [phoenix.dll] [--
//! discord args]`.
//!
//! `Discord.exe` resolves its imports from System32 only (`DependentLoadFlags`
//! 0x800), so a DLL planted beside it is never loaded. This starts it
//! suspended and queues `LoadLibraryW(phoenix.dll)` as an APC on its main
//! thread, which runs once the OS loader finishes and before Discord's own
//! code. Quit Discord first: a second instance hands off to the running one
//! and exits.
//!
//! Without a DLL argument it installs itself to `%LOCALAPPDATA%\FourCord` with
//! Start Menu and Desktop shortcuts, and fetches the site's newest
//! `phoenix.dll` there before each launch, replacing itself first when the
//! site ships a newer launcher. Discord's own files stay untouched, so its
//! updates never undo FourCord. `--uninstall` removes both.
//!
//! `--channel <stable|prerelease>`, or `FOURCORD_CHANNEL`, saves the update
//! channel in `launcher.conf` before the download, so an install whose
//! prerelease won't start can go back to stable without FourCord's settings.
//!
//! `--discord <dir>`, or `FOURCORD_DISCORD`, starts the Discord Phoenix in
//! `dir` (an install folder holding `app`, or the folder holding the
//! executable). Installing saves it in `discord.txt`, which later starts
//! follow. Without one saved, the launcher looks for Phoenix installs under
//! `%LOCALAPPDATA%` and asks which to use when it finds several.
//!
//! When it finds none, it offers to install Discord Phoenix into
//! `%LOCALAPPDATA%\DiscordPhoenix\app`, the official installer's folder: the
//! build the channel's `discord.json` pins, or the newest on one of Discord's
//! channels. `--install-discord` offers the same and replaces the Discord
//! there, keeping its data, then exits without starting it.
//!
//! Opened by hand with no arguments, a FourCord.exe other than the installed
//! one shows the install window, like Vencord's installer; `--manage` opens it
//! from anywhere. It is a Vencord-Installer-style screen: every detected
//! Discord Phoenix install as a radio list with Install, Onar (repair) and
//! Kaldır (remove FourCord) command links, and the project's links in its
//! footer.

#![cfg_attr(windows, windows_subsystem = "windows")]

/// `format!` of the Turkish text, or of the English one when the installer
/// speaks English.
#[cfg(windows)]
macro_rules! trf {
   ($turkish:literal, $english:literal $(, $arg:expr)* $(,)?) => {
      if crate::windows::english() {
         format!($english $(, $arg)*)
      } else {
         format!($turkish $(, $arg)*)
      }
   };
}

#[cfg(windows)] use phoenix_shortcuts::channel;
#[cfg(windows)] mod discord;
#[cfg(windows)] mod distro;
#[cfg(windows)] mod http;
#[cfg(windows)] mod install;
#[cfg(any(windows, test))] mod loaders;
#[cfg(any(windows, test))] mod mirror;
#[cfg(windows)] use phoenix_shortcuts::links as shortcuts;
#[cfg(windows)] mod startup;
#[cfg(any(windows, test))] mod version_info;

#[cfg(windows)]
fn main() {
   misstep::install_panic_hook();
   if let Err(err) = windows::run() {
      windows::alert(&windows::describe(&err));
      std::process::exit(1);
   }
}

#[cfg(not(windows))]
fn main() {
   eprintln!("phoenix-inject only runs on Windows");
}

#[cfg(windows)]
mod windows {
   use std::{
      env,
      ffi::{
         OsStr,
         OsString,
         c_void,
      },
      fs,
      io,
      os::windows::ffi::{
         OsStrExt,
         OsStringExt,
      },
      path::{
         Path,
         PathBuf,
      },
      process::Command,
      ptr,
      sync::{
         Arc,
         Mutex,
         PoisonError,
         atomic::{
            AtomicBool,
            Ordering,
         },
      },
      thread,
      time::Duration,
   };

   use eframe::egui;
   use misstep::{
      OptionExt,
      ResultExt,
   };
   use phoenix_shortcuts::install::{
      DISCORD_FILE,
      saved_app,
   };

   type Handle = *mut c_void;

   #[repr(C)]
   struct ProcessInformation {
      process:    Handle,
      thread:     Handle,
      process_id: u32,
      thread_id:  u32,
   }

   const LAUNCHER_ASSET: &str = if cfg!(target_arch = "aarch64") {
      "fourcord-windows-aarch64.exe"
   } else {
      "fourcord-windows-x86_64.exe"
   };
   const SITE: &str = "https://raw.githubusercontent.com/onlyfourhundredthree/FourCord/dist";
   const LOADER_ASSET: &str = if cfg!(target_arch = "aarch64") {
      "phoenix-windows-aarch64.dll"
   } else {
      "phoenix-windows-x86_64.dll"
   };
   /// This loader's key in `version.json`'s `discord_loaders`.
   const PLATFORM: &str = if cfg!(target_arch = "aarch64") {
      "windows-aarch64"
   } else {
      "windows-x86_64"
   };

   const CREATE_SUSPENDED: u32 = 0x4;
   const MEM_COMMIT_RESERVE: u32 = 0x3000;
   const PAGE_READWRITE: u32 = 0x4;

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn CreateProcessW(
         application: *const u16,
         command_line: *mut u16,
         process_attributes: *const c_void,
         thread_attributes: *const c_void,
         inherit_handles: i32,
         flags: u32,
         environment: *const c_void,
         directory: *const u16,
         startup: *const c_void,
         info: *mut ProcessInformation,
      ) -> i32;
      fn VirtualAllocEx(
         process: Handle,
         address: *const c_void,
         size: usize,
         kind: u32,
         protect: u32,
      ) -> *mut c_void;
      fn WriteProcessMemory(
         process: Handle,
         address: *mut c_void,
         buffer: *const c_void,
         size: usize,
         written: *mut usize,
      ) -> i32;
      fn GetModuleHandleW(name: *const u16) -> Handle;
      fn GetProcAddress(module: Handle, name: *const u8) -> *mut c_void;
      fn LoadLibraryW(name: *const u16) -> Handle;
      fn QueueUserAPC(function: *mut c_void, thread: Handle, data: usize) -> u32;
      fn ResumeThread(thread: Handle) -> u32;
      fn TerminateProcess(process: Handle, code: u32) -> i32;
      fn CloseHandle(handle: Handle) -> i32;
      fn CreateToolhelp32Snapshot(flags: u32, process_id: u32) -> Handle;
      fn Process32FirstW(snapshot: Handle, entry: *mut c_void) -> i32;
      fn Process32NextW(snapshot: Handle, entry: *mut c_void) -> i32;
      fn Module32FirstW(snapshot: Handle, entry: *mut c_void) -> i32;
      fn Module32NextW(snapshot: Handle, entry: *mut c_void) -> i32;
      fn OpenProcess(access: u32, inherit: i32, process_id: u32) -> Handle;
      fn QueryFullProcessImageNameW(
         process: Handle,
         flags: u32,
         name: *mut u16,
         size: *mut u32,
      ) -> i32;
      fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
      fn GetUserDefaultUILanguage() -> u16;
   }

   /// Whether the installer speaks English: Windows shows its own interface
   /// in a language other than Turkish. There is no switch for it.
   pub(crate) fn english() -> bool {
      static ENGLISH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
      // `LANG_TURKISH` is primary language 0x1F.
      // SAFETY: takes nothing and only reads the user's setting.
      *ENGLISH.get_or_init(|| unsafe { GetUserDefaultUILanguage() } & 0x3FF != 0x1F)
   }

   /// `turkish`, or `english` when the installer speaks English.
   pub(crate) fn tr(turkish: &'static str, english_text: &'static str) -> &'static str {
      if english() { english_text } else { turkish }
   }

   #[link(name = "advapi32")]
   unsafe extern "system" {
      fn RegDeleteKeyValueW(key: isize, sub_key: *const u16, value: *const u16) -> i32;
   }

   #[link(name = "user32")]
   unsafe extern "system" {
      fn MessageBoxW(window: Handle, text: *const u16, caption: *const u16, kind: u32) -> i32;
      fn SendMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
      fn AllowSetForegroundWindow(process_id: u32) -> i32;
   }

   /// `AllowSetForegroundWindow`'s "any process".
   const ASFW_ANY: u32 = u32::MAX;

   /// Where the site serves `version.json` and the loaders. `FOURCORD_SITE`
   /// points it at a local server for testing; anything else must be https,
   /// since what it serves is loaded into Discord.
   fn site() -> misstep::Result<String> {
      let site = env::var("FOURCORD_SITE").unwrap_or_else(|_| SITE.to_owned());
      if !site_allowed(&site) {
         misstep::bail!(
            "{}",
            trf!(
               "FOURCORD_SITE https:// olmalı veya yerel bir sunucu olmalı, {site} değil",
               "FOURCORD_SITE must be https:// or a local server, not {site}"
            )
         );
      }
      Ok(site.trim_end_matches('/').to_owned())
   }

   fn site_allowed(site: &str) -> bool {
      site.starts_with("https://")
         || ["http://127.0.0.1", "http://localhost"]
            .iter()
            .any(|local| {
               site
                  .strip_prefix(local)
                  .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/']))
            })
   }

   /// Shows `text` in a message box, since the launcher has no console.
   pub fn alert(text: &str) {
      // SAFETY: both strings are NUL-terminated and outlive the call.
      unsafe {
         MessageBoxW(
            ptr::null_mut(),
            wide(text).as_ptr(),
            wide("4Cord").as_ptr(),
            0x10,
         )
      };
   }

   /// `err` for a person: its outermost context, a sentence saying what
   /// happened and what to do, then the rest as details for a bug report.
   pub fn describe(err: &misstep::Report) -> String {
      let mut contexts = err.contexts().iter().rev();
      let Some(headline) = contexts.next() else {
         return err.to_string();
      };
      let details = contexts
         .map(ToString::to_string)
         .chain(err.chain().map(ToString::to_string))
         .collect::<Vec<_>>()
         .join(": ");
      format!("{headline}\n\nDetails: {details}")
   }

   /// Asks a yes or no question, true for yes.
   fn ask(text: &str) -> bool {
      // `MB_YESNO | MB_ICONQUESTION`, and `IDYES`.
      // SAFETY: both strings are NUL-terminated and outlive the call.
      unsafe {
         MessageBoxW(
            ptr::null_mut(),
            wide(text).as_ptr(),
            wide("4Cord").as_ptr(),
            0x24,
         ) == 6
      }
   }

   const SNAPSHOT_PROCESSES: u32 = 0x2;
   const SNAPSHOT_MODULES: u32 = 0x8 | 0x10;
   /// `TERMINATE | QUERY_LIMITED_INFORMATION | SYNCHRONIZE`.
   const PROCESS_ACCESS: u32 = 0x0010_1001;

   /// The UTF-16 text in `entry` from byte `at`, up to its NUL.
   fn entry_text(entry: &[u8], at: usize) -> OsString {
      let units: Vec<u16> = entry[at..]
         .as_chunks::<2>()
         .0
         .iter()
         .map(|pair| u16::from_le_bytes(*pair))
         .take_while(|&unit| unit != 0)
         .collect();
      OsString::from_wide(&units)
   }

   /// Every running process of `exe`, opened to end it: Discord's main
   /// process and its helpers. In a channel install that includes an older
   /// build still running, which a second start would hand off to.
   fn running(exe: &Path) -> Vec<(Handle, u32)> {
      let name = exe.file_name().unwrap_or_default();
      let want = exe.as_os_str().to_string_lossy().to_lowercase();
      let channel = |exe: &Path| {
         let root = crate::channel::root(exe.parent()?)?;
         Some(root.as_os_str().to_string_lossy().to_lowercase())
      };
      let want_channel = channel(exe);
      // SAFETY: a process snapshot of the whole system.
      let snapshot = unsafe { CreateToolhelp32Snapshot(SNAPSHOT_PROCESSES, 0) };
      if snapshot as isize == -1 {
         return Vec::new();
      }
      // `PROCESSENTRY32W`: its size first, the pid at 8, the file name at 44.
      let mut entry = [0u64; 71];
      entry[0] = 568;
      let mut found = Vec::new();
      // SAFETY: `entry` is a 568-byte `PROCESSENTRY32W` with its size set.
      let mut more = unsafe { Process32FirstW(snapshot, entry.as_mut_ptr().cast()) } != 0;
      while more {
         let bytes: &[u8] = as_bytes(&entry);
         let pid = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
         if entry_text(bytes, 44).eq_ignore_ascii_case(name) {
            // SAFETY: opens by pid, checked for null below.
            let process = unsafe { OpenProcess(PROCESS_ACCESS, 0, pid) };
            if !process.is_null() {
               let mut path = [0u16; 1024];
               let mut len = u32::try_from(path.len()).unwrap_or(1024);
               // SAFETY: `path` holds `len` units.
               let named = unsafe {
                  QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &raw mut len)
               } != 0;
               let path = String::from_utf16_lossy(&path[..len as usize]).to_lowercase();
               let same = path == want
                  || want_channel.is_some() && channel(Path::new(&path)) == want_channel;
               if named && same {
                  found.push((process, pid));
               } else {
                  // SAFETY: opened above, closed once.
                  unsafe { CloseHandle(process) };
               }
            }
         }
         // SAFETY: as above.
         more = unsafe { Process32NextW(snapshot, entry.as_mut_ptr().cast()) } != 0;
      }
      // SAFETY: the snapshot is closed once.
      unsafe { CloseHandle(snapshot) };
      found
   }

   /// Whether process `pid` has a module named `dll` loaded.
   fn has_module(pid: u32, dll: &OsStr) -> bool {
      // SAFETY: a module snapshot of one process.
      let snapshot = unsafe { CreateToolhelp32Snapshot(SNAPSHOT_MODULES, pid) };
      if snapshot as isize == -1 {
         return false;
      }
      // `MODULEENTRY32W`: its size first, the module name at 48.
      let mut entry = [0u64; 135];
      entry[0] = 1080;
      let mut found = false;
      // SAFETY: `entry` is a 1080-byte `MODULEENTRY32W` with its size set.
      let mut more = unsafe { Module32FirstW(snapshot, entry.as_mut_ptr().cast()) } != 0;
      while more && !found {
         found = entry_text(as_bytes(&entry), 48).eq_ignore_ascii_case(dll);
         // SAFETY: as above.
         more = unsafe { Module32NextW(snapshot, entry.as_mut_ptr().cast()) } != 0;
      }
      // SAFETY: the snapshot is closed once.
      unsafe { CloseHandle(snapshot) };
      found
   }

   const fn as_bytes(words: &[u64]) -> &[u8] {
      // SAFETY: any `u64`s are valid bytes, and the length covers them.
      unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), size_of_val(words)) }
   }

   fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
      text.as_ref().encode_wide().chain([0]).collect()
   }

   fn append_quoted(command: &mut Vec<u16>, arg: &OsStr) {
      const QUOTE: u16 = b'"' as u16;
      const SLASH: u16 = b'\\' as u16;
      command.push(QUOTE);
      let mut slashes = 0;
      for unit in arg.encode_wide() {
         if unit == SLASH {
            slashes += 1;
            continue;
         }
         // Windows treats backslashes before a quote as escapes.
         let count = if unit == QUOTE {
            slashes * 2 + 1
         } else {
            slashes
         };
         command.extend(std::iter::repeat_n(SLASH, count));
         command.push(unit);
         slashes = 0;
      }
      command.extend(std::iter::repeat_n(SLASH, slashes * 2));
      command.push(QUOTE);
   }

   fn check(ok: bool) -> io::Result<()> {
      if ok {
         Ok(())
      } else {
         Err(io::Error::last_os_error())
      }
   }

   /// `--wait-pid <pid>`, which an in-app restart passes so this starts
   /// Discord only once the old one is gone.
   fn wait_pid(
      args: &mut std::iter::Peekable<impl Iterator<Item = OsString>>,
   ) -> misstep::Result<Option<u32>> {
      if args.next_if(|arg| arg == "--wait-pid").is_none() {
         return Ok(None);
      }
      let pid = args
         .next()
         .and_then(|pid| pid.to_str()?.parse::<u32>().ok())
         .context(tr("--wait-pid bir işlem kimliği ister", "--wait-pid takes a process id"))?;
      Ok(Some(pid))
   }

   /// What [`wait_for_exit`] came to.
   #[derive(Debug)]
   enum Exit {
      /// It exited, or no process has that id.
      Gone,
      /// It still ran when the wait ended.
      Running,
      /// It couldn't be opened to wait for, so it wasn't.
      Unopened(io::Error),
   }

   /// Waits up to `timeout` for process `pid` to exit. One already gone, or
   /// one this can't open, doesn't wait.
   fn wait_for_exit(pid: u32, timeout: Duration) -> Exit {
      const SYNCHRONIZE: u32 = 0x0010_0000;
      const WAIT_OBJECT_0: u32 = 0;
      const ERROR_INVALID_PARAMETER: i32 = 87;
      // SAFETY: opens by pid, checked for null below.
      let process = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
      if process.is_null() {
         // `OpenProcess` names an id no process has an invalid parameter.
         let err = io::Error::last_os_error();
         return if err.raw_os_error() == Some(ERROR_INVALID_PARAMETER) {
            Exit::Gone
         } else {
            Exit::Unopened(err)
         };
      }
      let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
      // SAFETY: opened with SYNCHRONIZE above, and closed once.
      let waited = unsafe {
         let waited = WaitForSingleObject(process, millis);
         CloseHandle(process);
         waited
      };
      if waited == WAIT_OBJECT_0 { Exit::Gone } else { Exit::Running }
   }

   /// How long a launcher started with `--wait-pid` gives the Discord that
   /// asked for the restart to exit before ending it.
   const RESTART_WAIT: Duration = Duration::from_mins(1);

   /// `open` without the Discord `pid` that asked this launcher to restart
   /// it and still ran after [`RESTART_WAIT`], ended first: a hand-off to it
   /// would leave no Discord once it exits. `open` holds only this install's
   /// Discord.
   fn end_waited(open: Vec<(Handle, u32)>, pid: u32) -> Vec<(Handle, u32)> {
      let (waited, rest): (Vec<_>, Vec<_>) = open.into_iter().partition(|&(_, open)| open == pid);
      for (process, _) in waited {
         println!("ending Discord (pid {pid})");
         // SAFETY: opened with TERMINATE by `running`.
         if unsafe { TerminateProcess(process, 0) } == 0 {
            println!("couldn't end Discord (pid {pid}): {}", io::Error::last_os_error());
         }
         // SAFETY: opened with SYNCHRONIZE by `running`, closed once.
         unsafe {
            WaitForSingleObject(process, 5000);
            CloseHandle(process);
         }
      }
      rest
   }

   /// Set for the launcher a self-update starts, so it doesn't update again.
   const SELF_UPDATED: &str = "FOURCORD_SELF_UPDATED";
   /// Picks the update channel like `--channel`.
   const CHANNEL_VAR: &str = "FOURCORD_CHANNEL";
   /// Picks the Discord install like `--discord`. Discord inherits it, so
   /// every restart through the launcher starts the same install.
   const DISCORD_VAR: &str = "FOURCORD_DISCORD";

   /// Where the launcher takes FourCord from, as `crates/runtime/src/update.rs`
   /// names them in `launcher.conf`.
   #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
   enum Channel {
      #[default]
      Stable,
      Prerelease,
   }

   impl Channel {
      fn parse(name: &str) -> Option<Self> {
         match name.trim() {
            "stable" => Some(Self::Stable),
            "prerelease" => Some(Self::Prerelease),
            _ => None,
         }
      }

      const fn name(self) -> &'static str {
         match self {
            Self::Stable => "stable",
            Self::Prerelease => "prerelease",
         }
      }

      /// Where `site` serves this channel's `version.json` and `plugins/`.
      fn base(self, site: &str) -> String {
         match self {
            Self::Stable => site.to_owned(),
            Self::Prerelease => format!("{site}/prerelease"),
         }
      }

      /// The channel loader `version` was published on: prerelease builds
      /// carry `-pre.<run>`.
      fn of_version(version: &str) -> Self {
         if version.contains("-pre.") {
            Self::Prerelease
         } else {
            Self::Stable
         }
      }

      /// The last `channel=` line of `conf`; a missing or unknown one is
      /// stable.
      fn from_conf(conf: &str) -> Self {
         conf
            .lines()
            .rev()
            .find_map(|line| {
               let (key, value) = line.split_once('=')?;
               (key.trim() == "channel").then_some(value)
            })
            .and_then(Self::parse)
            .unwrap_or_default()
      }
   }

   /// `--channel <name>`, which comes before the other arguments.
   fn channel_arg(
      args: &mut std::iter::Peekable<impl Iterator<Item = OsString>>,
   ) -> misstep::Result<Option<Channel>> {
      if args.next_if(|arg| arg == "--channel").is_none() {
         return Ok(None);
      }
      let name = args
         .next()
         .context("--channel, stable veya prerelease ister")?;
      named_channel(&name.to_string_lossy()).map(Some)
   }

   /// `--discord <dir>`, which comes after `--channel`.
   fn discord_arg(
      args: &mut std::iter::Peekable<impl Iterator<Item = OsString>>,
   ) -> misstep::Result<Option<PathBuf>> {
      if args.next_if(|arg| arg == "--discord").is_none() {
         return Ok(None);
      }
      let dir = args
         .next()
         .filter(|dir| !dir.is_empty())
         .context(tr(
            "--discord, Discord Phoenix'in kurulu olduğu klasörü ister",
            "--discord takes the folder Discord Phoenix is installed in",
         ))?;
      Ok(Some(PathBuf::from(dir)))
   }

   /// Whether `args` hand the launcher a DLL: a dev run, which installs
   /// nothing, so it starts the saved Discord like the installed launcher.
   fn dev_run(args: &[OsString]) -> bool {
      args
         .iter()
         .take_while(|arg| *arg != "--")
         .any(|arg| is_dll(arg))
   }

   fn is_dll(arg: &OsStr) -> bool {
      Path::new(arg)
         .extension()
         .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
   }

   /// The official installer's Discord, when nothing else names one.
   fn default_app(local: &Path) -> PathBuf {
      local.join(r"DiscordPhoenix\app")
   }

   fn save_app(home: &Path, app: &Path) {
      let saved = crate::discord::saved_path(app);
      let _ = fs::create_dir_all(home)
         .and_then(|()| fs::write(home.join(DISCORD_FILE), saved.as_os_str().as_encoded_bytes()));
   }

   /// The folder holding Discord's executable: `--discord`'s, saved when this
   /// run installs FourCord, else `FOURCORD_DISCORD`'s, else the saved one
   /// unless this run installs, else the only Phoenix install found or the
   /// one the user picks, which is saved. With none found, the one the user
   /// installs from the `wanted` channel's pins. `None` when the user closed a
   /// picker.
   fn discord_app(
      local: &Path,
      home: &Path,
      asked: Option<PathBuf>,
      installing: bool,
      wanted: Option<Channel>,
   ) -> misstep::Result<Option<PathBuf>> {
      let var = env::var_os(DISCORD_VAR)
         .filter(|dir| !dir.is_empty())
         .map(PathBuf::from);
      let app = if let Some(dir) = asked {
         let app = crate::discord::app_in(&dir);
         if installing && let Some(app) = &app {
            save_app(home, app);
         }
         app.unwrap_or(dir)
      } else if let Some(dir) = var {
         crate::discord::app_in(&dir).unwrap_or(dir)
      } else if let Some(app) = saved_app(home).filter(|_| !installing) {
         app
      } else {
         let mut found = crate::discord::installs(local);
         let picked = match found.len() {
            0 => {
               let app = default_app(local);
               // Never over a Discord already there.
               let missing = crate::discord::client(&app).is_none();
               if missing && install_discord(local, home, channel(local, &app, wanted)?)?.is_none()
               {
                  return Ok(None);
               }
               return Ok(Some(app));
            },
            1 => 0,
            _ => {
               let Some(picked) = pick(&found, &default_app(local)) else {
                  return Ok(None);
               };
               picked
            },
         };
         let app = found.swap_remove(picked);
         save_app(home, &app);
         app
      };
      // The channel install rather than its build, so a restart after
      // Discord's updater added a build starts the newest.
      // SAFETY: the launcher is single-threaded.
      unsafe { env::set_var(DISCORD_VAR, crate::discord::saved_path(&app)) };
      Ok(Some(app))
   }

   /// `TASKDIALOG_BUTTON`, which `commctrl.h` packs to 1 byte.
   #[repr(C, packed)]
   struct TaskButton {
      id:   i32,
      text: *const u16,
   }

   /// `TASKDIALOGCONFIG`, packed like its button.
   #[repr(C, packed)]
   struct TaskConfig {
      size:              u32,
      parent:            Handle,
      instance:          Handle,
      flags:             i32,
      common_buttons:    i32,
      title:             *const u16,
      icon:              *const u16,
      instruction:       *const u16,
      content:           *const u16,
      button_count:      u32,
      buttons:           *const TaskButton,
      default_button:    i32,
      radio_count:       u32,
      radios:            *const TaskButton,
      default_radio:     i32,
      verification:      *const u16,
      expanded:          *const u16,
      expanded_control:  *const u16,
      collapsed_control: *const u16,
      footer_icon:       *const u16,
      footer:            *const u16,
      callback:          Option<TaskCallback>,
      callback_data:     isize,
      width:             u32,
   }

   type TaskDialog =
      unsafe extern "system" fn(*const TaskConfig, *mut i32, *mut i32, *mut i32) -> i32;
   type TaskCallback = unsafe extern "system" fn(Handle, u32, usize, isize, isize) -> i32;

   /// Common Controls 6's `TaskDialogIndirect`, which the launcher's manifest
   /// asks for.
   fn task_dialog() -> Option<TaskDialog> {
      // SAFETY: a NUL-terminated name.
      let comctl = unsafe { LoadLibraryW(wide("comctl32.dll").as_ptr()) };
      if comctl.is_null() {
         return None;
      }
      // SAFETY: a loaded module and a NUL-terminated name.
      let show = unsafe { GetProcAddress(comctl, c"TaskDialogIndirect".as_ptr().cast()) };
      // SAFETY: `TaskDialogIndirect`'s signature in `commctrl.h`.
      (!show.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, TaskDialog>(show) })
   }

   /// A task dialog showing `title`, `instruction` and `content`, which must
   /// outlive it, and nothing else.
   fn task_config(title: &[u16], instruction: &[u16], content: &[u16]) -> TaskConfig {
      TaskConfig {
         size:              size_of::<TaskConfig>().try_into().unwrap_or(u32::MAX),
         parent:            ptr::null_mut(),
         instance:          ptr::null_mut(),
         flags:             0,
         common_buttons:    0,
         title:             title.as_ptr(),
         icon:              ptr::null(),
         instruction:       instruction.as_ptr(),
         content:           content.as_ptr(),
         button_count:      0,
         buttons:           ptr::null(),
         default_button:    0,
         radio_count:       0,
         radios:            ptr::null(),
         default_radio:     0,
         verification:      ptr::null(),
         expanded:          ptr::null(),
         expanded_control:  ptr::null(),
         collapsed_control: ptr::null(),
         footer_icon:       ptr::null(),
         footer:            ptr::null(),
         callback:          None,
         callback_data:     0,
         width:             0,
      }
   }

   fn channel_label(app: &Path) -> &'static str {
      let root = crate::discord::saved_path(app);
      let name = root.file_name().and_then(OsStr::to_str).unwrap_or("");
      if name.eq_ignore_ascii_case("Discord") {
         "Discord Stable"
      } else if name.eq_ignore_ascii_case("DiscordCanary") {
         "Discord Canary"
      } else if name.eq_ignore_ascii_case("DiscordPTB") {
         "Discord PTB"
      } else if name.eq_ignore_ascii_case("DiscordDevelopment") {
         "Discord Development"
      } else if name.eq_ignore_ascii_case("DiscordPhoenix") || root.ends_with(r"DiscordPhoenix\app")
      {
         "Discord Phoenix"
      } else {
         "Discord"
      }
   }

   /// Asks which of several Discord installs to start, by index. `None` when
   /// the user cancels. Without the task dialog it takes `default`, the
   /// official installer's, when found, else the first, and says so.
   /// A label for `app`: its channel and version, then its path on its own
   /// line.
   fn install_label(app: &Path) -> String {
      let channel = channel_label(app);
      let version = crate::discord::phoenix(app)
         .and_then(|exe| crate::discord::version(&exe))
         .unwrap_or_else(|| "?".to_owned());
      let root = crate::discord::saved_path(app);
      format!("{channel}  •  v{version}\n{}", root.display())
   }

   fn pick(apps: &[PathBuf], default: &Path) -> Option<usize> {
      let labels: Vec<String> = apps.iter().map(|app| install_label(app)).collect();
      let picked = command_links(
         tr("Başlatılacak Discord sürümünü seç", "Choose the Discord to start"),
         tr(
            "Birden fazla Discord Phoenix kurulumu bulundu. Seçtiğin kurulum varsayılan olarak \
             kaydedilir.",
            "More than one Discord Phoenix install was found. The one you choose is saved as the \
             default.",
         ),
         &labels,
      );
      match picked {
         Choice::Picked(index) => Some(index),
         Choice::Declined => None,
         Choice::NoDialog => {
            let index = apps.iter().position(|app| app == default).unwrap_or(0);
            alert(&trf!(
               "4Cord {} Discord Phoenix kurulumu buldu ve şunu başlatıyor: {}.\n\nBaşka bir \
                kurulum için --discord <klasör> parametresiyle çalıştır.",
               "4Cord found {} Discord Phoenix installs and is starting this one: {}.\n\nRun it \
                with --discord <folder> for another.",
               apps.len(),
               apps[index].display()
            ));
            Some(index)
         },
      }
   }

   /// What the user did with the picker.
   enum Choice {
      Picked(usize),
      Declined,
      NoDialog,
   }

   /// A task dialog with one command link per label, the first the default,
   /// and Cancel.
   fn command_links(instruction: &str, content: &str, labels: &[String]) -> Choice {
      /// The first button's id; Cancel is 2.
      const FIRST: i32 = 100;
      let Some(show) = task_dialog() else {
         return Choice::NoDialog;
      };
      let texts: Vec<Vec<u16>> = labels.iter().map(wide).collect();
      let buttons: Vec<TaskButton> = texts
         .iter()
         .zip(FIRST..)
         .map(|(text, id)| TaskButton { id, text: text.as_ptr() })
         .collect();
      let (title, instruction, content) = (wide("4Cord"), wide(instruction), wide(content));
      let config = TaskConfig {
         // `TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_COMMAND_LINKS`.
         flags: 0x18,
         // `TDCBF_CANCEL_BUTTON`.
         common_buttons: 0x8,
         button_count: buttons.len().try_into().unwrap_or(0),
         buttons: buttons.as_ptr(),
         default_button: FIRST,
         ..task_config(&title, &instruction, &content)
      };
      let mut chosen = 0;
      // SAFETY: the config's strings and buttons outlive the call, and the
      // outputs left null are optional.
      let result =
         unsafe { show(&raw const config, &raw mut chosen, ptr::null_mut(), ptr::null_mut()) };
      if result < 0 {
         return Choice::NoDialog;
      }
      usize::try_from(chosen - FIRST)
         .ok()
         .filter(|&index| index < labels.len())
         .map_or(Choice::Declined, Choice::Picked)
   }

   #[link(name = "shell32")]
   unsafe extern "system" {
      fn ShellExecuteW(
         window: Handle,
         operation: *const u16,
         file: *const u16,
         parameters: *const u16,
         directory: *const u16,
         show_command: i32,
      ) -> isize;
   }

   /// Opens `url`, a NUL-terminated UTF-16 string, in the user's browser.
   fn open_url(url: *const u16) {
      // SAFETY: `url` is NUL-terminated for the call's duration; the other
      // arguments are optional and `SW_SHOWNORMAL` needs no window.
      unsafe {
         ShellExecuteW(
            ptr::null_mut(),
            wide("open").as_ptr(),
            url,
            ptr::null(),
            ptr::null(),
            1,
         )
      };
   }

   /// The manager window's links.
   const MANAGER_SITE: &str = "https://github.com/onlyfourhundredthree/FourCord";
   const MANAGER_SUPPORT: &str = "https://discord.gg/403";

   /// Opens `url` in the user's browser.
   fn open_site(url: &str) {
      open_url(wide(url).as_ptr());
   }

   /// Where the manager reads Discord's newest Phoenix build from.
   /// `FOURCORD_PHOENIX_MANIFEST` points it at a local server for testing.
   fn phoenix_manifest() -> String {
      env::var("FOURCORD_PHOENIX_MANIFEST")
         .ok()
         .filter(|url| site_allowed(url))
         .unwrap_or_else(|| crate::install::MANIFEST.to_owned())
   }

   /// The Discord channel an install of `label`'s kind is on.
   fn phoenix_channel(app: &Path) -> &'static str {
      match channel_label(app) {
         "Discord Canary" => "canary",
         "Discord PTB" => "ptb",
         "Discord Development" => "development",
         _ => "stable",
      }
   }

   /// The `version.json` of the channel at `base`, from the first source that
   /// answers within [`crate::mirror::PER_HOST`], and whether it came from a
   /// mirror rather than `base` itself.
   fn manifest_text(base: &str) -> misstep::Result<(bool, String)> {
      let bases = crate::mirror::manifest_bases(base);
      let (index, manifest) = crate::mirror::first(&bases, crate::mirror::PER_HOST, |base, limit| {
         crate::http::text(&format!("{base}/version.json"), limit)
      })?;
      Ok((index > 0, manifest))
   }

   /// FourCord's newest loader the site lists, which blocks on the network.
   fn latest_fourcord(wanted: Option<Channel>) -> misstep::Result<String> {
      let root = site()?;
      let base = wanted.unwrap_or_default().base(&root);
      let (_, manifest) = manifest_text(&base).map_err(|err| {
         err.context(tr(
            "4Cord'un güncelleme sunucularına (GitHub, jsDelivr) bağlanılamadı. SplitWire gibi \
             bir araç kullanıyorsanız FourCord.exe'yi de izin verilen uygulamalara ekleyin.",
            "Couldn't reach 4Cord's update servers (GitHub, jsDelivr). If you use a tool like \
             SplitWire, add FourCord.exe to its allowed apps too.",
         ))
      })?;
      loader_version(&manifest).map(str::to_owned).ok_or_else(|| {
         misstep::report!(
            "{}",
            tr("4Cord'un sürüm bilgisi okunamadı.", "Couldn't read 4Cord's version information.")
         )
      })
   }

   /// The FourCord loader installed in `home`, if any.
   fn installed_fourcord(home: &Path) -> Option<String> {
      let text = fs::read_to_string(home.join("version.txt")).ok()?;
      let text = text.trim();
      (!text.is_empty()).then(|| text.to_owned())
   }

   /// What the update check says about FourCord and, with an install
   /// selected, about its Discord Phoenix. Blocks on the network.
   fn check_updates(home: &Path, wanted: Option<Channel>, app: Option<&Path>) -> String {
      let installed = installed_fourcord(home);
      let mut lines = vec![match (&installed, latest_fourcord(wanted)) {
         (Some(have), Ok(last)) if *have == last => {
            format!("{} (v{have}).", tr("4Cord güncel", "4Cord is up to date"))
         },
         (Some(have), Ok(last)) => {
            format!("{}: v{have} -> v{last}.", tr("4Cord güncellemesi var", "4Cord update available"))
         },
         (None, Ok(last)) => format!(
            "{} v{last}.",
            tr("4Cord kurulu değil; son sürüm", "4Cord is not installed; the latest version is")
         ),
         (_, Err(err)) => describe(&err),
      }];
      if let Some(app) = app {
         let have = crate::discord::phoenix(app).and_then(|exe| crate::discord::version(&exe));
         let last = crate::install::latest_package(&phoenix_manifest(), phoenix_channel(app))
            .map(|package| package.version);
         lines.push(match (have, last) {
            // Only a notice: the update installs by itself (Discord's updater,
            // or FourCord's for an install Discord doesn't manage), and the
            // launcher always starts the newest build folder.
            (Some(have), Ok(last)) if crate::loaders::older(&have, &last) => format!(
               "{}: v{have} -> v{last}.\n{}",
               tr("Discord Phoenix güncellemesi var", "Discord Phoenix update available"),
               tr(
                  "Discord'un güncelleyicisi bunu kendiliğinden kurar; yapmanız gereken bir şey \
                   yok.",
                  "Discord's updater installs it by itself; there is nothing you need to do.",
               )
            ),
            (Some(have), Ok(_)) => {
               format!("{} (v{have}).", tr("Discord Phoenix güncel", "Discord Phoenix is up to date"))
            },
            (None, Ok(last)) => format!(
               "{} v{last}.",
               tr("Discord Phoenix'in son sürümü", "The latest Discord Phoenix is")
            ),
            (_, Err(err)) => describe(&err),
         });
      }
      lines.join("\n\n")
   }

   /// Installs FourCord for the Discord Phoenix at `app`, the install the
   /// user picked, without downloading Discord: copies this launcher into
   /// `home`, saves `app` as the one to start, adds the shortcuts and brings
   /// the loader up to date. `repair` forgets the loader's recorded version
   /// first, so it is fetched again.
   fn install_selected(
      local: &Path,
      home: &Path,
      app: &Path,
      wanted: Option<Channel>,
      repair: bool,
   ) -> misstep::Result<String> {
      phoenix_exe(app)?;
      fs::create_dir_all(home)
         .with_context(|| trf!("{} oluşturulamadı", "Couldn't create {}", home.display()))?;
      // A loader shipped beside this launcher lets a first install work
      // offline; the next start still updates it from the site.
      let sibling = env::current_exe()?.with_file_name("FourCord.dll");
      if sibling.is_file() && !home.join("FourCord.dll").is_file() {
         let _ = fs::copy(&sibling, home.join("FourCord.dll"));
      }
      if repair {
         let _ = fs::remove_file(home.join("version.txt"));
      }
      save_app(home, app);
      install(local, home, app, true, wanted, repair)?;
      if repair {
         // The bad sessions that sent the user here would keep plugins off
         // on the repaired 4Cord's first start. A failed repair keeps them,
         // and with them safe mode and Phoenix's own fallback.
         reset_unclean_starts(local, app);
      }
      Ok(if english() {
         format!(
            "4Cord was installed for {} in {}. Discord now starts with 4Cord from its shortcut \
             and at Windows startup.",
            channel_label(app),
            home.display()
         )
      } else {
         format!(
            "4Cord, {} için {} konumuna kuruldu. Discord artık kısayolundan da, Windows \
             açılışında da 4Cord ile başlar.",
            channel_label(app),
            home.display()
         )
      })
   }

   /// One row of the install list: its label and the install itself.
   struct Install {
      app:     PathBuf,
      title:   String,
      path:    String,
      /// Whether the install holds a Phoenix build. Discord only downloads
      /// one while the account's early access is on.
      phoenix: bool,
   }

   fn no_phoenix() -> &'static str {
      tr(
         "Bu Discord kurulumunda Phoenix yok. Discord'da Ayarlar > Phoenix'ten erken erişimi açıp \
          Discord'u yeniden başlatın, sonra Yenile'ye basın.",
         "This Discord install has no Phoenix build. Turn on early access in Discord under \
          Settings > Phoenix, restart Discord, then press Refresh.",
      )
   }

   /// The `--manage` window: a real native window (not a task dialog) built
   /// with `egui`/`eframe`, so the installer looks like Vencord's rather than
   /// a Win32 dialog. Lists every detected Discord Phoenix install as a radio
   /// choice with Kur, Onar and Kaldır buttons, and the project's links at
   /// the bottom. Reuses `install_discord`, `uninstall` and `channel`
   /// unchanged; this only adds the window around them.
   struct ManagerApp {
      local:    PathBuf,
      home:     PathBuf,
      wanted:   Option<Channel>,
      installs: Vec<Install>,
      selected: usize,
      status:   Arc<Mutex<String>>,
      busy:     Arc<AtomicBool>,
      was_busy: bool,
      logo:     Option<egui::TextureHandle>,
      /// FourCord's newest version: `None` while it is being looked up, then
      /// what the site said (`Some(None)` when it said nothing).
      latest:   Arc<Mutex<Option<Option<String>>>>,
   }

   impl ManagerApp {
      fn new(local: PathBuf, home: PathBuf, wanted: Option<Channel>) -> Self {
         let latest = Arc::new(Mutex::new(None));
         // Off the window's thread, so a slow network never delays it.
         let slot = Arc::clone(&latest);
         thread::spawn(move || {
            let found = latest_fourcord(wanted).ok();
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(found);
         });
         let mut app = Self {
            local,
            home,
            wanted,
            installs: Vec::new(),
            selected: 0,
            status: Arc::new(Mutex::new(String::new())),
            busy: Arc::new(AtomicBool::new(false)),
            was_busy: false,
            logo: None,
            latest,
         };
         app.refresh();
         app
      }

      fn refresh(&mut self) {
         self.installs = crate::discord::installs(&self.local)
            .into_iter()
            .map(|app| {
               let title = channel_label(&app).to_owned();
               let path = crate::discord::saved_path(&app).display().to_string();
               Install { app, title, path, phoenix: true }
            })
            .collect();
         // Channel installs without a Phoenix build are listed too, so the
         // missing early access is said rather than guessed at.
         for (name, title) in [
            ("Discord", "Discord Stable"),
            ("DiscordPTB", "Discord PTB"),
            ("DiscordCanary", "Discord Canary"),
         ] {
            let root = self.local.join(name);
            let known = self
               .installs
               .iter()
               .any(|install| crate::discord::saved_path(&install.app) == root);
            if !known && root.join("Update.exe").is_file() {
               let path = root.display().to_string();
               self.installs.push(Install { app: root, title: title.to_owned(), path, phoenix: false });
            }
         }
         if self.selected >= self.installs.len() {
            self.selected = 0;
         }
      }

      /// Runs `work` on another thread, showing `busy_text` meanwhile, unless
      /// an action is already running.
      fn run_action(
         &self,
         busy_text: &str,
         work: impl FnOnce() -> misstep::Result<String> + Send + 'static,
      ) {
         if self.busy.swap(true, Ordering::AcqRel) {
            return;
         }
         *self.status.lock().unwrap_or_else(PoisonError::into_inner) = busy_text.to_owned();
         let (status, busy) = (Arc::clone(&self.status), Arc::clone(&self.busy));
         thread::spawn(move || {
            let text = match work() {
               Ok(text) => text,
               Err(err) => describe(&err),
            };
            *status.lock().unwrap_or_else(PoisonError::into_inner) = text;
            busy.store(false, Ordering::Release);
         });
      }
   }

   /// The bold face (`assets/fonts/Lato-Bold.ttf`, SIL OFL), which egui's
   /// default fonts lack.
   fn bold() -> egui::FontFamily {
      egui::FontFamily::Name("bold".into())
   }

   const GREEN: egui::Color32 = egui::Color32::from_rgb(138, 175, 124);
   const BG: egui::Color32 = egui::Color32::from_rgb(38, 38, 38);
   const PINK: egui::Color32 = egui::Color32::from_rgb(211, 134, 155);
   const TEAL: egui::Color32 = egui::Color32::from_rgb(131, 192, 146);
   const GREY: egui::Color32 = egui::Color32::from_rgb(146, 131, 116);
   const OLIVE: egui::Color32 = egui::Color32::from_rgb(168, 180, 106);
   const AQUA: egui::Color32 = egui::Color32::from_rgb(122, 173, 164);
   const CORAL: egui::Color32 = egui::Color32::from_rgb(233, 106, 98);
   const ORANGE: egui::Color32 = egui::Color32::from_rgb(214, 93, 14);
   const BROWN: egui::Color32 = egui::Color32::from_rgb(60, 42, 30);

   /// A wide, rounded, filled action button in the Vencord installer's style.
   fn action_button(
      ui: &mut egui::Ui,
      text: &str,
      fill: egui::Color32,
      width: f32,
      enabled: bool,
   ) -> bool {
      ui.add_enabled(
         enabled,
         egui::Button::new(
            egui::RichText::new(text)
               .size(17.0)
               .color(egui::Color32::from_rgb(30, 30, 30)),
         )
         .fill(fill)
         .rounding(10.0)
         .min_size(egui::vec2(width, 52.0)),
      )
      .clicked()
   }

   impl eframe::App for ManagerApp {
      fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
         let busy = self.busy.load(Ordering::Acquire);
         let latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner).clone();
         // Redraws while an action's or the version lookup's background thread
         // is still running, so its text appears as soon as it's done.
         if busy || latest.is_none() {
            ctx.request_repaint_after(Duration::from_millis(150));
         }
         // The install list changes when an action finishes.
         if self.was_busy && !busy {
            self.refresh();
         }
         self.was_busy = busy;

         let frame = egui::Frame::none().fill(BG).inner_margin(egui::Margin::symmetric(28.0, 22.0));
         egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
               let logo = self
                  .logo
                  .get_or_insert_with(|| {
                     // `assets/logo-header.rgba`: the whole logo, 192 px.
                     let image = egui::ColorImage::from_rgba_unmultiplied(
                        [192, 192],
                        include_bytes!("../../../assets/logo-header.rgba"),
                     );
                     ctx.load_texture("fourcord-logo", image, egui::TextureOptions::LINEAR)
                  })
                  .id();
               ui.image((logo, egui::vec2(84.0, 84.0)));
               ui.add_space(8.0);
               ui.vertical(|ui| {
                  ui.label(
                     egui::RichText::new("4Cord Installer")
                        .size(38.0)
                        .family(bold())
                        .color(PINK),
                  );
                  ui.horizontal(|ui| {
                     ui.spacing_mut().item_spacing.x = 6.0;
                     let grey = |text: String| egui::RichText::new(text).size(15.0).color(GREY);
                     let teal = |text: String| egui::RichText::new(text).size(15.0).color(TEAL);
                     ui.label(grey(format!("Installer v{}", env!("CARGO_PKG_VERSION"))));
                     ui.label(grey("|".to_owned()));
                     let unknown = tr("bilinmiyor", "unknown");
                     ui.label(grey(tr("Son 4Cord:", "Latest 4Cord:").to_owned()));
                     ui.label(teal(match &latest {
                        None => tr("denetleniyor...", "checking...").to_owned(),
                        Some(Some(version)) => format!("v{version}"),
                        Some(None) => unknown.to_owned(),
                     }));
                     ui.label(grey("|".to_owned()));
                     ui.label(grey(tr("Kurulu:", "Installed:").to_owned()));
                     ui.label(teal(
                        installed_fourcord(&self.home).map_or_else(|| unknown.to_owned(), |v| format!("v{v}")),
                     ));
                  });
               });
            });
            ui.add_space(14.0);

            egui::Frame::none()
               .fill(BROWN)
               .stroke(egui::Stroke::new(1.5_f32, ORANGE))
               .rounding(10.0)
               .inner_margin(14.0)
               .show(ui, |ui| {
                  ui.set_width(ui.available_width());
                  ui.label(
                     egui::RichText::new(tr("Resmi İndirme Uyarısı", "Official Download Notice"))
                        .size(20.0)
                        .family(bold())
                        .color(egui::Color32::from_rgb(250, 189, 47)),
                  );
                  ui.add_space(4.0);
                  ui.label(
                     egui::RichText::new(tr(
                        "4Cord'un tek resmi kaynakları GitHub (onlyfourhundredthree/FourCord) \
                         ve discord.gg/403'tür. Başka bir yerden indirdiyseniz dosyayı silin, \
                         virüs taraması yapın ve Discord şifrenizi değiştirin.",
                        "4Cord's only official sources are GitHub (onlyfourhundredthree/FourCord) \
                         and discord.gg/403. If you downloaded it anywhere else, delete the file, \
                         run a virus scan and change your Discord password.",
                     ))
                     .size(15.0)
                     .color(egui::Color32::from_rgb(235, 219, 178)),
                  );
               });
            ui.add_space(14.0);

            egui::Frame::none().show(ui, |ui| {
               ui.set_width(ui.available_width());
               ui.horizontal(|ui| {
                  ui.label(
                     egui::RichText::new(tr("Bir Discord Kurulumu Seç", "Select a Discord Install"))
                        .size(24.0)
                        .family(bold())
                        .color(egui::Color32::from_rgb(235, 235, 235)),
                  );
                  ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                     if ui
                        .add_enabled(
                           !busy,
                           egui::Button::new(
                              egui::RichText::new(tr("Yenile", "Refresh"))
                                 .size(15.0)
                                 .color(egui::Color32::from_rgb(220, 220, 220)),
                           )
                           .fill(BG)
                           .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(150, 150, 150)))
                           .rounding(8.0)
                           .min_size(egui::vec2(100.0, 32.0)),
                        )
                        .clicked()
                     {
                        self.refresh();
                     }
                  });
               });
               ui.add_space(6.0);
               ui.separator();
               ui.add_space(6.0);
               if self.installs.is_empty() {
                  ui.label(
                     egui::RichText::new(tr(
                        "Discord kurulumu bulunamadı. Discord'u kurup Ayarlar > Phoenix'ten erken \
                         erişimi açın, sonra Yenile'ye basın.",
                        "No Discord install was found. Install Discord, turn on early access under \
                         Settings > Phoenix, then press Refresh.",
                     ))
                     .size(16.0)
                     .color(GREY),
                  );
               }
               egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                  for (index, install) in self.installs.iter().enumerate() {
                     ui.horizontal(|ui| {
                        ui.radio_value(
                           &mut self.selected,
                           index,
                           egui::RichText::new(&install.title)
                              .size(17.0)
                              .family(bold())
                              .color(egui::Color32::from_rgb(235, 235, 235)),
                        );
                        ui.label(egui::RichText::new(&install.path).size(15.0).color(GREY));
                     });
                     ui.add_space(6.0);
                  }
               });
            });
            ui.add_space(16.0);

            let gap = ui.spacing().item_spacing.x;
            let width = (ui.available_width() - gap * 3.0) / 4.0;
            // Only an install with a Phoenix build can have FourCord.
            let has_selection = self.installs.get(self.selected).is_some_and(|install| install.phoenix);
            ui.horizontal(|ui| {
               if action_button(ui, tr("Kur", "Install"), OLIVE, width, has_selection && !busy)
                  && let Some(install) = self.installs.get(self.selected)
               {
                  let (local, home, wanted) = (self.local.clone(), self.home.clone(), self.wanted);
                  let app = install.app.clone();
                  self.run_action(tr("Kuruluyor...", "Installing..."), move || {
                     install_selected(&local, &home, &app, wanted, false)
                  });
               }
               if action_button(ui, tr("Yeniden Kur / Onar", "Reinstall / Repair"), AQUA, width, has_selection && !busy)
                  && let Some(install) = self.installs.get(self.selected)
               {
                  let (local, home, wanted) = (self.local.clone(), self.home.clone(), self.wanted);
                  let app = install.app.clone();
                  self.run_action(tr("Onarılıyor...", "Repairing..."), move || {
                     install_selected(&local, &home, &app, wanted, true)
                  });
               }
               if action_button(ui, tr("Kaldır", "Uninstall"), CORAL, width, has_selection && !busy)
                  && let Some(install) = self.installs.get(self.selected)
               {
                  let (local, home, app) =
                     (self.local.clone(), self.home.clone(), install.app.clone());
                  self.run_action(tr("Kaldırılıyor...", "Uninstalling..."), move || {
                     uninstall(&local, &home, Some(app.as_path()));
                     Ok(if english() {
                        format!("4Cord was removed from {}.", app.display())
                     } else {
                        format!("4Cord, {} konumundan kaldırıldı.", app.display())
                     })
                  });
               }
               if action_button(ui, tr("Güncellemeleri Denetle", "Check for Updates"), GREEN, width, !busy) {
                  let (home, wanted) = (self.home.clone(), self.wanted);
                  let app = self.installs.get(self.selected).map(|install| install.app.clone());
                  self.run_action(tr("Güncellemeler denetleniyor...", "Checking for updates..."), move || {
                     Ok(check_updates(&home, wanted, app.as_deref()))
                  });
               }
            });

            if self.installs.get(self.selected).is_some_and(|install| !install.phoenix) {
               ui.add_space(10.0);
               ui.label(egui::RichText::new(no_phoenix()).size(15.0).color(egui::Color32::from_rgb(250, 189, 47)));
            }
            let status = self.status.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if !status.is_empty() {
               ui.add_space(10.0);
               ui.label(egui::RichText::new(status).size(15.0).color(egui::Color32::from_rgb(235, 219, 178)));
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
               let links: [(&str, &str); 3] = [
                  ("discord.gg/403", MANAGER_SUPPORT),
                  (tr("Destek & SSS", "Support & FAQ"), MANAGER_SUPPORT),
                  ("GitHub", MANAGER_SITE),
               ];
               for (index, (label, url)) in links.into_iter().enumerate() {
                  if index > 0 {
                     ui.label(egui::RichText::new("|").size(15.0).color(GREY));
                  }
                  if ui
                     .link(egui::RichText::new(label).size(15.0).color(TEAL))
                     .clicked()
                  {
                     open_site(url);
                  }
               }
            });
         });
      }
   }

   /// `--stage-phoenix <kanal> <klasör>`: downloads and unpacks Discord's
   /// newest Phoenix build on a channel into a folder without installing it,
   /// and writes its executable's path to `staged.txt` there, for the
   /// `phoenix-watch` workflow to run sigscan on.
   fn stage_phoenix(channel: &str, dir: &Path) -> misstep::Result<()> {
      let package = crate::install::latest_package(&phoenix_manifest(), channel)?;
      if !crate::install::usable(&package) {
         misstep::bail!(
            "{}",
            tr(
               "Discord bu kanal için kullanılabilir bir Phoenix sürümü bildirmedi",
               "Discord didn't list a usable Phoenix build for this channel",
            )
         );
      }
      let staged = crate::install::stage(
         &package,
         &dir.join("stage"),
         &crate::install::Progress::default(),
      )?;
      let exe = crate::discord::phoenix(&staged)
         .context(tr(
            "Açılan pakette Phoenix yürütülebilir dosyası bulunamadı",
            "The unpacked package has no Phoenix executable",
         ))?;
      fs::write(dir.join("staged.txt"), exe.display().to_string()).with_context(|| {
         trf!("{} yazılamadı", "Couldn't write {}", dir.join("staged.txt").display())
      })?;
      Ok(())
   }

   /// The window icon: `assets/icon-256.png` as raw RGBA (the `.rgba` file
   /// beside it), so no image decoder is needed.
   fn window_icon() -> egui::IconData {
      egui::IconData {
         rgba:   include_bytes!("../../../assets/icon-256.rgba").to_vec(),
         width:  256,
         height: 256,
      }
   }

   /// `--manage`: opens the manager window to install, repair or remove a
   /// Discord Phoenix install, replacing the launcher's usual
   /// auto-detect-and-launch run.
   fn open_manager(local: &Path, home: &Path, wanted: Option<Channel>) -> misstep::Result<()> {
      let options = eframe::NativeOptions {
         viewport: egui::ViewportBuilder::default()
            .with_inner_size([860.0, 580.0])
            .with_min_inner_size([760.0, 540.0])
            .with_icon(window_icon()),
         ..Default::default()
      };
      let (local, home) = (local.to_path_buf(), home.to_path_buf());
      eframe::run_native(
         "4Cord Installer",
         options,
         Box::new(move |cc| {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
               "lato-bold".to_owned(),
               egui::FontData::from_static(include_bytes!("../../../assets/fonts/Lato-Bold.ttf")),
            );
            // The default fonts follow, for the glyphs Lato lacks.
            let mut faces = vec!["lato-bold".to_owned()];
            faces.extend(fonts.families[&egui::FontFamily::Proportional].clone());
            fonts.families.insert(bold(), faces);
            cc.egui_ctx.set_fonts(fonts);
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = BG;
            visuals.window_fill = BG;
            visuals.hyperlink_color = TEAL;
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(ManagerApp::new(local, home, wanted)))
         }),
      )
      .map_err(|err| {
         misstep::report!(
            "{}",
            trf!(
               "4Cord yöneticisi penceresi açılamadı: {err}",
               "Couldn't open the 4Cord manager window: {err}"
            )
         )
      })
   }

   /// What the progress dialog's callback reads.
   struct Watch<'a> {
      progress: &'a crate::install::Progress,
      finished: &'a AtomicBool,
      /// Set when the callback closed the dialog because the work finished.
      closed:   AtomicBool,
   }

   /// Runs `work` on another thread under a task dialog with a progress bar
   /// and Cancel. `None` when the user canceled, which `work` sees in its
   /// `Progress`. Without the task dialog it waits for `work` unseen.
   fn progress<T: Send>(
      instruction: &str,
      work: impl FnOnce(&crate::install::Progress) -> misstep::Result<T> + Send,
   ) -> Option<misstep::Result<T>> {
      let state = crate::install::Progress::default();
      let finished = AtomicBool::new(false);
      thread::scope(|scope| {
         let worker = scope.spawn(|| {
            let result = work(&state);
            finished.store(true, Ordering::Release);
            result
         });
         let watch = Watch {
            progress: &state,
            finished: &finished,
            closed:   AtomicBool::new(false),
         };
         let canceled = show_progress(instruction, &watch) && !watch.closed.load(Ordering::Acquire);
         if canceled {
            state.cancel.store(true, Ordering::Relaxed);
         }
         let result = worker
            .join()
            .unwrap_or_else(|_| Err(misstep::report!("the install stopped unexpectedly")));
         (!canceled).then_some(result)
      })
   }

   /// Shows the progress dialog until the user cancels or `watch` finishes,
   /// false without the task dialog.
   fn show_progress(instruction: &str, watch: &Watch<'_>) -> bool {
      let Some(show) = task_dialog() else {
         return false;
      };
      let (title, instruction) = (wide("4Cord"), wide(instruction));
      // As wide as the lines that replace it, which keep its size.
      let content = wide(tr(
         "Discord sunucularından paket isteniyor...",
         "Requesting the package from Discord's servers...",
      ));
      let config = TaskConfig {
         // `TDF_ALLOW_DIALOG_CANCELLATION | TDF_SHOW_PROGRESS_BAR |
         // TDF_CALLBACK_TIMER`.
         flags: 0xA08,
         // `TDCBF_CANCEL_BUTTON`.
         common_buttons: 0x8,
         callback: Some(on_progress),
         callback_data: ptr::from_ref(watch) as isize,
         ..task_config(&title, &instruction, &content)
      };
      // SAFETY: the config's strings and `watch` outlive the call, which
      // returns once the dialog is closed, and the outputs left null are
      // optional.
      unsafe {
         show(
            &raw const config,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
         ) >= 0
      }
   }

   /// Keeps the progress dialog in step with its `Watch`, about five times a
   /// second, and closes it once the work finished.
   unsafe extern "system" fn on_progress(
      window: Handle,
      note: u32,
      _: usize,
      _: isize,
      data: isize,
   ) -> i32 {
      const TDN_CREATED: u32 = 0;
      const TDN_TIMER: u32 = 4;
      const TDM_CLICK_BUTTON: u32 = 0x400 + 102;
      const TDM_SET_PROGRESS_BAR_RANGE: u32 = 0x400 + 105;
      const TDM_SET_PROGRESS_BAR_POS: u32 = 0x400 + 106;
      const TDM_UPDATE_ELEMENT_TEXT: u32 = 0x400 + 114;
      const IDCANCEL: usize = 2;
      // SAFETY: `show_progress` passes a `Watch` that outlives the dialog.
      let watch = unsafe { &*(data as *const Watch<'_>) };
      match note {
         // SAFETY: the dialog's window, on its own thread. The range is
         // `MAKELPARAM(0, 1000)`.
         TDN_CREATED => unsafe {
            SendMessageW(window, TDM_SET_PROGRESS_BAR_RANGE, 0, 1000 << 16);
         },
         TDN_TIMER => {
            let progress = watch.progress;
            let text = progress
               .text
               .lock()
               .unwrap_or_else(std::sync::PoisonError::into_inner)
               .clone();
            let permille = progress.permille.load(Ordering::Relaxed) as usize;
            // SAFETY: the dialog's window, on its own thread, and a
            // NUL-terminated text that outlives the call.
            unsafe {
               SendMessageW(window, TDM_SET_PROGRESS_BAR_POS, permille, 0);
               if !text.is_empty() {
                  SendMessageW(
                     window,
                     TDM_UPDATE_ELEMENT_TEXT,
                     0,
                     wide(&text).as_ptr() as isize,
                  );
               }
            }
            if watch.finished.load(Ordering::Acquire) {
               watch.closed.store(true, Ordering::Release);
               // SAFETY: as above.
               unsafe { SendMessageW(window, TDM_CLICK_BUTTON, IDCANCEL, 0) };
            }
         },
         _ => {},
      }
      0
   }

   /// Whether a self-update started this launcher, and the channel
   /// `FOURCORD_CHANNEL` asks for. Both are removed, so Discord and the
   /// launcher an in-app restart starts don't inherit them: that restart
   /// follows a channel switched in FourCord's settings since.
   fn take_env() -> (bool, Option<String>) {
      let self_updated = env::var_os(SELF_UPDATED).is_some();
      let channel = env::var(CHANNEL_VAR).ok().filter(|name| !name.is_empty());
      // SAFETY: the launcher is single-threaded.
      unsafe {
         env::remove_var(SELF_UPDATED);
         env::remove_var(CHANNEL_VAR);
      }
      (self_updated, channel)
   }

   /// Whether this run, with `arg_count` arguments counting the program,
   /// is someone opening a FourCord.exe other than the one installed in
   /// `home`. Shortcuts, start-at-login entries, restarts and self-updates
   /// all run the installed one, or pass arguments.
   fn opened_as_installer(arg_count: usize, home: &Path) -> bool {
      arg_count <= 1
         && env::current_exe().is_ok_and(|me| !same_file(&me, &home.join("FourCord.exe")))
   }

   /// The channel `--channel`, or else `var`, asks for, if any.
   fn asked_channel(
      args: &mut std::iter::Peekable<impl Iterator<Item = OsString>>,
      var: Option<&str>,
   ) -> misstep::Result<Option<Channel>> {
      if let Some(channel) = channel_arg(args)? {
         return Ok(Some(channel));
      }
      var.map(named_channel).transpose()
   }

   fn named_channel(name: &str) -> misstep::Result<Channel> {
      Channel::parse(name).with_context(|| {
         trf!(
            "{name:?} adında bir 4Cord kanalı yok. stable kullanın.",
            "There is no 4Cord channel called {name:?}. Use stable."
         )
      })
   }

   /// `launcher.conf` in FourCord's home beside `app`'s data, which its
   /// settings write (`crates/runtime-desktop/src/config.rs`).
   fn conf_path(local: &Path, app: &Path) -> PathBuf {
      crate::discord::data_dir(local, app)
         .join("fourcord")
         .join("launcher.conf")
   }

   /// The channel to update from: the one asked for, saved first so
   /// FourCord's settings and later starts follow it, or the saved one.
   fn channel(local: &Path, app: &Path, asked: Option<Channel>) -> misstep::Result<Channel> {
      let path = conf_path(local, app);
      let conf = match fs::read_to_string(&path) {
         Ok(conf) => conf,
         Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
         // Saving would drop the file's other settings unseen.
         Err(err) if asked.is_some() => {
            misstep::bail!("4Cord couldn't read {}: {err}", path.display());
         },
         Err(_) => return Ok(Channel::default()),
      };
      let Some(asked) = asked else {
         return Ok(Channel::from_conf(&conf));
      };
      // Without a line it is stable, so going back needs no file.
      if Channel::from_conf(&conf) != asked {
         let fresh = path.with_extension("conf.launcher");
         fs::create_dir_all(path.parent().unwrap_or(local))
            .and_then(|()| fs::write(&fresh, with_channel(&conf, asked)))
            .and_then(|()| fs::rename(&fresh, &path))
            .with_context(|| format!("4Cord couldn't save its channel in {}.", path.display()))?;
      }
      Ok(asked)
   }

   /// `conf` with its `channel=` lines replaced by one for `channel`.
   fn with_channel(conf: &str, channel: Channel) -> String {
      let mut text = String::new();
      for line in conf.lines() {
         if line
            .split_once('=')
            .is_none_or(|(key, _)| key.trim() != "channel")
         {
            text.push_str(line);
            text.push('\n');
         }
      }
      text.push_str("channel=");
      text.push_str(channel.name());
      text.push('\n');
      text
   }

   #[expect(
      clippy::too_many_lines,
      reason = "the launcher's start, each flag in order"
   )]
   pub fn run() -> misstep::Result<()> {
      // A click on a shortcut or pin lets this launcher bring a window to the
      // front, but it has none: Discord's window belongs to the process it
      // starts, or to the running one a second Discord hands off to, and
      // neither would be allowed to come forward. A Discord in the tray then
      // showed behind, and the user had to click its taskbar button again.
      // So the launcher passes that right on before anything else.
      // SAFETY: plain Win32 call with no pointers; failing only means the
      // launcher had no such right to pass on.
      unsafe { AllowSetForegroundWindow(ASFW_ANY) };
      let local = env::var_os("LOCALAPPDATA")
         .filter(|dir| !dir.is_empty())
         .map(PathBuf::from)
         .context(tr(
            "Windows, AppData klasörünüzün yerini bildirmedi (LOCALAPPDATA tanımsız).",
            "Windows didn't say where your AppData folder is (LOCALAPPDATA is not set).",
         ))?;
      let home = local.join("FourCord");
      let (self_updated, channel_var) = take_env();
      // Opened by hand, like Vencord's installer: a downloaded FourCord.exe
      // with no arguments shows the install window. The installed launcher,
      // which every shortcut and start-at-login entry runs, starts Discord.
      if opened_as_installer(env::args_os().len(), &home) {
         return open_manager(&local, &home, channel_var.as_deref().map(named_channel).transpose()?);
      }
      let mut args = env::args_os().skip(1).peekable();
      // The Discord that asked for this restart, while it outlived the wait.
      let mut stuck = None;
      if let Some(pid) = wait_pid(&mut args)? {
         println!("waiting up to {} s for Discord (pid {pid}) to exit", RESTART_WAIT.as_secs());
         match wait_for_exit(pid, RESTART_WAIT) {
            Exit::Gone => println!("Discord (pid {pid}) exited"),
            Exit::Running => {
               println!("Discord (pid {pid}) still runs after {} s", RESTART_WAIT.as_secs());
               stuck = Some(pid);
            },
            Exit::Unopened(err) => println!("couldn't open Discord (pid {pid}) to wait for it: {err}"),
         }
      }
      let asked = asked_channel(&mut args, channel_var.as_deref())?;
      let asked_app = discord_arg(&mut args)?;
      if args.peek().is_some_and(|arg| arg == "--uninstall") {
         uninstall(&local, &home, asked_app.as_deref());
         return Ok(());
      }
      if args.peek().is_some_and(|arg| arg == "--install-discord") {
         return reinstall_discord(&local, &home, asked);
      }
      if args.peek().is_some_and(|arg| arg == "--manage") {
         return open_manager(&local, &home, asked);
      }
      if args.next_if(|arg| arg == "--stage-phoenix").is_some() {
         let channel = args.next().and_then(|arg| arg.into_string().ok());
         let dir = args.next().map(PathBuf::from);
         let (Some(channel), Some(dir)) = (channel, dir) else {
            misstep::bail!(
               "{}",
               tr("--stage-phoenix <kanal> <klasör> ister", "--stage-phoenix takes <channel> <folder>")
            );
         };
         return stage_phoenix(&channel, &dir);
      }
      let args: Vec<OsString> = args.collect();
      let sibling_dll = env::current_exe()
         .ok()
         .map(|exe| exe.with_file_name("FourCord.dll"))
         .filter(|path| path.is_file());
      let installing = !dev_run(&args)
         && sibling_dll.is_none()
         && !same_file(&env::current_exe()?, &home.join("FourCord.exe"));
      let mut args = args.into_iter().peekable();
      let Some(app) = discord_app(&local, &home, asked_app, installing, asked)? else {
         return Ok(());
      };
      let mut no_runtime = false;
      while args
         .next_if(|arg| arg == "--no-runtime" || arg == "--gate-only")
         .is_some()
      {
         no_runtime = true;
      }
      let exe = phoenix_exe(&app)?;
      let explicit = args.next_if(|arg| is_dll(arg));
      while args
         .next_if(|arg| arg == "--no-runtime" || arg == "--gate-only")
         .is_some()
      {
         no_runtime = true;
      }
      let explicit_or_sibling = explicit.as_ref().map(PathBuf::from).or(sibling_dll);
      let launcher = if explicit_or_sibling.is_some() {
         env::current_exe()?
      } else {
         home.join("FourCord.exe")
      };
      let dll = if let Some(path) = &explicit_or_sibling {
         path.clone()
      } else if let Some(dll) = install(&local, &home, &app, self_updated, asked, false)? {
         dll
      } else {
         return Ok(());
      };
      let dll = dll
         .canonicalize()
         .context(tr(
            "4Cord, FourCord.dll dosyasını bulamadı. İndirmek için 4Cord'u tekrar açın.",
            "4Cord couldn't find FourCord.dll. Open 4Cord again to download it.",
         ))?;
      args.next_if(|arg| arg == "--");
      let args: Vec<OsString> = args.collect();

      // A second Discord hands off to the running one and exits, so FourCord
      // would never run in the Discord the user sees.
      let mut open = running(&exe);
      if let Some(pid) = stuck {
         open = end_waited(open, pid);
      }
      if !open.is_empty() {
         let dll_name = dll.file_name().unwrap_or_default();
         let with_fourcord = open.iter().any(|&(_, pid)| has_module(pid, dll_name));
         let restart = if no_runtime {
            ask(tr(
               "Discord zaten çalışıyor.\n\n4Cord eklenti çalışma zamanı olmadan yeniden \
                başlatılsın mı? Mevcut sesli görüşme sonlanacaktır.",
               "Discord is already running.\n\nRestart it without 4Cord's plugin runtime? A \
                voice call in progress will end.",
            ))
         } else {
            !with_fourcord
               && ask(tr(
                  "Discord şu anda 4Cord olmadan çalışıyor.\n\n4Cord ile yeniden \
                   başlatılsın mı? Mevcut sesli görüşme sonlanacaktır.",
                  "Discord is running without 4Cord right now.\n\nRestart it with 4Cord? A voice \
                   call in progress will end.",
               ))
         };
         for &(process, _) in &open {
            if restart {
               // SAFETY: opened with TERMINATE by `running`.
               unsafe { TerminateProcess(process, 0) };
            }
         }
         for (process, _) in open {
            if restart {
               // SAFETY: opened with SYNCHRONIZE by `running`.
               unsafe { WaitForSingleObject(process, 5000) };
            }
            // SAFETY: opened by `running`, closed once.
            unsafe { CloseHandle(process) };
         }
         if !restart {
            // Brings the running Discord forward, or leaves it as the user chose.
            // The second Discord hands off to the running one, so the click
            // visibly does something even when the user kept it without 4Cord.
            let _ = Command::new(&exe).args(&args).current_dir(&app).spawn();
            return Ok(());
         }
      }

      if let Err(err) = crate::discord::apply(&home, &app) {
         alert(&format!("{err:#}"));
      }
      // An update may have renamed the executable.
      let exe = crate::discord::client(&app).unwrap_or(exe);
      set_restart_env(
         &launcher,
         explicit_or_sibling.as_ref().map(|_| dll.as_path()),
         no_runtime,
      );
      clear_boot_fallback(&local, &app);
      // An uninstall that couldn't remove `home` left its marker, which would
      // keep this Discord's startup and link watchers off.
      let _ = fs::remove_file(home.join(UNINSTALL_MARKER));
      launch(&exe, &app, &dll, &args).context(tr(
         "4Cord, Discord'u başlatamadı. Bir antivirüs engellediyse 4Cord'a izin verip \
          tekrar açın.",
         "4Cord couldn't start Discord. If an antivirus blocked it, allow 4Cord and open it \
          again.",
      ))
   }

   /// Clears Discord Phoenix's `boot-state` counter and launcher `handoff.toml`
   /// and restores `distribution = "phoenix"` in `launcher_settings.toml` so
   /// restarting Discord via FourCord never triggers Phoenix's automatic
   /// fallback to the Electron client.
   ///
   /// Once 4Cord's own starts have failed [`FALLBACK_STREAK`] times in a row
   /// ([`STREAK_FILE`] in its home, which the runtime counts), Phoenix's
   /// fallback is left alone: it is how a broken build gets the user back in.
   /// Safe mode, which the runtime turns on after fewer, gets its starts
   /// first.
   fn clear_boot_fallback(local: &Path, app: &Path) {
      let data = crate::discord::data_dir(local, app);
      if unclean_starts(&data.join("fourcord")) >= FALLBACK_STREAK {
         return;
      }
      let _ = fs::remove_file(data.join("boot-state"));
      if let Some(root) = crate::channel::root(app) {
         let _ = fs::remove_file(root.join("install-state").join("handoff.toml"));
         let file = root.join("launcher_settings.toml");
         let text = fs::read_to_string(&file).unwrap_or_default();
         let set = with_phoenix_distribution(&text);
         if set != text {
            let _ = fs::write(&file, set);
         }
      }
   }

   /// Unfinished 4Cord starts in a row after which Phoenix's own boot
   /// fallback is kept: two more than the runtime's safe mode needs
   /// (`safe_mode::LIMIT`), so safe mode starts twice before Discord falls
   /// back to its Electron client.
   const FALLBACK_STREAK: u32 = 4;

   /// In 4Cord's home: the unfinished-start streak the runtime keeps
   /// (`runtime-desktop`'s `safe_mode`).
   const STREAK_FILE: &str = "unclean-starts";

   /// The unfinished-start streak the runtime keeps in 4Cord's `home`;
   /// none recorded is 0.
   fn unclean_starts(home: &Path) -> u32 {
      fs::read_to_string(home.join(STREAK_FILE))
         .ok()
         .and_then(|text| text.trim().parse().ok())
         .unwrap_or(0)
   }

   /// Forgets the unfinished-start streak in the 4Cord home of `app`, so its
   /// next start loads plugins again. A home without one is left as it is.
   fn reset_unclean_starts(local: &Path, app: &Path) {
      let file = crate::discord::data_dir(local, app).join("fourcord").join(STREAK_FILE);
      if file.is_file()
         && let Err(err) = fs::write(&file, "0")
      {
         println!("couldn't reset {}: {err}", file.display());
      }
   }

   /// `launcher_settings.toml`'s `text` with its top-level `distribution` set
   /// to `"phoenix"`, every other line kept.
   fn with_phoenix_distribution(text: &str) -> String {
      const LINE: &str = "distribution = \"phoenix\"";
      let mut lines = Vec::new();
      let mut set = false;
      let mut top = true;
      for line in text.lines() {
         let trimmed = line.trim_start();
         if trimmed.starts_with('[') {
            if !set {
               lines.push(LINE);
               set = true;
            }
            top = false;
         }
         let is_key = trimmed
            .strip_prefix("distribution")
            .is_some_and(|rest| rest.trim_start().starts_with('='));
         if top && is_key {
            if !set {
               lines.push(LINE);
               set = true;
            }
            continue;
         }
         lines.push(line);
      }
      if !set {
         lines.push(LINE);
      }
      let mut out = lines.join("\n");
      out.push('\n');
      out
   }

   /// `--install-discord`: installs the build the user picks in place of the
   /// official installer's Discord, without starting it.
   fn reinstall_discord(local: &Path, home: &Path, asked: Option<Channel>) -> misstep::Result<()> {
      let app = default_app(local);
      if let Some(version) = install_discord(local, home, channel(local, &app, asked)?)? {
         alert(&trf!(
            "Discord {version}, {} konumuna kuruldu.",
            "Discord {version} was installed in {}.",
            app.display()
         ));
      }
      Ok(())
   }

   /// Installs the Discord Phoenix build the user picks into the official
   /// installer's folder, in place of any there, and saves it as the one to
   /// start. Discord's data beside it stays. The installed version, `None`
   /// when the user canceled.
   fn install_discord(
      local: &Path,
      home: &Path,
      channel: Channel,
   ) -> misstep::Result<Option<String>> {
      let app = default_app(local);
      let installed = crate::discord::phoenix(&app).and_then(|exe| crate::discord::version(&exe));
      let pins = site()
         .ok()
         .map(|root| format!("{}/discord.json", channel.base(&root)));
      let builds = crate::install::builds(pins.as_deref(), PLATFORM)?;
      let Some(first) = builds.first() else {
         misstep::bail!(
            "{}",
            tr(
               "Discord şu anda indirilebilir bir Discord Phoenix sürümü listelemiyor, bu yüzden \
                Discord kurulmadı. Biraz sonra tekrar deneyin.",
               "Discord lists no Discord Phoenix build to download right now, so Discord wasn't \
                installed. Try again a little later.",
            )
         );
      };
      let labels: Vec<String> = builds
         .iter()
         .map(|build| build_label(build, installed.as_deref()))
         .collect();
      let content = installed.as_ref().map_or_else(
         || {
            trf!(
               "Discord Phoenix kurulu değil. 4Cord seçtiğiniz sürümü Discord sunucularından \
                {} konumuna indirir.",
               "Discord Phoenix isn't installed. 4Cord downloads the build you choose from \
                Discord's servers into {}.",
               app.display()
            )
         },
         |version| {
            trf!(
               "Bu işlem {} konumundaki Discord {version} sürümünün yerini alır. Oturumunuz ve \
                ayarlarınız korunur.",
               "This replaces Discord {version} in {}. Your login and settings are kept.",
               app.display()
            )
         },
      );
      let question = tr("4Cord hangi Discord sürümünü kursun?", "Which Discord build should 4Cord install?");
      let picked = match command_links(question, &content, &labels) {
         Choice::Picked(index) => index,
         Choice::Declined => return Ok(None),
         Choice::NoDialog => {
            let version = &first.package.version;
            if !ask(&trf!(
               "Discord {version}, {} konumuna kurulsun mu?",
               "Install Discord {version} in {}?",
               app.display()
            )) {
               return Ok(None);
            }
            0
         },
      };
      let package = &builds[picked].package;
      let version = &package.version;
      let work = app.with_file_name("app.fourcord-install");
      let installing = trf!("Discord {version} kuruluyor", "Installing Discord {version}");
      let staged = progress(&installing, |progress| crate::install::stage(package, &work, progress));
      let placed = match staged {
         None => Ok(false),
         Some(Err(err)) => {
            Err(err.context(trf!(
               "4Cord, Discord {version} sürümünü indiremedi.\n\nİnternet bağlantınızı kontrol \
                edip 4Cord'u tekrar açın.",
               "4Cord couldn't download Discord {version}.\n\nCheck your internet connection and \
                open 4Cord again."
            )))
         },
         Some(Ok(staged)) => {
            (|| -> misstep::Result<bool> {
               crate::install::replace(&staged, &app, &work.join("old")).with_context(|| {
                  trf!(
                     "4Cord, Discord {version} sürümünü {} konumuna kuramadı. Discord'u \
                      kapatıp tekrar deneyin.",
                     "4Cord couldn't install Discord {version} in {}. Close Discord and try \
                      again.",
                     app.display()
                  )
               })?;
               Ok(true)
            })()
         },
      };
      let _ = fs::remove_dir_all(&work);
      if !placed? {
         return Ok(None);
      }
      // What FourCord staged for the Discord this replaced.
      let _ = fs::remove_dir_all(home.join("discord"));
      save_app(home, &app);
      if installed.is_some()
         && let Err(err) = crate::discord::carry_login()
      {
         alert(&format!("{err:#}"));
      }
      Ok(Some(version.clone()))
   }

   /// A command link for `build`: its version, then why it is offered.
   fn build_label(build: &crate::install::Build, installed: Option<&str>) -> String {
      let version = &build.package.version;
      let (mut title, note) = match build.source {
         crate::install::Source::Pinned => {
            let size = build.package.size.map_or_else(String::new, |size| {
               trf!(", {} MB indirme", ", {} MB download", size >> 20)
            });
            (
               trf!("Discord {version} (önerilen)", "Discord {version} (recommended)"),
               trf!("4Cord'un test edildiği sürüm{size}", "The build 4Cord is tested with{size}"),
            )
         },
         crate::install::Source::Latest(channel) => {
            (
               format!("Discord {version}"),
               trf!(
                  "Discord {channel} kanalındaki en yeni sürüm",
                  "The newest build on Discord {channel}"
               ),
            )
         },
      };
      if installed == Some(version.as_str()) {
         title.push_str(tr(", kurulu", ", installed"));
      }
      format!("{title}\n{note}")
   }

   /// Phoenix's executable in `app`, or why there is none.
   fn phoenix_exe(app: &Path) -> misstep::Result<PathBuf> {
      if let Some(exe) = crate::discord::phoenix(app) {
         return Ok(exe);
      }
      if crate::discord::client(app).is_some() {
         misstep::bail!(
            "{}",
            trf!(
               "{} konumunda Electron tabanlı Discord var. 4Cord yalnızca Discord Phoenix \
                üzerinde çalışır.",
               "The Discord in {} is the Electron one. 4Cord only works on Discord Phoenix.",
               app.display()
            )
         );
      }
      misstep::bail!(
         "{}",
         trf!(
            "{} konumunda Discord Phoenix kurulu değil. Önce kurup 4Cord'u tekrar açın.",
            "Discord Phoenix isn't installed in {}. Install it first, then open 4Cord again.",
            app.display()
         )
      );
   }

   fn set_restart_env(launcher: &Path, explicit_dll: Option<&Path>, no_runtime: bool) {
      let mut restart_args = Vec::new();
      if no_runtime {
         restart_args.extend("--no-runtime ".encode_utf16());
      }
      if let Some(dll) = explicit_dll {
         append_quoted(&mut restart_args, dll.as_os_str());
         restart_args.push(u16::from(b' '));
      }
      restart_args.extend("--".encode_utf16());
      // SAFETY: the launcher is single-threaded. Discord and its restart helper
      // inherit these settings with the rest of the environment.
      unsafe {
         env::set_var("FOURCORD_RESTART_EXE", launcher);
         env::set_var("FOURCORD_RESTART_ARGS", OsString::from_wide(&restart_args));
         if no_runtime {
            env::set_var("FOURCORD_GATE_ONLY", "1");
         }
      }
   }

   fn launch(
      exe: &Path,
      app: &Path,
      dll: &Path,
      args: &[OsString],
   ) -> misstep::Result<()> {
      let mut command = Vec::new();
      append_quoted(&mut command, exe.as_os_str());
      for arg in args {
         command.push(u16::from(b' '));
         append_quoted(&mut command, arg);
      }
      command.push(0);

      // STARTUPINFOW is 104 bytes on x64 and only `cb` must be set.
      let mut startup = [0u64; 13];
      startup[0] = 104;
      let mut info = ProcessInformation {
         process:    ptr::null_mut(),
         thread:     ptr::null_mut(),
         process_id: 0,
         thread_id:  0,
      };
      // SAFETY: every pointer is valid for the call and the strings are
      // NUL-terminated.
      check(unsafe {
         CreateProcessW(
            wide(exe).as_ptr(),
            command.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            CREATE_SUSPENDED,
            ptr::null(),
            wide(app).as_ptr(),
            startup.as_ptr().cast(),
            &raw mut info,
         ) != 0
      })?;

      let queued = queue_load(&info, &wide(dll));
      if queued.is_err() {
         // SAFETY: `info.process` is the suspended child created above.
         unsafe { TerminateProcess(info.process, 1) };
      } else {
         // SAFETY: `info.thread` is the child's suspended main thread.
         unsafe { ResumeThread(info.thread) };
      }
      // SAFETY: both handles came from CreateProcessW and are closed once.
      unsafe {
         CloseHandle(info.thread);
         CloseHandle(info.process);
      }
      queued?;
      println!(
         "started Discord (pid {}) with {}",
         info.process_id,
         dll.display()
      );
      Ok(())
   }

   /// Copies `dll` into the child and queues `LoadLibraryW` on its main
   /// thread. kernel32 sits at the same address in every process of a boot.
   fn queue_load(info: &ProcessInformation, dll: &[u16]) -> io::Result<()> {
      let size = size_of_val(dll);
      // SAFETY: `info.process` is a live process handle with full access.
      let remote = unsafe {
         VirtualAllocEx(
            info.process,
            ptr::null(),
            size,
            MEM_COMMIT_RESERVE,
            PAGE_READWRITE,
         )
      };
      check(!remote.is_null())?;
      // SAFETY: `remote` holds `size` bytes and `dll` is `size` bytes long.
      check(unsafe {
         WriteProcessMemory(
            info.process,
            remote,
            dll.as_ptr().cast(),
            size,
            ptr::null_mut(),
         ) != 0
      })?;
      // SAFETY: kernel32 is always loaded and the names are NUL-terminated.
      let load = unsafe {
         GetProcAddress(
            GetModuleHandleW(wide("kernel32.dll").as_ptr()),
            c"LoadLibraryW".as_ptr().cast(),
         )
      };
      check(!load.is_null())?;
      // SAFETY: LoadLibraryW takes one pointer argument, as an APC does.
      check(unsafe { QueueUserAPC(load, info.thread, remote as usize) } != 0)
   }

   /// Copies this launcher into `home`, adds its shortcuts once, and brings
   /// the launcher and `phoenix.dll` up to the site's versions. A failed
   /// update keeps what is already there, so FourCord still starts offline.
   /// `None` when a newer launcher took over the start. A loader from another
   /// channel than the one `asked` or saved is replaced even with updates off,
   /// and a Discord build in `app` the newest loader no longer runs on gets
   /// the one the site keeps for it. One older than the channel's pin keeps
   /// a loader that downloads that pin until it is staged.
   #[expect(
      clippy::too_many_lines,
      reason = "the launcher's update steps, each in order"
   )]
   fn install(
      local: &Path,
      home: &Path,
      app: &Path,
      self_updated: bool,
      asked: Option<Channel>,
      repair: bool,
   ) -> misstep::Result<Option<PathBuf>> {
      let channel = channel(local, app, asked)?;
      fs::create_dir_all(home)?;
      let launcher = home.join("FourCord.exe");
      // What the last self-update moved aside, once that launcher exited.
      let _ = fs::remove_file(home.join("FourCord.exe.old"));
      let me = env::current_exe()?;
      let copied = !same_file(&me, &launcher);
      if copied {
         // A launcher that still runs (Discord's restart helper) can't be
         // overwritten but can be renamed, so the copy goes through `replace`.
         fs::copy(&me, &launcher)
            .or_else(|_| -> io::Result<u64> {
               let fresh = launcher.with_file_name(format!("FourCord.exe.{}.new", std::process::id()));
               fs::copy(&me, &fresh)?;
               replace(&launcher, &fresh).inspect_err(|_| {
                  let _ = fs::remove_file(&fresh);
               })?;
               Ok(0)
            })
            .with_context(|| {
            trf!(
               "4Cord kendini {} konumuna kuramadı.",
               "4Cord couldn't install itself in {}.",
               home.display()
            )
         })?;
         // Missing shortcuts never stop Discord from starting, and a shortcut
         // the user deleted stays deleted until they run the installer again.
         let _ = crate::shortcuts::sync(app, &launcher, false, &[]);
      }
      // Discord's own shortcuts start it at the access gate while this fails.
      // Routed shortcuts start the saved install, so only its are routed.
      // Its start-at-login entry too, so login starts Discord with FourCord.
      if saved_app(home).as_deref() == Some(app) {
         // The launcher starts one install, so another channel's routed
         // shortcuts and login entries go back to their own Discord rather
         // than starting this one.
         let installs = crate::discord::installs(local);
         let _ = crate::shortcuts::release_others(app, &launcher, &installs);
         crate::startup::release_others(app, &launcher, &installs);
         let _ = crate::shortcuts::route(app, &launcher);
         crate::startup::route(app, &launcher);
      }
      let dll = home.join("FourCord.dll");
      let auto = auto_update(local, app);
      let installed = fs::read_to_string(home.join("version.txt")).unwrap_or_default();
      let switching = switching(
         fs::read_to_string(home.join(INSTALLED_CHANNEL)).ok().as_deref(),
         installed.trim(),
         channel,
      );
      // A missing DLL is always downloaded, whatever the setting says.
      if keeps_dll(dll.is_file(), auto, switching, repair) {
         return Ok(Some(dll));
      }
      let updated = site().and_then(|root| {
         let site = channel.base(&root);
         let (mirrored, manifest) = manifest_text(&site)?;
         // A mirror only carries the manifest: its copy can lag the site's,
         // and the files it lists come from the site, which didn't answer.
         // With a loader to run, keep it and try the site again next start.
         if mirrored && dll.is_file() {
            return Ok(true);
         }
         // A failed self-update never stops Discord from starting with this
         // launcher.
         if auto
            && !self_updated
            && let Some(expected) = listed_crc(&manifest, LAUNCHER_ASSET)
            && self_update(&site, home, &launcher, expected).unwrap_or(false)
         {
            return Ok(false);
         }
         let build = crate::discord::effective(home, app);
         let mapped = build
            .as_deref()
            .and_then(|build| crate::loaders::mapped(&manifest, build, PLATFORM));
         let source = if let Some(old) = mapped {
            // Both channels' site keeps it at its root.
            Source {
               url:     format!("{root}/loaders/{}/{LOADER_ASSET}", old.release),
               version: old.version,
               crc:     old.crc,
               manifest: None,
            }
         } else {
            let version = loader_version(&manifest)
               .context(tr("version.json'da yükleyici yok", "version.json lists no loader"))?;
            // A channel install is never staged into, so holding for its pin
            // would keep the old loader until Discord's own updater catches up.
            if !switching
               && installed.trim() != version
               && crate::channel::root(app).is_none()
               && fetches_discord(&dll)
               && let Some(pin) = waiting_for(&site, build.as_deref())
            {
               println!("keeping {} until Discord {pin} is staged", installed.trim());
               return Ok(true);
            }
            Source {
               url: format!("{site}/plugins/{LOADER_ASSET}"),
               manifest: Some(format!("{site}/version.json")),
               version,
               crc: listed_crc(&manifest, LOADER_ASSET)
                  .context(tr(
                     "version.json yükleyici için CRC-32 listelemiyor",
                     "version.json lists no CRC-32 for the loader",
                  ))?,
            }
         };
         update(&source, home, &dll)?;
         // Also when `update` found this version already in place: the next
         // start then knows the loader is this channel's and stops switching.
         let _ = fs::write(home.join(INSTALLED_CHANNEL), channel.name());
         Ok(true)
      });
      match updated {
         Ok(false) => Ok(None),
         Err(err) if !dll.is_file() => {
            Err(err.context(tr(
               "4Cord dosyalarını indiremediği için Discord başlatılmadı.\n\nİnternet \
                bağlantınızı kontrol edip 4Cord'u tekrar açın. Bir Wi-Fi oturum açma sayfası \
                veya antivirüs indirmeyi engellemiş olabilir.",
               "Discord wasn't started because 4Cord couldn't download its files.\n\nCheck your \
                internet connection and open 4Cord again. A Wi-Fi sign-in page or an antivirus \
                may have blocked the download.",
            )))
         },
         _ => Ok(Some(dll)),
      }
   }

   /// Whether a start leaves the loader it has: it exists, updates are off, the
   /// channel didn't change, and this isn't a repair, which always fetches it
   /// again.
   const fn keeps_dll(exists: bool, auto: bool, switching: bool, repair: bool) -> bool {
      exists && !auto && !switching && !repair
   }

   /// Beside `version.txt`: the channel the installed loader was fetched
   /// from. `launcher.conf` names the channel the user wants; the two differ
   /// only after the user switched, and the loader's version can't tell, since
   /// every channel may serve the same build.
   const INSTALLED_CHANNEL: &str = "channel.txt";

   /// Whether this start switches to `channel`: the loader in place came from
   /// another one. `recorded` is [`INSTALLED_CHANNEL`]'s text; installs from
   /// before it existed fall back to the `-pre.` mark in `installed`, the
   /// loader's version, which keeps a stable install as it was.
   fn switching(recorded: Option<&str>, installed: &str, channel: Channel) -> bool {
      recorded
         .and_then(Channel::parse)
         .unwrap_or_else(|| Channel::of_version(installed))
         != channel
   }

   /// The Discord build `site`'s newest loader is released with, when
   /// `build`, the one this start runs, is older. FourCord downloads that build
   /// in the background (`runtime-desktop/src/discord_update.rs`), and the
   /// start that installs it brings the loader too, so a new loader never runs
   /// on the Discord its release replaced. `None` offline or without a pin,
   /// which takes the newest loader as before.
   fn waiting_for(site: &str, build: Option<&str>) -> Option<String> {
      let build = build?;
      let pins =
         crate::http::text(&format!("{site}/discord.json"), crate::mirror::PER_HOST).ok()?;
      let pin = crate::loaders::pinned(&pins, PLATFORM)?;
      crate::loaders::older(build, pin).then(|| pin.to_owned())
   }

   /// Whether `dll` is a loader that downloads the pinned Discord by itself
   /// (`runtime-desktop/src/discord_update.rs`), and so may be kept until it
   /// has. An older one asks only once, so keeping it after that answer would
   /// never update FourCord again.
   fn fetches_discord(dll: &Path) -> bool {
      const MARK: &[u8] = b"fourcord-fetches-discord;";
      fs::read(dll).is_ok_and(|bytes| bytes.windows(MARK.len()).any(|window| window == MARK))
   }

   /// Replaces `launcher` with the site's when its CRC-32 is not `expected`,
   /// and starts the new one with this one's arguments. True once it runs.
   /// Discord waits on this, so a failure is remembered in `home`
   /// ([`LAUNCHER_FAILED`]) and the same launcher isn't tried again for
   /// [`LAUNCHER_RETRY`].
   fn self_update(site: &str, home: &Path, launcher: &Path, expected: u32) -> misstep::Result<bool> {
      if crc32fast::hash(&fs::read(launcher)?) == expected {
         let _ = fs::remove_file(home.join(LAUNCHER_FAILED));
         return Ok(false);
      }
      let failed = home.join(LAUNCHER_FAILED);
      let now = unix_now();
      if fs::read_to_string(&failed).is_ok_and(|record| backs_off(&record, expected, now)) {
         return Ok(false);
      }
      let fresh = launcher.with_file_name(format!("FourCord.exe.{}.new", std::process::id()));
      // From the same `dist` path whose `version.json` listed `expected`: the
      // latest GitHub release is published separately and can lag or lead it.
      let url = format!("{site}/plugins/{LAUNCHER_ASSET}");
      let fetch = |url: &str| -> misstep::Result<bool> {
         crate::http::download(url, &fresh, LAUNCHER_TIMEOUT)?;
         Ok(is_launcher(&fs::read(&fresh)?, expected))
      };
      // Right after a release the CDN can still hand out the old launcher for
      // up to five minutes; one request past its cache settles it.
      let installed = fetch(&url)
         .and_then(|ok| if ok { Ok(true) } else { fetch(&fresh_url(&url)) })
         .and_then(|ok| {
            if !ok {
               misstep::bail!(
                  "{}",
                  tr(
                     "indirilen FourCord.exe, version.json'un listelediğiyle eşleşmiyor",
                     "the downloaded FourCord.exe doesn't match the one version.json lists",
                  )
               );
            }
            Ok(replace(launcher, &fresh)?)
         });
      if installed.is_err() {
         let _ = fs::remove_file(&fresh);
         let _ = fs::write(&failed, format!("{expected} {now}\n"));
      }
      installed?;
      let _ = fs::remove_file(&failed);
      Command::new(launcher)
         .args(env::args_os().skip(1))
         .env(SELF_UPDATED, "1")
         .spawn()?;
      Ok(true)
   }

   /// In `home`: `<crc> <unix seconds>` of the last launcher that failed to
   /// download or verify.
   const LAUNCHER_FAILED: &str = "launcher-update.failed";
   /// How long a failed launcher isn't tried again. Another CRC-32 (the next
   /// release) is tried at once.
   const LAUNCHER_RETRY: Duration = Duration::from_hours(6);
   /// Per request; the loader, which Discord needs, gets the full minute.
   const LAUNCHER_TIMEOUT: Duration = Duration::from_secs(30);

   fn unix_now() -> u64 {
      std::time::SystemTime::now()
         .duration_since(std::time::UNIX_EPOCH)
         .map_or(0, |time| time.as_secs())
   }

   /// Whether [`LAUNCHER_FAILED`]'s `record` says launcher `expected` failed
   /// less than [`LAUNCHER_RETRY`] before `now`. A clock set back counts as
   /// expired, so it never blocks updates for good.
   fn backs_off(record: &str, expected: u32, now: u64) -> bool {
      let mut fields = record.split_whitespace();
      let (Some(crc), Some(at)) = (fields.next(), fields.next()) else {
         return false;
      };
      crc.parse() == Ok(expected)
         && at
            .parse::<u64>()
            .is_ok_and(|at| at <= now && now - at < LAUNCHER_RETRY.as_secs())
   }

   /// Whether `bytes` are a PE image with CRC-32 `expected`.
   fn is_launcher(bytes: &[u8], expected: u32) -> bool {
      bytes.starts_with(b"MZ") && crc32fast::hash(bytes) == expected
   }

   /// The CRC-32 `version.json` lists for `file`, in `launcher_crcs` or
   /// `loader_crcs`.
   fn listed_crc(manifest: &str, file: &str) -> Option<u32> {
      let key = format!("\"{file}\"");
      let rest = manifest[manifest.find(&key)? + key.len()..]
         .trim_start()
         .strip_prefix(':')?
         .trim_start();
      let end = rest
         .find(|c: char| !c.is_ascii_digit())
         .unwrap_or(rest.len());
      rest[..end].parse().ok()
   }

   /// Puts `fresh` in place of `dest`. Windows lets a running launcher or a
   /// mapped DLL be renamed but not overwritten, so `dest` moves aside to
   /// `.old`, and back when `fresh` can't take its place.
   fn replace(dest: &Path, fresh: &Path) -> io::Result<()> {
      let mut old = dest.as_os_str().to_owned();
      old.push(".old");
      let old = PathBuf::from(old);
      let _ = fs::remove_file(&old);
      let moved = dest.is_file();
      if moved {
         fs::rename(dest, &old)?;
      }
      if let Err(err) = fs::rename(fresh, dest) {
         if moved {
            let _ = fs::rename(&old, dest);
         }
         return Err(err);
      }
      // Fails while the old copy still runs; the next start removes it.
      let _ = fs::remove_file(&old);
      Ok(())
   }

   /// Whether `launcher.conf`, which FourCord's settings write into its home
   /// (`crates/runtime-desktop/src/config.rs`), leaves updates on.
   fn auto_update(local: &Path, app: &Path) -> bool {
      fs::read_to_string(conf_path(local, app)).map_or(true, |text| auto_update_in(&text))
   }

   fn auto_update_in(conf: &str) -> bool {
      !conf.lines().any(|line| {
         line
            .split_once('=')
            .is_some_and(|(key, value)| key.trim() == "auto_update" && value.trim() == "false")
      })
   }

   fn same_file(a: &Path, b: &Path) -> bool {
      a.canonicalize()
         .ok()
         .zip(b.canonicalize().ok())
         .is_some_and(|(a, b)| a == b)
   }

   /// The loader this start wants: the site's newest, or the one it keeps for
   /// a Discord build the newest no longer runs on.
   struct Source<'a> {
      url:      String,
      version:  &'a str,
      crc:      u32,
      /// The `version.json` that listed it, when it is the newest loader.
      manifest: Option<String>,
   }

   /// `url` with a query no cache has seen, so GitHub's CDN, which keeps each
   /// file for five minutes on its own, answers with what the branch holds.
   fn fresh_url(url: &str) -> String {
      let stamp = std::time::SystemTime::now()
         .duration_since(std::time::UNIX_EPOCH)
         .map_or(0, |time| time.as_millis());
      let joint = if url.contains('?') { '&' } else { '?' };
      format!("{url}{joint}fourcord={stamp}")
   }

   /// Downloads `phoenix.dll` when the wanted loader's version differs from
   /// the one recorded beside it. A running Discord keeps the old DLL mapped,
   /// which Windows lets us rename but not overwrite.
   fn update(source: &Source<'_>, home: &Path, dll: &Path) -> misstep::Result<()> {
      let version = source.version;
      let stamp = home.join("version.txt");
      if dll.is_file() && fs::read_to_string(&stamp).is_ok_and(|have| have.trim() == version) {
         return Ok(());
      }
      let expected = source.crc;
      // Per process, so a second launch mid-download writes its own file.
      let fresh = home.join(format!("FourCord.dll.{}.new", std::process::id()));
      // Discord waits on this download. With a DLL to fall back on, a slow one
      // gives up sooner; a first install has nothing else, so it keeps trying.
      let attempts = if dll.is_file() { 1 } else { 3 };
      let url = &source.url;
      let mut downloaded = crate::http::download(url, &fresh, Duration::from_secs(60));
      for _ in 1..attempts {
         if downloaded.is_ok() {
            break;
         }
         thread::sleep(Duration::from_secs(2));
         downloaded = crate::http::download(url, &fresh, Duration::from_secs(60));
      }
      if let Err(err) = downloaded {
         let _ = fs::remove_file(&fresh);
         return Err(err);
      }
      // A captive portal, a wrong deploy or a cut-off transfer still writes
      // its body here, and Discord then can't load it and shows the access
      // gate with no error.
      // Right after a release the CDN can still hand out the old manifest with
      // the new loader, or the other way round, for up to five minutes. Both
      // come again past its cache before this counts as a broken download.
      let mut version = version.to_owned();
      let mut verified = fs::read(&fresh).is_ok_and(|bytes| is_loader(&bytes, expected));
      for attempt in 0..3 {
         if verified {
            break;
         }
         if attempt > 0 {
            thread::sleep(Duration::from_secs(3));
         }
         if crate::http::download(&fresh_url(url), &fresh, Duration::from_secs(60)).is_err() {
            continue;
         }
         let Ok(bytes) = fs::read(&fresh) else { continue };
         verified = is_loader(&bytes, expected);
         // The loader is newer than the manifest this start read.
         if !verified
            && let Some(manifest) = source.manifest.as_deref()
            && let Ok(text) = crate::http::text(&fresh_url(manifest), Duration::from_secs(20))
            && let Some(crc) = listed_crc(&text, LOADER_ASSET)
            && let Some(listed) = loader_version(&text)
            && is_loader(&bytes, crc)
         {
            version = listed.to_owned();
            verified = true;
         }
      }
      if !verified {
         let _ = fs::remove_file(&fresh);
         misstep::bail!(
            "{}",
            tr(
               "indirilen FourCord.dll, version.json'un listelediğiyle eşleşmiyor",
               "the downloaded FourCord.dll doesn't match the one version.json lists",
            )
         );
      }
      if let Err(install) = replace(dll, &fresh) {
         // A failed swap must not leave FourCord without a DLL: the one moved
         // aside went back into place, and this launch carries on with it.
         let _ = fs::remove_file(&fresh);
         if dll.is_file() {
            return Ok(());
         }
         misstep::bail!(
            "{}",
            trf!(
               "FourCord.dll kurulumu başarısız: {install}",
               "Installing FourCord.dll failed: {install}"
            )
         );
      }
      fs::write(stamp, &version)?;
      Ok(())
   }

   /// Whether `bytes` are a PE image with CRC-32 `expected`, carrying the
   /// version marker every loader is built with (`crates/runtime/src/update.rs`).
   fn is_loader(bytes: &[u8], expected: u32) -> bool {
      is_launcher(bytes, expected)
         && bytes
            .windows(16)
            .any(|window| window == b"phoenix-version:")
   }

   /// `"loader": "<version>"` from `version.json`.
   fn loader_version(manifest: &str) -> Option<&str> {
      let rest = &manifest[manifest.find("\"loader\"")? + 8..];
      let rest = &rest[rest.find('"')? + 1..];
      rest.get(..rest.find('"')?)
   }

   /// Deletes `home`, also while Discord runs with `FourCord.dll` loaded.
   /// Windows won't delete a file a process has mapped but lets it be moved, and
   /// `remove_dir_all` stops at the first such file and leaves the rest. So every
   /// file that can go is deleted, the ones that can't are moved into `spill`
   /// (Windows cleans temp), and `home` itself then goes.
   fn remove_home(home: &Path, spill: &Path) -> io::Result<()> {
      fn sweep(dir: &Path, stuck: &mut Vec<PathBuf>) -> io::Result<()> {
         for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if fs::symlink_metadata(&path)?.is_dir() {
               sweep(&path, stuck)?;
            } else if fs::remove_file(&path).is_err() {
               stuck.push(path);
            }
         }
         Ok(())
      }
      // Whatever an earlier uninstall moved here that nothing holds any more.
      let _ = fs::remove_dir_all(spill);
      if fs::remove_dir_all(home).is_ok() {
         return Ok(());
      }
      let mut stuck = Vec::new();
      sweep(home, &mut stuck)?;
      if !stuck.is_empty() {
         fs::create_dir_all(spill)?;
         for (index, path) in stuck.iter().enumerate() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            fs::rename(path, spill.join(format!("{}-{index}-{name}", std::process::id())))?;
         }
      }
      fs::remove_dir_all(home)
   }

   /// Left in `home` while uninstalling; `ui-desktop`'s registry watchers stop
   /// when they see it (`windows.rs`, same name).
   const UNINSTALL_MARKER: &str = "uninstalling";

   /// Asks to close every Discord in `installs` that has 4Cord loaded, and
   /// closes the ones the user agrees to: `false` when one is running and the
   /// user would rather keep it, which cancels the uninstall.
   fn close_fourcord_discords(installs: &[PathBuf]) -> bool {
      let dll = OsStr::new("FourCord.dll");
      let mut injected = Vec::new();
      for app in installs {
         let Some(exe) = crate::discord::client(app) else {
            continue;
         };
         let open = running(&exe);
         if open.iter().any(|&(_, pid)| has_module(pid, dll)) {
            injected.extend(open);
         } else {
            for (process, _) in open {
               // SAFETY: opened by `running`, closed once.
               unsafe { CloseHandle(process) };
            }
         }
      }
      if injected.is_empty() {
         return true;
      }
      let close = ask(tr(
         "Discord şu anda 4Cord ile çalışıyor ve kaldırmadan önce kapatılması gerekiyor.\n\n\
          Discord kapatılıp 4Cord kaldırılsın mı? Mevcut sesli görüşme sonlanacaktır.",
         "Discord is running with 4Cord right now and has to be closed before uninstalling.\n\n\
          Close Discord and remove 4Cord? A voice call in progress will end.",
      ));
      for &(process, _) in &injected {
         if close {
            // SAFETY: opened with TERMINATE by `running`.
            unsafe { TerminateProcess(process, 0) };
         }
      }
      for (process, _) in injected {
         if close {
            // SAFETY: opened with SYNCHRONIZE by `running`.
            unsafe { WaitForSingleObject(process, 5000) };
         }
         // SAFETY: opened by `running`, closed once.
         unsafe { CloseHandle(process) };
      }
      close
   }

   /// Removes the shortcuts and `home`. Files a running Discord or launcher
   /// still holds stay until they exit, and the user is told so. Discord's
   /// shortcuts go back to the install `asked` names, else the saved one,
   /// else the official installer's.
   fn uninstall(local: &Path, home: &Path, asked: Option<&Path>) {
      /// `HKEY_CURRENT_USER`, a sign-extended predefined handle.
      const HKEY_CURRENT_USER: isize = 0x8000_0001_u32.cast_signed() as isize;
      let app = asked
         .and_then(crate::discord::app_in)
         .or_else(|| saved_app(home))
         .unwrap_or_else(|| default_app(local));
      // Every routed shortcut goes back to its own channel, not all to `app`.
      let installs = crate::discord::installs(local);
      if !close_fourcord_discords(&installs) {
         return;
      }
      // Before anything is given back: the startup and link watchers in a
      // Discord that still runs FourCord stop at this, instead of taking the
      // restored entries over again.
      let _ = fs::write(home.join(UNINSTALL_MARKER), b"");
      let launcher = home.join("FourCord.exe");
      let _ = crate::shortcuts::sync(&app, &launcher, true, &installs);
      crate::startup::restore(&app, &launcher, &installs);
      crate::startup::restore_links(&app, &launcher);
      // SAFETY: both strings are NUL-terminated and outlive the call. A
      // value that isn't there is not an error worth reporting.
      unsafe {
         RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            wide(r"Software\Microsoft\Windows\CurrentVersion\Run").as_ptr(),
            wide("FourCord").as_ptr(),
         );
      }
      match remove_home(home, &env::temp_dir().join("FourCord-removed")) {
         Err(err) if err.kind() != io::ErrorKind::NotFound => {
            let home = home.display();
            alert(&trf!(
               "Kısayollar kaldırıldı, ancak {home} silinemedi ({err}). Discord'u kapatıp elle silin.",
               "The shortcuts were removed, but {home} couldn't be deleted ({err}). Close Discord and delete it by hand."
            ));
         },
         _ => alert(tr(
            "4Cord kaldırıldı. Discord'un kendisi değiştirilmedi.",
            "4Cord was removed. Discord itself wasn't changed.",
         )),
      }
   }

   #[cfg(test)]
   mod tests {
      #[test]
      fn quotes_windows_arguments_for_restart() {
         for (arg, quoted) in [
            ("", r#""""#),
            ("two words", r#""two words""#),
            (r"C:\a b\", r#""C:\a b\\""#),
            (r#"a\"b"#, r#""a\\\"b""#),
         ] {
            let mut command = Vec::new();
            super::append_quoted(&mut command, arg.as_ref());
            assert_eq!(String::from_utf16(&command).unwrap(), quoted);
         }
      }

      #[test]
      fn sets_only_the_distribution_key() {
         let set = super::with_phoenix_distribution;
         assert_eq!(set(""), "distribution = \"phoenix\"\n");
         assert_eq!(
            set("a = 1\ndistribution = \"electron\"\nb = 2"),
            "a = 1\ndistribution = \"phoenix\"\nb = 2\n"
         );
         assert_eq!(
            set("a = 1\n[t]\ndistribution = \"x\""),
            "a = 1\ndistribution = \"phoenix\"\n[t]\ndistribution = \"x\"\n"
         );
         let already = "distribution = \"phoenix\"\nkeep = true\n";
         assert_eq!(set(already), already);
      }

      #[test]
      fn reads_the_unclean_start_streak() {
         let home = std::env::temp_dir().join(format!("fourcord-streak-{}", std::process::id()));
         let _ = std::fs::remove_dir_all(&home);
         assert_eq!(super::unclean_starts(&home), 0);
         std::fs::create_dir_all(&home).unwrap();
         // Safe mode's starts (a streak of 2 and 3) still clear Phoenix's fallback.
         std::fs::write(home.join("unclean-starts"), "3\n").unwrap();
         assert!(super::unclean_starts(&home) < super::FALLBACK_STREAK);
         std::fs::write(home.join("unclean-starts"), "4\n").unwrap();
         assert!(super::unclean_starts(&home) >= super::FALLBACK_STREAK);
         std::fs::write(home.join("unclean-starts"), "junk").unwrap();
         assert_eq!(super::unclean_starts(&home), 0);
         std::fs::remove_dir_all(home).unwrap();
      }

      #[test]
      fn a_repair_forgets_the_unclean_start_streak() {
         let local = std::env::temp_dir().join(format!("fourcord-repair-{}", std::process::id()));
         let _ = std::fs::remove_dir_all(&local);
         // Not a channel install, so its home is the official installer's.
         let app = local.join("app");
         let home = local.join("DiscordPhoenix").join("fourcord");
         super::reset_unclean_starts(&local, &app);
         assert!(!home.join("unclean-starts").exists());
         std::fs::create_dir_all(&home).unwrap();
         std::fs::write(home.join("unclean-starts"), "3").unwrap();
         super::reset_unclean_starts(&local, &app);
         assert_eq!(super::unclean_starts(&home), 0);
         std::fs::remove_dir_all(local).unwrap();
      }

      #[test]
      fn a_downloaded_launcher_opens_the_installer() {
         let elsewhere = std::env::temp_dir().join("fourcord-no-home");
         assert!(super::opened_as_installer(1, &elsewhere));
         // Arguments mean a shortcut, a restart or a dev run.
         assert!(!super::opened_as_installer(2, &elsewhere));
      }

      #[test]
      fn reads_the_loader_version() {
         let manifest = "{\n  \"loader\": \"2026.11.23.2353-b51d77c\",\n  \"plugins\": {}\n}";
         assert_eq!(
            super::loader_version(manifest),
            Some("2026.11.23.2353-b51d77c")
         );
         assert_eq!(super::loader_version("{}"), None);
      }

      #[test]
      fn reads_listed_crcs() {
         const EXE: &str = "fourcord-windows-x86_64.exe";
         const DLL: &str = "phoenix-windows-x86_64.dll";
         let manifest = "{\n  \"loader\": \"1\",\n  \"loader_crcs\": {\n    \
                         \"phoenix-windows-x86_64.dll\": 169525743\n  },\n  \
                         \"launcher_crcs\": {\n    \"fourcord-linux.sh\": 7,\n    \
                         \"fourcord-windows-x86_64.exe\": 3735928559\n  },\n  \"plugins\": {}\n}";
         assert_eq!(super::listed_crc(manifest, EXE), Some(0xDEAD_BEEF));
         assert_eq!(super::listed_crc(manifest, DLL), Some(169_525_743));
         assert_eq!(super::listed_crc("{\"loader\": \"1\"}", DLL), None);
         assert_eq!(super::listed_crc("{\"fourcord-windows-x86_64.exe\": \"x\"}", EXE), None);
      }

      #[test]
      fn describes_errors_for_people() {
         use misstep::ResultExt as _;

         fn download() -> misstep::Result<()> {
            Err(std::io::Error::other("HTTP 404")).context("fetching version.json")?;
            Ok(())
         }
         let err = download().context("4Cord couldn't download its files.").unwrap_err();
         assert_eq!(
            super::describe(&err),
            "4Cord couldn't download its files.\n\nDetails: fetching version.json: HTTP 404"
         );
         let bare: misstep::Report = std::io::Error::other("no context").into();
         assert_eq!(super::describe(&bare), "no context");
      }

      #[test]
      fn checks_a_downloaded_launcher() {
         // The standard CRC-32 check value.
         assert_eq!(crc32fast::hash(b"123456789"), 0xCBF4_3926);
         let exe = b"MZ\x90\0rest";
         let crc = crc32fast::hash(exe);
         assert!(super::is_launcher(exe, crc));
         assert!(!super::is_launcher(exe, crc ^ 1));
         assert!(!super::is_launcher(b"<html>", crc32fast::hash(b"<html>")));
      }

      #[test]
      fn replaces_a_file_through_old() {
         let dir = std::env::temp_dir().join(format!("fourcord-replace-{}", std::process::id()));
         let _ = std::fs::remove_dir_all(&dir);
         std::fs::create_dir_all(&dir).unwrap();
         let dest = dir.join("fourcord.exe");
         let fresh = dir.join("fourcord.exe.1.new");
         std::fs::write(&dest, "old").unwrap();
         std::fs::write(&fresh, "new").unwrap();
         super::replace(&dest, &fresh).unwrap();
         assert_eq!(std::fs::read_to_string(&dest).unwrap(), "new");
         assert!(!fresh.exists() && !dir.join("fourcord.exe.old").exists());
         // Without a fresh file it fails, and the current one goes back.
         assert!(super::replace(&dest, &fresh).is_err());
         assert_eq!(std::fs::read_to_string(&dest).unwrap(), "new");
         std::fs::remove_dir_all(&dir).unwrap();
      }

      #[test]
      fn removes_home_while_a_dll_in_it_is_loaded() {
         use std::{
            env,
            fs,
         };
         #[link(name = "kernel32")]
         unsafe extern "system" {
            fn FreeLibrary(module: *mut std::ffi::c_void) -> i32;
         }
         let root = env::temp_dir().join(format!("fourcord-rm-{}", std::process::id()));
         let _ = fs::remove_dir_all(&root);
         let home = root.join("FourCord");
         let spill = root.join("spill");
         fs::create_dir_all(home.join("sub")).unwrap();
         fs::write(home.join("FourCord.exe"), b"MZ").unwrap();
         fs::write(home.join("sub").join("a.txt"), b"a").unwrap();
         // A loaded image can be moved but not deleted, like Discord's loader.
         let dll = home.join("FourCord.dll");
         fs::copy(r"C:\Windows\System32\version.dll", &dll).unwrap();
         // SAFETY: loads a system DLL's copy, freed below.
         let module = unsafe { super::LoadLibraryW(super::wide(&dll).as_ptr()) };
         assert!(!module.is_null());
         assert!(fs::remove_file(&dll).is_err());
         let removed = super::remove_home(&home, &spill);
         assert!(removed.is_ok(), "{removed:?}");
         assert!(!home.exists());
         assert_eq!(fs::read_dir(&spill).unwrap().count(), 1);
         // SAFETY: the module loaded above.
         unsafe { FreeLibrary(module) };
         // The next uninstall clears what the first one moved.
         fs::create_dir_all(&home).unwrap();
         super::remove_home(&home, &spill).unwrap();
         assert!(!spill.exists());
         let _ = fs::remove_dir_all(&root);
      }

      #[test]
      fn repair_fetches_the_loader_even_with_updates_off() {
         use super::keeps_dll;
         assert!(keeps_dll(true, false, false, false));
         assert!(!keeps_dll(true, false, false, true));
         assert!(!keeps_dll(false, false, false, false));
         assert!(!keeps_dll(true, true, false, false));
      }

      /// The prerelease channel served stable's build (no `-pre.`), so every
      /// start counted as a switch: it fetched the manifest and replaced the
      /// loader with updates off.
      #[test]
      fn honours_updates_off_on_every_channel() {
         use super::{
            Channel,
            keeps_dll,
            switching,
         };
         const BUILD: &str = "2026.12.07.1200-abc1234";
         for channel in [Channel::Stable, Channel::Prerelease] {
            let recorded = Some(channel.name());
            assert!(!switching(recorded, BUILD, channel), "{channel:?}");
            assert!(keeps_dll(true, false, switching(recorded, BUILD, channel), false));
         }
         // `channel.txt` wins over the version, also with a trailing newline.
         assert!(!switching(
            Some("prerelease\n"),
            "2026.12.07.1200-abc1234",
            Channel::Prerelease
         ));
         assert!(!switching(Some("stable"), "2026.12.07.1200-abc1234-pre.3", Channel::Stable));
      }

      #[test]
      fn switches_only_when_the_saved_channel_changed() {
         use super::{
            Channel,
            keeps_dll,
            switching,
         };
         const BUILD: &str = "2026.12.07.1200-abc1234";
         // The user switched since the last install: fetched with updates off.
         assert!(switching(Some("stable"), BUILD, Channel::Prerelease));
         assert!(switching(Some("prerelease"), BUILD, Channel::Stable));
         assert!(!keeps_dll(true, false, true, false));
         // Installs from before `channel.txt`: a stable one stays as it was,
         // and a prerelease one fetches once, which then records its channel.
         assert!(!switching(None, BUILD, Channel::Stable));
         assert!(switching(None, BUILD, Channel::Prerelease));
         assert!(!switching(None, "2026.12.07.1200-abc1234-pre.3", Channel::Prerelease));
         // An unreadable record falls back the same way.
         assert!(!switching(Some("beta"), BUILD, Channel::Stable));
      }

      #[test]
      fn backs_off_a_failed_launcher_download() {
         use super::{
            LAUNCHER_RETRY,
            backs_off,
         };
         let now = 1_800_000_000;
         let retry = LAUNCHER_RETRY.as_secs();
         assert!(backs_off(&format!("42 {now}\n"), 42, now));
         assert!(backs_off(&format!("42 {}", now - retry + 1), 42, now));
         // Expired, another release, a clock set back, or a broken record.
         assert!(!backs_off(&format!("42 {}", now - retry), 42, now));
         assert!(!backs_off(&format!("42 {now}"), 43, now));
         assert!(!backs_off(&format!("42 {}", now + 60), 42, now));
         assert!(!backs_off("", 42, now));
         assert!(!backs_off("42", 42, now));
         assert!(!backs_off("x y", 42, now));
      }

      #[test]
      fn reads_auto_update_from_launcher_conf() {
         assert!(super::auto_update_in(""));
         assert!(super::auto_update_in("onboarded=true\nauto_update=true\n"));
         assert!(!super::auto_update_in(
            "onboarded=true\nauto_start=true\nauto_update=false\n"
         ));
         assert!(!super::auto_update_in("auto_update = false\r\n"));
      }

      #[test]
      fn reads_and_saves_the_channel() {
         use super::Channel;

         assert_eq!(Channel::from_conf(""), Channel::Stable);
         assert_eq!(
            Channel::from_conf("auto_update=true\r\nchannel = prerelease\r\n"),
            Channel::Prerelease
         );
         assert_eq!(Channel::from_conf("channel=nightly\n"), Channel::Stable);
         assert_eq!(
            super::with_channel("onboarded=true\nchannel=stable\n", Channel::Prerelease),
            "onboarded=true\nchannel=prerelease\n"
         );
         assert_eq!(Channel::Stable.base("https://a.test"), "https://a.test");
         assert_eq!(
            Channel::Prerelease.base("https://a.test"),
            "https://a.test/prerelease"
         );
         assert_eq!(
            Channel::of_version("2026.12.07.1200-abc1234-pre.3"),
            Channel::Prerelease
         );
         assert_eq!(
            Channel::of_version("2026.12.07.1200-abc1234"),
            Channel::Stable
         );
         let args = |list: &[&str]| {
            list
               .iter()
               .map(std::ffi::OsString::from)
               .collect::<Vec<_>>()
               .into_iter()
               .peekable()
         };
         let mut given = args(&["--channel", "prerelease", "--uninstall"]);
         assert_eq!(
            super::channel_arg(&mut given).unwrap(),
            Some(Channel::Prerelease)
         );
         assert_eq!(given.next().as_deref(), Some("--uninstall".as_ref()));
         assert_eq!(super::channel_arg(&mut args(&["--", "x"])).unwrap(), None);
         assert!(super::channel_arg(&mut args(&["--channel", "beta"])).is_err());
         assert!(super::channel_arg(&mut args(&["--channel"])).is_err());

         let mut given = args(&["--discord", "C:\\Canary", "--", "x"]);
         assert_eq!(
            super::discord_arg(&mut given).unwrap(),
            Some("C:\\Canary".into())
         );
         assert_eq!(given.next().as_deref(), Some("--".as_ref()));
         assert_eq!(super::discord_arg(&mut args(&["x.dll"])).unwrap(), None);
         assert!(super::discord_arg(&mut args(&["--discord"])).is_err());
         assert!(super::discord_arg(&mut args(&["--discord", ""])).is_err());
      }

      #[test]
      fn takes_a_wait_pid() {
         let args = |list: &[&str]| {
            list
               .iter()
               .map(std::ffi::OsString::from)
               .collect::<Vec<_>>()
               .into_iter()
               .peekable()
         };
         let mut given = args(&["--wait-pid", "4242", "--uninstall"]);
         assert_eq!(super::wait_pid(&mut given).unwrap(), Some(4242));
         assert_eq!(given.next().as_deref(), Some("--uninstall".as_ref()));
         assert_eq!(super::wait_pid(&mut args(&["--", "x"])).unwrap(), None);
         assert!(super::wait_pid(&mut args(&["--wait-pid", "nope"])).is_err());
         assert!(super::wait_pid(&mut args(&["--wait-pid"])).is_err());
      }

      /// Started without a console window, so a test run never pops one up
      /// in front of the user.
      fn hidden(program: &str, args: &[&str]) -> std::process::Child {
         use std::os::windows::process::CommandExt;
         const CREATE_NO_WINDOW: u32 = 0x0800_0000;
         std::process::Command::new(program)
            .args(args)
            .stdout(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap()
      }

      #[test]
      fn waits_for_a_process_to_exit() {
         use super::Exit;

         let wait = super::wait_for_exit;
         let started = std::time::Instant::now();
         // No process has this id.
         assert!(matches!(wait(u32::MAX, std::time::Duration::from_secs(15)), Exit::Gone));
         assert!(started.elapsed() < std::time::Duration::from_secs(1));
         let mut child = hidden("cmd", &["/c", "ping -n 2 127.0.0.1 >nul"]);
         assert!(matches!(wait(child.id(), std::time::Duration::from_secs(15)), Exit::Gone));
         assert!(child.try_wait().unwrap().is_some());
         // One still running past the wait says so.
         let mut slow = hidden("cmd", &["/c", "ping -n 4 127.0.0.1 >nul"]);
         assert!(matches!(wait(slow.id(), std::time::Duration::from_millis(100)), Exit::Running));
         slow.wait().unwrap();
      }

      #[test]
      fn ends_only_the_discord_that_asked_for_the_restart() {
         let mut waited = hidden("ping", &["-n", "30", "127.0.0.1"]);
         let pid = waited.id();
         // SAFETY: opens by pid with `running`'s access; checked below.
         let process = unsafe { super::OpenProcess(super::PROCESS_ACCESS, 0, pid) };
         assert!(!process.is_null());
         let other = std::ptr::null_mut();
         let rest = super::end_waited(vec![(process, pid), (other, pid.wrapping_add(4))], pid);
         assert_eq!(rest.iter().map(|&(_, pid)| pid).collect::<Vec<_>>(), [pid.wrapping_add(4)]);
         assert!(waited.try_wait().unwrap().is_some());
      }

      #[test]
      fn allows_https_or_localhost_sites() {
         for ok in [
            "https://assets.fourcord.tools",
            "http://127.0.0.1:8765",
            "http://localhost",
            "http://localhost/x",
         ] {
            assert!(super::site_allowed(ok), "{ok}");
         }
         for bad in [
            "http://assets.fourcord.tools",
            "http://localhost.evil.com",
            "http://127.0.0.1.evil.com",
            "ftp://x",
         ] {
            assert!(!super::site_allowed(bad), "{bad}");
         }
      }
   }
}
