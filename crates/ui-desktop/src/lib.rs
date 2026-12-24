//! Desktop UI host primitives for Phoenix (Windows).
//!
//! Desktop Phoenix renders natively in Rust with GPUI rather than Android's
//! serialized UI-op bridge (`phoenix-ui-mobile`). This crate owns the
//! desktop-side UI interactions: clipboard, opening URLs, the system tray,
//! native notifications, and the `DevTools` page served over localhost.

#[cfg(windows)] mod webview;
#[cfg(windows)] pub use webview::alt_gr_down;
#[cfg(windows)] mod windows;

use std::{
   path::PathBuf,
   sync::{
      Arc,
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

#[cfg(windows)] use windows::Host as Os;

/// Self-contained HTML/JS/CSS companion dashboard for Desktop settings,
/// plugin management, catalog installs, OTA updates, and JS console.
pub const DASHBOARD_HTML: &str = include_str!("dashboard.html");

/// Puts a text into the interface language. The runtime, which keeps the
/// table, sets it at start; until then texts show as written, in Turkish.
static TRANSLATE: OnceLock<fn(&str) -> &str> = OnceLock::new();

/// Sets how texts this crate shows are translated.
pub fn set_translator(translate: fn(&str) -> &str) {
   let _ = TRANSLATE.set(translate);
}

/// `text` in the interface language.
pub(crate) fn localize(text: &'static str) -> &'static str {
   TRANSLATE.get().map_or(text, |translate| translate(text))
}

#[derive(Debug, flub::Error)]
pub enum Error {
   #[error("desktop ui: {message}")]
   Platform { message: String },
   #[error("desktop ui: unsupported on this target")]
   Unsupported,
}

/// Configuration and runtime callbacks for the desktop system tray.
pub struct TrayConfig {
   /// Starts the debug shell if it isn't running and returns the `DevTools`
   /// URL.
   pub devtools_url:     Arc<dyn Fn() -> String + Send + Sync>,
   pub plugins_dir:      PathBuf,
   pub on_reload_all:    Option<Arc<dyn Fn() + Send + Sync>>,
   pub on_check_updates: Option<Arc<dyn Fn() + Send + Sync>>,
   /// Restarts Discord with every plugin off for one start.
   pub on_safe_restart:  Option<Arc<dyn Fn() + Send + Sync>>,
}

/// What the tray menu offers, the same on every OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code, reason = "no tray backend on this target"))]
enum TrayAction {
   OpenDevtools,
   ReloadAll,
   CheckUpdates,
   CopyUrl,
   OpenPlugins,
   SafeRestart,
}

impl TrayAction {
   /// The menu in order, `None` for a separator.
   #[cfg_attr(
      not(test),
      expect(
         dead_code,
         reason = "the Windows menu has its own labels with hotkey hints"
      )
   )]
   const MENU: [Option<Self>; 9] = [
      Some(Self::OpenDevtools),
      None,
      Some(Self::ReloadAll),
      Some(Self::CheckUpdates),
      None,
      Some(Self::CopyUrl),
      Some(Self::OpenPlugins),
      None,
      Some(Self::SafeRestart),
   ];

   #[cfg_attr(
      not(test),
      expect(
         dead_code,
         reason = "the Windows menu has its own labels with hotkey hints"
      )
   )]
   const fn label(self) -> &'static str {
      match self {
         Self::OpenDevtools => "Geliştirici Araçlarını Aç",
         Self::ReloadAll => "Tüm Eklentileri Yenile",
         Self::CheckUpdates => "Güncellemeleri Denetle",
         Self::CopyUrl => "Geliştirici URL'sini Kopyala",
         Self::OpenPlugins => "Eklentiler Klasörünü Aç",
         Self::SafeRestart => "Eklentisiz Yeniden Başlat",
      }
   }

   #[cfg_attr(not(windows), allow(dead_code, reason = "no tray backend on this target"))]
   fn run(self) {
      let Some(config) = config() else {
         return;
      };
      match self {
         Self::OpenDevtools => open_devtools(),
         Self::ReloadAll => {
            if let Some(reload) = &config.on_reload_all {
               reload();
            }
         },
         Self::CheckUpdates => {
            if let Some(check) = &config.on_check_updates {
               check();
            }
         },
         Self::SafeRestart => {
            if let Some(restart) = config.on_safe_restart.clone() {
               // Restarting exits the process, so it runs off the menu's
               // thread.
               std::thread::spawn(move || restart());
            }
         },
         Self::CopyUrl => {
            let url = (config.devtools_url)();
            if copy(&url).is_ok() {
               Os::notify("4Cord", &format!("{} {url}", localize("Kopyalandı:")));
            }
         },
         Self::OpenPlugins => {
            let _ = std::fs::create_dir_all(&config.plugins_dir);
            if let Err(err) = Os::open(&config.plugins_dir.to_string_lossy()) {
               log::warn!("tray: could not open the plugins folder: {err}");
            }
         },
      }
   }
}

