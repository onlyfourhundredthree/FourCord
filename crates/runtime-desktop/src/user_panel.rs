//! Panels plugins add to the user area above the account row
//! (`phoenix.ui.addUserPanel`, and `ui.add-user-panel` for wasm plugins): an
//! image beside a title over a subtitle, a progress bar and a row of buttons.
//!
//! The detour on the user panel render only marks the thread while the render
//! runs. The render names its panel stack `user-panels` through `Div::id` (from
//! 2.0.101321 the div around it, `user-panels-host`), and
//! the composer's `Div::id` detour hands that div to [`join`], which puts a
//! spacer per panel first in it. The account area's background is a later
//! child that paints over the whole stack, so the panels themselves go in at
//! the render's last call, which wraps the finished stack: [`wrap_detour`]
//! appends them there, laid over their spacers.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   ffi::c_void,
   panic::{
      self,
      AssertUnwindSafe,
   },
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::user_panel::{
   Anchor,
   MOST_ARGS,
};

use crate::{
   health::Outcome,
   gpui::{
      RawDiv,
      RcFnVtbl,
      W_FULL,
      gpui_px,
      gpui_rems,
      h_row,
      image_any,
      push_any,
      push_div,
      raw_div,
      str_to_any,
      style_div,
      svg_any,
      text_block,
      v_stack,
   },
   js,
   mana_theme,
   modal,
};

/// The id of the div the plugin panels join, set with the hook.
static ANCHOR: OnceLock<Anchor> = OnceLock::new();
/// Where among the render's arguments `&mut App` is, its last.
static APP_ARG: OnceLock<usize> = OnceLock::new();
/// Where among the render's arguments `&mut Window` is, as the locator proved it from the
/// render's code (`UserPanel::window_arg`). Unset where it found none, and off Windows x64,
/// where the panels redraw by forced frames only.
#[cfg(all(x86_desktop, windows))]
static WINDOW_ARG: OnceLock<usize> = OnceLock::new();

/// A button on a plugin panel: its icon, else its label.
pub struct Button {
   pub id:     u64,
   pub label:  String,
   /// The SVG the plugin passed as its icon, registered for drawing.
   pub icon:   Option<&'static str>,
   /// Drawn in the theme's accent color, like a toggle that is on.
   pub active: bool,
   /// Small text after the icon, like the "1" of repeat-one.
   pub badge:  Option<String>,
}

/// A bar filled to `value` (0 to 1), with `start` and `end` under its ends.
pub struct Progress {
   pub value: f32,
   pub start: String,
   pub end:   String,
   /// Set when the bar seeks: the id its drags report under, drawn as
   /// Discord's slider instead of a plain bar.
   pub seek:  Option<u64>,
}

/// An inline volume slider under the progress bar: `value` (0 to 1), and the id its
/// drags report under (as [`Press::Seek`]).
pub struct Volume {
   pub value:  f32,
   pub slider: u64,
}

/// Optional looks of a panel. Colors are `#rrggbb`, `#rrggbbaa` or a theme token (`text`,
/// `strong`, `muted`, `accent`, `border`, `icon`, `surface`); one that does not parse is
/// ignored, so the theme's own shows.
#[derive(Default)]
pub struct Style {
   pub title_color:    Option<String>,
   pub subtitle_color: Option<String>,
   /// Font weight of the title (400 to 900); 600 when unset.
   pub title_weight:   Option<f32>,
   /// Font sizes in px; each line is 6 px taller than its font.
   pub title_size:     Option<f32>,
   pub subtitle_size:  Option<f32>,
   /// The card's padding and corner radius, in px.
   pub padding:        Option<f32>,
   pub radius:         Option<f32>,
   /// The side of the image beside the text, in px (the text's height when unset).
   pub image_size:     Option<f32>,
   /// The buttons' icon size, in px (1.25rem when unset).
   pub icon_size:      Option<f32>,
   /// The room between the card's parts, in px.
   pub gap:            Option<f32>,
   /// The card's own background, and the one behind a hovered button.
   pub background:     Option<String>,
   pub hover:          Option<String>,
   /// The progress bar's fill and the active buttons' color.
   pub accent:         Option<String>,
}

/// A run of text in a panel line, pressable when it has an id.
pub struct Piece {
   pub text: String,
   pub id:   Option<u64>,
}

/// What happened to a pressable part of a panel, which the worker hands on.
#[derive(Clone, Copy, Debug)]
pub enum Press {
   Click,
   /// A right click; `popupMenu` then opens at it.
   Context,
   /// The seek slider was dragged to this fraction.
   Seek(f32),
}

/// A plugin panel as the render draws it.
#[derive(Default)]
pub struct Panel {
   pub id:              u64,
   /// A URL drawn square before the title and subtitle, as tall as both.
   pub image:           Option<String>,
   pub title:           String,
   pub subtitle:        String,
   pub progress:        Option<Progress>,
   pub buttons:         Vec<Button>,
   /// Drawn in place of `title` when not empty.
   pub title_pieces:    Vec<Piece>,
   /// Drawn in place of `subtitle` when not empty.
   pub subtitle_pieces: Vec<Piece>,
   /// Lines under the subtitle, in its muted color.
   pub lines:           Vec<Vec<Piece>>,
   /// The id presses on the image report under.
   pub image_id:        Option<u64>,
   /// Draws the image wide above the text instead of small beside it.
   pub image_expanded:  bool,
   /// A URL drawn dimmed behind the whole panel.
   pub background:      Option<String>,
   /// Shows the buttons only while the pointer is over them.
   pub hover_controls:  bool,
   pub volume:          Option<Volume>,
   pub style:           Style,
}

static PANELS: Mutex<Vec<Panel>> = Mutex::new(Vec::new());

/// The render with as many arguments as it may take. Forwarding more than it
/// reads only fills registers and stack slots it ignores.
type RenderFn =
   unsafe extern "C" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize;

static ORIG: OnceLock<RenderFn> = OnceLock::new();

/// The wrap call's target: the return slot, the finished stack `Div`, and an
/// `Rc` it clones.
type WrapFn = unsafe extern "C" fn(usize, *mut u8, usize) -> usize;

