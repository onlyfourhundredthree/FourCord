//! Read-only SQL over Phoenix's cache, `<files>/store/<account>/cache.sqlite`.
//!
//! Every Phoenix shares the `(k TEXT PRIMARY KEY NOT NULL, v BLOB NOT NULL)
//! WITHOUT ROWID` schema, and the platform runs the query.

use std::{
   env,
   fs,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
      SystemTime,
   },
};

#[cfg(feature = "sqlite")]
use rusqlite::{
   Connection,
   config::DbConfig,
   OpenFlags,
   params_from_iter,
   types::ValueRef,
};
use serde::{
   Serialize,
   Serializer,
   ser::{
      SerializeMap,
      SerializeSeq,
   },
};

/// Keeps a careless `select *` from copying a whole message table into JS.
pub const ROW_LIMIT: usize = 10_000;

/// One column of one row.
#[derive(Serialize)]
#[serde(untagged)]
pub enum Cell {
   Null,
   Integer(i64),
   Float(f64),
   Text(String),
   Blob(Vec<u8>),
}

impl Cell {
   /// The text of a string column, or of a BLOB holding UTF-8, which is how
   /// Phoenix stores its JSON values.
   #[must_use]
   pub fn text(&self) -> Option<&str> {
      match self {
         Self::Text(text) => Some(text),
         Self::Blob(bytes) => str::from_utf8(bytes).ok(),
         Self::Null | Self::Integer(_) | Self::Float(_) => None,
      }
   }
}

/// A query result. Serializes as an array of objects keyed by column name.
pub struct Rows {
   pub columns: Vec<String>,
   pub rows:    Vec<Vec<Cell>>,
}

impl Rows {
   /// The `column` of the first row.
   #[must_use]
   pub fn first(&self, column: &str) -> Option<&Cell> {
      let at = self.columns.iter().position(|name| name == column)?;
      self.rows.first()?.get(at)
   }
}

impl Serialize for Rows {
   fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
      struct Row<'a>(&'a [String], &'a [Cell]);

      impl Serialize for Row<'_> {
         fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut map = serializer.serialize_map(Some(self.0.len()))?;
            for (name, cell) in self.0.iter().zip(self.1) {
               map.serialize_entry(name, cell)?;
            }
            map.end()
         }
      }

      let mut seq = serializer.serialize_seq(Some(self.rows.len()))?;
      for row in &self.rows {
         seq.serialize_element(&Row(&self.columns, row))?;
      }
      seq.end()
   }
}

#[derive(Debug, flub::Error)]
pub enum StoreError {
   #[error("no Phoenix store under {dir}")]
   Missing { dir: PathBuf },
   #[error("{message}")]
   Sql { message: String },
   #[error("phoenix has not started")]
   NotStarted,
   #[error(transparent)]
   Backend(Box<dyn std::error::Error + Send + Sync>),
}

/// The cache of the account Phoenix shows.
///
/// Desktop keeps every signed-in account syncing, so the newest write can be
/// any of them: it names the one in front in `session.json`. Otherwise, the
/// account written to last.
pub fn database(files: &Path) -> Result<PathBuf, StoreError> {
   let dir = files.join("store");
   if let Some(path) = front_account(files)
      .map(|id| dir.join(id).join("cache.sqlite"))
      .filter(|path| path.is_file())
   {
      return Ok(path);
   }
   fs::read_dir(&dir)
      .into_iter()
      .flatten()
      .filter_map(Result::ok)
      .map(|entry| entry.path().join("cache.sqlite"))
      .filter_map(|path| Some((fs::metadata(&path).ok()?.modified().ok()?, path)))
      .max()
      .map(|(_, path)| path)
      .ok_or(StoreError::Missing { dir })
}

/// How long the accounts `session.json` and the prefs name are kept before
/// the files are read again, so the many asks a frame makes cost no disk
/// work.
const NAMED_TTL: Duration = if cfg!(test) {
   Duration::ZERO
} else {
   Duration::from_secs(2)
};

/// Whether the platform holds a live client signed in as a user, set once by
/// a platform that keeps them.
static LIVE_CLIENT: OnceLock<fn(u64) -> bool> = OnceLock::new();

/// Lets [`front_account`] count `live` as proof an account runs.
pub fn set_live_client(live: fn(u64) -> bool) {
   let _ = LIVE_CLIENT.set(live);
}

