//! Pictures for the profile badges plugins draw from SVG.
//!
//! Discord's profile draws a badge from an image it fetches by address, so an
//! SVG a plugin gives (`phoenix.ui.setProfileBadges`) is painted here into a
//! PNG in the colour the plugin names, kept in memory, and served on a loopback
//! listener. [`crate::badges`] sends the fetch of a badge icon named
//! `phx_s_<token>` to [`url_for`] that token.
//!
//! The painter reads what an icon is made of: a `viewBox` and `<path d>`
//! shapes, filled with one colour. That is every icon Vencord's badge API
//! draws from a path.

use std::{
   collections::HashMap,
   io::{
      Read,
      Write,
   },
   net::{
      Ipv4Addr,
      TcpListener,
      TcpStream,
   },
   sync::{
      Arc,
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
   },
   thread,
   time::Duration,
};

/// The side of a painted badge, in pixels. Discord draws badges near 22.
const SIDE: usize = 128;
/// Sub-scanlines per pixel row.
const SUBLINES: usize = 4;
/// Space left around the shape, as a share of the side.
const MARGIN: f32 = 0.06;
/// Pictures kept, which a plugin switching colours would otherwise grow.
const MOST_PICTURES: usize = 512;
/// The longest SVG source read.
const MOST_SOURCE: usize = 64 * 1024;
const MOST_HEAD: usize = 8 * 1024;
const READ_WAIT: Duration = Duration::from_secs(2);
/// Curve pieces per Bezier, and arc pieces per quarter turn.
const CURVE_PIECES: usize = 16;
const ARC_PIECES: usize = 8;

static PICTURES: LazyLock<Mutex<HashMap<String, Arc<Vec<u8>>>>> = LazyLock::new(Mutex::default);

/// Paints `svg` in `color` (32-bit ARGB) and keeps the picture. Returns the
/// token that names it, the same one for the same SVG and colour.
pub fn register(svg: &str, color: u32) -> Option<String> {
   if svg.len() > MOST_SOURCE {
      return None;
   }
   let token = token_of(svg, color);
   let mut pictures = PICTURES.lock().unwrap_or_else(PoisonError::into_inner);
   if pictures.contains_key(&token) {
      return Some(token);
   }
   let png = png(&paint(svg, color)?);
   if pictures.len() >= MOST_PICTURES {
      pictures.clear();
   }
   pictures.insert(token.clone(), Arc::new(png));
   Some(token)
}

/// A token for `svg` in `color`: 16 hex digits of its FNV-1a hash.
fn token_of(svg: &str, color: u32) -> String {
   let mut hash = 0xcbf2_9ce4_8422_2325_u64;
   for byte in svg.bytes().chain(color.to_le_bytes()) {
      hash ^= u64::from(byte);
      hash = hash.wrapping_mul(0x0100_0000_01b3);
   }
   format!("{hash:016x}")
}

/// Whether `token` names a kept picture.
pub fn known(token: &str) -> bool {
   PICTURES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .contains_key(token)
}

/// Where the listener serves the picture `token` names.
pub fn url_for(token: &str) -> Option<String> {
   if !known(token) {
      return None;
   }
   port().map(|port| format!("http://127.0.0.1:{port}/b/{token}.png"))
}

fn port() -> Option<u16> {
   static PORT: OnceLock<Option<u16>> = OnceLock::new();
   *PORT.get_or_init(|| {
      let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
         .inspect_err(|err| log::error!("badge art: no local listener: {err}"))
         .ok()?;
      let port = listener.local_addr().ok()?.port();
      thread::Builder::new()
         .name("fourcord-badge-art".to_owned())
         .spawn(move || {
            for stream in listener.incoming().flatten() {
               thread::spawn(move || answer(stream));
            }
         })
         .inspect_err(|err| log::error!("badge art: no local listener: {err}"))
         .ok()?;
      Some(port)
   })
}

