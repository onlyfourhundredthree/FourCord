//! Icons plugins draw right of a profile's badges
//! (`phoenix.ui.addProfileBadgeDecoration`).
//!
//! The element layout hook ([`crate::elements`]) finds the first container
//! Discord lays out under the `profile-badges` ID, the badge row's host on the
//! profile popout and the full profile, and adds one row as its last child,
//! placed absolutely with its left edge on the container's right edge: it sits
//! on the badges' line, outside their box, and takes no room in it.
//! Decorations with `fullProfile: "name"` go last in the row holding the
//! display name ([`NAME_ROW_ID`]) instead, in its flow, on every profile where
//! that row is found; where it is not, they stay by the badges. On 2.0.102170
//! the badge row is the first `Div` under `Hosted<…profile_badges::RowMsg>`
//! and the name is `profile-open-name` ([`is_row_msg_host`], [`OPEN_NAME_ID`]).
//! Whose profile it is comes from its `profile-open-username-<id>` ID where it
//! has one, else from the profile Discord fetched last. Plugins render on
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
   time::{
      Duration,
      Instant,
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

/// A host string next to the profile card's `profile-name` and
/// `profile-app-tag` on 2.0.102170, where no `profile-badges` container was
/// found laid out on any profile (no badge row line in that run's log):
/// taken as the badge row's host there. Unverified against a live layout.
pub const BADGE_ROW_TARGET_ID: &[u8] = b"badge-row-target";

/// Whether an ID stack entry named `name` hosts a profile's badge row. The
/// outer one of the two claims it, so a row never goes in twice.
pub fn is_badges_host(name: &[u8]) -> bool {
   name == BADGES_ID || name == BADGE_ROW_TARGET_ID || is_row_msg_host(name)
}

/// Whether `name` is 2.0.102170's badge row host, as its log named it on the
/// popout: `discord_desktop_profile_view::nav::profile::pronouns::Hosted<discord_desktop_profile::features_ui::profile_badges::RowMsg>`,
/// whose first `Div` is the row. Taken by its `Hosted<…profile_badges::RowMsg>`
/// part, as [`crate::profile_section::is_roles_host`] takes the role list's.
pub fn is_row_msg_host(name: &[u8]) -> bool {
   const HOSTED: &[u8] = b"Hosted<";
   const ROW: &[u8] = b"profile_badges::RowMsg>";
   name.ends_with(ROW) && name.windows(HOSTED.len()).any(|part| part == HOSTED)
}

/// The clickable around the display name on 2.0.102170's popout, holding
/// `SelectableAtom > DisplayName > profile-name` ([`NAME_TEXT_ID`]).
pub const OPEN_NAME_ID: &[u8] = b"profile-open-name";

/// The display name's own `Div` inside [`OPEN_NAME_ID`] on 2.0.102170.
pub const NAME_TEXT_ID: &[u8] = b"profile-name";

/// The start of the username's ID on 2.0.102170's popout,
/// `profile-open-username-<user id>`: whose profile it is.
const USERNAME_PREFIX: &[u8] = b"profile-open-username-";

/// The user id in a `profile-open-username-<id>` ID.
pub fn username_user(name: &[u8]) -> Option<u64> {
   let digits = name.strip_prefix(USERNAME_PREFIX)?;
   if digits.is_empty() || digits.len() > 20 {
      return None;
   }
   digits.iter().try_fold(0_u64, |id, &byte| {
      byte.is_ascii_digit().then_some(())?;
      id.checked_mul(10)?.checked_add(u64::from(byte - b'0'))
   })
}

/// How long the user a profile's username ID named stays the one shown: the
/// username lays out in every frame its profile does, so a frame or two.
const SEEN_HELD: Duration = Duration::from_millis(1500);

/// Which profile a `Div` is in, by the innermost profile ID over it: a
/// profile's username, name row and badge row share it, so two profiles
/// showing at once (a popout over the DM side profile) each get their own
/// user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Root {
   Full,
   Side,
   Popout,
}

/// One profile's user, as its username ID named it.
#[derive(Clone, Copy)]
struct Seen {
   window: usize,
   root:   Option<Root>,
   user:   u64,
   when:   Instant,
}

/// Profiles [`SEEN`] tells apart at once: a popout, a side profile and a full
/// profile, with one to spare.
const SEEN_SLOTS: usize = 4;

/// By window and [`Root`], the user a profile's username ID named last, and
/// when.
static SEEN: Mutex<[Option<Seen>; SEEN_SLOTS]> = Mutex::new([None; SEEN_SLOTS]);

