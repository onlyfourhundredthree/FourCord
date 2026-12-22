//! Where the user is, for `phoenix.navigation`: the channel the front window
//! shows and its server.
//!
//! The platform reports each channel it draws with [`channel_shown`], which
//! only queues it, since it is called while the UI draws. A worker looks the
//! channel's server up in Phoenix's cache and tells the plugins'
//! `onChannelSelect` handlers.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
   mpsc,
};

/// A channel and the server it is in, `None` for a DM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
   pub guild:   Option<u64>,
   pub channel: u64,
}

/// Where `transitionToGuild` goes: a server, the DMs (`@me`) or Favorites
/// (`@favorites`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Server {
   Dms,
   Favorites,
   Guild(u64),
}

impl Server {
   /// The `/channels/<server>` segment of a Discord link.
   #[must_use]
   pub fn segment(self) -> String {
      match self {
         Self::Dms => "@me".to_owned(),
         Self::Favorites => "@favorites".to_owned(),
         Self::Guild(id) => id.to_string(),
      }
   }

   /// A `guildId` as plugins pass it: an id, `@me`, `@favorites`, or none for
   /// the DMs.
   #[must_use]
   pub fn parse(text: Option<&str>) -> Option<Self> {
      match text {
         None | Some("@me") => Some(Self::Dms),
         Some("@favorites") => Some(Self::Favorites),
         Some(id) => id.parse().ok().filter(|id| *id != 0).map(Self::Guild),
      }
   }
}

/// What the handlers were last told.
static CURRENT: Mutex<Option<Location>> = Mutex::new(None);

/// Notes that the front window shows `channel` now. Cheap enough for the UI
/// thread: the lookup and the handlers run on a worker.
pub fn channel_shown(channel: u64) {
   if channel != 0 {
      let _ = worker().send(channel);
   }
}

/// The channel the front window shows, once one was drawn, else the one
/// Phoenix saved as selected.
#[must_use]
pub fn current() -> Option<Location> {
   if let Some(known) = *CURRENT.lock().unwrap_or_else(PoisonError::into_inner) {
      return Some(known);
   }
   let channel = crate::platform()?.here().channel?.parse().ok()?;
   Some(Location {
      guild: guild_of(channel),
      channel,
   })
}

/// The location last settled by the worker, without touching the store: safe
/// on the UI thread every frame. `None` until a channel was drawn.
#[must_use]
pub fn cached() -> Option<Location> {
   *CURRENT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether Phoenix's cache holds `channel`, which the user can then open.
#[must_use]
pub fn channel_exists(channel: u64) -> bool {
   channel != 0
      && crate::state().is_some_and(|state| crate::store::channel_known(&state.files_dir(), channel))
}

fn guild_of(channel: u64) -> Option<u64> {
   crate::store::channel_guild(&crate::state()?.files_dir(), channel)
}

/// Settles `channel` into [`CURRENT`], and the location to tell the
/// handlers of when it changed.
fn settle(current: &mut Option<Location>, next: Location) -> Option<Location> {
   (*current != Some(next)).then(|| {
      *current = Some(next);
      next
   })
}

fn worker() -> &'static mpsc::Sender<u64> {
   static WORKER: OnceLock<mpsc::Sender<u64>> = OnceLock::new();
   WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<u64>();
      let _ = std::thread::Builder::new()
         .name("fourcord-navigation".to_owned())
         .spawn(move || {
            while let Ok(mut channel) = rx.recv() {
               // Channels passed through while a handler ran collapse into
               // the last one.
               while let Ok(next) = rx.try_recv() {
                  channel = next;
               }
               let next = Location {
                  guild: guild_of(channel),
                  channel,
               };
               let changed = settle(&mut CURRENT.lock().unwrap_or_else(PoisonError::into_inner), next);
               let Some(location) = changed else {
                  continue;
               };
               if let Some(host) = crate::wasm::host() {
                  host.channel_selected(location);
               }
               if let Some(engine) = crate::engine() {
                  engine.channel_selected(location);
               }
            }
         });
      tx
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn servers_parse_as_plugins_name_them() {
      assert_eq!(Server::parse(None), Some(Server::Dms));
      assert_eq!(Server::parse(Some("@me")), Some(Server::Dms));
      assert_eq!(Server::parse(Some("@favorites")), Some(Server::Favorites));
      assert_eq!(Server::parse(Some("42")), Some(Server::Guild(42)));
      assert_eq!(Server::parse(Some("0")), None);
      assert_eq!(Server::parse(Some("1 --x")), None);
      assert_eq!(Server::Favorites.segment(), "@favorites");
   }

   #[test]
   fn only_a_new_location_is_told() {
      let mut current = None;
      let here = Location {
         guild:   Some(1),
         channel: 2,
      };
      assert_eq!(settle(&mut current, here), Some(here));
      assert_eq!(settle(&mut current, here), None);
      let dm = Location {
         guild:   None,
         channel: 3,
      };
      assert_eq!(settle(&mut current, dm), Some(dm));
      assert_eq!(current, Some(dm));
   }
}
