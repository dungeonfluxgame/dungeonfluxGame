# Rust Style Guide

Date: 2026-12-09
Status: Required for all Rust code in this repository alongside [Coding style](coding-style.md) and the root `rustfmt.toml`.

This document defines the concrete, language-level Rust style rules for `dungeonfluxGame` (Rust 2024 edition, pinned toolchain `1.98.1` in `rust-toolchain.toml`). It complements [Coding style](coding-style.md), which governs architecture, product patterns, domain vocabulary, and review criteria. Where architectural or product rules apply (server-authoritative thin client, OTEL/audit logging, swappable edges, SRD 5.2.1 rules), `coding-style.md` and `AGENTS.md` govern.

Every rule in sections 1 through 7 is designed to be applied safely during both new development and **behavior-preserving style cleanup passes** (see Section 8).

---

## 1. Formatting and File Layout

Formatting is mechanical and owned by `rustfmt` using the repository's root `rustfmt.toml`:

```toml
style_edition = "2024"
max_width = 100
tab_spaces = 4
hard_tabs = false
newline_style = "Unix"
```

- **Line width:** Maximum **100 columns** on every `.rs` line (`development/hygiene-check.py` fails on lines > 100 columns). The sole exception is a single unwrappable string literal (for example, a long URL or model instruction piece that cannot split cleanly); split multi-sentence model instructions with `concat!`.
- **Line endings & whitespace:** Unix LF (`\n`) only, 4-space indentation, no tabs, no trailing whitespace, and a single trailing newline at EOF.
- **Encoding:** Plain ASCII unless the file already requires non-ASCII characters (for example, localized copy or typography in fixtures).
- **Formatting scope:** Run `rustfmt` only on files you created or edited. Never reformat unrelated files in a feature diff.
- **Module files:** Prefer `feature.rs` + `feature/<child>.rs` over `mod.rs`. Keep substantial tests in `<module>_tests.rs` declared via `#[cfg(test)] mod <module>_tests;`; keep small inline test modules (`#[cfg(test)] mod tests`) concise.

---

## 2. Import Ordering and Grouping

Group `use` statements at the top of each module into **four logical blocks**, separated by a single blank line, in this exact order:

1. **Standard library:** `std::`, `core::`, `alloc::`
2. **External crates:** third-party dependencies (`serde`, `tokio`, `tonic`, `web_sys`, etc.)
3. **Workspace crates:** internal crates (`df_*`, `countersplat_*`)
4. **Local crate:** `crate::`, `super::`, `self::`

```rust
use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use df_types::{MemberId, SessionId};

use crate::limits::MAXIMUM_ENTRIES;
use super::state::SceneState;
```

Rules:
- **2024 version-sort:** Within each group, let `rustfmt` (`style_edition = "2024"`) sort paths using natural numeric ordering (`NonZeroU8`, `NonZeroU16`, `NonZeroU32`) and uppercase-before-lowercase symbol ordering.
- **No unused imports:** Remove dead `use` items immediately; never leave `#[allow(unused_imports)]` for future callers.
- **No wildcard imports (`use foo::*;`):** Import symbols explicitly so readers and search tools can trace provenance. Wildcard imports are allowed only inside `#[cfg(test)]` modules (`use super::*;`) or explicit `prelude::*` modules.
- **No duplicate import paths:** Merge multiple items from the same module path cleanly (`use std::fmt::{self, Display, Formatter};`).

---

## 3. Naming Conventions (RFC 430 + Domain Rules)

Follow Rust RFC 430 (`C-CASE`) and the repository's naming conventions:

| Construct | Case | Examples |
| --- | --- | --- |
| Types, traits, enums, variants, type params | `UpperCamelCase` | `SessionId`, `AbilityCheckError`, `NpcReply` |
| Modules, functions, methods, variables, fields | `snake_case` | `place_creation`, `judge_local_reference`, `opened_ms` |
| Constants, statics | `SCREAMING_SNAKE_CASE` | `MAXIMUM_ENTRIES`, `ACTION_HOLD_MS`, `QUEUE_CAPACITY` |
| Acronyms in `UpperCamelCase` | Treat as words | `HttpClient`, `RpcError`, `NpcId`, `SrdCreature` (not `HTTPClient`) |

