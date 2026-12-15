//! Community plugins: JS plugins users write in FourCord ([`crate::drafts`])
//! and send to the FourCord site, where the maintainers approve or reject
//! them. The site publishes the approved ones in `/api/index.json` with each
//! file's SHA-256.
//!
//! FourCord loads a community plugin only while that index lists it with the
//! exact SHA-256 of the file on disk, so a file changed after review never
//! runs, and one the maintainers take out of the index is removed. The last
//! index read is kept in `home/community.json` so approved plugins still load
//! offline.

use std::{
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
};

use crate::{
   atomic_file,
   permissions::{
      Permission,
      Permissions,
   },
};

/// The FourCord site, which `FOURCORD_SITE` replaces for testing a local copy.
pub const SITE: &str = "https://4cord.com";
const CACHE: &str = "community.json";

/// The FourCord site's address, without a trailing `/`.
#[must_use]
pub fn site() -> String {
   std::env::var("FOURCORD_SITE")
      .ok()
      .filter(|site| site.starts_with("https://") || site.starts_with("http://localhost"))
      .unwrap_or_else(|| SITE.to_owned())
      .trim_end_matches('/')
      .to_owned()
}

/// The approved list the maintainers publish.
#[must_use]
pub fn index_url() -> String {
   format!("{}/api/index.json", site())
}
/// The `index.json` layout this build reads.
const SCHEMA: u32 = 1;

/// One approved plugin as the index lists it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Entry {
   pub id:          String,
   pub name:        String,
   pub description: String,
   pub author:      String,
   pub version:     String,
   #[serde(default)]
   pub tags:        Vec<String>,
   /// The reviewed file's SHA-256, lowercase hex.
   pub sha256:      String,
   /// The plugin's `// @permissions` names, as the review saw them.
   #[serde(default)]
   pub permissions: Vec<String>,
}

impl Entry {
   /// Where the reviewed file is served.
   #[must_use]
   pub fn url(&self) -> String {
      format!("{}/api/plugins/{}.js", site(), self.id)
   }

   /// What the plugin may reach, as its permission names say.
   #[must_use]
   pub fn reach(&self) -> Vec<Permission> {
      let line = format!("// @permissions {}\n", self.permissions.join(" "));
      match line.parse::<Permissions>() {
         Ok(permissions) => permissions.declared(),
         Err(_) => Vec::new(),
      }
   }

   /// Whether the entry is one FourCord can trust to name a file: a plain id
   /// no official plugin uses, a full SHA-256 and permissions it knows. A
   /// community plugin may never ask for `hooks` or `native`, which reach
   /// past the permission checks.
   fn valid(&self) -> bool {
      let id_ok = !self.id.is_empty()
         && self.id.len() <= 48
         && self
            .id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
         && !crate::official::allowed(&self.id);
      let sha_ok = self.sha256.len() == 64
         && self
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
      let line = format!("// @permissions {}\n", self.permissions.join(" "));
      let perms_ok = line.parse::<Permissions>().is_ok_and(|permissions| {
         let declared = permissions.declared();
         !declared.contains(&Permission::Hooks) && !declared.contains(&Permission::Native)
      });
      id_ok && sha_ok && perms_ok
   }
}

#[derive(serde::Deserialize, serde::Serialize)]
struct Index {
   schema:  u32,
   plugins: Vec<Entry>,
}

/// Where the index fetch stands, for the Plugins tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
   Idle,
   Loading,
   Loaded,
   Failed(String),
}

/// The approved list: `None` until the cache or a fetch filled it.
static APPROVED: Mutex<Option<Vec<Entry>>> = Mutex::new(None);
static STATUS: Mutex<Status> = Mutex::new(Status::Idle);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn cache_path(home: &Path) -> PathBuf {
   home.join(CACHE)
}

