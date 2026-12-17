//! `phoenix.ui.popupMenu`: a small menu like Discord's context menus, opened
//! over the spot a plugin button was right clicked, bottom-left corner on the
//! pointer, so a button at the bottom of the window gets it above itself.
//!
//! It is drawn with the window's overlays. A press on a row picks it; a press
//! anywhere else closes the menu and goes no further, like Discord's own.

use std::{
   ffi::c_void,
   sync::{
      Arc,
      Mutex,
      PoisonError,
   },
   time::{
      Duration,
      Instant,
   },
};

use crate::{
   gpui::{
      self,
      RawDiv,
      RcFnVtbl,
      argb_to_hsla,
      gpui_px,
   },
   mana_theme::{
      color_to_argb,
      color_to_hsla,
      fourcord_palette,
   },
   modal::Choice,
};

/// One row of a popup menu.
pub struct Item {
   pub label:   String,
   /// A checkbox at the row's end, ticked or not; `None` draws none.
   pub checked: Option<bool>,
   pub danger:  bool,
}

struct Open {
   items:   Vec<Item>,
   /// Window pixels the menu's bottom-left corner sits at.
   at:      (f32, f32),
   /// Opened from an account row button: the menu goes in the user area,
   /// right above the account row, since the channel list's foot paints over
   /// the window's overlays there.
   account: bool,
   choice:  Arc<Choice>,
}

/// Where a plugin button was right clicked, whether it is in the account row,
/// and when.
struct RightClick {
   at:      (f32, f32),
   account: bool,
   when:    Instant,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);
/// The last right click on a plugin button, in window pixels.
static LAST_RIGHT_CLICK: Mutex<Option<RightClick>> = Mutex::new(None);
/// A right click older than this opens no menu at it: the plugin answered
/// something else.
const CLICK_FRESH: Duration = Duration::from_secs(15);

const POSITION_ABSOLUTE: u8 = 1;
const DISPLAY_FLEX: u8 = 1;
/// Taffy's `JustifyContent::FlexEnd`.
const JUSTIFY_FLEX_END: u8 = 3;
const ALIGN_CENTER: u8 = 4;
/// `CursorStyle::PointingHand`.
const CURSOR_POINTING_HAND: u8 = 5;

/// Notes where a plugin button was right clicked, from GPUI's
/// `MouseDownEvent`, whose `position` leads it; `account` when the button is
/// in the account row.
///
/// # Safety
/// `event` is GPUI's live `MouseDownEvent`.
pub unsafe fn note_right_click(event: *const u8, account: bool) {
   if event.is_null() {
      return;
   }
   // SAFETY: the event's `Point<Pixels>`, two `f32`s at its start.
   let (x, y) = unsafe {
      (
         event.cast::<f32>().read_unaligned(),
         event.add(4).cast::<f32>().read_unaligned(),
      )
   };
   let sane = |v: f32| v.is_finite() && (0.0..100_000.0).contains(&v);
   if sane(x) && sane(y) {
      *LAST_RIGHT_CLICK.lock().unwrap_or_else(PoisonError::into_inner) = Some(RightClick {
         at: (x, y),
         account,
         when: Instant::now(),
      });
   }
}

/// Opens a menu of `items` at the last right click and waits up to `timeout`
/// for the picked row's index; -1 when it closes otherwise. `None` when there
/// is no recent right click or no overlay to draw it on, so the caller can ask
/// another way.
pub fn ask(items: Vec<Item>, timeout: Duration) -> Option<i32> {
   if items.is_empty() || !crate::modal::hooked() {
      return None;
   }
   let click = LAST_RIGHT_CLICK
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take()
      .filter(|click| click.when.elapsed() < CLICK_FRESH)?;
   let account = click.account && crate::user_panel::hooked();
   let choice = Arc::new(Choice::new());
   {
      let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(old) = open.take() {
         old.choice.pick(-1);
      }
      *open = Some(Open {
         items,
         at: click.at,
         account,
         choice: Arc::clone(&choice),
      });
   }
   redraw();
   let picked = choice.wait(timeout).unwrap_or(-1);
   close(&choice);
   Some(picked)
}

/// Closes the menu `choice` answers, if it is still the open one.
fn close(choice: &Arc<Choice>) {
   let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
   if open.as_ref().is_some_and(|menu| Arc::ptr_eq(&menu.choice, choice)) {
      *open = None;
      drop(open);
      redraw();
   }
}

/// Answers the open menu with `index` and closes it.
fn finish(index: i32) {
   let open = OPEN.lock().unwrap_or_else(PoisonError::into_inner).take();
   if let Some(menu) = open {
      menu.choice.pick(index);
      redraw();
   }
}

