//! A budget for plugins' Discord API requests, so together they never send
//! more than a client would and stand down when Discord pushes back.
//!
//! Every plugin request takes a token from a global bucket ([`BURST`], one
//! back every [`REFILL`]) and from its plugin's own, smaller bucket, so one
//! plugin can't spend the others' share. Profile and member lookups
//! ([`LOOKUPS_PER_MINUTE`]) and message fetches ([`MESSAGES_PER_MINUTE`]) are
//! held to a minute's count on top. A request over budget waits, at most
//! [`MAX_QUEUED`] of them at once and none past [`MAX_WAIT`]; beyond that it is
//! refused without being sent.
//!
//! A 429 Discord answers anyone with pauses every plugin request for its
//! `retry_after`, and a captcha or verification answer for
//! [`VERIFICATION_PAUSE`].

use std::{
   collections::{
      HashMap,
      VecDeque,
   },
   sync::{
      LazyLock,
      Mutex,
      MutexGuard,
      PoisonError,
   },
   thread,
   time::{
      Duration,
      Instant,
      SystemTime,
      UNIX_EPOCH,
   },
};

use serde::Serialize;

use super::DiscordError;
use crate::remote::{
   self,
   Reply,
};

/// Requests every plugin together may send at once.
pub const BURST: f64 = 5.0;
/// One more global token comes back this often.
pub const REFILL: Duration = Duration::from_secs(2);
/// Requests one plugin may send at once.
pub const PLUGIN_BURST: f64 = 3.0;
/// One more of a plugin's tokens comes back this often.
pub const PLUGIN_REFILL: Duration = Duration::from_secs(4);
/// `/users/{id}/profile` and `/guilds/{id}/members…` together, per minute.
pub const LOOKUPS_PER_MINUTE: usize = 6;
/// Message fetches (`GET /channels/{id}/messages…`) per minute.
pub const MESSAGES_PER_MINUTE: usize = 10;
/// Longest a request waits for the budget before it is refused.
pub const MAX_WAIT: Duration = Duration::from_secs(10);
/// Requests that may wait at once; one more is refused.
pub const MAX_QUEUED: usize = 16;
/// How long a captcha or verification answer stops plugin requests.
pub const VERIFICATION_PAUSE: Duration = Duration::from_mins(30);
/// A 429 with no readable `retry_after`.
const DEFAULT_RETRY_AFTER: Duration = Duration::from_secs(5);
/// Longest pause a 429 gets, whatever it asks.
const MAX_RETRY_AFTER: Duration = Duration::from_mins(15);
const MINUTE: Duration = Duration::from_secs(60);
/// Larger bodies are not read for captcha fields.
const MAX_READ: usize = 64 << 10;

/// The kind of request a limit counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RouteClass {
   Profile,
   Member,
   Messages,
   Other,
}

/// What `method path` counts as.
#[must_use]
pub fn classify(method: &str, path: &str) -> RouteClass {
   let bare = path.split(['?', '#']).next().unwrap_or(path);
   let mut segments = bare.trim_start_matches('/').split('/');
   match (segments.next(), segments.next(), segments.next()) {
      (Some("users"), Some(_), Some("profile")) => RouteClass::Profile,
      (Some("guilds"), Some(_), Some("members")) => RouteClass::Member,
      (Some("channels"), Some(_), Some("messages")) if method.eq_ignore_ascii_case("GET") => {
         RouteClass::Messages
      },
      _ => RouteClass::Other,
   }
}

/// Why plugin requests stand down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PauseReason {
   /// Discord answered 429.
   RateLimit,
   /// Discord asked for a captcha or a verified account.
   Verification,
}

impl PauseReason {
   const fn text(self) -> &'static str {
      match self {
         Self::RateLimit => "Discord rate limited a request",
         Self::Verification => "Discord asked for a captcha or verification",
      }
   }
}

struct Bucket {
   tokens: f64,
   burst:  f64,
   every:  Duration,
   at:     Instant,
}

impl Bucket {
   const fn new(burst: f64, every: Duration, now: Instant) -> Self {
      Self {
         tokens: burst,
         burst,
         every,
         at: now,
      }
   }