/// Whether the account `id` runs now, by what this run saw of it: one of
/// Discord's API requests signed in as it, or a client the platform holds.
fn running(id: &str) -> bool {
   let Ok(user) = id.parse::<u64>() else {
      return false;
   };
   crate::discord::has_session(user) || LIVE_CLIENT.get().is_some_and(|live| live(user))
}

/// Where Desktop keeps its roaming files: `LIBDISCORD_ROAMING_DIR`, else on
/// Windows `%APPDATA%\DiscordPhoenix` and `%APPDATA%\<channel>\phoenix` for a
/// data root `%LOCALAPPDATA%\<channel>\phoenix` (Stable 102170 keeps
/// `session.json`, `accounts.json` and `roaming_prefs.json` in
/// `%APPDATA%\discord\phoenix`).
fn roaming_dirs(files: &Path) -> Vec<PathBuf> {
   let mut dirs = Vec::new();
   if let Some(dir) = env::var_os("LIBDISCORD_ROAMING_DIR").filter(|dir| !dir.is_empty()) {
      dirs.push(PathBuf::from(dir));
   }
   if cfg!(windows)
      && let Some(appdata) = env::var_os("APPDATA").filter(|dir| !dir.is_empty())
   {
      let appdata = PathBuf::from(appdata);
      dirs.push(appdata.join("DiscordPhoenix"));
      if let Some(channel) = files
         .file_name()
         .filter(|name| name.eq_ignore_ascii_case("phoenix"))
         .and_then(|_| files.parent()?.file_name())
      {
         dirs.push(appdata.join(channel).join("phoenix"));
      }
   }
   dirs.retain(|dir| dir.as_path() != files);
   dirs
}

/// What named the account [`front_account`] returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrontSource {
   /// `session.json`'s user, which runs this run.
   Session,
   /// The prefs' main account, which runs this run.
   Main,
   /// No named account runs yet: the one whose cache Discord wrote last.
   Guess,
}

impl FrontSource {
   /// Whether this run saw the account run: a request or a client of its own.
   #[must_use]
   pub const fn proven(self) -> bool {
      !matches!(self, Self::Guess)
   }

   /// For logs.
   #[must_use]
   pub const fn describe(self) -> &'static str {
      match self {
         Self::Session => "session.json (running)",
         Self::Main => "the prefs' main account (running)",
         Self::Guess => "the newest account cache (not running yet)",
      }
   }
}

/// The account Desktop runs.
///
/// `session.json`'s user first: Desktop starts with it and its switcher
/// rewrites it. Then `desktop.main_account` in `roaming_prefs.json` (Stable
/// 102170) or `device_prefs.json`. Either can name an account Desktop no
/// longer runs (Stable 102170: `session.json` two days old, naming an account
/// whose client never started), so `session.json`'s user gives way to the
/// prefs' one when only the latter has a session or client this run. Desktop
/// on Windows moves `session.json` into the roaming dir and keeps it in the
/// data root on a run that can't, so the newer copy goes first.
#[must_use]
pub fn front_account(files: &Path) -> Option<String> {
   front_account_from(files).map(|(id, _)| id)
}

/// [`front_account`], with what named it.
#[must_use]
pub fn front_account_from(files: &Path) -> Option<(String, FrontSource)> {
   front_account_by(files, running)
}

/// [`front_account`], with `running` telling which accounts run.
fn front_account_by(files: &Path, running: impl Fn(&str) -> bool) -> Option<(String, FrontSource)> {
   // The files are read under no other lock, and `running` runs after.
   let (sessions, mains) = named_accounts(files);
   pick_front(&sessions, &mains, running, |id| cache_written(files, id))
}

/// When Discord last wrote account `id`'s cache.
fn cache_written(files: &Path, id: &str) -> Option<SystemTime> {
   fs::metadata(files.join("store").join(id).join("cache.sqlite"))
      .ok()?
      .modified()
      .ok()
}

