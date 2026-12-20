//! FourCord's own plugins, the only ones it loads or installs besides the
//! approved community ones. Their code is built into this loader from
//! `official-plugins/` (`scripts/official-index.ps1` writes its index), so a
//! plugin's update ships with the loader's own update and a site that hasn't
//! synced can never hold one back or serve an old one.
//!
//! The site switches them and says what they are: `<site>/api/official/switches.json`
//! names the ones switched off in its admin panel, which are not offered and
//! are removed where installed, and `<site>/api/official/index.json` lists
//! each one's name, description, tags, version and author, which is what the
//! Plugins tab shows. One the site has never heard of is on and keeps the
//! built-in description. The last lists read are kept in
//! `home/official-switches.json` and `home/official-index.json`, so they hold
//! offline.
//!
//! An installed official plugin runs only as the exact built-in file: any
//! other copy is put back. A file of any other name in the plugins folder is
//! ignored.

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

/// Where the site says which official plugins are switched off, below the
/// site's address.
const SWITCHES_PATH: &str = "/api/official/switches.json";
const CACHE: &str = "official-switches.json";

/// Where the site lists the official plugins it has, with what it says about
/// each one, below the site's address.
const INDEX_PATH: &str = "/api/official/index.json";
const INDEX_CACHE: &str = "official-index.json";

/// Plugins that were official once and are not listed any more. A copy of one
/// that an older loader installed is removed even though no index this
/// loader read ever listed it.
const RETIRED: &[&str] = &["call-timer", "copy-file-contents"];

/// The index this loader was built with: a bare list of entries, unlike the
/// site's `{ schema, plugins }`.
const COMPILED_INDEX: &str = include_str!("../../../official-plugins/index.json");

/// The source of official plugin `id` this loader was built with, the only
/// copy of it FourCord installs or runs. Every plugin in the compiled index
/// needs an arm.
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
   /// The author's Discord id, as the site's index names it.
   #[serde(default, rename = "authorId")]
   pub author_id:   Option<String>,
   /// The author's name, as the site resolved it.
   #[serde(default)]
   pub author:      Option<String>,
   /// The author's Discord avatar hash, when they have one.
   #[serde(default)]
   pub avatar:      Option<String>,
}

impl Official {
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

   /// The author's Discord id, when the index gave a plain one.
   #[must_use]
   pub fn author_id(&self) -> Option<u64> {
      self
         .author_id
         .as_deref()
         .filter(|id| (17..=20).contains(&id.len()))
         .and_then(|id| id.parse().ok())
   }

   /// The author's Discord profile.
   #[must_use]
   pub fn profile(&self) -> Option<String> {
      self.author_id().map(|id| format!("https://discord.com/users/{id}"))
   }

   /// The plugin's page on the FourCord site.
   #[must_use]
   pub fn page(&self) -> String {
      format!("{}/eklentiler/{}", community::site(), self.id)
   }
}

/// What the site's `switches.json` holds.
#[derive(serde::Deserialize)]
struct Switches {
   schema:   u32,
   disabled: Vec<String>,
}

/// The ids the site's `switches.json` body switches off. One bad id rejects
/// the whole body, so a mistake on the site switches nothing.
fn parse_switches(body: &[u8]) -> Result<Vec<String>, String> {
   let switches: Switches =
      serde_json::from_slice(body).map_err(|err| format!("official switches.json: {err}"))?;
   if switches.schema != 1 {
      return Err(format!("official switches.json: unknown schema {}", switches.schema));
   }
   let plain = |id: &str| {
      !id.is_empty()
         && id.len() <= 48
         && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
   };
   if let Some(bad) = switches.disabled.iter().find(|id| !plain(id)) {
      return Err(format!("official switches.json: invalid id {bad:?}"));
   }
   Ok(switches.disabled)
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

/// The ids the site switched off, as last fetched or cached: `None` until
/// one of them filled it.
static DISABLED: Mutex<Option<Vec<String>>> = Mutex::new(None);
/// What the site's index says about each official plugin, as last fetched or
/// cached: `None` until one of them filled it.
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

fn index_path() -> Option<PathBuf> {
   crate::state().map(|state| state.home.join(INDEX_CACHE))
}

/// The valid entries of the site's `index.json` body, or why it can't be read.
fn parse_index(body: &[u8]) -> Result<Vec<Official>, String> {
   #[derive(serde::Deserialize)]
   struct Index {
      schema:  u32,
      #[serde(default)]
      plugins: Vec<Official>,
   }
   let index: Index = serde_json::from_slice(body).map_err(|err| format!("official index.json: {err}"))?;
   if index.schema != 1 {
      return Err(format!("official index.json: unknown schema {}", index.schema));
   }
   Ok(index.plugins.into_iter().filter(|entry| entry.valid()).collect())
}

/// What the site says about the official plugins, read from the cache the
/// first time.
fn listed() -> Vec<Official> {
   let mut listed = lock(&LISTED);
   if listed.is_none() {
      *listed = Some(
         index_path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|body| parse_index(&body).ok())
            .unwrap_or_default(),
      );
   }
   listed.clone().unwrap_or_default()
}

