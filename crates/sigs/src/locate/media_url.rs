//! The function building the media proxy URL a chat image loads, for
//! `phoenix.ui.fixImageQuality`.
//!
//! libdiscord's `media` crate turns an attachment's URL, its dimensions and
//! the box it is drawn in into `...?format=webp&quality=lossless&width=..&
//! height=..`. Its arguments, Windows x86-64 convention, are the return slot,
//! the URL's pointer and length, a pointer to the attachment's own dimensions
//! (`Option<(u32, u32)>`: a 4-byte tag, then width and height), and on the
//! stack a pointer to the box (`f64` width, `f64` height, two flag bytes), the
//! scale as an `f32`, and flags. It draws the attachment at `fit(own size,
//! box) * scale` and leaves `width` and `height` out when that is the size the
//! attachment has.
//!
//! No other function loads both `quality=lossless` and the `animated` key that
//! the builder writes as an 8-byte immediate (`animated=true`), on the Windows
//! builds from 2.0.101505 on. 2.0.101321 predates this builder.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
   },
};

/// `"animated"`, the first word of `animated=true`.
const ANIMATED: u64 = 0x6465_7461_6D69_6E61;

/// Whether the builder's argument layout is known on this target.
#[must_use]
pub const fn builder_target(isa: Isa, format: phoenix_hook::image::Format) -> bool {
   matches!(
      (isa, format),
      (Isa::X86_64 { win64: true }, phoenix_hook::image::Format::Pe)
   )
}

/// The URL builder's entry.
pub fn url_builder(ix: &Index<'_>) -> Found<usize> {
   ix.literal(b"quality=lossless")
      .filter(|func| {
         func
            .flat_steps()
            .iter()
            .any(|step| matches!(step.op, Op::Imm { value: ANIMATED, .. }))
      })
      .one("media URL builder")
      .map(|func| func.start)
}
