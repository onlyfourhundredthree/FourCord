//! Container rules, written into each `Div`'s style as its layout begins,
//! with its place among its parent's children when it is one of them. `svg`
//! rules are written into an `Svg`'s style as its layout begins, and `node`
//! rules into the finished style any other element hands the layout engine,
//! each while a `Div` lays it out inside it. A `::before` and an
//! `::after` are `Div`s of their own, put first and last among a container's
//! children as its layout begins, which GPUI lays out, paints and drops with
//! it.
//!
//! Lengths in `px` are written as rems, a 16th of one at 100% zoom, so they
//! follow Discord's zoom as its own sizes do.

use std::{
   cell::{
      Cell,
      LazyCell,
      RefCell,
   },
   collections::HashSet,
   ptr,
   rc::Rc,
   sync::{
      Once,
      atomic::{
         AtomicBool,
         AtomicU32,
         AtomicU64,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_sigs::locate::{
   elements::NodeStyle,
   gpui_layout::StyleOffsets,
};
use phoenix_themes::elements::{
   Sheet,
   props::{
      Axis,
      Block,
      Edges,
      Flex,
      Len,
      Overflow,
      Placement,
      Prop,
      Sizes,
   },
   rules::Rule,
   selector::{
      Level,
      NameSet,
      Target,
   },
};

use crate::{
   elements::{
      Call,
      FOUND,
      Found,
      Hook,
      InEffect,
      guard,
      inspecting,
      lays_out,
      previews,
      path::{
         self,
         DEEPEST,
         FRAMES,
         Frame,
         Stack,
      },
      seen,
      sheet,
      tint,
   },
   gpui::{
      self,
      RawAnyElement,
      SharedString,
      Style,
   },
   mana_theme::color_to_hsla,
};

pub static DIV: Hook = hook!("div layout", lay_out_div);
pub static NODE: Hook = hook!("layout request", request_layout);
pub static SVG: Hook = hook!("svg layout", lay_out_svg);

thread_local! {
   /// The window the outermost `Div` on this thread is being laid out in, 0
   /// between layouts.
   static WINDOW: Cell<usize> = const { Cell::new(0) };
   /// How many added `::before` and `::after` are being laid out: no rule
   /// applies inside one.
   static ADDING: Cell<u32> = const { Cell::new(0) };
   /// The rem size the layout engine was last handed.
   static REM: Cell<f32> = const { Cell::new(16.0) };
}

/// `Option<ElementId>`'s `None`.
const NO_ID: u8 = 0xFF;

/// What `px` pixels at 100% zoom come to at the rem size the layout engine
/// was last handed, for what is painted, which takes no rems.
pub fn at_zoom(px: f32) -> f32 {
   px * REM.try_with(Cell::get).unwrap_or(16.0) / 16.0
}

fn adding() -> bool {
   ADDING.try_with(Cell::get).is_ok_and(|count| count > 0)
}

/// `(engine, &mut Style, rem, scale, children, count)`, the rem size and
/// scale floats, or with a node key after the engine where `NodeLayout`
/// says it is keyed.
///
/// # Safety
/// `call` is Discord's, of the layout engine's entry.
unsafe fn request_layout(call: Call) -> usize {
   let key = usize::from(FOUND.get().is_some_and(|found| found.nodes.keyed));
   let rem = call.float(0, 2 + key);
   if (4.0..=256.0).contains(&rem) {
      let _ = REM.try_with(|cell| cell.set(rem));
   }
   // SAFETY: the style the engine is handed, `&mut Style`, and the number of
   // children.
   guard("styling a layout node", || unsafe {
      style_node(call.x[1 + key], call.int(3 + key, 2))
   });
   // SAFETY: the caller's call.
   unsafe { NODE.pass(&call) }
}

/// `(window, global_id, app, svg)`.
///
/// # Safety
/// `call` is Discord's, of `Svg`'s layout.
unsafe fn lay_out_svg(call: Call) -> usize {
   // SAFETY: the window and the `Svg` being laid out.
   guard("styling an svg", || unsafe { style_svg(call.x[0], call.x[3]) });
   // SAFETY: the caller's call.
   unsafe { SVG.pass(&call) }
}

/// The rules in effect if any ends in `target`, and the ID stack of `window`,
/// unless an added element is being laid out.
///
/// # Safety
/// `window` is null or the live window being laid out.
unsafe fn leaf_rules(
   target: Target,
   window: usize,
) -> Option<(Rc<InEffect>, &'static Found, Stack<'static>)> {
   let sheet = sheet(|sheet| sheet.index.any_ending_in(target)).filter(|_| !adding())?;
   let found = FOUND.get()?;
   // SAFETY: forwarded from the caller.
   let stack = unsafe { found.stack(window) }?;
   Some((sheet, found, stack))
}

/// Writes the `svg` rules that match an `Svg` into its base style.
///
/// # Safety
/// `window` is the window laying out `svg`.
unsafe fn style_svg(window: usize, svg: usize) {
   // SAFETY: the caller's window.
   let Some((sheet, found, stack)) =
      (unsafe { leaf_rules(Target::Svg, window) }).filter(|_| svg != 0)
   else {
      return;
   };
   let base = LazyCell::new(|| {
      // SAFETY: the `Svg`'s boxed base style, where `svg_layout` found it.
      let boxed =
         unsafe { (svg as *const u8).add(found.svg.style_box).cast::<*mut u8>().read_unaligned() };
      // SAFETY: as read there.
      unsafe { Boxed::open(boxed, found) }
   });
   leaf(&sheet, stack, Target::Svg, None, |rule| {
      if let Some(base) = &*base {
         write(&base.style, base.under, rule.props.iter());
      }
   });
}

/// Runs `apply` for each rule of `sheet` ending in `target` that matches a
/// leaf a `Div` is laying out inside it: its path is the `Div`'s, then any
/// names pushed since, then the leaf, which has no place. A layout request
/// with `count` children, as many as the `Div` has, is the `Div`'s own.
fn leaf(
   sheet: &Sheet,
   stack: Stack<'_>,
   target: Target,
   count: Option<usize>,
   apply: impl FnMut(&Rule),
) {
   let _ = FRAMES.try_with(|frames| {
      let frames = frames.try_borrow().ok()?;
      // SAFETY: the `Div` whose layout is under way, which has laid out its
      // children by the time it asks for its own box.
      let own = |parent: &Frame, count| unsafe { crate::views::children(parent.div as *mut u8) }
         .is_none_or(|children| children.len() == count);
      let parent = frames.last().filter(|parent| count.is_none_or(|count| !own(parent, count)))?;
      let pushed = || stack.names(parent.id_len.min(stack.len()));
      let mut names = parent.names;
      pushed().for_each(|name| names.insert_name(name));
      let mut rules = sheet
         .index
         .ending_in(target)
         .map(|number| &sheet.rules[number as usize])
         .filter(|rule| names.contains(&rule.required))
         .peekable();
      rules.peek()?;
      let mut levels = [Level::EMPTY; DEEPEST];
      let mut count = path::read(&frames, stack, &mut levels)?;
      for (name, target) in pushed().map(|name| (name, Target::Div)).chain([(&[][..], target)]) {
         *levels.get_mut(count)? = Level {
            name,
            place: None,
            target,
            container: false,
         };
         count += 1;
      }
      rules.filter(|rule| rule.selector.matches(&levels[..count])).for_each(apply);
      Some(())
   });
}

/// Writes the `node` rules that match a box a `Div` is laying out as one of
/// its children into the full `Style` it hands the layout engine.
///
/// # Safety
/// `style` is the full `Style` being handed to the layout engine with `count`
/// children.
unsafe fn style_node(style: usize, count: usize) {
   let window = WINDOW.try_with(Cell::get).unwrap_or(0);
   // SAFETY: the window this thread lays out, 0 for none.
   let Some((sheet, found, stack)) =
      (unsafe { leaf_rules(Target::Node, window) }).filter(|_| style != 0)
   else {
      return;
   };
   leaf(&sheet, stack, Target::Node, Some(count), |rule| {
      // SAFETY: the caller's `Style`, whose fields `nodes.style` holds.
      unsafe { write_node(style as *mut u8, &found.nodes.style, &rule.props) };
   });
}

/// `(window, inspector_id, closure) -> LayoutId`, the closure's first word the
/// `Div`. Gives the `Div` a frame for as long as its layout runs, and writes
/// its rules before Discord reads its style or its children.
///
/// # Safety
/// `call` is Discord's, of a `Div`'s layout.
unsafe fn lay_out_div(call: Call) -> usize {
   let mut leave = Leave::default();
   // SAFETY: the caller's call.
   guard("styling a container", || leave = unsafe { enter(&call) });
   let _leave = leave;
   // SAFETY: the caller's call.
   unsafe { DIV.pass(&call) }
}

/// What a `Div`'s layout undoes as it ends: its frame, and the count of added
/// elements being laid out.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools, reason = "each undoes one thing on leave")]
struct Leave {
   depth:  Option<usize>,
   adding: bool,
   /// Counted in [`NESTED`], for a background picture.
   nested: bool,
   /// Set [`IN_ROLES`], having put the profile sections in.
   roles:  bool,
   /// Set [`IN_BADGES`], having found the badge row's container.
   badges: bool,
   /// Pushed onto [`AROUND`], for the profile sections' place.
   around: bool,
}

thread_local! {
   /// Whether the badge row's container is laying out, so the containers
   /// inside it, under the same ID, get no plugin row.
   static IN_BADGES: Cell<bool> = const { Cell::new(false) };
   /// How many `Div`s are laying out around the one entering, counted while
   /// a theme has a background picture: a window's outermost has none.
   static NESTED: Cell<usize> = const { Cell::new(0) };
   /// Whether a role list that got the profile sections is laying out, so
   /// the containers inside it, under the same ID, get none.
   static IN_ROLES: Cell<bool> = const { Cell::new(false) };
   /// Each window's root, learned from its first top-level `Div`.
   static ROOTS: RefCell<Roots> = const { RefCell::new(Roots::new()) };
}

/// What tells a window's root view from another top-level one: the tag and
/// first payload word (a view's `EntityId`) of the ID stack's first entry,
/// none for an empty stack. Padding is left out, as a new `ElementId` need
/// not copy it.
type RootKey = Option<[u8; 9]>;

/// The key of `stack`'s first entry, as [`RootKey`] says.
fn root_key(stack: &Stack<'_>) -> RootKey {
   if stack.len() == 0 {
      return None;
   }
   let entry = stack.entry(0)?;
   let word = entry.get(8..16)?;
   let mut key = [0; 9];
   key[0] = entry[0];
   key[1..].copy_from_slice(word);
   Some(key)
}

/// A hash of `stack`'s whole path: each entry's name, or its tag and first
/// payload word as [`RootKey`] takes them. Tells one top-level `Div` from
/// another at the same depth (a sibling view, a list row) without keeping
/// the stack.
fn path_hash(stack: &Stack<'_>) -> u64 {
   path_hash_to(stack, stack.len())
}

/// [`path_hash`] of `stack`'s first `end` entries, the path a `Div` around
/// the one laying out had.
fn path_hash_to(stack: &Stack<'_>, end: usize) -> u64 {
   fn eat(hash: &mut u64, bytes: &[u8]) {
      for &byte in bytes {
         *hash ^= u64::from(byte);
         *hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
      }
   }
   let mut hash = 0xCBF2_9CE4_8422_2325;
   for index in 0..end.min(stack.len()) {
      if let Some(name) = stack.name(index) {
         eat(&mut hash, &[0xFE]);
         eat(&mut hash, name);
      } else if let Some(entry) = stack.entry(index) {
         eat(&mut hash, &entry[..1]);
         eat(&mut hash, entry.get(8..16).unwrap_or_default());
      }
   }
   hash
}

/// `stack`'s path for the log: its names, `_` for an entry without one.
pub(super) fn describe(stack: &Stack<'_>) -> String {
   let parts = (0..stack.len())
      .map(|index| stack.name(index).map_or_else(|| "_".into(), String::from_utf8_lossy))
      .collect::<Vec<_>>();
   parts.join(" > ")
}

/// A `Div` laid out with no other around it: list rows and cached views,
/// laid out as roots of their own, are, as are the window's root, its
/// deferred elements, prompts and tooltips.
#[derive(Clone, Copy, PartialEq, Eq)]
struct TopLevel {
   key:    RootKey,
   /// The ID stack's length, with the `Div`'s own ID if it has one.
   depth:  usize,
   path:   u64,
   has_id: bool,
}

/// What [`Roots::accept`] made of a top-level `Div`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Verdict {
   /// The window's root: the picture goes in.
   Root,
   /// The shallowest of its window so far, learned as the root to be.
   Shallower,
   /// Another, or the root before it is trusted.
   Other,
}

/// A window's root as learned so far.
#[derive(Clone, Copy)]
struct Learned {
   window: usize,
   /// The shallowest top-level `Div` under the window's key.
   root:   TopLevel,
   /// Top-level `Div`s under the key since `root` was learned.
   seen:   u32,
   /// Top-level `Div`s in a row under another key.
   misses: u32,
}

/// Each window's root, by the window's address. Every element of a window
/// is laid out under its root view's ID, the first on the stack, and its
/// root `Div` is the shallowest of them: a list row or a cached view, laid
/// out alone, is under the root's path, and a deferred element under the
/// path of the element that made it. A tooltip or a prompt, a view of its
/// own, has another first ID. What the root's `Div` looks like is learned,
/// as the first one a window lays out need not be it, and trusted after
/// [`Self::WARM`] more.
struct Roots {
   /// Oldest first.
   windows: [Learned; Self::WINDOWS],
   len:     usize,
}

impl Roots {
   /// The most windows remembered; past it the oldest is forgotten.
   const WINDOWS: usize = 16;
   /// Top-level `Div`s in a row under another first ID after which a window
   /// is taken to be new, at a reused address, or to have a new root view,
   /// and its root learned again. Only a tooltip or a prompt comes between.
   const MISSES: u32 = 32;
   /// Top-level `Div`s under a window's key after which the shallowest is
   /// trusted to be the root: a root lays out whenever any view in it
   /// changes, well within these.
   const WARM: u32 = 64;

   const fn new() -> Self {
      const EMPTY: Learned = Learned {
         window: 0,
         root:   TopLevel { key: None, depth: 0, path: 0, has_id: false },
         seen:   0,
         misses: 0,
      };
      Self { windows: [EMPTY; Self::WINDOWS], len: 0 }
   }

   /// What `top`, laid out in `window`, is: its root once learned, learning
   /// it as it goes.
   fn accept(&mut self, window: usize, top: TopLevel) -> Verdict {
      let fresh = Learned { window, root: top, seen: 0, misses: 0 };
      let known = &mut self.windows[..self.len];
      let Some(slot) = known.iter_mut().find(|slot| slot.window == window) else {
         if self.len == Self::WINDOWS {
            self.windows.copy_within(1.., 0);
            self.len -= 1;
         }
         self.windows[self.len] = fresh;
         self.len += 1;
         return Verdict::Shallower;
      };
      if slot.root.key != top.key {
         slot.misses += 1;
         if slot.misses > Self::MISSES {
            *slot = fresh;
            return Verdict::Shallower;
         }
         return Verdict::Other;
      }
      slot.misses = 0;
      if top.depth < slot.root.depth {
         *slot = fresh;
         return Verdict::Shallower;
      }
      slot.seen = slot.seen.saturating_add(1);
      if top == slot.root && slot.seen >= Self::WARM { Verdict::Root } else { Verdict::Other }
   }
}

impl Drop for Leave {
   fn drop(&mut self) {
      let Self { depth, adding, nested, roles, badges, around } = *self;
      if around {
         let _ = AROUND.try_with(|stack| {
            let top = stack.try_borrow_mut().ok().and_then(|mut stack| stack.pop());
            // The sections went in where no role list followed: that parent
            // is another profile's now.
            if top.is_some_and(|top| top.inserted && !top.hosted) {
               let _ = ROLES_SLOT.try_with(|slot| slot.set(None));
            }
         });
      }
      if nested {
         let _ = NESTED.try_with(|cell| cell.set(cell.get().saturating_sub(1)));
      }
      if roles {
         let _ = IN_ROLES.try_with(|cell| cell.set(false));
      }
      if badges {
         let _ = IN_BADGES.try_with(|cell| cell.set(false));
      }
      if depth.is_none() && !adding {
         return;
      }
      guard("leaving a container", || {
         if let Some(depth) = depth {
            let _ = FRAMES.try_with(|frames| frames.try_borrow_mut().map(|mut f| f.truncate(depth)));
            if depth == 0 {
               let _ = WINDOW.try_with(|cell| cell.set(0));
            }
         }
         if adding {
            let _ = ADDING.try_with(|cell| cell.set(cell.get().saturating_sub(1)));
         }
      });
   }
}

/// Gives the `Div` of `call` a frame, at its place among its parent's
/// children when it is one of them, and writes its rules; none while no rule
/// in effect needs one, nor for an added `::before` or `::after`, inside which
/// no rule applies.
///
/// # Safety
/// `call` is Discord's, of a `Div`'s layout.
unsafe fn enter(call: &Call) -> Leave {
   let mut leave = Leave::default();
   let inspecting = inspecting();
   let styling = sheet(lays_out).is_some();
   let previewing = previews();
   let walling = crate::wallpaper::wanted();
   let sectioning = crate::profile_section::wanted();
   let badging = crate::badge_row::wanted();
   if adding() || !(inspecting || styling || previewing || walling || sectioning || badging) {
      return leave;
   }
   // Lock-free, and one relaxed load while the profiler is off: this runs for
   // every `Div` of every frame.
   let _span = phoenix_runtime::perf_span!("layout enter");
   let [window, _, env, ..] = call.x;
   // SAFETY: the closure whose first word is the `Div` being laid out.
   let div = if env == 0 { ptr::null_mut() } else { unsafe { *(env as *const *mut u8) } };
   if walling && let Ok(outer) = NESTED.try_with(|cell| cell.replace(cell.get() + 1)) {
      leave.nested = true;
      if outer == 0 {
         // SAFETY: Discord's live window and the `Div` it is laying out.
         guard("putting in the background picture", || unsafe { wallpaper(window, div) });
      } else {
         // SAFETY: as above.
         guard("clearing the window's frames", || unsafe { unveil(window, div) });
      }
   }
   if previewing {
      // SAFETY: Discord's live window and the `Div` it is laying out.
      guard("adding file preview buttons", || unsafe { preview_row(window, div) });
   }
   if sectioning && !IN_ROLES.try_with(Cell::get).unwrap_or(true) {
      // SAFETY: Discord's live window and the `Div` it is laying out.
      guard("adding profile sections", || leave.roles = unsafe { roles_list(window, div) });
      if leave.roles {
         let _ = IN_ROLES.try_with(|cell| cell.set(true));
      }
   }
   if sectioning {
      // After `roles_list`, which reads this `Div`'s parent off the top.
      // SAFETY: Discord's live window and the `Div` it is laying out.
      guard("placing profile sections", || leave.around = unsafe { roles_parent(window, div) });
   }
   if badging && !IN_BADGES.try_with(Cell::get).unwrap_or(true) {
      // SAFETY: Discord's live window and the `Div` it is laying out.
      guard("adding profile badge decorations", || leave.badges = unsafe { badge_row(window, div) });
      if leave.badges {
         let _ = IN_BADGES.try_with(|cell| cell.set(true));
      }
   }
   if badging {
      // SAFETY: Discord's live window and the `Div` it is laying out.
      guard("noting the profile's user", || unsafe { profile_user(window, div) });
   }
   // SAFETY: Discord's live window and the `Div` it is laying out.
   let lit = inspecting && unsafe { inspect(window, div) };
   if styling {
      // SAFETY: as above.
      unsafe { lay_out(&mut leave, window, div) };
   }
   if lit && let Some(found) = FOUND.get() {
      // SAFETY: the live `Div` being laid out, after the rules wrote it.
      unsafe { paint_over(found, div) };
   }
   leave
}

/// Gives the `Div` a frame and writes its rules, as [`enter`] says.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn lay_out(leave: &mut Leave, window: usize, div: *mut u8) {
   leave.depth = FRAMES
      .try_with(|frames| {
         let mut frames = frames.try_borrow_mut().ok()?;
         let child = frames.last().and_then(|parent| {
            // SAFETY: the parent `Div`, whose layout is under way and which
            // reads its children without changing them.
            let children = unsafe { crate::views::children(parent.div as *mut u8) }?;
            let index = crate::views::holding(children, div)?;
            Some(place(index, children.len(), parent.added))
         });
         if child == Some(None) {
            leave.adding = ADDING.try_with(|cell| cell.set(cell.get() + 1)).is_ok();
            return None;
         }
         frames.push(Frame {
            place: child.flatten(),
            div: div.addr(),
            ..Frame::default()
         });
         Some(frames.len() - 1)
      })
      .ok()
      .flatten();
   let Some(depth) = leave.depth else {
      return;
   };
   if depth == 0 {
      let _ = WINDOW.try_with(|cell| cell.set(window));
   }
   if let Some(found) = FOUND.get()
      && !div.is_null()
   {
      // SAFETY: Discord's live window and the `Div` being laid out.
      unsafe { style(found, window, div, depth) };
   }
}

/// Puts the theme's background picture first in `div`, a window's outermost
/// container, laid over all of it and under everything else in it. Many
/// `Div`s lay out with none around them (list rows, cached views, deferred
/// elements, tooltips). The window's root is Discord's `Div` with the `root`
/// ID under `page-language` ([`is_window_root`]), every frame; only on a
/// build without those names does [`Roots`] learn it, the shallowest under
/// the root view's ID.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn wallpaper(window: usize, div: *mut u8) {
   /// Set once a window's root was known by its names: from then on, only
   /// such a root gets the picture, and nothing is learned.
   static NAMED: AtomicBool = AtomicBool::new(false);
   // Each says once which way this went, in the log `wallpaper` keeps.
   macro_rules! once {
      ($($arg:tt)+) => {{
         static ONCE: Once = Once::new();
         ONCE.call_once(|| log::info!(target: WALLPAPER_LOG, $($arg)+));
      }};
   }
   once!("wallpaper: layout hook reached");
   let Some(found) = FOUND.get() else {
      once!("wallpaper: skipped, elements not located");
      return;
   };
   if div.is_null() {
      once!("wallpaper: skipped, null Div");
      return;
   }
   // SAFETY: the caller's live window.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      once!("wallpaper: skipped, no ID stack");
      return;
   };
   // SAFETY: as `style` reads them, from the `Div` being laid out.
   let has_id = unsafe {
      let interactivity = div.add(found.gpui.div.interactivity).cast::<*mut u8>().read_unaligned();
      !interactivity.is_null() && *interactivity.add(found.layout.element_id) != NO_ID
   };
   let named = is_window_root(&stack, has_id);
   let verdict = if named {
      if !NAMED.swap(true, Ordering::Relaxed) {
         log::info!(target: WALLPAPER_LOG, "wallpaper: window root found by name ({})", describe(&stack));
      }
      Verdict::Root
   } else if NAMED.load(Ordering::Relaxed) {
      return;
   } else {
      let top = TopLevel {
         key: root_key(&stack),
         depth: stack.len(),
         path: path_hash(&stack),
         has_id,
      };
      ROOTS
         .try_with(|roots| roots.try_borrow_mut().map(|mut roots| roots.accept(window, top)))
         .ok()
         .and_then(Result::ok)
         .unwrap_or(Verdict::Other)
   };
   match verdict {
      Verdict::Root => {},
      Verdict::Shallower => {
         // A handful at most per window, as the depth only drops.
         static LEARNED: AtomicU32 = AtomicU32::new(0);
         if LEARNED.fetch_add(1, Ordering::Relaxed) < 24 {
            log::info!(
               target: WALLPAPER_LOG,
               "wallpaper: no root by name, window root so far: depth {}, own ID {has_id}, path {}",
               stack.len(),
               describe(&stack)
            );
         }
         return;
      },
      Verdict::Other => {
         once!("wallpaper: skipped a top-level Div, not the window root (depth {})", stack.len());
         return;
      },
   }
   let Some(url) = crate::wallpaper::url() else {
      once!("wallpaper: skipped, no picture showing");
      return;
   };
   let look = crate::wallpaper::look();
   if !gpui::object_fit_ready() && look.object_fit() != gpui::ObjectFit::Contain {
      once!(
         "wallpaper: fit {:?} is not supported on this build (Img object_fit not located), the \
          picture is contained",
         look.fit()
      );
   }
   let app = crate::redraw::ui_app().unwrap_or(ptr::null_mut());
   let picture = gpui::with_app(app, || {
      let Some(mut image) = gpui::image_filling_fit(&url, look.object_fit()) else {
         once!("wallpaper: no picture, img() not built (app null: {})", app.is_null());
         return None;
      };
      let Some(mut holder) = gpui::raw_div() else {
         once!("wallpaper: no picture, div() not built");
         return None;
      };
      // `Position::Absolute`.
      gpui::style_div(&mut holder, |s| {
         s.set(s.at.position, 1);
         s.lengths(&s.at.inset, gpui::gpui_px(0.0));
         s.lengths(&s.at.size, gpui::W_FULL);
      });
      let placed = gpui::push_any(&mut holder, &mut image);
      if placed {
         dim_over(&mut holder);
      }
      let picture = placed.then(|| gpui::div_any(holder)).flatten();
      if picture.is_none() {
         once!("wallpaper: no picture, holder not built");
      }
      picture
   });
   if let Some(picture) = picture {
      put_once(&stack, named, &url);
      // SAFETY: the live `Div` being laid out, before it lays out its children.
      unsafe { crate::views::fill(div, vec![picture], Vec::new(), false) };
   }
}