/// The token in a request line `GET /b/<token>.png HTTP/1.1`.
fn requested(head: &[u8]) -> Option<&str> {
   let line = head.split(|&b| b == b'\r' || b == b'\n').next()?;
   let line = std::str::from_utf8(line).ok()?;
   let path = line.strip_prefix("GET ")?.split(' ').next()?;
   let token = path.strip_prefix("/b/")?.strip_suffix(".png")?;
   (token.len() == 16 && token.bytes().all(|b| b.is_ascii_hexdigit())).then_some(token)
}

fn answer(mut stream: TcpStream) {
   let _ = stream.set_read_timeout(Some(READ_WAIT));
   let mut head = Vec::new();
   let mut chunk = [0_u8; 1024];
   while head.len() < MOST_HEAD && !head.windows(4).any(|w| w == b"\r\n\r\n") {
      match stream.read(&mut chunk) {
         Ok(0) | Err(_) => break,
         Ok(read) => head.extend_from_slice(&chunk[..read]),
      }
   }
   let picture = requested(&head).and_then(|token| {
      PICTURES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(token)
         .cloned()
   });
   let _ = match picture {
      Some(png) => {
         let header = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: image/png\r\ncontent-length: {}\r\ncache-control: \
             max-age=3600\r\nconnection: close\r\n\r\n",
            png.len()
         );
         stream
            .write_all(header.as_bytes())
            .and_then(|()| stream.write_all(&png))
      },
      None => {
         stream.write_all(
            b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
         )
      },
   };
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

type Point = (f32, f32);

/// A shape's outlines, flattened to line segments.
struct Shape {
   outlines: Vec<Vec<Point>>,
   even_odd: bool,
}

/// `SIDE` by `SIDE` straight-alpha RGBA.
fn paint(svg: &str, color: u32) -> Option<Vec<u8>> {
   let view = view_box(svg);
   let shapes = shapes(svg);
   if shapes.is_empty() || view.2 <= 0.0 || view.3 <= 0.0 {
      return None;
   }
   let inner = SIDE as f32 * (1.0 - 2.0 * MARGIN);
   let scale = (inner / view.2).min(inner / view.3);
   let left = (SIDE as f32 - view.2 * scale) / 2.0;
   let top = (SIDE as f32 - view.3 * scale) / 2.0;
   let place = |(x, y): Point| ((x - view.0) * scale + left, (y - view.1) * scale + top);

   let mut coverage = vec![0.0_f32; SIDE * SIDE];
   for shape in &shapes {
      let outlines = shape
         .outlines
         .iter()
         .map(|outline| outline.iter().copied().map(place).collect::<Vec<_>>())
         .collect::<Vec<_>>();
      fill(&outlines, shape.even_odd, &mut coverage);
   }
   let [alpha, red, green, blue] = color.to_be_bytes();
   let mut rgba = Vec::with_capacity(SIDE * SIDE * 4);
   for cover in coverage {
      let value = (f32::from(alpha) * cover.clamp(0.0, 1.0)).round();
      rgba.extend_from_slice(&[red, green, blue, value as u8]);
   }
   Some(rgba)
}

/// Adds the shape's coverage to `coverage`, a union with what is there.
fn fill(outlines: &[Vec<Point>], even_odd: bool, coverage: &mut [f32]) {
   let mut row = vec![0.0_f32; SIDE];
   let mut crossings: Vec<(f32, i32)> = Vec::new();
   let (low, high) = outlines
      .iter()
      .flatten()
      .fold((f32::MAX, f32::MIN), |(low, high), &(_, y)| (low.min(y), high.max(y)));
   for y in (low.floor().max(0.0) as usize)..(high.ceil().min(SIDE as f32) as usize) {
      row.fill(0.0);
      for sub in 0..SUBLINES {
         let at = y as f32 + (sub as f32 + 0.5) / SUBLINES as f32;
         crossings.clear();
         for outline in outlines {
            for (index, &(x0, y0)) in outline.iter().enumerate() {
               let (x1, y1) = outline[(index + 1) % outline.len()];
               if (y0 <= at) != (y1 <= at) {
                  let x = x0 + (at - y0) / (y1 - y0) * (x1 - x0);
                  crossings.push((x, if y1 > y0 { 1 } else { -1 }));
               }
            }
         }
         crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
         let mut winding = 0;
         for pair in crossings.windows(2) {
            winding += pair[0].1;
            let inside = if even_odd { winding % 2 != 0 } else { winding != 0 };
            if inside {
               span(&mut row, pair[0].0, pair[1].0, 1.0 / SUBLINES as f32);
            }
         }
      }
      for (x, &cover) in row.iter().enumerate() {
         let held = &mut coverage[y * SIDE + x];
         *held = 1.0 - (1.0 - *held) * (1.0 - cover.min(1.0));
      }
   }
}

