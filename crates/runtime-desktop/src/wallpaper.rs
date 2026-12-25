//! A theme's background picture (`--background-image: url("file.png")` or
//! `url("https://…")` in its `:root`), drawn behind the whole window.
//!
//! An `https://` address goes to Discord's image loader as it is. GPUI draws
//! a picture from an address, so a file, in the themes folder,
//! is served on a loopback listener like [`crate::badge_art`]'s badges. The
//! address carries the file's time, so a changed picture is fetched anew.
//! The layout hook puts it first, under everything else, in each window's
//! outermost container ([`crate::elements`]); the theme's surface colors,
//! translucent where it wants the picture to show, do the rest, with
//! `--background-dim`'s black laid over the picture.

use std::{
   io::{
      Read,
      Write,
   },
   net::{
      Ipv4Addr,
      TcpListener,
      TcpStream,
   },
   path::PathBuf,
   sync::{
      Mutex,
      Once,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU32,
         AtomicU64,
         Ordering,
      },
   },
   thread,
   time::{
      Duration,
      UNIX_EPOCH,
   },
};

use phoenix_themes::{
   Color,
   Hsla,
   Wallpaper,
   surfaces::{
      Fit,
      Position,
   },
};

/// The picture showing: its file in the themes folder and its address.
#[derive(Clone, PartialEq, Eq)]
struct Showing {
   file: String,
   url:  String,
}

static SHOWING: Mutex<Option<Showing>> = Mutex::new(None);

/// The largest picture served.
const MOST_BYTES: u64 = 32 * 1024 * 1024;
const MOST_HEAD: usize = 8 * 1024;
const READ_WAIT: Duration = Duration::from_secs(2);

/// Shows `wallpaper`'s picture (a path in the themes folder or an address)
/// behind the window as it says, or nothing. Whether that changed what
/// shows, so the window lays out again. On the UI thread at the theme flush.
pub fn set(wallpaper: Option<Wallpaper>) -> bool {
   let drawn = wallpaper.as_ref().map_or(Look::NONE, Look::of);
   let restyled = LOOK.swap(drawn.pack(), Ordering::Relaxed) != drawn.pack();
   if let Some(wallpaper) = &wallpaper {
      Look::say_unsupported(wallpaper);
   }
   let moved = show(wallpaper.map(|wallpaper| wallpaper.image));
   if (restyled || moved) && drawn != Look::NONE {
      log::info!("wallpaper: drawn with dim {:.2}", drawn.dim());
   }
   moved || restyled
}

/// How the picture showing is drawn, packed in [`LOOK`] so the layout hook
/// reads it without a lock: the `--background-dim` alpha in 1/1000ths and
/// the `--background-fit`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Look {
   dim: u16,
   fit: Fit,
}

impl Look {
   const NONE: Self = Self {
      dim: 0,
      fit: Fit::Cover,
   };

   fn of(wallpaper: &Wallpaper) -> Self {
      // `dim` is kept to `0.0..=1.0` by the themes crate.
      #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
      let dim = (wallpaper.dim.clamp(0.0, 1.0) * 1000.0).round() as u16;
      Self {
         dim,
         fit: wallpaper.fit,
      }
   }

   const fn pack(self) -> u32 {
      let fit = match self.fit {
         Fit::Cover => 0,
         Fit::Contain => 1,
         Fit::Center => 2,
         Fit::Stretch => 3,
      };
      self.dim as u32 | fit << 16
   }

   const fn unpack(packed: u32) -> Self {
      Self {
         dim: (packed & 0xFFFF) as u16,
         fit: match (packed >> 16) & 0b11 {
            1 => Fit::Contain,
            2 => Fit::Center,
            3 => Fit::Stretch,
            _ => Fit::Cover,
         },
      }
   }

   /// The alpha of the black laid over the picture, 0 for none.
   pub fn dim(self) -> f32 {
      f32::from(self.dim) / 1000.0
   }

   /// `--background-fit`.
   pub const fn fit(self) -> Fit {
      self.fit
   }

