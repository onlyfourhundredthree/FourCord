//! 4Cord's language is never chosen in 4Cord: it follows the language Discord
//! shows, and the system's while Discord's can't be read (before sign-in, or
//! on an account that never picked one, where Discord follows the system
//! too). Discord's choice can change while it runs, so it is read again now
//! and then while 4Cord's settings are open.

use std::{
   sync::{
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::i18n::{
   self,
   Language,
};

/// How often an open settings page reads Discord's language again.
const EVERY: Duration = Duration::from_secs(4);

static CHECKED: Mutex<Option<Instant>> = Mutex::new(None);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Sets the language now, from what can be read this early.
pub fn init() {
   i18n::set(detect());
   // The tray, file pickers and other host texts translate through the same
   // table.
   phoenix_ui_desktop::set_translator(i18n::t);
}

/// Reads Discord's language again off the UI thread, unless that was done in
/// the last few seconds, and redraws the settings when it changed.
pub fn sync() {
   {
      let mut checked = CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
      if checked.is_some_and(|at| at.elapsed() < EVERY) {
         return;
      }
      *checked = Some(Instant::now());
   }
   if RUNNING.swap(true, Ordering::AcqRel) {
      return;
   }
   std::thread::spawn(|| {
      let language = detect();
      if language != i18n::current() {
         log::info!("language: following Discord, now {}", language.code());
         i18n::set(language);
         phoenix_runtime::reload_language_aware();
         phoenix_runtime::refresh_settings();
      }
      RUNNING.store(false, Ordering::Release);
   });
}

fn detect() -> Language {
   let discord = phoenix_runtime::state()
      .and_then(|state| phoenix_runtime::store::discord_locale(&state.files_dir()));
   discord
      .or_else(system_locale)
      .map_or(Language::Turkish, |locale| Language::from_locale(&locale))
}

/// The system's language, like `tr-TR`.
#[cfg(windows)]
fn system_locale() -> Option<String> {
   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn GetUserDefaultLocaleName(name: *mut u16, size: i32) -> i32;
   }
   // `LOCALE_NAME_MAX_LENGTH`.
   let mut name = [0u16; 85];
   // SAFETY: the buffer holds the size passed, and the call writes at most
   // that many characters including the NUL.
   let len = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), 85) };
   let len = usize::try_from(len).ok().filter(|&len| len > 1)?;
   Some(String::from_utf16_lossy(&name[..len - 1]))
}

/// The system's language, like `tr_TR.UTF-8`.
#[cfg(not(windows))]
fn system_locale() -> Option<String> {
   ["LC_ALL", "LC_MESSAGES", "LANG"]
      .into_iter()
      .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
}
