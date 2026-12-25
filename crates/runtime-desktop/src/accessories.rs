//! Native GPUI message accessories (`phoenix.ui.addMessageAccessory`) for
//! Desktop Phoenix. A detour on `MessageRow::render` wraps the rendered row in
//! a `Div` with the plugins' lines underneath and an optional tinted accent
//! bar, and a detour on the body builder recolors the body text for a tint or
//! a text color.

use std::{
   ffi::c_void,
   ptr,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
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

use phoenix_hook::image::Image;
use phoenix_runtime::js::Engine;
use phoenix_runtime::{
   Decoration,
   Glyph,
   Piece,
   Rendered,
};
use phoenix_sigs::locate::{
   message,
   settings,
};
use phoenix_themes::Color;

use crate::{
   cache::{
      BoundedCache,
      batch,
   },
   double_click,
   health::Outcome,
   gpui::{
      self,
      RawAnyElement,
   },
};

/// Offset of the pending/sending message text color inside `RowColors`
/// (verified at `0x14a741c1f`: `mov edx, [r12 + 0x34]`).
const ROW_COLORS_MUTED_DELTA: usize = 0x34;

/// Three arguments before build 2383, six from it and nine, the return slot
/// first, from 2.0.100825 ([`settings::DeleteIds`]). Passing nine to older
/// builds only hands them registers and stack slots they never read, and the
/// return value goes back whole, a `bool` or the return slot.
type OptimisticDeleteFn = unsafe extern "C" fn(
   a0: u64,
   a1: u64,
   a2: u64,
   a3: u64,
   a4: u64,
   a5: u64,
   a6: u64,
   a7: u64,
   a8: u64,
) -> u64;

/// Six arguments up to build 2383, seven after it, and eight on 2.0.102034,
/// whose eighth is the `&mut App` the body's row closures run with: forwarding
/// only seven handed the builder a stale word of the detour's own frame there,
/// which crashed in a GPUI globals lookup through a null `App`. So it forwards
/// eight stack words, more than any build passes; extra ones only hand the
/// builder slots of its caller's frame it never reads.
type BuildMessageBodyFn = unsafe extern "C" fn(
   msg: *const c_void,
   config: *mut c_void,
   a2: u64,
   a3: u64,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
   s4: u64,
   s5: u64,
   s6: u64,
   s7: u64,
) -> *mut c_void;

/// The stack words [`BuildMessageBodyFn`] forwards past its register
/// arguments: twelve integer arguments, four in registers on Win64 and six on
/// System V.
const BUILD_BODY_STACK_ARGS: usize = if cfg!(windows) { 8 } else { 6 };

/// The stack words the arm64 body detour forwards: none, its seven arguments
/// all fit in registers.
const ARM64_BODY_STACK_ARGS: usize = 0;

type RenderRowFn = unsafe extern "C" fn(
   sret: *mut RawAnyElement,
   row: *const c_void,
   a2: usize,
   a3: usize,
   s0: usize,
   s1: usize,
   s2: usize,
   s3: usize,
   s4: usize,
   s5: usize,
   s6: usize,
   #[cfg(not(windows))] f0: f32,
) -> *mut RawAnyElement;

/// One rendered plugin message accessory line for Desktop GPUI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderedAccessory {
   pub priority:   i32,
   pub text:       String,
   pub color:      Option<u32>,
   pub tint:       Option<u32>,
   /// Mixed into the body text's own color, its alpha the share. Only the body
   /// text takes it, and a tint wins over it.
   pub text_color: Option<u32>,
   /// `text_color` mixes in Oklab, as CSS `color-mix(in oklab, …)`, not sRGB.
   pub text_oklab: bool,
   /// Discord's own SVG icons with their colors, drawn in place of `text`
   /// where icons can be drawn.
   pub icons:      Vec<gpui::Icon>,
   /// Where in a channel row it draws.
   pub side:       Side,
   /// From a `message-header` decorator: drawn after the author's name where
   /// the message has a header, under its content where it has none.
   pub header:     bool,
   /// `text` as Discord markup with the names it shows, drawn in its place
   /// under a message.
   pub markup:     Option<Arc<crate::markup::Prepared>>,
   /// What it asks of the whole row: a background, lines above it, a fold.
   pub row:        crate::row_style::RowStyle,
}

/// Where a channel, member or message header decoration draws in its row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
   /// Before the channel's name, or after the member's or author's, the
   /// default.
   #[default]
   Start,
   /// At the channel row's left edge, before the channel's type icon, from
   /// `side: "leading"`.
   Leading,
   /// At the channel row's right end, or after the header row's last piece,
   /// from `side: "end"`.
   End,
   /// From `side: "inline"`, meant for right after the member's name inside
   /// its box. Member rows draw it like [`Side::Start`] for now: the node the
   /// name builder returns stacks what is appended to it under the name.
   Inline,
}

impl RenderedAccessory {
   /// What a wasm decorator drew, with its icons registered for drawing.
   pub fn from_wasm(rendered: &Rendered, side: Side) -> Self {
      Self {
         priority: rendered.priority,
         text: rendered.text(),
         color: rendered.color(),
         tint: rendered.tint,
         text_color: None,
         text_oklab: false,
         icons: rendered.icons().take(8).filter_map(icon_of).collect(),
         side,
         header: false,
         markup: None,
         row: crate::row_style::RowStyle::default(),
      }
   }

   /// What a wasm decorator at message place `decoration` drew on message
   /// `message_id`. One at `message-text` only colors the body text, with its
   /// tint.
   fn of_message(decoration: Decoration, rendered: &Rendered, message_id: u64) -> Self {
      match decoration {
         Decoration::MessageText => {
            Self {
               priority: rendered.priority,
               text_color: rendered.tint,
               ..Self::default()
            }
         },
         _ => {
            Self {
               header: decoration == Decoration::MessageHeader,
               markup: (decoration == Decoration::MessageContentMarkup)
                  .then(|| crate::markup::prepare(&rendered.text(), message_id))
                  .flatten(),
               ..Self::from_wasm(rendered, Side::Start)
            }
         },
      }
   }

   /// One piece of what a wasm decorator drew, with its icons registered.
   pub fn piece_of(piece: &Piece) -> gpui::Piece {
      gpui::Piece {
         text:  piece.text.clone(),
         color: piece.color,
         icons: piece.icons.iter().take(8).filter_map(icon_of).collect(),
      }
   }

   pub fn piece(&self) -> gpui::Piece {
      gpui::Piece {
         text:  self.text.clone(),
         color: self.color,
         icons: self.icons.clone(),
      }
   }
}

/// `glyph`'s frames registered for drawing, or `None` when none is drawable.
fn icon_of(glyph: &Glyph) -> Option<gpui::Icon> {
   /// Frames an animated icon keeps, so one plugin cannot fill the icon store.
   const MAX_FRAMES: usize = 60;
   let frames = glyph
      .frames
      .iter()
      .take(MAX_FRAMES)
      .map(|svg| crate::icons::register(svg))
      .collect::<Option<std::sync::Arc<[_]>>>()
      .filter(|frames| !frames.is_empty())?;
   // A wasm glyph's `uri` stays undrawn: nothing here knows the plugin's
   // permissions to check it against.
   Some(gpui::Icon {
      frames,
      frame_ms: glyph.frame_ms.clamp(16, 10_000),
      color: glyph.color,
      uri: None,
      radius: 0,
   })
}

#[derive(PartialEq, Eq)]
enum CacheEntry {
   /// What the previous render drew, shown until this one settles so a
   /// re-render never draws the row bare for a frame.
   Pending(Vec<RenderedAccessory>),
   /// What JS plugins drew, shown while the worker asks wasm decorators.
   Partial(Vec<RenderedAccessory>, Above),
   Ready(Vec<RenderedAccessory>, Above),
}

impl CacheEntry {
   fn shown(&self) -> &[RenderedAccessory] {
      match self {
         Self::Pending(items) | Self::Partial(items, _) | Self::Ready(items, _) => items,
      }
   }
}

/// The lines the body draws above a message, as [`above_lines`] works them out:
/// built when the entry is published, so a frame only copies them out.
type AboveLines = Arc<[(crate::headers::SmolStr, Option<u32>)]>;

/// A settled entry's [`AboveLines`], and the second they were built at when
/// markup went into them, whose relative timestamps then need them rebuilt
/// once the second passes. Worked out from the items, so it never makes two
/// entries differ.
#[derive(Default)]
struct Above(Mutex<Option<(Option<i64>, AboveLines)>>);

impl Above {
   fn of(items: &[RenderedAccessory]) -> Self {
      let built = items.iter().any(is_above).then(|| {
         let now = crate::markup::now();
         (timed(items).then_some(now), plain_lines(items, now))
      });
      Self(Mutex::new(built))
   }

   /// The lines for `items`, the ones built before while they still hold.
   fn lines(&self, items: &[RenderedAccessory]) -> AboveLines {
      let now = crate::markup::now();
      let mut built = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      match &*built {
         Some((None, lines)) => Arc::clone(lines),
         Some((Some(at), lines)) if *at == now => Arc::clone(lines),
         _ => {
            let lines = plain_lines(items, now);
            *built = Some((timed(items).then_some(now), Arc::clone(&lines)));
            lines
         },
      }
   }
}

impl PartialEq for Above {
   fn eq(&self, _: &Self) -> bool {
      true
   }
}

impl Eq for Above {}

static ORIG_RENDER_ROW: OnceLock<RenderRowFn> = OnceLock::new();
static RENDER_ARGS: OnceLock<phoenix_sigs::locate::gpui::RenderArgs> = OnceLock::new();
static ORIG_BUILD_BODY: OnceLock<BuildMessageBodyFn> = OnceLock::new();
static ORIG_OPT_DELETE: [OnceLock<(OptimisticDeleteFn, settings::DeleteIds)>; MAX_DELETES] =
   [const { OnceLock::new() }; MAX_DELETES];