/// How long before a new user is noted for one profile the last one must
/// have been, for it to redraw: two profiles in one frame that share a slot
/// (no [`Root`] found) take turns well within it, so they never redraw each
/// other on and on.
const SEEN_SWITCH: Duration = Duration::from_millis(250);

/// Notes that the profile `root` in `window` shows `user`, by its username's
/// ID. Whether that is another user than the one noted for it before, noted a
/// while ago, so the profile redraws with that user's decorations.
pub fn note_profile_user(window: usize, root: Option<Root>, user: u64) -> bool {
   let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
   let now = Instant::now();
   let at = seen
      .iter()
      .position(|slot| slot.is_some_and(|slot| slot.window == window && slot.root == root));
   let changed = at
      .and_then(|at| seen[at])
      .is_none_or(|held| held.user != user && held.when.elapsed() >= SEEN_SWITCH);
   // Its own slot, else a free or stale one, else the oldest.
   let at = at.unwrap_or_else(|| {
      seen
         .iter()
         .position(|slot| slot.is_none_or(|slot| slot.when.elapsed() >= SEEN_HELD))
         .unwrap_or_else(|| {
            (0..SEEN_SLOTS)
               .min_by_key(|&at| seen[at].map(|slot| slot.when))
               .unwrap_or(0)
         })
   });
   seen[at] = Some(Seen { window, root, user, when: now });
   changed
}

/// The user a profile's username ID named just now: the profile `root` in
/// `window` (else the last one in `window`) when `window` is given, else the
/// last one anywhere.
fn seen_user(window: Option<(usize, Option<Root>)>) -> Option<u64> {
   let seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
   let last = |wanted: &dyn Fn(&Seen) -> bool| {
      seen
         .iter()
         .flatten()
         .filter(|slot| slot.when.elapsed() < SEEN_HELD && wanted(slot))
         .max_by_key(|slot| slot.when)
         .map(|slot| slot.user)
   };
   match window {
      Some((window, root)) => last(&|slot| slot.window == window && slot.root == root)
         .or_else(|| last(&|slot| slot.window == window)),
      None => last(&|_| true),
   }
}

/// Whether a profile's username ID named `user` just now, in any profile.
fn seen_any(user: u64) -> bool {
   SEEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .flatten()
      .any(|slot| slot.user == user && slot.when.elapsed() < SEEN_HELD)
}

/// The user whose profile `root` shows in `window`: the one its username's
/// ID named (else another profile's in `window`), or else [`current`].
pub fn current_in(window: usize, root: Option<Root>) -> Option<u64> {
   seen_user(Some((window, root))).or_else(current)
}

/// Whether `user`'s profile may be open: a username ID named them just now,
/// or Discord fetched their profile last.
fn maybe_shown(user: u64) -> bool {
   seen_any(user) || current() == Some(user)
}

/// One icon (or text) with its tooltip.
#[derive(Clone)]
pub struct Item {
   pub piece:   Piece,
   pub tooltip: Option<String>,
}

/// The ID of the row holding the big display name on the full profile
/// (`profile_info_embed.rs`), a host string on 2.0.101989.
pub const NAME_ROW_ID: &[u8] = b"profile-embed-display-name-row";

/// Where a row of decorations goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
   /// Right of the badge box: every decoration, but the `fullProfile: "name"`
   /// ones while the profile's display name row draws them (`by_name`).
   /// `inline` puts them in the row's flow, after the badges (2.0.102170's
   /// `RowMsg` row, whose box may be as wide as the profile), rather than
   /// absolutely right of the box.
   Badges { by_name: bool, inline: bool },
   /// Right after the display name, `fullProfile: "name"`, on any profile
   /// whose name row is found.
   Name,
}

impl Spot {
   /// Whether a decoration drawn by the name (`at_name`) goes here.
   const fn takes(self, at_name: bool) -> bool {
      match self {
         Self::Badges { by_name, .. } => !(by_name && at_name),
         Self::Name => at_name,
      }
   }

   /// Whether the row goes in its container's flow.
   const fn inline(self) -> bool {
      matches!(self, Self::Name | Self::Badges { inline: true, .. })
   }
}

/// How long the name row having drawn a user's decorations keeps them off the
/// badges: a profile lays out every frame it is shown, the name before the
/// badges, so this only has to outlast a frame or two.
const NAME_HELD: Duration = Duration::from_millis(1500);