/// The valid entries of an `index.json` body, or why it can't be read.
fn parse(body: &[u8]) -> Result<Vec<Entry>, String> {
   let index: Index = serde_json::from_slice(body).map_err(|err| format!("index.json: {err}"))?;
   if index.schema != SCHEMA {
      return Err(format!(
         "index.json şeması {} bu 4Cord sürümünde okunmuyor, 4Cord'u güncelle",
         index.schema
      ));
   }
   let mut seen = std::collections::BTreeSet::new();
   Ok(index
      .plugins
      .into_iter()
      .filter(|entry| {
         let keep = entry.valid() && seen.insert(entry.id.clone());
         if !keep {
            log::warn!("community index: skipped invalid entry {:?}", entry.id);
         }
         keep
      })
      .collect())
}

/// The approved list, read from the cache in `home` the first time.
fn approved_in(home: &Path) -> Vec<Entry> {
   let mut approved = lock(&APPROVED);
   if approved.is_none() {
      *approved = Some(
         std::fs::read(cache_path(home))
            .ok()
            .and_then(|body| parse(&body).ok())
            .unwrap_or_default(),
      );
   }
   approved.clone().unwrap_or_default()
}

/// The approved plugins, as last fetched or cached.
#[must_use]
pub fn entries() -> Vec<Entry> {
   crate::state().map_or_default(|state| approved_in(&state.home))
}

#[must_use]
pub fn find(id: &str) -> Option<Entry> {
   entries().into_iter().find(|entry| entry.id == id)
}

#[must_use]
pub fn status() -> Status {
   lock(&STATUS).clone()
}

/// Whether `bytes` is the reviewed file of approved plugin `name`.
#[must_use]
pub fn approved(home: &Path, name: &str, bytes: &[u8]) -> bool {
   approved_in(home)
      .iter()
      .any(|entry| entry.id == name && entry.sha256 == crate::sha256(bytes))
}

/// Fetches the approved list in the background, unless a fetch is already
/// running, then brings installed community plugins in line with it.
pub fn refresh() {
   {
      let mut status = lock(&STATUS);
      if *status == Status::Loading {
         return;
      }
      *status = Status::Loading;
   }
   std::thread::spawn(|| {
      let result = crate::fetch::get(&index_url())
         .map_err(|err| err.to_string())
         .and_then(|body| parse(&body).map(|entries| (entries, body)));
      match result {
         Ok((entries, body)) => {
            if let Some(state) = crate::state()
               && let Err(err) = atomic_file::replace(&cache_path(&state.home), &body)
            {
               log::warn!("community index: saving the cache: {err}");
            }
            *lock(&APPROVED) = Some(entries);
            *lock(&STATUS) = Status::Loaded;
            sync();
         },
         Err(err) => {
            log::info!("community index: {err}");
            *lock(&STATUS) = Status::Failed(err);
         },
      }
      crate::refresh_settings();
   });
}

/// Removes installed community plugins the index no longer approves, and
/// updates the ones whose approved file changed, asking first when the new
/// file reaches further than the running one.
fn sync() {
   let approved = entries();
   for plugin in crate::plugins() {
      // A draft is the user's own code, never replaced by the list.
      if crate::official::allowed(&plugin.name)
         || !plugin.installed
         || crate::drafts::is_draft(&plugin.name)
      {
         continue;
      }
      let Some(source) = crate::source(&plugin.name) else {
         continue;
      };
      let Some(entry) = approved.iter().find(|entry| entry.id == plugin.name) else {
         log::warn!("{}: no longer approved, removing it", plugin.name);
         if let Err(err) = crate::uninstall(&plugin.name) {
            log::error!("{}: removing it failed: {err}", plugin.name);
         }
         crate::toast(&format!(
            "{} artık onaylı topluluk eklentileri arasında değil, kaldırıldı",
            plugin.name
         ));
         continue;
      };
      if entry.sha256 == crate::sha256(source.as_bytes()) {
         continue;
      }
      let running = source
         .parse::<Permissions>()
         .map_or_default(|permissions| permissions.declared());
      let adds: Vec<_> = entry
         .reach()
         .into_iter()
         .filter(|permission| !running.contains(permission))
         .collect();
      if !adds.is_empty() && !ask(entry, &adds, true) {
         log::info!("{}: kept the running copy over an update that adds {adds:?}", entry.id);
         continue;
      }
      match install(&entry.id) {
         Ok(installed) => log::info!("community: updated {installed}"),
         Err(err) => log::warn!("community: updating {}: {err}", entry.id),
      }
   }
}

