# rust_language_development_upkeep.md

A living register of places where Foretias uses a **stable-Rust workaround** for something the language
(or a nightly feature) may later do better. Each item records what we do today, what we are waiting for,
how to decide when to switch, and where to watch upstream.

This file is not a rule book — `rust_instructions.md` is. When an item here is adopted, the rule change
goes into `rust_instructions.md` and the item moves to **Resolved** below.

**Created:** 2026-12-15, Redundancy Elimination Phase 17 (from REDUNDANCY_ELIMINATION_SPEC.md M3, C3, §5E).
**Toolchain at creation:** rustc 1.100.1 (stable). Workspace crates are on **edition 2021**
(`p2p/*/Cargo.toml`, `p2p/rustfmt.toml`).

---

## How to review this file

- Revisit on every Rust stable release that touches a tracked feature, and at least once per quarter.
- For each open item: check the tracking link, update **Upstream status** with a dated line, and apply the
  item's **Switch criteria**. Do not switch on enthusiasm; switch when the criteria are met.
- Evaluation order is the project's law (`rust_instructions.md` §1a): **correctness**, then
  **readability/maintainability**, then testability, then **efficiency**.
- `rust_instructions.md` mandates stable only. A nightly feature is never adopted while it is nightly.

### Entry template

```markdown
## UPK-N: <short name>
**Opened:** YYYY-MM-DD   **Status:** watching | ready to evaluate | adopting | resolved
**Current approach:** <what the code does today, with file:line>
**Target:** <language feature / crate / pattern>
**Tracking:** <URL> (verified YYYY-MM-DD via <source>)
**Switch criteria:** <correctness / readability / efficiency checks that must hold>
**Upstream status log:**
- YYYY-MM-DD: <observation>
```

---

## Open items

## UPK-1: Passthrough accessors on trust-boundary wrappers (`fn_delegation`)

**Opened:** 2026-12-15   **Status:** watching

**Current approach.** `macro_rules! delegate_field_accessors` in
`p2p/core-engine/src/foretias/clean_auth.rs:86` generates one `pub fn field(&self) -> &Ty { &self.inner.field }`
per listed field. It is invoked six times — for `UnverifiedSignatureEnvelope<T>` and `CleanAuthenticated<T>`
with `T` = `ChrononRecord` (`clean_auth.rs:550`, `:622`), `ForetisRecord` (`:648`, `:795`) and
`EpochSnapshotRecord` (`:835`, `:870`). It replaced ~48 hand-written accessors, 24 of them exact copies
(Redundancy Elimination Phase 8; the plan text calls the macro `field_accessors!`, the code name is
`delegate_field_accessors!`). Accessors that read the wrapper's own `signatures` field, not `inner`
(`signature_bytes`, `signature_algorithm` on `CleanAuthenticated<ForetisRecord>`), stay hand-written.

The human chose to **keep** the passthroughs (ergonomic call sites; 389 call sites at the time) and generate
them from one definition (REDUNDANCY_ELIMINATION_SPEC.md M3).

**Target.** Rust's *function delegation* feature, `#![feature(fn_delegation)]`, which lets an `impl` reuse
another function's signature and forward to a target expression instead of writing the body. For these
wrappers it would forward to the record types' own accessor methods (e.g. `ChrononRecord::chronon_number`)
with `&self.inner` as the target, so there would be no macro and the accessor list would be checked by
the compiler against the inner type. Exact syntax is not stable and has changed; do not copy examples
from blog posts — read the Unstable Book page when evaluating.

