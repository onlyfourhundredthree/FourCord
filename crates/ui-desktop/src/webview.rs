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
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicPtr,
         Ordering,
      },
   },
   thread,
   time::{
      Duration,
      Instant,
   },
};

const WM_NULL: u32 = 0x0000;
const WM_ACTIVATE: u32 = 0x0006;
const WM_SIZE: u32 = 0x0005;
const WM_SHOWWINDOW: u32 = 0x0018;
const SIZE_RESTORED: usize = 0;
const SIZE_MAXIMIZED: usize = 2;
const WM_TIMER: u32 = 0x0113;
const WM_NCDESTROY: u32 = 0x0082;
const WM_QUERYENDSESSION: u32 = 0x0011;
const WM_ENDSESSION: u32 = 0x0016;
const WA_INACTIVE: usize = 0;
const SW_SHOW: i32 = 5;
const SW_RESTORE: i32 = 9;
/// The subclass's id on Discord's window, `"FCTB"`; also its timer's id.
const TASKBAR_SUBCLASS_ID: usize = 0x4643_5442;
/// How long after an activation while minimized the window gets to restore
/// itself before the fix does.
const TASKBAR_RESTORE_DELAY_MS: u32 = 80;
const WM_KEYDOWN: u32 = 0x0100;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const VK_ESCAPE: usize = 0x1B;
/// The DPI at which GPUI's logical pixels are the window's own.
const BASE_DPI: f32 = 96.0;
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
/// Set when `SetWindowSubclass` failed, so it is not retried on every message.
static SUBCLASS_GAVE_UP: AtomicBool = AtomicBool::new(false);
/// Whether the next left click in [`MAIN_HWND`], or Esc, is a pick's.
static PICKING: AtomicBool = AtomicBool::new(false);
/// When the armed pick was armed; it is called off after [`PICK_TIMEOUT`].
static PICK_ARMED_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// How long a pick stays armed without a click or Esc.
const PICK_TIMEOUT: Duration = Duration::from_secs(30);
/// The window whose button press a pick took, so its release is taken too:
/// GPUI never sees half a click. Null when no release is owed; the next
/// press anywhere clears it, so it never takes a later real release.
static PICK_RELEASE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
/// Called when Discord's window closes or the session ends.
static ON_SHUTDOWN: OnceLock<fn()> = OnceLock::new();

/// Registers what to run on the window's close, destroy and session end.
pub fn set_on_shutdown(f: fn()) {
   let _ = ON_SHUTDOWN.set(f);
}

/// Called when the main window is shown, restored or activated.
static ON_SHOWN: OnceLock<fn()> = OnceLock::new();

/// Registers what to run when the main window is shown again.
pub fn set_on_shown(f: fn()) {
   let _ = ON_SHOWN.set(f);
}

/// Whether the main window is visible and not minimized, once found.
pub fn main_window_shown() -> Option<bool> {
   let hwnd = MAIN_HWND.load(Ordering::Acquire);
   if hwnd.is_null() {
      return None;
   }
   // SAFETY: plain queries on a window handle, valid from any thread; a stale
   // handle only makes them answer false.
   Some(unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 })
}

/// Runs the shutdown callback; a panic must not unwind into the window procedure.
fn run_shutdown() {
   if let Some(f) = ON_SHUTDOWN.get() {
      let _ = std::panic::catch_unwind(f);
   }
}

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
   fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
   fn GetKeyState(vk: i32) -> i16;
   fn SetWindowsHookExW(id: i32, proc: HookProc, module: *mut c_void, thread: u32) -> *mut c_void;
   fn CallNextHookEx(hook: *mut c_void, code: i32, wparam: usize, lparam: isize) -> isize;
   fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
   fn SetTimer(hwnd: *mut c_void, id: usize, elapse_ms: u32, proc: Option<unsafe extern "system" fn()>) -> usize;
   fn KillTimer(hwnd: *mut c_void, id: usize) -> i32;
   fn IsIconic(hwnd: *mut c_void) -> i32;
   fn GetForegroundWindow() -> *mut c_void;
   fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
   fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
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
}

