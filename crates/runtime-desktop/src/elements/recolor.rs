//! Plugin text recolors (`phoenix.ui.addTextRecolor`): text painted under an
//! element whose ID matches takes the color a plugin set for the number that
//! ends that ID (a user's, for `user-mention:<id>`, `reactor-…-<id>` and
//! `voter-<id>`). The glyph paint hook asks [`color`] for every glyph while
//! any recolor has a color, and is out otherwise.
//!
//! The tables live behind one lock that only plugins take, when they change
//! them. The UI thread keeps a snapshot of its own, taken again only when the
//! generation moved, so a glyph costs an atomic load and, on a new ID stack, a
//! walk of its names.

use std::{
   cell::RefCell,
   collections::HashMap,
   sync::{
      Arc,
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         Ordering,
      },
   },
};

use phoenix_themes::Color;

use super::path::{
   DEEPEST,
   Stack,
};

/// How an ID on the stack is matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Match {
   Exact(Box<[u8]>),
   Prefix(Box<[u8]>),
}

impl Match {
   fn matches(&self, name: &[u8]) -> bool {
      match self {
         Self::Exact(exact) => **exact == *name,
         Self::Prefix(prefix) => name.starts_with(prefix),
      }
   }
}

/// Which text under the matched ID is recolored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inner {
   /// Only text with no named ID between it and the match: the element's own
   /// run, not what a named child inside it paints.
   Own,
   /// All text under it.
   Any,
   /// Text whose deepest named ID matches.
   Named(Match),
}

/// One `addTextRecolor`.
struct Recolor {
   handle:  u64,
   plugin:  String,
   matcher: Match,
   inner:   Inner,
   /// The ID's number to the color its text takes, as HSL. Shared with the
   /// snapshots, replaced whole by `set`.
   colors:  Arc<HashMap<u64, [f32; 3]>>,
}

static RECOLORS: Mutex<Vec<Recolor>> = Mutex::new(Vec::new());
/// Bumped on each change of [`RECOLORS`].
static GENERATION: AtomicU64 = AtomicU64::new(1);
/// Some recolor has a color: the glyph paint hook is wanted.
static WANTED: AtomicBool = AtomicBool::new(false);
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

/// What a snapshot keeps of one recolor.
struct Taken {
   matcher: Match,
   inner:   Inner,
   colors:  Arc<HashMap<u64, [f32; 3]>>,
}

#[derive(Default)]
struct Snapshot {
   generation: u64,
   recolors:   Vec<Taken>,
   /// The names of the last stack asked about and its answer: the glyphs of
   /// one run of text come one after another under the same stack.
   names:      Vec<Box<[u8]>>,
   answer:     Option<[f32; 3]>,
}

thread_local! {
   static SNAPSHOT: RefCell<Snapshot> = RefCell::new(Snapshot::default());
}

/// Whether some recolor has a color, so the glyph paint hook should be in.
pub fn wanted() -> bool {
   WANTED.load(Ordering::Relaxed)
}

/// Registers a recolor for `plugin`, with no colors yet: its handle.
pub fn add(plugin: &str, matcher: Match, inner: Inner) -> u64 {
   let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
   RECOLORS.lock().unwrap_or_else(PoisonError::into_inner).push(Recolor {
      handle,
      plugin: plugin.to_owned(),
      matcher,
      inner,
      colors: Arc::default(),
   });
   handle
}

/// Replaces the colors of recolor `handle`: each ID number with its plugin
/// color (`0xAARRGGBB`, no alpha counting as opaque, the alpha otherwise
/// ignored: the text keeps its own).
pub fn set(handle: u64, colors: impl IntoIterator<Item = (u64, u32)>) {
   let colors = colors.into_iter().map(|(id, argb)| (id, hsl(argb))).collect::<HashMap<_, _>>();
   changed(|recolors| {
      recolors
         .iter_mut()
         .find(|recolor| recolor.handle == handle)
         .map(|recolor| recolor.colors = Arc::new(colors))
         .is_some()
   });
}

/// Takes out recolor `handle`.
pub fn remove(handle: u64) {
   changed(|recolors| {
      let before = recolors.len();
      recolors.retain(|recolor| recolor.handle != handle);
      recolors.len() != before
   });
}

/// Takes out every recolor `plugin` added.
pub fn unload(plugin: &str) {
   changed(|recolors| {
      let before = recolors.len();
      recolors.retain(|recolor| recolor.plugin != plugin);
      recolors.len() != before
   });
}

/// Runs `change` on the recolors and, when it changed them, publishes the
/// next generation: the glyph hook goes in or out at the next flush, and
/// Discord paints again with the new colors.
fn changed(change: impl FnOnce(&mut Vec<Recolor>) -> bool) {
   let mut recolors = RECOLORS.lock().unwrap_or_else(PoisonError::into_inner);
   if !change(&mut recolors) {
      return;
   }
   let wanted = recolors.iter().any(|recolor| !recolor.colors.is_empty());
   GENERATION.fetch_add(1, Ordering::Release);
   drop(recolors);
   if WANTED.swap(wanted, Ordering::AcqRel) == wanted {
      crate::accessories::invalidate_discord_windows();
   } else {
      super::flush_soon();
   }
}

