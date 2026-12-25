//! The user area's panel stack, where `phoenix.ui.addUserPanel` draws.
//!
//! `discord-desktop/src/ui/user_panel.rs` renders the stack that holds the
//! voice, activity and account panels above the channel list's foot, a div it
//! names `user-panels` (labelled "User status and settings"). The runtime marks
//! that render and catches the name through its `Div::id` detour, which puts
//! the plugin panels first among the stack's children. The stack's background
//! is a later child that would paint over them, so the runtime also takes the
//! render's last call, which wraps the finished stack into the element it
//! returns, and moves them to just before the account row there.
//!
//! From 2.0.101321 the stack is built outside GPUI, and the render that hosts
//! it names its own div `user-panels-host`, which the runtime marks instead.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Op,
      Reg,
      Step,
      flow,
   },
   locate::abi::{
      Abi,
      Arg,
   },
};

/// The div id the render gives the div plugin panels join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Anchor {
   /// `user-panels`, the panel stack itself.
   Stack,
   /// `user-panels-host`, the div around the stack.
   Host,
}

impl Anchor {
   #[must_use]
   pub const fn id(self) -> &'static [u8] {
      match self {
         Self::Stack => b"user-panels",
         Self::Host => b"user-panels-host",
      }
   }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct UserPanel {
   /// The render, which returns its element through the return slot and takes
   /// `&mut App` last.
   pub render:     usize,
   /// How many arguments the render takes, the return slot included.
   pub args:       usize,
   /// Which of them is `&mut Window`, where the render's code shows it (see
   /// [`window_arg`]).
   pub window_arg: Option<usize>,
   pub anchor:     Anchor,
   /// The render's call that wraps the finished stack `Div` into the returned
   /// element, which x86 builds redirect.
   pub wrap:       usize,
   /// What that call reaches, which arm64 builds hook and tell this call from
   /// the others by its return address.
   pub wrapper:    usize,
}

/// The user panel render: the one function naming the `user-panels-host` div,
/// else the one naming the `user-panels` stack, with one caller (the user
/// panel view), so a shared helper is never taken.
pub fn user_panels(ix: &Index<'_>) -> Found<UserPanel> {
   let (render, anchor) = match ix.literal(Anchor::Host.id()).one("user panel host") {
      Ok(render) => (render, Anchor::Host),
      Err(_) => {
         (
            ix.literal(Anchor::Stack.id()).one("user panel render")?,
            Anchor::Stack,
         )
      },
   };
   let callers = render.callers();
   let count = callers.iter().count();
   if count != 1 {
      return Err(format!(
         "user panel render {render:?} has {count} callers, not 1"
      ));
   }
   let (wrap, target) = wrap_call(ix.isa, &render.flat_steps())
      .map_err(|err| format!("user panel render {render:?}: {err}"))?;
   let wrapper = render
      .through_outlined(target)
      .ok_or_else(|| format!("the wrap call at {wrap:#x} reaches no function"))?;
   // arm64 passes every argument in registers, where no stack read counts them.
   let args = crate::locate::stack_arity(ix, &render).unwrap_or(match anchor {
      Anchor::Stack => 5,
      Anchor::Host => 7,
   });
   if args > MOST_ARGS {
      return Err(format!(
         "user panel render {render:?} takes {args} arguments"
      ));
   }
   Ok(UserPanel {
      render: render.start,
      args,
      window_arg: window_arg(ix, &render, args),
      anchor,
      wrap,
      wrapper,
   })
}

/// A callee that reads its receiver this far in was handed a `Window`: of what a
/// render passes on beside its `&mut App`, only the Window is that large (on
/// 2.0.102154 its render stack sits at `+0x2e38`, the field read here at `+0x3958`).
const WINDOW_FIELD: isize = 0x1000;
/// How many steps into a callee that read is looked for.
const RECEIVER_REACH: usize = 32;

