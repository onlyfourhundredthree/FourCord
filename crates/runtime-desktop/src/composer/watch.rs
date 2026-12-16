//! What plugins see of the message box: its text, selection and focus as the
//! user types (`phoenix.ui.onComposerChange`), and the labels they draw in its
//! bottom right corner (`phoenix.ui.addComposerLabel`).
//!
//! The box's `RichTextState` is read where [`super::input::apply`] runs, after
//! each draw of the active window's message box. A change goes to a worker
//! thread that runs the plugins' handlers, so no plugin code runs while GPUI
//! draws.

use std::{
   ffi::c_void,
   ptr,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use phoenix_sigs::locate::gpui::composer_input::ComposerText;
#[cfg(any(x86_desktop, target_os = "macos"))]
use phoenix_sigs::locate::gpui::composer_input::RichTextFocus;

use crate::{
   gpui::{
      RawDiv,
      argb_to_hsla,
      gpui_px,
      h_row,
      push_any,
      push_div,
      raw_div,
      str_to_any,
      style_div,
   },
   located,
};

/// `Position::Absolute`.
const POSITION_ABSOLUTE: u8 = 1;
/// The most text of a message box that is read, far above any message's.
const MAX_TEXT: usize = 1 << 20;

/// `EntityMap::get(map, id_lo, id_hi)`, the entity's data or null.
type EntityMapGet = unsafe extern "C" fn(*mut c_void, u32, u32) -> *mut c_void;

/// GPUI's `FocusId`.
type FocusId = [u32; 2];

struct Reader {
   text:          ComposerText,
   entity_map_get: EntityMapGet,
   /// `App`'s `EntityMap`.
   app_entities:  usize,
   #[cfg(any(x86_desktop, target_os = "macos"))]
   focus:         Option<RichTextFocus>,
}

static READER: OnceLock<Reader> = OnceLock::new();
/// The handlers of `phoenix.ui.onComposerChange`.
static WATCHERS: AtomicUsize = AtomicUsize::new(0);
static LAST: Mutex<Option<Snapshot>> = Mutex::new(None);

/// The message box as a plugin sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
   pub channel:   u64,
   pub text:      String,
   /// The selection's ends in UTF-16 units like a JS string's, `start` first.
   pub start:     usize,
   pub end:       usize,
   /// Whether the box has the keyboard focus.
   pub focused:   bool,
}

/// Finds where the box keeps its text, from [`super::input::install`].
pub fn install(ix: &located::LazyIndex<'_>) {
   let text = match located::COMPOSER_TEXT.get(ix) {
      Ok(text) => text,
      Err(err) => {
         log::warn!("composer text: {err}, plugins cannot read the message box");
         return;
      },
   };
   let (entity_map_get, app_entities) = match located::TEXT_FIELDS.get(ix) {
      // SAFETY: the locator checked `EntityMap::get`'s ABI, which the native
      // text fields call the same way.
      Ok(fields) => unsafe {
         (
            std::mem::transmute::<usize, EntityMapGet>(fields.entity_map_get),
            fields.layout.app_entities,
         )
      },
      Err(err) => {
         log::warn!("composer text: {err}, plugins cannot read the message box");
         return;
      },
   };
   #[cfg(any(x86_desktop, target_os = "macos"))]
   let focus = match located::RICH_TEXT_FOCUS.get(ix) {
      Ok(focus) => Some(focus),
      Err(err) => {
         log::warn!("composer text: {err}, the box's focus is not known");
         None
      },
   };
   if text.selection.is_none() {
      log::warn!("composer text: no selection in this build, plugins see none");
   }
   let _ = READER.set(Reader {
      text,
      entity_map_get,
      app_entities,
      #[cfg(any(x86_desktop, target_os = "macos"))]
      focus,
   });
}

/// Whether this build's message box text can be read.
pub fn readable() -> bool {
   READER.get().is_some()
}

/// Sets how many `onComposerChange` handlers are held. The box is only read
/// while there is one.
pub fn set_watching(count: usize) {
   WATCHERS.store(count, Ordering::Release);
   if count == 0 {
      *LAST.lock().unwrap_or_else(PoisonError::into_inner) = None;
   } else {
      super::buttons::invalidate_composers();
   }
}

