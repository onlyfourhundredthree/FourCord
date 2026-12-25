//! Role colors on chat user mentions, for `phoenix.ui.addTextRecolor` on
//! `user-mention:<id>`.
//!
//! A mention's `user-mention:<id>` ID is a lazy closure GPUI never pushes
//! while the mention's text paints, so the glyph paint hook cannot see it. Each
//! of the builders that give a markdown span that closure is hooked instead:
//! once it returns, the span's text color (an `Option<Hsla>` the locator read
//! from the span constructor) is set to the color a recolor has for the user,
//! keeping the span's alpha. Discord's memory outside the span just built is
//! not written, and nothing happens while no recolor has a color.

use std::{
   panic::{
      AssertUnwindSafe,
      catch_unwind,
   },
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::mention_color::MentionColor;

use crate::health::Outcome;

/// `fn(out: &mut Span, span: Span, user: u64) -> out`, the span moved in by
/// pointer as Win64 passes it.
type BuildFn = unsafe extern "C" fn(*mut u8, *mut u8, u64) -> *mut u8;

/// The most builders hooked: 102170 has 12, one per copy of the markdown
/// renderer.
const MOST: usize = 24;

static ORIGINALS: [OnceLock<BuildFn>; MOST] = [const { OnceLock::new() }; MOST];
static FOUND: OnceLock<MentionColor> = OnceLock::new();
/// The log told that a builder ran while recoloring, and whether it colored.
static TOLD_RAN: AtomicBool = AtomicBool::new(false);
static TOLD_COLORED: AtomicBool = AtomicBool::new(false);

/// Hooks every mention builder from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Outcome {
   let found = match crate::located::MENTION_COLOR.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("mention color: {err}, mentions keep Discord's color");
         return Outcome::Failed(err);
      },
   };
   if found.builders.len() > MOST {
      let err = format!("{} mention builders, more than {MOST}", found.builders.len());
      log::warn!("mention color: {err}, mentions keep Discord's color");
      return Outcome::Failed(err);
   }
   let found = FOUND.get_or_init(|| found);
   let mut tally = crate::health::Tally::default();
   for (at, (&builder, detour)) in found.builders.iter().zip(DETOURS).enumerate() {
      // SAFETY: runs before Discord's threads, and each detour has the
      // builder's ABI, its return slot first, as the locator read it on Win64.
      let original = unsafe {
         crate::hook::<BuildFn>(image, builder, detour as *const () as usize, "mention color")
      };
      if let Some(original) = tally.note("mention builder", original) {
         let _ = ORIGINALS[at].set(original);
      }
   }
   log::info!(
      "mention color: hooked {} builders, color at span +{:#x}",
      ORIGINALS.iter().filter(|original| original.get().is_some()).count(),
      found.color
   );
   tally.outcome()
}

/// One detour per hooked builder, each calling its own trampoline.
extern "C" fn built<const AT: usize>(out: *mut u8, span: *mut u8, user: u64) -> *mut u8 {
   // The jump is written just before the trampoline is set, all before
   // Discord runs.
   let original = *ORIGINALS[AT].wait();
   // SAFETY: the trampoline runs the builder with Discord's own arguments.
   let returned = unsafe { original(out, span, user) };
   // The span is built into `out`, the return slot the caller handed in
   // (sret); what comes back is only that address again, so the write goes
   // through the slot itself.
   if crate::elements::recolor::wanted() && !out.is_null() {
      // A panic here must not unwind into Discord; the span keeps its color.
      let _ = catch_unwind(AssertUnwindSafe(|| recolor(out, user)));
   }
   returned
}

/// Sets the text color of the mention span `span` of `user`, when a recolor
/// has one.
fn recolor(span: *mut u8, user: u64) {
   let Some(found) = FOUND.get() else {
      return;
   };
   if !TOLD_RAN.swap(true, Ordering::Relaxed) {
      log::info!("mention color: a mention builder ran while recoloring");
   }
   let Some([hue, saturation, lightness]) =
      crate::elements::recolor::color_of(format!("user-mention:{user}").as_bytes())
   else {
      return;
   };
   // SAFETY: `span` is the return slot the builder just wrote, `span_size` bytes
   // with its `Option<Hsla>` text color at `color`, whose tag and floats are
   // plain data the locator checked fit inside it.
   unsafe {
      let field = span.add(found.color);
      let alpha = if field.cast::<u32>().read_unaligned() == 1 {
         field.add(4 + 12).cast::<f32>().read_unaligned()
      } else {
         1.0
      };
      field.cast::<u32>().write_unaligned(1);
      field.add(4).cast::<[f32; 4]>().write_unaligned([hue, saturation, lightness, alpha]);
   }
   if !TOLD_COLORED.swap(true, Ordering::Relaxed) {
      log::info!("mention color: colored a mention of {user}");
   }
}

macro_rules! detours {
   ($($at:literal)*) => {
      [$(built::<$at> as BuildFn),*]
   };
}

static DETOURS: [BuildFn; MOST] =
   detours!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23);
