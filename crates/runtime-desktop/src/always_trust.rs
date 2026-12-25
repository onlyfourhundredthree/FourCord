//! The link checks `phoenix.ui.alwaysTrust` turns off: while `"domain"` is
//! held every web link's domain counts as trusted, so no "Leaving Discord"
//! dialog asks first, and while `"file"` is held no link counts as a
//! suspicious download. Protocol links and blocked domains keep their checks,
//! as on web.

use std::{
   str::FromStr,
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;

use crate::health::Outcome;

/// `is_trusted_domain(&ctx, url_ptr, url_len, matcher) -> bool`, read as a
/// byte since only its low byte is set. Builds whose check takes no matcher
/// leave the fourth register unread, so forwarding it is harmless.
type TrustedFn = unsafe extern "C" fn(usize, usize, usize, usize) -> u8;
/// `suspicious_download(out, url_ptr, url_len) -> out`, `out` an
/// `Option<String>`-shaped slot whose first word is `u64::MAX` for `None`.
type DownloadFn = unsafe extern "C" fn(*mut u64, usize, usize) -> *mut u64;

/// What `Option<_>` the check writes holds in its first word for `None`.
const NONE: u64 = u64::MAX;

static DOMAIN: AtomicBool = AtomicBool::new(false);
static FILE: AtomicBool = AtomicBool::new(false);
static TRUSTED: OnceLock<TrustedFn> = OnceLock::new();
static DOWNLOAD: OnceLock<DownloadFn> = OnceLock::new();
static RPC_TRUSTED: OnceLock<RpcTrustedFn> = OnceLock::new();

/// The RPC link check, `(&ctx, url_ptr, url_len) -> bool`, read as a byte.
type RpcTrustedFn = unsafe extern "C" fn(usize, usize, usize) -> u8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Trust {
   Domain,
   File,
}

impl FromStr for Trust {
   type Err = ();

   fn from_str(name: &str) -> Result<Self, ()> {
      match name {
         "domain" => Ok(Self::Domain),
         "file" => Ok(Self::File),
         _ => Err(()),
      }
   }
}

/// Hooks both checks from [`crate::prepare`], before Discord's threads run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Outcome {
   let found = match crate::located::LINKS.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("always trust: {err}, links keep Discord's checks");
         return Outcome::Failed(err);
      },
   };
   let mut tally = crate::health::Tally::default();
   // SAFETY: runs before Discord's threads, and `trusted_detour` takes and
   // forwards the check's four integer arguments and returns its byte.
   let trusted = unsafe {
      crate::hook::<TrustedFn>(
         image,
         found.trusted_domain,
         trusted_detour as *const () as usize,
         "always trust domain",
      )
   };
   if let Some(original) = trusted {
      let _ = TRUSTED.set(original);
   }
   tally.check(trusted.is_some(), "trusted domain check");
   // SAFETY: as above; `download_detour` has the check's x86-style sret ABI,
   // its slot first, which `hook_sret` adapts on arm64.
   let download = unsafe {
      crate::hook_sret::<DownloadFn>(
         image,
         found.suspicious_download,
         download_detour as *const () as usize,
         "always trust file",
      )
   };
   if let Some(original) = download {
      let _ = DOWNLOAD.set(original);
   }
   tally.check(download.is_some(), "suspicious download check");
   // The RPC link check is optional: a build without it keeps its prompt
   // there and the other two checks still count as installed.
   if let Some(rpc) = found.rpc_trusted {
      // SAFETY: runs before Discord's threads, and `rpc_detour` takes and
      // forwards the check's three integer arguments and returns its byte.
      let hooked = unsafe {
         crate::hook::<RpcTrustedFn>(image, rpc, rpc_detour as *const () as usize, "always trust rpc")
      };
      if let Some(original) = hooked {
         let _ = RPC_TRUSTED.set(original);
      } else {
         log::warn!("always trust: the RPC link check @ {rpc:#x} kept Discord's check");
      }
   }
   log::info!(
      "always trust: hooked the trusted domain check @ {:#x}, the suspicious download check @ \
       {:#x}, the RPC link check {:x?}",
      found.trusted_domain,
      found.suspicious_download,
      found.rpc_trusted
   );
   tally.outcome()
}

/// Whether the check `trust` turns off is hooked on this build.
pub fn ready(trust: Trust) -> bool {
   match trust {
      Trust::Domain => TRUSTED.get().is_some(),
      Trust::File => DOWNLOAD.get().is_some(),
   }
}

/// Turns off each check in `on` and turns the others back on.
pub fn set(on: impl IntoIterator<Item = Trust>) {
   let (mut domain, mut file) = (false, false);
   for trust in on {
      match trust {
         Trust::Domain => domain = true,
         Trust::File => file = true,
      }
   }
   let was = (
      DOMAIN.swap(domain, Ordering::AcqRel),
      FILE.swap(file, Ordering::AcqRel),
   );
   if was != (domain, file) {
      log::info!("always trust: every domain {domain}, no suspicious downloads {file}");
   }
}

extern "C" fn trusted_detour(ctx: usize, url: usize, len: usize, matcher: usize) -> u8 {
   if DOMAIN.load(Ordering::Acquire) {
      return 1;
   }
   // The jump is written just before `TRUSTED` is set, all before Discord runs.
   let original = TRUSTED.wait();
   // SAFETY: the trampoline runs the original check with Phoenix's arguments.
   unsafe { original(ctx, url, len, matcher) }
}

/// Whether `url` is a web link, `http://` or `https://` in any case: the RPC
/// check also sees other schemes, and those keep Discord's answer.
fn is_web(url: &[u8]) -> bool {
   ["https://", "http://"].iter().any(|scheme| {
      url.get(..scheme.len())
         .is_some_and(|head| head.eq_ignore_ascii_case(scheme.as_bytes()))
   })
}

extern "C" fn rpc_detour(ctx: usize, url: usize, len: usize) -> u8 {
   if DOMAIN.load(Ordering::Acquire) && url != 0 {
      // SAFETY: Phoenix passes the link as a `&str`, `url` pointing at `len`
      // initialised bytes that stay alive for the call; only read here.
      let bytes = unsafe { std::slice::from_raw_parts(url as *const u8, len) };
      if is_web(bytes) {
         return 1;
      }
   }
   // As in `trusted_detour`.
   let original = RPC_TRUSTED.wait();
   // SAFETY: the trampoline runs the original check with Phoenix's arguments.
   unsafe { original(ctx, url, len) }
}

extern "C" fn download_detour(out: *mut u64, url: usize, len: usize) -> *mut u64 {
   if FILE.load(Ordering::Acquire) {
      // SAFETY: Phoenix passes its uninitialised result slot, at least the
      // word the original's own `None` writes, and reads only that word back
      // for `None`.
      unsafe { out.write(NONE) };
      return out;
   }
   // As in `trusted_detour`.
   let original = DOWNLOAD.wait();
   // SAFETY: the trampoline runs the original check with Phoenix's arguments.
   unsafe { original(out, url, len) }
}