/// The box as of its last draw, for a handler registered since.
pub fn current() -> Option<Snapshot> {
   LAST.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Sends [`current`] to the handlers again, for one registered since.
pub fn replay() {
   if let Some(snapshot) = current() {
      let _ = worker().send(snapshot);
   }
}

/// Reads the message box after its draw and tells the handlers of what
/// changed.
///
/// # Safety
///
/// `pane` is the live pane whose `Entity<RichTextState>` sits at `editor`,
/// `window` its live Window and `app` the App, all on GPUI's thread with no
/// lease on the editor held.
pub(super) unsafe fn drawn(
   pane: *const u8,
   editor: usize,
   channel: u64,
   app: *mut c_void,
   window: *const u8,
) {
   if WATCHERS.load(Ordering::Acquire) == 0 {
      return;
   }
   let Some(reader) = READER.get() else { return };
   if app.is_null() {
      return;
   }
   // SAFETY: the pane owns its editor `Entity`, which opens with its id as
   // `EntityMap::get` takes it in two halves, and the App owns the map.
   let state = unsafe {
      let id = pane.add(editor).cast::<u64>().read_unaligned();
      (reader.entity_map_get)(
         app.cast::<u8>().add(reader.app_entities).cast::<c_void>(),
         id as u32,
         (id >> 32) as u32,
      )
   };
   if state.is_null() || state as usize == 1 {
      return;
   }
   // SAFETY: `state` is the live `RichTextState`, which this thread alone
   // changes, and the locator found its text and selection words.
   let snapshot = unsafe { read(reader, state.cast_const().cast::<u8>(), window, channel) };
   let Some(snapshot) = snapshot else { return };
   let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
   if last.as_ref() == Some(&snapshot) {
      return;
   }
   *last = Some(snapshot.clone());
   drop(last);
   let _ = worker().send(snapshot);
}

/// # Safety
///
/// `state` is a live `RichTextState` and `window` its live Window.
unsafe fn read(reader: &Reader, state: *const u8, window: *const u8, channel: u64) -> Option<Snapshot> {
   // SAFETY: the words the locator found are the `String`'s pointer and length.
   let (data, len) = unsafe {
      (
         state.add(reader.text.ptr).cast::<*const u8>().read_unaligned(),
         state.add(reader.text.len).cast::<usize>().read_unaligned(),
      )
   };
   if len > 0 && data.is_null() {
      return None;
   }
   let len = len.min(MAX_TEXT);
   // SAFETY: the `String` owns `len` bytes at `data`, which the editor does not
   // change during this draw.
   let bytes = if len == 0 {
      &[][..]
   } else {
      unsafe { std::slice::from_raw_parts(data, len) }
   };
   let (text, valid) = match std::str::from_utf8(bytes) {
      Ok(text) => (text.to_owned(), true),
      Err(_) => (String::from_utf8_lossy(bytes).into_owned(), false),
   };
   let selection = reader
      .text
      .selection
      .filter(|_| valid)
      .and_then(|at| {
         // SAFETY: the range is two words of the state.
         let (a, b) = unsafe {
            (
               state.add(at).cast::<usize>().read_unaligned(),
               state.add(at + 8).cast::<usize>().read_unaligned(),
            )
         };
         let (start, end) = (a.min(b), a.max(b));
         (end <= text.len() && text.is_char_boundary(start) && text.is_char_boundary(end))
            .then(|| (utf16(&text[..start]), utf16(&text[..end])))
      });
   let (start, end) = selection.unwrap_or_default();
   Some(Snapshot {
      channel,
      text,
      start,
      end,
      // SAFETY: as above, and the window's focus is read where the locator put it.
      focused: unsafe { focused(reader, state, window) },
   })
}

fn utf16(text: &str) -> usize {
   text.encode_utf16().count()
}

/// Whether the window's focus is the box's. Where the build's focus was not
/// found it counts as focused.
///
/// # Safety
///
/// `state` is a live `RichTextState` and `window` its live Window.
#[cfg(any(x86_desktop, target_os = "macos"))]
unsafe fn focused(reader: &Reader, state: *const u8, window: *const u8) -> bool {
   let Some(layout) = reader.focus else {
      return true;
   };
   // SAFETY: the `Option<FocusId>` of the window and the editor's handle sit
   // where the locator found them, with a zero first half for `None`.
   let (held, own) = unsafe {
      (
         window.add(layout.focused).cast::<FocusId>().read_unaligned(),
         state.add(layout.handle).cast::<FocusId>().read_unaligned(),
      )
   };
   held[0] != 0 && held == own
}

#[cfg(not(any(x86_desktop, target_os = "macos")))]
unsafe fn focused(_reader: &Reader, _state: *const u8, _window: *const u8) -> bool {
   true
}

/// Sends changes to the plugins off GPUI's thread. Changes that pile up while
/// a handler runs collapse into the last.
fn worker() -> &'static mpsc::Sender<Snapshot> {
   static WORKER: OnceLock<mpsc::Sender<Snapshot>> = OnceLock::new();
   WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<Snapshot>();
      let _ = std::thread::Builder::new()
         .name("fourcord-composer-watch".to_owned())
         .spawn(move || {
            while let Ok(mut snapshot) = rx.recv() {
               while let Ok(next) = rx.try_recv() {
                  snapshot = next;
               }
               if let Some(engine) = phoenix_runtime::engine() {
                  crate::js::composer::dispatch(&engine, &snapshot);
               }
            }
         });
      tx
   })
}