/// The front account out of `session.json`'s users and the prefs' main
/// accounts, each newest first.
///
/// Before any named account runs (a plugin asking at launch, before
/// Discord's first request), the one whose cache was written last stands in:
/// Stable 102170 kept a two-day-old `session.json` naming an account whose
/// cache was as old, while the account in use wrote its cache minutes before.
fn pick_front(
   sessions: &[String],
   mains: &[String],
   running: impl Fn(&str) -> bool,
   written: impl Fn(&str) -> Option<SystemTime>,
) -> Option<(String, FrontSource)> {
   let session = sessions.first();
   if let Some(id) = session.filter(|id| running(id)) {
      return Some((id.clone(), FrontSource::Session));
   }
   if let Some(id) = mains.iter().find(|id| running(id)) {
      return Some((id.clone(), FrontSource::Main));
   }
   // `session.json`'s user wins a tie, as when neither has a cache.
   let mut best: Option<(&String, Option<SystemTime>)> = None;
   for id in session.into_iter().chain(mains) {
      let at = written(id);
      if best.is_none_or(|(_, best_at)| at > best_at) {
         best = Some((id, at));
      }
   }
   best.map(|(id, _)| (id.clone(), FrontSource::Guess))
}

/// The users `session.json` names and the main accounts the prefs name, each
/// newest copy first, read at most once per [`NAMED_TTL`] for `files`.
fn named_accounts(files: &Path) -> (Vec<String>, Vec<String>) {
   type Named = (PathBuf, Instant, Vec<String>, Vec<String>);
   static NAMED: Mutex<Option<Named>> = Mutex::new(None);

   let fresh = NAMED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|(dir, at, ..)| dir.as_path() == files && at.elapsed() < NAMED_TTL)
      .map(|(_, _, sessions, mains)| (sessions.clone(), mains.clone()));
   if let Some(named) = fresh {
      return named;
   }
   let (sessions, mains) = read_named(files);
   *NAMED.lock().unwrap_or_else(PoisonError::into_inner) =
      Some((files.to_path_buf(), Instant::now(), sessions.clone(), mains.clone()));
   (sessions, mains)
}

fn read_named(files: &Path) -> (Vec<String>, Vec<String>) {
   #[derive(serde::Deserialize)]
   struct Session {
      user_id: String,
   }

   #[derive(serde::Deserialize)]
   struct Prefs {
      #[serde(rename = "desktop.main_account")]
      main_account: Option<String>,
   }

   fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<(SystemTime, T)> {
      let written = fs::metadata(path).ok()?.modified().ok()?;
      Some((written, serde_json::from_slice(&fs::read(path).ok()?).ok()?))
   }

   let dirs = std::iter::once(files.to_path_buf())
      .chain(roaming_dirs(files))
      .collect::<Vec<_>>();
   let mut sessions = dirs
      .iter()
      .filter_map(|dir| read::<Session>(&dir.join("session.json")))
      .map(|(written, session)| (written, session.user_id))
      .collect::<Vec<_>>();
   let mut mains = dirs
      .iter()
      .flat_map(|dir| [dir.join("roaming_prefs.json"), dir.join("device_prefs.json")])
      .filter_map(|path| read::<Prefs>(&path))
      .filter_map(|(written, prefs)| Some((written, prefs.main_account?)))
      .collect::<Vec<_>>();
   // Newest copy first within each source.
   sessions.sort_by_key(|&(written, _)| std::cmp::Reverse(written));
   mains.sort_by_key(|&(written, _)| std::cmp::Reverse(written));
   // An id, never a path.
   let ids = |named: Vec<(SystemTime, String)>| {
      named
         .into_iter()
         .map(|(_, id)| id)
         .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
         .collect::<Vec<_>>()
   };
   (ids(sessions), ids(mains))
}

/// The JSON in row `key` of Phoenix's `meta` table, like `me` or `selected`.
pub fn meta(database: &Path, key: &str) -> Result<Option<String>, StoreError> {
   let rows = query(
      database,
      "SELECT v FROM meta WHERE k = ?",
      &[key.to_owned()],
   )?;
   Ok(rows.first("v").and_then(Cell::text).map(str::to_owned))
}

/// The signed-in user, the `id` of the store's `me` row. It is read once per
/// account database, since a query from a plugin costs 20 to 30 ms on a phone.
#[must_use]
pub fn current_user(files: &Path) -> Option<u64> {
   #[derive(serde::Deserialize)]
   struct Me {
      id: serde_json::Value,
   }

   static KNOWN: Mutex<Option<(PathBuf, u64)>> = Mutex::new(None);
   let database = database(files).ok()?;
   let known = KNOWN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|(path, _)| *path == database)
      .map(|&(_, id)| id);
   if known.is_some() {
      return known;
   }
   let id = match serde_json::from_str::<Me>(&meta(&database, "me").ok()??).ok()?.id {
      serde_json::Value::String(text) => text.parse().ok()?,
      other => other.as_u64()?,
   };
   *KNOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some((database, id));
   Some(id)
}

