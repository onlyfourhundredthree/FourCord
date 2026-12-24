//! A theme's non-color controls over surfaces and its background picture.
//!
//! `--surface-opacity[-1..4]`, `--border-opacity`, and the `--background-*`
//! settings of the picture its `--background-image` puts behind the window.
//! Each takes a plain number (or a keyword), a `var()` such as a `@param`'s
//! resolved first; one that doesn't read is ignored, one out of range kept to
//! it.

use std::collections::BTreeMap;

use crate::color::Color;

/// The Mana tokens of each surface family, in `--bg-1..4`'s order (floor,
/// side, main, raised), as [`crate::aliases`] fills them. A
/// `--surface-opacity-N` fades these.
pub const SURFACE_FAMILIES: [&[&str]; 4] = [
   &[
      "background-base-lowest",
      "bg-base-tertiary",
      "background-tertiary",
      "card-secondary-bg",
   ],
   &[
      "background-base-lower",
      "bg-base-secondary",
      "background-secondary",
      "background-secondary-alt",
      "card-background-default",
      "card-primary-bg",
      "modal-footer-background",
   ],
   &[
      "background-base-low",
      "bg-base-primary",
      "background-primary",
      "chat-background-default",
      "home-background",
      "modal-background",
   ],
   &[
      "background-surface-high",
      "background-surface-higher",
      "background-surface-highest",
      "background-floating",
      "bg-surface-overlay",
      "bg-surface-raised",
   ],
];

/// The Mana tokens `--border-opacity` fades, as [`crate::aliases`] fills
/// them from `--ui-border-color`.
pub const BORDER_FAMILY: &[&str] = &[
   "border-subtle",
   "border-normal",
   "border-faint",
   "border-strong",
   "app-border-frame",
   "background-modifier-accent",
   "input-border-default",
];

/// The variables this module reads, which are never Mana colors.
pub(crate) const CONTROL_VARS: [&str; 11] = [
   "--surface-opacity",
   "--surface-opacity-1",
   "--surface-opacity-2",
   "--surface-opacity-3",
   "--surface-opacity-4",
   "--border-opacity",
   "--background-dim",
   "--background-fit",
   "--background-position",
   "--background-blur",
   "--background-image",
];

/// How much of each surface family and of the borders a theme keeps, each
/// `0.0..=1.0`: `None` where it says nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Opacity {
   /// `--surface-opacity-1..4`, each falling back to `--surface-opacity`.
   pub surfaces: [Option<f32>; 4],
   /// `--border-opacity`.
   pub border:   Option<f32>,
}

impl Opacity {
   /// Reads it from resolved variables.
   #[must_use]
   pub fn read(vars: &BTreeMap<String, String>) -> Self {
      let get = |name: &str| vars.get(name).and_then(|raw| fraction(raw));
      let all = get("--surface-opacity");
      let surfaces = ["--surface-opacity-1", "--surface-opacity-2", "--surface-opacity-3", "--surface-opacity-4"]
         .map(|name| get(name).or(all));
      Self {
         surfaces,
         border: get("--border-opacity"),
      }
   }

   /// Whether it changes anything.
   #[must_use]
   pub fn is_set(&self) -> bool {
      self.border.is_some() || self.surfaces.iter().any(Option::is_some)
   }
}

/// `color` with its alpha multiplied by `by` (`0.0..=1.0`).
#[must_use]
pub fn fade(color: Color, by: f32) -> Color {
   let alpha = (f32::from(color.a) * by.clamp(0.0, 1.0)).round();
   // `alpha` is finite in `0.0..=255.0`.
   #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
   color.with_alpha(alpha as u8)
}

/// A number written plainly or with one of `units` (`%` reads as a
/// hundredth), finite, else `None`.
fn number(raw: &str, units: &[&str]) -> Option<f32> {
   let raw = raw.trim();
   units.iter().find_map(|&unit| {
      let digits = raw.strip_suffix(unit)?.trim_end();
      let value: f32 = digits.parse().ok()?;
      let value = if unit == "%" { value / 100.0 } else { value };
      value.is_finite().then_some(value)
   })
}

/// A number or percentage kept to `0.0..=1.0`.
fn fraction(raw: &str) -> Option<f32> {
   number(raw, &["%", ""]).map(|value| value.clamp(0.0, 1.0))
}

/// How the picture fills the window, `--background-fit`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
   /// Covers all of it, cut where its shape differs.
   #[default]
   Cover,
   /// All of it shows, bars where its shape differs.
   Contain,
   /// Its own size, unscaled.
   Center,
   /// Stretched to the window's shape.
   Stretch,
}

/// Where the picture sits, `--background-position`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
   #[default]
   Center,
   Top,
   Bottom,
   Left,
   Right,
}

/// The background picture and how it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Wallpaper {
   /// An `https://` address or a path inside the themes folder.
   pub image:    String,
   /// `--background-dim`: the alpha of black laid over it, `0.0..=1.0`.
   pub dim:      f32,
   pub fit:      Fit,
   pub position: Position,
   /// `--background-blur` in pixels, 0 for none.
   pub blur:     f32,
}

/// The most `--background-blur` is kept to.
pub const MOST_BLUR: f32 = 200.0;