static MSG_ID_OFFSET: AtomicUsize = AtomicUsize::new(0);
/// `[row + ROW_RC] + ROW_VALUE` is the row's live `Message`.
static ROW_RC: AtomicUsize = AtomicUsize::new(0);
static ROW_VALUE: AtomicUsize = AtomicUsize::new(0);
static BODY_MSG_ID_OFFSET: AtomicUsize = AtomicUsize::new(0);
static ROW_COLORS_OFFSET: AtomicUsize = AtomicUsize::new(0);
/// Whether the hooked render returns an `AnyElement` that rows may be wrapped
/// in. Wrapping any other element corrupts it
/// ([`phoenix_sigs::locate::message::MessageRow::any_element`]).
static WRAPS_ROWS: AtomicBool = AtomicBool::new(false);

fn wraps_rows(row: &phoenix_sigs::locate::message::MessageRow) -> bool {
   if !row.any_element {
      log::warn!(
         "desktop accessories: this build's row render returns no AnyElement, so rows get no \
          accessories or double clicks"
      );
   }
   row.any_element
}
/// JS plugins' `addMessageAccessory` registrations.
static ACTIVE_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Whether any plugin draws message accessories.
pub fn active() -> bool {
   ACTIVE_COUNT.load(Ordering::Relaxed) > 0 || wasm_active()
}

/// The places wasm decorators draw on a message.
const MESSAGE_PLACES: [Decoration; 4] = [
   Decoration::MessageContent,
   Decoration::MessageHeader,
   Decoration::MessageContentMarkup,
   Decoration::MessageText,
];

fn wasm_active() -> bool {
   MESSAGE_PLACES
      .into_iter()
      .any(phoenix_runtime::wasm_decorates)
}

/// Forgets what was drawn for `message_id`, or for every message, so wasm
/// decorators are asked again.
pub fn redecorate(message_id: Option<u64>) {
   let (Some(id), true) = (message_id, active()) else {
      if let Ok(mut map) = CACHE.write() {
         match message_id {
            Some(id) => map.remove(id),
            None => map.clear(),
         }
      }
      redraw();
      return;
   };
   // Wasm decorators only answer on the worker, so dropping the entry drew
   // the row bare until it did (a one-frame flicker on each redecorate).
   let queued = CACHE.write().is_ok_and(|mut map| {
      let Some(shown) = map.get(id).map(|entry| entry.shown().to_vec()) else {
         return false;
      };
      map.insert(id, CacheEntry::Pending(shown));
      true
   });
   if queued {
      let _ = ensure_worker().send(id);
   } else {
      redraw();
   }
}
static CACHE: LazyLock<RwLock<BoundedCache<CacheEntry>>> =
   LazyLock::new(|| RwLock::new(BoundedCache::new(MAX_CACHE_ENTRIES)));
static WORKER_TX: OnceLock<mpsc::Sender<u64>> = OnceLock::new();

const MAX_CACHE_ENTRIES: usize = 8192;

pub fn set_active_count(count: usize) {
   ACTIVE_COUNT.store(count, Ordering::Release);
   if count > 0 {
      ensure_worker();
   }
}

pub fn clear_cache() {
   SLOW.store(false, Ordering::Relaxed);
   if let Ok(mut map) = CACHE.write() {
      map.clear();
   }
}

/// An explicit update supersedes the previous render and its promises.
pub fn begin_render(message_id: u64) -> Option<u64> {
   let mut map = CACHE.write().ok()?;
   let shown = map.get(message_id).map_or_else(Vec::new, |entry| entry.shown().to_vec());
   map.insert(message_id, CacheEntry::Pending(shown));
   map.revision(message_id)
}

/// Keep the synchronous result only if no promise already completed this
/// render. JS results wait as `Partial` for the worker while wasm decorators
/// are active, which adds the wasm results to them.
fn publish(message_id: u64, items: Vec<RenderedAccessory>, revision: u64) -> bool {
   let wasm_after = wasm_active();
   let changed = CACHE.write().is_ok_and(|mut map| {
      if !matches!(map.get(message_id), Some(CacheEntry::Pending(_))) {
         return false;
      }
      let entry = settled(items, wasm_after);
      let previous = map.replace_at(message_id, revision, entry);
      previous.is_some_and(|old| Some(&old) != map.get(message_id))
   });
   if changed && wasm_after {
      let _ = ensure_worker().send(message_id);
   }
   changed
}

fn settled(mut items: Vec<RenderedAccessory>, wasm_after: bool) -> CacheEntry {
   items.sort_by_key(|a| a.priority);
   let above = Above::of(&items);
   if wasm_after { CacheEntry::Partial(items, above) } else { CacheEntry::Ready(items, above) }
}

pub fn set_rendered(message_id: u64, items: Vec<RenderedAccessory>, revision: u64) {
   if publish(message_id, items, revision) {
      redraw();
   }
}

pub fn is_current(message_id: u64, revision: u64) -> bool {
   CACHE
      .read()
      .is_ok_and(|map| map.revision(message_id) == Some(revision))
}

/// Adds what a promise resolved to beside what this render already shows, so
/// each async accessory keeps its result. `sync` runs only while the render's
/// own results are still out, and outside the lock, since it calls plugins.
/// Late promises cannot restore an evicted, cleared or superseded entry.
pub fn add_resolved(
   message_id: u64,
   item: RenderedAccessory,
   revision: u64,
   sync: impl FnOnce() -> Vec<RenderedAccessory>,
) {
   let pending = CACHE
      .read()
      .is_ok_and(|map| matches!(map.get(message_id), Some(CacheEntry::Pending(_))));
   let sync = if pending { sync() } else { Vec::new() };
   let wasm_after = pending && wasm_active();
   let changed = CACHE.write().is_ok_and(|mut map| {
      let (mut items, partial) = match map.get(message_id) {
         Some(CacheEntry::Ready(items, _)) => (items.clone(), false),
         Some(CacheEntry::Partial(items, _)) => (items.clone(), true),
         Some(CacheEntry::Pending(_)) => (sync, wasm_after),
         None => return false,
      };
      items.push(item);
      map.replace_at(message_id, revision, settled(items, partial))
         .is_some()
   });
   if changed && wasm_after {
      let _ = ensure_worker().send(message_id);
   }
   if changed {
      redraw();
   }
}

/// Settles a `Pending` or `Partial` entry with what the worker drew, on top
/// of the JS results a `Partial` holds by now. True when what the row shows
/// changed.
fn complete(message_id: u64, items: Vec<RenderedAccessory>, revision: u64) -> bool {
   CACHE.write().is_ok_and(|mut map| {
      let items = match map.get(message_id) {
         Some(CacheEntry::Pending(_)) => items,
         Some(CacheEntry::Partial(js, _)) => js.iter().cloned().chain(items).collect(),
         _ => return false,
      };
      let previous = map.replace_at(message_id, revision, settled(items, false));
      previous.is_some_and(|old| map.get(message_id).is_some_and(|new| old.shown() != new.shown()))
   })
}

fn ensure_worker() -> &'static mpsc::Sender<u64> {
   WORKER_TX.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<u64>();
      let _ = std::thread::Builder::new()
         .name("fourcord-msg-acc".to_owned())
         .spawn(move || {
            while let Ok(id) = rx.recv() {
               let mut any_visible = false;
               for mid in batch(id, &rx) {
                  if !active() {
                     break;
                  }
                  let Some((revision, partial)) = CACHE.read().ok().and_then(|map| {
                     let partial = match map.get(mid)? {
                        CacheEntry::Pending(_) => false,
                        CacheEntry::Partial(..) => true,
                        CacheEntry::Ready(..) => return None,
                     };
                     Some((map.revision(mid)?, partial))
                  }) else {
                     continue;
                  };
                  let mut items = if partial {
                     Vec::new()
                  } else {
                     phoenix_runtime::engine().map_or_default(|engine| {
                        crate::js::ui::render_accessories(&engine, mid, revision)
                     })
                  };
                  for decoration in MESSAGE_PLACES {
                     items.extend(
                        phoenix_runtime::wasm_decorate(decoration, mid)
                           .iter()
                           .map(|rendered| RenderedAccessory::of_message(decoration, rendered, mid)),
                     );
                  }
                  any_visible |= complete(mid, items, revision);
               }
               if any_visible {
                  redraw();
               }
            }
         });
      tx
   })
}

fn lookup_cached(message_id: u64, render: RenderContext) -> Option<Vec<RenderedAccessory>> {
   let in_header = crate::headers::has_header(message_id);
   let cached = || {
      let items = CACHE
         .read()
         .ok()?
         .get(message_id)?
         .shown()
         .iter()
         .filter(|item| !(in_header && item.header))
         .cloned()
         .collect::<Vec<_>>();
      (!items.is_empty()).then_some(items)
   };
   if CACHE.read().is_ok_and(|map| map.contains_key(message_id)) {
      return cached();
   }
   let revision = CACHE.write().ok().and_then(|mut map| {
      if map.contains_key(message_id) {
         return None;
      }
      map.insert(message_id, CacheEntry::Pending(Vec::new()));
      map.revision(message_id)
   })?;
   let Some(items) = render_now(&SLOW, |engine| {
      crate::js::ui::render_accessories(engine, message_id, revision)
   }) else {
      let _ = ensure_worker().send(message_id);
      return None;
   };
   // The body's colors were read earlier in this render, so new ones need
   // another.
   let recolors = items
      .iter()
      .any(|item| item.tint.is_some() || item.text_color.is_some());
   if publish(message_id, items, revision) && recolors {
      render.redraw_tint();
   }
   cached()
}

/// Whether message accessories took too long to render inline.
static SLOW: AtomicBool = AtomicBool::new(false);

/// Runs `render` on the calling render thread when the plugin engine is free,
/// so the first frame shows what it draws without a forced redraw. `None`
/// leaves it to a worker: when another thread holds the engine, or for good
/// once one render takes over [`INLINE_BUDGET`] (until the plugins change).
pub fn render_now<T>(slow: &AtomicBool, render: impl FnOnce(&Engine) -> T) -> Option<T> {
   if slow.load(Ordering::Relaxed) {
      return None;
   }
   let engine = phoenix_runtime::try_engine()?;
   let started = Instant::now();
   let out = render(&engine);
   drop(engine);
   let took = started.elapsed();
   if took > INLINE_BUDGET && !slow.swap(true, Ordering::Relaxed) {
      log::warn!("desktop decorations: a render took {took:?}, rendering off the UI thread");
   }
   Some(out)
}

