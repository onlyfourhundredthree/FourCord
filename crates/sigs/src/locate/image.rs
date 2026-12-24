//! GPUI's `Img` builders, which draw a raster image from a URL or from an
//! asset path.
//!
//! `img(&str)` turns a string that parses as a URL into `Resource::Uri`,
//! fetched through GPUI's HTTP client, and anything else into
//! `Resource::Embedded`, read through the asset source. Discord calls it with
//! bundled `.svg` and `.png` paths as `(out, ptr, len)`, so it is the callee
//! most of those calls share among functions that also copy an
//! `Interactivity`. Its callers move the `Img` through style setters into
//! `Img::into_any_element`, the call whose result leaves the frame.
//!
//! Newer desktop builds also pass `&mut App` to `img` after the string, which
//! it looks a global up in, so callers have to pass one.

use std::collections::HashMap;

use phoenix_hook::{
   arm64::Insn,
   image::Image,
};

use crate::{
   Found,
   index::{
      Index,
      Isa,
      Native,
      Op,
      Reg,
      Step,
      Value,
      flow::{
         self,
         Val,
      },
   },
   locate::gpui_layout::DivLayout,
};

/// Callers passing `img(&str)` an asset path, 26 to 30 on Windows, Linux and
/// macOS builds so far.
const MIN_PATH_SITES: usize = 8;

/// Callers of `img(&str)` that move the `Img` into `into_any_element`: 3 on
/// Windows and Linux x86-64, 2 on macOS and 1 on Linux arm64, where the rest
/// return the `Img` itself. `copies_element` checks the size on top.
const MIN_ANY_SITES: usize = 1;

/// The longest asset path Discord passes.
const MAX_PATH: usize = 200;

/// GPUI's `Img` element builders.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct ImgBuilders {
   /// `img(&str)`: `(out, ptr, len) -> Img`.
   pub new:       usize,
   /// `Img::into_any_element`: `(out, &Img) -> AnyElement`.
   pub into_any:  usize,
   /// `Img`'s size, which `into_any` copies.
   pub size:      usize,
   /// Where `Img` keeps its boxed `StyleRefinement`.
   pub style_box: usize,
   /// Whether `img` takes `&mut App` after the string, `(out, ptr, len,
   /// cx)`, which it reads before it writes the register.
   #[serde(default)]
   pub takes_cx:  bool,
}

