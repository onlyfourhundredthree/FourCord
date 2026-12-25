//! "Kendi Temanı Oluştur": a dialog that writes a `.theme.css` of its own,
//! a background picture, how much of Discord's surfaces lets it through, and
//! colors only when asked for. Every value goes in as an `@param`, so the
//! theme's gear tweaks it later, and `@creator 1` lets the dialog open the
//! file again from its card.

use std::{
   collections::BTreeMap,
   fmt::Write as _,
   io::Read as _,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Arc,
      Mutex,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
      SystemTime,
   },
};

use phoenix_runtime::{
   Align,
   ButtonStyle,
   DialogSize,
   PageControl,
   PageEvent,
   PageKind,
   PageNode,
   SelectEntry,
   Space,
   TextStyle,
   i18n::{
      t,
      tf,
   },
};
use phoenix_themes::{
   Picked,
   ThemeSpec,
   import::{
      self,
      Imported,
   },
   params::{
      MAX_PARAMS,
      parse_hex,
      to_hex,
   },
   read_contained_theme,
};

use super::{
   NEXT_TREE,
   OPENING,
   drawn,
   field,
   node,
   report,
   single,
   slides,
   written,
};
use crate::looks::{
   self,
   Owner,
};

/// The header line that marks a theme this dialog made.
const MARKER: &str = "@creator 1";

/// How a picture fills the window, the first being the default.
const FITS: [&str; 4] = ["cover", "contain", "center", "stretch"];
/// Pictures the engine shows, as `spec.rs` reads `--background-image`.
const PICTURES: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

const IMAGE: phoenix_ui_desktop::Pick = phoenix_ui_desktop::Pick {
   title:      "Arka Plan Resmi Seç",
   label:      "Resimler",
   extensions: &PICTURES,
};

/// One of the colors the dialog can change: its parameter, the variable it
/// writes, the Mana token Discord shows it as and the old template's value.
struct Slot {
   param:   &'static str,
   var:     &'static str,
   token:   &'static str,
   default: &'static str,
   label:   &'static str,
}

const COLORS: [Slot; 7] = [
   Slot {
      param:   "bgfloor",
      var:     "--bg-1",
      token:   "background-base-lowest",
      default: "#1e1f22",
      label:   "Arka plan (en koyu)",
   },
   Slot {
      param:   "bgside",
      var:     "--bg-2",
      token:   "background-base-lower",
      default: "#2b2d31",
      label:   "Kenar çubuğu",
   },
   Slot {
      param:   "bgmain",
      var:     "--bg-3",
      token:   "background-base-low",
      default: "#313338",
      label:   "Sohbet alanı",
   },
   Slot {
      param:   "bgraised",
      var:     "--bg-4",
      token:   "background-surface-high",
      default: "#383a40",
      label:   "Açılır pencereler",
   },
   Slot {
      param:   "text",
      var:     "--text-1",
      token:   "text-default",
      default: "#f2f3f5",
      label:   "Yazı",
   },
   Slot {
      param:   "muted",
      var:     "--text-3",
      token:   "text-muted",
      default: "#b5bac1",
      label:   "Soluk yazı",
   },
   Slot {
      param:   "accent",
      var:     "--brand-500",
      token:   "brand-500",
      default: "#5865f2",
      label:   "Vurgu rengi",
   },
];

/// The four surfaces' opacity: parameter, variable, label.
const SURFACES: [(&str, &str, &str); 4] = [
   ("opfloor", "--surface-opacity-1", "Sunucu listesi"),
   ("opside", "--surface-opacity-2", "Kanal listesi"),
   ("opchat", "--surface-opacity-3", "Sohbet"),
   ("opraised", "--surface-opacity-4", "Menüler/kartlar"),
];

/// The surfaces' opacity once a picture goes behind them. They stack: the
/// floor is under the others, so at 0.8 each the chat over it kept
/// `1 - 0.2 * 0.2` = 96% and the picture barely showed. A faint floor lets
/// the chat over it keep `1 - 0.4 * 0.7` = 72%.
const SHOWING: [f64; 4] = [0.3, 0.6, 0.6, 0.9];

const BORDER_COLOR: &str = "--ui-border-color";
const INPUT_COLOR: &str = "--channeltextarea-background";

/// The picture behind the window.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Image {
   None,
   /// A file in the themes folder.
   File(String),
   /// An `https://` address.
   Link(String),
   /// A file picked this time, copied into the themes folder on save.
   Picked(PathBuf),
}

/// What the dialog shows and saves.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Draft {
   pub(super) name:         String,
   pub(super) image:        Image,
   /// What the link box holds, an address or on the way to one.
   pub(super) link:         String,
   pub(super) dim:          f64,
   pub(super) fit:          String,
   pub(super) surfaces:     [f64; 4],
   pub(super) border:       f64,
   pub(super) colors_on:    bool,
   /// As typed, `#rrggbb` once finished.
   pub(super) colors:       [String; 7],
   /// Empty for Discord's own.
   pub(super) border_color: String,
   pub(super) input_color:  String,
   pub(super) round:        f64,
}

impl Draft {
   /// A new theme's: Discord's colors where `current` reads them, else the
   /// old template's, and nothing else changed.
   fn fresh(current: impl Fn(&str) -> Option<[u8; 3]>) -> Self {
      Self {
         name:         String::new(),
         image:        Image::None,
         link:         String::new(),
         dim:          0.2,
         fit:          FITS[0].to_owned(),
         surfaces:     [1.0; 4],
         border:       1.0,
         colors_on:    false,
         colors:       COLORS.map(|slot| current(slot.token).map_or_else(|| slot.default.to_owned(), to_hex)),
         border_color: String::new(),
         input_color:  String::new(),
         round:        1.0,
      }
   }

   /// Shows `image`, letting some of it through surfaces that hid it all.
   fn set_image(&mut self, image: Image) {
      if image != Image::None && self.surfaces.iter().all(|opacity| *opacity >= 0.999) {
         self.surfaces = SHOWING;
      }
      self.image = image;
   }
}

/// Discord's color for Mana `token` now, when its colors are reachable.
fn current(token: &str) -> Option<[u8; 3]> {
   crate::mana_theme::read_token(token).map(|color| [color.r, color.g, color.b])
}