/// Runs on Discord's UI thread for each message it takes from its queue.
unsafe extern "system" fn key_hook(code: i32, wparam: usize, lparam: isize) -> isize {
   sync_taskbar_subclass();
   if code == HC_ACTION && wparam == PM_REMOVE && lparam != 0 {
      // SAFETY: for `WH_GETMESSAGE`, `lparam` is the `MSG` being retrieved,
      // which the hook may rewrite before the thread dispatches it.
      let msg = unsafe { &mut *(lparam as *mut Msg) };
      if take_pick(msg)
         || (matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN) && take_key(msg.wparam, msg.lparam))
      {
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
   if !hwnd.is_null() && !TASKBAR_SUBCLASSED.load(Ordering::Acquire) {
      // SAFETY: posting to a window handle is valid from any thread, and a
      // stale handle only makes the call fail.
      unsafe { PostMessageW(hwnd, WM_NULL, 0, 0) };
   }
}

/// Puts [`taskbar_subclass`] on Discord's main window while the fix is
/// wanted and takes it off otherwise. Runs from [`key_hook`], so on the
/// window's own thread, which `SetWindowSubclass` requires.
fn sync_taskbar_subclass() {
   // Always on once the window exists: the subclass also catches the window's
   // close and session end to flush plugin storage, and its taskbar handling
   // is gated by `TASKBAR_FIX_WANTED` itself.
   let wanted = !SUBCLASS_GAVE_UP.load(Ordering::Acquire);
   if wanted == TASKBAR_SUBCLASSED.load(Ordering::Acquire) {
      return;
   }
   let hwnd = MAIN_HWND.load(Ordering::Acquire);
   if hwnd.is_null() {
      return;
   }
   // SAFETY: `hwnd` is the main window found in this process; the thread check
   // keeps the subclass and timer calls on the thread that owns it (as
   // `KillTimer` for a window's timer requires), and only that thread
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
            // Not retried on every message.
            SUBCLASS_GAVE_UP.store(true, Ordering::Release);
            log::warn!("taskbar fix: SetWindowSubclass failed, the fix and the shutdown flush stay off");
         }
      } else {
         // A pending restore timer would otherwise reach Discord's own
         // window procedure once the subclass is gone.
         KillTimer(hwnd, TASKBAR_SUBCLASS_ID);
         RemoveWindowSubclass(hwnd, taskbar_subclass, TASKBAR_SUBCLASS_ID);
         TASKBAR_SUBCLASSED.store(false, Ordering::Release);
         log::info!("taskbar fix: removed from Discord's main window");
      }
   }
}

