//! Whole-row styling a message accessory can ask for, beside its text lines:
//! `background` washes the row, `above` draws the accessory's lines over the
//! row instead of under it, and `collapse` folds the row into one line that a
//! press opens (and, with `collapseOpen`, folds again).
//!
//! `phoenix.ui.addMessageAccessory`'s `render` returns them with its text; this
//! module reads them off the result, merges those of every accessory on a
//! message, and handles the press on a folded row. `gpui::wrap_with_accessories`
//! draws them.

use std::{
   collections::HashSet,
   ffi::c_void,
   sync::{
      LazyLock,
      Mutex,
      PoisonError,
   },
};

use rquickjs::Object;

use crate::{
   gpui::{
      Line,
      RcFnVtbl,
      noop_drop,
   },
   modal,
};

/// What one accessory asks of its message's row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RowStyle {
   /// A wash (32-bit ARGB) behind the whole row, its alpha how strong.
   pub background: Option<u32>,
   /// Draws this accessory's lines over the row, not under it.
   pub above:      bool,
   /// Folds the row into this line, until a press on it opens the row.
   pub collapse:   Option<String>,
   /// The line drawn over an opened row, which a press folds again.
   pub open:       Option<String>,
}

impl RowStyle {
   /// Whether it asks nothing of the row.
   pub const fn is_empty(&self) -> bool {
      self.background.is_none() && !self.above && self.collapse.is_none()
   }

   /// What the accessories of one message ask together: the last one to
   /// ask for a background or a fold wins.
   pub fn merged<'a>(styles: impl IntoIterator<Item = &'a Self>) -> Self {
      let mut merged = Self::default();
      for style in styles {
         if style.background.is_some() {
            merged.background = style.background;
         }
         if style.collapse.is_some() {
            merged.collapse.clone_from(&style.collapse);
            merged.open.clone_from(&style.open);
         }
      }
      merged
   }

   /// How a message with this style folds, given whether the user opened it.
   pub fn fold(&self, opened: bool) -> Fold {
      match (&self.collapse, opened) {
         (Some(line), false) => Fold::Collapsed(line.clone()),
         (Some(_), true) => self.open.clone().map_or(Fold::None, Fold::Open),
         (None, _) => Fold::None,
      }
   }
}

/// A row folded into one line, or opened with a line to fold it again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Fold {
   #[default]
   None,
   Collapsed(String),
   Open(String),
}

/// What `gpui::wrap_with_accessories` draws besides the lines under the row.
pub struct Layout<'a> {
   pub background: Option<u32>,
   pub above:      &'a [Line],
   pub fold:       Fold,
}

/// `ARGB` as plugins write it, from the JS number.
#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "ARGB colors are 0..=0xFFFFFFFF, and `as` saturates the rest"
)]
const fn argb(color: f64) -> u32 {
   color as u32
}

/// `background`, `above`, `collapse` and `collapseOpen` of a render's result.
pub fn read(obj: &Object<'_>) -> RowStyle {
   let text = |key: &str| {
      obj.get::<_, Option<String>>(key)
         .ok()
         .flatten()
         .filter(|text| !text.is_empty())
   };
   RowStyle {
      background: obj
         .get::<_, Option<f64>>("background")
         .ok()
         .flatten()
         .map(argb),
      above:      obj.get::<_, Option<bool>>("above").ok().flatten() == Some(true),
      collapse:   text("collapse"),
      open:       text("collapseOpen"),
   }
}

/// Messages the user opened out of their folded line.
static OPENED: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Whether the user opened the folded row of `message`.
pub fn is_opened(message: u64) -> bool {
   OPENED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .contains(&message)
}

/// Opens a folded row, or folds an open one. True when it is open now.
fn toggle(message: u64) -> bool {
   let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
   if opened.remove(&message) {
      false
   } else {
      opened.insert(message);
      true
   }
}

/// `gpui::MouseDownEvent`'s `MouseButton` byte and its `Left`, as
/// `double_click` measured them.
const BUTTON: usize = 0x10;
const LEFT: u8 = 2;

/// The press listener of a fold line, with the message id in its data pointer
/// like the double click listener's.
pub static PRESS: RcFnVtbl = RcFnVtbl {
   drop_in_place: noop_drop as *const c_void,
   size:          0,
   align:         1,
   call_once:     press as *const c_void,
   call_mut:      press as *const c_void,
   call:          press as *const c_void,
   extra:         std::ptr::null(),
};

/// Rust ABI like the `Fn::call` slot it fills, see `double_click::row_press`.
unsafe fn press(
   data: *const u8,
   event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != modal::PHASE_CAPTURE || !modal::hovered(hitbox, window) {
         return;
      }
      // SAFETY: GPUI passes the live `MouseDownEvent`.
      if unsafe { event.add(BUTTON).read() } != LEFT {
         return;
      }
      toggle(data as u64);
      // Off the UI thread's listener, like the redraws the workers ask for.
      let _ = std::thread::Builder::new()
         .name("fourcord-row-fold".to_owned())
         .spawn(crate::accessories::redraw);
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   fn style(background: Option<u32>, collapse: Option<&str>) -> RowStyle {
      RowStyle {
         background,
         above: false,
         collapse: collapse.map(str::to_owned),
         open: collapse.map(|_| "hide".to_owned()),
      }
   }

   #[test]
   fn an_empty_style_asks_nothing() {
      assert!(RowStyle::default().is_empty());
      assert!(!style(Some(1), None).is_empty());
      assert!(!style(None, Some("1 deleted")).is_empty());
      assert!(
         !RowStyle {
            above: true,
            ..RowStyle::default()
         }
         .is_empty()
      );
   }

   #[test]
   fn the_last_background_and_fold_win() {
      let all = [
         style(Some(1), Some("a")),
         style(None, None),
         style(Some(2), None),
      ];
      let merged = RowStyle::merged(&all);
      assert_eq!(merged.background, Some(2));
      assert_eq!(merged.collapse.as_deref(), Some("a"));
      assert_eq!(RowStyle::merged(&[]), RowStyle::default());
   }

   #[test]
   fn a_fold_closes_until_the_user_opens_it() {
      let folded = style(None, Some("1 deleted message"));
      assert_eq!(folded.fold(false), Fold::Collapsed("1 deleted message".to_owned()));
      assert_eq!(folded.fold(true), Fold::Open("hide".to_owned()));
      assert_eq!(RowStyle::default().fold(false), Fold::None);
      // Without a line to fold it again, an opened row draws as any other.
      let one_way = RowStyle {
         open: None,
         ..folded
      };
      assert_eq!(one_way.fold(true), Fold::None);
   }

   #[test]
   fn pressing_a_fold_line_toggles_its_message() {
      let message = 0x1234_5678_9abc;
      assert!(!is_opened(message));
      assert!(toggle(message));
      assert!(is_opened(message));
      assert!(!toggle(message));
      assert!(!is_opened(message));
   }
}