static WRAP: OnceLock<WrapFn> = OnceLock::new();
/// Where the wrap call returns to, which tells it from the wrapper's other
/// callers on arm64.
#[cfg(arm64_desktop)]
static WRAP_RETURN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

thread_local! {
   /// Whether this thread is inside the user panel render.
   static IN_PANEL: Cell<bool> = const { Cell::new(false) };
   /// The panels [`join`] made room for in this render, which [`wrap_detour`]
   /// appends once Discord's children are in.
   static CARDS: RefCell<Vec<RawDiv>> = const { RefCell::new(Vec::new()) };
}

/// Buttons sit 1.25rem wide with 1.25rem between them, like the chat bar's.
const ICON_REMS: f32 = 1.25;
/// `CursorStyle::PointingHand`.
const CURSOR_POINTING_HAND: u8 = 5;
/// `AlignItems::Center`.
const ALIGN_CENTER: u8 = 4;
/// Taffy's `JustifyContent::Center`.
const JUSTIFY_CENTER: u8 = 4;
const POSITION_ABSOLUTE: u8 = 1;
const OVERFLOW_HIDDEN: u8 = 2;
const DISPLAY_NONE: u8 = 3;
const WHITE_SPACE_NOWRAP: u8 = 1;
/// A panel's padding and line, its title over its subtitle, and the gap before
/// each part after them. Spacers hold this much room, so the parts have fixed
/// heights.
const FRAME_PX: f32 = 17.0;
const TEXT_PX: f32 = 38.0;
/// What each line after the first adds to the title and to the subtitle (a
/// plugin breaks long text with `\n`, which GPUI's text layout honors).
const TITLE_LINE_PX: f32 = 20.0;
const SUBTITLE_LINE_PX: f32 = 18.0;
const GAP_PX: f32 = 6.0;
/// A progress part is its bar (or slider) row, a gap, then the times row.
const BAR_PX: f32 = 4.0;
const TIMES_GAP_PX: f32 = 4.0;
const TIMES_PX: f32 = 16.0;
const PROGRESS_PX: f32 = BAR_PX + TIMES_GAP_PX + TIMES_PX;
const BUTTONS_PX: f32 = 28.0;
/// The image is as tall as the title and subtitle, with a little room and
/// rounding.
const IMAGE_GAP_PX: f32 = 8.0;
const IMAGE_RADIUS_PX: f32 = 4.0;
/// An expanded image's height, centered over the text.
const EXPANDED_PX: f32 = 180.0;
/// Discord's slider row, room for its thumb (about 16 px) and its hit area;
/// measured off a live Stable 2.0.101989 panel, where the times sat 24 px
/// under the slider's top.
const SLIDER_PX: f32 = 24.0;
/// A seek slider's row over the times row; taller than the plain bar.
const SEEK_PX: f32 = SLIDER_PX + TIMES_GAP_PX + TIMES_PX;
/// How strongly the background image shows through.
const BACKGROUND_OPACITY: f32 = 0.25;
/// The card's rounding, which its background image follows.
const CARD_RADIUS_PX: f32 = 8.0;
const CARD_PADDING_PX: f32 = 8.0;

/// How tall `panel` draws.
fn height(panel: &Panel) -> f32 {
   let gap = gap(panel);
   let mut px = FRAME_PX + heading_px(panel);
   if panel.image_expanded && panel.image.is_some() {
      px += EXPANDED_PX + gap;
   }
   if let Some(progress) = &panel.progress {
      px += gap + if progress.seek.is_some() && seekable() { SEEK_PX } else { PROGRESS_PX };
   }
   if panel.volume.is_some() && seekable() {
      px += gap + SLIDER_PX;
   }
   if !panel.buttons.is_empty() {
      px += gap + buttons_px(panel);
   }
   // The frame counts the default 8 px padding on each side.
   2.0f32.mul_add(padding(panel) - CARD_PADDING_PX, px)
}

/// The title over the subtitle and the extra lines, as tall as their lines.
fn text_px(panel: &Panel) -> f32 {
   let extra =
      |text: &str| f32::from(u16::try_from(text.matches('\n').count()).unwrap_or(u16::MAX));
   let title = if panel.title_pieces.is_empty() { extra(&panel.title) } else { 0.0 };
   let subtitle = if !panel.subtitle_pieces.is_empty() {
      1.0
   } else if panel.subtitle.is_empty() {
      0.0
   } else {
      1.0 + extra(&panel.subtitle)
   };
   let lines = f32::from(u16::try_from(panel.lines.len()).unwrap_or(u16::MAX));
   let (title_line, subtitle_line) = line_px(&panel.style);
   (subtitle + lines).mul_add(subtitle_line, title.mul_add(title_line, title_line))
}

/// Whether the panel has a subtitle. Without one the title stands alone: no empty line under
/// it is drawn or counted.
const fn has_subtitle(panel: &Panel) -> bool {
   !panel.subtitle_pieces.is_empty() || !panel.subtitle.is_empty()
}

/// The heading row: the text, or the image beside it when that is taller.
fn heading_px(panel: &Panel) -> f32 {
   let text = text_px(panel);
   if panel.image.is_some() && !panel.image_expanded {
      text.max(image_px(panel))
   } else {
      text
   }
}

/// The title's and the subtitle's font sizes (14 and 12 px when unset).
fn font_px(style: &Style) -> (f32, f32) {
   let size = |wanted: Option<f32>, default: f32| wanted.map_or(default, |px| px.clamp(9.0, 18.0));
   (size(style.title_size, 14.0), size(style.subtitle_size, 12.0))
}

/// The title's and the subtitle's line heights, 6 px over their fonts (20 and 18 by default,
/// Mana's text block's).
fn line_px(style: &Style) -> (f32, f32) {
   let (title, subtitle) = font_px(style);
   (title + TITLE_LINE_PX - 14.0, subtitle + SUBTITLE_LINE_PX - 12.0)
}

/// The side of the image beside the text.
fn image_px(panel: &Panel) -> f32 {
   panel.style.image_size.map_or(TEXT_PX, |px| px.clamp(16.0, 96.0))
}

fn gap(panel: &Panel) -> f32 {
   panel.style.gap.map_or(GAP_PX, |px| px.clamp(0.0, 12.0))
}

