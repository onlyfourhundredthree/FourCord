//! Where a chat user mention's text color goes, for role colors on mentions
//! (`phoenix.ui.addTextRecolor` on `user-mention:<id>`).
//!
//! Message markdown is cut into spans, 0xA8-byte values built by one
//! constructor from `{ text: SharedString, style }`, whose style keeps the text
//! color as an `Option<Hsla>` (a `u32` tag, then four `f32`s): the style's
//! builder sets it only when the run's color differs from the one inherited,
//! through `Hsla`'s `PartialEq`. A user mention's span then goes through a
//! builder `fn(out: &mut Span, span: Span, user: u64) -> out` that boxes the
//! user id in an `Rc` closure formatting `user-mention:{id}`, the span's lazy
//! element ID, which GPUI never pushes while the text paints. The runtime hooks
//! that builder and writes the mention's color into the span it returns.
//!
//! The markdown renderer is generic, so a build has one builder per copy of it
//! (8 on 102170, 2 on 102213), each with its closure's own vtable. Each one is
//! found from the `user-mention:` literal its closure formats, through the
//! vtable's `call_mut` and `call` slots, and checked to take the user in `r8`,
//! store it in the `Rc` and copy out a span as big as the constructor's.
//! Win64 only: the argument registers are read as Windows passes them.

use iced_x86::{
   Decoder,
   DecoderOptions,
   Instruction,
   Mnemonic,
   OpKind,
   Register,
};
use phoenix_hook::pattern::Pattern;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
   },
};

/// The text the mention closure formats before the id.
const MENTION: &[u8] = b"user-mention:";
/// `Fn` closure vtables: `[drop, size, align, call_once, call_mut, call]`.
const CALL_MUT: usize = 0x20;
const CALL: usize = 0x28;
/// The closure keeps the user id alone.
const ENV_SIZE: usize = 8;
/// The span constructor ends with `mov rax, 0xFF00000000000000; mov
/// [out+0xA0], rax`, the span's last field, which no other function stores.
const SPAN_TAIL: Pattern = Pattern::new("48 B8 00 00 00 00 00 00 00 FF 48 89 ?? A0 00 00 00");
/// Where the constructor's argument keeps the style's text color: after the
/// 0x18-byte `SharedString`, at the style's +8 (`Some` tag, then `h, s, l`;
/// `a` 0x10 bytes on).
const SOURCE_COLOR: i64 = 0x20;
const SOURCE_ALPHA: i64 = 0x30;
/// Openings are short: the argument copies come within this many instructions.
const OPENING: usize = 16;

/// The mention builders and where the span keeps its text color.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MentionColor {
   /// Each `fn(out: &mut Span, span: Span, user: u64) -> out`, by address.
   pub builders:  Vec<usize>,
   /// The span's size, which each builder copies out.
   pub span_size: usize,
   /// The span's text color, an `Option<Hsla>`: a `u32` tag (1 for `Some`)
   /// then `h, s, l, a` as `f32`s.
   pub color:     usize,
}

pub fn mention_color(ix: &Index<'_>) -> Found<MentionColor> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("Win64 only".to_owned());
   }
   let mut builders = Vec::new();
   let mut shapes = Vec::new();
   let formats = ix.literal(MENTION);
   if formats.is_empty() {
      return Err("nothing loads \"user-mention:\"".to_owned());
   }
   for format in formats.iter() {
      for vtable in vtables(ix, format.start) {
         for builder in ix.funcs(ix.loads_of(vtable..vtable + 1).into_iter().map(|(site, _)| site)).iter() {
            if let Some(shape) = builder_shape(ix, builder) {
               builders.push(builder.start);
               shapes.push(shape);
            }
         }
      }
   }
   builders.sort_unstable();
   builders.dedup();
   let Some(&(span_size, extras)) = shapes.first() else {
      return Err("no closure formatting \"user-mention:\" is built by a span builder".to_owned());
   };
   if shapes.iter().any(|&shape| shape != (span_size, extras)) {
      return Err(format!("the mention builders disagree on the span: {shapes:x?}"));
   }
   let color = span_color(ix, span_size, extras)?;
   for &builder in &builders {
      crate::locate::entry_hookable(ix, builder)?;
   }
   Ok(MentionColor {
      builders,
      span_size,
      color,
   })
}

