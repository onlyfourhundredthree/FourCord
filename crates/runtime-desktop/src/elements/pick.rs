//! The debug shell's pick mode: the next click in Discord's main window picks
//! the smallest container under it, which is then painted over as a chosen
//! row is, and added to the recorded paths so the Elements tree shows it.
//!
//! While a pick is armed the quad paint hook goes in, and each quad painted
//! is kept, in paint order, with the ID path on the window's stack: GPUI
//! paints a container's quads under its own ID and its children's under
//! theirs. The click picks the path of the last quad painted under it, the
//! topmost, as a browser hit-tests: not the smallest union of a path's
//! quads, since every message row (any repeated element) shares one path
//! and the union of its instances covers places none of them paints (live
//! 102170 picked a `.. reveal el el el el` that was not under the click).
//!
//! On Windows the click is taken by `phoenix_ui_desktop`'s message hook on
//! Discord's UI thread before GPUI sees it, and lands in [`picked`] there.
//! The debug shell's poll of `/themes/elements` then reads the outcome.

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
   },
   sync::{
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use crate::elements::{
   FOUND,
   MOST_SEEN,
   OFF,
   Recorded,
   SEEN,
   light_instance,
   path::DEEPEST,
   recorded,
};

/// A rect, `[left, top, right, bottom]` in GPUI's logical pixels.
type Rect = [f32; 4];

/// A quad painted while a pick was armed.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hit {
   rect:     Rect,
   /// None for a quad with a fill, hit anywhere inside; for one with only a
   /// border, its inside, which the border goes around and is not hit. GPUI
   /// paints a box's border as its own quad after its children, so a border
   /// counted as filled would cover every child.
   inner:    Option<Rect>,
   /// Its path's number in [`Painted::paths`].
   path:     u32,
   /// Which instance of the path painted it, [`path::Stack::instance`]:
   /// sibling rows (voice channels) share a path, and the pick lights only
   /// the one clicked.
   ///
   /// [`path::Stack::instance`]: crate::elements::path::Stack::instance
   instance: u64,
}

impl Hit {
   fn holds(&self, [x, y]: [f32; 2]) -> bool {
      let within = |rect: &Rect| rect[0] <= x && x < rect[2] && rect[1] <= y && y < rect[3];
      within(&self.rect) && !self.inner.as_ref().is_some_and(within)
   }
}

/// A [`Hit`]'s identity: its path's number and instance, and its rects' bits.
type HitKey = (u32, u64, [u32; 4], Option<[u32; 4]>);

/// What was painted since the pick was armed: each ID path, root first, by
/// number, and the quads, in the order each was first painted.
///
/// A quad painted again keeps its first place. Arming repaints the whole
/// window once, but a later frame repaints only the views that changed (a
/// hover is enough): GPUI replays a cached view's primitives without calling
/// `paint_quad`, so such a frame paints the window's backgrounds again and
/// not the cached content over them. Taken as new, those backgrounds would
/// be the topmost everywhere.
#[derive(Debug, Default)]
struct Painted {
   paths: BTreeMap<Vec<Box<[u8]>>, u32>,
   seen:  BTreeSet<HitKey>,
   hits:  Vec<Hit>,
}

impl Painted {
   const fn new() -> Self {
      Self {
         paths: BTreeMap::new(),
         seen:  BTreeSet::new(),
         hits:  Vec::new(),
      }
   }

   /// Keeps a quad painted under `names` by its instance `instance`, unless
   /// it was painted already, or [`MOST_HITS`] quads or [`MOST_BOUNDS`] paths
   /// are kept.
   fn add(&mut self, names: &[Box<[u8]>], instance: u64, rect: Rect, inner: Option<Rect>) {
      if self.hits.len() >= MOST_HITS {
         return;
      }
      let path = if let Some(&path) = self.paths.get(names) {
         path
      } else if self.paths.len() < MOST_BOUNDS {
         #[expect(clippy::cast_possible_truncation, reason = "below MOST_BOUNDS")]
         let path = self.paths.len() as u32;
         self.paths.insert(names.to_vec(), path);
         path
      } else {
         return;
      };
      let key = (path, instance, rect.map(f32::to_bits), inner.map(|inner| inner.map(f32::to_bits)));
      if self.seen.insert(key) {
         self.hits.push(Hit { rect, inner, path, instance });
      }
   }

