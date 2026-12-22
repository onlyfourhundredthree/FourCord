//! Same-directory replacement for runtime JSON files, written at once or
//! behind the caller.

use std::{
   collections::{
      BTreeMap,
      BTreeSet,
   },
   fs::{
      self,
      OpenOptions,
   },
   io::{
      self,
      ErrorKind,
      Write as _,
   },
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Condvar,
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicU64,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// How long a change waits for the ones after it before it is written, from
/// the first change, so a file that keeps changing still reaches the disk
/// this often.
const SETTLE: Duration = Duration::from_millis(300);

/// How long [`flush_all`] waits for a write already under way.
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// Errors logged at most this often, the rest counted into the next one.
const ERROR_EVERY: Duration = Duration::from_secs(30);

/// Files [`write_behind`] queued, each with its latest bytes, and the ones
/// being written now, which nothing else writes until they're done.
struct Queue {
   pending: BTreeMap<PathBuf, Pending>,
   writing: BTreeSet<PathBuf>,
   started: bool,
}

struct Pending {
   bytes: Vec<u8>,
   due:   Instant,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
   pending: BTreeMap::new(),
   writing: BTreeSet::new(),
   started: false,
});
/// Signals a queued change to the writer and a finished write to flushes.
static CHANGED: Condvar = Condvar::new();

fn queue() -> MutexGuard<'static, Queue> {
   QUEUE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes `bytes` to `path` soon on the writer thread, replacing what an
/// earlier call queued for it, so the caller never waits on the disk.
pub fn write_behind(path: &Path, bytes: Vec<u8>) {
   let mut queue = queue();
   if let Some(pending) = queue.pending.get_mut(path) {
      pending.bytes = bytes;
      return;
   }
   if !queue.started {
      let started = std::thread::Builder::new()
         .name("phoenix-file-writer".to_owned())
         .spawn(write_due);
      if let Err(err) = started {
         drop(queue);
         log::error!("file writer: could not start its thread, writing in place: {err}");
         // Nothing for this path is queued, so it might only be under way.
         write_after(path, &bytes);
         return;
      }
      queue.started = true;
   }
   let due = Instant::now().checked_add(SETTLE).unwrap_or_else(Instant::now);
   queue.pending.insert(path.to_owned(), Pending { bytes, due });
   drop(queue);
   CHANGED.notify_all();
}

/// Writes what is queued for `path` now, on the caller, after any write of it
/// already under way.
pub fn flush(path: &Path) {
   let mut queue = queue();
   while queue.writing.contains(path) {
      queue = CHANGED.wait(queue).unwrap_or_else(PoisonError::into_inner);
   }
   let Some(pending) = queue.pending.remove(path) else {
      return;
   };
   queue.writing.insert(path.to_owned());
   drop(queue);
   write_claimed(path, &pending.bytes);
}

/// Writes everything queued now, on the caller, for an exit. A write already
/// under way gets [`FLUSH_WAIT`] to finish.
pub fn flush_all() {
   let deadline = Instant::now().checked_add(FLUSH_WAIT).unwrap_or_else(Instant::now);
   let mut queue = queue();
   loop {
      let ready = queue
         .pending
         .keys()
         .filter(|path| !queue.writing.contains(*path))
         .cloned()
         .collect::<Vec<_>>();
      let mut claimed = Vec::with_capacity(ready.len());
      for path in ready {
         if let Some(pending) = queue.pending.remove(&path) {
            queue.writing.insert(path.clone());
            claimed.push((path, pending.bytes));
         }
      }
      if !claimed.is_empty() {
         drop(queue);
         for (path, bytes) in claimed {
            write_claimed(&path, &bytes);
         }
         queue = self::queue();
         continue;
      }
      let now = Instant::now();
      if queue.pending.is_empty() || now >= deadline {
         return;
      }
      // Left only behind writes under way, which hold their paths.
      queue = CHANGED
         .wait_timeout(queue, deadline.saturating_duration_since(now))
         .unwrap_or_else(PoisonError::into_inner)
         .0;
   }
}

/// The writer thread: writes each file once its change has settled.
fn write_due() {
   let mut queue = queue();
   loop {
      let next = queue
         .pending
         .iter()
         .filter(|(path, _)| !queue.writing.contains(*path))
         .min_by_key(|(_, pending)| pending.due)
         .map(|(path, pending)| (path.clone(), pending.due));
      let Some((path, due)) = next else {
         queue = CHANGED.wait(queue).unwrap_or_else(PoisonError::into_inner);
         continue;
      };
      let now = Instant::now();
      if due > now {
         queue = CHANGED
            .wait_timeout(queue, due - now)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
         continue;
      }
      let Some(pending) = queue.pending.remove(&path) else {
         continue;
      };
      queue.writing.insert(path.clone());
      drop(queue);
      write_claimed(&path, &pending.bytes);
      queue = self::queue();
   }
}

/// Writes `bytes` to `path` once no other write of it is under way.
fn write_after(path: &Path, bytes: &[u8]) {
   let mut queue = queue();
   while queue.writing.contains(path) {
      queue = CHANGED.wait(queue).unwrap_or_else(PoisonError::into_inner);
   }
   queue.writing.insert(path.to_owned());
   drop(queue);
   write_claimed(path, bytes);
}

