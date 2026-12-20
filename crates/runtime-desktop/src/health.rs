//! What each patch [`crate::prepare`] installed came to. A critical patch
//! failing means FourCord can't work on this Discord build (most likely Discord
//! updated first), which [`crate::recovery`] offers to fix. A feature patch
//! failing only turns that feature off.

use std::sync::{
   Mutex,
   PoisonError,
   atomic::{
      AtomicU8,
      Ordering,
   },
};

use phoenix_runtime::MountSlot;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
   Critical,
   Feature,
}

/// What a patch's installer came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
   Installed,
   /// Installed, but part of the feature is missing.
   Degraded(String),
   /// Nothing that matters installed: the feature is off.
   Failed(String),
   /// Not tried this start (safe mode, gate only, an unsupported platform).
   Skipped(String),
}

impl Outcome {
   /// [`Outcome::Installed`], or [`Outcome::Degraded`] by every reason.
   #[must_use]
   pub fn degraded_by(reasons: &[String]) -> Self {
      if reasons.is_empty() {
         Self::Installed
      } else {
         Self::Degraded(reasons.join("; "))
      }
   }
}

impl From<Result<(), String>> for Outcome {
   fn from(outcome: Result<(), String>) -> Self {
      outcome.map_or_else(Self::Failed, |()| Self::Installed)
   }
}

/// What an installer hands [`feature`]: an [`Outcome`], or nothing for the
/// installers that only log what went wrong.
pub trait Report {
   /// The outcome, given how many warnings the installer logged.
   fn outcome(self, logged: u32) -> Outcome;
}

impl Report for Outcome {
   fn outcome(self, _logged: u32) -> Outcome {
      self
   }
}

impl Report for Result<(), String> {
   fn outcome(self, _logged: u32) -> Outcome {
      self.into()
   }
}

// ponytail: counts this thread's warnings, so an installer that warns about a
// harmless fallback reads as failed and one that fails silently reads as ok.
// Return an `Outcome` from the installer instead.
impl Report for () {
   fn outcome(self, logged: u32) -> Outcome {
      if logged == 0 {
         Outcome::Installed
      } else {
         Outcome::Failed(format!("{logged} warning(s) while installing, see the log"))
      }
   }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Patch {
   pub name:     &'static str,
   pub kind:     Kind,
   /// Why the patch is off.
   #[serde(skip_serializing_if = "Option::is_none")]
   pub error:    Option<String>,
   /// What the patch, still on, is missing.
   #[serde(skip_serializing_if = "Option::is_none")]
   pub degraded: Option<String>,
   /// Why the patch was not tried.
   #[serde(skip_serializing_if = "Option::is_none")]
   pub skipped:  Option<String>,
}

/// Every recorded patch, in install order. A later record of the same name
/// replaces the earlier one.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct PatchHealth {
   pub patches: Vec<Patch>,
}

impl PatchHealth {
   fn record(&mut self, name: &'static str, kind: Kind, outcome: Outcome) {
      let (mut error, mut degraded, mut skipped) = (None, None, None);
      match outcome {
         Outcome::Installed => {},
         Outcome::Degraded(why) => degraded = Some(why),
         Outcome::Failed(why) => error = Some(why),
         Outcome::Skipped(why) => skipped = Some(why),
      }
      let patch = Patch {
         name,
         kind,
         error,
         degraded,
         skipped,
      };
      match self.patches.iter_mut().find(|known| known.name == name) {
         Some(known) => *known = patch,
         None => self.patches.push(patch),
      }
   }

   fn failed(&self, kind: Kind) -> impl Iterator<Item = &Patch> {
      self
         .patches
         .iter()
         .filter(move |patch| patch.kind == kind && patch.error.is_some())
   }

   #[must_use]
   pub fn critical_failures(&self) -> Vec<Patch> {
      self.failed(Kind::Critical).cloned().collect()
   }

   /// Feature patches that are off. Degraded and skipped ones are not.
   #[must_use]
   pub fn feature_failures(&self) -> Vec<Patch> {
      self.failed(Kind::Feature).cloned().collect()
   }

   /// Patches that are on but missing part of what they do.
   #[must_use]
   pub fn degraded(&self) -> Vec<Patch> {
      self
         .patches
         .iter()
         .filter(|patch| patch.degraded.is_some())
         .cloned()
         .collect()
   }
}