/// What one variable holds in the file and the parameter that sets it.
enum Kind {
   Number { min: f64, max: f64 },
   Color,
   Select(&'static [&'static str]),
}

struct Entry {
   var:   &'static str,
   param: &'static str,
   label: String,
   kind:  Kind,
   /// As CSS writes it.
   value: String,
   /// Which keep a parameter when there are more than [`MAX_PARAMS`]: lower
   /// first. The rest are written as they are, which the dialog still edits.
   rank:  u8,
}

/// `number` short: 0.8 rather than 0.8000000000000002.
fn num(number: f64) -> String {
   ((number * 1000.0).round() / 1000.0).to_string()
}

/// `text` when it is a color, as `#rrggbb`.
fn hex(text: &str) -> Option<String> {
   let digits = text.trim();
   (digits.trim_start_matches('#').len() == 6)
      .then(|| parse_hex(digits))
      .flatten()
      .map(to_hex)
}

/// Whether `link` is an address the engine shows a picture from and CSS
/// keeps inside its quotes.
fn valid_link(link: &str) -> bool {
   link.strip_prefix("https://").is_some_and(|rest| {
      !rest.is_empty()
         && link.len() <= 2048
         && !link
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '\\' | ';' | '{' | '}'))
   })
}

/// The `url(...)` value of `image`, None without one.
fn image_url(image: &Image) -> Option<String> {
   match image {
      Image::None => None,
      Image::File(file) => Some(file.clone()),
      Image::Link(link) => Some(link.clone()),
      Image::Picked(path) => path.file_name().map(|name| name.to_string_lossy().into_owned()),
   }
   .map(|url| format!("url(\"{url}\")"))
}

/// What `draft` writes, in the dialog's order.
fn entries(draft: &Draft) -> Vec<Entry> {
   let percent = |value: f64| num(value.clamp(0.0, 1.0));
   let mut out = Vec::new();
   if draft.image != Image::None {
      out.push(Entry {
         var:   "--background-dim",
         param: "bgdim",
         label: t("Karartma").to_owned(),
         kind:  Kind::Number { min: 0.0, max: 1.0 },
         value: percent(draft.dim),
         rank:  2,
      });
      out.push(Entry {
         var:   "--background-fit",
         param: "bgfit",
         label: t("Sığdırma").to_owned(),
         kind:  Kind::Select(&FITS),
         value: pick_of(&FITS, &draft.fit),
         rank:  6,
      });
   }
   for ((param, var, label), opacity) in SURFACES.into_iter().zip(draft.surfaces) {
      out.push(Entry {
         var,
         param,
         label: t(label).to_owned(),
         kind: Kind::Number { min: 0.0, max: 1.0 },
         value: percent(opacity),
         rank: 1,
      });
   }
   out.push(Entry {
      var:   "--border-opacity",
      param: "borderop",
      label: t("Kenarlık saydamlığı").to_owned(),
      kind:  Kind::Number { min: 0.0, max: 1.0 },
      value: percent(draft.border),
      rank:  4,
   });
   if draft.colors_on {
      for (slot, text) in COLORS.iter().zip(&draft.colors) {
         out.push(Entry {
            var:   slot.var,
            param: slot.param,
            label: t(slot.label).to_owned(),
            kind:  Kind::Color,
            value: hex(text).unwrap_or_else(|| slot.default.to_owned()),
            rank:  0,
         });
      }
      for (var, param, label, text, rank) in [
         (BORDER_COLOR, "bordercolor", t("Kenarlık rengi"), &draft.border_color, 8),
         (INPUT_COLOR, "inputbg", t("Mesaj kutusu arka planı"), &draft.input_color, 9),
      ] {
         if let Some(value) = hex(text) {
            out.push(Entry {
               var,
               param,
               label: label.to_owned(),
               kind: Kind::Color,
               value,
               rank,
            });
         }
      }
   }
   out.push(Entry {
      var:   "--radius-scale",
      param: "round",
      label: t("Köşe yuvarlaklığı").to_owned(),
      kind:  Kind::Number { min: 0.0, max: 2.0 },
      value: num(draft.round.clamp(0.0, 2.0)),
      rank:  3,
   });
   out
}

/// `picked` when it is one of `options`, else the first.
fn pick_of(options: &[&str], picked: &str) -> String {
   options
      .iter()
      .copied()
      .find(|option| *option == picked)
      .unwrap_or(options[0])
      .to_owned()
}

/// `text` fit for a header line: one line, no comment end, 64 characters.
fn header_text(text: &str) -> String {
   // Controls go first: `*\n/` must not join into a comment end afterwards.
   let mut line: String = text.chars().filter(|c| !c.is_control()).collect();
   while line.contains("*/") {
      line = line.replace("*/", "");
   }
   line.chars().take(64).collect::<String>().trim().to_owned()
}

/// The `.theme.css` `draft` saves as.
pub(super) fn generate(draft: &Draft) -> String {
   let entries = entries(draft);
   let mut order: Vec<usize> = (0..entries.len()).collect();
   order.sort_by_key(|&at| (entries[at].rank, at));
   let mut as_param = vec![false; entries.len()];
   for &at in order.iter().take(MAX_PARAMS) {
      as_param[at] = true;
   }
   let mut css = format!(
      "/**\n * @name {}\n * @author 4Cord\n * @description {}\n * {MARKER}\n",
      header_text(&draft.name),
      t("4Cord tema oluşturucu ile yapıldı"),
   );
   for (entry, _) in entries.iter().zip(&as_param).filter(|(_, param)| **param) {
      let label = header_text(&entry.label);
      let line = match &entry.kind {
         Kind::Number { min, max } => {
            format!("{} number {} {}..{} {label}", entry.param, entry.value, num(*min), num(*max))
         },
         Kind::Color => format!("{} color {} {label}", entry.param, entry.value),
         Kind::Select(options) => {
            // A select's default is its first option.
            let mut options: Vec<&str> = options.iter().copied().filter(|option| *option != entry.value).collect();
            options.insert(0, &entry.value);
            format!("{} select {} {label}", entry.param, options.join("|"))
         },
      };
      let _ = writeln!(css, " * @param {line}");
   }
   css.push_str(" **/\n:root {\n");
   if let Some(url) = image_url(&draft.image) {
      let _ = writeln!(css, "  --background-image: {url};");
   }
   for (entry, param) in entries.iter().zip(as_param) {
      if param {
         let _ = writeln!(css, "  {}: var(--param-{});", entry.var, entry.param);
      } else {
         let _ = writeln!(css, "  {}: {};", entry.var, entry.value);
      }
   }
   css.push_str("}\n");
   css
}

