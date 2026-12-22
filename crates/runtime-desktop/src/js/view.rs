//! `phoenix.ui.openView`: a native dialog drawing a plugin's node tree, the
//! same tree wasm plugins build their pages from (`PageNode`), with each
//! node's `onPress`, `onChange` and `onContextMenu` run in the plugin.

use std::{
   collections::HashMap,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      PoisonError,
      atomic::{
         AtomicU64,
         Ordering,
      },
   },
};

use phoenix_runtime::{
   Align,
   ButtonStyle,
   DialogSize,
   DialogSpec,
   PageEvent,
   PageKind,
   PageNode,
   PageSpec,
   SelectEntry,
   Space,
   TextStyle,
};
use rquickjs::{
   Array,
   Ctx,
   Exception,
   Function,
   Object,
   Value,
   prelude::IntoArgs,
};

use phoenix_runtime::js::granted;

use super::Desktop;
use crate::modal;

/// What one node of an open view runs.
pub struct ViewHandler<'js> {
   pub view:       u64,
   pub plugin:     String,
   pub key:        u32,
   pub on_press:   Option<Function<'js>>,
   pub on_change:  Option<Function<'js>>,
   pub on_context: Option<Function<'js>>,
   /// A slider, whose changes are numbers.
   pub numeric:    bool,
}

/// An open view: its plugin and `onClose`.
pub struct OpenView<'js> {
   pub id:       u64,
   pub plugin:   String,
   pub on_close: Option<Function<'js>>,
}

/// Views on screen: the modal page showing each.
static SHOWN: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// View ids start past where wasm page ids reach, as the modal keys its
/// elements by a page id's low half.
static NEXT_VIEW: AtomicU64 = AtomicU64::new(0x8000_0000);

/// Most nodes one view may hold.
const MOST_NODES: u32 = 4000;

/// A tree read from the plugin: its nodes, and the handlers by node key.
struct Read<'js> {
   view:     u64,
   next:     u32,
   handlers: Vec<ViewHandler<'js>>,
}

fn space(name: Option<&str>) -> Space {
   match name {
      Some("none") => Space::None,
      Some("xs") => Space::Xs,
      Some("md") => Space::Md,
      Some("lg") => Space::Lg,
      Some("xl") => Space::Xl,
      _ => Space::Sm,
   }
}

fn align(name: Option<&str>) -> Align {
   match name {
      Some("center") => Align::Center,
      Some("end") => Align::End,
      Some("stretch") => Align::Stretch,
      _ => Align::Start,
   }
}

/// A 32-bit ARGB color as the tree's 0xRRGGBB.
fn rgb(object: &Object<'_>, key: &str) -> rquickjs::Result<Option<u32>> {
   Ok(object
      .get::<_, Option<f64>>(key)?
      .filter(|value| value.is_finite() && *value >= 0.0)
      .map(|value| {
         #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a non-negative color, cut to its low 24 bits"
         )]
         let value = value as u64;
         u32::try_from(value & 0x00FF_FFFF).unwrap_or(0)
      }))
}

fn number(object: &Object<'_>, key: &str, default: f32) -> rquickjs::Result<f32> {
   #[expect(clippy::cast_possible_truncation, reason = "slider values fit an f32")]
   Ok(object
      .get::<_, Option<f64>>(key)?
      .filter(|value| value.is_finite())
      .map_or(default, |value| value as f32))
}

/// A length in pixels, rounded and clamped to `0..=4096`; `None` when absent
/// or not a finite number. Read as `f64` so `-1` or `12.5` don't throw.
fn length(object: &Object<'_>, key: &str) -> rquickjs::Result<Option<u32>> {
   Ok(object.get::<_, Option<f64>>(key)?.filter(|value| value.is_finite()).map(|value| {
      #[expect(
         clippy::cast_possible_truncation,
         clippy::cast_sign_loss,
         reason = "clamped to 0..=4096 first"
      )]
      let value = value.round().clamp(0.0, 4096.0) as u32;
      value
   }))
}

fn size(object: &Object<'_>, key: &str, default: u32) -> rquickjs::Result<u32> {
   Ok(length(object, key)?.unwrap_or(default))
}

