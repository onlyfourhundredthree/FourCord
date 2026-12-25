//! Plugin text recolors (`phoenix.ui.addTextRecolor`): text painted under an
//! element whose ID matches takes the color a plugin set for the number that
//! ends that ID (a user's, for `user-mention:<id>`, `reactor-…-<id>` and
//! `voter-<id>`). The glyph paint hook asks [`color`] for every glyph while
//! any recolor has a color, and is out otherwise. A chat mention's ID is lazy,
//! never on the stack while its text paints, so `crate::mention_color` asks
//! [`color_of`] from the mention's span builder instead.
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

   /// For the log: `user-mention:*` for a prefix.
   fn label(&self) -> String {
      match self {
         Self::Exact(exact) => String::from_utf8_lossy(exact).into_owned(),
         Self::Prefix(prefix) => format!("{}*", String::from_utf8_lossy(prefix)),
      }
   }
}

/// An ID path for the log, the root's first.
fn path(names: &[Box<[u8]>]) -> String {
   names
      .iter()
      .map(|name| String::from_utf8_lossy(name))
      .collect::<Vec<_>>()
      .join(" > ")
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
   /// The log told this recolor's table size once.
   told:    bool,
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
   /// What the log already told, once per run: that the glyph hook asks, the
   /// matchers whose first match was logged, and a first path naming a
   /// mention, for when the matcher's ID is never over the text, and the
   /// voice row's raw entries.
   asked:      bool,
   logged:     Vec<String>,
   mention:    bool,
   voice:      bool,
   /// Stacks [`diagnose`] has looked at since the recolors last changed; past
   /// [`DIAGNOSE_STACKS`] it stops, so a recolor that never matches (its miss
   /// is the sample) does not cost every glyph run forever.
   probes:     u16,
}

/// How many stacks [`diagnose`] samples per set of recolors.
const DIAGNOSE_STACKS: u16 = 4000;

/// Set once the voice row's entries were logged, by any thread: they are
/// logged once per run, so the hot path stops looking afterwards.
static VOICE_LOGGED: AtomicBool = AtomicBool::new(false);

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
      told: false,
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
         .map(|recolor| {
            // Logged on the first set and when the table fills or empties,
            // not on every refresh.
            if !recolor.told || recolor.colors.is_empty() != colors.is_empty() {
               recolor.told = true;
               log::info!(
                  "text recolor: {} {} table {} ids",
                  recolor.plugin,
                  recolor.matcher.label(),
                  colors.len()
               );
            }
            recolor.colors = Arc::new(colors);
         })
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
      let way = if wanted { "in" } else { "out" };
      log::info!("text recolor: glyph paint hook wanted {way}");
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
         let names = || stack.names(0).take(DEEPEST);
         if !refresh(&mut snapshot) && names().eq(snapshot.names.iter().map(|name| &**name)) {
            return snapshot.answer;
         }
         snapshot.names.clear();
         snapshot.names.extend(names().map(Box::from));
         let answer = answer(&snapshot.recolors, &snapshot.names);
         snapshot.answer = answer;
         diagnose(&mut snapshot);
         voice_entries(&mut snapshot, stack);
         answer
      })
      .ok()
      .flatten()
}

/// Takes the snapshot again when the recolors moved on since: whether it did.
/// The last stack's answer goes with the old recolors.
fn refresh(snapshot: &mut Snapshot) -> bool {
   let generation = GENERATION.load(Ordering::Acquire);
   if snapshot.generation == generation {
      return false;
   }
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
   snapshot.probes = 0;
   snapshot.names.clear();
   snapshot.answer = None;
   true
}

