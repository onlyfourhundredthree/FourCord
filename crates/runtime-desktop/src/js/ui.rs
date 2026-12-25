//! Desktop `phoenix.ui` bindings backed by [`phoenix_ui_desktop`] and native
//! GPUI message accessories ([`crate::accessories`]).
//!
//! Native clipboard, toasts, notifications, and `addMessageAccessory` run live
//! on Desktop Phoenix. Remaining mobile-only UI-op slot hooks return harmless
//! no-op removers so cross-platform plugins load cleanly without throwing.

use std::{
   cell::RefCell,
   rc::Rc,
   sync::{
      Arc,
      atomic::{
         AtomicU64,
         Ordering,
      },
   },
   time::Duration,
};

use phoenix_runtime::{
   ChoiceSpec,
   IconSpec,
   MenuTarget,
   arguments::Input,
   discord::RequestAction,
   js::{
      Engine,
      Registry,
      background::{
         Settlement,
         in_background,
      },
      checked_icon,
      granted,
      restart_budget,
   },
   permissions::url_host,
   store::{
      self,
      Cell,
   },
};
use phoenix_runtime::ShortcutSpec as Shortcut;
use rquickjs::{
   Array,
   CatchResultExt,
   Ctx,
   Exception,
   Function,
   Object,
   Value,
   function::{
      Opt,
      This,
   },
};

use crate::{
   accessories::{
      self,
      RenderedAccessory,
      Side,
   },
   call_idle::Timer,
   composer,
   context_menu::{
      self,
      ActionMeta,
   },
   counts::Count,
   double_click,
   emoji,
   forward,
   holds::{
      self,
      Hold,
   },
   icons,
   js::{
      Desktop,
      commands::{
         self,
         Outcome,
      },
   },
   members::Place,
   modal::{
      self,
      ModalButton,
      ModalSection,
      PageModalSpec,
      Prompt,
   },
   notices::{
      self,
      Notice,
   },
   roles,
   server_list,
   server_tooltip,
   shortcuts,
   sidebar,
   spotify::{
      self,
      Tweak,
   },
   sticker,
   toolbar,
};

#[derive(Clone)]
pub struct DesktopAccessory<'js> {
   pub id:       u64,
   pub plugin:   String,
   pub priority: i32,
   pub render:   Function<'js>,
}

/// A `phoenix.ui.addMemberDecoration` or `addMessageHeaderDecoration`
/// callback.
#[derive(Clone)]
pub struct DesktopMember<'js> {
   pub id:       u64,
   pub plugin:   String,
   pub priority: i32,
   pub render:   Function<'js>,
   /// Where a channel decoration draws in its row.
   pub side:     Side,
}

#[derive(Clone)]
pub struct DesktopAction<'js> {
   pub id:       u64,
   pub plugin:   String,
   pub label:    String,
   pub icon:     Option<String>,
   pub danger:   bool,
   pub priority: i32,
   pub visible:  Option<Function<'js>>,
   /// Asked as the row's submenu opens, for rows whose label depends on what
   /// the menu is on.
   pub relabel:  Option<Function<'js>>,
   pub on_press: Function<'js>,
   /// The action whose submenu this one sits in.
   pub parent:   Option<u64>,
   /// Which context menu the row is in.
   pub kind:     MenuTarget,
}

impl DesktopAction<'_> {
   pub fn meta(&self) -> ActionMeta {
      ActionMeta {
         id:          self.id,
         label:       self.label.clone(),
         icon:        self.icon.clone(),
         danger:      self.danger,
         priority:    self.priority,
         has_visible: self.visible.is_some(),
         parent:      self.parent,
         owner:       context_menu::Owner::Js,
         kind:        self.kind,
      }
   }
}

fn noop_handle<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Function<'js>> {
   let remove = Function::new(ctx.clone(), || {})?;
   remove.set("update", Function::new(ctx.clone(), || {})?)?;
   remove.set("close", Function::new(ctx.clone(), || {})?)?;
   Ok(remove)
}

/// Whether a render's icon may draw the image at a `uri`, checked against its
/// plugin's permissions.
type MayLoad<'a> = &'a dyn Fn(&str) -> bool;

/// For results drawn where images are not, which keep only their SVGs.
const NO_IMAGES: MayLoad<'static> = &|_| false;

/// Whether an icon of `plugin` may draw the `http(s)` image at `uri`. GPUI
/// hands any other string to Discord's asset loader, so those keep the SVG.
fn web_image(ctx: &Ctx<'_>, plugin: &str, uri: &str) -> bool {
   let web = ["https://", "http://"].iter().any(|scheme| {
      uri.get(..scheme.len())
         .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
   });
   web && phoenix_runtime::js::image_allowed(ctx, plugin, uri)
}

/// What a render returned. Under message `message`, an object with `markup:
/// true` has its text drawn as Discord markup.
fn parse_rendered(
   value: &Value<'_>,
   priority: i32,
   may_load: MayLoad<'_>,
   message: Option<u64>,
) -> Option<RenderedAccessory> {
   if value.is_null() || value.is_undefined() || value.as_bool() == Some(false) {
      return None;
   }
   if let Some(s) = value.as_string() {
      let text = s.to_string().ok()?;
      if text.is_empty() {
         return None;
      }
      return Some(RenderedAccessory {
         priority,
         text,
         color: None,
         tint: None,
         text_color: None,
         text_oklab: false,
         icons: Vec::new(),
         side: Side::Start,
         header: false,
         markup: None,
         row: crate::row_style::RowStyle::default(),
      });
   }
   if let Some(obj) = value.as_object() {
      let text = obj
         .get::<_, Option<String>>("text")
         .ok()
         .flatten()
         .unwrap_or_default();
      let color = obj
         .get::<_, Option<f64>>("color")
         .ok()
         .flatten()
         .map(to_argb);
      let tint = obj
         .get::<_, Option<f64>>("tint")
         .ok()
         .flatten()
         .map(to_argb);
      let text_color = obj
         .get::<_, Option<f64>>("textColor")
         .ok()
         .flatten()
         .map(to_argb);
      let text_oklab = obj.get::<_, Option<String>>("textColorMix").ok().flatten().as_deref() == Some("oklab");
      let icons = parse_icons(obj, may_load);
      let row = crate::row_style::read(obj);
      if text.is_empty()
         && tint.is_none()
         && text_color.is_none()
         && icons.is_empty()
         && row.is_empty()
      {
         return None;
      }
      let markup = message
         .filter(|_| obj.get::<_, Option<bool>>("markup").ok().flatten() == Some(true))
         .and_then(|message| crate::markup::prepare(&text, message));
      return Some(RenderedAccessory {
         priority,
         text,
         color,
         tint,
         text_color,
         text_oklab,
         icons,
         side: Side::Start,
         header: false,
         markup,
         row,
      });
   }
   None
}

/// `icons: [{ svg | frames, frameMs, color, uri }]`, registered for drawing,
/// with each `uri` kept where `may_load` allows it. Empty where icons cannot
/// be drawn, which leaves the text.
fn parse_icons(obj: &Object<'_>, may_load: MayLoad<'_>) -> Vec<crate::gpui::Icon> {
   /// Frames an animated icon keeps, so one plugin cannot fill the icon store.
   const MAX_FRAMES: usize = 60;
   let Ok(Some(list)) = obj.get::<_, Option<Array<'_>>>("icons") else {
      return Vec::new();
   };
   list
      .iter::<Object<'_>>()
      .filter_map(Result::ok)
      .take(8)
      .filter_map(|icon| {
         let frames = match icon.get::<_, Option<Vec<String>>>("frames").ok().flatten() {
            Some(frames) => frames,
            None => vec![icon.get::<_, String>("svg").ok()?],
         };
         let frames = frames
            .iter()
            .take(MAX_FRAMES)
            .map(|svg| icons::register(svg))
            .collect::<Option<std::sync::Arc<[_]>>>()
            .filter(|frames| !frames.is_empty())?;
         let color = icon
            .get::<_, Option<f64>>("color")
            .ok()
            .flatten()
            .map(to_argb);
         #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 16..=10000 ms first"
         )]
         let frame_ms = icon
            .get::<_, Option<f64>>("frameMs")
            .ok()
            .flatten()
            .map_or(100, |ms| ms.clamp(16.0, 10_000.0) as u32);
         let uri = icon
            .get::<_, Option<String>>("uri")
            .ok()
            .flatten()
            .filter(|uri| may_load(uri))
            .map(std::sync::Arc::from);
         #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 0..=64 px first"
         )]
         let radius = icon
            .get::<_, Option<f64>>("radius")
            .ok()
            .flatten()
            .filter(|radius| radius.is_finite())
            .map_or(0, |radius| radius.clamp(0.0, 64.0) as u8);
         Some(crate::gpui::Icon {
            frames,
            frame_ms,
            color,
            uri,
            radius,
         })
      })
      .collect()
}

fn evaluate_accessories_in_ctx<'js>(
   ctx: &Ctx<'js>,
   message_id: u64,
   revision: u64,
) -> Vec<RenderedAccessory> {
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return Vec::new();
   };
   let snapshot: Vec<DesktopAccessory<'js>> = registry.accessories.borrow().clone();
   drop(registry);
   if snapshot.is_empty() {
      return Vec::new();
   }

   let id_str = message_id.to_string();
   let Ok(arg) = Object::new(ctx.clone()) else {
      return Vec::new();
   };
   let _ = arg.set("messageId", id_str.as_str());
   let _ = arg.set("channelId", Value::new_null(ctx.clone()));
   let _ = arg.set("currentUserId", Value::new_null(ctx.clone()));
   if let Ok(reply) = Function::new(ctx.clone(), String::new) {
      let _ = arg.set("reply", reply);
   }

   let mut out = Vec::new();
   for acc in snapshot {
      let _span = phoenix_runtime::perf::plugin(&acc.plugin, "addMessageAccessory", "");
      match acc.render.call::<_, Value<'_>>((arg.clone(),)).catch(ctx) {
         Ok(val) if val.is_promise() => {
            if let Some(promise) = val.as_object()
               && let Ok(then) = promise.get::<_, Function<'_>>("then")
            {
               let mid = message_id;
               let prio = acc.priority;
               if let Ok(on_resolve) =
                  Function::new(ctx.clone(), move |ctx: Ctx<'js>, resolved: Value<'js>| {
                     if accessories::is_current(mid, revision)
                        && let Some(item) = parse_rendered(&resolved, prio, NO_IMAGES, Some(mid))
                     {
                        accessories::add_resolved(mid, item, revision, || {
                           evaluate_sync_only(&ctx, mid)
                        });
                     }
                  })
               {
                  let _ = then.call::<_, Value<'_>>((This(promise.clone()), on_resolve));
               }
            }
         },
         Ok(val) => {
            if let Some(rendered) =
               parse_rendered(&val, acc.priority, NO_IMAGES, Some(message_id))
            {
               out.push(rendered);
            }
         },
         Err(err) => {
            log::error!("[{}] addMessageAccessory render: {err}", acc.plugin);
         },
      }
   }
   out
}

fn evaluate_sync_only<'js>(ctx: &Ctx<'js>, message_id: u64) -> Vec<RenderedAccessory> {
   let mut out = Vec::new();
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return out;
   };
   let snapshot: Vec<DesktopAccessory<'js>> = registry.accessories.borrow().clone();
   drop(registry);

   let id_str = message_id.to_string();
   let Ok(arg) = Object::new(ctx.clone()) else {
      return out;
   };
   let _ = arg.set("messageId", id_str.as_str());
   let _ = arg.set("channelId", Value::new_null(ctx.clone()));
   let _ = arg.set("currentUserId", Value::new_null(ctx.clone()));

   for acc in snapshot {
      let _span = phoenix_runtime::perf::plugin(&acc.plugin, "addMessageAccessory", "resolved");
      if let Ok(val) = acc.render.call::<_, Value<'_>>((arg.clone(),)).catch(ctx)
         && !val.is_promise()
         && let Some(rendered) = parse_rendered(&val, acc.priority, NO_IMAGES, Some(message_id))
         && !out.contains(&rendered)
      {
         out.push(rendered);
      }
   }
   out
}

/// Evaluates every registered desktop `addMessageAccessory` for `message_id`.
pub fn render_accessories(
   engine: &Engine,
   message_id: u64,
   revision: u64,
) -> Vec<RenderedAccessory> {
   engine.with(|ctx| evaluate_accessories_in_ctx(&ctx, message_id, revision))
}

/// The plugin API name registering `place`'s decorations.
const fn api_name(place: Place) -> &'static str {
   match place {
      Place::Members => "addMemberDecoration",
      Place::Headers => "addMessageHeaderDecoration",
      Place::Channels => "addChannelDecoration",
   }
}

/// Calls every decoration registered for `place` with `user_id`.
fn evaluate_decorations_in_ctx<'js>(
   ctx: &Ctx<'js>,
   place: Place,
   user_id: u64,
) -> Vec<RenderedAccessory> {
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return Vec::new();
   };
   let snapshot: Vec<DesktopMember<'js>> = registry.decorations(place).borrow().clone();
   drop(registry);
   let key = if place == Place::Channels { "channelId" } else { "userId" };

   let mut out = Vec::new();
   for decoration in &snapshot {
      let _span = phoenix_runtime::perf::plugin(&decoration.plugin, api_name(place), "");
      // Each render gets its own object, so one changing it can't reach the next.
      let Ok(arg) = Object::new(ctx.clone()) else {
         return out;
      };
      let _ = arg.set(key, user_id.to_string());
      match decoration
         .render
         .call::<_, Value<'_>>((arg,))
         .catch(ctx)
      {
         Ok(val) => {
            // Member and message header rows draw only the SVG.
            let web: MayLoad<'_> = &|uri| web_image(ctx, &decoration.plugin, uri);
            let may_load = if place == Place::Channels { web } else { NO_IMAGES };
            out.extend(parse_rendered(&val, decoration.priority, may_load, None).map(|rendered| {
               RenderedAccessory {
                  side: decoration.side,
                  ..rendered
               }
            }));
         },
         Err(err) => log::error!("[{}] {} render: {err}", decoration.plugin, api_name(place)),
      }
   }
   out
}

/// Evaluates every decoration registered for `place` with `user_id`.
pub fn render_decorations(engine: &Engine, place: Place, user_id: u64) -> Vec<RenderedAccessory> {
   engine.with(|ctx| evaluate_decorations_in_ctx(&ctx, place, user_id))
}

/// Calls every `addServerTooltip` render with `guild_id`: each returns one
/// piece or a list of them, which make one row, rows by priority.
fn evaluate_server_tooltips_in_ctx(ctx: &Ctx<'_>, guild_id: u64) -> Vec<Vec<crate::gpui::Piece>> {
   let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
      return Vec::new();
   };
   let snapshot = registry.server_tooltips.borrow().clone();
   drop(registry);

   let mut rows = Vec::new();
   for tooltip in &snapshot {
      let _span = phoenix_runtime::perf::plugin(&tooltip.plugin, "addServerTooltip", "");
      // Each render gets its own, so one changing it never misleads the next.
      let Ok(arg) = Object::new(ctx.clone()) else {
         break;
      };
      let _ = arg.set("guildId", guild_id.to_string());
      let val = match tooltip.render.call::<_, Value<'_>>((arg,)).catch(ctx) {
         Ok(val) => val,
         Err(err) => {
            log::error!("[{}] addServerTooltip render: {err}", tooltip.plugin);
            continue;
         },
      };
      let may_load = &|uri: &str| web_image(ctx, &tooltip.plugin, uri);
      let pieces = val.as_array().map_or_else(
         || {
            parse_rendered(&val, tooltip.priority, may_load, None)
               .map(|item| item.piece())
               .into_iter()
               .collect::<Vec<_>>()
         },
         |list| {
            list
               .iter::<Value<'_>>()
               .filter_map(Result::ok)
               .filter_map(|item| parse_rendered(&item, tooltip.priority, may_load, None))
               .map(|item| item.piece())
               .collect::<Vec<_>>()
         },
      );
      if !pieces.is_empty() {
         rows.push((tooltip.priority, pieces));
      }
   }
   rows.sort_by_key(|&(priority, _)| priority);
   rows.into_iter().map(|(_, pieces)| pieces).collect()
}

