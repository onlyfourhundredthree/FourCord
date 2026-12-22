//! Icons plugins draw right of a profile's badges
//! (`phoenix.ui.addProfileBadgeDecoration`).
//!
//! The element layout hook ([`crate::elements`]) finds the first container
//! Discord lays out under the `profile-badges` ID, the badge row's host on the
//! profile popout and the full profile, and adds one row as its last child,
//! placed absolutely with its left edge on the container's right edge: it sits
//! on the badges' line, outside their box, and takes no room in it. Whose
//! profile it is comes from the profile Discord fetched last. Plugins render on
//! a worker thread and what they return is kept per user, so the layout never
//! waits on them.

use std::{
   collections::HashMap,
   sync::{
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use crate::gpui::{
   self,
   Piece,
   RawAnyElement,
};

/// The ID Discord gives the badge row's host on the profile popout and the
/// full profile, in every build from 2.0.101505 to 2.0.102086.
pub const BADGES_ID: &[u8] = b"profile-badges";

/// One icon (or text) with its tooltip.
#[derive(Clone)]
pub struct Item {
   pub piece:   Piece,
   pub tooltip: Option<String>,
}

/// What one plugin's decoration drew for one user.
#[derive(Clone)]
struct Drawn {
   id:       u64,
   priority: i32,
   items:    Vec<Item>,
}

/// Users whose decorations are kept before all are asked again.
const MAX_CACHE_ENTRIES: usize = 256;
/// Items drawn per user, across plugins.
const MAX_ITEMS: usize = 16;
/// The text size the icons follow, in px at 100% zoom, as Discord's badges.
const ITEM_PX: f32 = 15.0;
const ALIGN_CENTER: u8 = 4;
/// `Position::Absolute`.
const POSITION_ABSOLUTE: u8 = 1;

/// How many decorations plugins added.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
/// What the plugins returned per user, in priority order.
static CACHE: LazyLock<Mutex<HashMap<u64, Vec<Drawn>>>> = LazyLock::new(Mutex::default);
/// Bumped whenever the cache is dropped, so what was rendered before is not
/// kept.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static WORKER: OnceLock<mpsc::Sender<u64>> = OnceLock::new();
/// Held while the worker starts, so two threads never start one each.
static STARTING: Mutex<()> = Mutex::new(());

/// Whether a plugin added a decoration, so the layout hook looks for badges.
pub fn wanted() -> bool {
   ACTIVE.load(Ordering::Acquire) > 0
}

/// Notes how many decorations plugins added, putting the layout hook in or
/// out.
pub fn set_active_count(count: usize) {
   let was = ACTIVE.swap(count, Ordering::AcqRel);
   if (was == 0) != (count == 0) {
      // The layout hook goes in or out with the next theme flush.
      crate::mana_theme::request_apply();
   }
}

/// The user whose profile is open now: the one Discord fetched a profile of
/// last.
pub fn current() -> Option<u64> {
   phoenix_runtime::badges::last_profile_user()
}

/// Where the cache stands, read before a render so [`store`] drops what was
/// rendered before the cache was.
pub fn generation() -> u64 {
   GENERATION.load(Ordering::Acquire)
}

/// Drops what was drawn for every user, or `user`, so the plugins are asked
/// again, and redraws when that profile may be open.
pub fn clear(user: Option<u64>) {
   let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
   GENERATION.fetch_add(1, Ordering::AcqRel);
   let held = if let Some(user) = user {
      cache.remove(&user).is_some()
   } else {
      let any = !cache.is_empty();
      cache.clear();
      any
   };
   drop(cache);
   if held || user.is_none_or(|user| current() == Some(user)) {
      crate::accessories::invalidate_discord_windows();
   }
}

/// Keeps `items` for `user` from decoration `id`, or takes that decoration
/// away there when there are none, unless the cache was dropped since
/// `generation`. Redraws when that profile is open.
pub fn store(user: u64, id: u64, priority: i32, items: Vec<Item>, generation: u64) {
   let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
   if GENERATION.load(Ordering::Acquire) != generation {
      return;
   }
   let Some(drawn) = cache.get_mut(&user) else {
      return;
   };
   drawn.retain(|held| held.id != id);
   if !items.is_empty() {
      drawn.push(Drawn { id, priority, items });
      drawn.sort_by_key(|held| held.priority);
   }
   drop(cache);
   if current() == Some(user) {
      crate::accessories::invalidate_discord_windows();
   }
}

/// What the plugins returned for `user`, with the decoration each item came
/// from, asking them when it is unknown.
fn lookup(user: u64) -> Vec<(u64, Item)> {
   let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(drawn) = cache.get(&user) {
      return drawn
         .iter()
         .flat_map(|held| held.items.iter().map(|item| (held.id, item.clone())))
         .take(MAX_ITEMS)
         .collect();
   }
   if cache.len() >= MAX_CACHE_ENTRIES {
      cache.clear();
   }
   // What renders lands in this entry as it comes.
   cache.insert(user, Vec::new());
   drop(cache);
   if worker().is_none_or(|tx| tx.send(user).is_err()) {
      // Nothing renders it, so a later lookup asks again.
      CACHE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .remove(&user);
   }
   Vec::new()
}

/// The thread plugins render on, started the first time it is needed and
/// kept only once it runs, so a failed start is tried again.
fn worker() -> Option<&'static mpsc::Sender<u64>> {
   if let Some(tx) = WORKER.get() {
      return Some(tx);
   }
   let _starting = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(tx) = WORKER.get() {
      return Some(tx);
   }
   let (tx, rx) = mpsc::channel::<u64>();
   match std::thread::Builder::new()
      .name("fourcord-badge-row".to_owned())
      .spawn(move || {
         while let Ok(user) = rx.recv() {
            if let Some(engine) = phoenix_runtime::engine() {
               crate::js::ui::render_badge_decorations(&engine, user);
            }
         }
      }) {
      Ok(_) => Some(WORKER.get_or_init(|| tx)),
      Err(err) => {
         log::warn!("profile badge decorations: no thread to render them on: {err}");
         None
      },
   }
}

/// The row to put last in the badge row's container of the profile open now,
/// or `None` while nothing draws there.
pub fn element() -> Option<RawAnyElement> {
   let user = current()?;
   let items = lookup(user);
   if items.is_empty() {
      return None;
   }
   let mut row = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      // Right of the container, on its line, whatever its height.
      s.length(s.at.inset[3], gpui::fraction(1.0));
      s.length(s.at.inset[0], gpui::gpui_px(0.0));
      s.length(s.at.size[1], gpui::W_FULL);
      s.set(s.at.align_items, ALIGN_CENTER);
      s.lengths(&s.at.gap, gpui::zoomed(4.0));
      s.length(s.at.padding[3], gpui::zoomed(6.0));
   });
   for (index, (id, item)) in items.iter().enumerate() {
      let Some(cell) = gpui::pieces_row(std::slice::from_ref(&item.piece), ITEM_PX) else {
         continue;
      };
      let element = match &item.tooltip {
         // The tooltip's element is named from a small set: the decoration
         // and the item's place in the row.
         Some(tooltip) => {
            crate::composer::buttons::with_tooltip(
               cell,
               (id << 4) | u64::try_from(index).unwrap_or(0),
               tooltip,
               "fourcord-badge-row",
            )
         },
         None => gpui::div_any(cell),
      };
      if let Some(mut element) = element {
         gpui::push_any(&mut row, &mut element);
      }
   }
   gpui::div_any(row)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn item(text: &str) -> Item {
      Item {
         piece:   Piece {
            text:  text.to_owned(),
            color: None,
            icons: Vec::new(),
         },
         tooltip: None,
      }
   }

   #[test]
   fn keeps_renders_in_priority_order_and_drops_stale_ones() {
      let user = 0x0BAD_9E00;
      CACHE.lock().unwrap().insert(user, Vec::new());
      let generation = generation();
      store(user, 2, 5, vec![item("late")], generation);
      store(user, 1, -1, vec![item("early")], generation);
      let drawn = lookup(user)
         .into_iter()
         .map(|(id, item)| (id, item.piece.text))
         .collect::<Vec<_>>();
      assert_eq!(drawn, [(1, "early".to_owned()), (2, "late".to_owned())]);
      // A render from before the cache was dropped is not kept.
      GENERATION.fetch_add(1, Ordering::AcqRel);
      CACHE.lock().unwrap().insert(user, Vec::new());
      store(user, 3, 0, vec![item("stale")], generation);
      assert!(lookup(user).is_empty());
   }
}
