//! Targeted invalidation of desktop GPUI entities.

use std::{
   collections::HashSet,
   ffi::c_void,
   mem,
   ptr,
   sync::{
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_sigs::locate::gpui::{
   AppBorrow,
   EntitySlots,
   PostUpdateArg,
   ViewNotify,
};

/// Views kept per kind of [`Target`] (all guilds' tooltips are one kind), so
/// per-message or per-guild captures can't push out the workspace's own.
const MAX_PER_KIND: usize = 64;
const MAX_PENDING: usize = 256;
/// A view not drawn for this long before the latest draw of any view is
/// taken as off screen: notifying only it would redraw nothing.
const STALE: Duration = Duration::from_secs(1);
/// No view drawn for this long: the UI is idle, and an idle GPUI window
/// draws no frame for a notify alone, so one is forced.
const IDLE: Duration = Duration::from_millis(250);
/// How long a notified view gets to draw before a frame is forced, and the
/// forced frame before the watch gives up.
const CHECK: Duration = Duration::from_millis(120);
/// The least gap between two info lines of one [`Diag`].
const DIAG_GAP_MS: u64 = 1000;

/// A diagnostic of normal operation, logged at info level the first time, then
/// at most once per [`DIAG_GAP_MS`], so it shows live without flooding the log.
/// Real failures (such as the watch giving up) log a warning of their own.
pub struct Diag {
   logged: AtomicBool,
   last:   AtomicU64,
}

impl Diag {
   pub const fn new() -> Self {
      Self {
         logged: AtomicBool::new(false),
         last:   AtomicU64::new(0),
      }
   }

   pub fn log(&self, args: std::fmt::Arguments<'_>) {
      if !self.logged.swap(true, Ordering::AcqRel) {
         log::info!("{args}");
         return;
      }
      let now = crate::gpui::now_ms().max(1);
      let last = self.last.load(Ordering::Relaxed);
      if now.saturating_sub(last) >= DIAG_GAP_MS
         && self
            .last
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
      {
         log::info!("{args}");
      }
   }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct EntityId {
   generation: u32,
   idx:        u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
   Messages,
   Members,
   Dms,
   Channels,
   ServerRail,
   ServerTooltip(u64),
   View(usize),
   Settings,
   /// The view the user area's plugin panels draw in.
   UserPanel,
   /// The view a profile's role list lays out in, which its plugin sections
   /// draw in.
   ProfileSections,
   Overlays,
}

/// Work for [`with_app`], handed the live `&mut App`.
pub type Task = Box<dyn FnOnce(*mut c_void) + Send>;

/// A view seen rendering for `target`, last at `drawn`.
struct Registration {
   target: Target,
   id:     EntityId,
   drawn:  Instant,
}

#[derive(Default)]
struct Queue {
   /// Oldest draw first.
   registrations: Vec<Registration>,
   /// The latest draw of any registered view.
   last_draw:     Option<Instant>,
   pending:       HashSet<EntityId>,
   tasks:         Vec<Task>,
   wake_pending:  bool,
   /// Notified views expected to draw, not yet seen drawing.
   kick:          Option<Kick>,
}

/// [`Target::Overlays`] views notified at `at`, one of which a frame should
/// draw by `due`. Only overlays (plugin notices and modals) are watched: they
/// must show now, while any other view that skips a frame is off screen or
/// cached, and forcing a full-window frame for it would only stutter.
struct Kick {
   at:     Instant,
   due:    Instant,
   ids:    HashSet<EntityId>,
   forced: bool,
}

/// A watched view drew `after` its notify.
#[derive(Debug, PartialEq, Eq)]
struct Redrawn {
   after:  Duration,
   forced: bool,
}

/// What the watch does about the outstanding [`Kick`].
#[derive(Debug, PartialEq, Eq)]
enum Check {
   /// Nothing outstanding: a watched view drew.
   Done,
   /// Not due yet: look again after this.
   Wait(Duration),
   /// Nothing drew since the notify this long ago: force a frame.
   Force { waited: Duration },
   /// Even the forced frame drew none of the views: stop, no second force.
   GaveUp { waited: Duration },
}

enum Enqueue {
   Unavailable,
   Coalesced,
   Post,
}

impl Queue {
   #[cfg(test)]
   fn register(&mut self, key: Target, entity: EntityId) {
      self.register_at(key, entity, Instant::now());
   }

   /// Records `entity` drawn for `key` at `now`, moving a known entry to the
   /// back and evicting the oldest of the same kind when that kind is full.
   /// Some when this draw is the one a watched notify was waiting for.
   fn register_at(&mut self, key: Target, entity: EntityId, now: Instant) -> Option<Redrawn> {
      if let Some(at) = self
         .registrations
         .iter()
         .position(|entry| entry.id == entity && entry.target == key)
      {
         self.registrations.remove(at);
      } else {
         let kind = mem::discriminant(&key);
         let mut same = self
            .registrations
            .iter()
            .enumerate()
            .filter(|(_, entry)| mem::discriminant(&entry.target) == kind);
         if let Some((oldest, _)) = same.next()
            && same.count() + 1 >= MAX_PER_KIND
         {
            self.registrations.remove(oldest);
         }
      }
      self.registrations.push(Registration { target: key, id: entity, drawn: now });
      self.last_draw = Some(self.last_draw.map_or(now, |last| last.max(now)));
      if !self
         .kick
         .as_ref()
         .is_some_and(|kick| now >= kick.at && kick.ids.contains(&entity))
      {
         return None;
      }
      let kick = self.kick.take()?;
      Some(Redrawn { after: now.duration_since(kick.at), forced: kick.forced })
   }

   /// Whether no view drew within [`IDLE`] of `now`.
   fn idle(&self, now: Instant) -> bool {
      self
         .last_draw
         .is_none_or(|last| now.saturating_duration_since(last) > IDLE)
   }

   /// Whether any of `ids` draws for [`Target::Overlays`].
   fn has_overlays(&self, ids: &HashSet<EntityId>) -> bool {
      self
         .registrations
         .iter()
         .any(|entry| entry.target == Target::Overlays && ids.contains(&entry.id))
   }

   /// Watches for one of the [`Target::Overlays`] views among `ids`, notified
   /// at `now`, to draw; other ids are dropped (see [`Kick`]). `forced` when a
   /// frame is being forced for them already. True for a new watch, which
   /// the caller hands to [`watch`]; a pending one just takes the ids on.
   fn expect(&mut self, mut ids: HashSet<EntityId>, now: Instant, forced: bool) -> bool {
      ids.retain(|id| {
         self
            .registrations
            .iter()
            .any(|entry| entry.target == Target::Overlays && entry.id == *id)
      });
      if ids.is_empty() {
         return false;
      }
      if let Some(kick) = &mut self.kick {
         kick.ids.extend(ids);
         if forced && !kick.forced {
            kick.forced = true;
            kick.due = now + CHECK;
         }
         return false;
      }
      self.kick = Some(Kick { at: now, due: now + CHECK, ids, forced });
      true
   }

   fn check(&mut self, now: Instant) -> Check {
      let Some(kick) = &mut self.kick else {
         return Check::Done;
      };
      if now < kick.due {
         return Check::Wait(kick.due - now);
      }
      let waited = now.saturating_duration_since(kick.at);
      if kick.forced {
         self.kick = None;
         Check::GaveUp { waited }
      } else {
         kick.forced = true;
         kick.due = now + CHECK;
         Check::Force { waited }
      }
   }

   /// The ids in `batch` drawn within [`STALE`] of the latest draw. GPUI only
   /// redraws a window for a notified view drawn in its last frame.
   fn drawn(&self, batch: &HashSet<EntityId>) -> HashSet<EntityId> {
      let Some(last) = self.last_draw else {
         return HashSet::new();
      };
      self
         .registrations
         .iter()
         .filter(|entry| batch.contains(&entry.id) && last.duration_since(entry.drawn) <= STALE)
         .map(|entry| entry.id)
         .collect()
   }

   fn enqueue(&mut self, targets: &[Target]) -> Enqueue {
      self.enqueue_matching(|target| targets.contains(&target))
   }

   fn enqueue_matching(&mut self, mut matches: impl FnMut(Target) -> bool) -> Enqueue {
      let entities = self
         .registrations
         .iter()
         .filter_map(|entry| matches(entry.target).then_some(entry.id))
         .collect::<HashSet<_>>();
      if entities.is_empty()
         || self.pending.len() + entities.difference(&self.pending).count() > MAX_PENDING
      {
         return Enqueue::Unavailable;
      }
      self.pending.extend(entities);
      if mem::replace(&mut self.wake_pending, true) {
         Enqueue::Coalesced
      } else {
         Enqueue::Post
      }
   }

   fn complete(&mut self) -> bool {
      self.wake_pending = !self.pending.is_empty() || !self.tasks.is_empty();
      self.wake_pending
   }

   fn prune(&mut self, dead: &HashSet<EntityId>) {
      self.registrations.retain(|entry| !dead.contains(&entry.id));
      self.pending.retain(|id| !dead.contains(id));
   }
}

/// Whether a notify that ran reached a view still on screen: one drawn
/// recently that was not found dead.
fn reached_drawn(notified: bool, drawn: &HashSet<EntityId>, dead: &HashSet<EntityId>) -> bool {
   notified && drawn.difference(dead).next().is_some()
}

fn remove_dead(
   batch: &mut HashSet<EntityId>,
   mut live: impl FnMut(EntityId) -> bool,
) -> HashSet<EntityId> {
   batch.extract_if(|&id| !live(id)).collect()
}

type Notify = unsafe extern "C" fn(*mut c_void, u32, u32);
type Update = unsafe extern "C" fn(*mut c_void);
type StrongDrop = unsafe extern "C" fn(*const *mut usize);

struct Layout {
   view:          ViewNotify,
   app:           AppBorrow,
   notify:        Notify,
   finish_update: Update,
   post_update:   Update,
   strong_drop:   StrongDrop,
}

static LAYOUT: OnceLock<Layout> = OnceLock::new();
static QUEUE: OnceLock<Mutex<Queue>> = OnceLock::new();
static APP: OnceLock<App> = OnceLock::new();
static WAKE: OnceLock<transport::Wake> = OnceLock::new();

pub fn install(
   image: &phoenix_hook::image::Image<'static>,
   ix: &crate::located::LazyIndex<'_>,
) -> crate::health::Outcome {
   #[cfg(not(target_os = "linux"))]
   let _ = image;
   let found = crate::located::VIEW_NOTIFY
      .get(ix)
      .and_then(|view| crate::located::APP_BORROW.get(ix).map(|app| (view, app)));
   let (view, app) = match found {
      Ok(found) => found,
      Err(err) => {
         log::warn!("targeted GPUI redraw: {err}");
         return crate::health::Outcome::Failed(err);
      },
   };
   // SAFETY: the locators check the native argument setup for the notification,
   // App update routines, and the last-strong-reference drop.
   let layout = unsafe {
      Layout {
         view,
         app,
         notify: mem::transmute::<usize, Notify>(view.notify),
         finish_update: mem::transmute::<usize, Update>(app.finish_update),
         post_update: mem::transmute::<usize, Update>(app.post_update),
         strong_drop: mem::transmute::<usize, StrongDrop>(app.strong_drop),
      }
   };
   let _ = LAYOUT.set(layout);
   #[cfg(target_os = "linux")]
   if let Err(why) = transport::install(image, ix) {
      return crate::health::Outcome::Degraded(format!("no calloop wake: {why}"));
   }
   crate::health::Outcome::Installed
}

pub fn available() -> bool {
   LAYOUT.get().is_some()
}

/// The composer render's Window argument index, its Context the next.
pub fn composer_window() -> Option<usize> {
   LAYOUT.get().map(|layout| layout.view.composer_window)
}

fn queue() -> MutexGuard<'static, Queue> {
   QUEUE
      .get_or_init(Mutex::default)
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
}

/// # Safety
///
/// Called on GPUI's UI thread with a live Window, or null.
pub unsafe fn read_current_view(window: *mut c_void) -> Option<EntityId> {
   let view = &LAYOUT.get()?.view;
   if window.is_null() {
      return None;
   }
   // SAFETY: the locator checked both Vec fields on this live, UI-owned Window.
   let (ptr, len) = unsafe {
      (
         window
            .cast::<*const EntityId>()
            .byte_add(view.entity_stack_ptr)
            .read(),
         window
            .cast::<usize>()
            .byte_add(view.entity_stack_len)
            .read(),
      )
   };
   if ptr.is_null() || len > isize::MAX as usize / size_of::<EntityId>() {
      return None;
   }
   let last = len.checked_sub(1)?;
   // SAFETY: last is within the initialized render stack on this UI thread.
   Some(unsafe { ptr.add(last).read() })
}

struct App {
   // One Weak count keeps the allocation header live after App teardown.
   cell:   usize,
   thread: std::thread::ThreadId,
}

/// # Safety
///
/// Called with a live App inside GPUI's UI-thread render, or null.
pub unsafe fn observe_app(app: *mut c_void) {
   let Some(layout) = LAYOUT.get() else { return };
   if APP.get().is_some() || app.is_null() {
      return;
   }
   let fields = &layout.app;
   // SAFETY: App::this is a Weak on this live App. Check its empty sentinel
   // and its provenance against the inline App in the Rc allocation.
   let cell = unsafe { app.cast::<*mut usize>().byte_add(fields.app_this).read() };
   if cell.is_null()
      || cell.addr() == usize::MAX
      || cell.wrapping_byte_add(fields.app_ptr).cast::<c_void>() != app
   {
      return;
   }
   // SAFETY: App::this keeps the header live, and all Rc owners are UI-thread
   // local. The live App passed in belongs to this exact allocation.
   let weak = unsafe {
      if cell.read() == 0 {
         return;
      }
      let weak = cell.add(1);
      let Some(count) = weak.read().checked_add(1) else {
         return;
      };
      weak.write(count);
      weak
   };
   if APP
      .set(App {
         cell:   cell.expose_provenance(),
         thread: std::thread::current().id(),
      })
      .is_err()
   {
      // SAFETY: the active render still owns the App while we release this count.
      unsafe { weak.write(weak.read() - 1) };
   } else {
      #[cfg(not(target_os = "linux"))]
      if let Some(wake) = transport::Wake::new() {
         let _ = WAKE.set(wake);
      }
   }
}

/// The live `App`, on GPUI's UI thread only, for builders that take one
/// where Discord's own call doesn't hand it over (a `Div`'s layout). `None`
/// elsewhere, before the first render, or once it is going away.
pub fn ui_app() -> Option<*mut c_void> {
   let layout = LAYOUT.get()?;
   let app = APP.get()?;
   if std::thread::current().id() != app.thread {
      return None;
   }
   let cell = ptr::with_exposed_provenance_mut::<usize>(app.cell);
   let fields = &layout.app;
   // SAFETY: on the UI thread, where our Weak count keeps the header live;
   // the App is read only while its strong count says it lives.
   unsafe {
      let count = cell.read();
      if count == 0 || count == usize::MAX || cell.byte_add(fields.quitting).cast::<u8>().read() != 0 {
         return None;
      }
      Some(cell.byte_add(fields.app_ptr).cast::<c_void>())
   }
}

pub fn register(target: Target, entity: EntityId) {
   static DRAWN: Diag = Diag::new();
   if APP.get().is_some()
      && let Some(redrawn) = queue().register_at(target, entity, Instant::now())
   {
      DRAWN.log(format_args!(
         "redraw: overlays frame drawn {}ms after the notify{}",
         redrawn.after.as_millis(),
         if redrawn.forced { " (forced)" } else { "" }
      ));
   }
}

/// Forces a full-window frame (an expensive re-render of every Discord
/// window), counted as the `redraw forced frame` perf row.
pub fn force_frame() {
   let _span = phoenix_runtime::perf_span!("redraw forced frame");
   crate::accessories::invalidate_discord_windows();
}

/// The least gap between two full-window invalidations [`overlays_changed`]
/// asks for.
const FULL_GAP: Duration = Duration::from_millis(100);
/// How long a window shown again gets before a deferred invalidation, so it
/// is visible (and drawable) when the forced update lands.
const SHOWN_SETTLE: Duration = Duration::from_millis(50);

/// When [`overlays_changed`] forces a full-window frame: at most once per
/// [`FULL_GAP`], and while Discord's main window is minimized or hidden only
/// once it is shown again.
#[derive(Debug, Default)]
struct FullGate {
   last:     Option<Instant>,
   deferred: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum FullStep {
   Now,
   /// Coalesced into the invalidation due after this.
   After(Duration),
   /// The window is not showing: one invalidation is owed once it is.
   Defer,
}

impl FullGate {
   /// An overlay change at `now`, with the main window `shown` or not.
   fn request(&mut self, now: Instant, shown: bool) -> FullStep {
      if !shown {
         self.deferred = true;
         return FullStep::Defer;
      }
      match self.last.map(|last| now.saturating_duration_since(last)) {
         Some(since) if since < FULL_GAP => FullStep::After(FULL_GAP - since),
         _ => FullStep::Now,
      }
   }

   fn fired(&mut self, now: Instant) {
      self.last = Some(now);
      self.deferred = false;
   }

   /// The main window was shown: whether an invalidation is owed. Takes it.
   const fn shown(&mut self) -> bool {
      mem::replace(&mut self.deferred, false)
   }
}

enum FullMsg {
   Changed,
   Shown,
}

/// Mirrors [`FullGate::deferred`] for [`main_window_shown`], which runs in
/// Discord's window procedure on every show, activation and resize.
static FULL_DEFERRED: AtomicBool = AtomicBool::new(false);
/// Set where [`nudge_check`]'s worker found the main window hidden: the
/// proof check of that change is owed to its show, which
/// [`main_window_shown`] hands the [`overlays_changed`] worker.
static NUDGE_OWED: AtomicBool = AtomicBool::new(false);
static FULL: OnceLock<Option<mpsc::Sender<FullMsg>>> = OnceLock::new();

/// How many times in a row an owed step looks at the window again after
/// noting the debt, should it keep showing and hiding under it.
const OWED_RECHECKS: u32 = 3;

/// Whether Discord's main window is showing (not minimized or hidden), true
/// when that can't be told.
fn main_shown() -> bool {
   phoenix_ui_desktop::main_window_shown().unwrap_or(true)
}

/// From Discord's window procedure: the main window was shown, restored or
/// activated. Only two flag reads unless an invalidation or a check is owed.
/// `SeqCst`, as the workers' stores of the flags before they look at the
/// window again: a show either finds a flag set or is seen by that look.
fn main_window_shown() {
   if (FULL_DEFERRED.load(Ordering::SeqCst) || NUDGE_OWED.load(Ordering::SeqCst))
      && let Some(Some(tx)) = FULL.get()
   {
      let _ = tx.send(FullMsg::Shown);
   }
}

/// Overlay content changed (a notice came or went, a view or page opened,
/// changed or closed, a modal opened, the pick highlight moved): the
/// targeted notify of the Workspace, and one coalesced full-window
/// invalidation on top, deferred while the main window is minimized or
/// hidden. Never from a timer or an idle watch, which stutters.
pub fn overlays_changed() {
   static FIRED: Diag = Diag::new();
   crate::modal::refresh_overlays();
   let worker = FULL.get_or_init(|| {
      phoenix_ui_desktop::set_on_shown(main_window_shown);
      let (tx, rx) = mpsc::channel::<FullMsg>();
      std::thread::Builder::new()
         .name("fourcord-overlays-full".to_owned())
         .spawn(move || {
            let mut gate = FullGate::default();
            while let Ok(msg) = rx.recv() {
               let mut retarget = false;
               if matches!(msg, FullMsg::Shown) {
                  let check = NUDGE_OWED.swap(false, Ordering::SeqCst);
                  if !gate.shown() {
                     if check {
                        // Only the proof check is owed: no full invalidate.
                        std::thread::sleep(SHOWN_SETTLE);
                        nudge_check();
                     }
                     continue;
                  }
                  FULL_DEFERRED.store(false, Ordering::SeqCst);
                  std::thread::sleep(SHOWN_SETTLE);
                  retarget = true;
               }
               let mut rechecks = 0;
               loop {
                  match gate.request(Instant::now(), main_shown()) {
                     FullStep::Now => break,
                     FullStep::After(wait) => std::thread::sleep(wait),
                     FullStep::Defer => {
                        FULL_DEFERRED.store(true, Ordering::SeqCst);
                        // A show between `main_shown` above and that store
                        // found the flag clear and sent nothing: look again,
                        // and take the debt back where it shows now. Only
                        // this worker clears the flag, so it is still set.
                        if rechecks < OWED_RECHECKS && main_shown() {
                           rechecks += 1;
                           FULL_DEFERRED.store(false, Ordering::SeqCst);
                           let _ = gate.shown();
                           std::thread::sleep(SHOWN_SETTLE);
                           retarget = true;
                           continue;
                        }
                        FIRED.log(format_args!(
                           "redraw: overlays changed while Discord's window is hidden or \
                            minimized; full-window invalidate deferred until it is shown"
                        ));
                        break;
                     },
                  }
               }
               if FULL_DEFERRED.load(Ordering::Acquire) {
                  continue;
               }
               // Requests that came in while waiting share this one.
               while rx.try_recv().is_ok() {}
               gate.fired(Instant::now());
               FIRED.log(format_args!(
                  "redraw: overlays changed, full-window invalidate{}",
                  if retarget { " (deferred, window shown again)" } else { "" }
               ));
               if retarget {
                  // A notify sent while hidden may have reached no frame.
                  crate::modal::refresh_overlays();
               }
               force_frame();
               if retarget {
                  // The change owed since the window was hidden gets its
                  // proof check now that it can draw.
                  nudge_check();
               }
            }
         })
         .ok()
         .map(|_| tx)
   });
   if worker.as_ref().is_none_or(|tx| tx.send(FullMsg::Changed).is_err()) {
      force_frame();
   }
   nudge_check();
}

/// How long an overlay change waits for a Workspace overlays frame before
/// the theme nudge, and the nudge for its own frame before that is logged.
const NUDGE_AFTER: Duration = Duration::from_millis(150);
/// The least gap between two theme nudges.
const NUDGE_GAP: Duration = Duration::from_millis(250);

/// Workspace `render_overlays` runs on the main window so far: the proof an
/// overlays frame was drawn.
static OVERLAYS_FRAMES: AtomicU64 = AtomicU64::new(0);

/// From the main window's Workspace `render_overlays`: an overlays frame is
/// being drawn. One atomic add per frame.
pub fn overlays_drawn() {
   OVERLAYS_FRAMES.fetch_add(1, Ordering::AcqRel);
}

/// What the check [`NUDGE_AFTER`] after an overlay change does.
#[derive(Debug, PartialEq, Eq)]
enum NudgeStep {
   /// An overlays frame was drawn since the change.
   Drawn,
   /// The main window is not showing; [`NUDGE_OWED`] owes the check its show.
   Hidden,
   /// A nudge ran within [`NUDGE_GAP`]: its repaint covers this change too.
   Coalesced,
   Nudge,
}

/// Whether an undrawn overlay change gets the theme nudge: only when no
/// overlays frame came, the window shows, and none ran within [`NUDGE_GAP`].
#[derive(Debug, Default)]
struct NudgeGate {
   last: Option<Instant>,
}

impl NudgeGate {
   /// The check of one change at `now`: `drawn` when an overlays frame came
   /// since it, `shown` when Discord's main window is showing.
   fn decide(&mut self, now: Instant, drawn: bool, shown: bool) -> NudgeStep {
      if drawn {
         return NudgeStep::Drawn;
      }
      if !shown {
         return NudgeStep::Hidden;
      }
      // A clock read before the last nudge (another thread's) is within it.
      if self
         .last
         .is_some_and(|last| now.saturating_duration_since(last) < NUDGE_GAP)
      {
         return NudgeStep::Coalesced;
      }
      self.last = Some(now);
      NudgeStep::Nudge
   }
}

/// An overlay change at `at`, when [`OVERLAYS_FRAMES`] was `frames`.
struct Change {
   at:     Instant,
   frames: u64,
}

static NUDGE: OnceLock<Option<mpsc::Sender<Change>>> = OnceLock::new();

/// Checks [`NUDGE_AFTER`] after an overlay change that an overlays frame
/// was drawn; if none was, runs one theme nudge (see [`nudge_theme`]). Only
/// for the overlay events [`overlays_changed`] takes, never a timer or an
/// animation tick: the nudge re-renders every cached view like a color edit.
fn nudge_check() {
   static NUDGED: Diag = Diag::new();
   static AFTER: Diag = Diag::new();
   static NO_THEME: Diag = Diag::new();
   let change = Change {
      at:     Instant::now(),
      frames: OVERLAYS_FRAMES.load(Ordering::Acquire),
   };
   let worker = NUDGE.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<Change>();
      std::thread::Builder::new()
         .name("fourcord-overlays-nudge".to_owned())
         .spawn(move || {
            let mut gate = NudgeGate::default();
            while let Ok(change) = rx.recv() {
               if let Some(left) =
                  (change.at + NUDGE_AFTER).checked_duration_since(Instant::now())
               {
                  std::thread::sleep(left);
               }
               let drawn = OVERLAYS_FRAMES.load(Ordering::Acquire) != change.frames;
               let mut step = gate.decide(Instant::now(), drawn, main_shown());
               if step == NudgeStep::Hidden {
                  NUDGE_OWED.store(true, Ordering::SeqCst);
                  // A show between `main_shown` above and that store found
                  // nothing owed and sent nothing: look again, and take the
                  // check back where it shows now (unless the show's worker
                  // already took it, which runs it then).
                  if !main_shown() || !NUDGE_OWED.swap(false, Ordering::SeqCst) {
                     continue;
                  }
                  let drawn = OVERLAYS_FRAMES.load(Ordering::Acquire) != change.frames;
                  step = gate.decide(Instant::now(), drawn, true);
               }
               if step != NudgeStep::Nudge {
                  continue;
               }
               let before = OVERLAYS_FRAMES.load(Ordering::Acquire);
               if !nudge_theme() {
                  NO_THEME.log(format_args!(
                     "redraw: overlays not drawn {}ms after the change; no theme nudge (no \
                      ManaTheme captured yet or no UI-thread transport)",
                     NUDGE_AFTER.as_millis()
                  ));
                  continue;
               }
               NUDGED.log(format_args!(
                  "redraw: overlays not drawn {}ms after the change, nudged the theme to repaint",
                  NUDGE_AFTER.as_millis()
               ));
               std::thread::sleep(NUDGE_AFTER);
               let arrived = OVERLAYS_FRAMES.load(Ordering::Acquire) != before;
               AFTER.log(format_args!(
                  "redraw: after the theme nudge the overlays frame {} within {}ms",
                  if arrived { "arrived" } else { "still did not arrive" },
                  NUDGE_AFTER.as_millis()
               ));
               // The overlays render's own flush puts the exact table back;
               // where none ran, this one does (a no-op once it has).
               let _ = with_app(Box::new(|app| {
                  // SAFETY: `with_app` runs this on GPUI's UI thread with the
                  // live `&mut App`, inside an update as a listener runs.
                  unsafe { crate::mana_theme::flush_pending(app) };
               }));
            }
         })
         .ok()
         .map(|_| tx)
   });
   if let Some(tx) = worker {
      let _ = tx.send(change);
   }
}

/// The repaint a color edit makes: the one-bit-off color table goes in now
/// on the UI thread (`set_global` + `sync_theme` + `sync_pool`), and the
/// next flush installs the exact table again. False when it can't run.
fn nudge_theme() -> bool {
   crate::mana_theme::nudge_repaint()
      && with_app(Box::new(|app| {
         // SAFETY: `with_app` runs this on GPUI's UI thread with the live
         // `&mut App`, inside an update as a listener runs, where the flush
         // may set the theme global as it does from a render.
         unsafe { crate::mana_theme::flush_pending(app) };
      }))
}

/// Forces a frame when a watched overlays notify drew nothing within
/// [`CHECK`], on one thread shared by every watch: GPUI marks a notified
/// window dirty, but an idle one may wait for input before it draws. Forces
/// at most once per watch.
fn watch() {
   static FORCED: Diag = Diag::new();
   static GAVE_UP: AtomicBool = AtomicBool::new(false);
   static WORKER: OnceLock<Option<mpsc::Sender<()>>> = OnceLock::new();
   let worker = WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<()>();
      std::thread::Builder::new()
         .name("fourcord-redraw-watch".to_owned())
         .spawn(move || {
            while rx.recv().is_ok() {
               let mut wait = CHECK;
               loop {
                  std::thread::sleep(wait);
                  let check = queue().check(Instant::now());
                  match check {
                     Check::Done => break,
                     Check::Wait(left) => wait = left,
                     Check::Force { waited } => {
                        FORCED.log(format_args!(
                           "redraw: overlays not drawn {}ms after a notify, wake requested via \
                            a forced frame",
                           waited.as_millis()
                        ));
                        force_frame();
                        wait = CHECK;
                     },
                     Check::GaveUp { waited } => {
                        let millis = waited.as_millis();
                        if GAVE_UP.swap(true, Ordering::Relaxed) {
                           log::debug!(
                              "redraw: a forced frame still drew no overlays view {millis}ms on"
                           );
                        } else {
                           log::warn!(
                              "redraw: a forced frame still drew no overlays view {millis}ms on; \
                               not forcing again (logged once)"
                           );
                        }
                        break;
                     },
                  }
               }
            }
         })
         .ok()
         .map(|_| tx)
   });
   if worker.as_ref().is_none_or(|tx| tx.send(()).is_err()) {
      force_frame();
   }
}