/// Whether `css` starts with a header this dialog wrote.
fn has_marker(css: &str) -> bool {
   let Some(header) = css.trim_start().strip_prefix("/*") else {
      return false;
   };
   let header = header.split("*/").next().unwrap_or_default();
   header
      .lines()
      .any(|line| line.trim().trim_start_matches('*').trim() == MARKER)
}

/// The draft `css`, a file this dialog wrote, opens as, `picked` being what
/// its gear set since.
pub(super) fn read(file: &str, css: &str, picked: &Picked) -> Result<Draft, String> {
   let spec = ThemeSpec::parse_file(file, css)?;
   let params = &spec.meta.params;
   let get = |var: &str| -> Option<String> {
      let raw = spec.root.get(var)?.trim();
      let Some(name) = raw
         .strip_prefix("var(--param-")
         .and_then(|rest| rest.strip_suffix(')'))
      else {
         return Some(raw.to_owned());
      };
      params
         .iter()
         .find(|param| param.name == name.trim())
         .map(|param| param.css(picked))
   };
   let number = |var: &str, default: f64, max: f64| {
      get(var)
         .and_then(|text| text.trim().parse::<f64>().ok())
         .filter(|number| number.is_finite())
         .map_or(default, |number| number.clamp(0.0, max))
   };
   let mut draft = Draft::fresh(current);
   draft.name.clone_from(&spec.meta.name);
   if let Some(url) = get("--background-image").as_deref().and_then(url_inside) {
      if url.starts_with("https://") {
         draft.link.clone_from(&url);
         draft.image = Image::Link(url);
      } else {
         draft.image = Image::File(url);
      }
   }
   draft.dim = number("--background-dim", draft.dim, 1.0);
   draft.fit = pick_of(&FITS, &get("--background-fit").unwrap_or_default());
   for (opacity, (_, var, _)) in draft.surfaces.iter_mut().zip(SURFACES) {
      *opacity = number(var, 1.0, 1.0);
   }
   draft.border = number("--border-opacity", 1.0, 1.0);
   draft.colors_on = get(COLORS[0].var).is_some();
   if draft.colors_on {
      for (text, slot) in draft.colors.iter_mut().zip(&COLORS) {
         if let Some(color) = get(slot.var).as_deref().and_then(hex) {
            *text = color;
         }
      }
      draft.border_color = get(BORDER_COLOR).as_deref().and_then(hex).unwrap_or_default();
      draft.input_color = get(INPUT_COLOR).as_deref().and_then(hex).unwrap_or_default();
   }
   draft.round = number("--radius-scale", 1.0, 2.0);
   Ok(draft)
}

/// What `url("...")` holds.
fn url_inside(value: &str) -> Option<String> {
   let inner = value.trim().strip_prefix("url(")?.strip_suffix(')')?.trim();
   let inner = inner.trim_matches(['"', '\'']);
   (!inner.is_empty()).then(|| inner.to_owned())
}

/// `<slug>.theme.css` for a theme named `name`, with `-2`, `-3`... until no
/// file `taken` has it.
pub(super) fn unique_file(name: &str, taken: impl Fn(&str) -> bool) -> String {
   let first = import::theme_file_name(&header_text(name), "");
   let stem = first.strip_suffix(".theme.css").unwrap_or("theme").to_owned();
   let mut file = first;
   let mut n = 2_u32;
   while taken(&file) {
      file = format!("{stem}-{n}.theme.css");
      n += 1;
   }
   file
}

/// A free name in the themes folder for the picture at `source` behind
/// theme `file`: `<stem>-bg.<ext>`, only characters any loader takes.
fn image_name(file: &str, source: &Path, taken: impl Fn(&str) -> bool) -> Option<String> {
   let ext = source.extension()?.to_string_lossy().to_ascii_lowercase();
   if !PICTURES.contains(&ext.as_str()) {
      return None;
   }
   let stem: String = file
      .strip_suffix(".theme.css")
      .unwrap_or(file)
      .chars()
      .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
      .take(48)
      .collect();
   let stem = if stem.is_empty() { "theme".to_owned() } else { stem };
   let mut name = format!("{stem}-bg.{ext}");
   let mut n = 2_u32;
   while taken(&name) {
      name = format!("{stem}-bg-{n}.{ext}");
      n += 1;
   }
   Some(name)
}

/// How long an answer of [`is_creator`] stands without asking the disk.
const SEEN_TTL: Duration = Duration::from_secs(2);

type Stamp = (Option<SystemTime>, u64);
/// File, its stamp, the answer and when the disk was last asked.
static SEEN: Mutex<BTreeMap<String, (Stamp, bool, Instant)>> = Mutex::new(BTreeMap::new());

/// Drops what is known of `file`, as it was just written here.
fn forget_seen(file: &str) {
   SEEN.lock().unwrap_or_else(PoisonError::into_inner).remove(file);
}

/// Whether themes folder file `file` was made here. The Themes tab asks every
/// frame, so an answer stands for [`SEEN_TTL`] and then is kept only while the
/// file's stamp is the same.
pub(super) fn is_creator(file: &str) -> bool {
   if !file.to_ascii_lowercase().ends_with(".theme.css") {
      return false;
   }
   let now = Instant::now();
   if let Some((_, marked, at)) = SEEN.lock().unwrap_or_else(PoisonError::into_inner).get(file)
      && now.duration_since(*at) < SEEN_TTL
   {
      return *marked;
   }
   let path = looks::themes_dir().join(file);
   let Ok(meta) = std::fs::metadata(&path) else {
      return false;
   };
   let stamp = (meta.modified().ok(), meta.len());
   let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some((known, marked, at)) = seen.get_mut(file)
      && *known == stamp
   {
      *at = now;
      return *marked;
   }
   // The header comes first: a few kilobytes hold it.
   let mut head = Vec::new();
   let marked = std::fs::File::open(&path)
      .and_then(|file| file.take(8 * 1024).read_to_end(&mut head))
      .is_ok()
      && has_marker(&String::from_utf8_lossy(&head));
   seen.insert(file.to_owned(), (stamp, marked, now));
   marked
}

