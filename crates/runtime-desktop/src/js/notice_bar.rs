//! `phoenix.ui.showNotice`: the plugin side of [`crate::notice_bar`].

use rquickjs::{
   CatchResultExt,
   Ctx,
   Exception,
   Function,
   Object,
   Value,
};

use crate::{
   js::Desktop,
   notice_bar::{
      self,
      Color,
   },
};

/// What a bar's plugin hears of it.
pub struct BarCallbacks<'js> {
   pub plugin:   String,
   /// Runs when the button is pressed.
   pub on_press: Option<Function<'js>>,
   /// Runs when the bar is closed with its cross.
   pub on_close: Option<Function<'js>>,
}

/// Shows a bar and returns the function that takes it away again.
pub fn show<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   let message = options.get::<_, String>("message")?;
   if message.trim().is_empty() {
      return Err(Exception::throw_type(ctx, "showNotice needs a message"));
   }
   let color = match options.get::<_, Option<String>>("color")? {
      Some(name) => Color::parse(&name).ok_or_else(|| {
         Exception::throw_type(
            ctx,
            "showNotice color is brand, info, positive, warning or danger",
         )
      })?,
      None => Color::Warning,
   };
   let on_press = options.get::<_, Option<Function<'js>>>("onPress")?;
   let on_close = options.get::<_, Option<Function<'js>>>("onClose")?;
   // A press needs a button to press.
   let button = options
      .get::<_, Option<String>>("buttonText")?
      .or_else(|| on_press.is_some().then(|| "OK".to_owned()))
      .filter(|label| !label.trim().is_empty());
   let Some(id) = notice_bar::show(plugin, &message, color, button) else {
      return Function::new(ctx.clone(), || {});
   };
   log::info!("[notice] {plugin}: {message}");
   if (on_press.is_some() || on_close.is_some())
      && let Some(registry) = ctx.userdata::<Desktop<'js>>()
   {
      let mut bars = registry.notice_bars.borrow_mut();
      bars.retain(|bar, _| notice_bar::is_shown(*bar));
      bars.insert(id, BarCallbacks {
         plugin: plugin.to_owned(),
         on_press,
         on_close,
      });
   }
   Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if notice_bar::dismiss(id)
         && let Some(registry) = ctx.userdata::<Desktop<'js>>()
      {
         registry.notice_bars.borrow_mut().remove(&id);
      }
   })
}

/// Runs bar `id`'s `onPress`, after its button was pressed.
pub fn press(id: u64) {
   run(id, |callbacks| callbacks.on_press, "showNotice onPress");
}

/// Runs bar `id`'s `onClose`, after its cross was pressed.
pub fn closed(id: u64) {
   run(id, |callbacks| callbacks.on_close, "showNotice onClose");
}

fn run(id: u64, pick: impl FnOnce(BarCallbacks<'_>) -> Option<Function<'_>>, what: &str) {
   let Some(engine) = phoenix_runtime::engine() else {
      return;
   };
   engine.with(|ctx| {
      let Some(callbacks) = ctx
         .userdata::<Desktop<'_>>()
         .and_then(|registry| registry.notice_bars.borrow_mut().remove(&id))
      else {
         return;
      };
      let plugin = callbacks.plugin.clone();
      if let Some(function) = pick(callbacks)
         && let Err(err) = function.call::<_, Value<'_>>(()).catch(&ctx)
      {
         log::error!("[{plugin}] {what}: {err}");
      }
   });
}
