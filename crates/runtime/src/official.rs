//! FourCord's own plugins, the only ones it loads or installs besides the
//! approved community ones. They are managed in the site's admin panel and
//! served from `<site>/api/official/index.json` (with each plugin's SHA-256)
//! and `<site>/api/official/<id>.js`, so adding, updating, disabling or
//! removing one needs no new FourCord release. `official-plugins/` in the
//! repository is only the copy built into this loader for a first run
//! without a network (`scripts/official-index.ps1` writes its index).
//!
//! FourCord installs an official plugin only as the exact file the index
//! lists, and an installed one follows the index: a changed hash updates it,
//! and an id the index dropped is removed. The last index read is kept in
//! `home/official.json`, so the list still works offline. Until one was
//! read, the index and the plugins this loader was built with stand in. A
//! file of any other name in the plugins folder is ignored.

use std::{
   path::PathBuf,
   sync::{
      LazyLock,
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use crate::{
   atomic_file,
   community,
   drafts,
   i18n::tf,
};

/// Where the site publishes the index and the plugins it lists, below the
/// site's address.
const PATH: &str = "/api/official/";
const CACHE: &str = "official.json";

/// Plugins that were official once and are not listed any more. A copy of one
/// that an older loader installed is removed even though no index this
/// loader read ever listed it.
const RETIRED: &[&str] = &["call-timer"];

/// The index this loader was built with: a bare list of entries, unlike the
/// site's `{ schema, plugins }`.
const COMPILED_INDEX: &str = include_str!("../../../official-plugins/index.json");

/// The source of official plugin `id` this loader was built with, for an
/// install that can't reach the network. Only plugins in the compiled index
/// need an arm.
#[must_use]
pub fn compiled(id: &str) -> Option<&'static str> {
   match id {
      "message-logger" => Some(include_str!("../../../official-plugins/message-logger.js")),
      "relationship-notifier" => {
         Some(include_str!("../../../official-plugins/relationship-notifier.js"))
      },
      "platform-indicators" => Some(include_str!("../../../official-plugins/platform-indicators.js")),
      "always-expand-roles" => Some(include_str!("../../../official-plugins/always-expand-roles.js")),
      "character-counter" => Some(include_str!("../../../official-plugins/character-counter.js")),
      "copy-file-contents" => Some(include_str!("../../../official-plugins/copy-file-contents.js")),
      "disable-call-idle" => Some(include_str!("../../../official-plugins/disable-call-idle.js")),
      "fix-images-quality" => Some(include_str!("../../../official-plugins/fix-images-quality.js")),
      "game-activity-toggle" => Some(include_str!("../../../official-plugins/game-activity-toggle.js")),
      _ => None,
   }
}

/// One official plugin as the index lists it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Official {
   /// The plugin's file name in `home/plugins`, and its name to the runtime.
   pub id:          String,
   /// The name the Plugins tab shows, as Vencord names the plugin.
   pub name:        String,
   pub description: String,
   #[serde(default)]
   pub tags:        Vec<String>,
   /// The `// @version` of the listed file.
   pub version:     String,
   /// The listed file's SHA-256, lowercase hex.
   pub sha256:      String,
}

impl Official {
   /// Where the listed file is published.
   #[must_use]
   pub fn url(&self) -> String {
      format!("{}{PATH}{}.js", community::site(), self.id)
   }

   /// Whether the entry is one FourCord can trust to name a file: a plain id
   /// and a full SHA-256.
   fn valid(&self) -> bool {
      let id_ok = !self.id.is_empty()
         && self.id.len() <= 48
         && self
            .id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
      let sha_ok = self.sha256.len() == 64
         && self
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
      id_ok && sha_ok && !self.name.is_empty()
   }
}

/// What the site's `index.json` holds.
#[derive(serde::Deserialize)]
struct Index {
   schema:  u32,
   plugins: Vec<Official>,
}