/// What one inline render may cost Discord's frame before renders move to
/// workers.
const INLINE_BUDGET: Duration = Duration::from_millis(2);

/// What `message-header` decorators drew for `message_id`, for its header.
pub fn header_items(message_id: u64) -> Vec<RenderedAccessory> {
   match CACHE.read().ok().as_deref().and_then(|map| map.get(message_id)) {
      Some(CacheEntry::Ready(items, _) | CacheEntry::Partial(items, _)) => {
         items.iter().filter(|item| item.header).cloned().collect()
      },
      _ => Vec::new(),
   }
}

/// Fast read-only tint lookup for the header detours (called inside
/// `MessageRow::render`). Cache misses are queued right afterward by
/// `render_row_detour`, which triggers a repaint.
pub fn cached_tint(message_id: u64) -> Option<u32> {
   CACHE.read().ok()?.get(message_id)?.shown().iter().rev().find_map(|item| item.tint)
}

/// How plugins recolor a message's body text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BodyColor {
   /// A tint, in place of the text's color.
   Tint(u32),
   /// A text color, mixed into the text's color by its alpha.
   Mix(u32),
   /// As [`Self::Mix`], mixed in Oklab as CSS `color-mix(in oklab, …)` does.
   OklabMix(u32),
}

impl BodyColor {
   /// The body text color, as GPUI's `0xRRGGBBAA`, that replaces `own`.
   fn over(self, own: u32) -> u32 {
      match self {
         Self::Tint(argb) => argb_to_rgba(argb),
         Self::Mix(argb) => {
            let [r, g, b, share] = argb_to_rgba(argb).to_be_bytes();
            let own = Color::from_rgba_u32(own);
            own.mix(Color::rgba(r, g, b, own.a), f32::from(share) / 255.0)
               .to_rgba_u32()
         },
         Self::OklabMix(argb) => {
            let [r, g, b, share] = argb_to_rgba(argb).to_be_bytes();
            let [own_r, own_g, own_b, own_a] = own.to_be_bytes();
            let share = f32::from(share) / 255.0;
            let from = oklab([own_r, own_g, own_b]);
            let to = oklab([r, g, b]);
            let mixed: [f32; 3] = std::array::from_fn(|i| (to[i] - from[i]).mul_add(share, from[i]));
            let [r, g, b] = from_oklab(mixed);
            u32::from_be_bytes([r, g, b, own_a])
         },
      }
   }
}

/// An sRGB color's Oklab coordinates (Björn Ottosson's matrices).
#[expect(clippy::many_single_char_names, reason = "the names of Oklab's own definition")]
fn oklab(rgb: [u8; 3]) -> [f32; 3] {
   let linear = rgb.map(|c| {
      let c = f32::from(c) / 255.0;
      if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
   });
   let [r, g, b] = linear;
   let l = 0.412_221_47f32.mul_add(r, 0.536_332_55f32.mul_add(g, 0.051_445_995 * b)).cbrt();
   let m = 0.211_903_5f32.mul_add(r, 0.680_699_5f32.mul_add(g, 0.107_396_96 * b)).cbrt();
   let s = 0.088_302_46f32.mul_add(r, 0.281_718_85f32.mul_add(g, 0.629_978_7 * b)).cbrt();
   [
      0.210_454_26f32.mul_add(l, 0.793_617_8f32.mul_add(m, -0.004_072_047 * s)),
      1.977_998_5f32.mul_add(l, (-2.428_592_2f32).mul_add(m, 0.450_593_7 * s)),
      0.025_904_037f32.mul_add(l, 0.782_771_77f32.mul_add(m, -0.808_675_77 * s)),
   ]
}

/// The sRGB color, clamped into gamut, at Oklab coordinates `lab`.
#[expect(clippy::many_single_char_names, reason = "the names of Oklab's own definition")]
fn from_oklab([l, a, b]: [f32; 3]) -> [u8; 3] {
   let l_ = 0.396_337_78f32.mul_add(a, 0.215_803_76 * b) + l;
   let m_ = (-0.105_561_346f32).mul_add(a, -0.063_854_17 * b) + l;
   let s_ = (-0.089_484_18f32).mul_add(a, -1.291_485_5 * b) + l;
   let [l, m, s] = [l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_];
   let linear = [
      4.076_741_7f32.mul_add(l, (-3.307_711_6f32).mul_add(m, 0.230_969_94 * s)),
      (-1.268_438f32).mul_add(l, 2.609_757_4f32.mul_add(m, -0.341_319_38 * s)),
      (-0.004_196_086_3f32).mul_add(l, (-0.703_418_6f32).mul_add(m, 1.707_614_7 * s)),
   ];
   linear.map(|c| {
      let c = c.clamp(0.0, 1.0);
      let c = if c <= 0.003_130_8 { c * 12.92 } else { 1.055f32.mul_add(c.powf(1.0 / 2.4), -0.055) };
      // In 0..=255 after the clamp.
      #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
      let byte = (c * 255.0).round() as u8;
      byte
   })
}

/// How plugins recolor `message_id`'s body text, for the body detour (called
/// inside `MessageRow::render`). The last tint wins over every text color.
fn cached_body_color(message_id: u64) -> Option<BodyColor> {
   let cache = CACHE.read().ok()?;
   let items = cache.get(message_id)?.shown();
   let last = |color: fn(&RenderedAccessory) -> Option<u32>| items.iter().rev().find_map(color);
   let color = last(|item| item.tint).map(BodyColor::Tint).or_else(|| {
      items.iter().rev().find_map(|item| {
         let mix = if item.text_oklab { BodyColor::OklabMix } else { BodyColor::Mix };
         item.text_color.map(mix)
      })
   });
   drop(cache);
   color
}

/// Converts plugin ARGB (`0xAARRGGBB`, with `0x00RRGGBB` treated as opaque)
/// into Discord GPUI's packed `0xRRGGBBAA` `u32` token format.
pub const fn argb_to_rgba(argb: u32) -> u32 {
   let raw_a = (argb >> 24) & 0xFF;
   let a = if raw_a == 0 && argb != 0 { 0xFF } else { raw_a };
   ((argb & 0x00FF_FFFF) << 8) | a
}

/// Re-renders the Discord windows so changed decorations show. A forced
/// redraw rebuilds every view on Discord's main thread, and decorations land
/// in bursts (87 a second while a member list loads), so requests share one
/// redraw at most every 100 ms, the first drawn right away.
pub fn invalidate_discord_windows() {
   const GAP: Duration = Duration::from_millis(100);
   static PENDING: AtomicBool = AtomicBool::new(false);
   static WORKER: OnceLock<mpsc::Sender<()>> = OnceLock::new();
   if PENDING.swap(true, Ordering::AcqRel) {
      return;
   }
   let worker = WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<()>();
      let _ = std::thread::Builder::new()
         .name("fourcord-redraw".to_owned())
         .spawn(move || {
            while rx.recv().is_ok() {
               PENDING.store(false, Ordering::Release);
               crate::modal::force_redraw();
               std::thread::sleep(GAP);
            }
         });
      tx
   });
   if worker.send(()).is_err() {
      PENDING.store(false, Ordering::Release);
      crate::modal::force_redraw();
   }
}

pub fn redraw() {
   #[cfg(any(x86_desktop, target_os = "macos"))]
   crate::redraw::invalidate_or_fallback(&[crate::redraw::Target::Messages]);
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   invalidate_discord_windows();
}

#[derive(Clone, Copy)]
struct RenderContext {
   window: *mut c_void,
   app:    *mut c_void,
}

impl RenderContext {
   /// # Safety
   ///
   /// The slots hold the arguments of the current UI-thread render.
   unsafe fn capture(args: Option<phoenix_sigs::locate::gpui::RenderArgs>, slots: &[usize]) -> Self {
      let pointer = |slot| ptr::with_exposed_provenance_mut(slots.get(slot).copied().unwrap_or(0));
      let render = Self {
         window: args.map_or(ptr::null_mut(), |args| pointer(args.window)),
         app:    args.and_then(|args| args.app).map_or(ptr::null_mut(), pointer),
      };
      #[cfg(any(x86_desktop, target_os = "macos"))]
      // SAFETY: the locator verified these arguments and this render owns them.
      unsafe {
         crate::redraw::observe_app(render.app);
         crate::redraw::capture(crate::redraw::Target::Messages, render.window);
      }
      render
   }

   fn redraw_tint(self) {
      // SAFETY: tint lookup runs during the same UI-thread render that supplied
      // these pointers, or they are null when argument decoding failed.
      if !unsafe { crate::modal::request_animation_frame(self.window, self.app) } {
         redraw();
      }
   }
}

std::thread_local! {
   /// The message the render on this thread is drawing, read by header hooks.
   static RENDERING: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The message id currently being rendered on this thread.
pub fn current_rendering_message_id() -> u64 {
   RENDERING.with(std::cell::Cell::get)
}

/// Locates and hooks Discord's GPUI `MessageRow::render` from `DllMain`.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Outcome {
   if !gpui::supports_accessories() {
      log::warn!("desktop accessories: GPUI text/push primitives unavailable, skipping");
      return Outcome::Failed("GPUI text/push primitives unavailable".to_owned());
   }

   let row = match crate::located::MESSAGE_ROW.get(ix) {
      Ok(row) => row,
      Err(err) => {
         log::warn!("desktop accessories: {err}, skipping");
         return Outcome::Failed(err);
      },
   };
   WRAPS_ROWS.store(wraps_rows(&row), Ordering::Release);
   if !crate::X86_CODE {
      #[cfg(arm64_desktop)]
      return if arm64::install(image, row) {
         body_tint_outcome(install_body_tint(image, ix, row.func))
      } else {
         crate::health::hooked(false, "MessageRow render")
      };
      #[cfg(not(arm64_desktop))]
      return Outcome::Skipped("not supported on this platform".to_owned());
   }

   let render_row = row.func;
   MSG_ID_OFFSET.store(row.id, Ordering::Release);
   ROW_RC.store(row.rc, Ordering::Release);
   ROW_VALUE.store(row.value, Ordering::Release);
   if let Some(args) = row.redraw {
      let _ = RENDER_ARGS.set(args);
   }

   // SAFETY: runs from `prepare` before Discord threads execute;
   // the detour forwards the render's sret, integer slots, and SysV float.
   let Some(orig) = (unsafe {
      crate::hook::<RenderRowFn>(
         image,
         render_row,
         render_row_detour as *const () as usize,
         "desktop accessories: MessageRow hook failed",
      )
   }) else {
      return crate::health::hooked(false, "MessageRow render");
   };
   let _ = ORIG_RENDER_ROW.set(orig);
   log::info!(
      "desktop accessories: hooked MessageRow render @ {render_row:#x} (msg_id +{:#x})",
      row.id
   );

   body_tint_outcome(install_body_tint(image, ix, render_row))
}