   /// GPUI's `ObjectFit` for [`Self::fit`]. `center` has no exact match:
   /// `ObjectFit::None` keeps its own size at the top left, `ScaleDown`
   /// keeps it centred and only shrinks a picture larger than the window.
   pub const fn object_fit(self) -> crate::gpui::ObjectFit {
      use crate::gpui::ObjectFit;
      match self.fit {
         Fit::Cover => ObjectFit::Cover,
         Fit::Contain => ObjectFit::Contain,
         Fit::Stretch => ObjectFit::Fill,
         Fit::Center => ObjectFit::ScaleDown,
      }
   }

   /// Logs once each setting this build draws no differently: GPUI's `Img`
   /// here exposes no blur or position. The fit is logged by the layout
   /// hook, which knows whether `Img`'s `object_fit` was located.
   fn say_unsupported(wallpaper: &Wallpaper) {
      static BLUR: Once = Once::new();
      static POSITION: Once = Once::new();
      if wallpaper.blur > 0.0 {
         BLUR.call_once(|| log::info!("wallpaper: blur is not supported on this build"));
      }
      if wallpaper.position != Position::Center {
         POSITION.call_once(|| {
            log::info!(
               "wallpaper: position {:?} is not supported on this build, the picture is centred",
               wallpaper.position
            );
         });
      }
   }
}

/// The [`Look`] of the picture showing, packed.
static LOOK: AtomicU32 = AtomicU32::new(0);

/// How the picture showing is drawn.
pub fn look() -> Look {
   Look::unpack(LOOK.load(Ordering::Relaxed))
}

/// The most opaque surface colors [`keep`] holds.
const MOST_KEPT: usize = 16;

/// The opaque surface colors the theme showing made opaque on purpose, as
/// `0xRRGGBBAA`, in two tables: [`KEPT_AT`] says which one is read and how
/// many of its colors are set. Read lock-free by the layout hook, which
/// leaves frames painted with one in place.
static KEPT: [[AtomicU32; MOST_KEPT]; 2] = [const { [const { AtomicU32::new(0) }; MOST_KEPT] }; 2];
/// The [`KEPT`] table read (bit 8) and its colors set (the low byte): one
/// swap puts a whole new set in, so the layout never reads a half-written or
/// empty one between two flushes (a frame of unveiled surfaces).
static KEPT_AT: AtomicU32 = AtomicU32::new(0);
/// Held by [`keep`] while it writes the table not read, so two flushes never
/// write the same one.
static KEEPING: Mutex<()> = Mutex::new(());

/// [`KEPT_AT`]'s table and length.
const fn kept_at(at: u32) -> (usize, usize) {
   (((at >> 8) & 1) as usize, (at & 0xFF) as usize)
}

/// Keeps `colors` (at most [`MOST_KEPT`]) as the theme's own opaque surfaces.
/// At every theme flush: only a set other than the one kept is written, into
/// the table not read, then swapped in.
pub fn keep(colors: &[Color]) {
   let colors = &colors[..colors.len().min(MOST_KEPT)];
   let _writing = KEEPING.lock().unwrap_or_else(PoisonError::into_inner);
   let (read, len) = kept_at(KEPT_AT.load(Ordering::Acquire));
   if len == colors.len()
      && KEPT[read]
         .iter()
         .zip(colors)
         .all(|(slot, color)| slot.load(Ordering::Relaxed) == color.to_rgba_u32())
   {
      return;
   }
   let next = read ^ 1;
   for (slot, color) in KEPT[next].iter().zip(colors) {
      slot.store(color.to_rgba_u32(), Ordering::Relaxed);
   }
   // `next` is 0 or 1 and the length at most `MOST_KEPT`.
   #[expect(clippy::cast_possible_truncation)]
   KEPT_AT.store(((next as u32) << 8) | colors.len() as u32, Ordering::Release);
}

