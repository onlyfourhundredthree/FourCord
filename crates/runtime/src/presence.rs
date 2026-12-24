//! Which friends are online, from `READY_SUPPLEMENTAL`'s friend presences and
//! the guild-less `PRESENCE_UPDATE`s after it, which are friends' own; and on
//! which platforms everyone is, from every presence the gateway brings, kept
//! from the first frame on so a plugin that starts later still knows them.

use std::{
   collections::{
      BTreeMap,
      HashMap,
   },
   sync::{
      Mutex,
      PoisonError,
   },
};

use serde::Deserialize;
use serde_json::Value;

/// By user id, whether that friend is online. `None` before
/// `READY_SUPPLEMENTAL`.
static FRIENDS: Mutex<Option<HashMap<u64, bool>>> = Mutex::new(None);

#[derive(Deserialize)]
struct Supplemental {
   merged_presences: Merged,
}

#[derive(Deserialize)]
struct Merged {
   #[serde(default)]
   friends: Vec<FriendPresence>,
}

#[derive(Deserialize)]
struct FriendPresence {
   user_id: String,
   status:  String,
}

#[derive(Deserialize)]
struct PresenceUpdate {
   user:     User,
   status:   String,
   guild_id: Option<String>,
}

#[derive(Deserialize)]
struct User {
   id: String,
}

fn online(status: &str) -> bool {
   status != "offline" && status != "invisible"
}

fn friends() -> std::sync::MutexGuard<'static, Option<HashMap<u64, bool>>> {
   FRIENDS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts over from the friend presences in `READY_SUPPLEMENTAL`'s `json`.
pub fn ready_supplemental(json: &str) {
   let supplemental = match serde_json::from_str::<Supplemental>(json) {
      Ok(supplemental) => supplemental,
      Err(err) => {
         log::warn!("presence: READY_SUPPLEMENTAL does not parse: {err}");
         return;
      },
   };
   let statuses = supplemental
      .merged_presences
      .friends
      .iter()
      .filter_map(|presence| Some((presence.user_id.parse().ok()?, online(&presence.status))))
      .collect();
   *friends() = Some(statuses);
}

/// Takes a friend's new status from a guild-less `PRESENCE_UPDATE`'s `json`.
pub fn presence_update(json: &str) {
   // Members' presences carry their server and outnumber friends' by far.
   if json.contains("\"guild_id\":\"") {
      return;
   }
   let Ok(update) = serde_json::from_str::<PresenceUpdate>(json) else {
      return;
   };
   let (None, Ok(id)) = (update.guild_id, update.user.id.parse()) else {
      return;
   };
   if let Some(statuses) = friends().as_mut() {
      statuses.insert(id, online(&update.status));
   }
}

/// How many friends are online, idle or busy. `None` before
/// `READY_SUPPLEMENTAL`.
#[must_use]
pub fn online_friends() -> Option<u32> {
   friends().as_ref().map(|statuses| {
      u32::try_from(statuses.values().filter(|&&online| online).count()).unwrap_or(u32::MAX)
   })
}

/// A user's `client_status`: platform to status, like `{"desktop": "dnd"}`.
pub type Platforms = BTreeMap<String, String>;

/// By user id, the platforms each user is on now. Offline users are left out.
static PLATFORMS: Mutex<Option<HashMap<u64, Platforms>>> = Mutex::new(None);
/// More users than any account sees; past it new ones are not kept.
const MOST_USERS: usize = 250_000;

fn platforms_map() -> std::sync::MutexGuard<'static, Option<HashMap<u64, Platforms>>> {
   PLATFORMS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The id a presence is about: its `user.id` or its `user_id`.
fn presence_user(presence: &Value) -> Option<u64> {
   presence
      .get("user")
      .and_then(|user| user.get("id"))
      .or_else(|| presence.get("user_id"))?
      .as_str()?
      .parse()
      .ok()
}

/// Takes one presence in: its platforms, or none when it is offline. One
/// without `client_status` changes nothing unless it says offline.
fn take(map: &mut HashMap<u64, Platforms>, presence: &Value, fallback_user: Option<u64>) {
   let Some(id) = presence_user(presence).or(fallback_user) else {
      return;
   };
   let status = presence.get("status").and_then(Value::as_str).unwrap_or("");
   if !online(status) && !status.is_empty() {
      map.remove(&id);
      return;
   }
   let Some(client) = presence.get("client_status").and_then(Value::as_object) else {
      return;
   };
   let platforms: Platforms = client
      .iter()
      .filter(|(platform, _)| platform.as_str() != "unknown")
      .filter_map(|(platform, status)| Some((platform.clone(), status.as_str()?.to_owned())))
      .collect();
   if platforms.is_empty() {
      map.remove(&id);
   } else if map.len() < MOST_USERS || map.contains_key(&id) {
      map.insert(id, platforms);
   }
}