/// The row render is hooked: degraded when the body tint is not. `above` lines
/// that cannot go inside the body ([`install_body_tint`]'s second result) stay
/// under header rows, as they always did, so that is no degradation.
fn body_tint_outcome(tint: Result<Result<(), String>, String>) -> Outcome {
   match tint {
      Ok(Ok(())) => Outcome::Installed,
      Ok(Err(why)) => {
         log::info!("desktop accessories: above lines stay under header rows: {why}");
         Outcome::Installed
      },
      Err(why) => Outcome::Degraded(format!("no body tint: {why}")),
   }
}

/// Discord's column setters, set once the body builder is hooked and they are
/// found: `above` lines then go inside the body, before its content.
static BODY_COLUMN: OnceLock<crate::headers::Column> = OnceLock::new();

/// [`crate::located::BODY_COLUMN`] typed, read before the body builder it
/// scans is hooked.
#[cfg(x86_desktop)]
fn body_column(ix: &crate::located::LazyIndex<'_>) -> Result<crate::headers::Column, String> {
   let found = crate::located::BODY_COLUMN.get(ix)?;
   // SAFETY: both were decoded as `fn(node) -> node` setters the body builder
   // calls with a node handle, and `style` as the one call both make, with
   // the address of the slot holding that handle, using what it returns as
   // the node's `StyleRefinement`.
   Ok(unsafe {
      crate::headers::Column {
         flex:     std::mem::transmute::<usize, crate::headers::NodeStyleFn>(found.flex),
         flex_col: std::mem::transmute::<usize, crate::headers::NodeStyleFn>(found.flex_col),
         style:    found
            .style
            .map(|style| std::mem::transmute::<usize, crate::headers::NodeStyleMutFn>(style)),
      }
   })
}

/// Hooks Discord's inner message body builder (`build_message_body`, called
/// once per row from `MessageRow::render`) so message tints also recolor the
/// rendered message body text natively via `config.row_colors` (`0xRRGGBBAA`).
/// Why it did not, when it did not; inside that, why `above` lines do not go
/// inside the body ([`above_body`]).
fn install_body_tint(
   image: &Image<'static>,
   ix: &crate::located::LazyIndex<'_>,
   render_row: usize,
) -> Result<Result<(), String>, String> {
   let body = match crate::located::get("message::message_body", || {
      message::message_body(ix, render_row)
   }) {
      Ok(body) => body,
      Err(err) => {
         log::warn!("desktop accessories: {err}, skipping body tint");
         return Err(err);
      },
   };
   let (body_fn, msg_id_off, colors_off) = (body.func, body.message_id, body.row_colors);
   // A builder that grew arguments past what the detour forwards would read
   // stale words of the detour's frame, as 2.0.102034's eighth did.
   let forwarded = if crate::X86_CODE { BUILD_BODY_STACK_ARGS } else { ARM64_BODY_STACK_ARGS };
   if body.stack_args > forwarded {
      log::warn!(
         "desktop accessories: the message body builder reads {} stack arguments, more than the \
          {forwarded} forwarded, skipping body tint",
         body.stack_args
      );
      return Err(format!(
         "the message body builder reads {} stack arguments, more than the {forwarded} forwarded",
         body.stack_args
      ));
   }
   BODY_MSG_ID_OFFSET.store(msg_id_off, Ordering::Release);
   ROW_COLORS_OFFSET.store(colors_off, Ordering::Release);
   if !crate::X86_CODE {
      #[cfg(arm64_desktop)]
      return if arm64::install_body_tint(image, body_fn) {
         Ok(Err("not supported on arm64".to_owned()))
      } else {
         Err("the message body builder is not hooked".to_owned())
      };
      #[cfg(not(arm64_desktop))]
      return Err("not supported on this platform".to_owned());
   }

   // Scans the builder, so before it is hooked.
   #[cfg(x86_desktop)]
   let column = body_column(ix);
   #[cfg(not(x86_desktop))]
   let column = Err::<crate::headers::Column, _>("not supported on this platform".to_owned());
   // SAFETY: runs from `prepare` before Discord threads execute;
   // `build_body_detour` forwards all of `build_message_body`'s arguments:
   // the builder reads at most `BUILD_BODY_STACK_ARGS` stack words, checked
   // above, and the rest of those forwarded go unread.
   let Some(orig) = (unsafe {
      crate::hook::<BuildMessageBodyFn>(
         image,
         body_fn,
         build_body_detour as *const () as usize,
         "desktop accessories: message body tint hook failed",
      )
   }) else {
      return Err("the message body builder is not hooked".to_owned());
   };
   let _ = ORIG_BUILD_BODY.set(orig);
   log::info!(
      "desktop accessories: hooked message body tint @ {body_fn:#x} (msg_id +{msg_id_off:#x}, \
       row_colors +{colors_off:#x})"
   );
   Ok(column
      .map(|column| {
         let _ = BODY_COLUMN.set(column);
         log::info!("desktop accessories: above lines go inside message bodies");
         #[cfg(x86_desktop)]
         install_cozy_header(image, ix);
      })
      .inspect_err(|why| {
         log::warn!("desktop accessories: {why}, above lines stay under header rows");
      }))
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn build_body_detour(
   msg: *const c_void,
   config: *mut c_void,
   a2: u64,
   a3: u64,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
   s4: u64,
   s5: u64,
   s6: u64,
   s7: u64,
) -> *mut c_void {
   let Some(orig) = ORIG_BUILD_BODY.get().copied() else {
      return ptr::null_mut();
   };
   // The cozy header the builder adds takes the row's lines only while the
   // builder builds the row's own body, not a reply's inside it.
   // SAFETY: `msg` is the builder's live message.
   let own = unsafe { own_body(msg) };
   let saved = (BUILDING.replace(own), HEADER_TOOK.replace(false));
   // SAFETY: these are the body builder's own arguments, forwarded verbatim,
   // its eighth (`&mut App`) included; words past the ones the caller passed
   // are mapped stack of the caller's frame, which the builder never reads.
   let body = unsafe {
      tinting_body(msg, config, || {
         orig(msg, config, a2, a3, s0, s1, s2, s3, s4, s5, s6, s7)
      })
   };
   let under_header = HEADER_TOOK.replace(saved.1);
   BUILDING.set(saved.0);
   // SAFETY: `msg` is the builder's live message and `body` the node handle
   // it returned, on the render thread that built it.
   unsafe { above_body(msg, body, under_header) }
}

std::thread_local! {
   /// The message whose own body (`MessageRow::render`'s row's) the body
   /// builder is building on this thread, 0 outside one or in a reply's.
   static BUILDING: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
   /// Whether the cozy header that body added took its `above` lines.
   static HEADER_TOOK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The id of the message `msg` views when it is the row rendering, else 0.
///
/// # Safety
///
/// `msg` is the body builder's live `&MessageViewData`, or null.
unsafe fn own_body(msg: *const c_void) -> u64 {
   if msg.is_null() || BODY_COLUMN.get().is_none() {
      return 0;
   }
   let msg_off = BODY_MSG_ID_OFFSET.load(Ordering::Relaxed);
   // SAFETY: `msg` is Discord's live `&MessageViewData` and `msg_off` was
   // decoded from `build_message_body`'s own `message_id` read.
   let message_id = unsafe { ptr::read_unaligned(msg.cast::<u8>().add(msg_off).cast::<u64>()) };
   if message_id != 0 && message_id == current_rendering_message_id() { message_id } else { 0 }
}

/// `builder(..) -> node`, the cozy header builder
/// ([`phoenix_sigs::locate::header::CozyHeader`]),
/// all of whose integer arguments the detour forwards in place: four in
/// registers and sixteen stack words on Win64.
#[cfg(x86_desktop)]
type CozyHeaderFn = unsafe extern "C" fn(
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
) -> *mut c_void;

/// The arguments [`CozyHeaderFn`] has, registers and stack words together.
#[cfg(x86_desktop)]
const COZY_HEADER_ARGS: usize = 20;

#[cfg(x86_desktop)]
static ORIG_COZY_HEADER: OnceLock<CozyHeaderFn> = OnceLock::new();

/// Hooks the cozy header builder so the `above` lines of a row starting a
/// group go under its header row, over its content. Where it is not found or
/// hooked, they stay over the whole body, header included, as before.
#[cfg(x86_desktop)]
fn install_cozy_header(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let skip = |why: &str| {
      log::info!("desktop accessories: above lines stay over the cozy header: {why}");
   };
   // System V passes float arguments apart from the integer ones, which the
   // detour does not forward; the builder was only read on Win64.
   if !cfg!(windows) {
      return skip("only Win64 builders are known");
   }
   let cozy = match crate::located::COZY_HEADER.get(ix) {
      Ok(cozy) => cozy,
      Err(err) => return skip(&err),
   };
   // Win64 passes four in registers.
   let forwarded = COZY_HEADER_ARGS - 4;
   if cozy.stack_args > forwarded {
      return skip(&format!(
         "the cozy header builder reads {} stack arguments, more than the {forwarded} forwarded",
         cozy.stack_args
      ));
   }
   // SAFETY: runs from `prepare` before Discord threads execute;
   // `cozy_header_detour` forwards every integer argument of the builder,
   // whose stack ones were counted above, in place, and stores its original
   // before the builder can reach the detour.
   let Some(orig) = (unsafe {
      crate::hook::<CozyHeaderFn>(
         image,
         cozy.func,
         cozy_header_detour as *const () as usize,
         "desktop accessories: cozy header hook failed",
      )
   }) else {
      return skip("the cozy header builder is not hooked");
   };
   let _ = ORIG_COZY_HEADER.set(orig);
   log::info!(
      "desktop accessories: hooked the cozy header @ {:#x} ({} stack args): above lines go under \
       it",
      cozy.func,
      cozy.stack_args
   );
}

#[cfg(x86_desktop)]
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn cozy_header_detour(
   a0: usize,
   a1: usize,
   a2: usize,
   a3: usize,
   s0: usize,
   s1: usize,
   s2: usize,
   s3: usize,
   s4: usize,
   s5: usize,
   s6: usize,
   s7: usize,
   s8: usize,
   s9: usize,
   s10: usize,
   s11: usize,
   s12: usize,
   s13: usize,
   s14: usize,
   s15: usize,
) -> *mut c_void {
   let Some(orig) = ORIG_COZY_HEADER.get().copied() else {
      return ptr::null_mut();
   };
   // SAFETY: the builder's own arguments, forwarded in place; words past the
   // ones its caller passed are mapped stack of the caller's frame, which the
   // builder never reads.
   let header = unsafe {
      orig(
         a0, a1, a2, a3, s0, s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14, s15,
      )
   };
   std::panic::catch_unwind(|| {
      // SAFETY: `header` is the node handle the builder just returned, on the
      // render thread building the body it goes into.
      unsafe { under_header(header) }
   })
   .unwrap_or(header)
}

/// `header` with the `above` lines of the row whose own body is building
/// under it, or `header` as it is.
///
/// # Safety
///
/// `header` is the live node handle the cozy header builder returned, on the
/// render thread.
unsafe fn under_header(header: *mut c_void) -> *mut c_void {
   let message_id = BUILDING.get();
   let Some(column) = BODY_COLUMN.get().copied() else {
      return header;
   };
   if message_id == 0 || header.is_null() || !active() || placed_in_row(message_id) {
      return header;
   }
   let Some(lines) = above_lines(message_id).filter(|lines| !lines.is_empty()) else {
      return header;
   };
   // SAFETY: forwarded from the caller; `column` was located on this build.
   unsafe { crate::headers::column_below(header, &lines, column) }.map_or(header, |node| {
      HEADER_TOOK.set(true);
      node
   })
}

/// What the body builder did with the `above` lines of the row rendering.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BodyAbove {
   /// Drew them before its content, or they were only blanks.
   Drew,
   /// Its cozy header drew them under the header row, before the content.
   UnderHeader,
   /// None were cached yet: they go there on the next render.
   Pending,
   /// The column builders handed back no node.
   Failed,
   /// It built only another message's body (a reply's) during this row.
   Other(u64),
}

std::thread_local! {
   /// What the body builder did with the row rendering on this thread's
   /// `above` lines: `(message, what)`. `None` where it built no body.
   static BODY_ABOVE: std::cell::Cell<Option<(u64, BodyAbove)>> =
      const { std::cell::Cell::new(None) };
   /// Where each message's `above` lines go, once settled ([`placement`]).
   static PLACEMENT: std::cell::RefCell<std::collections::HashMap<u64, Placement>> =
      std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Where a message's `above` lines go where bodies take them
/// ([`BODY_COLUMN`]). Settled once per message, so its lines never go in the
/// body one frame and the row the next, which flipped them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Placement {
   /// In its body, before its content: it built one of its own.
   Body,
   /// At the top of its row, before its content: it built no body of its own
   /// (a system message, attachments or a sticker only) for [`NO_BODY_RENDERS`]
   /// renders in a row.
   Row,
   /// Renders in a row it built no body of its own; nothing drawn yet.
   Unsettled(u8),
}

/// Renders in a row a message builds no body of its own before its `above`
/// lines go at the top of its row: a body built late (the first render of a
/// row loading) takes them instead.
const NO_BODY_RENDERS: u8 = 4;

/// Messages [`PLACEMENT`] holds before it starts over: a row settles again
/// within [`NO_BODY_RENDERS`] renders.
const MOST_PLACED: usize = 4096;

/// Where `message_id`'s `above` lines go, its body having done `body` with
/// them on this render. A message whose body built them once keeps them
/// there; one that built none [`NO_BODY_RENDERS`] renders in a row keeps them
/// at the top of its row.
fn placement(message_id: u64, body: Option<BodyAbove>) -> Placement {
   let (next, settled) = settle(message_id, body);
   if settled {
      static LOGGED: AtomicUsize = AtomicUsize::new(0);
      if LOGGED.fetch_add(1, Ordering::Relaxed) < MOST_SETTLE_LOGS {
         log::info!(
            "desktop accessories: message {message_id}'s above lines settled {next:?} (its body: \
             {body:?})"
         );
      }
   }
   next
}

/// Settles logged by [`placement`], enough to show the next live test where
/// edited messages' lines went.
const MOST_SETTLE_LOGS: usize = 16;

/// Where a row draws `above` lines that settled in it ([`Placement::Row`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowSpot {
   /// At its top, before its content: nothing sits over it.
   Top,
   /// Under its content: at its top they would sit over its author's name and
   /// read as the previous message's.
   UnderContent,
}

