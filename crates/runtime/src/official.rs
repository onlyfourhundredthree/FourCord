//! FourCord's own plugins, the only ones it loads or installs besides the
//! approved community ones. Their code lives on GitHub (`official-plugins/` on
//! `main`), and the FourCord site only publishes the list:
//! `<site>/api/official/index.json` names each one with its description, tags,
//! version, author and SHA-256, which is what the Plugins tab shows. The last
//! list read is kept in `home/official-index.json`, so it holds offline.
//!
//! The list is the site's when a valid, non-empty one is at hand (so a plugin
//! added on GitHub shows up without a loader update, and one removed there is
//! uninstalled), else the index built into this loader. An empty, failed or
//! invalid read never removes anything.
//!
//! A plugin's code is taken from the copy built into this loader when that is
//! the listed one, else downloaded from GitHub; either way only a file whose
//! SHA-256 is the listed one is installed or run, and any other copy is put
//! back or refused. A file of any other name in the plugins folder is ignored.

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

/// Where official plugin files are downloaded from: `<id>.js` is appended.
const CODE_URL: &str = "https://raw.githubusercontent.com/onlyfourhundredthree/FourCord/main/official-plugins/";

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
/// copy of it FourCord installs or runs. `build.rs` writes the body from the
/// compiled index, one arm per listed plugin, so none is added by hand.
#[must_use]
pub fn compiled(id: &str) -> Option<&'static str> {
   include!(concat!(env!("OUT_DIR"), "/official_compiled.rs"))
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
   /// An English name, for plugins the site added without an `i18n.rs` pair.
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub name_en:     Option<String>,
   /// An English description, likewise.
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub description_en: Option<String>,
}