/// The vtables holding `format` as both `call_mut` and `call`, for a closure
/// of [`ENV_SIZE`] bytes.
fn vtables(ix: &Index<'_>, format: usize) -> Vec<usize> {
   let image = ix.image;
   let mut found = image
      .pointers_to(format)
      .into_iter()
      .filter_map(|slot| slot.checked_sub(CALL_MUT))
      .filter(|&vtable| {
         image.read_usize(vtable + CALL) == Some(format)
            && image.read_usize(vtable + 8) == Some(ENV_SIZE)
            && image.read_usize(vtable + 16) == Some(ENV_SIZE)
      })
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   found
}

fn decode(ix: &Index<'_>, func: &Func<'_>) -> Option<Vec<Instruction>> {
   let bytes = ix.image.read(func.start, func.size())?;
   Some(Decoder::with_ip(64, bytes, func.start as u64, DecoderOptions::NONE).into_iter().collect())
}

/// The register `from` is copied to in the opening, by `mov reg, from`.
fn saved(code: &[Instruction], from: Register) -> Option<Register> {
   code.iter().take(OPENING).find_map(|insn| {
      (insn.mnemonic() == Mnemonic::Mov
         && insn.op_count() == 2
         && insn.op0_kind() == OpKind::Register
         && insn.op1_kind() == OpKind::Register
         && insn.op1_register() == from)
         .then(|| insn.op0_register())
   })
}

/// The moves that copy a register to memory.
const MOVES: [Mnemonic; 5] = [
   Mnemonic::Mov,
   Mnemonic::Movups,
   Mnemonic::Movaps,
   Mnemonic::Movdqu,
   Mnemonic::Movdqa,
];

/// `mov [base+disp], value` (or a vector move) with a register value.
fn stores(insn: &Instruction, value: Register) -> Option<(Register, i64)> {
   (MOVES.contains(&insn.mnemonic())
      && insn.op0_kind() == OpKind::Memory
      && insn.op1_kind() == OpKind::Register
      && insn.op1_register() == value
      && insn.memory_index() == Register::None)
      .then(|| (insn.memory_base(), insn.memory_displacement64().cast_signed()))
}

/// `(span size, extras offset)` when `func` is a mention builder: it keeps the
/// user (`r8`) in the `Rc` it allocates, at `+0x10` past the counts, reads the
/// span's boxed extras off the moved-in span (`rdx`), and copies the span out
/// to `rcx` with a constant size.
fn builder_shape(ix: &Index<'_>, func: &Func<'_>) -> Option<(usize, usize)> {
   const RC_VALUE: i64 = 0x10;
   let code = decode(ix, func)?;
   let user = saved(&code, Register::R8)?;
   let span = saved(&code, Register::RDX)?;
   let out = saved(&code, Register::RCX)?;
   if !code.iter().any(|insn| stores(insn, user).is_some_and(|(_, at)| at == RC_VALUE)) {
      return None;
   }
   // `mov reg, [span+extras]`, the first read off the span.
   let extras = code.iter().find_map(|insn| {
      (insn.mnemonic() == Mnemonic::Mov
         && insn.op0_kind() == OpKind::Register
         && insn.op1_kind() == OpKind::Memory
         && insn.memory_base() == span
         && insn.memory_index() == Register::None)
         .then(|| usize::try_from(insn.memory_displacement64()).ok())
         .flatten()
   })?;
   // `mov r8d, size; mov rcx, out; ...; call`, the copy out.
   let mut sizes = code.iter().enumerate().filter_map(|(at, insn)| {
      let sized = insn.mnemonic() == Mnemonic::Mov
         && insn.op0_kind() == OpKind::Register
         && insn.op0_register() == Register::R8D
         && insn.op1_kind() == OpKind::Immediate32;
      if !sized {
         return None;
      }
      let rest = code.get(at + 1..(at + 4).min(code.len()))?;
      let call = rest.iter().position(|next| next.mnemonic() == Mnemonic::Call)?;
      rest[..call]
         .iter()
         .any(|next| {
            next.mnemonic() == Mnemonic::Mov
               && next.op0_kind() == OpKind::Register
               && next.op0_register() == Register::RCX
               && next.op1_kind() == OpKind::Register
               && next.op1_register() == out
         })
         .then(|| usize::try_from(insn.immediate32()).ok())
         .flatten()
   });
   let size = sizes.next()?;
   (sizes.all(|other| other == size) && extras < size).then_some((size, extras))
}