/// [`RowSpot`] for a row that does (`has_header`) or does not start a group.
const fn row_spot(has_header: bool) -> RowSpot {
   if has_header { RowSpot::UnderContent } else { RowSpot::Top }
}

/// [`placement`], and whether this render settled it.
fn settle(message_id: u64, body: Option<BodyAbove>) -> (Placement, bool) {
   PLACEMENT
      .try_with(|map| {
         let Ok(mut map) = map.try_borrow_mut() else {
            return (Placement::Unsettled(0), false);
         };
         if map.len() >= MOST_PLACED && !map.contains_key(&message_id) {
            map.clear();
         }
         let held = map.get(&message_id).copied();
         let next = match (held, body) {
            (Some(settled @ (Placement::Body | Placement::Row)), _) => settled,
            (
               _,
               Some(
                  BodyAbove::Drew | BodyAbove::UnderHeader | BodyAbove::Pending | BodyAbove::Failed,
               ),
            ) => Placement::Body,
            (Some(Placement::Unsettled(renders)), None | Some(BodyAbove::Other(_))) => {
               let renders = renders.saturating_add(1);
               if renders >= NO_BODY_RENDERS { Placement::Row } else { Placement::Unsettled(renders) }
            },
            (None, None | Some(BodyAbove::Other(_))) => Placement::Unsettled(1),
         };
         map.insert(message_id, next);
         let settled = !matches!(next, Placement::Unsettled(_)) && held != Some(next);
         (next, settled)
      })
      .unwrap_or((Placement::Unsettled(0), false))
}

/// Whether `message_id`'s `above` lines settled at the top of its row, so a
/// body built for it after all leaves them out rather than drawing them twice.
fn placed_in_row(message_id: u64) -> bool {
   PLACEMENT
      .try_with(|map| {
         map.try_borrow()
            .is_ok_and(|map| map.get(&message_id) == Some(&Placement::Row))
      })
      .unwrap_or(false)
}

/// Logs once per kind why a row's body did not draw its `above` lines, which
/// then do not show: they never go under its content, where they would flip.
fn note_above_missed(message_id: u64, body: Option<BodyAbove>) {
   static LOGGED: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
   let (kind, reason) = match body {
      None => (0, "no message body built during the row render".to_owned()),
      Some(BodyAbove::Failed) => (1, "the body column builders returned no node".to_owned()),
      Some(BodyAbove::Other(other)) => (2, format!("only message {other}'s body was built")),
      Some(BodyAbove::Drew | BodyAbove::UnderHeader | BodyAbove::Pending) => return,
   };
   if !LOGGED[kind].swap(true, Ordering::Relaxed) {
      log::info!(
         "desktop accessories: message {message_id}'s above lines not drawn ({reason}); \
          they are never drawn under its content"
      );
   }
}

/// Logs once that a body read its row's id (`body == row`), and once that one
/// did not, so a live log shows whether the body's id offset is right: one
/// that never matches its row leaves every row bodiless.
fn note_body_match(body: u64, row: u64) {
   static LOGGED: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
   if row == 0 {
      return;
   }
   let matched = body == row;
   if !LOGGED[usize::from(matched)].swap(true, Ordering::Relaxed) {
      if matched {
         log::info!("desktop accessories: message {row}'s body read its row's id");
      } else {
         log::info!(
            "desktop accessories: a body read message id {body} while row {row} rendered (a \
             reply's, or a wrong id offset if no body ever reads its row's)"
         );
      }
   }
}

/// Whether `item` is an `above` line, read the same way by the body and the
/// row wrapper so they agree on what the body drew.
const fn is_above(item: &RenderedAccessory) -> bool {
   item.row.above && !item.header && !item.text.is_empty()
}

/// `message_id`'s cached `above` lines as plain text, one per line of text,
/// in their colors, or `None` when it has none. Markup shows as phones show
/// it ([`phoenix_runtime::markup::plain`]). A settled entry keeps them built
/// ([`Above`]); only a pending one builds them again.
fn above_lines(message_id: u64) -> Option<AboveLines> {
   let cache = CACHE.read().ok()?;
   let entry = cache.get(message_id)?;
   let items = entry.shown();
   if !items.iter().any(is_above) {
      return None;
   }
   let lines = match entry {
      CacheEntry::Pending(_) => plain_lines(items, crate::markup::now()),
      CacheEntry::Partial(_, above) | CacheEntry::Ready(_, above) => above.lines(items),
   };
   drop(cache);
   Some(lines)
}

/// Whether markup goes into `items`' `above` lines, so they date relative
/// timestamps by the clock.
fn timed(items: &[RenderedAccessory]) -> bool {
   items.iter().any(|item| is_above(item) && item.markup.is_some())
}

