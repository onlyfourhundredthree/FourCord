//! The last lines phoenix logged, kept for the Console page.

use std::{
   collections::{
      BTreeMap,
      VecDeque,
   },
   fs,
   path::PathBuf,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU32,
         Ordering,
      },
      mpsc,
   },
};

use log::{
   Log,
   Metadata,
   Record,
};

const REDACTED: &str = "[redacted]";

const CAPACITY: usize = 200;

static LINES: Mutex<VecDeque<Line>> = Mutex::new(VecDeque::new());

/// A kept log line: its level, local time as `HH:MM:SS`, and text.
#[derive(Clone)]
pub struct Line {
   pub level: log::Level,
   pub time:  String,
   pub text:  String,
}

/// Whose secret settings a [`redact`] call replaces.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
   /// Every JS plugin, whose settings share one registry.
   Js,
   /// One wasm plugin, by name.
   Wasm(String),
}

struct Secrets {
   by_owner:      BTreeMap<Owner, Vec<String>>,
   /// Every owner's values, longest first, so a secret that contains another
   /// is replaced whole rather than leaving its ends around a shorter one.
   longest_first: Vec<String>,
}

static SECRETS: Mutex<Secrets> = Mutex::new(Secrets {
   by_owner:      BTreeMap::new(),
   longest_first: Vec::new(),
});

/// Sets the values `owner` keeps in secret settings, which every later line
/// is scrubbed of, each also in its URL-encoded form, since plugins put
/// tokens in query strings.
pub fn redact(owner: Owner, secrets: impl IntoIterator<Item = String>) {
   let mut all = Vec::new();
   for secret in secrets.into_iter().filter(|secret| !secret.is_empty()) {
      let encoded = url_encoded(&secret);
      if encoded != secret {
         all.push(encoded);
      }
      all.push(secret);
   }
   let mut secrets = SECRETS.lock().unwrap_or_else(PoisonError::into_inner);
   if all.is_empty() {
      secrets.by_owner.remove(&owner);
   } else {
      secrets.by_owner.insert(owner, all);
   }
   let mut longest_first = secrets
      .by_owner
      .values()
      .flatten()
      .cloned()
      .collect::<Vec<_>>();
   longest_first.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
   longest_first.dedup();
   secrets.longest_first = longest_first;
}

/// `text` as `encodeURIComponent` writes it.
#[must_use]
pub fn url_encoded(text: &str) -> String {
   text
      .bytes()
      .map(|byte| {
         if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            char::from(byte).to_string()
         } else {
            format!("%{byte:02X}")
         }
      })
      .collect()
}

fn scrub(mut line: String) -> String {
   for secret in &SECRETS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .longest_first
   {
      if line.contains(secret.as_str()) {
         line = line.replace(secret.as_str(), REDACTED);
      }
   }
   line
}

static PROBLEMS: AtomicU32 = AtomicU32::new(0);

/// How many warnings and errors have been logged so far, so a caller during
/// startup can tell whether a step it ran reported a problem.
#[must_use]
pub fn problems() -> u32 {
   PROBLEMS.load(Ordering::Relaxed)
}

/// How large the log file grows before it moves to `<file>.1`.
pub const LOG_LIMIT: u64 = 1024 * 1024;

/// Where [`Tee`] also sends lines, once [`persist`] set it up.
struct Persist {
   lines:        mpsc::Sender<String>,
   /// The file both the writer thread and [`URGENT`] lines write to.
   file:         std::sync::Arc<Mutex<LogFile>>,
   info_targets: &'static [&'static str],
}

static PERSIST: OnceLock<Persist> = OnceLock::new();

/// Info lines starting with one of these are written before `log` returns,
/// like warnings and errors, since they lead up to native crashes that end
/// the process before the writer thread gets to its queue.
const URGENT: &[&str] = &["theme creator:", "overlay detour ran", "pick:"];

