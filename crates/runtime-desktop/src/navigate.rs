//! `phoenix.navigation.transitionToGuild`: opens a server or channel the way
//! a `discord://` link does.
//!
//! Phoenix takes `--url -- discord://-/channels/<guild>/<channel>` on its
//! command line, and a second start hands the link to the running instance
//! through its single-instance hand-off, then exits; one the running instance
//! does not take exits too. FourCord starts this very executable directly, not
//! through its launcher, so the second start runs without FourCord, and its
//! links open in Phoenix's own deep link queue. The OS `discord://` handler is
//! not used: it may belong to the Electron client or to another channel.

use std::{
   process::Command,
   sync::{
      Mutex,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_runtime::{
   UiRefusal,
   navigation::Server,
};

/// The shortest time between two starts, so a plugin cannot flood the
/// machine with processes.
const MIN_GAP: Duration = Duration::from_millis(750);

static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// The `discord://` link to `channel` in `server`. Without a channel it opens
/// the server, or Home.
fn link(server: Server, channel: Option<u64>) -> String {
   let place = server.segment();
   match channel {
      Some(channel) => format!("discord://-/channels/{place}/{channel}"),
      None => format!("discord://-/channels/{place}"),
   }
}

/// Whether a start may go now, noting it when it may.
fn admit(last: &mut Option<Instant>, now: Instant) -> bool {
   if last.is_some_and(|at| now.saturating_duration_since(at) < MIN_GAP) {
      return false;
   }
   *last = Some(now);
   true
}

/// Opens `channel` in `server` in the front window.
pub fn open(server: Server, channel: Option<u64>) -> Result<(), UiRefusal> {
   if !admit(&mut LAST.lock().unwrap_or_else(PoisonError::into_inner), Instant::now()) {
      log::warn!("navigation: a link is already on its way, this one was dropped");
      return Err(UiRefusal::Failed);
   }
   let exe = std::env::current_exe().map_err(|err| {
      log::warn!("navigation: no executable path: {err}");
      UiRefusal::Failed
   })?;
   // Ids only, never shell text: `Command` passes each argument on its own.
   let mut command = Command::new(exe);
   command
      .args(["--url", "--", &link(server, channel)])
      // A second instance must hand the link over, never stay up.
      .env_remove("DISCORD_DESKTOP_MULTI_INSTANCE");
   match command.spawn() {
      Ok(_) => Ok(()),
      Err(err) => {
         log::warn!("navigation: could not hand the link over: {err}");
         Err(UiRefusal::Failed)
      },
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn links_name_the_server_or_the_dms() {
      assert_eq!(link(Server::Guild(1), Some(2)), "discord://-/channels/1/2");
      assert_eq!(link(Server::Guild(1), None), "discord://-/channels/1");
      assert_eq!(link(Server::Dms, Some(3)), "discord://-/channels/@me/3");
      assert_eq!(link(Server::Dms, None), "discord://-/channels/@me");
      assert_eq!(link(Server::Favorites, Some(4)), "discord://-/channels/@favorites/4");
   }

   #[test]
   fn starts_too_close_together_are_dropped() {
      let mut last = None;
      let now = Instant::now();
      assert!(admit(&mut last, now));
      assert!(!admit(&mut last, now + Duration::from_millis(100)));
      assert!(admit(&mut last, now + MIN_GAP));
   }
}
