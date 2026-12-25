//! Tells the FourCord site which Discord accounts run FourCord, so every
//! client can show them the "4Cord kullanıcısı" badge ([`crate::badges`]
//! reads them back from `badges.json`'s `members`).
//!
//! Only the user ids of the accounts whose session Discord's own requests
//! carried go out (`POST {site}/api/users/seen`, `{"ids":[…]}`), never a
//! credential or anything else. Each id at most once per [`RESEND_AFTER`],
//! remembered in `home/seen.json`. The work runs on its own thread, woken
//! when a new account's session appears; a failed send is tried once more
//! after [`RETRY_AFTER`], then not again until the next start.

use std::{
   collections::HashMap,
   path::Path,
   sync::{
      Condvar,
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicU8,
         Ordering,
      },
   },
   time::{
      Duration,
      SystemTime,
      UNIX_EPOCH,
   },
};

use crate::atomic_file;

const FILE: &str = "seen.json";
/// How long an id the site has is not sent again.
const RESEND_AFTER: u64 = 12 * 60 * 60;
/// How long after a session appears the ids go, so accounts signed in
/// together go in one request.
const SETTLE: Duration = Duration::from_secs(5);
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
/// Ids one request carries at most, as the site takes them.
const MAX_IDS: usize = 5;
/// Ids sent longer ago than this are dropped from the file.
const FORGET_AFTER: u64 = 30 * 24 * 60 * 60;

#[derive(Default)]
struct Wake {
   /// A session appeared that the worker has not looked at yet.
   pending: bool,
   /// The worker was started this run (it ends after its retry fails).
   started: bool,
}

static WAKE: Mutex<Wake> = Mutex::new(Wake {
   pending: false,
   started: false,
});
static WOKEN: Condvar = Condvar::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Called when Discord's requests carry a new account's session. Cheap: it
/// only wakes the worker, starting it the first time.
pub fn note_session() {
   if crate::platform().is_none() {
      return;
   }
   let mut wake = lock(&WAKE);
   wake.pending = true;
   if !wake.started {
      wake.started = true;
      if let Err(err) = std::thread::Builder::new().name("seen".to_owned()).spawn(run) {
         log::warn!("seen: no thread to register accounts: {err}");
      }
   }
   drop(wake);
   WOKEN.notify_one();
}

/// Why a send failed, each warned about once a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
   /// 400: the site refused the ids; sending them again won't help.
   BadInput,
   /// 429.
   RateLimited,
   /// Any other status.
   Status,
   /// No answer.
   Network,
}

static WARNED: AtomicU8 = AtomicU8::new(0);

impl Failure {
   const fn bit(self) -> u8 {
      match self {
         Self::BadInput => 1,
         Self::RateLimited => 2,
         Self::Status => 4,
         Self::Network => 8,
      }
   }

   fn warn(self, detail: &str) {
      if WARNED.fetch_or(self.bit(), Ordering::AcqRel) & self.bit() == 0 {
         log::warn!("seen: registering accounts with the site failed ({self:?}): {detail}");
      }
   }
}

fn run() {
   let mut retried = false;
   loop {
      let mut wake = lock(&WAKE);
      while !wake.pending {
         // Ids come due again while Discord stays open.
         let (next, waited) = WOKEN
            .wait_timeout(wake, Duration::from_secs(RESEND_AFTER))
            .unwrap_or_else(PoisonError::into_inner);
         wake = next;
         if waited.timed_out() {
            break;
         }
      }
      drop(wake);
      std::thread::sleep(SETTLE);
      lock(&WAKE).pending = false;
      match send_due() {
         Ok(()) => retried = false,
         Err(Failure::BadInput) => return,
         Err(_) if retried => return,
         Err(_) => {
            retried = true;
            std::thread::sleep(RETRY_AFTER);
            lock(&WAKE).pending = true;
         },
      }
   }
}

/// Sends the ids that are due, in requests of [`MAX_IDS`].
fn send_due() -> Result<(), Failure> {
   let Some(path) = crate::state().map(|state| state.home.join(FILE)) else {
      return Ok(());
   };
   let mut sent = load(&path);
   let now = unix_now();
   let users = crate::discord::session_users();
   let due = due(&sent, &users, now);
   if due.is_empty() {
      // Without this a throttled run leaves no trace and looks like it never ran.
      log::info!(
         "seen: nothing to send, {} session account(s) already registered within 12 h",
         users.len()
      );
   }
   for ids in due.chunks(MAX_IDS) {
      post(ids)?;
      for &id in ids {
         sent.insert(id, now);
      }
      save(&path, &sent, now);
      log::info!("seen: registered {} account(s) with the site", ids.len());
   }
   Ok(())
}

