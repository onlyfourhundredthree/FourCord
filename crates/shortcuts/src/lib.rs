//! Discord's own Start Menu, Desktop and taskbar shortcuts pointed at the
//! FourCord launcher, shared by the launcher (`crates/inject`), which routes
//! them on every start and gives them back on uninstall, and the runtime
//! (`crates/runtime-desktop`), which routes them again from inside Discord:
//! Discord's updater writes them back to its own stub, and until the launcher
//! next runs they would start Discord without FourCord.
//!
//! Standard library only; the shell's `IShellLinkW` is reached through COM.

#![cfg(windows)]

#[path = "../../inject/src/channel.rs"]
pub mod channel;
pub mod install;
pub mod links;
pub mod start;
#[path = "../../inject/src/version_info.rs"]
#[allow(dead_code, reason = "shared with the launcher, which also shows versions")]
mod version_info;

use std::path::Path;

/// Left beside the launcher while FourCord is being removed.
const UNINSTALL_MARKER: &str = "uninstalling";

/// Whether two paths name the same file, as Windows compares them.
#[must_use]
pub fn same_path(left: &Path, right: &Path) -> bool {
   left.as_os_str().eq_ignore_ascii_case(right.as_os_str())
}

/// Whether FourCord is being or has been removed: `launcher` is gone or the
/// uninstaller left its marker beside it. Nothing is routed then, so the
/// shortcuts it gave back stay Discord's.
#[must_use]
pub fn uninstalling(launcher: &Path) -> bool {
   !launcher.is_file() || launcher.with_file_name(UNINSTALL_MARKER).exists()
}