impl Wallpaper {
   /// `image` drawn as resolved `vars` say.
   #[must_use]
   pub fn read(image: String, vars: &BTreeMap<String, String>) -> Self {
      let get = |name: &str| vars.get(name).map(String::as_str);
      let fit = match get("--background-fit").map(str::trim) {
         Some(word) if word.eq_ignore_ascii_case("contain") => Fit::Contain,
         Some(word) if word.eq_ignore_ascii_case("center") => Fit::Center,
         Some(word) if word.eq_ignore_ascii_case("stretch") => Fit::Stretch,
         _ => Fit::Cover,
      };
      let position = match get("--background-position").map(str::trim) {
         Some(word) if word.eq_ignore_ascii_case("top") => Position::Top,
         Some(word) if word.eq_ignore_ascii_case("bottom") => Position::Bottom,
         Some(word) if word.eq_ignore_ascii_case("left") => Position::Left,
         Some(word) if word.eq_ignore_ascii_case("right") => Position::Right,
         _ => Position::Center,
      };
      Self {
         image,
         dim: get("--background-dim").and_then(fraction).unwrap_or(0.0),
         fit,
         position,
         blur: get("--background-blur")
            .and_then(|raw| number(raw, &["px", ""]))
            .map_or(0.0, |px| px.clamp(0.0, MOST_BLUR)),
      }
   }
}

#[cfg(test)]
mod tests {
   use std::collections::BTreeMap;

   use super::{
      Fit,
      Opacity,
      Position,
      Wallpaper,
      fade,
      fraction,
   };
   use crate::Color;

   fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
      pairs.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect()
   }

   #[test]
   fn fractions_clamp_and_refuse_what_is_not_a_number() {
      assert_eq!(fraction("0.5"), Some(0.5));
      assert_eq!(fraction(" 40% "), Some(0.4));
      assert_eq!(fraction("1.5"), Some(1.0));
      assert_eq!(fraction("-2"), Some(0.0));
      assert_eq!(fraction("1e-1"), Some(0.1));
      for bad in ["", "%", "half", "0.5px", "0.5 0.6", "NaN", "inf", "#fff"] {
         assert_eq!(fraction(bad), None, "{bad}");
      }
   }

   #[test]
   fn surface_opacity_sets_all_and_each_overrides_it() {
      assert_eq!(Opacity::read(&vars(&[])), Opacity::default());
      assert!(!Opacity::default().is_set());
      let read = Opacity::read(&vars(&[
         ("--surface-opacity", "0.5"),
         ("--surface-opacity-3", "0.8"),
         ("--surface-opacity-4", "nope"),
         ("--border-opacity", "200%"),
      ]));
      assert_eq!(read.surfaces, [Some(0.5), Some(0.5), Some(0.8), Some(0.5)]);
      assert_eq!(read.border, Some(1.0));
      assert!(read.is_set());
      let one = Opacity::read(&vars(&[("--surface-opacity-2", "0")]));
      assert_eq!(one.surfaces, [None, Some(0.0), None, None]);
      assert_eq!(one.border, None);
   }

   #[test]
   fn fade_multiplies_alpha() {
      assert_eq!(fade(Color::rgb(1, 2, 3), 0.5), Color::rgba(1, 2, 3, 128));
      assert_eq!(fade(Color::rgba(1, 2, 3, 0x80), 0.5), Color::rgba(1, 2, 3, 0x40));
      assert_eq!(fade(Color::rgb(1, 2, 3), 2.0), Color::rgb(1, 2, 3));
      assert_eq!(fade(Color::rgb(1, 2, 3), 0.0).a, 0);
   }

   #[test]
   fn wallpaper_settings_default_clamp_and_ignore_bad_values() {
      let plain = Wallpaper::read("a.png".to_owned(), &vars(&[]));
      assert_eq!(plain, Wallpaper {
         image:    "a.png".to_owned(),
         dim:      0.0,
         fit:      Fit::Cover,
         position: Position::Center,
         blur:     0.0,
      });
      let set = Wallpaper::read(
         "a.png".to_owned(),
         &vars(&[
            ("--background-dim", "0.35"),
            ("--background-fit", "Contain"),
            ("--background-position", " top "),
            ("--background-blur", "12px"),
         ]),
      );
      assert_eq!((set.dim, set.fit, set.position, set.blur), (0.35, Fit::Contain, Position::Top, 12.0));
      for (fit, want) in [("center", Fit::Center), ("stretch", Fit::Stretch), ("cover", Fit::Cover)] {
         let read = Wallpaper::read(String::new(), &vars(&[("--background-fit", fit)]));
         assert_eq!(read.fit, want);
      }
      for (position, want) in [("bottom", Position::Bottom), ("left", Position::Left), ("right", Position::Right)] {
         let read = Wallpaper::read(String::new(), &vars(&[("--background-position", position)]));
         assert_eq!(read.position, want);
      }
      let clamped = Wallpaper::read(
         String::new(),
         &vars(&[("--background-dim", "3"), ("--background-blur", "-4")]),
      );
      assert_eq!((clamped.dim, clamped.blur), (1.0, 0.0));
      assert_eq!(
         Wallpaper::read(String::new(), &vars(&[("--background-blur", "9999")])).blur,
         super::MOST_BLUR
      );
      let bad = Wallpaper::read(
         String::new(),
         &vars(&[
            ("--background-dim", "dark"),
            ("--background-fit", "tile"),
            ("--background-position", "top left"),
            ("--background-blur", "4em"),
         ]),
      );
      assert_eq!((bad.dim, bad.fit, bad.position, bad.blur), (0.0, Fit::Cover, Position::Center, 0.0));
   }
}