pub fn invalidate(targets: &[Target]) -> bool {
   invalidate_with(|queue| queue.enqueue(targets))
}

fn invalidate_with(enqueue: impl FnOnce(&mut Queue) -> Enqueue) -> bool {
   let Some(wake) = WAKE.get() else { return false };
   let mut queue = queue();
   match enqueue(&mut queue) {
      Enqueue::Unavailable => false,
      Enqueue::Coalesced => true,
      Enqueue::Post => post(wake, &mut queue),
   }
}

pub fn invalidate_or_fallback(targets: &[Target]) {
   if !invalidate(targets) {
      force_frame();
   }
}

/// # Safety
///
/// Called on GPUI's UI thread with the live Window of the current render, or null.
pub unsafe fn capture(target: Target, window: *mut c_void) {
   // SAFETY: the caller supplies the active Window on its UI thread.
   if let Some(entity) = unsafe { read_current_view(window) } {
      register(target, entity);
   }
}

/// Registers the view a render's `Context<V>` belongs to, whose entity id
/// follows the App pointer (as `read_state::mark_read` reads it). Unlike
/// [`capture`], this doesn't depend on what tops the Window's rendered-view
/// stack when the render runs, and is checked live before it is kept.
///
/// # Safety
///
/// Called on GPUI's UI thread inside the render that owns `cx`, a live
/// `Context<V>` holding the live `app`, or either null.
pub unsafe fn capture_context(target: Target, app: *mut c_void, cx: *const c_void) {
   static SEEN: AtomicBool = AtomicBool::new(false);
   if app.is_null() || cx.is_null() {
      return;
   }
   // SAFETY: a `Context` is the App pointer followed by its entity's
   // `WeakEntity`, whose first 8 bytes are the `EntityId`; `cx` is live for
   // this render.
   let id = unsafe { cx.cast::<usize>().add(1).cast::<EntityId>() };
   // SAFETY: `app` is this render's live App on its UI thread; the slot read
   // is bounds- and generation-checked against the located entity map.
   if !unsafe { is_entity_live(app, id) } {
      return;
   }
   // SAFETY: checked live above; `EntityId` is plain words.
   let entity = unsafe { id.read() };
   if !SEEN.swap(true, Ordering::Relaxed) {
      log::info!("redraw: {target:?} view learned from its render context: {entity:?} (logged once)");
   }
   register(target, entity);
}

