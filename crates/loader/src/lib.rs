//! `FourCord.dll`, loaded into Desktop Phoenix on Windows.
//!
//! Desktop hooks Discord synchronously, from an APC queued by `DllMain`,
//! then starts on a thread so startup never runs under the OS loader lock.
//! Plugins come from `$PHOENIX_HOME/plugins`.

#[cfg(windows)]
#[path = "../../inject/src/channel.rs"]
mod channel;

use std::{
   env,
   panic::{
      self,
      AssertUnwindSafe,
   },
   path::PathBuf,
};

use phoenix_runtime::{
   Error,
   Plugin,
   Started,
   console::Tee,
};

/// # Safety
///
/// Only the Windows loader calls this, under its loader lock.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
   module: *mut std::ffi::c_void,
   reason: u32,
   _reserved: *mut std::ffi::c_void,
) -> i32 {
   const DLL_PROCESS_ATTACH: u32 = 1;

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn DisableThreadLibraryCalls(module: *mut std::ffi::c_void) -> i32;
      fn GetCurrentThread() -> *mut std::ffi::c_void;
      fn QueueUserAPC(
         function: unsafe extern "system" fn(usize),
         thread: *mut std::ffi::c_void,
         data: usize,
      ) -> u32;
   }

   // Indexing joins threads, which block on the loader lock DllMain holds
   // until it returns. The injector loads this library from an APC on
   // Discord's suspended main thread, so an APC queued here runs right after
   // LoadLibraryW returns, still before Discord's entry point.
   unsafe extern "system" fn hook(_: usize) {
      desktop();
   }

   if reason == DLL_PROCESS_ATTACH {
      // SAFETY: `module` is the HINSTANCE handed to DllMain.
      unsafe { DisableThreadLibraryCalls(module) };
      // SAFETY: `hook` lives as long as the process (this library is never
      // unloaded), and the pseudo handle names the calling thread.
      if unsafe { QueueUserAPC(hook, GetCurrentThread(), 0) } == 0 {
         logging();
         log::error!(
            "phoenix could not queue its hooks: {}",
            std::io::Error::last_os_error()
         );
      }
   }
   1
}

/// Hooks Discord before its own code runs, since Desktop Phoenix reads its
/// HTTP vtables in its first frames, then starts FourCord on a thread.
#[cfg(windows)]
fn desktop() {
   logging();
   phoenix_runtime::console::persist(home().join("fourcord.log"), PERSISTED);
   if gate_only() {
      // The launcher's `--gate-only`/`--no-runtime`: Discord as shipped.
      log::warn!("FOURCORD_GATE_ONLY is set: no patches and no plugin runtime this start");
      return;
   }
   windows::name_timezone();
   let started = std::time::Instant::now();
   match panic::catch_unwind(AssertUnwindSafe(|| {
      phoenix_runtime_desktop::prepare(&home())
   })) {
      Ok(Ok(())) => {},
      Ok(Err(err)) => log::error!("fourcord could not hook Discord: {err}"),
      Err(_) => log::error!("fourcord panicked while hooking Discord"),
   }
   phoenix_runtime::native::load_early(&home());
   log::info!("hooked Discord in {:?}", started.elapsed());
   if let Err(err) = std::thread::Builder::new()
      .name("fourcord-init".to_owned())
      .spawn(run)
   {
      log::error!("fourcord could not start its init thread: {err}");
   }
}

/// Info lines kept in `fourcord.log` besides every warning and error: start-up
/// (this crate), patch health, safe mode and the desktop UI crate (taskbar,
/// webview and window fixes, a dozen rare lines, none per frame), and the
/// background picture, profile sections and profile badge decorations, whose
/// few lines say where they went.
#[cfg(windows)]
const PERSISTED: &[&str] = &[
   module_path!(),
   "phoenix_ui_desktop",
   "phoenix_runtime_desktop::health",
   "phoenix_runtime_desktop::safe_mode",
   // DevTools pick mode: a few lines per pick.
   "phoenix_runtime_desktop::elements::pick",
   "phoenix_runtime_desktop::wallpaper",
   "phoenix_runtime_desktop::profile_section",
   "phoenix_runtime_desktop::badge_row",
   // Placement of message accessories and header decorations, and which
   // account is in front: one-shot lines needed to read a test run.
   "phoenix_runtime_desktop::accessories",
   "phoenix_runtime_desktop::headers",
   "phoenix_runtime::account",
   // Each step of the start, about twenty lines once per launch.
   "phoenix_runtime::startup",
   // Registering signed-in accounts with the site: one line per send.
   "phoenix_runtime::seen",
   // Overlays (notices, views, modals) redraws: install lines, one-shot
   // "view learned" lines and `Diag` lines at most one a second, none per
   // frame.
   "phoenix_runtime_desktop::redraw",
   "phoenix_runtime_desktop::notices",
   "phoenix_runtime_desktop::modal",
   // GIF picker opened on Favorites: one line per picker opened.
   "phoenix_runtime_desktop::gif_favorites",
   // Plugin text recolors: table sizes when they fill or empty and one-shot
   // "matched path" lines from the glyph hook, none per frame.
   "phoenix_runtime_desktop::elements::recolor",
   "phoenix_runtime_desktop::js::text_recolor",
   // The theme creator's open and save lines, a few per dialog: its native
   // crash left none, since these never reached the file.
   "phoenix_runtime_desktop::gpui::themes",
];

