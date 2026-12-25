//! phoenix on Desktop Phoenix: the access gate, the HTTP transport hooks, the
//! FourCord pages in User Settings, message accessories, member list
//! decorations and the tray.

#![cfg(any(windows, target_os = "macos", target_os = "linux"))]

mod accessories;
mod always_trust;
mod avatar_viewer;
mod backdrop;
mod backup;
mod badge_art;
mod badge_icons;
mod badge_row;
mod badges;
mod builtins;
mod cache;
mod call_buttons;
mod call_idle;
mod channels;
mod clients;
mod codecs;
#[cfg(windows)]
mod com_beep;
mod commands;
mod completions;
mod composer;
mod config;
mod context_menu;
mod counts;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod ctrl_enter;
mod discord;
mod discord_pins;
#[cfg(any(windows, target_os = "linux"))] mod discord_prompt;
#[cfg(windows)] mod discord_shortcuts;
#[cfg(any(windows, target_os = "linux"))] mod discord_update;
mod discord_version;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../inject/src/distro.rs"]
mod distro;
mod edge_scroll;
mod elements;
mod double_click;
mod emoji;
#[cfg(x86_desktop)]
mod favorite_media;
mod fetch;
mod folder_icons;
mod forward;
mod frames;
mod gateway_send;
#[cfg(x86_desktop)]
mod gif_favorites;
mod gif_menu;
#[cfg(any(x86_desktop, arm64_desktop))]
mod gif_paste;
mod gif_picker;
mod gpui;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod gpui_shortcuts;
mod gpui_font;
mod gpui_theme;
mod headers;
mod health;
mod holds;
mod icons;
mod image_quality;
#[cfg(all(windows, x86_desktop))]
mod image_url;
mod js;
#[cfg(target_os = "macos")]
mod krisp;
mod language;
mod located;
mod looks;
pub mod mana_theme;
mod managed;
mod markup;
mod members;
#[cfg(all(windows, x86_desktop))]
mod mention_color;
mod message;
#[cfg(x86_desktop)]
mod message_fade;
mod modal;
mod notice_bar;
mod notices;
mod observers;
mod drafts;
mod durable;
mod official;
#[cfg(any(windows, target_os = "linux"))]
mod navigate;
mod os;
mod pending_delete;
mod popup_menu;
mod profile_section;
mod wallpaper;
mod reactions;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod read_state;
mod ready;
mod recovery;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod redraw;
#[cfg(windows)]
mod restart;
mod roles;
mod row_style;
mod rows;
mod safe_mode;
mod selectable;
mod server_list;
mod server_tooltip;
mod settings;
mod shortcuts;
mod sidebar;
mod sound_volume;
mod spotify;
mod staff;
mod sticker;
mod stream;
mod super_reactions;
#[cfg(target_os = "linux")]
mod titlebar;
mod toolbar;
mod unread_badge;
mod user_link;
mod user_panel;
mod user_settings;
#[cfg(windows)]
#[path = "../../inject/src/channel.rs"]
mod channel;
#[cfg(windows)]
#[path = "../../inject/src/version_info.rs"]
mod version_info;
mod views;
#[cfg(all(windows, x86_desktop))]
mod voice_color;
#[cfg(any(x86_desktop, arm64_desktop))]
mod voice_join;
#[cfg(all(target_os = "linux", x86_desktop))] mod wheel;