/// Asks whether community plugin `entry` may reach `reach`, in the
/// platform's dialog. No dialog, or no answer, is a no.
#[must_use]
pub fn ask(entry: &Entry, reach: &[Permission], update: bool) -> bool {
   let Some(platform) = crate::platform() else {
      return false;
   };
   let list = reach
      .iter()
      .map(|permission| format!("• {}", turkish(*permission)))
      .collect::<Vec<_>>()
      .join("\n");
   let (title, verb) = if update {
      (format!("{} güncellemesine izin verilsin mi?", entry.name), "güncellemesi ayrıca")
   } else {
      (format!("{} açılsın mı?", entry.name), "eklentisi")
   };
   let message = format!(
      "{} ({}) bir topluluk eklentisidir; 4Cord ekibi inceleyip onayladı.\n\n{} {} şunlara \
       erişmek istiyor:\n{list}",
      entry.name, entry.author, entry.name, verb
   );
   let picked = platform.choose(
      Some(&title),
      Some(&message),
      &[
         crate::ChoiceSpec::new("İzin Ver", true),
         crate::ChoiceSpec::new("Vazgeç", false),
      ],
   );
   matches!(picked, Ok(Some(0)))
}

/// What `permission` lets a plugin do, in Turkish.
#[must_use]
pub const fn turkish(permission: Permission) -> &'static str {
   match permission {
      Permission::Gateway => "Discord olaylarını ve mesaj önbelleğini okuma",
      Permission::Rewrite => "Discord olaylarını değiştirme veya engelleme",
      Permission::GatewaySend => "Discord'un gönderdiklerini (durum, ses) değiştirme",
      Permission::DiscordRead => "Senin adına Discord API'sinden okuma",
      Permission::DiscordWrite => "Senin adına Discord'da değişiklik yapma",
      Permission::Http => "İnternetteki herhangi bir siteye bağlanma",
      Permission::Messages => "Mesaj ve yazı kutusu metnini okuma/değiştirme",
      Permission::Hooks => "Tam erişim",
      Permission::Native => "Kendi yerel kodunu çalıştırma",
   }
}

/// Downloads approved plugin `id`, checks it is the reviewed file and
/// installs it.
pub fn install(id: &str) -> Result<crate::installer::Installed, crate::Error> {
   let entry = find(id).ok_or_else(|| crate::Error::NotOfficial { name: id.to_owned() })?;
   let url = entry.url();
   let bytes = crate::fetch::get(&url)?;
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

#[cfg(test)]
mod tests {
   use super::*;

   fn entry(id: &str, permissions: &[&str]) -> Entry {
      Entry {
         id:          id.to_owned(),
         name:        "Test".to_owned(),
         description: "d".to_owned(),
         author:      "a".to_owned(),
         version:     "1.0.0".to_owned(),
         tags:        Vec::new(),
         sha256:      "ab".repeat(32),
         permissions: permissions.iter().map(|&p| p.to_owned()).collect(),
      }
   }

   #[test]
   fn only_safe_entries_are_trusted() {
      assert!(entry("my-plugin", &["gateway", "http"]).valid());
      assert!(!entry("call-timer", &[]).valid(), "an official id");
      assert!(!entry("../evil", &[]).valid(), "a path");
      assert!(!entry("Upper", &[]).valid(), "upper case");
      assert!(!entry("x", &["hooks"]).valid(), "full access");
      assert!(!entry("x", &["native"]).valid(), "native code");
      assert!(!entry("x", &["teleport"]).valid(), "an unknown permission");
      let mut short = entry("x", &[]);
      short.sha256 = "abc".to_owned();
      assert!(!short.valid(), "a short hash");
   }

   #[test]
   fn the_index_keeps_valid_unique_entries() {
      let index = serde_json::json!({
         "schema": 1,
         "plugins": [entry("good", &[]), entry("good", &[]), entry("x", &["hooks"])],
      });
      let entries = parse(index.to_string().as_bytes()).unwrap();
      assert_eq!(entries.len(), 1);
      assert_eq!(entries[0].id, "good");
      assert!(parse(br#"{"schema": 2, "plugins": []}"#).is_err());
   }
}
