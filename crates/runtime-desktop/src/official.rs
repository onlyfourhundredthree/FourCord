//! Switching FourCord's own plugins (`phoenix_runtime::official`) and
//! approved community plugins (`phoenix_runtime::community`) on and off.
//! Nothing is downloaded until a plugin is first switched on: an official one
//! then comes from the FourCord site (or the copy
//! built into this loader offline), a community one from the maintainers'
//! approved list after the user allows what it reaches, each checked against
//! its listed SHA-256. After that it stays installed and the switch only turns
//! it on and off.

pub use phoenix_runtime::official::{
   Official,
   find,
   list,
};
use phoenix_runtime::community;

/// Turns plugin `id` on or off, installing it first when it was never
/// switched on. The install runs off Discord's UI thread.
pub fn set_enabled(id: &str, on: bool) {
   let installed = phoenix_runtime::plugins()
      .iter()
      .any(|plugin| plugin.name == id && plugin.installed);
   if installed || !on {
      phoenix_runtime::set_enabled(id, on);
      return;
   }
   if let Some(official) = find(id) {
      std::thread::spawn(move || install(&official));
   } else if let Some(entry) = community::find(id) {
      std::thread::spawn(move || install_community(&entry));
   }
}

fn install(official: &Official) {
   let result = phoenix_runtime::official::install(&official.id);
   announce(
      &official.id,
      &phoenix_runtime::official::translated_name(official),
      result,
   );
}

/// Asks the user to allow what community plugin `entry` reaches, then
/// installs the reviewed file.
fn install_community(entry: &community::Entry) {
   let reach = entry.reach();
   if !reach.is_empty() && !community::ask(entry, &reach, false) {
      log::info!("fourcord: {} not allowed, left off", entry.id);
      crate::settings::refresh();
      return;
   }
   announce(&entry.id, &entry.name, community::install(&entry.id));
}

fn announce(
   id: &str,
   name: &str,
   result: Result<phoenix_runtime::installer::Installed, phoenix_runtime::Error>,
) {
   match result {
      Ok(installed) => {
         log::info!("fourcord: installed {installed}");
         phoenix_runtime::set_enabled(id, true);
         phoenix_ui_desktop::toast(&phoenix_runtime::i18n::tf("{} açıldı", &[&name]));
      },
      Err(err) => {
         log::warn!("fourcord: install {id}: {err}");
         phoenix_ui_desktop::toast(&phoenix_runtime::i18n::tf("{} açılamadı: {}", &[&name, &err]));
      },
   }
   crate::settings::refresh();
}