impl<'js> Read<'js> {
   /// Reads `node` and its children, giving each a key.
   #[expect(clippy::too_many_lines, reason = "one arm per node type")]
   fn node(&mut self, ctx: &Ctx<'js>, plugin: &str, node: &Object<'js>) -> rquickjs::Result<PageNode> {
      if self.next >= MOST_NODES {
         return Err(Exception::throw_range(ctx, "openView: too many nodes"));
      }
      self.next += 1;
      let key = self.next;
      let on_press = node.get::<_, Option<Function<'js>>>("onPress")?;
      let on_change = node.get::<_, Option<Function<'js>>>("onChange")?;
      let on_context = node.get::<_, Option<Function<'js>>>("onContextMenu")?;
      let kind_name = node.get::<_, Option<String>>("type")?.unwrap_or_default();
      let text = || -> rquickjs::Result<String> {
         Ok(node.get::<_, Option<String>>("text")?.unwrap_or_default())
      };
      let label = || -> rquickjs::Result<String> {
         Ok(node.get::<_, Option<String>>("label")?.unwrap_or_default())
      };
      let entries = || -> rquickjs::Result<Vec<SelectEntry>> {
         let mut out = Vec::new();
         if let Some(list) = node.get::<_, Option<Array<'js>>>("options")? {
            for option in list.iter::<Object<'js>>() {
               let option = option?;
               let value = option.get::<_, Option<String>>("value")?.unwrap_or_default();
               out.push(SelectEntry {
                  label: option.get::<_, Option<String>>("label")?.unwrap_or_else(|| value.clone()),
                  value,
               });
            }
         }
         Ok(out)
      };
      let kind = match kind_name.as_str() {
         "row" => PageKind::Row {
            gap:   space(node.get::<_, Option<String>>("gap")?.as_deref()),
            align: align(Some(node.get::<_, Option<String>>("align")?.as_deref().unwrap_or("center"))),
            wrap:  node.get::<_, Option<bool>>("wrap")?.unwrap_or(false),
         },
         "column" => PageKind::Column {
            gap:   space(node.get::<_, Option<String>>("gap")?.as_deref()),
            align: align(Some(node.get::<_, Option<String>>("align")?.as_deref().unwrap_or("stretch"))),
         },
         "text" => PageKind::Text {
            text:  text()?,
            style: match node.get::<_, Option<String>>("style")?.as_deref() {
               Some("muted") => TextStyle::Muted,
               Some("heading") => TextStyle::Heading,
               Some("label") => TextStyle::Label,
               Some("code") => TextStyle::Code { highlight: false },
               _ => TextStyle::Body,
            },
            color: rgb(node, "color")?,
         },
         "button" => PageKind::Button {
            label:    label()?,
            icon:     None,
            style:    match node.get::<_, Option<String>>("style")?.as_deref() {
               Some("primary") => ButtonStyle::Primary,
               Some("danger") => ButtonStyle::Danger,
               Some("ghost") => ButtonStyle::Ghost,
               _ => ButtonStyle::Secondary,
            },
            active:   node.get::<_, Option<bool>>("active")?.unwrap_or(false),
            disabled: node.get::<_, Option<bool>>("disabled")?.unwrap_or(false),
         },
         "image" => {
            let url = node.get::<_, Option<String>>("url")?.unwrap_or_default();
            if phoenix_runtime::js::image_allowed(ctx, plugin, &url) {
               PageKind::Image {
                  url,
                  width: size(node, "width", 64)?,
                  height: size(node, "height", 64)?,
               }
            } else {
               PageKind::Text {
                  text:  String::new(),
                  style: TextStyle::Body,
                  color: None,
               }
            }
         },
         "scroll" => PageKind::Scroll {
            max_height: length(node, "maxHeight")?,
            columns:    1,
         },
         "slider" => PageKind::Slider {
            min:   number(node, "min", 0.0)?,
            max:   number(node, "max", 100.0)?,
            step:  number(node, "step", 1.0)?,
            value: number(node, "value", 0.0)?,
            marks: Vec::new(),
         },
         "divider" => PageKind::Divider,
         "select" => PageKind::Select {
            entries:  entries()?,
            selected: node.get::<_, Option<String>>("value")?,
         },
         "toggle" => PageKind::Toggle {
            label: label()?,
            on:    node.get::<_, Option<bool>>("value")?.unwrap_or(false),
         },
         "input" => PageKind::Input {
            text:        text()?,
            placeholder: node.get::<_, Option<String>>("placeholder")?.unwrap_or_default(),
            search:      false,
            multiline:   node.get::<_, Option<bool>>("multiline")?.unwrap_or(false),
         },
         "badge" => PageKind::Badge {
            text:  text()?,
            color: rgb(node, "color")?,
         },
         "box" => PageKind::Area {
            background: rgb(node, "background")?,
            pressable:  on_press.is_some() || on_context.is_some(),
         },
         other => {
            return Err(Exception::throw_type(
               ctx,
               &format!("openView: unknown node type {other:?}"),
            ));
         },
      };
      let mut children = Vec::new();
      if let Some(list) = node.get::<_, Option<Array<'js>>>("children")? {
         for child in list.iter::<Value<'js>>() {
            let child = child?;
            if let Some(child) = child.as_object() {
               children.push(self.node(ctx, plugin, child)?);
            }
         }
      }
      if on_press.is_some() || on_change.is_some() || on_context.is_some() {
         self.handlers.push(ViewHandler {
            view: self.view,
            plugin: plugin.to_owned(),
            key,
            on_press,
            on_change,
            on_context,
            numeric: kind_name == "slider",
         });
      }
      Ok(PageNode {
         key,
         kind,
         children,
      })
   }
}

