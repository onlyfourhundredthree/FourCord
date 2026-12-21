//! Starts every plugin off for one start after two sessions in a row ended
//! badly, or when the tray asked for it. A session ends badly when Discord
//! exits within [`STEADY`] of starting or its window stops answering for
//! [`HUNG_POLLS`] polls, which covers crashes and the freezes users kill.

use std::{
   path::{
      Path,
      PathBuf,
   },
   sync::OnceLock,
   time::Duration,
};

use crate::os::{
   DesktopOs as _,
   Os,
};

/// Sessions in a row that ended badly before plugins start off.
const LIMIT: u32 = 2;

/// How long a session must run before it counts as healthy.
const STEADY: Duration = Duration::from_secs(60);

/// How often the window is checked for a freeze. Windows reports a window as
/// hung once it stops answering for 5 seconds.
const POLL: Duration = Duration::from_secs(5);

/// Hung polls in a row that count as a freeze.
const HUNG_POLLS: u32 = 2;

/// Sessions in a row that ended badly, as the last one left it.
const STREAK_FILE: &str = "unclean-starts";

/// Left by the tray's restart without plugins.
const ASKED_FILE: &str = "safe-mode-next";

/// Why this start keeps plugins off.
#[derive(Clone, Copy)]
pub enum Reason {
   Asked,
   Unclean,
}

static HOME: OnceLock<PathBuf> = OnceLock::new();
static REASON: OnceLock<Reason> = OnceLock::new();
/// The streak [`boot`] found, before it counted this start.
static BOOT_STREAK: OnceLock<u32> = OnceLock::new();

/// Why feature patches stay off this start: after [`LIMIT`] bad sessions in a
/// row, which a crash while hooking counts too, only the patches the settings
/// UI needs go in.
pub const PATCHES_OFF: &str = "safe mode";

/// Counts this start as a bad session before [`crate::prepare`] hooks
/// anything, so a hook that crashes Discord counts, and says whether feature
/// patches stay off ([`PATCHES_OFF`]). [`begin`] reuses the count.
pub fn boot(home: &Path) -> Option<&'static str> {
   let _ = HOME.set(home.to_path_buf());
   let streak = count_start(home);
   let _ = BOOT_STREAK.set(streak);
   patches_off(streak).inspect(|_| {
      log::warn!("safe mode: feature patches stay off this start ({streak} bad sessions in a row)");
   })
}

/// [`PATCHES_OFF`] when `streak` bad sessions in a row reach [`LIMIT`].
const fn patches_off(streak: u32) -> Option<&'static str> {
   if streak >= LIMIT { Some(PATCHES_OFF) } else { None }
}

/// The streak `home` holds, which it then holds one more of.
fn count_start(home: &Path) -> u32 {
   let streak = read_streak(home);
   if let Err(err) = std::fs::write(home.join(STREAK_FILE), streak.saturating_add(1).to_string()) {
      log::warn!("safe mode: {STREAK_FILE}: {err}");
   }
   streak
}

fn read_streak(home: &Path) -> u32 {
   std::fs::read_to_string(home.join(STREAK_FILE))
      .ok()
      .and_then(|text| text.trim().parse::<u32>().ok())
      .unwrap_or(0)
}

/// Counts this start as a bad session until it proves healthy (unless
/// [`boot`] already did), and turns safe mode on for the runtime when it
/// should be. Runs before plugins load.
pub fn begin(home: &Path) {
   let _ = HOME.set(home.to_path_buf());
   // Developer mode lets an author's own plugin files load before review.
   let developer = crate::config::load().developer_mode;
   phoenix_runtime::set_developer_plugins(developer);
   phoenix_ui_desktop::set_developer_mode(developer);
   crate::language::init();
   let asked = std::fs::remove_file(home.join(ASKED_FILE)).is_ok();
   let streak = BOOT_STREAK.get().copied().unwrap_or_else(|| count_start(home));
   let reason = if asked {
      Some(Reason::Asked)
   } else if streak >= LIMIT {
      Some(Reason::Unclean)
   } else {
      None
   };
   if let Some(reason) = reason {
      log::warn!("safe mode: plugins stay off this start ({streak} bad sessions in a row)");
      let _ = REASON.set(reason);
      phoenix_runtime::set_safe_mode(true);
   }
   // SAFETY: `clean_exit` takes no locks and only writes a file.
   unsafe { atexit(clean_exit) };
   let _ = std::thread::Builder::new()
      .name("fourcord-safe-mode".to_owned())
      .spawn(move || watch(streak));
}

