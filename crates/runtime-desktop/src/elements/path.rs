//! An element's path: the names on the window's ID stack, with a level for
//! each container being laid out that has no name of its own.

use std::{
   cell::RefCell,
   slice,
};

use phoenix_sigs::locate::elements::IdStack;
use phoenix_themes::elements::selector::{
   Level,
   NameSet,
};

use phoenix_hook::image::Image;

use crate::gpui::SharedString;

/// The longest name read.
const LONGEST: usize = 512;

/// Where an `ElementId` holds a name, and where a static name can be.
#[derive(Clone, Copy)]
pub struct Names {
   /// The variants that start with a name: `ElementLayout::names`.
   variants: [(u8, usize); 2],
   /// The start and end of each segment of Discord's image, where a
   /// `&'static str` lies.
   segments: &'static [(usize, usize)],
}

impl Names {
   pub fn new(variants: [(u8, usize); 2], image: &Image<'_>) -> Self {
      let segments = image
         .segments
         .iter()
         .map(|segment| (segment.addr, segment.addr + segment.bytes.len()));
      Self {
         variants,
         // Once per run, for the run.
         segments: segments.collect::<Vec<_>>().leak(),
      }
   }

   /// Whether `len` bytes at `ptr` lie inside one segment of the image.
   fn in_image(&self, ptr: *const u8, len: usize) -> bool {
      let (start, end) = (ptr.addr(), ptr.addr().saturating_add(len));
      self
         .segments
         .iter()
         .any(|&(from, to)| from <= start && end <= to)
   }
}

/// The window's ID stack, its entries' bytes.
#[derive(Clone, Copy)]
pub struct Stack<'a> {
   bytes: &'a [u8],
   entry: usize,
   names: &'a Names,
}

impl<'a> Stack<'a> {
   /// The ID stack of `window`, laid out as `at` says.
   ///
   /// # Safety
   /// `window` is the live `Window` Discord is laying out or painting in.
   pub unsafe fn of(window: *const u8, at: &IdStack, names: &'a Names) -> Option<Self> {
      // SAFETY: the caller's live window, `at` decoded from the code that
      // pushes and pops this stack.
      unsafe {
         let capacity = window.add(at.capacity).cast::<usize>().read_unaligned();
         let (data, len) = if capacity > at.inline {
            let heap = window.add(at.data).cast::<[usize; 2]>().read_unaligned();
            (heap[0] as *const u8, heap[1])
         } else {
            (window.add(at.data), capacity)
         };
         (!data.is_null() && len <= 256).then(|| {
            Self {
               bytes: slice::from_raw_parts(data, len * at.entry),
               entry: at.entry,
               names,
            }
         })
      }
   }

   pub const fn len(&self) -> usize {
      self.bytes.len() / self.entry
   }

