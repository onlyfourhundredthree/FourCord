//! Profile badges plugins add at runtime (`phoenix.ui.setProfileBadges`).
//!
//! A plugin sets the badges of one user at a time, which go into the response
//! to `GET /users/{id}/profile` right behind FourCord's own, the way Vencord's
//! badge API puts a plugin's badges first. The icon of a badge is already the
//! name Discord's badge directory builds its address from: the platform
//! resolves an SVG or an `https` picture into one before it gets here.
//!
//! Badges go away with the plugin that set them.

use std::{
   collections::HashMap,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use crate::badges::ICON_PREFIX;

/// Badges one user can carry from a plugin.
pub const MOST_PER_USER: usize = 8;
/// Users one plugin can give badges, against a plugin that never clears.
pub const MOST_USERS: usize = 20_000;

/// One badge a plugin gives a user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginBadge {
   /// `[a-z0-9-_]`, up to 48 characters.
   pub id:          String,
   /// The tooltip.
   pub description: String,
   /// What Discord builds the icon address from.
   pub icon:        String,
   pub link:        Option<String>,
}

impl PluginBadge {
   /// Whether the badge is one Discord's profile can show.
   #[must_use]
   pub fn valid(&self) -> bool {
      let plain = |text: &str| {
         !text.is_empty()
            && text.len() <= 48
            && text
               .bytes()
               .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
      };
      plain(&self.id)
         && !self.icon.is_empty()
         && self.icon.len() <= 512
         && !self.description.trim().is_empty()
         && self.description.chars().count() <= 120
         && self
            .link
            .as_deref()
            .is_none_or(|link| link.starts_with("https://") && link.len() <= 300)
   }

   /// The badge as Discord's profile response lists one. Its id starts with
   /// [`ICON_PREFIX`], so a response that already holds it is not added to
   /// twice.
   fn to_discord(&self, plugin: &str) -> serde_json::Value {
      let mut badge = serde_json::json!({
         "id": format!("{ICON_PREFIX}{}-{}", slug(plugin), self.id),
         "description": self.description,
         "icon": self.icon,
      });
      if let Some(link) = &self.link {
         badge["link"] = serde_json::Value::String(link.clone());
      }
      badge
   }
}

/// A plugin's name as it goes into a badge id.
fn slug(plugin: &str) -> String {
   plugin
      .chars()
      .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
      .collect()
}

/// By plugin, then user.
static BADGES: Mutex<Option<HashMap<String, HashMap<u64, Vec<PluginBadge>>>>> = Mutex::new(None);
static READY: AtomicBool = AtomicBool::new(false);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
   mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Called by the platform once a badge's icon name can be turned into a
/// picture, so plugins can be told whether their badges can show.
pub fn set_ready() {
   READY.store(true, Ordering::Release);
}

/// Whether badges added here can show a picture on this platform.
#[must_use]
pub fn ready() -> bool {
   READY.load(Ordering::Acquire)
}

/// Gives `user` exactly `badges` from `plugin`, none of them clearing what it
/// gave before. Invalid ones are dropped. Whether anything changed.
pub fn set(plugin: &str, user: u64, badges: Vec<PluginBadge>) -> bool {
   let mut badges = badges.into_iter().filter(PluginBadge::valid).collect::<Vec<_>>();
   badges.dedup_by(|a, b| a.id == b.id);
   badges.truncate(MOST_PER_USER);
   let mut held = lock(&BADGES);
   let users = held.get_or_insert_with(HashMap::new).entry(plugin.to_owned()).or_default();
   if badges.is_empty() {
      return users.remove(&user).is_some();
   }
   if users.len() >= MOST_USERS && !users.contains_key(&user) {
      log::warn!("plugin badges: {plugin} already gave {MOST_USERS} users badges");
      return false;
   }
   users.insert(user, badges.clone()) != Some(badges)
}

/// Takes everything `plugin` gave back.
pub fn clear_plugin(plugin: &str) {
   if let Some(held) = lock(&BADGES).as_mut() {
      held.remove(plugin);
   }
}

/// Whether any plugin gave `user` a badge.
#[must_use]
pub fn has(user: u64) -> bool {
   lock(&BADGES)
      .as_ref()
      .is_some_and(|held| held.values().any(|users| users.contains_key(&user)))
}

/// `user`'s badges as a profile response lists them, plugin by plugin.
#[must_use]
pub fn of(user: u64) -> Vec<serde_json::Value> {
   let held = lock(&BADGES);
   let Some(held) = held.as_ref() else {
      return Vec::new();
   };
   let mut plugins = held.keys().collect::<Vec<_>>();
   plugins.sort();
   plugins
      .into_iter()
      .flat_map(|plugin| {
         held[plugin]
            .get(&user)
            .into_iter()
            .flatten()
            .map(|badge| badge.to_discord(plugin))
      })
      .collect()
}

#[cfg(test)]
mod tests {
   use super::*;

   fn badge(id: &str) -> PluginBadge {
      PluginBadge {
         id:          id.to_owned(),
         description: "Desktop: Online".to_owned(),
         icon:        "phx_s_abc".to_owned(),
         link:        None,
      }
   }

   #[test]
   fn badges_are_kept_per_plugin_and_user() {
      let user = 900_000_000_000_000_001;
      assert!(!has(user));
      assert!(set("badge-test-a", user, vec![badge("desktop"), badge("bad id"), badge("desktop")]));
      assert!(has(user));
      // The same badges again change nothing.
      assert!(!set("badge-test-a", user, vec![badge("desktop")]));
      assert!(set("badge-test-b", user, vec![badge("mobile")]));
      let listed = of(user);
      assert_eq!(listed.len(), 2);
      assert_eq!(listed[0]["id"], "4cord-badge-test-a-desktop");
      assert_eq!(listed[0]["icon"], "phx_s_abc");
      assert_eq!(listed[1]["id"], "4cord-badge-test-b-mobile");
      clear_plugin("badge-test-a");
      assert_eq!(of(user).len(), 1);
      assert!(set("badge-test-b", user, Vec::new()));
      assert!(!has(user));
   }

   #[test]
   fn invalid_badges_never_get_in() {
      let mut link = badge("ok");
      link.link = Some("http://evil.example".to_owned());
      let mut empty = badge("empty");
      empty.description = "  ".to_owned();
      assert!(!link.valid());
      assert!(!empty.valid());
      assert!(badge("ok-1_2").valid());
      assert!(!badge("Upper").valid());
   }
}