/// The icon size in px when the plugin set one.
fn icon_px(panel: &Panel) -> Option<f32> {
   panel.style.icon_size.map(|px| px.clamp(10.0, 24.0))
}

/// The buttons row: an icon and the cell's 4 px padding on each side.
fn buttons_px(panel: &Panel) -> f32 {
   icon_px(panel).map_or(BUTTONS_PX, |icon| icon + 8.0)
}

fn padding(panel: &Panel) -> f32 {
   panel.style.padding.map_or(CARD_PADDING_PX, |px| px.clamp(0.0, 24.0))
}

/// A style color: a hex value or a theme token.
fn resolve(spec: Option<&str>, palette: &mana_theme::FourCordPalette) -> Option<[f32; 4]> {
   let spec = spec?.trim();
   let token = |color| Some(mana_theme::color_to_hsla(color, None));
   match spec {
      "text" | "strong" => return token(palette.text),
      "muted" => return token(palette.text_muted),
      "accent" => return token(palette.accent),
      "border" => return token(palette.border),
      "icon" => return token(palette.icon),
      "surface" => return token(palette.bg_surface),
      _ => {},
   }
   let hex = spec.strip_prefix('#')?;
   if !matches!(hex.len(), 6 | 8) || !hex.is_ascii() {
      return None;
   }
   let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
   let mut color = phoenix_themes::Color::rgb(byte(0)?, byte(2)?, byte(4)?);
   if hex.len() == 8 {
      color.a = byte(6)?;
   }
   token(color)
}

/// Hooks the user panel render from [`crate::prepare`], after the composer
/// buttons hooked `Div::id`.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Outcome {
   if !crate::composer::buttons::ids_hooked() {
      log::warn!("user panel: Div::id is not hooked, plugin panels stay off");
      return Outcome::Failed("Div::id is not hooked".to_owned());
   }
   // Without it the times, labels and icons never join their parents.
   if !crate::gpui::supports_push_any() {
      log::warn!("user panel: Div::child for elements was not found, plugin panels stay off");
      return Outcome::Failed("Div::child for elements was not found".to_owned());
   }
   let found = match crate::located::get("user_panel::user_panels", || {
      phoenix_sigs::locate::user_panel::user_panels(ix)
   }) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("user panel: {err}, plugin panels stay off");
         return Outcome::Failed(err);
      },
   };
   if found.args > MOST_ARGS {
      log::warn!(
         "user panel: the render takes {} arguments, plugin panels stay off",
         found.args
      );
      return Outcome::Failed(format!("the render takes {} arguments", found.args));
   }
   let _ = ANCHOR.set(found.anchor);
   let _ = APP_ARG.set(found.args - 1);
   #[cfg(all(x86_desktop, windows))]
   if let Some(at) = found.window_arg.filter(|&at| at > 0 && at + 1 < found.args) {
      let _ = WINDOW_ARG.set(at);
   }
   // SAFETY: runs from `prepare` before Discord's threads, and `wrap_detour`
   // takes the wrap call's three arguments and returns its return slot.
   #[cfg(not(arm64_desktop))]
   let wrap = unsafe { image.hook_call(found.wrap, &[], wrap_detour as *const () as usize) };
   // SAFETY: as above, with the return address after the three arguments.
   #[cfg(arm64_desktop)]
   let wrap =
      unsafe { image.hook_sret_entry(found.wrapper, wrap_detour as *const () as usize, Some(3)) };
   let wrap = match wrap {
      Ok(target) => target,
      Err(err) => {
         log::warn!("user panel: wrap call: {err}, plugin panels stay off");
         return Outcome::Failed(format!("wrap call: {err}"));
      },
   };
   #[cfg(arm64_desktop)]
   WRAP_RETURN.store(found.wrap + 4, std::sync::atomic::Ordering::Release);
   // SAFETY: the hook returned the wrapper's original entry, which has
   // `WrapFn`'s signature.
   let _ = WRAP.set(unsafe { std::mem::transmute::<usize, WrapFn>(wrap) });
   // SAFETY: runs from `prepare` before Discord's threads, and `detour` takes
   // at least the render's arguments and returns its return slot.
   let Some(orig) = (unsafe {
      crate::hook_sret::<RenderFn>(
         image,
         found.render,
         detour as *const () as usize,
         "user panel",
      )
   }) else {
      return crate::health::hooked(false, "user panel render");
   };
   let _ = ORIG.set(orig);
   log::info!("user panel: hooked the render @ {:#x}", found.render);
   Outcome::Installed
}

unsafe extern "C" fn detour(
   a0: usize,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
   a6: usize,
   a7: usize,
) -> usize {
   let orig = *ORIG.get().expect("the detour only runs once ORIG is set");
   let args = [a0, a1, a2, a3, a4, a5, a6, a7];
   let app = args[*APP_ARG.get().expect("set before the hook")];
   #[cfg(all(x86_desktop, windows))]
   if let Some(&at) = WINDOW_ARG.get() {
      // SAFETY: GPUI's UI thread runs this render with its live `&mut Window` at `at`, the
      // argument the locator saw it hand Window methods with the App (`WINDOW_ARG`), and its
      // live `&mut App` last. The view topping the Window's render stack is the one whose
      // render calls this one, which a panel change notifies.
      unsafe {
         crate::redraw::observe_app(ptr::with_exposed_provenance_mut(app));
         crate::redraw::capture(
            crate::redraw::Target::UserPanel,
            ptr::with_exposed_provenance_mut(args[at]),
         );
      }
   }
   let outer = IN_PANEL.replace(true);
   let cards = CARDS.take();
   // The render's last argument is `&mut App`, which `img` takes on newer
   // builds; keep it on this thread while the render and panel cards build.
   // SAFETY: forwards every argument to the render.
   let out = crate::gpui::with_app(ptr::with_exposed_provenance_mut(app), || unsafe {
      orig(a0, a1, a2, a3, a4, a5, a6, a7)
   });
   IN_PANEL.set(outer);
   if !CARDS.replace(cards).is_empty() {
      // A `Div` has no drop of its own here, so cards the wrap call never took leak.
      log::warn!("user panel: the render returned before its wrap call");
   }
   out
}