/// Whether `hsla`, a frame's solid color, is one [`keep`] holds, give or
/// take the rounding between GPUI's `Hsla` and the table's bytes.
pub fn keeps(hsla: [f32; 4]) -> bool {
   let (read, len) = kept_at(KEPT_AT.load(Ordering::Acquire));
   if len == 0 {
      return false;
   }
   let [h, s, l, a] = hsla;
   let color = Color::from_hsla(Hsla { h, s, l, a });
   KEPT[read][..len.min(MOST_KEPT)].iter().any(|slot| {
      let kept = Color::from_rgba_u32(slot.load(Ordering::Relaxed));
      [kept.r.abs_diff(color.r), kept.g.abs_diff(color.g), kept.b.abs_diff(color.b)]
         .iter()
         .all(|&diff| diff <= 2)
   })
}

/// Shows `file` behind the window, or nothing: whether that changed.
fn show(file: Option<String>) -> bool {
   let next = file.and_then(|file| {
      // An address on the web goes to Discord's image loader as it is.
      if file.starts_with("https://") {
         return Some(Showing {
            url: file.clone(),
            file,
         });
      }
      let path = in_themes(&file)?;
      let time = std::fs::metadata(&path)
         .and_then(|meta| meta.modified())
         .ok()
         .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
         .map_or(0, |time| time.as_secs());
      let port = port()?;
      let url = format!("http://127.0.0.1:{port}/w/{time}/{}", encode(&file));
      Some(Showing { file, url })
   });
   let mut showing = SHOWING.lock().unwrap_or_else(PoisonError::into_inner);
   if *showing == next {
      return false;
   }
   if let Some(next) = &next {
      SHOWN.fetch_add(1, Ordering::Relaxed);
      log::info!("wallpaper: {}", next.file);
   }
   PICTURE.store(next.is_some(), Ordering::Relaxed);
   *showing = next;
   true
}

/// Whether a picture shows: [`wanted`] without its lock.
static PICTURE: AtomicBool = AtomicBool::new(false);
/// Whether the theme showing has a background shader a native library draws.
static SHADER: AtomicBool = AtomicBool::new(false);

/// Says whether the theme showing has a background shader that a native
/// library draws under the window. At every theme flush, before the element
/// rules' flush reads [`under_window`].
pub fn shader_drawn(drawn: bool) {
   SHADER.store(drawn, Ordering::Relaxed);
}

/// Whether the theme showing draws its own background under the window: a
/// picture, or a background shader that draws. Discord's Nitro gradient,
/// which Discord's own theme keeps (Appearance shows it as picked) and paints
/// opaque over its surfaces, would hide it, so the quad paint hook leaves it
/// out meanwhile (`elements::paint`). Lock-free: read for every quad painted.
pub fn under_window() -> bool {
   PICTURE.load(Ordering::Relaxed) || SHADER.load(Ordering::Relaxed)
}

/// Bumped each time a picture starts showing, a theme turned off and on
/// again included.
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// Which picture shown this is, as [`SHOWN`] counts them: 0 before the first.
pub fn shown() -> u64 {
   SHOWN.load(Ordering::Relaxed)
}

/// The address of the picture showing, or `None` without one.
pub fn url() -> Option<String> {
   SHOWING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .map(|showing| showing.url.clone())
}

/// Whether a picture shows, so the layout hook is wanted.
pub fn wanted() -> bool {
   SHOWING.lock().unwrap_or_else(PoisonError::into_inner).is_some()
}

/// `file` in the themes folder, when it is a file there.
fn in_themes(file: &str) -> Option<PathBuf> {
   let mut path = crate::looks::themes_dir();
   for part in file.split('/') {
      if part.is_empty() || part == "." || part == ".." || part.contains(['\\', ':']) {
         return None;
      }
      path.push(part);
   }
   path.is_file().then_some(path)
}

/// `file` with every byte outside `[A-Za-z0-9._-/]` as `%XX`.
fn encode(file: &str) -> String {
   use std::fmt::Write as _;
   file.bytes().fold(String::new(), |mut out, byte| {
      if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'/') {
         out.push(char::from(byte));
      } else {
         let _ = write!(out, "%{byte:02X}");
      }
      out
   })
}

