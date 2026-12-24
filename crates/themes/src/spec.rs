//! Normalized [`ThemeSpec`] and mode-resolved [`ResolvedPalette`].

use std::collections::BTreeMap;

use crate::{
   aliases::build_token_map,
   color::{
      Color,
      parse_number,
   },
   css::{
      ThemeMeta,
      ThemeMode,
      parse_css,
      resolve_all_vars,
   },
   elements::Elements,
   manifest::ThemeManifest,
   params::Picked,
   surfaces::{
      BORDER_FAMILY,
      Opacity,
      SURFACE_FAMILIES,
      Wallpaper,
      fade,
   },
};

/// Platform-agnostic theme specification before resolving against Discord's
/// current dark/light mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeSpec {
   pub meta:         ThemeMeta,
   pub root:         BTreeMap<String, String>,
   pub dark:         BTreeMap<String, String>,
   pub light:        BTreeMap<String, String>,
   pub radius_scale: Option<f32>,
   /// Whether it declares a `@shader background`, which shader-background
   /// draws behind its surfaces.
   pub has_shader:   bool,
   /// What was picked for its `@param`s, which [`ThemeSpec::resolve`] gives
   /// its CSS as `--param-<name>`.
   pub picked:       Picked,
   /// Its stylesheet, empty for a manifest, then each merged onto it, which
   /// its element rules are read from.
   pub source:       Vec<String>,
}

/// Fully resolved token table and controls for a concrete [`ThemeMode`].
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPalette {
   pub mode:         ThemeMode,
   pub tokens:       BTreeMap<String, Color>,
   pub radius_scale: Option<f32>,
   /// Its `--surface-opacity*` and `--border-opacity`, which
   /// [`ResolvedPalette::faded`] lays on its colors or Discord's.
   pub opacity:      Opacity,
}

impl ResolvedPalette {
   #[must_use]
   #[allow(clippy::missing_const_for_fn)] // BTreeMap::is_empty is not const on stable
   pub fn is_active(&self) -> bool {
      !self.tokens.is_empty() || self.radius_scale.is_some() || self.opacity.is_set()
   }

   /// This palette with its opacities laid on each surface family's and the
   /// borders' tokens: its own color where it gives one, else `base`'s
   /// (Discord's current table), so a theme setting only an opacity keeps
   /// Discord's colors and changes how much they let through.
   #[must_use]
   pub fn faded(&self, mut base: impl FnMut(&str) -> Option<Color>) -> Self {
      let mut out = self.clone();
      let families = SURFACE_FAMILIES
         .iter()
         .zip(self.opacity.surfaces)
         .chain(std::iter::once((&BORDER_FAMILY, self.opacity.border)));
      for (names, by) in families {
         let Some(by) = by else {
            continue;
         };
         for &name in *names {
            if let Some(color) = self.tokens.get(name).copied().or_else(|| base(name)) {
               out.tokens.insert(name.to_owned(), fade(color, by));
            }
         }
      }
      out
   }

   /// The opaque colors of the surface families it makes opaque on purpose
   /// (an opacity of 1), after [`ResolvedPalette::faded`]: frames painted
   /// with these are its own surfaces, which a background picture's frame
   /// clearing leaves alone.
   #[must_use]
   pub fn kept_surfaces(&self) -> Vec<Color> {
      let mut kept = Vec::new();
      for (names, by) in SURFACE_FAMILIES.iter().zip(self.opacity.surfaces) {
         if by.is_none_or(|by| by < 1.0) {
            continue;
         }
         for &name in *names {
            if let Some(&color) = self.tokens.get(name)
               && color.a == u8::MAX
               && !kept.contains(&color)
            {
               kept.push(color);
            }
         }
      }
      kept
   }