static HEALTH: Mutex<PatchHealth> = Mutex::new(PatchHealth {
   patches: Vec::new(),
});

/// Bitmask of [`MountSlot`]s where Discord has rendered at least one plugin
/// button in this session.
static DRAWN_SLOTS: AtomicU8 = AtomicU8::new(0);

const fn slot_bit(slot: MountSlot) -> u8 {
   1 << slot as u8
}

/// Records that Discord rendered a plugin button in `slot`.
pub fn slot_drawn(slot: MountSlot) {
   DRAWN_SLOTS.fetch_or(slot_bit(slot), Ordering::Relaxed);
}

/// Every [`MountSlot`] where Discord has rendered at least one plugin button.
#[must_use]
pub fn drawn_slots() -> Vec<MountSlot> {
   const ALL: [MountSlot; 5] = [
      MountSlot::ComposerActions,
      MountSlot::AccountActions,
      MountSlot::HeaderActions,
      MountSlot::ServerList,
      MountSlot::GifPicker,
   ];
   let bits = DRAWN_SLOTS.load(Ordering::Relaxed);
   ALL.into_iter()
      .filter(|&slot| bits & slot_bit(slot) != 0)
      .collect()
}

fn health() -> std::sync::MutexGuard<'static, PatchHealth> {
   HEALTH.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `Ok` when `ok`, else `error`, for patches whose outcome is a check.
pub fn require(ok: bool, error: &str) -> Result<(), String> {
   if ok { Ok(()) } else { Err(error.to_owned()) }
}

pub fn critical(name: &'static str, outcome: Result<(), String>) {
   record(name, Kind::Critical, outcome);
}

pub fn record(name: &'static str, kind: Kind, outcome: impl Into<Outcome>) {
   let outcome = outcome.into();
   match &outcome {
      Outcome::Installed => {},
      Outcome::Degraded(why) => log::warn!("patch health: {name} ({kind:?}) degraded: {why}"),
      Outcome::Failed(why) => log::warn!("patch health: {name} ({kind:?}) failed: {why}"),
      Outcome::Skipped(why) => log::info!("patch health: {name} ({kind:?}) skipped: {why}"),
   }
   health().record(name, kind, outcome);
}

/// Why [`feature`] skips every installer this start, once [`skip_features`]
/// said so.
static SKIP: Mutex<Option<String>> = Mutex::new(None);

/// Makes every later [`feature`] record itself as skipped for `why` instead of
/// installing.
pub fn skip_features(why: &str) {
   *SKIP.lock().unwrap_or_else(PoisonError::into_inner) = Some(why.to_owned());
}

/// Why feature patches are skipped this start, if they are.
#[must_use]
pub fn skipping() -> Option<String> {
   SKIP.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Runs a feature patch's installer, unless [`skip_features`] turned them off,
/// and records what it came to. A panicking installer reads as failed and does
/// not stop the patches after it.
pub fn feature<R: Report>(name: &'static str, install: impl FnOnce() -> R) {
   record(name, Kind::Feature, run(name, skipping().as_deref(), install));
}

/// What `install` came to, or [`Outcome::Skipped`] for `skip` without running
/// it.
fn run<R: Report>(name: &str, skip: Option<&str>, install: impl FnOnce() -> R) -> Outcome {
   if let Some(why) = skip {
      return Outcome::Skipped(why.to_owned());
   }
   let before = phoenix_runtime::console::problems();
   // `AssertUnwindSafe`: a panicking installer is recorded as failed and what
   // it left half set is never read as installed; the statics installers share
   // are `OnceLock`s and mutexes read through `PoisonError::into_inner`.
   match std::panic::catch_unwind(std::panic::AssertUnwindSafe(install)) {
      Ok(report) => report.outcome(phoenix_runtime::console::problems().wrapping_sub(before)),
      Err(payload) => {
         let why = format!("panicked: {}", panic_message(payload.as_ref()));
         log::error!("patch health: {name} {why}");
         Outcome::Failed(why)
      },
   }
}

/// Runs `f`, a step of [`crate::prepare`] outside any [`feature`], so a panic
/// in it is logged instead of unwinding out of `prepare`.
pub fn guard<R>(what: &str, f: impl FnOnce() -> R) -> Result<R, String> {
   // `AssertUnwindSafe`: as in `run`, the caller treats a panic as the step
   // not having happened.
   std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|payload| {
      let why = format!("panicked: {}", panic_message(payload.as_ref()));
      log::error!("{what}: {why}");
      why
   })
}

