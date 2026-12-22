//! An opt-in profiler for the paths native code runs plugins and hooks on.
//!
//! Off by default, and while off a span costs one relaxed load. While on, a
//! span reads the clock twice and adds into its row: a [`Counter`] of its own
//! for [`perf_span!`](crate::perf_span), which takes no lock and suits
//! per-element paths, or a named row behind one mutex for the rest. Times are
//! inclusive: a span that runs inside another counts in both.

use std::{
   cell::RefCell,
   collections::BTreeMap,
   fmt::Write as _,
   panic::Location,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use serde::Serialize;

static ENABLED: AtomicBool = AtomicBool::new(false);
static FRAMES: AtomicU64 = AtomicU64::new(0);
/// The [`Counter`]s that have counted something, each listed once.
static STATICS: Mutex<Vec<&'static Counter>> = Mutex::new(Vec::new());
static NAMED: Mutex<BTreeMap<String, Stats>> = Mutex::new(BTreeMap::new());
static WINDOW: Mutex<Window> = Mutex::new(Window {
   since: None,
   ran:   Duration::ZERO,
});

thread_local! {
   /// Where a named row's key is put together, so a lookup allocates nothing.
   static KEY: RefCell<String> = const { RefCell::new(String::new()) };
}

/// How long the profiler has been on since the last reset.
struct Window {
   since: Option<Instant>,
   ran:   Duration,
}

impl Window {
   fn elapsed(&self) -> Duration {
      self.ran + self.since.as_ref().map_or(Duration::ZERO, Instant::elapsed)
   }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether spans are measuring.
#[inline]
#[must_use]
pub fn enabled() -> bool {
   ENABLED.load(Ordering::Relaxed)
}

/// Clears every row and starts measuring.
pub fn start() {
   reset();
   lock(&WINDOW).since = Some(Instant::now());
   ENABLED.store(true, Ordering::Relaxed);
}

/// Stops measuring and keeps the rows for [`report`].
pub fn stop() {
   ENABLED.store(false, Ordering::Relaxed);
   let mut window = lock(&WINDOW);
   if let Some(since) = window.since.take() {
      window.ran += since.elapsed();
   }
}

/// Clears every row, the frame count and the elapsed time, leaving measuring
/// on or off as it was.
pub fn reset() {
   for counter in lock(&STATICS).iter() {
      counter.clear();
   }
   lock(&NAMED).clear();
   FRAMES.store(0, Ordering::Relaxed);
   let mut window = lock(&WINDOW);
   window.ran = Duration::ZERO;
   if window.since.is_some() {
      window.since = Some(Instant::now());
   }
}

/// Counts a frame drawn.
#[inline]
pub fn frame() {
   if enabled() {
      FRAMES.fetch_add(1, Ordering::Relaxed);
   }
}

/// One row's sums.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
   pub calls:    u64,
   pub total_ns: u64,
   pub max_ns:   u64,
}

impl Stats {
   pub const fn add(&mut self, ns: u64) {
      self.calls += 1;
      self.total_ns = self.total_ns.saturating_add(ns);
      if ns > self.max_ns {
         self.max_ns = ns;
      }
   }
}

/// A row of its own for one hot call site, counted without a lock. Made by
/// [`perf_span!`](crate::perf_span).
pub struct Counter {
   name:     &'static str,
   listed:   AtomicBool,
   calls:    AtomicU64,
   total_ns: AtomicU64,
   max_ns:   AtomicU64,
}

impl Counter {
   #[must_use]
   pub const fn new(name: &'static str) -> Self {
      Self {
         name,
         listed: AtomicBool::new(false),
         calls: AtomicU64::new(0),
         total_ns: AtomicU64::new(0),
         max_ns: AtomicU64::new(0),
      }
   }

   fn add(&'static self, ns: u64) {
      if !self.listed.load(Ordering::Relaxed) && !self.listed.swap(true, Ordering::Relaxed) {
         lock(&STATICS).push(self);
      }
      self.calls.fetch_add(1, Ordering::Relaxed);
      self.total_ns.fetch_add(ns, Ordering::Relaxed);
      self.max_ns.fetch_max(ns, Ordering::Relaxed);
   }

   fn stats(&self) -> Stats {
      Stats {
         calls:    self.calls.load(Ordering::Relaxed),
         total_ns: self.total_ns.load(Ordering::Relaxed),
         max_ns:   self.max_ns.load(Ordering::Relaxed),
      }
   }

   fn clear(&self) {
      self.calls.store(0, Ordering::Relaxed);
      self.total_ns.store(0, Ordering::Relaxed);
      self.max_ns.store(0, Ordering::Relaxed);
   }
}

/// Measures from [`perf_span!`](crate::perf_span) into a [`Counter`] of the
/// call site's own.
#[macro_export]
macro_rules! perf_span {
   ($name:literal) => {{
      static COUNTER: $crate::perf::Counter = $crate::perf::Counter::new($name);
      $crate::perf::Span::of(&COUNTER)
   }};
}

enum Target<'a> {
   Counter(&'static Counter),
   Named(&'static str),
   Detail(&'static str, &'a str),
   Plugin(&'a str, &'static str, &'a str),
   At(&'static Location<'static>),
}

/// Measures until dropped, into its row, when the profiler was on as it was
/// made.
#[must_use = "a span measures until it is dropped"]
pub struct Span<'a> {
   begun: Option<(Instant, Target<'a>)>,
}

impl<'a> Span<'a> {
   #[inline]
   fn new(target: Target<'a>) -> Self {
      Self {
         begun: enabled().then(|| (Instant::now(), target)),
      }
   }

   /// Into `counter`; [`perf_span!`](crate::perf_span) makes it.
   #[inline]
   pub fn of(counter: &'static Counter) -> Self {
      Self::new(Target::Counter(counter))
   }
}

impl Drop for Span<'_> {
   fn drop(&mut self) {
      let Some((at, target)) = self.begun.take() else {
         return;
      };
      let ns = u64::try_from(at.elapsed().as_nanos()).unwrap_or(u64::MAX);
      match target {
         Target::Counter(counter) => counter.add(ns),
         target => add_named(&target, ns),
      }
   }
}

/// A span into the row `name`.
#[inline]
pub fn span(name: &'static str) -> Span<'static> {
   Span::new(Target::Named(name))
}

/// A span into the row `"{kind} {detail}"`, like `gateway before
/// MESSAGE_CREATE`.
#[inline]
pub fn detail<'a>(kind: &'static str, detail: &'a str) -> Span<'a> {
   Span::new(Target::Detail(kind, detail))
}

/// A span into `plugin`'s row for a callback of `kind`, and of `detail` when
/// that is not empty, like `[Typing] before TYPING_START`.
#[inline]
pub fn plugin<'a>(plugin: &'a str, kind: &'static str, detail: &'a str) -> Span<'a> {
   Span::new(Target::Plugin(plugin, kind, detail))
}

/// A span into the row of the caller's file and line.
#[inline]
#[track_caller]
pub fn here() -> Span<'static> {
   Span::new(Target::At(Location::caller()))
}

