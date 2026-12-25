//! Role colors on the names of the users under a voice channel, for
//! `phoenix.ui.addTextRecolor` on `voice-user:<id>`.
//!
//! Every voice user's name comes from one renderer that takes the user's id,
//! and a flag and an `0xRRGGBBAA` color that, when the flag is set, it gives
//! the box holding the name as its text color. That renderer is hooked: while
//! a recolor has a color for the user, it runs with the flag set and that
//! color, keeping the alpha of a color Discord passed. Only the arguments it is
//! called with change, Discord's memory is not written, and nothing changes
//! while no recolor has a color.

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
use phoenix_sigs::locate::voice_color::{
   ARGS,
   VoiceColor,
};

use crate::health::Outcome;

/// One 8-byte argument slot, as Win64 passes each of the renderer's.
type Word = u64;

/// `fn(out, user, ..) -> out` with [`ARGS`] arguments; the ones it does not
/// read are passed through unread.
type RenderFn =
   unsafe extern "C" fn(*mut u8, Word, Word, Word, Word, Word, Word, Word, Word, Word) -> *mut u8;

/// The arguments after `out`, the user first.
type Rest = [Word; ARGS - 1];

static ORIGINAL: OnceLock<RenderFn> = OnceLock::new();
static FOUND: OnceLock<VoiceColor> = OnceLock::new();
/// The log told that the renderer ran while recoloring, and that it colored.
static TOLD_RAN: AtomicBool = AtomicBool::new(false);
static TOLD_COLORED: AtomicBool = AtomicBool::new(false);

/// Hooks the voice user name renderer from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Outcome {
   let found = match crate::located::VOICE_COLOR.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("voice color: {err}, voice users keep Discord's color");
         return Outcome::Failed(err);
      },
   };
   // The flag and the color are arguments after `out` and the user, within
   // what the detour forwards; the locator checked the renderer reads none
   // past it.
   let inside = |arg: usize| (3..=ARGS).contains(&arg);
   if !inside(found.flag) || !inside(found.color) || found.flag == found.color {
      let err = format!("flag argument {} and color argument {}", found.flag, found.color);
      log::warn!("voice color: {err}, voice users keep Discord's color");
      return Outcome::Failed(err);
   }
   let found = FOUND.get_or_init(|| found);
   let mut tally = crate::health::Tally::default();
   // SAFETY: runs before Discord's threads, and the detour has the renderer's
   // Win64 ABI: `out` and the user in `rcx`/`rdx`, every argument one 8-byte
   // slot, the locator having checked it reads at most `ARGS` of them.
   let original = unsafe {
      crate::hook::<RenderFn>(image, found.render, rendered as *const () as usize, "voice color")
   };
   if let Some(original) = tally.note("voice name renderer", original) {
      let _ = ORIGINAL.set(original);
   }
   log::info!(
      "voice color: hooked {} builders, flag arg {}, color arg {}",
      usize::from(ORIGINAL.get().is_some()),
      found.flag,
      found.color
   );
   tally.outcome()
}

/// The detour: Discord's arguments, the flag and the color set for a user a
/// recolor has a color for.
extern "C" fn rendered(
   out: *mut u8,
   user: Word,
   a3: Word,
   a4: Word,
   a5: Word,
   a6: Word,
   a7: Word,
   a8: Word,
   a9: Word,
   a10: Word,
) -> *mut u8 {
   // The jump is written just before the trampoline is set, all before
   // Discord runs.
   let original = *ORIGINAL.wait();
   let mut rest: Rest = [user, a3, a4, a5, a6, a7, a8, a9, a10];
   if crate::elements::recolor::wanted() {
      // A panic here must not unwind into Discord; the name keeps its color.
      let _ = catch_unwind(AssertUnwindSafe(|| recolor(&mut rest)));
   }
   let [user, a3, a4, a5, a6, a7, a8, a9, a10] = rest;
   // SAFETY: the trampoline runs the renderer with Discord's own arguments,
   // at most the flag and the color changed, to values it takes.
   unsafe { original(out, user, a3, a4, a5, a6, a7, a8, a9, a10) }
}

/// Sets the flag and the color in `rest` when a recolor has a color for the
/// user, `rest[0]`.
fn recolor(rest: &mut Rest) {
   let Some(found) = FOUND.get() else {
      return;
   };
   if !TOLD_RAN.swap(true, Ordering::Relaxed) {
      log::info!("voice color: the voice name renderer ran while recoloring");
   }
   let user = rest[0];
   let Some(hsl) = crate::elements::recolor::color_of(format!("voice-user:{user}").as_bytes())
   else {
      return;
   };
   // Arguments count from 1 for `out`, `rest` from the user, the second.
   let (flag, color) = (found.flag - 2, found.color - 2);
   // The flag is a `bool`: its slot's low byte, the rest unread.
   let given = rest[flag] & 0xFF != 0;
   // `0xRRGGBBAA` in the slot's low 4 bytes: the alpha is its lowest.
   let alpha = if given { rest[color].to_le_bytes()[0] } else { u8::MAX };
   rest[flag] = (rest[flag] & !0xFF) | 1;
   rest[color] = (rest[color] & !0xFFFF_FFFF) | u64::from(rgba(hsl, alpha));
   if !TOLD_COLORED.swap(true, Ordering::Relaxed) {
      log::info!("voice color: colored a voice user {user}");
   }
}

/// GPUI's `rgba` form, `0xRRGGBBAA`, of an HSL color (each part 0..=1).
fn rgba([hue, saturation, lightness]: [f32; 3], alpha: u8) -> u32 {
   let (hue, saturation, lightness) =
      (hue.rem_euclid(1.0) * 6.0, saturation.clamp(0.0, 1.0), lightness.clamp(0.0, 1.0));
   let chroma = (1.0 - (2.0f32.mul_add(lightness, -1.0)).abs()) * saturation;
   let second = chroma * (1.0 - (hue.rem_euclid(2.0) - 1.0).abs());
   let (red, green, blue) = match hue {
      h if h < 1.0 => (chroma, second, 0.0),
      h if h < 2.0 => (second, chroma, 0.0),
      h if h < 3.0 => (0.0, chroma, second),
      h if h < 4.0 => (0.0, second, chroma),
      h if h < 5.0 => (second, 0.0, chroma),
      _ => (chroma, 0.0, second),
   };
   let lift = lightness - chroma / 2.0;
   // Rounded and clamped to 0..=255 first, so the cast keeps the value.
   #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped to 0..=255")]
   let byte = |part: f32| ((part + lift) * 255.0).round().clamp(0.0, 255.0) as u8;
   u32::from_be_bytes([byte(red), byte(green), byte(blue), alpha])
}

#[cfg(test)]
mod tests {
   use super::rgba;

   #[test]
   fn hsl_turns_into_gpui_rgba() {
      assert_eq!(rgba([0.0, 1.0, 0.5], 0xFF), 0xFF00_00FF);
      assert_eq!(rgba([1.0 / 3.0, 1.0, 0.5], 0x80), 0x00FF_0080);
      assert_eq!(rgba([2.0 / 3.0, 1.0, 0.5], 0xFF), 0x0000_FFFF);
      assert_eq!(rgba([0.0, 0.0, 1.0], 0xFF), 0xFFFF_FFFF);
      assert_eq!(rgba([0.5, 0.0, 0.0], 0x10), 0x0000_0010);
      // Discord's blurple, #5865F2, as HSL.
      assert_eq!(rgba([0.652_597, 0.855_556, 0.647_059], 0xFF), 0x5865_F2FF);
   }
}