/// Finds `img(&str)` and `Img::into_any_element`. Every element builder
/// copies in a `gpui::Interactivity` the size `div` gives.
pub fn img_builders(ix: &Index<'_>, div: &DivLayout) -> Found<ImgBuilders> {
   let isa = ix.isa;
   let out = isa.slot().ok_or("no return slot register")?;
   let ptr = isa.slot_arg(0).ok_or("no first argument register")?;
   let second = isa.slot_arg(1).ok_or("no second argument register")?;
   let (new, callers) = img_new(ix, div.interactivity_size)?;

   let mut votes = HashMap::<usize, usize>::new();
   let mut boxes = HashMap::<usize, usize>::new();
   let mut takers = Vec::new();
   for caller in callers {
      let steps = ix.func(caller)?.flat_steps();
      let mut held = Vec::<isize>::new();
      let mut ended = Vec::new();
      let mut loaded = Vec::<(Reg, usize)>::new();
      flow::walk(isa, &steps, |_, step, regs| {
         // An inlined style setter loads the style box from the held `Img`
         // and writes the style through it, where a copy stores to the stack.
         if let Op::Store { base, .. } | Op::StorePair { base, .. } = step.op
            && let Some(at) = loaded.iter().position(|&(reg, _)| reg == base)
         {
            *boxes.entry(loaded.swap_remove(at).1).or_default() += 1;
         }
         if matches!(step.op, Op::Call(_)) {
            loaded.clear();
         }
         loaded.retain(|&(reg, _)| step.writes & 1 << reg == 0);
         if let Op::Load {
            reg,
            base,
            offset,
            size: 8,
         } = step.op
            && let Val::Stack(at) = regs[usize::from(base)]
         {
            loaded.extend(held.iter().find_map(|&slot| {
               let field = usize::try_from(at + offset - slot).ok()?;
               (0x100..0x800).contains(&field).then_some((reg, field))
            }));
         }
         if let Op::Store { base, offset, .. } | Op::StorePair { base, offset, .. } = step.op
            && let Val::Stack(at) = regs[usize::from(base)]
         {
            held.retain(|&slot| slot != at + offset);
         }
         let Op::Call(callee) = step.op else {
            return;
         };
         match (regs[usize::from(out)], regs[usize::from(ptr)]) {
            (Val::Stack(slot), _) if callee == new => held.push(slot),
            (Val::Stack(slot), Val::Stack(from)) if held.contains(&from) => held.push(slot),
            // On x86 the return slot is also `self`, so only arm64's `x8`
            // tells a new object built into a held slot from a method on it.
            (Val::Stack(slot), _) if isa.arg(0) != Some(out) => held.retain(|&at| at != slot),
            (Val::Stack(_), _) => {},
            (_, Val::Stack(from)) if held.contains(&from) => ended.push(callee),
            _ => {},
         }
         if let Val::Stack(from) = regs[usize::from(second)]
            && held.contains(&from)
         {
            takers.push(callee);
         }
      });
      ended.sort_unstable();
      ended.dedup();
      for callee in ended {
         if copies_element(ix, callee, div.interactivity_size).is_some() {
            *votes.entry(callee).or_default() += 1;
         }
      }
   }
   takers.sort_unstable();
   takers.dedup();
   // 2.0.102020's x86-64 callers call their style setters, which load the box
   // from the `Img` they take second and write the style through it.
   for offset in takers.iter().filter_map(|&taker| setter_box(ix, taker)) {
      *boxes.entry(offset).or_default() += 1;
   }
   if votes.is_empty() {
      for into_any in takers
         .into_iter()
         .filter_map(|taker| inlined_into_any(ix, taker, div.interactivity_size))
      {
         *votes.entry(into_any).or_default() += 1;
      }
   }
   let mut ranked = votes.into_iter().collect::<Vec<_>>();
   ranked.sort_unstable_by_key(|&(_, count)| std::cmp::Reverse(count));
   let (into_any, count) = *ranked.first().ok_or("no caller moves the Img out")?;
   if count < MIN_ANY_SITES || ranked.get(1).is_some_and(|&(_, next)| next == count) {
      return Err(format!("Img::into_any_element votes: {ranked:x?}"));
   }
   let size = copies_element(ix, into_any, div.interactivity_size).ok_or("Img size not found")?;
   let mut box_votes = boxes
      .into_iter()
      .filter(|&(offset, _)| offset + 8 <= size)
      .collect::<Vec<_>>();
   box_votes.sort_unstable_by_key(|&(_, count)| std::cmp::Reverse(count));
   // 2.0.101557's x86-64 setters also write through a second box, 5 to 3.
   // `Img` and `Div` share `Interactivity`, so the box is the one `Div` reads.
   if !box_votes.iter().any(|&(offset, _)| offset == div.base_style) {
      return Err(format!("no Img setter writes the base style box: {box_votes:x?}"));
   }
   Ok(ImgBuilders {
      new,
      into_any,
      size,
      style_box: div.base_style,
      takes_cx: takes_cx(ix, new)?,
   })
}