   fn refill(&mut self, now: Instant) {
      if now > self.at {
         let gained = (now - self.at).as_secs_f64() / self.every.as_secs_f64();
         self.tokens = (self.tokens + gained).min(self.burst);
         self.at = now;
      }
   }

   /// How long until a token is here, zero when one is.
   fn wait(&mut self, now: Instant) -> Duration {
      self.refill(now);
      if self.tokens >= 1.0 {
         Duration::ZERO
      } else {
         self.every.mul_f64(1.0 - self.tokens)
      }
   }

   fn take(&mut self) {
      self.tokens -= 1.0;
   }
}

/// The requests sent in the last minute, at most `most` of them.
struct Window {
   sent: VecDeque<Instant>,
   most: usize,
}

impl Window {
   const fn new(most: usize) -> Self {
      Self {
         sent: VecDeque::new(),
         most,
      }
   }

   fn wait(&mut self, now: Instant) -> Duration {
      while self
         .sent
         .front()
         .is_some_and(|sent| now.saturating_duration_since(*sent) >= MINUTE)
      {
         self.sent.pop_front();
      }
      match self.sent.front() {
         Some(oldest) if self.sent.len() >= self.most => {
            MINUTE.saturating_sub(now.saturating_duration_since(*oldest))
         },
         _ => Duration::ZERO,
      }
   }

   fn take(&mut self, now: Instant) {
      self.sent.push_back(now);
   }
}

#[derive(Clone, Copy)]
struct Pause {
   until:  Instant,
   reason: PauseReason,
}

/// What happened to one plugin's requests of one kind.
#[derive(Clone, Copy, Default, Serialize)]
pub struct Counts {
   /// Sent to Discord.
   pub sent:     u64,
   /// Of those, sent after waiting for the budget.
   pub delayed:  u64,
   /// Refused by the budget without being sent.
   pub rejected: u64,
   /// Answered 429.
   pub limited:  u64,
}

/// Every limit's state. Time comes from the caller, so tests set it.
pub struct Budget {
   global:   Bucket,
   plugins:  HashMap<String, Bucket>,
   lookups:  Window,
   messages: Window,
   pause:    Option<Pause>,
   queued:   usize,
   counts:   HashMap<(String, RouteClass), Counts>,
}

impl Budget {
   #[must_use]
   pub fn new(now: Instant) -> Self {
      Self {
         global:   Bucket::new(BURST, REFILL, now),
         plugins:  HashMap::new(),
         lookups:  Window::new(LOOKUPS_PER_MINUTE),
         messages: Window::new(MESSAGES_PER_MINUTE),
         pause:    None,
         queued:   0,
         counts:   HashMap::new(),
      }
   }

   const fn window(&mut self, class: RouteClass) -> Option<&mut Window> {
      match class {
         RouteClass::Profile | RouteClass::Member => Some(&mut self.lookups),
         RouteClass::Messages => Some(&mut self.messages),
         RouteClass::Other => None,
      }
   }

   /// Why and for how much longer plugin requests stand down, if they do.
   #[must_use]
   pub fn paused(&self, now: Instant) -> Option<(PauseReason, Duration)> {
      self
         .pause
         .filter(|pause| pause.until > now)
         .map(|pause| (pause.reason, pause.until - now))
   }

   /// Takes what a `class` request of `plugin`'s costs, or returns how long
   /// until it can.
   ///
   /// # Errors
   /// How long to wait when the budget is spent or paused.
   pub fn try_take(&mut self, plugin: &str, class: RouteClass, now: Instant) -> Result<(), Duration> {
      let paused = self.paused(now).map_or(Duration::ZERO, |(_, left)| left);
      let own = self
         .plugins
         .entry(plugin.to_owned())
         .or_insert_with(|| Bucket::new(PLUGIN_BURST, PLUGIN_REFILL, now))
         .wait(now);
      let global = self.global.wait(now);
      let route = self.window(class).map_or(Duration::ZERO, |window| window.wait(now));
      let wait = paused.max(own).max(global).max(route);
      if !wait.is_zero() {
         return Err(wait);
      }
      self.global.take();
      if let Some(bucket) = self.plugins.get_mut(plugin) {
         bucket.take();
      }
      if let Some(window) = self.window(class) {
         window.take(now);
      }
      Ok(())
   }