fn take_all(map: &mut HashMap<u64, Platforms>, list: Option<&Value>) {
   for presence in list.and_then(Value::as_array).into_iter().flatten() {
      take(map, presence, None);
   }
}

/// A member list entry's or a member's own presence.
fn take_member(map: &mut HashMap<u64, Platforms>, member: &Value) {
   let user = member
      .get("user")
      .and_then(|user| user.get("id"))
      .and_then(Value::as_str)
      .and_then(|id| id.parse().ok());
   if let Some(presence) = member.get("presence") {
      take(map, presence, user);
   }
}

/// By the address of the store whose gateway delivered it, the account the
/// last `READY` there named. Desktop keeps one store and one gateway per
/// account, so a `SESSIONS_REPLACE`, which names no user, belongs to the
/// account of the store it arrives on.
static CONNECTIONS: Mutex<Option<HashMap<usize, u64>>> = Mutex::new(None);

fn connections() -> std::sync::MutexGuard<'static, Option<HashMap<usize, u64>>> {
   CONNECTIONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes in the platforms an event's `json` carries, for the events that
/// carry presences. `connection` is the address of the store whose gateway
/// delivered the event, or 0 when it came from elsewhere.
pub fn platforms_from(connection: usize, event: &str, json: &str) {
   if event == "SESSIONS_REPLACE" {
      // Filed under the account whose gateway sent it; a connection no READY
      // named could be any account's, so its list is dropped rather than
      // overwrite another account's own platforms.
      let user = (connection != 0)
         .then(|| connections().as_ref()?.get(&connection).copied())
         .flatten();
      if user.is_some()
         && let Ok(value) = serde_json::from_str::<Value>(json)
      {
         take_sessions(user, &value);
      }
      return;
   }
   let wanted = matches!(
      event,
      "READY"
         | "READY_SUPPLEMENTAL"
         | "PRESENCE_UPDATE"
         | "PRESENCES_REPLACE"
         | "GUILD_CREATE"
         | "GUILD_MEMBERS_CHUNK"
         | "GUILD_MEMBER_LIST_UPDATE"
         | "GUILD_MEMBER_ADD"
         | "GUILD_MEMBER_UPDATE"
   );
   // READY also carries the account's own sessions, which no presence has.
   if !wanted || !json.contains("client_status") && !matches!(event, "PRESENCE_UPDATE" | "READY") {
      return;
   }
   let Ok(value) = serde_json::from_str::<Value>(json) else {
      return;
   };
   let mut guard = platforms_map();
   let map = guard.get_or_insert_with(HashMap::new);
   match event {
      "READY" => {
         take_all(map, value.get("presences"));
         take_merged(map, value.get("merged_presences"));
         let own = value
            .get("user")
            .and_then(|user| user.get("id"))
            .and_then(Value::as_str)
            .and_then(|id| id.parse().ok());
         drop(guard);
         if connection != 0
            && let Some(own) = own
         {
            connections().get_or_insert_with(HashMap::new).insert(connection, own);
         }
         if let Some(sessions) = value.get("sessions") {
            take_sessions(own, sessions);
         }
      },
      "READY_SUPPLEMENTAL" => take_merged(map, value.get("merged_presences")),
      "PRESENCE_UPDATE" => take(map, &value, None),
      "PRESENCES_REPLACE" => take_all(map, Some(&value)),
      "GUILD_CREATE" | "GUILD_MEMBERS_CHUNK" => take_all(map, value.get("presences")),
      "GUILD_MEMBER_LIST_UPDATE" => {
         for op in value.get("ops").and_then(Value::as_array).into_iter().flatten() {
            let many = op.get("items").and_then(Value::as_array).into_iter().flatten();
            for item in many.chain(op.get("item")) {
               if let Some(member) = item.get("member") {
                  take_member(map, member);
               }
            }
         }
      },
      _ => take_member(map, &value),
   }
}

/// `merged_presences`: friends, and a list per server.
fn take_merged(map: &mut HashMap<u64, Platforms>, merged: Option<&Value>) {
   let Some(merged) = merged else {
      return;
   };
   take_all(map, merged.get("friends"));
   for guild in merged.get("guilds").and_then(Value::as_array).into_iter().flatten() {
      take_all(map, Some(guild));
   }
}

/// By account, the platforms its own sessions are on, from `READY`'s
/// `sessions` and `SESSIONS_REPLACE`: the gateway sends no presence of the
/// account itself, so its profile would show none.
static OWN: Mutex<Option<HashMap<u64, Platforms>>> = Mutex::new(None);