/// Runs `task` with the live `&mut App` on GPUI's UI thread, inside an
/// update the way a listener runs. False, with `task` dropped unrun, before
/// Discord has drawn a chat bar or where this build has no transport.
pub fn with_app(task: Task) -> bool {
   let (Some(_), Some(wake)) = (APP.get(), WAKE.get()) else {
      return false;
   };
   let mut queue = queue();
   queue.tasks.push(task);
   mem::replace(&mut queue.wake_pending, true) || post(wake, &mut queue)
}

fn post(wake: &transport::Wake, queue: &mut Queue) -> bool {
   if wake.post() {
      true
   } else {
      queue.pending.clear();
      queue.tasks.clear();
      queue.wake_pending = false;
      false
   }
}

enum Borrow {
   Ready(AppGuard),
   Busy,
   Gone,
}

struct AppGuard {
   layout: &'static Layout,
   cell:   *mut usize,
   app:    *mut c_void,
}

impl AppGuard {
   const fn acquire(layout: &'static Layout, app: &App) -> Borrow {
      let cell = ptr::with_exposed_provenance_mut::<usize>(app.cell);
      let fields = &layout.app;
      // SAFETY: drain runs on GPUI's UI thread. Our Weak count keeps the
      // allocation header live. Read App fields only with a live strong count
      // and take the exclusive borrow before calling any host function.
      unsafe {
         let strong = cell;
         let count = strong.read();
         if count == 0 || count == usize::MAX {
            return Borrow::Gone;
         }
         let flag = cell.byte_add(fields.borrow_flag).cast::<isize>();
         if flag.read() != 0 {
            return Borrow::Busy;
         }
         let app = cell.byte_add(fields.app_ptr).cast::<c_void>();
         if cell.byte_add(fields.quitting).cast::<u8>().read() != 0 {
            return Borrow::Gone;
         }
         strong.write(count + 1);
         flag.write(-1);
         Borrow::Ready(Self { layout, cell, app })
      }
   }