/// The language Discord shows, like `tr` or `en-US`: the locale in the
/// `PreloadedUserSettings` protobuf Phoenix keeps in `user_settings_proto`.
/// `None` when the account never chose one, and Discord follows the system.
#[must_use]
pub fn discord_locale(files: &Path) -> Option<String> {
   let rows = query(
      &database(files).ok()?,
      "SELECT v FROM user_settings_proto WHERE k = 'settings.preloaded'",
      &[],
   )
   .ok()?;
   let bytes = match rows.first("v")? {
      Cell::Blob(bytes) => bytes.as_slice(),
      Cell::Text(text) => text.as_bytes(),
      Cell::Null | Cell::Integer(_) | Cell::Float(_) => return None,
   };
   settings_locale(bytes)
}

/// `localization.locale.value` of a `PreloadedUserSettings`: field 12, then
/// the `StringValue` in its field 1, whose string is field 1.
fn settings_locale(settings: &[u8]) -> Option<String> {
   let localization = proto_field(settings, 12)?;
   let locale = proto_field(proto_field(localization, 1)?, 1)?;
   let locale = str::from_utf8(locale).ok()?.trim();
   (!locale.is_empty() && locale.len() <= 16).then(|| locale.to_owned())
}

/// The bytes of the last length-delimited field `number` at the top level
/// of protobuf `message`, skipping the other fields.
fn proto_field(message: &[u8], number: u64) -> Option<&[u8]> {
   fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
      let mut value = 0u64;
      for shift in (0..64).step_by(7) {
         let byte = *bytes.get(*at)?;
         *at += 1;
         value |= u64::from(byte & 0x7F) << shift;
         if byte & 0x80 == 0 {
            return Some(value);
         }
      }
      None
   }

   let mut at = 0;
   let mut found = None;
   while at < message.len() {
      let key = varint(message, &mut at)?;
      match key & 7 {
         0 => {
            varint(message, &mut at)?;
         },
         1 => at = at.checked_add(8)?,
         2 => {
            let len = usize::try_from(varint(message, &mut at)?).ok()?;
            let end = at.checked_add(len).filter(|&end| end <= message.len())?;
            if key >> 3 == number {
               found = Some(&message[at..end]);
            }
            at = end;
         },
         5 => at = at.checked_add(4)?,
         _ => return None,
      }
   }
   (at == message.len()).then_some(found).flatten()
}

/// The guild `channel` is in, from the `<guild>:<channel>` key Phoenix keeps
/// it under, where DMs have guild 0.
#[must_use]
pub fn channel_guild(files: &Path, channel: u64) -> Option<u64> {
   let rows = query(
      &database(files).ok()?,
      "SELECT k FROM channels WHERE k LIKE ? LIMIT 1",
      &[format!("%:{channel:0>20}")],
   )
   .ok()?;
   let guild = rows.first("k")?.text()?.split_once(':')?.0.parse().ok()?;
   (guild != 0).then_some(guild)
}

/// Whether Phoenix keeps `channel`, under any guild.
#[must_use]
pub fn channel_known(files: &Path, channel: u64) -> bool {
   database(files)
      .ok()
      .and_then(|database| {
         query(
            &database,
            "SELECT k FROM channels WHERE k LIKE ? LIMIT 1",
            &[format!("%:{channel:0>20}")],
         )
         .ok()
      })
      .is_some_and(|rows| rows.first("k").is_some())
}

/// `channel`'s type as Discord numbers it, from the channel Phoenix keeps.
#[must_use]
pub fn channel_type(files: &Path, channel: u64) -> Option<u16> {
   #[derive(serde::Deserialize)]
   struct Channel {
      #[serde(rename = "type")]
      kind: u16,
   }
   let rows = query(
      &database(files).ok()?,
      "SELECT v FROM channels WHERE k LIKE ? LIMIT 1",
      &[format!("%:{channel:0>20}")],
   )
   .ok()?;
   serde_json::from_str::<Channel>(rows.first("v")?.text()?)
      .ok()
      .map(|channel| channel.kind)
}

/// Message `id`, from the `<channel>:<message>` key Phoenix keeps it under.
#[must_use]
pub fn message(files: &Path, id: u64) -> Option<serde_json::Value> {
   let rows = query(
      &database(files).ok()?,
      "SELECT v FROM messages WHERE k LIKE ? LIMIT 1",
      &[format!("%:{id:020}")],
   )
   .ok()?;
   serde_json::from_str(rows.first("v")?.text()?).ok()
}