   /// This palette with every translucent token laid over an opaque
   /// backdrop: its lowest background made opaque, else `backdrop`. For a
   /// theme meant to show a background shader through its surfaces while
   /// none draws, so the window behind Discord doesn't show instead.
   #[must_use]
   pub fn opaque(&self, backdrop: Color) -> Self {
      let backdrop = self
         .tokens
         .get(LOWEST_BACKGROUND)
         .copied()
         .unwrap_or(backdrop)
         .with_alpha(u8::MAX);
      let tokens = self
         .tokens
         .iter()
         .map(|(name, &color)| {
            let laid = if color.a == u8::MAX {
               color
            } else {
               backdrop
                  .mix(color.with_alpha(u8::MAX), f32::from(color.a) / 255.0)
                  .with_alpha(u8::MAX)
            };
            (name.clone(), laid)
         })
         .collect();
      Self {
         mode: self.mode,
         tokens,
         radius_scale: self.radius_scale,
         opacity: self.opacity,
      }
   }
}

/// The token under every other surface, which shader-background also clears
/// to while its shader compiles.
pub const LOWEST_BACKGROUND: &str = "background-base-lowest";

fn parse_float(raw: Option<&str>, range: std::ops::RangeInclusive<f32>) -> Option<f32> {
   let (v, unit) = parse_number(raw?.trim())?;
   let v = if unit.starts_with('%') { v / 100.0 } else { v };
   range.contains(&v).then_some(v)
}

/// The file in `url("file")` (or `url(file)`, single quotes too): an
/// `https://` address, or a path relative to the themes folder, with `/`
/// between folders, that names a picture and doesn't leave the folder.
fn background_file(value: &str) -> Option<String> {
   let inner = value.trim().strip_prefix("url(")?.strip_suffix(')')?.trim();
   let file = inner
      .strip_prefix('"')
      .and_then(|rest| rest.strip_suffix('"'))
      .or_else(|| inner.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')))
      .unwrap_or(inner);
   // An address on the web, which Discord's image loader fetches itself.
   if let Some(rest) = file.strip_prefix("https://") {
      let fine = !rest.is_empty()
         && file.len() <= 2048
         && !file.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '\\'));
      return fine.then(|| file.to_owned());
   }
   let picture = [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"]
      .iter()
      .any(|ext| file.to_ascii_lowercase().ends_with(ext));
   let inside = !file.is_empty()
      && file.len() <= 200
      && !file.starts_with('/')
      && !file.contains(['\\', ':', '"', '\'', '?', '#', '%'])
      && file.split('/').all(|part| !part.is_empty() && part != "." && part != "..");
   (picture && inside).then(|| file.to_owned())
}

fn extract_radius_scale(vars: &BTreeMap<String, String>) -> Option<f32> {
   parse_float(vars.get("--radius-scale").map(String::as_str), 0.0..=2.5)
}

impl ThemeSpec {
   /// Parses a `.theme.css` stylesheet.
   #[must_use]
   pub fn parse_css(css: &str) -> Self {
      let parsed = parse_css(css);
      Self {
         radius_scale: extract_radius_scale(&parsed.root),
         meta:         parsed.meta,
         root:         parsed.root,
         dark:         parsed.dark,
         light:        parsed.light,
         has_shader:   crate::css::has_background_shader(css),
         picked:       Picked::new(),
         source:       vec![css.to_owned()],
      }
   }

   /// Its element rules, the rules for Discord's elements that tokens cannot
   /// say, read from each of its stylesheets in turn as one sheet.
   #[must_use]
   pub fn elements(&self) -> Elements {
      Elements::parse(&self.source, self)
   }

   /// This theme with `picked` for its `@param`s.
   #[must_use]
   pub fn with_picked(mut self, picked: Picked) -> Self {
      self.picked = picked;
      self
   }

   /// Whether its colors or element rules read a `@param`, so they change
   /// with what is picked for it.
   #[must_use]
   pub fn reads_params(&self) -> bool {
      !self.meta.params.is_empty()
         && (self.source.iter().any(|css| css.contains("--param-"))
            || [&self.root, &self.dark, &self.light]
               .into_iter()
               .flat_map(BTreeMap::values)
               .any(|value| value.contains("--param-")))
   }