/// Why plugins are off this start, if they are.
pub fn reason() -> Option<Reason> {
   REASON.get().copied()
}

/// Restarts Discord with every plugin off for the next start only.
pub fn restart_without_plugins() {
   let Some(home) = HOME.get() else {
      return;
   };
   if let Err(err) = std::fs::write(home.join(ASKED_FILE), "") {
      phoenix_ui_desktop::toast(&format!("Couldn't restart without plugins: {err}"));
      return;
   }
   if let Err(err) = crate::recovery::restart() {
      let _ = std::fs::remove_file(home.join(ASKED_FILE));
      phoenix_ui_desktop::toast(&format!("Couldn't restart without plugins: {err}"));
   }
}

/// Clears the streak once the session is steady, and counts it as bad again
/// while the window is frozen.
fn watch(streak: u32) {
   std::thread::sleep(STEADY);
   write_streak(0);
   let (mut hung, mut frozen) = (0, false);
   loop {
      std::thread::sleep(POLL);
      hung = if Os::hung() { hung + 1 } else { 0 };
      if hung >= HUNG_POLLS && !frozen {
         log::warn!("safe mode: Discord's window stopped answering");
         write_streak(streak.saturating_add(1));
         frozen = true;
      } else if hung == 0 && frozen {
         log::info!("safe mode: Discord's window answers again");
         write_streak(0);
         frozen = false;
      }
   }
}

fn write_streak(streak: u32) {
   let Some(home) = HOME.get() else {
      return;
   };
   if let Err(err) = std::fs::write(home.join(STREAK_FILE), streak.to_string()) {
      log::warn!("safe mode: {STREAK_FILE}: {err}");
   }
}

/// A process that exits on its own ended well, however early.
extern "C" fn clean_exit() {
   write_streak(0);
}

unsafe extern "C" {
   fn atexit(callback: extern "C" fn()) -> i32;
}

#[cfg(test)]
mod tests {
   use super::{
      LIMIT,
      PATCHES_OFF,
      count_start,
      patches_off,
   };

   #[test]
   fn unfinished_boots_turn_feature_patches_off() {
      let home = std::env::temp_dir().join(format!("fourcord-safe-mode-{}", std::process::id()));
      std::fs::create_dir_all(&home).unwrap();
      let _ = std::fs::remove_file(home.join(super::STREAK_FILE));
      // Two starts that never reached the steady point.
      let streaks = (0..=LIMIT).map(|_| count_start(&home)).collect::<Vec<_>>();
      assert_eq!(streaks, [0, 1, 2]);
      assert_eq!(patches_off(streaks[1]), None);
      let off = patches_off(streaks[2]);
      assert_eq!(off, Some(PATCHES_OFF));

      // `prepare` hands the reason to every feature installer.
      crate::health::skip_features(off.unwrap());
      let mut ran = false;
      crate::health::feature("test_safe_mode_feature", || {
         ran = true;
         crate::health::Outcome::Installed
      });
      assert!(!ran);
      let health = crate::health::snapshot();
      let patch = health
         .patches
         .iter()
         .find(|patch| patch.name == "test_safe_mode_feature")
         .unwrap();
      assert_eq!(patch.skipped.as_deref(), Some(PATCHES_OFF));
      assert!(patch.error.is_none());
      let _ = std::fs::remove_dir_all(&home);
   }
}