/// Runs `sql` with `args` bound to its `?`s.
pub fn query(database: &Path, sql: &str, args: &[String]) -> Result<Rows, StoreError> {
   crate::platform()
      .ok_or(StoreError::NotStarted)?
      .query(database, sql, args)
}

/// Opens Phoenix's database read-only beside Phoenix's own connection.
///
/// On Linux and iOS, file locks belong to the process, so this second SQLite
/// inside Phoenix's process would take Phoenix's WAL locks as free, reset the
/// shared `-shm` index Phoenix has mapped (a `SIGBUS` in Phoenix's database
/// thread on Linux), and drop Phoenix's locks on close. The `unix-none` VFS
/// takes no locks, and in exclusive mode SQLite indexes the WAL in its own
/// memory and never opens `-shm`. `immutable` would skip the WAL too, which
/// holds every table of a new account until Phoenix's first checkpoint.
#[cfg(feature = "sqlite")]
fn open(database: &Path) -> rusqlite::Result<Connection> {
   let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
   if cfg!(windows) {
      return Connection::open_with_flags(database, flags);
   }
   let path = database
      .to_string_lossy()
      .replace('%', "%25")
      .replace('?', "%3f")
      .replace('#', "%23");
   let conn = Connection::open_with_flags(
      format!("file:{path}?vfs=unix-none"),
      flags | OpenFlags::SQLITE_OPEN_URI,
   )?;

   conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
   conn.query_row("PRAGMA locking_mode = EXCLUSIVE", [], |_| Ok(()))?;
   Ok(conn)
}

/// [`query`] over a bundled SQLite, for platforms that have no SQLite of their
/// own to reach.
#[cfg(feature = "sqlite")]
pub fn sqlite(database: &Path, sql: &str, args: &[String]) -> Result<Rows, StoreError> {
   let conn = open(database)?;
   let _ = conn.busy_timeout(Duration::from_secs(3));
   let mut stmt = conn.prepare(sql)?;
   let columns = stmt.column_names().map(str::to_owned).collect::<Vec<_>>();
   let col_count = columns.len();

   let mut cursor = stmt.query(params_from_iter(args.iter().map(String::as_str)))?;
   let mut rows = Vec::new();
   while rows.len() < ROW_LIMIT
      && let Some(row) = cursor.next()?
   {
      let mut cells = Vec::with_capacity(col_count);
      for index in 0..col_count {
         let cell = match row.get_ref(index)? {
            ValueRef::Null => Cell::Null,
            ValueRef::Integer(value) => Cell::Integer(value),
            ValueRef::Real(value) => Cell::Float(value),
            ValueRef::Text(bytes) => Cell::Text(String::from_utf8_lossy(bytes).into_owned()),
            ValueRef::Blob(bytes) => Cell::Blob(bytes.to_vec()),
         };
         cells.push(cell);
      }
      rows.push(cells);
   }
   Ok(Rows { columns, rows })
}

#[cfg(feature = "sqlite")]
impl From<rusqlite::Error> for StoreError {
   fn from(err: rusqlite::Error) -> Self {
      Self::Sql {
         message: err.to_string(),
      }
   }
}

#[cfg(test)]
mod tests {
   use std::time::{
      Duration,
      SystemTime,
   };

   use super::*;