   /// The name of entry `index`, if it has one: a `SharedString` whose tag,
   /// length and place make sense, else none.
   pub fn name(&self, index: usize) -> Option<&'a [u8]> {
      let entry = self.bytes.get(index * self.entry..(index + 1) * self.entry)?;
      let (_, at) = self.names.variants.into_iter().find(|&(tag, at)| {
         entry[0] == tag && at + size_of::<SharedString>() <= entry.len()
      })?;
      // SAFETY: 24 bytes of the entry, checked above.
      let (ptr, len) = unsafe { SharedString::text_at(entry[at..].as_ptr()) }?;
      let fits = match entry[at] {
         SharedString::STATIC => self.names.in_image(ptr, len) || crate::gpui::interned(ptr, len),
         _ => true,
      };
      // SAFETY: the `SharedString`'s own bytes while its entry is on the
      // stack, the window's ID stack holding the ID that owns them: a static
      // name's inside Discord's image, checked above, an `Arc`'s after the
      // counts its non-null, aligned pointer leads to, an inline one's in the
      // entry. A pointer a build moved is the risk `ElementLayout::names`
      // guards against.
      (fits && (1..=LONGEST).contains(&len)).then(|| unsafe { slice::from_raw_parts(ptr, len) })
   }

   /// The raw bytes of entry `index`.
   pub fn entry(&self, index: usize) -> Option<&'a [u8]> {
      self.bytes.get(index * self.entry..(index + 1) * self.entry)
   }

   pub fn names(&self, from: usize) -> impl Iterator<Item = &'a [u8]> + '_ {
      (from..self.len()).filter_map(|index| self.name(index))
   }

   /// Which instance of its path the stack is: a hash of the number each
   /// named `NamedInteger(name, u64)` entry carries, with its place, or 0
   /// when none does. Sibling rows sharing one path (voice channels, live
   /// 102170 o4) differ only there, as [`Self::names`] leaves the numbers
   /// out. Unnamed entries are left out too: a view's or a counter's number
   /// changes from one layout to the next.
   ///
   /// The number's place is not located: it is taken as the one 8-byte word
   /// of the entry past the tag's word that the name does not cover, and no
   /// number is read when the entry has more than one such word.
   pub fn instance(&self) -> u64 {
      let (tag, at) = self.names.variants[1];
      let name = at..at + size_of::<SharedString>();
      let mut words = (8..self.entry.saturating_sub(7))
         .step_by(8)
         .filter(|word| !name.contains(word) && !name.contains(&(word + 7)));
      let (Some(number), None) = (words.next(), words.next()) else {
         return 0;
      };
      let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
      let mut any = false;
      for index in 0..self.len() {
         let Some(entry) = self.entry(index).filter(|entry| entry[0] == tag) else {
            continue;
         };
         let Some(bytes) = entry.get(number..number + 8).filter(|_| self.name(index).is_some()) else {
            continue;
         };
         any = true;
         for &byte in u32::try_from(index).unwrap_or(u32::MAX).to_le_bytes().iter().chain(bytes) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
         }
      }
      if any { hash.max(1) } else { 0 }
   }
}

/// One container whose layout is under way on this thread.
#[derive(Clone, Copy, Default)]
pub struct Frame {
   /// The stack's length with this container's own entries on it.
   pub id_len: usize,
   /// Its own ID has a name, the last entry.
   pub named:  bool,
   /// Its place among its parent's children, and their number.
   pub place:  Option<(u32, u32)>,
   /// The `Div`, whose children are read for their places.
   pub div:    usize,
   /// Every name on its path.
   pub names:  NameSet,
   /// Whether a `::before` and an `::after` were added to its children.
   pub added:  [bool; 2],
}

/// The deepest path read.
pub const DEEPEST: usize = 128;