/// What every `addServerTooltip` adds to `guild_id`'s tooltip.
pub fn render_server_tooltip(engine: &Engine, guild_id: u64) -> Vec<Vec<crate::gpui::Piece>> {
   engine.with(|ctx| evaluate_server_tooltips_in_ctx(&ctx, guild_id))
}

/// `addServerTooltip`: rows at the bottom of a server's tooltip.
fn add_server_tooltip<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT_ID: AtomicU64 = AtomicU64::new(1);

   let render = options.get::<_, Function<'js>>("render")?;
   let priority = options.get::<_, Option<i32>>("priority")?.unwrap_or(0);
   let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
   let count = {
      let registry = ctx
         .userdata::<Desktop<'js>>()
         .ok_or_else(|| Exception::throw_internal(ctx, "no registry"))?;
      let mut list = registry.server_tooltips.borrow_mut();
      list.push(DesktopMember {
         id,
         plugin: plugin.to_owned(),
         priority,
         render,
         side: Side::Start,
      });
      list.len()
   };
   server_tooltip::set_active_count(count);
   server_tooltip::clear_cache();

   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
         let mut list = registry.server_tooltips.borrow_mut();
         list.retain(|entry| entry.id != id);
         server_tooltip::set_active_count(list.len());
         server_tooltip::clear_cache();
      }
   })?;
   remove.set(
      "update",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, guild_id: Opt<Option<String>>| {
         if let Some(guild) = guild_id.0.flatten().and_then(|s| s.parse::<u64>().ok()) {
            let generation = server_tooltip::generation();
            let rows = evaluate_server_tooltips_in_ctx(&ctx, guild);
            server_tooltip::set_rendered(guild, rows, generation);
         } else {
            server_tooltip::clear_cache();
         }
      })?,
   )?;
   remove.set(
      "isLatest",
      Function::new(ctx.clone(), |guild_id: String| {
         guild_id.parse::<u64>().is_ok_and(server_tooltip::is_latest)
      })?,
   )?;
   Ok(remove)
}

/// A `phoenix.ui.addProfileSection`: a titled row of chips under a profile's
/// role list ([`crate::profile_section`]).
#[derive(Clone)]
pub struct DesktopSection<'js> {
   pub id:       u64,
   pub plugin:   String,
   pub priority: i32,
   pub title:    String,
   pub render:   Function<'js>,
   /// The id the title's button presses with, and its label.
   pub action:   Option<(u64, String)>,
   /// Whether a press on the title folds the chips away.
   pub collapsible: bool,
   /// Told each fold (`true`) or unfold, so the plugin can remember it.
   pub on_toggle: Option<Function<'js>>,
}

/// Set on the press ids of profile section buttons, which share the composer
/// buttons' presses but never their counter.
const SECTION_PRESS: u64 = 1 << 59;

/// `{ userId, guildId? }` for the profile `key`.
fn profile_context<'js>(
   ctx: &Ctx<'js>,
   (user, guild): crate::profile_section::Key,
) -> rquickjs::Result<Object<'js>> {
   let arg = Object::new(ctx.clone())?;
   arg.set("userId", user.to_string())?;
   if guild != 0 {
      arg.set("guildId", guild.to_string())?;
   }
   Ok(arg)
}

/// What a section's render returned: one chip per item of an array, or one.
fn section_chips(ctx: &Ctx<'_>, section: &DesktopSection<'_>, value: &Value<'_>) -> Vec<crate::gpui::Piece> {
   let may_load = &|uri: &str| web_image(ctx, &section.plugin, uri);
   let parse = |item: &Value<'_>| {
      parse_rendered(item, section.priority, may_load, None).map(|item| item.piece())
   };
   value.as_array().map_or_else(
      || parse(value).into_iter().collect(),
      |list| {
         list
            .iter::<Value<'_>>()
            .filter_map(Result::ok)
            .filter_map(|item| parse(&item))
            .collect()
      },
   )
}

/// Keeps what `section` returned for `key`, nothing when it has no chips.
fn store_section(
   ctx: &Ctx<'_>,
   section: &DesktopSection<'_>,
   key: crate::profile_section::Key,
   value: &Value<'_>,
   generation: u64,
) {
   let chips = section_chips(ctx, section, value);
   let drawn = (!chips.is_empty()).then(|| {
      crate::profile_section::Section {
         id: section.id,
         priority: section.priority,
         title: section.title.clone(),
         chips,
         action: section.action.clone(),
         collapsible: section.collapsible,
      }
   });
   crate::profile_section::store(key, section.id, drawn, generation);
}

/// Asks every `addProfileSection` for profile `key`, keeping each answer as
/// it comes: at once, or when its promise settles.
pub fn render_profile_sections(engine: &Engine, key: crate::profile_section::Key) {
   engine.with(|ctx| render_profile_sections_in(&ctx, key));
}

fn render_profile_sections_in<'js>(ctx: &Ctx<'js>, key: crate::profile_section::Key) {
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return;
   };
   let snapshot = registry.profile_sections.borrow().clone();
   drop(registry);
   let generation = crate::profile_section::generation();
   for section in snapshot {
      // Each render gets its own, so one changing it never misleads the next.
      let rendered = profile_context(ctx, key)
         .and_then(|arg| section.render.call::<_, Value<'js>>((arg,)))
         .catch(ctx);
      let value = match rendered {
         Ok(value) => value,
         Err(err) => {
            log::error!("[{}] addProfileSection render: {err}", section.plugin);
            continue;
         },
      };
      let Some(promise) = value.as_promise() else {
         store_section(ctx, &section, key, &value, generation);
         continue;
      };
      let plugin = section.plugin.clone();
      let settled = Function::new(ctx.clone(), move |ctx: Ctx<'js>, value: Value<'js>| {
         store_section(&ctx, &section, key, &value, generation);
      })
      .and_then(|on_resolve| {
         let on_reject = Function::new(ctx.clone(), move |err: Value<'js>| {
            log::error!("[{plugin}] addProfileSection render: {err:?}");
         })?;
         promise
            .then()?
            .call::<_, Value<'js>>((This(promise.clone()), on_resolve, on_reject))
      });
      if let Err(err) = settled.catch(ctx) {
         log::error!("addProfileSection render: {err}");
      }
   }
}

/// Tells section `id`'s plugin it was folded (`true`) or unfolded.
pub fn profile_section_toggled(engine: &Engine, id: u64, folded: bool) {
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      let found = registry
         .profile_sections
         .borrow()
         .iter()
         .find(|section| section.id == id)
         .and_then(|section| Some((section.plugin.clone(), section.on_toggle.clone()?)));
      drop(registry);
      let Some((plugin, on_toggle)) = found else {
         return;
      };
      if let Err(err) = on_toggle.call::<_, Value<'_>>((folded,)).catch(&ctx) {
         log::error!("[{plugin}] addProfileSection onToggle: {err}");
      }
   });
}

/// `phoenix.ui.addProfileSection`: chips under the role list of a server
/// member's profile, with an optional button by the title.
fn add_profile_section<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT_ID: AtomicU64 = AtomicU64::new(1);

   let title = options.get::<_, String>("title")?;
   let render = options.get::<_, Function<'js>>("render")?;
   let priority = options.get::<_, Option<i32>>("priority")?.unwrap_or(0);
   let action = options.get::<_, Option<Object<'js>>>("action")?;
   let action = match action {
      Some(action) => {
         Some((
            action.get::<_, String>("label")?,
            action.get::<_, Function<'js>>("onPress")?,
         ))
      },
      None => None,
   };
   let collapsible = options.get::<_, Option<bool>>("collapsible")?.unwrap_or(false);
   let collapsed = options.get::<_, Option<bool>>("collapsed")?.unwrap_or(false);
   let on_toggle = options.get::<_, Option<Function<'js>>>("onToggle")?;
   // A promise job of an unloaded plugin can still get here.
   if granted(ctx, plugin).is_none() {
      return noop_handle(ctx);
   }
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return noop_handle(ctx);
   };
   let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
   if collapsible {
      crate::profile_section::set_folded(id, collapsed);
   }
   let press = SECTION_PRESS | id;
   let action = match action {
      Some((label, on_press)) => {
         // A press runs `onPress` with the profile open when it happens.
         let owner = plugin.to_owned();
         let pressed = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            let Some(key) = crate::profile_section::current() else {
               return;
            };
            let called = profile_context(&ctx, key)
               .and_then(|arg| on_press.call::<_, Value<'js>>((arg,)))
               .catch(&ctx);
            if let Err(err) = called {
               log::error!("[{owner}] addProfileSection onPress: {err}");
            }
         })?;
         registry
            .composer_buttons
            .borrow_mut()
            .push((press, plugin.to_owned(), pressed));
         Some((press, label))
      },
      None => None,
   };
   let count = {
      let mut list = registry.profile_sections.borrow_mut();
      list.push(DesktopSection {
         id,
         plugin: plugin.to_owned(),
         priority,
         title,
         render,
         action,
         collapsible,
         on_toggle,
      });
      list.len()
   };
   drop(registry);
   crate::profile_section::set_active_count(count);
   crate::profile_section::clear(None);

   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
         return;
      };
      registry
         .composer_buttons
         .borrow_mut()
         .retain(|(held, ..)| *held != press);
      let mut list = registry.profile_sections.borrow_mut();
      let before = list.len();
      list.retain(|section| section.id != id);
      if list.len() != before {
         crate::profile_section::forget(id);
         crate::profile_section::set_active_count(list.len());
         crate::profile_section::clear(None);
      }
   })?;
   remove.set(
      "update",
      Function::new(ctx.clone(), |user_id: Opt<Option<String>>| {
         let user = user_id.0.flatten().and_then(|user| user.parse::<u64>().ok());
         crate::profile_section::clear(user);
      })?,
   )?;
   Ok(remove)
}

/// Drops the profile sections `name` added, and redraws without them.
pub fn unload_profile_sections(registry: &Desktop<'_>, name: &str) {
   let mut list = registry.profile_sections.borrow_mut();
   let before = list.len();
   list.retain(|section| {
      let keep = section.plugin != name;
      if !keep {
         crate::profile_section::forget(section.id);
      }
      keep
   });
   if list.len() != before {
      crate::profile_section::set_active_count(list.len());
      crate::profile_section::clear(None);
   }
}

/// What one `addProfileBadgeDecoration` render returned: one item per entry of
/// an array, or one, each with its `tooltip`.
fn badge_items(
   ctx: &Ctx<'_>,
   decoration: &DesktopMember<'_>,
   value: &Value<'_>,
) -> Vec<crate::badge_row::Item> {
   let may_load = &|uri: &str| web_image(ctx, &decoration.plugin, uri);
   let parse = |item: &Value<'_>| {
      let piece = parse_rendered(item, decoration.priority, may_load, None)?.piece();
      let tooltip = item
         .as_object()
         .and_then(|item| item.get::<_, Option<String>>("tooltip").ok().flatten())
         .filter(|tooltip| !tooltip.is_empty())
         .map(|tooltip| tooltip.chars().take(120).collect());
      Some(crate::badge_row::Item { piece, tooltip })
   };
   value.as_array().map_or_else(
      || parse(value).into_iter().collect(),
      |list| {
         list
            .iter::<Value<'_>>()
            .filter_map(Result::ok)
            .filter_map(|item| parse(&item))
            .collect()
      },
   )
}

/// Asks every `addProfileBadgeDecoration` for `user`, keeping each answer.
pub fn render_badge_decorations(engine: &Engine, user: u64) {
   engine.with(|ctx| render_badge_decorations_in(&ctx, user));
}

fn render_badge_decorations_in(ctx: &Ctx<'_>, user: u64) {
   let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
      return;
   };
   let snapshot = registry.badge_decorations.borrow().clone();
   drop(registry);
   let generation = crate::badge_row::generation();
   for decoration in &snapshot {
      let _span = phoenix_runtime::perf::plugin(&decoration.plugin, "addProfileBadgeDecoration", "");
      let rendered = Object::new(ctx.clone())
         .and_then(|arg| {
            arg.set("userId", user.to_string())?;
            decoration.render.call::<_, Value<'_>>((arg,))
         })
         .catch(ctx);
      let items = match rendered {
         Ok(value) => badge_items(ctx, decoration, &value),
         Err(err) => {
            log::error!("[{}] addProfileBadgeDecoration render: {err}", decoration.plugin);
            Vec::new()
         },
      };
      crate::badge_row::store(
         user,
         decoration.id,
         decoration.priority,
         decoration.side == Side::Inline,
         items,
         generation,
      );
   }
}

/// `phoenix.ui.addProfileBadgeDecoration`: icons right of a profile's badges.
fn add_badge_decoration<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT_ID: AtomicU64 = AtomicU64::new(1);

   let render = options.get::<_, Function<'js>>("render")?;
   let priority = options.get::<_, Option<i32>>("priority")?.unwrap_or(0);
   // `fullProfile: "name"` is kept as `Side::Inline`: by the display name on
   // any profile whose name row is found, by the badges elsewhere.
   let side = match options.get::<_, Option<String>>("fullProfile")?.as_deref() {
      Some("name") => Side::Inline,
      _ => Side::Start,
   };
   if granted(ctx, plugin).is_none() {
      return noop_handle(ctx);
   }
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return noop_handle(ctx);
   };
   let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
   let count = {
      let mut list = registry.badge_decorations.borrow_mut();
      list.push(DesktopMember {
         id,
         plugin: plugin.to_owned(),
         priority,
         render,
         side,
      });
      list.len()
   };
   drop(registry);
   crate::badge_row::set_active_count(count);
   crate::badge_row::clear(None);

   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
         return;
      };
      let mut list = registry.badge_decorations.borrow_mut();
      let before = list.len();
      list.retain(|decoration| decoration.id != id);
      if list.len() != before {
         crate::badge_row::set_active_count(list.len());
         crate::badge_row::clear(None);
      }
   })?;
   remove.set(
      "update",
      Function::new(ctx.clone(), |user_id: Opt<Option<String>>| {
         let user = user_id.0.flatten().and_then(|user| user.parse::<u64>().ok());
         crate::badge_row::clear(user);
      })?,
   )?;
   Ok(remove)
}

/// Drops the profile badge decorations `name` added, and redraws without them.
pub fn unload_badge_decorations(registry: &Desktop<'_>, name: &str) {
   let mut list = registry.badge_decorations.borrow_mut();
   let before = list.len();
   list.retain(|decoration| decoration.plugin != name);
   if list.len() != before {
      crate::badge_row::set_active_count(list.len());
      crate::badge_row::clear(None);
   }
}

/// `addMemberDecoration` and `addMessageHeaderDecoration`, which differ only
/// in where they draw.
fn add_decoration<'js>(
   ctx: &Ctx<'js>,
   place: Place,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT_ID: AtomicU64 = AtomicU64::new(1);

   let render = options.get::<_, Function<'js>>("render")?;
   let priority = options.get::<_, Option<i32>>("priority")?.unwrap_or(0);
   let side = match options.get::<_, Option<String>>("side")?.as_deref() {
      None | Some("start") => Side::Start,
      Some("leading") if place == Place::Channels => Side::Leading,
      Some("end") if matches!(place, Place::Channels | Place::Headers) => Side::End,
      Some("inline") if place == Place::Members => Side::Inline,
      Some(other) => {
         let sides = match place {
            Place::Channels => "\"start\", \"leading\" or \"end\"",
            Place::Headers => "\"start\" or \"end\"",
            Place::Members => "\"start\" or \"inline\"",
         };
         return Err(Exception::throw_type(
            ctx,
            &format!("{}: side {other:?} is not {sides}", api_name(place)),
         ));
      },
   };
   let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
   let decorations = place.decorations();
   let count = {
      let registry = ctx
         .userdata::<Desktop<'js>>()
         .ok_or_else(|| Exception::throw_internal(ctx, "no registry"))?;
      let mut list = registry.decorations(place).borrow_mut();
      list.push(DesktopMember {
         id,
         plugin: plugin.to_owned(),
         priority,
         render,
         side,
      });
      list.len()
   };
   decorations.set_active_count(count);
   decorations.clear_cache();
   place.redraw();

   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
         let mut list = registry.decorations(place).borrow_mut();
         list.retain(|entry| entry.id != id);
         decorations.set_active_count(list.len());
         decorations.clear_cache();
         place.redraw();
      }
   })?;
   remove.set(
      "update",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, user_id: Opt<Option<String>>| {
         if let Some(uid) = user_id.0.flatten().and_then(|s| s.parse::<u64>().ok()) {
            let items = evaluate_decorations_in_ctx(&ctx, place, uid);
            decorations.set_rendered(uid, items);
         } else {
            decorations.clear_cache();
            place.redraw();
         }
      })?,
   )?;
   Ok(remove)
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "ARGB colors are 0..=0xFFFFFFFF, and `as` saturates the rest"
)]
const fn to_argb(color: f64) -> u32 {
   color as u32
}

