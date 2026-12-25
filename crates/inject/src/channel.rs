//! Discord's own Stable, PTB and Canary installs on Windows, shared by the
//! launcher (through `crates/shortcuts`), `crates/loader` and
//! `crates/runtime-desktop` (which include this file), so all three pick the
//! same install and the same FourCord home.
//!
//! Discord's updater unpacks each build into `<root>\phoenix-<version>` beside
//! `<root>\Update.exe`, and Phoenix keeps that install's data in
//! `<root>-PhoenixData` beside it, or in `<root>\phoenix` on older builds.

use std::path::{
   Path,
   PathBuf,
};

/// Prefix of the build folders Discord's updater unpacks.
const BUILD_PREFIX: &str = "phoenix-";

/// The version in a build folder's name, `phoenix-2.0.101223`.
pub fn build_version(name: &str) -> Option<Vec<u32>> {
   name
      .strip_prefix(BUILD_PREFIX)?
      .split('.')
      .map(|part| part.parse().ok())
      .collect()
}

/// The channel install holding `build` when Discord's updater manages it.
/// The versioned name and the updater beside it mark one, so a lone folder
/// named like a build is not one.
pub fn root(build: &Path) -> Option<&Path> {
   build_version(build.file_name()?.to_str()?)?;
   build
      .parent()
      .filter(|root| root.join("Update.exe").is_file())
}

/// Phoenix's data folder for `build`, the parent of FourCord's home.
///
/// Newer Phoenix builds keep their data in `<root>-PhoenixData` beside the
/// install (`%LOCALAPPDATA%\Discord-PhoenixData`) and, on every start, move an
/// old `<root>\phoenix` folder into it, setting aside what clashes as
/// `<root>-PhoenixData.unmerged`. So the new folder wins whenever it exists:
/// a home in the old one would be moved away under FourCord each start.
pub fn data_dir(build: &Path) -> Option<PathBuf> {
   let root = root(build)?;
   Some(data_dir_in(root))
}

/// [`data_dir`] for the channel install `root`.
fn data_dir_in(root: &Path) -> PathBuf {
   let moved = root.file_name().and_then(|name| {
      let mut name = name.to_os_string();
      name.push("-PhoenixData");
      Some(root.parent()?.join(name))
   });
   moved
      .filter(|dir| dir.is_dir())
      .unwrap_or_else(|| root.join("phoenix"))
}

#[cfg(test)]
mod data_dir_tests {
   use super::data_dir_in;

   #[test]
   fn the_new_data_folder_wins_once_phoenix_made_it() {
      let local = std::env::temp_dir().join(format!("fourcord-data-dir-{}", std::process::id()));
      let root = local.join("DiscordCanary");
      std::fs::create_dir_all(root.join("phoenix")).unwrap();
      assert_eq!(data_dir_in(&root), root.join("phoenix"));
      std::fs::create_dir_all(local.join("DiscordCanary-PhoenixData")).unwrap();
      assert_eq!(data_dir_in(&root), local.join("DiscordCanary-PhoenixData"));
      let _ = std::fs::remove_dir_all(&local);
   }
}