fn post(ids: &[u64]) -> Result<(), Failure> {
   let url = format!("{}/api/users/seen", crate::community::site());
   match crate::fetch::post_json(&url, body(ids)) {
      Ok(response) if (200..300).contains(&response.status) => Ok(()),
      Ok(response) => {
         let failure = match response.status {
            400 => Failure::BadInput,
            429 => Failure::RateLimited,
            _ => Failure::Status,
         };
         log::info!("seen: registering {} account(s) failed: HTTP {}", ids.len(), response.status);
         failure.warn(&format!("HTTP {}", response.status));
         Err(failure)
      },
      Err(err) => {
         log::info!("seen: registering {} account(s) failed: {err}", ids.len());
         Failure::Network.warn(&err.to_string());
         Err(Failure::Network)
      },
   }
}

/// The request body: `{"ids":["<id>", …]}`.
fn body(ids: &[u64]) -> Vec<u8> {
   let ids = ids.iter().map(u64::to_string).collect::<Vec<_>>();
   serde_json::to_vec(&serde_json::json!({ "ids": ids })).unwrap_or_default()
}

/// Whether `id` reads as a snowflake the site takes (17 to 20 digits).
const fn snowflake(id: u64) -> bool {
   id >= 10_000_000_000_000_000
}

/// The ids of `users` to send at `now`: valid, once each, in order, and not
/// sent within [`RESEND_AFTER`]. One sent "in the future" (the clock went
/// back) is due again.
fn due(sent: &HashMap<u64, u64>, users: &[u64], now: u64) -> Vec<u64> {
   let mut due = Vec::new();
   for &user in users {
      if !snowflake(user) || due.contains(&user) {
         continue;
      }
      let fresh = sent
         .get(&user)
         .is_some_and(|&at| at <= now.saturating_add(RESEND_AFTER) && now.saturating_sub(at) < RESEND_AFTER);
      if !fresh {
         due.push(user);
      }
   }
   due
}

fn unix_now() -> u64 {
   SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// `seen.json`: when each id was last sent, in Unix seconds.
fn load(path: &Path) -> HashMap<u64, u64> {
   std::fs::read(path)
      .ok()
      .and_then(|bytes| serde_json::from_slice::<HashMap<String, u64>>(&bytes).ok())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|(id, at)| Some((id.parse().ok()?, at)))
      .collect()
}

fn save(path: &Path, sent: &HashMap<u64, u64>, now: u64) {
   let kept = sent
      .iter()
      .filter(|&(_, &at)| now.saturating_sub(at) < FORGET_AFTER)
      .map(|(id, &at)| (id.to_string(), at))
      .collect::<HashMap<_, _>>();
   let Ok(bytes) = serde_json::to_vec(&kept) else {
      return;
   };
   if let Err(err) = atomic_file::replace(path, &bytes) {
      log::warn!("seen: saving {FILE}: {err}");
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   const A: u64 = 123_456_789_012_345_678;
   const B: u64 = 223_456_789_012_345_678;

   #[test]
   fn ids_go_once_per_twelve_hours() {
      let now = 1_800_000_000;
      let mut sent = HashMap::new();
      assert_eq!(due(&sent, &[A, B, A], now), [A, B]);
      sent.insert(A, now - RESEND_AFTER + 1);
      sent.insert(B, now - RESEND_AFTER);
      assert_eq!(due(&sent, &[A, B], now), [B]);
      // Sent "later" than now by more than a period: the clock went back.
      sent.insert(A, now + RESEND_AFTER + 1);
      assert_eq!(due(&sent, &[A], now), [A]);
      // Not snowflakes.
      assert!(due(&HashMap::new(), &[0, 42, 9_999_999_999_999_999], now).is_empty());
   }

   #[test]
   fn the_body_is_ids_only() {
      let out: serde_json::Value = serde_json::from_slice(&body(&[A, B])).unwrap();
      assert_eq!(out, serde_json::json!({ "ids": [A.to_string(), B.to_string()] }));
   }

   #[test]
   fn the_file_keeps_recent_ids() {
      let dir = std::env::temp_dir().join(format!("fourcord-seen-{}", std::process::id()));
      std::fs::create_dir_all(&dir).unwrap();
      let path = dir.join(FILE);
      let now = 1_800_000_000;
      let sent = HashMap::from([(A, now), (B, now - FORGET_AFTER)]);
      save(&path, &sent, now);
      assert_eq!(load(&path), HashMap::from([(A, now)]));
      std::fs::write(&path, b"not json").unwrap();
      assert!(load(&path).is_empty());
      std::fs::remove_dir_all(&dir).ok();
   }
}