/// The color a recolor gives the text of an element named `name` with nothing
/// named between it and the text, as HSL: for an element whose ID GPUI never
/// pushes while its text paints, such as a chat mention's lazy
/// `user-mention:<id>`, which its builder's hook names instead. On the UI
/// thread.
pub fn color_of(name: &[u8]) -> Option<[f32; 3]> {
   SNAPSHOT
      .try_with(|snapshot| {
         let mut snapshot = snapshot.try_borrow_mut().ok()?;
         refresh(&mut snapshot);
         answer(&snapshot.recolors, &[Box::from(name)])
      })
      .ok()
      .flatten()
}

/// Logs, once per run each: that the glyph hook asks, each recolor's first
/// stack with its ID and what became of it, and the first stack naming a
/// mention (for an ID that is never over the text it should color).
fn diagnose(snapshot: &mut Snapshot) {
   let finished = snapshot.asked
      && snapshot.mention
      && snapshot
         .recolors
         .iter()
         .all(|recolor| snapshot.logged.contains(&recolor.matcher.label()));
   if finished || snapshot.probes >= DIAGNOSE_STACKS {
      return;
   }
   snapshot.probes += 1;
   if !snapshot.asked {
      snapshot.asked = true;
      log::info!(
         "text recolor: glyph paint hook asks, {} recolors with colors",
         snapshot.recolors.len()
      );
   }
   if !snapshot.mention
      && snapshot
         .names
         .iter()
         .any(|name| name.windows(7).any(|part| part == b"mention"))
   {
      snapshot.mention = true;
      log::info!("text recolor: first text under a mention: {}", path(&snapshot.names));
   }
   for recolor in &snapshot.recolors {
      let label = recolor.matcher.label();
      if snapshot.logged.contains(&label) {
         continue;
      }
      let Some(at) = snapshot.names.iter().rposition(|name| recolor.matcher.matches(name)) else {
         continue;
      };
      let outcome = match trailing_number(&snapshot.names[at]) {
         None => "no number ends the ID".to_owned(),
         Some(id) if !recolor.colors.contains_key(&id) => {
            format!("{id} is not among the table's {} ids", recolor.colors.len())
         },
         Some(_) if snapshot.answer.is_some() => "colored".to_owned(),
         Some(_) => "the text under it is not the recolor's inner".to_owned(),
      };
      log::info!("text recolor: {label} matched {}: {outcome}", path(&snapshot.names));
      snapshot.logged.push(label);
   }
}

/// Logs, once per run, the raw ID stack entries from the first `voice-user`
/// name on: 102170's sidebar voice row names its name text
/// `("voice-user-name-leaf", n)`, an ID with an integer the names do not show,
/// and whether `n` is the user's is not known yet.
fn voice_entries(snapshot: &mut Snapshot, stack: Stack<'_>) {
   const SHOWN: usize = 6;
   if snapshot.voice || VOICE_LOGGED.load(Ordering::Relaxed) {
      return;
   }
   let Some(first) = (0..stack.len()).find(|&index| {
      stack
         .name(index)
         .is_some_and(|name| name.starts_with(b"voice-user"))
   }) else {
      return;
   };
   snapshot.voice = true;
   VOICE_LOGGED.store(true, Ordering::Relaxed);
   let entries = (first..stack.len().min(first + SHOWN))
      .filter_map(|index| {
         let name = stack.name(index).map(String::from_utf8_lossy);
         Some(format!("{name:?} {:02x?}", stack.entry(index)?))
      })
      .collect::<Vec<_>>();
   log::info!("text recolor: voice user ID entries: {}", entries.join(" | "));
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
      // A builder hook asks for the mention's own name alone.
      let any = [taken(Match::Prefix(Box::from(&b"user-mention:"[..])), Inner::Any, &[(7, red)])];
      assert_eq!(answer(&any, &names(&["user-mention:7"])), Some(red));
      let named = [taken(
         Match::Prefix(Box::from(&b"user-mention:"[..])),
         Inner::Named(Match::Exact(Box::from(&b"name"[..]))),
         &[(7, red)],
      )];
      assert_eq!(answer(&named, &names(&["user-mention:7"])), None);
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