**Tracking.**
- Tracking issue: [rust-lang/rust#118212](https://github.com/rust-lang/rust/issues/118212)
  (verified 2026-12-15 via the Unstable Book page
  [`fn_delegation`](https://doc.rust-lang.org/unstable-book/language-features/fn-delegation.html)).
- Design: RFC [rust-lang/rfcs#3530](https://github.com/rust-lang/rfcs/pull/3530) "Function delegation"
  — **open, not merged** as of 2026-12-15 (read from the PR page via a summarizing fetch; re-verify).
- Feature gate introduced by [rust-lang/rust#117978](https://github.com/rust-lang/rust/pull/117978) (Nov 2023;
  from a web-search summary, not opened directly — re-verify).

**Switch criteria** (all must hold):
1. **Stable.** `fn_delegation` (or its successor) is on stable and at or below the workspace MSRV.
   Nightly-only → stay on the macro (`rust_instructions.md`: stable only).
2. **Correctness — trust boundary preserved.** Delegated items must expose exactly the read-only accessors
   the macro exposes today: no `&mut` access to `inner`, no forwarding of verification, construction or
   `into_inner`-style methods, and no new path from `UnverifiedSignatureEnvelope<T>` to anything that
   reads as authenticated. Verify with the trust-boundary tests
   (`cargo test -p foretias-core -- clean_auth`, `core-engine/tests/trust_boundary_type_usage.rs`) and the
   AGENTS.md Code Review Checklist.
3. **Readability.** A reader can see the full accessor list at the `impl` site, and rustdoc shows each
   accessor with its return type (the macro already achieves both; delegation must not regress them).
   Compiler errors for a wrong field/method name point at the delegation line.
4. **Efficiency.** No measurable difference is expected (both inline to a field borrow); confirm with a
   `cargo asm`/benchmark spot check only if the generated signatures differ (e.g. by-value returns).
5. **Tooling.** rust-analyzer go-to-definition and clippy work through the delegation.

**Alternatives considered and why they are not the current choice:**
- `Deref<Target = T>` on the wrappers — rejected: it would make every `&T` method callable on the wrapper,
  blurring `UnverifiedSignatureEnvelope<T>` vs `CleanAuthenticated<T>` in exactly the place the type system
  is meant to keep them apart (AGENTS.md § Type-Enforced Trust Boundaries).
- Proc-macro delegation crates (`delegate`, `ambassador`) — not adopted: new dependency and proc-macro
  compile cost for a problem a 10-line `macro_rules!` solves (`rust_instructions.md` §1b.10, § Dependencies).
- Only `inner()` with no passthroughs — rejected by the human (M3) for call-site ergonomics.

**Upstream status log:**
- 2026-12-15: Tracking issue #118212 open; feature nightly-only; RFC 3530 open. Its author has said a
  second design iteration with finalized syntax is needed before any stabilization attempt, and asked the
  lang team for prioritization in Nov 2026. → Stay on `delegate_field_accessors!`.

## UPK-2: Edition 2024 adoption (let-chains, 2024 temporary scopes)

**Opened:** 2026-12-15   **Status:** ready to evaluate

**Current approach.** All three workspace crates and `rustfmt.toml` declare `edition = "2021"`.
`rust_instructions.md` § Project baseline declares edition 2024 (its text refers to the `foolish/`
workspace, as the file is shared with that project) and allows let-chains "when MSRV ≥ 1.88 and edition
2024". The Foretias `p2p/` crates are on 2021, so for Foretias that rule's condition is false and the
baseline does not describe this workspace.

**Target.** Edition 2024 across the workspace (stable since Rust 1.85; toolchain here is 1.100).

**Tracking.** No upstream tracking needed (stable). Overlaps RUST_COLLOQUIAL_AUDIT_PLAN.md Item 4.2
("Edition 2024 Feature Adoption Survey", open).

**Switch criteria.** `cargo fix --edition` applied in one commit with no behavior change; 2024
`if let`/tail-expression temporary-drop changes reviewed around lock guards (`parking_lot` guards in
Calendar/Communerd) because drop order affects lock hold time; all gates green. Or, if the human prefers
to stay on 2021, correct `rust_instructions.md` instead.

**Upstream status log:**
- 2026-12-15: Discrepancy found while writing UPK-1. TODO for human: choose migrate vs correct the doc.

## UPK-3: `pq_signing_suite!` is defined twice

**Opened:** 2026-12-15   **Status:** watching

**Current approach.** `macro_rules! pq_signing_suite` is defined in both
`core-engine/src/crypto_server/signing_dilithium.rs:5` and `core-engine/src/crypto_server/signing_sphincs.rs:13`
(Redundancy Elimination Phase 3). Stable Rust cannot paste identifiers (`concat_idents!` is nightly), which
is why the macro takes explicit FFI function names.

**Target.** One definition (e.g. a crate-level `macro_rules!` in `crypto_server` with `pub(crate) use`), or
removal altogether if the Pure Rust migration replaces these FFI calls.

**Switch criteria.** Do not touch before the Pure Rust migration plan decides the fate of these files;
if those files survive, consolidate in one mechanical commit.

**Upstream status log:**
- 2026-12-15: recorded.

---

## Resolved items

(none yet)
