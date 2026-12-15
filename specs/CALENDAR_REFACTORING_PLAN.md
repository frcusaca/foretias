# Calendar Refactoring Plan

**Spec:** `specs/CALENDAR_REFACTORING_SPEC.md`
**Generated:** 2026-12-15
**Major:** Calendar Refactoring (spun out of Redundancy Elimination Phase 15)
**Branch:** `calendar-refactoring`
**Worktree:** `/yolo/foretias/.claude/worktrees/CALENDAR_REFACTORING_PLAN_5083`

> **Worktree path deviation:** AGENTS.md prescribes
> `${HOME}/tmp/foretias-worktrees/{SPEC}_####`. The organization slot policy
> (`/etc/claude-code/CLAUDE.md`) requires every worktree under
> `/yolo/foretias/.claude/worktrees/<name>` and takes precedence. The suffix `5083` is fixed for this plan.

- [x] Specify
      (2026-12-15 15:31)
- [x] Plan
      (2026-12-15 15:31)

---

## Gates (must hold before any code change)

Why this order: Local Swarm Enablement Stream C owns `calendar/task_queue.rs`, `calendar/mod.rs` and
`server/mod.rs`, and wires `Communerd` + `Chronomatter` into the production worker pool. This plan rewrites
those same files and needs Stream C's `swarm_cli.rs` + Toppoli attestation test as its regression gate
(spec §6). Mirror phases are additionally covered by AGENTS.md's Group 4 deferral.

- [ ] Gate G1: `swarm-enablement` merged to alpha; `swarm_cli.rs` and Toppoli pass with `--include-ignored`
- [ ] Gate G2: all tests green on alpha (AGENTS.md Development Rules: no Phase-or-larger work while tests are broken)
- [ ] Gate G3: `ERROR_ARCHITECTURE_PLAN.md` Phase EA-3 (core `StorageError` / `LineError`) merged
- [ ] Gate G4 (mirror phases CR-5, CR-6 only): human confirms this spec + a `COMBINED_GROUP4_SPEC.md`
      revision note satisfy AGENTS.md's Group 4 deferral condition
- [ ] Gate G5: human answers spec §7 Q1–Q6 (Q3 blocks CR-4 and CR-7; Q2 and Q6 block CR-5; Q4 blocks CR-8; Q1 and Q5 block CR-9)

## Worktree lifecycle

- [ ] Create worktree `git worktree add -b calendar-refactoring /yolo/foretias/.claude/worktrees/CALENDAR_REFACTORING_PLAN_5083 alpha`
- [ ] `cd /yolo/foretias/.claude/worktrees/CALENDAR_REFACTORING_PLAN_5083`; reset current session work directory to be the full worktree path.

---

## Phase CR-1: Storage API + in-memory storage (core-engine, additive)

Tests first. No existing caller changes in this phase.

- [ ] Write the `CalendarStorage` conformance suite as a generic test module
      (`core-engine/src/foretias/calendar/storage_conformance.rs`): strict ordering per owner,
      duplicate rejection, multi-owner isolation, bounded `range`, `latest` on empty, attestation attach
      to missing chronon errors, `CleanAuthenticated` in/out only
- [ ] Define `trait CalendarStorage` + `StorageUsage` (spec §3.3); observe the suite fail to compile/run
- [ ] Implement `InMemoryCalendarStorage`; suite passes
- [ ] `cargo test -p foretias-core`, clippy 0 warnings, fmt clean; commit

## Phase CR-2: Capability traits (core-engine, additive)

- [ ] Define `TbidLine`, `CommunerdLine`, `OfflineLine` (spec §3.1); unit tests for `OfflineLine`
      returning `LineError::Unsupported` rather than false success (`rust_instructions.md` § Errors)
- [ ] Define `ProbityScores` (spec §3.7) with a test-only implementor
- [ ] Commit

## Phase CR-3: CalendarService (core-engine) behind the existing server API

- [ ] Port worker-pool behavior tests first: `workers_drain_enqueued_tasks`,
      `enqueue_after_channel_close_returns_err` (`task_queue.rs:1155`, `:1185`) and the server Calendar tests
      (`server/calendar/mod.rs:314-480`) re-expressed against `CalendarService<InMemoryCalendarStorage, OfflineLine>`
- [ ] Priority-invariant test: a saturated executor (blocked tasks) does not delay `record_tick` or `chronon()`
- [ ] Shutdown test: dropping the service joins all worker `JoinHandle`s
- [ ] Implement `CalendarService<S, L>`; move FB/GNF content production out of `task_queue.rs:432-690`;
      Calendar signing key moves with it (signing boundary unchanged)
- [ ] `record_external_attestation` accepts only `CleanAuthenticated<ExternalAttestationRecord>`;
      test that the Swarm R4 evidence path records through it
- [ ] Decide generic vs `dyn` for runtime-chosen storage with a written reason (spec §3.1); record here
- [ ] Commit