Rules:
- **Descriptive identifiers:** Avoid single-letter variable names outside short loop indices (`i`, `j`), geometric/grid coordinates (`x`, `y`, `z`), or standard generic parameters (`T`, `E`, `K`, `V`).
- **Booleans read as true statements:** `is_open`, `has_voice`, `publicly_visible`. Avoid negated names (`not_ready`) and vague `flag`/`status` booleans.
- **Units in numeric names:** Suffix non-count numbers with their unit (`_ms`, `_s`, `_bytes`, `_cp`, `_micro_dollars`, `_permille`, `_percent`, `_px`, `_share`). `Duration` needs no suffix.
- **Error and outcome suffixes:** `*Error` for types returned in `Err`, `*Cause` for closed failure-cause enums inside an error, `*Reason` for non-failure decision reasons, `*Problem` for non-fatal findings.
- **Approved abbreviations:** `id`, `ms`, `cp`, `rpc`, `npc`, `ref`. Spell out other words (`maximum`, `minimum`, `index`, `config` only where already established).
- **Module names:** Nouns for a single responsibility; never create `utils`, `helpers`, `common`, `manager`, or `misc`.
- **Conversion prefixes (Rust API Guidelines `C-CONV`):** `as_` (cheap borrowed view), `to_` (expensive owned conversion), `into_` (consuming owned conversion).

---

## 4. Visibility, Attributes, and API Hygiene

- **Narrowest visibility by default:** Prefer private -> `pub(super)` -> `pub(in crate::...)` -> `pub(crate)` -> `pub`. Every `pub` item is a contract; re-export from `lib.rs` only what downstream crates consume.
- **Unsafe code policy:**
  - Crates that do not require `unsafe` should declare `#![forbid(unsafe_code)]` at the crate root (`lib.rs` / `main.rs`).
  - Crates with justified FFI, WASM, or low-level interop must isolate `unsafe` in a dedicated module with a `// SAFETY: ...` comment on every `unsafe` block explaining the invariant upheld. Never write `unsafe impl Send` or `Sync` to bypass runtime or WASM bounds.
- **Canonical `#[derive(...)]` ordering:** Order standard library derives consistently by trait family, followed by external proc-macro derives:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
  ```
  *(Omit traits that do not apply. Do not reorder custom proc-macro derives if their expansion order is significant.)*
- **`#[must_use]`:** Apply `#[must_use]` to pure constructors, builder methods, and value-returning functions whose discarded return value is almost certainly a bug. When adding `#[must_use]` in a cleanup pass, verify no existing caller intentionally ignores the value.
- **Suppression hygiene:** Every `#[allow(...)]` or `#[expect(...)]` must be placed on the smallest possible item (never crate-wide unless justified at the root) and MUST include `reason = "..."` explaining the invariant (`hygiene-check.py` rejects bare `#[allow(...)]`). Prefer fixing the warning over suppressing it.

---

## 5. Idiomatic Rust and Clippy Cleanliness

All touched crates must pass `cargo clippy -p <crate> --all-targets -- -D warnings` (and `cargo check -p <crate> --target wasm32-unknown-unknown` for WASM client crates).

- **Borrowing over unnecessary ownership:** Accept `&str`, `&[T]`, or `&Path` instead of `&String`, `&Vec<T>`, or `&PathBuf` on internal helpers. Avoid `.clone()` when a borrow suffices.
- **Control-flow clarity:**
  - Prefer `let ... else { return ...; }` for extract-or-return guard clauses.
  - Prefer `matches!(value, Pattern)` over `match value { Pattern => true, _ => false }`.
  - Prefer `?` propagation over verbose `match` blocks that merely forward `Err` or `None`.
  - Avoid needless `return` on final expressions, needless borrows (`&*x`), and redundant closures (`|x| f(x)` -> `f`).
  - Keep nesting shallow (aim `<= 3` levels) using early returns and guard clauses.
- **Numeric conversions:** Prefer `TryFrom` / `try_into()` or checked/saturating arithmetic over lossy `as` casts on untrusted or runtime values.
- **Zero leftovers:** No commented-out code, no `dbg!()`, `todo!()`, or `unimplemented!()` left in source files.
- **No `println!` / `eprintln!` in library code:** Application diagnostics and audit events go through the shared OTEL / `EventLog` / `actor::record_audit_line` path (`hygiene-check.py` blocks `print*!` macros outside binaries and tests).

---

