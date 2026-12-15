# Error Architecture Plan

**Spec:** `specs/ERROR_ARCHITECTURE_SPEC.md`
**Generated:** 2026-12-15
**Major:** Error Architecture (spun out of Redundancy Elimination Phase 16)
**Branch:** `error-architecture`
**Worktree:** `/yolo/foretias/.claude/worktrees/ERROR_ARCHITECTURE_PLAN_2694`

> **Worktree path deviation:** AGENTS.md prescribes
> `${HOME}/tmp/foretias-worktrees/{SPEC}_####`. The organization slot policy
> (`/etc/claude-code/CLAUDE.md`) requires every worktree under
> `/yolo/foretias/.claude/worktrees/<name>` and takes precedence. The suffix `2694` is fixed for this plan.

- [x] Specify
      (2026-12-15 15:33)
- [x] Plan
      (2026-12-15 15:33)

---

## Gates

- [ ] Gate G1: `swarm-enablement` merged to alpha (Stream B edits `foretias-client/src/foretias.rs`,
      `handlers.rs`, `main.rs`; Stream C edits Calendar files)
- [ ] Gate G2: all tests green on alpha (AGENTS.md Development Rules)
- [ ] Gate G3: human answers spec §6 Q1 (blocks EA-2) and Q2 (blocks EA-7); Q3/Q4 block EA-6/EA-4 respectively

## Worktree lifecycle

- [ ] Create worktree `git worktree add -b error-architecture /yolo/foretias/.claude/worktrees/ERROR_ARCHITECTURE_PLAN_2694 alpha`
- [ ] `cd /yolo/foretias/.claude/worktrees/ERROR_ARCHITECTURE_PLAN_2694`; reset current session work directory to be the full worktree path.

---

## Phase EA-1: Leaf errors on thiserror; remove dead variants

- [ ] Tests first: `source()` of `CleanAuthError::Parse`, `SnapshotSignatureError::Argon2Failure`,
      `CleanAuthParseError::InvalidJson` returns the wrapped error (fails today: manual impls have no `source`)
- [ ] Convert `ClockError`, `CleanAuthError`, `CleanAuthParseError`, `FamilyError`, `SnapshotSignatureError`,
      `PtPError` to `thiserror`; keep `Display` text identical (snapshot the strings in the test)
- [ ] `CleanAuthError::Crypto(NodeError)` → `Crypto(CryptoError)`; update the 5 construction sites
      (`clean_auth.rs:189,197,214`, `probity/report.rs:172,221`) and `From<NodeError> for CleanAuthError` (`:476`)
- [ ] Delete the 8 unused `NodeError` variants (spec §2); `cargo check --workspace` proves none were used
- [ ] Commit

## Phase EA-2: Clock

- [ ] Tests first: a failing `Clock` stub makes `stamp`/`append_block` return `NodeError::Clock`, not `Internal`
- [ ] Add `Clock(#[from] ClockError)` (or `Clock(String)` per Q1); replace the 3 `Internal("clock error…")` sites
- [ ] Commit

## Phase EA-3: Component errors (prerequisite of Calendar Refactoring)

- [ ] Tests first: chain tests for `CalendarError`, `StorageError`, `LineError`, `ChronomatterError` → `NodeError`
- [ ] Add the four types (spec R8) and their `From` into `NodeError`
- [ ] Move `Calendar::append` / `add_external_attestation` / `load_and_verify` from `Internal(String)` to
      `CalendarError` (`calendar.rs:97,243,266`)
- [ ] Commit; this phase may merge to alpha on its own (unblocks `CALENDAR_REFACTORING_PLAN.md` Gate G3)

## Phase EA-4: Silent clock fallbacks

- [ ] Triage the 21 `now_ns().unwrap_or(0)` sites (spec §2) into propagate vs documented fallback (Q4)
- [ ] Regression test: DHT registration with a failing clock does not publish `registered_at_ns = 0`
      (`communerd/mod.rs:1152`)
- [ ] Apply; commit

## Phase EA-5: Transport cause chain (PtPError → TransportError → ForetiasError)

- [ ] Tests first: a PtP connect failure surfaces as `ForetiasError::Network`, whose `source()` is a
      `TransportError::Connect` whose `source()` downcasts to `PtPError::Connect`; no level's `Display`
      repeats its source's text
- [ ] Add boxed `#[source]` to `TransportError` variants + `with_source` (spec R4); `From<PtPError> for TransportError` in client
- [ ] `ForetiasError` on thiserror with typed sources (spec R9); remove the `_ =>` re-classification
- [ ] Fix `NodeError::Crypto` double-printing (`#[error("crypto operation failed")]`, no `{0}`); audit other `#[from]` variants
- [ ] Commit

## Phase EA-6: String errors and JSON-RPC mapping

- [ ] Replace `Result<_, String>` in `communerd/mod.rs` (5) and `handlers.rs` (5) with typed errors;
      `MirrorDispatcher`'s 4 are removed by Calendar Refactoring CR-5 instead (do not touch twice)
- [ ] `impl From<&NodeError> for JsonRpcError` + `CommunerdetteError` mapping in `server/jsonrpc.rs` — together
      with or after Redundancy Phase 14 (both rewrite handler error returns)
- [ ] Application error per Q3
- [ ] Commit

## Phase EA-7: `NodeError` → `CoreError` rename (last; needs Q2)

- [ ] Confirm no other Major has an open branch touching more than a handful of the 28 files using `NodeError`
- [ ] Rename; add `#[deprecated] pub type NodeError = CoreError;`; one mechanical commit
- [ ] Update AGENTS.md (project structure: `error.rs` comment), `rust_instructions.md` (`NodeError::Unsupported` example)
- [ ] Schedule alias removal one release later (TODO in `specs/INDEX.md`)

## Finalize

- [ ] Add the error rules (spec §4) to `rust_instructions.md` § Security review additions
- [ ] `cargo fmt --check`; `cargo clippy --workspace --all-targets` 0 warnings; `cargo test --workspace`; Toppoli `--include-ignored`
- [ ] Update `specs/INDEX.md`
- [ ] Verify all work is complete in `/yolo/foretias/.claude/worktrees/ERROR_ARCHITECTURE_PLAN_2694` and committed to `error-architecture`
- [ ] Merge `error-architecture` to alpha
- [ ] Remove worktree