   /// The quad a click at `at` picks, and its path: the topmost under it (the
   /// last painted), or the smallest quad under it lying wholly inside that
   /// one. A quad covering a smaller one painted before it is a background
   /// painted again: live 102170 (06:37) picked the theme's full-window
   /// `GradientBackground`, which a later frame painted again over the chat
   /// it replayed from cache, at DPI 96, so not a scaling miss. A popover
   /// painted last over part of a row keeps the pick, as it does not hold
   /// the row's whole quad.
   fn topmost(&self, at: [f32; 2]) -> Option<(&Hit, &Vec<Box<[u8]>>)> {
      let top = self.hits.iter().rev().find(|hit| hit.holds(at))?;
      let area = |rect: &Rect| (rect[2] - rect[0]) * (rect[3] - rect[1]);
      let inside = |rect: &Rect| {
         top.rect[0] <= rect[0] && top.rect[1] <= rect[1] && rect[2] <= top.rect[2] && rect[3] <= top.rect[3]
      };
      // Latest first, so of two the same size the later painted wins.
      let hit = self
         .hits
         .iter()
         .rev()
         .filter(|hit| hit.holds(at) && inside(&hit.rect))
         .fold(top, |best, hit| if area(&hit.rect) < area(&best.rect) { hit } else { best });
      let path = self.paths.iter().find(|&(_, &path)| path == hit.path)?.0;
      Some((hit, path))
   }

   /// How many quads were painted under path `path`, and their union.
   fn union(&self, path: u32) -> (usize, Rect) {
      self.hits.iter().filter(|hit| hit.path == path).fold(
         (0, [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY]),
         |(count, had), hit| {
            let rect = hit.rect;
            (count + 1, [had[0].min(rect[0]), had[1].min(rect[1]), had[2].max(rect[2]), had[3].max(rect[3])])
         },
      )
   }

   /// How many instances painted under path `path`: 1 when nothing on its
   /// stack tells them apart, which then all light.
   fn instances(&self, path: u32) -> usize {
      self.hits.iter().filter(|hit| hit.path == path).map(|hit| hit.instance).collect::<BTreeSet<_>>().len()
   }
}

/// Whether a pick is armed.
static PICKING: AtomicBool = AtomicBool::new(false);
/// When the armed pick was armed.
static ARMED_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// How long a pick stays armed without a click, the same as
/// `phoenix_ui_desktop`'s, so a forgotten one stops recording bounds.
const PICK_TIMEOUT: Duration = Duration::from_secs(30);
/// How many picks have landed, so the debug shell tells a new one apart.
static PICKS: AtomicU64 = AtomicU64::new(0);
/// What the last pick landed on, if anything.
static PICKED: Mutex<Option<Vec<String>>> = Mutex::new(None);
/// The quads painted since the pick was armed.
static PAINTED: Mutex<Painted> = Mutex::new(Painted::new());
/// How many paths a pick keeps quads for: some IDs carry a number.
const MOST_BOUNDS: usize = 8192;
/// How many quads a pick keeps, the first painted: a quad painted again is
/// not kept twice.
const MOST_HITS: usize = 1 << 16;
/// The quads painted since the pick was armed, for the log: all of them,
/// those without a size, and those under an ID stack without a name.
static QUADS: AtomicU64 = AtomicU64::new(0);
static UNSIZED: AtomicU64 = AtomicU64::new(0);
static NAMELESS: AtomicU64 = AtomicU64::new(0);
/// Whether the armed pick already let one click go by that found nothing
/// painted, which it does once.
static RETRIED: AtomicBool = AtomicBool::new(false);
/// Whether the next flush puts the quad paint hook in again and redraws
/// everything, for a pick whose click found nothing painted.
static REDRAW: AtomicBool = AtomicBool::new(false);
/// Whether a flush put the quad paint hook in for the armed pick, so a click
/// that found nothing painted can tell a hook that never went in from quads
/// painted under no ID.
static HOOKED: AtomicBool = AtomicBool::new(false);

