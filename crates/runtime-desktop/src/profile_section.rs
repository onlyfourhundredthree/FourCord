//! Sections plugins add under a profile's role list
//! (`phoenix.ui.addProfileSection`).
//!
//! The element layout hook ([`crate::elements`]) puts them right after the
//! role list's host among its parent's children: the first container Discord
//! lays out under the `Hosted<…roles::RolesMsg>` ID ([`is_roles_host`]), on
//! the profile popout of a server member or bot and on the full profile. A
//! profile outside a server has no role
//! list, so they show only in servers. Whose profile it is comes from the
//! profile Discord fetched last, and the server from that fetch's `guild_id`,
//! else the server open now. Plugins render on a worker thread and
//! what they return is kept per user and server, so the layout never waits on
//! them.

use std::{
   collections::HashMap,
   sync::{
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use crate::gpui::{
   self,
   Piece,
   RawAnyElement,
   RawDiv,
};

/// Whether `name` is the ID Discord gives the role list's host on the profile
/// popout and the full profile, users' and bots' (under `profile-bot-roles`)
/// alike, as `DevTools` shows it:
/// `discord_desktop_profile_view::nav::profile::pronouns::Hosted<discord_desktop_profile_view::roles::RolesMsg>`.
/// Taken by its `Hosted<…::roles::RolesMsg>` part, so a moved module still
/// matches; the `pb-roles` name is not on the stack there.
pub fn is_roles_host(name: &[u8]) -> bool {
   const HOSTED: &[u8] = b"Hosted<";
   const ROLES: &[u8] = b"::roles::RolesMsg>";
   name.ends_with(ROLES) && name.windows(HOSTED.len()).any(|part| part == HOSTED)
}

/// Whose profile, and in which server (0 for none).
pub type Key = (u64, u64);

/// What one plugin's section draws for one profile.
#[derive(Clone)]
pub struct Section {
   pub id:       u64,
   pub priority: i32,
   pub title:    String,
   pub chips:    Vec<Piece>,
   /// The button at the end of the title: the id its press sends, and its
   /// label.
   pub action:   Option<(u64, String)>,
}

/// Profiles whose sections are kept before all are asked again.
const MAX_CACHE_ENTRIES: usize = 256;
const TITLE_PX: f32 = 12.0;
const CHIP_PX: f32 = 12.0;
const ALIGN_CENTER: u8 = 4;
const FLEX_WRAP: u8 = 1;

/// How many sections plugins added.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
/// What the plugins returned per profile, in priority order.
static CACHE: LazyLock<Mutex<HashMap<Key, Vec<Section>>>> = LazyLock::new(Mutex::default);
/// Bumped whenever the cache is dropped, so sections rendered before are not
/// kept.
static GENERATION: AtomicU64 = AtomicU64::new(0);
static WORKER: OnceLock<mpsc::Sender<Key>> = OnceLock::new();
/// Held while the worker starts, so two threads never start one each.
static STARTING: Mutex<()> = Mutex::new(());

/// Whether a plugin added a section, so the layout hook looks for role lists.
pub fn wanted() -> bool {
   ACTIVE.load(Ordering::Acquire) > 0
}

/// Notes how many sections plugins added, putting the layout hook in or out.
pub fn set_active_count(count: usize) {
   let was = ACTIVE.swap(count, Ordering::AcqRel);
   if (was == 0) != (count == 0) {
      // The layout hook goes in or out with the next theme flush.
      crate::mana_theme::request_apply();
   }
}

/// The profile open now: the user Discord fetched a profile of last, and the
/// server it fetched it for, else the server open now, as a fetch without a
/// `guild_id` still lays out a server member's role list there. Runs in the
/// per-Div layout hook, so it only reads the cached location, never the store.
pub fn current() -> Option<Key> {
   let user = phoenix_runtime::badges::last_profile_user()?;
   let guild = phoenix_runtime::badges::last_profile_guild()
      .or_else(|| phoenix_runtime::navigation::cached().and_then(|here| here.guild));
   Some((user, guild.unwrap_or(0)))
}

/// Where the cache stands, read before a render so [`store`] drops what was
/// rendered before the cache was.
pub fn generation() -> u64 {
   GENERATION.load(Ordering::Acquire)
}

/// Drops what every profile, or `user`'s, drew, so the plugins are asked
/// again, and redraws.
pub fn clear(user: Option<u64>) {
   let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
   GENERATION.fetch_add(1, Ordering::AcqRel);
   match user {
      Some(user) => cache.retain(|&(held, _), _| held != user),
      None => cache.clear(),
   }
   drop(cache);
   crate::accessories::invalidate_discord_windows();
}

/// Keeps `section` for `key`, or takes section `id` away there when it is
/// `None`, unless the cache was dropped since `generation`. Redraws when that
/// profile is open.
pub fn store(key: Key, id: u64, section: Option<Section>, generation: u64) {
   let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
   if GENERATION.load(Ordering::Acquire) != generation {
      return;
   }
   let Some(sections) = cache.get_mut(&key) else {
      return;
   };
   sections.retain(|held| held.id != id);
   if let Some(section) = section {
      sections.push(section);
      sections.sort_by_key(|section| section.priority);
   }
   drop(cache);
   if current() == Some(key) {
      crate::accessories::invalidate_discord_windows();
   }
}

/// What the plugins returned for `key`, asking them when it is unknown.
fn lookup(key: Key) -> Vec<Section> {
   let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(sections) = cache.get(&key) {
      return sections.clone();
   }
   if cache.len() >= MAX_CACHE_ENTRIES {
      cache.clear();
   }
   // Rendered sections land in this entry as they come.
   cache.insert(key, Vec::new());
   drop(cache);
   if worker().is_none_or(|tx| tx.send(key).is_err()) {
      // Nothing renders it, so a later lookup asks again.
      CACHE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .remove(&key);
   }
   Vec::new()
}

/// The thread plugins render on, started the first time it is needed and
/// kept only once it runs, so a failed start is tried again.
fn worker() -> Option<&'static mpsc::Sender<Key>> {
   if let Some(tx) = WORKER.get() {
      return Some(tx);
   }
   let _starting = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some(tx) = WORKER.get() {
      return Some(tx);
   }
   let (tx, rx) = mpsc::channel::<Key>();
   match std::thread::Builder::new()
      .name("fourcord-profile-sections".to_owned())
      .spawn(move || {
         while let Ok(key) = rx.recv() {
            if let Some(engine) = phoenix_runtime::engine() {
               crate::js::ui::render_profile_sections(&engine, key);
            }
         }
      }) {
      Ok(_) => Some(WORKER.get_or_init(|| tx)),
      Err(err) => {
         log::warn!("profile sections: no thread to render them on: {err}");
         None
      },
   }
}

/// The sections of the profile open now, a column to put last in its role
/// list, or `None` while none has anything to show.
pub fn element() -> Option<RawAnyElement> {
   static UNKNOWN: AtomicBool = AtomicBool::new(false);
   let Some(key) = current() else {
      if !UNKNOWN.swap(true, Ordering::Relaxed) {
         log::info!("profile sections: a role list laid out before any profile fetch was seen");
      }
      return None;
   };
   let sections = lookup(key);
   if sections.is_empty() {
      return None;
   }
   let mut column = gpui::v_stack(0.0)?;
   gpui::style_div(&mut column, |s| {
      s.lengths(&s.at.gap, gpui::gpui_rems(0.5));
      s.length(s.at.padding[0], gpui::gpui_rems(0.5));
      s.length(s.at.size[0], gpui::W_FULL);
   });
   for section in &sections {
      if let Some(block) = block(section) {
         column = gpui::push_div(column, block);
      }
   }
   gpui::div_any(column)
}

/// One section: its title and button over its chips, which wrap.
fn block(section: &Section) -> Option<RawDiv> {
   let palette = crate::mana_theme::fourcord_palette();
   let mut block = gpui::v_stack(0.0)?;
   gpui::style_div(&mut block, |s| {
      s.lengths(&s.at.gap, gpui::gpui_rems(0.375));
      s.length(s.at.size[0], gpui::W_FULL);
   });
   let mut head = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut head, |s| {
      s.lengths(&s.at.gap, gpui::gpui_rems(0.5));
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   let title_color = crate::mana_theme::color_to_hsla(palette.text, None);
   if let Some(title) = text(&section.title, TITLE_PX, title_color, Some(600.0)) {
      head = gpui::push_div(head, title);
   }
   if let Some((id, label)) = &section.action {
      let button = crate::composer::buttons::Button {
         id:         *id,
         label:      label.clone(),
         tint:       Some(crate::mana_theme::color_to_argb(palette.accent)),
         background: None,
         icon:       None,
      };
      if let Some(mut element) = crate::composer::buttons::bare(&button) {
         gpui::push_any(&mut head, &mut element);
      }
   }
   block = gpui::push_div(block, head);
   let mut chips = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut chips, |s| {
      s.lengths(&s.at.gap, gpui::gpui_rems(0.25));
      s.set(s.at.flex_wrap, FLEX_WRAP);
      s.length(s.at.size[0], gpui::W_FULL);
   });
   for piece in &section.chips {
      if let Some(chip) = chip(piece, palette.text) {
         chips = gpui::push_div(chips, chip);
      }
   }
   Some(gpui::push_div(block, chips))
}

/// A piece as a chip: its text in its color on a faint wash of it.
fn chip(piece: &Piece, text_color: phoenix_themes::Color) -> Option<RawDiv> {
   if piece.text.is_empty() {
      return None;
   }
   let color = piece.color.map_or_else(
      || crate::mana_theme::color_to_hsla(text_color, None),
      gpui::argb_to_hsla,
   );
   let mut chip = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut chip, |s| {
      s.set(s.at.align_items, ALIGN_CENTER);
      s.length(s.at.padding[0], gpui::gpui_rems(0.125));
      s.length(s.at.padding[2], gpui::gpui_rems(0.125));
      s.length(s.at.padding[1], gpui::gpui_rems(0.375));
      s.length(s.at.padding[3], gpui::gpui_rems(0.375));
      s.lengths(&s.at.corner_radii, gpui::gpui_rems(0.25));
      s.solid_background([color[0], color[1], color[2], 0.16]);
   });
   let line = text(&piece.text, CHIP_PX, color, Some(500.0))?;
   Some(gpui::push_div(chip, line))
}

