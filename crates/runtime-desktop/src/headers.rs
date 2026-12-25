//! Plugin icons and text after the author's name in message headers
//! (`phoenix.ui.addMessageHeaderDecoration`) on Desktop Phoenix.
//!
//! Headers are Discord's own `Rc<Node>` trees, not GPUI elements. Each display
//! mode's header row adds the name wrapper with one `child_node` call, found by
//! [`header::message_header`]; those calls are pointed at [`name_detour`],
//! which adds the decorations' icons as Discord's node SVG leaves right after,
//! and their text as nodes of its own ([`header::node_text`]). `side: "end"`
//! decorations wait for the next call, which adds the rest of the row
//! ([`header::header_ends`]), and follow it.
//!
//! The header only knows the message id, so a worker looks its author up in
//! Phoenix's message store once per message.
//!
//! A message tint also colors the name: the name producer takes the role color
//! as an argument ([`header::name_color`]), which a detour swaps for the tint.

use std::{
   cell::RefCell,
   collections::HashSet,
   ffi::c_void,
   sync::{
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
      mpsc,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::Decoration;
use phoenix_sigs::locate::{
   Frame,
   header,
};

use crate::{
   accessories::{
      self,
      RenderedAccessory,
      Side,
      redraw,
   },
   cache::BoundedCache,
   health::{
      Outcome,
      Tally,
   },
   members::{
      HEADERS,
      MIN_SNOWFLAKE,
   },
};

/// `child_node(node, child) -> node`, `Rc<Node>` handles in and out.
type ChildNodeFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
/// `svg_new(out, path ptr, path len, size)`, writing a node SVG leaf.
type SvgNewFn = unsafe extern "C" fn(*mut u8, *const u8, usize, f32) -> *mut u8;
/// `push_svg(node, &leaf) -> node`, moving the leaf into a child.
type PushSvgFn = unsafe extern "C" fn(*mut c_void, *mut u8) -> *mut c_void;
/// `node_new() -> node`.
type NodeNewFn = unsafe extern "C" fn() -> *mut c_void;
/// `text_color(node, rgba) -> node`.
type TextColorFn = unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void;
/// `push_text(node, &text) -> node`, moving the text into a child.
type PushTextFn = unsafe extern "C" fn(*mut c_void, *const SmolStr) -> *mut c_void;
/// `typography(node, style) -> node`.
type TypographyFn = unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void;
/// `scale(px) -> px`.
type ScaleFn = unsafe extern "C" fn(f32) -> f32;
/// `skip_second() -> bool` of an inlined scale.
type SkipFn = unsafe extern "C" fn() -> bool;
/// `read(setting) -> f32` of an inlined scale.
type ReadFn = unsafe extern "C" fn(*const c_void) -> f32;
/// `line_height(node, px) -> node`.
type LineHeightFn = unsafe extern "C" fn(*mut c_void, f32) -> *mut c_void;

/// Room for the leaf, which is 0x38 bytes on builds so far; a larger one turns
/// the feature off.
const LEAF_WORDS: usize = 32;
/// The box each header icon gets, in px, where the name's line height
/// ([`header::NameStyle::height`]) is unknown. Icons get the line height
/// itself: a taller box made the row taller than the name, which the row then
/// centred at a fractional offset (1.5 device px at 150%), and since GPUI
/// snaps icons and glyphs to device pixels apart, icons bobbed a pixel against
/// the name. Plugins place the shape inside it with their SVG's viewBox.
/// Discord scales node SVG sizes by its zoom itself (the icon measured 1.5
/// times as large at 150%), so this stays in px where GPUI rows use rems.
const ICON_SIZE: f32 = 22.0;
/// One detour per header builder.
const SITES: usize = header::MAX_HEADER_BUILDERS;

pub struct Symbols {
   nodes: Nodes,
   /// `[frame+slot]` holds the message id at each site.
   slots: Vec<usize>,
}

/// Discord's node builders that decorations are drawn with.
struct Nodes {
   child_node: ChildNodeFn,
   svg_new:    SvgNewFn,
   push_svg:   PushSvgFn,
   svg_color:  usize,
   /// Absent where [`header::node_text`] missed, so only icons are drawn.
   text:       Option<TextFns>,
}

struct TextFns {
   new:   NodeNewFn,
   color: TextColorFn,
   push:  PushTextFn,
   /// Absent where [`header::name_style`] missed, so text keeps GPUI's font.
   style: Option<NameStyle>,
}

/// The name's typography, set on text so it lines up with the name.
struct NameStyle {
   typography:  TypographyFn,
   style:       u32,
   scale:       Scale,
   line_height: LineHeightFn,
   height:      f32,
}

/// [`header::Scale`] with its functions typed.
enum Scale {
   Call(ScaleFn),
   Inline {
      skip_second: SkipFn,
      read:        ReadFn,
      first:       usize,
      second:      usize,
   },
}

impl Scale {
   /// `px` at Discord's zoom, as the name's own line height gets it.
   ///
   /// # Safety
   ///
   /// The functions and settings are the ones the locator found on this
   /// build, called where Discord's render code calls them.
   unsafe fn apply(&self, px: f32) -> f32 {
      // SAFETY: forwarded from the caller.
      unsafe {
         match *self {
            Self::Call(scale) => scale(px),
            Self::Inline {
               skip_second,
               read,
               first,
               second,
            } => {
               let scaled = px * read(first as *const c_void);
               if skip_second() {
                  scaled
               } else {
                  scaled * read(second as *const c_void)
               }
            },
         }
      }
   }
}

/// The `SmolStr` Discord keeps node text in, built so it owns nothing: up to
/// 23 bytes inline after the length byte, longer text as a `&'static str`.
/// Owning nothing, a copy is as good as the original, so the body keeps the
/// lines it draws above messages built ([`SmolStr::line`]).
#[derive(Clone, Copy)]
#[repr(C, align(8))]
pub struct SmolStr([u8; 24]);

impl SmolStr {
   const INLINE: usize = 23;
   const STATIC: u8 = 0x18;
   /// Longer text is kept for good, so it is cut to this many bytes, and only
   /// this many distinct ones are kept before the rest are shortened instead.
   const MAX: usize = 64;
   const MAX_KEPT: usize = 2048;

   fn new(text: &str) -> Self {
      if text.len() <= Self::INLINE {
         return Self::inline(text);
      }
      let text = &text[..text.floor_char_boundary(Self::MAX)];
      let Some(text) = keep(text, Self::MAX_KEPT) else {
         let cut = text.floor_char_boundary(Self::INLINE - '…'.len_utf8());
         return Self::inline(&format!("{}…", &text[..cut]));
      };
      let mut raw = [0; 24];
      raw[0] = Self::STATIC;
      raw[8..16].copy_from_slice(&text.as_ptr().addr().to_ne_bytes());
      raw[16..].copy_from_slice(&text.len().to_ne_bytes());
      Self(raw)
   }

   /// A line drawn above a message's body: up to 1 KiB, longer ones kept for
   /// good until [`MAX_LINE_BYTES`] are, then shortened.
   pub fn line(text: &str) -> Self {
      const MAX_LINE: usize = 1024;
      if text.len() <= Self::INLINE {
         return Self::inline(text);
      }
      let text = &text[..text.floor_char_boundary(MAX_LINE)];
      let Some(text) = keep_line(text) else {
         let cut = text.floor_char_boundary(Self::INLINE - '…'.len_utf8());
         return Self::inline(&format!("{}…", &text[..cut]));
      };
      let mut raw = [0; 24];
      raw[0] = Self::STATIC;
      raw[8..16].copy_from_slice(&text.as_ptr().addr().to_ne_bytes());
      raw[16..].copy_from_slice(&text.len().to_ne_bytes());
      Self(raw)
   }

   fn inline(text: &str) -> Self {
      let mut raw = [0; 24];
      raw[0] = u8::try_from(text.len()).unwrap_or(0);
      raw[1..=text.len()].copy_from_slice(text.as_bytes());
      Self(raw)
   }
}

/// Longer header text, leaked so Discord can borrow it as `&'static str`.
static KEPT: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Mutex::default);

/// `text` as `&'static str`, or nothing once `cap` texts are kept.
fn keep(text: &str, cap: usize) -> Option<&'static str> {
   let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(&known) = kept.get(text) {
      return Some(known);
   }
   if kept.len() >= cap {
      return None;
   }
   let leaked: &'static str = Box::leak(text.into());
   kept.insert(leaked);
   drop(kept);
   Some(leaked)
}