/// Lays `--background-dim`'s black over the picture already in `holder`, as
/// its next child, when the theme dims it.
fn dim_over(holder: &mut gpui::RawDiv) {
   let dim = crate::wallpaper::look().dim();
   if dim <= 0.0 {
      return;
   }
   let Some(mut shade) = gpui::raw_div() else {
      return;
   };
   // `Position::Absolute`, over all of the holder.
   gpui::style_div(&mut shade, |s| {
      s.set(s.at.position, 1);
      s.lengths(&s.at.inset, gpui::gpui_px(0.0));
      s.lengths(&s.at.size, gpui::W_FULL);
      s.solid_background([0.0, 0.0, 0.0, dim]);
   });
   if !gpui::div_any(shade).is_some_and(|mut shade| gpui::push_any(holder, &mut shade)) {
      static ONCE: Once = Once::new();
      ONCE.call_once(|| {
         log::info!(target: WALLPAPER_LOG, "wallpaper: dim not built, the picture shows undimmed");
      });
   }
}

/// Logs the picture going into the window root `stack` is, once per picture
/// shown, a theme turned off and on again included.
fn put_once(stack: &Stack<'_>, named: bool, url: &str) {
   static PUT: AtomicU64 = AtomicU64::new(0);
   let shown = crate::wallpaper::shown();
   if PUT.swap(shown, Ordering::Relaxed) != shown {
      log::info!(
         target: WALLPAPER_LOG,
         "wallpaper: picture put in the window root (depth {}, by name {named}, path {}) from {url}",
         stack.len(),
         describe(stack)
      );
   }
}

/// The log target the background picture's lines go under, which the loader
/// keeps in `fourcord.log`.
pub(super) const WALLPAPER_LOG: &str = "phoenix_runtime_desktop::wallpaper";

