//! The two link checks `phoenix.ui.alwaysTrust` turns off, web's
//! `MaskedLinkStore.isTrustedDomain` and `isSuspiciousDownload`.
//!
//! `ops-chat/src/masked_links.rs` sorts a clicked link: after the
//! `markup::suspicious_download` check (a `Some(file name)` asks "Potentially
//! Dangerous Download") and the blocked-domain one, a web link whose domain
//! the trusted-domain check refuses gets the "Leaving Discord" dialog. That
//! check is `(&ctx, url: &str, matcher: fn) -> bool`, called twice with a
//! different matcher function in its fourth argument (PTB 101505 has no
//! matcher and takes three). The suspicious-download
//! check is `(out: &mut Option<String>, url: &str)`, `None` being `u64::MAX`
//! in the first word.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Op,
   },
};

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Links {
   /// `is_trusted_domain(&ctx, url_ptr, url_len, matcher) -> bool`.
   pub trusted_domain:      usize,
   /// `suspicious_download(out, url_ptr, url_len) -> out`.
   pub suspicious_download: usize,
   /// The RPC `OPEN_EXTERNAL_LINK` check, `(&ctx, url_ptr, url_len) -> bool`:
   /// the trusted-domain check with its matcher called inline. `None` on
   /// builds without a matcher or where it is not the matcher's one caller.
   #[serde(default)]
   pub rpc_trusted:         Option<usize>,
}

/// How far before a call the matcher's `lea` may sit.
const MATCHER_REACH: usize = 4;

pub fn links(ix: &Index<'_>) -> Found<Links> {
   let download = suspicious_download(ix)?;
   let sorter = download
      .callers()
      .and(&ix.source("ops-chat/src/masked_links.rs"))
      .one("masked link sorter")?;
   let (trusted_domain, matchers) = trusted_domain(ix, &sorter)?;
   Ok(Links {
      trusted_domain,
      suspicious_download: download.start,
      rpc_trusted: rpc_trusted(ix, &matchers, trusted_domain),
   })
}

/// The one function, other than `trusted`, that calls one of the sorter's
/// domain matchers itself and reads the settings' trusted list ([`LIST`]):
/// the RPC link check, which inlines the trusted-domain check.
fn rpc_trusted(ix: &Index<'_>, matchers: &[usize], trusted: usize) -> Option<usize> {
   let mut found = matchers
      .iter()
      .filter_map(|&matcher| ix.func(matcher).ok())
      .flat_map(|matcher| matcher.callers().into_iter())
      .filter(|caller| caller.start != trusted)
      .filter(|caller| {
         caller
            .steps()
            .iter()
            .any(|step| matches!(step.op, Op::Offset { offset: LIST, .. }))
      })
      .map(|caller| caller.start)
      .collect::<Vec<_>>();
   found.sort_unstable();
   found.dedup();
   match found.as_slice() {
      &[one] => Some(one),
      _ => None,
   }
}

/// The one function in `suspicious_download.rs` that reads its host
/// allowlist's `/downloads/` path.
fn suspicious_download<'ix>(ix: &'ix Index<'ix>) -> Found<Func<'ix>> {
   ix.literal(b"/downloads/")
      .and(&ix.source("markup/src/suspicious_download.rs"))
      .one("suspicious download check")
}

/// The function `sorter` calls with code in its fourth argument, at least
/// twice and always the same one, and the code it passes (the matchers).
fn trusted_domain(ix: &Index<'_>, sorter: &Func<'_>) -> Found<(usize, Vec<usize>)> {
   let matcher = ix
      .isa
      .arg(3)
      .ok_or_else(|| "no register for a fourth argument".to_owned())?;
   let steps = sorter.steps();
   let mut found = Vec::new();
   let mut matchers = Vec::new();
   for (at, step) in steps.iter().enumerate() {
      let Some(callee) = sorter.callee(step) else {
         continue;
      };
      let passed = steps[at.saturating_sub(MATCHER_REACH)..at]
         .iter()
         .filter_map(|before| match before.op {
            Op::Addr { reg, target } if reg == matcher && ix.image.is_code(target) => Some(target),
            _ => None,
         })
         .collect::<Vec<_>>();
      if !passed.is_empty() {
         found.push(callee);
         matchers.extend(passed);
      }
   }
   found.dedup();
   matchers.sort_unstable();
   matchers.dedup();
   match found.as_slice() {
      [] => reads_trusted_list(ix, sorter)
         .map(|one| (one, Vec::new()))
         .map_err(|err| format!("{sorter:?} passes no function to a call, and {err}")),
      &[one] => {
         let calls = steps
            .iter()
            .filter(|step| sorter.callee(step) == Some(one))
            .count();
         if calls < 2 {
            return Err(format!("{sorter:?} calls the trusted-domain check {one:#x} {calls} time"));
         }
         Ok((one, matchers))
      },
      many => Err(format!("{sorter:?} passes functions to {} calls: {many:x?}", many.len())),
   }
}

/// The settings fields the trusted-domain check opens with: Discord's own
/// trusted list, `&list` then its pointer and length.
const LIST: isize = 0x148;
/// How many steps into a callee [`LIST`] must be read.
const LIST_REACH: usize = 24;

/// Builds before the matcher argument (PTB 101505) take `(&ctx, url_ptr,
/// url_len)`: the one function `sorter` calls whose head takes the address
/// of the settings' trusted list and loads the two words after it.
fn reads_trusted_list(ix: &Index<'_>, sorter: &Func<'_>) -> Found<usize> {
   let mut callees = sorter.calls();
   callees.sort_unstable();
   callees.dedup();
   let reads = |start: usize| {
      let Ok(func) = ix.func(start) else {
         return false;
      };
      let head = func.head(LIST_REACH);
      let has = |want: &dyn Fn(&Op) -> bool| head.iter().any(|step| want(&step.op));
      has(&|op| matches!(op, Op::Offset { offset: LIST, .. }))
         && has(&|op| matches!(op, Op::Load { offset, size: 8, .. } if *offset == LIST + 8))
         && has(&|op| matches!(op, Op::Load { offset, size: 8, .. } if *offset == LIST + 16))
   };
   let found = callees
      .into_iter()
      .filter(|&callee| reads(callee))
      .collect::<Vec<_>>();
   match found.as_slice() {
      &[one] => Ok(one),
      [] => Err("no callee reads the trusted list".to_owned()),
      many => Err(format!("{} callees read the trusted list: {many:x?}", many.len())),
   }
}