/// The entries of the site's `index.json` body. One bad entry rejects the
/// whole body, so a mistake on the site can't make installed plugins look
/// removed.
fn parse(body: &[u8]) -> Result<Vec<Official>, String> {
   let index: Index =
      serde_json::from_slice(body).map_err(|err| format!("official index.json: {err}"))?;
   if index.schema != 1 {
      return Err(format!("official index.json: unknown schema {}", index.schema));
   }
   check(index.plugins)
}

/// The entries of the index built into this loader.
fn parse_compiled(body: &[u8]) -> Result<Vec<Official>, String> {
   let entries: Vec<Official> =
      serde_json::from_slice(body).map_err(|err| format!("official index.json: {err}"))?;
   check(entries)
}

fn check(entries: Vec<Official>) -> Result<Vec<Official>, String> {
   let mut seen = std::collections::BTreeSet::new();
   for entry in &entries {
      if !entry.valid() || !seen.insert(entry.id.as_str()) {
         return Err(format!("official index.json: invalid or repeated entry {:?}", entry.id));
      }
   }
   Ok(entries)
}

static COMPILED: LazyLock<Vec<Official>> = LazyLock::new(|| {
   parse_compiled(COMPILED_INDEX.as_bytes()).unwrap_or_else(|err| {
      log::error!("the built-in {err}");
      Vec::new()
   })
});

/// The list as last fetched or cached: `None` until one of them filled it.
static LISTED: Mutex<Option<Vec<Official>>> = Mutex::new(None);
/// Whether a fetch is running.
static FETCHING: Mutex<bool> = Mutex::new(false);
/// When the last fetch started.
static FETCHED: Mutex<Option<Instant>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn cache_path() -> Option<PathBuf> {
   crate::state().map(|state| state.home.join(CACHE))
}

/// FourCord's official plugins: the fetched list, else the cached one, else
/// the one this loader was built with.
#[must_use]
pub fn list() -> Vec<Official> {
   let mut listed = lock(&LISTED);
   if listed.is_none() {
      let cached = cache_path()
         .and_then(|path| std::fs::read(path).ok())
         .and_then(|body| parse(&body).ok());
      match cached {
         Some(cached) => *listed = Some(cached),
         None => return COMPILED.clone(),
      }
   }
   listed.clone().unwrap_or_default()
}

#[must_use]
pub fn find(id: &str) -> Option<Official> {
   list().into_iter().find(|plugin| plugin.id == id)
}

/// The name to show for plugin `id`: an official plugin's listed name (Turkish
/// in the index) in the interface language, any other plugin's own id.
#[must_use]
pub fn display_name(id: &str) -> String {
   find(id).map_or_else(|| id.to_owned(), |plugin| translated_name(&plugin))
}

/// `plugin`'s listed name in the interface language.
#[must_use]
pub fn translated_name(plugin: &Official) -> String {
   crate::i18n::t(&plugin.name).to_owned()
}

/// Whether FourCord loads and installs a plugin named `name`.
#[must_use]
pub fn allowed(name: &str) -> bool {
   find(name).is_some()
}

/// What loading an installed official plugin's file should do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
   /// The file is the one the index lists.
   Run,
   /// The file differs, but the copy built into this loader is the listed one.
   Restore(&'static str),
   /// The file differs and no built-in copy matches: skip it and download it.
   Reinstall,
}

fn judge(entry: &Official, bytes: &[u8], bundled: Option<&'static str>) -> Verdict {
   if crate::sha256(bytes) == entry.sha256 {
      return Verdict::Run;
   }
   match bundled {
      Some(source) if crate::sha256(source.as_bytes()) == entry.sha256 => Verdict::Restore(source),
      _ => Verdict::Reinstall,
   }
}