/// The names on the ID stack of a window's root `Div`, Discord's, which
/// carries the last as its own ID.
const WINDOW_ROOT: [&[u8]; 2] = [b"page-language", b"root"];

/// The names, outermost first, of the window-wide frames the picture lies
/// under: the root's and those inside it a theme cannot reach by its colors.
const FRAMES_UNDER: [&[u8]; 4] = [b"page-language", b"root", b"workspace", b"app-body"];

/// The deepest ID stack [`unveil`] reads: `app-body` is 8 entries deep, its
/// unnamed children's views one or two more.
const FRAME_DEPTH: usize = 10;

/// Whether `stack` is a window root `Div`'s: exactly [`WINDOW_ROOT`]'s
/// names, the last its own ID, unnamed views' IDs between them.
fn is_window_root(stack: &Stack<'_>, has_id: bool) -> bool {
   let len = stack.len();
   has_id
      && len <= FRAME_DEPTH
      && len.checked_sub(1).and_then(|last| stack.name(last)) == Some(WINDOW_ROOT[1])
      && stack.names(0).eq(WINDOW_ROOT.iter().copied())
}

/// Clears the opaque background of `div` when it is one of the window-wide
/// frames over the picture, `workspace` or `app-body`, or a `Div` without
/// a name of its own laid out among them or in the root's views around
/// them, the root itself left as it is: their colors are not the theme's
/// surfaces, and would hide the picture whatever those let through. One a
/// theme's own rule paints is painted after this, as it wants.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn unveil(window: usize, div: *mut u8) {
   let Some(found) = FOUND.get() else {
      return;
   };
   if div.is_null() {
      return;
   }
   // SAFETY: the caller's live window.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return;
   };
   if stack.len() > FRAME_DEPTH {
      return;
   }
   let mut count = 0;
   for name in stack.names(0) {
      if FRAMES_UNDER.get(count) != Some(&name) {
         return;
      }
      count += 1;
   }
   if count < WINDOW_ROOT.len() {
      return;
   }
   // SAFETY: as `paint_over` reads them, the `Div`'s `Interactivity`, its ID
   // and its base style box.
   let (has_id, boxed) = unsafe {
      let interactivity = div.add(found.gpui.div.interactivity).cast::<*mut u8>().read_unaligned();
      if interactivity.is_null() {
         return;
      }
      let has_id = *interactivity.add(found.layout.element_id) != NO_ID;
      let boxed = interactivity.add(found.styles.style).cast::<*mut u8>().read_unaligned();
      (has_id, Boxed::open(boxed, found))
   };
   // The root's own paints under the picture.
   if is_window_root(&stack, has_id) {
      return;
   }
   let Some(boxed) = boxed else {
      return;
   };
   let Some(color) = boxed.under.filter(|color| color[3] >= OPAQUE) else {
      return;
   };
   // A surface the theme made opaque on purpose (`--surface-opacity-N: 1`) is
   // its own, not a frame to clear; translucent ones are under `OPAQUE`.
   if crate::wallpaper::keeps(color) {
      return;
   }
   thread_local! {
      /// The paths [`unveil`] logged for the picture showing.
      static CLEARED: RefCell<Cleared> = const { RefCell::new(Cleared::new()) };
   }
   let key = names_hash(&stack, has_id);
   let shown = crate::wallpaper::shown();
   let fresh = CLEARED
      .try_with(|cleared| cleared.try_borrow_mut().is_ok_and(|mut cleared| cleared.first(shown, key)))
      .unwrap_or(false);
   if fresh {
      log::info!(
         target: WALLPAPER_LOG,
         "wallpaper: cleared an opaque frame over the picture (hsla {color:?}, own ID {has_id}, path {})",
         describe(&stack)
      );
   }
   boxed.style.solid_background([0.0; 4]);
}

/// The alpha from which a frame's background hides the picture.
const OPAQUE: f32 = 0.99;

/// The frames [`unveil`] logged clearing, each path once per picture shown:
/// it clears the same frames on every layout. The quad paint hook logs
/// Discord's gradients the same way (`paint::ungradient`).
pub(super) struct Cleared {
   /// The [`crate::wallpaper::shown`] count the paths are of.
   shown: u64,
   paths: Vec<u64>,
}

impl Cleared {
   /// How many paths are logged per picture shown.
   const MOST: usize = 32;

   pub(super) const fn new() -> Self {
      Self {
         shown: 0,
         paths: Vec::new(),
      }
   }

   /// Whether the frame at `path` is the first logged for picture `shown`,
   /// and under the cap. A new picture, or the same one shown again after
   /// it went off, logs its frames anew.
   pub(super) fn first(&mut self, shown: u64, path: u64) -> bool {
      self.first_of(shown, path, Self::MOST)
   }

   /// [`Self::first`], at most `most` paths per picture shown.
   pub(super) fn first_of(&mut self, shown: u64, path: u64, most: usize) -> bool {
      if self.shown != shown {
         self.shown = shown;
         self.paths.clear();
      }
      if self.paths.len() >= most.min(Self::MOST) || self.paths.contains(&path) {
         return false;
      }
      self.paths.push(path);
      true
   }
}

/// A hash of `stack`'s path as [`describe`] shows it, its names and a mark
/// for each entry without one, and of whether the `Div` has its own ID. Unlike
/// [`path_hash`] it leaves out what an unnamed entry holds, a view's or a
/// counter's number, which differs from one layout of the same frame to the
/// next.
pub(super) fn names_hash(stack: &Stack<'_>, has_id: bool) -> u64 {
   let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
   let mut eat = |bytes: &[u8]| {
      for &byte in bytes {
         hash ^= u64::from(byte);
         hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
      }
   };
   for index in 0..stack.len() {
      match stack.name(index) {
         Some(name) => {
            eat(&[0xFE]);
            eat(name);
         },
         None => eat(&[0xFF]),
      }
   }
   eat(&[u8::from(has_id)]);
   hash
}

/// Puts the plugins' file preview buttons into `div` when it is the button
/// row of a text attachment's preview (`chat-row-<id>.….ktext-<n>.1`).
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn preview_row(window: usize, div: *mut u8) {
   let Some(found) = FOUND.get() else {
      return;
   };
   if div.is_null() {
      return;
   }
   // SAFETY: as `style` reads them, from the `Div` being laid out.
   let has_id = unsafe {
      let interactivity = div.add(found.gpui.div.interactivity).cast::<*mut u8>().read_unaligned();
      !interactivity.is_null() && *interactivity.add(found.layout.element_id) != NO_ID
   };
   if !has_id {
      return;
   }
   // SAFETY: the caller's live window, whose ID stack ends in the `Div`'s.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return;
   };
   if stack.len().checked_sub(1).and_then(|last| stack.name(last)) != Some(&b"1"[..]) {
      return;
   }
   let mut path = [&[][..]; DEEPEST];
   let mut len = 0;
   for name in stack.names(0) {
      let Some(slot) = path.get_mut(len) else {
         return;
      };
      *slot = name;
      len += 1;
   }
   let Some((message, index)) = crate::composer::buttons::preview_target(&path[..len]) else {
      return;
   };
   let Some(row) = crate::composer::buttons::preview_buttons(message, index) else {
      return;
   };
   // SAFETY: the live `Div` being laid out, before it lays out its children.
   unsafe { crate::views::fill(div, vec![row], Vec::new(), false) };
}

/// How many entries at the top of the ID stack [`roles_list`] reads for the
/// role list's host ID: the `Div`'s own, the view's that can hold it, and
/// the host's above them, with one to spare.
const ROLES_DEPTH: usize = 4;

/// The log target of the profile sections' lines, which the loader keeps in
/// `fourcord.log`.
const SECTIONS_LOG: &str = "phoenix_runtime_desktop::profile_section";

/// How long a role list's place is kept from another one laid out since:
/// two profiles showing at once lay out in one frame, well within it.
const ROLES_HELD: Duration = Duration::from_millis(500);

/// A `Div` laying out around the one entering, while profile sections are
/// wanted.
#[derive(Clone, Copy)]
struct Around {
   div:      usize,
   /// The ID stack's length as its layout began.
   len:      usize,
   /// Whether the sections went in among its children.
   inserted: bool,
   /// Whether a role list's host laid out right inside it.
   hosted:   bool,
}

/// Where the profile sections go: right after the role list's host among
/// its parent's children (after the last child of a container around it,
/// for a host laying out one row), the parent known by its window, ID stack
/// length and path as its layout begins, and by its children's count.
#[derive(Clone, Copy)]
struct RolesPlace {
   window: usize,
   len:    usize,
   path:   u64,
   /// The parent's children before the sections went in.
   count:  usize,
   /// The host's place among them.
   index:  usize,
   /// When the host was last seen there.
   seen:   Instant,
}

thread_local! {
   /// The window and ID stack index of the role list host's entry whose first
   /// container was found, held until a `Div` lays out outside that entry,
   /// so its other containers are not taken for it.
   static ROLES_CLAIM: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
   /// [`ROLES_CLAIM`] for the `profile-badges` entry and the badge row.
   static BADGES_CLAIM: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
   /// The `Div`s laying out around the one entering, outermost first.
   static AROUND: RefCell<Vec<Around>> = const { RefCell::new(Vec::new()) };
   /// Where the profile sections go, as the last frame found it.
   static ROLES_SLOT: Cell<Option<RolesPlace>> = const { Cell::new(None) };
   /// By role list host, as `(window, ID stack depth, path hash)`, frames in
   /// a row it laid out without the sections put after it, most recent
   /// first, so one surface's misses never move another's sections.
   static ROLES_MISSES: Cell<[Option<(RolesHost, u32)>; ROLES_HOSTS]> =
      const { Cell::new([None; ROLES_HOSTS]) };
}

/// A role list host's window, its parent's ID stack depth and path hash.
type RolesHost = (usize, usize, u64);

/// Hosts [`ROLES_MISSES`] counts for at once: a profile popout, a full
/// profile and a DM's side panel can each show one.
const ROLES_HOSTS: usize = 4;

/// [`ROLES_MISSES`] past which the sections go last inside the host instead:
/// the first frame only notes the place, the next one inserts.
const ROLES_MISSES_MAX: u32 = 3;

/// Counts a frame of `host` against [`ROLES_MISSES`], or clears its count
/// once the sections went in after it. Its misses in a row.
fn roles_misses(host: RolesHost, inserted: bool) -> u32 {
   ROLES_MISSES
      .try_with(|cell| {
         let mut hosts = cell.get();
         let at = hosts.iter().position(|entry| entry.is_some_and(|(held, _)| held == host));
         if inserted {
            if let Some(at) = at {
               hosts[at] = None;
               cell.set(hosts);
            }
            return 0;
         }
         let misses = at.and_then(|at| hosts[at]).map_or(0, |(_, misses)| misses).saturating_add(1);
         // Most recent first; the least recent host drops off the end.
         let end = at.unwrap_or(ROLES_HOSTS - 1);
         hosts[..=end].rotate_right(1);
         hosts[0] = Some((host, misses));
         cell.set(hosts);
         misses
      })
      .unwrap_or(0)
}

/// Where `id` is within [`ROLES_DEPTH`] entries of the top of `stack`, for
/// the first container laid out under that entry only: the others under it,
/// siblings included, find it in `held` and get nothing, until a `Div` lays
/// out outside it, as the next frame's outer ones do. One ID compare per `Div`
/// on top of the search. The entry is the one whose name `wanted` takes.
fn claim_by(
   held: &'static std::thread::LocalKey<Cell<Option<(usize, usize)>>>,
   window: usize,
   stack: &Stack<'_>,
   wanted: impl Fn(&[u8]) -> bool,
) -> Option<usize> {
   let len = stack.len();
   if let Some((claimed, at)) = held.try_with(Cell::get).ok()? {
      if claimed == window && at < len && stack.name(at).is_some_and(&wanted) {
         return None;
      }
      let _ = held.try_with(|cell| cell.set(None));
   }
   let at = (len.saturating_sub(ROLES_DEPTH)..len)
      .rev()
      .find(|&index| stack.name(index).is_some_and(&wanted))?;
   let _ = held.try_with(|cell| cell.set(Some((window, at))));
   Some(at)
}

/// Puts the profile sections last inside the role list's host `div`, after
/// the insert next to it missed `misses` frames in a row.
///
/// # Safety
/// `div` is the live `Div` being laid out, before it lays out its children.
unsafe fn sections_inside(div: *mut u8, misses: u32) {
   static LOGGED: AtomicU32 = AtomicU32::new(0);
   let sections = crate::profile_section::element();
   let drew = sections.is_some();
   if let Some(sections) = sections {
      // SAFETY: as the caller says.
      unsafe { crate::views::fill(div, Vec::new(), vec![sections], false) };
   }
   if LOGGED.fetch_add(1, Ordering::Relaxed) < 4 {
      log::info!(
         target: SECTIONS_LOG,
         "profile sections: not put after the role list for {misses} frames, so last inside it ({})",
         if drew { "drawn" } else { "nothing to draw yet" }
      );
   }
}