## Phase CR-4: Server and client adopt CalendarService (removes D2, D3)

- [ ] `CommunerdLineImpl` in `foretias-server/src/communerd/` (private `Arc<Communerd>`); `CommunerdetteLine`
      implements `TbidLine`; `From<CommunerdetteError> for LineError`
- [ ] Test: no `Arc<Communerd>` reachable from `calendar/` (grep gate in CI script or a `trybuild`-style
      compile-fail test)
- [ ] `TimeFamilyServer` holds `CalendarService<_, CommunerdLineImpl>`; delete `WorkerContext.communerd`
      and `.chronomatter`
- [ ] Client: per Q3 decision, build `CalendarService` in `foretias-client`; delete duplicated
      `save`/`save_as_persisted`
- [ ] Full workspace tests + Toppoli + `swarm_cli.rs` (`--include-ignored`) pass; commit

## Phase CR-5: MirrorDispatcher → TBIDs; PeerAddr leakage fix (N1) — gated by G4

- [ ] Tests first: two TBIDs behind one address are two mirrors; one TBID on a new address stays one
      mirror; a mirror at `TbidBindingStatus::Unknown` is never dumped to (per Q2 decision)
- [ ] `CalendarTask` mirror variants carry `Tbid`; `MirrorState` keyed on `Tbid`
- [ ] Mirror RPCs move onto `TbidLine`; delete `MirrorDispatcher` and the `Communerd` impl (`communerd/mod.rs:1490`)
- [ ] Delete `callbacks::PeerAddr`, `CommunityQuery`, `CommunityResponse`, `PeerMessenger`,
      `PeerChangeCallback` and the `From<transport::PeerAddr>` impl (`transport.rs:27`) once unused
- [ ] Update AGENTS.md § "Calendar Active Mirroring" `MirrorDispatcher` surface section (it documents the
      removed trait)
- [ ] Commit

## Phase CR-6: MirrorStore consolidation (N6) — gated by G4

- [ ] Tests first: mirrored owner round-trips through `CalendarStorage`; capacity policy equals current
      `can_accept_mirror` behavior (`mirror.rs:26`); `insert` rejects non-`CleanAuthenticated` input at compile time
- [ ] Introduce `MirrorPolicy`; move `compute_hash_sanity` to core-engine
- [ ] Mirror handlers (`handlers.rs:702`, `:854-899`, `:1141`, `:1333`) stop calling `into_inner()`
      (do after Redundancy Phase 14 if it has landed, to avoid double churn)
- [ ] Retire `foretias-client/src/calendar/mirror.rs`; commit

## Phase CR-7: File-system storage (foretias-server)

- [ ] Run the CR-1 conformance suite against `FsCalendarStorage` first (fails)
- [ ] Implement over `EncryptedJsonlCalendarStore`; absorb `.tmp` crash recovery tests from
      `calendar.rs` (`load`, `:170`) and `CalendarStore` lookups (`calendar_store/mod.rs:135`, `:160`) with an index
- [ ] Rename `lru::CalendarRecord` → `CalendarCacheEntry`
- [ ] Migration test: a calendar persisted by alpha `serve` loads unchanged (`--start-dormant` path)
- [ ] Remove file I/O from core `Calendar` (`calendar.rs:148-252`); commit

## Phase CR-8: ProbityStore extraction (N5)

- [ ] `epoch/committee.rs` takes `&impl ProbityScores`; existing committee tests pass unchanged
- [ ] Server `ProbityStore` implements `ProbityScores`; delete `core-engine/src/probity/store.rs`
- [ ] Commit

## Phase CR-9: TbidRecord (N3) — needs Q1

- [ ] Tests first: builder rejects missing keys; tampered field fails verification; `canonical_payload`
      excludes signature; serialization round trip; requires full (dual-key) signature
- [ ] Implement `TbidRecord` (`BaseRecord`, private constructor, builder); add to the
      `rust_instructions.md` BaseRecord table
- [ ] Use as calendar owner header (replaces `CalendarMetadata` tbid/tbn strings); make
      `crypto_server::CryptoPublicKey` `pub(crate)`
- [ ] Commit

## Finalize

- [ ] `cargo fmt --check`; `cargo clippy --workspace --all-targets` 0 warnings; `cargo test --workspace`;
      Toppoli and `swarm_cli.rs` with `--include-ignored`; C11 ctest
- [ ] Update `rust_instructions.md` BaseRecord table, AGENTS.md Calendar/Communerdette sections, SAFETY.md
      if key handling moved, and `specs/INDEX.md`
- [ ] Verify all work is complete in `/yolo/foretias/.claude/worktrees/CALENDAR_REFACTORING_PLAN_5083` and committed to `calendar-refactoring`
- [ ] Merge `calendar-refactoring` to alpha
- [ ] Remove worktree