/// Compares an installed copy of official plugin `id` with the index: the
/// loader only runs the exact file the index lists. `None` when `id` is not
/// official.
pub(crate) fn verify(id: &str, bytes: &[u8]) -> Option<Verdict> {
   let entry = find(id)?;
   let verdict = judge(&entry, bytes, compiled(id));
   match verdict {
      Verdict::Run => {},
      Verdict::Restore(_) => {
         log::warn!("{id}: the file is not the one the official index lists, restoring the built-in copy");
      },
      Verdict::Reinstall => {
         log::warn!("{id}: the file is not the one the official index lists, not loading it; downloading it again");
         lock(&MARKED).push(id.to_owned());
      },
   }
   Some(verdict)
}

/// Official plugins whose file did not match the index at load.
static MARKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Downloads again, in the background, every plugin [`verify`] rejected. The
/// download is checked against the index before it is saved and loaded.
pub(crate) fn reinstall_marked() {
   let ids = std::mem::take(&mut *lock(&MARKED));
   if ids.is_empty() {
      return;
   }
   std::thread::spawn(move || {
      for id in ids {
         match install(&id) {
            Ok(installed) => log::info!("official: reinstalled {installed}"),
            Err(err) => log::warn!("official: reinstalling {id}: {err}"),
         }
      }
      crate::refresh_settings();
   });
}

/// Downloads official plugin `id` and installs it, once its SHA-256 is the
/// listed one. Without a network the copy this loader was built with is
/// installed instead, and the next index read brings it up to date.
pub fn install(id: &str) -> Result<crate::installer::Installed, crate::Error> {
   let entry = find(id).ok_or_else(|| crate::Error::NotOfficial { name: id.to_owned() })?;
   let url = entry.url();
   let bytes = match crate::fetch::get(&url) {
      Ok(bytes) => bytes,
      Err(err) => {
         log::info!("{id}: {url} unavailable ({err}), using the built-in copy");
         return match compiled(id) {
            Some(source) => crate::add(id.to_owned(), source.as_bytes().to_vec(), "fourcord:bundled"),
            None => Err(err.into()),
         };
      },
   };
   let actual = crate::sha256(&bytes);
   if actual != entry.sha256 {
      return Err(crate::Error::HashMismatch {
         url,
         expected: entry.sha256,
         actual,
      });
   }
   crate::add(id.to_owned(), bytes, &url)
}

/// [`refresh`], when no fetch started in the last `max_age`.
pub fn refresh_if_stale(max_age: Duration) {
   let stale = lock(&FETCHED).is_none_or(|at| at.elapsed() >= max_age);
   if stale {
      refresh();
   }
}

/// Reads the index from the site in the background, unless a read is already
/// running, then brings installed official plugins in line with it.
pub fn refresh() {
   {
      let mut fetching = lock(&FETCHING);
      if *fetching {
         return;
      }
      *fetching = true;
   }
   *lock(&FETCHED) = Some(Instant::now());
   std::thread::spawn(|| {
      let url = format!("{}{PATH}index.json", community::site());
      let result = crate::fetch::get(&url)
         .map_err(|err| err.to_string())
         .and_then(|body| parse(&body).map(|entries| (entries, body)));
      match result {
         Ok((entries, body)) => {
            let previous = list();
            if let Some(path) = cache_path()
               && let Err(err) = atomic_file::replace(&path, &body)
            {
               log::warn!("official index: saving the cache: {err}");
            }
            *lock(&LISTED) = Some(entries);
            sync(&previous);
         },
         Err(err) => log::info!("official index: {err}"),
      }
      *lock(&FETCHING) = false;
      crate::refresh_settings();
   });
}