/// Adds `weight` for each pixel's share of the span `from..to`.
fn span(row: &mut [f32], from: f32, to: f32, weight: f32) {
   let (from, to) = (from.max(0.0), to.min(SIDE as f32));
   if to <= from {
      return;
   }
   let first = from.floor() as usize;
   let last = (to.ceil() as usize).min(SIDE);
   for x in first..last {
      let share = (to.min(x as f32 + 1.0) - from.max(x as f32)).max(0.0);
      row[x] += share * weight;
   }
}

/// The `viewBox` as `(x, y, width, height)`, 24 square when it has none.
fn view_box(svg: &str) -> (f32, f32, f32, f32) {
   attribute(svg, "viewBox")
      .and_then(|text| {
         let numbers = text
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|part| !part.is_empty())
            .map(str::parse::<f32>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
         match numbers[..] {
            [x, y, width, height] => Some((x, y, width, height)),
            _ => None,
         }
      })
      .unwrap_or((0.0, 0.0, 24.0, 24.0))
}

/// The value of `name="..."` (or single-quoted) in `tag`.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
   let mut from = 0;
   while let Some(found) = tag[from..].find(name) {
      let start = from + found;
      from = start + name.len();
      let before = tag[..start].chars().next_back();
      if before.is_some_and(|c| c.is_alphanumeric() || c == '-' || c == ':') {
         continue;
      }
      let rest = tag[from..].trim_start().strip_prefix('=')?.trim_start();
      let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
      let rest = &rest[1..];
      return rest.find(quote).map(|end| &rest[..end]);
   }
   None
}

/// Every `<path d="...">` in `svg`.
fn shapes(svg: &str) -> Vec<Shape> {
   let mut shapes = Vec::new();
   let mut rest = svg;
   while let Some(start) = rest.find("<path") {
      rest = &rest[start + 5..];
      let Some(end) = rest.find('>') else {
         break;
      };
      let tag = &rest[..end];
      rest = &rest[end..];
      if let Some(data) = attribute(tag, "d") {
         let outlines = outlines(data);
         if !outlines.is_empty() {
            shapes.push(Shape {
               outlines,
               even_odd: attribute(tag, "fill-rule") == Some("evenodd"),
            });
         }
      }
   }
   shapes
}

/// A reader of path data.
struct Reader<'a> {
   text: &'a [u8],
   at:   usize,
}

impl Reader<'_> {
   fn skip(&mut self) {
      while self.text.get(self.at).is_some_and(|b| b.is_ascii_whitespace() || *b == b',') {
         self.at += 1;
      }
   }

   /// Whether a number comes next, the way `M 1 2 3 4` goes on with `L`.
   fn more(&mut self) -> bool {
      self.skip();
      self
         .text
         .get(self.at)
         .is_some_and(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+' | b'.'))
   }

   fn command(&mut self) -> Option<u8> {
      self.skip();
      let byte = *self.text.get(self.at)?;
      byte.is_ascii_alphabetic().then(|| {
         self.at += 1;
         byte
      })
   }

   fn number(&mut self) -> Option<f32> {
      self.skip();
      let start = self.at;
      let digits = |reader: &mut Self| {
         while reader.text.get(reader.at).is_some_and(u8::is_ascii_digit) {
            reader.at += 1;
         }
      };
      if matches!(self.text.get(self.at), Some(b'-' | b'+')) {
         self.at += 1;
      }
      digits(self);
      if self.text.get(self.at) == Some(&b'.') {
         self.at += 1;
         digits(self);
      }
      if matches!(self.text.get(self.at), Some(b'e' | b'E')) {
         let mark = self.at;
         self.at += 1;
         if matches!(self.text.get(self.at), Some(b'-' | b'+')) {
            self.at += 1;
         }
         if self.text.get(self.at).is_some_and(u8::is_ascii_digit) {
            digits(self);
         } else {
            self.at = mark;
         }
      }
      std::str::from_utf8(&self.text[start..self.at]).ok()?.parse().ok()
   }

   /// An arc flag, one digit that may run into the number after it.
   fn flag(&mut self) -> Option<bool> {
      self.skip();
      let flag = match self.text.get(self.at)? {
         b'0' => false,
         b'1' => true,
         _ => return None,
      };
      self.at += 1;
      Some(flag)
   }

   fn point(&mut self) -> Option<Point> {
      Some((self.number()?, self.number()?))
   }
}