/// Where `Img` keeps `ImageStyle::object_fit`, GPUI's `ObjectFit` byte:
/// `Fill`, `Contain`, `Cover`, `ScaleDown` and `None`, 0 to 4.
///
/// `img` builds the `Img` in a frame slot: it copies a fresh `Interactivity`
/// there, then writes `ImageStyle`'s defaults past the source, `object_fit:
/// Contain` (1) beside `grayscale: false` (0) in one 2-byte store, and hands
/// the slot to the call that moves it into the result, which copies the field
/// across at the same offset. On 2.0.102170 x86-64 `img` stores 1 at slot +
/// 0x538, and `Img::paint` hands its paint closure the addresses of fields
/// 0x538 and 0x539, which `ObjectFit::get_bounds` switches on and
/// `paint_image` takes as `grayscale`. 2.0.102201 copies no `Interactivity`
/// in `img` itself but builds the `Img` up to two calls below it, which
/// [`built_deeper`] follows.
pub fn img_object_fit(ix: &Index<'_>, img: &ImgBuilders, div: &DivLayout) -> Found<usize> {
   let isa = ix.isa;
   let len = isa.arg(2).ok_or("no third argument register")?;
   let dst = isa.arg(0).ok_or("no first argument register")?;
   let copied = u64::try_from(div.interactivity_size).map_err(|err| err.to_string())?;
   let fields = div.interactivity_size..img.size;
   let steps = ix.func(img.new)?.flat_steps();
   let mut slot = None::<isize>;
   let mut fits = Vec::<usize>::new();
   let mut mover = None;
   flow::walk(isa, &steps, |_, step, regs| {
      if mover.is_some() {
         return;
      }
      match step.op {
         Op::Call(callee) => {
            let Some(at) = slot else {
               if regs[usize::from(len)] == Val::Imm(copied)
                  && let Val::Stack(at) = regs[usize::from(dst)]
               {
                  slot = Some(at);
               }
               return;
            };
            let hands_slot = (0..4)
               .filter_map(|n| isa.arg(n))
               .any(|reg| regs[usize::from(reg)] == Val::Stack(at));
            if !fits.is_empty() && hands_slot {
               mover = Some(callee);
            }
         },
         Op::Store {
            value,
            base,
            offset,
            size: size @ (1 | 2),
         } => {
            let (Some(at), Val::Stack(to)) = (slot, regs[usize::from(base)]) else {
               return;
            };
            let Ok(field) = usize::try_from(to + offset - at) else {
               return;
            };
            let fit = match (size, flow::imm_of(value, regs)) {
               (_, Some(1)) => field,
               (2, Some(0x100)) => field + 1,
               _ => return,
            };
            if fields.contains(&fit) && !fits.contains(&fit) {
               fits.push(fit);
            }
         },
         _ => {},
      }
   });
   if slot.is_none() {
      return built_deeper(ix, img.new, copied, &fields);
   }
   let &[fit] = fits.as_slice() else {
      return Err(format!(
         "img stores no single ObjectFit::Contain default (slot {slot:x?}): {fits:x?}"
      ));
   };
   let mover = mover.ok_or("no call moves the Img slot out of img")?;
   if !moves_field(ix, mover, fit) {
      return Err(format!("{mover:#x} does not copy Img field {fit:#x}"));
   }
   Ok(fit)
}

/// A call handed a frame slot as its result, and the first later call that
/// reads that slot back: the copy of the result into the caller's own.
struct Handed {
   callee: usize,
   /// The reader, and the third argument's immediate there when the slot is
   /// its second: a `memcpy`'s length.
   mover:  Option<(usize, Option<u64>)>,
}

/// The calls in `func` that write a result into a frame slot, each with the
/// call that next takes the slot as a source.
fn handed_slots(ix: &Index<'_>, func: usize) -> Vec<Handed> {
   let isa = ix.isa;
   let Ok(func) = ix.func(func) else {
      return Vec::new();
   };
   let sret = usize::from(isa.sret());
   let args = (0..4).filter_map(|n| isa.arg(n)).map(usize::from).collect::<Vec<_>>();
   let (Some(src), Some(len)) = (isa.arg(1), isa.arg(2)) else {
      return Vec::new();
   };
   let mut handed = Vec::<(isize, Handed)>::new();
   flow::walk(isa, &func.flat_steps(), |_, step, regs| {
      let Op::Call(callee) = step.op else {
         return;
      };
      for (at, call) in &mut handed {
         let slot = Val::Stack(*at);
         if call.mover.is_none()
            && regs[sret] != slot
            && args.iter().any(|&reg| regs[reg] == slot)
         {
            // A length only counts for a copy out of the slot.
            let len = match (regs[usize::from(src)], regs[usize::from(len)]) {
               (from, Val::Imm(len)) if from == slot => Some(len),
               _ => None,
            };
            call.mover = Some((callee, len));
         }
      }
      if let Val::Stack(at) = regs[sret] {
         handed.push((at, Handed { callee, mover: None }));
      }
   });
   handed.into_iter().map(|(_, call)| call).collect()
}

/// The `Img` fields `func` stores `ObjectFit::Contain` in through the result
/// pointer it takes, if it first copies an `Interactivity` of `copied` bytes
/// there as `img` does on older builds.
fn result_fits(
   ix: &Index<'_>,
   func: usize,
   copied: u64,
   fields: &std::ops::Range<usize>,
) -> Option<Vec<usize>> {
   let isa = ix.isa;
   let (dst, len) = (isa.arg(0)?, isa.arg(2)?);
   let steps = ix.func(func).ok()?.flat_steps();
   let mut copy_calls = Vec::new();
   let mut imms = HashMap::<usize, u64>::new();
   flow::walk(isa, &steps, |_, step, regs| {
      match step.op {
         Op::Call(_) if regs[usize::from(len)] == Val::Imm(copied) => copy_calls.push(step.at),
         Op::Store { value, .. } => {
            if let Some(imm) = flow::imm_of(value, regs) {
               imms.insert(step.at, imm);
            }
         },
         _ => {},
      }
   });
   let mut copied_in = false;
   let mut fits = Vec::new();
   flow::follow(isa, &steps, isa.sret(), |step, holds| {
      match step.op {
         Op::Call(_) if copy_calls.contains(&step.at) && holds(dst) => copied_in = true,
         Op::Store {
            base,
            offset,
            size: size @ (1 | 2),
            ..
         } if copied_in && holds(base) => {
            let Ok(field) = usize::try_from(offset) else {
               return;
            };
            let fit = match (size, imms.get(&step.at)) {
               (_, Some(1)) => field,
               (2, Some(0x100)) => field + 1,
               _ => return,
            };
            if fields.contains(&fit) && !fits.contains(&fit) {
               fits.push(fit);
            }
         },
         _ => {},
      }
   });
   copied_in.then_some(fits)
}