/// `encode`'s inverse, `None` for a broken escape or bytes that aren't UTF-8.
fn decode(path: &str) -> Option<String> {
   let bytes = path.as_bytes();
   let mut out = Vec::with_capacity(bytes.len());
   let mut at = 0;
   while at < bytes.len() {
      if bytes[at] == b'%' {
         let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
         out.push(u8::from_str_radix(hex, 16).ok()?);
         at += 3;
      } else {
         out.push(bytes[at]);
         at += 1;
      }
   }
   String::from_utf8(out).ok()
}

fn port() -> Option<u16> {
   static PORT: OnceLock<Option<u16>> = OnceLock::new();
   *PORT.get_or_init(|| {
      let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
         .inspect_err(|err| log::error!("wallpaper: no local listener: {err}"))
         .ok()?;
      let port = listener.local_addr().ok()?.port();
      thread::Builder::new()
         .name("fourcord-wallpaper".to_owned())
         .spawn(move || {
            for stream in listener.incoming().flatten() {
               thread::spawn(move || answer(stream));
            }
         })
         .inspect_err(|err| log::error!("wallpaper: no local listener: {err}"))
         .ok()?;
      Some(port)
   })
}

/// The file a request line `GET /w/<time>/<file> HTTP/1.1` asks for.
fn requested(head: &[u8]) -> Option<String> {
   let line = head.split(|&b| b == b'\r' || b == b'\n').next()?;
   let line = std::str::from_utf8(line).ok()?;
   let path = line.strip_prefix("GET ")?.split(' ').next()?;
   let (time, file) = path.strip_prefix("/w/")?.split_once('/')?;
   time.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
   decode(file)
}

/// The content type a picture's name says.
fn content_type(file: &str) -> &'static str {
   let lower = file.to_ascii_lowercase();
   match lower.rsplit('.').next() {
      Some("jpg" | "jpeg") => "image/jpeg",
      Some("webp") => "image/webp",
      Some("gif") => "image/gif",
      Some("bmp") => "image/bmp",
      _ => "image/png",
   }
}

fn answer(mut stream: TcpStream) {
   // Whether Discord's image loader asks for the picture at all, a few times
   // a run.
   static ANSWERED: AtomicU32 = AtomicU32::new(0);
   let _ = stream.set_read_timeout(Some(READ_WAIT));
   let mut head = Vec::new();
   let mut chunk = [0_u8; 1024];
   while head.len() < MOST_HEAD && !head.windows(4).any(|w| w == b"\r\n\r\n") {
      match stream.read(&mut chunk) {
         Ok(0) | Err(_) => break,
         Ok(read) => head.extend_from_slice(&chunk[..read]),
      }
   }
   // Only the picture showing is served, nothing else from the folder.
   let picture = requested(&head)
      .filter(|file| {
         SHOWING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|showing| showing.file == *file)
      })
      .and_then(|file| {
         let path = in_themes(&file)?;
         let small = std::fs::metadata(&path).ok()?.len() <= MOST_BYTES;
         small.then(|| std::fs::read(&path).ok()).flatten().map(|bytes| (file, bytes))
      });
   if ANSWERED.fetch_add(1, Ordering::Relaxed) < 6 {
      match &picture {
         Some((file, bytes)) => log::info!("wallpaper: served {file}, {} bytes", bytes.len()),
         None => log::info!(
            "wallpaper: refused {:?}, not the picture showing or unreadable",
            String::from_utf8_lossy(head.split(|&b| b == b'\r').next().unwrap_or_default())
         ),
      }
   }
   let _ = match picture {
      Some((file, bytes)) => {
         let header = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: {}\r\ncontent-length: {}\r\ncache-control: \
             max-age=31536000\r\nconnection: close\r\n\r\n",
            content_type(&file),
            bytes.len()
         );
         stream
            .write_all(header.as_bytes())
            .and_then(|()| stream.write_all(&bytes))
      },
      None => {
         stream.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
      },
   };
}