impl Official {
   /// The listed description in the interface language: an `i18n.rs` pair,
   /// else `description_en` in English mode, else the Turkish text.
   #[must_use]
   pub fn translated_description(&self) -> String {
      localized(&self.description, self.description_en.as_deref())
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

/// The entries of the index built into this loader.
fn parse_compiled(body: &[u8]) -> Result<Vec<Official>, String> {
   let entries: Vec<Official> =
      serde_json::from_slice(body).map_err(|err| format!("official index.json: {err}"))?;
   check(entries)
}

fn check(mut entries: Vec<Official>) -> Result<Vec<Official>, String> {
   // A bad optional English text is dropped, as the site drops it, rather
   // than rejecting the whole index over it.
   let english = |text: &mut Option<String>| {
      *text = text
         .take()
         .map(|text| text.trim().to_owned())
         .filter(|text| !text.is_empty() && text.chars().count() <= 200);
   };
   for entry in &mut entries {
      english(&mut entry.name_en);
      english(&mut entry.description_en);
   }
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

fn index_path() -> Option<PathBuf> {
   crate::state().map(|state| state.home.join(INDEX_CACHE))
}

/// The entries of the site's `index.json` body, or why it can't be read. One
/// invalid entry or a repeated id rejects the whole body, so a partly broken
/// list never silently drops a plugin.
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
   check(index.plugins)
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

/// The official plugins: every `built_in` one (shown as the site describes it
/// where `listed` has it, so a truncated site list never drops one) plus the
/// `listed` ones this loader has no copy of, less the retired ones. A listed
/// id that `blocked` (a community plugin or a draft owns the name) is skipped.
fn choose(listed: &[Official], built_in: &[Official], blocked: impl Fn(&str) -> bool) -> Vec<Official> {
   // The site's entry wins unless this loader was built with a newer version
   // of the plugin: a site still listing an older copy (its cache, or a push
   // it hasn't read yet) must not hold a fresh loader's plugins back.
   let mut all: Vec<Official> = built_in
      .iter()
      .map(|entry| {
         listed
            .iter()
            .find(|site| site.id == entry.id)
            .filter(|site| crate::update::newer_version(&entry.version, &site.version) != Some(true))
            .unwrap_or(entry)
            .clone()
      })
      .collect();
   for site in listed {
      if !built_in.iter().any(|entry| entry.id == site.id) && !blocked(&site.id) {
         all.push(site.clone());
      }
   }
   all.retain(|entry| !RETIRED.contains(&entry.id.as_str()));
   all
}

#[cfg(test)]
thread_local! {
   /// How many times [`list`] ran on this thread, for tests that check a path
   /// never reaches it.
   static LISTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// [`list`] calls on this thread so far.
#[cfg(test)]
pub(crate) fn lists_on_this_thread() -> usize {
   LISTS.with(std::cell::Cell::get)
}

/// FourCord's official plugins: the ones this loader was built with, as the
/// site last listed them (fetched, else cached), plus ones only the site lists.
#[must_use]
pub fn list() -> Vec<Official> {
   #[cfg(test)]
   LISTS.with(|lists| lists.set(lists.get() + 1));
   choose(&listed(), &COMPILED, |id| community::find(id).is_some() || drafts::is_draft(id))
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
   localized(&plugin.name, plugin.name_en.as_deref())
}

/// `turkish` in the interface language: the `i18n.rs` pair wins, then the
/// index's own English text, then `turkish` itself.
fn localized(turkish: &str, english: Option<&str>) -> String {
   if crate::i18n::current() == crate::i18n::Language::English
      && !crate::i18n::has_english(turkish)
      && let Some(english) = english.filter(|text| !text.is_empty())
   {
      return english.to_owned();
   }
   crate::i18n::t(turkish).to_owned()
}

/// Whether FourCord loads and installs a plugin named `name`.
#[must_use]
pub fn allowed(name: &str) -> bool {
   find(name).is_some()
}

/// Whether `id` is a non-retired official plugin this loader was built with.
///
/// No community plugin may take such a name. Unlike [`allowed`] it never asks
/// the community list, which asks this while it fills its cache:
/// through [`list`]'s `blocked` that was a cycle back into the community
/// list's lock, which deadlocked the start once the cached site index named a
/// plugin this loader has no copy of.
#[must_use]
pub fn built_in(id: &str) -> bool {
   !RETIRED.contains(&id) && COMPILED.iter().any(|entry| entry.id == id)
}

/// What loading an installed official plugin's file should do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
   /// The file is the one the index lists or the one built into this loader.
   Run,
   /// The file is neither, but this loader has a copy: put that back.
   Restore(&'static str),
   /// The file is neither and there is no built-in copy: skip it and download it.
   Reinstall,
}

/// Trusted files are the listed one and the built-in one, so a stale index
/// after a loader update, or no index at all, never blocks the built-in copy.
fn judge(entry: &Official, bytes: &[u8], bundled: Option<&'static str>) -> Verdict {
   let actual = crate::sha256(bytes);
   if actual == entry.sha256 || bundled.is_some_and(|source| crate::sha256(source.as_bytes()) == actual) {
      return Verdict::Run;
   }
   bundled.map_or(Verdict::Reinstall, Verdict::Restore)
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

/// Installs official plugin `id`: the built-in copy when it is the listed one,
/// else the file downloaded from GitHub, which is saved only if its SHA-256 is
/// the listed one. When the download fails or differs, the built-in copy is
/// installed if there is one. Downloads, so call it off the UI thread.
pub fn install(id: &str) -> Result<crate::installer::Installed, crate::Error> {
   let entry = find(id).ok_or_else(|| crate::Error::NotOfficial { name: id.to_owned() })?;
   let bundled = compiled(id);
   if let Some(source) = bundled.filter(|source| crate::sha256(source.as_bytes()) == entry.sha256) {
      return crate::add(id.to_owned(), source.as_bytes().to_vec(), "fourcord:bundled");
   }
   match (download(&entry), bundled) {
      (Ok(body), _) => crate::add(id.to_owned(), body, "fourcord:github"),
      (Err(err), Some(source)) => {
         log::warn!("{id}: {err}; installing the built-in copy");
         crate::add(id.to_owned(), source.as_bytes().to_vec(), "fourcord:bundled")
      },
      (Err(err), None) => Err(err),
   }
}

/// The file `entry` lists, downloaded from GitHub and checked against its hash.
fn download(entry: &Official) -> Result<Vec<u8>, crate::Error> {
   let url = format!("{CODE_URL}{}.js", entry.id);
   let body = crate::fetch::get(&url)?;
   trusted(entry, &url, &body)?;
   Ok(body)
}

/// Whether `body` is the file `entry` lists.
fn trusted(entry: &Official, url: &str, body: &[u8]) -> Result<(), crate::Error> {
   let actual = crate::sha256(body);
   if actual == entry.sha256 {
      return Ok(());
   }
   Err(crate::Error::HashMismatch {
      url: url.to_owned(),
      expected: entry.sha256.clone(),
      actual,
   })
}

/// [`refresh`], when no fetch started in the last `max_age`.
pub fn refresh_if_stale(max_age: Duration) {
   let stale = lock(&FETCHED).is_none_or(|at| at.elapsed() >= max_age);
   if stale {
      refresh();
   }
}

/// Reads the site's list of official plugins in the background, unless a read
/// is already running, then brings installed official plugins in line with it:
/// a changed one is installed again (downloading from GitHub when the built-in
/// copy isn't the listed one) and a dropped one is removed.
pub fn refresh() {
   {
      let mut fetching = lock(&FETCHING);
      if *fetching {
         return;
      }
      *fetching = true;
   }
   *lock(&FETCHED) = Some(Instant::now());
   /// Clears [`FETCHING`] even if the fetch thread panics.
   struct Done;
   impl Drop for Done {
      fn drop(&mut self) {
         *lock(&FETCHING) = false;
      }
   }
   std::thread::spawn(|| {
      let _done = Done;
      let site = community::site();
      let index = crate::fetch::get(&format!("{site}{INDEX_PATH}"))
         .map_err(|err| err.to_string())
         .and_then(|body| parse_index(&body).map(|entries| (entries, body)));
      let previous = list();
      match index {
         Ok((entries, _)) if entries.is_empty() => log::info!("official index: empty, ignored"),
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
      crate::refresh_settings();
   });
}

/// Removes installed plugins the list dropped (`previous` was the list before,
/// and [`RETIRED`] covers old ones) and updates any other installed one whose
/// file is not the listed one.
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
      // Running the built-in copy is fine: only a verified download replaces
      // it, so a failed one doesn't rewrite the file on every refresh.
      let result = if compiled(&entry.id).is_some_and(|built_in| built_in == source) {
         download(entry).and_then(|body| crate::add(entry.id.clone(), body, "fourcord:github"))
      } else {
         install(&entry.id)
      };
      match result {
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
         name_en:     None,
         description_en: None,
      }
   }

   fn plugins_dir() -> std::path::PathBuf {
      std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../official-plugins")
   }

   fn ids(list: Vec<Official>) -> Vec<String> {
      list.into_iter().map(|e| e.id).collect()
   }

   #[test]
   fn the_site_adds_plugins_but_never_drops_built_in_ones() {
      let built_in = [entry("a"), entry("b"), entry("copy-file-contents")];
      // A truncated site list lacks "b": it stays. "brand-new" is added, the retired id is not.
      let mut site_a = entry("a");
      site_a.name = "Site".to_owned();
      let site = [site_a, entry("brand-new"), entry("call-timer")];
      let list = choose(&site, &built_in, |_| false);
      assert_eq!(ids(list.clone()), ["a", "b", "brand-new"]);
      assert_eq!(list[0].name, "Site", "site metadata wins for a shared id");
   }

   #[test]
   fn a_site_listing_an_older_copy_does_not_hold_back_the_built_in_one() {
      let mut ours = entry("a");
      ours.version = "1.5.2".to_owned();
      let mut stale = entry("a");
      stale.version = "1.5.1".to_owned();
      stale.name = "Site".to_owned();
      let list = choose(&[stale], &[ours.clone()], |_| false);
      assert_eq!(list[0].version, "1.5.2", "the newer built-in copy wins");
      let mut fresh = entry("a");
      fresh.version = "1.6.0".to_owned();
      let list = choose(&[fresh], &[ours], |_| false);
      assert_eq!(list[0].version, "1.6.0", "a newer site copy still wins");
   }

   #[test]
   fn a_site_id_owned_by_a_community_plugin_or_draft_is_skipped() {
      let built_in = [entry("a")];
      let site = [entry("a"), entry("taken"), entry("free")];
      let list = choose(&site, &built_in, |id| id == "taken" || id == "a");
      assert_eq!(ids(list), ["a", "free"], "a built-in id is never blocked");
   }

   #[test]
   fn no_usable_index_keeps_the_built_in_list() {
      let built_in = [entry("a"), entry("b"), entry("copy-file-contents")];
      assert_eq!(ids(choose(&[], &built_in, |_| false)), ["a", "b"]);
      assert!(parse_index(b"not json").is_err());
      assert!(parse_index(br#"{"schema":2,"plugins":[]}"#).is_err());
      assert!(parse_index(br#"{"schema":1,"plugins":[]}"#).unwrap().is_empty());
   }
   #[test]
   fn a_downloaded_file_is_accepted_only_with_the_listed_hash() {
      let listed = listed_as("const a = 1;");
      assert!(trusted(&listed, "u", b"const a = 1;").is_ok());
      assert!(matches!(
         trusted(&listed, "u", b"const evil = 1;"),
         Err(crate::Error::HashMismatch { .. })
      ));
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
      assert!(allowed("game-activity-toggle"));
      assert!(allowed("taskbar-click-fix"));
      assert!(!allowed("call-timer"));
      assert!(!allowed("no-telemetry"));
      assert!(built_in("message-logger"));
      assert!(!built_in("call-timer"), "retired");
      assert!(!built_in("no-telemetry"));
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
      // The site's panel commits new official plugins without touching
      // i18n.rs, and an untranslated name just shows in Turkish, so a missing
      // English name is reported rather than failing every later build.
      let missing: Vec<_> = parse_compiled(COMPILED_INDEX.as_bytes())
         .unwrap()
         .into_iter()
         .filter(|plugin| plugin.name_en.is_none() && !crate::i18n::has_english(&plugin.name))
         .map(|plugin| format!("{:?} ({})", plugin.name, plugin.id))
         .collect();
      if !missing.is_empty() {
         eprintln!("official plugin names without English text: {}", missing.join(", "));
      }
      // The ones translated by hand stay translated.
      assert!(crate::i18n::has_english("Mesaj Kaydedici"));
   }

   #[test]
   fn the_sites_index_is_read_and_one_invalid_entry_rejects_it() {
      let sha = "ab".repeat(32);
      let good = format!(
         r#"{{"id":"message-logger","name":"MessageLogger","description":"d","tags":["Sohbet"],"version":"2.0.0","sha256":"{sha}","authorId":"1078973188718993418","author":"Zemheri","avatar":"a_0123"}}"#
      );
      let bad = format!(r#"{{"id":"../evil","name":"x","description":"","version":"1.0.0","sha256":"{sha}"}}"#);
      let body = format!(r#"{{"schema":1,"plugins":[{good}]}}"#);
      assert!(parse_index(format!(r#"{{"schema":1,"plugins":[{good},{bad}]}}"#).as_bytes()).is_err());
      assert!(parse_index(format!(r#"{{"schema":1,"plugins":[{good},{good}]}}"#).as_bytes()).is_err());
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
   fn a_tampered_file_is_restored_or_downloaded_when_nothing_trusted_matches() {
      let listed = listed_as("const newer = 1;");
      assert_eq!(
         judge(&listed, b"const evil = 1;", Some("const older = 1;")),
         Verdict::Restore("const older = 1;")
      );
      assert_eq!(judge(&listed, b"const evil = 1;", None), Verdict::Reinstall);
   }

   #[test]
   fn the_built_in_file_runs_even_when_the_index_lists_another_hash() {
      let listed = listed_as("const newer = 1;");
      assert_eq!(judge(&listed, b"const older = 1;", Some("const older = 1;")), Verdict::Run);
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
