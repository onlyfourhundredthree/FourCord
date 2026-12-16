//! The notice bar `phoenix.ui.showNotice` draws across the top of the window,
//! like the one Discord shows for its own notices (and Vencord's `showNotice`):
//! a coloured strip with a message, an optional button and a close cross. It
//! stays until it is closed, and the next one waits behind it until then.
//!
//! It is drawn as an overlay in the same place as [`crate::notices`]' banners,
//! so it needs the overlay hook those use.

use std::{
   ffi::c_void,
   sync::{
      Mutex,
      MutexGuard,
      PoisonError,
      atomic::{
         AtomicU64,
         Ordering,
      },
   },
};

use crate::gpui::{
   self,
   BtnSize,
   BtnVariant,
   RawDiv,
   RcFnVtbl,
   argb_to_hsla,
   gpui_px,
};

/// Below the window's title bar.
const TOP: f32 = 32.0;
const HEIGHT: f32 = 36.0;
const POSITION_ABSOLUTE: u8 = 1;
/// `CursorStyle::PointingHand`, GPUI's sixth cursor.
const CURSOR_POINTING_HAND: u8 = 5;
/// Where bar IDs start, far above the banners' own.
const FIRST_ID: u64 = 1 << 40;

/// Discord's notice colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
   Brand,
   Info,
   Positive,
   Warning,
   Danger,
}

impl Color {
   pub fn parse(name: &str) -> Option<Self> {
      Some(match name {
         "brand" => Self::Brand,
         "info" => Self::Info,
         "positive" | "success" => Self::Positive,
         "warning" => Self::Warning,
         "danger" | "critical" => Self::Danger,
         _ => return None,
      })
   }

   /// The strip's and its text's ARGB.
   const fn palette(self) -> (u32, u32) {
      const DARK: u32 = 0xff1e_1f22;
      const LIGHT: u32 = 0xffff_ffff;
      match self {
         Self::Brand => (0xff58_65f2, LIGHT),
         Self::Info => (0xff00_8cd5, LIGHT),
         Self::Positive => (0xff23_a55a, LIGHT),
         Self::Warning => (0xfff0_b232, DARK),
         Self::Danger => (0xfff2_3f43, LIGHT),
      }
   }
}

pub struct Bar {
   pub id:      u64,
   /// The plugin that showed it.
   pub plugin:  String,
   pub message: String,
   pub color:   Color,
   /// The label of the button, when it has one.
   pub button:  Option<String>,
}

static BARS: Mutex<Vec<Bar>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(FIRST_ID);

fn bars() -> MutexGuard<'static, Vec<Bar>> {
   BARS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Queues a bar and returns its ID, or `None` when the overlay can't draw.
pub fn show(plugin: &str, message: &str, color: Color, button: Option<String>) -> Option<u64> {
   if !crate::notices::drawable() {
      return None;
   }
   let id = NEXT.fetch_add(1, Ordering::Relaxed);
   bars().push(Bar {
      id,
      plugin: plugin.to_owned(),
      message: message.to_owned(),
      color,
      button,
   });
   crate::modal::refresh_overlays();
   Some(id)
}

/// Closes bar `id`. Whether it was there.
pub fn dismiss(id: u64) -> bool {
   let mut bars = bars();
   let before = bars.len();
   bars.retain(|bar| bar.id != id);
   let gone = bars.len() != before;
   drop(bars);
   if gone {
      crate::modal::refresh_overlays();
   }
   gone
}

pub fn is_shown(id: u64) -> bool {
   bars().iter().any(|bar| bar.id == id)
}

/// Drops the bars `plugin` showed.
pub fn remove_plugin(plugin: &str) {
   let mut bars = bars();
   let before = bars.len();
   bars.retain(|bar| bar.plugin != plugin);
   let gone = bars.len() != before;
   drop(bars);
   if gone {
      crate::modal::refresh_overlays();
   }
}

static BUTTON_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: std::ptr::null(),
   size:          size_of::<u64>(),
   align:         align_of::<u64>(),
   call_once:     button_callback as *const c_void,
   call_mut:      button_callback as *const c_void,
   call:          button_callback as *const c_void,
   extra:         std::ptr::null(),
};

