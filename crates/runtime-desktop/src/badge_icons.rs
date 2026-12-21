//! Sends the icons of FourCord's own profile badges ([`phoenix_runtime::badges`])
//! to the FourCord site.
//!
//! Discord builds a badge's icon address in one small function,
//! `format!("{}/badge-icons/{}.png", cdn, icon)`. Its detour hands an icon
//! named with [`phoenix_runtime::badges::ICON_PREFIX`] a CDN of FourCord's
//! own, so Discord still builds the address with its own allocator and only
//! the host differs. Every other badge goes through untouched.

#[cfg(target_arch = "x86_64")]
use std::{
   ffi::c_void,
   sync::{
      OnceLock,
      atomic::{
         AtomicUsize,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;

use crate::health::Outcome;

/// `(out: &mut String, cdn: &String, icon_ptr, icon_len) -> &mut String`.
#[cfg(target_arch = "x86_64")]
type BuildFn = unsafe extern "C" fn(*mut c_void, *const c_void, *const u8, usize) -> *mut c_void;

#[cfg(target_arch = "x86_64")]
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// A stand-in for Discord's CDN `String`, holding the site's base where the
/// builder reads the pointer and length.
#[cfg(target_arch = "x86_64")]
static OUR_CDN: OnceLock<usize> = OnceLock::new();

/// Hooks the icon address builder from [`crate::prepare`], before Discord's
/// threads run.
#[cfg(target_arch = "x86_64")]
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Outcome {
   let found = match crate::located::get("badge_icon::badge_icon_url", || {
      phoenix_sigs::locate::badge_icon::badge_icon_url(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("badges: {err}, FourCord badges stay off");
         return Outcome::Failed(err);
      },
   };
   let base: &'static str = Box::leak(phoenix_runtime::badges::icon_base().into_boxed_str());
   let mut words = Box::new([0_usize; 8]);
   words[found.base_ptr / 8] = base.as_ptr() as usize;
   words[found.base_len / 8] = base.len();
   let _ = OUR_CDN.set(Box::leak(words).as_ptr() as usize);
   // SAFETY: runs before Discord's threads, and `detour` has the builder's
   // ABI, which the locator read off its argument registers.
   let hooked =
      unsafe { crate::hook::<usize>(image, found.func, detour as *const () as usize, "badge icons") };
   if let Some(trampoline) = hooked {
      ORIGINAL.store(trampoline, Ordering::Release);
      phoenix_runtime::badges::set_icons_ready();
      log::info!("badges: icon address hooked @ {:#x}", found.func);
   }
   crate::health::hooked(hooked.is_some(), "badge icon address builder")
}

#[cfg(not(target_arch = "x86_64"))]
pub fn install(_image: &Image<'static>, _ix: &crate::located::LazyIndex<'_>) -> Outcome {
   Outcome::Skipped("not supported on this platform".to_owned())
}

#[cfg(target_arch = "x86_64")]
unsafe extern "C" fn detour(
   out: *mut c_void,
   cdn: *const c_void,
   icon: *const u8,
   len: usize,
) -> *mut c_void {
   let prefix = phoenix_runtime::badges::ICON_PREFIX.as_bytes();
   // SAFETY: `icon` is the `&str` Discord passed, `len` bytes long.
   let ours = !icon.is_null()
      && len > prefix.len()
      && unsafe { std::slice::from_raw_parts(icon, prefix.len()) } == prefix;
   let cdn = match (ours, OUR_CDN.get()) {
      (true, Some(&ours)) => ours as *const c_void,
      _ => cdn,
   };
   // SAFETY: the trampoline runs the builder, stored before the hook went in.
   let original =
      unsafe { std::mem::transmute::<usize, BuildFn>(ORIGINAL.load(Ordering::Acquire)) };
   // SAFETY: Discord's own arguments, with a CDN `String` laid out as the
   // builder reads one.
   unsafe { original(out, cdn, icon, len) }
}