/// Removes installed plugins the list dropped (`previous` was the list before
/// it, and [`RETIRED`] covers ones no list this loader read ever had) and
/// updates the ones whose listed file changed.
fn sync(previous: &[Official]) {
   let Some(state) = crate::state() else {
      return;
   };
   let listed = list();
   let running = crate::plugins();
   let dropped = previous
      .iter()
      .map(|entry| entry.id.as_str())
      .chain(RETIRED.iter().copied())
      .filter(|id| !listed.iter().any(|entry| entry.id == *id));
   for id in dropped {
      // A community plugin or a draft that took the name is not ours to remove.
      if community::find(id).is_some() || drafts::is_draft(id) {
         continue;
      }
      let loaded = running.iter().any(|plugin| plugin.name == id);
      let file = state.plugins_dir().join(format!("{id}.js"));
      if loaded {
         log::warn!("{id}: no longer an official plugin, removing it");
         if let Err(err) = crate::uninstall(id) {
            log::error!("{id}: removing it failed: {err}");
            continue;
         }
      } else if file.exists() {
         // Skipped at load, so never running, but its file is still there.
         log::warn!("{id}: no longer an official plugin, deleting its file");
         if let Err(err) = std::fs::remove_file(&file) {
            log::error!("{id}: deleting {} failed: {err}", file.display());
            continue;
         }
      } else {
         continue;
      }
      crate::toast(&tf(
         "{} artık 4Cord'un resmi eklentileri arasında değil, kaldırıldı",
         &[&id],
      ));
   }
   for entry in &listed {
      if !running.iter().any(|plugin| plugin.name == entry.id && plugin.installed) {
         continue;
      }
      let Some(source) = crate::source(&entry.id) else {
         continue;
      };
      if entry.sha256 == crate::sha256(source.as_bytes()) {
         continue;
      }
      match install(&entry.id) {
         Ok(installed) => log::info!("official: updated {installed}"),
         Err(err) => log::warn!("official: updating {}: {err}", entry.id),
      }
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn entry(id: &str) -> Official {
      Official {
         id:          id.to_owned(),
         name:        "Test".to_owned(),
         description: "d".to_owned(),
         tags:        Vec::new(),
         version:     "1.0.0".to_owned(),
         sha256:      "ab".repeat(32),
      }
   }

   fn plugins_dir() -> std::path::PathBuf {
      std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../official-plugins")
   }

   #[test]
   fn the_compiled_index_parses_and_has_every_source() {
      let listed = parse_compiled(COMPILED_INDEX.as_bytes()).unwrap();
      assert!(!listed.is_empty());
      for plugin in &listed {
         let source = compiled(&plugin.id)
            .unwrap_or_else(|| panic!("{} is listed but has no compiled source", plugin.id));
         let header = crate::Header::from(source);
         assert!(header.description.is_some(), "{} has no @description", plugin.id);
         assert!(header.version.is_some(), "{} has no @version", plugin.id);
      }
      assert!(allowed("message-logger"));
      assert!(allowed("platform-indicators"));
      assert!(allowed("always-expand-roles"));
      assert!(allowed("character-counter"));
      assert!(allowed("copy-file-contents"));
      assert!(allowed("disable-call-idle"));
      assert!(allowed("fix-images-quality"));
      assert!(allowed("game-activity-toggle"));
      assert!(!allowed("call-timer"));
      assert!(!allowed("no-telemetry"));
   }

   /// Fails when a plugin changed without `scripts/official-index.ps1` running.
   #[test]
   fn the_index_matches_the_files() {
      let listed = parse_compiled(COMPILED_INDEX.as_bytes()).unwrap();
      for plugin in &listed {
         let path = plugins_dir().join(format!("{}.js", plugin.id));
         let bytes = std::fs::read(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
         assert_eq!(
            plugin.sha256,
            crate::sha256(&bytes),
            "{}.js changed: run scripts/official-index.ps1",
            plugin.id
         );
         let source = String::from_utf8(bytes).unwrap();
         assert_eq!(
            Some(plugin.version.as_str()),
            crate::Header::from(source.as_str()).version.as_deref(),
            "{}.js version differs: run scripts/official-index.ps1",
            plugin.id
         );
      }
      for file in std::fs::read_dir(plugins_dir()).unwrap().flatten() {
         let path = file.path();
         if path.extension().is_some_and(|ext| ext == "js") {
            let id = path.file_stem().unwrap().to_string_lossy();
            assert!(
               listed.iter().any(|plugin| plugin.id == id),
               "{id}.js is not listed in index.json"
            );
         }
      }
   }

   #[test]
   fn only_safe_entries_are_trusted() {
      assert!(entry("my-plugin").valid());
      assert!(!entry("../evil").valid(), "a path");
      assert!(!entry("Upper").valid(), "upper case");
      assert!(!entry("").valid(), "no id");
      let mut short = entry("x");
      short.sha256 = "abc".to_owned();
      assert!(!short.valid(), "a short hash");
      let index = |entries: &[Official]| {
         serde_json::to_vec(&serde_json::json!({ "schema": 1, "plugins": entries })).unwrap()
      };
      assert!(parse(&index(&[entry("a"), entry("b")])).is_ok());
      assert!(parse(&index(&[])).is_ok(), "every plugin switched off");
      assert!(parse(&index(&[entry("a"), entry("a")])).is_err(), "a repeat");
      assert!(parse(&index(&[entry("a"), entry("../b")])).is_err(), "one bad entry");
      assert!(parse(b"{}").is_err());
      assert!(parse(b"[]").is_err(), "the bare list is not the site's shape");
      assert!(parse(br#"{"schema":2,"plugins":[]}"#).is_err(), "an unknown schema");
   }

   /// Every compiled plugin's listed (Turkish) name has an English text.
   #[test]
   fn listed_names_are_translated() {
      for plugin in parse_compiled(COMPILED_INDEX.as_bytes()).unwrap() {
         assert!(
            crate::i18n::has_english(&plugin.name),
            "{:?} (the name of {}) has no English text",
            plugin.name,
            plugin.id
         );
      }
   }

   fn listed_as(source: &str) -> Official {
      Official {
         sha256: crate::sha256(source.as_bytes()),
         ..entry("message-logger")
      }
   }

   #[test]
   fn the_listed_file_runs() {
      let listed = listed_as("const a = 1;");
      assert_eq!(judge(&listed, b"const a = 1;", None), Verdict::Run);
   }

   #[test]
   fn a_cached_index_newer_than_the_built_in_copy_runs_the_updated_file() {
      let listed = listed_as("const newer = 1;");
      assert_eq!(judge(&listed, b"const newer = 1;", Some("const older = 1;")), Verdict::Run);
   }

   #[test]
   fn a_tampered_file_is_restored_when_the_built_in_copy_is_listed() {
      let listed = listed_as("const a = 1;");
      assert_eq!(
         judge(&listed, b"const evil = 1;", Some("const a = 1;")),
         Verdict::Restore("const a = 1;")
      );
   }

   #[test]
   fn a_tampered_file_is_downloaded_again_when_no_built_in_copy_is_listed() {
      let listed = listed_as("const newer = 1;");
      assert_eq!(judge(&listed, b"const evil = 1;", Some("const older = 1;")), Verdict::Reinstall);
      assert_eq!(judge(&listed, b"const evil = 1;", None), Verdict::Reinstall);
   }

   #[test]
   fn the_built_in_plugins_verify_and_a_changed_one_is_marked() {
      let source = compiled("message-logger").unwrap();
      assert_eq!(verify("message-logger", source.as_bytes()), Some(Verdict::Run));
      assert_eq!(verify("stranger", b"x"), None);
      assert_eq!(
         verify("message-logger", b"const evil = 1;"),
         Some(Verdict::Restore(source))
      );
   }

   #[test]
   fn official_ids_cannot_be_saved_by_hand() {
      assert!(matches!(
         crate::save_source("message-logger", "const evil = 1;".to_owned()),
         Err(crate::Error::OfficialReadOnly { .. })
      ));
   }

   #[test]
   fn unlisted_plugins_keep_their_id() {
      assert_eq!(display_name("not-an-official-plugin"), "not-an-official-plugin");
   }

   #[test]
   fn files_come_from_the_site() {
      assert_eq!(entry("a").url(), format!("{}/api/official/a.js", community::site()));
   }
}
