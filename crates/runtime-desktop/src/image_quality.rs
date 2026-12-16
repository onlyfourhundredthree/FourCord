//! `phoenix.ui.fixImageQuality`: while held, the attachment images Desktop
//! Phoenix fetches through `libdiscord_media::fetch` ([`crate::badges`] hooks
//! it) load at a higher resolution than the size the chat asked for.
//!
//! The media proxy (`media.discordapp.net`) resizes to the `width` and
//! `height` in the URL, which Discord sets to the size the image is drawn at.
//! [`Mode::Full`] asks for a size up to [`PIXEL_LIMIT`] pixels instead, which
//! the proxy never upscales past the original, and [`Mode::Original`] fetches
//! the file itself from the CDN.

use std::sync::atomic::{
   AtomicU8,
   Ordering,
};

/// Where attachments are resized, and where they are served as uploaded.
const PROXY: &str = "https://media.discordapp.net/attachments/";
const CDN: &str = "https://cdn.discordapp.com/attachments/";

/// The most pixels a [`Mode::Full`] request asks for, 2000 by 1200.
const PIXEL_LIMIT: u64 = 2000 * 1200;

/// Past this many pixels a requested size is not a size Discord drew, so the
/// URL is left alone.
const SANE_PIXELS: u64 = 1 << 28;

const IMAGES: [&str; 12] = [
   "png", "jpg", "jpeg", "jfif", "webp", "gif", "bmp", "tif", "tiff", "heic", "heif", "avif",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
   Off,
   /// A larger resize of the proxy's, capped at [`PIXEL_LIMIT`] pixels.
   Full,
   /// The uploaded file from the CDN.
   Original,
}

static MODE: AtomicU8 = AtomicU8::new(0);

pub fn set(mode: Mode) {
   MODE.store(mode as u8, Ordering::Release);
}

fn current() -> Mode {
   match MODE.load(Ordering::Acquire) {
      1 => Mode::Full,
      2 => Mode::Original,
      _ => Mode::Off,
   }
}

/// Whether the fetch hook that carries the rewrite is in place.
pub fn ready() -> bool {
   crate::badges::hooked()
}

/// The URL to fetch in place of `url` under the mode plugins hold, or `None`
/// to fetch `url` as it is.
pub fn rewrite(url: &str) -> Option<String> {
   rewrite_for(url, current())
}

fn rewrite_for(url: &str, mode: Mode) -> Option<String> {
   if mode == Mode::Off || url.contains('#') {
      return None;
   }
   let (on_proxy, rest) = url
      .strip_prefix(PROXY)
      .map(|rest| (true, rest))
      .or_else(|| url.strip_prefix(CDN).map(|rest| (false, rest)))?;
   let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
   let (_, extension) = path.rsplit_once('.')?;
   if !IMAGES.iter().any(|image| extension.eq_ignore_ascii_case(image)) {
      return None;
   }
   let params = query.split('&').filter(|param| !param.is_empty());

   match mode {
      Mode::Off => None,
      Mode::Full => {
         if !on_proxy {
            return None;
         }
         let params = params.collect::<Vec<_>>();
         let width = number(&params, "width")?;
         let height = number(&params, "height")?;
         let pixels = u64::from(width) * u64::from(height);
         if pixels == 0 || pixels > SANE_PIXELS || pixels >= PIXEL_LIMIT {
            return None;
         }
         #[allow(clippy::cast_precision_loss)]
         let scale = (PIXEL_LIMIT as f64 / pixels as f64).sqrt();
         let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
         let (width, height) = (scaled(width), scaled(height));
         let query = params
            .iter()
            .map(|param| match param.split_once('=') {
               Some(("width", _)) => format!("width={width}"),
               Some(("height", _)) => format!("height={height}"),
               _ => (*param).to_owned(),
            })
            .collect::<Vec<_>>()
            .join("&");
         let out = format!("{PROXY}{path}?{query}");
         (out != url).then_some(out)
      },
      Mode::Original => {
         let query = params
            .filter(|param| {
               let name = param.split_once('=').map_or(*param, |(name, _)| name);
               !matches!(name, "width" | "height" | "format" | "quality")
            })
            .collect::<Vec<_>>()
            .join("&");
         let out = if query.is_empty() {
            format!("{CDN}{path}")
         } else {
            format!("{CDN}{path}?{query}")
         };
         (out != url).then_some(out)
      },
   }
}