   fn notify(&self, mut entities: HashSet<EntityId>) -> (HashSet<EntityId>, bool) {
      let layout = self.layout;
      let dead = remove_dead(&mut entities, |id| {
         // SAFETY: the guard keeps App alive and exclusively borrowed on the UI
         // thread, with the entity slot layout verified in GPUI.
         unsafe { is_live(self.app, &layout.app.entities, id) }
      });
      if entities.is_empty() {
         return (dead, false);
      }
      let notified = self.update(|app| {
         for id in entities {
            // SAFETY: `app` is this guard's App, inside its update.
            unsafe { (layout.notify)(app, id.generation, id.idx) };
         }
      });
      (dead, notified)
   }

   /// Runs `body` inside an App update and flushes its effects the way
   /// `App::update` does. False when the update depth would overflow.
   fn update(&self, body: impl FnOnce(*mut c_void)) -> bool {
      let layout = self.layout;
      // SAFETY: the guard keeps App alive and exclusively borrowed on the UI
      // thread, with the exact update-depth field and calls verified in GPUI.
      unsafe {
         let depth = self.app.cast::<usize>().byte_add(layout.app.update_depth);
         let Some(next) = depth.read().checked_add(1) else {
            return false;
         };
         depth.write(next);
         body(self.app);
         (layout.finish_update)(self.app);
         let arg = match layout.app.post_update_arg {
            PostUpdateArg::App => self.app,
            PostUpdateArg::AppThis => {
               self
                  .app
                  .byte_add(layout.app.app_this)
                  .cast::<*mut c_void>()
                  .read()
            },
         };
         (layout.post_update)(arg);
      }
      true
   }
}