/// What the OS's notifications can show beyond a title and body. Whatever is
/// missing falls back to FourCord's own pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NotifyCaps {
   /// Buttons, whose presses reach [`set_notification_handler`]'s handler.
   pub actions:  bool,
   /// A progress bar updated in place.
   pub progress: bool,
}

/// A notification with buttons. A later one with the same `tag` replaces it,
/// and a press reaches the handler with the tag and the button's id.
pub struct Ask<'a> {
   pub tag:     &'a str,
   pub title:   &'a str,
   pub body:    &'a str,
   /// Each button's id and label.
   pub buttons: &'a [(&'a str, &'a str)],
}

/// A progress notification, updated in place by later ones with its `tag`.
pub struct Progress<'a> {
   pub tag:      &'a str,
   pub title:    &'a str,
   /// What is done so far, like `97 of 230 MB`.
   pub status:   &'a str,
   /// From 0 to 1.
   pub fraction: f32,
   /// A button's id and label, like a cancel, where the OS shows one beside
   /// the bar.
   pub button:   Option<(&'a str, &'a str)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Autostart {
   Disabled,
   Normal,
   /// Start in the system tray on Windows.
   Minimized,
}

/// The OS primitives a desktop backend provides. The defaults are what a
/// target without a backend gets.
trait DesktopHost {
   fn copy(_text: &str) -> Result<(), Error> {
      Err(Error::Unsupported)
   }

   /// Opens a URL or local path with the system handler. Callers have
   /// already checked the URL scheme.
   fn open(_target: &str) -> Result<(), Error> {
      Err(Error::Unsupported)
   }

   /// Asks for one file matching `pick` with the native picker.
   fn pick_path(_pick: &Pick) -> Option<PathBuf> {
      None
   }

   /// Asks where to save a file matching `pick`, starting at the file name
   /// `name`.
   fn save_path(_pick: &Pick, _name: &str) -> Option<PathBuf> {
      None
   }

   fn notify(_title: &str, _body: &str) {}

   /// Shows a notification outside Discord's window, false when it couldn't.
   fn notify_outside(_title: &str, _body: Option<&str>) -> bool {
      false
   }

   /// Whether one of Discord's windows is in front and not minimized, so
   /// what it draws can be seen. True where the OS can't tell.
   fn in_front() -> bool {
      true
   }

   fn notify_caps() -> NotifyCaps {
      NotifyCaps::default()
   }

   /// Shows `ask`, false when it couldn't.
   fn ask(_ask: &Ask<'_>) -> bool {
      false
   }

   /// Shows or updates `progress`, false when it couldn't.
   fn progress(_progress: &Progress<'_>) -> bool {
      false
   }

   /// Starts the tray and hotkeys after [`config`] is set.
   fn start_tray() {}

   /// Shows a native warning box and waits until it is dismissed.
   fn alert(_title: &str, _body: &str) {}

   /// Asks a native yes or no question and waits for it, true for yes.
   fn confirm(_title: &str, _body: &str) -> bool {
      false
   }