/// On arm64 the wrapper itself is hooked, and only its call from the render,
/// returning to `ret`, takes the panels.
unsafe extern "C" fn wrap_detour(slot: usize, stack: *mut u8, rc: usize, ret: usize) -> usize {
   let wrap = *WRAP.get().expect("the detour only runs once WRAP is set");
   #[cfg(arm64_desktop)]
   let ours = ret == WRAP_RETURN.load(std::sync::atomic::Ordering::Acquire);
   #[cfg(not(arm64_desktop))]
   let ours = {
      let _ = ret;
      true
   };
   if ours && crate::sidebar::collapsed() && !stack.is_null() {
      // Discord sizes the panel from the sidebar's width and never lays its
      // row out narrower than the 264 px the resize handle allows, so at the
      // rail's width the mic, headset and gear spill over the message box.
      // SAFETY: as below, `stack` is the render's finished stack `Div`.
      unsafe {
         let mut div = stack.cast::<RawDiv>().read_unaligned();
         style_div(&mut div, |s| s.set(s.at.display, DISPLAY_NONE));
         stack.cast::<RawDiv>().write_unaligned(div);
      }
   }
   let cards = if ours { CARDS.take() } else { Vec::new() };
   if !cards.is_empty() && !stack.is_null() {
      // SAFETY: `stack` is the render's finished stack `Div`, which the locator
      // checked the wrap call takes, and gets back the div it becomes. Appended
      // after Discord's children, the panels paint over the account area's
      // background.
      // Discord's local need not be as aligned as `RawDiv`'s scratch buffer.
      unsafe {
         let div = cards
            .into_iter()
            .fold(stack.cast::<RawDiv>().read_unaligned(), push_div);
         stack.cast::<RawDiv>().write_unaligned(div);
      }
   }
   // SAFETY: forwards the wrap call's own arguments.
   unsafe { wrap(slot, stack, rc) }
}

/// Whether the user panel render is hooked, so panels draw.
pub fn hooked() -> bool {
   ORIG.get().is_some()
}

/// Whether this thread is inside the user panel render.
pub fn inside() -> bool {
   IN_PANEL.get()
}

/// Whether `id` names the div the plugin panels join.
pub fn is_anchor(id: &[u8]) -> bool {
   ANCHOR.get().is_some_and(|anchor| anchor.id() == id)
}

/// Adds or replaces the panel with `panel.id` and redraws. Panels stay in id
/// order (the order they were added), so one hidden and shown again keeps its
/// place.
pub fn set(panel: Panel) {
   let mut panels = PANELS.lock().unwrap_or_else(PoisonError::into_inner);
   match panels.binary_search_by_key(&panel.id, |known| known.id) {
      Ok(at) => panels[at] = panel,
      Err(at) => panels.insert(at, panel),
   }
   drop(panels);
   redraw_now();
}

/// Redraws Discord's windows for a panel change without the 100 ms gap
/// `accessories::invalidate_discord_windows` keeps between redraws (which held a press's
/// answer back after the second-by-second progress redraw). Updates that come in while a
/// redraw runs share the one after it.
fn redraw_now() {
   static PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
   static WORKER: OnceLock<mpsc::Sender<()>> = OnceLock::new();
   if IN_PRESS.get() {
      PRESSED
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get_or_insert_with(Instant::now);
   }
   if PENDING.swap(true, std::sync::atomic::Ordering::AcqRel) {
      return;
   }
   let worker = WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<()>();
      let _ = std::thread::Builder::new()
         .name("fourcord-panel-redraw".to_owned())
         .spawn(move || {
            while rx.recv().is_ok() {
               PENDING.store(false, std::sync::atomic::Ordering::Release);
               redraw_panels();
            }
         });
      tx
   });
   if worker.send(()).is_err() {
      PENDING.store(false, std::sync::atomic::Ordering::Release);
      redraw_panels();
   }
}

/// Notifies the view the panels draw in, then forces a frame. A forced frame alone re-renders
/// no cached view nobody notified, so it reused the panels' last paint and a press's answer
/// waited for an unrelated notify (drawn 0.2-2.4 s after the update, live 2.0.102154). Both
/// are posted to GPUI's UI thread, which takes them in order: the frame finds the view dirty.
fn redraw_panels() {
   #[cfg(all(x86_desktop, windows))]
   let _ = crate::redraw::invalidate(&[crate::redraw::Target::UserPanel]);
   modal::force_redraw();
}

pub fn remove(ids: &[u64]) {
   let mut panels = PANELS.lock().unwrap_or_else(PoisonError::into_inner);
   let before = panels.len();
   panels.retain(|panel| !ids.contains(&panel.id));
   if panels.len() != before {
      drop(panels);
      redraw_now();
   }
}

/// Makes room for the plugin panels at the top of the panel stack `stack`
/// holds, a spacer per panel, and builds the panels to lay over them, which
/// [`wrap_detour`] appends once Discord's children are in.
pub fn join(stack: *mut RawDiv) {
   let _ = panic::catch_unwind(AssertUnwindSafe(|| {
      let panels = PANELS.lock().unwrap_or_else(PoisonError::into_inner);
      let mut top = 0.0;
      let mut room = Vec::new();
      let mut cards = Vec::new();
      for panel in panels.iter() {
         let px = height(panel);
         if let Some(card) = card(panel, top, px) {
            room.push(px);
            cards.push(card);
            top += px;
         }
      }
      drop(panels);
      note_drawn();
      // An account row button's popup menu, last, so it sits right above the
      // account row like one of Discord's own settings menus.
      if let Some((px, menu)) = crate::popup_menu::account_card()
         && let Some(holder) = menu_holder(menu, top, px)
      {
         room.push(px);
         cards.push(holder);
      }
      if cards.is_empty() {
         return;
      }
      // SAFETY: `stack` holds the div `Div::id` just returned, and gets back
      // the div it becomes.
      let mut div = unsafe { ptr::read(stack) };
      for px in room {
         if let Some(spacer) = spacer(px) {
            div = push_div(div, spacer);
         }
      }
      // SAFETY: as above.
      unsafe { ptr::write(stack, div) };
      CARDS.with_borrow_mut(|held| held.extend(cards));
   }));
}