/// What the quad paint hook saw while a pick was armed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Tally {
   quads:    u64,
   sizeless: u64,
   nameless: u64,
}

impl Tally {
   /// Takes the counts, which start again from zero.
   fn take() -> Self {
      Self {
         quads:    QUADS.swap(0, Ordering::AcqRel),
         sizeless: UNSIZED.swap(0, Ordering::AcqRel),
         nameless: NAMELESS.swap(0, Ordering::AcqRel),
      }
   }

   /// The log line of a pick whose bounds hold `paths` paths.
   fn line(self, paths: usize) -> String {
      format!(
         "pick: recorded {paths} paths in {} quads ({} without a size, {} under no ID name)",
         self.quads, self.sizeless, self.nameless,
      )
   }
}

/// Whether the next flush must put the quad paint hook in again and redraw
/// everything. Takes the request.
pub(super) fn take_redraw() -> bool {
   REDRAW.swap(false, Ordering::AcqRel)
}

/// Logs where the quad paint hook stands after a flush that armed or
/// disarmed a pick, or retried one.
pub(super) fn synced(picking: bool, hooked: bool) {
   HOOKED.store(picking && hooked, Ordering::Release);
   log::info!(
      "pick: {}, the quad paint hook is {}",
      if picking { "armed" } else { "off" },
      if hooked { "in" } else { "out" },
   );
}

/// Whether a pick is armed and not yet timed out, which needs the quad paint
/// hook. Called per quad painted, so it only reads.
pub(super) fn picking() -> bool {
   PICKING.load(Ordering::Acquire) && !expired(*ARMED_AT.lock().unwrap_or_else(PoisonError::into_inner), Instant::now())
}

/// Whether a pick armed at `armed_at` has timed out by `now`.
fn expired(armed_at: Option<Instant>, now: Instant) -> bool {
   armed_at.is_some_and(|at| now.saturating_duration_since(at) >= PICK_TIMEOUT)
}

/// How many picks landed, and on what the last one did. Disarms a pick that
/// timed out first, so the debug shell's poll sees it is no longer picking.
pub(super) fn picks() -> (u64, Option<Vec<String>>) {
   if PICKING.load(Ordering::Acquire) && !picking() && PICKING.swap(false, Ordering::AcqRel) {
      let paths = std::mem::take(&mut *PAINTED.lock().unwrap_or_else(PoisonError::into_inner)).paths.len();
      log::info!("devtools: pick timed out; {}", Tally::take().line(paths));
      #[cfg(windows)]
      phoenix_ui_desktop::pick_click(false);
      wake();
   }
   (
      PICKS.load(Ordering::Acquire),
      PICKED.lock().unwrap_or_else(PoisonError::into_inner).clone(),
   )
}

/// Arms a pick, or disarms it. Only on Windows, and while element rules can
/// hook this build. The hook goes in or out at the next flush.
pub fn pick(on: bool) -> Recorded {
   let on = on
      && cfg!(windows)
      && FOUND.get().is_some()
      && OFF.lock().unwrap_or_else(PoisonError::into_inner).is_none();
   *PAINTED.lock().unwrap_or_else(PoisonError::into_inner) = Painted::new();
   let _ = Tally::take();
   RETRIED.store(false, Ordering::Release);
   HOOKED.store(false, Ordering::Release);
   *ARMED_AT.lock().unwrap_or_else(PoisonError::into_inner) = on.then(Instant::now);
   PICKING.store(on, Ordering::Release);
   #[cfg(windows)]
   {
      phoenix_ui_desktop::set_pick_handler(picked);
      phoenix_ui_desktop::pick_click(on);
   }
   log::info!(
      "pick: {} by the debug shell; the next Discord frame puts the quad paint hook {}",
      if on { "arm requested" } else { "disarm requested" },
      if on { "in" } else { "out" },
   );
   wake();
   recorded()
}

/// Asks for the flush that puts the quad paint hook in or out, and for the
/// frame that paints with it. Live 102170 (14:56) never ran the flush from
/// the Workspace's overlays render, which a forced redraw alone does not
/// re-run while Discord sits idle, so every click found 0 painted paths: the
/// flush now runs on the UI thread at once, and the overlays get a full
/// invalidation on top.
fn wake() {
   crate::elements::flush_soon();
   crate::modal::overlays_changed();
}