/// Draws the window again now. The overlays' own redraw waits for something
/// else to draw the workspace, which left the menu unseen until then.
fn redraw() {
   crate::modal::refresh_overlays();
   // The user area, where an account row button's menu goes.
   crate::accessories::invalidate_discord_windows();
   crate::modal::force_redraw();
}

const unsafe extern "C" fn noop_drop(_data: *mut u8) {}

/// A row's mouse-down listener; its index plus one rides in the data pointer.
static ROW_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     row_press as *const c_void,
   call_mut:      row_press as *const c_void,
   call:          row_press as *const c_void,
   extra:         std::ptr::null(),
};

/// The full-window catcher's listener, which closes the menu.
static CATCHER_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     catcher_press as *const c_void,
   call_mut:      catcher_press as *const c_void,
   call:          catcher_press as *const c_void,
   extra:         std::ptr::null(),
};

/// Rust ABI like the `Fn::call` slot it fills, see `modal::scrim_press`.
unsafe fn row_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_BUBBLE && crate::modal::hovered(hitbox, window) {
         let index = (data as usize).wrapping_sub(1);
         finish(i32::try_from(index).unwrap_or(-1));
      }
   });
}

/// Rust ABI like the `Fn::call` slot it fills. Rows bubble first, so a press
/// that picked one finds the menu already closed.
unsafe fn catcher_press(
   _data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != crate::modal::PHASE_BUBBLE {
         return;
      }
      let in_user_area = OPEN
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_ref()
         .is_some_and(|menu| menu.account);
      if in_user_area {
         // The menu's rows are in another layer, which may get the press after
         // this one: the press goes on, and the menu closes a moment later
         // unless a row picked first.
         if crate::modal::hovered(hitbox, window) {
            std::thread::spawn(|| {
               std::thread::sleep(Duration::from_millis(60));
               finish(-1);
            });
         }
         return;
      }
      // SAFETY: GPUI's live hitbox, window and app.
      if unsafe { crate::modal::stop_press(hitbox, window, app) } {
         finish(-1);
      }
   });
}

fn text(label: &str, argb: u32, font_px: f32) -> Option<RawDiv> {
   let mut div = gpui::raw_div()?;
   gpui::style_div(&mut div, |s| {
      s.length(s.at.font_size, gpui_px(font_px));
      s.length(s.at.line_height, gpui_px(font_px + 4.0));
      s.hsla(s.at.text_color, argb_to_hsla(argb));
   });
   let mut any = gpui::str_to_any(label)?;
   gpui::push_any(&mut div, &mut any).then_some(div)
}

/// A checkbox like Discord's menu checkboxes: a rounded square, filled with
/// the accent and ticked when `checked`.
fn checkbox(checked: bool) -> Option<RawDiv> {
   let pal = fourcord_palette();
   let mut bx = gpui::raw_div()?;
   gpui::style_div(&mut bx, |s| {
      s.lengths(&s.at.size, gpui_px(18.0));
      s.lengths(&s.at.corner_radii, gpui_px(4.0));
      s.set(s.at.display, DISPLAY_FLEX);
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.justify_content, ALIGN_CENTER);
      if checked {
         s.solid_background(color_to_hsla(pal.accent, None));
      } else {
         s.lengths(&s.at.border_widths, gpui_px(2.0));
         s.hsla(s.at.border_color, color_to_hsla(pal.text_muted, None));
      }
   });
   if checked {
      bx = gpui::push_div(bx, text("\u{2713}", 0xFFFF_FFFF, 13.0)?);
   }
   Some(bx)
}

fn row(index: usize, item: &Item) -> Option<RawDiv> {
   let pal = fourcord_palette();
   let color = if item.danger { pal.danger } else { pal.text };
   let mut row = gpui::h_row(16.0, true)?;
   row = gpui::push_div(row, text(&item.label, color_to_argb(color), 14.0)?);
   if let Some(checked) = item.checked {
      row = gpui::push_div(row, checkbox(checked)?);
   }
   gpui::style_div(&mut row, |s| {
      s.pad_xy(8.0, 6.0);
      // Fixed, so the room the user area makes for the menu fits it exactly.
      s.length(s.at.size[1], gpui_px(ROW_PX));
      s.lengths(&s.at.corner_radii, gpui_px(4.0));
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND);
   });
   #[cfg(all(windows, x86_desktop))]
   gpui::hover_background(
      &mut row,
      &format!("fourcord-popup-row-{index}"),
      color_to_hsla(pal.text_muted, Some(0.12)),
   );
   crate::modal::listen_mouse_down(&mut row, (index + 1) as *mut u8, &ROW_VTBL).then_some(row)
}