/// The dialog on screen.
struct Creator {
   shown: u64,
   tree:  u64,
   /// The file it saves over, None for a new theme.
   file:  Option<String>,
   draft: Draft,
   error: Option<String>,
   busy:  bool,
}

static CREATOR: Mutex<Option<Creator>> = Mutex::new(None);

// Node keys.
const K_NAME: u32 = 1;
const K_PICK: u32 = 10;
const K_CLEAR: u32 = 11;
const K_LINK: u32 = 12;
const K_DIM: u32 = 13;
const K_FIT: u32 = 14;
const K_ALL: u32 = 20;
/// The four surfaces, from here.
const K_SURFACE: u32 = 21;
const K_BORDER: u32 = 25;
const K_COLORS_ON: u32 = 30;
/// The seven colors, from here.
const K_COLOR: u32 = 31;
const K_ROUND: u32 = 40;
const K_BORDER_COLOR: u32 = 41;
const K_INPUT_COLOR: u32 = 42;
/// Added to a control's key for its label, column and swatch.
const LABEL: u32 = 1000;
const COLUMN: u32 = 2000;
const SWATCH: u32 = 3000;
/// Section headings and layout from here.
const LAYOUT: u32 = 5000;

/// Set while the dialog draws number fields instead of Discord's sliders and
/// select: a dialog before it never drew a second frame, which a native
/// crash in one of those controls would explain (2.0.102170 crashed opening
/// it over Settings, unexplained when this was written).
static CAREFUL: AtomicBool = AtomicBool::new(false);

/// Written before a dialog's first frame and removed once a second frame
/// builds or it closes: found when opening, the dialog before it crashed
/// Discord, and [`CAREFUL_FILE`] keeps that.
const DRAWING_FILE: &str = "theme-creator.drawing";
/// `version opens`: the version of this crate whose creator crashed and how
/// many more dialogs stay careful; it runs out after [`CAREFUL_OPENS`].
const CAREFUL_FILE: &str = "theme-creator.careful";
/// How many dialogs after a suspected crash draw careful.
const CAREFUL_OPENS: u32 = 3;
/// Seconds after opening at which a dialog that is still alive counts as
/// drawn: a normal Discord quit with it open must not read as a crash.
const SAFE_AFTER_SECS: u64 = 3;

fn home_file(name: &str) -> Option<PathBuf> {
   phoenix_runtime::state().map(|state| state.home.join(name))
}

/// Whether this dialog draws fields only, after learning from
/// [`DRAWING_FILE`] that the one before it crashed.
fn careful_now() -> bool {
   let version = env!("CARGO_PKG_VERSION");
   if let Some(drawing) = home_file(DRAWING_FILE)
      && drawing.exists()
   {
      let _ = std::fs::remove_file(&drawing);
      if let Some(careful) = home_file(CAREFUL_FILE) {
         let _ = std::fs::write(careful, format!("{version} {CAREFUL_OPENS}"));
      }
      log::warn!(
         "theme creator: the last dialog never reached safety (Discord likely crashed drawing \
          it), so the next {CAREFUL_OPENS} use number fields for sliders and select"
      );
   }
   let Some(careful) = home_file(CAREFUL_FILE) else {
      return false;
   };
   let Ok(text) = std::fs::read_to_string(&careful) else {
      return false;
   };
   let mut parts = text.split_whitespace();
   let left = match (parts.next(), parts.next().and_then(|n| n.parse::<u32>().ok())) {
      (Some(saved), Some(left)) if saved == version => left,
      _ => return false,
   };
   if left == 0 {
      let _ = std::fs::remove_file(&careful);
      log::info!("theme creator: careful mode expired");
      return false;
   }
   let left = left - 1;
   let _ = std::fs::write(&careful, format!("{version} {left}"));
   log::info!("theme creator: careful mode in use, {left} more opens after this");
   if left == 0 {
      log::info!("theme creator: careful mode expires after this dialog");
   }
   true
}

/// Whether the dialog draws Discord's sliders.
fn native_sliders() -> bool {
   !CAREFUL.load(Ordering::Acquire) && drawn(PageControl::Slider)
}

/// Opens the dialog for a new theme, or for `file`, one it made, prefilled
/// from it and what its gear set.
pub(super) fn open(file: Option<String>) {
   log::info!("theme creator: opening for {:?}", file.as_deref().unwrap_or("a new theme"));
   std::thread::spawn(move || {
      // A panic here would end the thread without a word in the log.
      if let Err(payload) = std::panic::catch_unwind(move || open_now(file)) {
         let why = payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_default();
         log::warn!("theme creator: opening panicked: {why}");
      }
   });
}

/// [`open`] on its worker thread.
fn open_now(file: Option<String>) {
   {
      if !crate::modal::hooked() {
         return report(Err(
            t("Tema ayarları, Discord'un bu derlemede bulunmayan diyaloglarını ister").to_owned(),
         ));
      }
      let draft = match &file {
         None => Draft::fresh(current),
         Some(file) => {
            let picked = crate::mana_theme::theme_settings(file);
            match read_contained_theme(&looks::themes_dir(), file)
               .and_then(|css| read(file, &css, &picked))
            {
               Ok(draft) => draft,
               Err(err) => return report(Err(tf("{} okunamadı: {}", &[file, &err]))),
            }
         },
      };
      let tree = NEXT_TREE.fetch_add(1, Ordering::Relaxed);
      let opening = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
      let mut creator = Creator {
         shown: 0,
         tree,
         file,
         draft,
         error: None,
         busy: false,
      };
      crate::modal::refill_page_fields();
      let careful = careful_now();
      CAREFUL.store(careful, Ordering::Release);
      if let Some(drawing) = home_file(DRAWING_FILE) {
         let _ = std::fs::write(drawing, tree.to_string());
      }
      // Each node of the first frame is logged before it is built, written
      // to the file at once, so a crash names the last one reached.
      crate::modal::trace_page(tree, "theme creator", Box::new(drawn_safely));
      // No paint signal exists, so a dialog alive this long drew its first
      // frame; only its own marker is removed, not a newer dialog's.
      std::thread::spawn(move || {
         std::thread::sleep(std::time::Duration::from_secs(SAFE_AFTER_SECS));
         if let Some(drawing) = home_file(DRAWING_FILE)
            && std::fs::read_to_string(&drawing).is_ok_and(|text| text == tree.to_string())
         {
            let _ = std::fs::remove_file(drawing);
         }
      });
      let closed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || close(tree));
      creator.shown = crate::modal::open_page_closing(dialog(&creator), Some(closed));
      log::info!(
         "theme creator: opened as page {} (tree {tree}, careful: {careful}) for {:?}",
         creator.shown,
         creator.file.as_deref().unwrap_or("a new theme"),
      );
      let older = CREATOR
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .replace(creator);
      drop(opening);
      if let Some(older) = older {
         crate::modal::close_page(older.shown);
         crate::modal::recycle_sliders(older.tree);
      }
   }
}