/// Lines above message bodies, leaked so Discord can borrow them, and how
/// many bytes they hold.
static KEPT_LINES: LazyLock<Mutex<(HashSet<&'static str>, usize)>> = LazyLock::new(Mutex::default);
/// The most bytes [`KEPT_LINES`] leaks.
const MAX_LINE_BYTES: usize = 4 << 20;

/// `text` as `&'static str`, or nothing once [`MAX_LINE_BYTES`] are kept.
fn keep_line(text: &str) -> Option<&'static str> {
   let mut kept = KEPT_LINES.lock().unwrap_or_else(PoisonError::into_inner);
   let (lines, bytes) = &mut *kept;
   if let Some(&known) = lines.get(text) {
      return Some(known);
   }
   if *bytes + text.len() > MAX_LINE_BYTES {
      static FULL: AtomicBool = AtomicBool::new(false);
      if !FULL.swap(true, Ordering::Relaxed) {
         log::info!(
            "desktop headers: {MAX_LINE_BYTES} bytes of lines above messages are kept, so \
             longer new ones are shortened"
         );
      }
      return None;
   }
   let leaked: &'static str = Box::leak(text.into());
   lines.insert(leaked);
   *bytes += leaked.len();
   drop(kept);
   Some(leaked)
}

static SYMBOLS: OnceLock<Symbols> = OnceLock::new();

/// `Some(Hsla)` as the name producers take the name's color: a `u32` tag, then
/// the color.
#[repr(C)]
struct NameColor {
   tag:  u32,
   hsla: [f32; 4],
}

/// The tint of the message rendering on this thread, as its name's color.
fn name_tint() -> Option<NameColor> {
   if !accessories::active() {
      return None;
   }
   let argb = accessories::cached_tint(accessories::current_rendering_message_id())?;
   Some(NameColor {
      tag:  1,
      hsla: crate::gpui::argb_to_hsla(argb),
   })
}