/// Finds the role list's host on a profile: `div` is the first container laid
/// out under Discord's `Hosted<…roles::RolesMsg>` ID
/// ([`crate::profile_section::is_roles_host`]), within [`ROLES_DEPTH`]
/// entries of the top of the ID stack, bots' under `profile-bot-roles` and
/// users' alike. Notes its place among the children of the `Div` around it,
/// where [`roles_parent`] puts the sections next frame, right after it.
/// Where that place can't be told (the host a component rendered), the
/// sections go last inside the host. A host laying out one row, a role's
/// own, gets none of that: [`roles_row`] places them instead. Whether it is
/// the host, so the containers inside it are not.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn roles_list(window: usize, div: *mut u8) -> bool {
   static LOGGED: AtomicU32 = AtomicU32::new(0);
   let Some(found) = FOUND.get() else {
      return false;
   };
   if div.is_null() {
      return false;
   }
   // SAFETY: the caller's live window, whose ID stack ends in the `Div`'s
   // own ID when it has one.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return false;
   };
   let len = stack.len();
   let Some(at) = claim_by(&ROLES_CLAIM, window, &stack, crate::profile_section::is_roles_host) else {
      return false;
   };
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: GPUI's UI thread lays `div` out in the live `window`, whose
   // render stack tops with the view the role list draws in, the one a fold
   // or a plugin's answer notifies.
   unsafe {
      crate::redraw::capture(
         crate::redraw::Target::ProfileSections,
         ptr::with_exposed_provenance_mut(window),
      );
   }
   let parent = AROUND
      .try_with(|around| {
         let mut around = around.try_borrow_mut().ok()?;
         let parent = around.last_mut()?;
         parent.hosted = true;
         Some(*parent)
      })
      .ok()
      .flatten();
   // SAFETY: the live `Div` being laid out.
   if unsafe { is_one_row(found, div) } {
      // SAFETY: called as `div` lays out, inside the `Div`s on `AROUND`.
      unsafe { roles_row(found, window, &stack, at) };
      return true;
   }
   let place = parent.and_then(|parent| {
      // SAFETY: the `Div` around this one, whose layout is under way and
      // which reads its children without changing them.
      let children = unsafe { crate::views::children(parent.div as *mut u8) }?;
      let index = crate::views::holding(children, div)?;
      let count = children.len() - usize::from(parent.inserted);
      (index < count && parent.len <= len).then(|| RolesPlace {
         window,
         len: parent.len,
         path: path_hash_to(&stack, parent.len),
         count,
         index,
         seen: Instant::now(),
      })
   });
   let logged = LOGGED.load(Ordering::Relaxed) < 4;
   let mut said = None;
   if let Some(place) = place {
      let kept = hold_place(place);
      let inserted = parent.is_some_and(|parent| parent.inserted);
      // Frames in a row the sibling insert did not happen in: past a few,
      // the sections go last inside the host, so they never stay away.
      let misses = roles_misses((place.window, place.len, place.path), inserted);
      if kept && misses > ROLES_MISSES_MAX {
         // SAFETY: the live `Div` being laid out, before it lays out its
         // children.
         unsafe { sections_inside(div, misses) };
      }
      if logged && !inserted {
         said = Some(if kept {
            format!(
               "after child {} of {} of its parent (ID stack {})",
               place.index + 1,
               place.count,
               place.len
            )
         } else {
            "nowhere, another profile's role list has them".to_owned()
         });
      }
   } else {
      let sections = crate::profile_section::element();
      let drew = sections.is_some();
      if let Some(sections) = sections {
         // SAFETY: the live `Div` being laid out, before it lays out its
         // children.
         unsafe { crate::views::fill(div, Vec::new(), vec![sections], false) };
      }
      if logged {
         said = Some(format!(
            "last inside it, its parent's children unknown (parent seen: {}, {})",
            parent.is_some(),
            if drew { "drawn" } else { "nothing to draw yet" }
         ));
      }
   }
   if let Some(said) = said {
      LOGGED.fetch_add(1, Ordering::Relaxed);
      log::info!(
         target: SECTIONS_LOG,
         "profile sections: role list host found {} ID(s) under {}; sections go {said}",
         len - 1 - at,
         describe(&stack)
      );
   }
   true
}

/// Notes `place` as where the profile sections go, unless another profile's
/// role list, laid out within [`ROLES_HELD`], has them. Whether it was noted.
fn hold_place(place: RolesPlace) -> bool {
   ROLES_SLOT
      .try_with(|slot| {
         let other = slot.get().filter(|old| {
            (old.window, old.len, old.path) != (place.window, place.len, place.path)
               && old.seen.elapsed() < ROLES_HELD
         });
         if other.is_none() {
            slot.set(Some(place));
         }
         other.is_none()
      })
      .unwrap_or(false)
}

/// GPUI's `Display::Flex`, a `StyleRefinement`'s `Option<Display>` byte:
/// `Block`, `Flex`, `Grid`, `None`, then the niche of none set.
const DISPLAY_FLEX: u8 = 1;
/// `FlexDirection::Row` and `RowReverse` in Taffy's order, which GPUI's copy
/// keeps (`row`, `column`, `row-reverse`, `column-reverse`, as the theme
/// parser writes them and the `flex_col` builder stores `1`), and none set.
const DIRECTION_ROW: u8 = 0;
const DIRECTION_ROW_REVERSE: u8 = 2;
const DIRECTION_UNSET: u8 = 4;
/// `FlexWrap::NoWrap` (then `Wrap`, `WrapReverse`), and none set.
const WRAP_NONE: u8 = 0;
const WRAP_UNSET: u8 = 3;

/// Whether a `Div` whose style has `display`, `direction` and `wrap` (each
/// `Option<enum>` byte, none where unread) lays out its children in one row,
/// as `h_flex` does: one taller than the row sits beside the others, centered
/// on it, and spills over what is above and below. A byte no build writes is
/// no row, nor is an unread one.
const fn lays_out_one_row(display: Option<u8>, direction: Option<u8>, wrap: Option<u8>) -> bool {
   matches!(display, Some(DISPLAY_FLEX))
      && matches!(direction, Some(DIRECTION_ROW | DIRECTION_ROW_REVERSE | DIRECTION_UNSET))
      && matches!(wrap, Some(WRAP_NONE | WRAP_UNSET))
}

/// Whether the live `Div` at `div` lays out one row ([`lays_out_one_row`])
/// by its base style; not where that style can't be read.
///
/// # Safety
/// `div` is a live `Div`, laying out or about to.
unsafe fn is_one_row(found: &Found, div: *mut u8) -> bool {
   // SAFETY: as `style` reads it, the base style box of the `Div`.
   let boxed = unsafe {
      let interactivity = div.add(found.gpui.div.interactivity).cast::<*mut u8>().read_unaligned();
      if interactivity.is_null() {
         return false;
      }
      Boxed::open(interactivity.add(found.styles.style).cast::<*mut u8>().read_unaligned(), found)
   };
   boxed.is_some_and(|Boxed { style, .. }| {
      lays_out_one_row(
         style.byte_at(style.at.display),
         style.byte_at(style.at.flex_direction),
         style.byte_at(style.at.flex_wrap),
      )
   })
}

/// The innermost of `around`, `(ID stack length as its layout began, whether
/// it lays out one row)` outermost first, that is no row and lays out under
/// at least the first `at` entries of the stack: at or inside the parent of
/// the role list host's entry `at`, never above it.
fn container_for(around: &[(usize, bool)], at: usize) -> Option<usize> {
   around.iter().rposition(|&(len, one_row)| !one_row && len >= at)
}

/// [`roles_list`] for a host laying out one row ([`is_one_row`]), a role's
/// own (the editable list's `pb-role-` rows) rather than the list: sections
/// inside it or beside it in that row squeeze the role and spill over the
/// cards above and below. Notes the end of the innermost container around it
/// that is no row ([`container_for`]) instead, where [`roles_parent`] puts
/// them next frame; with none, none are drawn.
///
/// # Safety
/// Called from [`roles_list`] as a `Div` lays out in `window`, whose ID stack
/// is `stack`, the host's entry at `at`: [`AROUND`] holds the live `Div`s
/// whose layout is under way around it.
unsafe fn roles_row(found: &Found, window: usize, stack: &Stack<'_>, at: usize) {
   static LOGGED: AtomicU32 = AtomicU32::new(0);
   let container = AROUND
      .try_with(|around| {
         let mut around = around.try_borrow_mut().ok()?;
         // Only those it can pick are read.
         let rows = around
            .iter()
            .map(|entry| {
               // SAFETY: a `Div` around the one laying out, whose layout is
               // under way, as the caller says.
               (entry.len, entry.len >= at && unsafe { is_one_row(found, entry.div as *mut u8) })
            })
            .collect::<Vec<_>>();
         let entry = &mut around[container_for(&rows, at)?];
         // The role list lays out inside it: its insert is this profile's,
         // which `Leave` must not take back.
         entry.hosted = true;
         Some(*entry)
      })
      .ok()
      .flatten();
   let place = container.and_then(|entry| {
      // SAFETY: a `Div` around this one, whose layout is under way and which
      // reads its children without changing them.
      let children = unsafe { crate::views::children(entry.div as *mut u8) }?;
      let count = children.len().checked_sub(usize::from(entry.inserted))?;
      Some(RolesPlace {
         window,
         len: entry.len,
         path: path_hash_to(stack, entry.len),
         count,
         // After the last: `roles_parent` puts them at its end.
         index: count.checked_sub(1)?,
         seen: Instant::now(),
      })
   });
   let logged = LOGGED.load(Ordering::Relaxed) < 4;
   let said = place.map_or_else(
      || logged.then(|| "and no container around it takes them, so none are drawn".to_owned()),
      |place| {
         let kept = hold_place(place);
         let inserted = container.is_some_and(|entry| entry.inserted);
         // Counted as for a host's parent, but never answered by going
         // inside the row, where they would sit beside the role again.
         let misses = roles_misses((place.window, place.len, place.path), inserted);
         (logged && !inserted).then(|| {
            if kept {
               format!(
                  "so sections go last inside the container at ID stack {}, after its {} children \
                   ({misses} frame(s) without them)",
                  place.len, place.count
               )
            } else {
               "so sections go nowhere, another profile's role list has them".to_owned()
            }
         })
      },
   );
   if let Some(said) = said {
      LOGGED.fetch_add(1, Ordering::Relaxed);
      log::info!(
         target: SECTIONS_LOG,
         "profile sections: the role list host under {} is one row (a role's own), {said}",
         describe(stack)
      );
   }
}

/// Puts the profile sections right after the role list's host when `div` is
/// the parent [`roles_list`] noted last frame, before it lays out its
/// children, and notes it as laying out around the ones that follow. Whether
/// it was noted, for [`Leave`] to take it off.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn roles_parent(window: usize, div: *mut u8) -> bool {
   let Some(found) = FOUND.get() else {
      return false;
   };
   if div.is_null() {
      return false;
   }
   // SAFETY: the caller's live window.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return false;
   };
   let len = stack.len();
   let slot = ROLES_SLOT.try_with(Cell::get).ok().flatten();
   let inserted = slot.is_some_and(|slot| {
      // SAFETY: the live `Div` being laid out, which has not read its
      // children yet; the slice is dropped before they change.
      let count = || unsafe { crate::views::children(div) }.map(<[RawAnyElement]>::len);
      // No time limit here: an idle profile redraws rarely, and expiring
      // its place would drop the sections on the next lone frame. The
      // window, depth, child count and path hash keep it specific.
      slot.window == window
         && slot.len == len
         && count() == Some(slot.count)
         && path_hash(&stack) == slot.path
         // Once a container around this one took them this frame, an ID-less
         // `Div` inside it with the same depth, path and child count doesn't.
         && !AROUND
            .try_with(|around| {
               around.try_borrow().is_ok_and(|around| around.iter().any(|entry| entry.inserted))
            })
            .unwrap_or(false)
         && crate::profile_section::element().is_some_and(|sections| {
            // SAFETY: the live `Div` being laid out, before it lays out its
            // children, nothing else touching them.
            unsafe { crate::views::insert(div, slot.index + 1, sections) }
         })
   });
   AROUND
      .try_with(|around| {
         around.try_borrow_mut().is_ok_and(|mut around| {
            around.push(Around { div: div.addr(), len, inserted, hosted: false });
            true
         })
      })
      .unwrap_or(false)
}

/// Puts the plugins' profile badge decorations last in `div`, right of its
/// box, when it is the outermost container of a profile's badge row: the
/// first laid out under the `profile-badges` ID (or `badge-row-target`, or
/// 2.0.102170's `Hosted<…profile_badges::RowMsg>`, whose row gets them in its
/// flow; [`crate::badge_row::is_badges_host`]), within [`ROLES_DEPTH`]
/// entries of the top of the ID stack. Whether it is that container, so the
/// ones inside it are not.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn badge_row(window: usize, div: *mut u8) -> bool {
   static LOGGED: AtomicU32 = AtomicU32::new(0);
   let Some(found) = FOUND.get() else {
      return false;
   };
   if div.is_null() {
      return false;
   }
   // SAFETY: the caller's live window, whose ID stack ends in the `Div`'s
   // own ID when it has one.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return false;
   };
   let len = stack.len();
   let Some(at) = claim_by(&BADGES_CLAIM, window, &stack, crate::badge_row::is_badges_host) else {
      return false;
   };
   let name = stack.name(at).unwrap_or_default();
   // 2.0.102170's row may be as wide as the profile: its items follow the
   // badges in its flow, where absolutely right of it they would be cut off.
   let inline = crate::badge_row::is_row_msg_host(name);
   let host = if inline {
      "RowMsg"
   } else if name == crate::badge_row::BADGES_ID {
      "profile-badges"
   } else {
      "badge-row-target"
   };
   let root = profile_root(&stack);
   let user = crate::badge_row::current_in(window, root);
   let row = user.and_then(|user| crate::badge_row::element(user, inline));
   let surface_now = surface(&stack);
   let said = (surface_now, user, row.is_some());
   // Once per change of what is drawn where on each profile, a few dozen
   // times a session.
   if said_changed(&BADGES_SAID, root, said) && LOGGED.fetch_add(1, Ordering::Relaxed) < 40 {
      log::info!(
         target: BADGES_LOG,
         "profile badge decorations: badge row found ({host}) on the {} ({} ID(s) under it), user {}, \
          drawing here: {} ({})",
         surface_now,
         len - 1 - at,
         user.map_or_else(|| "unknown".to_owned(), |user| user.to_string()),
         if row.is_some() { "yes" } else { "nothing (no items yet)" },
         describe(&stack),
      );
   }
   if let Some(row) = row {
      // SAFETY: the live `Div` being laid out, before it lays out its children.
      unsafe { crate::views::fill(div, Vec::new(), vec![row], false) };
   }
   true
}