/// `entry` as the site describes it, where the site lists it. Only what a
/// card shows comes from the site: the code stays the copy built into this
/// loader, whose SHA-256 is the one checked.
fn with_site(mut entry: Official, listed: &[Official]) -> Official {
   if let Some(found) = listed.iter().find(|found| found.id == entry.id) {
      entry.name = found.name.clone();
      entry.description = found.description.clone();
      entry.tags = found.tags.clone();
      entry.version = found.version.clone();
      entry.author_id = found.author_id.clone();
      entry.author = found.author.clone();
      entry.avatar = found.avatar.clone();
   }
   entry
}

/// FourCord's official plugins: the ones this loader was built with, less
/// the ones the site switched off (as last fetched, else cached), each shown
/// as the site describes it.
#[must_use]
pub fn list() -> Vec<Official> {
   let switched = {
      let mut disabled = lock(&DISABLED);
      if disabled.is_none() {
         *disabled = cache_path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|body| parse_switches(&body).ok());
      }
      switched_on(&COMPILED, disabled.as_deref().unwrap_or_default())
   };
   let listed = listed();
   switched.into_iter().map(|entry| with_site(entry, &listed)).collect()
}

/// `built_in` less the plugins `disabled` names and the retired ones.
fn switched_on(built_in: &[Official], disabled: &[String]) -> Vec<Official> {
   built_in
      .iter()
      .filter(|entry| !RETIRED.contains(&entry.id.as_str()) && !disabled.contains(&entry.id))
      .cloned()
      .collect()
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

/// Installs official plugin `id` from the copy this loader was built with.
pub fn install(id: &str) -> Result<crate::installer::Installed, crate::Error> {
   let not_official = || crate::Error::NotOfficial { name: id.to_owned() };
   find(id).ok_or_else(not_official)?;
   let source = compiled(id).ok_or_else(not_official)?;
   crate::add(id.to_owned(), source.as_bytes().to_vec(), "fourcord:bundled")
}

/// [`refresh`], when no fetch started in the last `max_age`.
pub fn refresh_if_stale(max_age: Duration) {
   let stale = lock(&FETCHED).is_none_or(|at| at.elapsed() >= max_age);
   if stale {
      refresh();
   }
}

/// Reads which plugins the site switched off and what it says about the ones
/// it lists, in the background, unless a read is already running, then brings
/// installed official plugins in line with that and with the copies built in.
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
      let site = community::site();
      let switches = crate::fetch::get(&format!("{site}{SWITCHES_PATH}"))
         .map_err(|err| err.to_string())
         .and_then(|body| parse_switches(&body).map(|disabled| (disabled, body)));
      let index = crate::fetch::get(&format!("{site}{INDEX_PATH}"))
         .map_err(|err| err.to_string())
         .and_then(|body| parse_index(&body).map(|entries| (entries, body)));
      let previous = list();
      match switches {
         Ok((disabled, body)) => {
            if let Some(path) = cache_path()
               && let Err(err) = atomic_file::replace(&path, &body)
            {
               log::warn!("official switches: saving the cache: {err}");
            }
            *lock(&DISABLED) = Some(disabled);
         },
         // Offline, the last switches read hold; the built-in copies still
         // replace older installed ones.
         Err(err) => log::info!("official switches: {err}"),
      }
      match index {
         Ok((entries, body)) => {
            if let Some(path) = index_path()
               && let Err(err) = atomic_file::replace(&path, &body)
            {
               log::warn!("official index: saving the cache: {err}");
            }
            *lock(&LISTED) = Some(entries);
         },
         // Offline, the last index read holds, so the cards keep what the
         // site last said about each plugin.
         Err(err) => log::info!("official index: {err}"),
      }
      sync(&previous);
      *lock(&FETCHING) = false;
      crate::refresh_settings();
   });
}