/// Lays a popup menu's card over its spacer, `top` down the stack and `px`
/// tall, with a little room at its sides.
fn menu_holder(menu: RawDiv, top: f32, px: f32) -> Option<RawDiv> {
   let mut holder = v_stack(0.0)?;
   style_div(&mut holder, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(top));
      s.length(s.at.inset[1], gpui_px(0.0));
      s.length(s.at.inset[3], gpui_px(0.0));
      s.length(s.at.size[1], gpui_px(px));
      s.pad_xy(8.0, 0.0);
   });
   Some(push_div(holder, menu))
}

/// The room one panel takes in the stack.
fn spacer(px: f32) -> Option<RawDiv> {
   let mut spacer = raw_div()?;
   style_div(&mut spacer, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.size[1], gpui_px(px));
      s.float(s.at.flex_shrink, 0.0);
   });
   Some(spacer)
}

/// Panel `index`: its title over its subtitle, then its buttons spread across
/// the width, set off from what follows by a line in the theme's border color.
/// It paints the theme's surface color itself: on builds where the user area
/// floats over the channel list, the account area's background does not
/// reach the spacers, and the channel list showed through the panel.
fn card(panel: &Panel, top: f32, px: f32) -> Option<RawDiv> {
   let palette = mana_theme::fourcord_palette();
   let line = mana_theme::color_to_hsla(palette.border, None);
   let icon = mana_theme::color_to_hsla(palette.icon, None);
   let style = &panel.style;
   let accent = resolve(style.accent.as_deref(), &palette)
      .unwrap_or_else(|| mana_theme::color_to_hsla(palette.accent, None));
   let muted = mana_theme::color_to_hsla(palette.text_muted, None);
   let surface = resolve(style.background.as_deref(), &palette)
      .unwrap_or_else(|| mana_theme::color_to_hsla(palette.bg_surface, Some(1.0)));
   let radius = style.radius.map_or(CARD_RADIUS_PX, |px| px.clamp(0.0, 32.0));
   let hover = resolve(style.hover.as_deref(), &palette);
   let mut card = v_stack(gap(panel))?;
   style_div(&mut card, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(top));
      s.length(s.at.inset[1], gpui_px(0.0));
      s.length(s.at.inset[3], gpui_px(0.0));
      s.length(s.at.size[1], gpui_px(px));
      // GPUI masks a div's content only on the axes whose overflow is not
      // visible, so both are hidden to keep every part inside the card.
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
      s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
      s.lengths(&s.at.padding, gpui_px(padding(panel)));
      s.lengths(&s.at.corner_radii, gpui_px(radius));
      s.solid_background(surface);
      s.length(s.at.border_widths[2], gpui_px(1.0));
      s.hsla(s.at.border_color, line);
   });
   if let Some(url) = &panel.background {
      card = push_div(card, background(url, radius)?);
   }
   if panel.image_expanded
      && let Some(url) = &panel.image
   {
      card = push_div(card, expanded_image(url, panel.image_id)?);
   }
   card = push_div(card, fixed(heading(panel)?));
   if let Some(progress) = &panel.progress {
      card = push_div(card, progress_bar(panel.id, progress, line, accent, muted)?);
   }
   if let Some(volume) = &panel.volume
      && let Some(row) = volume_row(panel.id, volume)
   {
      card = push_div(card, row);
   }
   if !panel.buttons.is_empty() {
      let mut row = h_row(0.0, true)?;
      style_div(&mut row, |s| {
         s.length(s.at.size[0], W_FULL);
         s.length(s.at.size[1], gpui_px(buttons_px(panel)));
         s.float(s.at.flex_shrink, 0.0);
         s.set(s.at.align_items, ALIGN_CENTER);
      });
      let icon_size = icon_px(panel).map_or_else(|| gpui_rems(ICON_REMS), gpui_px);
      for (at, button) in panel.buttons.iter().enumerate() {
         let color = if button.active { accent } else { icon };
         let hover = hover.map(|hover| (hover, panel.id, at));
         if let Some(cell) = button_cell(button, icon_size, color, accent, hover) {
            row = push_div(row, cell);
         }
      }
      if panel.hover_controls {
         hide_until_hovered(&mut row, panel.id);
      }
      card = push_div(card, row);
   }
   Some(card)
}

/// Keeps `div` at its own height in the card's column: a shrunk part still
/// paints its text at full height, over the part after it.
fn fixed(mut div: RawDiv) -> RawDiv {
   style_div(&mut div, |s| s.float(s.at.flex_shrink, 0.0));
   div
}

/// `url` filling the panel behind its parts, dimmed, clipped and rounded like
/// the card.
fn background(url: &str, radius: f32) -> Option<RawDiv> {
   let mut layer = raw_div()?;
   style_div(&mut layer, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      s.set(s.at.overflow_y, OVERFLOW_HIDDEN);
      s.lengths(&s.at.corner_radii, gpui_px(radius));
      s.float(s.at.opacity, BACKGROUND_OPACITY);
   });
   if let Some(mut image) = crate::gpui::image_filling_rounded(url, radius) {
      push_any(&mut layer, &mut image);
   }
   Some(layer)
}

/// The image drawn large and centered above the text.
fn expanded_image(url: &str, id: Option<u64>) -> Option<RawDiv> {
   let mut row = h_row(0.0, false)?;
   style_div(&mut row, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.size[1], gpui_px(EXPANDED_PX));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.justify_content, JUSTIFY_CENTER);
   });
   let mut frame = image_frame(url, EXPANDED_PX, id)?;
   style_div(&mut frame, |s| s.float(s.at.flex_shrink, 0.0));
   Some(push_div(row, frame))
}

/// `url` in a `px` square with rounded corners, pressable under `id`.
fn image_frame(url: &str, px: f32, id: Option<u64>) -> Option<RawDiv> {
   let mut frame = raw_div()?;
   style_div(&mut frame, |s| {
      s.length(s.at.size[0], gpui_px(px));
      s.length(s.at.size[1], gpui_px(px));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      s.lengths(&s.at.corner_radii, gpui_px(IMAGE_RADIUS_PX));
   });
   if let Some(mut image) = image_any(url, px, px, 0.0) {
      push_any(&mut frame, &mut image);
   }
   if let Some(id) = id {
      pressable(&mut frame, id);
   }
   Some(frame)
}