/// Where the profile decorations' lines are kept in `fourcord.log`.
const BADGES_LOG: &str = "phoenix_runtime_desktop::badge_row";

thread_local! {
   /// What the badge row's last log line said, per profile ([`said_changed`]):
   /// the surface, the user and whether it drew any.
   static BADGES_SAID: Cell<[Option<BadgesSaid>; SAID_ROOTS]> = const { Cell::new([None; SAID_ROOTS]) };
}

/// [`BADGES_SAID`]'s surface, user and drawing.
type BadgesSaid = (&'static str, Option<u64>, bool);

/// The profiles [`said_changed`] keeps apart: the three [`Root`]s and none.
///
/// [`Root`]: crate::badge_row::Root
const SAID_ROOTS: usize = 4;

/// Notes `said` as the last log line of the profile `root`, whether it says
/// something new for it: two profiles showing at once take turns every
/// frame, and would each say theirs again every time with one line for both.
fn said_changed<T: Copy + PartialEq>(
   held: &'static std::thread::LocalKey<Cell<[Option<T>; SAID_ROOTS]>>,
   root: Option<crate::badge_row::Root>,
   said: T,
) -> bool {
   use crate::badge_row::Root;
   let at = match root {
      None => 0,
      Some(Root::Full) => 1,
      Some(Root::Side) => 2,
      Some(Root::Popout) => 3,
   };
   held
      .try_with(|cell| {
         let mut all = cell.get();
         let new = all[at] != Some(said);
         all[at] = Some(said);
         cell.set(all);
         new
      })
      .unwrap_or(false)
}

/// Which profile `stack` is in, for the log, the innermost by [`root_of`]: the
/// full profile is under `profile-modal` (2.0.102170) or IDs starting `fp-`
/// or `full-profile` (2.0.101989), the DM side profile under
/// `dm-profile-aside`, the popout under `profile-popout`. Walks the whole
/// stack, so only for a claimed container.
fn surface(stack: &Stack<'_>) -> &'static str {
   profile_surface(stack).unwrap_or("profile")
}

/// [`surface`], `None` where `stack` is under none of those IDs.
fn profile_surface(stack: &Stack<'_>) -> Option<&'static str> {
   root_of(stack.names(0)).map(|root| match root {
      crate::badge_row::Root::Full => "full profile",
      crate::badge_row::Root::Side => "side profile",
      crate::badge_row::Root::Popout => "popout",
   })
}

/// The innermost profile `stack` is in, by the IDs [`profile_surface`] knows,
/// so a profile's username pairs with its own name and badge rows while two
/// profiles show at once (a popout over the DM side profile). Walks the whole
/// stack, so only for a claimed container or a username.
fn profile_root(stack: &Stack<'_>) -> Option<crate::badge_row::Root> {
   root_of(stack.names(0))
}

/// 2.0.102170's full profile modal, `… > profile-modal > _ > el > …`: its IDs
/// inside start `fp-` only in places (`fp-connection-name-line-…`).
const PROFILE_MODAL_ID: &[u8] = b"profile-modal";

/// [`profile_root`] of an ID path, outermost first: the innermost of the full
/// profile (`profile-modal`, or an ID starting `fp-` or `full-profile`), the
/// DM side profile (`dm-profile-aside`, `side-panel-dm-profile…`) and the
/// popout (`profile-popout`) over it.
fn root_of<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> Option<crate::badge_row::Root> {
   use crate::badge_row::Root;
   let mut root = None;
   for name in names {
      if name == PROFILE_MODAL_ID || name.starts_with(b"fp-") || name.starts_with(b"full-profile") {
         root = Some(Root::Full);
      } else if name == b"dm-profile-aside" || name.starts_with(b"side-panel-dm-profile") {
         root = Some(Root::Side);
      } else if name == b"profile-popout" {
         root = Some(Root::Popout);
      }
   }
   root
}

/// Logs the profile and modal IDs a `Div` lays out under, and notes the user
/// its username ID names ([`note_username`]), whose decorations the badge row
/// ([`badge_row`]) draws.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn profile_user(window: usize, div: *mut u8) {
   let Some(found) = FOUND.get() else {
      return;
   };
   if div.is_null() {
      return;
   }
   // SAFETY: the caller's live window, whose ID stack ends in the `Div`'s
   // own ID when it has one.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return;
   };
   profile_ids(&stack);
   modal_ids(&stack);
   note_username(window, &stack);
}

/// Notes whose profile `stack` is in when its top is 2.0.102170's
/// `profile-open-username-<id>`, a prefix compare per `Div`; redraws when that
/// is a new user, so the decorations laid out before the username follow.
fn note_username(window: usize, stack: &Stack<'_>) {
   let Some(user) = stack
      .len()
      .checked_sub(1)
      .and_then(|top| stack.name(top))
      .and_then(crate::badge_row::username_user)
   else {
      return;
   };
   if crate::badge_row::note_profile_user(window, profile_root(stack), user) {
      static LOGGED: AtomicU32 = AtomicU32::new(0);
      if LOGGED.fetch_add(1, Ordering::Relaxed) < 4 {
         log::info!(target: BADGES_LOG, "profile badge decorations: user {user} from profile-open-username");
      }
      crate::accessories::invalidate_discord_windows();
   }
}

/// Names [`profile_ids`] logs at most, then it stops looking.
const PROFILE_IDS_MOST: usize = 8;

/// Names off any profile [`profile_ids`] keeps passing over, so it walks
/// their stacks once each; past these it no longer looks at new ones.
const PROFILE_IDS_SKIPPED: usize = 64;

/// Profile frames [`profile_ids`] looks through at most, counted each time the
/// first ID it logged lays out again: a profile lays out every frame it shows.
const PROFILE_IDS_FRAMES: u32 = 600;

thread_local! {
   /// Hashes of the names [`profile_ids`] logged, and of those it passed over.
   static PROFILE_IDS: RefCell<(Vec<u64>, Vec<u64>)> = const { RefCell::new((Vec::new(), Vec::new())) };
   /// The profile frames [`profile_ids`] has seen.
   static PROFILE_IDS_SEEN: Cell<u32> = const { Cell::new(0) };
   /// Set once [`profile_ids`] reached [`PROFILE_IDS_MOST`] or
   /// [`PROFILE_IDS_FRAMES`], after which it does nothing.
   static PROFILE_IDS_DONE: Cell<bool> = const { Cell::new(false) };
}

/// Logs, once each and [`PROFILE_IDS_MOST`] in all, the IDs with `badge` or
/// `name` in them near the top of `stack` on a profile (under one of the IDs
/// [`surface`] knows), with their path: where a build moved a profile's badge
/// row or display name row, the next run's log names the IDs to place the
/// decorations by. A few byte compares per `Div` (the top [`ROLES_DEPTH`]
/// names), the whole stack only for a name not seen before, and nothing once
/// [`PROFILE_IDS_MOST`] names or [`PROFILE_IDS_FRAMES`] profile frames went by.
fn profile_ids(stack: &Stack<'_>) {
   if PROFILE_IDS_DONE.try_with(Cell::get).unwrap_or(true) {
      return;
   }
   let _ = PROFILE_IDS.try_with(|ids| {
      let Ok(mut ids) = ids.try_borrow_mut() else {
         return;
      };
      let (logged, skipped) = &mut *ids;
      let stop = || {
         let _ = PROFILE_IDS_DONE.try_with(|done| done.set(true));
      };
      if logged.len() >= PROFILE_IDS_MOST {
         stop();
         return;
      }
      let len = stack.len();
      let has = |name: &[u8], part: &[u8]| name.windows(part.len()).any(|bytes| bytes == part);
      for index in len.saturating_sub(ROLES_DEPTH)..len {
         let Some(name) = stack.name(index) else {
            continue;
         };
         if !(has(name, b"badge") || has(name, b"name")) {
            continue;
         }
         let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
         for &byte in name {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3);
         }
         if logged.first() == Some(&hash) {
            let seen = PROFILE_IDS_SEEN
               .try_with(|seen| {
                  seen.set(seen.get().saturating_add(1));
                  seen.get()
               })
               .unwrap_or(PROFILE_IDS_FRAMES);
            if seen >= PROFILE_IDS_FRAMES {
               stop();
               return;
            }
         }
         if logged.contains(&hash) || skipped.contains(&hash) {
            continue;
         }
         if skipped.len() >= PROFILE_IDS_SKIPPED && !name.starts_with(b"profile") {
            continue;
         }
         // The whole stack, once per new name.
         let Some(surface_now) = profile_surface(stack) else {
            if skipped.len() < PROFILE_IDS_SKIPPED {
               skipped.push(hash);
            }
            continue;
         };
         logged.push(hash);
         log::info!(
            target: BADGES_LOG,
            "profile badge decorations: ID {:?} on the {surface_now}: {}",
            String::from_utf8_lossy(name),
            describe(stack),
         );
         if logged.len() >= PROFILE_IDS_MOST {
            stop();
            return;
         }
      }
   });
}

/// IDs [`modal_ids`] logs at most (each one new), then it stops looking.
const MODAL_IDS_MOST: usize = 64;

/// How deep in the stack 2.0.102170's `profile-modal` may be:
/// `_ > page-language > root > _ > ModalSurface > ModalFrame > dialog-… >
/// modal > ScaleFade > mana-modal-content > _ > _ > profile-modal` puts it
/// at 12.
const MODAL_DEPTH: usize = 24;

thread_local! {
   /// Hashes of the top names [`modal_ids`] looked at, and how many it
   /// logged; `None` once it is done.
   static MODAL_IDS: RefCell<Option<(HashSet<u64>, usize)>> = RefCell::new(Some((HashSet::new(), 0)));
}

/// Where `stack` is under [`PROFILE_MODAL_ID`], by its index, looking only in
/// a modal (`…ModalSurface` fifth from the root) and at most [`MODAL_DEPTH`]
/// deep: a name compare for a `Div` in no modal.
fn under_profile_modal(stack: &Stack<'_>) -> Option<usize> {
   const MODAL_SURFACE: &[u8] = b"ModalSurface";
   if !stack.name(4).is_some_and(|name| name.ends_with(MODAL_SURFACE)) {
      return None;
   }
   (5..stack.len().min(MODAL_DEPTH)).find(|&index| stack.name(index) == Some(PROFILE_MODAL_ID))
}

/// Logs, once each and [`MODAL_IDS_MOST`] in all, the IDs laid out on the full
/// profile (under `profile-modal`), with their path below it: on 2.0.102170
/// neither its badge row nor its display name was found by the popout's IDs,
/// so the next run's log names the ones to place the decorations by. One name
/// compare per `Div` outside a modal, a hash per `Div` in one, nothing once
/// done.
fn modal_ids(stack: &Stack<'_>) {
   let _ = MODAL_IDS.try_with(|ids| {
      let Ok(mut ids) = ids.try_borrow_mut() else {
         return;
      };
      let Some((seen, logged)) = ids.as_mut() else {
         return;
      };
      let Some(at) = under_profile_modal(stack) else {
         return;
      };
      let Some(top) = stack.len().checked_sub(1).filter(|&top| top > at) else {
         return;
      };
      let Some(name) = stack.name(top) else {
         return;
      };
      let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
      for &byte in name {
         hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3);
      }
      if !seen.insert(hash) {
         return;
      }
      *logged += 1;
      let path = (at + 1..stack.len())
         .map(|index| stack.name(index).map_or_else(|| "_".into(), String::from_utf8_lossy))
         .collect::<Vec<_>>()
         .join(" > ");
      log::info!(
         target: BADGES_LOG,
         "profile badge decorations: full profile ID {:?}: profile-modal > {path}",
         String::from_utf8_lossy(name),
      );
      if *logged >= MODAL_IDS_MOST {
         *ids = None;
      }
   });
}

/// Counts the ID path of `div`, if it has an ID, for the debug shell, and
/// whether it is the path painted over.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn inspect(window: usize, div: *mut u8) -> bool {
   let Some(found) = FOUND.get() else {
      return false;
   };
   if div.is_null() {
      return false;
   }
   // SAFETY: as `style` reads them, from the `Div` being laid out.
   let has_id = unsafe {
      let interactivity = div.add(found.gpui.div.interactivity).cast::<*mut u8>().read_unaligned();
      !interactivity.is_null() && *interactivity.add(found.layout.element_id) != NO_ID
   };
   if !has_id {
      return false;
   }
   // SAFETY: the caller's live window, whose ID stack ends in the `Div`'s.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return false;
   };
   if stack.len().checked_sub(1).and_then(|last| stack.name(last)).is_none() {
      return false;
   }
   let mut path = [&[][..]; DEEPEST];
   let mut len = 0;
   for name in stack.names(0) {
      let Some(slot) = path.get_mut(len) else {
         return false;
      };
      *slot = name;
      len += 1;
   }
   seen(&path[..len], stack.instance())
}

/// What the debug shell paints over a container it shows.
const PAINT_OVER: [Prop; 6] = {
   let red = phoenix_themes::Color { r: 0xff, g: 0x40, b: 0x40, a: 0xff };
   let width = Len::Dpx(2.0);
   [
      Prop::Background(phoenix_themes::Color { a: 0x40, ..red }),
      Prop::BorderColor(red),
      Prop::Edge(Edges::BorderWidth, 0, width),
      Prop::Edge(Edges::BorderWidth, 1, width),
      Prop::Edge(Edges::BorderWidth, 2, width),
      Prop::Edge(Edges::BorderWidth, 3, width),
   ]
};