/// Why a click found no painted bounds, for the log: the hook never went in
/// (no frame ran the flush since the pick was armed), it went in but no
/// frame painted, or every quad painted was unsized or under no ID name,
/// which the paint-time ID stack would need a layout-time join for.
const fn why_empty(hooked: bool, tally: Tally) -> &'static str {
   if !hooked {
      "the quad paint hook never went in: no Discord frame ran the flush since the pick was armed"
   } else if tally.quads == 0 {
      "the quad paint hook was in but no quad was painted: no frame was painted again since"
   } else if tally.sizeless.saturating_add(tally.nameless) >= tally.quads {
      "every quad painted had no size or an empty ID stack: paint-time IDs are not readable on this build"
   } else {
      "the bounds recorded were dropped before the click"
   }
}

/// Where the armed pick's click landed, or none when Esc called it off. On
/// Discord's UI thread, outside GPUI's dispatch.
#[cfg_attr(not(windows), expect(dead_code, reason = "only Windows takes the click"))]
fn picked(at: Option<[f32; 2]>) {
   PICKING.store(false, Ordering::Release);
   let painted = std::mem::take(&mut *PAINTED.lock().unwrap_or_else(PoisonError::into_inner));
   let tally = Tally::take();
   let hooked = HOOKED.load(Ordering::Acquire);
   log::info!("{}", tally.line(painted.paths.len()));
   if painted.hits.is_empty() && at.is_some() {
      log::warn!("pick: nothing painted was recorded: {}", why_empty(hooked, tally));
   }
   let Some(at) = at else {
      log::info!("devtools: pick called off");
      wake();
      return;
   };
   // Nothing painted was seen: the hook went in after the last frame, or no
   // frame was painted since. The click is let go once, the pick stays armed
   // (its timeout running on), and the next flush hooks and redraws again.
   if painted.hits.is_empty() && !RETRIED.swap(true, Ordering::AcqRel) && picking_again() {
      log::info!(
         "devtools: picked at {:.0},{:.0} before anything painted was recorded; click again",
         at[0],
         at[1],
      );
      return;
   }
   let topmost = painted.topmost(at);
   let path = topmost.map(|(_, path)| {
      path
         .iter()
         .map(|name| String::from_utf8_lossy(name).into_owned())
         .collect::<Vec<_>>()
   });
   log::info!("{}", hit_line(&painted, topmost.map(|(hit, _)| hit)));
   log::info!(
      "devtools: picked at {:.0},{:.0} of {} painted paths: {}",
      at[0],
      at[1],
      painted.paths.len(),
      path.as_ref().map_or_else(|| "nothing".to_owned(), |path| path.join(" ")),
   );
   // The tree selects the picked path as its row: it gets one even past
   // `MOST_SEEN`, since a full recording would otherwise leave it out.
   if let Some(path) = &path {
      let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
      if !seen.contains_key(path) && seen.len() <= MOST_SEEN {
         seen.insert(path.clone(), 0);
      }
   }
   PICKED.lock().unwrap_or_else(PoisonError::into_inner).clone_from(&path);
   // Lit before the count moves, so the debug shell's poll that sees the new
   // pick (its last while picking) already has the row to select. Only the
   // instance hit: its siblings share the path (live 102170 o4 lit every
   // voice channel for one clicked).
   if path.is_some() {
      light_instance(path, topmost.map(|(hit, _)| hit.instance));
   } else {
      wake();
   }
   PICKS.fetch_add(1, Ordering::AcqRel);
}

/// Arms the pick again for one more click, unless it timed out meanwhile,
/// and asks the next flush to put the quad paint hook in and redraw. Whether
/// it did.
#[cfg_attr(not(windows), expect(dead_code, reason = "only Windows takes the click"))]
fn picking_again() -> bool {
   PICKING.store(true, Ordering::Release);
   if !picking() {
      PICKING.store(false, Ordering::Release);
      return false;
   }
   REDRAW.store(true, Ordering::Release);
   #[cfg(windows)]
   phoenix_ui_desktop::pick_click(true);
   wake();
   true
}