/// Also appends every later warning and error to `path`, scrubbed like the
/// kept lines.
///
/// Info lines go too when their target starts with one of `info_targets`. A
/// thread of its own writes them, so logging never waits on the disk, except
/// for warnings, errors and [`URGENT`] lines, which are on disk (in the OS's
/// cache, which outlives a crash) once `log` returns. The file moves to
/// `<path>.1` past [`LOG_LIMIT`].
pub fn persist(path: PathBuf, info_targets: &'static [&'static str]) {
   if PERSIST.get().is_some() {
      return;
   }
   if let Some(dir) = path.parent() {
      let _ = fs::create_dir_all(dir);
   }
   let file = std::sync::Arc::new(Mutex::new(LogFile::new(path, LOG_LIMIT)));
   let opened = std::time::SystemTime::now()
      .duration_since(std::time::UNIX_EPOCH)
      .map_or(0, |since| since.as_secs());
   file
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .write(&format!("--- {} log opened, unix time {opened} ---\n", clock()));
   let (lines, written) = mpsc::channel::<String>();
   let writer = std::sync::Arc::clone(&file);
   let spawned = std::thread::Builder::new()
      .name("fourcord-log".to_owned())
      .spawn(move || {
         for line in written {
            writer
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .write(&line);
         }
      });
   if spawned.is_ok() {
      let _ = PERSIST.set(Persist {
         lines,
         file,
         info_targets,
      });
   }
}

/// Whether a line at `level` reading `text` is written before `log` returns.
fn urgent(level: log::Level, text: &str) -> bool {
   level <= log::Level::Warn || URGENT.iter().any(|prefix| text.starts_with(prefix))
}

/// A log file that moves to `<path>.1`, replacing the one before, once the
/// next line would take it past `limit`.
struct LogFile {
   path:  PathBuf,
   limit: u64,
   file:  Option<fs::File>,
   size:  u64,
}

impl LogFile {
   fn new(path: PathBuf, limit: u64) -> Self {
      let size = fs::metadata(&path).map_or(0, |meta| meta.len());
      Self {
         path,
         limit,
         file: None,
         size,
      }
   }

   /// Appends `line`. Never logs: it runs for every line logged.
   fn write(&mut self, line: &str) {
      use std::io::Write as _;

      let len = line.len() as u64;
      if self.size > 0 && self.size.saturating_add(len) > self.limit {
         self.rotate();
      }
      if self.file.is_none() {
         self.file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .ok();
      }
      let Some(file) = &mut self.file else {
         return;
      };
      if file.write_all(line.as_bytes()).is_ok() {
         self.size = self.size.saturating_add(len);
      } else {
         // Reopened for the next line.
         self.file = None;
      }
   }

   fn rotate(&mut self) {
      // Closed first: Windows renames no file that is open without sharing.
      self.file = None;
      let mut older = self.path.clone().into_os_string();
      older.push(".1");
      let _ = fs::remove_file(&older);
      let _ = fs::rename(&self.path, &older);
      self.size = fs::metadata(&self.path).map_or(0, |meta| meta.len());
   }
}

/// Logs through `L` and keeps a copy of each line.
pub struct Tee<L>(pub L);

impl<L: Log> Log for Tee<L> {
   fn enabled(&self, metadata: &Metadata<'_>) -> bool {
      self.0.enabled(metadata)
   }

   fn log(&self, record: &Record<'_>) {
      if !self.enabled(record.metadata()) {
         return;
      }
      if record.level() <= log::Level::Warn {
         PROBLEMS.fetch_add(1, Ordering::Relaxed);
      }
      let text = scrub(record.args().to_string());
      let time = clock();
      if let Some(persist) = PERSIST.get()
         && (record.level() <= log::Level::Warn
            || persist
               .info_targets
               .iter()
               .any(|target| record.target().starts_with(target)))
      {
         let line = format!("{time} {:<5} {text}\n", record.level());
         if urgent(record.level(), &text) {
            // Lines queued before it may land after it; a crash loses none.
            persist
               .file
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .write(&line);
         } else {
            // Unbounded, so it never waits on the writer thread or the disk.
            let _ = persist.lines.send(line);
         }
      }
      self.0.log(
         &Record::builder()
            .args(format_args!("{text}"))
            .metadata(record.metadata().clone())
            .module_path(record.module_path())
            .file(record.file())
            .line(record.line())
            .build(),
      );

      let line = Line {
         level: record.level(),
         time,
         text,
      };
      {
         let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
         if lines.len() == CAPACITY {
            lines.pop_front();
         }
         lines.push_back(line);
      }
      if let Some(platform) = crate::platform() {
         platform.logged(record.target());
      }
   }

   fn flush(&self) {
      self.0.flush();
   }
}