   /// Pauses plugin requests for `retry_after`, unless a longer pause holds
   /// them already. Returns whether this started or lengthened the pause.
   pub fn rate_limited(&mut self, retry_after: Duration, now: Instant) -> bool {
      self.hold(now + retry_after.min(MAX_RETRY_AFTER), PauseReason::RateLimit)
   }

   /// Pauses plugin requests for [`VERIFICATION_PAUSE`]. Returns whether they
   /// were not already paused for verification, so the user is told once.
   pub fn verification(&mut self, now: Instant) -> bool {
      let already = matches!(self.paused(now), Some((PauseReason::Verification, _)));
      self.hold(now + VERIFICATION_PAUSE, PauseReason::Verification);
      !already
   }

   fn hold(&mut self, until: Instant, reason: PauseReason) -> bool {
      if self.pause.is_some_and(|pause| pause.until >= until) {
         return false;
      }
      self.pause = Some(Pause { until, reason });
      true
   }

   fn count(&mut self, plugin: &str, class: RouteClass) -> &mut Counts {
      self.counts.entry((plugin.to_owned(), class)).or_default()
   }
}

static BUDGET: LazyLock<Mutex<Budget>> = LazyLock::new(|| Mutex::new(Budget::new(Instant::now())));

fn budget() -> MutexGuard<'static, Budget> {
   BUDGET.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Waits until `plugin` may send `method path`, and returns its kind.
///
/// # Errors
/// [`DiscordError::Budget`] when the wait would pass [`MAX_WAIT`], too many
/// requests wait already, or plugin requests are paused for longer.
pub fn admit(plugin: &str, method: &str, path: &str) -> Result<RouteClass, DiscordError> {
   let class = classify(method, path);
   let start = Instant::now();
   let mut queued = false;
   let mut held = budget();
   loop {
      let now = Instant::now();
      let wait = match held.try_take(plugin, class, now) {
         Ok(()) => {
            let counts = held.count(plugin, class);
            counts.sent += 1;
            if queued {
               counts.delayed += 1;
               held.queued -= 1;
            }
            return Ok(class);
         },
         Err(wait) => wait,
      };
      if now.saturating_duration_since(start) + wait > MAX_WAIT || (!queued && held.queued >= MAX_QUEUED) {
         if queued {
            held.queued -= 1;
         }
         held.count(plugin, class).rejected += 1;
         let reason = held
            .paused(now)
            .map_or("over the plugin request budget", |(reason, _)| reason.text());
         return Err(DiscordError::Budget {
            path: path.split('?').next().unwrap_or(path).to_owned(),
            reason,
            retry_after: wait,
         });
      }
      if !queued {
         queued = true;
         held.queued += 1;
      }
      drop(held);
      thread::sleep(wait.min(MAX_WAIT));
      held = budget();
   }
}

/// A 429's `retry_after` seconds.
fn retry_after(body: &[u8]) -> Option<Duration> {
   #[derive(serde::Deserialize)]
   struct Limited {
      retry_after: f64,
   }
   let limited = serde_json::from_slice::<Limited>(body).ok()?;
   (limited.retry_after.is_finite() && limited.retry_after >= 0.0)
      .then(|| Duration::from_secs_f64(limited.retry_after.min(MAX_RETRY_AFTER.as_secs_f64())))
}

/// Whether a 400, 401 or 403 asks for a captcha or a verified account.
#[must_use]
pub fn verification_like(status: i32, body: &[u8]) -> bool {
   /// "You need to verify your account in order to perform this action."
   const NEEDS_VERIFIED_ACCOUNT: i64 = 40002;
   if !matches!(status, 400 | 401 | 403) || body.is_empty() || body.len() > MAX_READ {
      return false;
   }
   let Ok(serde_json::Value::Object(answer)) = serde_json::from_slice::<serde_json::Value>(body)
   else {
      return false;
   };
   ["captcha_key", "captcha_sitekey", "captcha_service"]
      .iter()
      .any(|key| answer.contains_key(*key))
      || answer.get("code").and_then(serde_json::Value::as_i64) == Some(NEEDS_VERIFIED_ACCOUNT)
      || (status != 400
         && answer
            .get("message")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|message| message.to_ascii_lowercase().contains("verif")))
}