fn add_message_accessory<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT_ID: AtomicU64 = AtomicU64::new(1);

   let render = options.get::<_, Function<'js>>("render")?;
   let priority = options.get::<_, Option<i32>>("priority")?.unwrap_or(0);
   let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);

   let count = {
      let registry = ctx
         .userdata::<Desktop<'js>>()
         .ok_or_else(|| Exception::throw_internal(ctx, "no registry"))?;
      let mut list = registry.accessories.borrow_mut();
      list.push(DesktopAccessory {
         id,
         plugin: plugin.to_owned(),
         priority,
         render,
      });
      list.len()
   };
   accessories::set_active_count(count);
   accessories::clear_cache();

   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
         let mut list = registry.accessories.borrow_mut();
         list.retain(|entry| entry.id != id);
         accessories::set_active_count(list.len());
         accessories::clear_cache();
         accessories::redraw();
      }
   })?;
   remove.set(
      "update",
      Function::new(ctx.clone(), |ctx: Ctx<'js>, message_id: Opt<Option<String>>| {
         if let Some(mid) = message_id.0.flatten().and_then(|s| s.parse::<u64>().ok()) {
            if let Some(revision) = accessories::begin_render(mid) {
               let items = evaluate_accessories_in_ctx(&ctx, mid, revision);
               accessories::set_rendered(mid, items, revision);
            }
         } else {
            accessories::clear_cache();
            accessories::redraw();
         }
      })?,
   )?;
   Ok(remove)
}

/// The author of `message_id` in Phoenix's message store.
pub fn cached_author(message_id: u64) -> Option<u64> {
   let json = cached_message_and_me(0, message_id).0?;
   let message = serde_json::from_str::<serde_json::Value>(&json).ok()?;
   message.get("author")?.get("id")?.as_str()?.parse().ok()
}

fn me_id_in(db: &std::path::Path) -> Option<String> {
   let raw = store::meta(db, "me").ok().flatten()?;
   serde_json::from_str::<serde_json::Value>(&raw)
      .ok()?
      .get("id")
      .and_then(serde_json::Value::as_str)
      .map(str::to_owned)
}

fn me_id() -> Option<String> {
   let state = phoenix_runtime::state()?;
   let db = store::database(&state.files_dir()).ok()?;
   me_id_in(&db)
}

fn cached_message_and_me(channel_id: u64, message_id: u64) -> (Option<String>, Option<String>) {
   let Some(state) = phoenix_runtime::state() else {
      return (None, None);
   };
   let Ok(db) = store::database(&state.files_dir()) else {
      return (None, None);
   };
   // Phoenix keys messages `<channel>:<message>`, each zero-padded to 20
   // digits.
   let rows = if channel_id != 0 {
      store::query(&db, "SELECT v FROM messages WHERE k = ?", &[format!(
         "{channel_id:020}:{message_id:020}"
      )])
   } else {
      store::query(&db, "SELECT v FROM messages WHERE k LIKE ? LIMIT 1", &[
         format!("%:{message_id:020}"),
      ])
   };
   let msg_json = rows
      .ok()
      .and_then(|rows| rows.first("v").and_then(Cell::text).map(str::to_owned));
   (msg_json, me_id_in(&db))
}

fn build_message_context<'js>(
   ctx: &Ctx<'js>,
   message_id: u64,
   channel_id: u64,
   include_message: bool,
) -> rquickjs::Result<Object<'js>> {
   let arg = Object::new(ctx.clone())?;
   let id_str = message_id.to_string();
   arg.set("messageId", id_str.as_str())?;
   if channel_id != 0 {
      let ch_str = channel_id.to_string();
      arg.set("channelId", ch_str.as_str())?;
   } else {
      arg.set("channelId", Value::new_null(ctx.clone()))?;
   }
   let (msg_json, me_id) = if include_message {
      let memory = context_menu::menu_message(message_id)
         .or_else(|| crate::rows::json(message_id).map(|json| json.to_string()));
      let (cached, me) = cached_message_and_me(channel_id, message_id);
      (memory.or(cached), me)
   } else {
      (None, None)
   };
   if let Some(json) = msg_json
      && let Ok(parsed) = ctx.json_parse(json)
   {
      arg.set("message", parsed)?;
   } else {
      arg.set("message", Value::new_null(ctx.clone()))?;
   }
   if let Some(me) = me_id {
      arg.set("currentUserId", me.as_str())?;
   } else {
      arg.set("currentUserId", Value::new_null(ctx.clone()))?;
   }
   if let Ok(reply) = Function::new(ctx.clone(), String::new) {
      arg.set("reply", reply)?;
   }
   Ok(arg)
}

fn check_visible<'js>(
   ctx: &Ctx<'js>,
   action_id: u64,
   api: &str,
   arg: impl FnOnce(&Ctx<'js>) -> rquickjs::Result<Object<'js>>,
) -> bool {
   let Some((plugin, visible)) = ctx.userdata::<Desktop<'_>>().and_then(|registry| {
      let list = registry.actions.borrow();
      let entry = list.iter().find(|entry| entry.id == action_id)?;
      Some((entry.plugin.clone(), entry.visible.clone()?))
   }) else {
      return true;
   };
   let Ok(arg) = arg(ctx) else {
      return true;
   };
   match visible.call::<_, Value<'_>>((arg,)).catch(ctx) {
      // Nothing can wait on a promise while Discord draws the menu.
      Ok(val) if val.is_promise() => true,
      Ok(val) => val.as_bool().unwrap_or(true),
      Err(err) => {
         log::error!("[{plugin}] {api} visible: {err}");
         false
      },
   }
}

fn invoke_action<'js>(
   ctx: &Ctx<'js>,
   action_id: u64,
   api: &str,
   arg: impl FnOnce(&Ctx<'js>) -> rquickjs::Result<Object<'js>>,
) {
   let Some((plugin, on_press)) = ctx.userdata::<Desktop<'_>>().and_then(|registry| {
      let list = registry.actions.borrow();
      let entry = list.iter().find(|entry| entry.id == action_id)?;
      Some((entry.plugin.clone(), entry.on_press.clone()))
   }) else {
      return;
   };
   let Ok(arg) = arg(ctx) else {
      return;
   };
   if let Err(err) = on_press.call::<_, Value<'_>>((arg,)).catch(ctx) {
      log::error!("[{plugin}] {api} onPress: {err}");
   }
}

/// Evaluates an `addMessageAction`'s synchronous `visible(ctx)` predicate.
pub fn check_action_visible(
   engine: &Engine,
   action_id: u64,
   message_id: u64,
   channel_id: u64,
) -> bool {
   engine.with(|ctx| {
      check_visible(&ctx, action_id, "addMessageAction", |ctx| {
         build_message_context(ctx, message_id, channel_id, true)
      })
   })
}

/// Invokes a registered `addMessageAction`'s `onPress(ctx)` callback.
pub fn invoke_message_action(engine: &Engine, action_id: u64, message_id: u64, channel_id: u64) {
   engine.with(|ctx| {
      invoke_action(&ctx, action_id, "addMessageAction", |ctx| {
         build_message_context(ctx, message_id, channel_id, true)
      });
   });
}

/// The `ctx` a menu row's callbacks get: the id of the thing the menu is on,
/// under `id` and under the name its own kind carries, like `userId`.
fn build_menu_context<'js>(
   ctx: &Ctx<'js>,
   target: MenuTarget,
   id: u64,
) -> rquickjs::Result<Object<'js>> {
   let arg = Object::new(ctx.clone())?;
   let (kind, named) = match target {
      MenuTarget::User => ("user", "userId"),
      MenuTarget::Channel => ("channel", "channelId"),
      MenuTarget::Guild => ("guild", "guildId"),
      // Message rows are called with `build_message_context` instead.
      MenuTarget::Message => ("message", "messageId"),
   };
   arg.set("target", kind)?;
   arg.set("id", id.to_string())?;
   arg.set(named, id.to_string())?;
   match me_id() {
      Some(me) => arg.set("currentUserId", me.as_str())?,
      None => arg.set("currentUserId", Value::new_null(ctx.clone()))?,
   }
   Ok(arg)
}

/// Evaluates an `addMenuAction`'s synchronous `visible(ctx)` predicate.
pub fn check_menu_visible(engine: &Engine, action_id: u64, target: MenuTarget, id: u64) -> bool {
   engine.with(|ctx| {
      check_visible(&ctx, action_id, "addMenuAction", |ctx| {
         build_menu_context(ctx, target, id)
      })
   })
}

/// Invokes a registered `addMenuAction`'s `onPress(ctx)` callback.
pub fn invoke_menu_action(engine: &Engine, action_id: u64, target: MenuTarget, id: u64) {
   engine.with(|ctx| {
      invoke_action(&ctx, action_id, "addMenuAction", |ctx| {
         build_menu_context(ctx, target, id)
      });
   });
}

/// One row of a `relabel` answer: a label on its own, or `{ label, icon,
/// danger }`.
fn menu_row(ctx: &Ctx<'_>, plugin: &str, row: &Value<'_>) -> Option<ChoiceSpec> {
   if let Some(label) = row.as_string() {
      return Some(ChoiceSpec {
         label:  label.to_string().ok()?,
         icon:   None,
         danger: false,
      });
   }
   let row = row.as_object()?;
   Some(ChoiceSpec {
      label:  row.get::<_, String>("label").ok()?,
      icon:   checked_icon(ctx, plugin, row.get::<_, Option<String>>("icon").ok()?)
         .ok()?
         .map(IconSpec::Mana),
      danger: row.get::<_, Option<bool>>("danger").ok()?.unwrap_or(false),
   })
}

/// Asks an `addMenuAction`'s `relabel(ctx)` what its submenu rows should say
/// for the thing this menu is on. Nothing leaves the registered rows standing.
pub fn menu_children(
   engine: &Engine,
   action_id: u64,
   target: MenuTarget,
   id: u64,
) -> Option<Vec<ChoiceSpec>> {
   engine.with(|ctx| {
      let (plugin, relabel) = ctx.userdata::<Desktop<'_>>().and_then(|registry| {
         let list = registry.actions.borrow();
         let entry = list.iter().find(|entry| entry.id == action_id)?;
         Some((entry.plugin.clone(), entry.relabel.clone()?))
      })?;
      let arg = build_menu_context(&ctx, target, id).ok()?;
      match relabel.call::<_, Vec<Value<'_>>>((arg,)).catch(&ctx) {
         Ok(rows) => rows
            .iter()
            .map(|row| menu_row(&ctx, &plugin, row))
            .collect::<Option<Vec<_>>>(),
         Err(err) => {
            log::error!("[{plugin}] addMenuAction relabel: {err}");
            None
         },
      }
   })
}

static NEXT_ACTION: AtomicU64 = AtomicU64::new(1);

fn register_actions<'js>(
   ctx: &Ctx<'js>,
   parent: DesktopAction<'js>,
   children: Vec<DesktopAction<'js>>,
) -> rquickjs::Result<()> {
   let registry = ctx
      .userdata::<Desktop<'js>>()
      .ok_or_else(|| Exception::throw_internal(ctx, "no registry"))?;
   let mut list = registry.actions.borrow_mut();
   list.push(parent);
   list.extend(children);
   context_menu::sync_actions(list.iter().map(DesktopAction::meta).collect());
   Ok(())
}

fn remove_action(ctx: &Ctx<'_>, id: u64) {
   if let Some(registry) = ctx.userdata::<Desktop<'_>>() {
      let mut list = registry.actions.borrow_mut();
      list.retain(|entry| entry.id != id && entry.parent != Some(id));
      context_menu::sync_actions(list.iter().map(DesktopAction::meta).collect());
   }
}

fn add_action<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
   kind: MenuTarget,
   api: &str,
) -> rquickjs::Result<Function<'js>> {
   let label = options.get::<_, String>("label")?;
   let icon = checked_icon(ctx, plugin, options.get::<_, Option<String>>("icon")?)?;
   let danger = options.get::<_, Option<bool>>("danger")?.unwrap_or(false);
   let priority = options.get::<_, Option<i32>>("priority")?.unwrap_or(0);
   let visible = options.get::<_, Option<Function<'js>>>("visible")?;
   let relabel = if kind == MenuTarget::Message {
      None
   } else {
      options.get::<_, Option<Function<'js>>>("relabel")?
   };
   let children = options.get::<_, Option<Vec<Object<'js>>>>("children")?;
   let on_press = match (
      options.get::<_, Option<Function<'js>>>("onPress")?,
      &children,
   ) {
      (Some(on_press), _) => on_press,
      (None, Some(_)) => Function::new(ctx.clone(), || {})?,
      (None, None) => {
         return Err(Exception::throw_type(
            ctx,
            &format!("{api} needs onPress or children"),
         ));
      },
   };
   let id = NEXT_ACTION.fetch_add(1, Ordering::Relaxed);
   // Read every child before registering anything, so a bad one leaves no
   // half-built submenu behind.
   let children = children
      .into_iter()
      .flatten()
      .enumerate()
      .map(|(order, child)| {
         Ok(DesktopAction {
            id: NEXT_ACTION.fetch_add(1, Ordering::Relaxed),
            plugin: plugin.to_owned(),
            label: child.get("label")?,
            icon: checked_icon(ctx, plugin, child.get("icon")?)?,
            danger: child.get::<_, Option<bool>>("danger")?.unwrap_or(false),
            priority: i32::try_from(order).unwrap_or(i32::MAX),
            visible: None,
            relabel: None,
            on_press: child.get("onPress")?,
            parent: Some(id),
            kind,
         })
      })
      .collect::<rquickjs::Result<Vec<_>>>()?;
   register_actions(
      ctx,
      DesktopAction {
         id,
         plugin: plugin.to_owned(),
         label,
         icon,
         danger,
         priority,
         visible,
         relabel,
         on_press,
         parent: None,
         kind,
      },
      children,
   )?;
   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| remove_action(&ctx, id))?;
   remove.set("update", Function::new(ctx.clone(), || {})?)?;
   Ok(remove)
}

fn add_message_action<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   add_action(ctx, plugin, options, MenuTarget::Message, "addMessageAction")
}

/// Which menu a row asked for, as `target` names it.
fn menu_target(ctx: &Ctx<'_>, name: &str) -> rquickjs::Result<MenuTarget> {
   match name {
      "user" => Ok(MenuTarget::User),
      "channel" => Ok(MenuTarget::Channel),
      "guild" => Ok(MenuTarget::Guild),
      _ => Err(Exception::throw_type(
         ctx,
         "addMenuAction target must be user, channel or guild",
      )),
   }
}

/// `addMessageAction`'s shape for the menus about one thing, which name it
/// in `target` and hand their callbacks that thing's id.
fn add_menu_action<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   let kind = menu_target(ctx, &options.get::<_, String>("target")?)?;
   add_action(ctx, plugin, options, kind, "addMenuAction")
}

static NEXT_PAGE: AtomicU64 = AtomicU64::new(1);
static NEXT_BTN: AtomicU64 = AtomicU64::new(1);