## 6. Error Handling, Ownership, and Async Safety

- **Typed errors:** Every module or crate boundary exposes a typed `<Subject>Error` enum implementing `Display` (lowercase sentence, parameter named `formatter`) and `std::error::Error`. Preserve source errors rather than discarding or stringifying them.
- **No runtime panics on external input:** Never use `.unwrap()`, `.expect()`, or unchecked slice indexing (`slice[i]`) on paths fed by players, network, storage, or external providers. Use `.get(...)`, pattern matching, and typed `Result` returns. (Tests may `unwrap`.)
- **No silent error swallowing:** `let _ = ...;` or `.ok()` on a `Result` is allowed only when failure is genuinely irrelevant or already logged, accompanied by a brief comment stating why.
- **Async lock hygiene:** Never hold a synchronous lock guard (`std::sync::MutexGuard`, `RwLockGuard`) across an `.await` point. Snapshot data, drop the guard, then `.await`.
- **Bounded, owned async work:** No detached `tokio::spawn`; tasks belong to an owner (`JoinSet`, stored `JoinHandle`, or abort-on-drop guard). Every external I/O or provider call carries an explicit deadline. Collections and channels that grow with play must be bounded.

---

## 7. Documentation and Comments

- **Module docs (`//!`):** Place a concise `//!` doc comment at the top of crate roots and contract-bearing modules stating what the module owns, key invariants, and what it intentionally does not do.
- **Item docs (`///`):** Document public (`pub`) types, traits, functions, and non-obvious enum variants or struct fields with 1–2 crisp lines covering contract, units, and error conditions. Omit redundant docs on self-explanatory getters or trivial variants unless listed in `planning/built-interfaces.md`.
- **Inline comments (`//`):** Explain **why**, never **what**. Keep comments only for:
  1. Non-obvious rationale or why a simpler alternative is wrong.
  2. Invariants (ordering, lock scope, bounds, units).
  3. Rules citations (SRD 5.2.1 page and rule).
  4. Dated owner decisions (e.g., `// Owner decision (2026-11-29): ...`).
  5. `// SAFETY: ...` proofs on `unsafe` blocks.
- **No noise:** Delete ASCII section banners, divider lines (`// =======`), and comments that merely restate the next line of code.
- **Tracked TODOs only:** Use `TODO(ID): <what is deferred>` with a tracked issue/plan ID (e.g., `TODO(DEV-12)`). Bare `TODO`, `FIXME`, and `XXX` fail `hygiene-check.py`.

---

## 8. Zero Behavior Change Checklist (Style-Cleanup Passes)

When executing a dedicated style-cleanup pass across existing `.rs` files, **runtime behavior must remain 100% identical**. Every worker MUST verify all items below before handoff:

- [ ] **No public API changes:** Do not rename, remove, or alter the signature, visibility, or generic bounds of any `pub` item, trait method, or crate re-export.
- [ ] **No wire/serialization changes:** Do not rename structs, fields, or enum variants that derive `Serialize`/`Deserialize` or map to protobuf/SQL, and do not change `#[serde(...)]` attributes.
- [ ] **No observable string changes:** Do not change `Display` messages, error text, audit line formats (`AREA verb key=value`), CLI usage strings, or prompt/instruction constants.
- [ ] **No semantic control-flow changes:** Do not alter side-effect evaluation order, short-circuiting, lock-release timing, numeric overflow/rounding semantics, or `Hash`/`Ord` behavior.
- [ ] **No test weakening:** Never delete, skip, or relax an existing test assertion.
- [ ] **Safe refactors only:** Limit edits to `rustfmt` layout, 4-group import ordering, removing unused imports/dead private code/commented-out code, adding `reason = "..."` to existing `#[allow]` (or fixing the lint cleanly), narrow private visibility tightening, mechanical Clippy idioms (`matches!`, `let ... else`, removing needless `return`/borrows/clones that preserve semantics), and doc/comment hygiene.
- [ ] **Verification gates pass:**
  1. `rustfmt --check` (via `cargo fmt -- --check` on touched files)
  2. `cargo clippy -p <crate> --all-targets -- -D warnings`
  3. `cargo test -p <crate>`
  4. `cargo check -p <crate> --target wasm32-unknown-unknown` (for WASM crates)
  5. `py -3 development/hygiene-check.py` returns `RESULT PASS`
