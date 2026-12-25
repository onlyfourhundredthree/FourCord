//! Where a voice user's name gets its text color, for role colors on the users
//! under a voice channel (`phoenix.ui.addTextRecolor` on `user-mention:<id>`).
//!
//! Every voice user's name, in a sidebar voice channel's rows and its lazily
//! built member element, comes from one renderer `fn(out, user: u64, guild:
//! Option<u64>, label, _, colored: bool, color: u32, participant, cx) -> out`
//! (102170 `0x144b6063e`), its guild an `Option` split over `r8` and `r9`. It
//! names its parts `("voice-user-name", user)` and `("vu-tag", user)`, and only
//! when `colored` is set gives the box holding the name
//! `text_color(rgba(color))`: the setter byte-swaps the `0xRRGGBBAA` into
//! GPUI's `Rgba` and stores it, tagged `Some`, as the style's text color, which
//! the name inherits. The runtime hooks the renderer and calls it with the flag
//! set and the user's color.
//!
//! Found from the `vu-tag` literal, then checked to keep the user from `rdx`
//! as the number of both IDs, to test a stack argument before loading another
//! as the `u32` it hands the setter, and to read no argument past [`ARGS`],
//! all the runtime forwards. Stack arguments are told apart by the frame the
//! opening's `push`es, `sub rsp` and `lea rbp` build. Win64 only: the
//! arguments are read as Windows passes them.

use iced_x86::{
   Decoder,
   DecoderOptions,
   Instruction,
   Mnemonic,
   OpKind,
   Register,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
   },
};

/// The name's ID, `("voice-user-name", user)`.
const NAME: &[u8] = b"voice-user-name";
/// The user's guild tag's ID, `("vu-tag", user)`.
const TAG: &[u8] = b"vu-tag";
/// The most arguments the runtime's detour forwards, `out` first.
pub const ARGS: usize = 10;
/// Win64 passes the fifth argument and the ones after it on the stack.
const FIRST_STACK: usize = 5;
/// Openings are short: the frame is built within this many instructions.
const OPENING: usize = 16;
/// An ID's fields are stored within this many instructions of its name's
/// load.
const NEAR: usize = 6;
/// The color is loaded and handed to the setter within this many
/// instructions of the flag's test.
const TEST_REACH: usize = 12;

/// The renderer and the arguments that color its name.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceColor {
   /// `fn(out, user, ..) -> out`, by address, taking at most [`ARGS`]
   /// arguments.
   pub render:     usize,
   /// The `bool` argument that gives the name a color of its own, counted
   /// from 1 for `out`.
   pub flag:       usize,
   /// The `u32` argument holding that color as `0xRRGGBBAA`.
   pub color:      usize,
   /// `text_color(out, div, rgba: u32) -> out`, the setter the color goes to.
   pub setter:     usize,
   /// Where the setter stores it: `StyleRefinement`'s `text.color`.
   pub text_color: usize,
}

pub fn voice_color(ix: &Index<'_>) -> Found<VoiceColor> {
   if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
      return Err("Win64 only".to_owned());
   }
   let loaders = ix.literal(TAG);
   if loaders.is_empty() {
      return Err("nothing loads \"vu-tag\"".to_owned());
   }
   let shapes = loaders
      .iter()
      .filter_map(|func| renderer_shape(ix, func).map(|shape| (func.start, shape)))
      .collect::<Vec<_>>();
   let (render, shape) = crate::one("the voice user name renderer", &shapes)?;
   if shape.most > ARGS {
      return Err(format!(
         "{render:#x} reads argument {}, past the {ARGS} the detour forwards",
         shape.most
      ));
   }
   let fields = super::gpui_layout::style_fields(ix)?;
   let text_color = *fields
      .get("text.color")
      .ok_or("StyleRefinement Debug has no text.color")?;
   let setter = ix.func(shape.setter)?;
   let setter_code = decode(ix, &setter).ok_or("the color setter does not read")?;
   let Some(conversion) = sets_text_color(&setter_code, text_color) else {
      return Err(format!(
         "{:#x} does not store its u32 as the style's text color at +{text_color:#x}",
         setter.start
      ));
   };
   if !swaps_bytes(ix, conversion) {
      return Err(format!(
         "{conversion:#x}, the setter's conversion, does not byte-swap a 0xRRGGBBAA"
      ));
   }
   crate::locate::entry_hookable(ix, render)?;
   Ok(VoiceColor {
      render,
      flag: shape.flag,
      color: shape.color,
      setter: setter.start,
      text_color,
   })
}