/// `items`' `above` lines as plain text at `now`, one per line of text, in
/// their colors, as the body hands them to Discord.
fn plain_lines(items: &[RenderedAccessory], now: i64) -> AboveLines {
   let clock = crate::markup::clock();
   let mut lines = Vec::new();
   for item in items.iter().filter(|item| is_above(item)) {
      let text = item.markup.as_ref().map_or_else(
         || item.text.clone(),
         |prepared| {
            phoenix_runtime::markup::plain(&prepared.markup, &prepared.names, &clock, now)
         },
      );
      lines.extend(
         text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| (crate::headers::SmolStr::line(line), item.color)),
      );
   }
   lines.into()
}

/// `body` with the `above` lines of the row rendering it drawn first, before
/// its content, where the column setters were found
/// ([`BODY_COLUMN`]). Only the body of the row `MessageRow::render` is
/// drawing takes them; replies and other views keep theirs bare. A body whose
/// cozy header already took them (`under_header`, [`under_header`]) keeps
/// them there: over the whole body they sat over its author's name.
///
/// # Safety
///
/// `msg` is the body builder's live message and `body` the node handle it
/// returned, on the render thread.
unsafe fn above_body(msg: *const c_void, body: *mut c_void, under_header: bool) -> *mut c_void {
   let Some(column) = BODY_COLUMN.get().copied() else {
      return body;
   };
   if !active() || msg.is_null() || body.is_null() {
      return body;
   }
   let msg_off = BODY_MSG_ID_OFFSET.load(Ordering::Relaxed);
   // SAFETY: `msg` is Discord's live `&MessageViewData` and `msg_off` was
   // decoded from `build_message_body`'s own `message_id` read.
   let message_id = unsafe { ptr::read_unaligned(msg.cast::<u8>().add(msg_off).cast::<u64>()) };
   let rendering = current_rendering_message_id();
   note_body_match(message_id, rendering);
   if message_id == 0 || message_id != rendering {
      // A reply's body, say; the row's own body overwrites this.
      if rendering != 0 {
         BODY_ABOVE.with(|slot| {
            if slot.get().is_none() {
               slot.set(Some((rendering, BodyAbove::Other(message_id))));
            }
         });
      }
      return body;
   }
   let set = |what| BODY_ABOVE.with(|slot| slot.set(Some((message_id, what))));
   if under_header {
      set(BodyAbove::UnderHeader);
      note_spot(message_id, AboveSpot::UnderHeader);
      return body;
   }
   let Ok(lines) = std::panic::catch_unwind(|| above_lines(message_id)) else {
      set(BodyAbove::Failed);
      return body;
   };
   let lines = match lines {
      Some(lines) if !lines.is_empty() => lines,
      // Lines of only blanks count as drawn, as nothing.
      Some(_) => {
         set(BodyAbove::Drew);
         return body;
      },
      None => {
         set(BodyAbove::Pending);
         return body;
      },
   };
   if placed_in_row(message_id) {
      // Its row draws them: a body it built after settling there (an edit
      // that gave it text) never draws them a second time.
      return body;
   }
   // SAFETY: forwarded from the caller; `column` was located on this build.
   // On failure the handle handed back replaces `body`: the inset read may
   // have swapped it for a copy.
   unsafe { crate::headers::column_above(body, &lines, column) }.map_or_else(
      |body| {
         set(BodyAbove::Failed);
         body
      },
      |node| {
         set(BodyAbove::Drew);
         note_spot(message_id, AboveSpot::AboveContent);
         node
      },
   )
}

/// Where a body drew a message's `above` lines, for [`note_spot`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AboveSpot {
   /// Under its cozy header row, before its content.
   UnderHeader,
   /// Over the whole body: its content, or a compact row's one line.
   AboveContent,
}

impl AboveSpot {
   const fn describe(self) -> &'static str {
      match self {
         Self::UnderHeader => "under the header",
         Self::AboveContent => "above content",
      }
   }
}

/// Messages [`note_spot`] logged a spot for, so the next live test shows
/// where each edited message's lines went once rather than every frame.
const MOST_SPOT_LOGS: usize = 64;

