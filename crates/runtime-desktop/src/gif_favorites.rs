//! `phoenix.gifPicker.openFavoritesFirst`: a GIF picker that appears on its
//! front page (the category grid) opens its Favorites tile, as Vencord's
//! BetterGifPicker makes the picker start in Favorites.
//!
//! The picker's render runs Discord's own tile select first, once per open
//! (see [`opening`]: a new entity, or one rendering again after a gap), with
//! the index of the Favorites tile, as a click on it would. The tiles arrive
//! after the picker appears, so a picker still waiting for them is tried
//! again on its next render. Back to the grid stays there for that open.

use std::{
   collections::VecDeque,
   ffi::c_void,
   panic::{
      self,
      AssertUnwindSafe,
   },
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::gif_picker::{
   self,
   FrontTiles,
};

use crate::health::Outcome;

/// `fn(out: &mut AnyElement, picker, window, cx) -> out`.
type RenderFn = unsafe extern "C" fn(*mut c_void, *mut u8, *mut c_void, *mut c_void) -> *mut c_void;
/// `fn(&mut picker, index, &mut Window, &mut Context<picker>)`.
type SelectFn = unsafe extern "C" fn(*mut u8, usize, *mut c_void, *mut c_void);

/// More front tiles than Discord shows; past it the list is not what we read.
const TILES_MAX: usize = 256;
/// Picker entities remembered. An open may make a new one, and a closed one
/// may never render again.
const SEEN_MAX: usize = 64;
/// How long a picker goes without a render before its next render counts as
/// a new open. A shown picker renders on each frame (its caret blinks, GIFs
/// play), well inside this.
const REOPEN_GAP: Duration = Duration::from_secs(2);

/// A picker entity's last render.
struct Seen {
   id:      u64,
   at:      Instant,
   view:    u8,
   /// This open was handled: Favorites opened, or the user is elsewhere.
   settled: bool,
}

static ON: AtomicBool = AtomicBool::new(false);
static FOUND: OnceLock<FrontTiles> = OnceLock::new();
static RENDER: OnceLock<RenderFn> = OnceLock::new();
static SEEN: Mutex<VecDeque<Seen>> = Mutex::new(VecDeque::new());
static ALT_LOGGED: AtomicBool = AtomicBool::new(false);

/// Hooks the picker's render from [`crate::prepare`], before Discord's threads
/// run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Outcome {
   // The render comes from the result `gif_picker::install` read before it
   // hooked the search bar (saved under the same name): locating it again here
   // reads the hooked bar and matches every `gif-search` loader (102170).
   let found = match crate::located::get("gif_picker::front_tiles_at", || {
      let render = crate::located::get("gif_picker::gif_picker", || gif_picker::gif_picker(ix))?.render;
      gif_picker::front_tiles_at(ix, render)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("gif favorites first: {err}");
         return Outcome::Failed(err);
      },
   };
   let _ = FOUND.set(found);
   // SAFETY: runs from `prepare` before Discord's threads, and `render` has
   // the render's signature with the return slot first.
   if let Some(original) = unsafe {
      crate::hook_sret::<RenderFn>(
         image,
         found.render,
         render as *const () as usize,
         "gif favorites first: render hook failed",
      )
   } {
      let _ = RENDER.set(original);
      log::info!(
         "gif favorites first: hooked the picker render @ {:#x}, tile select @ {:#x}",
         found.render,
         found.select
      );
   }
   crate::health::hooked(ready(), "GIF picker render")
}

pub fn ready() -> bool {
   RENDER.get().is_some() && FOUND.get().is_some()
}

pub fn enable(on: bool) {
   ON.store(on, Ordering::Release);
}

/// Whether picker entity `id`, rendering now in `view`, is in an open that
/// has not been settled yet, recording this render.
///
/// An open is a picker entity rendering for the first time, or one rendering
/// again after [`REOPEN_GAP`] without a render: a shown picker re-renders on
/// every window frame, so only a closed (or hidden) one goes that long, and
/// a picker kept across opens counts as opened again. Within one open, a
/// return to the front page from another view is the back arrow, which
/// settles it, so the grid stays as the user chose.
fn opening(id: u64, view: u8, now: Instant) -> bool {
   let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(at) = seen.iter().position(|picker| picker.id == id) else {
      if seen.len() >= SEEN_MAX {
         seen.pop_front();
      }
      seen.push_back(Seen {
         id,
         at: now,
         view,
         settled: false,
      });
      return true;
   };
   let picker = &mut seen[at];
   let reopened = now.saturating_duration_since(picker.at) >= REOPEN_GAP;
   if reopened {
      picker.settled = false;
   } else if picker.view != 0 && view == 0 {
      picker.settled = true;
   }
   picker.at = now;
   picker.view = view;
   let open = !picker.settled;
   drop(seen);
   open
}