/// The name producer up to its color, then the rest of its registers and the
/// stack words its callers pass, all forwarded untouched.
type ProducerFn = unsafe extern "C" fn(
   usize,
   usize,
   usize,
   *const NameColor,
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

static PRODUCERS: [OnceLock<ProducerFn>; SITES] = [const { OnceLock::new() }; SITES];

/// Hooks the name producers that take the name's color.
fn install_name_tint(image: &Image<'static>, producers: &[usize], tally: &mut Tally) {
   let detours: [usize; SITES] = [
      producer_detour::<0> as *const () as usize,
      producer_detour::<1> as *const () as usize,
      producer_detour::<2> as *const () as usize,
   ];
   for ((&producer, detour), orig) in producers.iter().zip(detours).zip(&PRODUCERS) {
      // SAFETY: runs from `prepare` before Discord threads execute; the detour
      // forwards every argument register and the stack words callers pass.
      let hooked = unsafe {
         crate::hook::<ProducerFn>(
            image,
            producer,
            detour,
            "desktop headers: name color hook failed",
         )
      };
      let Some(hooked) = tally.note(&format!("name color @ {producer:#x}"), hooked) else {
         continue;
      };
      let _ = orig.set(hooked);
      log::info!("desktop headers: hooked the name color @ {producer:#x}");
   }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn producer_detour<const PRODUCER: usize>(
   a0: usize,
   a1: usize,
   a2: usize,
   color: *const NameColor,
   a4: usize,
   a5: usize,
   s0: usize,
   s1: usize,
   s2: usize,
   s3: usize,
   s4: usize,
   s5: usize,
   s6: usize,
   s7: usize,
) -> *mut c_void {
   let Some(orig) = PRODUCERS[PRODUCER].get() else {
      return std::ptr::null_mut();
   };
   let tint = std::panic::catch_unwind(name_tint).ok().flatten();
   let color = tint.as_ref().map_or(color, std::ptr::from_ref);
   // SAFETY: forwards the producer's own arguments, the color swapped for one
   // of the same layout that outlives the call.
   unsafe { orig(a0, a1, a2, color, a4, a5, s0, s1, s2, s3, s4, s5, s6, s7) }
}

/// Hooks the header builders' name calls, from `DllMain`.
pub fn install(image: &Image<'static>, found: Result<Located, String>) -> Outcome {
   let (symbols, sites, frame, tinted, ends) = match found {
      Ok(found) => found,
      Err(err) => {
         log::warn!("desktop headers: {err}, skipping");
         return Outcome::Failed(err);
      },
   };
   let detours: [usize; SITES] = [
      name_detour::<0> as *const () as usize,
      name_detour::<1> as *const () as usize,
      name_detour::<2> as *const () as usize,
   ];
   let child_node = symbols.nodes.child_node as usize;
   if SYMBOLS.set(symbols).is_err() {
      return Outcome::Failed("the header symbols were already set".to_owned());
   }
   let frame = frame.island(phoenix_hook::x86::Abi::of(image).arg(2));
   let mut tally = Tally::default();
   let mut names = 0;
   for (site, detour) in sites.into_iter().zip(detours) {
      // SAFETY: runs from `prepare` before Discord threads execute; the island
      // only sets the third argument register, which the two-argument
      // `child_node` does not read, and the detour calls `child_node` itself,
      // stored above.
      match unsafe { image.hook_call(site, &frame, detour) } {
         Ok(target) if target == child_node => {
            log::info!("desktop headers: hooked the header name @ {site:#x}");
            tally.check(true, "header name");
            names += 1;
         },
         Ok(target) => {
            log::warn!("desktop headers: {site:#x} called {target:#x}");
            tally.miss(format!("{site:#x} called {target:#x}"));
         },
         Err(err) => {
            log::warn!("desktop headers: header name hook failed: {err}");
            tally.miss(format!("header name hook failed: {err}"));
         },
      }
   }
   install_name_tint(image, &tinted, &mut tally);
   // The name tints only color names the detours draw.
   if names == 0 {
      return Outcome::Failed("no header name is hooked".to_owned());
   }
   install_row_ends(image, &ends);
   tally.outcome()
}

/// `(row, &pieces, ..) -> row`, adding the rest of a header row after the
/// name, with every register argument forwarded.
type RowEndFn = unsafe extern "C" fn(*mut c_void, *mut c_void, usize, usize) -> *mut c_void;

static ROW_END_ORIG: [OnceLock<RowEndFn>; SITES] = [const { OnceLock::new() }; SITES];
/// Whether the row end at each site is hooked, so `side: "end"` decorations
/// wait for it rather than drawing after the name.
static ROW_END_HOOKED: [AtomicBool; SITES] = [const { AtomicBool::new(false) }; SITES];

std::thread_local! {
   /// What [`name_detour`] held back for the end of the header row it is
   /// adding the name to, with its site, until [`row_end_detour`] there draws
   /// it, which is the next call the row makes.
   static ROW_END: RefCell<Option<(usize, Vec<RenderedAccessory>)>> = const { RefCell::new(None) };
}

/// Points the calls adding the rest of each header row at [`row_end_detour`].
/// Where one is not found or not hooked, `side: "end"` decorations there draw
/// after the name.
fn install_row_ends(image: &Image<'static>, ends: &[Option<usize>]) {
   let detours: [usize; SITES] = [
      row_end_detour::<0> as *const () as usize,
      row_end_detour::<1> as *const () as usize,
      row_end_detour::<2> as *const () as usize,
   ];
   for (site, &end) in ends.iter().enumerate().take(SITES) {
      let Some(end) = end else {
         continue;
      };
      let Some(target) = crate::members::callee_at(image, end) else {
         continue;
      };
      // SAFETY: `target` is the call's own callee, which the locator checked
      // reads no stack arguments, so forwarding the register ones is the whole
      // call; stored before the call can reach the detour.
      let _ = ROW_END_ORIG[site].set(unsafe { std::mem::transmute::<usize, RowEndFn>(target) });
      // SAFETY: runs from `prepare` before Discord threads execute, with no
      // island code; the detour forwards every register argument.
      match unsafe { image.hook_call(end, &[], detours[site]) } {
         Ok(_) => {
            log::info!("desktop headers: hooked the header row end @ {end:#x}");
            ROW_END_HOOKED[site].store(true, Ordering::Release);
         },
         Err(err) => log::warn!("desktop headers: header row end hook failed: {err}"),
      }
   }
}

/// Adds the rest of the header row, then the `side: "end"` decorations
/// [`name_detour`] held back for it.
unsafe extern "C" fn row_end_detour<const SITE: usize>(
   node: *mut c_void,
   pieces: *mut c_void,
   a2: usize,
   a3: usize,
) -> *mut c_void {
   let Some(orig) = ROW_END_ORIG[SITE].get() else {
      return node;
   };
   // SAFETY: forwards the call's own register arguments.
   let node = unsafe { orig(node, pieces, a2, a3) };
   let held = ROW_END.take();
   let Some((site, drawn)) = held else {
      return node;
   };
   if site != SITE || drawn.is_empty() || node.is_null() || !active() {
      return node;
   }
   let Some(symbols) = SYMBOLS.get() else {
      return node;
   };
   std::panic::catch_unwind(|| {
      append_drawn(
         &symbols.nodes,
         node,
         drawn,
         header_icon_size(&symbols.nodes),
         false,
      )
   })
   .unwrap_or(node)
}

/// The symbols, the call adding the name in each header builder, what the
/// detours read the message id from, the name producers taking a color, and
/// the call adding the rest of each builder's row.
type Located = (Symbols, Vec<usize>, Frame, Vec<usize>, Vec<Option<usize>>);

/// Finds [`Located`]. Runs before any hook goes in.
pub fn locate(image: &Image<'_>, ix: &crate::located::LazyIndex<'_>) -> Result<Located, String> {
   let found = crate::located::HEADER.get(ix)?;
   if found.sites.len() > SITES {
      return Err(format!("{} header name calls", found.sites.len()));
   }
   let svg = found.svg;
   if svg.size > LEAF_WORDS * 8 {
      return Err(format!("the node SVG leaf is {:#x} bytes", svg.size));
   }
   // SAFETY: decoded from Discord's own calls with these signatures: two
   // handles; `out`, path and the float size; the handle and the leaf's
   // address.
   let symbols = unsafe {
      Symbols {
         nodes: Nodes {
            child_node: std::mem::transmute::<usize, ChildNodeFn>(found.child_node),
            svg_new:    std::mem::transmute::<usize, SvgNewFn>(svg.new),
            push_svg:   std::mem::transmute::<usize, PushSvgFn>(svg.push),
            svg_color:  svg.color,
            text:       text_fns(ix),
         },
         slots: found.sites.iter().map(|site| site.slot).collect(),
      }
   };
   let sites = found.sites.iter().map(|site| site.site).collect();
   let tinted = crate::located::get("header::name_color", || header::name_color(ix, &found))
      .inspect_err(|err| log::warn!("desktop headers: {err}, names keep their color"))
      .map_or_else(|_| Vec::new(), |color| color.producers);
   #[cfg(x86_desktop)]
   let ends = crate::located::HEADER_END
      .get(ix)
      .inspect_err(|err| log::warn!("desktop headers: {err}, end decorations follow the name"))
      .unwrap_or_default();
   #[cfg(not(x86_desktop))]
   let ends = Vec::new();
   Ok((
      symbols,
      sites,
      Frame::of(phoenix_hook::x86::Abi::of(image)),
      tinted,
      ends,
   ))
}

/// Discord's node text builders and the name's typography, as far as they
/// are found.
fn text_fns(ix: &crate::located::LazyIndex<'_>) -> Option<TextFns> {
   let text = crate::located::HEADER_TEXT
      .get(ix)
      .inspect_err(|err| log::warn!("desktop headers: {err}, drawing icons only"))
      .ok()?;
   // macOS picks the name's style with a select `name_style` does not read,
   // and member rows draw the text at their own size without it.
   #[cfg(x86_desktop)]
   let style = crate::located::NAME_STYLE
      .get(ix)
      .inspect_err(|err| log::warn!("desktop headers: {err}, text keeps the default font"))
      .ok();
   #[cfg(not(x86_desktop))]
   let style = None::<header::NameStyle>;
   // SAFETY: decoded from Discord's own calls with these signatures: nothing;
   // a handle and a packed color; a handle and the text's address; a handle
   // and a style index; a float, or nothing and a setting's address; a handle
   // and a float.
   unsafe {
      Some(TextFns {
         new:   std::mem::transmute::<usize, NodeNewFn>(text.new),
         color: std::mem::transmute::<usize, TextColorFn>(text.color),
         push:  std::mem::transmute::<usize, PushTextFn>(text.push),
         style: style.map(|style| {
            NameStyle {
               typography:  std::mem::transmute::<usize, TypographyFn>(style.typography),
               style:       style.style,
               scale:       match style.scale {
                  header::Scale::Call(scale) => {
                     Scale::Call(std::mem::transmute::<usize, ScaleFn>(scale))
                  },
                  header::Scale::Inline {
                     skip_second,
                     read,
                     first,
                     second,
                  } => {
                     Scale::Inline {
                        skip_second: std::mem::transmute::<usize, SkipFn>(skip_second),
                        read: std::mem::transmute::<usize, ReadFn>(read),
                        first,
                        second,
                     }
                  },
               },
               line_height: std::mem::transmute::<usize, LineHeightFn>(style.line_height),
               height:      style.height,
            }
         }),
      })
   }
}

/// Message id to author id, `0` while the lookup is pending or found nothing.
static AUTHORS: LazyLock<RwLock<BoundedCache<u64>>> =
   LazyLock::new(|| RwLock::new(BoundedCache::new(MAX_AUTHORS)));
static RESOLVER: OnceLock<mpsc::Sender<u64>> = OnceLock::new();
const MAX_AUTHORS: usize = 8192;

#[derive(serde::Deserialize)]
struct Authored {
   author: Author,
}

#[derive(serde::Deserialize)]
struct Author {
   id: String,
}

/// Learns the author of the row about to render `message_id` from its live
/// JSON ([`crate::rows`]), so its header icons draw with it. A new message
/// renders before Phoenix stores it, where [`author_of`] otherwise reads.
pub fn rendered(message_id: u64, json: Option<&str>) {
   if !HEADERS.active() || message_id < MIN_SNOWFLAKE {
      return;
   }
   let author = json
      .and_then(|json| serde_json::from_str::<Authored>(json).ok())
      .and_then(|authored| authored.author.id.parse::<u64>().ok());
   let Some(author) = author else {
      // The store lookup, when Discord's serializer was not found.
      let _ = author_of(message_id);
      return;
   };
   if let Ok(mut map) = AUTHORS.write() {
      map.insert(message_id, author);
   }
   let _ = HEADERS.lookup(author);
}

/// The author of `message_id`, queueing the store lookup when unknown.
fn author_of(message_id: u64) -> Option<u64> {
   if let Some(&author) = AUTHORS.read().ok()?.get(message_id) {
      return (author != 0).then_some(author);
   }
   let queue = AUTHORS.write().is_ok_and(|mut map| {
      if map.contains_key(message_id) {
         return false;
      }
      map.insert(message_id, 0);
      true
   });
   if queue {
      let _ = resolver().send(message_id);
   }
   None
}

fn resolver() -> &'static mpsc::Sender<u64> {
   RESOLVER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<u64>();
      let _ = std::thread::Builder::new()
         .name("fourcord-authors".to_owned())
         .spawn(move || {
            while let Ok(message_id) = rx.recv() {
               let Some(revision) = AUTHORS.read().ok().and_then(|map| {
                  if map.get(message_id) == Some(&0) {
                     map.revision(message_id)
                  } else {
                     None
                  }
               }) else {
                  continue;
               };
               let Some(author) = crate::js::ui::cached_author(message_id) else {
                  continue;
               };
               let stored = AUTHORS
                  .write()
                  .is_ok_and(|mut map| map.replace_at(message_id, revision, author).is_some());
               // Queues the decorations, or redraws with ones already known.
               if stored && HEADERS.lookup(author).is_some() {
                  redraw();
               }
            }
         });
      tx
   })
}