/// Keeps `row` see-through until the pointer is over it. Builds without a
/// native hover style keep it shown.
fn hide_until_hovered(row: &mut RawDiv, panel: u64) {
   #[cfg(x86_desktop)]
   if crate::gpui::supports_hover_style() {
      style_div(row, |s| s.float(s.at.opacity, 0.0));
      let id = format!("fourcord-panel-{panel}-controls");
      if !crate::gpui::hover_style(row, &id, |s| s.float(s.at.opacity, 1.0)) {
         style_div(row, |s| s.float(s.at.opacity, 1.0));
      }
   }
   #[cfg(not(x86_desktop))]
   let _ = (row, panel);
}

/// Makes `div` report presses and right clicks under `id`.
fn pressable(div: &mut RawDiv, id: u64) {
   style_div(div, |s| s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND));
   // The id is never 0, so the data pointer is never null.
   modal::listen_mouse_down(div, id as *mut u8, &MOUSE_VTBL);
}

/// A line of `pieces` in `size` px text and `color`, the pressable ones
/// pressable.
fn piece_line(
   pieces: &[Piece],
   size: f32,
   line_px: f32,
   color: [f32; 4],
   weight: Option<f32>,
) -> Option<RawDiv> {
   let mut row = h_row(0.0, false)?;
   style_div(&mut row, |s| {
      s.length(s.at.size[0], W_FULL);
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
      s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
   });
   for piece in pieces {
      let mut part = raw_div()?;
      style_div(&mut part, |s| {
         s.length(s.at.font_size, gpui_px(size));
         s.length(s.at.line_height, gpui_px(line_px));
         s.hsla(s.at.text_color, color);
         if let Some(weight) = weight
            && let Some(field) = s.at.font_weight
         {
            s.float(field, weight);
         }
      });
      let mut text = str_to_any(&piece.text)?;
      push_any(&mut part, &mut text);
      if let Some(id) = piece.id {
         pressable(&mut part, id);
      }
      row = push_div(row, part);
   }
   Some(row)
}

/// The title over the subtitle and the extra lines: Mana's text block for
/// plain text with a subtitle (it always draws the subtitle's line), or lines
/// of pieces.
fn text_lines(panel: &Panel) -> Option<RawDiv> {
   let style = &panel.style;
   let styled = style.title_color.is_some()
      || style.subtitle_color.is_some()
      || style.title_weight.is_some()
      || style.title_size.is_some()
      || style.subtitle_size.is_some();
   if panel.title_pieces.is_empty()
      && panel.subtitle_pieces.is_empty()
      && !panel.subtitle.is_empty()
      && panel.lines.is_empty()
      && !styled
   {
      return text_block(&panel.title, &panel.subtitle);
   }
   let palette = mana_theme::fourcord_palette();
   let text = resolve(style.title_color.as_deref(), &palette)
      .unwrap_or_else(|| mana_theme::color_to_hsla(palette.text, None));
   let muted = mana_theme::color_to_hsla(palette.text_muted, None);
   let sub = resolve(style.subtitle_color.as_deref(), &palette).unwrap_or(muted);
   let (title_size, small) = font_px(style);
   let (title_line, small_line) = line_px(style);
   let plain = |text: &str| {
      vec![Piece {
         text: text.to_owned(),
         id:   None,
      }]
   };
   let mut block = v_stack(0.0)?;
   style_div(&mut block, |s| {
      s.length(s.at.size[0], W_FULL);
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
   });
   let title = if panel.title_pieces.is_empty() { &plain(&panel.title) } else { &panel.title_pieces };
   let weight = Some(style.title_weight.map_or(600.0, |w| w.clamp(100.0, 900.0)));
   block = push_div(
      block,
      piece_line(title, title_size, title_line, text, weight)?,
   );
   if has_subtitle(panel) {
      let subtitle =
         if panel.subtitle_pieces.is_empty() { &plain(&panel.subtitle) } else { &panel.subtitle_pieces };
      block = push_div(block, piece_line(subtitle, small, small_line, sub, None)?);
   }
   for line in &panel.lines {
      block = push_div(block, piece_line(line, small, small_line, sub, None)?);
   }
   Some(block)
}

/// The panel's title over its subtitle, after its image when it has one.
fn heading(panel: &Panel) -> Option<RawDiv> {
   let text = text_lines(panel)?;
   let Some(url) = panel.image.as_ref().filter(|_| !panel.image_expanded) else {
      return Some(text);
   };
   let mut row = h_row(IMAGE_GAP_PX, false)?;
   style_div(&mut row, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.size[1], gpui_px(heading_px(panel)));
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   if let Some(frame) = image_frame(url, image_px(panel), panel.image_id) {
      row = push_div(row, frame);
   }
   Some(push_div(row, text))
}

/// Whether a seek slider can be drawn on this build.
fn seekable() -> bool {
   crate::gpui::hosted::has_slider()
}

/// The inline volume slider: Discord's slider in a row of its own. None where the build
/// has no slider, so the plugin's volume buttons are all there is.
fn volume_row(panel: u64, volume: &Volume) -> Option<RawDiv> {
   if !seekable() {
      return None;
   }
   let app = crate::gpui::current_app();
   let id = format!("fourcord-panel-{panel}-volume");
   let (slider, dragged) = modal::free_slider(&id, app, volume.value.clamp(0.0, 1.0))?;
   if let Some(fraction) = dragged {
      send(volume.slider, Press::Seek(fraction));
   }
   let mut row = h_row(0.0, false)?;
   style_div(&mut row, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.size[1], gpui_px(SLIDER_PX));
      s.float(s.at.flex_shrink, 0.0);
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   Some(push_div(row, slider))
}