/// Marks the current open of picker entity `id` as handled.
fn settle(id: u64) {
   let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(picker) = seen.iter_mut().find(|picker| picker.id == id) {
      picker.settled = true;
   }
}

/// Opens the Favorites tile of a picker still on its front page.
///
/// # Safety
///
/// `picker`, `window` and `cx` are the render's live arguments, on the UI
/// thread, before the render runs.
unsafe fn open_favorites(found: &FrontTiles, picker: *mut u8, window: *mut c_void, cx: *mut c_void) {
   // SAFETY: `cx` is the render's `&mut Context<picker>`, whose entity id sits
   // at `found.entity` (the select reads it there to notify).
   let id = unsafe { cx.cast::<u8>().add(found.entity).cast::<u64>().read_unaligned() };
   // SAFETY: `picker` is the render's `&mut self`; these fields are where the
   // render and the select read them on this build.
   let (alt, view, state) = unsafe {
      (
         picker.add(found.alt).cast::<usize>().read_unaligned(),
         picker.add(found.view).read(),
         picker.add(found.tiles).cast::<u64>().read_unaligned(),
      )
   };
   if !opening(id, view, Instant::now()) {
      return;
   }
   if alt != 0 {
      settle(id);
      if !ALT_LOGGED.swap(true, Ordering::Relaxed) {
         log::info!("gif favorites first: the picker draws its other layout, which this does not support");
      }
      return;
   }
   if view != 0 {
      // Already in a category, a search or Favorites.
      settle(id);
      return;
   }
   if state != found.loaded {
      // The tiles are still loading: try on the next render.
      return;
   }
   // SAFETY: the loaded state says the tiles' pointer and length are set.
   let (tiles, len) = unsafe {
      (
         picker.add(found.tiles_ptr).cast::<*const u8>().read_unaligned(),
         picker.add(found.tiles_len).cast::<usize>().read_unaligned(),
      )
   };
   settle(id);
   if tiles.is_null() || len > TILES_MAX {
      log::warn!("gif favorites first: {len} front tiles at {tiles:p}, left alone");
      return;
   }
   // SAFETY: `len` tiles of `stride` bytes each are live at `tiles`, and the
   // kind byte is inside each.
   let index =
      (0..len).find(|&index| unsafe { tiles.add(index * found.stride + found.kind).read() } == 0);
   let Some(index) = index else {
      log::info!("gif favorites first: no Favorites tile among {len}");
      return;
   };
   // SAFETY: the located select takes `&mut self`, a tile index below the
   // length it checks again, and the render's own window and context, as the
   // tile's click and Enter pass it.
   let select = unsafe { std::mem::transmute::<usize, SelectFn>(found.select) };
   // SAFETY: as above, called on the UI thread with the render's arguments.
   unsafe { select(picker, index, window, cx) };
   // SAFETY: as for the reads above.
   let now = unsafe { picker.add(found.view).read() };
   if now == found.favorites {
      log::info!("gif favorites first: opened Favorites (tile {index} of {len}) for picker {id:#x}");
   } else {
      log::warn!("gif favorites first: tile {index} left the picker in view {now}, not Favorites");
   }
}

/// The picker's render, opening Favorites before it draws.
unsafe extern "C" fn render(
   out: *mut c_void,
   picker: *mut u8,
   window: *mut c_void,
   cx: *mut c_void,
) -> *mut c_void {
   // The jump is written just before `RENDER` is set, all before Discord runs.
   let original = *RENDER.wait();
   if ON.load(Ordering::Acquire)
      && !picker.is_null()
      && !cx.is_null()
      && let Some(found) = FOUND.get()
   {
      let _ = panic::catch_unwind(AssertUnwindSafe(|| {
         // SAFETY: the render's own arguments, before it runs.
         unsafe { open_favorites(found, picker, window, cx) };
      }));
   }
   // SAFETY: the trampoline runs the render with Phoenix's arguments.
   unsafe { original(out, picker, window, cx) }
}

#[cfg(test)]
mod tests {
   use super::*;

   const FAVORITES: u8 = 1;

   #[test]
   fn each_open_lands_once_and_back_stays() {
      let id = 0xF00D_0001;
      let start = Instant::now();
      let at = |ms: u64| start + Duration::from_millis(ms);
      // First render, tiles loading: still to do; then opened.
      assert!(opening(id, 0, at(0)));
      assert!(opening(id, 0, at(16)));
      settle(id);
      assert!(!opening(id, FAVORITES, at(32)));
      // Back to the grid in the same open stays there.
      assert!(!opening(id, 0, at(48)));
      assert!(!opening(id, 0, at(1500)));
      // The same entity shown again after a gap is a new open.
      assert!(opening(id, 0, at(1500) + REOPEN_GAP));
   }

   #[test]
   fn a_new_entity_is_an_open() {
      let start = Instant::now();
      assert!(opening(0xF00D_0002, 0, start));
      settle(0xF00D_0002);
      assert!(opening(0xF00D_0003, 0, start));
   }
}