/// Where `Img` keeps `object_fit` when `img` leaves building it to a call one
/// or two levels down. On 2.0.102201 x86-64 `img` hands a frame slot to
/// `0x14b932570`, which hands its own slot to `0x14ed9ca20`: that copies
/// the `Interactivity` into its result and stores `word [rsi+538h], 1`, and
/// `0x14d2b0b11` then moves the `Img` out with field 0x538 at the same
/// offset. Exactly one function down there may store the default, once, and
/// the call reading its slot back must copy that field, through the field
/// itself or as a `memcpy` long enough to cover it.
fn built_deeper(
   ix: &Index<'_>,
   new: usize,
   copied: u64,
   fields: &std::ops::Range<usize>,
) -> Found<usize> {
   let mut found = Vec::<(usize, Vec<usize>, Option<(usize, Option<u64>)>)>::new();
   let mut seen = vec![new];
   let mut parents = vec![new];
   for _ in 0..2 {
      let mut next = Vec::new();
      for parent in parents {
         for call in handed_slots(ix, parent) {
            if seen.contains(&call.callee) {
               continue;
            }
            seen.push(call.callee);
            match result_fits(ix, call.callee, copied, fields) {
               Some(fits) => found.push((call.callee, fits, call.mover)),
               None => next.push(call.callee),
            }
         }
      }
      parents = next;
   }
   let [(builder, fits, mover)] = found.as_slice() else {
      let builders = found.iter().map(|&(at, ..)| at).collect::<Vec<_>>();
      return Err(format!(
         "img stores no single ObjectFit::Contain default (slot None, builders below: {builders:x?})"
      ));
   };
   let &[fit] = fits.as_slice() else {
      return Err(format!(
         "{builder:#x} stores no single ObjectFit::Contain default: {fits:x?}"
      ));
   };
   let (mover, len) = mover.ok_or_else(|| format!("no call moves {builder:#x}'s Img out"))?;
   let covers = len.is_some_and(|len| usize::try_from(len).is_ok_and(|len| fit < len));
   if !moves_field(ix, mover, fit) && !covers {
      return Err(format!("{mover:#x} does not copy Img field {fit:#x}"));
   }
   Ok(fit)
}

