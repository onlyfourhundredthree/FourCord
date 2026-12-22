//! `phoenix.ui.onComposerChange`, which tells a plugin what the message box
//! holds as the user types, and `phoenix.ui.addComposerLabel`, which draws a
//! plugin's text in the box's bottom right corner.

use std::sync::atomic::{
   AtomicU64,
   Ordering,
};

use phoenix_runtime::js::{
   Engine,
   granted,
};
use rquickjs::{
   Array,
   CatchResultExt,
   Ctx,
   Function,
   Object,
   Value,
};

use crate::{
   composer::watch::{
      self,
      Label,
      Part,
      Snapshot,
   },
   js::Desktop,
};

/// The color of a label part without one of its own, Discord's muted text.
const DEFAULT_COLOR: u32 = 0xffb5_bac1;

fn noop<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Function<'js>> {
   let remove = Function::new(ctx.clone(), || {})?;
   remove.set("update", Function::new(ctx.clone(), || {})?)?;
   Ok(remove)
}

/// Adds `onComposerChange` and `addComposerLabel` to `phoenix.ui` where this
/// build can read and draw in the message box.
pub fn install<'js>(ctx: &Ctx<'js>, plugin: &str, ui: &Object<'js>) -> rquickjs::Result<()> {
   if watch::readable() {
      let owner = plugin.to_owned();
      ui.set(
         "onComposerChange",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>, handler: Function<'js>| {
            on_change(&ctx, &owner, handler)
         })?,
      )?;
   }
   if crate::composer::buttons::ids_hooked() {
      let owner = plugin.to_owned();
      ui.set(
         "addComposerLabel",
         Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
            add_label(&ctx, &owner, &options)
         })?,
      )?;
   }
   Ok(())
}

fn on_change<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   handler: Function<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT: AtomicU64 = AtomicU64::new(1);

   // A promise job of an unloaded plugin can still get here.
   if granted(ctx, plugin).is_none() {
      return noop(ctx);
   }
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return noop(ctx);
   };
   let id = NEXT.fetch_add(1, Ordering::Relaxed);
   let mut list = registry.composer_watchers.borrow_mut();
   list.push((id, plugin.to_owned(), handler));
   watch::set_watching(list.len());
   drop(list);
   drop(registry);
   // The handler hears of the box as it is now once the plugin has loaded.
   watch::replay();
   Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
         let mut list = registry.composer_watchers.borrow_mut();
         list.retain(|(held, ..)| *held != id);
         watch::set_watching(list.len());
      }
   })
}

fn state<'js>(ctx: &Ctx<'js>, snapshot: &Snapshot) -> rquickjs::Result<Object<'js>> {
   let arg = Object::new(ctx.clone())?;
   arg.set("channelId", snapshot.channel.to_string())?;
   arg.set("text", snapshot.text.as_str())?;
   #[expect(clippy::cast_precision_loss, reason = "offsets in a message")]
   {
      arg.set("selectionStart", snapshot.start as f64)?;
      arg.set("selectionEnd", snapshot.end as f64)?;
   }
   arg.set("focused", snapshot.focused)?;
   Ok(arg)
}

/// Runs every `onComposerChange` handler with the message box's `snapshot`.
pub fn dispatch(engine: &Engine, snapshot: &Snapshot) {
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      let handlers = registry
         .composer_watchers
         .borrow()
         .iter()
         .map(|(_, plugin, handler)| (plugin.clone(), handler.clone()))
         .collect::<Vec<_>>();
      drop(registry);
      for (plugin, handler) in handlers {
         let _span = phoenix_runtime::perf::plugin(&plugin, "onComposerChange", "");
         let Ok(arg) = state(&ctx, snapshot) else {
            continue;
         };
         if let Err(err) = handler.call::<_, Value<'_>>((arg,)).catch(&ctx) {
            log::error!("[{plugin}] onComposerChange: {err}");
         }
      }
   });
}

/// The `parts` of a label's options or patch.
fn read_parts<'js>(options: &Object<'js>) -> rquickjs::Result<Vec<Part>> {
   let mut parts = Vec::new();
   if let Some(list) = options.get::<_, Option<Array<'js>>>("parts")? {
      for part in list.iter::<Object<'js>>() {
         let part = part?;
         parts.push(Part {
            text:  part.get::<_, String>("text")?,
            color: part
               .get::<_, Option<u32>>("color")?
               .unwrap_or(DEFAULT_COLOR),
         });
      }
   }
   Ok(parts)
}

fn add_label<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Function<'js>> {
   static NEXT: AtomicU64 = AtomicU64::new(1);

   let parts = read_parts(options)?;
   if granted(ctx, plugin).is_none() {
      return noop(ctx);
   }
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return noop(ctx);
   };
   let id = NEXT.fetch_add(1, Ordering::Relaxed);
   registry
      .composer_labels
      .borrow_mut()
      .push((id, plugin.to_owned()));
   drop(registry);
   show(id, parts);

   let remove = Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
      if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
         registry
            .composer_labels
            .borrow_mut()
            .retain(|(held, _)| *held != id);
      }
      watch::remove_labels(&[id]);
   })?;
   remove.set(
      "update",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, patch: Object<'js>| -> rquickjs::Result<()> {
            // Reading the patch runs its getters, which can remove this label,
            // so it is read in full before the registry is looked at.
            let parts = read_parts(&patch)?;
            let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
               return Ok(());
            };
            // A removed label stays removed.
            let live = registry
               .composer_labels
               .borrow()
               .iter()
               .any(|(held, _)| *held == id);
            drop(registry);
            if live {
               show(id, parts);
            }
            Ok(())
         },
      )?,
   )?;
   Ok(remove)
}

/// Draws label `id`, or stops drawing it while it has no text.
fn show(id: u64, parts: Vec<Part>) {
   if parts.iter().all(|part| part.text.is_empty()) {
      watch::remove_labels(&[id]);
   } else {
      watch::set_label(Label { id, parts });
   }
}

/// Drops the handlers and labels `plugin` added.
pub fn unload(registry: &Desktop<'_>, plugin: &str) {
   let mut watchers = registry.composer_watchers.borrow_mut();
   let before = watchers.len();
   watchers.retain(|(_, owner, _)| owner != plugin);
   if watchers.len() != before {
      watch::set_watching(watchers.len());
   }
   drop(watchers);
   let mut gone = Vec::new();
   registry
      .composer_labels
      .borrow_mut()
      .retain(|&(id, ref owner)| {
         let held = owner == plugin;
         if held {
            gone.push(id);
         }
         !held
      });
   if !gone.is_empty() {
      watch::remove_labels(&gone);
   }
}