/// The local time of day.
#[cfg_attr(not(any(unix, windows)), allow(clippy::missing_const_for_fn))]
fn clock() -> String {
   #[cfg(unix)]
   {
      // SAFETY: `time` accepts null, and `localtime_r` only writes `tm`.
      let tm = unsafe {
         let now = libc::time(std::ptr::null_mut());
         let mut tm = std::mem::zeroed::<libc::tm>();
         libc::localtime_r(&raw const now, &raw mut tm);
         tm
      };
      format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
   }
   #[cfg(windows)]
   {
      #[repr(C)]
      struct SystemTime {
         year:         u16,
         month:        u16,
         day_of_week:  u16,
         day:          u16,
         hour:         u16,
         minute:       u16,
         second:       u16,
         milliseconds: u16,
      }

      #[link(name = "kernel32")]
      unsafe extern "system" {
         fn GetLocalTime(out: *mut SystemTime);
      }

      let mut st = SystemTime {
         year:         0,
         month:        0,
         day_of_week:  0,
         day:          0,
         hour:         0,
         minute:       0,
         second:       0,
         milliseconds: 0,
      };
      // SAFETY: `GetLocalTime` fills the `SYSTEMTIME` struct.
      unsafe { GetLocalTime(&raw mut st) };
      format!("{:02}:{:02}:{:02}", st.hour, st.minute, st.second)
   }
   #[cfg(not(any(unix, windows)))]
   String::new()
}

/// Every kept line, newest first.
pub fn lines() -> Vec<Line> {
   LINES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .rev()
      .cloned()
      .collect()
}

#[cfg(test)]
mod tests {
   use super::*;

   // One test with wasm owners only, since the secrets are process-wide and
   // the JS settings tests clear `Owner::Js` in parallel.
   #[test]
   fn scrubs_every_owners_secrets() {
      redact(Owner::Wasm("first".to_owned()), ["js-key".to_owned()]);
      redact(Owner::Wasm("translate".to_owned()), ["wasm key".to_owned()]);
      assert_eq!(
         scrub("js-key, wasm key, wasm%20key".to_owned()),
         "[redacted], [redacted], [redacted]",
      );

      redact(Owner::Wasm("first".to_owned()), ["abc".to_owned()]);
      redact(Owner::Wasm("translate".to_owned()), ["xabcx".to_owned()]);
      assert_eq!(scrub("xabcx".to_owned()), "[redacted]");

      redact(Owner::Wasm("translate".to_owned()), []);
      assert_eq!(scrub("xabcx wasm key".to_owned()), "x[redacted]x wasm key");
   }

   #[test]
   fn crash_leads_are_written_at_once() {
      assert!(urgent(log::Level::Warn, "anything"));
      assert!(urgent(log::Level::Info, "theme creator: opening"));
      assert!(urgent(log::Level::Info, "overlay detour ran via the Settings layer"));
      assert!(!urgent(log::Level::Info, "redraw: overlays changed"));
   }

   #[test]
   fn the_log_file_rotates_past_its_limit() {
      let dir = std::env::temp_dir().join(format!("fourcord-log-{}", std::process::id()));
      let _ = fs::remove_dir_all(&dir);
      fs::create_dir_all(&dir).unwrap();
      let path = dir.join("fourcord.log");
      let older = dir.join("fourcord.log.1");

      let mut file = LogFile::new(path.clone(), 32);
      file.write("first line, 20 b..\n");
      file.write("second line, 20 b.\n");
      assert_eq!(fs::read_to_string(&older).unwrap(), "first line, 20 b..\n");
      assert_eq!(fs::read_to_string(&path).unwrap(), "second line, 20 b.\n");

      // Only one older file is kept.
      file.write("third line, 20 b..\n");
      assert_eq!(fs::read_to_string(&older).unwrap(), "second line, 20 b.\n");
      assert_eq!(fs::read_to_string(&path).unwrap(), "third line, 20 b..\n");
      drop(file);

      // A later start picks up the size it left.
      let mut file = LogFile::new(path.clone(), 32);
      file.write("x\n");
      assert_eq!(fs::read_to_string(&path).unwrap(), "third line, 20 b..\nx\n");
      file.write("fourth line, 20 b.\n");
      assert_eq!(fs::read_to_string(&older).unwrap(), "third line, 20 b..\nx\n");
      drop(file);
      let _ = fs::remove_dir_all(&dir);
   }
}