/// `text` at `px` (at 100% zoom) in `color`, at `weight` where the build lets
/// a div set one.
fn text(text: &str, px: f32, color: [f32; 4], weight: Option<f32>) -> Option<RawDiv> {
   let mut line = gpui::raw_div()?;
   gpui::style_div(&mut line, |s| {
      s.length(s.at.font_size, gpui::gpui_rems(px / 16.0));
      s.length(s.at.line_height, gpui::gpui_rems((px + 4.0) / 16.0));
      s.hsla(s.at.text_color, color);
      if let (Some(field), Some(weight)) = (s.at.font_weight, weight) {
         s.float(field, weight);
      }
   });
   let mut any = gpui::str_to_any(text)?;
   gpui::push_any(&mut line, &mut any).then_some(line)
}

#[cfg(test)]
mod tests {
   use super::*;

   fn section(id: u64, priority: i32) -> Section {
      Section {
         id,
         priority,
         title: format!("s{id}"),
         chips: Vec::new(),
         action: None,
      }
   }

   #[test]
   fn the_role_list_host_is_known_by_its_hosted_roles_id() {
      let host = b"discord_desktop_profile_view::nav::profile::pronouns::Hosted<discord_desktop_profile_view::roles::RolesMsg>";
      assert!(is_roles_host(host));
      assert!(is_roles_host(b"moved::Hosted<x::roles::RolesMsg>"));
      for other in [
         &b"discord_desktop_profile_view::nav::profile::pronouns::Hosted<()>"[..],
         b"profile-bot-roles",
         b"pb-roles",
         b"el",
         b"x::roles::RolesMsg>",
         b"Hosted<x::roles::RolesMsgs>",
      ] {
         assert!(!is_roles_host(other), "{}", String::from_utf8_lossy(other));
      }
   }

   #[test]
   fn sections_land_in_priority_order_and_stale_ones_are_dropped() {
      let key = (123_456_789_012_345_678, 876_543_210_987_654_321);
      CACHE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .insert(key, Vec::new());
      let generation = generation();
      store(key, 2, Some(section(2, 5)), generation);
      store(key, 1, Some(section(1, -1)), generation);
      store(key, 2, Some(section(2, 3)), generation);
      let ids = |key| {
         CACHE.lock().unwrap_or_else(PoisonError::into_inner)[&key]
            .iter()
            .map(|section| (section.id, section.priority))
            .collect::<Vec<_>>()
      };
      assert_eq!(ids(key), [(1, -1), (2, 3)]);
      store(key, 1, None, generation);
      assert_eq!(ids(key), [(2, 3)]);
      GENERATION.fetch_add(1, Ordering::AcqRel);
      store(key, 3, Some(section(3, 0)), generation);
      assert_eq!(ids(key), [(2, 3)], "rendered before the cache was dropped");
   }
}