/// Grows the bounds of each ID path on the window's stack by the quad
/// Discord paints, while a pick is armed.
///
/// # Safety
/// `window` is the live `Window` painting, and `quad` null or the
/// `&PaintQuad` it paints, of the shape the locator read.
pub(super) unsafe fn quad(window: usize, quad: usize) {
   let Some(found) = FOUND.get() else {
      return;
   };
   if quad == 0 {
      return;
   }
   QUADS.fetch_add(1, Ordering::Relaxed);
   let shape = &found.paints.shape;
   // SAFETY: the caller's quad, whose `Bounds<Pixels>` (origin, then size,
   // four `f32`s) the locator found at `shape.bounds` and checked fits
   // within its `shape.bytes`.
   let [left, top, width, height] =
      unsafe { (quad as *const u8).add(shape.bounds).cast::<[f32; 4]>().read_unaligned() };
   if !(left.is_finite() && top.is_finite() && width > 0.0 && height > 0.0 && width.is_finite() && height.is_finite()) {
      UNSIZED.fetch_add(1, Ordering::Relaxed);
      return;
   }
   // SAFETY: the caller's window, being painted.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      NAMELESS.fetch_add(1, Ordering::Relaxed);
      return;
   };
   let names = stack.names(0).take(DEEPEST).map(Box::from).collect::<Vec<_>>();
   if names.is_empty() {
      NAMELESS.fetch_add(1, Ordering::Relaxed);
      return;
   }
   let read = |at: usize| {
      // SAFETY: four `f32`s of the caller's quad at `at`, which the locator
      // found and checked lie within its `shape.bytes` (`QuadShape::fits`).
      unsafe { (quad as *const u8).add(at).cast::<[f32; 4]>().read_unaligned() }
   };
   // SAFETY: the background's tag word, at `shape.background` within the
   // quad's `shape.bytes`, as above.
   let tag = unsafe { (quad as *const u8).add(shape.background).cast::<u32>().read_unaligned() };
   // A gradient or pattern (a tag past solid's) or a solid color with alpha
   // fills; the same test the box rules use.
   let filled = tag != 0 || read(shape.solid())[3] > 0.0;
   // `Edges`: top, right, bottom, left.
   let [over, right, under, left_edge] =
      read(shape.border_widths).map(|width| if width.is_finite() { width.max(0.0) } else { 0.0 });
   let rect = [left, top, left + width, top + height];
   let inner = (!filled).then_some([rect[0] + left_edge, rect[1] + over, rect[2] - right, rect[3] - under]);
   if inner.is_some() && over + right + under + left_edge <= 0.0 {
      // Neither filled nor bordered: paints nothing a click lands on.
      return;
   }
   PAINTED.lock().unwrap_or_else(PoisonError::into_inner).add(&names, stack.instance(), rect, inner);
}

/// The diagnostic line of a click: the quad it hit, filled or a border,
/// and how many quads its path painted, with their union, which the old
/// smallest-union pick went by.
fn hit_line(painted: &Painted, hit: Option<&Hit>) -> String {
   let Some(hit) = hit else {
      return format!("pick: no quad of the {} kept holds the click", painted.hits.len());
   };
   let (count, union) = painted.union(hit.path);
   let instances = painted.instances(hit.path);
   format!(
      "pick: hit quad [{:.1}, {:.1}, {:.1}, {:.1}] ({}) of {} kept; its path painted {count} quads, their union \
       [{:.1}, {:.1}, {:.1}, {:.1}], in {instances} instance(s); lit: instance {:#018x}{}",
      hit.rect[0],
      hit.rect[1],
      hit.rect[2],
      hit.rect[3],
      if hit.inner.is_some() { "border" } else { "filled" },
      painted.hits.len(),
      union[0],
      union[1],
      union[2],
      union[3],
      hit.instance,
      if instances > 1 || count <= 1 {
         ""
      } else {
         " (no numbered ID tells them apart: every instance lights)"
      },
   )
}

#[cfg(test)]
mod tests {
   use super::*;