   /// The installed FourCord launcher that starts Discord with the loader:
   /// `fourcord.exe`, the Linux `fourcord` script, or `FourCord.app`.
   fn launcher() -> Option<PathBuf> {
      None
   }

   /// Starts [`Self::launcher`] when the user logs in, or stops doing so.
   fn set_autostart(_mode: Autostart) -> Result<(), Error> {
      Err(Error::Unsupported)
   }

   /// Makes `discord://` links start Discord through [`Self::launcher`].
   fn claim_links() -> Result<(), Error> {
      Err(Error::Unsupported)
   }

   /// Makes Discord's own start-at-login entry start it through
   /// [`Self::launcher`].
   fn claim_startup() -> Result<(), Error> {
      Err(Error::Unsupported)
   }
}

#[cfg(not(windows))]
struct Os;

#[cfg(not(windows))]
impl DesktopHost for Os {}

static CONFIG: OnceLock<TrayConfig> = OnceLock::new();

fn config() -> Option<&'static TrayConfig> {
   CONFIG.get()
}

/// Starts the desktop system tray icon, which opens `DevTools` in Developer
/// Mode and the plugins folder otherwise.
pub fn start_tray(config: TrayConfig) {
   let _ = CONFIG.set(config);
   Os::start_tray();
}

/// The `DevTools` shortcut as FourCord's pages name it.
pub const DEVTOOLS_SHORTCUT: &str = "Ctrl+Shift+X";

/// A letter or digit pressed with Control or Alt while Discord's main window
/// is focused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shortcut {
   /// `A`-`Z` or `0`-`9`.
   pub key:   u8,
   pub ctrl:  bool,
   pub shift: bool,
   pub alt:   bool,
}

static SHORTCUT_HANDLER: OnceLock<fn(Shortcut) -> bool> = OnceLock::new();

/// Sends [`Shortcut`]s to `handler`, which returns whether it took the key so
/// Discord never sees it. It runs on Discord's UI thread, so it must not wait.
/// Only the first handler set counts.
pub fn set_shortcut_handler(handler: fn(Shortcut) -> bool) {
   let _ = SHORTCUT_HANDLER.set(handler);
}

#[cfg(windows)]
fn take_shortcut(shortcut: Shortcut) -> bool {
   SHORTCUT_HANDLER
      .get()
      .is_some_and(|handler| handler(shortcut))
}

/// Where a pick's click landed in Discord's main window, in GPUI's logical
/// pixels from its client area's corner, or none when Esc called it off.
pub type PickHandler = fn(Option<[f32; 2]>);

static PICK_HANDLER: OnceLock<PickHandler> = OnceLock::new();

/// Sends the outcome of each pick [`pick_click`] arms to `handler`, on
/// Discord's UI thread, so it must not wait. Only the first handler set counts.
pub fn set_pick_handler(handler: PickHandler) {
   let _ = PICK_HANDLER.set(handler);
}

/// Arms or disarms a pick. Windows only; elsewhere it does nothing.
///
/// While armed, the next left click in Discord's main window, or Esc, goes to
/// the [`set_pick_handler`] handler instead of Discord, and disarms it.
pub fn pick_click(on: bool) {
   #[cfg(windows)]
   webview::pick_click(on);
   #[cfg(not(windows))]
   let _ = on;
}

#[cfg(windows)]
fn picked(at: Option<[f32; 2]>) {
   if let Some(handler) = PICK_HANDLER.get() {
      // A panic must not unwind into Discord's message loop.
      let _ = std::panic::catch_unwind(|| handler(at));
   }
}

static TAKE_F1: AtomicBool = AtomicBool::new(false);

/// Has the platform key hooks drop F1 before Discord sees it while `on`.
pub fn take_f1(on: bool) {
   TAKE_F1.store(on, Ordering::Relaxed);
}