/// The dialog drew a frame and Discord lived to build the next one.
fn drawn_safely() {
   if let Some(drawing) = home_file(DRAWING_FILE) {
      let _ = std::fs::remove_file(drawing);
   }
}

/// Forgets the dialog drawn as `tree` once it closed.
fn close(tree: u64) {
   drawn_safely();
   let mut slot = CREATOR.lock().unwrap_or_else(PoisonError::into_inner);
   if slot.as_ref().is_some_and(|creator| creator.tree == tree) {
      *slot = None;
   }
   drop(slot);
   crate::modal::recycle_sliders(tree);
}

/// Closes the dialog drawn as `tree`.
fn dismiss(tree: u64) {
   let shown = CREATOR
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|creator| creator.tree == tree)
      .map(|creator| creator.shown);
   if let Some(shown) = shown {
      crate::modal::close_page(shown);
   }
   close(tree);
}

/// What an event asks of the dialog after changing the draft.
#[derive(Debug, PartialEq, Eq)]
enum Effect {
   /// Nothing to draw again: a text box shows what was typed.
   Quiet,
   Redraw,
   /// Draw again with every text box refilled from the draft.
   Refill,
}

/// Sets `slot` to `number` when it is one, kept in `0..=max`.
fn set(slot: &mut f64, number: Option<f64>, max: f64) -> Effect {
   match number.filter(|number| number.is_finite()) {
      Some(number) if (number.clamp(0.0, max) - *slot).abs() > f64::EPSILON => {
         *slot = number.clamp(0.0, max);
         Effect::Redraw
      },
      _ => Effect::Quiet,
   }
}

/// What typing `text` into the control keyed `key` changes. Sliders send
/// what they show: percents as 0..100.
fn typed(draft: &mut Draft, key: u32, text: &str) -> Effect {
   let number = text.trim().parse::<f64>().ok();
   let percent = number.map(|number| number.round() / 100.0);
   match key {
      K_NAME => {
         text.clone_into(&mut draft.name);
         Effect::Quiet
      },
      K_LINK => {
         let before = draft.image.clone();
         text.clone_into(&mut draft.link);
         let link = text.trim();
         if valid_link(link) {
            draft.set_image(Image::Link(link.to_owned()));
         } else if matches!(draft.image, Image::Link(_)) {
            draft.image = Image::None;
         }
         // A redraw replaces the page and may drop focus, so only when the
         // picture (and so its label) changed.
         if draft.image == before { Effect::Quiet } else { Effect::Redraw }
      },
      K_DIM => set(&mut draft.dim, percent, 1.0),
      K_FIT if FITS.contains(&text) => {
         text.clone_into(&mut draft.fit);
         Effect::Redraw
      },
      K_ALL => {
         let Some(all) = percent.filter(|all| all.is_finite()) else {
            return Effect::Quiet;
         };
         draft.surfaces = [all.clamp(0.0, 1.0); 4];
         // Fields where sliders aren't drawn show what they were made with.
         if native_sliders() {
            Effect::Redraw
         } else {
            Effect::Refill
         }
      },
      K_SURFACE..K_BORDER => set(&mut draft.surfaces[(key - K_SURFACE) as usize], percent, 1.0),
      K_BORDER => set(&mut draft.border, percent, 1.0),
      K_COLOR..K_ROUND if ((key - K_COLOR) as usize) < COLORS.len() => {
         let slot = &mut draft.colors[(key - K_COLOR) as usize];
         text.trim().clone_into(slot);
         // The swatch follows once it is a color.
         if hex(text).is_some() { Effect::Redraw } else { Effect::Quiet }
      },
      K_ROUND => set(&mut draft.round, number.map(|round| (round * 20.0).round() / 20.0), 2.0),
      K_BORDER_COLOR => {
         text.trim().clone_into(&mut draft.border_color);
         Effect::Quiet
      },
      K_INPUT_COLOR => {
         text.trim().clone_into(&mut draft.input_color);
         Effect::Quiet
      },
      _ => Effect::Quiet,
   }
}

/// What `event` changes in `draft`, None for what it doesn't handle here.
fn edit(draft: &mut Draft, event: &PageEvent) -> Option<Effect> {
   match event {
      PageEvent::Typed(key, text) => Some(typed(draft, *key, text)),
      PageEvent::Toggled(K_COLORS_ON, on) => {
         draft.colors_on = *on;
         Some(Effect::Redraw)
      },
      PageEvent::Pressed(K_CLEAR) => {
         draft.image = Image::None;
         draft.link.clear();
         Some(Effect::Refill)
      },
      _ => None,
   }
}

/// Applies `event` on the dialog drawn as `tree` and draws it again.
fn change(tree: u64, event: &PageEvent) {
   if matches!(event, PageEvent::Pressed(K_PICK)) {
      std::thread::spawn(move || pick_image(tree));
      return;
   }
   update(tree, |draft| edit(draft, event));
}

/// Runs `change` on the draft of the dialog drawn as `tree`, then draws it
/// again as the effect asks.
fn update(tree: u64, change: impl FnOnce(&mut Draft) -> Option<Effect>) {
   let mut slot = CREATOR.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(creator) = slot.as_mut().filter(|creator| creator.tree == tree) else {
      return;
   };
   let Some(effect) = change(&mut creator.draft) else {
      return;
   };
   let had_error = creator.error.take().is_some();
   if effect == Effect::Quiet && !had_error {
      return;
   }
   let (shown, page) = (creator.shown, dialog(creator));
   drop(slot);
   if effect == Effect::Refill {
      crate::modal::refill_page_fields();
   }
   crate::modal::replace_page(shown, page);
}