/// Messages whose header rendered while `message-header` decorators were on,
/// so their decorations draw there and not under the content.
static WITH_HEADER: LazyLock<RwLock<BoundedCache<()>>> =
   LazyLock::new(|| RwLock::new(BoundedCache::new(MAX_AUTHORS)));

/// Whether anything draws in message headers.
fn active() -> bool {
   HEADERS.active() || phoenix_runtime::wasm_decorates(Decoration::MessageHeader)
}

/// Whether `message_id`'s header rendered, which takes its `message-header`
/// decorations.
pub fn has_header(message_id: u64) -> bool {
   WITH_HEADER
      .read()
      .is_ok_and(|seen| seen.contains_key(message_id))
}

/// What the header decorations drew for `message_id`'s author, then what
/// `message-header` decorators drew for the message itself, queueing what is
/// unknown.
fn drawn_for_message(message_id: u64) -> Vec<RenderedAccessory> {
   if message_id < MIN_SNOWFLAKE {
      return Vec::new();
   }
   let mut drawn = if HEADERS.active() {
      author_of(message_id)
         .and_then(|author| HEADERS.lookup(author))
         .unwrap_or_default()
   } else {
      Vec::new()
   };
   if phoenix_runtime::wasm_decorates(Decoration::MessageHeader) {
      if !has_header(message_id)
         && let Ok(mut seen) = WITH_HEADER.write()
      {
         seen.insert(message_id, ());
      }
      drawn.extend(accessories::header_items(message_id));
   }
   drawn
}