/// The outlines `data` draws, curves and arcs cut into short lines.
fn outlines(data: &str) -> Vec<Vec<Point>> {
   let mut reader = Reader {
      text: data.as_bytes(),
      at:   0,
   };
   let mut done: Vec<Vec<Point>> = Vec::new();
   let mut current: Vec<Point> = Vec::new();
   let mut at = (0.0_f32, 0.0_f32);
   let mut start = at;
   // The control point the next smooth curve reflects, and what kind it was.
   let mut cubic_control: Option<Point> = None;
   let mut quad_control: Option<Point> = None;
   let mut command = 0_u8;

   let finish = |current: &mut Vec<Point>, done: &mut Vec<Vec<Point>>| {
      if current.len() > 2 {
         done.push(std::mem::take(current));
      } else {
         current.clear();
      }
   };

   loop {
      reader.skip();
      if reader.at >= reader.text.len() {
         break;
      }
      if let Some(next) = reader.command() {
         command = next;
      } else if !reader.more() || command == 0 {
         break;
      }
      let relative = command.is_ascii_lowercase();
      let origin = if relative { at } else { (0.0, 0.0) };
      let abs = |(x, y): Point| (origin.0 + x, origin.1 + y);
      let mut cubic_next = None;
      let mut quad_next = None;
      match command.to_ascii_uppercase() {
         b'Z' => {
            finish(&mut current, &mut done);
            at = start;
            // Numbers after a close are no command.
            command = 0;
         },
         b'M' => {
            let Some(point) = reader.point() else {
               break;
            };
            finish(&mut current, &mut done);
            at = abs(point);
            start = at;
            current.push(at);
            // More pairs after a move are lines.
            command = if relative { b'l' } else { b'L' };
         },
         b'L' | b'H' | b'V' => {
            let to = match command.to_ascii_uppercase() {
               b'L' => reader.point().map(abs),
               b'H' => reader.number().map(|x| (origin.0 + x, at.1)),
               _ => reader.number().map(|y| (at.0, origin.1 + y)),
            };
            let Some(to) = to else {
               break;
            };
            if current.is_empty() {
               current.push(at);
            }
            current.push(to);
            at = to;
         },
         b'C' | b'S' => {
            let first = if command.to_ascii_uppercase() == b'C' {
               match reader.point() {
                  Some(point) => abs(point),
                  None => break,
               }
            } else {
               cubic_control.map_or(at, |(x, y)| (2.0 * at.0 - x, 2.0 * at.1 - y))
            };
            let (Some(second), Some(to)) = (reader.point().map(abs), reader.point().map(abs))
            else {
               break;
            };
            if current.is_empty() {
               current.push(at);
            }
            for step in 1..=CURVE_PIECES {
               let t = step as f32 / CURVE_PIECES as f32;
               let u = 1.0 - t;
               let blend = |a: f32, b: f32, c: f32, d: f32| {
                  u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
               };
               current.push((
                  blend(at.0, first.0, second.0, to.0),
                  blend(at.1, first.1, second.1, to.1),
               ));
            }
            cubic_next = Some(second);
            at = to;
         },
         b'Q' | b'T' => {
            let control = if command.to_ascii_uppercase() == b'Q' {
               match reader.point() {
                  Some(point) => abs(point),
                  None => break,
               }
            } else {
               quad_control.map_or(at, |(x, y)| (2.0 * at.0 - x, 2.0 * at.1 - y))
            };
            let Some(to) = reader.point().map(abs) else {
               break;
            };
            if current.is_empty() {
               current.push(at);
            }
            for step in 1..=CURVE_PIECES {
               let t = step as f32 / CURVE_PIECES as f32;
               let u = 1.0 - t;
               current.push((
                  u * u * at.0 + 2.0 * u * t * control.0 + t * t * to.0,
                  u * u * at.1 + 2.0 * u * t * control.1 + t * t * to.1,
               ));
            }
            quad_next = Some(control);
            at = to;
         },
         b'A' => {
            let (Some(rx), Some(ry), Some(turn)) = (reader.number(), reader.number(), reader.number())
            else {
               break;
            };
            let (Some(large), Some(sweep)) = (reader.flag(), reader.flag()) else {
               break;
            };
            let Some(to) = reader.point().map(abs) else {
               break;
            };
            if current.is_empty() {
               current.push(at);
            }
            arc(&mut current, at, (rx, ry), turn, large, sweep, to);
            at = to;
         },
         _ => break,
      }
      cubic_control = cubic_next;
      quad_control = quad_next;
   }
   finish(&mut current, &mut done);
   done
}

