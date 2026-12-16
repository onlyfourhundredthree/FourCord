//! `phoenix.ui.fixImageQuality`, Vencord's `FixImagesQuality` for Desktop
//! Phoenix.
//!
//! Vencord rewrites the source of Discord's image component. In chat it loads
//! the attachment at its own size, no larger than [`PIXEL_LIMIT`] pixels, or
//! the original file when "Original Images in Chat" is on; in the image modal
//! it always loads the original. It sets `animated` to whether the image is
//! not frozen, and `format=webp` on a frozen GIF.
//!
//! Desktop Phoenix has no such component, so the same rules land in two
//! places:
//!
//! - [`chat_size`], called by the hook on the function building a chat image's
//!   media proxy URL ([`crate::image_url`]), which knows the attachment's own
//!   size and so draws it at that size, capped, instead of at the size of the
//!   box it fills. The proxy is never asked for more than the attachment has.
//! - [`rewrite`], called by the hook on `libdiscord_media::fetch`
//!   ([`crate::badges`]), which sees the finished URL. The URL builder's
//!   output always names a `format` or `animated`, so an attachment URL that
//!   names neither is not a chat image: it is what the viewer loads, and it
//!   gets the modal's treatment. Everything else is the chat's.

use std::sync::atomic::{
   AtomicBool,
   AtomicU8,
   Ordering,
};

/// Where attachments are resized, and where they are served as uploaded.
const PROXY: &str = "https://media.discordapp.net/attachments/";
const CDN: &str = "https://cdn.discordapp.com/attachments/";

/// The most pixels Vencord loads a chat image at, 2000 by 1200.
const PIXEL_LIMIT: u64 = 2000 * 1200;

const IMAGES: [&str; 13] = [
   "png", "jpg", "jpeg", "jfif", "webp", "gif", "bmp", "tif", "tiff", "heic", "heif", "avif", "apng",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
   Off,
   /// Chat images at their own size up to [`PIXEL_LIMIT`] pixels, and the
   /// viewer's at the original.
   Full,
   /// The uploaded file from the CDN, in chat and viewer alike.
   Original,
}

static MODE: AtomicU8 = AtomicU8::new(0);
static BUILDER: AtomicBool = AtomicBool::new(false);

pub fn set(mode: Mode) {
   MODE.store(mode as u8, Ordering::Release);
   if mode == Mode::Full && !BUILDER.load(Ordering::Acquire) {
      log::warn!(
         "image quality: this build's media URL builder is not hooked, chat images keep the size \
          Discord draws them at"
      );
   }
}

fn current() -> Mode {
   match MODE.load(Ordering::Acquire) {
      1 => Mode::Full,
      2 => Mode::Original,
      _ => Mode::Off,
   }
}

/// Records that the media URL builder is hooked, so [`chat_size`] is asked.
#[cfg_attr(not(all(windows, x86_desktop)), allow(dead_code))]
pub fn builder_hooked() {
   BUILDER.store(true, Ordering::Release);
}

/// Whether the fetch hook that carries the rewrite is in place.
pub fn ready() -> bool {
   crate::badges::hooked()
}

/// An attachment image's URL, in parts.
struct Attachment<'a> {
   /// Whether it is on the CDN rather than the media proxy.
   cdn:       bool,
   path:      &'a str,
   query:     &'a str,
   extension: &'a str,
}

/// `url` as an attachment image on the media proxy or the CDN, which are the
/// only ones Vencord's `/attachments/` test passes on Discord's hosts.
fn attachment(url: &str) -> Option<Attachment<'_>> {
   if url.contains('#') {
      return None;
   }
   let (cdn, rest) = url
      .strip_prefix(PROXY)
      .map(|rest| (false, rest))
      .or_else(|| url.strip_prefix(CDN).map(|rest| (true, rest)))?;
   let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
   let (_, extension) = path.rsplit_once('.')?;
   IMAGES
      .iter()
      .any(|image| extension.eq_ignore_ascii_case(image))
      .then_some(Attachment {
         cdn,
         path,
         query,
         extension,
      })
}

/// The size Vencord loads a chat image of `width` by `height` pixels at: its
/// own, or scaled down to [`PIXEL_LIMIT`] pixels.
pub fn size_for(width: u32, height: u32) -> Option<(u32, u32)> {
   if width == 0 || height == 0 {
      return None;
   }
   let pixels = u64::from(width) * u64::from(height);
   if pixels <= PIXEL_LIMIT {
      return Some((width, height));
   }
   #[allow(clippy::cast_precision_loss)]
   let scale = (pixels as f64 / PIXEL_LIMIT as f64).sqrt();
   let scaled = |side: u32| ((f64::from(side) / scale).round() as u32).max(1);
   Some((scaled(width), scaled(height)))
}