/// Paints the debug shell's highlight into `div`'s base style.
///
/// # Safety
/// `div` is the live `Div` being laid out.
unsafe fn paint_over(found: &Found, div: *mut u8) {
   // SAFETY: as `style` reads it, the base style box of the `Div`.
   let boxed = unsafe {
      let interactivity = div.add(found.gpui.div.interactivity).cast::<*mut u8>().read_unaligned();
      if interactivity.is_null() {
         return;
      }
      Boxed::open(interactivity.add(found.styles.style).cast::<*mut u8>().read_unaligned(), found)
   };
   if let Some(boxed) = boxed {
      write(&boxed.style, boxed.under, PAINT_OVER.iter());
   }
}

/// Child `index`'s place among the `count` of a container, `added` a
/// `::before` first and an `::after` last: none for those, which CSS does not
/// count.
fn place(index: usize, count: usize, [before, after]: [bool; 2]) -> Option<(u32, u32)> {
   let ours = (before && index == 0) || (after && index + 1 == count);
   let total = count.saturating_sub(usize::from(before) + usize::from(after));
   let number = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
   (!ours).then(|| (number(index + 1 - usize::from(before)), number(total)))
}

/// Writes the rules that match the `Div` whose frame is `depth`, and adds its
/// `::before` and `::after`.
///
/// # Safety
/// `window` is the live window and `div` the `Div` it is laying out, which
/// has read neither its style nor its children.
unsafe fn style(found: &Found, window: usize, div: *mut u8, depth: usize) {
   // SAFETY: a laid-out `Div` boxes its `Interactivity`, which boxes its
   // base style and holds its `Option<ElementId>`.
   let (interactivity, base, has_id) = unsafe {
      let interactivity = div.add(found.gpui.div.interactivity).cast::<*mut u8>().read_unaligned();
      if interactivity.is_null() {
         return;
      }
      let base = interactivity.add(found.styles.style).cast::<*mut u8>().read_unaligned();
      (interactivity, base, *interactivity.add(found.layout.element_id) != NO_ID)
   };
   // SAFETY: the caller's live window.
   let Some(stack) = (unsafe { found.stack(window) }) else {
      return;
   };
   // SAFETY: the `Div`'s base style, as `interactivity` has it.
   let base = LazyCell::new(|| unsafe { Boxed::open(base, found) });
   let mut hover = None;
   let styled = container(stack, depth, has_id, |rule| {
      let boxed = match rule.block {
         Block::Set => base.as_ref(),
         Block::Hover if has_id => {
            if hover.is_none() {
               // SAFETY: the live `Interactivity`, whose hover box is decoded.
               hover = unsafe { hover_box(found, interactivity, &rule.props) };
            }
            hover.as_ref()
         },
         Block::Hover => None,
      };
      if let Some(boxed) = boxed {
         write(&boxed.style, boxed.under, rule.props.iter());
      }
   });
   let Some((sheet, since)) = styled else {
      return;
   };
   let [before, after] =
      [Target::Before, Target::After].map(|ending| added(&sheet, stack, since, ending));
   let added = [before.is_some(), after.is_some()];
   if added == [false; 2] {
      return;
   }
   let (before, after) = (before.into_iter().collect(), after.into_iter().collect());
   // SAFETY: the caller's `Div`, whose children are not read yet.
   unsafe { crate::views::fill(div, before, after, false) };
   let _ = FRAMES.try_with(|frames| {
      if let Ok(mut frames) = frames.try_borrow_mut()
         && let Some(frame) = frames.get_mut(depth)
      {
         frame.added = added;
      }
   });
}

/// Runs `apply` for each rule that matches the `Div` whose frame is `depth`,
/// once the frame has what the `Div` adds to the path: the elements inside it
/// need that of a sheet without container rules too. The rules in effect and
/// the length of the stack above the `Div`'s own entries, unless none lays out.
fn container(
   stack: Stack<'_>,
   depth: usize,
   has_id: bool,
   apply: impl FnMut(&Rule),
) -> Option<(Rc<InEffect>, usize)> {
   let sheet = sheet(lays_out)?;
   let len = stack.len();
   let own = has_id.then(|| len.checked_sub(1).and_then(|last| stack.name(last))).flatten();
   let (names, since) = FRAMES
      .try_with(|frames| {
         let mut frames = frames.try_borrow_mut().ok()?;
         let parent = depth
            .checked_sub(1)
            .and_then(|parent| frames.get(parent))
            .copied();
         let mut names = parent.map_or_default(|parent| parent.names);
         let since = parent.map_or(0, |parent| parent.id_len.min(len));
         for name in stack.names(since) {
            names.insert_name(name);
         }
         let frame = frames.get_mut(depth)?;
         frame.id_len = len;
         frame.named = own.is_some();
         frame.names = names;
         Some((names, since))
      })
      .ok()
      .flatten()?;
   apply_matching(&sheet, own.unwrap_or_default(), names, stack, depth, apply);
   Some((sheet, since))
}

/// Runs `apply` for the container rules of `sheet` that can style a `Div`
/// named `own`, whose frame is `depth`, and match its path.
fn apply_matching(
   sheet: &Sheet,
   own: &[u8],
   names: NameSet,
   stack: Stack<'_>,
   depth: usize,
   apply: impl FnMut(&Rule),
) {
   let mut rules = sheet
      .index
      .candidates(own)
      .map(|number| &sheet.rules[number as usize])
      .filter(|rule| names.contains(&rule.required))
      .peekable();
   if rules.peek().is_none() {
      return;
   }
   let mut levels = [Level::EMPTY; DEEPEST];
   let read = FRAMES
      .try_with(|frames| path::read(&frames.try_borrow().ok()?[..=depth], stack, &mut levels));
   if let Ok(Some(count)) = read {
      rules
         .filter(|rule| rule.selector.matches(&levels[..count]))
         .for_each(apply);
   }
}

/// The `::before` or `::after` (`ending`) of the `Div` laid out first under
/// the names pushed since the `since` of its parent, the last of them its
/// own, if a rule that sets `content` matches it: a `Div` styled by each rule
/// that does, holding the last content. Painted things are found by names
/// alone, and so is this.
fn added(sheet: &Sheet, stack: Stack<'_>, since: usize, ending: Target) -> Option<RawAnyElement> {
   let len = stack.len();
   if len <= since || stack.name(len - 1).is_none() || !sheet.index.any_ending_in(ending) {
      return None;
   }
   let names = || stack.names(0).take(DEEPEST - 1);
   let mut present = NameSet::default();
   names().for_each(|name| present.insert_name(name));
   let mut rules = sheet
      .index
      .ending_in(ending)
      .map(|number| &sheet.rules[number as usize])
      .filter(|rule| present.contains(&rule.required))
      .peekable();
   rules.peek()?;
   let level = |name, target| {
      Level {
         name,
         target,
         container: false,
         ..Level::EMPTY
      }
   };
   let path = names()
      .map(|name| level(name, Target::Div))
      .chain([level(&[][..], Target::Box)])
      .collect::<Vec<_>>();
   let props = rules
      .filter(|rule| rule.selector.matches(&path))
      .flat_map(|rule| rule.props.iter())
      .collect::<Vec<_>>();
   let content = props.iter().rev().find_map(|prop| {
      match prop {
         Prop::Content(text) => Some(text),
         _ => None,
      }
   })?;
   let mut div = gpui::raw_div()?;
   gpui::style_div(&mut div, |style| write(style, None, props.iter().copied()));
   if !content.is_empty() {
      let mut text = gpui::str_to_any(content)?;
      gpui::push_any(&mut div, &mut text);
   }
   gpui::div_any(div)
}

/// A boxed `StyleRefinement`, and the solid color a tint takes, from before
/// any rule wrote to it.
struct Boxed {
   style: Style,
   under: Option<[f32; 4]>,
}

impl Boxed {
   /// The refinement at `ptr`, if that looks like one's box.
   ///
   /// # Safety
   /// `ptr` was read where Discord's element keeps such a box.
   unsafe fn open(ptr: *mut u8, found: &Found) -> Option<Self> {
      // SAFETY: a heap block of a refinement's size, as far as can be told.
      is_style_box(ptr, found).then(|| Self::new(unsafe { Style::at(ptr, &found.gpui.style) }))
   }

   fn new(style: Style) -> Self {
      Self {
         under: style.solid(),
         style,
      }
   }
}

/// The `Div`'s hover box, one added where Discord gave it none and `props` set
/// more than a tint. GPUI frees it with the element.
///
/// # Safety
/// `interactivity` is a live `Div`'s `Interactivity`.
#[expect(clippy::cast_ptr_alignment, reason = "the slot uses unaligned reads and writes")]
unsafe fn hover_box(found: &Found, interactivity: *mut u8, props: &[Prop]) -> Option<Boxed> {
   let at = &found.gpui.style;
   // SAFETY: the caller's live `Interactivity`, the slot decoded inside it.
   unsafe {
      let slot = interactivity.add(found.styles.hover).cast::<*mut u8>();
      let boxed = slot.read_unaligned();
      if !boxed.is_null() {
         return Boxed::open(boxed, found);
      }
      if props.iter().all(|prop| matches!(prop, Prop::BackgroundTint(_))) {
         return None;
      }
      let unset = gpui::unset_refinement()?;
      // No locator reads a refinement's alignment; its widest fields are
      // words, so 8 on every build seen.
      let fresh = gpui::host_alloc(at.bytes, 8)?;
      std::ptr::copy_nonoverlapping(unset.as_ptr(), fresh, unset.len().min(at.bytes));
      slot.write_unaligned(fresh);
      Some(Boxed::new(Style::at(fresh, at)))
   }
}

/// Where a style keeps what a rule sets of a box: its edges, gap, sizes,
/// position and display, a refinement's or a full `Style`'s, which has no
/// border or corners a rule sets.
struct Boxes {
   padding:  [usize; 4],
   margin:   [usize; 4],
   inset:    [usize; 4],
   border:   Option<[usize; 4]>,
   radius:   Option<[usize; 4]>,
   gap:      [usize; 2],
   /// Size, minimum and maximum.
   sizes:    [[usize; 2]; 3],
   position: usize,
   display:  usize,
}

impl From<&StyleOffsets> for Boxes {
   fn from(at: &StyleOffsets) -> Self {
      Self {
         padding:  at.padding,
         margin:   at.margin,
         inset:    at.inset,
         border:   Some(at.border_widths),
         radius:   Some(at.corner_radii),
         gap:      at.gap,
         sizes:    [at.size, at.min_size, at.max_size],
         position: at.position,
         display:  at.display,
      }
   }
}

impl From<&NodeStyle> for Boxes {
   fn from(at: &NodeStyle) -> Self {
      Self {
         padding:  at.padding,
         margin:   at.margin,
         inset:    at.inset,
         border:   None,
         radius:   None,
         gap:      at.gap,
         sizes:    [at.size, at.min_size, at.max_size],
         position: at.position,
         display:  at.display,
      }
   }
}

/// Writes `prop` through `word` and `byte` if it is an edge, a gap, a size, a
/// position or `display: none`: whether it is one.
fn write_box(
   at: &Boxes,
   prop: &Prop,
   mut word: impl FnMut(usize, u64),
   byte: impl FnOnce(usize, u8),
) -> bool {
   match prop {
      Prop::Edge(edges, side, len) => {
         let (fields, encoded) = match edges {
            Edges::Padding => (Some(at.padding), definite_word(*len)),
            Edges::Margin => (Some(at.margin), Some(length_word(*len))),
            Edges::Inset => (Some(at.inset), Some(length_word(*len))),
            Edges::BorderWidth => (at.border, absolute_word(*len)),
            Edges::Radius => (at.radius, absolute_word(*len)),
         };
         if let (Some(fields), Some(encoded)) = (fields, encoded)
            && let Some(&field) = fields.get(usize::from(*side))
         {
            word(field, encoded);
         }
      },
      Prop::Gap(len) => {
         if let Some(encoded) = definite_word(*len) {
            at.gap.iter().for_each(|&field| word(field, encoded));
         }
      },
      Prop::AxisGap(axis, len) => {
         if let Some(encoded) = definite_word(*len) {
            word(at.gap[usize::from(*axis == Axis::Height)], encoded);
         }
      },
      Prop::Size(sizes, axis, len) => {
         let fields = match sizes {
            Sizes::Size => at.sizes[0],
            Sizes::Min => at.sizes[1],
            Sizes::Max => at.sizes[2],
         };
         word(
            fields[usize::from(*axis == Axis::Height)],
            length_word(*len),
         );
      },
      Prop::Position(placement) => byte(at.position, u8::from(*placement == Placement::Absolute)),
      Prop::Hidden => byte(at.display, gpui::DISPLAY_NONE),
      _ => return false,
   }
   true
}