/// The unsigned integer parameter `name`, if exactly that.
fn number(params: &[&str], name: &str) -> Option<u32> {
   params.iter().find_map(|param| {
      let (key, value) = param.split_once('=')?;
      (key == name).then(|| value.parse().ok()).flatten()
   })
}

#[cfg(test)]
mod tests {
   use super::*;

   const A: &str = "https://media.discordapp.net/attachments/1/2/a.png";

   #[test]
   fn off_changes_nothing() {
      assert_eq!(rewrite_for(&format!("{A}?width=100&height=50"), Mode::Off), None);
   }

   #[test]
   fn full_scales_the_requested_size_up_to_the_pixel_limit() {
      // 400x300 is 120000 pixels, a 20 times larger area, so 4.47 times a side.
      let out = rewrite_for(
         &format!("{A}?ex=1&is=2&hm=3&format=webp&width=400&height=300"),
         Mode::Full,
      )
      .unwrap();
      assert!(out.starts_with(&format!("{A}?ex=1&is=2&hm=3&format=webp&width=")));
      let width = number(&out.split('?').nth(1).unwrap().split('&').collect::<Vec<_>>(), "width").unwrap();
      let height = number(&out.split('?').nth(1).unwrap().split('&').collect::<Vec<_>>(), "height").unwrap();
      assert!(u64::from(width) * u64::from(height) <= 2_000_000 * 12 / 10 + 10_000);
      assert!(u64::from(width) * u64::from(height) >= 2_000_000 * 12 / 10 - 10_000);
      assert!((f64::from(width) / f64::from(height) - 4.0 / 3.0).abs() < 0.01);
   }

   #[test]
   fn full_never_shrinks_a_request() {
      assert_eq!(rewrite_for(&format!("{A}?width=4000&height=2400"), Mode::Full), None);
   }

   #[test]
   fn full_leaves_what_it_cannot_size() {
      assert_eq!(rewrite_for(A, Mode::Full), None);
      assert_eq!(rewrite_for(&format!("{A}?width=100"), Mode::Full), None);
      assert_eq!(rewrite_for(&format!("{A}?width=x&height=5"), Mode::Full), None);
      assert_eq!(rewrite_for(&format!("{A}?width=0&height=5"), Mode::Full), None);
      assert_eq!(
         rewrite_for("https://cdn.discordapp.com/attachments/1/2/a.png?width=1&height=1", Mode::Full),
         None
      );
      assert_eq!(rewrite_for(&format!("{A}?width=2000&height=1200"), Mode::Full), None);
   }

   #[test]
   fn only_attachment_images_are_touched() {
      for url in [
         "https://media.discordapp.net/attachments/1/2/a.mp4?width=1&height=1",
         "https://media.discordapp.net/attachments/1/2/noext?width=1&height=1",
         "https://media.discordapp.net/avatars/1/a.png?width=1&height=1",
         "https://media.discordapp.net/attachments/1/2/a.png?width=1&height=1#x",
         "https://example.com/attachments/1/2/a.png?width=1&height=1",
      ] {
         assert_eq!(rewrite_for(url, Mode::Full), None, "{url}");
         assert_eq!(rewrite_for(url, Mode::Original), None, "{url}");
      }
   }

   #[test]
   fn original_serves_the_file_from_the_cdn() {
      assert_eq!(
         rewrite_for(&format!("{A}?ex=1&is=2&hm=3&format=webp&width=4&height=3&quality=lossless"), Mode::Original)
            .as_deref(),
         Some("https://cdn.discordapp.com/attachments/1/2/a.png?ex=1&is=2&hm=3")
      );
      assert_eq!(
         rewrite_for(&format!("{A}?width=4&height=3"), Mode::Original).as_deref(),
         Some("https://cdn.discordapp.com/attachments/1/2/a.png")
      );
      assert_eq!(
         rewrite_for("https://media.discordapp.net/attachments/1/2/A.JPG", Mode::Original).as_deref(),
         Some("https://cdn.discordapp.com/attachments/1/2/A.JPG")
      );
      // Already the original.
      assert_eq!(
         rewrite_for("https://cdn.discordapp.com/attachments/1/2/a.png?ex=1", Mode::Original),
         None
      );
   }

   #[test]
   fn the_mode_is_read_back() {
      set(Mode::Original);
      assert_eq!(current(), Mode::Original);
      set(Mode::Full);
      assert_eq!(current(), Mode::Full);
      set(Mode::Off);
      assert_eq!(current(), Mode::Off);
      assert_eq!(rewrite(A), None);
   }
}