/// Has Discord's main window ignore a minimize right after it was activated.
///
/// Works around a Discord bug where a taskbar click during a call minimizes
/// the window again. Windows only; elsewhere it does nothing.
pub fn fix_taskbar_restore(on: bool) {
   #[cfg(windows)]
   webview::fix_taskbar_restore(on);
   #[cfg(not(windows))]
   let _ = on;
}

/// Registers `f` to run when Discord's main window closes or the Windows
/// session ends, so the runtime can flush write-behind storage. Windows only.
pub fn set_on_shutdown(f: fn()) {
   #[cfg(windows)]
   webview::set_on_shutdown(f);
   #[cfg(not(windows))]
   let _ = f;
}

/// Registers `f` to run on Discord's window thread whenever its main window
/// is shown, restored or activated; it must return at once. Windows only.
pub fn set_on_shown(f: fn()) {
   #[cfg(windows)]
   webview::set_on_shown(f);
   #[cfg(not(windows))]
   let _ = f;
}

/// Whether Discord's main window is showing: visible and not minimized.
/// `None` before it is found, and off Windows.
#[must_use]
pub fn main_window_shown() -> Option<bool> {
   #[cfg(windows)]
   return webview::main_window_shown();
   #[cfg(not(windows))]
   None
}

#[must_use]
pub fn f1_taken() -> bool {
   TAKE_F1.load(Ordering::Relaxed)
}

static DEVELOPER_MODE: AtomicBool = AtomicBool::new(false);

/// Tells the tray, shortcut and [`open_devtools`] whether Developer Mode is on.
/// With it off the `DevTools` entry points must not exist for the user.
pub fn set_developer_mode(on: bool) {
   DEVELOPER_MODE.store(on, Ordering::Relaxed);
   #[cfg(windows)]
   windows::refresh_tray_tip();
}

#[must_use]
pub fn developer_mode() -> bool {
   DEVELOPER_MODE.load(Ordering::Relaxed)
}

/// Opens the FourCord `DevTools` / Runtime Console in the default browser
/// ([`DEVTOOLS_SHORTCUT`] while Discord Phoenix is focused).
///
/// Does nothing unless Developer Mode is on; the debug shell uses
/// [`open_devtools_forced`].
pub fn open_devtools() {
   if developer_mode() {
      open_devtools_forced();
   }
}

/// [`open_devtools`] regardless of Developer Mode, for the debug shell.
pub fn open_devtools_forced() {
   if let Some(config) = config() {
      open_page(&(config.devtools_url)());
   }
}

fn open_page(url: &str) {
   if let Err(err) = open_url(url) {
      log::warn!("desktop ui: could not open {url}: {err}");
   }
}

/// Copies `text` to the system clipboard.
pub fn copy(text: &str) -> Result<(), Error> {
   Os::copy(text)
}

/// What a native file picker asks for.
pub struct Pick {
   pub title:      &'static str,
   /// The filter's name, shown beside its patterns.
   pub label:      &'static str,
   /// Extensions without their dot, the first being the default.
   pub extensions: &'static [&'static str],
}

impl Pick {
   pub const PLUGIN: Self = Self {
      title:      "4Cord Eklentisi Yükle (.js, .wasm)",
      label:      "4Cord Eklentileri",
      extensions: &["js", "wasm"],
   };
   pub const THEME: Self = Self {
      title:      "4Cord Teması İçe Aktar (.css, .json)",
      label:      "Temalar",
      extensions: &["css", "json"],
   };
   pub const BACKUP: Self = Self {
      title:      "4Cord Yedeği (.json)",
      label:      "4Cord Yedeği",
      extensions: &["json"],
   };
   /// Any file, for a plugin command that takes one.
   pub const ANY: Self = Self {
      title:      "Komut İçin Dosya Seç",
      label:      "Tüm Dosyalar",
      extensions: &[],
   };