   /// Parses a `.theme.json` manifest.
   pub fn parse_json(json: &str) -> Result<Self, serde_json::Error> {
      let manifest: ThemeManifest = serde_json::from_str(json)?;
      Ok(Self::from(manifest))
   }

   /// Parses either `.theme.json` or `.theme.css` based on file extension.
   pub fn parse_file(file_name: &str, content: &str) -> Result<Self, String> {
      if file_name.to_ascii_lowercase().ends_with(".theme.json") {
         Self::parse_json(content).map_err(|err| format!("invalid theme json: {err}"))
      } else {
         Ok(Self::parse_css(content))
      }
   }

   /// Layers `overlay` (such as user quick-css) on top of `self`.
   #[must_use]
   pub fn merge(&self, overlay: &Self) -> Self {
      let mut out = self.clone();
      if !overlay.meta.name.is_empty() && out.meta.name.is_empty() {
         out.meta.name.clone_from(&overlay.meta.name);
      }
      if overlay.meta.mode.is_some() {
         out.meta.mode = overlay.meta.mode;
      }
      out.root.extend(
         overlay
            .root
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
      );
      out.dark.extend(
         overlay
            .dark
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
      );
      out.light.extend(
         overlay
            .light
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
      );
      if overlay.radius_scale.is_some() {
         out.radius_scale = overlay.radius_scale;
      }
      out.has_shader |= overlay.has_shader;
      out.source.extend(overlay.source.iter().cloned());
      out
   }

   /// Resolves variables, aliases, and control flags for Discord's current
   /// `base_mode` (overridden by `@mode` when explicitly declared).
   #[must_use]
   pub fn resolve(&self, base_mode: ThemeMode) -> ResolvedPalette {
      let mode = self.meta.mode.unwrap_or(base_mode);
      let resolved_vars = resolve_all_vars(&self.vars(mode));
      let radius_scale = extract_radius_scale(&resolved_vars).or(self.radius_scale);
      let tokens = build_token_map(&resolved_vars, mode);
      ResolvedPalette {
         mode,
         tokens,
         radius_scale,
         opacity: Opacity::read(&resolved_vars),
      }
   }

   /// The picture its `--background-image: url("file.png")` puts behind the
   /// whole window in `mode`, as a path inside the themes folder. The theme's
   /// own surface colors decide how much of it shows: translucent ones let it
   /// through. `None` without one, or for a path that leaves the folder.
   #[must_use]
   pub fn background_image(&self, mode: ThemeMode) -> Option<String> {
      self.wallpaper(mode).map(|wallpaper| wallpaper.image)
   }

   /// Its [`ThemeSpec::background_image`] with the `--background-dim`,
   /// `-fit`, `-position` and `-blur` it is drawn with in `mode`.
   #[must_use]
   pub fn wallpaper(&self, mode: ThemeMode) -> Option<Wallpaper> {
      let mode = self.meta.mode.unwrap_or(mode);
      let vars = resolve_all_vars(&self.vars(mode));
      let image = background_file(vars.get("--background-image")?)?;
      Some(Wallpaper::read(image, &vars))
   }

   /// Its variables in `mode`, `:root`'s, that mode's and its `@param`s', as
   /// written.
   pub(crate) fn vars(&self, mode: ThemeMode) -> BTreeMap<String, String> {
      let mut raw = self.root.clone();
      let scoped = match mode {
         ThemeMode::Dark => &self.dark,
         ThemeMode::Light => &self.light,
      };
      raw.extend(scoped.iter().map(|(k, v)| (k.clone(), v.clone())));
      for param in &self.meta.params {
         raw.insert(param.var(), param.css(&self.picked));
      }
      raw
   }

   /// Whether this theme produces any active override in dark or light mode.
   #[must_use]
   pub fn is_active(&self) -> bool {
      self.resolve(ThemeMode::Dark).is_active()
         || self.resolve(ThemeMode::Light).is_active()
         || !self.elements().is_empty()
   }
}