/// What `openView`'s options say besides the root, read once when the view
/// opens. Plain data, so `update` holds no JS value: a captured options
/// object would close a cycle (handle, `update`, options, a handler, handle)
/// that the `QuickJS` GC can't see into, leaking it.
struct Frame {
   title:        String,
   subtitle:     Option<String>,
   size:         Option<DialogSize>,
   footer:       Option<PageNode>,
   /// Keys `1..=footer_nodes` are the footer's; the root's follow.
   footer_nodes: u32,
}

impl Frame {
   /// Reads `options` for view `id`, with the footer's handlers.
   fn read<'js>(
      ctx: &Ctx<'js>,
      plugin: &str,
      id: u64,
      options: &Object<'js>,
   ) -> rquickjs::Result<(Self, Vec<ViewHandler<'js>>)> {
      let mut read = Read {
         view:     id,
         next:     0,
         handlers: Vec::new(),
      };
      let footer = match options.get::<_, Option<Object<'js>>>("footer")? {
         Some(footer) => Some(read.node(ctx, plugin, &footer)?),
         None => None,
      };
      let size = match options.get::<_, Option<String>>("size")?.as_deref() {
         Some("small") => Some(DialogSize::Small),
         Some("large") => Some(DialogSize::Large),
         Some("medium") => Some(DialogSize::Medium),
         _ => None,
      };
      let frame = Self {
         title: options.get::<_, Option<String>>("title")?.unwrap_or_else(|| "4Cord".to_owned()),
         subtitle: options.get::<_, Option<String>>("subtitle")?,
         size,
         footer,
         footer_nodes: read.next,
      };
      Ok((frame, read.handlers))
   }
}

/// The page `frame` and `root` describe for view `id`, and the root's
/// handlers.
fn read_view<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   id: u64,
   frame: &Frame,
   root: &Object<'js>,
) -> rquickjs::Result<(PageSpec, Vec<ViewHandler<'js>>)> {
   let mut read = Read {
      view:     id,
      next:     frame.footer_nodes,
      handlers: Vec::new(),
   };
   let root = read.node(ctx, plugin, root)?;
   let footer = frame.footer.clone();
   let dialog = (frame.size.is_some() || frame.subtitle.is_some() || footer.is_some()).then(|| {
      DialogSpec {
         subtitle: frame.subtitle.clone(),
         size: frame.size.unwrap_or(DialogSize::Medium),
         footer,
      }
   });
   let page = PageSpec {
      title: frame.title.clone(),
      root,
      dialog,
   };
   Ok((page, read.handlers))
}

/// Hands what the user did on view `id` to its plugin, from a page worker.
fn deliver(id: u64, event: PageEvent) {
   let Some(engine) = phoenix_runtime::engine() else {
      return;
   };
   engine.with(|ctx| {
      let Some(registry) = ctx.userdata::<Desktop<'_>>() else {
         return;
      };
      if matches!(event, PageEvent::Dismissed) {
         let on_close = {
            let mut views = registry.views.borrow_mut();
            let closed = views.iter().position(|view| view.id == id).map(|at| views.remove(at));
            registry.view_handlers.borrow_mut().retain(|handler| handler.view != id);
            closed.and_then(|view| Some((view.plugin, view.on_close?)))
         };
         drop(registry);
         if let Some((plugin, on_close)) = on_close {
            call(&ctx, &plugin, "onClose", &on_close, ());
         }
         return;
      }
      let key = match &event {
         PageEvent::Pressed(key)
         | PageEvent::Toggled(key, _)
         | PageEvent::Typed(key, _)
         | PageEvent::ContextMenu(key) => *key,
         PageEvent::Dismissed => return,
      };
      let found = registry
         .view_handlers
         .borrow()
         .iter()
         .find(|handler| handler.view == id && handler.key == key)
         .map(|handler| {
            (
               handler.plugin.clone(),
               handler.on_press.clone(),
               handler.on_change.clone(),
               handler.on_context.clone(),
               handler.numeric,
            )
         });
      drop(registry);
      let Some((plugin, on_press, on_change, on_context, numeric)) = found else {
         return;
      };
      match event {
         PageEvent::Pressed(_) => {
            if let Some(handler) = on_press {
               call(&ctx, &plugin, "onPress", &handler, ());
            }
         },
         PageEvent::ContextMenu(_) => {
            if let Some(handler) = on_context {
               call(&ctx, &plugin, "onContextMenu", &handler, ());
            }
         },
         PageEvent::Toggled(_, on) => {
            if let Some(handler) = on_change {
               call(&ctx, &plugin, "onChange", &handler, (on,));
            }
         },
         PageEvent::Typed(_, text) => {
            if let Some(handler) = on_change {
               // A slider reports its value as a decimal; hand it on as a number.
               let number = numeric.then(|| text.parse::<f64>().ok()).flatten();
               match number {
                  Some(number) => call(&ctx, &plugin, "onChange", &handler, (number,)),
                  None => call(&ctx, &plugin, "onChange", &handler, (text,)),
               }
            }
         },
         PageEvent::Dismissed => {},
      }
   });
}

