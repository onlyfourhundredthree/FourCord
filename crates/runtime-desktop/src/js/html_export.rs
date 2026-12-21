//! `phoenix.ui.openHtml`: writes a page into the plugin's own exports folder
//! and opens it in the default browser.

use std::{
   borrow::Cow,
   fs,
   io,
   path::{
      Path,
      PathBuf,
   },
   sync::atomic::{
      AtomicU64,
      Ordering,
   },
};

use rquickjs::{
   Ctx,
   Exception,
};

/// The largest page a plugin may write, in bytes.
const MAX_HTML: usize = 16 * 1024 * 1024;
/// The longest file name a plugin may pick, without `.html`.
const MAX_NAME: usize = 64;
/// Put on pages of plugins without `http`: no network but Discord's image CDN.
const CSP: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
                   style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src \
                   https://cdn.discordapp.com https://media.discordapp.net \
                   https://*.discordapp.net data:; form-action 'none'; base-uri 'none'\">";
/// Keeps two writes in flight from sharing a temporary file.
static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

/// Writes `html` as `<name>.html` into `<home>\exports\<plugin>\`, opens it
/// and returns its path.
pub fn open(ctx: &Ctx<'_>, plugin: &str, name: &str, html: &str) -> rquickjs::Result<String> {
   if !valid_name(name) {
      return Err(Exception::throw_type(
         ctx,
         &format!(
            "openHtml: name {name:?} needs 1 to {MAX_NAME} characters of A-Z, a-z, 0-9, _ and - \
             and can't be a Windows device name"
         ),
      ));
   }
   if html.len() > MAX_HTML {
      return Err(Exception::throw_range(
         ctx,
         &format!("openHtml: html is {} bytes, over the {MAX_HTML} byte limit", html.len()),
      ));
   }
   let Some(home) = phoenix_runtime::state().map(|state| state.home.clone()) else {
      return Err(Exception::throw_message(ctx, "openHtml: FourCord is not ready yet"));
   };
   // Fails closed: a plugin whose permissions can't be found is confined too.
   let reaches_network = phoenix_runtime::js::granted(ctx, plugin)
      .is_some_and(|permissions| permissions.points_anywhere());
   let html = if reaches_network { Cow::Borrowed(html) } else { confined(html) };
   let path = write(&home, plugin, name, &html)
      .map_err(|err| Exception::throw_message(ctx, &format!("openHtml: {err}")))?;
   phoenix_ui_desktop::open_path(&path)
      .map_err(|err| Exception::throw_message(ctx, &format!("openHtml: {err}")))?;
   Ok(path.to_string_lossy().into_owned())
}

/// `html` with [`CSP`] as its first tag, after a leading doctype so the page
/// keeps standards mode. A later policy in the page can only narrow it, as
/// browsers enforce every policy a page declares.
fn confined(html: &str) -> Cow<'_, str> {
   let start = html.len()
      - html
         .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
         .len();
   let doctype_end = html
      .get(start..start + "<!doctype".len())
      .filter(|head| head.eq_ignore_ascii_case("<!doctype"))
      .and_then(|_| html[start..].find('>'))
      .map_or(0, |end| start + end + 1);
   let (before, after) = html.split_at(doctype_end);
   Cow::Owned(format!("{before}{CSP}{after}"))
}

/// Replaces `<home>\exports\<plugin>\<name>.html` with `html` through a
/// temporary file beside it, so a reader never sees half a page.
fn write(home: &Path, plugin: &str, name: &str, html: &str) -> io::Result<PathBuf> {
   if !valid_dir(plugin) {
      return Err(io::Error::new(
         io::ErrorKind::InvalidInput,
         format!("plugin id {plugin:?} can't name a folder"),
      ));
   }
   let dir = home.join("exports").join(plugin);
   fs::create_dir_all(&dir)?;
   let path = dir.join(format!("{name}.html"));
   let id = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
   let tmp = dir.join(format!(".{name}.html.{}-{id}.tmp", std::process::id()));
   let written = fs::write(&tmp, html).and_then(|()| fs::rename(&tmp, &path));
   if written.is_err() {
      let _ = fs::remove_file(&tmp);
   }
   written.map(|()| path)
}