/// Takes the account `user`'s session list in, the way Vencord's
/// `getOwnStatus` reads it: per platform, online wins over idle and idle over
/// the rest.
fn take_sessions(user: Option<u64>, sessions: &Value) {
   let (Some(user), Some(list)) = (user, sessions.as_array()) else {
      return;
   };
   let rank = |status: &str| match status {
      "online" => 2,
      "idle" => 1,
      _ => 0,
   };
   let mut platforms = Platforms::new();
   for session in list {
      let client = session
         .get("client_info")
         .and_then(|info| info.get("client"))
         .and_then(Value::as_str);
      let status = session.get("status").and_then(Value::as_str);
      let (Some(client), Some(status)) = (client, status) else {
         continue;
      };
      if client == "unknown" || !online(status) {
         continue;
      }
      let better = platforms.get(client).is_none_or(|held| rank(status) > rank(held));
      if better {
         platforms.insert(client.to_owned(), status.to_owned());
      }
   }
   let mut guard = OWN.lock().unwrap_or_else(PoisonError::into_inner);
   let own = guard.get_or_insert_with(HashMap::new);
   if platforms.is_empty() {
      own.remove(&user);
   } else {
      own.insert(user, platforms);
   }
   drop(guard);
}

/// The platforms `user` is on, as the gateway last said, or `None`. The
/// account's own sessions come first.
#[must_use]
pub fn platforms(user: u64) -> Option<Platforms> {
   let own = OWN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .and_then(|own| own.get(&user).cloned());
   own.or_else(|| platforms_map().as_ref()?.get(&user).cloned())
}

/// Every user whose platforms are known.
#[must_use]
pub fn known_users() -> Vec<u64> {
   platforms_map()
      .as_ref()
      .map(|map| map.keys().copied().collect())
      .unwrap_or_default()
}

#[cfg(test)]
mod platform_tests {
   use super::*;

   #[test]
   fn platforms_come_from_every_presence_source() {
      platforms_from(
         0,
         "READY_SUPPLEMENTAL",
         r#"{"merged_presences":{"friends":[{"user_id":"11","status":"online","client_status":{"mobile":"online"}}],
            "guilds":[[{"user_id":"12","status":"dnd","client_status":{"desktop":"dnd","web":"dnd"}}]]}}"#,
      );
      assert_eq!(platforms(11).unwrap().get("mobile").map(String::as_str), Some("online"));
      assert_eq!(platforms(12).unwrap().len(), 2);
      platforms_from(
         0,
         "GUILD_MEMBER_LIST_UPDATE",
         r#"{"ops":[{"op":"SYNC","items":[{"member":{"user":{"id":"13"},"presence":{"status":"idle","client_status":{"desktop":"idle"}}}}]}]}"#,
      );
      assert_eq!(platforms(13).unwrap().get("desktop").map(String::as_str), Some("idle"));
      platforms_from(0, "PRESENCE_UPDATE", r#"{"user":{"id":"12"},"status":"offline","client_status":{}}"#);
      assert!(platforms(12).is_none());
      assert!(known_users().contains(&11));
   }

   #[test]
   fn own_sessions_give_the_account_its_platforms() {
      platforms_from(
         0,
         "READY",
         r#"{"user":{"id":"21"},"sessions":[{"status":"idle","client_info":{"client":"desktop"}},
            {"status":"online","client_info":{"client":"desktop"}},{"status":"dnd","client_info":{"client":"mobile"}},
            {"status":"online","client_info":{"client":"unknown"}}]}"#,
      );
      let own = platforms(21).unwrap();
      assert_eq!(own.get("desktop").map(String::as_str), Some("online"));
      assert_eq!(own.get("mobile").map(String::as_str), Some("dnd"));
      assert_eq!(own.len(), 2);
   }

   #[test]
   fn sessions_replace_goes_to_the_account_whose_gateway_sent_it() {
      platforms_from(0x31, "READY", r#"{"user":{"id":"31"},"sessions":[]}"#);
      platforms_from(0x32, "READY", r#"{"user":{"id":"32"},"sessions":[]}"#);
      let mobile = r#"[{"status":"online","client_info":{"client":"mobile"}}]"#;
      platforms_from(0x32, "SESSIONS_REPLACE", mobile);
      assert!(platforms(31).is_none());
      assert_eq!(platforms(32).unwrap().get("mobile").map(String::as_str), Some("online"));
      // A connection no READY named, or none, is nobody's.
      platforms_from(0x33, "SESSIONS_REPLACE", mobile);
      platforms_from(0, "SESSIONS_REPLACE", mobile);
      assert!(platforms(31).is_none());
   }
}