//! `phoenix.gifPicker`: GIF picker behaviors plugins hold on.

#[cfg(x86_desktop)] use rquickjs::Function;
use rquickjs::{
   Ctx,
   Object,
};

#[cfg(x86_desktop)]
use crate::holds::{
   self,
   Hold,
};

/// `phoenix.gifPicker`, with each method absent where this build lacks it.
pub fn object<'js>(ctx: &Ctx<'js>, plugin: &str) -> rquickjs::Result<Object<'js>> {
   let object = Object::new(ctx.clone())?;
   #[cfg(x86_desktop)]
   if crate::gif_favorites::ready() {
      let owner = plugin.to_owned();
      object.set(
         "openFavoritesFirst",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            hold(&ctx, &owner, Hold::GifFavoritesFirst)
         })?,
      )?;
   }
   #[cfg(not(x86_desktop))]
   let _ = plugin;
   Ok(object)
}

/// A remover for `hold`, or one that does nothing where this build lacks it.
#[cfg(x86_desktop)]
fn hold<'js>(ctx: &Ctx<'js>, plugin: &str, hold: Hold) -> rquickjs::Result<Function<'js>> {
   let Some(id) = holds::take(plugin, hold) else {
      return Function::new(ctx.clone(), || {});
   };
   Function::new(ctx.clone(), move || holds::release(id))
}
