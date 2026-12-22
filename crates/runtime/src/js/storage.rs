//! `phoenix.storage`, a JSON object per plugin on disk, and `phoenix.stores`,
//! read-only SQL over Phoenix's cache.

use std::{
   collections::BTreeMap,
   fs,
   io::ErrorKind,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Mutex,
      PoisonError,
   },
};

use rquickjs::{
   Ctx,
   Exception,
   Function,
   Object,
   Value,
   function::Rest,
};

use crate::{
   atomic_file,
   io_error,
   js::{
      background::{
         Settlement,
         in_background,
      },
      state,
      throw,
   },
   store,
};

/// Each plugin's storage file, for [`flush`].
static FILES: Mutex<BTreeMap<String, PathBuf>> = Mutex::new(BTreeMap::new());

/// Writes `plugin`'s queued storage now, on the caller.
pub fn flush(plugin: &str) {
   let path = FILES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get(plugin)
      .cloned();
   if let Some(path) = path {
      atomic_file::flush(&path);
   }
}

/// A JSON object per plugin, loaded once. Each change is serialized at once,
/// so a value JSON can't hold throws, and written behind the caller.
pub fn storage<'js>(ctx: &Ctx<'js>, plugin: &str) -> rquickjs::Result<Object<'js>> {
   storage_at(ctx, plugin, state().storage_path(plugin))
}

fn storage_at<'js>(ctx: &Ctx<'js>, plugin: &str, path: PathBuf) -> rquickjs::Result<Object<'js>> {
   // A write the last copy of the plugin queued lands before this reads.
   atomic_file::flush(&path);
   FILES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(plugin.to_owned(), path.clone());
   let text = match fs::read_to_string(&path) {
      Ok(text) => text,
      Err(err) if err.kind() == ErrorKind::NotFound => "{}".to_owned(),
      Err(err) => return Err(throw(ctx, &io_error(&path)(err))),
   };
   let store = ctx.json_parse(text)?.into_object().ok_or_else(|| {
      Exception::throw_type(ctx, &format!("{} is not a JSON object", path.display()))
   })?;

   let storage = Object::new(ctx.clone())?;
   let read = store.clone();
   storage.set(
      "get",
      Function::new(ctx.clone(), move |key: String| {
         read.get::<_, Value<'js>>(key)
      })?,
   )?;
   let (write, file, owner) = (store.clone(), path.clone(), plugin.to_owned());
   storage.set(
      "set",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, key: String, value: Value<'js>| {
            let _span = crate::perf::plugin(&owner, "storage.set", "");
            let previous = write.get::<_, Value<'js>>(key.as_str())?;
            let existed = write.contains_key(key.as_str())?;
            write.set(key.as_str(), value)?;
            if let Err(err) = persist(&ctx, &write, &file) {
               if existed {
                  write.set(key.as_str(), previous)?;
               } else {
                  write.remove(key.as_str())?;
               }
               return Err(err);
            }
            Ok(())
         },
      )?,
   )?;
   let (write, file, owner) = (store.clone(), path, plugin.to_owned());
   storage.set(
      "delete",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, key: String| {
         let _span = crate::perf::plugin(&owner, "storage.delete", "");
         if !write.contains_key(key.as_str())? {
            return Ok(());
         }
         let previous = write.get::<_, Value<'js>>(key.as_str())?;
         write.remove(key.as_str())?;
         if let Err(err) = persist(&ctx, &write, &file) {
            write.set(key.as_str(), previous)?;
            return Err(err);
         }
         Ok(())
      })?,
   )?;
   storage.set(
      "keys",
      Function::new(ctx.clone(), move || {
         store.keys::<String>().collect::<rquickjs::Result<Vec<_>>>()
      })?,
   )?;
   Ok(storage)
}

/// Serializes `store` here, where its values live, and queues the file write
/// for the writer thread.
fn persist<'js>(ctx: &Ctx<'js>, store: &Object<'js>, path: &Path) -> rquickjs::Result<()> {
   let json = ctx
      .json_stringify(store.clone())?
      .ok_or_else(|| Exception::throw_type(ctx, "storage must serialize to JSON"))?
      .to_string()?;
   atomic_file::write_behind(path, json.into_bytes());
   Ok(())
}

/// `phoenix.stores`, read-only SQL over Phoenix's cache, and `message(channelId,
/// id)`, which answers at once from the live row or the cache.
pub fn stores_object<'js>(ctx: &Ctx<'js>, plugin: &str) -> rquickjs::Result<Object<'js>> {
   let stores = Object::new(ctx.clone())?;
   let owner = plugin.to_owned();
   stores.set(
      "sql",
      Function::new(
         ctx.clone(),
         move |ctx: Ctx<'js>, sql: String, args: Rest<Value<'js>>| {
            let args = args
               .0
               .into_iter()
               .map(|arg| {
                  if let Some(text) = arg.as_string() {
                     return text.to_string();
                  }
                  ctx.json_stringify(arg)?
                     .map_or_else(|| Ok("null".to_owned()), |json| json.to_string())
               })
               .collect::<rquickjs::Result<Vec<String>>>()?;
            let files = state().files_dir();
            in_background(&ctx, &owner, move || {
               // Serialized here, so settling on the engine only parses.
               Settlement::Json(
                  store::database(&files)
                     .and_then(|db| store::query(&db, &sql, &args))
                     .and_then(|rows| {
                        serde_json::to_string(&rows)
                           .map(Some)
                           .map_err(|err| store::StoreError::Backend(Box::new(err)))
                     }),
               )
            })
         },
      )?,
   )?;
   stores.set(
      "message",
      Function::new(
         ctx.clone(),
         |ctx: Ctx<'js>, channel: Value<'js>, id: Value<'js>| -> rquickjs::Result<Value<'js>> {
            let Some(id) = snowflake(&id) else {
               return Ok(Value::new_null(ctx));
            };
            let channel = snowflake(&channel);
            match find_message(channel, id) {
               Some(json) => ctx.json_parse(json),
               None => Ok(Value::new_null(ctx)),
            }
         },
      )?,
   )?;
   Ok(stores)
}