fn call<'js>(ctx: &Ctx<'js>, plugin: &str, name: &str, handler: &Function<'js>, args: impl IntoArgs<'js>) {
   use rquickjs::CatchResultExt;
   let _span = phoenix_runtime::perf::plugin(plugin, "openView", name);
   if let Err(err) = handler.call::<_, Value<'js>>(args).catch(ctx) {
      log::error!("[{plugin}] openView {name}: {err}");
   }
}

/// The modal page for view `id`'s `page`, reporting to its plugin.
fn modal_page(id: u64, page: &PageSpec) -> modal::PageModalSpec {
   crate::page_modal_to(id, page, Arc::new(move |event| deliver(id, event)))
}

/// Takes view `id` off the screen and drops its handlers, without `onClose`.
fn close(registry: &Desktop<'_>, id: u64) {
   let shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
   if let Some(shown) = shown {
      modal::close_page(shown);
   }
   modal::recycle_sliders(id);
   registry.views.borrow_mut().retain(|view| view.id != id);
   registry.view_handlers.borrow_mut().retain(|handler| handler.view != id);
}

/// `phoenix.ui.openView`: opens the view and returns `{ update(root), close() }`.
pub fn open_view<'js>(
   ctx: &Ctx<'js>,
   plugin: &str,
   options: &Object<'js>,
) -> rquickjs::Result<Object<'js>> {
   if !modal::hooked() {
      return Err(Exception::throw_message(ctx, "openView: this build's dialogs were not found"));
   }
   if granted(ctx, plugin).is_none() {
      return Err(Exception::throw_message(ctx, "openView: the plugin is not running"));
   }
   let root = options
      .get::<_, Option<Object<'js>>>("root")?
      .ok_or_else(|| Exception::throw_type(ctx, "openView needs a root node"))?;
   let id = NEXT_VIEW.fetch_add(1, Ordering::Relaxed);
   let (frame, mut handlers) = Frame::read(ctx, plugin, id, options)?;
   let (page, root_handlers) = read_view(ctx, plugin, id, &frame, &root)?;
   handlers.extend(root_handlers);
   let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
      return Err(Exception::throw_message(ctx, "openView: no desktop registry"));
   };
   registry.views.borrow_mut().push(OpenView {
      id,
      plugin: plugin.to_owned(),
      on_close: options.get::<_, Option<Function<'js>>>("onClose")?,
   });
   registry.view_handlers.borrow_mut().extend(handlers);
   drop(registry);
   let dismissed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
      SHOWN.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
      modal::recycle_sliders(id);
      deliver(id, PageEvent::Dismissed);
   });
   let shown = modal::open_page_closing(modal_page(id, &page), Some(dismissed));
   SHOWN.lock().unwrap_or_else(PoisonError::into_inner).insert(id, shown);

   let handle = Object::new(ctx.clone())?;
   let owner = plugin.to_owned();
   handle.set(
      "update",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>, root: Object<'js>| -> rquickjs::Result<()> {
         let Some(shown) = SHOWN.lock().unwrap_or_else(PoisonError::into_inner).get(&id).copied()
         else {
            return Ok(());
         };
         let (page, handlers) = read_view(&ctx, &owner, id, &frame, &root)?;
         let Some(registry) = ctx.userdata::<Desktop<'js>>() else {
            return Ok(());
         };
         let mut held_handlers = registry.view_handlers.borrow_mut();
         // The footer was read at open and keeps its handlers.
         held_handlers.retain(|handler| handler.view != id || handler.key <= frame.footer_nodes);
         held_handlers.extend(handlers);
         drop(held_handlers);
         drop(registry);
         modal::replace_page(shown, modal_page(id, &page));
         Ok(())
      })?,
   )?;
   handle.set(
      "close",
      Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
         if let Some(registry) = ctx.userdata::<Desktop<'js>>() {
            close(&registry, id);
         }
      })?,
   )?;
   Ok(handle)
}

/// Closes the views `plugin` opened.
pub fn unload(registry: &Desktop<'_>, plugin: &str) {
   let ids = registry
      .views
      .borrow()
      .iter()
      .filter(|view| view.plugin == plugin)
      .map(|view| view.id)
      .collect::<Vec<_>>();
   for id in ids {
      close(registry, id);
   }
}