/// Which argument of `render`, taking `args`, is `&mut Window`: the one it passes
/// as the receiver of a call whose next argument is its `&mut App` (its last), to
/// a callee reading that receiver past [`WINDOW_FIELD`], as `Window` methods take
/// `(&mut self, cx: &mut App)`. `None` where no call shows one, or calls show
/// more than one.
fn window_arg(ix: &Index<'_>, render: &Func<'_>, args: usize) -> Option<usize> {
   let app = args.checked_sub(1)?;
   let (receiver, second) = (ix.isa.arg(0)?, ix.isa.arg(1)?);
   let steps = crate::locate::framed_steps(render);
   let apps = holders(ix, &steps, app);
   // The x86 return slot is argument 0, never the Window.
   let mut found = (1..app).filter(|&window| {
      let windows = holders(ix, &steps, window);
      steps.iter().enumerate().any(|(at, step)| {
         matches!(step.op, Op::Call(callee)
            if windows[at] & 1 << receiver != 0
               && apps[at] & 1 << second != 0
               && reads_far(ix, callee))
      })
   });
   let window = found.next()?;
   found.next().is_none().then_some(window)
}

/// For each of `steps`, the registers holding incoming argument `arg` before it,
/// as a mask: copies of its register, or loads of its stack slot.
fn holders(ix: &Index<'_>, steps: &[Step], arg: usize) -> Vec<u32> {
   let mut held = vec![0; steps.len()];
   if let Some(reg) = ix.isa.arg(arg) {
      let mut at = 0;
      flow::follow(ix.isa, steps, reg, |_, holds| {
         if let Some(mask) = held.get_mut(at) {
            *mask = (0..32).filter(|&reg| holds(reg)).fold(0, |mask, reg| mask | 1 << reg);
         }
         at += 1;
      });
   } else {
      flow::walk(ix.isa, steps, |at, _, regs| {
         let mask = (0..).zip(regs).fold(0, |mask, (reg, val)| {
            match *val {
               flow::Val::Spilled { slot, bias: 0 }
                  if crate::locate::stack_arg(ix, slot) == Some(arg) =>
               {
                  mask | 1 << reg
               },
               _ => mask,
            }
         });
         if let Some(entry) = held.get_mut(at) {
            *entry = mask;
         }
      });
   }
   held
}

/// Whether `callee` reads its receiver past [`WINDOW_FIELD`] in its first
/// [`RECEIVER_REACH`] steps.
fn reads_far(ix: &Index<'_>, callee: usize) -> bool {
   let (Ok(func), Some(receiver)) = (ix.func(callee), ix.isa.arg(0)) else {
      return false;
   };
   let steps = func.steps();
   let mut far = false;
   flow::follow(ix.isa, &steps[..steps.len().min(RECEIVER_REACH)], receiver, |step, holds| {
      if let Op::Load { base, offset, .. } | Op::VecLoad { base, offset, .. } = step.op {
         far |= offset >= WINDOW_FIELD && holds(base);
      }
   });
   far
}

/// The frame pointer Windows builds address the render's locals from, where
/// ELF builds use the stack pointer.
const RBP: Reg = 5;
/// How many steps into the render the prologue copies `sp`. Newer macOS
/// builds set up their frame 252 steps in, counting the stubs they outline.
const PROLOGUE: usize = 320;
/// A `call rel32` or `call [rip + slot]`, the calls `hook_call` redirects.
const CALL_LENS: [u8; 2] = [5, 6];
/// How many steps before the wrap call set up its arguments.
const SETUP: usize = 8;
/// The most arguments the runtime's detour forwards.
pub const MOST_ARGS: usize = 8;

