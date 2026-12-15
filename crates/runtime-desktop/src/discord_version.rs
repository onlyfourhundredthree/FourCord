//! Warns when Discord is not a build `web/discord.json` lists for this OS
//! (`discord_pins`), older or newer, since the locators were checked on
//! those builds. Where FourCord can download the pinned build, the offer to
//! (`discord_prompt`) takes the warning's place.

use std::{
   cmp::Ordering,
   time::Duration,
};

use phoenix_runtime::update::Channel;

use crate::{
   discord_pins,
   notices::{
      self,
      Notice,
      NoticeAction,
   },
};

/// Discord's warning yellow.
const WARNING: u32 = 0xFFF0_B232;

/// Compares the running Discord with the tested builds and shows a notice
/// when it is none of them. Blocks on the network, so it runs off Discord's
/// threads.
pub fn check() {
   #[cfg(target_os = "linux")]
   record_appimage();
   // Prerelease asks for its own pin, whatever stable offered before.
   if crate::channel_gate::on_prerelease() {
      crate::channel_gate::check_on_start();
      return;
   }
   #[cfg(any(windows, target_os = "linux"))]
   if crate::discord_update::offer_on_start() {
      return;
   }
   let Some(installed) = installed() else {
      log::info!("discord version: cannot read this Discord's version");
      return;
   };
   let pins = match discord_pins::last().map_or_else(discord_pins::fetch, Ok) {
      Ok(pins) => pins,
      Err(err) => {
         log::info!("discord version check: {err}");
         return;
      },
   };
   if pins.is_tested(&installed) {
      return;
   }
   let Some(supported) = pins.tested().first().map(|&version| version.to_owned()) else {
      return;
   };
   // FourCord can put the tested build in place of this one, older or newer.
   #[cfg(any(windows, target_os = "linux"))]
   let installable = pins.pin.filter(|_| crate::discord_update::can_download());
   #[cfg(not(any(windows, target_os = "linux")))]
   let installable: Option<discord_pins::Pin> = None;
   let order = compare(&installed, &supported);
   // A build stable isn't tested with yet may be prerelease's.
   let prerelease = order == Some(Ordering::Greater)
      && discord_pins::fetch_for(Channel::Prerelease).is_ok_and(|pins| pins.is_tested(&installed));
   let (title, advice) = wording(order, prerelease, installable.is_some(), &supported);
   log::warn!("discord version: running {installed}, supported {supported}");
   if dismissed(&supported) {
      return;
   }
   let body = format!("Çalışan sürüm {installed}, FourCord {supported} ile test edildi. {advice}");
   let actions = actions(prerelease, installable.as_ref(), supported);
   // Stays until closed, and comes back each start until it is dismissed.
   let notice = Notice {
      source: "FourCord".to_owned(),
      title: title.to_owned(),
      body: Some(body.clone()),
      accent: Some(WARNING),
      duration: None,
      pressable: false,
      picture: None,
      actions,
   };
   // This runs at startup, which can beat the banner hook.
   if notices::show_when_ready(notice, Duration::from_secs(60)).is_none() {
      phoenix_ui_desktop::notify(title, Some(&body));
   }
}