/// An id as a number, from the string a snowflake travels as in JS.
fn snowflake(value: &Value<'_>) -> Option<u64> {
   let text = value.as_string()?.to_string().ok()?;
   text.parse().ok().filter(|id| *id != 0)
}

/// Message `id` as JSON, now: the live row the client last drew, else what
/// Phoenix already wrote to its cache. `channel` narrows the cache lookup.
fn find_message(channel: Option<u64>, id: u64) -> Option<String> {
   let platform = crate::platform()?;
   if let Some(live) = platform.drawn_message(id) {
      return Some(live.to_string());
   }
   let database = store::database(&crate::state()?.files_dir()).ok()?;
   // Phoenix keys messages `<channel>:<message>`, each zero-padded to 20 digits.
   let rows = match channel {
      Some(channel) => {
         store::query(&database, "SELECT v FROM messages WHERE k = ?", &[format!(
            "{channel:020}:{id:020}"
         )])
      },
      None => {
         store::query(&database, "SELECT v FROM messages WHERE k LIKE ? LIMIT 1", &[
            format!("%:{id:020}"),
         ])
      },
   }
   .ok()?;
   rows.first("v")?.text().map(str::to_owned)
}

#[cfg(test)]
mod tests {
   use rquickjs::CatchResultExt;

   use super::*;
   use crate::js::Engine;

   #[test]
   fn message_lookup_answers_null_for_what_it_cannot_find() {
      let engine = Engine::new(&phoenix_sigs::registry::GatewayRegistry::default())
         .expect("engine initializes");
      engine.with(|ctx| {
         let stores = stores_object(&ctx, "stores-fixture").unwrap();
         let check = ctx
            .eval::<Function<'_>, _>(
               r#"(stores) => {
                  if (typeof stores.message !== "function") throw new Error("no stores.message");
                  for (const args of [["1", "2"], [null, "2"], ["1", "x"], [null, null], ["1", 5]]) {
                     if (stores.message(...args) !== null) throw new Error("expected null " + args);
                  }
               }"#,
            )
            .unwrap();
         check.call::<_, ()>((stores,)).catch(&ctx).unwrap();
      });
   }

   #[test]
   fn storage_reads_its_own_writes_before_the_disk_has_them() {
      let _serial = atomic_file::tests::serial();
      let path = atomic_file::tests::temp("storage-read");
      let engine = Engine::new(&phoenix_sigs::registry::GatewayRegistry::default())
         .expect("engine initializes");
      engine.with(|ctx| {
         let storage = storage_at(&ctx, "storage-read", path.clone()).unwrap();
         let check = ctx
            .eval::<Function<'_>, _>(
               r#"(storage) => {
                  for (let n = 0; n < 50; n++) storage.set("n", n);
                  storage.set("gone", 1);
                  storage.delete("gone");
                  if (storage.get("n") !== 49) throw new Error("read " + storage.get("n"));
                  if (storage.get("gone") !== undefined) throw new Error("deleted key read back");
                  if (storage.keys().join() !== "n") throw new Error("keys " + storage.keys());
                  let threw = false;
                  try { storage.set("big", 1n); } catch { threw = true; }
                  if (!threw || storage.get("big") !== undefined) throw new Error("bigint kept");
               }"#,
            )
            .unwrap();
         check.call::<_, ()>((storage,)).catch(&ctx).unwrap();
      });
      flush("storage-read");
      assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"n":49}"#);
      assert!(atomic_file::tests::writes(&path) <= 2, "the burst coalesced");
   }

   #[test]
   fn unloading_a_plugin_writes_its_storage_at_once() {
      let _serial = atomic_file::tests::serial();
      let path = atomic_file::tests::temp("storage-unload");
      let engine = Engine::new(&phoenix_sigs::registry::GatewayRegistry::default())
         .expect("engine initializes");
      engine.with(|ctx| {
         let storage = storage_at(&ctx, "storage-unload", path.clone()).unwrap();
         let set = ctx
            .eval::<Function<'_>, _>(r#"(storage) => { storage.set("a", 1); storage.set("a", 2); }"#)
            .unwrap();
         set.call::<_, ()>((storage,)).catch(&ctx).unwrap();
      });
      engine.unload("storage-unload");
      assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"a":2}"#);
      assert_eq!(atomic_file::tests::writes(&path), 1);
   }

   #[test]
   fn snowflakes_are_nonzero_strings() {
      let engine = Engine::new(&phoenix_sigs::registry::GatewayRegistry::default())
         .expect("engine initializes");
      engine.with(|ctx| {
         let read = |source: &str| snowflake(&ctx.eval::<Value<'_>, _>(source).unwrap());
         assert_eq!(read(r#""1234567890123456789""#), Some(1_234_567_890_123_456_789));
         assert_eq!(read(r#""0""#), None);
         assert_eq!(read(r#""abc""#), None);
         assert_eq!(read("null"), None);
         assert_eq!(read("12"), None);
      });
   }
}