impl Drop for AppGuard {
   fn drop(&mut self) {
      let fields = &self.layout.app;
      // SAFETY: this guard owns the borrow flag and one strong count. Native
      // drop_slow takes the address of an Rc pointer whose count reached zero.
      unsafe {
         self
            .cell
            .byte_add(fields.borrow_flag)
            .cast::<isize>()
            .write(0);
         let strong = self.cell;
         let count = strong.read() - 1;
         strong.write(count);
         if count == 0 {
            (self.layout.strong_drop)(&raw const self.cell);
         }
      }
   }
}

/// Whether the entity whose id `id` points at is still in `app`'s map.
///
/// # Safety
///
/// `app` is the live App on the UI thread and `id` points at an `EntityId`.
pub unsafe fn is_entity_live(app: *mut c_void, id: *const EntityId) -> bool {
   let Some(layout) = LAYOUT.get() else {
      return false;
   };
   // SAFETY: the caller's App and id, with the slot layout verified in GPUI.
   unsafe { is_live(app, &layout.app.entities, id.read()) }
}

/// # Safety
///
/// App is exclusively borrowed on the UI thread, with a located slot layout.
const unsafe fn is_live(app: *mut c_void, slots: &EntitySlots, id: EntityId) -> bool {
   let idx = id.idx as usize;
   // SAFETY: only read the slot if it is in the initialized part of this map.
   unsafe {
      let map = app.cast::<usize>().byte_add(slots.app_entities);
      if idx >= map.byte_add(slots.len).read() {
         return false;
      }
      let ptr = map.byte_add(slots.ptr).cast::<*const u8>().read();
      let Some(offset) = idx.checked_mul(slots.stride) else {
         return false;
      };
      if ptr.is_null() || offset > isize::MAX as usize - slots.stride {
         return false;
      }
      let slot = ptr.add(offset);
      slot.add(slots.vacant).read() & slots.vacant_mask == 0
         && slot.add(slots.generation).cast::<u32>().read_unaligned() == id.generation
   }
}

fn drain() {
   let (Some(layout), Some(app), Some(wake)) = (LAYOUT.get(), APP.get(), WAKE.get()) else {
      return;
   };
   if app.thread != std::thread::current().id() {
      return;
   }

   {
      let mut queue = queue();
      if queue.pending.is_empty() && queue.tasks.is_empty() {
         queue.wake_pending = false;
         drop(queue);
         return;
      }
      drop(queue);
   }
   let fallback = match AppGuard::acquire(layout, app) {
      Borrow::Ready(app) => {
         // GPUI callbacks can enqueue new work while effects are flushed.
         let tasks = mem::take(&mut queue().tasks);
         if !tasks.is_empty() {
            app.update(|cx| {
               for task in tasks {
                  let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| task(cx)));
               }
            });
         }
         let (batch, drawn, overlays) = {
            let mut queue = queue();
            let batch = mem::take(&mut queue.pending);
            let drawn = queue.drawn(&batch);
            let overlays = queue.has_overlays(&batch);
            drop(queue);
            (batch, drawn, overlays)
         };
         let redraws = !batch.is_empty();
         let count = batch.len();
         let (dead, notified) = app.notify(batch);
         drop(app);
         let now = Instant::now();
         let mut queue = queue();
         queue.prune(&dead);
         let reached = reached_drawn(notified, &drawn, &dead);
         // A notify alone draws nothing on an idle window, however recently
         // the view drew in its last frame. Overlays (notices, modals) must
         // show now: force a frame on an idle UI, and watch for a draw
         // otherwise. Any other view is left to the notify: it skips frames
         // when off screen or cached, and forcing full-window frames for it
         // only stutters. `!reached` keeps the fallback that predates the
         // watch, for every kind: no notified view drew within STALE, so GPUI
         // draws nothing for the notify at all (e.g. a cached view, which our
         // render capture never sees) and only a full frame updates it.
         let idle = overlays && queue.idle(now);
         let watched = redraws
            && reached
            && overlays
            && queue.expect(drawn.difference(&dead).copied().collect(), now, idle);
         let post_failed = queue.complete() && !post(wake, &mut queue);
         drop(queue);
         if redraws && overlays {
            static NOTIFIED: Diag = Diag::new();
            NOTIFIED.log(format_args!(
               "redraw: notified {count} view(s) incl. overlays, {} dead; wake requested via {}",
               dead.len(),
               if !reached {
                  "a forced frame (no recently drawn view reached)"
               } else if idle {
                  "notify + a forced frame (idle UI)"
               } else {
                  "notify, watched for a frame"
               }
            ));
         }
         if watched {
            watch();
         }
         post_failed || redraws && (!reached || idle)
      },
      Borrow::Busy => {
         if wake.retry() {
            false
         } else {
            !post(wake, &mut queue())
         }
      },
      Borrow::Gone => {
         *queue() = Queue::default();
         true
      },
   };
   if fallback {
      force_frame();
   }
}

#[cfg(windows)]
mod transport {
   use super::{
      c_void,
      drain,
      ptr,
   };

   pub(super) struct Wake(isize);

