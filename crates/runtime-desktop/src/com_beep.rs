//! Part of the taskbar fix (`phoenix.ui.fixTaskbarRestore`): silences the
//! Windows "ding" COM plays when input reaches Discord's UI thread while it
//! waits on a synchronous COM call. With the mic on, Discord's voice engine
//! makes such calls (`discord_media_core` → `CapabilityAccessManagerClient`),
//! so switching to Discord from the taskbar or with Alt+Tab beeps (measured:
//! `MessageBeep(0)` called from combase's modal loop). While the fix is held,
//! a `MessageBeep` whose caller is combase is skipped; every other beep plays.

use std::{
   ffi::c_void,
   ptr::{
      NonNull,
      null_mut,
   },
   sync::atomic::{
      AtomicBool,
      AtomicPtr,
      Ordering,
   },
};

use phoenix_hook::Inline;

use crate::health::Outcome;

type MessageBeep = unsafe extern "system" fn(u32) -> i32;

static MESSAGE_BEEP: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
/// combase.dll's base, once loaded.
static COMBASE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
/// Whether the taskbar fix is held.
static SILENCE: AtomicBool = AtomicBool::new(false);
static LOGGED: AtomicBool = AtomicBool::new(false);

const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x4;
const GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: u32 = 0x2;
/// Frames above the detour searched for combase (the trampoline may add one).
const CALLER_FRAMES: u32 = 3;

#[link(name = "kernel32")]
unsafe extern "system" {
   fn LoadLibraryW(name: *const u16) -> *mut c_void;
   fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
   fn GetModuleHandleExW(flags: u32, addr: *const u16, module: *mut *mut c_void) -> i32;
   fn RtlCaptureStackBackTrace(skip: u32, count: u32, frames: *mut *mut c_void, hash: *mut u32) -> u16;
}

/// Turns the silencing on or off; follows the taskbar fix hold.
pub fn silence(on: bool) {
   SILENCE.store(on, Ordering::Release);
}

pub fn install() -> Outcome {
   let user32: Vec<u16> = "user32.dll".encode_utf16().chain(Some(0)).collect();
   let combase: Vec<u16> = "combase.dll".encode_utf16().chain(Some(0)).collect();
   // SAFETY: NUL-terminated names of system DLLs; loading them only bumps
   // their reference counts, and they stay loaded for the process's life.
   let (user32, combase) = unsafe { (LoadLibraryW(user32.as_ptr()), LoadLibraryW(combase.as_ptr())) };
   COMBASE.store(combase, Ordering::Release);
   // SAFETY: a live module (or null, which GetProcAddress rejects) and a
   // NUL-terminated name.
   let target = NonNull::new(unsafe { GetProcAddress(user32, c"MessageBeep".as_ptr().cast()) });
   let detour = NonNull::new((message_beep_detour as *const ()).cast_mut().cast());
   let (Some(target), Some(detour), false) = (target, detour, combase.is_null()) else {
      log::warn!("taskbar fix: no MessageBeep or combase, the COM beep stays");
      return Outcome::Failed("no MessageBeep or combase".to_owned());
   };
   // SAFETY: before Discord's threads run; the detour has MessageBeep's
   // signature and reads the original from the slot sunhook fills first.
   if let Err(err) = unsafe { Inline::attach_into(target, detour, &MESSAGE_BEEP) } {
      log::warn!("taskbar fix: could not hook MessageBeep, the COM beep stays: {err}");
      return Outcome::Failed(format!("could not hook MessageBeep: {err}"));
   }
   Outcome::Installed
}

/// Whether one of the detour's nearest callers lies in combase.dll.
fn called_from_combase() -> bool {
   let combase = COMBASE.load(Ordering::Acquire);
   let mut frames = [null_mut::<c_void>(); CALLER_FRAMES as usize];
   // SAFETY: writes at most `CALLER_FRAMES` frames into `frames`.
   let n = unsafe { RtlCaptureStackBackTrace(1, CALLER_FRAMES, frames.as_mut_ptr(), null_mut()) };
   frames[..usize::from(n)].iter().any(|&frame| {
      let mut module = null_mut();
      // SAFETY: only asks which module holds `frame`, taking no reference.
      let found = unsafe {
         GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            frame.cast(),
            &raw mut module,
         )
      } != 0;
      found && module == combase
   })
}

#[inline(never)]
unsafe extern "system" fn message_beep_detour(kind: u32) -> i32 {
   if SILENCE.load(Ordering::Acquire) && called_from_combase() {
      if !LOGGED.swap(true, Ordering::AcqRel) {
         log::warn!("taskbar fix: silenced COM's input-discard beep (logged once)");
      }
      // MessageBeep's success.
      return 1;
   }
   // SAFETY: sunhook stored the original before the jump went in.
   let original = unsafe { std::mem::transmute::<*mut c_void, MessageBeep>(MESSAGE_BEEP.load(Ordering::Acquire)) };
   // SAFETY: the caller's argument, passed on unchanged.
   unsafe { original(kind) }
}