/// Asks for a picture for the dialog drawn as `tree`.
fn pick_image(tree: u64) {
   let Some(path) = phoenix_ui_desktop::pick_path(&IMAGE) else {
      return;
   };
   update(tree, |draft| {
      draft.set_image(Image::Picked(path));
      draft.link.clear();
      Some(Effect::Refill)
   });
}

/// Shows `error` on the dialog drawn as `tree`, ready to save again.
fn fail(tree: u64, error: String) {
   let mut slot = CREATOR.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(creator) = slot.as_mut().filter(|creator| creator.tree == tree) else {
      drop(slot);
      return report(Err(error));
   };
   creator.error = Some(error);
   creator.busy = false;
   let (shown, page) = (creator.shown, dialog(creator));
   drop(slot);
   crate::modal::replace_page(shown, page);
}

/// Saves the dialog drawn as `tree`, closes it and turns the theme on.
fn save(tree: u64) {
   let taken = {
      let mut slot = CREATOR.lock().unwrap_or_else(PoisonError::into_inner);
      let Some(creator) = slot.as_mut().filter(|creator| creator.tree == tree && !creator.busy) else {
         return;
      };
      creator.busy = true;
      let taken = (creator.draft.clone(), creator.file.clone());
      drop(slot);
      taken
   };
   std::thread::spawn(move || {
      let (mut draft, file) = taken;
      if header_text(&draft.name).is_empty() {
         return fail(tree, t("Temaya bir ad ver").to_owned());
      }
      if !draft.link.trim().is_empty() && !matches!(draft.image, Image::Link(_)) {
         return fail(tree, t("Bağlantı https:// ile başlayan bir resim adresi olmalı").to_owned());
      }
      let dir = looks::themes_dir();
      if let Err(err) = std::fs::create_dir_all(&dir) {
         return fail(tree, err.to_string());
      }
      let file = file.unwrap_or_else(|| unique_file(&draft.name, |file| dir.join(file).exists()));
      if let Image::Picked(source) = &draft.image {
         let Some(name) = image_name(&file, source, |name| dir.join(name).exists()) else {
            return fail(tree, t("Bu resim türü desteklenmiyor").to_owned());
         };
         if let Err(err) = std::fs::copy(source, dir.join(&name)) {
            return fail(tree, tf("{} okunamadı: {}", &[&source.display(), &err]));
         }
         draft.image = Image::File(name);
      }
      let text = generate(&draft);
      let saved = ThemeSpec::parse_file(&file, &text).and_then(|spec| {
         import::save(&dir, &Imported {
            file: file.clone(),
            text,
            spec,
         })
         .map_err(|err| err.to_string())
      });
      if let Err(err) = saved {
         return fail(tree, tf("Tema oluşturulamadı: {}", &[&err]));
      }
      forget_seen(&file);
      // The file's values are what was picked now, so older picks go.
      let forgot = super::forget_settings(&file);
      dismiss(tree);
      let applied = looks::apply_file(Owner::Settings, &file);
      report(applied.and(forgot).map(|()| tf("{} kaydedildi ve açıldı", &[&file])));
   });
}

/// A section: its heading, then `children`.
fn section(key: u32, title: &str, children: Vec<PageNode>) -> PageNode {
   let mut column = node(key, PageKind::Column {
      gap:   Space::Sm,
      align: Align::Stretch,
   });
   column.children.push(node(key + 1, PageKind::Text {
      text:  title.to_owned(),
      style: TextStyle::Heading,
      color: None,
   }));
   column.children.extend(children);
   column
}

/// `control` under `label`.
fn labeled(label: String, control: PageNode) -> PageNode {
   let key = control.key;
   let mut column = node(key + COLUMN, PageKind::Column {
      gap:   Space::Xs,
      align: Align::Stretch,
   });
   column.children = vec![
      node(key + LABEL, PageKind::Text {
         text:  label,
         style: TextStyle::Label,
         color: None,
      }),
      control,
   ];
   column
}

/// A slider over `min..=max`, or a field where this build draws none.
fn slider(key: u32, min: f64, max: f64, step: f64, value: f64) -> PageNode {
   let value = within(value, min, max);
   if slides(min, max) && !CAREFUL.load(Ordering::Acquire) {
      node(key, PageKind::Slider {
         min:   single(min),
         max:   single(max),
         step:  single(step),
         value: single(value),
         marks: Vec::new(),
      })
   } else {
      field(key, written(value), written(min))
   }
}

/// `value` kept in `min..=max`, `min` when it is not a number.
fn within(value: f64, min: f64, max: f64) -> f64 {
   if value.is_nan() || min > max { min } else { value.clamp(min, max) }
}

/// The four surfaces' mean opacity, what "all" shows, in `0..=1`.
fn average(surfaces: &[f64; 4]) -> f64 {
   within(surfaces.iter().sum::<f64>() / 4.0, 0.0, 1.0)
}

/// A 0..100 % slider for `fraction`, labeled with its value.
fn percent_slider(key: u32, label: &str, fraction: f64) -> PageNode {
   let percent = (fraction * 100.0).round();
   labeled(
      tf("{} (%{})", &[&label, &percent]),
      slider(key, 0.0, 100.0, 1.0, percent),
   )
}

fn button(key: u32, label: &str) -> PageNode {
   node(key, PageKind::Button {
      label:    label.to_owned(),
      icon:     None,
      style:    ButtonStyle::Secondary,
      active:   false,
      disabled: false,
   })
}

fn select(key: u32, options: &[&str], labels: &[&str], picked: &str) -> PageNode {
   if CAREFUL.load(Ordering::Acquire) {
      // `typed` takes an option's value typed into the field.
      return field(key, picked.to_owned(), options.join(" / "));
   }
   node(key, PageKind::Select {
      entries:  options
         .iter()
         .zip(labels)
         .map(|(value, label)| {
            SelectEntry {
               value: (*value).to_owned(),
               label: t(label).to_owned(),
            }
         })
         .collect(),
      selected: Some(picked.to_owned()),
   })
}