/// Removes installed plugins the site switched off (`previous` was the list
/// before, and [`RETIRED`] covers ones no longer built in) and puts the
/// built-in copy over any other installed one.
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
         author_id:   None,
         author:      None,
         avatar:      None,
      }
   }

   fn plugins_dir() -> std::path::PathBuf {
      std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../official-plugins")
   }

   #[test]
   fn the_site_only_switches_built_in_plugins_off() {
      let built_in = [entry("a"), entry("b"), entry("copy-file-contents")];
      let ids = |listed: Vec<Official>| listed.into_iter().map(|e| e.id).collect::<Vec<_>>();
      // Nothing heard from the site: every built-in plugin is on, the retired one isn't.
      assert_eq!(ids(switched_on(&built_in, &[])), ["a", "b"]);
      // An id the loader doesn't have changes nothing.
      assert_eq!(ids(switched_on(&built_in, &["b".to_owned(), "zzz".to_owned()])), ["a"]);
   }

   #[test]
   fn only_a_well_formed_switch_list_is_taken() {
      assert_eq!(parse_switches(br#"{"schema":1,"disabled":["a","b-2"]}"#).unwrap(), ["a", "b-2"]);
      assert!(parse_switches(br#"{"schema":1,"disabled":[]}"#).unwrap().is_empty());
      assert!(parse_switches(br#"{"schema":1,"disabled":["../evil"]}"#).is_err(), "a path");
      assert!(parse_switches(br#"{"schema":2,"disabled":[]}"#).is_err(), "an unknown schema");
      assert!(parse_switches(b"[]").is_err());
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
      assert!(check(vec![entry("a"), entry("b")]).is_ok());
      assert!(check(vec![entry("a"), entry("a")]).is_err(), "a repeat");
      assert!(check(vec![entry("a"), entry("../b")]).is_err(), "one bad entry");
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

   #[test]
   fn the_sites_index_is_read_and_its_invalid_entries_dropped() {
      let sha = "ab".repeat(32);
      let body = format!(
         r#"{{"schema":1,"plugins":[
            {{"id":"message-logger","name":"MessageLogger","description":"d","tags":["Sohbet"],"version":"2.0.0","sha256":"{sha}","authorId":"1078973188718993418","author":"Zemheri","avatar":"a_0123"}},
            {{"id":"../evil","name":"x","description":"","version":"1.0.0","sha256":"{sha}"}}
         ]}}"#
      );
      let entries = parse_index(body.as_bytes()).unwrap();
      assert_eq!(entries.len(), 1);
      assert_eq!(entries[0].version, "2.0.0");
      assert_eq!(entries[0].author_id(), Some(1_078_973_188_718_993_418));
      assert_eq!(entries[0].author.as_deref(), Some("Zemheri"));
      assert_eq!(
         entries[0].profile().as_deref(),
         Some("https://discord.com/users/1078973188718993418")
      );
      assert!(parse_index(br#"{"schema":2,"plugins":[]}"#).is_err());
   }

   #[test]
   fn the_site_describes_a_built_in_plugin_but_its_code_stays_the_built_in_one() {
      let built_in = entry("message-logger");
      let mut site = entry("message-logger");
      site.name = "Yeni Ad".to_owned();
      site.description = "yeni açıklama".to_owned();
      site.version = "9.9.9".to_owned();
      site.sha256 = "cd".repeat(32);
      site.author_id = Some("1078973188718993418".to_owned());
      site.author = Some("Zemheri".to_owned());
      let shown = with_site(built_in.clone(), &[site]);
      assert_eq!(shown.name, "Yeni Ad");
      assert_eq!(shown.description, "yeni açıklama");
      assert_eq!(shown.version, "9.9.9");
      assert_eq!(shown.author.as_deref(), Some("Zemheri"));
      assert_eq!(shown.sha256, built_in.sha256, "the file checked is still the built-in one");
      // A plugin the site says nothing about keeps what this loader was built with.
      assert_eq!(with_site(built_in.clone(), &[entry("other")]), built_in);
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
}