#[cfg(test)]
mod tests {
   use super::{
      LOWEST_BACKGROUND,
      ThemeSpec,
   };
   use crate::{
      Color,
      ThemeMode,
      params::Picked,
   };

   /// Quick CSS whose `:root {` is never closed, as a theme's header pasted
   /// half: its block runs to the end, and neither it nor the theme under it
   /// loses a variable or the picture.
   #[test]
   fn an_unclosed_quick_css_block_keeps_the_theme_and_its_own_variables() {
      let theme = ThemeSpec::parse_css(
         ":root {\n  --background-image: url(\"resmim.jpg\");\n  --bg-1: #140f1fb3;\n  --bg-3: \
          #221a3a99;\n}",
      );
      let quick = ThemeSpec::parse_css(
         "/**\n * @name x\n **/\n:root {\n  /* a comment */\n  --background-image: url(\"b.png\");\n  \
          --text-1: #ffffff;",
      );
      assert_eq!(quick.background_image(ThemeMode::Dark).as_deref(), Some("b.png"));
      let merged = theme.merge(&quick);
      assert_eq!(merged.background_image(ThemeMode::Dark).as_deref(), Some("b.png"));
      let vars = merged.vars(ThemeMode::Dark);
      assert_eq!(vars.get("--bg-1").map(String::as_str), Some("#140f1fb3"));
      assert_eq!(vars.get("--text-1").map(String::as_str), Some("#ffffff"));
      let tokens = merged.resolve(ThemeMode::Dark).tokens;
      assert_eq!(tokens.get(LOWEST_BACKGROUND).map(|color| color.a), Some(0xB3));
   }

   #[test]
   fn a_background_image_is_a_picture_inside_the_themes_folder() {
      let image = |css: &str| ThemeSpec::parse_css(css).background_image(ThemeMode::Dark);
      assert_eq!(image(r#":root { --background-image: url("gece.png"); }"#).as_deref(), Some("gece.png"));
      assert_eq!(image(":root { --background-image: url('a/b.JPG'); }").as_deref(), Some("a/b.JPG"));
      assert_eq!(image(":root { --background-image: url(c.webp); }").as_deref(), Some("c.webp"));
      // Through a variable, as a theme's own settings would give it.
      let through = ":root { --pic: url(\"d.png\"); --background-image: var(--pic); }";
      assert_eq!(image(through).as_deref(), Some("d.png"));
      let web = r#":root { --background-image: url("https://i.imgur.com/abc.png?x=1"); }"#;
      assert_eq!(image(web).as_deref(), Some("https://i.imgur.com/abc.png?x=1"));
      for bad in [
         "url(\"../secret.png\")",
         "url(\"C:/x.png\")",
         "url(\"/x.png\")",
         "url(\"http://x.test/a.png\")",
         "url(\"https://\")",
         "url(\"file:///C:/x.png\")",
         "url(\"notes.txt\")",
         "url(\"a\\\\b.png\")",
         "#fff",
      ] {
         assert_eq!(image(&format!(":root {{ --background-image: {bad}; }}")), None, "{bad}");
      }
      assert_eq!(image(":root { --x: #fff; }"), None);
   }

   #[test]
   fn finds_a_background_shader_outside_comments() {
      let shader = ":root { --x: #fff; }\n@shader background {\n fn f() {}\n}";
      assert!(ThemeSpec::parse_css(shader).has_shader);
      assert!(ThemeSpec::parse_css("@shader background{}").has_shader);
      assert!(!ThemeSpec::parse_css("/* @shader background { } */").has_shader);
      assert!(!ThemeSpec::parse_css("@shader backgrounds {}").has_shader);
      assert!(!ThemeSpec::parse_css(":root { --x: #fff; }").has_shader);
      let json = r#"{ "shaders": { "background": "fn f() {}" } }"#;
      assert!(ThemeSpec::parse_json(json).unwrap().has_shader);
      let quick = ThemeSpec::parse_css(shader);
      assert!(ThemeSpec::default().merge(&quick).has_shader);
   }

   #[test]
   fn gives_its_params_to_its_css() {
      let spec = ThemeSpec::parse_css(
         "/*\n * @name Ink\n * @param ink color #ff0000 Ink\n * @param bold switch on\n */\n:root \
          { --text-default: var(--param-ink); }",
      );
      assert_eq!(spec.meta.name, "Ink");
      assert_eq!(spec.meta.params.len(), 2);
      assert!(spec.reads_params());
      assert_eq!(
         spec.resolve(ThemeMode::Dark).tokens["text-default"],
         Color::rgb(0xFF, 0, 0)
      );
      let picked = spec.with_picked(Picked::from([(
         "ink".to_owned(),
         serde_json::json!("#00ff00"),
      )]));
      assert_eq!(
         picked.resolve(ThemeMode::Light).tokens["text-default"],
         Color::rgb(0, 0xFF, 0)
      );
      let unread =
         ThemeSpec::parse_css("/* @param ink color #ff0000 */ :root { --text-default: #fff; }");
      assert!(!unread.reads_params());
      let json = r##"{ "params": [
         { "name": "ink", "kind": "color", "default": "#00f" },
         { "name": "bad name", "kind": "switch", "default": true }
      ], "tokens": { "text-default": "var(--param-ink)" } }"##;
      let manifest = ThemeSpec::parse_json(json).unwrap();
      assert_eq!(manifest.meta.params.len(), 1);
      assert_eq!(manifest.meta.params[0].label, "ink");
      assert_eq!(
         manifest.resolve(ThemeMode::Dark).tokens["text-default"],
         Color::rgb(0, 0, 0xFF)
      );
   }