/// Runs a page button's callback, with the submitted text for an input.
fn invoke_page_button(button_id: u64, text: Option<String>) {
   let Some(engine) = phoenix_runtime::engine() else {
      return;
   };
   engine.with(|ctx| {
      let Some((plugin, on_press)) = ctx.userdata::<Desktop<'_>>().and_then(|registry| {
         let map = registry.page_buttons.borrow();
         let (_, plugin, func) = map.get(&button_id)?;
         Some((plugin.clone(), func.clone()))
      }) else {
         return;
      };
      if let Err(err) = on_press.call::<_, Value<'_>>((text,)).catch(&ctx) {
         log::error!("[{plugin}] openPage button onPress: {err}");
      }
   });
}

fn open_page<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Object<'js>> {
   let page_id = NEXT_PAGE.fetch_add(1, Ordering::Relaxed);
   let title = options
      .get::<_, Option<String>>("title")?
      .unwrap_or_else(|| "4Cord".to_owned());
   let sections_js = options.get::<_, Option<Array<'js>>>("sections")?;

   let mut sections = Vec::new();
   let mut new_buttons = Vec::new();
   if let Some(arr) = sections_js {
      for entry in arr.iter::<Object<'js>>() {
         let Ok(sec) = entry else {
            continue;
         };
         let kind = sec.get::<_, Option<String>>("type")?.unwrap_or_default();
         let sec_title = sec.get::<_, Option<String>>("title")?;
         match kind.as_str() {
            "buttons" => {
               let mut buttons = Vec::new();
               if let Some(btns) = sec.get::<_, Option<Array<'js>>>("buttons")? {
                  for item in btns.iter::<Object<'js>>() {
                     let Ok(btn) = item else {
                        continue;
                     };
                     let Ok(label) = btn.get::<_, String>("label") else {
                        continue;
                     };
                     let danger = btn.get::<_, Option<bool>>("danger")?.unwrap_or(false);
                     let on_press = btn.get::<_, Option<Function<'js>>>("onPress")?;
                     let btn_id = NEXT_BTN.fetch_add(1, Ordering::Relaxed);
                     if let Some(func) = on_press {
                        new_buttons.push((btn_id, func));
                     }
                     buttons.push(ModalButton {
                        label,
                        danger,
                        primary: false,
                        on_press: Arc::new(move || invoke_page_button(btn_id, None)),
                     });
                  }
               }
               sections.push(ModalSection::Buttons {
                  title: sec_title,
                  buttons,
               });
            },
            "code" => {
               let text = sec.get::<_, Option<String>>("text")?.unwrap_or_default();
               let monospace = sec.get::<_, Option<bool>>("monospace")?.unwrap_or(true);
               let highlight = sec.get::<_, Option<bool>>("highlight")?.unwrap_or(false);
               sections.push(ModalSection::Code {
                  title: sec_title,
                  text,
                  monospace,
                  highlight,
               });
            },
            "text" => {
               let text = sec.get::<_, Option<String>>("text")?.unwrap_or_default();
               sections.push(ModalSection::Text {
                  title: sec_title,
                  text,
               });
            },
            _ => {},
         }
      }
   }

   if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
      let mut map = registry.page_buttons.borrow_mut();
      for (btn_id, func) in new_buttons {
         map.insert(btn_id, (page_id, plugin.to_owned(), func));
      }
   }

   let modal_id = modal::open_page(PageModalSpec { title, sections });
   let obj = Object::new(ctx.clone())?;
   obj.set(
      "close",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
         modal::close_page(modal_id);
         if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
            registry
               .page_buttons
               .borrow_mut()
               .retain(|_, (pid, ..)| *pid != page_id);
         }
      })?,
   )?;
   Ok(obj)
}

/// A `phoenix.ui.addProfileTab`: a tab in the full profile's tab list that
/// shows the tab for that profile's user in a page over it. Where `Div::id`
/// isn't hooked, a message action does the same for the message's author.
struct ProfileTab<'js> {
   plugin: String,
   title:  RefCell<String>,
   render: Function<'js>,
   shown:  RefCell<Option<ShownTab>>,
}

/// The page a [`ProfileTab`] is on, the key its page buttons are under, and
/// whose profile it shows.
#[derive(Clone)]
struct ShownTab {
   page:  u64,
   owner: u64,
   user:  String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabShow {
   Open,
   /// Redraws the page on screen, and leaves a closed one closed.
   Refresh,
}

fn add_profile_tab<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   let tab = Rc::new(ProfileTab {
      plugin: plugin.to_owned(),
      title:  RefCell::new(options.get("title")?),
      render: options.get("render")?,
      shown:  RefCell::new(None),
   });
   let priority = options.get::<_, Option<i32>>("priority")?.unwrap_or(0);

   if composer::buttons::profile_hooked() {
      return profile_tab_button(ctx, plugin, tab);
   }
   let id = NEXT_ACTION.fetch_add(1, Ordering::Relaxed);

   let opener = Rc::clone(&tab);
   let on_press = Function::new(ctx.clone(), move |ctx: Ctx<'js>, arg: Object<'js>| {
      let author = arg
         .get::<_, Option<Object<'js>>>("message")
         .ok()
         .flatten()
         .and_then(|message| message.get::<_, Object<'js>>("author").ok())
         .and_then(|author| author.get::<_, String>("id").ok());
      match author {
         Some(user) => show_tab(&ctx, &opener, user, TabShow::Open),
         None => phoenix_ui_desktop::toast(phoenix_runtime::i18n::t("Bu mesajın gösterilecek bir yazarı yok")),
      }
   })?;
   register_actions(
      ctx,
      DesktopAction {
         id,
         plugin: plugin.to_owned(),
         label: tab.title.borrow().clone(),
         icon: None,
         danger: false,
         priority,
         visible: None,
         relabel: None,
         on_press,
         parent: None,
         kind: MenuTarget::Message,
      },
      Vec::new(),
   )?;

   let closer = Rc::clone(&tab);
   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      remove_action(&ctx, id);
      if let Some(shown) = closer.shown.borrow_mut().take() {
         modal::close_page(shown.page);
         drop_page_buttons(&ctx, shown.owner);
      }
   })?;
   remove.set(
      "update",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, arg: Opt<Value<'js>>| {
         update_tab(&ctx, &tab, arg.0, |_| {});
      })?,
   )?;
   Ok(remove)
}

/// A profile tab's `update(userId?)`, which redraws its open page, or
/// `update({ title })`, which renames it and runs `renamed`.
fn update_tab<'js>(
   ctx: &Ctx<'js>,
   tab: &Rc<ProfileTab<'js>>,
   arg: Option<Value<'js>>,
   renamed: impl FnOnce(&str),
) {
   let patch = arg.as_ref().and_then(Value::as_object).filter(|_| {
      arg.as_ref().is_some_and(|arg| !arg.is_string())
   });
   if let Some(patch) = patch {
      if let Ok(Some(title)) = patch.get::<_, Option<String>>("title") {
         *tab.title.borrow_mut() = title.clone();
         renamed(&title);
      }
      if let Some(shown) = tab.shown.borrow().clone() {
         show_tab(ctx, tab, shown.user, TabShow::Refresh);
      }
      return;
   }
   let user = arg.and_then(|arg| arg.as_string().and_then(|user| user.to_string().ok()));
   let Some(shown) = tab.shown.borrow().clone() else {
      return;
   };
   if user.is_none_or(|user| user == shown.user) {
      show_tab(ctx, tab, shown.user, TabShow::Refresh);
   }
}

/// [`add_profile_tab`] as a tab in the profile's own tab list, for the user
/// whose profile Discord fetched last.
fn profile_tab_button<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   tab: Rc<ProfileTab<'js>>,
) -> rquickjs::Result<Function<'js>> {
   let opener = Rc::clone(&tab);
   let on_press = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      match phoenix_runtime::badges::last_profile_user() {
         Some(user) => show_tab(&ctx, &opener, user.to_string(), TabShow::Open),
         None => phoenix_ui_desktop::toast(phoenix_runtime::i18n::t("Bu profilin kullanıcısı bulunamadı")),
      }
   })?;
   let options = Object::new(ctx.clone())?;
   options.set("label", tab.title.borrow().clone())?;
   options.set("onPress", on_press)?;
   let button = add_composer_button(ctx, plugin, &options, composer::buttons::Place::Profile)?;

   let closer = Rc::clone(&tab);
   let unregister = button.clone();
   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Err(err) = unregister.call::<_, ()>(()).catch(&ctx) {
         log::error!("[{}] addProfileTab remove: {err}", closer.plugin);
      }
      if let Some(shown) = closer.shown.borrow_mut().take() {
         modal::close_page(shown.page);
         drop_page_buttons(&ctx, shown.owner);
      }
   })?;
   remove.set(
      "update",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, arg: Opt<Value<'js>>| {
         update_tab(&ctx, &tab, arg.0, |title| {
            let relabel = button
               .get::<_, Function<'js>>("update")
               .and_then(|update| {
                  let patch = Object::new(ctx.clone())?;
                  patch.set("label", title)?;
                  update.call::<_, ()>((This(button.clone()), patch))
               })
               .catch(&ctx);
            if let Err(err) = relabel {
               log::error!("[{}] addProfileTab update: {err}", tab.plugin);
            }
         });
      })?,
   )?;
   Ok(remove)
}

fn show_tab<'js>(ctx: &Ctx<'js>, tab: &Rc<ProfileTab<'js>>, user: String, how: TabShow) {
   let rendered = Object::new(ctx.clone())
      .and_then(|arg| {
         arg.set("userId", user.as_str())?;
         tab.render.call::<_, Value<'js>>((arg,))
      })
      .catch(ctx);
   let blocks = match rendered {
      Ok(blocks) => blocks,
      Err(err) => {
         log::error!("[{}] addProfileTab render: {err}", tab.plugin);
         return;
      },
   };
   let Some(promise) = blocks.as_promise() else {
      present_tab(ctx, tab, user, how, &blocks);
      return;
   };
   let owner = Rc::clone(tab);
   let plugin = tab.plugin.clone();
   let settled = Function::new(ctx.clone(), move |ctx: Ctx<'js>, blocks: Value<'js>| {
      present_tab(&ctx, &owner, user.clone(), how, &blocks);
   })
   .and_then(|on_resolve| {
      let on_reject = Function::new(ctx.clone(), move |err: Value<'js>| {
         log::error!("[{plugin}] addProfileTab render: {err:?}");
      })?;
      promise
         .then()?
         .call::<_, Value<'js>>((This(promise.clone()), on_resolve, on_reject))
   });
   if let Err(err) = settled.catch(ctx) {
      log::error!("[{}] addProfileTab render: {err}", tab.plugin);
   }
}

fn present_tab<'js>(
   ctx: &Ctx<'js>,
   tab: &Rc<ProfileTab<'js>>,
   user: String,
   how: TabShow,
   blocks: &Value<'js>,
) {
   let owner = NEXT_PAGE.fetch_add(1, Ordering::Relaxed);
   let mut buttons = Vec::new();
   let sections = match profile_sections(ctx, tab, &user, blocks, &mut buttons) {
      Ok(sections) => sections,
      Err(err) => {
         log::error!("[{}] addProfileTab blocks: {}", tab.plugin, err);
         return;
      },
   };
   let spec = PageModalSpec {
      title: tab.title.borrow().clone(),
      sections,
   };

   let previous = tab.shown.borrow().clone();
   let page = match (how, &previous) {
      (TabShow::Refresh, Some(shown)) if shown.user == user => {
         if !modal::replace_page(shown.page, spec) {
            drop_page_buttons(ctx, shown.owner);
            *tab.shown.borrow_mut() = None;
            return;
         }
         shown.page
      },
      (TabShow::Refresh, _) => return,
      (TabShow::Open, _) => modal::open_page(spec),
   };
   if let Some(shown) = previous {
      drop_page_buttons(ctx, shown.owner);
   }
   if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
      let mut map = registry.page_buttons.borrow_mut();
      for (btn_id, func) in buttons {
         map.insert(btn_id, (owner, tab.plugin.clone(), func));
      }
   }
   *tab.shown.borrow_mut() = Some(ShownTab { page, owner, user });
}

/// A page button that runs `func`.
fn page_button<'js>(
   label: String,
   danger: bool,
   func: Function<'js>,
   buttons: &mut Vec<(u64, Function<'js>)>,
) -> ModalButton {
   let btn_id = NEXT_BTN.fetch_add(1, Ordering::Relaxed);
   buttons.push((btn_id, func));
   ModalButton {
      label,
      danger,
      primary: false,
      on_press: Arc::new(move || invoke_page_button(btn_id, None)),
   }
}

/// A `ProfileAction` list as page buttons. Actions without `onPress` are
/// labels, returned joined.
fn profile_actions<'js>(
   list: Option<&Array<'js>>,
   out: &mut Vec<ModalButton>,
   buttons: &mut Vec<(u64, Function<'js>)>,
) -> rquickjs::Result<Vec<String>> {
   let mut labels = Vec::new();
   for action in list.into_iter().flat_map(Array::iter::<Object<'js>>) {
      let action = action?;
      let label = action.get::<_, String>("label")?;
      match action.get::<_, Option<Function<'js>>>("onPress")? {
         Some(func) => {
            let danger = action.get::<_, Option<bool>>("danger")?.unwrap_or(false);
            out.push(page_button(label, danger, func, buttons));
         },
         None => labels.push(label),
      }
   }
   Ok(labels)
}

/// Lays out a profile tab's blocks as page sections. An entry is a text
/// section and a row of its actions, and an input is a button that asks for
/// the text, then opens the tab again.
#[expect(clippy::too_many_lines, reason = "one arm per block type")]
fn profile_sections<'js>(
   ctx: &Ctx<'js>,
   tab: &Rc<ProfileTab<'js>>,
   user: &str,
   blocks: &Value<'js>,
   buttons: &mut Vec<(u64, Function<'js>)>,
) -> rquickjs::Result<Vec<ModalSection>> {
   let Some(blocks) = blocks.as_array() else {
      return Err(Exception::throw_type(
         ctx,
         "render must return an array of blocks",
      ));
   };
   let mut sections = Vec::new();
   for block in blocks.iter::<Object<'js>>() {
      let block = block?;
      let kind = block.get::<_, String>("type")?;
      match kind.as_str() {
         "text" => {
            sections.push(ModalSection::Text {
               title: block.get("title")?,
               text:  block.get("text")?,
            });
         },
         "entry" => {
            let mut row = Vec::new();
            let side = profile_actions(
               block.get::<_, Option<Array<'js>>>("side")?.as_ref(),
               &mut row,
               buttons,
            )?;
            let actions = profile_actions(
               block.get::<_, Option<Array<'js>>>("actions")?.as_ref(),
               &mut row,
               buttons,
            )?;
            if let Some(func) = block.get::<_, Option<Function<'js>>>("onLongPress")? {
               row.push(page_button("More".to_owned(), false, func, buttons));
            }
            let mut title = block.get::<_, String>("title")?;
            for part in block
               .get::<_, Option<String>>("subtitle")?
               .into_iter()
               .chain(side)
               .chain(actions)
            {
               title.push_str(" · ");
               title.push_str(&part);
            }
            let mut text = block.get::<_, String>("text")?;
            for image in block
               .get::<_, Option<Vec<String>>>("images")?
               .into_iter()
               .flatten()
            {
               if !text.is_empty() {
                  text.push('\n');
               }
               text.push_str(&image);
            }
            sections.push(ModalSection::Text {
               title: Some(title),
               text,
            });
            if !row.is_empty() {
               sections.push(ModalSection::Buttons {
                  title:   None,
                  buttons: row,
               });
            }
         },
         "input" => {
            let on_submit = block.get::<_, Function<'js>>("onSubmit")?;
            let label = block
               .get::<_, Option<String>>("placeholder")?
               .unwrap_or_else(|| "Write".to_owned());
            let reopen = Rc::clone(tab);
            let user = user.to_owned();
            let submit = Function::new(ctx.clone(), move |ctx: Ctx<'js>, text: String| {
               if let Err(err) = on_submit.call::<_, Value<'js>>((text,)).catch(&ctx) {
                  log::error!("[{}] addProfileTab onSubmit: {err}", reopen.plugin);
               }
               show_tab(&ctx, &reopen, user.clone(), TabShow::Open);
            })?;
            let btn_id = NEXT_BTN.fetch_add(1, Ordering::Relaxed);
            buttons.push((btn_id, submit));
            let title = label.clone();
            sections.push(ModalSection::Buttons {
               title:   None,
               buttons: vec![ModalButton {
                  label,
                  danger: false,
                  primary: false,
                  on_press: Arc::new(move || {
                     modal::open_prompt(Prompt {
                        title:     title.clone(),
                        on_submit: Arc::new(move |text| invoke_page_button(btn_id, Some(text))),
                     });
                  }),
               }],
            });
         },
         "button" => {
            let label = block.get::<_, String>("label")?;
            let danger = block.get::<_, Option<bool>>("danger")?.unwrap_or(false);
            let func = block.get::<_, Function<'js>>("onPress")?;
            sections.push(ModalSection::Buttons {
               title:   None,
               buttons: vec![page_button(label, danger, func, buttons)],
            });
         },
         "buttons" => {
            let mut row = Vec::new();
            profile_actions(
               block.get::<_, Option<Array<'js>>>("buttons")?.as_ref(),
               &mut row,
               buttons,
            )?;
            sections.push(ModalSection::Buttons {
               title:   None,
               buttons: row,
            });
         },
         _ => {},
      }
   }
   Ok(sections)
}