/// Whether the function at `mover` loads the word holding `field` and stores
/// it at the same offset, moving it from one `Img` into another.
fn moves_field(ix: &Index<'_>, mover: usize, field: usize) -> bool {
   let Ok(func) = ix.func(mover) else {
      return false;
   };
   let steps = func.flat_steps();
   let covers = |offset: isize, size: u8| {
      usize::try_from(offset).is_ok_and(|from| (from..from + usize::from(size)).contains(&field))
   };
   let loaded = steps
      .iter()
      .filter_map(|step| {
         match step.op {
            Op::Load { offset, size, .. } | Op::VecLoad { offset, size, .. } => {
               covers(offset, size).then_some(offset)
            },
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   steps.iter().any(|step| {
      matches!(
         step.op,
         Op::Store { offset, .. } | Op::VecStore { offset, .. } if loaded.contains(&offset)
      )
   })
}

/// Where the style setter at `taker` loads the style box it writes through
/// from the `Img` it takes second, before it calls out.
fn setter_box(ix: &Index<'_>, taker: usize) -> Option<usize> {
   let second = ix.isa.slot_arg(1)?;
   let head = ix.func(taker).ok()?.head(12);
   let mut live = 1_u32 << second;
   let mut loaded = Vec::<(Reg, usize)>::new();
   for step in &head {
      match step.op {
         Op::Store { base, .. } | Op::StorePair { base, .. } => {
            if let Some(&(_, offset)) = loaded.iter().find(|&&(reg, _)| reg == base) {
               return Some(offset);
            }
         },
         Op::Load {
            reg,
            base,
            offset,
            size: 8,
         } if live & 1 << base != 0 && (0x100..0x800).contains(&offset) => {
            loaded.retain(|&(held, _)| held != reg);
            loaded.push((reg, usize::try_from(offset).ok()?));
            live &= !(1 << reg);
            continue;
         },
         _ if flow::calls(step) => return None,
         _ => {},
      }
      loaded.retain(|&(reg, _)| step.writes & 1 << reg == 0);
      live &= !step.writes;
      if let Op::Move { dst, src } = step.op
         && live & 1 << src != 0
      {
         live |= 1 << dst;
      }
   }
   None
}

/// The size of the element `callee` copies into its frame and hands on, as
/// `into_any_element` does, where a style setter copies it straight into its
/// result.
fn copies_element(ix: &Index<'_>, callee: usize, interactivity: usize) -> Option<usize> {
   let isa = ix.isa;
   let ptr = isa.slot_arg(0)?;
   let head = ix.func(callee).ok()?.head(16);
   let mut size = None;
   let mut handed_on = false;
   flow::walk(isa, &head, |_, step, regs| {
      match step.op {
         Op::Imm { reg, value } if Some(reg) == isa.arg(2) && size.is_none() => {
            size = usize::try_from(value).ok();
         },
         Op::Call(_) if size.is_some() => {
            handed_on |= matches!(regs[usize::from(ptr)], Val::Stack(_));
         },
         _ => {},
      }
   });
   size.filter(|size| handed_on && (interactivity..interactivity + 0x400).contains(size))
}

/// `Img::into_any_element` from a `.child(img)` at `taker` that inlines it,
/// as 2.0.101056 does on Windows arm64: the copy of the `Img` it makes goes
/// to the same call `into_any_element` hands its own copy to.
fn inlined_into_any(ix: &Index<'_>, taker: usize, interactivity: usize) -> Option<usize> {
   let isa = ix.isa;
   let (len, ptr) = (isa.arg(2)?, isa.slot_arg(0)?);
   let mut size = None;
   let mut copied = false;
   let mut inner = None;
   flow::walk(isa, &ix.func(taker).ok()?.head(24), |_, step, regs| {
      match step.op {
         Op::Imm { reg, value } if reg == len => size = usize::try_from(value).ok(),
         Op::Call(callee)
            if inner.is_none() && matches!(regs[usize::from(ptr)], Val::Stack(_)) =>
         {
            if copied {
               inner = Some(callee);
            }
            copied |= size.is_some();
         },
         _ => {},
      }
   });
   let (inner, size) = (inner?, size?);
   let mut found = ix
      .func(inner)
      .ok()?
      .callers()
      .into_iter()
      .map(|func| func.start)
      .filter(|&start| {
         start != taker
            && copies_element(ix, start, interactivity) == Some(size)
            && ix
               .func(start)
               .is_ok_and(|func| func.head(16).iter().any(|step| step.op == Op::Call(inner)))
      });
   let first = found.next()?;
   found.next().is_none().then_some(first)
}

/// Whether `img` at `new` reads `&mut App` from the register after the string.
/// arm64 prologues can save it from an outlined stub, which the flat steps
/// show in place of the call to it.
fn takes_cx(ix: &Index<'_>, new: usize) -> Found<bool> {
   let cx = ix.isa.slot_arg(2).ok_or("no third argument register")?;
   Ok(reads_before_writing(
      ix.isa,
      Some(ix.image),
      &ix.func(new)?.flat_steps(),
      cx,
   ))
}

/// Whether `steps` read `reg` before anything writes it or calls out (skipping
/// Windows `__chkstk` probes, which preserve argument registers). Passing
/// `App` to an `img` that doesn't take it is harmless and leaving it out of
/// one that does crashes, so an instruction this can't read, which writes
/// `reg` and may read it too, counts as reading it.
pub(super) fn reads_before_writing(
   isa: Isa,
   image: Option<&Image<'_>>,
   steps: &[Step],
   reg: Reg,
) -> bool {
   for (index, step) in steps.iter().enumerate() {
      let reads = match step.op {
         Op::Move { src, .. } => src == reg,
         Op::Cmp { reg: tested, .. } => tested == reg,
         Op::Load { base, .. }
         | Op::LoadPair { base, .. }
         | Op::Offset { base, .. }
         | Op::CmpMem { base, .. }
         | Op::TestMem { base, .. }
         | Op::Atomic { base, .. }
         | Op::VecLoad { base, .. }
         | Op::VecStore { base, .. }
         | Op::VecLoadPair { base, .. }
         | Op::VecStorePair { base, .. } => base == reg,
         Op::LoadIndexed { base, index, .. } => base == reg || index == reg,
         Op::Store { value, base, .. } => base == reg || value == Value::Reg(reg),
         Op::StorePair { values, base, .. } => base == reg || values.contains(&reg),
         Op::Branch(_) => {
            matches!(
               step.native,
               Native::Arm64(Insn::Cbz { rt, .. } | Insn::Tbz { rt, .. }) if rt == reg
            )
         },
         Op::Select { if_true, if_false, .. } => {
            isa.zero() != Some(reg) && (if_true == reg || if_false == reg)
         },
         Op::Test { lhs, rhs, .. } | Op::Logic { lhs, src: rhs, .. } => {
            isa.zero() != Some(reg) && (lhs == reg || rhs == Value::Reg(reg))
         },
         Op::LogicMem { dst, base, .. } => dst == reg || base == reg,
         Op::Other if matches!(step.native, Native::Arm64(Insn::Cset { .. })) => false,
         Op::Other => {
            step.writeback.is_some_and(|(base, _)| base == reg)
               || image
                  .and_then(|img| x86_reads_reg(img, step, reg))
                  .unwrap_or_else(|| step.writes & 1 << reg != 0)
         },
         Op::Call(_)
         | Op::Jump(_)
         | Op::SetCond { .. }
         | Op::Addr { .. }
         | Op::Global { .. }
         | Op::VecGlobal { .. }
         | Op::Imm { .. }
         | Op::Ret => false,
      };
      if reads {
         return true;
      }
      if step.writes & 1 << reg != 0
         || (flow::calls(step) && !flow::probes_stack(isa, steps, index))
      {
         return false;
      }
   }
   false
}

/// Whether the x86 instruction at `step` reads `reg`, used when `Op::Other`
/// hides a read operand (such as an indexed `lea`, `test`, or `cmp reg, reg`).
fn x86_reads_reg(image: &Image<'_>, step: &Step, reg: Reg) -> Option<bool> {
   if !matches!(step.native, Native::X86(_)) {
      return None;
   }
   let code = image.read(step.at, usize::from(step.len))?;
   Some(x86_bytes_read_reg(code, step.at as u64, reg))
}

fn x86_bytes_read_reg(code: &[u8], ip: u64, reg: Reg) -> bool {
   use iced_x86::{
      Decoder,
      DecoderOptions,
      InstructionInfoFactory,
      InstructionInfoOptions,
      OpAccess,
   };

   let insn = Decoder::with_ip(64, code, ip, DecoderOptions::NONE).decode();
   if insn.is_invalid() {
      return false;
   }
   let mut factory = InstructionInfoFactory::new();
   factory
      .info_options(&insn, InstructionInfoOptions::NO_MEMORY_USAGE)
      .used_registers()
      .iter()
      .any(|used| {
         matches!(
            used.access(),
            OpAccess::Read | OpAccess::CondRead | OpAccess::ReadWrite | OpAccess::ReadCondWrite
         ) && {
            let full = used.register().full_register();
            full.is_gpr64() && u8::try_from(full.number()) == Ok(reg)
         }
      })
}

/// `img(&str)` and the functions passing it an asset path.
fn img_new(ix: &Index<'_>, interactivity: usize) -> Found<(usize, Vec<usize>)> {
   let isa = ix.isa;
   let ptr = isa.slot_arg(0).ok_or("no first argument register")?;
   let len = isa.slot_arg(1).ok_or("no second argument register")?;
   let asset_path = |target: usize, size: u64| {
      let Ok(size) = usize::try_from(size) else {
         return false;
      };
      (5..=MAX_PATH).contains(&size)
         && ix.image.read(target, size).is_some_and(|path| {
            (path.ends_with(b".svg") || path.ends_with(b".png"))
               && path
                  .iter()
                  .all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(byte))
         })
   };
   let mut path_sites = HashMap::<usize, Vec<usize>>::new();
   for needle in [&b".svg"[..], b".png"] {
      for func in ix.literal(needle).iter() {
         let steps = func.flat_steps();
         flow::walk(isa, &steps, |_, step, regs| {
            if let Op::Call(callee) = step.op
               && let (Val::Addr(target), Val::Imm(size)) =
                  (regs[usize::from(ptr)], regs[usize::from(len)])
               && asset_path(target, size)
            {
               path_sites.entry(callee).or_default().push(func.start);
            }
         });
      }
   }
   let sites = path_sites
      .into_iter()
      .map(|(callee, mut callers)| {
         callers.sort_unstable();
         callers.dedup();
         (callee, callers)
      })
      .filter(|(_, callers)| callers.len() >= MIN_PATH_SITES)
      .collect::<Vec<_>>();
   let pick = |depth: usize, wraps: bool| {
      sites
         .iter()
         .filter(|(callee, _)| {
            copies_interactivity(ix, *callee, interactivity, depth)
               && (!wraps || takes_cx(ix, *callee).unwrap_or(false))
         })
         .max_by_key(|(_, callers)| callers.len())
         .cloned()
   };
   // A wrapper `img(&str, cx)` takes `App` after the string, where Discord's
   // own icon helpers that also reach the `Img` constructor take floats.
   pick(0, false)
      .or_else(|| pick(2, true))
      .ok_or_else(|| "no element builder takes asset paths".to_owned())
}

/// The largest function [`copies_interactivity`] looks into below `img`.
const MAX_INNER: usize = 0x400;

/// Whether `callee` copies an `Interactivity` of `size` bytes, itself or
/// through up to `depth` levels of small callees. 2.0.102020's `img(&str, cx)`
/// turns the string into an `ImageSource` and hands it to `img(source, cx)`,
/// which builds the `Img` in a callee of its own.
fn copies_interactivity(ix: &Index<'_>, callee: usize, size: usize, depth: usize) -> bool {
   let Ok(func) = ix.func(callee) else {
      return false;
   };
   let steps = func.steps();
   steps.iter().any(|step| {
      matches!(step.op, Op::Imm { reg, value }
         if Some(reg) == ix.isa.arg(2) && value == size as u64)
   }) || (depth > 0
      && steps.iter().any(|step| {
         matches!(step.op, Op::Call(inner)
            if inner != callee
               && ix.func(inner).is_ok_and(|inner| inner.size() <= MAX_INNER)
               && copies_interactivity(ix, inner, size, depth - 1))
      }))
}

#[cfg(test)]
mod tests {
   use phoenix_hook::arm64::Insn;

   use super::{
      reads_before_writing,
      x86_bytes_read_reg,
   };
   use crate::index::{
      Isa,
      Native,
      Op,
      Step,
      Value,
   };

   const X2: u8 = 2;
   const R9: u8 = 9;
   const WIN64: Isa = Isa::X86_64 { win64: true };

   fn step(op: Op, writes: u32) -> Step {
      Step {
         at: 0,
         len: 4,
         op,
         writeback: None,
         writes,
         native: Native::Thumb(0),
      }
   }

   #[test]
   fn an_argument_saved_before_a_call_is_read() {
      // `stp x2, x30, [sp, #-16]!`, as arm64 prologues save arguments.
      let pair = step(
         Op::StorePair {
            values: [X2, 30],
            base:   31,
            offset: -16,
            size:   8,
         },
         0,
      );
      assert!(reads_before_writing(
         Isa::Aarch64,
         None,
         &[pair, step(Op::Call(0x1000), 0)],
         X2
      ));
      // `mov rcx, r9`, as `img` hands its `App` on.
      let moved = step(Op::Move { dst: 1, src: R9 }, 1 << 1);
      assert!(reads_before_writing(
         WIN64,
         None,
         &[moved, step(Op::Call(0x1000), 0)],
         R9
      ));
      // `str x2, [sp, #8]`.
      let stored = step(
         Op::Store {
            value:  Value::Reg(X2),
            base:   31,
            offset: 8,
            size:   8,
         },
         0,
      );
      assert!(reads_before_writing(Isa::Aarch64, None, &[stored], X2));
   }

   #[test]
   fn every_use_of_the_argument_counts() {
      let call = || step(Op::Call(0x1000), 0);
      let uses = [
         // `ldp x0, x1, [x2]`.
         Op::LoadPair {
            regs:   [0, 1],
            base:   X2,
            offset: 0,
            size:   8,
         },
         // `ldr x0, [x2, x1, lsl #3]` and `ldr x0, [x1, x2, lsl #3]`.
         Op::LoadIndexed {
            reg:    0,
            base:   X2,
            index:  1,
            scale:  8,
            offset: 0,
            size:   8,
         },
         Op::LoadIndexed {
            reg:    0,
            base:   1,
            index:  X2,
            scale:  8,
            offset: 0,
            size:   8,
         },
         // `cmp x2, #0`.
         Op::Cmp { reg: X2, value: 0 },
         // `cmp [x2 + 8], 0`.
         Op::CmpMem {
            base:   X2,
            offset: 8,
            size:   8,
            value:  0,
         },
         // `test [x2], 1`.
         Op::TestMem {
            base:   X2,
            offset: 0,
            size:   1,
            value:  1,
         },
         // `ldar x0, [x2]`.
         Op::Atomic { base: X2, offset: 0 },
      ];
      for op in uses {
         assert!(
            reads_before_writing(Isa::Aarch64, None, &[step(op, 0), call()], X2),
            "{op:?}"
         );
      }
      // `cbz x2, target` and `tbz x2, #0, target`.
      let mut cbz = step(Op::Branch(0x2000), 0);
      cbz.native = Native::Arm64(Insn::Cbz {
         rt:      X2,
         nonzero: false,
         target:  0x2000,
      });
      assert!(reads_before_writing(Isa::Aarch64, None, &[cbz, call()], X2));
      let mut tbz = step(Op::Branch(0x2000), 0);
      tbz.native = Native::Arm64(Insn::Tbz {
         rt:      X2,
         bit:     0,
         nonzero: false,
         target:  0x2000,
      });
      assert!(reads_before_writing(Isa::Aarch64, None, &[tbz, call()], X2));
      // `add x2, x2, #8` decodes to no op of its own, and may read what it writes.
      assert!(reads_before_writing(
         Isa::Aarch64,
         None,
         &[step(Op::Other, 1 << X2), call()],
         X2
      ));
   }

   #[test]
   fn stack_probe_does_not_hide_a_later_read() {
      // Win64: `mov eax, 0x1698; call __chkstk; mov rcx, r9`.
      let win_steps = [
         step(
            Op::Imm {
               reg:   0,
               value: 0x1698,
            },
            1 << 0,
         ),
         step(Op::Call(0x9000), 0),
         step(Op::Move { dst: 1, src: R9 }, 1 << 1),
      ];
      assert!(reads_before_writing(WIN64, None, &win_steps, R9));
      // Windows arm64: `mov x15, #0x100; bl __chkstk; mov x0, x2`.
      let arm_steps = [
         step(
            Op::Imm {
               reg:   15,
               value: 0x100,
            },
            1 << 15,
         ),
         step(Op::Call(0x9000), 0),
         step(Op::Move { dst: 0, src: X2 }, 1 << 0),
      ];
      assert!(reads_before_writing(Isa::Aarch64, None, &arm_steps, X2));
   }

   #[test]
   fn x86_other_operands_are_decoded() {
      // `lea rax, [r9 + rdx*8]` reads `r9` without writing it.
      assert!(x86_bytes_read_reg(&[0x49, 0x8D, 0x04, 0xD1], 0x1000, R9));
      assert!(!x86_bytes_read_reg(&[0x49, 0x8D, 0x04, 0xD1], 0x1000, 8));
      // `test r9, r9` reads `r9`.
      assert!(x86_bytes_read_reg(&[0x4D, 0x85, 0xC9], 0x1000, R9));
      // `pop r9` overwrites `r9` without reading it.
      assert!(!x86_bytes_read_reg(&[0x41, 0x59], 0x1000, R9));
   }

   #[test]
   fn an_argument_overwritten_or_passed_over_is_not_read() {
      let overwritten = step(Op::Imm { reg: X2, value: 0 }, 1 << X2);
      assert!(!reads_before_writing(
         Isa::Aarch64,
         None,
         &[overwritten, step(Op::Move { dst: 1, src: X2 }, 1 << 1)],
         X2
      ));
      assert!(!reads_before_writing(
         Isa::Aarch64,
         None,
         &[step(Op::Call(0x1000), 0)],
         X2
      ));
      // `ldr x2, [x0]` and `adrp x2, ...` replace it without reading it.
      let loaded = step(
         Op::Load {
            reg:    X2,
            base:   0,
            offset: 0,
            size:   8,
         },
         1 << X2,
      );
      assert!(!reads_before_writing(
         Isa::Aarch64,
         None,
         &[loaded, step(Op::Call(0x1000), 0)],
         X2
      ));
      let addressed = step(Op::Addr { reg: X2, target: 0x2000 }, 1 << X2);
      assert!(!reads_before_writing(Isa::Aarch64, None, &[addressed], X2));
   }
}