/// The size to draw the chat image at `url`, whose attachment is `own` pixels,
/// or `None` to leave it to Discord. Only while a plugin holds [`Mode::Full`]:
/// [`Mode::Original`] loads the file whole.
#[cfg_attr(not(all(windows, x86_desktop)), allow(dead_code))]
pub fn chat_size(url: &str, own: (u32, u32)) -> Option<(u32, u32)> {
   if current() != Mode::Full {
      return None;
   }
   attachment(url)?;
   size_for(own.0, own.1)
}

/// The URL to fetch in place of `url` under the mode plugins hold, or `None`
/// to fetch `url` as it is.
pub fn rewrite(url: &str) -> Option<String> {
   rewrite_for(url, current())
}

fn name(param: &str) -> &str {
   param.split_once('=').map_or(param, |(name, _)| name)
}

/// `params` with `name` set to `value` where it is, or at the end.
fn set_param(params: &mut Vec<String>, key: &str, value: &str) {
   let param = format!("{key}={value}");
   match params.iter_mut().find(|existing| name(existing) == key) {
      Some(existing) => *existing = param,
      None => params.push(param),
   }
}

fn rewrite_for(url: &str, mode: Mode) -> Option<String> {
   if mode == Mode::Off {
      return None;
   }
   let attachment = attachment(url)?;
   let params = attachment.query.split('&').filter(|param| !param.is_empty());
   let mut params = params.map(str::to_owned).collect::<Vec<_>>();

   // The builder names a `format` or `animated` on every chat image, the
   // viewer's URL has neither.
   let chat = params
      .iter()
      .any(|param| matches!(name(param), "format" | "width" | "height" | "quality" | "animated"));
   // `animated` is `!freeze`: the still a chat image shows until it is
   // hovered asks for no `animated=true`, and the modal never freezes.
   let frozen = chat && !params.iter().any(|param| param == "animated=true");
   // The modal always loads the original; the chat does when asked to.
   let original = mode == Mode::Original || !chat;
   if original {
      params.retain(|param| !matches!(name(param), "format" | "width" | "height" | "quality"));
   }
   set_param(&mut params, "animated", if frozen { "false" } else { "true" });
   if frozen && attachment.extension.eq_ignore_ascii_case("gif") {
      // GIFs have no `animated=false`.
      set_param(&mut params, "format", "webp");
   }

   let host = if original || attachment.cdn { CDN } else { PROXY };
   let out = if params.is_empty() {
      format!("{host}{}", attachment.path)
   } else {
      format!("{host}{}?{}", attachment.path, params.join("&"))
   };
   (out != url).then_some(out)
}

#[cfg(test)]
mod tests {
   use std::sync::{
      Mutex,
      PoisonError,
   };

   use super::*;

   const A: &str = "https://media.discordapp.net/attachments/1/2/a.png";

   /// The tests that set the mode, one at a time.
   static MODES: Mutex<()> = Mutex::new(());

   #[test]
   fn off_changes_nothing() {
      assert_eq!(rewrite_for(&format!("{A}?format=webp&width=100&height=50"), Mode::Off), None);
      assert_eq!(rewrite_for(A, Mode::Off), None);
   }

   #[test]
   fn a_size_within_the_limit_is_its_own() {
      assert_eq!(size_for(800, 600), Some((800, 600)));
      assert_eq!(size_for(2000, 1200), Some((2000, 1200)));
      assert_eq!(size_for(1, 1), Some((1, 1)));
   }

   #[test]
   fn a_size_over_the_limit_is_scaled_down_to_it() {
      // 4000x3000 is 12 million pixels, 5 times the limit.
      let (width, height) = size_for(4000, 3000).unwrap();
      assert_eq!((width, height), (1789, 1342));
      assert!(u64::from(width) * u64::from(height) <= PIXEL_LIMIT + 4000);
      assert_eq!(size_for(8000, 100), Some((8000, 100)));
      assert_eq!(size_for(0, 5), None);
      assert_eq!(size_for(5, 0), None);
   }

   #[test]
   fn the_chat_size_is_asked_for_in_full_mode_only() {
      let _modes = MODES.lock().unwrap_or_else(PoisonError::into_inner);
      set(Mode::Off);
      assert_eq!(chat_size(A, (4000, 3000)), None);
      set(Mode::Original);
      assert_eq!(chat_size(A, (4000, 3000)), None);
      set(Mode::Full);
      assert_eq!(chat_size(A, (4000, 3000)), Some((1789, 1342)));
      assert_eq!(chat_size(A, (640, 480)), Some((640, 480)));
      assert_eq!(chat_size("https://media.discordapp.net/avatars/1/a.png", (640, 480)), None);
      assert_eq!(chat_size("https://media.discordapp.net/attachments/1/2/a.mp4", (640, 480)), None);
      set(Mode::Off);
   }