thread_local! {
   /// The containers being laid out, outermost first: the chain of ancestors
   /// back to where this layout pass began.
   pub static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

/// The path of the container whose frame is the last of `frames`: the names
/// each frame's entries cover, a level for a frame without one, each at the
/// frame's place. `None` if it is deeper than [`DEEPEST`].
pub fn read<'a>(
   frames: &[Frame],
   stack: Stack<'a>,
   levels: &mut [Level<'a>; DEEPEST],
) -> Option<usize> {
   #[cfg(test)]
   tests::READS.set(tests::READS.get() + 1);
   let (mut count, mut start) = (0, 0);
   for frame in frames {
      let end = frame.id_len.clamp(start, stack.len());
      let own = frame.named.then(|| end.checked_sub(1)).flatten();
      let named = (start..end).filter_map(|index| Some((stack.name(index)?, Some(index) == own)));
      let unnamed = (!frame.named && frame.id_len != 0).then_some((&[][..], true));
      for (name, container) in named.chain(unnamed) {
         *levels.get_mut(count)? = Level {
            name,
            place: frame.place,
            container,
            ..Level::EMPTY
         };
         count += 1;
      }
      start = end;
   }
   Some(count)
}

#[cfg(test)]
pub mod tests {
   use std::cell::Cell;

   use super::*;

   thread_local! {
      /// Counts the paths read.
      pub static READS: Cell<usize> = const { Cell::new(0) };
   }

   pub const ENTRY: usize = 40;

   pub const NAMES: Names = Names {
      variants: [(2, 8), (5, 16)],
      segments: &[(0, usize::MAX)],
   };

   impl<'a> Stack<'a> {
      pub const fn new(bytes: &'a [u8]) -> Self {
         Self {
            bytes,
            entry: ENTRY,
            names: &NAMES,
         }
      }
   }

   /// An ID stack of these entries, `None` for an ID without a name.
   pub fn stack(names: &[Option<&'static str>]) -> Vec<u8> {
      let mut bytes = vec![0u8; names.len() * ENTRY];
      for (entry, name) in bytes.chunks_mut(ENTRY).zip(names) {
         let Some(name) = name else {
            entry[0] = 1;
            continue;
         };
         entry[0] = 2;
         let string = SharedString::from_static(name);
         entry[8] = string.tag;
         entry[16..24].copy_from_slice(&(string.ptr as usize).to_ne_bytes());
         entry[24..32].copy_from_slice(&string.len.to_ne_bytes());
      }
      bytes
   }

   #[test]
   fn a_path_has_the_names_and_a_level_for_each_unnamed_container() {
      let bytes = stack(&[Some("app"), Some("mana::Avatar"), Some("face"), None]);
      let stack = Stack::new(&bytes);
      let frames = [
         Frame {
            id_len: 1,
            named: true,
            ..Frame::default()
         },
         Frame {
            id_len: 1,
            place: Some((2, 3)),
            ..Frame::default()
         },
         Frame {
            id_len: 3,
            named: true,
            place: Some((1, 1)),
            ..Frame::default()
         },
      ];
      let mut levels = [Level::EMPTY; DEEPEST];
      let count = read(&frames, stack, &mut levels).expect("path");
      let names = levels[..count]
         .iter()
         .map(|level| (String::from_utf8_lossy(level.name).into_owned(), level.container))
         .collect::<Vec<_>>();
      assert_eq!(names, [
         ("app".to_owned(), true),
         (String::new(), true),
         ("mana::Avatar".to_owned(), false),
         ("face".to_owned(), true),
      ]);
      assert_eq!(levels[1].place, Some((2, 3)));
      assert_eq!(stack.name(3), None, "an ID without a name");
   }

   /// `bytes` with entry `index` made a `NamedInteger(name, number)` as
   /// [`NAMES`] lays it out: tag 5, the number at 8, the name at 16.
   pub fn named_integer(mut bytes: Vec<u8>, index: usize, name: &'static str, number: u64) -> Vec<u8> {
      let entry = &mut bytes[index * ENTRY..(index + 1) * ENTRY];
      entry.fill(0);
      entry[0] = 5;
      entry[8..16].copy_from_slice(&number.to_ne_bytes());
      let string = SharedString::from_static(name);
      entry[16] = string.tag;
      entry[24..32].copy_from_slice(&(string.ptr as usize).to_ne_bytes());
      entry[32..40].copy_from_slice(&string.len.to_ne_bytes());
      bytes
   }

   #[test]
   fn rows_sharing_a_path_are_told_apart_by_their_numbers() {
      let row = |number, view: u8| {
         let mut bytes = stack(&[Some("app"), None, Some("voice-channel"), Some("name")]);
         // An unnamed entry's number changes between layouts: left out.
         bytes[ENTRY + 8] = view;
         named_integer(bytes, 2, "voice-channel", number)
      };
      let (one, two) = (row(11, 1), row(12, 1));
      let (one, again, two) = (Stack::new(&one), row(11, 9), Stack::new(&two));
      assert_eq!(one.names(0).collect::<Vec<_>>(), two.names(0).collect::<Vec<_>>(), "one path");
      assert_ne!(one.instance(), two.instance());
      assert_eq!(one.instance(), Stack::new(&again).instance());
      assert_ne!(one.instance(), 0);
      // No numbered entry: every instance is the same one.
      let plain = stack(&[Some("app"), Some("row")]);
      assert_eq!(Stack::new(&plain).instance(), 0);
   }
}
