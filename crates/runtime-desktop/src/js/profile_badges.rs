//! `phoenix.ui.setProfileBadges`: badges a plugin adds to a user's profile.
//!
//! An icon is an `https` address, which Discord's media fetch is sent to as it
//! is, or an SVG with a colour, painted by [`crate::badge_art`]. Either becomes
//! the icon name Discord builds its badge address from, and the badges wait in
//! [`phoenix_runtime::plugin_badges`] for the profile response.

use std::fmt::Write as _;

use phoenix_runtime::plugin_badges::{
   self,
   PluginBadge,
};
use rquickjs::{
   Ctx,
   Exception,
   Object,
   Value,
};

/// What an SVG without a colour is painted in.
const DEFAULT_COLOR: u32 = 0xffff_ffff;

/// The `https` address `url` as an icon name.
fn icon_of_url(url: &str) -> Option<String> {
   if !url.starts_with("https://") || url.len() > 400 {
      return None;
   }
   let mut name = String::from("phx_u_");
   for byte in url.bytes() {
      let _ = write!(name, "{byte:02x}");
   }
   Some(name)
}

/// The icon name of a badge's `icon`. A picture from a host the plugin may not
/// load images from is no icon.
fn icon_of<'js>(ctx: &Ctx<'js>, plugin: &str, icon: &Value<'js>) -> rquickjs::Result<Option<String>> {
   let allowed = |url: &str| phoenix_runtime::js::image_allowed(ctx, plugin, url);
   if let Some(url) = icon.as_string() {
      let url = url.to_string()?;
      return Ok(icon_of_url(&url).filter(|_| allowed(&url)));
   }
   let Some(object) = icon.as_object() else {
      return Ok(None);
   };
   if let Some(svg) = object.get::<_, Option<String>>("svg")? {
      let color = object
         .get::<_, Option<f64>>("color")?
         .map_or(DEFAULT_COLOR, |color| color as u32);
      return Ok(crate::badge_art::register(&svg, color).map(|token| format!("phx_s_{token}")));
   }
   Ok(object
      .get::<_, Option<String>>("uri")?
      .filter(|uri| allowed(uri))
      .and_then(|uri| icon_of_url(&uri)))
}

fn badge_of<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   object: &Object<'js>,
) -> rquickjs::Result<Option<PluginBadge>> {
   let icon = object.get::<_, Value<'js>>("icon")?;
   let Some(icon) = icon_of(ctx, plugin, &icon)? else {
      return Ok(None);
   };
   Ok(Some(PluginBadge {
      id: object.get("id")?,
      description: object.get("description")?,
      icon,
      link: object.get::<_, Option<String>>("link")?,
   }))
}

/// Gives `user` `badges` from `plugin`, none of them what it gave before. A
/// `null` or empty list takes them away.
pub fn set<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   user: &str,
   badges: Value<'js>,
) -> rquickjs::Result<()> {
   let user = user
      .parse::<u64>()
      .ok()
      .filter(|id| *id != 0)
      .ok_or_else(|| Exception::throw_type(ctx, "setProfileBadges needs a user id"))?;
   let mut list = Vec::new();
   if let Some(array) = badges.as_array() {
      for item in array.iter::<Object<'js>>() {
         match badge_of(ctx, plugin, &item?) {
            Ok(Some(badge)) => list.push(badge),
            Ok(None) => log::warn!("[{plugin}] setProfileBadges: a badge's icon can't be drawn"),
            Err(err) => return Err(err),
         }
      }
   } else if !badges.is_null() && !badges.is_undefined() {
      return Err(Exception::throw_type(ctx, "setProfileBadges takes an array of badges or null"));
   }
   plugin_badges::set(plugin, user, list);
   Ok(())
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn an_https_address_becomes_the_icon_name_the_fetch_hook_reads() {
      let name = icon_of_url("https://a.b/c.png").unwrap();
      assert_eq!(name, "phx_u_68747470733a2f2f612e622f632e706e67");
      assert_eq!(
         phoenix_runtime::permissions::badge_target(&name["phx_u_".len()..]).as_deref(),
         Some("https://a.b/c.png")
      );
      assert!(icon_of_url("http://a.b/c.png").is_none());
   }
}