/// Writes `props` into a `StyleRefinement`, a tint over `under`.
fn write<'a>(style: &Style, under: Option<[f32; 4]>, props: impl IntoIterator<Item = &'a Prop>) {
   let at = style.at;
   let boxes = Boxes::from(at);
   for prop in props {
      if write_box(
         &boxes,
         prop,
         |field, word| style.length(field, word),
         |field, byte| {
            style.set(field, byte);
         },
      ) {
         continue;
      }
      match prop {
         Prop::Background(color) => style.solid_background(color_to_hsla(*color, None)),
         Prop::BackgroundTint(color) => {
            if let Some(under) = under {
               style.solid_background(tint(under, *color));
            }
         },
         Prop::TextColor(color) => style.hsla(at.text_color, color_to_hsla(*color, None)),
         Prop::BorderColor(color) => style.hsla(at.border_color, color_to_hsla(*color, None)),
         Prop::Opacity(opacity) => style.float(at.opacity, *opacity),
         Prop::Flex(flex, keyword) => {
            let field = match flex {
               Flex::Direction => at.flex_direction,
               Flex::AlignItems => at.align_items,
               Flex::AlignSelf => at.align_self,
               Flex::JustifyContent => at.justify_content,
               Flex::Wrap => at.flex_wrap,
            };
            style.set(field, *keyword);
         },
         Prop::FlexGrow(grow) => {
            if let Some(field) = at.flex_grow {
               style.float(field, *grow);
            }
         },
         Prop::FlexShrink(shrink) => style.float(at.flex_shrink, *shrink),
         Prop::Overflow(overflow) => {
            style.set(at.overflow_x, overflow_byte(*overflow));
            style.set(at.overflow_y, overflow_byte(*overflow));
         },
         Prop::AxisOverflow(axis, overflow) => {
            let field = match axis {
               Axis::Width => at.overflow_x,
               Axis::Height => at.overflow_y,
            };
            style.set(field, overflow_byte(*overflow));
         },
         // Only an added element's style, which is fresh, takes a font: a
         // family written over one Discord set would leak it.
         Prop::FontFamily(family) => {
            let family = SharedString::from_static(gpui::intern_str(family));
            style.shared_string(at.font_family, family);
         },
         Prop::FontSize(len) => {
            if let Some(word) = absolute_word(*len) {
               style.length(at.font_size, word);
            }
         },
         Prop::LineHeight(len) => {
            if let Some(word) = definite_word(*len) {
               style.length(at.line_height, word);
            }
         },
         Prop::FontWeight(weight) => {
            if let Some(field) = at.font_weight {
               style.float(field, *weight);
            }
         },
         _ => {},
      }
   }
}

/// GPUI's `Overflow`, as a byte.
const fn overflow_byte(overflow: Overflow) -> u8 {
   match overflow {
      Overflow::Visible => 0,
      Overflow::Clip => 1,
      Overflow::Hidden => 2,
   }
}

/// Writes the `node` declarations of `props` into a full `Style`, whose
/// lengths are encoded as a refinement's.
///
/// # Safety
/// `style` is a live full `Style` whose fields `at` holds.
unsafe fn write_node(style: *mut u8, at: &NodeStyle, props: &[Prop]) {
   let boxes = Boxes::from(at);
   for prop in props {
      write_box(
         &boxes,
         prop,
         // SAFETY: a field of the caller's `Style`, eight bytes.
         |field, word| unsafe { style.add(field).cast::<u64>().write_unaligned(word) },
         // SAFETY: as above, one byte.
         |field, byte| unsafe { style.add(field).write(byte) },
      );
   }
}

/// A length as GPUI's styles encode it: `px` in rems, which follow
/// Discord's zoom, and `dpx` in pixels, which do not.
fn length_word(len: Len) -> u64 {
   match len {
      Len::Px(px) => gpui::zoomed(px),
      Len::Dpx(px) => gpui::gpui_px(px),
      Len::Fraction(part) => gpui::fraction(part),
      Len::Auto => gpui::LENGTH_AUTO,
   }
}

/// A gap, padding or line height, which GPUI holds as a `DefiniteLength`:
/// never `auto`.
fn definite_word(len: Len) -> Option<u64> {
   (len != Len::Auto).then(|| length_word(len))
}

/// A border, corner or font size, which GPUI holds as an `AbsoluteLength`:
/// no share of the parent.
fn absolute_word(len: Len) -> Option<u64> {
   matches!(len, Len::Px(_) | Len::Dpx(_)).then(|| length_word(len))
}

/// Whether `ptr` looks like a boxed `StyleRefinement`: the system allocator
/// says it is a block of that size. That stops most writes through a box read
/// from a field a build moved, not all: a freed block passes, and so can a
/// stray pointer. Under a preloaded allocator no box does on Linux, so rules
/// that write a style do nothing there.
fn is_style_box(ptr: *const u8, found: &Found) -> bool {
   let boxed =
      !ptr.is_null() && ptr.addr().is_multiple_of(16) && is_block_of(ptr, found.gpui.style.bytes);
   if !boxed && !ptr.is_null() {
      static TOLD: Once = Once::new();
      TOLD.call_once(|| {
         log::warn!(
            "element rules: the system allocator knows no style box at {ptr:p}, so rules that \
             write to one like it do nothing (under a preloaded allocator, all of them)"
         );
      });
   }
   boxed
}

/// `malloc_size` answers with the size class the request was rounded up to.
#[cfg(target_os = "macos")]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
   // SAFETY: `malloc_size` answers 0 for a pointer no zone owns, and
   // `malloc_good_size` only rounds.
   unsafe { libc::malloc_size(ptr.cast()) == libc::malloc_good_size(bytes) }
}

/// Discord's Rust heap on Linux is glibc's, which keeps a block's size, three
/// flag bits low, in the word before it: the request plus that word, rounded
/// to 16, or up to one minimum block more when glibc kept a remainder too
/// small to split. `ptr` may be no box at all, so the word is read without
/// faulting.
#[cfg(target_os = "linux")]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
   use crate::os::DesktopOs;
   const FLAGS: usize = 0b111;
   const MMAPPED: usize = 0b010;
   const MIN: usize = 32;
   let word = size_of::<usize>();
   let header = crate::os::Os::read_memory(ptr.addr().wrapping_sub(word), word)
      .and_then(|bytes| Some(usize::from_ne_bytes(bytes.try_into().ok()?)));
   let fits = (bytes + word).next_multiple_of(16).max(MIN);
   header.is_some_and(|header| {
      header & MMAPPED == 0 && (fits..fits + MIN).contains(&(header & !FLAGS))
   })
}

/// Discord's Rust heap on Windows is the process heap, whose blocks from
/// std's allocator are the request's size, as `HeapSize` answers. `ptr` may be
/// no box at all, over which `HeapSize` ends the process as heap corruption,
/// so `HeapValidate`, which only answers, vouches for it first: about 15 ns
/// for a block among 200,000 on Windows 11.
#[cfg(windows)]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
   use std::ffi::c_void;
   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn GetProcessHeap() -> *mut c_void;
      fn HeapValidate(heap: *mut c_void, flags: u32, block: *const c_void) -> i32;
      fn HeapSize(heap: *mut c_void, flags: u32, block: *const c_void) -> usize;
   }
   // SAFETY: `HeapValidate` reads only the heap's own records, and `HeapSize`
   // runs on a block it vouched for.
   unsafe {
      let heap = GetProcessHeap();
      HeapValidate(heap, 0, ptr.cast()) != 0 && HeapSize(heap, 0, ptr.cast()) == bytes
   }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
const fn is_block_of(_: *const u8, _: usize) -> bool {
   false
}

#[cfg(test)]
mod tests {
   use std::{
      rc::Rc,
      sync::Arc,
   };

   use phoenix_sigs::locate::gpui_layout::StyleOffsets;
   use phoenix_themes::{
      Color,
      ThemeMode,
      ThemeSpec,
      elements::selector::NameSet,
   };

   use super::*;
   use crate::{
      elements::{
         IN_EFFECT,
         InEffect,
         paint::HOOKS,
         path::tests::{
            READS,
            stack,
         },
      },
   };