/// The window and user whose name row last drew decorations, and when.
static NAME_DRAWN: Mutex<Option<(usize, u64, Instant)>> = Mutex::new(None);

/// Notes that the name row in `window` drew `user`'s name decorations.
pub fn note_name_drawn(window: usize, user: u64) {
   *NAME_DRAWN.lock().unwrap_or_else(PoisonError::into_inner) = Some((window, user, Instant::now()));
}

/// Whether the name row in `window` drew `user`'s name decorations just now,
/// so the badges leave them out. Otherwise they go by the badges, so they never
/// vanish from both.
pub fn name_drawn(window: usize, user: u64) -> bool {
   NAME_DRAWN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .is_some_and(|(at, held, when)| at == window && held == user && when.elapsed() < NAME_HELD)
}

/// What one plugin's decoration drew for one user.
#[derive(Clone)]
struct Drawn {
   id:       u64,
   priority: i32,
   /// `fullProfile: "name"`.
   at_name:  bool,
   items:    Vec<Item>,
}

/// Users whose decorations are kept before all are asked again.
const MAX_CACHE_ENTRIES: usize = 256;
/// Items drawn per user, across plugins.
const MAX_ITEMS: usize = 16;
/// The text size the icons follow, in px at 100% zoom, as Discord's badges.
const ITEM_PX: f32 = 15.0;
/// [`ITEM_PX`] by the full profile's display name, which is larger.
const NAME_ITEM_PX: f32 = 18.0;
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
   if was != count {
      // A few lines a session: says whether the layout hook looks for
      // profiles at all, which the placement lines alone can't.
      log::info!("profile badge decorations: {count} added by plugins");
   }
   if (was == 0) != (count == 0) {
      // The layout hook goes in or out with the next theme flush.
      crate::mana_theme::request_apply();
   }
}

/// The user whose profile is open now: the one a profile's username ID named
/// just now (2.0.102170), else the one Discord fetched a profile of last.
pub fn current() -> Option<u64> {
   seen_user(None).or_else(phoenix_runtime::badges::last_profile_user)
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
   if held || user.is_none_or(maybe_shown) {
      crate::accessories::invalidate_discord_windows();
   }
}

/// Keeps `items` for `user` from decoration `id`, drawn by the full profile's
/// name when `at_name`, or takes that decoration away there when there are
/// none, unless the cache was dropped since `generation`. Redraws when that
/// profile is open.
pub fn store(user: u64, id: u64, priority: i32, at_name: bool, items: Vec<Item>, generation: u64) {
   let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
   if GENERATION.load(Ordering::Acquire) != generation {
      return;
   }
   let Some(drawn) = cache.get_mut(&user) else {
      return;
   };
   drawn.retain(|held| held.id != id);
   if !items.is_empty() {
      drawn.push(Drawn { id, priority, at_name, items });
      drawn.sort_by_key(|held| held.priority);
   }
   drop(cache);
   if maybe_shown(user) {
      crate::accessories::invalidate_discord_windows();
   }
}