/// `phoenix.ui.hide`. `dm.call` hides the voice and video buttons together,
/// since one function builds both.
fn hide<'js>(ctx: &Ctx<'js>, plugin: &str, id: &str) -> rquickjs::Result<Function<'js>> {
   // A promise job of an unloaded plugin can still get here.
   if granted(ctx, plugin).is_none() {
      return noop_handle(ctx);
   }
   match id {
      "composer.gift" => hold_handle(ctx, plugin, Hold::HiddenGift),
      "dm.call" => hold_handle(ctx, plugin, Hold::HiddenCalls),
      _ => {
         let Some(row) = crate::composer::Row::named(id) else {
            return noop_handle(ctx);
         };
         hold_handle(ctx, plugin, Hold::HiddenRow(row))
      },
   }
}

/// A remover for `hold`, or one that does nothing where this build lacks it.
fn hold_handle<'js>(ctx: &Ctx<'js>, plugin: &str, hold: Hold) -> rquickjs::Result<Function<'js>> {
   let Some(id) = holds::take(plugin, hold) else {
      return noop_handle(ctx);
   };
   Function::new(ctx.clone(), move || holds::release(id))
}

/// `phoenix.ui.collapseChannels`: the channel sidebar stays collapsed while
/// any plugin holds it.
fn collapse_channels<'js>(ctx: &Ctx<'js>, plugin: &str) -> rquickjs::Result<Function<'js>> {
   hold_handle(ctx, plugin, Hold::CollapsedChannels)
}

/// `phoenix.ui.stayAfterForward`: forwarding to one destination stays in the
/// current channel while any plugin holds it.
fn stay_after_forward<'js>(ctx: &Ctx<'js>, plugin: &str) -> rquickjs::Result<Function<'js>> {
   hold_handle(ctx, plugin, Hold::StayAfterForward)
}

fn spotify_object<'js>(ctx: &Ctx<'js>, plugin: &str) -> rquickjs::Result<Object<'js>> {
   let object = Object::new(ctx.clone())?;
   for (name, tweak) in [
      ("keepPlayingInVoice", Tweak::NoAutoPause),
      ("keepActivityWhenIdle", Tweak::IdleActivity),
   ] {
      if spotify::ready(tweak) {
         let owner = plugin.to_owned();
         object.set(
            name,
            Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
               hold_handle(&ctx, &owner, Hold::Spotify(tweak))
            })?,
         )?;
      }
   }
   Ok(object)
}

/// `phoenix.ui.addHeaderButton`: a button after the member list toggle in the
/// channel header toolbar. `update` changes its icon or label.
fn add_header_button<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT_BUTTON: AtomicU64 = AtomicU64::new(1);

   let icon = options.get::<_, Option<String>>("icon")?;
   let label = options
      .get::<_, Option<String>>("label")?
      .unwrap_or_default();
   let priority = options.get::<_, Option<i32>>("priority")?.unwrap_or(0);
   let on_press = options.get::<_, Function<'js>>("onPress")?;
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return noop_handle(ctx);
   };
   let Some(icon) = context_menu::map_icon(icon.as_deref()).filter(|_| toolbar::ready()) else {
      return noop_handle(ctx);
   };
   let id = NEXT_BUTTON.fetch_add(1, Ordering::Relaxed);
   registry
      .header_buttons
      .borrow_mut()
      .push((id, plugin.to_owned(), on_press));
   drop(registry);
   toolbar::set(id, icon, label, priority);

   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
         return;
      };
      registry
         .header_buttons
         .borrow_mut()
         .retain(|(held, ..)| *held != id);
      toolbar::remove(id);
   })?;
   remove.set(
      "update",
      Function::new(
         ctx.clone(),
         move |patch: Object<'js>| -> rquickjs::Result<()> {
            let Some(mut button) = toolbar::get(id) else {
               return Ok(());
            };
            if let Some(icon) = patch.get::<_, Option<String>>("icon")? {
               button.icon = context_menu::map_icon(Some(&icon)).unwrap_or(button.icon);
            }
            if let Some(label) = patch.get::<_, Option<String>>("label")? {
               button.label = label;
            }
            toolbar::set(id, button.icon, button.label, button.priority);
            Ok(())
         },
      )?,
   )?;
   Ok(remove)
}

/// Runs the `onPress` of header button `id`.
pub fn press_header_button(engine: &Engine, id: u64) {
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      let found = registry
         .header_buttons
         .borrow()
         .iter()
         .find(|(held, ..)| *held == id)
         .map(|(_, plugin, press)| (plugin.clone(), press.clone()));
      drop(registry);
      let Some((plugin, press)) = found else {
         return;
      };
      let Ok(arg) = build_message_context(&ctx, 0, 0, false) else {
         return;
      };
      if let Err(err) = press.call::<_, Value<'_>>((arg,)).catch(&ctx) {
         log::error!("[{plugin}] addHeaderButton onPress: {err}");
      }
   });
}

/// `phoenix.ui.addComposerButton`: a button ahead of the chat bar's own, or
/// `phoenix.ui.addAccountButton`, ahead of Mute in the account row, by
/// `place`. `update` changes its label, tint or icon until it is removed.
/// Where the account row isn't hooked, and for a plugin no longer loaded, it
/// returns a handle that does nothing.
fn add_composer_button<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
   place: composer::buttons::Place,
) -> rquickjs::Result<Function<'js>> {
   use composer::buttons::{
      self,
      Button,
   };

   enum Tint {
      Keep,
      Clear,
      Set(u32),
   }

   static NEXT_BUTTON: AtomicU64 = AtomicU64::new(1);

   let label = options.get::<_, String>("label")?;
   let tint = options.get::<_, Option<u32>>("tint")?;
   let icon = composer_icon(options.get::<_, Option<String>>("icon")?);
   let on_press = options.get::<_, Function<'js>>("onPress")?;
   let on_context = options.get::<_, Option<Function<'js>>>("onContextMenu")?;
   if place == buttons::Place::Account && !buttons::account_hooked() {
      log::warn!("[{plugin}] addAccountButton: the account row isn't hooked on this build");
      return noop_handle(ctx);
   }
   if place == buttons::Place::Preview && !buttons::ids_hooked() {
      log::warn!("[{plugin}] addFilePreviewButton: Div::id isn't hooked on this build");
      return noop_handle(ctx);
   }
   if place == buttons::Place::Inbox && !buttons::ids_hooked() {
      log::warn!("[{plugin}] addInboxButton: Div::id isn't hooked on this build");
      return noop_handle(ctx);
   }
   // A promise job of an unloaded plugin can still get here.
   if granted(ctx, plugin).is_none() {
      return noop_handle(ctx);
   }
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return noop_handle(ctx);
   };
   let id = NEXT_BUTTON.fetch_add(1, Ordering::Relaxed);
   registry
      .composer_buttons
      .borrow_mut()
      .push((id, plugin.to_owned(), on_press));
   if let Some(on_context) = on_context {
      registry
         .composer_context
         .borrow_mut()
         .push((id, plugin.to_owned(), on_context));
   }
   drop(registry);
   let state = Rc::new(RefCell::new((label.clone(), tint, icon)));
   buttons::set(place, Button {
      id,
      label,
      tint,
      background: None,
      icon,
   });

   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
         return;
      };
      registry
         .composer_buttons
         .borrow_mut()
         .retain(|(held, ..)| *held != id);
      registry
         .composer_context
         .borrow_mut()
         .retain(|(held, ..)| *held != id);
      buttons::remove(&[id]);
   })?;
   remove.set(
      "update",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, patch: Object<'js>| -> rquickjs::Result<()> {
            // Reading the patch runs its getters, which can update or remove
            // this button, so it is read in full before anything is borrowed.
            let label = patch.get::<_, Option<String>>("label")?;
            // `tint: null` resets the tint, and no `tint` keeps it.
            let tint = if patch.contains_key("tint")? {
               patch
                  .get::<_, Option<u32>>("tint")?
                  .map_or(Tint::Clear, Tint::Set)
            } else {
               Tint::Keep
            };
            let icon = patch.get::<_, Option<String>>("icon")?;
            // A removed button stays removed, so an update can't draw it back
            // without its press.
            let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
               return Ok(());
            };
            let live = registry
               .composer_buttons
               .borrow()
               .iter()
               .any(|(held, ..)| *held == id);
            drop(registry);
            if !live {
               return Ok(());
            }
            buttons::set(place, {
               let mut state = state.borrow_mut();
               if let Some(label) = label {
                  state.0 = label;
               }
               match tint {
                  Tint::Keep => {},
                  Tint::Clear => state.1 = None,
                  Tint::Set(tint) => state.1 = Some(tint),
               }
               if let Some(icon) = icon {
                  state.2 = composer_icon(Some(icon));
               }
               Button {
                  id,
                  label: state.0.clone(),
                  tint: state.1,
                  background: None,
                  icon: state.2,
               }
            });
            Ok(())
         },
      )?,
   )?;
   if place == buttons::Place::Preview {
      // `setFor(messageId, index, { label?, icon? })` shows another label or
      // icon on one attachment's button only; no patch, or an empty one,
      // gives it the button's own back.
      remove.set(
         "setFor",
         Function::new(
            ctx.clone(),
            move |message: String, index: u32, patch: Opt<Object<'js>>| -> rquickjs::Result<()> {
               let Ok(message) = message.parse::<u64>() else {
                  return Ok(());
               };
               let (label, icon) = match patch.0 {
                  Some(patch) => (
                     patch.get::<_, Option<String>>("label")?,
                     composer_icon(patch.get::<_, Option<String>>("icon")?),
                  ),
                  None => (None, None),
               };
               buttons::set_preview_override(id, message, index, label, icon);
               Ok(())
            },
         )?,
      )?;
   }
   Ok(remove)
}

/// Runs the `onPress` of file preview button `id`, pressed under `message`'s
/// attachment `index`.
pub fn press_preview_button(engine: &Engine, id: u64, message: u64, index: u32) {
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      let found = registry
         .composer_buttons
         .borrow()
         .iter()
         .find(|(held, ..)| *held == id)
         .map(|(_, plugin, press)| (plugin.clone(), press.clone()));
      drop(registry);
      let Some((plugin, press)) = found else {
         return;
      };
      let arg = Object::new(ctx.clone()).and_then(|arg| {
         arg.set("messageId", message.to_string())?;
         arg.set("attachmentIndex", index)?;
         Ok(arg)
      });
      let Ok(arg) = arg else {
         return;
      };
      if let Err(err) = press.call::<_, Value<'_>>((arg,)).catch(&ctx) {
         log::error!("[{plugin}] addFilePreviewButton onPress: {err}");
      }
   });
}

/// A composer button's icon when it is SVG source, which Desktop draws. A
/// `res://` Mana icon has no SVG to draw, so the button shows its label.
fn composer_icon(icon: Option<String>) -> Option<&'static str> {
   icon
      .filter(|icon| icon.contains("<svg"))
      .and_then(|svg| crate::icons::register(&svg))
}

/// A press of a `phoenix.ui.addUserPanel` button, kept until its panel is
/// drawn anew, hidden or removed.
pub struct UserPanelPress<'js> {
   pub button:     u64,
   pub panel:      u64,
   pub plugin:     String,
   pub on_press:   Option<Function<'js>>,
   pub on_context: Option<Function<'js>>,
   /// A seek bar's `onSeek`, called with the fraction dragged to.
   pub on_seek:    Option<Function<'js>>,
}

/// What a pressable part of a panel runs.
#[derive(Default)]
#[expect(clippy::struct_field_names, reason = "named after the plugin's callbacks")]
struct Handlers<'js> {
   on_press:   Option<Function<'js>>,
   on_context: Option<Function<'js>>,
   on_seek:    Option<Function<'js>>,
}

impl<'js> Handlers<'js> {
   /// The `press` and `context` functions of `object`.
   fn read(object: &Object<'js>, press: &str, context: &str) -> rquickjs::Result<Self> {
      Ok(Self {
         on_press:   object.get::<_, Option<Function<'js>>>(press)?,
         on_context: object.get::<_, Option<Function<'js>>>(context)?,
         on_seek:    None,
      })
   }

   const fn any(&self) -> bool {
      self.on_press.is_some() || self.on_context.is_some() || self.on_seek.is_some()
   }
}

/// A run of panel text and what pressing it does.
struct PieceSpec<'js> {
   text:     String,
   handlers: Handlers<'js>,
}

/// A panel's text and its buttons' labels, icons and presses, as a plugin
/// passed them.
struct PanelSpec<'js> {
   image:           Option<String>,
   image_handlers:  Handlers<'js>,
   image_expanded:  bool,
   background:      Option<String>,
   hover_controls:  bool,
   title:           String,
   title_pieces:    Vec<PieceSpec<'js>>,
   subtitle:        String,
   subtitle_pieces: Vec<PieceSpec<'js>>,
   lines:           Vec<Vec<PieceSpec<'js>>>,
   progress:        Option<(crate::user_panel::Progress, Option<Function<'js>>)>,
   /// The inline volume slider: its level (0 to 1) and `onChange`.
   volume:          Option<(f32, Function<'js>)>,
   style:           crate::user_panel::Style,
   buttons:         Vec<ButtonSpec<'js>>,
}

/// The `style` object of a panel; keys it does not know, or of the wrong type, are ignored.
fn read_style(panel: &Object<'_>) -> crate::user_panel::Style {
   #[expect(clippy::cast_possible_truncation, reason = "px and weights are small")]
   let number = |style: &Object<'_>, key: &str| {
      style
         .get::<_, Option<f64>>(key)
         .ok()
         .flatten()
         .filter(|value| value.is_finite())
         .map(|value| value as f32)
   };
   let text = |style: &Object<'_>, key: &str| style.get::<_, Option<String>>(key).ok().flatten();
   let Some(style) = panel.get::<_, Option<Object<'_>>>("style").ok().flatten() else {
      return crate::user_panel::Style::default();
   };
   let weight = number(&style, "titleWeight").or_else(|| {
      match text(&style, "titleWeight")?.as_str() {
         "normal" => Some(400.0),
         "medium" => Some(500.0),
         "semibold" => Some(600.0),
         "bold" => Some(700.0),
         _ => None,
      }
   });
   crate::user_panel::Style {
      title_color: text(&style, "titleColor"),
      subtitle_color: text(&style, "subtitleColor"),
      title_weight: weight,
      title_size: number(&style, "titleSize"),
      subtitle_size: number(&style, "subtitleSize"),
      padding: number(&style, "padding"),
      radius: number(&style, "radius"),
      background: text(&style, "background"),
      hover: text(&style, "hoverBackground"),
      accent: text(&style, "accent"),
   }
}

struct ButtonSpec<'js> {
   label:    String,
   icon:     Option<&'static str>,
   active:   bool,
   badge:    Option<String>,
   handlers: Handlers<'js>,
}