/// A color's box, with a swatch where this build has Discord's badge.
fn color_row(key: u32, label: &str, text: &str, placeholder: &str) -> PageNode {
   let mut row = node(key + SWATCH + 500, PageKind::Row {
      gap:   Space::Sm,
      align: Align::Center,
      wrap:  false,
   });
   if let Some([r, g, b]) = hex(text).as_deref().and_then(parse_hex)
      && drawn(PageControl::Badge)
   {
      row.children.push(node(key + SWATCH, PageKind::Badge {
         text:  text.to_owned(),
         color: Some(u32::from_be_bytes([0, r, g, b])),
      }));
   }
   row.children.push(field(key, text.to_owned(), placeholder.to_owned()));
   let mut column = labeled(label.to_owned(), row);
   column.key = key + COLUMN;
   column.children[0].key = key + LABEL;
   column
}

/// The dialog of `creator`, its sections top to bottom.
#[expect(clippy::too_many_lines, reason = "one node tree, read in order")]
fn dialog(creator: &Creator) -> crate::modal::PageModalSpec {
   let draft = &creator.draft;
   let mut body = node(LAYOUT, PageKind::Column {
      gap:   Space::Lg,
      align: Align::Stretch,
   });

   body.children.push(section(LAYOUT + 10, t("Ad"), vec![field(
      K_NAME,
      draft.name.clone(),
      t("Temanın adı").to_owned(),
   )]));

   let mut buttons = node(LAYOUT + 25, PageKind::Row {
      gap:   Space::Sm,
      align: Align::Center,
      wrap:  true,
   });
   buttons.children = vec![button(K_PICK, t("Resim seç")), button(K_CLEAR, t("Kaldır"))];
   let shown = match &draft.image {
      Image::None => t("Arka plan resmi yok").to_owned(),
      Image::File(file) => tf("Resim: {}", &[file]),
      Image::Link(link) => tf("Resim: {}", &[link]),
      Image::Picked(path) => tf("Resim: {}", &[&path.display()]),
   };
   body.children.push(section(LAYOUT + 20, t("Arka plan"), vec![
      buttons,
      node(LAYOUT + 26, PageKind::Text {
         text:  shown,
         style: TextStyle::Muted,
         color: None,
      }),
      labeled(
         t("Link").to_owned(),
         field(K_LINK, draft.link.clone(), "https://".to_owned()),
      ),
      percent_slider(K_DIM, t("Karartma"), draft.dim),
      labeled(
         t("Sığdırma").to_owned(),
         select(K_FIT, &FITS, &["Kapla", "Sığdır", "Ortala", "Uzat"], &draft.fit),
      ),
   ]));

   let all = average(&draft.surfaces);
   let mut opacity = vec![percent_slider(K_ALL, t("Hepsi"), all)];
   for ((key, (_, _, label)), fraction) in (K_SURFACE..).zip(SURFACES).zip(draft.surfaces) {
      opacity.push(percent_slider(key, t(label), fraction));
   }
   opacity.push(percent_slider(K_BORDER, t("Kenarlık saydamlığı"), draft.border));
   body.children.push(section(LAYOUT + 30, t("Saydamlık"), opacity));

   let mut colors = vec![node(K_COLORS_ON, PageKind::Toggle {
      label: t("Renkleri değiştir").to_owned(),
      on:    draft.colors_on,
   })];
   if draft.colors_on {
      for ((key, slot), text) in (K_COLOR..).zip(&COLORS).zip(&draft.colors) {
         colors.push(color_row(key, t(slot.label), text, slot.default));
      }
   } else {
      colors.push(node(LAYOUT + 45, PageKind::Text {
         text:  t("Kapalıyken Discord'un kendi renkleri kalır.").to_owned(),
         style: TextStyle::Muted,
         color: None,
      }));
   }
   body.children.push(section(LAYOUT + 40, t("Renkler"), colors));

   let mut tuning = vec![labeled(
      tf("Köşe yuvarlaklığı ({})", &[&num(draft.round)]),
      slider(K_ROUND, 0.0, 2.0, 0.05, draft.round),
   )];
   if draft.colors_on {
      let discords = t("Boş: Discord'un");
      tuning.push(color_row(K_BORDER_COLOR, t("Kenarlık rengi"), &draft.border_color, discords));
      tuning.push(color_row(K_INPUT_COLOR, t("Mesaj kutusu arka planı"), &draft.input_color, discords));
   }
   body.children.push(section(LAYOUT + 50, t("İnce ayarlar"), tuning));

   if let Some(error) = &creator.error {
      body.children.push(node(LAYOUT + 60, PageKind::Text {
         text:  error.clone(),
         style: TextStyle::Body,
         color: Some(0x00ED_4245),
      }));
   }

   let mut root = node(LAYOUT + 1, PageKind::Scroll {
      max_height: Some(520),
      columns:    1,
   });
   root.children.push(body);

   let tree = creator.tree;
   let on_event: Arc<dyn Fn(PageEvent) + Send + Sync> = Arc::new(move |event| change(tree, &event));
   crate::modal::PageModalSpec {
      title:    match &creator.file {
         None => t("Kendi Temanı Oluştur").to_owned(),
         Some(file) => tf("Temayı düzenle: {}", &[file]),
      },
      sections: vec![
         crate::modal::ModalSection::Tree {
            page: tree,
            root,
            on_event,
         },
         crate::modal::ModalSection::Dialog {
            subtitle: Some(t("Kaydedince tema açılır; ayarları sonra dişliden de değişir.").to_owned()),
            size:     DialogSize::Medium,
         },
         crate::modal::ModalSection::Footer(vec![
            crate::modal::ModalButton {
               label:    t("İptal").to_owned(),
               danger:   false,
               primary:  false,
               on_press: Arc::new(move || dismiss(tree)),
            },
            crate::modal::ModalButton {
               label:    t("Kaydet").to_owned(),
               danger:   false,
               primary:  true,
               on_press: Arc::new(move || save(tree)),
            },
         ]),
      ],
   }
}

#[cfg(test)]
mod tests {
   use phoenix_themes::{
      Picked,
      ThemeSpec,
   };
   use serde_json::json;

   use super::{
      Draft,
      Effect,
      Image,
      K_ALL,
      K_LINK,
      generate,
      has_marker,
      read,
      typed,
      unique_file,
   };

   fn draft() -> Draft {
      let mut draft = Draft::fresh(|_| None);
      draft.name = "Gece Mavisi".to_owned();
      draft
   }