/// The banner's title and advice for a Discord `order` against the tested
/// build `supported`.
fn wording(
   order: Option<Ordering>,
   prerelease: bool,
   installable: bool,
   supported: &str,
) -> (&'static str, String) {
   match order {
      Some(Ordering::Greater) if prerelease => {
         (
            "Discord, FourCord Kararlı'nın desteklediğinden daha yeni",
            if installable {
               format!(
                  "FourCord Ön Sürüm bu derlemeyle test edildi. Ona geçin, ya da Kararlı'da \
                   kalmak için Discord {supported} sürümünü kurun."
               )
            } else {
               "FourCord Ön Sürüm bu derlemeyle test edildi. Her özelliği açık tutmak için ona \
                geçin."
                  .to_owned()
            },
         )
      },
      Some(Ordering::Less) => {
         (
            "Discord, FourCord'un desteklediğinden daha eski",
            if installable {
               format!("Güncellemek için Discord {supported} sürümünü kurun.")
            } else {
               "Discord'u güncelleyin.".to_owned()
            },
         )
      },
      Some(Ordering::Greater) => {
         (
            "Discord, FourCord'un desteklediğinden daha yeni",
            if installable {
               format!(
                  "Bu derlemede bazı özellikler çalışmayabilir. Test edilen sürüme dönmek için \
                   Discord {supported} sürümünü kurun."
               )
            } else {
               "Bu derlemede bazı özellikler çalışmayabilir.".to_owned()
            },
         )
      },
      Some(Ordering::Equal) | None => {
         (
            "Discord, FourCord'un desteklediği bir derleme değil",
            "Bazı özellikler çalışmayabilir.".to_owned(),
         )
      },
   }
}

/// Switch to Prerelease when it is tested with this build, Install where
/// FourCord can put the tested build in place, and Don't show again.
fn actions(
   prerelease: bool,
   installable: Option<&discord_pins::Pin>,
   supported: String,
) -> Vec<NoticeAction> {
   let mut actions = Vec::new();
   if prerelease {
      actions.push(NoticeAction::new(
         "Ön Sürüme Geç",
         true,
         crate::channel_gate::switch_to_prerelease,
      ));
   }
   #[cfg(any(windows, target_os = "linux"))]
   if let Some(pin) = installable.cloned() {
      let label = format!("{} Kur", pin.version);
      actions.push(NoticeAction::new(&label, !prerelease, move || install(pin.clone())));
   }
   #[cfg(not(any(windows, target_os = "linux")))]
   let _ = installable;
   actions.push(NoticeAction::new("Bir daha gösterme", false, move || {
      dismiss(&supported);
   }));
   actions
}

/// In FourCord's home, the tested build whose banner was dismissed for good.
const DISMISSED: &str = "discord-build-notice.dismissed";

fn dismissed(supported: &str) -> bool {
   phoenix_runtime::state().is_some_and(|state| {
      std::fs::read_to_string(state.home.join(DISMISSED)).is_ok_and(|text| text.trim() == supported)
   })
}

fn dismiss(supported: &str) {
   if let Some(state) = phoenix_runtime::state()
      && let Err(err) = std::fs::write(state.home.join(DISMISSED), supported)
   {
      log::info!("discord version: {DISMISSED}: {err}");
   }
}

/// Stages `pin` in the launcher's `manual` slot, which installs it on the
/// next restart even over a newer Discord.
#[cfg(any(windows, target_os = "linux"))]
fn install(pin: discord_pins::Pin) {
   use crate::discord_update;
   crate::discord_prompt::follow();
   if !discord_update::download_distro(discord_update::Distro::replacing(pin)) {
      phoenix_ui_desktop::toast("A Discord download is already running.");
   }
}

/// Records the `AppImage`'s build for the launcher, which can't read it from
/// inside the image: `<size>-<mtime> <build>` (`stat -c %s-%Y`), so a
/// replaced image never passes for this one.
#[cfg(target_os = "linux")]
fn record_appimage() {
   use std::time::UNIX_EPOCH;

   let Some(image) = std::env::var_os("APPIMAGE") else {
      return;
   };
   let (Some(build), Some(state)) = (appimage_version(), phoenix_runtime::state()) else {
      return;
   };
   let Some(stamp) = std::fs::metadata(&image).ok().and_then(|meta| {
      let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
      Some(format!("{}-{}", meta.len(), modified.as_secs()))
   }) else {
      return;
   };
   let line = format!("{stamp} {build}\n");
   let path = state.home.join("discord-build");
   if std::fs::read_to_string(&path).ok().as_deref() != Some(line.as_str())
      && let Err(err) = std::fs::write(&path, line)
   {
      log::info!("discord version: {}: {err}", path.display());
   }
}