/// A `string | PanelText[]`: the plain text, or the pieces with their
/// presses (and the plain text they join to).
fn read_text<'js>(value: &Value<'js>) -> rquickjs::Result<(String, Vec<PieceSpec<'js>>)> {
   if let Some(list) = value.as_array() {
      let mut pieces = Vec::with_capacity(list.len());
      for piece in list.iter::<Value<'js>>() {
         let piece = piece?;
         if let Some(text) = piece.as_string() {
            pieces.push(PieceSpec {
               text:     text.to_string()?,
               handlers: Handlers::default(),
            });
         } else if let Some(object) = piece.as_object() {
            pieces.push(PieceSpec {
               text:     object.get::<_, Option<String>>("text")?.unwrap_or_default(),
               handlers: Handlers::read(object, "onPress", "onContextMenu")?,
            });
         }
      }
      let joined = pieces.iter().map(|piece| piece.text.as_str()).collect();
      return Ok((joined, pieces));
   }
   if let Some(text) = value.as_string() {
      return Ok((text.to_string()?, Vec::new()));
   }
   Ok((String::new(), Vec::new()))
}

/// An image `plugin` may not draw is left out.
fn read_panel<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   panel: &Object<'js>,
) -> rquickjs::Result<PanelSpec<'js>> {
   let mut buttons = Vec::new();
   if let Some(list) = panel.get::<_, Option<Array<'js>>>("buttons")? {
      for button in list.iter::<Object<'js>>() {
         let button = button?;
         buttons.push(ButtonSpec {
            label:    button.get::<_, String>("label")?,
            icon:     composer_icon(button.get::<_, Option<String>>("icon")?),
            active:   button.get::<_, Option<bool>>("active")?.unwrap_or(false),
            badge:    button.get::<_, Option<String>>("badge")?,
            handlers: Handlers::read(&button, "onPress", "onContextMenu")?,
         });
      }
   }
   let progress = match panel.get::<_, Option<Object<'js>>>("progress")? {
      Some(progress) => {
         #[expect(clippy::cast_possible_truncation, reason = "a fraction from 0 to 1")]
         let value = progress.get::<_, f64>("value")?.clamp(0.0, 1.0) as f32;
         Some((
            crate::user_panel::Progress {
               value,
               start: progress.get::<_, Option<String>>("start")?.unwrap_or_default(),
               end: progress.get::<_, Option<String>>("end")?.unwrap_or_default(),
               seek: None,
            },
            progress.get::<_, Option<Function<'js>>>("onSeek")?,
         ))
      },
      None => None,
   };
   let allowed = |uri: &String| phoenix_runtime::js::image_allowed(ctx, plugin, uri);
   let (title, title_pieces) = read_text(&panel.get::<_, Value<'js>>("title")?)?;
   let (subtitle, subtitle_pieces) = read_text(&panel.get::<_, Value<'js>>("subtitle")?)?;
   let mut lines = Vec::new();
   if let Some(list) = panel.get::<_, Option<Array<'js>>>("lines")? {
      for line in list.iter::<Value<'js>>() {
         let (text, mut pieces) = read_text(&line?)?;
         if pieces.is_empty() {
            pieces.push(PieceSpec {
               text,
               handlers: Handlers::default(),
            });
         }
         lines.push(pieces);
      }
   }
   Ok(PanelSpec {
      image: panel.get::<_, Option<String>>("image")?.filter(allowed),
      image_handlers: Handlers::read(panel, "onImagePress", "onImageContextMenu")?,
      image_expanded: panel.get::<_, Option<bool>>("imageExpanded")?.unwrap_or(false),
      background: panel.get::<_, Option<String>>("background")?.filter(allowed),
      hover_controls: panel.get::<_, Option<bool>>("hoverControls")?.unwrap_or(false),
      title,
      title_pieces,
      subtitle,
      subtitle_pieces,
      lines,
      progress,
      volume: match panel.get::<_, Option<Object<'js>>>("volume")? {
         Some(volume) => {
            #[expect(clippy::cast_possible_truncation, reason = "a fraction from 0 to 1")]
            let value = volume.get::<_, Option<f64>>("value")?.unwrap_or(0.0).clamp(0.0, 1.0) as f32;
            volume
               .get::<_, Option<Function<'js>>>("onChange")?
               .map(|on_change| (value, on_change))
         },
         None => None,
      },
      style: read_style(panel),
      buttons,
   })
}

/// Draws `spec` as panel `id`, replacing its buttons' presses.
fn show_panel<'js>(registry: &Desktop<'js>, plugin: &str, id: u64, spec: PanelSpec<'js>) {
   static NEXT_BUTTON: AtomicU64 = AtomicU64::new(1);

   let mut presses = registry.user_panel_buttons.borrow_mut();
   presses.retain(|press| press.panel != id);
   // Gives `handlers` an id presses report under, or none when it has nothing
   // to run.
   let mut hold = |handlers: Handlers<'js>| {
      if !handlers.any() {
         return None;
      }
      let button = NEXT_BUTTON.fetch_add(1, Ordering::Relaxed);
      presses.push(UserPanelPress {
         button,
         panel: id,
         plugin: plugin.to_owned(),
         on_press: handlers.on_press,
         on_context: handlers.on_context,
         on_seek: handlers.on_seek,
      });
      Some(button)
   };
   let mut pieces = |list: Vec<PieceSpec<'js>>| {
      list
         .into_iter()
         .map(|piece| {
            crate::user_panel::Piece {
               text: piece.text,
               id:   hold(piece.handlers),
            }
         })
         .collect::<Vec<_>>()
   };
   let title_pieces = pieces(spec.title_pieces);
   let subtitle_pieces = pieces(spec.subtitle_pieces);
   let lines = spec.lines.into_iter().map(&mut pieces).collect();
   let image_id = hold(spec.image_handlers);
   let progress = spec.progress.map(|(mut progress, on_seek)| {
      progress.seek = hold(Handlers {
         on_seek,
         ..Handlers::default()
      });
      progress
   });
   let volume = spec.volume.and_then(|(value, on_change)| {
      let slider = hold(Handlers {
         on_seek: Some(on_change),
         ..Handlers::default()
      })?;
      Some(crate::user_panel::Volume { value, slider })
   });
   let mut buttons = Vec::with_capacity(spec.buttons.len());
   for spec in spec.buttons {
      // A button is drawn pressable even without handlers, as before.
      let button = hold(spec.handlers).unwrap_or_else(|| NEXT_BUTTON.fetch_add(1, Ordering::Relaxed));
      buttons.push(crate::user_panel::Button {
         id:     button,
         label:  spec.label,
         icon:   spec.icon,
         active: spec.active,
         badge:  spec.badge,
      });
   }
   drop(presses);
   crate::user_panel::set(crate::user_panel::Panel {
      id,
      image: spec.image,
      title: spec.title,
      subtitle: spec.subtitle,
      progress,
      buttons,
      title_pieces,
      subtitle_pieces,
      lines,
      image_id,
      image_expanded: spec.image_expanded,
      background: spec.background,
      hover_controls: spec.hover_controls,
      volume,
      style: spec.style,
   });
}

/// Takes panel `id` and its presses away.
fn hide_panel(registry: &Desktop<'_>, id: u64) {
   registry
      .user_panel_buttons
      .borrow_mut()
      .retain(|press| press.panel != id);
   crate::user_panel::remove(&[id]);
}

/// `phoenix.ui.addUserPanel`: a panel above the account row until the
/// returned remover runs, which `update` redraws (or hides, given `null`).
/// `{ before, after, hidden }`, the rows drawn around a view and whether the
/// view itself is.
fn view_spec(patch: &Object<'_>) -> crate::views::Spec {
   let pieces = |key: &str| {
      patch
         .get::<_, Value<'_>>(key)
         .ok()
         .and_then(|value| parse_rendered(&value, 0, NO_IMAGES, None))
         .map_or_default(|rendered| vec![rendered.piece()])
   };
   crate::views::Spec {
      before: pieces("before"),
      after:  pieces("after"),
      hidden: patch
         .get::<_, Option<bool>>("hidden")
         .ok()
         .flatten()
         .unwrap_or(false),
   }
}

fn patch_view<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   name: &str,
   patch: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   let id = crate::views::add(plugin, name, view_spec(patch))
      .map_err(|err| Exception::throw_message(ctx, &format!("patchView: {err}")))?;
   let owner = plugin.to_owned();
   let remove = Function::new(ctx.clone(), move || crate::views::remove(Some(id), &owner))?;
   remove.set(
      "update",
      Function::new(ctx.clone(), move |patch: Object<'js>| {
         crate::views::update(id, view_spec(&patch));
      })?,
   )?;
   Ok(remove)
}

fn add_user_panel<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   panel: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT_PANEL: AtomicU64 = AtomicU64::new(1);

   let spec = read_panel(ctx, plugin, panel)?;
   let id = NEXT_PANEL.fetch_add(1, Ordering::Relaxed);
   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
         return;
      };
      registry.user_panels.borrow_mut().retain(|&(held, _)| held != id);
      hide_panel(&registry, id);
   })?;
   let owner = plugin.to_owned();
   remove.set(
      "update",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, panel: Value<'js>| -> rquickjs::Result<()> {
            let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
               return Ok(());
            };
            if !registry.user_panels.borrow().iter().any(|&(held, _)| held == id) {
               return Ok(());
            }
            let Some(panel) = panel.as_object() else {
               hide_panel(&registry, id);
               return Ok(());
            };
            let spec = read_panel(&ctx, &owner, panel)?;
            // Reading the panel runs its getters, which can remove it.
            if registry.user_panels.borrow().iter().any(|&(held, _)| held == id) {
               show_panel(&registry, &owner, id, spec);
            }
            Ok(())
         },
      )?,
   )?;
   // A promise job of an unloaded plugin can still get here.
   if granted(ctx, plugin).is_none() {
      return Ok(remove);
   }
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return Ok(remove);
   };
   registry.user_panels.borrow_mut().push((id, plugin.to_owned()));
   show_panel(&registry, plugin, id, spec);
   Ok(remove)
}

/// Runs what panel part `id` does for `what`.
pub fn press_user_panel_button(engine: &Engine, id: u64, what: crate::user_panel::Press) {
   use crate::user_panel::Press;
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      let found = registry
         .user_panel_buttons
         .borrow()
         .iter()
         .find(|press| press.button == id)
         .and_then(|press| {
            let (name, handler) = match what {
               Press::Click => ("onPress", press.on_press.clone()),
               Press::Context => ("onContextMenu", press.on_context.clone()),
               Press::Seek(_) => ("onSeek", press.on_seek.clone()),
            };
            Some((press.plugin.clone(), name, handler?))
         });
      drop(registry);
      let Some((plugin, name, handler)) = found else {
         return;
      };
      let called = match what {
         Press::Seek(fraction) => handler.call::<_, Value<'_>>((f64::from(fraction),)),
         Press::Click | Press::Context => handler.call::<_, Value<'_>>(()),
      };
      if let Err(err) = called.catch(&ctx) {
         log::error!("[{plugin}] addUserPanel {name}: {err}");
      }
   });
}

/// Drops the user panels `plugin` added.
pub fn unload_user_panels(registry: &Desktop<'_>, plugin: &str) {
   let mut gone = Vec::new();
   registry.user_panels.borrow_mut().retain(|(id, owner)| {
      let held = owner == plugin;
      if held {
         gone.push(*id);
      }
      !held
   });
   registry
      .user_panel_buttons
      .borrow_mut()
      .retain(|press| press.plugin != plugin);
   crate::user_panel::remove(&gone);
}

/// Drops the composer and account buttons `plugin` added.
pub fn unload_composer_buttons(registry: &Desktop<'_>, plugin: &str) {
   let mut gone = Vec::new();
   registry
      .composer_buttons
      .borrow_mut()
      .retain(|&(id, ref owner, _)| {
         let held = owner == plugin;
         if held {
            gone.push(id);
         }
         !held
      });
   registry
      .composer_context
      .borrow_mut()
      .retain(|(_, owner, _)| owner != plugin);
   composer::buttons::remove(&gone);
}

/// Runs the `onContextMenu` of composer or account button `id`, when the
/// plugin gave one.
pub fn press_composer_context(engine: &Engine, id: u64) {
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      let found = registry
         .composer_context
         .borrow()
         .iter()
         .find(|(held, ..)| *held == id)
         .map(|(_, plugin, handler)| (plugin.clone(), handler.clone()));
      drop(registry);
      let Some((plugin, handler)) = found else {
         return;
      };
      let Ok(arg) = build_message_context(&ctx, 0, 0, false) else {
         return;
      };
      if let Err(err) = handler.call::<_, Value<'_>>((arg,)).catch(&ctx) {
         log::error!("[{plugin}] button onContextMenu: {err}");
      }
   });
}

/// Runs the `onPress` of composer or account button `id`.
pub fn press_composer_button(engine: &Engine, id: u64) {
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      let found = registry
         .composer_buttons
         .borrow()
         .iter()
         .find(|(held, ..)| *held == id)
         .map(|(_, plugin, press)| (plugin.clone(), press.clone()));
      drop(registry);
      let Some((plugin, press)) = found else {
         return;
      };
      let Ok(arg) = build_message_context(&ctx, 0, 0, false) else {
         return;
      };
      if let Err(err) = press.call::<_, Value<'_>>((arg,)).catch(&ctx) {
         log::error!("[{plugin}] button onPress: {err}");
      }
   });
}

/// `phoenix.ui.addServerListButton`: a button under Home in the server list.
/// `update` changes its label until it is removed. Where the server list was
/// not hooked, it returns a handle that does nothing.
fn add_server_list_button<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   use server_list::Button;

   static NEXT_BUTTON: AtomicU64 = AtomicU64::new(1);

   let label = options.get::<_, String>("label")?;
   let on_press = options.get::<_, Function<'js>>("onPress")?;
   if !server_list::ready() || ctx.userdata::<Desktop<'js>>().is_none() {
      return noop_handle(ctx);
   }
   let id = NEXT_BUTTON.fetch_add(1, Ordering::Relaxed);
   // Whether the button is still registered, read before drawing anew.
   let held = move |ctx: &Ctx<'js>| {
      ctx.userdata::<Desktop<'js>>().is_some_and(|registry| {
         registry
            .rail_buttons
            .borrow()
            .iter()
            .any(|(known, ..)| *known == id)
      })
   };

   // The handle is whole before the button shows, so a failure leaves none.
   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
         return;
      };
      registry
         .rail_buttons
         .borrow_mut()
         .retain(|(known, ..)| *known != id);
      drop(registry);
      server_list::remove(&[id]);
   })?;
   remove.set(
      "update",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, patch: Object<'js>| -> rquickjs::Result<()> {
            // Read first: a `label` getter may remove the button.
            let label = patch.get::<_, Option<String>>("label")?;
            if let Some(label) = label
               && held(&ctx)
            {
               server_list::set(Button { id, label });
            }
            Ok(())
         },
      )?,
   )?;

   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return noop_handle(ctx);
   };
   registry
      .rail_buttons
      .borrow_mut()
      .push((id, plugin.to_owned(), on_press));
   drop(registry);
   server_list::set(Button { id, label });
   Ok(remove)
}

/// Drops the server list buttons `plugin` added.
pub fn unload_rail_buttons(registry: &Desktop<'_>, plugin: &str) {
   let mut gone = Vec::new();
   registry
      .rail_buttons
      .borrow_mut()
      .retain(|&(id, ref owner, _)| {
         let held = owner == plugin;
         if held {
            gone.push(id);
         }
         !held
      });
   server_list::remove(&gone);
}

/// Runs the `onPress` of server list button `id`.
pub fn press_server_list_button(engine: &Engine, id: u64) {
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      let found = registry
         .rail_buttons
         .borrow()
         .iter()
         .find(|(held, ..)| *held == id)
         .map(|(_, plugin, press)| (plugin.clone(), press.clone()));
      drop(registry);
      let Some((plugin, press)) = found else {
         return;
      };
      if let Err(err) = press.call::<_, Value<'_>>(()).catch(&ctx) {
         log::error!("[{plugin}] addServerListButton onPress: {err}");
      }
   });
}