   /// A top-level `Div` of `names` (`None` for an unnamed ID), the first
   /// entry carrying view `view`'s ID.
   fn top_level(view: u8, names: &[Option<&'static str>], has_id: bool) -> TopLevel {
      let mut bytes = stack(&[&[None], names].concat());
      bytes[8] = view;
      let stack = Stack::new(&bytes);
      TopLevel {
         key: root_key(&stack),
         depth: stack.len(),
         path: path_hash(&stack),
         has_id,
      }
   }

   /// Lays out `filler`, not the root, as often as the root takes to be trusted.
   fn warm(roots: &mut Roots, window: usize, filler: TopLevel) {
      for _ in 0..Roots::WARM {
         assert_eq!(roots.accept(window, filler), Verdict::Other);
      }
   }

   #[test]
   fn a_windows_root_is_its_shallowest_top_level_div_under_its_root_view() {
      let row = top_level(1, &[Some("app"), None, Some("chat"), Some("chat-row-1")], true);
      let other_row = top_level(1, &[Some("app"), None, Some("chat"), Some("chat-row-2")], true);
      let root = top_level(1, &[Some("app")], true);
      let sidebar = top_level(1, &[Some("app"), None], false);
      // Deferred from an unnamed child of the root: the root's path, no own ID.
      let menu = top_level(1, &[Some("app")], false);
      let tooltip = top_level(2, &[], false);
      let mut roots = Roots::new();
      // A list row comes first, but is not trusted before the root shows.
      assert_eq!(roots.accept(10, row), Verdict::Shallower);
      for _ in 0..10 {
         assert_eq!(roots.accept(10, row), Verdict::Other);
      }
      assert_eq!(roots.accept(10, root), Verdict::Shallower);
      assert_eq!(roots.accept(10, root), Verdict::Other, "not trusted yet");
      warm(&mut roots, 10, other_row);
      assert_eq!(roots.accept(10, root), Verdict::Root);
      for not_root in [row, other_row, sidebar, menu, tooltip] {
         assert_eq!(roots.accept(10, not_root), Verdict::Other);
      }
      // A tooltip, though shallower, has another first ID.
      assert_eq!(roots.accept(10, root), Verdict::Root);
      // Another window learns its own.
      assert_eq!(roots.accept(20, tooltip), Verdict::Shallower);
      assert_eq!(roots.accept(20, root), Verdict::Other);
      assert_eq!(roots.accept(10, root), Verdict::Root);
      // A reused address: the old root stops coming, the new one is learned.
      for _ in 1..Roots::MISSES {
         assert_eq!(roots.accept(20, root), Verdict::Other);
      }
      assert_eq!(roots.accept(20, root), Verdict::Shallower);
      warm(&mut roots, 20, row);
      assert_eq!(roots.accept(20, root), Verdict::Root);
      // Past the bound the oldest window is forgotten and learned again.
      for window in 100..100 + Roots::WINDOWS {
         assert_eq!(roots.accept(window, root), Verdict::Shallower);
      }
      assert_eq!(roots.accept(10, root), Verdict::Shallower);
   }

   #[test]
   fn a_profile_is_known_by_its_innermost_root() {
      use crate::badge_row::Root;
      let root = |path: &[&str]| root_of(path.iter().map(|name| name.as_bytes()));
      // 2.0.102170's paths, as the log named them.
      assert_eq!(
         root(&["root", "workspace", "app-body", "dm-profile-aside", "profile-theme", "profile-open-name"]),
         Some(Root::Side)
      );
      assert_eq!(
         root(&["root", "workspace", "overlay-dialog", "popup-root", "profile-popout", "profile-body"]),
         Some(Root::Popout)
      );
      assert_eq!(
         root(&["root", "ModalSurface", "dialog-1046", "mana-modal-content", "profile-modal", "el", "el"]),
         Some(Root::Full)
      );
      assert_eq!(root(&["profile-modal", "el", "fp-connection-name-line-roblox:1"]), Some(Root::Full));
      assert_eq!(root(&["full-profile-header"]), Some(Root::Full));
      // A popout laid over the side profile in the same path is the popout.
      assert_eq!(root(&["dm-profile-aside", "profile-popout"]), Some(Root::Popout));
      assert_eq!(root(&["root", "workspace", "app-body", "chat"]), None);
      assert_eq!(root(&["user-profile-modal"]), None);
   }

   #[test]
   fn the_window_root_is_known_by_its_names() {
      let root = |names: &[Option<&'static str>], has_id| {
         let bytes = stack(names);
         is_window_root(&Stack::new(&bytes), has_id)
      };
      let path = [None, Some("page-language"), Some("root")];
      assert!(root(&path, true));
      assert!(!root(&path, false), "an unnamed child of the root");
      assert!(!root(&[None, Some("page-language"), Some("root"), None], true));
      assert!(!root(&[None, Some("page-language"), Some("root"), Some("workspace")], true));
      assert!(!root(&[None, Some("root")], true));
      // A parent's path is the prefix of its children's.
      let bytes = stack(&[None, Some("a"), Some("b"), Some("c")]);
      let prefix = stack(&[None, Some("a"), Some("b")]);
      assert_eq!(path_hash_to(&Stack::new(&bytes), 3), path_hash(&Stack::new(&prefix)));
      assert_ne!(path_hash_to(&Stack::new(&bytes), 2), path_hash(&Stack::new(&prefix)));
   }

   #[test]
   fn a_path_hash_tells_names_and_views_apart() {
      let hash = |view, names: &[Option<&'static str>]| top_level(view, names, false).path;
      assert_eq!(hash(1, &[Some("app")]), hash(1, &[Some("app")]));
      assert_ne!(hash(1, &[Some("app")]), hash(1, &[Some("ppa")]));
      assert_ne!(hash(1, &[Some("app")]), hash(3, &[Some("app")]));
      assert_ne!(hash(1, &[None]), hash(1, &[Some("app")]));
   }

   #[test]
   fn a_cleared_frame_is_logged_once_per_picture_whatever_its_views_numbers() {
      let names = [None, Some("page-language"), Some("root"), None, None];
      let key = |view: u8, has_id| {
         let mut bytes = stack(&names);
         // The unnamed entries carry a number that changes between layouts.
         bytes[8] = view;
         bytes[3 * crate::elements::path::tests::ENTRY + 8] = view.wrapping_add(7);
         names_hash(&Stack::new(&bytes), has_id)
      };
      assert_eq!(key(1, false), key(2, false));
      assert_ne!(key(1, false), key(1, true));
      let mut cleared = Cleared::new();
      assert!(cleared.first(1, key(1, false)));
      assert!(!cleared.first(1, key(2, false)), "the same frame, another view number");
      assert!(cleared.first(1, key(1, true)));
      // The picture shown again logs its frames anew.
      assert!(cleared.first(2, key(1, false)));
      for path in 0..Cleared::MOST as u64 {
         cleared.first(3, path);
      }
      assert!(!cleared.first(3, u64::MAX), "capped");
   }

   /// The paint hook's gradients logged left as painted stop at their own
   /// lower cap, and start again for the next picture.
   #[test]
   fn gradients_left_are_logged_under_their_own_cap() {
      let mut left = Cleared::new();
      assert!((0..8).all(|path| left.first_of(1, path, 8)));
      assert!(!left.first_of(1, 8, 8), "capped");
      assert!(!left.first_of(1, 0, 8), "logged");
      assert!(left.first_of(2, 8, 8), "a new picture");
   }

   /// A block is as large as the allocator rounds its size to.
   #[cfg(target_os = "macos")]
   #[test]
   fn a_style_box_is_known_by_the_size_it_was_asked_for() {
      for bytes in [0x280, 0x288, 0x3F0, 0x4D0] {
         // SAFETY: a plain allocation, released below.
         unsafe {
            let block = libc::malloc(bytes).cast::<u8>();
            assert!(is_block_of(block, bytes), "{bytes:#x}");
            assert!(!is_block_of(block, bytes / 2), "{bytes:#x}");
            assert!(!is_block_of(block.add(16), bytes), "{bytes:#x}");
            libc::free(block.cast());
         }
      }
   }

   /// A block glibc handed out of a refinement's size is one; a small number
   /// and a pointer whose word before it is on a page not mapped are not, and
   /// reading them does not fault.
   #[cfg(target_os = "linux")]
   #[test]
   fn only_a_heap_block_of_the_size_is_a_style_box() {
      const BYTES: usize = 0x280;
      // SAFETY: plain allocation and mapping calls; each is released below.
      unsafe {
         let block = libc::malloc(BYTES).cast::<u8>();
         assert!(is_block_of(block, BYTES));
         assert!(!is_block_of(block, BYTES / 2));
         libc::free(block.cast());
         assert!(!is_block_of(0x10 as *const u8, BYTES));
         let page = 4096;
         let pages = libc::mmap(
            std::ptr::null_mut(),
            2 * page,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
         );
         assert_ne!(pages, libc::MAP_FAILED);
         libc::munmap(pages, page);
         assert!(!is_block_of(pages.cast::<u8>().add(page), BYTES));
         libc::munmap(pages.cast::<u8>().add(page).cast(), page);
      }
   }

   /// A block of the process heap of a refinement's size is one; a smaller
   /// size, a pointer into it and one into no heap are not, and asking does
   /// not end the process.
   #[cfg(windows)]
   #[test]
   fn only_a_process_heap_block_of_the_size_is_a_style_box() {
      const BYTES: usize = 0x280;
      let layout = std::alloc::Layout::from_size_align(BYTES, 8).expect("a layout");
      // SAFETY: a plain allocation, released below.
      unsafe {
         let block = std::alloc::alloc(layout);
         assert!(is_block_of(block, BYTES));
         assert!(!is_block_of(block, BYTES / 2));
         assert!(!is_block_of(block.add(16), BYTES));
         std::alloc::dealloc(block, layout);
      }
      assert!(!is_block_of(0x10 as *const u8, BYTES));
   }

   /// A refinement of 256 bytes, the fields no test writes at its end.
   fn offsets() -> &'static StyleOffsets {
      const ELSEWHERE: usize = 0xF8;
      Box::leak(Box::new(StyleOffsets {
         bytes:           0x100,
         background:      0,
         font_family:     0x48,
         font_weight:     Some(0x60),
         font_size:       0x68,
         line_height:     0x70,
         align_items:     0x78,
         text_color:      ELSEWHERE,
         white_space:     ELSEWHERE,
         font_style:      None,
         underline:       None,
         strikethrough:   None,
         flex_shrink:     ELSEWHERE,
         flex_grow:       None,
         opacity:         ELSEWHERE,
         border_color:    ELSEWHERE,
         overflow_x:      ELSEWHERE,
         restrict_scroll: None,
         overflow_y:      ELSEWHERE,
         position:        ELSEWHERE,
         flex_wrap:       ELSEWHERE,
         display:         ELSEWHERE,
         flex_direction:  ELSEWHERE,
         align_self:      ELSEWHERE,
         justify_content: ELSEWHERE,
         mouse_cursor:    ELSEWHERE,
         border_widths:   [ELSEWHERE; 4],
         corner_radii:    [ELSEWHERE; 4],
         padding:         [ELSEWHERE; 4],
         margin:          [ELSEWHERE; 4],
         inset:           [ELSEWHERE; 4],
         gap:             [ELSEWHERE; 2],
         size:            [0x80, 0x88],
         min_size:        [ELSEWHERE; 2],
         max_size:        [ELSEWHERE; 2],
      }))
   }

   /// A tint recolors only a solid background Discord set, its alpha times
   /// the tint's, and the later of two tints wins; a flex keyword is written
   /// where the refinement keeps it.
   #[test]
   fn a_container_rule_tints_only_a_solid_background() {
      let at = offsets();
      let mut bytes = [0_u8; 0x100];
      bytes[4] = 2;
      // SAFETY: a buffer of `at.bytes` bytes.
      let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
      let red = Prop::BackgroundTint(Color::rgba(255, 0, 0, 128));
      let boxed = Boxed::new(style);
      write(&boxed.style, boxed.under, [&red]);
      let style = boxed.style;
      assert_eq!(style.solid(), None, "unset stays unset");
      style.solid_background([0.5, 0.5, 0.5, 0.5]);
      let boxed = Boxed::new(style);
      let center = Prop::Flex(Flex::AlignItems, 4);
      write(&boxed.style, boxed.under, &[red, center]);
      let blue = Color::rgba(0, 0, 255, 64);
      write(&boxed.style, boxed.under, &[Prop::BackgroundTint(blue)]);
      let [hue, saturation, lightness, alpha] = color_to_hsla(blue, None);
      assert_eq!(boxed.style.solid(), Some([hue, saturation, lightness, 0.5 * alpha]));
      assert_eq!(bytes[0x78], 4);
   }

   /// A one-byte field reads as it is, and none past the refinement's end.
   #[test]
   fn a_style_byte_reads_inside_the_refinement_only() {
      let at = offsets();
      let mut bytes = [0_u8; 0x100];
      bytes[0x78] = 4;
      bytes[0xFF] = 7;
      // SAFETY: a buffer of `at.bytes` bytes.
      let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
      assert_eq!(style.byte_at(0x78), Some(4));
      assert_eq!(style.byte_at(at.bytes - 1), Some(7));
      assert_eq!(style.byte_at(at.bytes), None);
   }

   /// `h_flex` (flex, a row, no wrap, set or not) lays out one row; a
   /// wrapping list, a column, a block, grid, hidden or unset display, an
   /// unread byte and one no build writes do not.
   #[test]
   fn only_an_unwrapped_flex_row_is_one_row() {
      let flex = |direction, wrap| lays_out_one_row(Some(1), direction, wrap);
      assert!(flex(Some(0), Some(0)), "h_flex");
      assert!(flex(Some(4), Some(3)), "flex alone");
      assert!(flex(Some(2), Some(0)), "row-reverse");
      assert!(!flex(Some(0), Some(1)), "flex_wrap");
      assert!(!flex(Some(0), Some(2)), "wrap-reverse");
      assert!(!flex(Some(1), Some(0)), "column");
      assert!(!flex(Some(3), Some(0)), "column-reverse");
      for display in [0, 2, 3, 4, 0x7F] {
         assert!(!lays_out_one_row(Some(display), Some(0), Some(0)), "display {display}");
      }
      assert!(!flex(Some(5), Some(0)), "odd direction");
      assert!(!flex(Some(0), Some(4)), "odd wrap");
      assert!(!lays_out_one_row(None, Some(0), Some(0)), "unread display");
      assert!(!flex(None, Some(0)), "unread direction");
      assert!(!flex(Some(0), None), "unread wrap");
   }

   /// Around a role's row, the sections go in the innermost container that is
   /// no row and lays out at or inside the host entry's parent, else nowhere.
   #[test]
   fn a_role_rows_sections_go_in_the_innermost_container_around_it() {
      // The host's entry at 5: `profile-body` (5), the list (7), the row (8).
      assert_eq!(container_for(&[(2, false), (5, false), (7, false), (8, true)], 5), Some(2));
      assert_eq!(container_for(&[(2, false), (5, false), (7, true), (8, true)], 5), Some(1));
      assert_eq!(container_for(&[(2, false), (6, false), (6, true)], 5), Some(1));
      assert_eq!(container_for(&[(2, false), (4, false), (7, true)], 5), None, "above the parent");
      assert_eq!(container_for(&[(5, true), (7, true)], 5), None, "all rows");
      assert_eq!(container_for(&[], 5), None);
   }

   /// With nothing in effect, a hook calls its original once with every
   /// register the caller filled, answers what it answered, and keeps no
   /// frame, even inside one.
   #[test]
   fn a_hook_with_no_rules_passes_every_register_on() {
      thread_local! {
         static CALLS: Cell<Vec<Call>> = const { Cell::new(Vec::new()) };
      }
      unsafe fn note(call: Call) -> usize {
         let mut calls = CALLS.take();
         calls.push(call);
         CALLS.set(calls);
         7
      }
      let original = hook!("original", note).detour as *mut std::ffi::c_void;
      let passed = Call {
         x: std::array::from_fn(|at| at + 1),
         d: std::array::from_fn(|at| f64::from(9 + u8::try_from(at).unwrap_or(0))),
      };
      FRAMES.set(vec![Frame::default()]);
      for hook in [&DIV, &NODE, &SVG].into_iter().chain(&HOOKS) {
         hook.original.store(original, std::sync::atomic::Ordering::Release);
         // SAFETY: the test's own original, which reads nothing.
         let answer = unsafe { passed.invoke(hook.detour) };
         assert_eq!((answer, CALLS.take()), (7, vec![passed]), "{}", hook.what);
         assert_eq!(FRAMES.with_borrow(Vec::len), 1, "{}", hook.what);
      }
      FRAMES.take();
   }

   /// An unnamed `Div` is a level of a leaf's path in a sheet without
   /// container rules too.
   #[test]
   fn a_node_is_below_every_div_though_no_rule_styles_one() {
      let css = "#list > node { gap: 1px; }\n#list > div > node { gap: 2px; }";
      let elements = Arc::new(ThemeSpec::parse_css(css).elements());
      IN_EFFECT.set(Some(Rc::new(InEffect {
         elements,
         mode: ThemeMode::Dark,
         generation: 1,
      })));
      let bytes = stack(&[Some("list")]);
      let stack = Stack::new(&bytes);
      let frame = Frame::default();
      FRAMES.set(vec![frame; 2]);
      container(stack, 0, true, |_| {});
      container(stack, 1, false, |_| {});
      let sheet = IN_EFFECT.take().expect("sheet");
      let mut applied = Vec::new();
      leaf(&sheet, stack, Target::Node, None, |rule| applied.extend(rule.props.iter().cloned()));
      FRAMES.take();
      assert_eq!(applied, [Prop::Gap(Len::Px(2.0))]);
   }

   /// A leaf's path is read only once a rule's names are all on it.
   #[test]
   fn a_leafs_path_waits_for_a_rule_whose_names_match() {
      let css = "#list > node { gap: 1px; }";
      let sheet = ThemeSpec::parse_css(css).elements().dark;
      let applied = |name| {
         let bytes = stack(&[Some(name)]);
         let stack = Stack::new(&bytes);
         let mut names = NameSet::default();
         stack.names(0).for_each(|name| names.insert_name(name));
         let frame = Frame {
            id_len: 1,
            named: true,
            names,
            ..Frame::default()
         };
         FRAMES.set(vec![frame]);
         READS.set(0);
         let mut applied = 0;
         leaf(&sheet, stack, Target::Node, None, |_| applied += 1);
         FRAMES.take();
         (READS.get(), applied)
      };
      assert_eq!(applied("other"), (0, 0));
      assert_eq!(applied("list"), (1, 1));
   }

   /// A `node` rule writes only what a full `Style` holds: no `auto` gap or
   /// padding, which GPUI holds as definite lengths, and nothing a node has
   /// no field for.
   #[test]
   fn a_node_rule_writes_only_what_a_style_holds() {
      let at = NodeStyle {
         display:  0,
         position: 1,
         padding:  [8, 16, 24, 32],
         margin:   [40, 48, 56, 64],
         inset:    [72, 80, 88, 96],
         gap:      [104, 112],
         size:     [120, 128],
         min_size: [136, 144],
         max_size: [152, 160],
      };
      let mut style = [0xAA_u8; 168];
      let unwritten = [
         Prop::Gap(Len::Auto),
         Prop::Edge(Edges::Padding, 0, Len::Auto),
         Prop::Opacity(0.5),
         Prop::Edge(Edges::Radius, 0, Len::Px(4.0)),
      ];
      // SAFETY: a buffer as long as the fields `at` holds.
      unsafe {
         write_node(style.as_mut_ptr(), &at, &unwritten);
         assert_eq!(style, [0xAA; 168]);
         write_node(style.as_mut_ptr(), &at, &[Prop::Gap(Len::Px(4.0))]);
      }
      assert_eq!(
         style[104..112],
         gpui::zoomed(4.0).to_ne_bytes(),
         "px in rems"
      );
   }

   /// An added `::before` and `::after` take no place, and the children
   /// Discord gave count as they would without them.
   #[test]
   fn an_added_child_takes_no_place() {
      let places = |added| {
         (0..4)
            .map(|index| place(index, 4, added))
            .collect::<Vec<_>>()
      };
      assert_eq!(places([false; 2]), [
         Some((1, 4)),
         Some((2, 4)),
         Some((3, 4)),
         Some((4, 4))
      ]);
      assert_eq!(places([true, false]), [
         None,
         Some((1, 3)),
         Some((2, 3)),
         Some((3, 3))
      ]);
      assert_eq!(places([true, true]), [
         None,
         Some((1, 2)),
         Some((2, 2)),
         None
      ]);
   }
}