/// Discord's channel for the running install, from its folder name.
#[cfg(any(windows, target_os = "linux"))]
fn running_channel() -> &'static str {
   let exe = std::env::current_exe().unwrap_or_default();
   let path = exe.to_string_lossy().to_ascii_lowercase();
   if path.contains("discordcanary") {
      "canary"
   } else if path.contains("discordptb") {
      "ptb"
   } else if path.contains("discorddevelopment") {
      "development"
   } else {
      "stable"
   }
}

/// In FourCord's home, the newest build the user was told about.
#[cfg(any(windows, target_os = "linux"))]
const NOTIFIED: &str = "phoenix-update.notified";
/// In FourCord's home, the build that ran last.
#[cfg(any(windows, target_os = "linux"))]
const LAST_RUN: &str = "phoenix-version.seen";

#[cfg(any(windows, target_os = "linux"))]
fn home_file(name: &str) -> Option<std::path::PathBuf> {
   phoenix_runtime::state().map(|state| state.home.join(name))
}

/// Tells the user when Discord's updater has a newer Phoenix build than the
/// running one, once per new build, and when a build Phoenix updated itself to
/// leaves FourCord patches failing. Blocks on the network, so it runs off
/// Discord's threads, and a failed lookup is only logged: it never stops
/// Discord or FourCord from starting.
#[cfg(any(windows, target_os = "linux"))]
pub fn check_latest() {
   let Some(installed) = installed() else {
      return;
   };
   notify_if_behind(&installed);
   warn_if_unsupported_after_update(&installed);
}

#[cfg(any(windows, target_os = "linux"))]
fn notify_if_behind(installed: &str) {
   let latest = match crate::discord_update::latest_version(running_channel()) {
      Ok(latest) => latest,
      Err(err) => {
         log::info!("discord latest build: {err}");
         return;
      },
   };
   if compare(installed, &latest) != Some(Ordering::Less) {
      return;
   }
   if home_file(NOTIFIED)
      .and_then(|path| std::fs::read_to_string(path).ok())
      .is_some_and(|told| told.trim() == latest)
   {
      return;
   }
   let title = "Discord Phoenix güncellemesi var";
   let body = format!("v{installed} → v{latest}");
   log::info!("discord latest build: {installed} -> {latest}");
   phoenix_ui_desktop::notify(title, Some(&body));
   let notice = Notice {
      source: "FourCord".to_owned(),
      title: title.to_owned(),
      body: Some(body),
      accent: Some(WARNING),
      duration: None,
      pressable: false,
      picture: None,
      actions: Vec::new(),
   };
   // Banners can't draw until the overlay hook is in, which a startup check
   // can beat.
   let _ = notices::show_when_ready(notice, Duration::from_secs(60));
   if let Some(path) = home_file(NOTIFIED)
      && let Err(err) = std::fs::write(&path, &latest)
   {
      log::info!("discord latest build: {}: {err}", path.display());
   }
}

/// After Phoenix updated itself, waits for FourCord's locators to settle and
/// says so when some of its patches don't fit the new build, which FourCord
/// then runs without rather than crashing Discord.
#[cfg(any(windows, target_os = "linux"))]
fn warn_if_unsupported_after_update(installed: &str) {
   let Some(path) = home_file(LAST_RUN) else {
      return;
   };
   let before = std::fs::read_to_string(&path).ok();
   if before.as_deref().map(str::trim) == Some(installed) {
      return;
   }
   if let Err(err) = std::fs::write(&path, installed) {
      log::info!("discord version: {}: {err}", path.display());
   }
   // Nothing to compare with on the first run.
   if before.is_none() {
      return;
   }
   std::thread::sleep(Duration::from_secs(45));
   let failed = crate::health::snapshot().feature_failures().len();
   if failed == 0 {
      return;
   }
   let title = "Bu Phoenix sürümü henüz desteklenmiyor";
   let body = format!(
      "Discord v{installed} sürümüne güncellendi ve {failed} FourCord yaması çalışmıyor. \
       Bu özellikler kapalı kalacak; FourCord güncellemesini bekleyin."
   );
   log::warn!("discord version: {installed} after an update: {failed} patches failed");
   phoenix_ui_desktop::notify(title, Some(&body));
   let notice = Notice {
      source: "FourCord".to_owned(),
      title: title.to_owned(),
      body: Some(body),
      accent: Some(WARNING),
      duration: None,
      pressable: false,
      picture: None,
      actions: Vec::new(),
   };
   let _ = notices::show_when_ready(notice, Duration::from_secs(60));
}