   /// `*.js`-style patterns for the extensions.
   #[cfg_attr(
      not(windows),
      expect(dead_code, reason = "only the Windows picker takes glob patterns")
   )]
   fn patterns(&self) -> Vec<String> {
      if self.extensions.is_empty() {
         return vec!["*".to_owned()];
      }
      self.extensions.iter().map(|ext| format!("*.{ext}")).collect()
   }
}

/// Opens the native OS file picker for one file matching `pick`.
#[must_use]
pub fn pick_path(pick: &Pick) -> Option<PathBuf> {
   Os::pick_path(pick)
}

/// Opens the native save dialog for a file matching `pick`, starting at the
/// file name `name`.
#[must_use]
pub fn save_path(pick: &Pick, name: &str) -> Option<PathBuf> {
   Os::save_path(pick, name)
}

/// Opens the native OS file picker for choosing a `.js` or `.wasm` plugin to
/// install (`(file_name, bytes)`).
#[must_use]
pub fn pick_plugin_file() -> Option<(String, Vec<u8>)> {
   let path = Os::pick_path(&Pick::PLUGIN)?;
   let name = path.file_name()?.to_string_lossy().into_owned();
   let bytes = std::fs::read(&path).ok()?;
   Some((name, bytes))
}

/// Whether `url` is a Spotify URI like `spotify:track:<id>`: the scheme, then
/// only letters, digits and colons, so the handler gets nothing else.
fn spotify_uri(url: &str) -> bool {
   url.strip_prefix("spotify:").is_some_and(|rest| {
      !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b':')
   })
}

/// Opens `url` in the system's default browser / handler.
pub fn open_url(url: &str) -> Result<(), Error> {
   if !url.starts_with("https://")
      && !url.starts_with("http://")
      && !url.starts_with("discord://")
      && !spotify_uri(url)
   {
      return Err(Error::Platform {
         message: format!("refusing to open non-web URL: {url}"),
      });
   }
   Os::open(url)
}

/// Opens the local file at `path` with its default handler, the browser for
/// an `.html` page. Refuses a relative path, which the shell would resolve
/// against Discord's working directory.
pub fn open_path(path: &std::path::Path) -> Result<(), Error> {
   if !path.is_absolute() {
      return Err(Error::Platform {
         message: format!("refusing to open relative path: {}", path.display()),
      });
   }
   Os::open(&path.to_string_lossy())
}

type InApp = Box<dyn Fn(&str, Option<&str>) -> bool + Send + Sync>;

static IN_APP: OnceLock<InApp> = OnceLock::new();

/// Sends [`toast`] and [`notify`] to `show`, which draws them inside Discord
/// and returns false when it cannot, leaving them to the OS.
pub fn show_in_app(show: impl Fn(&str, Option<&str>) -> bool + Send + Sync + 'static) {
   let _ = IN_APP.set(Box::new(show));
}

fn in_app(title: &str, body: Option<&str>) -> bool {
   IN_APP.get().is_some_and(|show| show(title, body))
}

/// Shows a native warning box titled `title` and blocks until it is
/// dismissed, so call it off Discord's UI thread.
pub fn alert(title: &str, body: &str) {
   log::warn!("[alert] {title}: {body}");
   Os::alert(title, body);
}

/// Asks a native yes or no question and blocks for the answer, true for yes
/// (false when the OS has no way to ask). Call it off Discord's UI thread.
#[must_use]
pub fn confirm(title: &str, body: &str) -> bool {
   Os::confirm(title, body)
}

/// The installed FourCord launcher, when there is one.
#[must_use]
pub fn launcher() -> Option<PathBuf> {
   Os::launcher()
}

/// Adds or removes the OS entry that starts FourCord's launcher at login.
pub fn set_autostart(mode: Autostart) -> Result<(), Error> {
   Os::set_autostart(mode)
}

/// Makes `discord://` links open Discord with FourCord.
pub fn claim_links() -> Result<(), Error> {
   Os::claim_links()
}

/// Makes Discord's own "open on startup" switch start Discord with FourCord.
pub fn claim_startup() -> Result<(), Error> {
   Os::claim_startup()
}