use std::{
   collections::HashMap,
   ffi::c_void,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Arc,
      LazyLock,
      Mutex,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::i18n::{
   t,
   tf,
};
use phoenix_runtime::{
   ButtonSpec,
   ButtonStyle,
   ChoiceSpec,
   Decoration,
   DiscordBuild,
   Error,
   Here,
   Holding,
   IconSpec,
   Look,
   LookError,
   MountSlot,
   Notice,
   PageEvent,
   PageControl,
   PageKind,
   PageNode,
   PageSpec,
   PanelSpec,
   Picker,
   Platform,
   Plugin,
   ShortcutSpec,
   Started,
   ThemeInfo,
   Tweak,
   UiRefusal,
   WasmAction,
   WasmCompletions,
   WasmDecorator,
   WasmGifAction,
   WasmTab,
   account::FrontAccount,
   discord::{
      Authorization,
      DiscordError,
   },
   fetch::{
      FetchError,
      Request,
      Response,
   },
   permissions::{
      Permission,
      Permissions,
   },
   remote::{
      self,
      Done,
   },
   store::{
      self,
      Rows,
      StoreError,
   },
};
use phoenix_sigs::registry::GatewayRegistry;
use rquickjs::{
   Ctx,
   Object,
};

use crate::{
   call_idle::Timer,
   composer::buttons,
   counts::Count,
   holds::Hold,
};
use crate::os::{
   DesktopOs,
   Os,
};

struct Desktop;

/// The slot each mounted wasm button is drawn in, by its id.
static MOUNTED: LazyLock<Mutex<HashMap<u64, MountSlot>>> = LazyLock::new(Mutex::default);

/// The modal each open wasm page is drawn in, by the page's id.
static PAGES: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(Mutex::default);

/// What a page's tree reports to.
pub(crate) type PageSink = Arc<dyn Fn(PageEvent) + Send + Sync>;

/// Wasm page `id` as a modal page holding its tree.
fn page_modal(id: u64, page: &PageSpec) -> modal::PageModalSpec {
   page_modal_to(
      id,
      page,
      Arc::new(move |event| phoenix_runtime::wasm_page_event(id, event)),
   )
}

/// Page `id` as a modal page holding its tree, reporting to `sink`.
pub(crate) fn page_modal_to(id: u64, page: &PageSpec, sink: PageSink) -> modal::PageModalSpec {
   let mut root = page.root.clone();
   let mut sections = Vec::with_capacity(3);
   // A page's last child, when it is a primary button, is its main action:
   // drawn in the footer as Discord's dialogs do, and run by Enter. A dialog
   // has a footer of its own.
   let main = root.children.last().filter(|_| page.dialog.is_none()).and_then(|last| {
      match &last.kind {
         PageKind::Button {
            label,
            style: ButtonStyle::Primary,
            disabled: false,
            ..
         } => Some((last.key, label.clone())),
         _ => None,
      }
   });
   if let Some((key, label)) = main {
      root.children.pop();
      let sink = Arc::clone(&sink);
      sections.push(modal::ModalSection::Footer(vec![modal::ModalButton {
         label,
         danger: false,
         primary: true,
         on_press: Arc::new(move || sink(PageEvent::Pressed(key))),
      }]));
   }
   if let Some(dialog) = &page.dialog {
      sections.push(modal::ModalSection::Dialog {
         subtitle: dialog.subtitle.clone(),
         size:     dialog.size,
      });
      let mut buttons = Vec::new();
      if let Some(footer) = &dialog.footer {
         footer_buttons(&sink, footer, &mut buttons);
      }
      sections.push(modal::ModalSection::Footer(buttons));
   }
   sections.insert(0, modal::ModalSection::Tree {
      page: id,
      root,
      on_event: sink,
   });
   modal::PageModalSpec {
      title: page.title.clone(),
      sections,
   }
}

/// The buttons in a dialog's `footer` tree, in order. A disabled one draws as
/// a secondary button and does nothing, so Enter skips it.
fn footer_buttons(sink: &PageSink, node: &PageNode, buttons: &mut Vec<modal::ModalButton>) {
   if let PageKind::Button {
      label,
      style,
      active,
      disabled,
      ..
   } = &node.kind
   {
      let (key, disabled) = (node.key, *disabled);
      let sink = Arc::clone(sink);
      buttons.push(modal::ModalButton {
         label:    label.clone(),
         danger:   *style == ButtonStyle::Danger && !disabled,
         primary:  (*style == ButtonStyle::Primary || *active) && !disabled,
         on_press: Arc::new(move || {
            if !disabled {
               sink(PageEvent::Pressed(key));
            }
         }),
      });
   }
   for child in &node.children {
      footer_buttons(sink, child, buttons);
   }
}

/// A `POST /ui/choose` or `POST /ui/sheet` body.
#[derive(serde::Deserialize)]
struct DialogRequest {
   title:     Option<String>,
   message:   Option<String>,
   text:      Option<String>,
   monospace: Option<bool>,
   highlight: Option<bool>,
   options:   Option<Vec<DialogItem>>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum DialogItem {
   Label(String),
   Item {
      label:  String,
      #[serde(default)]
      danger: bool,
   },
}

#[derive(serde::Serialize)]
struct DialogAnswer {
   index: i32,
}

/// `GET /health`: what each patch came to, and whether the first-launch
/// modal's watchdog saw Discord draw.
#[derive(serde::Serialize)]
struct HealthReply {
   patches:        Vec<health::Patch>,
   window_seen:    bool,
   modal_rendered: bool,
   drawn_slots:    Vec<MountSlot>,
}

/// Whether Discord's code is x86-64, which every locator in
/// `phoenix_sigs::desktop` and `http` decodes. On arm64 they are never run, so
/// an x86 patch can never land in arm64 code, and what they locate stays off.
pub(crate) const X86_CODE: bool = cfg!(target_arch = "x86_64");

/// The hooked function `hooked` returned as `F`, or `None` after logging the
/// error after `what`.
///
/// # Safety
///
/// `hooked` runs the hooked code with `F`'s ABI.
unsafe fn typed<F: Copy>(hooked: Result<usize, phoenix_hook::Error>, what: &str) -> Option<F> {
   const { assert!(size_of::<F>() == size_of::<usize>()) };
   match hooked {
      // SAFETY: forwarded from the caller.
      Ok(orig) => Some(unsafe { std::mem::transmute_copy::<usize, F>(&orig) }),
      Err(err) => {
         log::warn!("{what}: {err}");
         None
      },
   }
}

/// Hooks `target` with `detour` and returns the trampoline as `F`, or logs the
/// error after `what`.
///
/// # Safety
///
/// Runs before Discord's threads reach `target`, `detour` has its ABI, and `F`
/// is its function pointer type.
pub(crate) unsafe fn hook<F: Copy>(
   image: &Image<'static>,
   target: usize,
   detour: usize,
   what: &str,
) -> Option<F> {
   // SAFETY: forwarded from the caller, and the trampoline runs `target`'s
   // displaced instructions.
   unsafe { typed(image.hook_entry(target, detour), what) }
}

/// Points the one call at `site` to `detour` and returns the call's original
/// target as `F`, or logs the error after `what`.
///
/// # Safety
///
/// Runs before Discord's threads reach `site`, `detour` takes the target's
/// arguments, and `F` is the target's function pointer type.
pub(crate) unsafe fn hook_call<F: Copy>(
   image: &Image<'static>,
   site: usize,
   detour: usize,
   what: &str,
) -> Option<F> {
   // SAFETY: forwarded from the caller.
   unsafe { typed(image.hook_call(site, &[], detour), what) }
}

/// Hooks an sret function `target` with `detour` (written in the x86-64
/// convention where the return slot is the first argument) and returns the
/// trampoline as `F`, wrapping both ends with arm64 sret thunks on macOS.
///
/// # Safety
///
/// Runs before Discord's threads reach `target`, `detour` has its x86-style
/// sret ABI, and `F` is its function pointer type.
pub(crate) unsafe fn hook_sret<F: Copy>(
   image: &Image<'static>,
   target: usize,
   detour: usize,
   what: &str,
) -> Option<F> {
   // SAFETY: forwarded from the caller.
   #[cfg(arm64_desktop)]
   let hooked = unsafe { image.hook_sret_entry(target, detour, None) };
   // SAFETY: forwarded from the caller.
   #[cfg(not(arm64_desktop))]
   let hooked = unsafe { image.hook_entry(target, detour) };
   // SAFETY: the trampoline runs `target`'s displaced instructions with `F`'s
   // ABI.
   unsafe { typed(hooked, what) }
}

/// `addr` callable the x86 way with its return slot first, through an
/// `sret_caller` thunk on arm64, where the slot goes in `x8`.
pub(crate) fn sret_wrap(addr: usize) -> Result<usize, &'static str> {
   if X86_CODE {
      Ok(addr)
   } else {
      phoenix_hook::image::sret_caller(addr).ok_or("no memory for sret caller thunk")
   }
}

/// The target and its swapped gateway registry, once [`prepare`] hooked them.
static PREPARED: Mutex<Option<(Image<'static>, &'static GatewayRegistry)>> = Mutex::new(None);

/// Hooks Discord from an APC queued by `DllMain` on Windows (outside the
/// loader lock, since indexing joins threads) or the constructor on Linux and
/// macOS, before its own code runs.
///
/// Desktop Phoenix settles on the access gate in its first frames and stops
/// reading the gateway registry and HTTP vtables once started, so hooks swapped
/// later from [`start`]'s thread never run. [`start`] picks up what this
/// hooked.
#[expect(clippy::too_many_lines, reason = "one line per feature, in install order")]
pub fn prepare(home: &Path) -> Result<(), Error> {
   use health::{
      critical,
      feature,
      guard,
      require,
   };

   phoenix_runtime::set_platform(&Desktop);
   // Before any hook, so a hook that crashes Discord counts as a bad session.
   if let Some(why) = safe_mode::boot(home) {
      health::skip_features(why);
   }
   // Patches outside `feature` that only features need.
   let features_on = health::skipping().is_none();
   let image = phoenix_runtime::target()?;
   let _ = guard("locators: load", || located::load(&image, home));
   let ix = located::LazyIndex::new(&image);
   if features_on {
      let _ = guard("locators: prefetch", || located::prefetch(&ix));
   }
   #[cfg(target_os = "macos")]
   if !X86_CODE {
      feature("webview_pages", || keep_pages_over_frame(&image, &ix));
   }
   match config::read(home) {
      Some(config) if config.patch_build_expiry => {
         feature("build_expiry", || remove_build_expiry(&image, &ix));
      },
      Some(_) => {},
      None => log::warn!(
         "launcher.conf exists but cannot be read, leaving build expiry as shipped"
      ),
   }
   let settings = guard("settings", || settings::install(&image, &ix));
   critical(
      "gpui",
      require(gpui::located(), "GPUI builders did not decode"),
   );
   health::record(
      "settings",
      health::Kind::Critical,
      critical_outcome(
         settings::hooked(),
         settings,
         "the User Settings section render is not hooked",
      ),
   );
   #[cfg(windows)]
   // Discord's own restarts (Ctrl+R, its updates) come back through FourCord's
   // launcher only with this in, so safe mode keeps it: without it a restart in
   // safe mode starts Discord without FourCord.
   health::always("restart", || restart::install(&image));
   #[cfg(windows)]
   feature("com beep", com_beep::install);
   feature("staff",|| staff::prepare(&ix));
   #[cfg(windows)]
   // Forced redraws are how the modal, critical, paints in safe mode too.
   health::always("modal_redraw", || modal::install_redraw(&ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("targeted_redraw", || redraw::install(&image, &ix));
   let modal = guard("modal", || modal::install(&image, &ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("gpui_shortcuts", || gpui_shortcuts::install(&image, &ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("ctrl_enter", || ctrl_enter::install(&image, &ix));
   feature("modal_dismiss", || modal::install_dismiss(&ix));
   if X86_CODE {
      feature("selectable", || selectable::install(&ix));
      feature("edge_scroll", || edge_scroll::install(&ix));
   }
   let modal = critical_outcome(
      modal::hooked(),
      modal,
      "Workspace::render_overlays is not hooked",
   );
   health::record("notices", health::Kind::Feature, modal.clone());
   health::record("modal", health::Kind::Critical, modal);
   feature("context_menu", || context_menu::install(&image, &ix));
   feature("gif_menu", || gif_menu::install(&image, &ix));
   feature("completions", || completions::install(&image, &ix));
   feature("double_click", || double_click::pane::install(&ix));
   feature("clients", || clients::install(&image, &ix));
   feature("user_settings", || user_settings::install(&ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("mark_read", || read_state::install(&ix));
   feature("builtin_commands", || builtins::install(&image, &ix));
   // Skipped with `headers` below when feature patches are off.
   let header = X86_CODE.then(|| {
      if features_on {
         guard("headers", || headers::locate(&image, &ix)).unwrap_or_else(Err)
      } else {
         Err(String::new())
      }
   });
   feature("accessories", || accessories::install(&image, &ix));
   feature("profile_roles", || roles::install(&ix));
   feature("members", || members::install(&image, &ix));
   feature("channels", || channels::install(&image, &ix));
   if let Some(header) = header {
      feature("headers", || headers::install(&image, header));
   } else {
      #[cfg(arm64_desktop)]
      feature("headers", || headers::arm64::install(&image, &ix));
   }
   feature("unread_badge", || unread_badge::install(&image, &ix));
   feature("counts", || counts::install(&image, &ix));
   feature("server_tooltip", || server_tooltip::install(&image, &ix));
   feature("folder_icons", || folder_icons::install(&image, &ix));
   feature("server_list", || server_list::install(&image, &ix));
   feature("avatar_viewer", || avatar_viewer::install(&image, &ix));
   #[cfg(all(windows, x86_desktop))]
   feature("mention_color", || mention_color::install(&image, &ix));
   #[cfg(all(windows, x86_desktop))]
   feature("voice_color", || voice_color::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("favorite_media", || favorite_media::install(&image, &ix));
   feature("icons", || icons::install(&image, &ix));
   feature("composer", || composer::install(&ix));
   feature("composer_buttons", || composer::buttons::install(&image, &ix));
   feature("gif_picker", || gif_picker::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("gif_favorites", || gif_favorites::install(&image, &ix));
   feature("user_panel", || user_panel::install(&image, &ix));
   if X86_CODE {
      feature("views", || views::install(&ix));
   }
   feature("spotify", || spotify::install(&ix));
   feature("sidebar", || sidebar::install(&image, &ix));
   feature("forward", || forward::install(&ix));
   feature("user_link", || user_link::install(&ix));
   feature("reactions", || reactions::install(&ix));
   feature("super_reactions", || super_reactions::install(&image, &ix));
   #[cfg(target_os = "linux")]
   feature("titlebar", || titlebar::install(&image, &ix));
   feature("toolbar", || toolbar::install(&image, &ix));
   feature("badges", || badges::install(&image, &ix));
   #[cfg(all(windows, x86_desktop))]
   feature("image_url", || image_url::install(&image, &ix));
   feature("emoji", || emoji::install(&image, &ix));
   feature("sticker", || sticker::install(&image, &ix));
   #[cfg(any(x86_desktop, arm64_desktop))]
   feature("gif_paste", || gif_paste::install(&image, &ix));
   #[cfg(any(x86_desktop, arm64_desktop))]
   feature("voice_join", || voice_join::install(&image, &ix));
   feature("stream", || stream::install(&image, &ix));
   feature("codecs", || codecs::install(&image, &ix));
   #[cfg(all(target_os = "linux", x86_desktop))]
   feature("wheel", || wheel::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("message_fade", || message_fade::install(&image, &ix));
   feature("call_buttons", || call_buttons::install(&image, &ix));
   feature("call_idle_dm", || call_idle::install_dm(&image, &ix));
   feature("call_idle_afk", || call_idle::install_guild_afk(&image, &ix));
   feature("always_trust", || always_trust::install(&image, &ix));
   feature("sound_volume", || sound_volume::install(&image, &ix));
   feature("badge_icons", || badge_icons::install(&image, &ix));
   feature("gpui_font", || gpui_font::install(&image, &ix));
   feature("mana_theme", || mana_theme::install(&image, &ix));
   feature("gpui_theme", || gpui_theme::install(&image, &ix));
   feature("element_rules", || elements::install(&image, &ix));
   feature("window_frames", || frames::install(&ix));
   feature("os_redraw", || Os::install(&image, &ix));
   #[cfg(target_os = "macos")]
   feature("krisp", || krisp::install(&image));
   #[cfg(target_os = "linux")]
   feature("shortcuts", shortcuts::linux::install);
   let walked = located::get("registry::gateway", || {
      GatewayRegistry::locate(&image)
         .map(|walked| walked.entries().to_vec())
         .map_err(|err| err.to_string())
   });
   let registry = walked.map_or_else(
      // Walked again for the runtime's own error.
      |_| phoenix_runtime::hook(&image),
      |entries| phoenix_runtime::hook_walked(&image, GatewayRegistry::from_entries(entries)),
   );
   critical(
      "gateway",
      registry.as_ref().map(|_| ()).map_err(ToString::to_string),
   );
   if registry.is_ok() {
      // Before the direct-call hooks: READY is found from the handler's first
      // call, which reads as the hook's jump once the handler is hooked.
      feature("ready", || ready::install(&image, &ix));
      #[cfg(arm64_desktop)]
      feature("direct_calls", || route_direct_calls(&image));
      let discord = guard("discord", || once("discord", || discord::install(&image, &ix)));
      health::record(
         "discord",
         health::Kind::Critical,
         // `None`: an earlier call already hooked it.
         critical_outcome(
            discord::hooked(),
            discord.map(|outcome| outcome.unwrap_or(health::Outcome::Installed)),
            "the HTTP transport is not hooked",
         ),
      );
      // `once` runs either here first or not at all, so `None` never comes.
      feature("gateway_send", || {
         once("gateway_send", || gateway_send::install(&image, &ix))
            .unwrap_or(health::Outcome::Installed)
      });
      feature("dispatch_observers", || {
         once("dispatch_observers", || observers::install(&image, &ix))
            .unwrap_or(health::Outcome::Installed)
      });
      feature("optimistic_delete", || {
         accessories::install_optimistic_delete(&image, &ix)
      });
      feature("pending_delete", || pending_delete::install(&image, &ix));
   }
   feature("message", || message::install(&ix));
   let _ = guard("patch health", health::log_summary);
   let _ = guard("locators: save", located::save);
   // The indexes are tens of MB and nothing reads them after startup.
   drop(ix);
   *PREPARED.lock().unwrap_or_else(PoisonError::into_inner) = Some((image, registry?));
   Ok(())
}

/// What a critical installer came to. Whether it counts as failed is decided by
/// `hooked` alone, as before; the installer's own reason only replaces
/// `missing` when it has one, and a hooked patch keeps its degraded notes.
fn critical_outcome(
   hooked: bool,
   installed: Result<health::Outcome, String>,
   missing: &str,
) -> health::Outcome {
   use health::Outcome;
   let outcome = installed.unwrap_or_else(Outcome::Failed);
   match (hooked, outcome) {
      (false, Outcome::Failed(why)) => Outcome::Failed(why),
      (false, _) => Outcome::Failed(missing.to_owned()),
      (true, degraded @ Outcome::Degraded(_)) => degraded,
      (true, _) => Outcome::Installed,
   }
}

/// Hooks [`once`] ran, so [`start`]'s fallback never hooks what [`prepare`]
/// already did.
static INSTALLED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Runs `install` unless a call for `name` already did, and hands back what it
/// returned. Counted before it runs, so one that panicked halfway is not run
/// again either.
fn once<R>(name: &'static str, install: impl FnOnce() -> R) -> Option<R> {
   {
      let mut installed = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);
      if installed.contains(&name) {
         log::info!("desktop: {name} is already hooked");
         return None;
      }
      installed.push(name);
   }
   Some(install())
}

/// Starts phoenix inside Desktop Phoenix, on what [`prepare`] hooked.
pub fn start(home: PathBuf, bundled: Vec<Plugin>) -> Result<Started, Error> {
   use phoenix_runtime::startup::step;
   // Before anything reads the settings, so a home that lost them has them back.
   step("adopting durable settings");
   durable::adopt(&home);
   config::init(&home);
   step("safe mode check");
   safe_mode::begin(&home);
   step("loading the saved theme");
   mana_theme::load_persisted(&home);
   step("adopting staged plugins");
   // `recovery` stages plugins for the loader it installs on every OS.
   phoenix_runtime::update::adopt_staged(&home, &home.join("plugins"));
   let prepared = PREPARED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take();
   if let Some((image, registry)) = prepared {
      return phoenix_runtime::start_hooked(&Desktop, image, registry, home, bundled);
   }
   step("hooking Discord late (prepare left nothing)");
   let started = (|| {
      let image = phoenix_runtime::target()?;
      let registry = phoenix_runtime::hook(&image)?;
      let ix = located::LazyIndex::new(&image);
      // Shown in patch health, but as a feature: this late path never decided
      // safe mode or recovery from it, and still doesn't.
      if let Some(outcome) = once("discord", || discord::install(&image, &ix)) {
         health::record("discord_late", health::Kind::Feature, outcome);
      }
      if health::skipping().is_none() {
         if let Some(outcome) = once("gateway_send", || gateway_send::install(&image, &ix)) {
            health::record("gateway_send", health::Kind::Feature, outcome);
         }
         if let Some(outcome) = once("dispatch_observers", || observers::install(&image, &ix)) {
            health::record("dispatch_observers", health::Kind::Feature, outcome);
         }
      }
      phoenix_runtime::start_hooked(&Desktop, image, registry, home, bundled)
   })();
   // Without a runtime `started` never runs, so the offer to update is made
   // here.
   if started.is_err() && !health::snapshot().critical_failures().is_empty() {
      recovery::start();
   }
   started
}

/// Keeps macOS embedded webviews above `GPUIView` so mouse clicks reach
/// interactive modals like hCaptcha (release builds ignore
/// `LIBDISCORD_MAC_PAGES_OVER_FRAME`).
#[cfg(target_os = "macos")]
fn keep_pages_over_frame(image: &Image<'static>, ix: &located::LazyIndex<'_>) -> health::Outcome {
   use phoenix_sigs::locate::macos::PagesGate;

   let gate = match located::get("macos::pages_under_frame", || {
      phoenix_sigs::locate::macos::pages_under_frame(ix)
   }) {
      Ok(gate) => gate,
      Err(err) => {
         log::warn!("webview pages_under_frame: {err}, leaving it");
         return health::Outcome::Failed(err);
      },
   };
   let written = match &gate {
      // SAFETY: Discord's own code, written from the constructor before it runs.
      PagesGate::Func(func) => unsafe {
         image.write_code(*func, &phoenix_sigs::locate::RETURN_FALSE)
      },
      PagesGate::Loads(loads) => loads.iter().try_for_each(|load| {
         let zero = (0x5280_0000_u32 | u32::from(load.reg)).to_le_bytes();
         // SAFETY: as above, `mov w{reg}, #0` in place of the gate byte's `ldrb`.
         unsafe { image.write_code(load.at, &zero) }
      }),
   };
   match written {
      Ok(()) => {
         log::info!("webview: pages_under_frame disabled @ {gate:x?}");
         health::Outcome::Installed
      },
      Err(err) => {
         log::error!("webview pages_under_frame: {err}");
         health::Outcome::Failed(err.to_string())
      },
   }
}

/// Hooks every gateway handler's entry directly on arm64: some hosts call a
/// handler directly past the registry (macOS deletes your own message that
/// way). Each stub passes its own trampoline in `x3` so events missing from the
/// registry still fall back to Discord's original handler.
#[cfg(arm64_desktop)]
fn route_direct_calls(image: &Image<'static>) -> health::Outcome {
   let detour = phoenix_runtime::gateway::entry_detour_with_fallback();
   let handlers = phoenix_runtime::gateway::handlers();
   let mut tally = health::Tally::default();
   let mut hooked = 0;
   for &handler in &handlers {
      // SAFETY: runs from `prepare` before Discord's threads; the fallback
      // stub passes `trampoline` in `x3` and preserves `x0..=x2`, and the
      // registry is pointed at the trampoline before anything can call either.
      match unsafe { image.hook_entry_with_fallback(handler, detour) } {
         Ok(trampoline) => {
            phoenix_runtime::gateway::call_handler_through(handler, trampoline);
            hooked += 1;
            tally.check(true, "gateway handler");
         },
         Err(err) => {
            log::warn!("desktop: gateway handler {handler:#x} not hooked: {err}");
            tally.miss(format!("gateway handler {handler:#x} not hooked: {err}"));
         },
      }
   }
   log::info!(
      "desktop: {hooked} of {} gateway handlers hooked for direct calls",
      handlers.len()
   );
   tally.outcome()
}

/// Rewrites `build_expiry`'s state to its own "not expiring" path, so a build
/// past its 14-day window keeps connecting instead of dropping the gateway
/// and blocking on "Build expired".
fn remove_build_expiry(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> health::Outcome {
   let found = match located::BUILD_EXPIRY.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("build expiry: {err}, leaving it");
         return health::Outcome::Failed(err);
      },
   };
   // The function's own "not expiring" tail, which reads nothing relative to
   // where it runs.
   let Some(never) = image.read(found.tail, found.len).map(<[u8]>::to_vec) else {
      log::warn!("build expiry: the tail at {:#x} is not mapped, leaving it", found.tail);
      return health::Outcome::Failed(format!("the tail at {:#x} is not mapped", found.tail));
   };
   // SAFETY: Discord's own code, written from `DllMain` or the constructor
   // before it runs.
   match unsafe { image.write_code(found.state, &never) } {
      Ok(()) => {
         log::info!("build expiry: off");
         health::Outcome::Installed
      },
      Err(err) => {
         log::error!("build expiry: {err}");
         health::Outcome::Failed(err.to_string())
      },
   }
}

impl Platform for Desktop {
   fn send(&self, request: &Request) -> Result<Response, FetchError> {
      fetch::send(request)
   }

   fn query(&self, database: &Path, sql: &str, args: &[String]) -> Result<Rows, StoreError> {
      phoenix_runtime::store::sqlite(database, sql, args)
   }

   fn discord(
      &self,
      method: &str,
      path: &str,
      headers: Vec<(String, String)>,
      body: Vec<u8>,
   ) -> Result<Response, DiscordError> {
      discord::send(method, path, headers, body)
   }

   fn authorize(&self, request: &Authorization) -> Result<String, DiscordError> {
      discord::authorize(request)
   }

   #[cfg(windows)]
   fn foreground(&self) -> Option<bool> {
      #[link(name = "user32")]
      unsafe extern "system" {
         // Handles as `isize`, as `os.rs` declares them.
         fn GetForegroundWindow() -> isize;
         fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
      }
      // SAFETY: takes no arguments and returns a handle, 0 when no window is
      // in front.
      let front = unsafe { GetForegroundWindow() };
      if front == 0 {
         return Some(false);
      }
      let mut process = 0;
      // SAFETY: `front` is a window handle just returned, and a stale one
      // only makes the call return 0; `process` is a live `u32` to write.
      unsafe { GetWindowThreadProcessId(front, &raw mut process) };
      Some(process == std::process::id())
   }

   #[cfg(any(x86_desktop, target_os = "macos"))]
   fn mark_read(&self, guilds: &[u64]) -> Result<(), DiscordError> {
      read_state::mark_read(guilds)
   }

   fn set_game_activity(&self, shown: bool) -> Result<(), DiscordError> {
      user_settings::set_game_activity(shown)
   }

   fn front_account(&self) -> FrontAccount {
      // Discord's own record of the account switched to last, a file it
      // writes on every switch. Asking a client instead runs Discord's
      // command runner, which takes the store's lock and panics on a thread
      // already holding it for write, as a plugin's gateway hook does.
      let Some(state) = phoenix_runtime::state() else {
         return FrontAccount::NotReady;
      };
      // A guess, before any named account ran this run, is no reading: one
      // it got wrong would be told to plugins as a switch once the real one
      // shows (Stable 102170: a stale `session.json`'s account, then a false
      // "came to the front").
      match phoenix_runtime::store::front_account_from(&state.files_dir()) {
         Some((_, source)) if !source.proven() => FrontAccount::NotReady,
         named => {
            named
               .and_then(|(id, _)| id.parse().ok())
               .map_or(FrontAccount::Untracked, FrontAccount::User)
         },
      }
   }

   fn mount_button(
      &self,
      _plugin: &str,
      slot: MountSlot,
      id: u64,
      button: &ButtonSpec,
   ) -> Result<(), UiRefusal> {
      let drawn = match slot {
         MountSlot::ComposerActions => buttons::hooked(),
         MountSlot::AccountActions => buttons::account_hooked(),
         MountSlot::HeaderActions => toolbar::ready(),
         MountSlot::ServerList => server_list::ready(),
         MountSlot::GifPicker => gif_picker::buttons_ready(),
      };
      if !drawn {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      MOUNTED
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .insert(id, slot);
      self.update_button(id, button);
      Ok(())
   }

   fn update_button(&self, id: u64, button: &ButtonSpec) {
      const ACCENT: u32 = 0xFF58_65F2;
      // Danger looks like the account row's muted mic: a `status-danger` icon
      // on a box that darkens the panel by about 22% (measured, no Mana token
      // holds it).
      const DIMMED: u32 = 0x3800_0000;

      let slot = MOUNTED
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(&id)
         .copied();
      let label = button.label.clone();
      let danger = button.style == ButtonStyle::Danger;
      let tint = if danger {
         Some(mana_theme::color_to_argb(
            mana_theme::read_token("status-danger")
               .unwrap_or_else(|| mana_theme::fourcord_palette().danger),
         ))
      } else {
         button.active.then_some(ACCENT)
      };
      let background = danger.then_some(DIMMED);
      match slot {
         Some(slot @ (MountSlot::ComposerActions | MountSlot::AccountActions)) => {
            let place = if slot == MountSlot::AccountActions {
               buttons::Place::Account
            } else {
               buttons::Place::Composer
            };
            let icon = button.icon.as_ref().and_then(icons::path);
            buttons::set(place, buttons::Button {
               id,
               label,
               tint,
               background,
               icon,
            });
         },
         Some(MountSlot::HeaderActions) => {
            let name = match &button.icon {
               Some(IconSpec::Mana(name)) => Some(name.as_str()),
               Some(IconSpec::Svg(_) | IconSpec::Url(_)) | None => None,
            };
            // The toolbar draws only Mana icons, so anything else shows the
            // plugin glyph.
            let icon = context_menu::map_icon(name).or_else(|| context_menu::map_icon(None));
            if let Some(icon) = icon {
               toolbar::set(id, icon, label, 0);
            }
         },
         Some(MountSlot::ServerList) => server_list::set(server_list::Button { id, label }),
         Some(MountSlot::GifPicker) => gif_picker::set_button(
            buttons::Button {
               id,
               label,
               tint,
               background,
               icon: button.icon.as_ref().and_then(icons::path),
            },
            button.menu.clone(),
         ),
         None => {},
      }
   }

   fn unmount(&self, id: u64) {
      let slot = MOUNTED
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .remove(&id);
      match slot {
         Some(MountSlot::ComposerActions | MountSlot::AccountActions) => buttons::remove(&[id]),
         Some(MountSlot::HeaderActions) => toolbar::remove(id),
         Some(MountSlot::ServerList) => server_list::remove(&[id]),
         Some(MountSlot::GifPicker) => gif_picker::remove(id),
         None => folder_icons::remove(id),
      }
   }

   fn set_folder_icon(&self, id: u64, folder: u64, url: &str) -> Result<(), UiRefusal> {
      if folder_icons::set(id, folder, url) {
         Ok(())
      } else {
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   fn add_shortcut(&self, id: u64, mut shortcut: ShortcutSpec) -> Result<(), UiRefusal> {
      shortcut.key = shortcuts::key_name(&shortcut.key).ok_or(UiRefusal::NotFoundInThisBuild)?;
      shortcuts::hold_wasm(id, shortcut);
      Ok(())
   }

   fn remove_shortcut(&self, id: u64) {
      shortcuts::release_wasm(id);
   }

   fn user_panels(&self) -> Result<(), UiRefusal> {
      if user_panel::hooked() {
         Ok(())
      } else {
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   fn show_user_panel(&self, id: u64, panel: Option<&PanelSpec>) {
      let Some(panel) = panel else {
         user_panel::remove(&[id]);
         return;
      };
      user_panel::set(user_panel::Panel {
         id,
         image: panel.image.clone(),
         title: panel.title.clone(),
         subtitle: panel.subtitle.clone(),
         progress: panel.progress.as_ref().map(|progress| {
            user_panel::Progress {
               value: progress.value,
               start: progress.start.clone(),
               end:   progress.end.clone(),
               seek:  None,
            }
         }),
         buttons: panel
            .buttons
            .iter()
            .map(|button| {
               user_panel::Button {
                  id:     button.id,
                  label:  button.label.clone(),
                  icon:   button.icon.as_ref().and_then(icons::path),
                  active: button.active,
                  badge:  None,
               }
            })
            .collect(),
         ..user_panel::Panel::default()
      });
   }

   fn remove_user_panel(&self, id: u64) {
      user_panel::remove(&[id]);
   }

   fn open_page(&self, id: u64, page: &PageSpec) -> Result<(), UiRefusal> {
      if !modal::hooked() {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      let dismissed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
         PAGES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
         modal::recycle_sliders(id);
         phoenix_runtime::wasm_page_event(id, PageEvent::Dismissed);
      });
      let shown = modal::open_page_closing(page_modal(id, page), Some(dismissed));
      PAGES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .insert(id, shown);
      Ok(())
   }

   fn update_page(&self, id: u64, page: &PageSpec) {
      let shown = PAGES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(&id)
         .copied();
      if let Some(shown) = shown {
         modal::replace_page(shown, page_modal(id, page));
      }
   }

   fn close_page(&self, id: u64) {
      let shown = PAGES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .remove(&id);
      if let Some(shown) = shown {
         modal::close_page(shown);
      }
      modal::recycle_sliders(id);
   }

   fn take(&self, plugin: &str, tweak: Tweak) -> Result<Holding, UiRefusal> {
      tweak.check_desktop(self.host())?;

      let hold = match tweak {
         Tweak::HideFriendRequestCount => Hold::HiddenCount(Count::FriendRequests),
         Tweak::HideMessageRequestCount => Hold::HiddenCount(Count::MessageRequests),
         Tweak::KeepDmCalls => Hold::CallIdleOff(Timer::DmCall),
         Tweak::NoAfkMove => Hold::CallIdleOff(Timer::GuildAfk),
         Tweak::SaveAvatars => Hold::AvatarViewer,
         Tweak::FavoriteMedia => Hold::FavoriteMedia,
         Tweak::CollapseChannels => Hold::CollapsedChannels,
         Tweak::ExpandProfileRoles => Hold::ExpandRoles,
         Tweak::StayAfterForward => Hold::StayAfterForward,
         Tweak::OpenUnloadedUsers => Hold::OpenUnloadedUsers,
         Tweak::SuperReactions => Hold::SuperReactions,
         Tweak::SpotifyKeepPlayingInVoice => Hold::Spotify(spotify::Tweak::NoAutoPause),
         Tweak::SpotifyKeepActivityWhenIdle => Hold::Spotify(spotify::Tweak::IdleActivity),
         Tweak::UnlockStreamQuality => Hold::StreamQuality,
         Tweak::WheelLineHeight => Hold::WheelLineHeight,
         Tweak::NativeTitlebar => Hold::NativeTitlebar,
         Tweak::NoAnimationMessageFade => Hold::NoMessageFade,
         Tweak::CtrlEnterSend => Hold::CtrlEnterSend,
         Tweak::GifPaste => Hold::GifPaste,
         Tweak::QuickReactions(count) => Hold::QuickReactions(count),
         Tweak::StreamCodecs(options) => return phoenix_runtime::codecs::take(options),
         Tweak::SoundVolume(percent) => Hold::SoundVolume(percent),
         Tweak::NoHaptics => return Err(UiRefusal::NotOnThisPlatform),
         Tweak::NoF1 => Hold::NoF1,
      };
      holds::take(plugin, hold)
         .map(Holding::Tweak)
         .ok_or(UiRefusal::NotFoundInThisBuild)
   }

   fn hide(&self, plugin: &str, id: &str) -> Result<Holding, UiRefusal> {
      let hold = match id {
         "composer.gift" => Hold::HiddenGift,
         "dm.call" => Hold::HiddenCalls,
         _ => {
            let row = composer::Row::named(id).ok_or(UiRefusal::NotOnThisPlatform)?;
            Hold::HiddenRow(row)
         },
      };
      holds::take(plugin, hold)
         .map(Holding::Hidden)
         .ok_or(UiRefusal::NotFoundInThisBuild)
   }

   fn let_go(&self, holding: Holding) {
      match holding {
         Holding::StreamCodecs(id) => phoenix_runtime::codecs::release(id),
         Holding::Tweak(id) | Holding::Hidden(id) => holds::release(id),
      }
   }

   fn pickers(&self, picker: Picker, on: bool) {
      match picker {
         Picker::Emoji => emoji::unlock_wasm(on),
         Picker::Sticker => sticker::set_wasm(on),
      }
   }

   fn here(&self) -> Here {
      #[derive(serde::Deserialize)]
      struct Me {
         id: String,
      }

      #[derive(serde::Deserialize)]
      struct Selected {
         channel_id: String,
      }

      let Some(database) = phoenix_runtime::state()
         .and_then(|state| store::database(&state.files_dir()).ok())
      else {
         return Here::default();
      };
      #[cfg(any(x86_desktop, arm64_desktop))]
      let drawn = composer::input::drawn_channel();
      #[cfg(not(any(x86_desktop, arm64_desktop)))]
      let drawn = None::<u64>;
      let meta = |key| store::meta(&database, key).ok().flatten();
      Here {
         channel: drawn.map(|channel| channel.to_string()).or_else(|| {
            meta("selected")
               .and_then(|raw| serde_json::from_str::<Selected>(&raw).ok())
               .map(|selected| selected.channel_id)
         }),
         guild:   None,
         me:      meta("me")
            .and_then(|raw| serde_json::from_str::<Me>(&raw).ok())
            .map(|me| me.id),
      }
   }

   #[cfg(any(x86_desktop, arm64_desktop))]
   fn insert_composer(&self, text: &str) -> Result<(), UiRefusal> {
      composer::input::insert(self, text)
   }

   fn double_taps(&self, on: bool) -> Result<(), UiRefusal> {
      double_click::set_wasm_active(on);
      Ok(())
   }

   fn voice_joins(&self, on: bool) -> Result<(), UiRefusal> {
      #[cfg(any(x86_desktop, arm64_desktop))]
      {
         if on && !voice_join::ready() {
            return Err(UiRefusal::NotFoundInThisBuild);
         }
         voice_join::set_wasm_active(on);
         Ok(())
      }
      #[cfg(not(any(x86_desktop, arm64_desktop)))]
      {
         let _ = on;
         Err(UiRefusal::NotOnThisPlatform)
      }
   }

   fn command_added(
      &self,
      command: &phoenix_runtime::WasmCommand,
   ) -> Result<(), phoenix_runtime::CommandRefusal> {
      commands::add_wasm(command)
   }

   fn command_removed(&self, id: u64) {
      commands::remove_wasm(id);
   }

   fn themes(&self) -> Result<Vec<ThemeInfo>, LookError> {
      if !gpui_theme::is_supported() {
         return Err(LookError::NotOnThisPlatform);
      }
      Ok(gpui_theme::list(&looks::themes_dir())
         .into_iter()
         .map(|theme| {
            ThemeInfo {
               file:        theme.file,
               name:        theme.name,
               description: theme.description,
               author:      theme.author,
            }
         })
         .collect())
   }

   fn set_look(&self, id: u64, look: &Look) -> Result<(), LookError> {
      let owner = looks::Owner::Wasm(id);
      match look {
         Look::ThemeFile(file) => looks::apply_file(owner, file).map_err(LookError::Failed),
         Look::ThemeCss(css) => {
            if !gpui_theme::is_supported() {
               return Err(LookError::NotOnThisPlatform);
            }
            looks::set_css(owner, css)
               .then_some(())
               .ok_or_else(|| LookError::Failed("the CSS sets no supported tokens".to_owned()))
         },
         Look::Fonts { main, mono } => {
            if !gpui_font::is_supported() {
               return Err(LookError::NotOnThisPlatform);
            }
            looks::set_fonts(owner, main, mono);
            Ok(())
         },
      }
   }

   fn drop_look(&self, id: u64) {
      looks::release(&looks::Owner::Wasm(id));
   }

   fn open_themes_folder(&self) -> Result<(), LookError> {
      let dir = looks::themes_dir();
      std::thread::spawn(move || gpui_theme::open_dir(&dir));
      Ok(())
   }

   fn font_families(&self) -> Result<Vec<String>, LookError> {
      if !gpui_font::is_supported() {
         return Err(LookError::NotOnThisPlatform);
      }
      Ok(gpui_font::families())
   }

   fn restart(&self) -> Result<(), LookError> {
      recovery::restart().map_err(LookError::Failed)
   }

   fn drawn_message(&self, id: u64) -> Option<Arc<str>> {
      rows::json(id)
   }

   fn native_query(&self, what: &str) -> Option<String> {
      #[cfg(target_os = "linux")]
      if let Some(target) = what.strip_prefix("window-input:") {
         return shortcuts::linux::query_window_input(target);
      }
      match what {
         "draw-hooked" => Some(gpui_theme::draw_hooked().to_string()),
         "frames" => Some(frames::available().to_string()),
         _ => None,
      }
   }

   fn request_frames(&self) {
      Os::request_frames();
   }

   fn animate_frames(&self, on: bool) -> bool {
      frames::set_animating(on)
   }

   fn present_again(&self, pace_with_display: bool) {
      frames::present_again(pace_with_display);
   }

   fn copy(&self, text: &str) -> Result<(), UiRefusal> {
      phoenix_ui_desktop::copy(text).map_err(|err| {
         log::warn!("copy: {err}");
         UiRefusal::Failed
      })
   }

   fn open_url(&self, url: &str) -> Result<(), UiRefusal> {
      phoenix_ui_desktop::open_url(url).map_err(|err| {
         log::warn!("open {url}: {err}");
         UiRefusal::Failed
      })
   }

   fn navigate(
      &self,
      server: phoenix_runtime::navigation::Server,
      channel: Option<u64>,
   ) -> Result<(), UiRefusal> {
      #[cfg(any(windows, target_os = "linux"))]
      {
         navigate::open(server, channel)
      }
      #[cfg(not(any(windows, target_os = "linux")))]
      {
         let _ = (server, channel);
         Err(UiRefusal::NotOnThisPlatform)
      }
   }

   fn init(&self, ctx: &Ctx<'_>) -> rquickjs::Result<()> {
      ctx.store_userdata(js::Desktop::default())
         .map_err(|err| rquickjs::Exception::throw_internal(ctx, &err.to_string()))?;
      Ok(())
   }

   fn api<'js>(
      &self,
      ctx: &Ctx<'js>,
      plugin: &str,
      permissions: &Permissions,
      api: &Object<'js>,
      messages: &Object<'js>,
   ) -> rquickjs::Result<()> {
      // The console holds every permission, so it gets this too.
      if permissions.allows(Permission::Native) {
         api.set("native", js::native::object(ctx)?)?;
      }
      js::ui::desktop_patch_api(ctx, plugin, api, messages)
   }

   fn unload(&self, ctx: &Ctx<'_>, plugin: &str) {
      js::unload(ctx, plugin);
   }

   fn staff(&self, image: &'static Image<'static>) {
      staff::start(image);
   }

   fn gateway(&self, store: *mut c_void) {
      // SAFETY: every registry handler takes the store state first, and this
      // runs inside one.
      unsafe { staff::apply(store) };
   }

   fn deliver(&self, event: &str, data: &str, expires: Instant) {
      gateway_send::inject_raw(event, data, expires);
   }

   fn started(&self, _first_run: bool, _plugins: &[String]) {
      use phoenix_runtime::startup::step;
      // The start thread usually gets here before Discord's first frame, so a
      // hidden saved theme doesn't flash.
      step("following theme plugins");
      looks::follow_theme_plugins();
      let Some(state) = phoenix_runtime::state() else {
         return;
      };
      let _ = std::fs::create_dir_all(state.plugins_dir());
      // Any local process could reach the shell's `/eval` and the session, so
      // it only listens once DevTools is opened, and only for holders of this
      // start's token. `FOURCORD_DEVTOOLS` starts it at launch, for `dev.ps1`.
      remote::require_token(&state.plugins_dir().with_file_name("debug-shell-token"));
      if std::env::var_os("FOURCORD_DEVTOOLS").is_some() {
         start_shell();
      }
      step("starting the tray");
      phoenix_ui_desktop::start_tray(phoenix_ui_desktop::TrayConfig {
         devtools_url:     Arc::new(start_shell),
         plugins_dir:      state.plugins_dir(),
         on_reload_all:    Some(Arc::new(phoenix_runtime::reload_all)),
         on_check_updates: Some(Arc::new(phoenix_runtime::update::check_now)),
         on_safe_restart:  Some(Arc::new(safe_mode::restart_without_plugins)),
      });
      step("showing the ready notice");
      if let Some(reason) = safe_mode::reason() {
         let why = match reason {
            safe_mode::Reason::Asked => t("Eklentisiz yeniden başladınız."),
            safe_mode::Reason::Unclean => t("Discord art arda iki kez çöktü veya kilitlendi."),
         };
         phoenix_ui_desktop::notify(
            t("4Cord güvenli mod"),
            Some(&tf(
               "{} Eklentiler bu başlangıç için kapalı. Tekrar yüklemek için Discord'u yeniden \
                başlatın.",
               &[&why],
            )),
         );
      } else {
         let ready_body = if config::load().developer_mode {
            tf(
               "Kullanıcı Ayarları -> 4Cord'u açın, ya da DevTools için {} tuşuna basın",
               &[&phoenix_ui_desktop::DEVTOOLS_SHORTCUT],
            )
         } else {
            t("Kullanıcı Ayarları -> 4Cord'u açın").to_owned()
         };
         if phoenix_runtime::first_time("ready-notice", &ready_body) {
            phoenix_ui_desktop::notify(t("4Cord hazır"), Some(&ready_body));
         }
      }
      std::thread::spawn(discord_version::check);
      step("starting durable settings");
      durable::start(state.home.clone());
      #[cfg(any(windows, target_os = "linux"))]
      std::thread::spawn(discord_version::check_latest);
      step("claiming links and startup");
      match phoenix_ui_desktop::claim_links() {
         Ok(()) | Err(phoenix_ui_desktop::Error::Unsupported) => {},
         Err(err) => log::info!("discord links stay with Discord: {err}"),
      }
      match phoenix_ui_desktop::claim_startup() {
         Ok(()) | Err(phoenix_ui_desktop::Error::Unsupported) => {},
         Err(err) => log::info!("discord startup stays with Discord: {err}"),
      }
      // Discord's updater writes its shortcuts back to its own stub.
      #[cfg(windows)]
      discord_shortcuts::route_soon();
      step("reading the managed state");
      // Read before an update this start installs replaces what it compares.
      let _ = managed::applied();
      let config = config::load();
      if config.auto_update {
         std::thread::spawn(|| {
            phoenix_runtime::update::check_and_notify();
            recovery::refresh_launcher();
         });
      }
      if !health::snapshot().critical_failures().is_empty() {
         recovery::start();
      }
   }

   fn plugins_changed(&self) {
      looks::follow_theme_plugins();
      backdrop::check_soon();
   }

   fn backdrop_changed(&self) {
      backdrop::changed();
   }

   fn refresh(&self) {
      settings::refresh();
   }

   fn toast(&self, message: &str) {
      phoenix_ui_desktop::toast(message);
   }

   fn banner(
      &self,
      plugin: &str,
      title: &str,
      body: Option<&str>,
      sticky: bool,
      picture: Option<phoenix_runtime::BannerPicture<'_>>,
   ) {
      let shown = notices::show(notices::Notice {
         source:    plugin.to_owned(),
         title:     title.to_owned(),
         body:      body.map(str::to_owned),
         accent:    None,
         duration:  (!sticky).then_some(notices::DURATION),
         pressable: false,
         picture:   picture.map(|picture| {
            notices::Picture {
               url:   picture.url.to_owned(),
               round: picture.round,
            }
         }),
         actions:   Vec::new(),
      });
      if shown.is_none() {
         phoenix_ui_desktop::notify(title, body);
      }
   }

   fn notify(&self, notice: Notice<'_>) {
      match notice {
         Notice::UpdateAvailable(update) => {
            // The newest update notice, waiting for banners to draw.
            static PENDING: Mutex<Option<(notices::Notice, String)>> = Mutex::new(None);
            let mut parts = Vec::new();
            if let Some(version) = &update.loader {
               if let Some(why) = managed::kept(version)
                  && !loader_is_installed(version)
               {
                  parts.push(tf("4Cord {} uygulanamadı: {}", &[version, &why.describe()]));
               } else {
                  let hint = if loader_is_installed(version) {
                     t("uygulamak için yeniden başlat")
                  } else if recovery::installs_loader() {
                     t("4Cord Ayarları'nda uygula")
                  } else {
                     t("güncellemek için yeniden başlat")
                  };
                  parts.push(format!("4Cord {version} ({hint})"));
               }
            }
            if !update.plugins.is_empty() {
               let names: Vec<String> = update
                  .plugins
                  .iter()
                  .map(|name| phoenix_runtime::official::display_name(name))
                  .collect();
               parts.push(tf("eklentiler: {}", &[&names.join(", ")]));
            }
            let body = if parts.is_empty() {
               t("Ayarlar -> 4Cord'u açın").to_owned()
            } else {
               parts.join(" · ")
            };
            // The same buttons the Updater tab offers: Restart once the batch is
            // staged, Apply Updates while it still needs installing.
            let actions = if update.loader.is_some() && update_is_staged(update) {
               vec![notices::NoticeAction::new(t("Yeniden Başlat"), true, restart_after_update)]
            } else if !update.plugins.is_empty()
               || (update.loader.is_some() && recovery::installs_loader())
            {
               vec![notices::NoticeAction::new(
                  t("Güncelle"),
                  true,
                  phoenix_runtime::update::apply,
               )]
            } else {
               Vec::new()
            };
            let notice = notices::Notice {
               duration: actions.is_empty().then_some(notices::DURATION),
               actions,
               ..notices::Notice::plain("4Cord", t("4Cord güncellemesi mevcut"), Some(&body))
            };
            // The startup check usually beats the overlay hook, and waiting for
            // it here would hold up the launcher refresh that follows the check.
            // One waiter shows the newest notice in PENDING, so checks that land
            // while it waits don't stack banners.
            let waiting = PENDING
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .replace((notice, body))
               .is_some();
            if !waiting {
               std::thread::spawn(|| {
                  notices::wait_ready(std::time::Duration::from_secs(60));
                  let pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner).take();
                  if let Some((notice, body)) = pending
                     && notices::show(notice).is_none()
                  {
                     phoenix_ui_desktop::notify(t("4Cord güncellemesi mevcut"), Some(&body));
                  }
               });
            }
         },
         Notice::PluginsUpdated(names) if !names.is_empty() => {
            let names: Vec<String> = names
               .iter()
               .map(|name| phoenix_runtime::official::display_name(name))
               .collect();
            let body = tf("Yeniden yüklendi: {}", &[&names.join(", ")]);
            phoenix_ui_desktop::notify(t("Eklentiler güncellendi"), Some(&body));
         },
         Notice::PluginsUpdated(_) => {},
      }
   }

   fn loader_updates(&self) -> phoenix_runtime::update::LoaderUpdates {
      managed::loader().updates()
   }

   fn discord_build(&self) -> Option<DiscordBuild> {
      discord_version::installed().map(|build| DiscordBuild {
         build,
         distro: discord_pins::KEY,
      })
   }

   fn update_loader(
      &self,
      slot: phoenix_runtime::update::Slot,
      version: &str,
      update: &phoenix_runtime::update::Update,
   ) {
      let msg = install_update(&slot, version, update).unwrap_or_else(|msg| {
         log::error!("loader update: {msg}");
         tf("Yükleyici güncellemesi başarısız: {}", &[&msg])
      });
      slot.finish(Some(msg.clone()));
      phoenix_ui_desktop::toast(&msg);
   }

   fn route(&self, request: &remote::Request) -> Option<remote::Reply> {
      let html = || {
         (
            "200 OK",
            "text/html; charset=utf-8",
            phoenix_ui_desktop::DASHBOARD_HTML.as_bytes().to_vec(),
         )
      };
      match (request.method.as_str(), request.path.as_str()) {
         ("GET", "/ui") => Some(html()),
         ("GET", "/") if request.accept.contains("text/html") => Some(html()),
         ("POST", "/ui/devtools") => Some(devtools_route()),
         ("POST", "/ui/choose") => Some(dialog(&request.body, false)),
         ("POST", "/ui/sheet") => Some(dialog(&request.body, true)),
         ("GET", "/health") => {
            Some(remote::ok_json(&HealthReply {
               patches:        health::snapshot().patches,
               window_seen:    modal::window_seen(),
               modal_rendered: modal::rendered(),
               drawn_slots:    health::drawn_slots(),
            }))
         },
         ("GET", "/themes/tokens") => {
            let names = remote::query_param(&request.query, "names").and_then(|raw| {
               let list: Vec<String> = raw
                  .split(',')
                  .map(|part| part.trim().to_owned())
                  .filter(|part| !part.is_empty())
                  .collect();
               (!list.is_empty()).then_some(list)
            });
            Some(remote::ok_json(&mana_theme::debug_tokens(names.as_deref())))
         },
         ("POST", "/themes/reload") => {
            #[derive(serde::Serialize)]
            struct ReloadReply {
               reloaded: bool,
               active:   bool,
            }
            if mana_theme::is_supported() {
               match mana_theme::reload_active() {
                  Ok(reloaded) => {
                     Some(remote::ok_json(&ReloadReply {
                        reloaded: reloaded.is_some(),
                        active:   reloaded.unwrap_or(false),
                     }))
                  },
                  Err(err) => Some(remote::err("400 Bad Request", &err)),
               }
            } else {
               Some(remote::err(
                  "503 Service Unavailable",
                  "themes are not supported on this build",
               ))
            }
         },
         ("GET", "/themes/quick-css") => {
            #[derive(serde::Serialize)]
            struct QuickCssReply {
               quick_css: String,
            }
            Some(remote::ok_json(&QuickCssReply {
               quick_css: mana_theme::quick_css(),
            }))
         },
         ("POST", "/themes/quick-css") => {
            #[derive(serde::Deserialize)]
            struct QuickCssBody {
               css: String,
            }
            #[derive(serde::Serialize)]
            struct QuickCssSaved {
               saved: bool,
            }
            if !mana_theme::is_supported() {
               return Some(remote::err(
                  "503 Service Unavailable",
                  "themes are not supported on this build",
               ));
            }
            let Ok(parsed) = serde_json::from_slice::<QuickCssBody>(&request.body) else {
               return Some(remote::err(
                  "400 Bad Request",
                  "expected JSON body {\"css\": \"...\"}",
               ));
            };
            match mana_theme::set_quick_css(&parsed.css) {
               Ok(()) => Some(remote::ok_json(&QuickCssSaved { saved: true })),
               Err(err) => Some(remote::err("409 Conflict", &err)),
            }
         },
         (m, p) if p.starts_with("/themes/elements") => elements_route(m, p, &request.body),
         #[cfg(all(target_os = "macos", debug_assertions))]
         ("GET", "/ui/screen") => Some(screen()),
         #[cfg(all(target_os = "macos", debug_assertions))]
         ("POST", "/ui/input") => Some(input(&request.body)),
         _ => None,
      }
   }

   fn routes(&self) -> &'static str {
      if cfg!(all(target_os = "macos", debug_assertions)) {
         ", GET /ui, POST /ui/devtools, POST /ui/{choose,sheet}, GET /health, GET /themes/tokens, \
          GET /themes/elements, POST /themes/elements, POST /themes/elements/light, \
          POST /themes/reload, GET /themes/quick-css, \
          POST /themes/quick-css, GET /ui/screen, POST /ui/input"
      } else {
         ", GET /ui, POST /ui/devtools, POST /ui/{choose,sheet}, GET /health, GET /themes/tokens, \
          GET /themes/elements, POST /themes/elements, POST /themes/elements/light, \
          POST /themes/reload, GET /themes/quick-css, \
          POST /themes/quick-css"
      }
   }

   fn about(&self) -> Vec<(&'static str, String)> {
      let health = health::snapshot();
      let failed = health
         .critical_failures()
         .into_iter()
         .chain(health.feature_failures())
         .map(|patch| patch.name)
         .collect::<Vec<_>>();
      let degraded = health
         .degraded()
         .into_iter()
         .map(|patch| patch.name)
         .collect::<Vec<_>>();
      let mut patches = if failed.is_empty() {
         format!("all {} ok", health.patches.len())
      } else {
         format!(
            "{} of {} failed: {}",
            failed.len(),
            health.patches.len(),
            failed.join(", ")
         )
      };
      if !degraded.is_empty() {
         patches = format!("{patches}; partial: {}", degraded.join(", "));
      }
      let mut info = vec![
         ("System", format!("{} ({})", Os::system(), std::env::consts::ARCH)),
         (
            "Discord",
            discord_version::installed().unwrap_or_else(|| "unknown".to_owned()),
         ),
         ("Patches", patches),
      ];
      if config::load().developer_mode {
         info.push(("4Cord developer mode", "on".to_owned()));
      }
      info
   }

   fn choose(
      &self,
      title: Option<&str>,
      message: Option<&str>,
      options: &[ChoiceSpec],
   ) -> Result<Option<u32>, UiRefusal> {
      let body = message.map(|text| {
         modal::ModalSection::Text {
            title: None,
            text:  text.to_owned(),
         }
      });
      let items = options
         .iter()
         .map(|option| {
            modal::ChoiceOption {
               label:  option.label.clone(),
               danger: option.danger,
            }
         })
         .collect();
      let title = title.unwrap_or("4Cord").to_owned();
      let picked = modal::ask(title, body, items, Duration::from_secs(600));
      Ok(u32::try_from(picked).ok())
   }

   fn page_control(&self, control: PageControl) -> Result<(), UiRefusal> {
      let drawn = match control {
         PageControl::Segmented => gpui::hosted::has_segmented(),
         PageControl::Progress => gpui::hosted::has_progress(),
         PageControl::Slider => gpui::hosted::has_slider() && modal::has_entities(),
         PageControl::Radio => gpui::hosted::has_radio(),
         PageControl::Checkbox => gpui::hosted::has_checkbox(),
         PageControl::Badge => gpui::hosted::has_badge(),
      };
      if drawn && modal::hooked() && gpui::supports_push_any() {
         Ok(())
      } else {
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   fn action_added(&self, action: &WasmAction) -> Result<(), UiRefusal> {
      if !context_menu::supports(action.target) {
         return Err(UiRefusal::NotOnThisPlatform);
      }
      context_menu::wasm_added(action);
      Ok(())
   }

   fn action_removed(&self, action: &WasmAction) {
      context_menu::wasm_removed(action.id);
   }

   fn gif_action_added(&self, action: &WasmGifAction) -> Result<(), UiRefusal> {
      gif_menu::added(action)
   }

   fn gif_action_removed(&self, action: &WasmGifAction) {
      gif_menu::removed(action.id);
   }

   fn completions_added(&self, rows: WasmCompletions) -> Result<(), UiRefusal> {
      completions::added(rows)
   }

   fn completions_removed(&self, id: u64) {
      completions::removed(id);
   }

   fn decorator_added(&self, decorator: &WasmDecorator) {
      redecorate(decorator.decoration, None);
   }

   fn decorator_removed(&self, decorator: &WasmDecorator) {
      redecorate(decorator.decoration, None);
   }

   fn tab_added(&self, tab: &WasmTab) -> Result<(), UiRefusal> {
      context_menu::tab_added(tab);
      Ok(())
   }

   fn tab_removed(&self, tab: &WasmTab) {
      context_menu::tab_removed(tab.id);
   }

   fn show_tab(
      &self,
      _tab: &WasmTab,
      _user: u64,
      id: u64,
      page: &PageSpec,
   ) -> Result<(), UiRefusal> {
      self.open_page(id, page)
   }

   fn redecorate(&self, decorator: &WasmDecorator, id: Option<u64>) {
      redecorate(decorator.decoration, id);
   }
}

/// Forgets what was drawn at `decoration` for `id`, or for every item.
fn redecorate(decoration: Decoration, id: Option<u64>) {
   match decoration {
      Decoration::MessageContent
      | Decoration::MessageHeader
      | Decoration::MessageContentMarkup
      | Decoration::MessageText => accessories::redecorate(id),
      Decoration::ServerTooltip => server_tooltip::redecorate(id),
      Decoration::ProfileSection => {},
      Decoration::MemberName
      | Decoration::AuthorName
      | Decoration::ChannelStart
      | Decoration::ChannelEnd => {
         if let Some(place) = members::Place::of(decoration) {
            place.decorations().redecorate(id);
         }
      },
   }
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn screen() -> remote::Reply {
   phoenix_ui_desktop::input::screenshot().map_or_else(
      || remote::err("503 Service Unavailable", "no window to capture"),
      |png| ("200 OK", "image/png", png),
   )
}

/// One input for `POST /ui/input`, in points from the window's top left.
#[cfg(all(target_os = "macos", debug_assertions))]
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Input {
   Click {
      x:     f64,
      y:     f64,
      #[serde(default)]
      count: u8,
      #[serde(default)]
      right: bool,
   },
   Scroll {
      x:  f64,
      y:  f64,
      #[serde(default)]
      dx: i32,
      dy: i32,
   },
   Text {
      text: String,
   },
   Key {
      key:  KeyName,
      #[serde(default)]
      mods: Vec<Modifier>,
   },
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Modifier {
   Shift,
   Control,
   Option,
   Command,
}

/// A named key, or one character like `"k"`.
#[cfg(all(target_os = "macos", debug_assertions))]
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum KeyName {
   Named(NamedKey),
   Char(char),
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum NamedKey {
   Return,
   Tab,
   Escape,
   Backspace,
   Delete,
   Left,
   Right,
   Down,
   Up,
   Home,
   End,
   PageUp,
   PageDown,
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn input(body: &[u8]) -> remote::Reply {
   use phoenix_ui_desktop::input::{
      Key,
      modifier,
   };
   let Ok(input) = serde_json::from_slice::<Input>(body) else {
      return remote::err(
         "400 Bad Request",
         "expected a click, scroll, text or key input",
      );
   };
   let done = match input {
      Input::Click { x, y, count, right } => phoenix_ui_desktop::input::click(x, y, count, right),
      Input::Scroll { x, y, dx, dy } => phoenix_ui_desktop::input::scroll(x, y, dx, dy),
      Input::Text { text } => phoenix_ui_desktop::input::type_text(&text),
      Input::Key { key, mods } => {
         let key = match key {
            KeyName::Char(char) => Key::Char(char),
            KeyName::Named(named) => {
               match named {
                  NamedKey::Return => Key::Return,
                  NamedKey::Tab => Key::Tab,
                  NamedKey::Escape => Key::Escape,
                  NamedKey::Backspace => Key::Backspace,
                  NamedKey::Delete => Key::Delete,
                  NamedKey::Left => Key::Left,
                  NamedKey::Right => Key::Right,
                  NamedKey::Down => Key::Down,
                  NamedKey::Up => Key::Up,
                  NamedKey::Home => Key::Home,
                  NamedKey::End => Key::End,
                  NamedKey::PageUp => Key::PageUp,
                  NamedKey::PageDown => Key::PageDown,
               }
            },
         };
         let flags = mods.into_iter().fold(0, |flags, held| {
            flags
               | match held {
                  Modifier::Shift => modifier::SHIFT,
                  Modifier::Control => modifier::CONTROL,
                  Modifier::Option => modifier::OPTION,
                  Modifier::Command => modifier::COMMAND,
               }
         });
         phoenix_ui_desktop::input::press(key, flags)
      },
   };
   if done {
      remote::ok_json(&Done::Started)
   } else {
      remote::err("503 Service Unavailable", "no window to send input to")
   }
}

/// Opens a native choose or sheet dialog for the dashboard and blocks this
/// request's thread until it is answered.
/// Starts the debug shell if it isn't running and returns the `DevTools` URL.
fn start_shell() -> String {
   remote::set_flag(true);
   remote::ensure_started();
   remote::dashboard_url()
}

/// The debug shell's `POST /ui/devtools`. The shell outlives Developer Mode
/// being turned off; then only dev tooling (`dev.ps1` sets
/// `FOURCORD_DEVTOOLS`) may open `DevTools` through it.
fn devtools_route() -> remote::Reply {
   if !phoenix_ui_desktop::developer_mode() && std::env::var_os("FOURCORD_DEVTOOLS").is_none() {
      return remote::err("403 Forbidden", "Developer Mode is off");
   }
   phoenix_ui_desktop::open_devtools_forced();
   remote::ok_json(&Done::Started)
}

/// The debug shell's `/themes/elements` routes.
fn elements_route(method: &str, path: &str, body: &[u8]) -> Option<remote::Reply> {
   match (method, path) {
      ("GET", "/themes/elements") => Some(remote::ok_json(&elements::recorded())),
      ("POST", "/themes/elements") => Some(record_elements(body)),
      ("POST", "/themes/elements/light") => Some(light_elements(body)),
      ("POST", "/themes/elements/pick") => Some(pick_element(body)),
      _ => None,
   }
}

/// Arms or disarms picking the container under the next click in Discord.
fn pick_element(body: &[u8]) -> remote::Reply {
   #[derive(serde::Deserialize)]
   struct PickBody {
      pick: bool,
   }
   let Ok(body) = serde_json::from_slice::<PickBody>(body) else {
      return remote::err("400 Bad Request", "expected JSON body {\"pick\": true}");
   };
   remote::ok_json(&elements::pick(body.pick))
}

/// Starts or stops recording the IDs of the containers Discord lays out.
fn record_elements(body: &[u8]) -> remote::Reply {
   #[derive(serde::Deserialize)]
   struct RecordBody {
      record: bool,
      #[serde(default)]
      reset:  bool,
   }
   let Ok(body) = serde_json::from_slice::<RecordBody>(body) else {
      return remote::err(
         "400 Bad Request",
         "expected JSON body {\"record\": true, \"reset\": false}",
      );
   };
   remote::ok_json(&elements::record(body.record, body.reset))
}

/// Paints over the containers at an ID path, or stops with none.
fn light_elements(body: &[u8]) -> remote::Reply {
   #[derive(serde::Deserialize)]
   struct LightBody {
      path: Option<Vec<String>>,
   }
   let Ok(body) = serde_json::from_slice::<LightBody>(body) else {
      return remote::err("400 Bad Request", "expected JSON body {\"path\": [\"id\", ...] or null}");
   };
   remote::ok_json(&elements::light(body.path))
}

fn dialog(body: &[u8], sheet: bool) -> remote::Reply {
   let Ok(request) = serde_json::from_slice::<DialogRequest>(body) else {
      return remote::err("400 Bad Request", "expected a JSON dialog request");
   };
   let options = request
      .options
      .unwrap_or_default()
      .into_iter()
      .map(|item| {
         match item {
            DialogItem::Label(label) => {
               modal::ChoiceOption {
                  label,
                  danger: false,
               }
            },
            DialogItem::Item { label, danger } => modal::ChoiceOption { label, danger },
         }
      })
      .collect::<Vec<_>>();
   let content = if sheet {
      request.text.map(|text| {
         modal::ModalSection::Code {
            title: None,
            text,
            monospace: request.monospace.unwrap_or_default(),
            highlight: request.highlight.unwrap_or_default(),
         }
      })
   } else {
      request
         .message
         .map(|text| modal::ModalSection::Text { title: None, text })
   };
   if content.is_none() && options.is_empty() {
      return remote::err(
         "400 Bad Request",
         if sheet {
            "a sheet needs text"
         } else {
            "a choose dialog needs a message or options"
         },
      );
   }
   let title = request.title.unwrap_or_else(|| "4Cord".to_owned());
   let index = modal::ask(title, content, options, Duration::from_secs(120));
   remote::ok_json(&DialogAnswer { index })
}

// Only record successful in-app installs. The launcher's version file can
// disagree with the loader on disk after a failed replacement.
static INSTALLED_UPDATE: Mutex<Option<InstalledUpdate>> = Mutex::new(None);

struct InstalledUpdate {
   version: String,
   staged:  Option<phoenix_runtime::update::Update>,
}

impl InstalledUpdate {
   fn ready_for(&self, update: &phoenix_runtime::update::Update) -> bool {
      self.staged.as_ref().is_some_and(|staged| {
         staged.loader == update.loader
            && update.plugin_crcs.iter().all(|(name, crc)| {
               staged.plugin_crcs.get(name) == Some(crc)
                  && staged.wasm.contains(name) == update.wasm.contains(name)
            })
      })
   }
}

fn loader_is_installed(version: &str) -> bool {
   INSTALLED_UPDATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|installed| installed.version.as_str() >= version)
}

fn update_is_staged(update: &phoenix_runtime::update::Update) -> bool {
   INSTALLED_UPDATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|installed| installed.ready_for(update))
}

fn restart_after_update() {
   let Some(slot) = phoenix_runtime::update::begin(t("4Cord yeniden başlatılıyor...")) else {
      return;
   };
   std::thread::spawn(move || {
      if let Err(err) = recovery::restart() {
         let msg = tf("4Cord yeniden başlatılamadı: {}", &[&err]);
         slot.finish(Some(msg.clone()));
         phoenix_ui_desktop::toast(&msg);
      }
   });
}

fn install_update(
   slot: &phoenix_runtime::update::Slot,
   version: &str,
   update: &phoenix_runtime::update::Update,
) -> Result<String, String> {
   use phoenix_runtime::update;

   let ready = tf(
      "4Cord {} sürümüne güncellendi. Uygulamak için 4Cord'u yeniden başlatın.",
      &[&version],
   );
   if update_is_staged(update) {
      return Ok(ready);
   }
   if !loader_is_installed(version) {
      // The new loader runs with the Discord its release pins, which the
      // restart installs together with it.
      #[cfg(any(windows, target_os = "linux"))]
      discord_update::stage_for_loader(&|step| slot.step(step))?;
      slot.step(tf("4Cord {} indiriliyor...", &[&version]));
      recovery::install_loader(version, update)?;
      *INSTALLED_UPDATE
         .lock()
         .unwrap_or_else(PoisonError::into_inner) = Some(InstalledUpdate {
         version: version.to_owned(),
         staged:  None,
      });
   }

   slot.step(t("Eklenti güncellemeleri hazırlanıyor..."));
   // Staging replaces the previous batch, so its record is no longer valid
   // even if the new batch fails partway through.
   if let Some(installed) = INSTALLED_UPDATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_mut()
   {
      installed.staged = None;
   }
   let failed_plugins = update::stage_plugins(version, update);
   Ok(if failed_plugins.is_empty() {
      if let Some(installed) = INSTALLED_UPDATE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_mut()
      {
         installed.staged = Some(update.clone());
      }
      ready
   } else {
      format!(
         "Yükleyici 4Cord {version} sürümüne güncellendi, ancak {} eklenti hazırlanamadı \
          ({}). Uygulamak için 4Cord'u yeniden başlatın.",
         failed_plugins.len(),
         failed_plugins.join("; ")
      )
   })
}
