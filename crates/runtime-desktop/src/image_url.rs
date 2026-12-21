//! The hook on the function building a chat image's media proxy URL, for
//! `phoenix.ui.fixImageQuality` ([`crate::image_quality`]).
//!
//! Discord draws an attachment at `fit(its own size, the box it fills) * scale`
//! and asks the proxy for that size, leaving `width` and `height` out when it
//! is the attachment's own. While a plugin holds the fix, the detour swaps the
//! box for the size [`image_quality::chat_size`] picks and the scale for 1, so
//! the builder fits the attachment into its own size, or into the 2000 by 1200
//! pixel cap, and nothing is ever asked of the proxy beyond what was uploaded.
//!
//! Windows x86-64 only, where the builder's arguments were read off the
//! installed builds (see `phoenix_sigs::locate::media_url`).

use std::{
   panic::{
      self,
      AssertUnwindSafe,
   },
   slice,
   str,
   sync::OnceLock,
};

use phoenix_hook::image::Image;

use crate::image_quality;

/// The attachment's own size, `Option<(u32, u32)>`.
#[repr(C)]
struct Own {
   some:   u32,
   width:  u32,
   height: u32,
}

/// The box the image is fit into: its size, then a `fill` and a `clamp` flag.
#[repr(C)]
struct Fit {
   width:  f64,
   height: f64,
   fill:   u8,
   clamp:  u8,
}

/// `fn(out, url, len, own, box, scale, animated, a, mode, b) -> out`. The
/// stack arguments take a slot each, so they pass through as `usize`.
#[allow(clippy::type_complexity)]
type BuildFn = unsafe extern "C" fn(
   *mut u8,
   *const u8,
   usize,
   *const Own,
   *const Fit,
   usize,
   usize,
   usize,
   usize,
   usize,
) -> *mut u8;

static ORIGINAL: OnceLock<BuildFn> = OnceLock::new();

/// Hooks the URL builder from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> crate::health::Outcome {
   let at = match crate::located::get("locate::media_url::url_builder", || {
      phoenix_sigs::locate::media_url::url_builder(ix)
   }) {
      Ok(at) => at,
      Err(err) => {
         log::warn!("image url: {err}, chat images keep the size Discord draws them at");
         return crate::health::Outcome::Failed(err);
      },
   };
   // SAFETY: runs before Discord's threads, and `build` has the builder's ABI
   // with the return slot first.
   if let Some(original) =
      unsafe { crate::hook_sret::<BuildFn>(image, at, build as *const () as usize, "image url") }
   {
      let _ = ORIGINAL.set(original);
      image_quality::builder_hooked();
      log::info!("image url: hooked the media URL builder @ {at:#x}");
   }
   crate::health::hooked(ORIGINAL.get().is_some(), "media URL builder")
}

/// The size to draw the image at, from its URL and its own size.
///
/// # Safety
///
/// `url..url + len` is the UTF-8 URL the builder was given, and `own` points
/// at its `Option<(u32, u32)>` or is null.
unsafe fn wanted(url: *const u8, len: usize, own: *const Own) -> Option<(u32, u32)> {
   if url.is_null() || own.is_null() || len == 0 || len > 8192 {
      return None;
   }
   // SAFETY: from the caller.
   let (own, url) = unsafe { (&*own, slice::from_raw_parts(url, len)) };
   if own.some & 0xFF == 0 {
      return None;
   }
   image_quality::chat_size(str::from_utf8(url).ok()?, (own.width, own.height))
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn build(
   out: *mut u8,
   url: *const u8,
   len: usize,
   own: *const Own,
   fit: *const Fit,
   scale: usize,
   animated: usize,
   a: usize,
   mode: usize,
   b: usize,
) -> *mut u8 {
   let original = ORIGINAL
      .get()
      .copied()
      .expect("build only runs after install");
   // SAFETY: the builder's own arguments.
   let size = panic::catch_unwind(AssertUnwindSafe(|| unsafe { wanted(url, len, own) }))
      .ok()
      .flatten();
   if let Some((width, height)) = size {
      let fit = Fit {
         width:  f64::from(width),
         height: f64::from(height),
         fill:   0,
         clamp:  0,
      };
      // SAFETY: forwards the builder's arguments, the box and scale swapped;
      // `fit` outlives the call, which returns the finished URL by value.
      return unsafe {
         original(
            out,
            url,
            len,
            own,
            &raw const fit,
            1.0_f32.to_bits() as usize,
            animated,
            a,
            mode,
            b,
         )
      };
   }
   let _ = fit;
   // SAFETY: the builder's own arguments, untouched.
   unsafe { original(out, url, len, own, fit, scale, animated, a, mode, b) }
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_argument_layouts_match_the_builder() {
      assert_eq!(size_of::<Own>(), 12);
      assert_eq!(std::mem::offset_of!(Own, width), 4);
      assert_eq!(std::mem::offset_of!(Own, height), 8);
      assert_eq!(std::mem::offset_of!(Fit, height), 8);
      assert_eq!(std::mem::offset_of!(Fit, fill), 0x10);
      assert_eq!(std::mem::offset_of!(Fit, clamp), 0x11);
   }

   #[test]
   fn an_unknown_size_is_left_to_discord() {
      let url = "https://media.discordapp.net/attachments/1/2/a.png";
      let none = Own {
         some:   0,
         width:  4000,
         height: 3000,
      };
      // SAFETY: `url` and `none` are valid.
      assert_eq!(unsafe { wanted(url.as_ptr(), url.len(), &raw const none) }, None);
      // SAFETY: a null `own` is allowed.
      assert_eq!(unsafe { wanted(url.as_ptr(), url.len(), std::ptr::null()) }, None);
   }
}