#[cfg(test)]
mod tests {
   use super::*;

   /// A frame's GPUI color matches a kept surface whatever rounding the
   /// trip through `Hsla` adds; others, and none after a clear, don't.
   #[test]
   fn kept_surfaces_match_their_frames_colors() {
      // Theme flushes in other tests `keep` too.
      let _lock = crate::mana_theme::tests::TEST_LOCK
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      let kept = Color::rgb(0x1E, 0x1F, 0x22);
      let hsla = |color: Color| {
         let hsla = color.to_hsla();
         [hsla.h, hsla.s, hsla.l, hsla.a]
      };
      keep(&[kept]);
      assert!(keeps(hsla(kept)));
      assert!(keeps(hsla(Color::rgb(0x1F, 0x20, 0x22))));
      assert!(!keeps(hsla(Color::rgb(0x40, 0x1F, 0x22))));
      // The same set again writes nothing and swaps nothing.
      let at = KEPT_AT.load(Ordering::Acquire);
      keep(&[kept]);
      assert_eq!(KEPT_AT.load(Ordering::Acquire), at);
      // Another set goes into the other table.
      let other = Color::rgb(0x40, 0x1F, 0x22);
      keep(&[other]);
      assert_ne!(kept_at(KEPT_AT.load(Ordering::Acquire)).0, kept_at(at).0);
      assert!(keeps(hsla(other)) && !keeps(hsla(kept)));
      keep(&[]);
      assert!(!keeps(hsla(kept)));
   }

   #[test]
   fn the_look_packs_the_dim() {
      let wallpaper = Wallpaper {
         image:    "a.png".to_owned(),
         dim:      0.35,
         fit:      Fit::Cover,
         position: Position::Center,
         blur:     0.0,
      };
      let look = Look::unpack(Look::of(&wallpaper).pack());
      assert!((look.dim() - 0.35).abs() < 1e-6);
      assert_eq!(Look::unpack(Look::NONE.pack()).dim(), 0.0);
   }

   #[test]
   fn the_look_packs_the_fit() {
      use crate::gpui::ObjectFit;
      for (fit, object_fit) in [
         (Fit::Cover, ObjectFit::Cover),
         (Fit::Contain, ObjectFit::Contain),
         (Fit::Center, ObjectFit::ScaleDown),
         (Fit::Stretch, ObjectFit::Fill),
      ] {
         let wallpaper = Wallpaper {
            image: "a.png".to_owned(),
            dim: 1.0,
            fit,
            position: Position::Center,
            blur: 0.0,
         };
         let look = Look::unpack(Look::of(&wallpaper).pack());
         assert_eq!((look.fit(), look.object_fit()), (fit, object_fit));
         assert!((look.dim() - 1.0).abs() < 1e-6);
      }
   }

   #[test]
   fn names_go_through_the_address_unchanged() {
      for file in ["gece.png", "klasör/arka plan (1).JPG", "a-b_c.webp"] {
         let encoded = encode(file);
         assert!(!encoded.contains(' '));
         let head = format!("GET /w/123/{encoded} HTTP/1.1\r\n\r\n");
         assert_eq!(requested(head.as_bytes()).as_deref(), Some(file));
      }
      assert_eq!(requested(b"GET /w/x/a.png HTTP/1.1\r\n\r\n"), None, "a time that isn't one");
      assert_eq!(requested(b"GET /b/a.png HTTP/1.1\r\n\r\n"), None);
      assert_eq!(decode("%G0"), None);
      assert_eq!(content_type("A.JPEG"), "image/jpeg");
      assert_eq!(content_type("a.png"), "image/png");
   }

   #[test]
   fn only_files_inside_the_themes_folder_are_found() {
      assert!(in_themes("../plugins.json").is_none());
      assert!(in_themes("a/../../x.png").is_none());
      assert!(in_themes("C:/Windows/x.png").is_none());
   }
}