   fn names(path: &[&str]) -> Vec<Box<[u8]>> {
      path.iter().map(|name| Box::from(name.as_bytes())).collect()
   }

   fn picked(painted: &Painted, at: [f32; 2]) -> Option<Vec<Box<[u8]>>> {
      painted.topmost(at).map(|(_, path)| path.clone())
   }

   /// A quad painted by a path's only instance.
   fn add(painted: &mut Painted, names: &[Box<[u8]>], rect: Rect, inner: Option<Rect>) {
      painted.add(names, 0, rect, inner);
   }

   #[test]
   fn a_click_picks_the_instance_it_hit_of_siblings_sharing_a_path() {
      // Live 102170 o4: voice channels share a path; one click lit them all.
      let mut painted = Painted::new();
      let row = names(&["guild", "channels", "voice-channel"]);
      painted.add(&names(&["guild", "channels"]), 0, [72.0, 400.0, 330.0, 800.0], None);
      for (instance, top) in [(11, 498.0), (12, 541.0), (13, 584.0)] {
         painted.add(&row, instance, [72.0, top, 330.0, top + 43.0], None);
      }
      let (hit, path) = painted.topmost([100.0, 560.0]).expect("a hit");
      assert_eq!((path, hit.instance, hit.rect), (&row, 12, [72.0, 541.0, 330.0, 584.0]));
      assert_eq!(painted.instances(hit.path), 3);
      let line = hit_line(&painted, Some(hit));
      assert!(line.contains("[72.0, 541.0, 330.0, 584.0]") && line.contains("in 3 instance(s)"), "{line}");
      // The same rect painted by two instances is kept for each.
      painted.add(&row, 14, [72.0, 541.0, 330.0, 584.0], None);
      assert_eq!(painted.topmost([100.0, 560.0]).map(|(hit, _)| hit.instance), Some(14));
   }

   #[test]
   fn siblings_nothing_tells_apart_are_one_instance() {
      let mut painted = Painted::new();
      let row = names(&["guild", "voice-channel"]);
      add(&mut painted, &row, [0.0, 0.0, 10.0, 10.0], None);
      add(&mut painted, &row, [0.0, 10.0, 10.0, 20.0], None);
      let (hit, _) = painted.topmost([5.0, 15.0]).expect("a hit");
      assert_eq!(painted.instances(hit.path), 1);
      assert!(hit_line(&painted, Some(hit)).contains("every instance lights"));
   }

   #[test]
   fn the_topmost_quad_under_the_point_is_picked() {
      let mut painted = Painted::new();
      add(&mut painted,&names(&["app"]), [0.0, 0.0, 100.0, 100.0], None);
      add(&mut painted,&names(&["app", "chat"]), [10.0, 10.0, 60.0, 60.0], None);
      add(&mut painted,&names(&["app", "chat", "row"]), [10.0, 10.0, 60.0, 20.0], None);
      // A popover over the chat, painted last, though bigger than the row.
      add(&mut painted,&names(&["layer", "popover"]), [50.0, 0.0, 90.0, 40.0], None);
      assert_eq!(picked(&painted, [15.0, 15.0]), Some(names(&["app", "chat", "row"])));
      assert_eq!(picked(&painted, [15.0, 40.0]), Some(names(&["app", "chat"])));
      assert_eq!(picked(&painted, [55.0, 15.0]), Some(names(&["layer", "popover"])));
      assert_eq!(picked(&painted, [90.0, 90.0]), Some(names(&["app"])));
      assert_eq!(picked(&painted, [200.0, 5.0]), None);
   }

   #[test]
   fn rows_sharing_a_path_are_not_one_union() {
      // Live 102170: every message row's parts share a path, and the union
      // of two rows' small part covered the row between them.
      let mut painted = Painted::new();
      let part = names(&["chat", "row", "reveal"]);
      add(&mut painted,&names(&["chat", "row"]), [0.0, 0.0, 100.0, 90.0], None);
      add(&mut painted,&part, [0.0, 0.0, 10.0, 10.0], None);
      add(&mut painted,&part, [0.0, 80.0, 10.0, 90.0], None);
      assert_eq!(picked(&painted, [5.0, 45.0]), Some(names(&["chat", "row"])));
      assert_eq!(picked(&painted, [5.0, 85.0]), Some(part.clone()));
      let (count, union) = painted.union(painted.topmost([5.0, 85.0]).map(|(hit, _)| hit.path).unwrap_or(9));
      assert_eq!((count, union), (2, [0.0, 0.0, 10.0, 90.0]));
   }