static NOTIFICATION_HANDLER: OnceLock<fn(&str, &str)> = OnceLock::new();

/// Sets what runs when a button of an [`ask`] or [`progress`] notification is
/// pressed, with its tag and the button's id, on a thread of its own.
pub fn set_notification_handler(handler: fn(&str, &str)) {
   let _ = NOTIFICATION_HANDLER.set(handler);
}

/// Hands a press to the handler off the thread the OS delivered it on.
#[cfg_attr(
   not(windows),
   expect(dead_code, reason = "no backend with buttons on this target")
)]
fn pressed(tag: &str, button: &str) {
   log::info!("[notification] {tag}: {button}");
   if let Some(&handler) = NOTIFICATION_HANDLER.get() {
      let (tag, button) = (tag.to_owned(), button.to_owned());
      let _ = std::thread::Builder::new()
         .name("fourcord-notification".to_owned())
         .spawn(move || handler(&tag, &button));
   }
}

/// What this OS's notifications can show beyond a title and body.
#[must_use]
pub fn notify_caps() -> NotifyCaps {
   Os::notify_caps()
}

/// Shows a notification with buttons, false when the OS can't (see
/// [`notify_caps`]), and the caller falls back to its own page.
#[must_use]
pub fn ask(ask: &Ask<'_>) -> bool {
   log::info!("[ask] {}: {}", ask.title, ask.body);
   Os::notify_caps().actions && Os::ask(ask)
}

/// Shows or updates a progress notification, false when the OS can't.
#[must_use]
pub fn progress(progress: &Progress<'_>) -> bool {
   Os::notify_caps().progress && Os::progress(progress)
}

/// Shows a short desktop toast / notification message.
pub fn toast(message: &str) {
   log::info!("[toast] {message}");
   if !in_app(message, None) {
      Os::notify("4Cord", message);
   }
}

/// Whether one of Discord's windows is in front and not minimized, so a
/// banner drawn inside it can be seen.
#[must_use]
pub fn in_front() -> bool {
   Os::in_front()
}

/// Also shows `title` and `body` as an OS notification, a toast or else a
/// tray balloon, for when Discord is not in front. Runs on a thread of its
/// own, since a toast's first show can take a moment.
pub fn notify_outside(title: &str, body: Option<&str>) {
   let (title, body) = (title.to_owned(), body.map(str::to_owned));
   let spawned = std::thread::Builder::new()
      .name("fourcord-notify".to_owned())
      .spawn(move || {
         if !Os::notify_outside(&title, body.as_deref()) {
            log::warn!("[notify] {title}: no OS notification could be shown");
         }
      });
   if let Err(err) = spawned {
      log::warn!("[notify] no thread for the OS notification: {err}");
   }
}

/// Shows a titled desktop notification.
pub fn notify(title: &str, body: Option<&str>) {
   match body {
      Some(body) if !body.is_empty() => {
         log::info!("[notify] {title}: {body}");
         if !in_app(title, Some(body)) {
            Os::notify(title, body);
         }
      },
      _ => {
         log::info!("[notify] {title}");
         if !in_app(title, None) {
            Os::notify("4Cord", title);
         }
      },
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn rejects_unsafe_url_schemes() {
      assert!(open_url("file:///C:/Windows/notepad.exe").is_err());
      assert!(open_url("javascript:alert(1)").is_err());
   }

   #[test]
   fn tray_menu_lists_every_action_once() {
      let actions = TrayAction::MENU.iter().flatten().collect::<Vec<_>>();
      assert_eq!(actions.len(), 6);
      for (at, action) in actions.iter().enumerate() {
         assert!(!actions[at + 1..].contains(action));
         assert_ne!(action.label(), "");
      }
   }

   #[test]
   fn dashboard_html_is_embedded() {
      assert!(DASHBOARD_HTML.contains("<title>4Cord"));
      assert!(DASHBOARD_HTML.contains("/eval"));
      assert!(DASHBOARD_HTML.contains("/logs"));
   }
}