/// What [`renderer_shape`] reads off a renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
   flag:   usize,
   color:  usize,
   setter: usize,
   /// The last argument it reads, counted from 1.
   most:   usize,
}

fn decode(ix: &Index<'_>, func: &Func<'_>) -> Option<Vec<Instruction>> {
   let bytes = ix.image.read(func.start, func.size())?;
   Some(decode_at(bytes, func.start))
}

fn decode_at(bytes: &[u8], ip: usize) -> Vec<Instruction> {
   Decoder::with_ip(64, bytes, ip as u64, DecoderOptions::NONE)
      .into_iter()
      .collect()
}

/// The renderer's shape, when `func` keeps the user (`rdx`) as the number of
/// both IDs and colors its name from two stack arguments.
fn renderer_shape(ix: &Index<'_>, func: &Func<'_>) -> Option<Shape> {
   let code = decode(ix, func)?;
   let user = saved(&code, Register::RDX)?;
   let literal = |text: &'static [u8]| move |at: usize| ix.image.read(at, text.len()) == Some(text);
   (names_user(&code, user, NAME.len(), literal(NAME)) && names_user(&code, user, TAG.len(), literal(TAG)))
      .then(|| shape_of(&code))
      .flatten()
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

/// Where the frame puts stack argument `n` (counted from 1) past `rbp`: the
/// `bias` in `8 * n + bias`, from the opening's `push`es, `sub rsp, size` and
/// `lea rbp, [rsp+k]`. The return address sits at the entry's `rsp`, the
/// fifth argument 0x28 bytes above it.
fn frame(code: &[Instruction]) -> Option<i64> {
   let mut pushes = 0_i64;
   let mut opening = code.iter().take(OPENING);
   let size = loop {
      let insn = opening.next()?;
      match insn.mnemonic() {
         Mnemonic::Push if insn.op0_kind() == OpKind::Register => pushes += 1,
         Mnemonic::Sub
            if insn.op0_kind() == OpKind::Register
               && insn.op0_register() == Register::RSP
               && matches!(insn.op1_kind(), OpKind::Immediate32to64 | OpKind::Immediate8to64) =>
         {
            break insn.immediate(1).cast_signed();
         },
         _ => return None,
      }
   };
   let lea = opening.next()?;
   let points = lea.mnemonic() == Mnemonic::Lea
      && lea.op0_register() == Register::RBP
      && lea.memory_base() == Register::RSP
      && lea.memory_index() == Register::None;
   points.then(|| 8 * pushes + size - lea.memory_displacement64().cast_signed())
}

/// The stack argument `[rbp+disp]` is, counted from 1, under the frame's
/// `bias`.
fn stack_arg(bias: i64, disp: i64) -> Option<usize> {
   let from = disp.checked_sub(bias)?;
   let n = usize::try_from(from / 8).ok()?;
   (from % 8 == 0 && n >= FIRST_STACK).then_some(n)
}

/// Whether the code builds an ID `(name, user)`: a `lea` of a literal
/// `is_name` accepts, then within [`NEAR`] instructions the `len` stored
/// 8 bytes below the user, both off one base.
fn names_user(
   code: &[Instruction],
   user: Register,
   len: usize,
   is_name: impl Fn(usize) -> bool,
) -> bool {
   code.iter().enumerate().any(|(at, insn)| {
      let loads = insn.mnemonic() == Mnemonic::Lea
         && insn.is_ip_rel_memory_operand()
         && usize::try_from(insn.ip_rel_memory_address()).is_ok_and(&is_name);
      if !loads {
         return false;
      }
      let near = &code[at + 1..(at + 1 + NEAR).min(code.len())];
      near.iter().any(|count| {
         let Some((base, disp)) = stored(count) else {
            return false;
         };
         let counts = matches!(count.op1_kind(), OpKind::Immediate32to64 | OpKind::Immediate32)
            && usize::try_from(count.immediate(1)).ok() == Some(len);
         counts
            && near.iter().any(|keep| {
               keep.op1_kind() == OpKind::Register
                  && keep.op1_register() == user
                  && stored(keep) == Some((base, disp + 8))
            })
      })
   })
}

/// `mov [base+disp], ..` with no index, off anything but `rip`.
fn stored(insn: &Instruction) -> Option<(Register, i64)> {
   (insn.mnemonic() == Mnemonic::Mov
      && insn.op0_kind() == OpKind::Memory
      && insn.memory_index() == Register::None
      && !matches!(insn.memory_base(), Register::RIP | Register::None))
      .then(|| (insn.memory_base(), insn.memory_displacement64().cast_signed()))
}

/// The flag, color and setter of `cmp byte [rbp+flag], 0; je ..; mov r8d,
/// [rbp+color]; ..; call setter`, both stack arguments, and the last argument
/// the code reads.
fn shape_of(code: &[Instruction]) -> Option<Shape> {
   let bias = frame(code)?;
   let arg = |insn: &Instruction| {
      (insn.memory_base() == Register::RBP && insn.memory_index() == Register::None)
         .then(|| stack_arg(bias, insn.memory_displacement64().cast_signed()))
         .flatten()
   };
   let mut found = Vec::new();
   for (at, test) in code.iter().enumerate() {
      let tests = test.mnemonic() == Mnemonic::Cmp
         && test.op0_kind() == OpKind::Memory
         && test.memory_size().size() == 1
         && test.op1_kind() == OpKind::Immediate8
         && test.immediate(1) == 0;
      let Some(flag) = tests.then(|| arg(test)).flatten() else {
         continue;
      };
      if code.get(at + 1).map(Instruction::mnemonic) != Some(Mnemonic::Je) {
         continue;
      }
      let after = &code[at + 2..(at + 2 + TEST_REACH).min(code.len())];
      let Some(load) = after.iter().position(|insn| {
         insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Register
            && insn.op0_register() == Register::R8D
            && insn.op1_kind() == OpKind::Memory
      }) else {
         continue;
      };
      let Some(color) = arg(&after[load]) else {
         continue;
      };
      // The first call after the load takes it, `r8d` still the color.
      let setter = after[load + 1..].iter().find_map(|insn| {
         if insn.is_call_near() {
            return Some(Some(insn.near_branch_target()));
         }
         let clobbers = insn.op0_kind() == OpKind::Register
            && matches!(insn.op0_register(), Register::R8 | Register::R8D | Register::R8W | Register::R8L);
         clobbers.then_some(None)
      });
      if let Some(Some(setter)) = setter
         && let Ok(setter) = usize::try_from(setter)
      {
         found.push((flag, color, setter));
      }
   }
   found.sort_unstable();
   found.dedup();
   let [(flag, color, setter)] = found[..] else {
      return None;
   };
   let most = code
      .iter()
      .filter(|insn| (0..insn.op_count()).any(|op| insn.op_kind(op) == OpKind::Memory))
      .filter_map(arg)
      .max()?;
   Some(Shape {
      flag,
      color,
      setter,
      most,
   })
}

/// The conversion the setter hands its `u32` (`r8d`) to, when it then stores
/// `Some` and the 16 converted bytes at the style's `text_color`: `mov dword
/// [rax+text_color], 1` and, within 3 instructions, `movups
/// [rax+text_color+4], xmm`.
fn sets_text_color(code: &[Instruction], text_color: usize) -> Option<usize> {
   let rgba = saved(code, Register::R8D)?;
   let conversion = code.windows(3).find_map(|run| {
      let passes = run[0].mnemonic() == Mnemonic::Mov
         && run[0].op0_kind() == OpKind::Register
         && run[0].op0_register() == Register::EDX
         && run[0].op1_kind() == OpKind::Register
         && run[0].op1_register() == rgba;
      let call = run[1..].iter().find(|insn| insn.is_call_near())?;
      passes.then(|| usize::try_from(call.near_branch_target()).ok()).flatten()
   })?;
   let field = i64::try_from(text_color).ok()?;
   let stores = code.iter().enumerate().any(|(at, tag)| {
      let some = stored(tag) == Some((Register::RAX, field))
         && tag.memory_size().size() == 4
         && tag.op1_kind() == OpKind::Immediate32
         && tag.immediate(1) == 1;
      some
         && code[at + 1..(at + 4).min(code.len())].iter().any(|value| {
            value.mnemonic() == Mnemonic::Movups
               && value.op0_kind() == OpKind::Memory
               && value.memory_base() == Register::RAX
               && value.memory_index() == Register::None
               && value.memory_displacement64().cast_signed() == field + 4
         })
   });
   stores.then_some(conversion)
}

/// Whether `conversion`, or a function it calls first, has a `bswap`: GPUI's
/// `rgba(0xRRGGBBAA)` swaps the bytes into `r, g, b, a` order. The callee can
/// be a leaf with no unwind entry, so it is decoded from the image.
fn swaps_bytes(ix: &Index<'_>, conversion: usize) -> bool {
   /// The callee's `bswap` comes early.
   const LEAF: usize = 0x20;
   let Ok(func) = ix.func(conversion) else {
      return false;
   };
   let Some(code) = decode(ix, &func) else {
      return false;
   };
   let swaps = |code: &[Instruction]| code.iter().any(|insn| insn.mnemonic() == Mnemonic::Bswap);
   swaps(&code)
      || code
         .iter()
         .filter(|insn| insn.is_call_near())
         .take(2)
         .filter_map(|call| usize::try_from(call.near_branch_target()).ok())
         .filter_map(|callee| ix.image.read(callee, LEAF).map(|bytes| decode_at(bytes, callee)))
         .any(|callee| swaps(&callee))
}

#[cfg(test)]
mod tests {
   use iced_x86::Register;

   use super::{
      Shape,
      decode_at,
      frame,
      names_user,
      saved,
      sets_text_color,
      shape_of,
      stack_arg,
   };

   /// 102170's renderer opening, `0x144b6063e`: 7 pushes, `sub rsp, 0xA70`,
   /// `lea rbp, [rsp+0x80]`, then the argument copies.
   const OPENING: [u8; 48] = [
      0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x70, 0x0A,
      0x00, 0x00, 0x48, 0x8D, 0xAC, 0x24, 0x80, 0x00, 0x00, 0x00, 0x48, 0xC7, 0x85, 0xE8, 0x09,
      0x00, 0x00, 0xFE, 0xFF, 0xFF, 0xFF, 0x4D, 0x89, 0xCE, 0x4D, 0x89, 0xC7, 0x48, 0x89, 0xD7,
      0x48, 0x89, 0xCE,
   ];
   /// Its `cmp byte [rbp+0xA60], 0; je; mov r8d, [rbp+0xA68]; ..; call`.
   const FLAG_TEST: [u8; 61] = [
      0x80, 0xBD, 0x60, 0x0A, 0x00, 0x00, 0x00, 0x74, 0x37, 0x44, 0x8B, 0x85, 0x68, 0x0A, 0x00,
      0x00, 0xB0, 0x01, 0x88, 0x85, 0xDB, 0x09, 0x00, 0x00, 0x88, 0x85, 0xDA, 0x09, 0x00, 0x00,
      0x88, 0x85, 0xD9, 0x09, 0x00, 0x00, 0x88, 0x85, 0xD8, 0x09, 0x00, 0x00, 0x48, 0x8D, 0x8D,
      0xB8, 0x01, 0x00, 0x00, 0x48, 0x8D, 0x95, 0x08, 0x06, 0x00, 0x00, 0xE8, 0x41, 0x4C, 0x9C,
      0x06,
   ];
   const OPENING_AT: usize = 0x1_44B6_063E;
   const FLAG_TEST_AT: usize = 0x1_44B6_0932;
   /// `lea rax, ["voice-user-name"]; mov [rbp+0x8C8], rax; mov qword
   /// [rbp+0x8D0], 0xF; mov [rbp+0x8D8], rdi`, at `0x144b60726`.
   const NAME_ID: [u8; 32] = [
      0x48, 0x8D, 0x05, 0xA9, 0xA1, 0xBD, 0x0F, 0x48, 0x89, 0x85, 0xC8, 0x08, 0x00, 0x00, 0x48,
      0xC7, 0x85, 0xD0, 0x08, 0x00, 0x00, 0x0F, 0x00, 0x00, 0x00, 0x48, 0x89, 0xBD, 0xD8, 0x08,
      0x00, 0x00,
   ];
   const NAME_AT: usize = 0x1_5473_A8D6;
   /// `text_color(out, div, rgba)`, 102170 `0x14b5255b0`.
   const SETTER: [u8; 126] = [
      0x55, 0x56, 0x57, 0x48, 0x81, 0xEC, 0xD0, 0x00, 0x00, 0x00, 0x48, 0x8D, 0xAC, 0x24, 0x80,
      0x00, 0x00, 0x00, 0x48, 0xC7, 0x45, 0x48, 0xFE, 0xFF, 0xFF, 0xFF, 0x44, 0x89, 0xC7, 0x48,
      0x89, 0xCE, 0x48, 0x8D, 0x4D, 0xA8, 0x41, 0xB8, 0x88, 0x00, 0x00, 0x00, 0xE8, 0x91, 0xD7,
      0x70, 0x08, 0xC6, 0x45, 0x47, 0x01, 0x48, 0x8D, 0x4D, 0x34, 0x89, 0xFA, 0xE8, 0xF0, 0x74,
      0xE9, 0x01, 0x90, 0x48, 0x8D, 0x4D, 0xA8, 0xE8, 0xF8, 0x5C, 0xAC, 0x01, 0x90, 0xC7, 0x80,
      0x88, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x0F, 0x10, 0x45, 0x34, 0x0F, 0x11, 0x80,
      0x8C, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x55, 0xA8, 0x41, 0xB8, 0x88, 0x00, 0x00, 0x00, 0x48,
      0x89, 0xF1, 0xE8, 0x50, 0xD7, 0x70, 0x08, 0x48, 0x89, 0xF0, 0x48, 0x81, 0xC4, 0xD0, 0x00,
      0x00, 0x00, 0x5F, 0x5E, 0x5D, 0xC3,
   ];
   const SETTER_AT: usize = 0x1_4B52_55B0;

   /// The opening and the flag test, as if one function.
   fn renderer() -> Vec<iced_x86::Instruction> {
      let mut code = decode_at(&OPENING, OPENING_AT);
      code.extend(decode_at(&FLAG_TEST, FLAG_TEST_AT));
      code
   }

   #[test]
   fn the_frame_puts_stack_arguments_past_its_pushes_and_size() {
      let code = decode_at(&OPENING, OPENING_AT);
      // 8 * 7 pushes + 0xA70 - 0x80.
      assert_eq!(frame(&code), Some(0xA28));
      assert_eq!(stack_arg(0xA28, 0xA50), Some(5));
      assert_eq!(stack_arg(0xA28, 0xA78), Some(10));
      // A register argument's home slot, and a local.
      assert_eq!(stack_arg(0xA28, 0xA48), None);
      assert_eq!(stack_arg(0xA28, 0x9E8), None);
      assert_eq!(stack_arg(0xA28, 0xA54), None);
      assert_eq!(saved(&code, Register::RDX), Some(Register::RDI));
   }

   #[test]
   fn the_name_is_colored_by_the_seventh_and_eighth_arguments() {
      assert_eq!(
         shape_of(&renderer()),
         Some(Shape {
            flag:   7,
            color:  8,
            setter: SETTER_AT,
            most:   8,
         })
      );
   }

   #[test]
   fn the_name_id_keeps_the_user() {
      let code = decode_at(&NAME_ID, 0x1_44B6_0726);
      assert!(names_user(&code, Register::RDI, 15, |at| at == NAME_AT));
      assert!(!names_user(&code, Register::RSI, 15, |at| at == NAME_AT));
      assert!(!names_user(&code, Register::RDI, 6, |at| at == NAME_AT));
      assert!(!names_user(&code, Register::RDI, 15, |_| false));
   }

   #[test]
   fn the_setter_stores_some_color_at_the_text_color() {
      let code = decode_at(&SETTER, SETTER_AT);
      assert_eq!(sets_text_color(&code, 0x88), Some(0x1_4D3B_CADE));
      assert_eq!(sets_text_color(&code, 0x250), None);
   }
}
