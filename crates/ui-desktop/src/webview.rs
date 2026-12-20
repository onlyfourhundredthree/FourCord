//! Keyboard shortcuts in Discord's main window for Desktop Phoenix.
//!
//! Pressing `Ctrl+Shift+X` while Discord Phoenix is focused opens the FourCord
//! `DevTools` / Runtime Console without a global hotkey that would steal it
//! from browsers or editors, and plugin shortcuts (`phoenix.ui.addShortcut`)
//! come the same way.
//!
//! A `WH_GETMESSAGE` hook on the window's thread sees each key as it leaves
//! the queue. Subclassing the window would need a call on that thread, and
//! `SetWindowSubclass` from any other fails, which left the shortcut unattached.
//! The same hook therefore subclasses the window, from its own thread, while
//! `phoenix.ui.fixTaskbarRestore` is held.

use std::{
   ffi::c_void,
   ptr,
   sync::atomic::{
      AtomicBool,
      AtomicPtr,
      AtomicU64,
      Ordering,
   },
   thread,
   time::Duration,
};

const WM_NULL: u32 = 0x0000;
const WM_SIZE: u32 = 0x0005;
const WM_ACTIVATE: u32 = 0x0006;
const WM_NCDESTROY: u32 = 0x0082;
const WM_SYSCOMMAND: u32 = 0x0112;
const WA_INACTIVE: usize = 0;
const SIZE_MINIMIZED: usize = 1;
const SC_MINIMIZE: usize = 0xF020;
const SC_RESTORE: usize = 0xF120;
/// The subclass's id on Discord's window, `"FCTB"`.
const TASKBAR_SUBCLASS_ID: usize = 0x4643_5442;
/// How long after an activation a minimize counts as the taskbar's mistake.
const TASKBAR_GRACE_MS: u64 = 500;
/// The fallback's restore re-activates the window; an activation this soon
/// after it does not re-arm the fallback, so restores can never loop.
const TASKBAR_REARM_MS: u64 = 1000;
const WM_KEYDOWN: u32 = 0x0100;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WH_GETMESSAGE: i32 = 3;
const HC_ACTION: i32 = 0;
/// The message is leaving the queue, so each key press is seen once.
const PM_REMOVE: usize = 1;

const VK_CONTROL: i32 = 0x11;
const VK_SHIFT: i32 = 0x10;
const VK_MENU: i32 = 0x12;
const VK_LCONTROL: i32 = 0xA2;
const VK_RCONTROL: i32 = 0xA3;
const VK_LMENU: i32 = 0xA4;
const VK_RMENU: i32 = 0xA5;
const VK_F1: usize = 0x70;

static WATCHER_STARTED: AtomicBool = AtomicBool::new(false);
/// Discord's main window, once [`hook_window_thread`] found it; null again
/// once it is destroyed.
static MAIN_HWND: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
/// Whether `phoenix.ui.fixTaskbarRestore` is held.
static TASKBAR_FIX_WANTED: AtomicBool = AtomicBool::new(false);
/// Whether [`taskbar_subclass`] is on [`MAIN_HWND`]. Only Discord's window
/// thread changes it.
static TASKBAR_SUBCLASSED: AtomicBool = AtomicBool::new(false);
/// `GetTickCount64` at the window's last activation, 0 before any.
static ACTIVATED_AT: AtomicU64 = AtomicU64::new(0);
/// `GetTickCount64` at the fallback's last restore, 0 before any.
static RESTORED_AT: AtomicU64 = AtomicU64::new(0);
/// Whether the fallback may still restore for the current activation.
static RESTORE_ARMED: AtomicBool = AtomicBool::new(false);

#[repr(C)]
#[derive(Clone, Copy)]
struct Rect {
   left:   i32,
   top:    i32,
   right:  i32,
   bottom: i32,
}

/// The fields of a Win32 `MSG` the hook reads and rewrites, which open it.
#[repr(C)]
struct Msg {
   hwnd:    *mut c_void,
   message: u32,
   wparam:  usize,
   lparam:  isize,
}

type HookProc = unsafe extern "system" fn(i32, usize, isize) -> isize;