std::thread_local! {
   /// Where [`note_spot`] last logged each message's lines.
   static SPOTS: std::cell::RefCell<std::collections::HashMap<u64, AboveSpot>> =
      std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Whether `message_id`'s lines going to `spot` are news: the first spot
/// seen for it, or a different one than last time.
fn spot_changed(message_id: u64, spot: AboveSpot) -> bool {
   SPOTS
      .try_with(|spots| {
         spots.try_borrow_mut().is_ok_and(|mut spots| {
            if spots.len() >= MOST_PLACED && !spots.contains_key(&message_id) {
               spots.clear();
            }
            spots.insert(message_id, spot) != Some(spot)
         })
      })
      .unwrap_or(false)
}

/// Logs once per message (and again when it moves) where a body drew its
/// `above` lines.
fn note_spot(message_id: u64, spot: AboveSpot) {
   static LOGGED: AtomicUsize = AtomicUsize::new(0);
   if spot_changed(message_id, spot) && LOGGED.fetch_add(1, Ordering::Relaxed) < MOST_SPOT_LOGS {
      log::info!(
         "desktop accessories: message {message_id}'s above line placed {}",
         spot.describe()
      );
   }
}

/// Runs `build` with the body text colors plugins asked for the message
/// `msg` views, if any.
///
/// # Safety
///
/// `msg` and `config` are the live arguments `build` passes to the body
/// builder.
unsafe fn tinting_body<R>(msg: *const c_void, config: *mut c_void, build: impl FnOnce() -> R) -> R {
   if !active() || msg.is_null() || config.is_null() {
      return build();
   }

   let msg_off = BODY_MSG_ID_OFFSET.load(Ordering::Relaxed);
   // SAFETY: `msg` is Discord's live `&MessageViewData` and `msg_off` was
   // decoded from `build_message_body`'s own `message_id` read.
   let message_id = unsafe { ptr::read_unaligned(msg.cast::<u8>().add(msg_off).cast::<u64>()) };
   let Some(color) = (message_id != 0)
      .then(|| cached_body_color(message_id))
      .flatten()
   else {
      return build();
   };

   let base_off = ROW_COLORS_OFFSET.load(Ordering::Relaxed);
   // SAFETY: `config` lives on `MessageRow::render`'s thread-local stack frame;
   // we temporarily override the two POD `u32` `0xRRGGBBAA` body text color
   // slots (`row_colors + 0x00` default and `+ 0x34` pending/muted) and restore
   // them on return.
   unsafe {
      let default_ptr = config.cast::<u8>().add(base_off);
      let muted_ptr = config.cast::<u8>().add(base_off + ROW_COLORS_MUTED_DELTA);
      let saved_default = default_ptr.cast::<u32>().read_unaligned();
      let saved_muted = muted_ptr.cast::<u32>().read_unaligned();
      default_ptr
         .cast::<u32>()
         .write_unaligned(color.over(saved_default));
      muted_ptr
         .cast::<u32>()
         .write_unaligned(color.over(saved_muted));
      let out = build();
      default_ptr.cast::<u32>().write_unaligned(saved_default);
      muted_ptr.cast::<u32>().write_unaligned(saved_muted);
      out
   }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn render_row_detour(
   sret: *mut RawAnyElement,
   row: *const c_void,
   a2: usize,
   a3: usize,
   s0: usize,
   s1: usize,
   s2: usize,
   s3: usize,
   s4: usize,
   s5: usize,
   s6: usize,
   #[cfg(not(windows))] f0: f32,
) -> *mut RawAnyElement {
   let Some(orig) = ORIG_RENDER_ROW.get().copied() else {
      return sret;
   };
   // SAFETY: only decoded Window and App slots are read from these arguments.
   let render = unsafe {
      RenderContext::capture(
         RENDER_ARGS.get().copied(),
         &[sret.addr(), row.addr(), a2, a3, s0, s1, s2, s3, s4, s5, s6],
      )
   };
   let message_id = if row.is_null() {
      0
   } else {
      let offset = MSG_ID_OFFSET.load(Ordering::Relaxed);
      // SAFETY: `row` is Discord's live `&MessageRow` and `offset` was decoded
      // from its `message-content-{id}` formatting read.
      unsafe { row.cast::<u8>().add(offset).cast::<u64>().read_unaligned() }
   };
   if !row.is_null() {
      double_click::pane::note(message_id, &[a2]);
      // SAFETY: the row holds its message's `Arc` at the decoded `ROW_RC`, the
      // message `ROW_VALUE` into it, alive while the row renders.
      unsafe {
         let rc = row
            .cast::<u8>()
            .add(ROW_RC.load(Ordering::Relaxed))
            .cast::<[u8; 8]>()
            .read_unaligned();
         let rc = std::ptr::with_exposed_provenance::<u8>(usize::from_ne_bytes(rc));
         if !rc.is_null() {
            crate::rows::rendering(rc.add(ROW_VALUE.load(Ordering::Relaxed)), message_id);
         }
      }
   }
   let prev = RENDERING.with(|slot| slot.replace(message_id));
   let prev_body = BODY_ABOVE.with(|slot| slot.replace(None));
   // SAFETY: forwards all arguments verbatim to the original
   // `MessageRow::render`.
   let out = unsafe {
      orig(sret, row, a2, a3, s0, s1, s2, s3, s4, s5, s6, #[cfg(not(windows))] f0)
   };
   RENDERING.with(|slot| slot.set(prev));
   let body = BODY_ABOVE
      .with(|slot| slot.replace(prev_body))
      .filter(|&(id, _)| id == message_id)
      .map(|(_, what)| what);

   if !sret.is_null() {
      decorate(sret, message_id, render, body);
   }
   out
}

/// Wraps the row `sret` rendered for `message_id` with the accessories
/// plugins returned for it. `body` is what its body did with the `above`
/// lines ([`above_body`]), `None` where none was built.
fn decorate(
   sret: *mut RawAnyElement,
   message_id: u64,
   render: RenderContext,
   body: Option<BodyAbove>,
) {
   if message_id == 0 || !WRAPS_ROWS.load(Ordering::Acquire) {
      return;
   }
   double_click::wrap_row(sret, message_id);
   if !active() {
      return;
   }

   let Some(items) = lookup_cached(message_id, render) else {
      return;
   };

   let tint = items.iter().rev().find_map(|item| item.tint);
   let row = crate::row_style::RowStyle::merged(items.iter().map(|item| &item.row));
   let fold = row.fold(crate::row_style::is_opened(message_id));
   // A message without a header draws its `message-header` pieces as one row,
   // icons included, under the content.
   let (header, rest): (Vec<_>, Vec<_>) = items.into_iter().partition(|item| item.header);
   let header = header.iter().map(RenderedAccessory::piece).collect::<Vec<_>>();
   let (above, lines): (Vec<_>, Vec<_>) = rest
      .into_iter()
      .filter(|item| !item.text.is_empty())
      .partition(is_above);
   // Where bodies take them, `above` lines go in the body of a message that
   // builds one, before the content: drawing them anywhere else on a frame
   // the body missed is what flipped them under it and back. Ones the body
   // had not seen yet arrived during this render and go there on the next.
   // A message that builds no body of its own keeps them at the top of its
   // row once that settled ([`placement`]), never over a header: a row that
   // starts a group draws them under its content ([`row_spot`]). Without the
   // column setters the row draws them.
   let mut at_top = false;
   let above = if BODY_COLUMN.get().is_some() && !above.is_empty() {
      match placement(message_id, body) {
         Placement::Row => {
            at_top = row_spot(crate::headers::has_header(message_id)) == RowSpot::Top;
            above
         },
         Placement::Body => {
            if body == Some(BodyAbove::Pending) {
               render.redraw_tint();
            } else {
               note_above_missed(message_id, body);
            }
            Vec::new()
         },
         Placement::Unsettled(_) => {
            // Rendered again until it settles, so the lines do not wait for
            // an unrelated frame.
            render.redraw_tint();
            Vec::new()
         },
      }
   } else if BODY_COLUMN.get().is_some() {
      Vec::new()
   } else {
      above
   };
   let line = |item: RenderedAccessory| {
      gpui::Line {
         text:   item.text,
         color:  item.color,
         markup: item.markup,
      }
   };
   let mut above = above.into_iter().map(line).collect::<Vec<_>>();
   let mut lines = lines.into_iter().map(line).collect::<Vec<_>>();
   // Lines above a row that starts a group would sit over its author's name,
   // where they read as the previous message's. Such a row draws them first
   // under its content instead; only a headerless one keeps them at its top.
   if !at_top && !above.is_empty() && crate::headers::has_header(message_id) {
      above.append(&mut lines);
      lines = std::mem::take(&mut above);
   }
   if lines.is_empty()
      && above.is_empty()
      && header.is_empty()
      && tint.is_none()
      && row.background.is_none()
      && fold == crate::row_style::Fold::None
   {
      return;
   }
   let layout = crate::row_style::Layout {
      background: row.background,
      above:      &above,
      fold,
   };

   let _ = std::panic::catch_unwind(|| {
      gpui::with_app(render.app, || {
         gpui::wrap_with_accessories(sret, &header, message_id, &lines, tint, &layout);
      });
   });
}

/// Locates and hooks Desktop Phoenix's same-client optimistic message delete
/// (`Store::delete_message`), so deleting a message from this client respects
/// `MESSAGE_DELETE` `before` hooks (such as `message-logger`).
pub fn install_optimistic_delete(
   image: &Image<'static>,
   ix: &crate::located::LazyIndex<'_>,
) -> Outcome {
   let Some(del_fn) = phoenix_runtime::gateway::original_handler("MESSAGE_DELETE") else {
      log::warn!(
         "desktop accessories: MESSAGE_DELETE handler not found, skipping optimistic delete hook"
      );
      return Outcome::Failed("MESSAGE_DELETE handler not found".to_owned());
   };
   let found = crate::located::get("settings::optimistic_delete", || {
      ix.func(del_fn)
         .and_then(|handler| settings::optimistic_delete(ix, handler))
   })
   .map(|found| found.hooked(crate::X86_CODE));
   let (funcs, ids) = match found {
      Ok(Some(hooked)) => hooked,
      // 2498 and 2.0.100825 delete your own message through pending actions,
      // which `pending_delete` hooks.
      Ok(None) => {
         log::info!(
            "desktop accessories: no same-client optimistic delete outside ephemeral dismissals"
         );
         return Outcome::Skipped(
            "this build deletes through pending actions, which pending_delete hooks".to_owned(),
         );
      },
      Err(err) => {
         log::warn!("desktop accessories: {err}, skipping optimistic delete hook");
         return Outcome::Failed(err);
      },
   };
   if let settings::DeleteIds::Args {
      channel, message, ..
   } = ids
      && usize::from(channel.max(message)) >= DELETE_ARGS
   {
      log::warn!(
         "desktop accessories: delete ids past argument {DELETE_ARGS}, skipping optimistic delete"
      );
      return Outcome::Failed(format!("delete ids past argument {DELETE_ARGS}"));
   }
   let mut tally = crate::health::Tally::default();
   for (index, &func) in funcs.iter().take(MAX_DELETES).enumerate() {
      // SAFETY: runs from `prepare` before Discord threads execute; each
      // detour forwards every argument of the store delete, in every form.
      let hooked = unsafe { hook_delete(image, func, DETOURS[index], ids) };
      let Some(orig) = tally.note(&format!("optimistic delete @ {func:#x}"), hooked) else {
         continue;
      };
      let _ = ORIG_OPT_DELETE[index].set((orig, ids));
      log::info!("desktop accessories: hooked same-client optimistic delete @ {func:#x}");
   }
   tally.outcome()
}

/// Hooks one delete. One returning through `x8` on arm64 goes through sret
/// thunks that move the slot first and carry all eight argument registers.
///
/// # Safety
///
/// As for [`crate::hook`], with `func` taking `ids`' arguments.
unsafe fn hook_delete(
   image: &Image<'static>,
   func: usize,
   detour: OptimisticDeleteFn,
   ids: settings::DeleteIds,
) -> Option<OptimisticDeleteFn> {
   const WHAT: &str = "desktop accessories: optimistic delete hook failed";
   let detour = detour as *const () as usize;
   #[cfg(arm64_desktop)]
   if matches!(ids, settings::DeleteIds::Args { sret: true, .. }) {
      // SAFETY: forwarded from the caller; the detour takes the slot first.
      return unsafe { crate::typed(image.hook_sret_entry_full(func, detour), WHAT) };
   }
   #[cfg(not(arm64_desktop))]
   let _ = ids;
   // SAFETY: forwarded from the caller.
   unsafe { crate::hook::<OptimisticDeleteFn>(image, func, detour, WHAT) }
}

/// The client's own message deletes, one detour and original each; arm64
/// Discord has two.
const MAX_DELETES: usize = 2;
const DETOURS: [OptimisticDeleteFn; MAX_DELETES] = [
   optimistic_delete_detour::<0>,
   optimistic_delete_detour::<1>,
];

/// Integer arguments each detour takes and forwards.
const DELETE_ARGS: usize = 9;

/// A message id no snowflake reaches, for a delete told to remove nothing.
static NO_MESSAGE: u64 = u64::MAX;

unsafe extern "C" fn optimistic_delete_detour<const N: usize>(
   a0: u64,
   a1: u64,
   a2: u64,
   a3: u64,
   a4: u64,
   a5: u64,
   a6: u64,
   a7: u64,
   a8: u64,
) -> u64 {
   let Some(&(orig, ids)) = ORIG_OPT_DELETE[N].get() else {
      return 0;
   };
   let mut args = [a0, a1, a2, a3, a4, a5, a6, a7, a8];
   let (ch_ptr, msg_ptr) = match ids {
      settings::DeleteIds::Array => {
         let ids = a1 as *const *const u64;
         if ids.is_null() {
            (ptr::null(), ptr::null())
         } else {
            // SAFETY: `ids` points to `[&channel_id, &message_id]` in
            // `Command::DeleteMessage`.
            unsafe { (ptr::read(ids), ptr::read(ids.add(1))) }
         }
      },
      settings::DeleteIds::Args {
         channel, message, ..
      } => {
         (
            args[usize::from(channel)] as *const u64,
            args[usize::from(message)] as *const u64,
         )
      },
      settings::DeleteIds::NoMessage => (ptr::null(), ptr::null()),
   };
   if !ch_ptr.is_null() && !msg_ptr.is_null() {
      // SAFETY: both point to the caller's live `u64` ids for this call.
      let (channel_id, message_id) = unsafe { (ptr::read(ch_ptr), ptr::read(msg_ptr)) };
      if channel_id != 0
         && message_id != 0
         && std::panic::catch_unwind(|| {
            phoenix_runtime::gateway::check_optimistic_delete(channel_id, message_id)
         })
         .unwrap_or(false)
      {
         let settings::DeleteIds::Args {
            message,
            sret: true,
            ..
         } = ids
         else {
            return 0;
         };
         // A delete returning through a slot has to fill it, so it runs on
         // an id it finds nothing under and returns that it removed nothing.
         args[usize::from(message)] = ptr::from_ref(&NO_MESSAGE) as u64;
      }
   }
   let [a0, a1, a2, a3, a4, a5, a6, a7, a8] = args;
   // SAFETY: forwards every argument word to the original optimistic delete,
   // the message id swapped only for one it never stored.
   unsafe { orig(a0, a1, a2, a3, a4, a5, a6, a7, a8) }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn argb_to_rgba_preserves_channels_and_alpha() {
      assert_eq!(argb_to_rgba(0xFFF2_3F43), 0xF23F_43FF);
      assert_eq!(argb_to_rgba(0x8058_65F2), 0x5865_F280);
      assert_eq!(argb_to_rgba(0x00F2_3F43), 0xF23F_43FF);
      assert_eq!(argb_to_rgba(0), 0);
   }

   #[test]
   fn text_color_mixes_into_the_theme_text_by_its_alpha() {
      let theme = 0xDBDE_E1FF;
      // 0x4D is 30% of 255: each channel moves 30% of the way to red.
      assert_eq!(BodyColor::Mix(0x4DFF_0000).over(theme), 0xE69B_9DFF);
      assert_eq!(BodyColor::Mix(0xFFFF_0000).over(theme), 0xFF00_00FF);
      // No alpha counts as opaque, as for every plugin color.
      assert_eq!(BodyColor::Mix(0x00FF_0000).over(theme), 0xFF00_00FF);
      // The text keeps its own alpha.
      assert_eq!(BodyColor::Mix(0xFF00_FF00).over(0x1020_3080), 0x00FF_0080);
      // A tint ignores the theme's color.
      assert_eq!(BodyColor::Tint(0xFF00_FF00).over(theme), 0x00FF_00FF);
   }

   #[test]
   fn oklab_mix_matches_css_color_mix() {
      let theme = 0xDBDE_E1FF;
      // The ends are the colors themselves, the text's alpha kept.
      assert_eq!(BodyColor::OklabMix(0x00FF_0000).over(theme), 0xFF00_00FF);
      assert_eq!(BodyColor::OklabMix(0xFF00_FF00).over(0x1020_3080), 0x00FF_0080);
      // `color-mix(in oklab, red 50%, white)` is about rgb(255, 162, 145).
      let [r, g, b, a] = BodyColor::OklabMix(0x80FF_0000).over(0xFFFF_FFFF).to_be_bytes();
      assert_eq!((r, a), (255, 255));
      assert!((158..=166).contains(&g) && (140..=150).contains(&b), "{g} {b}");
   }

   #[test]
   fn above_lines_settle_once_per_message() {
      // A row without a body of its own settles at its top after a few
      // renders, and stays there when a body shows up after all.
      let row = 0xA0_0001;
      for _ in 1..NO_BODY_RENDERS {
         assert!(matches!(placement(row, None), Placement::Unsettled(_)));
      }
      assert_eq!(placement(row, Some(BodyAbove::Other(7))), Placement::Row);
      assert!(placed_in_row(row));
      assert_eq!(placement(row, Some(BodyAbove::Drew)), Placement::Row);
      // A row whose body took them keeps them there, even on a render that
      // built no body.
      let body = 0xA0_0002;
      assert_eq!(placement(body, Some(BodyAbove::Pending)), Placement::Body);
      for _ in 0..NO_BODY_RENDERS {
         assert_eq!(placement(body, None), Placement::Body);
      }
      assert!(!placed_in_row(body));
   }

   #[test]
   fn settling_is_reported_once_and_rows_never_go_over_headers() {
      let row = 0xA0_0003;
      for _ in 1..NO_BODY_RENDERS {
         assert!(!settle(row, None).1);
      }
      assert_eq!(settle(row, None), (Placement::Row, true));
      assert_eq!(settle(row, None), (Placement::Row, false));
      let body = 0xA0_0004;
      assert_eq!(settle(body, Some(BodyAbove::Drew)), (Placement::Body, true));
      assert_eq!(settle(body, Some(BodyAbove::Drew)), (Placement::Body, false));
      // A bodiless row starting a group keeps its lines off its author's name.
      assert_eq!(row_spot(true), RowSpot::UnderContent);
      assert_eq!(row_spot(false), RowSpot::Top);
   }

   #[test]
   fn lines_under_the_cozy_header_settle_in_the_body() {
      // The header took them: the row draws none of its own, and a later
      // render without a header (a continuation) keeps them in the body.
      let grouped = 0xA0_0005;
      assert_eq!(settle(grouped, Some(BodyAbove::UnderHeader)), (Placement::Body, true));
      assert_eq!(placement(grouped, Some(BodyAbove::Drew)), Placement::Body);
      assert_eq!(placement(grouped, None), Placement::Body);
      assert!(!placed_in_row(grouped));
   }

   #[test]
   fn spots_log_once_per_message_and_again_when_they_move() {
      let message = 0xA0_0006;
      assert!(spot_changed(message, AboveSpot::UnderHeader));
      assert!(!spot_changed(message, AboveSpot::UnderHeader));
      // A row that stopped starting a group draws them over its content.
      assert!(spot_changed(message, AboveSpot::AboveContent));
      assert!(!spot_changed(message, AboveSpot::AboveContent));
      assert!(spot_changed(0xA0_0007, AboveSpot::AboveContent));
      assert_eq!(AboveSpot::UnderHeader.describe(), "under the header");
      assert_eq!(AboveSpot::AboveContent.describe(), "above content");
   }
}

/// `MessageRow::render` on macOS, arm64 ([`message::message_row`]).
///
/// It takes `x0` the row, `x1`..`x7`, `d0` and one stack word, and returns
/// the 0x20-byte `AnyElement` through `x8`, which a Rust `extern "C"` function
/// returning [`RawAnyElement`] does too, so the detour is native. Extra stack
/// words are read from the caller's frame and passed back unchanged.
#[cfg(arm64_desktop)]
mod arm64 {
   use std::{
      ffi::c_void,
      sync::OnceLock,
   };

   use phoenix_hook::image::Image;
   use phoenix_sigs::locate::message::MessageRow;

   use super::{
      RENDERING,
      RawAnyElement,
      RenderContext,
      decorate,
   };

   type RenderFn = unsafe extern "C" fn(
      row: *const u8,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
      a5: usize,
      a6: usize,
      a7: usize,
      f0: f64,
      f1: f64,
      f2: f64,
      f3: f64,
      s0: usize,
      s1: usize,
      s2: usize,
      s3: usize,
   ) -> RawAnyElement;

   static ORIG: OnceLock<RenderFn> = OnceLock::new();
   static ROW: OnceLock<MessageRow> = OnceLock::new();

   /// Hooks the row render, returning whether it did.
   pub fn install(image: &Image<'static>, row: MessageRow) -> bool {
      // SAFETY: runs from `prepare` before Discord's threads; `detour` has the
      // render's arm64 signature.
      let Some(orig) = (unsafe {
         crate::hook::<RenderFn>(
            image,
            row.func,
            detour as *const () as usize,
            "desktop accessories: MessageRow hook failed",
         )
      }) else {
         return false;
      };
      let _ = ORIG.set(orig);
      let _ = ROW.set(row);
      log::info!("desktop accessories: hooked MessageRow render {row:x?}");
      true
   }

   type BodyFn = unsafe extern "C" fn(
      *const c_void,
      *mut c_void,
      usize,
      usize,
      usize,
      usize,
      usize,
   ) -> Returned;

   /// What the builder leaves in `x0` and `x1`, passed back as is.
   #[repr(C)]
   struct Returned(usize, usize);

   static BODY: OnceLock<BodyFn> = OnceLock::new();

   /// Hooks the body builder, returning whether it did.
   pub fn install_body_tint(image: &Image<'static>, func: usize) -> bool {
      // SAFETY: runs from `prepare` before Discord's threads; `body_detour` has
      // the builder's arm64 signature.
      let Some(orig) = (unsafe {
         crate::hook::<BodyFn>(
            image,
            func,
            body_detour as *const () as usize,
            "desktop accessories: message body tint hook failed",
         )
      }) else {
         return false;
      };
      let _ = BODY.set(orig);
      log::info!("desktop accessories: hooked message body tint @ {func:#x}");
      true
   }

   unsafe extern "C" fn body_detour(
      view: *const c_void,
      config: *mut c_void,
      a2: usize,
      a3: usize,
      a4: usize,
      a5: usize,
      a6: usize,
   ) -> Returned {
      let orig = *BODY.get().expect("the detour only runs once BODY is set");
      // SAFETY: these are the body builder's own arguments, forwarded verbatim.
      unsafe { super::tinting_body(view, config, || orig(view, config, a2, a3, a4, a5, a6)) }
   }

   /// The message the row renders, `row.rc -> Rc<Message>`, and its id.
   ///
   /// # Safety
   ///
   /// `row` is the live row the render was called with.
   unsafe fn row_message(row: *const u8) -> Option<(*const u8, u64)> {
      let at = ROW.get()?;
      // SAFETY: the render loads the `Rc` from `row + rc` and hands
      // `rc + value` to the helper that formats `id`.
      unsafe {
         let rc = row.add(at.rc).cast::<*const u8>().read_unaligned();
         if rc.is_null() {
            return None;
         }
         let message = rc.add(at.value);
         Some((message, message.add(at.message_id).cast::<u64>().read_unaligned()))
      }
   }

   unsafe extern "C" fn detour(
      row: *const u8,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
      a5: usize,
      a6: usize,
      a7: usize,
      f0: f64,
      f1: f64,
      f2: f64,
      f3: f64,
      s0: usize,
      s1: usize,
      s2: usize,
      s3: usize,
   ) -> RawAnyElement {
      let orig = *ORIG.get().expect("the detour only runs once ORIG is set");
      // SAFETY: only decoded Window and App slots are read from the live render.
      let render = unsafe {
         RenderContext::capture(
            ROW.get().and_then(|row| row.redraw),
            &[row.addr(), a1, a2, a3, a4, a5, a6, a7, s0, s1, s2, s3],
         )
      };
      let (message, id) = if row.is_null() {
         (std::ptr::null(), 0)
      } else {
         // SAFETY: `row` is the render's live row.
         unsafe { row_message(row) }.unwrap_or((std::ptr::null(), 0))
      };
      let valid = (1 << 32..1 << 63).contains(&id);
      if valid {
         // SAFETY: the row's message stays alive while it renders.
         unsafe { crate::rows::rendering(message, id) };
         // `x1` is the frame pointer x86 passes third; the next two are tried
         // too since this ABI is untested.
         crate::double_click::pane::note(id, &[a1, a2, a3]);
      }
      let prev = RENDERING.with(|slot| slot.replace(if valid { id } else { 0 }));
      crate::headers::arm64::clear_last_name_node();
      // SAFETY: forwards every register and the stack words to the render.
      let mut out = unsafe {
         orig(
            row, a1, a2, a3, a4, a5, a6, a7, f0, f1, f2, f3, s0, s1, s2, s3,
         )
      };
      crate::headers::arm64::clear_last_name_node();
      RENDERING.with(|slot| slot.set(prev));
      if valid {
         decorate(&raw mut out, id, render);
      }
      out
   }
}