/// A bar in the theme's border color filled in its accent color, or
/// Discord's slider when it seeks, over a row with the start and end labels
/// in its muted text color.
fn progress_bar(
   panel: u64,
   progress: &Progress,
   track: [f32; 4],
   fill: [f32; 4],
   muted: [f32; 4],
) -> Option<RawDiv> {
   let mut part = v_stack(TIMES_GAP_PX)?;
   let slider = progress.seek.filter(|_| seekable()).and_then(|seek| {
      let app = crate::gpui::current_app();
      let id = format!("fourcord-panel-{panel}-seek");
      let (slider, dragged) = modal::free_slider(&id, app, progress.value.clamp(0.0, 1.0))?;
      if let Some(fraction) = dragged {
         send(seek, Press::Seek(fraction));
      }
      Some(slider)
   });
   let tall = progress.seek.is_some() && seekable();
   style_div(&mut part, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.size[1], gpui_px(if tall { SEEK_PX } else { PROGRESS_PX }));
      s.float(s.at.flex_shrink, 0.0);
   });
   if let Some(slider) = slider {
      // The slider gets a row of its own, centered in it, so the times row
      // below starts under the slider's full height instead of over it.
      let mut row = h_row(0.0, false)?;
      style_div(&mut row, |s| {
         s.length(s.at.size[0], W_FULL);
         s.length(s.at.size[1], gpui_px(SLIDER_PX));
         s.float(s.at.flex_shrink, 0.0);
         s.set(s.at.align_items, ALIGN_CENTER);
      });
      part = push_div(part, push_div(row, slider));
   } else {
      let mut bar = raw_div()?;
      style_div(&mut bar, |s| {
         s.length(s.at.size[0], W_FULL);
         s.length(s.at.size[1], gpui_px(BAR_PX));
         s.lengths(&s.at.corner_radii, gpui_px(BAR_PX / 2.0));
         s.solid_background(track);
      });
      let mut filled = raw_div()?;
      style_div(&mut filled, |s| {
         s.length(
            s.at.size[0],
            crate::gpui::fraction(progress.value.clamp(0.0, 1.0)),
         );
         s.length(s.at.size[1], gpui_px(BAR_PX));
         s.lengths(&s.at.corner_radii, gpui_px(BAR_PX / 2.0));
         s.solid_background(fill);
      });
      bar = push_div(bar, filled);
      part = push_div(part, bar);
   }
   let mut times = h_row(0.0, true)?;
   style_div(&mut times, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.size[1], gpui_px(TIMES_PX));
      s.float(s.at.flex_shrink, 0.0);
   });
   for text in [&progress.start, &progress.end] {
      let mut label = raw_div()?;
      style_div(&mut label, |s| {
         s.length(s.at.font_size, gpui_px(12.0));
         s.length(s.at.line_height, gpui_px(TIMES_PX));
         s.hsla(s.at.text_color, muted);
      });
      let mut text = str_to_any(text)?;
      push_any(&mut label, &mut text);
      times = push_div(times, label);
   }
   Some(push_div(part, times))
}

/// A button drawn like the chat bar's: its icon in Discord's interactive icon
/// color, or its label in that color without one.
fn button_cell(
   button: &Button,
   icon_size: u64,
   color: [f32; 4],
   accent: [f32; 4],
   hover: Option<([f32; 4], u64, usize)>,
) -> Option<RawDiv> {
   let mut cell = h_row(2.0, false)?;
   style_div(&mut cell, |s| {
      s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
      s.lengths(&s.at.padding, gpui_px(4.0));
      if hover.is_some() {
         s.lengths(&s.at.corner_radii, gpui_px(IMAGE_RADIUS_PX));
      }
   });
   // Builds without a native hover style draw no hover.
   #[cfg(x86_desktop)]
   if let Some((fill, panel, at)) = hover
      && crate::gpui::supports_hover_style()
   {
      let id = format!("fourcord-panel-{panel}-button-{at}");
      let _ = crate::gpui::hover_style(&mut cell, &id, |s| s.solid_background(fill));
   }
   #[cfg(not(x86_desktop))]
   let _ = hover;
   if let Some(mut icon) = button
      .icon
      .and_then(|path| svg_any(path, icon_size, color))
   {
      push_any(&mut cell, &mut icon);
   } else {
      let mut label = raw_div()?;
      style_div(&mut label, |s| {
         s.length(s.at.font_size, gpui_px(13.0));
         s.length(s.at.line_height, gpui_px(18.0));
         s.hsla(s.at.text_color, color);
      });
      let mut text = str_to_any(&button.label)?;
      push_any(&mut label, &mut text);
      cell = push_div(cell, label);
   }
   if let Some(badge) = button.badge.as_deref().filter(|badge| !badge.is_empty()) {
      let mut label = raw_div()?;
      style_div(&mut label, |s| {
         s.length(s.at.font_size, gpui_px(10.0));
         s.length(s.at.line_height, gpui_px(12.0));
         s.hsla(s.at.text_color, accent);
      });
      let mut text = str_to_any(badge)?;
      push_any(&mut label, &mut text);
      cell = push_div(cell, label);
   }
   pressable(&mut cell, button.id);
   Some(cell)
}

/// A press on a panel button. It is zero-sized, so the button's id rides in its
/// data pointer, which GPUI never reads or frees.
static MOUSE_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     mouse_press as *const c_void,
   call_mut:      mouse_press as *const c_void,
   call:          mouse_press as *const c_void,
   extra:         ptr::null(),
};

const unsafe extern "C" fn noop_drop(_data: *mut u8) {}

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn mouse_press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = panic::catch_unwind(|| {
      if phase == modal::PHASE_BUBBLE && modal::hovered(hitbox, window) {
         let id = data as u64;
         // SAFETY: GPUI passes the live `MouseDownEvent`, whose button byte
         // sits at `BUTTON` (as the composer buttons read it).
         let right = !event.is_null()
            && unsafe { event.add(crate::double_click::BUTTON).read() }
               == crate::double_click::RIGHT;
         if right {
            // SAFETY: as above.
            unsafe { crate::popup_menu::note_right_click(event, false) };
         }
         send(id, if right { Press::Context } else { Press::Click });
      }
   });
}