/// A plugin color's hue, saturation and lightness, as GPUI paints them.
fn hsl(argb: u32) -> [f32; 3] {
   let [h, s, l, _] = crate::mana_theme::color_to_hsla(
      Color::from_rgba_u32(crate::accessories::argb_to_rgba(argb) | 0xFF),
      None,
   );
   [h, s, l]
}

/// The color glyphs painted under `stack` take, as HSL, if a recolor matches.
/// On the UI thread, from the glyph paint hook.
pub fn color(stack: Stack<'_>) -> Option<[f32; 3]> {
   SNAPSHOT
      .try_with(|snapshot| {
         let mut snapshot = snapshot.try_borrow_mut().ok()?;
         let generation = GENERATION.load(Ordering::Acquire);
         let names = || stack.names(0).take(DEEPEST);
         if snapshot.generation == generation {
            if names().eq(snapshot.names.iter().map(|name| &**name)) {
               return snapshot.answer;
            }
         } else {
            snapshot.recolors = RECOLORS
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .iter()
               .filter(|recolor| !recolor.colors.is_empty())
               .map(|recolor| {
                  Taken {
                     matcher: recolor.matcher.clone(),
                     inner:   recolor.inner.clone(),
                     colors:  Arc::clone(&recolor.colors),
                  }
               })
               .collect();
            snapshot.generation = generation;
         }
         snapshot.names.clear();
         snapshot.names.extend(names().map(Box::from));
         let answer = answer(&snapshot.recolors, &snapshot.names);
         snapshot.answer = answer;
         answer
      })
      .ok()
      .flatten()
}

/// The color the last matching recolor gives text under `names`, the root's
/// first.
fn answer(recolors: &[Taken], names: &[Box<[u8]>]) -> Option<[f32; 3]> {
   recolors.iter().rev().find_map(|recolor| {
      let (at, id) = names.iter().enumerate().rev().find_map(|(at, name)| {
         recolor.matcher.matches(name).then(|| trailing_number(name)).flatten().map(|id| (at, id))
      })?;
      let below = &names[at + 1..];
      let inside = match &recolor.inner {
         Inner::Own => below.is_empty(),
         Inner::Any => true,
         Inner::Named(matcher) => below.last().is_some_and(|name| matcher.matches(name)),
      };
      inside.then(|| recolor.colors.get(&id).copied()).flatten()
   })
}

/// The number `name` ends in: its digits after the last non-digit.
fn trailing_number(name: &[u8]) -> Option<u64> {
   let digits = name.iter().rev().take_while(|byte| byte.is_ascii_digit()).count();
   std::str::from_utf8(&name[name.len() - digits..]).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
   use super::*;

   fn taken(matcher: Match, inner: Inner, colors: &[(u64, [f32; 3])]) -> Taken {
      Taken {
         matcher,
         inner,
         colors: Arc::new(colors.iter().copied().collect()),
      }
   }

   fn names(list: &[&str]) -> Vec<Box<[u8]>> {
      list.iter().map(|name| Box::from(name.as_bytes())).collect()
   }

   #[test]
   fn the_number_ending_the_id_picks_the_color() {
      assert_eq!(trailing_number(b"user-mention:123"), Some(123));
      assert_eq!(trailing_number(b"reactor-9-42"), Some(42));
      assert_eq!(trailing_number(b"voter-"), None);
      assert_eq!(trailing_number(b"voter-99999999999999999999"), None);
      let red = [0.0, 1.0, 0.5];
      let mention = [taken(Match::Prefix(Box::from(&b"user-mention:"[..])), Inner::Own, &[(7, red)])];
      assert_eq!(answer(&mention, &names(&["root", "chat", "user-mention:7"])), Some(red));
      // Another user, or text under a named child, keeps its color.
      assert_eq!(answer(&mention, &names(&["root", "user-mention:8"])), None);
      assert_eq!(answer(&mention, &names(&["user-mention:7", "mention-guild-icon"])), None);
   }

   #[test]
   fn inner_picks_which_text_under_the_match() {
      let blue = [0.6, 1.0, 0.5];
      let prefix = || Match::Prefix(Box::from(&b"reactor-"[..]));
      let named = [taken(prefix(), Inner::Named(Match::Exact(Box::from(&b"reactor-name"[..]))), &[(5, blue)])];
      assert_eq!(answer(&named, &names(&["reactor-1-5", "reactor-name"])), Some(blue));
      assert_eq!(answer(&named, &names(&["reactor-1-5", "reactor-username"])), None);
      let any = [taken(prefix(), Inner::Any, &[(5, blue)])];
      assert_eq!(answer(&any, &names(&["reactor-1-5", "a", "b"])), Some(blue));
   }
}
