//! A theme's background picture (`--background-image: url("file.png")` or
//! `url("https://…")` in its `:root`), drawn behind the whole window.
//!
//! An `https://` address goes to Discord's image loader as it is. GPUI draws
//! a picture from an address, so a file, in the themes folder,
//! is served on a loopback listener like [`crate::badge_art`]'s badges. The
//! address carries the file's time, so a changed picture is fetched anew.
//! The layout hook puts it first, under everything else, in each window's
//! outermost container ([`crate::elements`]); the theme's surface colors,
//! translucent where it wants the picture to show, do the rest.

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
      OnceLock,
      PoisonError,
      atomic::{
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

/// Shows `file` (a path in the themes folder) behind the window, or nothing.
/// Whether that changed what shows, so the window lays out again. On the UI
/// thread at the theme flush.
pub fn set(file: Option<String>) -> bool {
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
   *showing = next;
   true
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