   const HWND_MESSAGE: isize = -3;
   const WM_FOURCORD_NOTIFY: u32 = 0x0400 + 0x42;
   const WM_TIMER: u32 = 0x0113;
   const RETRY_TIMER: usize = 1;
   const RETRY_MS: u32 = 10;

   #[repr(C)]
   struct WindowClass {
      style:        u32,
      proc:         unsafe extern "system" fn(isize, u32, usize, isize) -> isize,
      class_extra:  i32,
      window_extra: i32,
      instance:     *mut c_void,
      icon:         isize,
      cursor:       isize,
      background:   isize,
      menu:         *const u16,
      name:         *const u16,
   }

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn GetModuleHandleW(name: *const u16) -> *mut c_void;
   }

   #[link(name = "user32")]
   unsafe extern "system" {
      fn RegisterClassW(class: *const WindowClass) -> u16;
      fn CreateWindowExW(
         ex_style: u32,
         class: *const u16,
         name: *const u16,
         style: u32,
         x: i32,
         y: i32,
         width: i32,
         height: i32,
         parent: isize,
         menu: isize,
         instance: *mut c_void,
         param: *const c_void,
      ) -> isize;
      fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
      fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
      fn SetTimer(
         hwnd: isize,
         id: usize,
         elapsed: u32,
         proc: Option<unsafe extern "system" fn(isize, u32, usize, u32)>,
      ) -> usize;
      fn KillTimer(hwnd: isize, id: usize) -> i32;
   }

   fn create_wake_window() -> isize {
      // SAFETY: null selects the executable instance in this process.
      let instance = unsafe { GetModuleHandleW(ptr::null()) };
      let name = "FourCordRedraw\0".encode_utf16().collect::<Vec<_>>();
      let class = WindowClass {
         style: 0,
         proc: window_proc,
         class_extra: 0,
         window_extra: 0,
         instance,
         icon: 0,
         cursor: 0,
         background: 0,
         menu: ptr::null(),
         name: name.as_ptr(),
      };
      // SAFETY: Win32 copies the class name during registration. The callback
      // is static, and HWND_MESSAGE binds the new window to this UI thread.
      unsafe {
         let atom = RegisterClassW(&raw const class);
         if atom == 0 {
            return 0;
         }
         CreateWindowExW(
            0,
            name.as_ptr(),
            ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            0,
            instance,
            ptr::null(),
         )
      }
   }

   impl Wake {
      pub(super) fn new() -> Option<Self> {
         let hwnd = create_wake_window();
         (hwnd != 0).then_some(Self(hwnd))
      }

      pub(super) fn post(&self) -> bool {
         // SAFETY: PostMessage takes a cross-thread HWND and queues the callback.
         (unsafe { PostMessageW(self.0, WM_FOURCORD_NOTIFY, 0, 0) }) != 0
      }

      pub(super) fn retry(&self) -> bool {
         // SAFETY: the window and its timer belong to the calling UI thread.
         (unsafe { SetTimer(self.0, RETRY_TIMER, RETRY_MS, None) }) != 0
      }
   }

   unsafe extern "system" fn window_proc(
      hwnd: isize,
      msg: u32,
      wparam: usize,
      lparam: isize,
   ) -> isize {
      if super::WAKE.get().is_some_and(|wake| wake.0 == hwnd) {
         if msg == WM_FOURCORD_NOTIFY {
            drain();
            return 0;
         }
         if msg == WM_TIMER && wparam == RETRY_TIMER {
            // SAFETY: this callback runs on the HWND's thread for its own timer.
            unsafe { KillTimer(hwnd, RETRY_TIMER) };
            drain();
            return 0;
         }
      }
      // SAFETY: Win32 supplied the arguments to this window's procedure.
      unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
   }
}

#[cfg(target_os = "macos")]
mod transport {
   use super::{
      c_void,
      drain,
      ptr,
   };

   unsafe extern "C" {
      static _dispatch_main_q: u8;
      fn dispatch_async_f(queue: *const u8, ctx: *mut c_void, callback: extern "C" fn(*mut c_void));
      fn dispatch_after_f(
         when: u64,
         queue: *const u8,
         ctx: *mut c_void,
         callback: extern "C" fn(*mut c_void),
      );
      fn dispatch_time(when: u64, delta: i64) -> u64;
   }

   pub(super) struct Wake(usize);

   impl Wake {
      pub(super) fn new() -> Option<Self> {
         // SAFETY: libdispatch provides the process-wide main queue.
         unsafe {
            (libc::pthread_main_np() != 0)
               .then_some(Self((&raw const _dispatch_main_q).expose_provenance()))
         }
      }

      pub(super) fn post(&self) -> bool {
         // SAFETY: libdispatch owns the main queue and the callback needs no context.
         unsafe {
            dispatch_async_f(
               ptr::with_exposed_provenance(self.0),
               ptr::null_mut(),
               callback,
            );
         }
         true
      }

      pub(super) fn retry(&self) -> bool {
         // SAFETY: the deadline and main queue are supplied by libdispatch.
         unsafe {
            dispatch_after_f(
               dispatch_time(0, 10_000_000),
               ptr::with_exposed_provenance(self.0),
               ptr::null_mut(),
               callback,
            );
         }
         true
      }
   }

   extern "C" fn callback(_: *mut c_void) {
      drain();
   }
}

#[cfg(target_os = "linux")]
mod transport {
   use std::{
      os::fd::{
         AsRawFd,
         FromRawFd,
         OwnedFd,
         RawFd,
      },
      sync::OnceLock,
   };

   use phoenix_hook::image::Image;
   use phoenix_sigs::locate::gpui::LinuxEventLoop;

   use super::{
      APP,
      WAKE,
      c_void,
      drain,
      mem,
   };

   // calloop's Result is returned through rdi; the LoopData pointer is in rsi.
   type Dispatch =
      unsafe extern "C" fn(*mut c_void, *const c_void, u64, u32, *mut c_void) -> *mut c_void;

   static ORIGINAL: OnceLock<Dispatch> = OnceLock::new();
   static OFFSETS: OnceLock<LinuxEventLoop> = OnceLock::new();

   /// Hooks calloop's dispatch for the redraw wake, or why not.
   pub(super) fn install(
      image: &Image<'static>,
      ix: &crate::located::LazyIndex<'_>,
   ) -> Result<(), String> {
      let offsets = match crate::located::LINUX_EVENT_LOOP.get(ix) {
         Ok(found) => found,
         Err(err) => {
            log::warn!("targeted GPUI redraw: {err}");
            return Err(err);
         },
      };
      let _ = OFFSETS.set(offsets);
      // SAFETY: the located calloop entry takes the five SysV slots forwarded by
      // detour.
      if let Some(original) = unsafe {
         crate::hook::<Dispatch>(
            image,
            offsets.dispatch_events,
            detour as *const () as usize,
            "calloop redraw wake",
         )
      } {
         let _ = ORIGINAL.set(original);
      }
      if ORIGINAL.get().is_some() {
         Ok(())
      } else {
         Err("the calloop dispatch is not hooked".to_owned())
      }
   }

   unsafe extern "C" fn detour(
      out: *mut c_void,
      data: *const c_void,
      seconds: u64,
      nanos: u32,
      state: *mut c_void,
   ) -> *mut c_void {
      let ui_thread = APP
         .get()
         .is_some_and(|app| app.thread == std::thread::current().id());
      if ui_thread
         && WAKE.get().is_none()
         && let Some(offsets) = OFFSETS.get()
      {
         // SAFETY: the host supplied the live LoopData and owns its Rc chain during
         // dispatch.
         if let Some(wake) = unsafe { create_wake(data, offsets) } {
            let _ = WAKE.set(wake);
         }
      }

      // SAFETY: the trampoline gets every original argument and writes to the host's
      // return slot.
      let result = unsafe { (ORIGINAL.wait())(out, data, seconds, nanos, state) };
      if ui_thread && let Some(wake) = WAKE.get() {
         let posted = read_ready(&wake.event);
         let retry = read_ready(&wake.timer);
         if posted || retry {
            drain();
         }
      }
      result
   }

   pub(super) struct Wake {
      event: OwnedFd,
      timer: OwnedFd,
   }