   /// Opacity alone keeps Discord's colors (a fake base palette here) and
   /// changes only their alpha; a theme's own `--bg-N` is faded instead.
   #[test]
   fn surface_opacity_fades_discords_colors_or_the_themes_own() {
      let base: std::collections::BTreeMap<&str, Color> = [
         ("background-base-lowest", Color::rgb(10, 10, 10)),
         ("background-base-low", Color::rgb(30, 30, 30)),
         ("background-surface-high", Color::rgb(40, 40, 40)),
         ("border-subtle", Color::rgba(50, 50, 50, 0x80)),
         ("text-default", Color::rgb(0xEE, 0xEE, 0xEE)),
      ]
      .into();
      let lookup = |name: &str| base.get(name).copied();
      let only = ThemeSpec::parse_css(
         ":root { --surface-opacity: 0.5; --surface-opacity-3: 0.2; --border-opacity: 0.5; }",
      )
      .resolve(ThemeMode::Dark);
      assert!(only.is_active());
      let faded = only.faded(lookup);
      assert_eq!(faded.tokens["background-base-lowest"], Color::rgba(10, 10, 10, 128));
      assert_eq!(faded.tokens["background-base-low"], Color::rgba(30, 30, 30, 51));
      assert_eq!(faded.tokens["background-surface-high"], Color::rgba(40, 40, 40, 128));
      assert_eq!(faded.tokens["border-subtle"], Color::rgba(50, 50, 50, 0x40));
      // Not in a family, and not in Discord's table: left alone.
      assert!(!faded.tokens.contains_key("text-default"));
      assert!(!faded.tokens.contains_key("background-tertiary"));

      let own = ThemeSpec::parse_css(":root { --bg-3: #204060; --surface-opacity-3: 0.5; }")
         .resolve(ThemeMode::Dark)
         .faded(lookup);
      assert_eq!(own.tokens["background-base-low"], Color::rgba(0x20, 0x40, 0x60, 128));
      // Families without an opacity keep the theme's colors as they are.
      assert_eq!(own.tokens["background-surface-high"].a, u8::MAX);

      let none = ThemeSpec::parse_css(":root { --bg-1: #101010; }").resolve(ThemeMode::Dark);
      assert_eq!(none.faded(lookup), none);
   }