/// `phoenix.ui.addShortcut`: consumes a modified key while Discord is focused.
fn add_shortcut<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT_SHORTCUT: AtomicU64 = AtomicU64::new(1);

   let key = options.get::<_, String>("key")?;
   let key = shortcuts::key_name(&key)
      .ok_or_else(|| Exception::throw_type(ctx, "this shortcut key is unavailable on this build"))?;
   let flag = |name: &str| -> rquickjs::Result<bool> {
      Ok(options.get::<_, Option<bool>>(name)?.unwrap_or(false))
   };
   let shortcut = Shortcut {
      key,
      ctrl:  flag("ctrl")?,
      shift: flag("shift")?,
      alt:   flag("alt")?,
   };
   if !shortcut.ctrl && !shortcut.alt {
      return Err(Exception::throw_type(
         ctx,
         "a shortcut needs ctrl or alt, or it would take typed text",
      ));
   }
   let run = options.get::<_, Function<'js>>("run")?;
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return noop_handle(ctx);
   };
   let id = NEXT_SHORTCUT.fetch_add(1, Ordering::Relaxed);
   registry
      .shortcuts
      .borrow_mut()
      .push((id, plugin.to_owned(), shortcut.clone(), run));
   shortcuts::hold(&shortcut);
   Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
         return;
      };
      let mut held = registry.shortcuts.borrow_mut();
      let before = held.len();
      held.retain(|(existing, ..)| *existing != id);
      if held.len() != before {
         shortcuts::release(&shortcut);
      }
   })
}

/// Runs the `phoenix.ui.addShortcut` handlers for `shortcut`.
pub fn run_shortcut(engine: &Engine, shortcut: &Shortcut) {
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      let handlers = registry
         .shortcuts
         .borrow()
         .iter()
         .filter(|(_, _, key, _)| key == shortcut)
         .map(|(_, plugin, _, run)| (plugin.clone(), run.clone()))
         .collect::<Vec<_>>();
      drop(registry);
      for (plugin, run) in handlers {
         if let Err(err) = run.call::<_, Value<'_>>(()).catch(&ctx) {
            log::error!("[{plugin}] shortcut: {err}");
         }
      }
   });
}

/// `phoenix.ui.onEvent`. Desktop sends `rowDoubleTap`, on message rows.
fn on_event<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   event: &str,
   handler: Function<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT_TAP: AtomicU64 = AtomicU64::new(1);

   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return noop_handle(ctx);
   };
   if event != "rowDoubleTap" {
      return noop_handle(ctx);
   }
   let id = NEXT_TAP.fetch_add(1, Ordering::Relaxed);
   let mut taps = registry.double_taps.borrow_mut();
   taps.push((id, plugin.to_owned(), handler));
   double_click::set_active(true);
   drop(taps);
   Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
         let mut taps = registry.double_taps.borrow_mut();
         taps.retain(|(held, ..)| *held != id);
         double_click::set_active(!taps.is_empty());
      }
   })
}

/// Runs the `rowDoubleTap` handlers for a double click on `message_id`, and
/// returns the message menu item one pressed with `ev.press`.
pub fn double_tap(engine: &Engine, message_id: u64) -> Option<String> {
   engine.with(|ctx| {
      let handlers = ctx
         .userdata::<Desktop<'_>>()?
         .double_taps
         .borrow()
         .iter()
         .map(|(_, plugin, handler)| (plugin.clone(), handler.clone()))
         .collect::<Vec<_>>();
      let pressed = Rc::new(RefCell::new(None::<String>));
      for (plugin, handler) in handlers {
         let ev = build_message_context(&ctx, message_id, 0, true).ok()?;
         let into = Rc::clone(&pressed);
         let press = Function::new(ctx.clone(), move |action: String| {
            let item = action.strip_prefix("message.actions.").unwrap_or(&action);
            *into.borrow_mut() = Some(item.to_owned());
         })
         .ok()?;
         ev.set("press", press).ok()?;
         if let Err(err) = handler.call::<_, Value<'_>>((ev,)).catch(&ctx) {
            log::error!("[{plugin}] onEvent rowDoubleTap: {err}");
         }
         if pressed.borrow().is_some() {
            break;
         }
      }
      pressed.take()
   })
}

fn drop_page_buttons(ctx: &Ctx<'_>, owner: u64) {
   if let Some(registry) = ctx.userdata::<Desktop<'_>>() {
      registry
         .page_buttons
         .borrow_mut()
         .retain(|_, (key, ..)| *key != owner);
   }
}

/// `phoenix.ui.toast`, as a banner named after the plugin.
fn toast(plugin: &str, message: &str) {
   if notices::show(Notice::plain(&phoenix_runtime::official::display_name(plugin), message, None))
      .is_some()
   {
      log::info!("[toast] {plugin}: {message}");
   } else {
      phoenix_ui_desktop::toast(message);
   }
}

/// `phoenix.ui.notify`, as a banner named after the plugin. Returns a function
/// that dismisses it.
fn notify<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   let title = options
      .get::<_, Option<String>>("title")?
      .unwrap_or_default();
   let body = options.get::<_, Option<String>>("body")?;
   let accent = options.get::<_, Option<f64>>("accent")?.map(to_argb);
   let duration = match options.get::<_, Option<f64>>("durationMs")? {
      Some(ms) if ms <= 0.0 => None,
      Some(ms) => Some(Duration::try_from_secs_f64(ms / 1000.0).unwrap_or(notices::DURATION)),
      None => Some(notices::DURATION),
   };
   let on_press = options.get::<_, Option<Function<'js>>>("onPress")?;
   let round = options.get::<_, Option<String>>("imageShape")?.as_deref() != Some("square");
   let picture = options
      .get::<_, Option<String>>("image")?
      .filter(|url| {
         let allowed =
            url.starts_with("https://") && phoenix_runtime::js::image_allowed(ctx, plugin, url);
         if !allowed {
            log::warn!(
               "[{plugin}] notify: no picture from {}",
               url_host(url).as_deref().unwrap_or("that URL")
            );
         }
         allowed
      })
      .map(|url| notices::Picture { url, round });
   let Some(id) = notices::show(Notice {
      source: phoenix_runtime::official::display_name(plugin),
      title: title.clone(),
      body: body.clone(),
      accent,
      duration,
      pressable: on_press.is_some(),
      picture,
      actions: Vec::new(),
   }) else {
      phoenix_ui_desktop::notify(&title, body.as_deref());
      return noop_handle(ctx);
   };
   log::info!("[notify] {plugin}: {title}");
   // The banner is drawn inside Discord's window, so it goes unseen behind
   // other windows, minimized, or in the tray, and its countdown starts
   // with the first frame drawn anyway.
   if !phoenix_ui_desktop::in_front() {
      log::info!("[notify] {plugin}: Discord is not in front, also sent to the OS");
      phoenix_ui_desktop::notify_outside(&title, body.as_deref());
   }
   if let Some(on_press) = on_press
      && let Some(registry) = ctx.userdata::<Desktop<'js>>()
   {
      let mut presses = registry.notices.borrow_mut();
      presses.retain(|shown, _| notices::is_shown(*shown));
      presses.insert(id, (plugin.to_owned(), on_press));
   }
   let dismiss = Function::new(ctx.clone(), move || notices::dismiss(id))?;
   dismiss.set(
      "close",
      Function::new(ctx.clone(), move || notices::dismiss(id))?,
   )?;
   Ok(dismiss)
}

/// Runs the `onPress` of banner `id`, whose Open button was pressed.
pub fn press_notice(id: u64) {
   let Some(engine) = phoenix_runtime::engine() else {
      return;
   };
   engine.with(|ctx| {
      let Some((plugin, on_press)) = ctx
         .userdata::<Desktop<'_>>()
         .and_then(|registry| registry.notices.borrow_mut().remove(&id))
      else {
         return;
      };
      if let Err(err) = on_press.call::<_, Value<'_>>(()).catch(&ctx) {
         log::error!("[{plugin}] notify onPress: {err}");
      }
   });
}

/// Wires desktop `phoenix.ui`, `phoenix.messages.onSend` / `onEmojiPick` /
/// `onStickerPick`, and `phoenix.commands` onto the plugin's API objects.
pub fn desktop_patch_api<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   api: &Object<'js>,
   messages: &Object<'js>,
) -> rquickjs::Result<()> {
   let name = plugin.to_owned();
   messages.set(
      "onSend",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, function: Function<'js>| on_send(&ctx, &name, function),
      )?,
   )?;
   let name = plugin.to_owned();
   messages.set(
      "onEmojiPick",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, _function: Opt<Value<'js>>| on_emoji_pick(&ctx, &name),
      )?,
   )?;
   let name = plugin.to_owned();
   messages.set(
      "onStickerPick",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, function: Function<'js>| on_sticker_pick(&ctx, &name, function),
      )?,
   )?;
   api.set("commands", commands::object(ctx, plugin)?)?;
   api.set("fonts", crate::js::fonts::object(ctx, plugin)?)?;
   api.set("themes", crate::js::themes::object(ctx, plugin)?)?;
   api.set("spotify", spotify_object(ctx, plugin)?)?;
   api.set("gifPicker", crate::js::gif_picker::object(ctx, plugin)?)?;
   api.set("ui", desktop_ui_object(ctx, plugin)?)
}

#[expect(
   clippy::too_many_lines,
   reason = "one binding per `phoenix.ui` function"
)]
pub fn desktop_ui_object<'js>(ctx: &Ctx<'js>, plugin: &str) -> rquickjs::Result<Object<'js>> {
   let ui = Object::new(ctx.clone())?;
   let toast_owner = plugin.to_owned();
   ui.set(
      "toast",
      Function::new(ctx.clone(), move |message: String| {
         toast(&toast_owner, &message);
      })?,
   )?;
   ui.set(
      "copy",
      Function::new(ctx.clone(), |ctx: Ctx<'js>, text: String| {
         phoenix_ui_desktop::copy(&text)
            .map_err(|err| Exception::throw_message(&ctx, &err.to_string()))
      })?,
   )?;
   let link_owner = plugin.to_owned();
   ui.set(
      "openUrl",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, url: String| {
         if !granted(&ctx, &link_owner).is_some_and(|permissions| permissions.link(&url)) {
            return Err(Exception::throw_message(
               &ctx,
               &format!(
                  "{}: links off Discord need http on the plugin's // @permissions line",
                  url_host(&url).as_deref().unwrap_or("openUrl")
               ),
            ));
         }
         phoenix_ui_desktop::open_url(&url)
            .map_err(|err| Exception::throw_message(&ctx, &err.to_string()))
      })?,
   )?;
   let notify_owner = plugin.to_owned();
   ui.set(
      "notify",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         notify(&ctx, &notify_owner, &options)
      })?,
   )?;

   let count_owner = plugin.to_owned();
   ui.set(
      "hideCount",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| {
         hide_count(&ctx, &count_owner, &name)
      })?,
   )?;

   if phoenix_runtime::plugin_badges::ready() {
      let badge_owner = plugin.to_owned();
      ui.set(
         "setProfileBadges",
         Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, user: String, badges: Value<'js>| {
               super::profile_badges::set(&ctx, &badge_owner, &user, badges)
            },
         )?,
      )?;
   }

   if crate::notices::drawable() {
      let bar_owner = plugin.to_owned();
      ui.set(
         "showNotice",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
            super::notice_bar::show(&ctx, &bar_owner, &options)
         })?,
      )?;
   }

   let idle_owner = plugin.to_owned();
   ui.set(
      "disableCallIdle",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| {
         disable_call_idle(&ctx, &idle_owner, &name)
      })?,
   )?;

   let trust_owner = plugin.to_owned();
   ui.set(
      "alwaysTrust",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| {
         always_trust(&ctx, &trust_owner, &name)
      })?,
   )?;

   #[cfg(windows)]
   {
      let taskbar_owner = plugin.to_owned();
      ui.set(
         "fixTaskbarRestore",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            hold_handle(&ctx, &taskbar_owner, Hold::TaskbarRestore)
         })?,
      )?;
      let html_owner = plugin.to_owned();
      ui.set(
         "openHtml",
         Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String, html: String| {
               super::html_export::open(&ctx, &html_owner, &name, &html)
            },
         )?,
      )?;
   }

   let panel_owner = plugin.to_owned();
   ui.set(
      "addUserPanel",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, panel: Object<'js>| {
         add_user_panel(&ctx, &panel_owner, &panel)
      })?,
   )?;

   let view_owner = plugin.to_owned();
   ui.set(
      "patchView",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, name: String, patch: Object<'js>| {
            patch_view(&ctx, &view_owner, &name, &patch)
         },
      )?,
   )?;

   for (name, hold) in [
      ("unlockAvatarViewer", Hold::AvatarViewer),
      ("unlockStreamQuality", Hold::StreamQuality),
   ] {
      let owner = plugin.to_owned();
      ui.set(
         name,
         Function::new(ctx.clone(), move |ctx: Ctx<'js>| hold_handle(&ctx, &owner, hold))?,
      )?;
   }

   let owner = plugin.to_owned();
   ui.set(
      "fixImageQuality",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Opt<Object<'js>>| {
         let original = match options.0 {
            Some(options) => options.get::<_, Option<bool>>("original")?.unwrap_or(false),
            None => false,
         };
         hold_handle(&ctx, &owner, Hold::ImageQuality(original))
      })?,
   )?;

   let owner = plugin.to_owned();
   ui.set(
      "addMessageAccessory",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_message_accessory(&ctx, &owner, &options)
      })?,
   )?;

   for place in [Place::Members, Place::Headers, Place::Channels] {
      let owner = plugin.to_owned();
      ui.set(
         api_name(place),
         Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
            add_decoration(&ctx, place, &owner, &options)
         })?,
      )?;
   }

   let tooltip_owner = plugin.to_owned();
   ui.set(
      "addServerTooltip",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_server_tooltip(&ctx, &tooltip_owner, &options)
      })?,
   )?;
   let rail_owner = plugin.to_owned();
   ui.set(
      "addServerListButton",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_server_list_button(&ctx, &rail_owner, &options)
      })?,
   )?;

   let action_owner = plugin.to_owned();
   ui.set(
      "addMessageAction",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_message_action(&ctx, &action_owner, &options)
      })?,
   )?;

   if context_menu::supports_target_menus() {
      let menu_owner = plugin.to_owned();
      ui.set(
         "addMenuAction",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
            add_menu_action(&ctx, &menu_owner, &options)
         })?,
      )?;
   }

   let page_owner = plugin.to_owned();
   ui.set(
      "openPage",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         open_page(&ctx, &page_owner, &options)
      })?,
   )?;

   let tab_owner = plugin.to_owned();
   ui.set(
      "addProfileTab",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_profile_tab(&ctx, &tab_owner, &options)
      })?,
   )?;

   let hide_owner = plugin.to_owned();
   ui.set(
      "hide",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: String| {
         hide(&ctx, &hide_owner, &id)
      })?,
   )?;
   if sidebar::ready() {
      let collapse_owner = plugin.to_owned();
      ui.set(
         "collapseChannels",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            collapse_channels(&ctx, &collapse_owner)
         })?,
      )?;
   }
   if forward::ready() {
      let stay_owner = plugin.to_owned();
      ui.set(
         "stayAfterForward",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            stay_after_forward(&ctx, &stay_owner)
         })?,
      )?;
   }
   if roles::ready() {
      let roles_owner = plugin.to_owned();
      ui.set(
         "expandProfileRoles",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            hold_handle(&ctx, &roles_owner, Hold::ExpandRoles)
         })?,
      )?;
   }
   let shortcut_owner = plugin.to_owned();
   ui.set(
      "addShortcut",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_shortcut(&ctx, &shortcut_owner, &options)
      })?,
   )?;
   let event_owner = plugin.to_owned();
   ui.set(
      "onEvent",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, event: String, handler: Function<'js>| {
            on_event(&ctx, &event_owner, &event, handler)
         },
      )?,
   )?;

   // Graceful no-op shims for remaining mobile UI-op surfaces so cross-platform
   // plugins load without throwing on desktop.
   let header_owner = plugin.to_owned();
   ui.set(
      "addHeaderButton",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_header_button(&ctx, &header_owner, &options)
      })?,
   )?;
   let composer_owner = plugin.to_owned();
   ui.set(
      "addComposerButton",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_composer_button(
            &ctx,
            &composer_owner,
            &options,
            composer::buttons::Place::Composer,
         )
      })?,
   )?;
   #[cfg(any(x86_desktop, arm64_desktop))]
   crate::js::composer::install(ctx, plugin, &ui)?;
   let preview_owner = plugin.to_owned();
   ui.set(
      "addFilePreviewButton",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_composer_button(
            &ctx,
            &preview_owner,
            &options,
            composer::buttons::Place::Preview,
         )
      })?,
   )?;
   let account_owner = plugin.to_owned();
   ui.set(
      "addAccountButton",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_composer_button(
            &ctx,
            &account_owner,
            &options,
            composer::buttons::Place::Account,
         )
      })?,
   )?;
   let inbox_owner = plugin.to_owned();
   ui.set(
      "addInboxButton",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_composer_button(
            &ctx,
            &inbox_owner,
            &options,
            composer::buttons::Place::Inbox,
         )
      })?,
   )?;
   let section_owner = plugin.to_owned();
   ui.set(
      "addProfileSection",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         add_profile_section(&ctx, &section_owner, &options)
      })?,
   )?;
   let recolor_owner = plugin.to_owned();
   ui.set(
      "addTextRecolor",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         super::text_recolor::add(&ctx, &recolor_owner, &options)
      })?,
   )?;
   // Placed by element ID, so absent where the layout hook was not found.
   if crate::elements::found() {
      let badge_owner = plugin.to_owned();
      ui.set(
         "addProfileBadgeDecoration",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
            add_badge_decoration(&ctx, &badge_owner, &options)
         })?,
      )?;
   }
   for slot_fn in [
      "patchProps",
      "onNode",
      "mount",
      "dispatch",
      "update",
      "disableHaptics",
   ] {
      ui.set(
         slot_fn,
         Function::new(ctx.clone(), |ctx: Ctx<'js>| noop_handle(&ctx))?,
      )?;
   }
   for query_fn in ["find", "findDown"] {
      ui.set(
         query_fn,
         Function::new(ctx.clone(), |ctx: Ctx<'js>| rquickjs::Array::new(ctx))?,
      )?;
   }
   for nullable_fn in ["node", "root"] {
      ui.set(
         nullable_fn,
         Function::new(ctx.clone(), |ctx: Ctx<'js>| Value::new_null(ctx))?,
      )?;
   }
   let dialog_owner = plugin.to_owned();
   ui.set(
      "choose",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         choose_dialog(&ctx, &dialog_owner, &options)
      })?,
   )?;
   ui.set(
      "showTabs",
      Function::new(ctx.clone(), |ctx: Ctx<'js>, options: Object<'js>| {
         super::tabs::show_tabs(&ctx, &options)
      })?,
   )?;
   let view_owner = plugin.to_owned();
   ui.set(
      "openView",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         super::view::open_view(&ctx, &view_owner, &options)
      })?,
   )?;
   let popup_owner = plugin.to_owned();
   ui.set(
      "popupMenu",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         popup_menu(&ctx, &popup_owner, &options)
      })?,
   )?;
   let sheet_owner = plugin.to_owned();
   ui.set(
      "showSheet",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
         sheet_dialog(&ctx, &sheet_owner, &options)
      })?,
   )?;
   Ok(ui)
}