/// Appends the arc from `from` to `to`, SVG's endpoint form (F.6.5).
fn arc(
   out: &mut Vec<Point>,
   from: Point,
   radii: Point,
   degrees: f32,
   large: bool,
   sweep: bool,
   to: Point,
) {
   let (mut rx, mut ry) = (radii.0.abs(), radii.1.abs());
   if (from.0 - to.0).abs() < f32::EPSILON && (from.1 - to.1).abs() < f32::EPSILON {
      return;
   }
   if rx < f32::EPSILON || ry < f32::EPSILON {
      out.push(to);
      return;
   }
   let (sin, cos) = degrees.to_radians().sin_cos();
   let half = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
   let x1 = cos * half.0 + sin * half.1;
   let y1 = -sin * half.0 + cos * half.1;
   let scale = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
   if scale > 1.0 {
      let root = scale.sqrt();
      rx *= root;
      ry *= root;
   }
   let numerator = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
   let denominator = rx * rx * y1 * y1 + ry * ry * x1 * x1;
   let mut factor = (numerator / denominator).max(0.0).sqrt();
   if large == sweep {
      factor = -factor;
   }
   let cx1 = factor * rx * y1 / ry;
   let cy1 = -factor * ry * x1 / rx;
   let center = (
      cos * cx1 - sin * cy1 + (from.0 + to.0) / 2.0,
      sin * cx1 + cos * cy1 + (from.1 + to.1) / 2.0,
   );
   let angle = |ux: f32, uy: f32, vx: f32, vy: f32| {
      let dot = ux * vx + uy * vy;
      let length = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
      let mut value = (dot / length).clamp(-1.0, 1.0).acos();
      if ux * vy - uy * vx < 0.0 {
         value = -value;
      }
      value
   };
   let start = angle(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
   let mut sweep_angle = angle(
      (x1 - cx1) / rx,
      (y1 - cy1) / ry,
      (-x1 - cx1) / rx,
      (-y1 - cy1) / ry,
   );
   if !sweep && sweep_angle > 0.0 {
      sweep_angle -= std::f32::consts::TAU;
   } else if sweep && sweep_angle < 0.0 {
      sweep_angle += std::f32::consts::TAU;
   }
   let pieces = ((sweep_angle.abs() / std::f32::consts::FRAC_PI_2).ceil() as usize * ARC_PIECES).max(1);
   for step in 1..=pieces {
      let theta = start + sweep_angle * step as f32 / pieces as f32;
      let (sin_t, cos_t) = theta.sin_cos();
      out.push((
         cos * rx * cos_t - sin * ry * sin_t + center.0,
         sin * rx * cos_t + cos * ry * sin_t + center.1,
      ));
   }
   // Land exactly on the end point.
   if let Some(last) = out.last_mut() {
      *last = to;
   }
}

// ---------------------------------------------------------------------------
// PNG
// ---------------------------------------------------------------------------

/// `rgba` (`SIDE` square) as a PNG, its pixel data in stored deflate blocks.
fn png(rgba: &[u8]) -> Vec<u8> {
   let mut raw = Vec::with_capacity(rgba.len() + SIDE);
   for row in rgba.chunks(SIDE * 4) {
      raw.push(0);
      raw.extend_from_slice(row);
   }
   let mut zlib = vec![0x78, 0x01];
   let blocks = raw.chunks(65_535).collect::<Vec<_>>();
   for (index, block) in blocks.iter().enumerate() {
      zlib.push(u8::from(index + 1 == blocks.len()));
      let length = u16::try_from(block.len()).unwrap_or(u16::MAX);
      zlib.extend_from_slice(&length.to_le_bytes());
      zlib.extend_from_slice(&(!length).to_le_bytes());
      zlib.extend_from_slice(block);
   }
   zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

   let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
   let mut header = Vec::with_capacity(13);
   header.extend_from_slice(&(SIDE as u32).to_be_bytes());
   header.extend_from_slice(&(SIDE as u32).to_be_bytes());
   // 8 bits, RGBA, no interlace.
   header.extend_from_slice(&[8, 6, 0, 0, 0]);
   chunk(&mut out, b"IHDR", &header);
   chunk(&mut out, b"IDAT", &zlib);
   chunk(&mut out, b"IEND", &[]);
   out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
   out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
   let mut hasher = crc32fast::Hasher::new();
   hasher.update(kind);
   hasher.update(data);
   out.extend_from_slice(kind);
   out.extend_from_slice(data);
   out.extend_from_slice(&hasher.finalize().to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
   let (mut a, mut b) = (1_u32, 0_u32);
   for &byte in data {
      a = (a + u32::from(byte)) % 65_521;
      b = (b + a) % 65_521;
   }
   (b << 16) | a
}

#[cfg(test)]
mod tests {
   use super::*;

   const SQUARE: &str = r#"<svg viewBox="0 0 10 10"><path d="M2 2h6v6H2z"/></svg>"#;

   fn alpha_at(rgba: &[u8], x: usize, y: usize) -> u8 {
      rgba[(y * SIDE + x) * 4 + 3]
   }

   #[test]
   fn a_square_is_painted_inside_its_bounds() {
      let rgba = paint(SQUARE, 0xff23_a55a).unwrap();
      assert_eq!(alpha_at(&rgba, SIDE / 2, SIDE / 2), 255);
      assert_eq!(&rgba[((SIDE / 2) * SIDE + SIDE / 2) * 4..][..3], &[0x23, 0xa5, 0x5a]);
      assert_eq!(alpha_at(&rgba, 2, 2), 0);
      assert_eq!(alpha_at(&rgba, SIDE - 3, SIDE - 3), 0);
   }

   #[test]
   fn holes_stay_empty_with_opposite_windings() {
      // An outer square and an inner one drawn the other way round.
      let svg = r#"<svg viewBox="0 0 10 10"><path d="M0 0h10v10H0zM3 3v4h4V3z"/></svg>"#;
      let rgba = paint(svg, 0xffff_ffff).unwrap();
      assert_eq!(alpha_at(&rgba, SIDE / 2, SIDE / 2), 0);
      assert_eq!(alpha_at(&rgba, 12, SIDE / 2), 255);
   }

   #[test]
   fn the_platform_icons_paint_something() {
      for path in [
         // Desktop, relative lines and curves.
         "M4 2.5c-1.103 0-2 .897-2 2v11c0 1.104.897 2 2 2h7v2H7v2h10v-2h-4v-2h7c1.103 0 2-.896 2-2v-11c0-1.103-.897-2-2-2H4Zm16 2v9H4v-9h16Z",
         // Web, with arcs-free smooth curves.
         "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2Z",
         // VR, with arcs.
         "M8.46 8.64a1 1 0 0 1 1 1c0 .44-.3.8-.72.92l-.11.07c-.08.06-.2.19-.2.41a.99.99 0 0 1-.98.86h-.06a1 1 0 0 1-.94-1.05l.02-.32c.05-1.06.92-1.9 1.99-1.9Z",
      ] {
         let svg = format!(r#"<svg viewBox="0 0 24 24"><path d="{path}"/></svg>"#);
         let rgba = paint(&svg, 0xffff_ffff).unwrap();
         let filled = rgba.chunks(4).filter(|px| px[3] > 0).count();
         assert!(filled > 100, "{path}");
      }
   }

   #[test]
   fn a_circle_from_arcs_covers_its_area() {
      let svg = r#"<svg viewBox="0 0 20 20"><path d="M10 2a8 8 0 1 0 0 16a8 8 0 1 0 0-16z"/></svg>"#;
      let rgba = paint(svg, 0xffff_ffff).unwrap();
      let area = rgba.chunks(4).map(|px| f32::from(px[3]) / 255.0).sum::<f32>();
      let radius = 8.0 * (SIDE as f32 * (1.0 - 2.0 * MARGIN)) / 20.0;
      let expected = std::f32::consts::PI * radius * radius;
      assert!((area - expected).abs() / expected < 0.02, "{area} vs {expected}");
      assert_eq!(alpha_at(&rgba, SIDE / 2, SIDE / 2), 255);
   }

   #[test]
   fn the_view_box_moves_and_scales() {
      assert_eq!(view_box(r#"<svg viewBox="0 4 24 16">"#), (0.0, 4.0, 24.0, 16.0));
      assert_eq!(view_box("<svg>"), (0.0, 0.0, 24.0, 24.0));
      // Flags may run into the numbers after them.
      let compact = outlines("M0 0a1 1 0 0120 0z");
      assert_eq!(compact.len(), 1);
      assert!((compact[0].last().unwrap().0 - 20.0).abs() < 1.0);
   }

   #[test]
   fn a_png_has_valid_framing() {
      let rgba = paint(SQUARE, 0xff80_848e).unwrap();
      let bytes = png(&rgba);
      assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
      assert_eq!(&bytes[12..16], b"IHDR");
      assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), SIDE as u32);
      assert_eq!(&bytes[bytes.len() - 8..bytes.len() - 4], b"IEND");
      // Stored blocks decode back to the rows.
      let idat_len = u32::from_be_bytes(bytes[33..37].try_into().unwrap()) as usize;
      let zlib = &bytes[41..41 + idat_len];
      let mut raw = Vec::new();
      let mut at = 2;
      loop {
         let last = zlib[at] == 1;
         let len = usize::from(u16::from_le_bytes([zlib[at + 1], zlib[at + 2]]));
         raw.extend_from_slice(&zlib[at + 5..at + 5 + len]);
         at += 5 + len;
         if last {
            break;
         }
      }
      assert_eq!(raw.len(), SIDE * (SIDE * 4 + 1));
      assert_eq!(&raw[1..SIDE * 4 + 1], &rgba[..SIDE * 4]);
      assert_eq!(zlib[at..], adler32(&raw).to_be_bytes());
   }

   #[test]
   fn pictures_are_served_on_loopback() {
      let token = register(SQUARE, 0xff23_a55a).unwrap();
      assert_eq!(register(SQUARE, 0xff23_a55a).as_deref(), Some(token.as_str()));
      assert_ne!(register(SQUARE, 0xfff2_3f43).unwrap(), token);
      let url = url_for(&token).unwrap();
      let rest = url.strip_prefix("http://127.0.0.1:").unwrap();
      let (port, path) = rest.split_once('/').unwrap();
      let mut stream = TcpStream::connect(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
      write!(stream, "GET /{path} HTTP/1.1\r\nhost: 127.0.0.1\r\n\r\n").unwrap();
      let mut reply = Vec::new();
      stream.read_to_end(&mut reply).unwrap();
      assert!(reply.starts_with(b"HTTP/1.1 200 OK"));
      assert!(reply.windows(8).any(|w| w == b"\x89PNG\r\n\x1a\n"));

      let mut missing = TcpStream::connect(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
      write!(missing, "GET /b/0000000000000000.png HTTP/1.1\r\n\r\n").unwrap();
      let mut reply = Vec::new();
      missing.read_to_end(&mut reply).unwrap();
      assert!(reply.starts_with(b"HTTP/1.1 404"));
      assert!(url_for("0000000000000000").is_none());
   }
}