/// Up to a second, so paused requests don't all come back at once.
fn jitter() -> Duration {
   let nanos = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |since| since.subsec_nanos());
   Duration::from_millis(u64::from(nanos % 1000))
}

/// Pauses plugin requests on a 429 or a captcha or verification answer to
/// any API request, a plugin's or Discord's own. Never blocks for long, so
/// Discord's own threads may call it.
pub fn observe(status: i32, body: &[u8]) {
   if status == 429 {
      let retry = retry_after(body).unwrap_or(DEFAULT_RETRY_AFTER) + jitter();
      if budget().rate_limited(retry, Instant::now()) {
         log::warn!(
            "discord budget: Discord answered 429, plugin requests pause for {:.1} s",
            retry.as_secs_f64()
         );
      }
   } else if verification_like(status, body) && budget().verification(Instant::now()) {
      log::warn!(
         "discord budget: Discord asked for a captcha or verification, plugin requests stop for {} minutes",
         VERIFICATION_PAUSE.as_secs() / 60
      );
      // The platform's toast may want the UI thread, which this may be
      // running ahead of.
      let _ = thread::Builder::new()
         .name("budget-toast".to_owned())
         .spawn(|| {
            crate::toast(crate::i18n::t(
               "Discord doğrulama istedi: eklentilerin Discord isteklerine 30 dakika ara verildi",
            ));
         });
   }
}

/// Counts the answer to a request of `plugin`'s, after [`observe`].
pub fn answered(plugin: &str, class: RouteClass, status: i32) {
   if status == 429 {
      budget().count(plugin, class).limited += 1;
   }
}

#[derive(Serialize)]
struct Row<'a> {
   plugin: &'a str,
   route:  RouteClass,
   #[serde(flatten)]
   counts: Counts,
}

#[derive(Serialize)]
struct Paused {
   reason: PauseReason,
   ms:     u64,
}

#[derive(Serialize)]
struct Report<'a> {
   paused: Option<Paused>,
   queued: usize,
   rows:   Vec<Row<'a>>,
}