/// 1 to [`MAX_NAME`] of `[A-Za-z0-9_-]`, not a name Windows keeps for a device.
fn valid_name(name: &str) -> bool {
   (1..=MAX_NAME).contains(&name.len())
      && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
      && !device_name(name)
}

/// Whether `id` is a single, ordinary folder name on Windows. Plugin ids
/// already are; this keeps a surprising one from leaving `exports`.
fn valid_dir(id: &str) -> bool {
   !id.is_empty()
      && id.len() <= 128
      && id != "."
      && id != ".."
      && !id.ends_with(['.', ' '])
      && !id.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
      && !device_name(id.split('.').next().unwrap_or(id).trim_end())
}

/// `CON`, `PRN`, `AUX`, `NUL`, `COM0`-`COM9` and `LPT0`-`LPT9`, any case:
/// Windows opens the device instead of a file, extension or not.
fn device_name(stem: &str) -> bool {
   let upper = stem.to_ascii_uppercase();
   matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
      || (upper.len() == 4
         && (upper.starts_with("COM") || upper.starts_with("LPT"))
         && upper.as_bytes()[3].is_ascii_digit())
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn names() {
      assert!(valid_name("report"));
      assert!(valid_name("Stats_2026-12"));
      assert!(valid_name(&"a".repeat(MAX_NAME)));
      assert!(!valid_name(""));
      assert!(!valid_name(&"a".repeat(MAX_NAME + 1)));
      assert!(!valid_name("../x"));
      assert!(!valid_name("a.b"));
      assert!(!valid_name("a b"));
      assert!(!valid_name("a\\b"));
      assert!(!valid_name("ç"));
      assert!(!valid_name("con"));
      assert!(!valid_name("Lpt1"));
      assert!(valid_name("console"));
      assert!(valid_name("com10"));
   }

   #[test]
   fn plugin_dirs() {
      assert!(valid_dir("message-logger"));
      assert!(valid_dir("My Plugin.js"));
      assert!(!valid_dir(""));
      assert!(!valid_dir("."));
      assert!(!valid_dir(".."));
      assert!(!valid_dir("a/b"));
      assert!(!valid_dir("a\\b"));
      assert!(!valid_dir("C:x"));
      assert!(!valid_dir("x."));
      assert!(!valid_dir("nul.js"));
   }

   #[test]
   fn csp_goes_first_or_after_the_doctype() {
      assert_eq!(confined("<p>hi</p>"), format!("{CSP}<p>hi</p>"));
      assert_eq!(confined(""), CSP);
      assert_eq!(
         confined("\n <!DocType html>\n<html>"),
         format!("\n <!DocType html>{CSP}\n<html>")
      );
      assert_eq!(confined("\u{FEFF}<!doctype html><p>"), format!("\u{FEFF}<!doctype html>{CSP}<p>"));
      // Not a doctype, or one never closed: the policy still comes first.
      assert_eq!(confined("<!-- x --><!doctype html>"), format!("{CSP}<!-- x --><!doctype html>"));
      assert_eq!(confined("<!doctype"), format!("{CSP}<!doctype"));
      assert!(CSP.contains("content=\"default-src 'none'; style-src 'unsafe-inline'; script-src"));
      assert!(CSP.contains("img-src https://cdn.discordapp.com https://media.discordapp.net"));
      assert!(CSP.ends_with("form-action 'none'; base-uri 'none'\">"));
   }

   #[test]
   fn writes_and_replaces() {
      let home = std::env::temp_dir().join(format!("fourcord-html-export-{}", std::process::id()));
      let path = write(&home, "demo", "page", "<p>one</p>").unwrap();
      assert_eq!(path, home.join("exports").join("demo").join("page.html"));
      write(&home, "demo", "page", "<p>two</p>").unwrap();
      assert_eq!(fs::read_to_string(&path).unwrap(), "<p>two</p>");
      assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
      assert!(write(&home, "..", "page", "").is_err());
      let _ = fs::remove_dir_all(&home);
   }
}
