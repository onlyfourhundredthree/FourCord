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
   i18n::{
      t,
      tf,
   },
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

/// User `id`'s avatar on Discord's CDN, or Discord's default one for their id
/// when `hash` is none or isn't a real avatar hash.
#[must_use]
pub fn avatar_cdn(id: u64, hash: Option<&str>) -> String {
   let hash = hash.filter(|hash| {
      let plain = hash.strip_prefix("a_").unwrap_or(hash);
      plain.len() == 32 && plain.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
   });
   match hash {
      Some(hash) => format!("https://cdn.discordapp.com/avatars/{id}/{hash}.png?size=64"),
      None => format!("https://cdn.discordapp.com/embed/avatars/{}.png", (id >> 22) % 6),
   }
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
   /// The author's Discord id, which older sites leave out.
   #[serde(default, rename = "authorId")]
   pub author_id:   Option<String>,
   /// The author's Discord avatar hash, when they have one.
   #[serde(default)]
   pub avatar:      Option<String>,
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

   /// The plugin's page on the FourCord site.
   #[must_use]
   pub fn page(&self) -> String {
      format!("{}/eklentiler/{}", site(), self.id)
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

   /// The author's avatar on Discord's CDN, or Discord's default one for
   /// their id when they have none.
   #[must_use]
   pub fn avatar_url(&self) -> Option<String> {
      Some(avatar_cdn(self.author_id()?, self.avatar.as_deref()))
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
         // Built-in official names only: a site-only official name is the
         // community's when it lists one (`official::list` skips it then), and
         // asking `official::allowed` here re-entered this list's lock.
         && !crate::official::built_in(&self.id);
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
      return Err(tf(
         "index.json şeması {} bu 4Cord sürümünde okunmuyor, 4Cord'u güncelle",
         &[&index.schema],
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
///
/// The cache is read and checked without the lock held: checking an entry
/// asks the official list, which must never wait on this one.
fn approved_in(home: &Path) -> Vec<Entry> {
   let cached = lock(&APPROVED).clone();
   if let Some(approved) = cached {
      return approved;
   }
   let read = std::fs::read(cache_path(home))
      .ok()
      .and_then(|body| parse(&body).ok())
      .unwrap_or_default();
   // A fetch that finished meanwhile is newer than the cache.
   lock(&APPROVED).get_or_insert(read).clone()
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

/// When the last fetch started, so an open Plugins tab reads the list again
/// now and then instead of once per Discord start.
static FETCHED: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// [`refresh`], when no fetch started in the last `max_age`.
pub fn refresh_if_stale(max_age: std::time::Duration) {
   let stale = lock(&FETCHED).is_none_or(|at| at.elapsed() >= max_age);
   if stale {
      refresh();
   }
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
   *lock(&FETCHED) = Some(std::time::Instant::now());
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
         crate::toast(&tf(
            "{} artık onaylı topluluk eklentileri arasında değil, kaldırıldı",
            &[&plugin.name],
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
      .map(|permission| format!("• {}", describe(*permission)))
      .collect::<Vec<_>>()
      .join("\n");
   let (title, wants) = if update {
      (
         tf("{} güncellemesine izin verilsin mi?", &[&entry.name]),
         tf("{} güncellemesi ayrıca şunlara erişmek istiyor:", &[&entry.name]),
      )
   } else {
      (
         tf("{} açılsın mı?", &[&entry.name]),
         tf("{} eklentisi şunlara erişmek istiyor:", &[&entry.name]),
      )
   };
   let message = tf(
      "{} ({}) bir topluluk eklentisidir; 4Cord ekibi inceleyip onayladı.\n\n{}\n{}",
      &[&entry.name, &entry.author, &wants, &list],
   );
   let picked = platform.choose(
      Some(&title),
      Some(&message),
      &[
         crate::ChoiceSpec::new(t("İzin Ver"), true),
         crate::ChoiceSpec::new(t("Vazgeç"), false),
      ],
   );
   matches!(picked, Ok(Some(0)))
}

/// What `permission` lets a plugin do, in the interface language.
#[must_use]
pub fn describe(permission: Permission) -> &'static str {
   t(match permission {
      Permission::Gateway => "Discord olaylarını ve mesaj önbelleğini okuma",
      Permission::Rewrite => "Discord olaylarını değiştirme veya engelleme",
      Permission::GatewaySend => "Discord'un gönderdiklerini (durum, ses) değiştirme",
      Permission::DiscordRead => "Senin adına Discord API'sinden okuma",
      Permission::DiscordWrite => "Senin adına Discord'da değişiklik yapma",
      Permission::Http => "İnternetteki herhangi bir siteye bağlanma",
      Permission::Messages => "Mesaj ve yazı kutusu metnini okuma/değiştirme",
      Permission::Hooks => "Tam erişim",
      Permission::Native => "Kendi yerel kodunu çalıştırma",
   })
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
         author_id:   None,
         avatar:      None,
         version:     "1.0.0".to_owned(),
         tags:        Vec::new(),
         sha256:      "ab".repeat(32),
         permissions: permissions.iter().map(|&p| p.to_owned()).collect(),
      }
   }

   #[test]
   fn only_safe_entries_are_trusted() {
      assert!(entry("my-plugin", &["gateway", "http"]).valid());
      assert!(!entry("message-logger", &[]).valid(), "an official id");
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
   fn authors_link_to_their_profile_and_avatar() {
      let mut plain = entry("x", &[]);
      assert_eq!(plain.avatar_url(), None, "no id, no avatar");
      plain.author_id = Some("123456789012345678".to_owned());
      assert_eq!(
         plain.profile().as_deref(),
         Some("https://discord.com/users/123456789012345678")
      );
      assert!(plain.avatar_url().unwrap().contains("/embed/avatars/"));
      plain.avatar = Some("a_".to_owned() + &"0f".repeat(16));
      assert!(plain.avatar_url().unwrap().contains("/avatars/123456789012345678/a_0f"));
      plain.avatar = Some("../x".to_owned());
      assert!(plain.avatar_url().unwrap().contains("/embed/avatars/"));
      plain.author_id = Some("1/2".to_owned());
      assert_eq!(plain.profile(), None);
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

   /// Canary 102213 (2026-12-25) hung at "reading and verifying the plugin
   /// files": its cached site index listed `fix-images-quality`, which the
   /// loader no longer ships, so checking each cached community entry with
   /// `official::allowed` ran `official::list`, whose `blocked` asked
   /// `community::find`, which waited on the lock the cache was being filled
   /// under. Checking an entry must never reach the official list.
   #[test]
   fn checking_entries_never_asks_the_official_list() {
      let index = serde_json::json!({
         "schema": 1,
         "plugins": [entry("keep-current-channel", &["gateway-send"]), entry("my-plugin", &[])],
      });
      let before = crate::official::lists_on_this_thread();
      let entries = parse(index.to_string().as_bytes()).unwrap();
      assert_eq!(crate::official::lists_on_this_thread(), before, "a check ran official::list");
      let ids: Vec<_> = entries.iter().map(|entry| entry.id.as_str()).collect();
      assert_eq!(ids, ["my-plugin"], "a built-in official name stays official");
      assert!(!entry("message-logger", &[]).valid());
   }
}