/// Hands what happened to part `id` to the one worker that calls into the
/// plugins.
fn send(id: u64, what: Press) {
   static WORKER: OnceLock<mpsc::Sender<(u64, Press, Instant)>> = OnceLock::new();
   let worker = WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<(u64, Press, Instant)>();
      let _ = std::thread::Builder::new()
         .name("fourcord-user-panel".to_owned())
         .spawn(move || {
            while let Ok((id, what, pressed)) = rx.recv() {
               if id & phoenix_runtime::wasm::OWNED != 0 {
                  // Wasm panels only take presses.
                  if matches!(what, Press::Click) {
                     phoenix_runtime::wasm_button_pressed(id);
                  }
               } else if let Some(engine) = phoenix_runtime::engine() {
                  let reached = pressed.elapsed();
                  {
                     /// Clears `IN_PRESS` however the handler ends, a
                     /// panic included.
                     struct Pressing;
                     impl Drop for Pressing {
                        fn drop(&mut self) {
                           IN_PRESS.set(false);
                        }
                     }
                     IN_PRESS.set(true);
                     let _pressing = Pressing;
                     js::ui::press_user_panel_button(&engine, id, what);
                  }
                  drop(engine);
                  if !matches!(what, Press::Seek(_)) {
                     note_press(reached, pressed.elapsed());
                  }
               }
            }
         });
      tx
   });
   let _ = worker.send((id, what, Instant::now()));
}

/// A press slower than this to reach the plugin and run its handler is a warning, so it shows
/// in `fourcord.log`; quicker ones log at debug.
const SLOW_PRESS: Duration = Duration::from_millis(150);

/// Logs where a press's time went: the queue and the wait for the engine (another plugin's
/// callback, a promise settling), then the handler, which ends after its optimistic
/// `update`.
fn note_press(reached: Duration, done: Duration) {
   let handler = done.saturating_sub(reached);
   if done >= SLOW_PRESS {
      log::warn!(
         "user panel: a press took {} ms to reach the plugin (engine busy) and its handler {} ms",
         reached.as_millis(),
         handler.as_millis()
      );
   } else {
      log::debug!(
         "user panel: press reached the plugin in {} ms, handler {} ms",
         reached.as_millis(),
         handler.as_millis()
      );
   }
}

/// When the last press's update asked for a redraw, so [`join`] can tell how long its frame
/// took. Stamped in [`redraw_now`] while a handler runs, not after the handler returns: a frame
/// drawn between the two found no stamp, and the next (second-by-second progress) frame then
/// claimed it, which read as a 0.2-2 s delay the redraw never had.
static PRESSED: Mutex<Option<Instant>> = Mutex::new(None);

thread_local! {
   /// Whether this thread is inside a press's handler.
   static IN_PRESS: Cell<bool> = const { Cell::new(false) };
}

/// Logs how long the frame after a press took to draw the panels (the redraw's share).
fn note_drawn() {
   let Some(at) = PRESSED.lock().unwrap_or_else(PoisonError::into_inner).take() else {
      return;
   };
   let took = at.elapsed();
   if took >= SLOW_PRESS {
      log::warn!("user panel: drawn {} ms after a press's update", took.as_millis());
   } else {
      log::debug!("user panel: drawn {} ms after a press's update", took.as_millis());
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   /// The spacer holds every part the card stacks, so none spills past it.
   #[test]
   fn height_holds_every_part() {
      let panel = Panel {
         title: "t".to_owned(),
         subtitle: "s".to_owned(),
         lines: vec![Vec::new(), Vec::new()],
         progress: Some(Progress {
            value: 0.5,
            start: String::new(),
            end:   String::new(),
            seek:  None,
         }),
         buttons: vec![Button {
            id:     1,
            label:  String::new(),
            icon:   None,
            active: false,
            badge:  None,
         }],
         ..Panel::default()
      };
      let text = 2.0f32.mul_add(SUBTITLE_LINE_PX, TEXT_PX);
      let want = FRAME_PX + text + GAP_PX + PROGRESS_PX + GAP_PX + BUTTONS_PX;
      assert!((height(&panel) - want).abs() < f32::EPSILON);
   }

   /// A cover taller than the text sets the heading's height; smaller fonts, gap and icons
   /// shrink the rest.
   #[test]
   fn sizes_follow_the_style() {
      let panel = Panel {
         image: Some("https://i.scdn.co/x".to_owned()),
         title: "t".to_owned(),
         subtitle: "s".to_owned(),
         buttons: vec![Button {
            id:     1,
            label:  String::new(),
            icon:   None,
            active: false,
            badge:  None,
         }],
         style: Style {
            image_size: Some(56.0),
            title_size: Some(13.0),
            subtitle_size: Some(11.0),
            gap: Some(3.0),
            icon_size: Some(16.0),
            ..Style::default()
         },
         ..Panel::default()
      };
      assert!((text_px(&panel) - 36.0).abs() < f32::EPSILON);
      let want = FRAME_PX + 56.0 + 3.0 + 24.0;
      assert!((height(&panel) - want).abs() < f32::EPSILON);
   }

   /// spotify-controls' minimized card, with `subtitle` under its title.
   fn small_card(subtitle: &str) -> Panel {
      Panel {
         image: Some("https://i.scdn.co/x".to_owned()),
         title: "t".to_owned(),
         subtitle: subtitle.to_owned(),
         progress: Some(Progress {
            value: 0.5,
            start: String::new(),
            end:   String::new(),
            seek:  None,
         }),
         buttons: vec![Button {
            id:     1,
            label:  String::new(),
            icon:   None,
            active: false,
            badge:  None,
         }],
         style: Style {
            image_size: Some(20.0),
            title_size: Some(10.0),
            subtitle_size: Some(9.0),
            padding: Some(2.0),
            gap: Some(2.0),
            icon_size: Some(11.0),
            ..Style::default()
         },
         ..Panel::default()
      }
   }

   /// A panel without a subtitle neither counts nor draws its line; one with a subtitle keeps
   /// it, so its height is as before.
   #[test]
   fn no_subtitle_no_line() {
      let alone = small_card("");
      let with = small_card("s");
      // A 10 px title on a 16 px line, a 9 px subtitle on a 15 px one.
      assert!((text_px(&alone) - 16.0).abs() < f32::EPSILON);
      assert!((text_px(&with) - 31.0).abs() < f32::EPSILON);
      // The 20 px cover outgrows the lone title. Gaps of 2, 11 px icons in 19 px cells, and
      // padding 2 takes 6 px off each side of the frame's default 8.
      let rest = 2.0 + PROGRESS_PX + 2.0 + 19.0 - 12.0;
      assert!((height(&alone) - (FRAME_PX + 20.0 + rest)).abs() < f32::EPSILON);
      assert!((height(&with) - (FRAME_PX + 31.0 + rest)).abs() < f32::EPSILON);
   }
}