/// The icons the header decorations drew for `message_id`'s author.
#[cfg(arm64_desktop)]
fn icons_for_message(message_id: u64) -> Vec<(&'static str, Option<u32>)> {
   drawn_for_message(message_id)
      .into_iter()
      .flat_map(|item| item.icons)
      .map(|icon| (icon.path(), icon.color))
      .collect()
}

/// What the header decorations drew for the author of the message at
/// `frame`, queueing what is unknown.
fn drawn(symbols: &Symbols, site: usize, frame: *const u8) -> Vec<RenderedAccessory> {
   let Some(&slot) = symbols.slots.get(site) else {
      return Vec::new();
   };
   // SAFETY: the builder keeps the message id at `[frame+slot]` at the call.
   let message_id = unsafe { frame.add(slot).cast::<u64>().read_unaligned() };
   drawn_for_message(message_id)
}

/// Notes that the message whose header the builder at `site` is drawing has
/// one, for [`has_header`].
fn note_header(symbols: &Symbols, site: usize, frame: *const u8) {
   let Some(&slot) = symbols.slots.get(site) else {
      return;
   };
   // SAFETY: the builder keeps the message id at `[frame+slot]` at the call.
   let message_id = unsafe { frame.add(slot).cast::<u64>().read_unaligned() };
   if message_id >= MIN_SNOWFLAKE
      && !has_header(message_id)
      && let Ok(mut seen) = WITH_HEADER.write()
   {
      seen.insert(message_id, ());
   }
}

/// Appends `icons` to `node`, each in a `size` px box.
fn append_icons(
   mut node: *mut c_void,
   svg_new: SvgNewFn,
   push_svg: PushSvgFn,
   svg_color: usize,
   size: f32,
   icons: Vec<(&'static str, Option<u32>)>,
) -> *mut c_void {
   for (path, color) in icons {
      let mut leaf = [0u64; LEAF_WORDS];
      let leaf = leaf.as_mut_ptr().cast::<u8>();
      // SAFETY: `leaf` has room for the node SVG leaf; Discord copies `path`
      // into its own string, and `push_svg` moves the leaf into the node and
      // returns the node's handle, which may be a fresh clone.
      unsafe {
         svg_new(leaf, path.as_ptr(), path.len(), size);
         if let Some(argb) = color {
            leaf.add(svg_color).cast::<u32>().write_unaligned(1);
            leaf
               .add(svg_color + 4)
               .cast::<u32>()
               .write_unaligned(accessories::argb_to_rgba(argb));
         }
         node = push_svg(node, leaf);
      }
      if node.is_null() {
         break;
      }
   }
   node
}

/// Adds `text` to `node` as a node of its own, in the name's typography and
/// `color` or the header's.
fn append_text(
   node: *mut c_void,
   child_node: ChildNodeFn,
   fns: &TextFns,
   text: &str,
   color: Option<u32>,
) -> *mut c_void {
   let text = SmolStr::new(text);
   // SAFETY: runs on the render thread inside the header builder, where
   // Discord makes its own nodes; each call takes a live handle and returns
   // one, and `push_text` moves the 24 bytes of a `SmolStr` that owns nothing.
   unsafe {
      let mut piece = (fns.new)();
      if !piece.is_null()
         && let Some(name) = &fns.style
      {
         piece = (name.typography)(piece, name.style);
         if !piece.is_null() {
            piece = (name.line_height)(piece, name.scale.apply(name.height));
         }
      }
      if !piece.is_null()
         && let Some(argb) = color
      {
         piece = (fns.color)(piece, accessories::argb_to_rgba(argb));
      }
      if !piece.is_null() {
         piece = (fns.push)(piece, &raw const text);
      }
      if piece.is_null() {
         node
      } else {
         child_node(node, piece)
      }
   }
}

/// `flex(node) -> node` or `flex_col(node) -> node`
/// ([`header::NodeColumn`]).
pub type NodeStyleFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;

/// `style(&mut node) -> &mut StyleRefinement` ([`header::NodeColumn::style`]),
/// which may put a copy of the node in the slot.
pub type NodeStyleMutFn = unsafe extern "C" fn(*mut *mut c_void) -> *mut u8;

/// Discord's setters putting a node's children in a column.
#[derive(Clone, Copy)]
pub struct Column {
   pub flex:     NodeStyleFn,
   pub flex_col: NodeStyleFn,
   /// Absent where the setters' style accessor was not read: `above` lines
   /// then keep no inset of the body's.
   pub style:    Option<NodeStyleMutFn>,
}

/// The `StyleRefinement` of the node in `slot`, through `style`. The slot
/// may hold a copy of the node after.
///
/// # Safety
///
/// `slot` holds a live node handle, on the render thread; `style` was located
/// on this build.
unsafe fn node_style(style: NodeStyleMutFn, slot: &mut *mut c_void) -> Option<crate::gpui::Style> {
   let at = &crate::gpui::layout()?.style;
   if slot.is_null() {
      return None;
   }
   // SAFETY: called as Discord's own `flex` setter calls it, with the address
   // of the slot holding the node handle; it returns the node's own boxed
   // `StyleRefinement`, made unique to it, of `at.bytes` bytes.
   let ptr = unsafe { style(slot) };
   // SAFETY: as above, a live `StyleRefinement` while the node lives.
   (!ptr.is_null() && !slot.is_null()).then(|| unsafe { crate::gpui::Style::at(ptr, at) })
}

/// The horizontal inset of a message body: its left and right padding and
/// left margin, as their `StyleRefinement` fields hold them (lengths in rems
/// follow the zoom). A headerless row's body is padded to the text column
/// (live 102170 m1: its `above` lines sat under the avatar column).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Inset {
   padding_left:  u64,
   padding_right: u64,
   margin_left:   u64,
}