/// Works around a Discord bug: during a call, the restore that comes with a
/// taskbar click or Alt+Tab onto the minimized window is lost, so the window
/// is foreground but stays minimized; keys then beep and only a second
/// click restores it (measured with `WinEvent` hooks). An activation while
/// minimized arms a short timer; if the window is then still minimized and
/// foreground, it is restored. The beep itself is silenced in
/// `phoenix-runtime-desktop`'s `com_beep`.
unsafe extern "system" fn taskbar_subclass(
   hwnd: *mut c_void,
   msg: u32,
   wparam: usize,
   lparam: isize,
   _id: usize,
   _data: usize,
) -> isize {
   let on = TASKBAR_FIX_WANTED.load(Ordering::Acquire);
   // Shown, activated while not minimized, or restored/maximized: whoever
   // waits for the window to show again (a deferred overlays redraw) hears.
   let shown = match msg {
      WM_SHOWWINDOW => wparam != 0,
      WM_ACTIVATE => wparam & 0xFFFF != WA_INACTIVE && wparam >> 16 & 0xFFFF == 0,
      WM_SIZE => matches!(wparam, SIZE_RESTORED | SIZE_MAXIMIZED),
      _ => false,
   };
   if shown && let Some(f) = ON_SHOWN.get() {
      let _ = std::panic::catch_unwind(f);
   }
   match msg {
      // The high word of `wparam` is non-zero when the window is minimized.
      WM_ACTIVATE if on && wparam & 0xFFFF != WA_INACTIVE && wparam >> 16 & 0xFFFF != 0 => {
         // SAFETY: on the window's own thread; a timer with the subclass's id
         // only ever reaches this procedure, which handles it below.
         unsafe { SetTimer(hwnd, TASKBAR_SUBCLASS_ID, TASKBAR_RESTORE_DELAY_MS, None) };
      },
      WM_TIMER if wparam == TASKBAR_SUBCLASS_ID => {
         // SAFETY: `hwnd` is the live window this message is for, on its own
         // thread; the timer is one-shot and the restore only runs while the
         // window is still minimized and foreground, so it cannot loop.
         unsafe {
            KillTimer(hwnd, TASKBAR_SUBCLASS_ID);
            if on && IsIconic(hwnd) != 0 && GetForegroundWindow() == hwnd {
               ShowWindow(hwnd, SW_RESTORE);
               log::info!("taskbar fix: restored a window left minimized after activation");
            }
         }
         return 0;
      },
      // Session end or window destroy: the process may die right after.
      // `WM_CLOSE` is left alone: Discord answers it by hiding to the tray,
      // and a real close still destroys the window (`WM_NCDESTROY` below), so
      // flushing there would only risk stalling the UI on a write under way.
      WM_ENDSESSION if wparam != 0 => run_shutdown(),
      WM_QUERYENDSESSION => run_shutdown(),
      WM_NCDESTROY => {
         run_shutdown();
         // SAFETY: on the window's own thread, as `RemoveWindowSubclass` needs;
         // the window is going, so its subclass (and any pending restore timer)
         // must go first.
         unsafe {
            KillTimer(hwnd, TASKBAR_SUBCLASS_ID);
            RemoveWindowSubclass(hwnd, taskbar_subclass, TASKBAR_SUBCLASS_ID);
         }
         TASKBAR_SUBCLASSED.store(false, Ordering::Release);
         let _ = MAIN_HWND.compare_exchange(hwnd, ptr::null_mut(), Ordering::AcqRel, Ordering::Acquire);
      },
      _ => {},
   }
   // SAFETY: hands the message to the next subclass or the window procedure.
   unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Arms or disarms a pick, as [`crate::pick_click`] says.
pub fn pick_click(on: bool) {
   *PICK_ARMED_AT.lock().unwrap_or_else(PoisonError::into_inner) = on.then(Instant::now);
   PICKING.store(on, Ordering::Release);
}

/// Whether an armed pick is still armed: one armed over [`PICK_TIMEOUT`] ago
/// is disarmed and its handler told it was called off.
fn pick_armed() -> bool {
   if !PICKING.load(Ordering::Acquire) {
      return false;
   }
   let armed_at = *PICK_ARMED_AT.lock().unwrap_or_else(PoisonError::into_inner);
   let expired = timed_out(armed_at, Instant::now());
   if expired && PICKING.swap(false, Ordering::AcqRel) {
      crate::picked(None);
   }
   !expired
}

/// Whether a pick armed at `armed_at` has timed out by `now`; one with no arm
/// time never does, and a `now` read before the arm is not past it.
fn timed_out(armed_at: Option<Instant>, now: Instant) -> bool {
   armed_at.is_some_and(|at| now.saturating_duration_since(at) >= PICK_TIMEOUT)
}

/// Whether `msg` is an armed pick's: a left press in Discord's main window,
/// which goes to the pick handler at its place in GPUI's logical pixels, its
/// release in the same window, or Esc, which calls the pick off. Either
/// disarms it.
fn take_pick(msg: &Msg) -> bool {
   if matches!(msg.message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
      // A new press owes no earlier pick's release.
      PICK_RELEASE.store(ptr::null_mut(), Ordering::Release);
   }
   match msg.message {
      WM_LBUTTONUP => {
         !msg.hwnd.is_null()
            && PICK_RELEASE
               .compare_exchange(msg.hwnd, ptr::null_mut(), Ordering::AcqRel, Ordering::Acquire)
               .is_ok()
      },
      WM_LBUTTONDOWN | WM_LBUTTONDBLCLK
         if msg.hwnd == MAIN_HWND.load(Ordering::Acquire)
            && pick_armed()
            && PICKING.swap(false, Ordering::AcqRel) =>
      {
         PICK_RELEASE.store(msg.hwnd, Ordering::Release);
         // The low and high words of `lparam` are the signed client
         // coordinates, in the window's physical pixels.
         #[expect(clippy::cast_possible_truncation, reason = "GET_X_LPARAM/GET_Y_LPARAM take the low words")]
         let (x, y) = (f32::from(msg.lparam as i16), f32::from((msg.lparam >> 16) as i16));
         // SAFETY: `msg.hwnd` is Discord's live main window, on its own thread.
         let dpi = unsafe { GetDpiForWindow(msg.hwnd) };
         #[expect(clippy::cast_precision_loss, reason = "a DPI is far below f32's exact range")]
         let scale = if dpi == 0 { 1.0 } else { dpi as f32 / BASE_DPI };
         // One line per pick, so a live run shows the spaces the click
         // went through; GPUI's quads are in the logical one.
         log::info!(
            "pick: click at {x:.0},{y:.0} physical client px, DPI {dpi} (scale {scale:.2}), {:.1},{:.1} logical px",
            x / scale,
            y / scale,
         );
         crate::picked(Some([x / scale, y / scale]));
         true
      },
      WM_KEYDOWN if msg.wparam == VK_ESCAPE && pick_armed() && PICKING.swap(false, Ordering::AcqRel) => {
         crate::picked(None);
         true
      },
      _ => false,
   }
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
   if key == b'X'
      && shortcut.ctrl
      && shortcut.shift
      && !shortcut.alt
      && crate::developer_mode()
   {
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

/// Brings Discord's main window to the front, restoring it when it is
/// minimized or hidden in the tray. Windows only lets it take the foreground
/// when this process may, as after a press on its tray balloon.
pub fn focus_main() {
   let mut hwnd = MAIN_HWND.load(Ordering::Acquire);
   if hwnd.is_null() {
      hwnd = find_discord_hwnd();
   }
   if hwnd.is_null() {
      log::warn!("notify: no Discord window to bring to the front");
      return;
   }
   // SAFETY: `hwnd` is a window of this process; these calls are valid from
   // any thread, and a stale handle only makes them fail.
   let front = unsafe {
      // `SW_RESTORE` only for a minimized window: on a hidden maximized one it
      // would also un-maximize it, which `SW_SHOW` leaves alone.
      if IsIconic(hwnd) != 0 {
         ShowWindow(hwnd, SW_RESTORE);
      } else if IsWindowVisible(hwnd) == 0 {
         ShowWindow(hwnd, SW_SHOW);
      }
      SetForegroundWindow(hwnd) != 0
   };
   if !front {
      log::warn!("notify: Windows refused to bring Discord to the front");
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

#[cfg(test)]
mod tests {
   use super::*;

   /// A message to `hwnd`; the hook reads no more of it than this.
   fn msg(hwnd: usize, message: u32, wparam: usize) -> Msg {
      Msg {
         hwnd: ptr::with_exposed_provenance_mut(hwnd),
         message,
         wparam,
         lparam: 0x0014_000A,
      }
   }

   #[test]
   fn a_pick_times_out_after_its_timeout_only() {
      let at = Instant::now();
      assert!(!timed_out(None, at + PICK_TIMEOUT * 2));
      assert!(!timed_out(Some(at), at));
      assert!(!timed_out(Some(at), at + PICK_TIMEOUT.saturating_sub(Duration::from_millis(1))));
      assert!(timed_out(Some(at), at + PICK_TIMEOUT));
      // Another thread's clock read before the arm is not past it.
      assert!(!timed_out(Some(at + Duration::from_secs(5)), at));
   }

   /// One test for the shared pick state, so no other runs alongside it.
   #[test]
   fn an_armed_pick_takes_one_click_or_esc() {
      // A made-up handle: only compared, and `GetDpiForWindow` answers 0
      // for it, which reads as 96 DPI.
      const MAIN: usize = 0x00F0_C0D0;
      MAIN_HWND.store(ptr::with_exposed_provenance_mut(MAIN), Ordering::Release);

      // Not armed: Discord gets the click.
      pick_click(false);
      assert!(!take_pick(&msg(MAIN, WM_LBUTTONDOWN, 0)));
      assert!(!take_pick(&msg(MAIN, WM_LBUTTONUP, 0)));

      // Armed: a press in another window is not the pick's.
      pick_click(true);
      assert!(!take_pick(&msg(MAIN + 8, WM_LBUTTONDOWN, 0)));
      assert!(pick_armed(), "still armed after a press elsewhere");
      // The press in the main window and its release are taken, once.
      assert!(take_pick(&msg(MAIN, WM_LBUTTONDOWN, 0)));
      assert!(!PICKING.load(Ordering::Acquire), "a pick takes one click");
      assert!(take_pick(&msg(MAIN, WM_LBUTTONUP, 0)));
      assert!(!take_pick(&msg(MAIN, WM_LBUTTONUP, 0)));
      assert!(!take_pick(&msg(MAIN, WM_LBUTTONDOWN, 0)));

      // Esc calls an armed pick off, and only an armed one.
      pick_click(true);
      assert!(take_pick(&msg(MAIN, WM_KEYDOWN, VK_ESCAPE)));
      assert!(!take_pick(&msg(MAIN, WM_KEYDOWN, VK_ESCAPE)));

      // Re-arming restarts the timeout; a pick armed over it ago is off.
      pick_click(true);
      assert!(pick_armed(), "armed just now");
      if let Some(long_ago) = Instant::now().checked_sub(PICK_TIMEOUT + Duration::from_secs(1)) {
         *PICK_ARMED_AT.lock().unwrap_or_else(PoisonError::into_inner) = Some(long_ago);
         assert!(!pick_armed());
         assert!(!PICKING.load(Ordering::Acquire), "a timed-out pick disarms");
         assert!(!take_pick(&msg(MAIN, WM_LBUTTONDOWN, 0)));
      }

      pick_click(false);
      MAIN_HWND.store(ptr::null_mut(), Ordering::Release);
   }
}