/// The debug shell's `/budget`: the pause, the queue, and each plugin's
/// counts per kind of request.
#[must_use]
pub fn report() -> Reply {
   let held = budget();
   let mut rows = held
      .counts
      .iter()
      .map(|((plugin, route), counts)| {
         Row {
            plugin: plugin.as_str(),
            route:  *route,
            counts: *counts,
         }
      })
      .collect::<Vec<_>>();
   rows.sort_by_key(|row| std::cmp::Reverse(row.counts.sent));
   let paused = held.paused(Instant::now()).map(|(reason, left)| {
      Paused {
         reason,
         ms: u64::try_from(left.as_millis()).unwrap_or(u64::MAX),
      }
   });
   remote::ok_json(&Report {
      paused,
      queued: held.queued,
      rows,
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   fn secs(secs: f64) -> Duration {
      Duration::from_secs_f64(secs)
   }

   #[test]
   fn classifies_routes() {
      assert_eq!(classify("GET", "/users/1/profile?with_mutual_guilds=true"), RouteClass::Profile);
      assert_eq!(classify("GET", "/guilds/1/members/2"), RouteClass::Member);
      assert_eq!(classify("GET", "/guilds/1/members/search?query=a"), RouteClass::Member);
      assert_eq!(classify("GET", "/channels/1/messages?around=2&limit=1"), RouteClass::Messages);
      assert_eq!(classify("POST", "/channels/1/messages"), RouteClass::Other);
      assert_eq!(classify("GET", "/users/@me"), RouteClass::Other);
   }

   #[test]
   fn the_global_bucket_bursts_then_refills() {
      let now = Instant::now();
      let mut budget = Budget::new(now);
      // Different plugins, so only the global bucket binds.
      for plugin in ["a", "b", "c", "d", "e"] {
         assert!(budget.try_take(plugin, RouteClass::Other, now).is_ok());
      }
      let wait = budget.try_take("f", RouteClass::Other, now).unwrap_err();
      assert_eq!(wait, REFILL);
      assert!(budget.try_take("f", RouteClass::Other, now + secs(1.0)).is_err());
      assert!(budget.try_take("f", RouteClass::Other, now + REFILL).is_ok());
      assert!(budget.try_take("g", RouteClass::Other, now + REFILL).is_err());
   }

   #[test]
   fn one_plugin_cannot_spend_the_others_share() {
      let now = Instant::now();
      let mut budget = Budget::new(now);
      for _ in 0..3 {
         assert!(budget.try_take("greedy", RouteClass::Other, now).is_ok());
      }
      assert_eq!(budget.try_take("greedy", RouteClass::Other, now), Err(PLUGIN_REFILL));
      assert!(budget.try_take("polite", RouteClass::Other, now).is_ok());
   }

   #[test]
   fn lookups_are_held_to_six_a_minute() {
      let start = Instant::now();
      let mut budget = Budget::new(start);
      let mut at = start;
      for sent in 0..LOOKUPS_PER_MINUTE {
         let class = if sent % 2 == 0 { RouteClass::Profile } else { RouteClass::Member };
         let plugin = format!("p{sent}");
         assert!(budget.try_take(&plugin, class, at).is_ok());
         at += REFILL;
      }
      let wait = budget.try_take("late", RouteClass::Profile, at).unwrap_err();
      assert_eq!(Some(wait), MINUTE.checked_sub(at - start));
      // Other requests are not held by the lookup window.
      assert!(budget.try_take("late", RouteClass::Other, at).is_ok());
      assert!(budget.try_take("later", RouteClass::Member, start + MINUTE).is_ok());
   }

   #[test]
   fn message_fetches_are_held_to_ten_a_minute() {
      let start = Instant::now();
      let mut budget = Budget::new(start);
      let mut at = start;
      for sent in 0..MESSAGES_PER_MINUTE {
         assert!(budget.try_take(&format!("p{sent}"), RouteClass::Messages, at).is_ok());
         at += REFILL;
      }
      assert!(budget.try_take("late", RouteClass::Messages, at).is_err());
      assert!(budget.try_take("late", RouteClass::Messages, start + MINUTE).is_ok());
   }

   #[test]
   fn a_429_pauses_every_plugin() {
      let now = Instant::now();
      let mut budget = Budget::new(now);
      let retry = retry_after(br#"{"message":"You are being rate limited.","retry_after":3.5,"global":false}"#)
         .unwrap();
      assert_eq!(retry, secs(3.5));
      assert!(budget.rate_limited(retry, now));
      assert_eq!(budget.paused(now), Some((PauseReason::RateLimit, retry)));
      assert_eq!(budget.try_take("any", RouteClass::Other, now), Err(retry));
      // A shorter 429 doesn't cut the pause short.
      assert!(!budget.rate_limited(secs(1.0), now));
      assert!(budget.try_take("any", RouteClass::Other, now + retry).is_ok());
      assert_eq!(retry_after(b"not json"), None);
   }

   #[test]
   fn a_verification_answer_pauses_for_half_an_hour_once() {
      let now = Instant::now();
      let mut budget = Budget::new(now);
      assert!(verification_like(400, br#"{"captcha_key":["captcha-required"],"captcha_sitekey":"x"}"#));
      assert!(verification_like(403, br#"{"message":"You need to verify your account in order to perform this action.","code":40002}"#));
      assert!(!verification_like(403, br#"{"message":"Missing Access","code":50001}"#));
      assert!(!verification_like(404, br#"{"captcha_key":["x"]}"#));
      assert!(!verification_like(400, br#"{"message":"Invalid Form Body","code":50035}"#));
      assert!(budget.verification(now));
      assert!(!budget.verification(now + secs(60.0)));
      assert!(matches!(budget.paused(now), Some((PauseReason::Verification, _))));
      // A 429 under it doesn't replace it.
      assert!(!budget.rate_limited(secs(5.0), now));
      assert!(budget.try_take("any", RouteClass::Other, now + VERIFICATION_PAUSE.saturating_sub(secs(1.0))).is_err());
      assert!(budget.try_take("any", RouteClass::Other, now + secs(60.0) + VERIFICATION_PAUSE).is_ok());
   }
}