   #[test]
   fn database_prefers_the_account_in_front() {
      let files = std::env::temp_dir().join(format!("phoenix-store-{}", std::process::id()));
      let _ = fs::remove_dir_all(&files);
      let cache = |id: &str, age: u64| {
         let dir = files.join("store").join(id);
         fs::create_dir_all(&dir).unwrap();
         let file = fs::File::create(dir.join("cache.sqlite")).unwrap();
         file
            .set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
         dir.join("cache.sqlite")
      };
      let front = cache("1", 60);
      let newest = cache("2", 0);
      cache("3", 120);
      assert_eq!(database(&files).unwrap(), newest);
      let prefs = |main: &str| {
         fs::write(
            files.join("device_prefs.json"),
            format!(r#"{{"desktop.main_account":"{main}","other":1}}"#),
         )
         .unwrap();
      };
      prefs("1");
      assert_eq!(database(&files).unwrap(), front);
      for unusable in ["4", "../2", ""] {
         prefs(unusable);
         assert_eq!(database(&files).unwrap(), newest);
      }
      prefs("3");
      fs::write(
         files.join("session.json"),
         r#"{"user_id":"1","server_time_ms":1}"#,
      )
      .unwrap();
      assert_eq!(database(&files).unwrap(), front);
      // `session.json` naming an account whose client never started this run
      // gives way to the running one `roaming_prefs.json` names.
      let stale = cache("5", 2 * 24 * 60 * 60);
      fs::write(
         files.join("session.json"),
         r#"{"user_id":"5","qos":{}}"#,
      )
      .unwrap();
      fs::write(
         files.join("roaming_prefs.json"),
         r#"{"desktop.main_account":"2","other":"1"}"#,
      )
      .unwrap();
      assert_eq!(
         front_account_by(&files, |id| id == "2"),
         Some(("2".to_owned(), FrontSource::Main))
      );
      // A running `session.json` account keeps its place.
      assert_eq!(
         front_account_by(&files, |_| true),
         Some(("5".to_owned(), FrontSource::Session))
      );
      // Before either runs (Stable 102170 at launch), the stale `session.json`
      // account gives way to the one whose cache Discord wrote last.
      assert_eq!(
         front_account_by(&files, |_| false),
         Some(("2".to_owned(), FrontSource::Guess))
      );
      fs::remove_file(files.join("roaming_prefs.json")).unwrap();
      fs::remove_file(files.join("device_prefs.json")).unwrap();
      assert_eq!(database(&files).unwrap(), stale);
      fs::remove_dir_all(&files).unwrap();
   }

   #[test]
   fn main_account_with_a_session_beats_a_session_json_one_without() {
      let ids = |list: &[&str]| list.iter().map(|&id| id.to_owned()).collect::<Vec<_>>();
      let (sessions, mains) = (ids(&["7"]), ids(&["8", "9"]));
      let session = |id: &str| id == "9";
      let none = |_: &str| None;
      let pick = |sessions: &[String], running: &dyn Fn(&str) -> bool| {
         pick_front(sessions, &mains, running, none)
      };
      assert_eq!(pick(&sessions, &session), Some(("9".to_owned(), FrontSource::Main)));
      assert_eq!(pick(&sessions, &|_| false), Some(("7".to_owned(), FrontSource::Guess)));
      assert_eq!(pick(&[], &|_| false), Some(("8".to_owned(), FrontSource::Guess)));
   }

   #[test]
   fn before_any_account_runs_the_newest_cache_stands_in() {
      let ids = |list: &[&str]| list.iter().map(|&id| id.to_owned()).collect::<Vec<_>>();
      let now = SystemTime::now();
      let day = Duration::from_hours(24);
      // Stable 102170: `session.json` names …9772 (cache two days old), the
      // prefs name …3418 (cache written this run).
      let written = |id: &str| match id {
         "9772" => Some(now - 2 * day),
         "3418" => Some(now),
         _ => None,
      };
      let (sessions, mains) = (ids(&["9772"]), ids(&["3418"]));
      assert_eq!(
         pick_front(&sessions, &mains, |_| false, written),
         Some(("3418".to_owned(), FrontSource::Guess))
      );
      // Once …3418 sends a request it is proven.
      assert_eq!(
         pick_front(&sessions, &mains, |id| id == "3418", written),
         Some(("3418".to_owned(), FrontSource::Main))
      );
      // A running `session.json` account still wins over a newer cache.
      assert_eq!(
         pick_front(&sessions, &mains, |id| id == "9772", written),
         Some(("9772".to_owned(), FrontSource::Session))
      );
      // With no caches, `session.json`'s user wins the tie.
      assert_eq!(
         pick_front(&sessions, &mains, |_| false, |_| None),
         Some(("9772".to_owned(), FrontSource::Guess))
      );
   }

   #[test]
   fn reads_the_locale_from_discords_settings() {
      // versions (field 1), a varint field, then localization (12) holding
      // locale (1) -> value (1) = "tr" and a timezone offset (2).
      let settings = [
         0x0A, 0x02, 0x08, 0x15, 0x10, 0x96, 0x01, 0x62, 0x09, 0x0A, 0x04, 0x0A, 0x02, b't',
         b'r', 0x10, 0xB4, 0x01,
      ];
      assert_eq!(settings_locale(&settings).as_deref(), Some("tr"));
      assert_eq!(settings_locale(&settings[..4]), None, "no localization");
      assert_eq!(settings_locale(&settings[..12]), None, "cut short");
      assert_eq!(settings_locale(&[0x62, 0x00]), None, "no locale chosen");
   }
}
