//! Which step the loader's start is on, so a start that never finishes says in
//! the persisted log where it stopped. Each step logs one line, and
//! [`watch`] warns while the start is still unfinished.

use std::{
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

/// When [`watch`] checks again, after the start began. A healthy start
/// finishes in well under a second.
const CHECKS: &[Duration] = &[
   Duration::from_secs(10),
   Duration::from_secs(30),
   Duration::from_secs(90),
   Duration::from_mins(5),
   Duration::from_mins(15),
];

/// A start's progress: the step it is on and since when.
#[derive(Debug)]
pub struct Progress {
   state: Mutex<State>,
}

#[derive(Debug)]
struct State {
   began: Option<Instant>,
   step:  Option<(String, Instant)>,
   done:  bool,
}

impl Progress {
   #[must_use]
   pub const fn new() -> Self {
      Self {
         state: Mutex::new(State {
            began: None,
            step:  None,
            done:  false,
         }),
      }
   }

   fn lock(&self) -> MutexGuard<'_, State> {
      self.state.lock().unwrap_or_else(PoisonError::into_inner)
   }

   /// Marks `name` as the step running now.
   pub fn step(&self, name: &str) {
      let now = Instant::now();
      let mut state = self.lock();
      state.began.get_or_insert(now);
      state.step = Some((name.to_owned(), now));
   }

   /// Marks the start as over, however it ended.
   pub fn finish(&self) {
      let mut state = self.lock();
      state.done = true;
      state.step = None;
   }

   /// Why the start is late at `now`, or `None` once it finished.
   #[must_use]
   pub fn late(&self, now: Instant) -> Option<String> {
      let state = self.lock();
      if state.done {
         return None;
      }
      let total = state.began.map_or(Duration::ZERO, |began| now.saturating_duration_since(began));
      Some(match &state.step {
         Some((step, since)) => {
            format!(
               "start: still not finished after {:.0?}, stuck at \"{step}\" for {:.0?}",
               total,
               now.saturating_duration_since(*since)
            )
         },
         None => format!("start: still not finished after {total:.0?}, before its first step"),
      })
   }
}

impl Default for Progress {
   fn default() -> Self {
      Self::new()
   }
}

static PROGRESS: Progress = Progress::new();

/// Marks `name` as the step the loader's start runs now, with one log line.
pub fn step(name: &str) {
   log::info!("start: {name}");
   PROGRESS.step(name);
}

/// Marks the loader's start as over, however it ended.
pub fn finish() {
   PROGRESS.finish();
}

/// Warns at each of [`CHECKS`] while the loader's start has not finished, naming
/// the step it is stuck at. Runs on a thread of its own.
pub fn watch() {
   let spawned = std::thread::Builder::new()
      .name("fourcord-start-watch".to_owned())
      .spawn(|| watch_with(&PROGRESS, CHECKS, |line| log::warn!("{line}")));
   if let Err(err) = spawned {
      log::warn!("start: no thread to watch the start: {err}");
   }
}

/// [`watch`] over `progress`, checking after each of `checks` (from now) and
/// handing every warning to `warn`. Returns once the start finished or the
/// checks ran out.
pub fn watch_with(progress: &Progress, checks: &[Duration], warn: impl Fn(String)) {
   let began = Instant::now();
   for &at in checks {
      let wait = (began + at).saturating_duration_since(Instant::now());
      std::thread::sleep(wait);
      match progress.late(Instant::now()) {
         Some(line) => warn(line),
         None => return,
      }
   }
}

#[cfg(test)]
mod tests {
   use std::sync::Arc;

   use super::*;

   #[test]
   fn a_finished_start_is_never_late() {
      let progress = Progress::new();
      progress.step("loading plugins");
      progress.finish();
      assert_eq!(progress.late(Instant::now()), None);
   }

   #[test]
   fn a_late_start_names_its_step() {
      let progress = Progress::new();
      progress.step("evaluating plugin message-logger");
      let line = progress.late(Instant::now() + Duration::from_secs(12)).unwrap();
      assert!(line.contains("stuck at \"evaluating plugin message-logger\""), "{line}");
      assert!(line.contains("12"), "{line}");
   }

   #[test]
   fn the_watch_warns_until_the_start_finishes() {
      let progress = Arc::new(Progress::new());
      progress.step("waiting for the plugin engine lock");
      let warnings = Arc::new(Mutex::new(Vec::new()));
      let (watched, seen) = (Arc::clone(&progress), Arc::clone(&warnings));
      let checks = [Duration::from_millis(10), Duration::from_millis(200), Duration::from_millis(400)];
      let watcher = std::thread::spawn(move || {
         watch_with(&watched, &checks, |line| seen.lock().unwrap().push(line));
      });
      std::thread::sleep(Duration::from_millis(100));
      progress.finish();
      watcher.join().unwrap();
      let warnings = warnings.lock().unwrap();
      assert_eq!(warnings.len(), 1, "{warnings:?}");
      assert!(warnings[0].contains("waiting for the plugin engine lock"));
   }
}