/// Mana `Button::on_click` calls `Fn::call(&self, event, window, app)`.
unsafe extern "C" fn button_callback(
   self_ptr: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if self_ptr.is_null() {
      return;
   }
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: `self_ptr` points to the `u64` in the button's `RcInner`.
      let id = unsafe { *self_ptr };
      dismiss(id);
      // Off the render thread, like the banners' buttons.
      std::thread::spawn(move || crate::js::notice_bar::press(id));
   });
}

/// The close cross's mouse-down listener, zero-sized: the bar's ID rides in
/// its data pointer, which GPUI never reads or frees.
static CLOSE_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     close_press as *const c_void,
   call_mut:      close_press as *const c_void,
   call:          close_press as *const c_void,
   extra:         std::ptr::null(),
};

const unsafe extern "C" fn noop_drop(_data: *mut u8) {}

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn close_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_BUBBLE && crate::modal::hovered(hitbox, window) {
         let id = data as u64;
         dismiss(id);
         // A close is an answer too: the plugin hears of it as it does of the button.
         std::thread::spawn(move || crate::js::notice_bar::closed(id));
      }
   });
}

fn text(text: &str, argb: u32, font_px: f32) -> Option<RawDiv> {
   let mut div = gpui::raw_div()?;
   gpui::style_div(&mut div, |s| {
      s.length(s.at.font_size, gpui_px(font_px));
      s.length(s.at.line_height, gpui_px(font_px + 5.0));
      s.hsla(s.at.text_color, argb_to_hsla(argb));
   });
   let mut any = gpui::str_to_any(text)?;
   gpui::push_any(&mut div, &mut any).then_some(div)
}

/// The first bar waiting, drawn across the top of the window, or `None` when
/// there is none.
///
/// # Safety
///
/// Called during a GPUI render with its live `window` and `app` pointers.
pub unsafe fn build(_window: *mut c_void, _app: *mut c_void) -> Option<RawDiv> {
   let (id, message, color, button) = {
      let bars = bars();
      let bar = bars.first()?;
      (bar.id, bar.message.clone(), bar.color, bar.button.clone())
   };
   let (background, foreground) = color.palette();

   let mut words = text(&message, foreground, 14.0)?;
   gpui::style_div(&mut words, |s| {
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
   });
   let mut row = gpui::h_row(12.0, true)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], gpui::fraction(1.0));
      s.length(s.at.min_size[1], gpui_px(HEIGHT));
      s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(16.0));
      s.lengths(&[s.at.padding[0], s.at.padding[2]], gpui_px(4.0));
      s.solid_background(argb_to_hsla(background));
   });
   row = gpui::push_div(row, words);

   let mut tail = gpui::h_row(8.0, false)?;
   if let Some(label) = button
      && let Some(button) = gpui::build_raw_button(
         "fourcord-notice-bar-button",
         &label,
         BtnVariant::Secondary,
         BtnSize::Small,
         &raw const BUTTON_VTBL,
         id,
      )
   {
      tail = gpui::push_raw_button(tail, button);
   }
   let mut cross = text("\u{d7}", foreground, 20.0)?;
   gpui::style_div(&mut cross, |s| {
      s.lengths(&[s.at.padding[1], s.at.padding[3]], gpui_px(4.0));
      s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
   });
   if !crate::modal::listen_mouse_down(&mut cross, id as *mut u8, &CLOSE_VTBL) {
      return None;
   }
   tail = gpui::push_div(tail, cross);
   row = gpui::push_div(row, tail);

   let mut strip = gpui::v_stack(0.0)?;
   gpui::style_div(&mut strip, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(TOP));
      s.length(s.at.inset[1], gpui_px(0.0));
      s.length(s.at.inset[3], gpui_px(0.0));
   });
   // A press on the bar stays on it, as on the banners.
   crate::modal::swallow_presses(&mut strip);
   Some(gpui::push_div(strip, row))
}
