# FourCord — Agent Rules

Plugin/theme layer injected into Discord Phoenix (Discord's native Rust/GPUI client).
Stack: Rust 2024 workspace · GPUI · QuickJS + wasmtime plugin runtime · standalone JS plugins.
Plugin API source of truth: `crates/runtime/phoenix.d.ts`.

## 1. Context budget (MOST IMPORTANT)
Never explore the repo to "get oriented". Context comes from these files, in order:
1. `AI_HANDOFF.md` — current state, open bugs, last task. Read FIRST, every session.
2. `docs/PROJECT_MAP.md` — crates, entry points, build/test commands. Do NOT re-derive it.
3. Only then: the specific files the task touches.

Hard rules:
- No recursive directory listings, no "read every file in X", no whole-crate reads.
- Locate with `Grep` (symbol/string) or `Glob` (path) first; then `Read` with `offset`/`limit`.
  Files > 800 lines (`modal.rs`, `js/ui.rs`, `gpui.rs`, `locate.rs`, `imports.rs`, `inject/main.rs`…):
  ALWAYS grep for the line, then read ±60 lines. Never read them whole.
- Never re-read a file already read in this task unless it changed.
- Don't read `Cargo.lock`, `target/`, generated files, or images.
- Build feedback: `cargo check -p <crate>`, never the whole workspace unless needed. Filter output
  to errors (`2>&1 | Select-String '^(error|warning: unused)'`).
- Phoenix feature `X` usually lives in `runtime-desktop/src/X.rs` + `sigs/src/locate/X.rs`; start there.
- Replies: short. No architecture recap, no restating the plan, no alternatives not asked for.

## 2. Workflow
1. Read `AI_HANDOFF.md`. If the task is a bug: get the exact error/log first.
2. Diagnose → state root cause in one sentence → short plan.
3. Change the minimum number of files; follow surrounding conventions (comment style, naming,
   error handling). Clippy `pedantic`+`nursery` are on; `unsafe_op_in_unsafe_fn` is deny —
   every `unsafe` block needs a `// SAFETY:` reason consistent with nearby code.
4. Verify: `cargo check -p <crate>` then the crate's tests. Plugin JS changed →
   `powershell -File scripts/official-index.ps1` then `cargo test -p phoenix-runtime`.
5. Never claim success without the command output proving it.
6. Update `AI_HANDOFF.md` (short; replace stale lines, don't append history).

## 3. Plugin / API rules
- Use only APIs declared in `phoenix.d.ts`. Grep it for the name; never read it whole (2k lines).
- Never invent APIs. A needed API that doesn't exist = ask (it means Rust runtime work).
- New/changed runtime API → update `phoenix.d.ts` in the same change.
- User-facing strings: Turkish + English (see `runtime/src/i18n.rs`); `tests/i18n_coverage.rs` checks it.

## 4. Safety
- Never commit, push, tag, or open PRs without explicit permission.
- Never install/copy DLLs into Discord, run the injector, or kill Discord without permission.
- Never touch unrelated features; never reformat untouched code.
- Ask before architectural decisions (new crate, new dependency, new hook strategy, API shape)
  and when requirements are ambiguous.
- Signature/hook code (`sigs/`, `hook/`) breaks silently on new Discord builds: changes there
  need `sigscan` evidence or an explicit "unverified" note.

## 5. Response format
Return only (omit empty items):
1. Root cause
2. Files changed
3. Fix
4. Tests run (command + result)
5. Remaining problems / next action