   #[test]
   fn a_frozen_chat_image_says_animated_false() {
      let url = format!("{A}?ex=1&is=2&hm=3&format=webp&quality=lossless&width=400&height=300");
      assert_eq!(
         rewrite_for(&url, Mode::Full).as_deref(),
         Some(&format!("{url}&animated=false")[..])
      );
   }

   #[test]
   fn an_animated_chat_image_says_animated_true() {
      let url = format!("{A}?ex=1&animated=true&width=400&height=300");
      assert_eq!(rewrite_for(&url, Mode::Full), None);
      let url = format!("{A}?ex=1&animated=false&format=webp");
      assert_eq!(rewrite_for(&url, Mode::Full), None);
   }

   #[test]
   fn a_frozen_gif_gets_the_webp_format() {
      let gif = "https://media.discordapp.net/attachments/1/2/a.gif";
      assert_eq!(
         rewrite_for(&format!("{gif}?ex=1&width=4&height=3"), Mode::Full).as_deref(),
         Some(&format!("{gif}?ex=1&width=4&height=3&animated=false&format=webp")[..])
      );
      assert_eq!(
         rewrite_for(&format!("{gif}?ex=1&format=webp&width=4"), Mode::Full).as_deref(),
         Some(&format!("{gif}?ex=1&format=webp&width=4&animated=false")[..])
      );
   }

   #[test]
   fn the_viewer_always_loads_the_original() {
      for mode in [Mode::Full, Mode::Original] {
         assert_eq!(
            rewrite_for(&format!("{A}?ex=1&is=2&hm=3"), mode).as_deref(),
            Some("https://cdn.discordapp.com/attachments/1/2/a.png?ex=1&is=2&hm=3&animated=true")
         );
         assert_eq!(rewrite_for(A, mode).as_deref(), Some("https://cdn.discordapp.com/attachments/1/2/a.png?animated=true"));
         // Already the original, just never frozen.
         assert_eq!(
            rewrite_for("https://cdn.discordapp.com/attachments/1/2/a.png?ex=1", mode).as_deref(),
            Some("https://cdn.discordapp.com/attachments/1/2/a.png?ex=1&animated=true")
         );
         assert_eq!(
            rewrite_for("https://cdn.discordapp.com/attachments/1/2/a.png?ex=1&animated=true", mode),
            None
         );
      }
   }

   #[test]
   fn original_serves_a_chat_image_from_the_cdn() {
      assert_eq!(
         rewrite_for(
            &format!("{A}?ex=1&is=2&hm=3&format=webp&quality=lossless&width=4&height=3"),
            Mode::Original
         )
         .as_deref(),
         Some("https://cdn.discordapp.com/attachments/1/2/a.png?ex=1&is=2&hm=3&animated=false")
      );
      assert_eq!(
         rewrite_for(&format!("{A}?format=webp&width=4&height=3&animated=true"), Mode::Original)
            .as_deref(),
         Some("https://cdn.discordapp.com/attachments/1/2/a.png?animated=true")
      );
      // A frozen GIF keeps the webp format Vencord sets on it.
      assert_eq!(
         rewrite_for(
            "https://media.discordapp.net/attachments/1/2/A.GIF?ex=1&format=webp&width=4&height=3",
            Mode::Original
         )
         .as_deref(),
         Some("https://cdn.discordapp.com/attachments/1/2/A.GIF?ex=1&animated=false&format=webp")
      );
   }

   #[test]
   fn only_attachment_images_are_touched() {
      for url in [
         "https://media.discordapp.net/attachments/1/2/a.mp4?width=1&height=1",
         "https://media.discordapp.net/attachments/1/2/noext?width=1&height=1",
         "https://media.discordapp.net/avatars/1/a.png?width=1&height=1",
         "https://media.discordapp.net/attachments/1/2/a.png?width=1&height=1#x",
         "https://example.com/attachments/1/2/a.png?width=1&height=1",
         "data:image/png;base64,AAAA",
      ] {
         assert_eq!(rewrite_for(url, Mode::Full), None, "{url}");
         assert_eq!(rewrite_for(url, Mode::Original), None, "{url}");
      }
   }

   #[test]
   fn the_mode_is_read_back() {
      let _modes = MODES.lock().unwrap_or_else(PoisonError::into_inner);
      set(Mode::Original);
      assert_eq!(current(), Mode::Original);
      set(Mode::Full);
      assert_eq!(current(), Mode::Full);
      set(Mode::Off);
      assert_eq!(current(), Mode::Off);
      assert_eq!(rewrite(A), None);
   }
}
