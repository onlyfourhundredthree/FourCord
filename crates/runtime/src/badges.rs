//! FourCord's own profile badges, given by the maintainers on the FourCord
//! site and listed in its `/api/badges.json`.
//!
//! They are built in, with no switch: when Discord fetches a profile
//! (`GET /users/{id}/profile`) of someone the list names, their badges go to
//! the front of the response's `badges`, the way Discord's own come. Their
//! icons are named with [`ICON_PREFIX`], which the platform's hook on
//! Discord's badge icon address sends to the FourCord site instead of
//! Discord's CDN. Without that hook ([`set_icons_ready`]) nothing is added, so
//! no badge shows a broken icon.
//!
//! The last list read is kept in `home/badges.json` for offline starts.

use std::{
   collections::{
      HashMap,
      HashSet,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use crate::atomic_file;

/// What FourCord's badge icons start with, so the icon hook knows them.
pub const ICON_PREFIX: &str = "4cord-";
const CACHE: &str = "badges.json";
/// How often the list is read again while profiles are opened.
const REFRESH_EVERY: Duration = Duration::from_secs(10 * 60);
/// How soon a read that failed is tried again.
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// How long a profile response waits for a list still being read.
const LIST_WAIT: Duration = Duration::from_secs(3);
/// The `badges.json` layout this build reads.
const SCHEMA: u32 = 1;

/// One badge as the site lists it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Badge {
   pub id:          String,
   pub description: String,
   /// The icon's name on the site, `[a-z0-9-]`.
   pub icon:        String,
   #[serde(default)]
   pub link:        Option<String>,
}

impl Badge {
   fn valid(&self) -> bool {
      let plain = |text: &str, max: usize| {
         !text.is_empty()
            && text.len() <= max
            && text
               .bytes()
               .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
      };
      plain(&self.id, 48)
         && plain(&self.icon, 48)
         && !self.description.trim().is_empty()
         && self.description.chars().count() <= 120
         && self
            .link
            .as_deref()
            .is_none_or(|link| link.starts_with("https://") && link.len() <= 300)
   }

   /// The badge as Discord's profile response lists one.
   fn to_discord(&self) -> serde_json::Value {
      let mut badge = serde_json::json!({
         "id": format!("{ICON_PREFIX}{}", self.id),
         "description": self.description,
         "icon": format!("{ICON_PREFIX}{}", self.icon),
      });
      if let Some(link) = &self.link {
         badge["link"] = serde_json::Value::String(link.clone());
      }
      badge
   }
}

/// Badges are read one by one, so one the build can't read costs only itself.
#[derive(serde::Deserialize)]
struct List {
   schema:  u32,
   #[serde(default)]
   users:   HashMap<String, Vec<serde_json::Value>>,
   /// Everyone who registered with the site (`/api/users/seen`) and the one
   /// badge they all get. Lists written before it existed have none.
   #[serde(default)]
   members: Option<serde_json::Value>,
}

/// Most badges one user gets.
const MAX_BADGES: usize = 8;

/// The list as read: explicit badges by user, then the badge every
/// registered FourCord user gets.
#[derive(Debug, Default)]
struct Loaded {
   users:   HashMap<u64, Vec<Badge>>,
   members: Option<Members>,
}

#[derive(Debug)]
struct Members {
   badge: Badge,
   ids:   HashSet<u64>,
}

impl Loaded {
   fn names(&self, user: u64) -> bool {
      self.users.contains_key(&user) || self.members.as_ref().is_some_and(|members| members.ids.contains(&user))
   }

   /// `user`'s explicit badges, then the members' badge when they registered
   /// and have neither it already nor [`MAX_BADGES`].
   fn of(&self, user: u64) -> Vec<Badge> {
      let mut badges = self.users.get(&user).cloned().unwrap_or_default();
      if let Some(members) = &self.members
         && members.ids.contains(&user)
         && badges.len() < MAX_BADGES
         && !badges.iter().any(|badge| badge.id == members.badge.id)
      {
         badges.push(members.badge.clone());
      }
      badges
   }
}

static BADGES: Mutex<Option<Loaded>> = Mutex::new(None);
static FETCHED: Mutex<Option<Instant>> = Mutex::new(None);
static LOADING: AtomicBool = AtomicBool::new(false);
static ICONS_READY: AtomicBool = AtomicBool::new(false);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where the site serves badge icons, which the icon hook uses in place of
/// Discord's CDN: an icon then loads from `{base}/badge-icons/{icon}.png`.
#[must_use]
pub fn icon_base() -> String {
   format!("{}/api", crate::community::site())
}

/// Called by the platform once Discord's badge icons can come from the site.
pub fn set_icons_ready() {
   ICONS_READY.store(true, Ordering::Release);
}

/// Reads the list, keeping only valid users and badges.
fn parse(body: &[u8]) -> Result<Loaded, String> {
   let list = serde_json::from_slice::<List>(body).map_err(|err| format!("badges.json: {err}"))?;
   if list.schema != SCHEMA {
      return Err(format!("badges.json schema {} is not {SCHEMA}", list.schema));
   }
   Ok(Loaded {
      members: list.members.and_then(members),
      users:   users(list.users),
   })
}

/// The `members` field, or none when its badge or ids can't be read.
fn members(value: serde_json::Value) -> Option<Members> {
   #[derive(serde::Deserialize)]
   struct Raw {
      badge: serde_json::Value,
      #[serde(default)]
      ids:   Vec<serde_json::Value>,
   }
   let raw = serde_json::from_value::<Raw>(value).ok()?;
   let badge = serde_json::from_value::<Badge>(raw.badge).ok().filter(Badge::valid)?;
   let ids = raw
      .ids
      .iter()
      .filter_map(serde_json::Value::as_str)
      .filter_map(user_id)
      .collect::<HashSet<_>>();
   (!ids.is_empty()).then_some(Members { badge, ids })
}

fn users(users: HashMap<String, Vec<serde_json::Value>>) -> HashMap<u64, Vec<Badge>> {
   users
      .into_iter()
      .filter_map(|(user, badges)| {
         let user = user_id(&user)?;
         let mut badges = badges
            .into_iter()
            .filter_map(|badge| serde_json::from_value::<Badge>(badge).ok())
            .filter(Badge::valid)
            .collect::<Vec<_>>();
         badges.dedup_by(|a, b| a.id == b.id);
         badges.truncate(MAX_BADGES);
         (!badges.is_empty()).then_some((user, badges))
      })
      .collect()
}

fn user_id(text: &str) -> Option<u64> {
   ((17..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()))
      .then(|| text.parse().ok())
      .flatten()
}

/// Reads the list from the site in the background, or from the last copy
/// when the site can't be reached and nothing is loaded yet.
pub fn refresh() {
   if LOADING.swap(true, Ordering::AcqRel) {
      return;
   }
   *lock(&FETCHED) = Some(Instant::now());
   let spawned = std::thread::Builder::new().name("badges".to_owned()).spawn(|| {
      let url = format!("{}/api/badges.json", crate::community::site());
      let cache = crate::state().map(|state| state.home.join(CACHE));
      let result = crate::fetch::get(&url)
         .map_err(|err| err.to_string())
         .and_then(|body| parse(&body).map(|badges| (badges, body)));
      match result {
         Ok((badges, body)) => {
            if let Some(cache) = &cache
               && let Err(err) = atomic_file::replace(cache, &body)
            {
               log::warn!("badges: saving the cache: {err}");
            }
            log::info!(
               "badges: {} users, {} registered FourCord users",
               badges.users.len(),
               badges.members.as_ref().map_or(0, |members| members.ids.len())
            );
            *lock(&BADGES) = Some(badges);
         },
         Err(err) => {
            log::warn!("badges: {err}");
            // Try again soon, not after a whole refresh period.
            *lock(&FETCHED) = Instant::now().checked_sub(REFRESH_EVERY - RETRY_AFTER);
            let mut loaded = lock(&BADGES);
            if loaded.is_none()
               && let Some(cache) = &cache
               && let Ok(body) = std::fs::read(cache)
            {
               *loaded = parse(&body).ok();
            }
         },
      }
      LOADING.store(false, Ordering::Release);
   });
   if let Err(err) = spawned {
      log::warn!("badges: no thread to read the list: {err}");
      LOADING.store(false, Ordering::Release);
   }
}

/// The user whose profile Discord fetched last, which is the profile it opens.
static LAST_PROFILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The server that fetch named in its `guild_id`, or 0 for none.
static LAST_PROFILE_GUILD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Notes a `GET` of `path` that fetches a profile, so plugin profile tabs and
/// sections know whose profile is open, and in which server.
pub fn note_profile_fetch(method: &str, path: &str) {
   if method.eq_ignore_ascii_case("GET")
      && let Some(user) = profile_user(path)
   {
      LAST_PROFILE_GUILD.store(profile_guild(path).unwrap_or(0), Ordering::Release);
      LAST_PROFILE.store(user, Ordering::Release);
   }
}

/// The user whose profile Discord fetched last, if any.
#[must_use]
pub fn last_profile_user() -> Option<u64> {
   Some(LAST_PROFILE.load(Ordering::Acquire)).filter(|&user| user != 0)
}

/// The server Discord fetched the last profile for (its `guild_id` query),
/// none for a profile fetched outside a server.
#[must_use]
pub fn last_profile_guild() -> Option<u64> {
   Some(LAST_PROFILE_GUILD.load(Ordering::Acquire)).filter(|&guild| guild != 0)
}

/// The `guild_id` a profile fetch's query names, if any.
#[must_use]
pub fn profile_guild(path: &str) -> Option<u64> {
   let (_, query) = path.split_once('?')?;
   query
      .split('&')
      .find_map(|pair| pair.strip_prefix("guild_id="))
      .and_then(user_id)
}

/// The user whose profile `path` fetches, for `/users/{id}/profile`. `@me` is
/// the signed-in account.
#[must_use]
pub fn profile_user(path: &str) -> Option<u64> {
   let path = path.split('?').next()?;
   let rest = path.strip_prefix("/users/")?;
   let (user, tail) = rest.split_once('/')?;
   if tail != "profile" {
      return None;
   }
   if user == "@me" {
      return crate::account::current_user();
   }
   user_id(user)
}

/// The user whose badges go into the response to `method path`, if any. While
/// the list has not been read yet every profile is wanted, and [`inject`]
/// decides once it has.
#[must_use]
pub fn wanted(method: &str, path: &str) -> Option<u64> {
   if method != "GET" {
      return None;
   }
   let user = profile_user(path)?;
   // Plugins' badges don't depend on the site's icon hook.
   let plugin = crate::plugin_badges::has(user).then_some(user);
   if !ICONS_READY.load(Ordering::Acquire) {
      return plugin;
   }
   if lock(&FETCHED).is_none_or(|at| at.elapsed() >= REFRESH_EVERY) {
      refresh();
   }
   match lock(&BADGES).as_ref() {
      Some(badges) => badges.names(user).then_some(user).or(plugin),
      None => Some(user),
   }
}

/// The badges of `user`, waiting a few seconds for the list when it is still
/// being read, as it is when a profile opens right after start.
fn badges_of(user: u64) -> Option<Vec<Badge>> {
   let deadline = Instant::now() + LIST_WAIT;
   loop {
      if let Some(badges) = lock(&BADGES).as_ref() {
         return Some(badges.of(user));
      }
      if !LOADING.load(Ordering::Acquire) || Instant::now() >= deadline {
         return None;
      }
      std::thread::sleep(Duration::from_millis(25));
   }
}

/// `body` with `user`'s badges (FourCord's, then plugins') after the profile's
/// own. Anything but a
/// profile object comes back as it was.
#[must_use]
pub fn inject(user: u64, body: Vec<u8>) -> Vec<u8> {
   let ours = if ICONS_READY.load(Ordering::Acquire) {
      badges_of(user).unwrap_or_default()
   } else {
      Vec::new()
   };
   let plugins = crate::plugin_badges::of(user);
   if ours.is_empty() && plugins.is_empty() {
      return body;
   }
   add_all(ours.iter().map(Badge::to_discord).chain(plugins).collect(), body)
}

#[cfg(test)]
fn add(ours: &[Badge], body: Vec<u8>) -> Vec<u8> {
   add_all(ours.iter().map(Badge::to_discord).collect(), body)
}

/// Puts `ours` after Discord's own badges (dropping any we added before, as a
/// cached response might carry them).
fn add_all(ours: Vec<serde_json::Value>, body: Vec<u8>) -> Vec<u8> {
   let Ok(serde_json::Value::Object(mut profile)) = serde_json::from_slice(&body) else {
      return body;
   };
   if !profile.contains_key("user") {
      return body;
   }
   let theirs = match profile.remove("badges") {
      Some(serde_json::Value::Array(badges)) => badges,
      _ => Vec::new(),
   };
   let mut badges: Vec<_> = theirs
      .into_iter()
      .filter(|badge| {
         badge
            .get("id")
            .and_then(serde_json::Value::as_str)
            .is_none_or(|id| !id.starts_with(ICON_PREFIX))
      })
      .collect();
   badges.extend(ours);
   profile.insert("badges".to_owned(), serde_json::Value::Array(badges));
   serde_json::to_vec(&profile).unwrap_or(body)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn profile_paths_name_their_user() {
      assert_eq!(
         profile_user("/users/123456789012345678/profile?with_mutual_guilds=true"),
         Some(123_456_789_012_345_678)
      );
      assert_eq!(profile_user("/users/123456789012345678/profile"), Some(123_456_789_012_345_678));
      assert_eq!(profile_user("/users/@me/profile"), None);
      assert_eq!(profile_user("/users/123456789012345678"), None);
      assert_eq!(profile_user("/users/123456789012345678/profile/extra"), None);
   }

   #[test]
   fn profile_paths_name_their_server() {
      assert_eq!(
         profile_guild(
            "/users/123456789012345678/profile?with_mutual_guilds=true&guild_id=876543210987654321"
         ),
         Some(876_543_210_987_654_321)
      );
      assert_eq!(
         profile_guild("/users/123456789012345678/profile?guild_id=876543210987654321&type=popout"),
         Some(876_543_210_987_654_321)
      );
      assert_eq!(profile_guild("/users/123456789012345678/profile?with_mutual_guilds=true"), None);
      assert_eq!(profile_guild("/users/123456789012345678/profile?guild_id=abc"), None);
      assert_eq!(profile_guild("/users/123456789012345678/profile"), None);
   }

   #[test]
   fn the_list_keeps_only_valid_badges() {
      let body = br#"{"schema":1,"users":{
         "123456789012345678":[
            {"id":"dev","description":"4Cord Developer","icon":"dev","link":"https://4cord.com"},
            {"id":"Bad Id","description":"x","icon":"dev"},
            {"id":"phish","description":"x","icon":"dev","link":"http://evil.example"}
         ],
         "not-a-user":[{"id":"dev","description":"x","icon":"dev"}]
      }}"#;
      let badges = parse(body).unwrap().users;
      assert_eq!(badges.len(), 1);
      assert_eq!(badges[&123_456_789_012_345_678].len(), 1);
      assert!(parse(br#"{"schema":2,"users":{}}"#).is_err());
   }

   /// What the site's `/api/badges.json` really serves.
   const SITE: &str = r#"{"schema":1,"users":{"1078973188718993418":[{"id":"4cord","description":"4Cord Geliştiricisi","icon":"4cord-7c62252c","link":"https://4cord.com/"}],"219652216095506433":[{"id":"4cord","description":"4Cord Geliştiricisi","icon":"4cord-7c62252c","link":"https://4cord.com/"}]}}"#;

   #[test]
   fn the_sites_own_list_parses_and_reaches_the_profile() {
      let list = parse(SITE.as_bytes()).unwrap().users;
      assert_eq!(list.len(), 2);
      let ours = &list[&1_078_973_188_718_993_418];
      assert_eq!(ours[0].icon, "4cord-7c62252c");
      assert_eq!(ours[0].link.as_deref(), Some("https://4cord.com/"));
      let profile = br#"{"user":{"id":"1078973188718993418"},"badges":[{"id":"premium","description":"Nitro","icon":"abc"}]}"#;
      let out: serde_json::Value = serde_json::from_slice(&add(ours, profile.to_vec())).unwrap();
      assert_eq!(out["badges"][0]["id"], "premium");
      assert_eq!(out["badges"][1]["id"], "4cord-4cord");
      // Discord builds `{base}/badge-icons/{icon}.png`, which the site serves.
      assert_eq!(out["badges"][1]["icon"], "4cord-4cord-7c62252c");
      assert_eq!(out["badges"][1]["description"], "4Cord Geliştiricisi");
      assert_eq!(out["badges"][1]["link"], "https://4cord.com/");
      assert_eq!(out["user"]["id"], "1078973188718993418");
   }

   #[test]
   fn one_unreadable_badge_does_not_drop_the_list() {
      let body = br#"{"schema":1,"users":{"123456789012345678":[
         {"id":"dev"},
         {"id":"ok","description":"Tamam","icon":"ok-12345678","link":null,"extra":1}
      ]}}"#;
      let list = parse(body).unwrap().users;
      let badges = &list[&123_456_789_012_345_678];
      assert_eq!(badges.len(), 1);
      assert_eq!(badges[0].id, "ok");
      assert_eq!(parse(br#"{"schema":1}"#).unwrap().users.len(), 0);
   }

   fn site_badge(id: &str) -> serde_json::Value {
      serde_json::json!({"id": id, "description": "Rozet", "icon": "icon-1"})
   }

   const MEMBER: u64 = 123_456_789_012_345_678;

   fn with_members(explicit: &[serde_json::Value]) -> Loaded {
      let body = serde_json::json!({
         "schema": 1,
         "users": {(MEMBER.to_string()): explicit},
         "members": {
            "badge": {"id":"4cord-user","description":"4Cord Kullanıcısı","icon":"4cord-ab12","link":"https://4cord.com/"},
            "ids": [MEMBER.to_string(), "223456789012345678", "bad", 5],
         },
      });
      parse(&serde_json::to_vec(&body).unwrap()).unwrap()
   }

   #[test]
   fn members_parse_and_old_lists_still_do() {
      let loaded = with_members(&[]);
      let members = loaded.members.as_ref().unwrap();
      assert_eq!(members.ids.len(), 2);
      assert!(members.ids.contains(&223_456_789_012_345_678));
      assert_eq!(members.badge.id, "4cord-user");
      // A user with no explicit badges is still named, and gets the one.
      assert!(loaded.names(223_456_789_012_345_678));
      assert!(!loaded.names(323_456_789_012_345_678));
      let theirs = loaded.of(223_456_789_012_345_678);
      assert_eq!(theirs.len(), 1);
      assert_eq!(theirs[0].to_discord()["id"], "4cord-4cord-user");
      assert_eq!(theirs[0].to_discord()["icon"], "4cord-4cord-ab12");
      // Cache files written before `members` existed.
      let old = parse(SITE.as_bytes()).unwrap();
      assert!(old.members.is_none());
      assert_eq!(old.users.len(), 2);
      // A `members` that can't be read costs only itself.
      let bad = parse(br#"{"schema":1,"users":{},"members":{"badge":{"id":"Bad"},"ids":[]}}"#).unwrap();
      assert!(bad.members.is_none());
      assert!(parse(br#"{"schema":1,"members":null}"#).unwrap().members.is_none());
   }

   #[test]
   fn the_members_badge_goes_last_within_eight() {
      let loaded = with_members(&[site_badge("dev"), site_badge("helper")]);
      let ids = loaded.of(MEMBER).into_iter().map(|badge| badge.id).collect::<Vec<_>>();
      assert_eq!(ids, ["dev", "helper", "4cord-user"]);
      let seven = (0..7).map(|n| site_badge(&format!("b{n}"))).collect::<Vec<_>>();
      let ids = with_members(&seven).of(MEMBER).into_iter().map(|badge| badge.id).collect::<Vec<_>>();
      assert_eq!(ids.len(), 8);
      assert_eq!(ids[7], "4cord-user");
      let ten = (0..10).map(|n| site_badge(&format!("b{n}"))).collect::<Vec<_>>();
      let ids = with_members(&ten).of(MEMBER).into_iter().map(|badge| badge.id).collect::<Vec<_>>();
      assert_eq!(ids.len(), 8);
      assert!(!ids.iter().any(|id| id == "4cord-user"));
   }

   #[test]
   fn an_explicit_members_badge_is_not_doubled() {
      let loaded = with_members(&[site_badge("4cord-user"), site_badge("dev")]);
      let ids = loaded.of(MEMBER).into_iter().map(|badge| badge.id).collect::<Vec<_>>();
      assert_eq!(ids, ["4cord-user", "dev"]);
   }

   #[test]
   fn badges_go_after_discords_own() {
      let ours = [Badge {
         id:          "dev".to_owned(),
         description: "4Cord Geliştiricisi".to_owned(),
         icon:        "dev".to_owned(),
         link:        None,
      }];
      let body = br#"{"user":{"id":"1"},"badges":[{"id":"hypesquad","description":"H","icon":"abc"}]}"#;
      let out: serde_json::Value = serde_json::from_slice(&add(&ours, body.to_vec())).unwrap();
      let badges = out["badges"].as_array().unwrap();
      assert_eq!(badges.len(), 2);
      assert_eq!(badges[0]["id"], "hypesquad");
      assert_eq!(badges[1]["id"], "4cord-dev");
      assert_eq!(badges[1]["icon"], "4cord-dev");
      // Run twice, as a cached response might be, it adds nothing more.
      let again: serde_json::Value =
         serde_json::from_slice(&add(&ours, serde_json::to_vec(&out).unwrap())).unwrap();
      assert_eq!(again["badges"].as_array().unwrap().len(), 2);
      // Errors and other shapes are left alone.
      assert_eq!(add(&ours, b"{\"message\":\"Unknown User\"}".to_vec()), b"{\"message\":\"Unknown User\"}");
      assert_eq!(add(&ours, b"not json".to_vec()), b"not json");
   }
}