/// The one call that takes the render's return slot and two of the render's
/// locals, the stack `Div` and the `Rc`, as its arguments, set up by the steps
/// just before it.
fn wrap_call(isa: Isa, steps: &[Step]) -> Result<(usize, usize), String> {
   let (Some(slot_reg), Some(div_reg), Some(rc_reg)) =
      (isa.slot(), isa.slot_arg(0), isa.slot_arg(1))
   else {
      return Err("no argument registers".to_owned());
   };
   // Windows arm64 frames over a page address their locals from a copy of
   // `sp` taken after `__chkstk`.
   let prologue = &steps[..steps.len().min(PROLOGUE)];
   let sp_copy = prologue.iter().find_map(|step| {
      match step.op {
         Op::Move { dst, src } if src == isa.sp() && isa == Isa::Aarch64 => Some(dst),
         _ => None,
      }
   });
   let frames = [
      Some(isa.sp()),
      sp_copy,
      (isa == (Isa::X86_64 { win64: true })).then_some(RBP),
   ];
   // Where the slot is in `slot_reg`, kept in a callee-saved register or
   // spilled to the frame and reloaded.
   let mut held = vec![false; steps.len()];
   let mut at = 0;
   flow::follow(isa, steps, slot_reg, |_, holds| {
      held[at] = holds(slot_reg);
      at += 1;
   });
   // The steps setting up the call at `at`: those after the previous call.
   let setup = |at: usize| {
      let from = at.saturating_sub(SETUP);
      let after = steps[from..at]
         .iter()
         .rposition(|step| matches!(step.op, Op::Call(_)))
         .map_or(from, |call| from + call + 1);
      &steps[after..at]
   };
   // What last wrote `reg` among `steps`.
   let last_write = |steps: &[Step], reg: Reg| {
      steps
         .iter()
         .rposition(|step| step.writes & 1 << reg != 0)
         .map(|at| (at, steps[at].op))
   };
   // Whether `reg` holds the address of one of the frame's locals, which
   // arm64 forms in two adds past 4 KB.
   let local = |steps: &[Step], reg: Reg| {
      let mut steps = steps;
      loop {
         match last_write(steps, reg) {
            Some((_, Op::Offset { base, .. })) if frames.contains(&Some(base)) => return true,
            Some((at, Op::Offset { base, .. })) if base == reg => steps = &steps[..at],
            _ => return false,
         }
      }
   };
   // 2.0.101917 moves the stack `Div`'s address in from a callee-saved
   // register set before earlier calls.
   let saved_local = |at: usize, reg: Reg| {
      match last_write(setup(at), reg) {
         Some((_, Op::Move { src, .. })) if isa.caller_saved() & 1 << src == 0 => {
            local(&steps[..at], src)
         },
         _ => false,
      }
   };
   let sites = steps
      .iter()
      .enumerate()
      .filter(|&(at, call)| {
         let setup = setup(at);
         matches!(call.op, Op::Call(_))
            && (isa == Isa::Aarch64 || CALL_LENS.contains(&call.len))
            && held[at]
            && (local(setup, div_reg) || saved_local(at, div_reg))
            && local(setup, rc_reg)
      })
      .filter_map(|(_, call)| {
         match call.op {
            Op::Call(target) => Some((call.at, target)),
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   match sites[..] {
      [site] => Ok(site),
      _ => Err(format!("{} wrap calls, not 1", sites.len())),
   }
}

/// Discord's `Node` GPUI-component bridge: builds a keyed component leaf
/// wrapping an `Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>` with a fresh
/// fallback node, and pushes it onto a `Node`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeComponent {
   /// `() -> node`, a fresh fallback node.
   pub node_new:  usize,
   /// `(out, key_ptr, key_len, rc, vtable, fallback_node) -> out`.
   pub component: usize,
   /// `(node, &component) -> node`, moving the component into `node`.
   pub push:      usize,
}

/// Where `MountSlot::AccountActions` buttons join the account row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AccountActions {
   /// Pre-2.0.101321 builds draw the account row as GPUI `Div`s inside the
   /// `user-panels` render, naming the microphone pair `account-input-pair`
   /// through `Div::id`.
   DivId,
   /// From 2.0.101321 the account row is a `Node` tree: `pair` builds the
   /// input (`0`) and output (`1`) button pairs, and `append` is the call
   /// adding the input pair to the actions row through `child_node`.
   Node {
      pair:       usize,
      append:     usize,
      child_node: usize,
      component:  NodeComponent,
   },
}

/// How many steps after a pair builder call its `child_node` append sits.
const PAIR_APPEND_REACH: usize = 16;

/// Locates where `MountSlot::AccountActions` buttons attach in the account row.
pub fn account_actions(ix: &Index<'_>) -> Found<AccountActions> {
   let panel = user_panels(ix)?;
   let input_pairs = funcs_loading(ix, b"account-input-pair");
   if panel.anchor == Anchor::Stack {
      return Ok(AccountActions::DivId);
   }

   let mutes = funcs_loading(ix, b"user-panel-mute");
   let pair = input_pairs
      .and(&mutes)
      .one("account input pair builder")?;
   let row = pair.callers().one("account row builder")?;
   let steps = row.flat_steps();
   let calls = steps
      .iter()
      .enumerate()
      .filter_map(|(at, step)| {
         let Op::Call(target) = step.op else {
            return None;
         };
         let resolved = row.through_outlined(target).unwrap_or(target);
         (resolved == pair.start).then_some(at)
      })
      .collect::<Vec<_>>();
   let [first, second] = calls[..] else {
      return Err(format!(
         "account row builder {row:?} calls pair builder {pair:?} {} times, not 2",
         calls.len()
      ));
   };
   let next_call = |after: usize| {
      steps[after + 1..]
         .iter()
         .take(PAIR_APPEND_REACH)
         .find_map(|step| {
            let Op::Call(target) = step.op else {
               return None;
            };
            let resolved = row.through_outlined(target).unwrap_or(target);
            Some((step.at, step.len, resolved))
         })
   };
   let (append, len, child0) =
      next_call(first).ok_or("no child_node call after account input pair")?;
   let (_, _, child1) = next_call(second).ok_or("no child_node call after account output pair")?;
   if child0 != child1 {
      return Err(format!(
         "account pairs append through different callees ({child0:#x} vs {child1:#x})"
      ));
   }
   if ix.isa != Isa::Aarch64 && !CALL_LENS.contains(&len) {
      return Err(format!(
         "account pair append call at {append:#x} is {len} bytes"
      ));
   }
   let component = node_component(ix)?;
   Ok(AccountActions::Node {
      pair: pair.start,
      append,
      child_node: child0,
      component,
   })
}

/// Every function loading `text` directly (pooled or NUL-terminated).
fn funcs_loading<'ix>(ix: &'ix Index<'ix>, text: &[u8]) -> crate::index::Funcs<'ix> {
   ix.funcs(
      ix.text(text)
         .into_iter()
         .flat_map(|hit| ix.loads_of(hit..hit + 1))
         .map(|(site, _)| site),
   )
}

/// Locates [`NodeComponent`] from Discord's tiny `row-ring` wrapper, which
/// constructs a fallback node, wraps a GPUI closure with key `"row-ring"`, and
/// pushes that component onto a `Node`.
fn node_component(ix: &Index<'_>) -> Found<NodeComponent> {
   let hits = ix.text(b"row-ring");
   let ring = funcs_loading(ix, b"row-ring").one("row-ring component builder")?;
   let steps = ring.flat_steps();
   let load_at = steps
      .iter()
      .position(|step| matches!(step.op, Op::Addr { target, .. } if hits.contains(&target)))
      .ok_or_else(|| format!("row-ring builder {ring:?} does not load row-ring"))?;

   let call_at = |step: &Step| {
      match step.op {
         Op::Call(target) => Some(ring.through_outlined(target).unwrap_or(target)),
         _ => None,
      }
   };
   let node_new = steps[..load_at]
      .iter()
      .rev()
      .find_map(call_at)
      .ok_or("no node_new call before row-ring")?;
   if steps[..load_at]
      .iter()
      .filter_map(call_at)
      .filter(|&callee| callee == node_new)
      .count()
      < 2
   {
      return Err(format!(
         "row-ring builder {ring:?} does not reuse node_new {node_new:#x}"
      ));
   }
   let mut after = steps[load_at + 1..].iter().filter_map(call_at);
   let wrapper = after
      .next()
      .ok_or("no component wrapper call after row-ring")?;
   let push = after.next().ok_or("no node push call after row-ring")?;

   let wrapper_func = ix.func(wrapper)?;
   let wrapper_steps = wrapper_func.flat_steps();
   // On arm64 the wrapper tail-calls the constructor; x86 calls it and returns.
   let tail = wrapper_steps.iter().find_map(|step| {
      match step.op {
         Op::Jump(target) if !(wrapper_func.start..wrapper_func.end).contains(&target) => {
            Some(wrapper_func.through_outlined(target).unwrap_or(target))
         },
         _ => None,
      }
   });
   let component = if let Some(target) = tail {
      target
   } else {
      let ret_at = wrapper_steps
         .iter()
         .rposition(|step| step.op == Op::Ret)
         .unwrap_or(wrapper_steps.len());
      wrapper_steps[..ret_at]
         .iter()
         .rev()
         .find_map(|step| {
            let Op::Call(target) = step.op else {
               return None;
            };
            Some(wrapper_func.through_outlined(target).unwrap_or(target))
         })
         .ok_or_else(|| format!("row-ring wrapper {wrapper:#x} calls no component constructor"))?
   };

   if component == wrapper || push == wrapper || node_new == push {
      return Err(format!(
         "row-ring component calls are not distinct (new={node_new:#x}, ctor={component:#x}, \
          push={push:#x})"
      ));
   }
   Abi::sret(&[Arg::Ptr, Arg::Scalar, Arg::Ptr, Arg::Ptr, Arg::Ptr]).check(
      ix,
      "NodeComponent::new",
      component,
   )?;
   Abi::plain(&[Arg::Ptr, Arg::Ptr]).check(ix, "NodeComponent::push", push)?;
   Ok(NodeComponent {
      node_new,
      component,
      push,
   })
}

#[cfg(all(test, desktop_locators))]
mod tests {
   use phoenix_hook::image::{
      Format,
      FunctionStarts,
   };

   use super::*;
   use crate::index::test_image::{
      BASE,
      image,
   };

   /// Stable 2.0.102170's user panel render (`0x148d55eea`) through its call
   /// handing argument 5 (`r13`, from `[rbp+3AA8h]`) and the App, argument 6
   /// (`r14`, from `[rbp+3AB0h]`), to `0x14a41b46e`.
   #[rustfmt::skip]
   const RENDER: [u8; 0x116] = [
      0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0xB8, 0xB8, 0x3A, 0x00,
      0x00, 0xE8, 0x80, 0xCD, 0xBB, 0x0A, 0x48, 0x29, 0xC4, 0x48, 0x8D, 0xAC, 0x24, 0x80, 0x00, 0x00,
      0x00, 0x44, 0x0F, 0x29, 0xBD, 0x20, 0x3A, 0x00, 0x00, 0x44, 0x0F, 0x29, 0xB5, 0x10, 0x3A, 0x00,
      0x00, 0x44, 0x0F, 0x29, 0xAD, 0x00, 0x3A, 0x00, 0x00, 0x44, 0x0F, 0x29, 0xA5, 0xF0, 0x39, 0x00,
      0x00, 0x44, 0x0F, 0x29, 0x9D, 0xE0, 0x39, 0x00, 0x00, 0x44, 0x0F, 0x29, 0x95, 0xD0, 0x39, 0x00,
      0x00, 0x44, 0x0F, 0x29, 0x8D, 0xC0, 0x39, 0x00, 0x00, 0x44, 0x0F, 0x29, 0x85, 0xB0, 0x39, 0x00,
      0x00, 0x0F, 0x29, 0xBD, 0xA0, 0x39, 0x00, 0x00, 0x0F, 0x29, 0xB5, 0x90, 0x39, 0x00, 0x00, 0x48,
      0xC7, 0x85, 0x88, 0x39, 0x00, 0x00, 0xFE, 0xFF, 0xFF, 0xFF, 0x4C, 0x89, 0x8D, 0xA8, 0x36, 0x00,
      0x00, 0x4C, 0x89, 0xC6, 0x48, 0x89, 0x8D, 0xB8, 0x37, 0x00, 0x00, 0x8B, 0x42, 0x10, 0x8B, 0x4A,
      0x14, 0x4C, 0x8B, 0x42, 0x18, 0x49, 0x83, 0xF8, 0xFF, 0x74, 0x0B, 0xF0, 0x49, 0xFF, 0x40, 0x08,
      0x0F, 0x8E, 0xBC, 0x57, 0x00, 0x00, 0x4C, 0x8B, 0xB5, 0xB0, 0x3A, 0x00, 0x00, 0x4C, 0x8B, 0xAD,
      0xA8, 0x3A, 0x00, 0x00, 0x4C, 0x8D, 0x4A, 0x18, 0x4C, 0x89, 0x8D, 0x88, 0x36, 0x00, 0x00, 0x48,
      0x89, 0x95, 0x30, 0x37, 0x00, 0x00, 0x0F, 0x10, 0x42, 0x20, 0x48, 0x8D, 0x95, 0xD8, 0x36, 0x00,
      0x00, 0x0F, 0x11, 0x42, 0x08, 0x89, 0x42, 0xF8, 0x89, 0x4A, 0xFC, 0x4C, 0x89, 0x02, 0xC6, 0x85,
      0x0B, 0x39, 0x00, 0x00, 0x01, 0x4C, 0x89, 0xE9, 0x4C, 0x89, 0xF2, 0xE8, 0xD4, 0x8A, 0x6C, 0x01,
      0x90, 0xC6, 0x85, 0x0B, 0x39, 0x00, 0x00, 0x01, 0x48, 0x89, 0xC1, 0x4D, 0x89, 0xF0, 0xE8, 0x33,
      0xA2, 0xFE, 0xFF, 0x90, 0xC6, 0x85, 0x0B, 0x39, 0x00, 0x00, 0x01, 0x4C, 0x89, 0xE9, 0x4C, 0x89,
      0xF2, 0xE8, 0x6E, 0x54, 0x6C, 0x01,
   ];
   /// 102170's `0x14a41b46e` through its reads of its receiver at `+0x3958` to
   /// `+0x3970`.
   #[rustfmt::skip]
   const CALLEE: [u8; 0x2A] = [
      0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x68, 0x48, 0x89, 0xD6, 0x8B,
      0xA9, 0x58, 0x39, 0x00, 0x00, 0x44, 0x8B, 0xB9, 0x5C, 0x39, 0x00, 0x00, 0x0F, 0x10, 0x81, 0x60,
      0x39, 0x00, 0x00, 0x0F, 0x10, 0x89, 0x70, 0x39, 0x00, 0x00,
   ];
   /// Where the callee's four field offsets sit in [`CALLEE`].
   const FIELDS: [usize; 4] = [0x11, 0x18, 0x1F, 0x26];
   const CALLEE_AT: usize = 0x120;
   /// The function starts after the code.
   const DATA_AT: usize = 0x160;

   /// [`window_arg`] of [`RENDER`], its last call retargeted at `callee`.
   fn window_of(callee: &[u8]) -> Option<usize> {
      let mut code = vec![0xCC; DATA_AT];
      code[..RENDER.len()].copy_from_slice(&RENDER);
      code[RENDER.len()] = 0xC3;
      let rel = i32::try_from(CALLEE_AT).unwrap() - i32::try_from(RENDER.len()).unwrap();
      code[RENDER.len() - 4..RENDER.len()].copy_from_slice(&rel.to_le_bytes());
      code[CALLEE_AT..CALLEE_AT + callee.len()].copy_from_slice(callee);
      code[CALLEE_AT + callee.len()] = 0xC3;
      // ULEB deltas from `BASE - 1`: the render, the callee, the data.
      code.extend_from_slice(&[0x01, 0xA0, 0x02, 0x40, 0x00]);
      let mut image = image(Format::Pe, code);
      image.function_starts = Some(FunctionStarts::new(BASE + DATA_AT, 5, BASE - 1));
      let ix = Index::new(&image, Isa::X86_64 { win64: true });
      let render = ix.func(BASE).unwrap();
      window_arg(&ix, &render, 7)
   }

   /// The argument handed with the App to a callee reading it past 4 KB is the
   /// Window.
   #[test]
   fn window_is_the_argument_read_far_with_the_app() {
      assert_eq!(window_of(&CALLEE), Some(5));
   }

   /// The same call to a callee reading only near fields proves nothing.
   #[test]
   fn a_near_read_proves_no_window() {
      let mut callee = CALLEE;
      for at in FIELDS {
         callee[at..at + 4].copy_from_slice(&0x18u32.to_le_bytes());
      }
      assert_eq!(window_of(&callee), None);
   }
}