/// The text a panic was raised with.
#[must_use]
pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
   payload
      .downcast_ref::<&str>()
      .map(|text| (*text).to_owned())
      .or_else(|| payload.downcast_ref::<String>().cloned())
      .unwrap_or_else(|| "a non-text payload".to_owned())
}

#[must_use]
pub fn snapshot() -> PatchHealth {
   health().clone()
}

/// Logs one line naming what failed, once [`crate::prepare`] is done.
pub fn log_summary() {
   let health = snapshot();
   let names = |patches: Vec<Patch>| {
      patches
         .iter()
         .map(|patch| patch.name)
         .collect::<Vec<_>>()
         .join(", ")
   };
   let (critical, feature) = (health.critical_failures(), health.feature_failures());
   let degraded = health.degraded();
   if critical.is_empty() && feature.is_empty() && degraded.is_empty() {
      log::info!("patch health: all {} patches ok", health.patches.len());
   } else {
      log::warn!(
         "patch health: critical failed [{}], features failed [{}], degraded [{}]",
         names(critical),
         names(feature),
         names(degraded)
      );
   }
   if let Some(why) = skipping() {
      log::warn!("patch health: feature patches skipped this start: {why}");
   }
}

#[cfg(test)]
mod tests {
   use super::{
      Kind,
      Outcome,
      PatchHealth,
      run,
   };

   #[test]
   fn sorts_failures_by_kind() {
      let mut health = PatchHealth::default();
      health.record("access_gate", Kind::Critical, Outcome::Installed);
      health.record("gateway", Kind::Critical, Outcome::Failed("no registry".to_owned()));
      health.record("badges", Kind::Feature, Outcome::Failed("moved".to_owned()));
      health.record("emoji", Kind::Feature, Outcome::Installed);
      let names = |patches: Vec<super::Patch>| patches.iter().map(|p| p.name).collect::<Vec<_>>();
      assert_eq!(names(health.critical_failures()), ["gateway"]);
      assert_eq!(names(health.feature_failures()), ["badges"]);
   }

   #[test]
   fn a_later_record_replaces_the_earlier_one() {
      let mut health = PatchHealth::default();
      health.record("modal", Kind::Critical, Outcome::Installed);
      health.record(
         "modal",
         Kind::Critical,
         Outcome::Failed("hook installed but did not render".to_owned()),
      );
      assert_eq!(health.patches.len(), 1);
      assert_eq!(health.critical_failures().len(), 1);
   }

   #[test]
   fn a_degraded_feature_is_not_listed_as_off() {
      let mut health = PatchHealth::default();
      let outcome = run("builtin_commands", None, || {
         Outcome::degraded_by(&["no suggestions".to_owned()])
      });
      health.record("builtin_commands", Kind::Feature, outcome);
      // Off without a word in the log still reads as off.
      let outcome = run("element_rules", None, || {
         Outcome::Failed("ELEMENT_LAYOUT missed".to_owned())
      });
      health.record("element_rules", Kind::Feature, outcome);
      health.record("emoji", Kind::Feature, run("emoji", None, || Ok(())));
      let names = |patches: Vec<super::Patch>| patches.iter().map(|p| p.name).collect::<Vec<_>>();
      assert_eq!(names(health.feature_failures()), ["element_rules"]);
      assert_eq!(names(health.degraded()), ["builtin_commands"]);
      assert_eq!(
         health.patches[0].degraded.as_deref(),
         Some("no suggestions")
      );
   }

   #[test]
   fn a_panicking_installer_reads_as_failed() {
      let outcome = run("counts", None, || -> Outcome { panic!("locator blew up") });
      assert_eq!(
         outcome,
         Outcome::Failed("panicked: locator blew up".to_owned())
      );
   }

   #[test]
   fn a_skipped_installer_does_not_run() {
      let mut ran = false;
      let outcome = run("badges", Some("safe mode"), || ran = true);
      assert!(!ran);
      assert_eq!(outcome, Outcome::Skipped("safe mode".to_owned()));
      let mut health = PatchHealth::default();
      health.record("badges", Kind::Feature, outcome);
      assert!(health.feature_failures().is_empty());
      assert_eq!(health.patches[0].skipped.as_deref(), Some("safe mode"));
   }
}