/// A row's height, and the room between rows.
const ROW_PX: f32 = 32.0;
const ROW_GAP_PX: f32 = 2.0;

/// How tall a menu of `rows` rows draws: its rows, the room between them, and
/// the card's 6 of padding and 1 of border each side.
fn menu_height(rows: usize) -> f32 {
   let rows = rows as f32;
   rows.mul_add(ROW_PX, (rows - 1.0).max(0.0) * ROW_GAP_PX) + 14.0
}

/// Whether a menu of `rows` rows fits above a pointer `y` pixels down the
/// window.
fn opens_above(y: f32, rows: usize) -> bool {
   y - 4.0 >= menu_height(rows)
}

#[cfg(test)]
mod tests {
   use super::opens_above;

   #[test]
   fn a_menu_near_the_top_opens_below_the_pointer() {
      assert!(opens_above(700.0, 3));
      assert!(!opens_above(40.0, 1));
      assert!(!opens_above(90.0, 3));
   }
}

/// The menu's card: its rows on the menu background, in a thin border.
fn card(menu: &Open, min_width: f32) -> Option<RawDiv> {
   let pal = fourcord_palette();
   let mut card = gpui::v_stack(ROW_GAP_PX)?;
   gpui::style_div(&mut card, |s| {
      s.lengths(&s.at.padding, gpui_px(6.0));
      s.length(s.at.min_size[0], gpui_px(min_width));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(s.at.border_color, color_to_hsla(pal.border, None));
      s.solid_background(color_to_hsla(pal.bg_code, Some(1.0)));
   });
   for (index, item) in menu.items.iter().enumerate() {
      card = gpui::push_div(card, row(index, item)?);
   }
   // Presses on the card's padding stop there rather than closing it.
   crate::modal::swallow_presses(&mut card);
   Some(card)
}

/// An account row button's open menu, for the user area to lay right above
/// the account row, and how tall it is. `None` while no such menu is open.
pub fn account_card() -> Option<(f32, RawDiv)> {
   let open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
   let menu = open.as_ref().filter(|menu| menu.account)?;
   let mut card = card(menu, 0.0)?;
   // GPUI hands every mouse-down listener every press in the window, so the
   // card itself sees a press anywhere else, and closes the menu on it.
   crate::modal::listen_mouse_down(&mut card, std::ptr::dangling_mut::<u8>(), &OUTSIDE_VTBL);
   Some((menu_height(menu.items.len()), card))
}

/// The user area card's listener, which closes the menu on a press outside it.
static OUTSIDE_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     outside_press as *const c_void,
   call_mut:      outside_press as *const c_void,
   call:          outside_press as *const c_void,
   extra:         std::ptr::null(),
};

/// Rust ABI like the `Fn::call` slot it fills. In the capture phase, which
/// every listener gets before anything can stop the press.
unsafe fn outside_press(
   _data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_CAPTURE && !crate::modal::hovered(hitbox, window) {
         finish(-1);
      }
   });
}

/// The open menu, over the whole window, or `None` when none is open.
/// `over_settings` is Settings' own layer, which covers the user area, so an
/// account row button's menu floats there too; on the workspace that one
/// sits in the user area ([`account_card`]) and only the closing catcher is
/// drawn here.
pub fn build(over_settings: bool) -> Option<RawDiv> {
   let open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
   let menu = open.as_ref()?;

   let mut catcher = gpui::raw_div()?;
   gpui::style_div(&mut catcher, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
      s.lengths(&s.at.size, gpui::W_FULL);
   });
   crate::modal::listen_mouse_down(&mut catcher, std::ptr::dangling_mut::<u8>(), &CATCHER_VTBL);
   if menu.account && !over_settings {
      return Some(catcher);
   }
   let card = card(menu, 188.0)?;

   // A column as tall as the space above the pointer, its card at the bottom;
   // with too little room above, the card hangs below the pointer instead.
   let (x, y) = menu.at;
   let above = opens_above(y, menu.items.len());
   let mut column = gpui::v_stack(0.0)?;
   gpui::style_div(&mut column, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[3], gpui_px(x));
      if above {
         s.length(s.at.inset[0], gpui_px(0.0));
         s.length(s.at.size[1], gpui_px((y - 4.0).max(0.0)));
         s.set(s.at.justify_content, JUSTIFY_FLEX_END);
      } else {
         s.length(s.at.inset[0], gpui_px(y + 4.0));
      }
   });
   column = gpui::push_div(column, card);
   Some(gpui::push_div(catcher, column))
}