   #[test]
   fn colors_off_writes_no_color_variables() {
      let css = generate(&draft());
      for var in [
         "--bg-1",
         "--bg-2",
         "--bg-3",
         "--bg-4",
         "--text-1",
         "--text-3",
         "--brand-500",
         "--ui-border-color",
         "--channeltextarea-background",
      ] {
         assert!(!css.contains(var), "{var} in\n{css}");
      }
      assert!(css.contains("--surface-opacity-3: var(--param-opchat);"), "{css}");
      assert!(css.contains("--radius-scale: var(--param-round);"), "{css}");
      // No picture, no background variables.
      assert!(!css.contains("--background-"), "{css}");
      assert!(has_marker(&css));
      let spec = ThemeSpec::parse_file("gece.theme.css", &css).expect("parses");
      assert_eq!(spec.meta.name, "Gece Mavisi");
      assert_eq!(spec.meta.params.len(), 6);
   }

   #[test]
   fn new_themes_never_take_a_used_name() {
      let taken = ["Gece-Mavisi.theme.css", "Gece-Mavisi-2.theme.css"];
      let free = |file: &str| taken.contains(&file);
      assert_eq!(unique_file("Gece Mavisi", free), "Gece-Mavisi-3.theme.css");
      assert_eq!(unique_file("Gündüz", free), "Gündüz.theme.css");
      assert_eq!(unique_file("  */ ", |_| false), "theme.theme.css");
   }

   #[test]
   fn a_saved_theme_opens_again_as_it_was_saved() {
      let mut draft = draft();
      draft.image = Image::File("Gece-Mavisi-bg.png".to_owned());
      draft.dim = 0.35;
      draft.fit = "contain".to_owned();
      draft.surfaces = [0.9, 0.8, 0.7, 0.6];
      draft.border = 0.4;
      draft.colors_on = true;
      draft.colors[6] = "#ff7a3c".to_owned();
      draft.border_color = "#101010".to_owned();
      draft.input_color = "#202020".to_owned();
      draft.round = 1.5;
      let css = generate(&draft);
      let spec = ThemeSpec::parse_file("gece.theme.css", &css).expect("parses");
      // More values than parameters: the rest are written as they are.
      assert_eq!(spec.meta.params.len(), phoenix_themes::params::MAX_PARAMS);
      assert!(css.contains("--background-image: url(\"Gece-Mavisi-bg.png\");"), "{css}");
      assert!(css.contains("--background-fit: var(--param-bgfit);"), "{css}");
      // This build draws neither.
      assert!(!css.contains("--background-position") && !css.contains("--background-blur"));
      assert_eq!(read("gece.theme.css", &css, &Picked::new()), Ok(draft));

      // What the gear picked since wins over the file's defaults.
      let picked = Picked::from([("opchat".to_owned(), json!(0.25))]);
      let again = read("gece.theme.css", &css, &picked).expect("reads");
      assert!((again.surfaces[2] - 0.25).abs() < f64::EPSILON);

      // A link round-trips as a link.
      let mut linked = super::Draft::fresh(|_| None);
      linked.name = "Link".to_owned();
      assert_eq!(typed(&mut linked, K_LINK, "https://i.imgur.com/a.png"), Effect::Redraw);
      assert_eq!(linked.surfaces, super::SHOWING);
      let back = read("link.theme.css", &generate(&linked), &Picked::new()).expect("reads");
      assert_eq!(back, linked);
   }

   #[test]
   fn header_text_cannot_end_the_comment() {
      assert_eq!(super::header_text("a*\n/b"), "ab");
      assert_eq!(super::header_text("a**//b"), "ab");
      assert!(!super::header_text("*\r\n/ x *\t/").contains("*/"));
   }

   #[test]
   fn typing_the_same_link_does_not_redraw() {
      let mut draft = draft();
      assert_eq!(typed(&mut draft, K_LINK, "https://a.b/c.png"), Effect::Redraw);
      assert_eq!(typed(&mut draft, K_LINK, "https://a.b/c.png"), Effect::Quiet);
      assert_eq!(typed(&mut draft, K_LINK, "htt"), Effect::Redraw);
      assert_eq!(typed(&mut draft, K_LINK, "ht"), Effect::Quiet);
   }

   #[test]
   fn slider_values_stay_in_range() {
      use super::{
         average,
         within,
      };
      assert!((within(250.0, 0.0, 100.0) - 100.0).abs() < f64::EPSILON);
      assert!(within(f64::NAN, 0.0, 100.0).abs() < f64::EPSILON);
      assert!((within(-1.0, 0.0, 1.0)).abs() < f64::EPSILON);
      // A new theme's surfaces are all opaque: "all" shows 100%.
      let fresh = super::Draft::fresh(|_| None);
      assert!((average(&fresh.surfaces) - 1.0).abs() < f64::EPSILON);
      assert!((average(&[0.3, 0.6, 0.6, 0.9]) - 0.6).abs() < 1e-9);
      assert!(average(&[f64::NAN; 4]).abs() < f64::EPSILON);
   }

   /// An untouched new theme with a picture writes the picture's file, no
   /// colors (Discord's own stay), and surfaces the picture shows through.
   #[test]
   fn a_new_picture_theme_writes_a_visible_background() {
      let mut draft = super::Draft::fresh(|_| None);
      draft.name = "test".to_owned();
      draft.set_image(Image::File("test-bg.png".to_owned()));
      let css = generate(&draft);
      assert!(css.contains("--background-image: url(\"test-bg.png\");"), "{css}");
      assert!(!css.contains("--bg-") && !css.contains("--text-"), "{css}");
      let spec = ThemeSpec::parse_file("test.theme.css", &css).expect("parses");
      let dark = spec.resolve(phoenix_themes::ThemeMode::Dark);
      assert_eq!(dark.opacity.surfaces, [Some(0.3), Some(0.6), Some(0.6), Some(0.9)]);
      let wallpaper = spec.wallpaper(phoenix_themes::ThemeMode::Dark).expect("a picture");
      assert_eq!(wallpaper.image, "test-bg.png");
      assert!((wallpaper.dim - 0.2).abs() < 1e-6, "{}", wallpaper.dim);
   }

   #[test]
   fn the_master_slider_sets_every_surface() {
      let mut draft = draft();
      let _ = typed(&mut draft, K_ALL, "40");
      assert_eq!(draft.surfaces, [0.4; 4]);
   }
}
