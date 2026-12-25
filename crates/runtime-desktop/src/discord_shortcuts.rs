//! Discord's own shortcuts sent back through the launcher on every start.
//! Discord's updater writes them again (the Start Menu entry naming its
//! stub), and until the launcher next runs they would start Discord without
//! 4Cord. The launcher routes them the same way on its own starts
//! (`phoenix_shortcuts::links::route`, its `routed-shortcuts.txt` record).

use std::path::Path;

use phoenix_shortcuts::{
   install,
   links,
   same_path,
};

/// Routes this install's shortcuts on a thread of their own, since COM and
/// the shortcut files have no place on the start or UI thread.
pub fn route_soon() {
   if let Err(err) = std::thread::Builder::new()
      .name("fourcord-shortcuts".to_owned())
      .spawn(route)
   {
      log::warn!("shortcuts: {err}");
   }
}

fn route() {
   // A development loader leaves the user's shortcuts alone, as it leaves the
   // installed launcher.
   let Some(loader) = crate::managed::managed() else {
      return;
   };
   let launcher = loader.with_file_name("FourCord.exe");
   if phoenix_shortcuts::uninstalling(&launcher) {
      return;
   }
   let Some(app) = std::env::current_exe()
      .ok()
      .and_then(|exe| exe.parent().map(Path::to_path_buf))
   else {
      return;
   };
   // The launcher starts the install it saved, so another install's
   // shortcuts sent to it would start that one instead.
   let Some(home) = launcher.parent() else {
      return;
   };
   if !install::saved_app(home).is_some_and(|saved| {
      same_path(install::saved_path(&saved), install::saved_path(&app))
   }) {
      log::info!("shortcuts: left as they are, the launcher starts another install");
      return;
   }
   match links::route(&app, &launcher) {
      Ok(done) if done.failed == 0 => log::info!("shortcuts: re-routed {}", done.routed),
      Ok(done) => log::warn!(
         "shortcuts: re-routed {}, {} couldn't be saved",
         done.routed,
         done.failed
      ),
      Err(err) => log::warn!("shortcuts: couldn't re-route: {err}"),
   }
}