/// One run of a label's text.
#[derive(Clone, Debug)]
pub struct Part {
   pub text:  String,
   /// 32-bit ARGB.
   pub color: u32,
}

/// What a plugin draws in the box's corner.
#[derive(Clone, Debug)]
pub struct Label {
   pub id:    u64,
   pub parts: Vec<Part>,
}

static LABELS: Mutex<Vec<Label>> = Mutex::new(Vec::new());

/// Adds or replaces the label with `label.id` and redraws.
pub fn set_label(label: Label) {
   let mut labels = LABELS.lock().unwrap_or_else(PoisonError::into_inner);
   match labels.iter_mut().find(|known| known.id == label.id) {
      Some(known) => *known = label,
      None => labels.push(label),
   }
   drop(labels);
   super::buttons::invalidate_composers();
}

/// Stops drawing the labels `ids` and redraws.
pub fn remove_labels(ids: &[u64]) {
   let mut labels = LABELS.lock().unwrap_or_else(PoisonError::into_inner);
   let before = labels.len();
   labels.retain(|label| !ids.contains(&label.id));
   let changed = labels.len() != before;
   drop(labels);
   if changed {
      super::buttons::invalidate_composers();
   }
}

/// Puts the labels in the box's `composer-field` div, which `Div::id` has just
/// named and Discord has not yet given its children.
pub(super) fn decorate(field: *mut RawDiv) {
   let labels = LABELS.lock().unwrap_or_else(PoisonError::into_inner);
   if labels.is_empty() {
      return;
   }
   // SAFETY: `field` holds the div `Div::id` just returned, and gets back the
   // div it becomes.
   let mut div = unsafe { ptr::read(field) };
   for label in labels.iter() {
      if let Some(built) = build(label) {
         div = push_div(div, built);
      }
   }
   drop(labels);
   // SAFETY: as above.
   unsafe { ptr::write(field, div) };
}

/// A label as Vencord's counter sits: 12px text, 4px from the bottom and 11px
/// from the right of the box, drawn over it and out of its layout.
fn build(label: &Label) -> Option<RawDiv> {
   let mut row = h_row(0.0, false)?;
   style_div(&mut row, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[2], gpui_px(4.0));
      s.length(s.at.inset[1], gpui_px(11.0));
   });
   for part in &label.parts {
      let mut cell = raw_div()?;
      style_div(&mut cell, |s| {
         s.length(s.at.font_size, gpui_px(12.0));
         s.length(s.at.line_height, gpui_px(16.0));
         s.hsla(s.at.text_color, argb_to_hsla(part.color));
      });
      let mut text = str_to_any(&part.text)?;
      push_any(&mut cell, &mut text);
      row = push_div(row, cell);
   }
   Some(row)
}

#[cfg(test)]
mod tests {
   use super::utf16;

   #[test]
   fn utf16_counts_units_like_a_js_string() {
      assert_eq!(utf16("abc"), 3);
      assert_eq!(utf16("a\u{1F600}"), 3);
      assert_eq!(utf16("\u{e9}"), 1);
   }
}