impl Inset {
   fn read(style: &crate::gpui::Style) -> Option<Self> {
      let at = style.at;
      Some(Self {
         padding_left:  style.length_at(at.padding[3])?,
         padding_right: style.length_at(at.padding[1])?,
         margin_left:   style.length_at(at.margin[3])?,
      })
   }

   fn write(self, style: &crate::gpui::Style) {
      let at = style.at;
      style.length(at.padding[3], self.padding_left);
      style.length(at.padding[1], self.padding_right);
      style.length(at.margin[3], self.margin_left);
   }
}

/// `body`'s [`Inset`], once per run logged, or none where its style is not
/// readable.
///
/// # Safety
///
/// As [`node_style`].
unsafe fn body_inset(style: NodeStyleMutFn, body: &mut *mut c_void) -> Option<Inset> {
   static LOGGED: AtomicBool = AtomicBool::new(false);
   // SAFETY: forwarded from the caller.
   let inset = unsafe { node_style(style, body) }.and_then(|style| Inset::read(&style));
   if !LOGGED.swap(true, Ordering::Relaxed) {
      log::info!("desktop headers: above lines take the body's inset {inset:x?}");
   }
   inset
}

/// `body` in a column under `lines`, each a text node in its color, or `Err`
/// with the body handle to keep where the header node builders are not found
/// or a builder hands back no node. That handle is `body` itself unless the
/// inset read swapped it for a unique copy, so `body` must not be used after
/// this call; only what it returns.
///
/// # Safety
///
/// Runs on the render thread inside Discord's message body builder; `body`
/// is the live node handle it returned and `column` was located on this build.
pub unsafe fn column_above(
   body: *mut c_void,
   lines: &[(SmolStr, Option<u32>)],
   column: Column,
) -> Result<*mut c_void, *mut c_void> {
   // SAFETY: forwarded from the caller.
   unsafe { column_with(body, lines, column, false) }
}

/// `header` in a column over `lines`, as [`column_above`] does under them:
/// the cozy header row, so the lines sit between it and the content.
///
/// # Safety
///
/// Runs on the render thread inside Discord's cozy header builder's caller;
/// `header` is the live node handle the builder returned and `column` was
/// located on this build.
pub unsafe fn column_below(
   header: *mut c_void,
   lines: &[(SmolStr, Option<u32>)],
   column: Column,
) -> Option<*mut c_void> {
   // SAFETY: forwarded from the caller. With `first` the inset is never
   // read, so a failure hands back `header` itself, untouched.
   unsafe { column_with(header, lines, column, true) }.ok()
}

/// `node` in a column with `lines`, first (`first`) or last; `Err` hands
/// back the handle the caller keeps instead (see [`column_above`]).
///
/// # Safety
///
/// As [`column_above`].
unsafe fn column_with(
   mut node_in: *mut c_void,
   lines: &[(SmolStr, Option<u32>)],
   column: Column,
   first: bool,
) -> Result<*mut c_void, *mut c_void> {
   let Some(symbols) = SYMBOLS.get() else {
      return Err(node_in);
   };
   let Some(fns) = symbols.nodes.text.as_ref() else {
      return Err(node_in);
   };
   if node_in.is_null() || lines.is_empty() {
      return Err(node_in);
   }
   // SAFETY: each builder takes a live handle and returns one, as Discord's
   // own body wrapper chains `node_new`, `flex` and `flex_col`; `push_text`
   // moves the 24 bytes of a `SmolStr` that owns nothing, and `child_node`
   // moves `node_in` into the column, which then owns it. `body_inset` gets
   // the address of a slot holding `node_in`, the caller's live handle and
   // still ours; `node_style` gets each line's fresh handle, ours until
   // `child_node` takes it.
   unsafe {
      // The column first: every failure before the inset read below hands
      // back `node_in` as the caller passed it.
      let mut node = (fns.new)();
      if !node.is_null() {
         node = (column.flex)(node);
      }
      if !node.is_null() {
         node = (column.flex_col)(node);
      }
      if node.is_null() {
         return Err(node_in);
      }
      // Lines over a body sit at its text, inset as it is; under a header
      // they keep the column's edge, which the header's own column already
      // has. The style accessor may swap the slot for a unique copy of the
      // node (dropping the caller's reference), so from here on `node_in`
      // is the handle to hand back or move into the column. One that clears
      // the slot took no copy, so the caller's handle stays.
      let inset = column.style.filter(|_| !first).and_then(|style| {
         let mut slot = node_in;
         let inset = body_inset(style, &mut slot);
         if !slot.is_null() {
            node_in = slot;
         }
         inset.map(|inset| (style, inset))
      });
      if first {
         // `node_in` is the column's now: past here the column goes back
         // with what it holds, as it does after the last `child_node` below.
         node = (symbols.nodes.child_node)(node, node_in);
      }
      for &(text, color) in lines {
         if node.is_null() {
            break;
         }
         let mut piece = (fns.new)();
         if !piece.is_null()
            && let Some((style, inset)) = inset
            && let Some(style) = node_style(style, &mut piece)
         {
            inset.write(&style);
         }
         if !piece.is_null()
            && let Some(argb) = color
         {
            piece = (fns.color)(piece, accessories::argb_to_rgba(argb));
         }
         if !piece.is_null() {
            piece = (fns.push)(piece, &raw const text);
         }
         if !piece.is_null() {
            node = (symbols.nodes.child_node)(node, piece);
         }
      }
      if first {
         return Ok(node);
      }
      if node.is_null() {
         // `node_in` is still ours, possibly the accessor's copy.
         return Err(node_in);
      }
      // `node_in` is the column's now, so the column goes back as it is.
      Ok((symbols.nodes.child_node)(node, node_in))
   }
}