#[link(name = "user32")]
unsafe extern "system" {
   fn EnumWindows(cb: unsafe extern "system" fn(*mut c_void, isize) -> i32, lparam: isize) -> i32;
   fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
   fn IsWindowVisible(hwnd: *mut c_void) -> i32;
   fn GetClassNameW(hwnd: *mut c_void, buf: *mut u16, max: i32) -> i32;
   fn GetClientRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
   fn GetKeyState(vk: i32) -> i16;
   fn SetWindowsHookExW(id: i32, proc: HookProc, module: *mut c_void, thread: u32) -> *mut c_void;
   fn CallNextHookEx(hook: *mut c_void, code: i32, wparam: usize, lparam: isize) -> isize;
   fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
}

type SubclassProc = unsafe extern "system" fn(*mut c_void, u32, usize, isize, usize, usize) -> isize;

#[link(name = "comctl32")]
unsafe extern "system" {
   fn SetWindowSubclass(hwnd: *mut c_void, proc: SubclassProc, id: usize, data: usize) -> i32;
   fn RemoveWindowSubclass(hwnd: *mut c_void, proc: SubclassProc, id: usize) -> i32;
   fn DefSubclassProc(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
}

#[link(name = "kernel32")]
unsafe extern "system" {
   fn GetCurrentProcessId() -> u32;
   fn GetCurrentThreadId() -> u32;
   fn GetTickCount64() -> u64;
}

/// Runs on Discord's UI thread for each message it takes from its queue.
unsafe extern "system" fn key_hook(code: i32, wparam: usize, lparam: isize) -> isize {
   sync_taskbar_subclass();
   if code == HC_ACTION && wparam == PM_REMOVE && lparam != 0 {
      // SAFETY: for `WH_GETMESSAGE`, `lparam` is the `MSG` being retrieved,
      // which the hook may rewrite before the thread dispatches it.
      let msg = unsafe { &mut *(lparam as *mut Msg) };
      if matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN) && take_key(msg.wparam, msg.lparam) {
         // Taken: Discord gets nothing to dispatch.
         msg.message = WM_NULL;
      }
   }
   // SAFETY: passes the message on to the rest of the thread's hooks.
   unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

/// Turns the taskbar fix on or off. The subclass follows on Discord's window
/// thread, which a posted `WM_NULL` wakes so it need not wait for input.
pub fn fix_taskbar_restore(on: bool) {
   TASKBAR_FIX_WANTED.store(on, Ordering::Release);
   let hwnd = MAIN_HWND.load(Ordering::Acquire);
   if !hwnd.is_null() && on != TASKBAR_SUBCLASSED.load(Ordering::Acquire) {
      // SAFETY: posting to a window handle is valid from any thread, and a
      // stale handle only makes the call fail.
      unsafe { PostMessageW(hwnd, WM_NULL, 0, 0) };
   }
}

/// Puts [`taskbar_subclass`] on Discord's main window while the fix is
/// wanted and takes it off otherwise. Runs from [`key_hook`], so on the
/// window's own thread, which `SetWindowSubclass` requires.
fn sync_taskbar_subclass() {
   let wanted = TASKBAR_FIX_WANTED.load(Ordering::Acquire);
   if wanted == TASKBAR_SUBCLASSED.load(Ordering::Acquire) {
      return;
   }
   let hwnd = MAIN_HWND.load(Ordering::Acquire);
   if hwnd.is_null() {
      return;
   }
   // SAFETY: `hwnd` is the main window found in this process; the thread check
   // keeps the subclass calls on the thread that owns it, and only that thread
   // changes `TASKBAR_SUBCLASSED`, so the subclass is added or removed once.
   unsafe {
      if GetWindowThreadProcessId(hwnd, ptr::null_mut()) != GetCurrentThreadId() {
         return;
      }
      if wanted {
         if SetWindowSubclass(hwnd, taskbar_subclass, TASKBAR_SUBCLASS_ID, 0) != 0 {
            TASKBAR_SUBCLASSED.store(true, Ordering::Release);
            log::info!("taskbar fix: subclassed Discord's main window");
         } else {
            // Not retried on every message: the fix stays off until toggled.
            TASKBAR_FIX_WANTED.store(false, Ordering::Release);
            log::warn!("taskbar fix: SetWindowSubclass failed, the fix stays off");
         }
      } else {
         RemoveWindowSubclass(hwnd, taskbar_subclass, TASKBAR_SUBCLASS_ID);
         TASKBAR_SUBCLASSED.store(false, Ordering::Release);
         log::info!("taskbar fix: removed from Discord's main window");
      }
   }
}

/// Whether the window was activated less than [`TASKBAR_GRACE_MS`] ago.
fn just_activated(now: u64) -> bool {
   let at = ACTIVATED_AT.load(Ordering::Relaxed);
   at != 0 && now.saturating_sub(at) < TASKBAR_GRACE_MS
}

/// Works around a Discord bug: during a call, a taskbar click activates the
/// window at mouse-down, so at mouse-up the taskbar minimizes it. A minimize
/// right after an activation is dropped, or undone where it skipped
/// `WM_SYSCOMMAND`.
unsafe extern "system" fn taskbar_subclass(
   hwnd: *mut c_void,
   msg: u32,
   wparam: usize,
   lparam: isize,
   _id: usize,
   _data: usize,
) -> isize {
   let on = TASKBAR_FIX_WANTED.load(Ordering::Acquire);
   // SAFETY: reads the system tick count, monotonic and callable anywhere.
   let now = unsafe { GetTickCount64() };
   match msg {
      WM_ACTIVATE if wparam & 0xFFFF != WA_INACTIVE => {
         ACTIVATED_AT.store(now, Ordering::Relaxed);
         let restored = RESTORED_AT.load(Ordering::Relaxed);
         RESTORE_ARMED.store(
            restored == 0 || now.saturating_sub(restored) >= TASKBAR_REARM_MS,
            Ordering::Relaxed,
         );
      },
      WM_SYSCOMMAND if on && wparam & 0xFFF0 == SC_MINIMIZE && just_activated(now) => {
         log::info!("taskbar fix: ignored a minimize right after activation");
         return 0;
      },
      WM_SIZE if on && wparam == SIZE_MINIMIZED => {
         if just_activated(now) && RESTORE_ARMED.swap(false, Ordering::Relaxed) {
            RESTORED_AT.store(now, Ordering::Relaxed);
            // SAFETY: `hwnd` is the live window this message is for; the
            // restore is posted, so it runs after this minimize finishes.
            unsafe { PostMessageW(hwnd, WM_SYSCOMMAND, SC_RESTORE, 0) };
            log::info!("taskbar fix: restored a minimize right after activation");
         }
      },
      WM_NCDESTROY => {
         // SAFETY: on the window's own thread, as `RemoveWindowSubclass` needs;
         // the window is going, so its subclass must go first.
         unsafe { RemoveWindowSubclass(hwnd, taskbar_subclass, TASKBAR_SUBCLASS_ID) };
         TASKBAR_SUBCLASSED.store(false, Ordering::Release);
         let _ = MAIN_HWND.compare_exchange(hwnd, ptr::null_mut(), Ordering::AcqRel, Ordering::Acquire);
      },
      _ => {},
   }
   // SAFETY: hands the message to the next subclass or the window procedure.
   unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Whether a key press is FourCord's: `Ctrl+Shift+X`, a plugin's shortcut, or F1
/// while the `no-f1` tweak holds it.
fn take_key(wparam: usize, lparam: isize) -> bool {
   // Repeats too, or holding F1 reaches Discord after the first press.
   if wparam == VK_F1 && crate::f1_taken() {
      return true;
   }
   let repeat = (lparam & 0x4000_0000) != 0;
   // Virtual key codes for letters and digits are their ASCII.
   let Ok(key) = u8::try_from(wparam) else {
      return false;
   };
   if repeat || !key.is_ascii_alphanumeric() {
      return false;
   }
   // SAFETY: reads the calling thread's keyboard state.
   let down = |vk| unsafe { GetKeyState(vk) } < 0;
   // AltGr arrives as a synthetic left Ctrl plus right Alt, so on layouts with
   // AltGr characters it would otherwise read as a Ctrl+Alt shortcut.
   if alt_gr_down() {
      return false;
   }
   let shortcut = crate::Shortcut {
      key,
      ctrl: down(VK_CONTROL),
      shift: down(VK_SHIFT),
      alt: down(VK_MENU),
   };
   if key == b'X' && shortcut.ctrl && shortcut.shift && !shortcut.alt {
      crate::open_devtools();
      return true;
   }
   (shortcut.ctrl || shortcut.alt) && crate::take_shortcut(shortcut)
}

#[must_use]
pub fn alt_gr_down() -> bool {
   // SAFETY: reads the calling window thread's keyboard state.
   let down = |vk| unsafe { GetKeyState(vk) } < 0;
   down(VK_LCONTROL) && down(VK_RMENU) && !down(VK_RCONTROL) && !down(VK_LMENU)
}

struct FindCtx {
   pid:  u32,
   hwnd: *mut c_void,
}

unsafe extern "system" fn enum_discord_windows(hwnd: *mut c_void, lparam: isize) -> i32 {
   // SAFETY: `lparam` points to `FindCtx` on `find_discord_hwnd`'s stack.
   unsafe {
      let ctx = &mut *(lparam as *mut FindCtx);
      let mut pid = 0u32;
      GetWindowThreadProcessId(hwnd, &raw mut pid);
      if pid != ctx.pid || IsWindowVisible(hwnd) == 0 {
         return 1;
      }
      let mut cls = [0u16; 128];
      let len = GetClassNameW(hwnd, cls.as_mut_ptr(), 128);
      if len > 0 {
         #[expect(clippy::cast_sign_loss, reason = "GetClassNameW length checked > 0")]
         let name = String::from_utf16_lossy(&cls[..len as usize]);
         if name == "FourCordTrayWindow" {
            return 1;
         }
      }
      let mut rect = Rect {
         left:   0,
         top:    0,
         right:  0,
         bottom: 0,
      };
      GetClientRect(hwnd, &raw mut rect);
      if rect.right - rect.left >= 300 && rect.bottom - rect.top >= 200 {
         ctx.hwnd = hwnd;
         return 0;
      }
      1
   }
}

fn find_discord_hwnd() -> *mut c_void {
   // SAFETY: Win32 process ID and EnumWindows with stack-owned `FindCtx`.
   unsafe {
      let mut ctx = FindCtx {
         pid:  GetCurrentProcessId(),
         hwnd: ptr::null_mut(),
      };
      EnumWindows(enum_discord_windows, (&raw mut ctx) as isize);
      ctx.hwnd
   }
}

/// Hooks the thread that owns Discord's main window, once it exists.
fn hook_window_thread() -> bool {
   let found = find_discord_hwnd();
   if found.is_null() {
      return false;
   }
   // SAFETY: `found` is a live window of this process, and a null module is
   // what a thread hook in this process's own code takes.
   let hooked = unsafe {
      let thread = GetWindowThreadProcessId(found, ptr::null_mut());
      thread != 0 && !SetWindowsHookExW(WH_GETMESSAGE, key_hook, ptr::null_mut(), thread).is_null()
   };
   if hooked {
      MAIN_HWND.store(found, Ordering::Release);
      log::info!("devtools: Ctrl+Shift+X and plugin shortcuts hooked on Discord's window thread");
      // A fix taken before the window existed attaches now, not at the next
      // input.
      fix_taskbar_restore(TASKBAR_FIX_WANTED.load(Ordering::Acquire));
   }
   hooked
}

/// Starts a background watcher that hooks Discord's main window thread as
/// soon as GPUI opens the window, so `Ctrl+Shift+X` works right away.
pub fn start_window_hook() {
   if WATCHER_STARTED.swap(true, Ordering::AcqRel) {
      return;
   }
   let _ = thread::Builder::new()
      .name("fourcord-hwnd".to_owned())
      .spawn(|| {
         for _ in 0..240 {
            if hook_window_thread() {
               // Windows drops a hook when the thread that set it exits, so
               // this one stays, asleep, for as long as Discord runs.
               loop {
                  thread::park();
               }
            }
            thread::sleep(Duration::from_millis(250));
         }
         log::warn!("devtools: Discord's window never appeared, Ctrl+Shift+X stays off");
      });
}
