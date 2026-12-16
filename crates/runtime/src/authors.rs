//! Who a plugin's `// @author` names. Plugin headers give the author as a
//! Discord user id; the FourCord site looks the id up with its bot (users
//! don't log in to it) and serves the name and avatar at
//! `/api/users/{id}.json`, so FourCord shows them in place of the bare id.
//!
//! An id is asked for once per run, in the background. Answers are kept in
//! `home/authors.json` for a day, and an older copy still shows while the
//! site is asked again, or can't be reached.

use std::{
   collections::{
      HashMap,
      HashSet,
   },
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
   },
   time::{
      SystemTime,
      UNIX_EPOCH,
   },
};

use crate::atomic_file;

const CACHE: &str = "authors.json";
/// How long an answer stays fresh, in seconds.
const FRESH_FOR: u64 = 24 * 60 * 60;

/// A Discord user as the site names them.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Author {
   #[serde(deserialize_with = "id_from_text", serialize_with = "id_to_text")]
   pub id:     u64,
   /// Their global name, or their username when they have none.
   pub name:   String,
   /// Their avatar hash, when they have one.
   #[serde(default)]
   pub avatar: Option<String>,
}

fn id_from_text<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
   let text = <String as serde::Deserialize>::deserialize(deserializer)?;
   user_id(&text).ok_or_else(|| serde::de::Error::custom("not a Discord user id"))
}

fn id_to_text<S: serde::Serializer>(id: &u64, serializer: S) -> Result<S::Ok, S::Error> {
   serializer.collect_str(id)
}

impl Author {
   /// Reads the site's answer for `id`, which must name the same user.
   fn parse(id: u64, body: &[u8]) -> Result<Self, String> {
      let author =
         serde_json::from_slice::<Self>(body).map_err(|err| format!("users/{id}.json: {err}"))?;
      if author.id != id || author.name.trim().is_empty() || author.name.chars().count() > 100 {
         return Err(format!("users/{id}.json: not the user asked for"));
      }
      Ok(author)
   }

   /// The author's Discord profile.
   #[must_use]
   pub fn profile(&self) -> String {
      format!("https://discord.com/users/{}", self.id)
   }

   /// The author's avatar on Discord's CDN, or Discord's default one for
   /// their id when they have none.
   #[must_use]
   pub fn avatar_url(&self) -> String {
      crate::community::avatar_cdn(self.id, self.avatar.as_deref())
   }
}

/// The Discord user id `text` is, when it is one and nothing else: what a
/// plugin's `// @author` holds when it names a user.
#[must_use]
pub fn user_id(text: &str) -> Option<u64> {
   let text = text.trim();
   ((17..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()))
      .then(|| text.parse().ok())
      .flatten()
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct Saved {
   #[serde(flatten)]
   author: Author,
   /// When the site answered, in seconds since 1970.
   at:     u64,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct File {
   authors: Vec<Saved>,
}

/// The answers so far, `None` until the cache is read.
static KNOWN: Mutex<Option<HashMap<u64, Saved>>> = Mutex::new(None);
/// The ids the site was asked about in this run, answered or not.
static ASKED: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now() -> u64 {
   SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |elapsed| elapsed.as_secs())
}

/// The author `id` as last cached, which may be a day old or more. When
/// nothing is cached or it is stale, the site is asked once per run, in the
/// background, and the settings pages redraw when it answers.
#[must_use]
pub fn get(id: u64) -> Option<Author> {
   let (known, fresh) = {
      let mut known = lock(&KNOWN);
      let known = known.get_or_insert_with(|| {
         crate::state()
            .and_then(|state| std::fs::read(state.home.join(CACHE)).ok())
            .and_then(|body| serde_json::from_slice::<File>(&body).ok())
            .map(|file| file.authors.into_iter().map(|saved| (saved.author.id, saved)).collect())
            .unwrap_or_default()
      });
      let saved = known.get(&id);
      (
         saved.map(|saved| saved.author.clone()),
         saved.is_some_and(|saved| now().saturating_sub(saved.at) < FRESH_FOR),
      )
   };
   if !fresh && lock(&ASKED).get_or_insert_with(HashSet::new).insert(id) {
      fetch(id);
   }
   known
}

fn fetch(id: u64) {
   std::thread::spawn(move || {
      let url = format!("{}/api/users/{id}.json", crate::community::site());
      let result = crate::fetch::get(&url)
         .map_err(|err| err.to_string())
         .and_then(|body| Author::parse(id, &body));
      match result {
         Ok(author) => {
            let file = {
               let mut known = lock(&KNOWN);
               let known = known.get_or_insert_with(HashMap::new);
               known.insert(id, Saved { author, at: now() });
               File {
                  authors: known.values().cloned().collect(),
               }
            };
            if let Some(state) = crate::state()
               && let Ok(body) = serde_json::to_vec(&file)
               && let Err(err) = atomic_file::replace(&state.home.join(CACHE), &body)
            {
               log::warn!("authors: saving the cache: {err}");
            }
            crate::refresh_settings();
         },
         Err(err) => log::info!("authors: {err}"),
      }
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn the_site_answer_is_read() {
      let body = br#"{"id":"1078973188718993418","name":"Zemheri","username":"zem","avatar":null}"#;
      let author = Author::parse(1_078_973_188_718_993_418, body).unwrap();
      assert_eq!(author.name, "Zemheri");
      assert_eq!(author.avatar, None);
      assert_eq!(author.profile(), "https://discord.com/users/1078973188718993418");
      // Another user's answer, a bare number and a missing name are refused.
      assert!(Author::parse(1_078_973_188_718_993_419, body).is_err());
      assert!(Author::parse(1, br#"{"id":1,"name":"x"}"#).is_err());
      assert!(Author::parse(1_078_973_188_718_993_418, br#"{"id":"1078973188718993418"}"#).is_err());
   }

   #[test]
   fn avatars_come_from_the_cdn_or_the_default_set() {
      let mut author = Author {
         id:     123_456_789_012_345_678,
         name:   "x".to_owned(),
         avatar: None,
      };
      assert!(author.avatar_url().contains("/embed/avatars/"));
      author.avatar = Some("a_".to_owned() + &"0f".repeat(16));
      assert!(author.avatar_url().contains("/avatars/123456789012345678/a_0f"));
      author.avatar = Some("../x".to_owned());
      assert!(author.avatar_url().contains("/embed/avatars/"));
   }

   #[test]
   fn only_plain_ids_name_a_user() {
      assert_eq!(user_id("1078973188718993418"), Some(1_078_973_188_718_993_418));
      assert_eq!(user_id(" 1078973188718993418 "), Some(1_078_973_188_718_993_418));
      assert_eq!(user_id("FourCord"), None);
      assert_eq!(user_id("12345"), None);
      assert_eq!(user_id("1078973188718993418 (me)"), None);
   }

   #[test]
   fn saved_answers_round_trip() {
      let saved = Saved {
         author: Author {
            id:     123_456_789_012_345_678,
            name:   "x".to_owned(),
            avatar: None,
         },
         at:     7,
      };
      let body = serde_json::to_vec(&File { authors: vec![saved] }).unwrap();
      let file: File = serde_json::from_slice(&body).unwrap();
      assert_eq!(file.authors[0].author.id, 123_456_789_012_345_678);
      assert_eq!(file.authors[0].at, 7);
   }
}