/// `child_node` adding the name wrapper, then the decorations' icons, or
/// their text where they drew none. The island hands it what the builder's
/// frame slots are addressed from as `frame`.
unsafe extern "C" fn name_detour<const SITE: usize>(
   node: *mut c_void,
   child: *mut c_void,
   frame: *const u8,
) -> *mut c_void {
   let Some(symbols) = SYMBOLS.get() else {
      return node;
   };
   // SAFETY: forwards `child_node`'s own arguments.
   let node = unsafe { (symbols.nodes.child_node)(node, child) };
   // Cleared on every path first, so a row that returns early below never
   // leaves the row end an earlier author's `end` items.
   if ROW_END_HOOKED[SITE].load(Ordering::Acquire) {
      ROW_END.set(None);
   }
   if node.is_null() || frame.is_null() {
      return node;
   }
   // Rows read this whether or not anything decorates headers, to put their
   // `above` lines under a header rather than over it.
   let _ = std::panic::catch_unwind(|| note_header(symbols, SITE, frame));
   if !active() {
      return node;
   }
   let Ok(mut drawn) = std::panic::catch_unwind(|| drawn(symbols, SITE, frame)) else {
      return node;
   };
   // Set for every row, so a row never draws what an earlier one held back.
   if ROW_END_HOOKED[SITE].load(Ordering::Acquire) {
      let (end, name) = drawn.into_iter().partition(|item| item.side == Side::End);
      ROW_END.set(Some((SITE, end)));
      drawn = name;
   }
   append_drawn(
      &symbols.nodes,
      node,
      drawn,
      header_icon_size(&symbols.nodes),
      true,
   )
}

/// The box header icons get: the name's line height, or [`ICON_SIZE`] where
/// that is unknown.
fn header_icon_size(nodes: &Nodes) -> f32 {
   nodes
      .text
      .as_ref()
      .and_then(|fns| fns.style.as_ref())
      .map_or(ICON_SIZE, |style| style.height)
}

/// Appends `drawn` to `node` as the member list's name builder hook does, its
/// icons in `icon_size` px boxes, or leaves it as it is before the header
/// hooks are in.
#[cfg(x86_desktop)]
pub fn append_to_node(
   node: *mut c_void,
   drawn: Vec<RenderedAccessory>,
   icon_size: f32,
) -> *mut c_void {
   SYMBOLS.get().map_or(node, |symbols| {
      append_drawn(&symbols.nodes, node, drawn, icon_size, false)
   })
}

/// Appends the decorations' icons to `node` in `icon_size` px boxes, or their
/// text where they drew none, and returns the node's handle. With
/// `pad_icons`, icons also get a space after them, before text or whatever
/// follows: the header's name carries the gap before the next thing in the
/// row (the guild tag), so icons placed after the name would otherwise touch
/// it. Member rows space their children themselves.
fn append_drawn(
   nodes: &Nodes,
   mut node: *mut c_void,
   drawn: Vec<RenderedAccessory>,
   icon_size: f32,
   pad_icons: bool,
) -> *mut c_void {
   // The name keeps its own gap, so only text right after other text needs one.
   // SVG leaves keep none, so icons right after any text get a space first.
   let mut after_text = false;
   let mut after_icons = false;
   let mut first = true;
   for item in drawn {
      // A tint-only decoration draws nothing here, so it must not change the
      // spacing around the items that do.
      if item.icons.is_empty() && item.text.is_empty() {
         continue;
      }
      if let Some(fns) = &nodes.text
         && (first || after_text)
         && (!item.icons.is_empty() || item.text.is_empty())
      {
         node = append_text(node, nodes.child_node, fns, " ", None);
         if node.is_null() {
            return node;
         }
      }
      first = false;
      node = match &nodes.text {
         Some(fns) if item.icons.is_empty() && !item.text.is_empty() => {
            let text = if after_text || (pad_icons && after_icons) {
               format!(" {}", item.text)
            } else {
               item.text
            };
            after_text = true;
            after_icons = false;
            append_text(node, nodes.child_node, fns, &text, item.color)
         },
         _ => {
            after_text = false;
            after_icons = !item.icons.is_empty();
            append_icons(
               node,
               nodes.svg_new,
               nodes.push_svg,
               nodes.svg_color,
               icon_size,
               item
                  .icons
                  .into_iter()
                  .map(|icon| (icon.path(), icon.color))
                  .collect(),
            )
         },
      };
      if node.is_null() {
         return node;
      }
   }
   if pad_icons
      && after_icons
      && let Some(fns) = &nodes.text
   {
      node = append_text(node, nodes.child_node, fns, " ", None);
   }
   node
}

/// Message header decorations on arm64
/// ([`phoenix_sigs::locate::header::message_header`]).
#[cfg(arm64_desktop)]
pub mod arm64 {
   use std::{
      cell::Cell,
      ffi::c_void,
      sync::OnceLock,
   };

   use phoenix_hook::image::{
      Image,
      sret_caller,
   };

   use super::{
      ChildNodeFn,
      LEAF_WORDS,
      Nodes,
      PushSvgFn,
      RenderedAccessory,
      SvgNewFn,
      accessories,
      active,
      append_drawn,
      append_icons,
      append_text,
      header_icon_size,
      icons_for_message,
      name_tint,
   };
   use crate::health::Outcome;
   #[cfg(target_os = "macos")]
   use super::text_fns;

   type NameProducerFn = unsafe extern "C" fn(
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      f64,
      f64,
      f64,
      f64,
      f64,
      f64,
      f64,
      f64,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
      usize,
   ) -> *mut c_void;

   struct Symbols {
      orig_name: NameProducerFn,
      /// Builds on the original `child_node`, which is hooked.
      nodes:     Nodes,
      /// Whether the producer's fourth argument is the name's color.
      tints:     bool,
   }

   static SYMBOLS: OnceLock<Symbols> = OnceLock::new();
   static CHILD_NODE_ADDR: std::sync::atomic::AtomicUsize =
      std::sync::atomic::AtomicUsize::new(0);

   /// The `child_node` function this module hooked, or `0` if not installed.
   pub fn child_node_addr() -> usize {
      CHILD_NODE_ADDR.load(std::sync::atomic::Ordering::Acquire)
   }

   std::thread_local! {
      static LAST_NAME_NODE: Cell<usize> = const { Cell::new(0) };
   }

   /// Clears any pending name node so an unmatched row cannot leak its pointer
   /// into a later row's `child_node` call.
   pub fn clear_last_name_node() {
      LAST_NAME_NODE.set(0);
   }

   pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Outcome {
      let header = match crate::located::HEADER.get(ix) {
         Ok(header) => header,
         Err(err) => {
            log::warn!("desktop headers: {err}, skipping");
            return Outcome::Failed(err);
         },
      };
      let Some(name_producer) = header.shared_producer() else {
         log::warn!("desktop headers: no header name calls, skipping");
         return Outcome::Failed("no header name calls".to_owned());
      };
      if header.svg.size > LEAF_WORDS * 8 {
         log::warn!(
            "desktop headers: the node SVG leaf is {:#x} bytes, skipping",
            header.svg.size
         );
         return Outcome::Failed(format!("the node SVG leaf is {:#x} bytes", header.svg.size));
      }
      let tints = crate::located::get("header::name_color", || {
         phoenix_sigs::locate::header::name_color(ix, &header)
      })
      .inspect_err(|err| log::warn!("desktop headers: {err}, names keep their color"))
      .is_ok_and(|color| color.producers.contains(&name_producer));
      let Some(svg_new_thunk) = sret_caller(header.svg.new) else {
         log::warn!("desktop headers: no memory for svg_new thunk");
         return Outcome::Failed("no memory for svg_new thunk".to_owned());
      };
      // SAFETY: runs from `prepare` before Discord threads execute.
      let Some(orig_name) = (unsafe {
         crate::hook::<NameProducerFn>(
            image,
            name_producer,
            name_producer_detour as *const () as usize,
            "desktop headers: name producer hook failed",
         )
      }) else {
         return crate::health::hooked(false, "header name producer");
      };
      // SAFETY: runs from `prepare` before Discord threads execute.
      let Some(orig_child) = (unsafe {
         crate::hook::<ChildNodeFn>(
            image,
            header.child_node,
            child_node_detour as *const () as usize,
            "desktop headers: child_node hook failed",
         )
      }) else {
         return crate::health::hooked(false, "header child_node");
      };
      // `header::node_text` finds no `node_new` on Windows arm64, and circus
      // checks it on macOS alone.
      #[cfg(target_os = "macos")]
      let text = text_fns(ix);
      #[cfg(not(target_os = "macos"))]
      let text = None;
      // SAFETY: `sret_caller` thunk and `push_svg` match Discord's signatures.
      let symbols = unsafe {
         Symbols {
            orig_name,
            nodes: Nodes {
               child_node: orig_child,
               svg_new: std::mem::transmute::<usize, SvgNewFn>(svg_new_thunk),
               push_svg: std::mem::transmute::<usize, PushSvgFn>(header.svg.push),
               svg_color: header.svg.color,
               text,
            },
            tints,
         }
      };
      let _ = SYMBOLS.set(symbols);
      CHILD_NODE_ADDR.store(header.child_node, std::sync::atomic::Ordering::Release);
      log::info!(
         "desktop headers: hooked name @ {:#x} and child_node @ {:#x}",
         name_producer,
         header.child_node
      );
      Outcome::Installed
   }

   #[allow(clippy::too_many_arguments)]
   unsafe extern "C" fn name_producer_detour(
      a0: usize,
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
      f4: f64,
      f5: f64,
      f6: f64,
      f7: f64,
      s0: usize,
      s1: usize,
      s2: usize,
      s3: usize,
      s4: usize,
      s5: usize,
      s6: usize,
      s7: usize,
   ) -> *mut c_void {
      let Some(symbols) = SYMBOLS.get() else {
         return std::ptr::null_mut();
      };
      let tint = symbols
         .tints
         .then(|| std::panic::catch_unwind(name_tint).ok().flatten())
         .flatten();
      let a3 = tint
         .as_ref()
         .map_or(a3, |tint| std::ptr::from_ref(tint).addr());
      // SAFETY: forwards every register and stack word to the original builder,
      // the color swapped for one of the same layout that outlives the call.
      let ret = unsafe {
         (symbols.orig_name)(
            a0, a1, a2, a3, a4, a5, a6, a7, f0, f1, f2, f3, f4, f5, f6, f7, s0, s1, s2, s3, s4, s5,
            s6, s7,
         )
      };
      if active() && !ret.is_null() {
         LAST_NAME_NODE.set(ret as usize);
      }
      ret
   }

   /// Appends `drawn` to `node` as the member list's name add hook does, its
   /// icons in `icon_size` px boxes, or leaves it as it is before the header
   /// hooks are in.
   pub fn append_to_node(
      node: *mut c_void,
      drawn: Vec<RenderedAccessory>,
      icon_size: f32,
   ) -> *mut c_void {
      SYMBOLS.get().map_or(node, |symbols| {
         append_drawn(&symbols.nodes, node, drawn, icon_size, false)
      })
   }

   unsafe extern "C" fn child_node_detour(node: *mut c_void, child: *mut c_void) -> *mut c_void {
      let Some(symbols) = SYMBOLS.get() else {
         return node;
      };
      let node = crate::composer::buttons::arm64_before_child_node(node, child);
      // SAFETY: forwards `child_node`'s own arguments.
      let node = unsafe { (symbols.nodes.child_node)(node, child) };
      let last = LAST_NAME_NODE.get();
      if last == 0 || child as usize != last {
         return node;
      }
      LAST_NAME_NODE.set(0);
      if !active() || node.is_null() {
         return node;
      }
      let message_id = accessories::current_rendering_message_id();
      let Ok(icons) = std::panic::catch_unwind(|| icons_for_message(message_id)) else {
         return node;
      };
      let drew = !icons.is_empty();
      let node = append_icons(
         node,
         symbols.nodes.svg_new,
         symbols.nodes.push_svg,
         symbols.nodes.svg_color,
         header_icon_size(&symbols.nodes),
         icons,
      );
      // The same space after the icons as `name_detour` leaves before the
      // guild tag.
      match &symbols.nodes.text {
         Some(fns) if drew && !node.is_null() => {
            append_text(node, symbols.nodes.child_node, fns, " ", None)
         },
         _ => node,
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn smol_str_inlines_short_text_and_borrows_long_text() {
      let short = SmolStr::new("wumpus");
      assert_eq!(short.0[0], 6);
      assert_eq!(&short.0[1..7], b"wumpus");
      assert!(short.0[7..].iter().all(|&byte| byte == 0));

      let text = "a".repeat(SmolStr::INLINE + 1);
      let long = SmolStr::new(&text);
      assert_eq!(long.0[0], SmolStr::STATIC);
      let len = usize::from_ne_bytes(long.0[16..].try_into().unwrap());
      let ptr = usize::from_ne_bytes(long.0[8..16].try_into().unwrap()) as *const u8;
      // SAFETY: the bytes hold an interned `&'static str` of `len` bytes.
      assert_eq!(
         unsafe { std::slice::from_raw_parts(ptr, len) },
         text.as_bytes()
      );

      let cut = SmolStr::new(&"é".repeat(SmolStr::MAX));
      let len = usize::from_ne_bytes(cut.0[16..].try_into().unwrap());
      assert_eq!(len, SmolStr::MAX);
   }
}