   #[test]
   fn kept_surfaces_are_the_ones_made_opaque_on_purpose() {
      let base = |name: &str| (name == "background-base-lowest").then_some(Color::rgb(1, 2, 3));
      let kept = ThemeSpec::parse_css(":root { --surface-opacity-1: 1; --surface-opacity-3: 0.5; }")
         .resolve(ThemeMode::Dark)
         .faded(base)
         .kept_surfaces();
      assert_eq!(kept, vec![Color::rgb(1, 2, 3)]);
      let none = ThemeSpec::parse_css(":root { --bg-1: #101010; }").resolve(ThemeMode::Dark);
      assert_eq!(none.faded(base).kept_surfaces(), Vec::new());
   }

   /// Number `@param`s reach the non-color variables and `--radius-scale`.
   #[test]
   fn number_params_drive_the_control_variables() {
      let spec = ThemeSpec::parse_css(
         "/*\n * @name P\n * @param chat number 0.4 0..1 Chat\n * @param round number 1.5 0..2.5 \
          Round\n * @param dim number 30 0..100 Dim\n * @param blur number 6 0..40 Blur\n * @param \
          fit select contain|cover Fit\n */\n:root { --surface-opacity-3: var(--param-chat); \
          --radius-scale: var(--param-round); --background-image: url(\"p.png\"); \
          --background-dim: var(--param-dim)%; --background-blur: var(--param-blur); \
          --background-fit: var(--param-fit); --border-opacity: var(--param-chat); }",
      );
      let dark = spec.resolve(ThemeMode::Dark);
      assert_eq!(dark.opacity.surfaces, [None, None, Some(0.4), None]);
      assert_eq!(dark.opacity.border, Some(0.4));
      assert_eq!(dark.radius_scale, Some(1.5));
      let wallpaper = spec.wallpaper(ThemeMode::Dark).unwrap();
      assert_eq!(wallpaper.image, "p.png");
      assert!((wallpaper.dim - 0.3).abs() < 1e-6, "{}", wallpaper.dim);
      assert_eq!(wallpaper.blur, 6.0);
      assert_eq!(wallpaper.fit, crate::surfaces::Fit::Contain);
      let picked = spec.with_picked(Picked::from([
         ("chat".to_owned(), serde_json::json!(0.75)),
         ("round".to_owned(), serde_json::json!(0.5)),
         ("fit".to_owned(), serde_json::json!("cover")),
      ]));
      let dark = picked.resolve(ThemeMode::Dark);
      assert_eq!(dark.opacity.surfaces[2], Some(0.75));
      assert_eq!(dark.radius_scale, Some(0.5));
      assert_eq!(
         picked.wallpaper(ThemeMode::Dark).unwrap().fit,
         crate::surfaces::Fit::Cover
      );
      // The control variables never land as Mana tokens.
      assert!(dark.tokens.keys().all(|name| !name.starts_with("surface-opacity")));
   }

   #[test]
   fn opaque_lays_translucent_tokens_over_the_lowest_background() {
      let spec = ThemeSpec::parse_css(
         ":root { --background-base-lowest: #20406080; --background-surface-high: #ffffff00; \
          --text-default: #ff0000; }",
      );
      let resolved = spec.resolve(ThemeMode::Dark);
      let opaque = resolved.opaque(Color::rgb(0, 0, 0));
      assert!(opaque.tokens.values().all(|color| color.a == u8::MAX));
      assert_eq!(
         opaque.tokens[LOWEST_BACKGROUND],
         Color::rgb(0x20, 0x40, 0x60)
      );
      assert_eq!(
         opaque.tokens["background-surface-high"],
         Color::rgb(0x20, 0x40, 0x60)
      );
      assert_eq!(opaque.tokens["text-default"], Color::rgb(0xFF, 0, 0));
      let half = ThemeSpec::parse_css(":root { --background-surface-high: #ffffff80; }")
         .resolve(ThemeMode::Dark)
         .opaque(Color::rgb(0, 0, 0));
      let high = half.tokens["background-surface-high"];
      assert!(
         (0x7F..=0x81).contains(&high.r) && high.a == u8::MAX,
         "{high:?}"
      );
   }
}