/// Whether the launcher asked for Discord without patches or plugins.
#[cfg(windows)]
fn gate_only() -> bool {
   env::var_os("FOURCORD_GATE_ONLY").is_some_and(|value| !value.is_empty() && value != "0")
}

#[cfg(windows)]
fn run() {
   // A start that never returns would otherwise leave no line at all.
   phoenix_runtime::startup::watch();
   // Unwinding out of a constructor aborts the host, so a bug here costs
   // plugins, not the app.
   let outcome = panic::catch_unwind(AssertUnwindSafe(|| start(home(), Vec::new())));
   phoenix_runtime::startup::finish();
   match outcome {
      Ok(Ok(started)) => {
         log::info!(
            "fourcord started on {} ({}), plugins: {:?}",
            started.target,
            started
               .build
               .map_or_else(|| "no build ID".to_owned(), |id| id.to_string()),
            started.plugins,
         );
      },
      Ok(Err(err)) => log::error!("fourcord did not start: {err}"),
      Err(_) => log::error!("fourcord panicked while starting"),
   }
}

#[cfg(windows)]
fn start(home: PathBuf, bundled: Vec<Plugin>) -> Result<Started, Error> {
   phoenix_runtime_desktop::start(home, bundled)
}

#[cfg(windows)]
fn home() -> PathBuf {
   if let Some(home) = env::var_os("PHOENIX_HOME") {
      return PathBuf::from(home);
   }
   // Sits directly under Phoenix's data folder so its parent matches the
   // `store/<account>/cache.sqlite` root.
   env::current_exe()
      .ok()
      .and_then(|exe| channel::data_dir(exe.parent()?))
      .unwrap_or_else(|| {
         env::var_os("LOCALAPPDATA")
            .filter(|dir| !dir.is_empty())
            .map_or_else(env::temp_dir, PathBuf::from)
            .join("DiscordPhoenix")
      })
      .join("fourcord")
}

#[cfg(windows)]
mod windows {
   use std::env;

   /// `DYNAMIC_TIME_ZONE_INFORMATION`.
   #[repr(C)]
   struct ZoneInfo {
      bias:          i32,
      standard_name: [u16; 32],
      standard_date: [u16; 8],
      standard_bias: i32,
      daylight_name: [u16; 32],
      daylight_date: [u16; 8],
      daylight_bias: i32,
      key_name:      [u16; 128],
      dst_disabled:  u8,
   }

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn GetDynamicTimeZoneInformation(info: *mut ZoneInfo) -> u32;
   }

   /// Zones Windows' ICU has no IANA name for on 26100, so Discord's clock
   /// falls back to UTC.
   const UNNAMED: &[(&str, &str)] = &[
      ("Alberta Standard Time", "America/Edmonton"),
      ("British Columbia Standard Time", "America/Vancouver"),
      ("Kamchatka Standard Time", "Asia/Kamchatka"),
      ("Manitoba Standard Time", "America/Winnipeg"),
      ("Mid-Atlantic Standard Time", "Etc/GMT+2"),
   ];

   /// Sets `TZ`, which Discord's clock reads first, for an [`UNNAMED`] zone.
   pub fn name_timezone() {
      const INVALID: u32 = u32::MAX;
      if env::var_os("TZ").is_some() {
         return;
      }
      let mut info = std::mem::MaybeUninit::<ZoneInfo>::zeroed();
      // SAFETY: `info` is a writable `DYNAMIC_TIME_ZONE_INFORMATION`.
      if unsafe { GetDynamicTimeZoneInformation(info.as_mut_ptr()) } == INVALID {
         log::warn!("timezone: {}", std::io::Error::last_os_error());
         return;
      }
      // SAFETY: zeroed is a valid `ZoneInfo`, and the call succeeded.
      let key = unsafe { info.assume_init() }.key_name;
      let len = key.iter().position(|&unit| unit == 0).unwrap_or(key.len());
      let key = String::from_utf16_lossy(&key[..len]);
      let Some(&(_, name)) = UNNAMED.iter().find(|(windows, _)| *windows == key) else {
         return;
      };
      // SAFETY: runs from the APC on Discord's main thread before its entry
      // point, so nothing reads the environment concurrently.
      unsafe { env::set_var("TZ", name) };
      log::info!("timezone: {key} is {name}");
   }
}

fn logging() {
   use std::io::Write as _;

   struct Stderr;

   impl log::Log for Stderr {
      fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
         metadata.level() <= log::Level::Info
      }

      fn log(&self, record: &log::Record<'_>) {
         if self.enabled(record.metadata()) {
            // `eprintln!` panics when stderr is gone, a closed terminal or
            // a broken pipe, and a panic here takes Discord down.
            let _ = writeln!(
               std::io::stderr(),
               "[fourcord {}] {}",
               record.level(),
               record.args()
            );
         }
      }

      fn flush(&self) {}
   }

   if log::set_logger(&Tee(Stderr)).is_ok() {
      log::set_max_level(log::LevelFilter::Info);
   }
}