/// `phoenix.ui.choose` as a native Mana modal; the picked index, or -1 when it
/// was dismissed.
fn choose_dialog<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<rquickjs::Promise<'js>> {
   let title = options.get::<_, Option<String>>("title")?;
   let message = options.get::<_, Option<String>>("message")?;
   let items = parse_choice_options(options)?;
   if message.is_none() && items.is_empty() {
      return Err(Exception::throw_type(
         ctx,
         "choose needs options or a message",
      ));
   }
   let body = message.map(|text| ModalSection::Text { title: None, text });
   let title = title.unwrap_or_else(|| "4Cord".to_owned());
   in_background(ctx, plugin, move || answer(title, body, items))
}

/// `phoenix.ui.popupMenu`: a small menu at the spot a plugin button was just
/// right clicked, or a choose dialog of the same rows when there is none. The
/// picked index, or -1 when it closed otherwise.
fn popup_menu<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<rquickjs::Promise<'js>> {
   let title = options.get::<_, Option<String>>("title")?;
   let mut items = Vec::new();
   for item in options.get::<_, Option<Vec<Object<'js>>>>("items")?.unwrap_or_default() {
      items.push(crate::popup_menu::Item {
         label:   item.get::<_, String>("label")?,
         checked: item.get::<_, Option<bool>>("checked")?,
         danger:  item.get::<_, Option<bool>>("danger")?.unwrap_or_default(),
      });
   }
   if items.is_empty() {
      return Err(Exception::throw_type(ctx, "popupMenu needs items"));
   }
   in_background(ctx, plugin, move || {
      let fallback = items
         .iter()
         .map(|item| {
            let mark = match item.checked {
               Some(true) => "\u{2611} ",
               Some(false) => "\u{2610} ",
               None => "",
            };
            modal::ChoiceOption {
               label:  format!("{mark}{}", item.label),
               danger: item.danger,
            }
         })
         .collect::<Vec<_>>();
      match crate::popup_menu::ask(items, Duration::from_secs(600)) {
         Some(picked) => Settlement::Int(Ok(picked)),
         None => answer(title.unwrap_or_else(|| "4Cord".to_owned()), None, fallback),
      }
   })
}

/// `phoenix.ui.showSheet` as a native Mana modal with the code viewer.
fn sheet_dialog<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<rquickjs::Promise<'js>> {
   let title = options.get::<_, Option<String>>("title")?;
   let text = options.get::<_, String>("text")?;
   let monospace = options
      .get::<_, Option<bool>>("monospace")?
      .unwrap_or_default();
   let highlight = options
      .get::<_, Option<bool>>("highlight")?
      .unwrap_or_default();
   let items = parse_choice_options(options)?;
   let body = ModalSection::Code {
      title: None,
      text,
      monospace,
      highlight,
   };
   let title = title.unwrap_or_else(|| "4Cord".to_owned());
   in_background(ctx, plugin, move || answer(title, Some(body), items))
}

/// Opens a choose dialog and waits for the picked index, -1 when it is
/// dismissed or left open for ten minutes.
fn answer(
   title: String,
   body: Option<ModalSection>,
   items: Vec<modal::ChoiceOption>,
) -> Settlement {
   Settlement::Int(Ok(modal::ask(title, body, items, Duration::from_secs(600))))
}

fn parse_choice_options<'js>(options: &Object<'js>) -> rquickjs::Result<Vec<modal::ChoiceOption>> {
   Ok(options
      .get::<_, Option<Vec<Value<'js>>>>("options")?
      .unwrap_or_default()
      .into_iter()
      .filter_map(|option| {
         if let Some(label) = option.as_string() {
            return Some(modal::ChoiceOption {
               label:  label.to_string().ok()?,
               danger: false,
            });
         }
         let option = option.as_object()?;
         Some(modal::ChoiceOption {
            label:  option.get::<_, Option<String>>("label").ok().flatten()?,
            danger: option
               .get::<_, Option<bool>>("danger")
               .ok()
               .flatten()
               .unwrap_or_default(),
         })
      })
      .collect())
}

/// Runs a plugin command the message types out, then the
/// `phoenix.messages.onSend` hooks and slash commands, against the JSON payload
/// of an outgoing `POST /channels/<channel_id>/messages` request on desktop.
pub fn intercept_send_body(
   engine: Option<&Engine>,
   channel_id: &str,
   body: &[u8],
) -> RequestAction {
   let run_body = |ctx: Option<&Ctx<'_>>| {
      let hooked = ctx.is_some_and(|ctx| {
         ctx.userdata::<Registry<'_>>()
            .is_some_and(|registry| !registry.interceptors.borrow().is_empty())
      });
      let commanded = ctx.is_some_and(|ctx| {
         ctx.userdata::<Desktop<'_>>()
            .is_some_and(|registry| !registry.commands.borrow().is_empty())
      });
      if !hooked
         && !commanded
         && !phoenix_runtime::wasm_intercepts_sends()
         && !phoenix_runtime::wasm::commands::has_commands()
      {
         return RequestAction::Pass;
      }
      let Ok(mut payload) = serde_json::from_slice::<serde_json::Value>(body) else {
         return RequestAction::Pass;
      };
      let Some(original) = payload
         .get("content")
         .and_then(serde_json::Value::as_str)
         .map(str::to_owned)
      else {
         return RequestAction::Pass;
      };
      let typed = match commands::typed(&original) {
         Some((name, args)) => commands::run_any(ctx, name, Input::Typed(args), channel_id),
         None => Outcome::Unknown,
      };
      let value = match typed {
         Outcome::Unknown => original.clone(),
         Outcome::Nothing => return RequestAction::Drop,
         Outcome::Send(text) => text,
      };
      let value = match ctx {
         Some(ctx) => intercept_text(ctx, channel_id, value),
         None => Some(value),
      };
      let Some(value) = value.and_then(|value| phoenix_runtime::wasm_on_send(value, Some(channel_id)))
      else {
         return RequestAction::Drop;
      };
      if value == original {
         return RequestAction::Pass;
      }
      if let Some(obj) = payload.as_object_mut() {
         obj.insert("content".to_owned(), serde_json::Value::String(value));
      }
      serde_json::to_vec(&payload).map_or(RequestAction::Pass, RequestAction::Replace)
   };
   engine.map_or_else(|| run_body(None), |engine| engine.with(|ctx| run_body(Some(&ctx))))
}

/// The context `onSend` hooks and commands get for a message to `channel_id`.
pub fn send_context<'js>(ctx: &Ctx<'js>, channel_id: &str) -> rquickjs::Result<Object<'js>> {
   let argument = Object::new(ctx.clone())?;
   argument.set("channelId", channel_id)?;
   argument.set("currentUserId", Value::new_null(ctx.clone()))?;
   // Desktop shows a wasm command's reply the same way.
   argument.set(
      "reply",
      Function::new(ctx.clone(), |text: String| phoenix_runtime::toast(&text))?,
   )?;
   Ok(argument)
}

/// `text` after every `phoenix.messages.onSend` hook, or `None` when one
/// cancels the send.
pub fn intercept_text(ctx: &Ctx<'_>, channel_id: &str, text: String) -> Option<String> {
   let interceptors = ctx.userdata::<Registry<'_>>().map_or_default(|registry| {
      registry
         .interceptors
         .borrow()
         .iter()
         .map(|(_, plugin, function)| (plugin.clone(), function.clone()))
         .collect::<Vec<_>>()
   });
   if interceptors.is_empty() {
      return Some(text);
   }
   let argument = send_context(ctx, channel_id).ok()?;
   let mut value = text;
   for (plugin, function) in interceptors {
      let _span = phoenix_runtime::perf::plugin(&plugin, "messages.onSend", "");
      restart_budget(ctx);
      match function
         .call::<_, Value<'_>>((value.clone(), argument.clone()))
         .catch(ctx)
      {
         Ok(result) if result.as_bool() == Some(false) => return None,
         Ok(result) => {
            if let Some(text) = result.as_string().and_then(|text| text.to_string().ok()) {
               value = text;
            }
         },
         Err(err) => log::error!("[{plugin}] onSend: {err}"),
      }
   }
   Some(value)
}

/// Counts the handler toward the emoji unlock. Desktop has no picker presses
/// to give it: the unlocked picker inserts the emoji itself.
fn on_emoji_pick<'js>(ctx: &Ctx<'js>, plugin: &str) -> rquickjs::Result<Function<'js>> {
   static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

   let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
   let registry = ctx
      .userdata::<Desktop<'js>>()
      .ok_or_else(|| Exception::throw_internal(ctx, "no registry"))?;
   registry
      .emoji_pickers
      .borrow_mut()
      .push((id, plugin.to_owned()));
   emoji::unlock(true);
   drop(registry);
   Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
         let mut pickers = registry.emoji_pickers.borrow_mut();
         pickers.retain(|(existing, _)| *existing != id);
         emoji::unlock(!pickers.is_empty());
      }
   })
}

fn on_sticker_pick<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   function: Function<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT: AtomicU64 = AtomicU64::new(0);

   let id = NEXT.fetch_add(1, Ordering::Relaxed);
   let registry = ctx
      .userdata::<Desktop<'js>>()
      .ok_or_else(|| Exception::throw_internal(ctx, "no registry"))?;
   registry
      .sticker_pickers
      .borrow_mut()
      .push((id, plugin.to_owned(), function));
   sticker::set_active(true);
   drop(registry);
   Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
         let mut pickers = registry.sticker_pickers.borrow_mut();
         pickers.retain(|(existing, ..)| *existing != id);
         sticker::set_active(!pickers.is_empty());
      }
   })
}

/// Offers sticker `sticker_id`, chosen in `channel_id`, to the
/// `onStickerPick` handlers, and whether one took it.
pub fn pick_sticker(engine: &Engine, sticker_id: u64, channel_id: u64) -> bool {
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return false;
      };
      let handlers = registry
         .sticker_pickers
         .borrow()
         .iter()
         .map(|(_, plugin, handler)| (plugin.clone(), handler.clone()))
         .collect::<Vec<_>>();
      drop(registry);
      let Ok(context) = Object::new(ctx.clone()) else {
         return false;
      };
      let _ = context.set("channelId", channel_id.to_string());
      if let Ok(reply) = Function::new(ctx.clone(), String::new) {
         let _ = context.set("reply", reply);
      }
      let id = sticker_id.to_string();
      for (plugin, handler) in handlers {
         restart_budget(&ctx);
         match handler
            .call::<_, Value<'_>>((id.as_str(), context.clone()))
            .catch(&ctx)
         {
            Ok(taken) if taken.as_bool() == Some(true) => return true,
            Ok(_) => {},
            Err(err) => log::error!("[{plugin}] onStickerPick: {err}"),
         }
      }
      false
   })
}

/// `phoenix.ui.hideCount`, until the returned remover runs.
fn hide_count<'js>(ctx: &Ctx<'js>, plugin: &str, name: &str) -> rquickjs::Result<Function<'js>> {
   let count = name.parse::<Count>().map_err(|()| {
      Exception::throw_type(
         ctx,
         &format!("unknown count {name:?}, expected \"friendRequests\" or \"messageRequests\""),
      )
   })?;
   hold_handle(ctx, plugin, Hold::HiddenCount(count))
}

/// `phoenix.ui.disableCallIdle`, until the returned remover runs.
fn disable_call_idle<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   name: &str,
) -> rquickjs::Result<Function<'js>> {
   let timer = name.parse::<Timer>().map_err(|()| {
      Exception::throw_type(
         ctx,
         &format!("unknown call idle timer {name:?}, expected \"dmCall\" or \"guildAfk\""),
      )
   })?;
   hold_handle(ctx, plugin, Hold::CallIdleOff(timer))
}

/// `phoenix.ui.alwaysTrust`, until the returned remover runs.
fn always_trust<'js>(ctx: &Ctx<'js>, plugin: &str, name: &str) -> rquickjs::Result<Function<'js>> {
   let trust = name.parse::<crate::always_trust::Trust>().map_err(|()| {
      Exception::throw_type(
         ctx,
         &format!("unknown link check {name:?}, expected \"domain\" or \"file\""),
      )
   })?;
   hold_handle(ctx, plugin, Hold::AlwaysTrust(trust))
}

pub fn on_send<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   function: Function<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

   let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
   let registry = ctx
      .userdata::<Registry<'js>>()
      .ok_or_else(|| Exception::throw_internal(ctx, "no registry"))?;
   registry
      .interceptors
      .borrow_mut()
      .push((id, plugin.to_owned(), function));
   drop(registry);
   Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(registry) = ctx.userdata::<Registry<'js>>() {
         registry
            .interceptors
            .borrow_mut()
            .retain(|(existing, ..)| *existing != id);
      }
   })
}