/// Where the span keeps its text color, from the constructor's copy of the
/// style's: the 16 bytes at the argument's [`SOURCE_COLOR`] land at `color`
/// and its alpha's 4 at `color + 0x10`. The same constructor clears the boxed
/// extras the builders read and stores the span's last 8 bytes.
fn span_color(ix: &Index<'_>, span_size: usize, extras: usize) -> Found<usize> {
   let sites = ix.image.scan(SPAN_TAIL);
   let site = crate::one("the span constructor's tail store", &sites)?;
   let ctor = ix.function(site).ok_or("the span tail store is in no function")?;
   let code = decode(ix, &ctor).ok_or("the span constructor does not read")?;
   let (Some(source), Some(out)) = (saved(&code, Register::RDX), saved(&code, Register::RCX)) else {
      return Err(format!("{ctor:?} does not keep its arguments"));
   };
   let tail = code
      .iter()
      .find(|insn| insn.ip() as usize == site + 10)
      .and_then(|insn| stores(insn, Register::RAX))
      .filter(|&(base, _)| base == out)
      .map(|(_, at)| at);
   if tail.and_then(|at| usize::try_from(at + 8).ok()) != Some(span_size) {
      return Err(format!(
        "{ctor:?} ends its span at {tail:x?} + 8, the mention builders copy {span_size:#x} bytes"
      ));
   }
   let clears_extras = code.iter().any(|insn| {
      insn.mnemonic() == Mnemonic::Mov
         && insn.op0_kind() == OpKind::Memory
         && insn.memory_base() == out
         && usize::try_from(insn.memory_displacement64()).ok() == Some(extras)
         && matches!(insn.op1_kind(), OpKind::Immediate32to64)
         && insn.immediate(1) == 0
   });
   if !clears_extras {
      return Err(format!("{ctor:?} does not clear the span's extras at +{extras:#x}"));
   }
   // `load tmp, [source+from]` then `store [out+to], tmp`, as `(to)`.
   let copied = |from: i64, mnemonics: &[Mnemonic]| -> Vec<i64> {
      code
         .windows(2)
         .filter_map(|pair| {
            let [load, store] = pair else {
               return None;
            };
            let loads = mnemonics.contains(&load.mnemonic())
               && load.op0_kind() == OpKind::Register
               && load.op1_kind() == OpKind::Memory
               && load.memory_base() == source
               && load.memory_index() == Register::None
               && load.memory_displacement64().cast_signed() == from;
            (loads && mnemonics.contains(&store.mnemonic()))
               .then(|| stores(store, load.op0_register()))
               .flatten()
               .filter(|&(base, _)| base == out)
               .map(|(_, at)| at)
         })
         .collect()
   };
   let colors = copied(SOURCE_COLOR, &MOVES[1..]);
   let [color] = colors[..] else {
      return Err(format!("{ctor:?} copies the style's color {} times", colors.len()));
   };
   let alphas = copied(SOURCE_ALPHA, &[Mnemonic::Mov]);
   if alphas != [color + 0x10] {
      return Err(format!(
         "{ctor:?} copies the color to +{color:#x} but its alpha to {alphas:x?}"
      ));
   }
   let color = usize::try_from(color).map_err(|_| format!("{ctor:?} copies the color below the span"))?;
   // The tag, then four floats, inside the span and clear of its extras.
   if color + 20 > span_size || (extras < color + 20 && color < extras + 8) {
      return Err(format!("a color at +{color:#x} does not fit the span"));
   }
   Ok(color)
}