fn write_key(key: &mut String, target: &Target<'_>) {
   let _ = match target {
      Target::Counter(counter) => write!(key, "{}", counter.name),
      Target::Named(name) => write!(key, "{name}"),
      Target::Detail(kind, detail) => write!(key, "{kind} {detail}"),
      Target::Plugin(plugin, kind, "") => write!(key, "[{plugin}] {kind}"),
      Target::Plugin(plugin, kind, detail) => write!(key, "[{plugin}] {kind} {detail}"),
      Target::At(at) => write!(key, "js entry {}:{}", at.file(), at.line()),
   };
}

fn add_named(target: &Target<'_>, ns: u64) {
   let _ = KEY.try_with(|key| {
      let Ok(mut key) = key.try_borrow_mut() else {
         return;
      };
      key.clear();
      write_key(&mut key, target);
      let mut named = lock(&NAMED);
      if let Some(stats) = named.get_mut(key.as_str()) {
         stats.add(ns);
      } else {
         let mut stats = Stats::default();
         stats.add(ns);
         named.insert(key.clone(), stats);
      }
   });
}

/// One row of a [`Report`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Row {
   pub name:     String,
   pub calls:    u64,
   pub total_ns: u64,
   pub max_ns:   u64,
}

impl Row {
   const fn new(name: String, stats: Stats) -> Self {
      Self {
         name,
         calls: stats.calls,
         total_ns: stats.total_ns,
         max_ns: stats.max_ns,
      }
   }

   /// The mean call, in nanoseconds.
   #[must_use]
   pub const fn mean_ns(&self) -> u64 {
      match self.total_ns.checked_div(self.calls) {
         Some(mean) => mean,
         None => 0,
      }
   }
}

/// What the profiler counted since the last reset.
#[derive(Clone, Debug)]
pub struct Report {
   pub running: bool,
   pub elapsed: Duration,
   pub frames:  u64,
   /// Most total time first.
   pub rows:    Vec<Row>,
}