   #[test]
   fn a_border_is_hit_on_the_border_only() {
      let mut painted = Painted::new();
      add(&mut painted,&names(&["pane"]), [0.0, 0.0, 100.0, 100.0], None);
      add(&mut painted,&names(&["pane", "item"]), [10.0, 10.0, 90.0, 90.0], None);
      // The pane's border, painted after its children.
      add(&mut painted,&names(&["pane"]), [0.0, 0.0, 100.0, 100.0], Some([1.0, 1.0, 99.0, 99.0]));
      assert_eq!(picked(&painted, [50.0, 50.0]), Some(names(&["pane", "item"])));
      assert_eq!(picked(&painted, [0.5, 50.0]), Some(names(&["pane"])));
   }

   #[test]
   fn a_quad_painted_again_keeps_its_place() {
      // A later frame that repaints only what changed paints the background
      // again but replays the cached content over it without a quad.
      let mut painted = Painted::new();
      add(&mut painted,&names(&["app"]), [0.0, 0.0, 100.0, 100.0], None);
      add(&mut painted,&names(&["app", "row"]), [0.0, 0.0, 100.0, 10.0], None);
      add(&mut painted,&names(&["app"]), [0.0, 0.0, 100.0, 100.0], None);
      assert_eq!(painted.hits.len(), 2);
      assert_eq!(picked(&painted, [5.0, 5.0]), Some(names(&["app", "row"])));
   }

   #[test]
   fn a_background_painted_over_content_does_not_take_the_pick() {
      // Live 102170: a frame after the chat's painted the theme's background
      // again, last, over all of it.
      let mut painted = Painted::new();
      add(&mut painted,&names(&["app", "chat", "row"]), [400.0, 800.0, 1900.0, 900.0], None);
      add(&mut painted,&names(&["app", "chat", "row", "name"]), [800.0, 840.0, 900.0, 860.0], None);
      add(&mut painted,&names(&["app", "SurfaceFill", "GradientBackground"]), [338.0, 29.0, 1920.0, 1032.0], None);
      assert_eq!(picked(&painted, [882.0, 855.0]), Some(names(&["app", "chat", "row", "name"])));
      assert_eq!(picked(&painted, [500.0, 855.0]), Some(names(&["app", "chat", "row"])));
      assert_eq!(picked(&painted, [500.0, 100.0]), Some(names(&["app", "SurfaceFill", "GradientBackground"])));
   }

   #[test]
   fn a_forgotten_pick_times_out() {
      let at = Instant::now();
      assert!(!expired(None, at));
      assert!(!expired(Some(at), at + PICK_TIMEOUT - Duration::from_millis(1)));
      assert!(expired(Some(at), at + PICK_TIMEOUT));
      // A clock read before the arm (another thread's `now`) is not expired.
      assert!(!expired(Some(at + Duration::from_secs(1)), at));
   }

   #[test]
   fn a_click_that_found_nothing_says_why() {
      let tally = |quads, sizeless, nameless| {
         Tally {
            quads,
            sizeless,
            nameless,
         }
      };
      assert!(why_empty(false, tally(0, 0, 0)).contains("never went in"));
      assert!(why_empty(true, tally(0, 0, 0)).contains("no quad was painted"));
      assert!(why_empty(true, tally(9, 4, 5)).contains("empty ID stack"));
      assert!(why_empty(true, tally(9, 0, 9)).contains("empty ID stack"));
   }

   #[test]
   fn the_log_says_what_the_quads_came_to() {
      let tally = Tally {
         quads:    12,
         sizeless: 2,
         nameless: 3,
      };
      assert_eq!(
         tally.line(7),
         "pick: recorded 7 paths in 12 quads (2 without a size, 3 under no ID name)"
      );
   }

}