   unsafe fn create_wake(data: *const c_void, offsets: &LinuxEventLoop) -> Option<Wake> {
      if data.is_null() {
         return None;
      }
      // SAFETY: each located link is a live pointer in the LoopData's Rc chain.
      let epoll = unsafe {
         let inner = data
            .byte_add(offsets.loop_inner)
            .cast::<*const c_void>()
            .read();
         if inner.is_null() {
            return None;
         }
         let poller = inner
            .byte_add(offsets.poller_rc)
            .cast::<*const c_void>()
            .read();
         if poller.is_null() {
            return None;
         }
         poller.byte_add(offsets.epoll_fd).cast::<RawFd>().read()
      };
      if epoll < 0 {
         return None;
      }
      // SAFETY: these calls have no pointer arguments. Each successful result is a
      // new fd.
      let (event, timer) = unsafe {
         let event = libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC);
         if event < 0 {
            return None;
         }
         let event = OwnedFd::from_raw_fd(event);
         let timer = libc::timerfd_create(
            libc::CLOCK_MONOTONIC,
            libc::TFD_NONBLOCK | libc::TFD_CLOEXEC,
         );
         if timer < 0 {
            return None;
         }
         (event, OwnedFd::from_raw_fd(timer))
      };
      for fd in [&event, &timer] {
         // polling filters this key out before calloop dispatches sources.
         let mut entry = libc::epoll_event {
            events: libc::EPOLLIN.cast_unsigned(),
            u64:    u64::MAX,
         };
         // SAFETY: epoll is borrowed from the live poller. The kernel copies entry.
         if unsafe { libc::epoll_ctl(epoll, libc::EPOLL_CTL_ADD, fd.as_raw_fd(), &raw mut entry) }
            != 0
         {
            return None;
         }
      }
      Some(Wake { event, timer })
   }

   impl Wake {
      pub(super) fn post(&self) -> bool {
         let increment = 1_u64;
         // SAFETY: eventfd consumes exactly one initialized u64 from the caller.
         (unsafe {
            libc::write(
               self.event.as_raw_fd(),
               (&raw const increment).cast(),
               size_of::<u64>(),
            )
         }) == 8
      }

      pub(super) fn retry(&self) -> bool {
         let timer = libc::itimerspec {
            it_interval: libc::timespec {
               tv_sec:  0,
               tv_nsec: 0,
            },
            it_value:    libc::timespec {
               tv_sec:  0,
               tv_nsec: 10_000_000,
            },
         };
         // SAFETY: timer is initialized and the caller does not request the previous
         // value.
         (unsafe {
            libc::timerfd_settime(
               self.timer.as_raw_fd(),
               0,
               &raw const timer,
               std::ptr::null_mut(),
            )
         }) == 0
      }
   }

   fn read_ready(fd: &OwnedFd) -> bool {
      let mut count = mem::MaybeUninit::<u64>::uninit();
      // SAFETY: the nonblocking fd writes at most one u64 into the aligned buffer.
      (unsafe { libc::read(fd.as_raw_fd(), count.as_mut_ptr().cast(), size_of::<u64>()) }) == 8
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   const KEY: Target = Target::View(2);
   const OTHER: Target = Target::View(3);

   const fn entity(idx: u32) -> EntityId {
      EntityId { generation: 1, idx }
   }

   #[test]
   fn full_invalidates_coalesce_to_one_per_gap() {
      let start = Instant::now();
      let mut gate = FullGate::default();
      assert_eq!(gate.request(start, true), FullStep::Now);
      gate.fired(start);
      let soon = start + Duration::from_millis(30);
      assert_eq!(gate.request(soon, true), FullStep::After(FULL_GAP - Duration::from_millis(30)));
      assert_eq!(gate.request(start + FULL_GAP, true), FullStep::Now);
      gate.fired(start + FULL_GAP);
      assert_eq!(
         gate.request(start + FULL_GAP + Duration::from_millis(99), true),
         FullStep::After(Duration::from_millis(1))
      );
      // A clock read before the last fire (another thread's) waits the gap.
      assert_eq!(gate.request(start, true), FullStep::After(FULL_GAP));
   }

   #[test]
   fn an_overlays_frame_in_time_means_no_nudge() {
      let start = Instant::now();
      let mut gate = NudgeGate::default();
      assert_eq!(gate.decide(start, true, true), NudgeStep::Drawn);
      assert_eq!(gate.decide(start, true, false), NudgeStep::Drawn);
      // A drawn change leaves no nudge on record: the next undrawn one runs.
      assert_eq!(gate.decide(start + Duration::from_millis(1), false, true), NudgeStep::Nudge);
   }

   #[test]
   fn an_undrawn_change_nudges_once_and_hidden_never() {
      let start = Instant::now();
      let mut gate = NudgeGate::default();
      assert_eq!(gate.decide(start, false, false), NudgeStep::Hidden);
      assert_eq!(gate.decide(start, false, true), NudgeStep::Nudge);
      assert_eq!(gate.decide(start, false, true), NudgeStep::Coalesced);
   }

   #[test]
   fn nudges_coalesce_to_one_per_gap() {
      let start = Instant::now();
      let mut gate = NudgeGate::default();
      assert_eq!(gate.decide(start, false, true), NudgeStep::Nudge);
      let almost = start + NUDGE_GAP - Duration::from_millis(1);
      assert_eq!(gate.decide(almost, false, true), NudgeStep::Coalesced);
      // A coalesced change doesn't push the gap out.
      assert_eq!(gate.decide(start + NUDGE_GAP, false, true), NudgeStep::Nudge);
      // A clock read before the last nudge is within its gap.
      assert_eq!(gate.decide(start, false, true), NudgeStep::Coalesced);
   }

   #[test]
   fn a_hidden_window_defers_one_invalidate_until_shown() {
      let start = Instant::now();
      let mut gate = FullGate::default();
      assert!(!gate.shown());
      assert_eq!(gate.request(start, false), FullStep::Defer);
      assert_eq!(gate.request(start + Duration::from_secs(5), false), FullStep::Defer);
      assert!(gate.shown());
      // Owed once: a second show owes nothing.
      assert!(!gate.shown());
      assert_eq!(gate.request(start + Duration::from_secs(6), true), FullStep::Now);
      gate.fired(start + Duration::from_secs(6));
      assert!(!gate.shown());
   }

   #[test]
   fn coalesces_through_drain_and_fans_out_to_popouts() {
      let mut queue = Queue::default();
      assert!(matches!(queue.enqueue(&[KEY]), Enqueue::Unavailable));
      queue.register(KEY, entity(1));
      queue.register(KEY, entity(2));
      queue.register(OTHER, entity(3));
      assert!(matches!(queue.enqueue(&[KEY]), Enqueue::Post));
      assert!(matches!(queue.enqueue(&[KEY]), Enqueue::Coalesced));
      assert_eq!(
         mem::take(&mut queue.pending),
         HashSet::from([entity(1), entity(2)])
      );
      assert!(matches!(queue.enqueue(&[OTHER]), Enqueue::Coalesced));
      assert!(queue.complete());
      assert_eq!(mem::take(&mut queue.pending), HashSet::from([entity(3)]));
      assert!(!queue.complete());
      assert!(matches!(queue.enqueue(&[KEY]), Enqueue::Post));
   }

   #[test]
   fn isolates_server_tooltips_by_guild() {
      let mut queue = Queue::default();
      let guild = Target::ServerTooltip(1);
      let other = Target::ServerTooltip(2);
      queue.register(guild, entity(1));
      queue.register(other, entity(2));
      queue.register(Target::ServerRail, entity(3));
      assert!(matches!(queue.enqueue(&[guild]), Enqueue::Post));
      assert_eq!(mem::take(&mut queue.pending), HashSet::from([entity(1)]));
      assert!(matches!(queue.enqueue(&[other]), Enqueue::Coalesced));
      assert_eq!(queue.pending, HashSet::from([entity(2)]));
   }

   #[test]
   fn registry_and_queue_are_bounded() {
      let mut queue = Queue::default();
      let per_kind = u32::try_from(MAX_PER_KIND).unwrap();
      for idx in 0..=per_kind {
         queue.register(KEY, entity(idx));
      }
      assert_eq!(queue.registrations.len(), MAX_PER_KIND);
      assert!(queue.registrations.iter().all(|entry| entry.id != entity(0)));
      queue.pending = (1000..1000 + u32::try_from(MAX_PENDING).unwrap())
         .map(entity)
         .collect();
      queue.register(Target::Overlays, entity(u32::MAX));
      assert!(matches!(queue.enqueue(&[Target::Overlays]), Enqueue::Unavailable));
      queue.prune(&HashSet::from([entity(1000)]));
      assert!(matches!(queue.enqueue(&[Target::Overlays]), Enqueue::Post));
   }

   #[test]
   fn reregistering_moves_to_back() {
      let mut queue = Queue::default();
      for idx in 0..u32::try_from(MAX_PER_KIND).unwrap() {
         queue.register(KEY, entity(idx));
      }
      queue.register(KEY, entity(0));
      assert_eq!(queue.registrations.len(), MAX_PER_KIND);
      assert_eq!(queue.registrations.last().map(|entry| entry.id), Some(entity(0)));
      queue.register(KEY, entity(u32::MAX));
      let ids = queue.registrations.iter().map(|entry| entry.id).collect::<HashSet<_>>();
      assert!(ids.contains(&entity(0)));
      assert!(!ids.contains(&entity(1)));
   }

   #[test]
   fn flooding_one_kind_keeps_other_kinds() {
      let mut queue = Queue::default();
      let workspace = entity(u32::MAX);
      queue.register(Target::Overlays, workspace);
      for idx in 0..1000 {
         queue.register(Target::Messages, entity(idx));
         queue.register(Target::ServerTooltip(u64::from(idx)), entity(idx));
      }
      assert!(queue.registrations.len() <= 3 * MAX_PER_KIND);
      assert!(matches!(queue.enqueue(&[Target::Overlays]), Enqueue::Post));
      assert_eq!(queue.pending, HashSet::from([workspace]));
   }

   #[test]
   fn only_recently_drawn_views_count_as_reached() {
      let mut queue = Queue::default();
      let start = Instant::now();
      let settings = entity(1);
      let workspace = entity(2);
      queue.register_at(Target::Overlays, settings, start);
      queue.register_at(Target::Overlays, workspace, start);
      queue.register_at(Target::Messages, entity(3), start + STALE * 2);
      let batch = HashSet::from([settings, workspace]);
      // Neither Overlays view drew in the latest frames: fall back.
      assert!(queue.drawn(&batch).is_empty());
      assert!(!reached_drawn(true, &queue.drawn(&batch), &HashSet::new()));

      queue.register_at(Target::Overlays, workspace, start + STALE * 2);
      let drawn = queue.drawn(&batch);
      assert_eq!(drawn, HashSet::from([workspace]));
      assert!(reached_drawn(true, &drawn, &HashSet::new()));
      assert!(!reached_drawn(false, &drawn, &HashSet::new()));
      assert!(!reached_drawn(true, &drawn, &HashSet::from([workspace])));
   }

   #[test]
   fn idle_ui_keeps_views_drawn() {
      let mut queue = Queue::default();
      let start = Instant::now();
      queue.register_at(Target::Overlays, entity(1), start);
      // Nothing drew since, however long ago: the last frame still shows it.
      assert_eq!(queue.drawn(&HashSet::from([entity(1)])), HashSet::from([entity(1)]));
      // But a notify alone draws no frame on an idle window: it is forced.
      assert!(queue.idle(start + IDLE * 2));
      assert!(!queue.idle(start + IDLE / 2));
      assert!(Queue::default().idle(start));
   }

   #[test]
   fn watched_notify_forces_a_frame_then_gives_up() {
      let mut queue = Queue::default();
      let start = Instant::now();
      let workspace = entity(1);
      queue.register_at(Target::Overlays, workspace, start);
      queue.register_at(Target::Overlays, entity(2), start);
      assert!(!queue.expect(HashSet::new(), start, false));
      assert!(queue.expect(HashSet::from([workspace]), start, false));
      // A second notify joins the watch already running.
      assert!(!queue.expect(HashSet::from([entity(2)]), start, false));
      assert_eq!(queue.check(start), Check::Wait(CHECK));
      assert_eq!(queue.check(start + CHECK), Check::Force { waited: CHECK });
      assert_eq!(queue.check(start + CHECK), Check::Wait(CHECK));
      assert_eq!(queue.check(start + CHECK * 2), Check::GaveUp { waited: CHECK * 2 });
      // Given up: no second force, nothing outstanding.
      assert_eq!(queue.check(start + CHECK * 3), Check::Done);
   }

   #[test]
   fn non_overlay_notify_never_forces() {
      let mut queue = Queue::default();
      let start = Instant::now();
      let views = [
         Target::Messages,
         Target::Members,
         Target::Dms,
         Target::Channels,
         Target::ServerRail,
         Target::ServerTooltip(1),
         Target::View(1),
         Target::Settings,
         Target::UserPanel,
      ];
      let ids = (0..).map(entity).take(views.len()).collect::<HashSet<_>>();
      for (target, idx) in views.into_iter().zip(0..) {
         queue.register_at(target, entity(idx), start);
      }
      assert!(!queue.has_overlays(&ids));
      // Never watched, forced or not, so the watch never forces a frame.
      assert!(!queue.expect(ids.clone(), start, false));
      assert!(!queue.expect(ids, start, true));
      assert!(queue.kick.is_none());
      assert_eq!(queue.check(start + CHECK * 4), Check::Done);

      // A mixed batch watches only its overlays view.
      let workspace = entity(100);
      queue.register_at(Target::Overlays, workspace, start);
      assert!(queue.expect(HashSet::from([entity(0), workspace]), start, false));
      assert_eq!(queue.kick.as_ref().map(|kick| kick.ids.clone()), Some(HashSet::from([workspace])));
      assert_eq!(queue.register_at(Target::Messages, entity(0), start + CHECK / 2), None);
   }

   #[test]
   fn a_watched_view_drawing_ends_the_watch() {
      let mut queue = Queue::default();
      let start = Instant::now();
      let workspace = entity(1);
      queue.register_at(Target::Overlays, workspace, start);
      assert!(queue.expect(HashSet::from([workspace]), start, true));
      // Other views drawing are no proof the notified one did.
      assert_eq!(queue.register_at(Target::Messages, entity(2), start + CHECK / 4), None);
      assert_eq!(
         queue.register_at(Target::Overlays, workspace, start + CHECK / 2),
         Some(Redrawn { after: CHECK / 2, forced: true })
      );
      assert_eq!(queue.check(start + CHECK), Check::Done);
      assert_eq!(queue.register_at(Target::Overlays, workspace, start + CHECK), None);
   }

   #[test]
   fn forcing_joins_an_unforced_watch() {
      let mut queue = Queue::default();
      let start = Instant::now();
      queue.register_at(Target::Overlays, entity(3), start);
      assert!(queue.expect(HashSet::from([entity(3)]), start, false));
      assert!(!queue.expect(HashSet::from([entity(3)]), start + CHECK / 2, true));
      assert_eq!(queue.check(start + CHECK), Check::Wait(CHECK / 2));
      assert_eq!(queue.check(start + CHECK * 3 / 2), Check::GaveUp { waited: CHECK * 3 / 2 });
   }

   #[test]
   fn sidebar_union_uses_one_mounted_target_and_falls_back_after_pruning() {
      let mut queue = Queue::default();
      let id = entity(1);
      let targets = &[Target::Members, Target::Dms];
      queue.register(Target::Dms, id);
      queue.register(Target::Dms, id);
      assert_eq!(queue.registrations.len(), 1);
      assert!(matches!(queue.enqueue(targets), Enqueue::Post));
      assert_eq!(queue.pending, HashSet::from([id]));

      queue.register(Target::Members, id);
      assert_eq!(queue.registrations.len(), 2);
      assert!(matches!(queue.enqueue(targets), Enqueue::Coalesced));
      assert_eq!(queue.pending, HashSet::from([id]));
      let mut batch = mem::take(&mut queue.pending);
      let dead = remove_dead(&mut batch, |_| false);
      assert!(batch.is_empty());
      assert_eq!(dead, HashSet::from([id]));
      queue.prune(&dead);
      assert!(!queue.complete());
      assert!(matches!(queue.enqueue(targets), Enqueue::Unavailable));
   }
}