/// Writes `path`, which the caller marked as being written, then unmarks it,
/// even if the write unwinds.
fn write_claimed(path: &Path, bytes: &[u8]) {
   struct Claim<'a>(&'a Path);
   impl Drop for Claim<'_> {
      fn drop(&mut self) {
         queue().writing.remove(self.0);
         CHANGED.notify_all();
      }
   }
   let _claim = Claim(path);
   #[cfg(test)]
   tests::count_write(path);
   let _span = crate::perf::detail("file write behind", file_name(path));
   if let Err(err) = compare_and_replace(path, bytes) {
      log_error(path, &err);
   }
}

fn log_error(path: &Path, err: &io::Error) {
   static LAST: Mutex<Option<Instant>> = Mutex::new(None);
   static SUPPRESSED: AtomicU64 = AtomicU64::new(0);
   let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
   if last.is_some_and(|at| at.elapsed() < ERROR_EVERY) {
      SUPPRESSED.fetch_add(1, Ordering::Relaxed);
      return;
   }
   *last = Some(Instant::now());
   drop(last);
   match SUPPRESSED.swap(0, Ordering::Relaxed) {
      0 => log::error!("{}: {err}", path.display()),
      more => log::error!("{}: {err} ({more} more write errors not shown)", path.display()),
   }
}

/// Keep the old file until a complete replacement has been written and synced.
pub fn write_if_changed(path: &Path, bytes: &[u8]) -> io::Result<()> {
   let _span = crate::perf::detail("file write", file_name(path));
   compare_and_replace(path, bytes)
}

fn file_name(path: &Path) -> &str {
   path.file_name().and_then(|name| name.to_str()).unwrap_or("")
}

fn compare_and_replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
   match fs::read(path) {
      Ok(old) if old == bytes => return Ok(()),
      Ok(_) => {},
      Err(err) if err.kind() == ErrorKind::NotFound => {},
      Err(err) => return Err(err),
   }
   replace(path, bytes)
}

pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
   if let Some(parent) = path.parent() {
      fs::create_dir_all(parent)?;
   }
   let (tmp, mut file) = loop {
      let id = NEXT.fetch_add(1, Ordering::Relaxed);
      let tmp = path.with_file_name(format!(".fourcord-{}-{id}.tmp", std::process::id()));
      let mut options = OpenOptions::new();
      options.write(true).create_new(true);
      #[cfg(unix)]
      {
         use std::os::unix::fs::OpenOptionsExt as _;
         options.mode(0o600);
      }
      match options.open(&tmp) {
         Ok(file) => break (tmp, file),
         Err(err) if err.kind() == ErrorKind::AlreadyExists => {},
         Err(err) => return Err(err),
      }
   };
   let result = file.write_all(bytes).and_then(|()| file.sync_all());
   drop(file);
   let result = result.and_then(|()| fs::rename(&tmp, path));
   if result.is_err() {
      let _ = fs::remove_file(&tmp);
   }
   result
}

#[cfg(test)]
pub mod tests {
   use super::*;

   static WRITES: Mutex<BTreeMap<PathBuf, usize>> = Mutex::new(BTreeMap::new());

   pub fn count_write(path: &Path) {
      *WRITES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .entry(path.to_owned())
         .or_default() += 1;
   }

   /// Writes of `path` started so far.
   pub fn writes(path: &Path) -> usize {
      WRITES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(path)
         .copied()
         .unwrap_or(0)
   }

   /// Held by each test that queues writes, since [`flush_all`] in one would
   /// split another's burst.
   pub fn serial() -> MutexGuard<'static, ()> {
      static SERIAL: Mutex<()> = Mutex::new(());
      SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
   }

   pub fn temp(tag: &str) -> PathBuf {
      let dir = std::env::temp_dir().join(format!("fourcord-behind-{}-{tag}", std::process::id()));
      let _ = fs::remove_dir_all(&dir);
      dir.join(format!("{tag}.json"))
   }

   #[test]
   fn changes_in_a_burst_are_written_once_with_the_last() {
      let _serial = serial();
      let path = temp("burst");
      for n in 0..100 {
         write_behind(&path, format!("{{\"n\":{n}}}").into_bytes());
      }
      let deadline = Instant::now() + Duration::from_secs(10);
      while writes(&path) == 0 && Instant::now() < deadline {
         std::thread::sleep(Duration::from_millis(20));
      }
      flush(&path);
      assert_eq!(writes(&path), 1);
      assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"n":99}"#);
   }

   #[test]
   fn a_flush_writes_at_once_on_the_caller() {
      let _serial = serial();
      let path = temp("flush");
      write_behind(&path, b"first".to_vec());
      write_behind(&path, b"second".to_vec());
      flush(&path);
      assert_eq!(fs::read_to_string(&path).unwrap(), "second");
      assert_eq!(writes(&path), 1);
      // Nothing is left for the writer.
      flush_all();
      std::thread::sleep(SETTLE * 2);
      assert_eq!(writes(&path), 1);
   }

   #[test]
   fn flush_all_writes_every_queued_file() {
      let _serial = serial();
      let (a, b) = (temp("all-a"), temp("all-b"));
      write_behind(&a, b"a".to_vec());
      write_behind(&b, b"b".to_vec());
      flush_all();
      assert_eq!(fs::read_to_string(&a).unwrap(), "a");
      assert_eq!(fs::read_to_string(&b).unwrap(), "b");
   }
}
