//! The debug shell's pick mode: the next click in Discord's main window picks
//! the smallest container under it, which is then painted over as a chosen
//! row is, and added to the recorded paths so the Elements tree shows it.
//!
//! While a pick is armed the quad paint hook goes in, and each quad painted
//! grows the bounds of every ID path on the window's stack: GPUI paints a
//! container's quads under its own ID and its children's under theirs. Only
//! a container that paints a quad, or holds one that does, has bounds.
//!
//! On Windows the click is taken by `phoenix_ui_desktop`'s message hook on
//! Discord's UI thread before GPUI sees it, and lands in [`picked`] there.
//! The debug shell's poll of `/themes/elements` then reads the outcome.

use std::{
   collections::BTreeMap,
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
   light,
   path::DEEPEST,
   recorded,
};

/// The ID paths, root first, and what each painted: `[left, top, right,
/// bottom]` in GPUI's logical pixels.
type Bounds = BTreeMap<Vec<Box<[u8]>>, [f32; 4]>;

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
/// The bounds painted since the pick was armed.
static BOUNDS: Mutex<Bounds> = Mutex::new(BTreeMap::new());
/// How many paths a pick keeps bounds for: some IDs carry a number.
const MOST_BOUNDS: usize = 8192;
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
      let paths = std::mem::take(&mut *BOUNDS.lock().unwrap_or_else(PoisonError::into_inner)).len();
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
   BOUNDS.lock().unwrap_or_else(PoisonError::into_inner).clear();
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
/// frame that runs it. The flush runs only inside the Workspace's overlays
/// render, which a forced redraw alone does not re-run while Discord sits
/// idle (live 102170: an armed pick saw no flush until a click a minute
/// on, so the hook never went in and every click found 0 painted paths), so
/// the Workspace is notified too.
fn wake() {
   crate::mana_theme::request_apply();
   crate::modal::refresh_overlays();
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
   let bounds = std::mem::take(&mut *BOUNDS.lock().unwrap_or_else(PoisonError::into_inner));
   let tally = Tally::take();
   let hooked = HOOKED.load(Ordering::Acquire);
   log::info!("{}", tally.line(bounds.len()));
   if bounds.is_empty() && at.is_some() {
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
   if bounds.is_empty() && !RETRIED.swap(true, Ordering::AcqRel) && picking_again() {
      log::info!(
         "devtools: picked at {:.0},{:.0} before anything painted was recorded; click again",
         at[0],
         at[1],
      );
      return;
   }
   let path = smallest(&bounds, at).map(|path| {
      path
         .iter()
         .map(|name| String::from_utf8_lossy(name).into_owned())
         .collect::<Vec<_>>()
   });
   log::info!(
      "devtools: picked at {:.0},{:.0} of {} painted paths: {}",
      at[0],
      at[1],
      bounds.len(),
      path.as_ref().map_or_else(|| "nothing".to_owned(), |path| path.join(" ")),
   );
   if let Some(path) = &path {
      let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
      if !seen.contains_key(path) && seen.len() < MOST_SEEN {
         seen.insert(path.clone(), 0);
      }
   }
   PICKED.lock().unwrap_or_else(PoisonError::into_inner).clone_from(&path);
   PICKS.fetch_add(1, Ordering::AcqRel);
   if path.is_some() {
      light(path);
   } else {
      wake();
   }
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
   let mut bounds = BOUNDS.lock().unwrap_or_else(PoisonError::into_inner);
   grow(&mut bounds, &names, [left, top, left + width, top + height]);
}

/// Grows the bounds of each path from the root down to `names` by `rect`.
fn grow(bounds: &mut Bounds, names: &[Box<[u8]>], rect: [f32; 4]) {
   for len in 1..=names.len() {
      if let Some(had) = bounds.get_mut(&names[..len]) {
         *had = [had[0].min(rect[0]), had[1].min(rect[1]), had[2].max(rect[2]), had[3].max(rect[3])];
      } else if bounds.len() < MOST_BOUNDS {
         bounds.insert(names[..len].to_vec(), rect);
      }
   }
}

/// The path whose bounds hold `at` and are the smallest, the deeper of two
/// the same size.
fn smallest(bounds: &Bounds, [x, y]: [f32; 2]) -> Option<&Vec<Box<[u8]>>> {
   let area = |rect: &[f32; 4]| (rect[2] - rect[0]) * (rect[3] - rect[1]);
   bounds
      .iter()
      .filter(|(_, rect)| rect[0] <= x && x < rect[2] && rect[1] <= y && y < rect[3])
      .min_by(|(a, rect_a), (b, rect_b)| {
         area(rect_a).total_cmp(&area(rect_b)).then_with(|| b.len().cmp(&a.len()))
      })
      .map(|(path, _)| path)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn names(path: &[&str]) -> Vec<Box<[u8]>> {
      path.iter().map(|name| Box::from(name.as_bytes())).collect()
   }

   #[test]
   fn a_quad_grows_its_path_and_every_parent() {
      let mut bounds = Bounds::new();
      grow(&mut bounds, &names(&["app", "chat"]), [10.0, 10.0, 20.0, 20.0]);
      grow(&mut bounds, &names(&["app", "rail"]), [0.0, 0.0, 5.0, 50.0]);
      assert_eq!(bounds[&names(&["app"])], [0.0, 0.0, 20.0, 50.0]);
      assert_eq!(bounds[&names(&["app", "chat"])], [10.0, 10.0, 20.0, 20.0]);
   }

   #[test]
   fn the_smallest_container_under_the_point_is_picked() {
      let mut bounds = Bounds::new();
      grow(&mut bounds, &names(&["app"]), [0.0, 0.0, 100.0, 100.0]);
      grow(&mut bounds, &names(&["app", "chat"]), [10.0, 10.0, 60.0, 60.0]);
      grow(&mut bounds, &names(&["app", "chat", "row"]), [10.0, 10.0, 60.0, 20.0]);
      let picked = |at| smallest(&bounds, at).cloned();
      assert_eq!(picked([15.0, 15.0]), Some(names(&["app", "chat", "row"])));
      assert_eq!(picked([15.0, 40.0]), Some(names(&["app", "chat"])));
      assert_eq!(picked([90.0, 90.0]), Some(names(&["app"])));
      assert_eq!(picked([200.0, 5.0]), None);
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

   #[test]
   fn the_deeper_of_two_the_same_size_is_picked() {
      let mut bounds = Bounds::new();
      grow(&mut bounds, &names(&["app", "wrap", "inner"]), [0.0, 0.0, 10.0, 10.0]);
      assert_eq!(smallest(&bounds, [5.0, 5.0]).cloned(), Some(names(&["app", "wrap", "inner"])));
   }
}
