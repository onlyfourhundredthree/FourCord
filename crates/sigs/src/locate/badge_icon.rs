//! The profile badge icon's address, which Discord builds as
//!
//! ```text
//! format!("{}/badge-icons/{}.png", cdn.trim_end_matches('/'), icon)
//! ```
//!
//! in a small function of its own, `(out: &mut String, cdn: &String, icon:
//! &str) -> &mut String`. FourCord's own badges call it with a CDN of its own,
//! so their icons come from the FourCord site, and the `String` it returns is
//! still built by Discord's allocator.

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Op,
   },
};

/// The builder is around 0x68 bytes on Windows 2.0.101321. A larger
/// function holding the literal has it inlined, which can't be called alone.
const MAX_SIZE: usize = 0x180;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BadgeIconUrl {
   /// The builder's entry.
   pub func:     usize,
   /// Where the CDN base's pointer sits in the `String` the second argument
   /// points at.
   pub base_ptr: usize,
   /// Where its length sits.
   pub base_len: usize,
}

/// Finds the builder from the `/badge-icons/` literal it loads, and the base
/// string's fields from the two words it reads off its second argument before
/// its first call.
pub fn badge_icon_url(ix: &Index<'_>) -> Found<BadgeIconUrl> {
   if !matches!(ix.isa, Isa::X86_64 { .. }) {
      return Err("the badge icon hook is only written for x86-64".to_owned());
   }
   let func = ix.literal(b"/badge-icons/").one("badge icon url")?;
   let size = func.end.saturating_sub(func.start);
   if size > MAX_SIZE {
      return Err(format!(
         "the badge icon url at {:#x} is {size:#x} bytes, so the builder is inlined",
         func.start
      ));
   }
   let cdn = ix.isa.slot_arg(0).ok_or("no first argument register")?;
   let (to_ptr, to_len) = (
      ix.isa.arg(0).ok_or("no first argument register")?,
      ix.isa.arg(1).ok_or("no second argument register")?,
   );
   let (mut base_ptr, mut base_len) = (None, None);
   for step in func.steps() {
      if matches!(step.op, Op::Call(_) | Op::Ret) {
         break;
      }
      if let Op::Load {
         reg,
         base,
         offset,
         size: 8,
      } = step.op
         && base == cdn
         && let Ok(offset) = usize::try_from(offset)
      {
         // The base goes to `trim_end_matches` as its first two arguments.
         if reg == to_ptr {
            base_ptr = Some(offset);
         } else if reg == to_len {
            base_len = Some(offset);
         }
      }
      if step.writes & 1 << cdn != 0 {
         break;
      }
   }
   match (base_ptr, base_len) {
      (Some(base_ptr), Some(base_len)) if base_ptr != base_len && base_ptr.max(base_len) < 0x40 => {
         Ok(BadgeIconUrl {
            func: func.start,
            base_ptr,
            base_len,
         })
      },
      found => Err(format!(
         "the badge icon url at {:#x} reads its CDN base as {found:x?}",
         func.start
      )),
   }
}