/// What the plugins returned for `user` that goes at `spot`, with the
/// decoration each item came from, asking them when it is unknown.
fn lookup(user: u64, spot: Spot) -> Vec<(u64, Item)> {
   let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(drawn) = cache.get(&user) {
      return drawn
         .iter()
         .filter(|held| spot.takes(held.at_name))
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

/// The row to put last in the container at `spot` of `user`'s profile, or
/// `None` while nothing draws there. By the badges it is placed absolutely,
/// right of the container, unless `inline`; by the name (and inline) it
/// follows the container's other children in its flow and does not shrink.
pub fn element(user: u64, spot: Spot) -> Option<RawAnyElement> {
   let items = lookup(user, spot);
   if items.is_empty() {
      return None;
   }
   let mut row = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut row, |s| {
      if spot.inline() {
         s.float(s.at.flex_shrink, 0.0);
      } else {
         s.set(s.at.position, POSITION_ABSOLUTE);
         // Right of the container, on its line, whatever its height.
         s.length(s.at.inset[3], gpui::fraction(1.0));
         s.length(s.at.inset[0], gpui::gpui_px(0.0));
         s.length(s.at.size[1], gpui::W_FULL);
      }
      s.set(s.at.align_items, ALIGN_CENTER);
      s.lengths(&s.at.gap, gpui::zoomed(4.0));
      s.length(s.at.padding[3], gpui::zoomed(6.0));
   });
   let px = if spot == Spot::Name { NAME_ITEM_PX } else { ITEM_PX };
   for (index, (id, item)) in items.iter().enumerate() {
      let Some(cell) = gpui::pieces_row(std::slice::from_ref(&item.piece), px) else {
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

   /// Held by the tests that read [`GENERATION`], which one of them bumps.
   static SERIAL: Mutex<()> = Mutex::new(());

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
   fn two_profiles_in_one_window_keep_their_own_users() {
      let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
      let window = 0x5EE0_0001;
      assert!(note_profile_user(window, Some(Root::Side), 11));
      assert!(note_profile_user(window, Some(Root::Popout), 22));
      // Each frame lays both out again: neither redraws the other.
      assert!(!note_profile_user(window, Some(Root::Side), 11));
      assert!(!note_profile_user(window, Some(Root::Popout), 22));
      assert_eq!(current_in(window, Some(Root::Side)), Some(11));
      assert_eq!(current_in(window, Some(Root::Popout)), Some(22));
      // A profile whose username has not laid out yet gets the window's last.
      assert_eq!(current_in(window, Some(Root::Full)), Some(22));
      *SEEN.lock().unwrap() = [None; SEEN_SLOTS];
   }

   #[test]
   fn keeps_renders_in_priority_order_and_drops_stale_ones() {
      let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
      let user = 0x0BAD_9E00;
      CACHE.lock().unwrap().insert(user, Vec::new());
      let generation = generation();
      store(user, 2, 5, false, vec![item("late")], generation);
      store(user, 1, -1, false, vec![item("early")], generation);
      let drawn = lookup(user, Spot::Badges { by_name: false, inline: false })
         .into_iter()
         .map(|(id, item)| (id, item.piece.text))
         .collect::<Vec<_>>();
      assert_eq!(drawn, [(1, "early".to_owned()), (2, "late".to_owned())]);
      // A render from before the cache was dropped is not kept.
      GENERATION.fetch_add(1, Ordering::AcqRel);
      CACHE.lock().unwrap().insert(user, Vec::new());
      store(user, 3, 0, false, vec![item("stale")], generation);
      assert!(lookup(user, Spot::Badges { by_name: false, inline: false }).is_empty());
   }

   #[test]
   fn name_decorations_leave_the_badges_only_while_the_name_draws_them() {
      let _serial = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
      let user = 0x0BAD_9E01;
      CACHE.lock().unwrap().insert(user, Vec::new());
      let generation = generation();
      store(user, 1, 0, false, vec![item("badges")], generation);
      store(user, 2, 0, true, vec![item("name")], generation);
      let texts = |spot| {
         lookup(user, spot)
            .into_iter()
            .map(|(_, item)| item.piece.text)
            .collect::<Vec<_>>()
      };
      assert_eq!(texts(Spot::Badges { by_name: false, inline: false }), ["badges", "name"]);
      assert_eq!(texts(Spot::Badges { by_name: true, inline: true }), ["badges"]);
      assert_eq!(texts(Spot::Name), ["name"]);
      // Only the window and user whose name row drew them.
      assert!(!name_drawn(7, user));
      note_name_drawn(7, user);
      assert!(name_drawn(7, user));
      assert!(!name_drawn(8, user));
      assert!(!name_drawn(7, user + 1));
   }

   #[test]
   fn takes_102170_badge_host_and_username_ids() {
      assert!(is_badges_host(
         b"discord_desktop_profile_view::nav::profile::pronouns::Hosted<discord_desktop_profile::features_ui::profile_badges::RowMsg>"
      ));
      assert!(is_badges_host(BADGES_ID));
      assert!(is_badges_host(BADGE_ROW_TARGET_ID));
      for other in [
         &b"discord_desktop_profile_view::nav::profile::pronouns::Hosted<()>"[..],
         b"discord_desktop_profile_view::nav::profile::pronouns::Hosted<discord_desktop_profile_view::roles::RolesMsg>",
         b"profile_badges::RowMsg>",
         b"el",
      ] {
         assert!(!is_badges_host(other), "{}", String::from_utf8_lossy(other));
      }
      assert_eq!(username_user(b"profile-open-username-730033167414853724"), Some(730_033_167_414_853_724));
      assert_eq!(username_user(b"profile-open-username-"), None);
      assert_eq!(username_user(b"profile-open-username-12x"), None);
      assert_eq!(username_user(b"profile-open-username-99999999999999999999"), None);
      assert_eq!(username_user(b"profile-open-name"), None);
   }
}
