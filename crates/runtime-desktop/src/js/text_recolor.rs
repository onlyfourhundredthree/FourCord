//! `phoenix.ui.addTextRecolor`: text painted under a matching element ID takes
//! a color per the number ending that ID, through
//! [`crate::elements::recolor`].

use phoenix_runtime::js::granted;
use rquickjs::{
   Ctx,
   Exception,
   Function,
   Object,
   Value,
};

use crate::elements::recolor::{
   self,
   Inner,
   Match,
};

/// A `NodeMatch`: a string is an exact ID.
fn node_match<'js>(ctx: &Ctx<'js>, value: &Value<'js>, what: &str) -> rquickjs::Result<Match> {
   if let Some(text) = value.as_string() {
      return Ok(Match::Exact(text.to_string()?.into_bytes().into()));
   }
   if let Some(object) = value.as_object() {
      if let Some(exact) = object.get::<_, Option<String>>("exact")? {
         return Ok(Match::Exact(exact.into_bytes().into()));
      }
      if let Some(prefix) = object.get::<_, Option<String>>("prefix")?
         && !prefix.is_empty()
      {
         return Ok(Match::Prefix(prefix.into_bytes().into()));
      }
   }
   Err(Exception::throw_type(
      ctx,
      &format!("addTextRecolor: {what} must be a string, {{ exact }} or {{ prefix }}"),
   ))
}

/// A color in `set`'s table: a number, or `{ primary, secondary }`, whose
/// `primary` alone is drawn for now.
fn color_of(value: &Value<'_>) -> Option<u32> {
   let number = |value: &Value<'_>| value.as_number().filter(|n| n.is_finite() && *n >= 0.0);
   let number = number(value).or_else(|| {
      let primary = value.as_object()?.get::<_, Value<'_>>("primary").ok()?;
      number(&primary)
   })?;
   // A 32-bit ARGB, its fraction dropped.
   #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
   let argb = number.min(f64::from(u32::MAX)) as u32;
   Some(argb)
}

/// The handle a plugin keeps: `set`, `clear` and `remove`, all doing nothing
/// where text cannot be recolored.
fn handle<'js>(ctx: &Ctx<'js>, id: Option<u64>) -> rquickjs::Result<Object<'js>> {
   let handle = Object::new(ctx.clone())?;
   handle.set(
      "set",
      Function::new(ctx.clone(), move |colors: Value<'js>| {
         let (Some(id), Some(colors)) = (id, colors.as_object()) else {
            return;
         };
         let table = colors.props::<String, Value<'js>>().filter_map(|entry| {
            let (key, value) = entry.ok()?;
            Some((key.parse::<u64>().ok()?, color_of(&value)?))
         });
         recolor::set(id, table.collect::<Vec<_>>());
      })?,
   )?;
   handle.set(
      "clear",
      Function::new(ctx.clone(), move || {
         if let Some(id) = id {
            recolor::set(id, []);
         }
      })?,
   )?;
   handle.set(
      "remove",
      Function::new(ctx.clone(), move || {
         if let Some(id) = id {
            recolor::remove(id);
         }
      })?,
   )?;
   Ok(handle)
}

/// `phoenix.ui.addTextRecolor(options)`.
pub fn add<'js>(ctx: &Ctx<'js>, plugin: &str, options: &Object<'js>) -> rquickjs::Result<Object<'js>> {
   let matcher = node_match(ctx, &options.get::<_, Value<'js>>("match")?, "match")?;
   let id = options.get::<_, Option<String>>("id")?;
   if id.as_deref().is_some_and(|id| id != "suffix") {
      return Err(Exception::throw_type(ctx, "addTextRecolor: id must be \"suffix\""));
   }
   let inner = options.get::<_, Value<'js>>("inner")?;
   let inner = match inner.as_string().map(rquickjs::String::to_string).transpose()?.as_deref() {
      _ if inner.is_undefined() || inner.is_null() => Inner::Own,
      Some("own") => Inner::Own,
      Some("any") => Inner::Any,
      _ => Inner::Named(node_match(ctx, &inner, "inner")?),
   };
   let dead = if granted(ctx, plugin).is_none() {
      Some("the plugin is not loaded")
   } else if !crate::elements::found() {
      Some("the element hooks were not found on this build")
   } else {
      None
   };
   if let Some(why) = dead {
      log::warn!("text recolor: {plugin}'s recolor does nothing: {why}");
      return handle(ctx, None);
   }
   handle(ctx, Some(recolor::add(plugin, matcher, inner)))
}