/// Orders dotted versions part by part, `None` when either is not one.
fn compare(installed: &str, supported: &str) -> Option<Ordering> {
   let parts = |version: &str| {
      version
         .split('.')
         .map(|part| part.parse::<u32>().ok())
         .collect::<Option<Vec<_>>>()
   };
   Some(parts(installed)?.cmp(&parts(supported)?))
}

/// The `AppImage`'s version, from the desktop entry its runtime mounts at
/// `APPDIR`, the version `scripts/install-discord.sh` recorded, or the one a
/// distribution's package sets in `FOURCORD_DISCORD_VERSION`.
#[cfg(target_os = "linux")]
pub fn installed() -> Option<String> {
   appimage_version()
      .or_else(crate::discord_update::managed_version)
      .or_else(|| {
         std::env::var("FOURCORD_DISCORD_VERSION")
            .ok()
            .filter(|version| !version.is_empty())
      })
}

#[cfg(target_os = "linux")]
fn appimage_version() -> Option<String> {
   let dir = std::env::var_os("APPDIR")?;
   std::fs::read_dir(dir)
      .ok()?
      .flatten()
      .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "desktop"))
      .find_map(|entry| {
         std::fs::read_to_string(entry.path())
            .ok()?
            .lines()
            .find_map(|line| {
               line
                  .strip_prefix("X-AppImage-Version=")
                  .map(|version| version.trim().to_owned())
            })
      })
}

/// The exe's version, from its version resource's `FileVersion` string.
#[cfg(windows)]
pub fn installed() -> Option<String> {
   let exe = std::env::current_exe().ok()?;
   crate::version_info::of(&exe).map(|version| crate::version_info::display(&version))
}

/// Phoenix stores the release and build number in its app bundle.
#[cfg(target_os = "macos")]
pub fn installed() -> Option<String> {
   #[derive(serde::Deserialize)]
   struct Bundle {
      #[serde(rename = "CFBundleShortVersionString")]
      release: String,
      #[serde(rename = "CFBundleVersion")]
      build:   String,
   }

   let exe = std::env::current_exe().ok()?;
   let plist = exe.parent()?.parent()?.join("Info.plist");
   let output = std::process::Command::new("/usr/bin/plutil")
      .args(["-convert", "json", "-o", "-", "--"])
      .arg(plist)
      .output()
      .ok()?;
   if !output.status.success() {
      return None;
   }
   let bundle: Bundle = serde_json::from_slice(&output.stdout).ok()?;
   // Package 2.0.2 and later carry the whole version in the build number
   // (2.0.100825 in both), as `fourcord-macos.sh` reads it too.
   Some(if bundle.build.contains('.') {
      bundle.build
   } else {
      format!("{}.{}", bundle.release, bundle.build)
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn orders_versions() {
      assert_eq!(compare("0.1.0.2229", "0.1.0.2334"), Some(Ordering::Less));
      assert_eq!(compare("0.1.0.2334", "0.1.0.2334"), Some(Ordering::Equal));
      assert_eq!(compare("0.1.1.0", "0.1.0.2334"), Some(Ordering::Greater));
      assert_eq!(compare("2.0.100825", "0.1.0.2498"), Some(Ordering::Greater));
      assert_eq!(compare("2.0.131072", "2.0.100825"), Some(Ordering::Greater));
      assert_eq!(compare("0.1.0-dev", "0.1.0.2334"), None);
   }
}