/// The rows so far, most total time first.
#[must_use]
pub fn report() -> Report {
   let mut rows = lock(&STATICS)
      .iter()
      .map(|counter| (counter.name, counter.stats()))
      .filter(|(_, stats)| stats.calls != 0)
      .map(|(name, stats)| Row::new(name.to_owned(), stats))
      .collect::<Vec<_>>();
   rows.extend(
      lock(&NAMED)
         .iter()
         .map(|(name, stats)| Row::new(name.clone(), *stats)),
   );
   rows.sort_by(|left, right| {
      right
         .total_ns
         .cmp(&left.total_ns)
         .then_with(|| left.name.cmp(&right.name))
   });
   Report {
      running: enabled(),
      elapsed: lock(&WINDOW).elapsed(),
      frames: FRAMES.load(Ordering::Relaxed),
      rows,
   }
}

/// Nanoseconds as milliseconds.
#[must_use]
pub fn ms(ns: u64) -> f64 {
   Duration::from_nanos(ns).as_secs_f64() * 1e3
}

/// `report`'s first `limit` rows as a text table.
#[must_use]
pub fn table(report: &Report, limit: usize) -> String {
   let seconds = report.elapsed.as_secs_f64();
   let frames = f64::from(u32::try_from(report.frames).unwrap_or(u32::MAX));
   let rate = if seconds > 0.0 { frames / seconds } else { 0.0 };
   let mut text = format!(
      "4Cord perf ({}): {seconds:.2} s, {} frames ({rate:.1}/s), times inclusive\n{:>10} {:>9} \
       {:>10} {:>9}  name\n",
      if report.running { "running" } else { "stopped" },
      report.frames,
      "total ms",
      "calls",
      "mean us",
      "max ms",
   );
   for row in report.rows.iter().take(limit) {
      let _ = writeln!(
         text,
         "{:>10.2} {:>9} {:>10.1} {:>9.2}  {}",
         ms(row.total_ns),
         row.calls,
         ms(row.mean_ns()) * 1e3,
         ms(row.max_ns),
         row.name
      );
   }
   if report.rows.len() > limit {
      let _ = writeln!(text, "... {} more", report.rows.len() - limit);
   }
   text
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn stats_count_calls_sum_and_max() {
      let mut stats = Stats::default();
      for ns in [30, 10, 50, 20] {
         stats.add(ns);
      }
      assert_eq!(
         stats,
         Stats {
            calls:    4,
            total_ns: 110,
            max_ns:   50,
         }
      );
      stats.add(u64::MAX);
      assert_eq!(stats.total_ns, u64::MAX);
      assert_eq!(stats.max_ns, u64::MAX);
      assert_eq!(Row::new("x".to_owned(), Stats::default()).mean_ns(), 0);
      assert_eq!(Row::new("x".to_owned(), Stats { calls: 4, total_ns: 110, max_ns: 50 }).mean_ns(), 27);
   }

   fn row<'a>(report: &'a Report, name: &str) -> Option<&'a Row> {
      report.rows.iter().find(|row| row.name == name)
   }

   // One test drives the global switch, so no other test races it.
   #[test]
   fn spans_count_only_while_on_and_sort_by_total() {
      fn hot() -> Span<'static> {
         crate::perf_span!("perf test hot")
      }

      stop();
      reset();
      drop(hot());
      drop(span("perf test named"));
      drop(plugin("Test", "render", ""));
      frame();
      let off = report();
      assert!(!off.running);
      assert_eq!(off.frames, 0);
      assert!(row(&off, "perf test hot").is_none());
      assert!(row(&off, "perf test named").is_none());
      assert!(row(&off, "[Test] render").is_none());

      start();
      for _ in 0..3 {
         drop(hot());
      }
      {
         let _slow = span("perf test named");
         std::thread::sleep(Duration::from_millis(2));
      }
      drop(plugin("Test", "before", "TYPING_START"));
      drop(detail("gateway before", "TYPING_START"));
      frame();
      frame();
      let on = report();
      stop();
      assert!(on.running);
      assert_eq!(on.frames, 2);
      assert_eq!(row(&on, "perf test hot").map(|row| row.calls), Some(3));
      let named = row(&on, "perf test named").expect("named row");
      assert_eq!(named.calls, 1);
      assert!(named.total_ns >= 2_000_000 && named.max_ns == named.total_ns);
      assert!(row(&on, "[Test] before TYPING_START").is_some());
      assert!(row(&on, "gateway before TYPING_START").is_some());
      assert!(on.rows.windows(2).all(|pair| pair[0].total_ns >= pair[1].total_ns));
      assert!(table(&on, 20).contains("perf test named"));

      // Stopped, the rows stay and nothing more counts.
      drop(hot());
      assert_eq!(row(&report(), "perf test hot").map(|row| row.calls), Some(3));
      reset();
      assert!(row(&report(), "perf test hot").is_none());
   }
}
