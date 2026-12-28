# CHRONON_SYNCHRONICITY_PLAN.md

**Paired spec:** `specs/CHRONON_SYNCHRONICITY_SPEC.md`
**Major:** Chronon Semantics and Synchronicity
**Status:** DRAFT. Specify and Plan are open; nothing below is approved for execution.
**Integration branch (future):** `chronon-sync`, branched from alpha after Phase 0 clears.
**Depends on:** `specs/CNSA2_PQC_MIGRATION_PLAN.md` Phase 4 (record format v2, Merkle-batched stamps) for Phases
8–10 here; `specs/COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md` (FB/GNF) for the L1 cadences.

> **Worktree path deviation.** AGENTS.md prescribes `${HOME}/tmp/foretias-worktrees/...`. The slot policy
> (`/etc/claude-code/CLAUDE.md`) requires worktrees under `/yolo/foretias/.claude/worktrees/<name>`, and that
> policy takes precedence. The fixed suffix for this plan is `5803`:
>
> - integration worktree: `/yolo/foretias/.claude/worktrees/CHRONON_SYNCHRONICITY_PLAN_5803` (branch `chronon-sync`)
> - per-phase worktrees: `/yolo/foretias/.claude/worktrees/csync-p<N>_5803` (branch `csync-p<N>`)
>
> The planning documents were drafted in `/yolo/foretias/.claude/worktrees/chronon-sync-spec`
> (branch `chronon-sync-spec`).

> **Sizing key** (one agent with human review): **S** ≈ < 1 day, **M** ≈ 1–3 days, **L** ≈ 3–7 days,
> **XL** ≈ 1–2 weeks.

> **Rules for every phase:**
>
> - Tests first: write the new tests and observe them failing before changing behaviour; a regression test
>   precedes every bug fix.
> - `cargo clippy --workspace --all-targets` (zero warnings) and `cargo fmt --check` stay green.
> - Snapshot/KAT/fixture changes are never auto-accepted: regenerate with `UPDATE_SNAPSHOT=1`, save the diff to the
>   scratch area, restore the files, present the diff to the human.
> - No phase starts while any test is broken (AGENTS.md Development Rules).
> - Key-disablement wording follows AGENTS.md "Description is Important"; PtP/P2P casing in prose and identifiers.
> - Trust boundary: inbound evidence only as `CleanAuthenticated<R>` via Communerdette; Calendar/Chronomatter use
>   `CommunerdetteLine` only; each component signs only what it produced.
> - Multi-process tests use only an assigned port block or ephemeral ports, per-run temp dirs, and kill only their
>   own processes.
> - Builds: `source ~/.local/foretias-env.sh`; plain `cargo` in the worktree; at most 3 parallel cold builds.
> - Commit messages: `Major: Chronon Semantics and Synchronicity, Phase: <phase> — <what>` plus model line.

---

## Specification and Planning

- [ ] Specify. Iterate on `CHRONON_SYNCHRONICITY_SPEC.md` with the human until §O Q1–Q17 are answered (at minimum
      Q1, Q2, Q3, Q10, Q17 before Phase 1).
- [ ] Plan. Revise this plan after the Specify step (sequencing B1 vs B2, phase sizes).
- [ ] Coordinator: merge `chronon-sync-spec` (docs only) to alpha and add the INDEX.md entry (not done by the
      drafting agent).
- [ ] Agree the CNSA amendments of spec §8.5 / Q4 (descriptor in `GenesisStatementV2`, `descriptor_hash` in
      `ChrononRecordV2`) inside CNSA's Specify step; record the decision in both specs.

## Phase 0: Human review and gates (S of agent time)

- [ ] Human review of Part I (chronon definition, descriptor, human-facing text) and the B1/B2 decision (Q1).
- [ ] Human review of Part II (levels, overlap argument, coordination model Q17).
- [ ] Confirm all tests green on alpha (`cargo test --workspace --no-fail-fast`, Toppoli, `swarm_cli`).
- [ ] Re-check the blast-radius table (spec §8.3) against alpha at that time (file list, test names).

## Phase 1: Chronon (B) in the v1 format — "B1" (M–L, ≈ 3–5 days) — if Q1 = B1

- [ ] Create the integration worktree: *Deviation (2026-12-28): implemented on the single feature branch `chronon-b1` in `/yolo/foretias/.claude/worktrees/chronon-b1_5803` (from alpha be39d9b) at the coordinator's direction, pending Q1; not ticked.*
      `git worktree add -b chronon-sync /yolo/foretias/.claude/worktrees/CHRONON_SYNCHRONICITY_PLAN_5803 alpha`
- [ ] `cd /yolo/foretias/.claude/worktrees/CHRONON_SYNCHRONICITY_PLAN_5803`; reset the session working directory to
      the full worktree path.
- [ ] Create the phase worktree:
      `git worktree add -b csync-p1 /yolo/foretias/.claude/worktrees/csync-p1_5803 chronon-sync`
- [x] Tests first (observe failing under today's R9 behaviour):
      (2026-12-28 02:19)
  - [x] `stamps_between_ticks_share_a_chronon`: tick, tick, 5 stamps, tick → all 5 stamps at chronon 2, each verifies
        under record 2 only; record 3 `chronon_stamp_count == 5`; chain length 3.
        (2026-12-28 02:19)
  - [x] `stamp_flood_does_not_grow_chain`: 1,000 stamps between two ticks → chain length unchanged.
        (2026-12-28 02:19)
  - [x] `stamp_before_genesis_opens_chronon_one`.
        (2026-12-28 02:19)
  - [x] `serialized_source_mints_per_stamp` (chronon_ns = 0 / `--serialized`): today's behaviour preserved.
        (2026-12-28 02:19)
  - [x] `stamp_races_tick_lands_in_one_chronon` (production lock; signature by that chronon's pen).
        (2026-12-28 02:19)
  - [x] Handler test: remote `stamp` requests do not change `tick_count` of an oscillator family.
        (2026-12-28 02:19)
  - [x] Attestation test: evidence recorded on the exact local chronon of the local stamp; echo unique per attempt.
        (2026-12-28 02:19)
  - [x] `swarm_cli` stage (c): stamp-minted chronons = 0 for oscillator families; `tick_count` within clock rate ± 1.
        (2026-12-28 02:19)
- [x] `Chronomatter::stamp`: per-source branch (spec §8.2 items 1–2); genesis-on-first-stamp.
      (2026-12-28 02:19)
- [x] Stamp count committed in record k+1; update blob/field docs in `tick.rs` (spec §8.2 item 3).
      (2026-12-28 02:19)
- [x] `ForetisRecord::signing_chronon` doc comment (spec §8.2 item 4); no behaviour change.
      (2026-12-28 02:19)
- [x] `record_chronon_attestation`: exact chronon; echo `attest-{target_prefix}-{counter}` (spec §8.2 item 6).
      (2026-12-28 02:19)
- [x] Rewrite `chronomatter_stamp_between_ticks_is_signed_by_its_own_record` and `concurrent_stamp_stress.rs`
      to the (B) semantics (spec §8.3 items 3, 5).
      (2026-12-28 02:19)
- [x] Stream E KAT: keep `testdata/swarm_recon_kat.json` byte-identical; rename the test to a historical v1
      per-stamp vector with the count assertion documented as historical; capture a new B1 KAT from a B1 `serve`
      run; present both to the human.
      (2026-12-28 02:19)
- [x] Update spec rows F5 (`SCOPE_REDUCTION_SPEC.md`), F4/F5 (`RUST_THREE_LEVEL_INSTANTIATION_SPEC.md`), F5
      (`THIN_CLIENT_SPEC.md`) and the tests implementing them ("different foretis; chronon non-decreasing").
      (2026-12-28 02:19)
- [x] Mark `LOCAL_SWARM_ENABLEMENT_SPEC.md` R9 and `foretias-v1.md` §2.2 as superseded by this spec (pointer lines,
      no rewrite).
      (2026-12-28 02:19)
- [ ] Snapshot candidates (`crypto_callsite_snapshot`, `trust_boundary`) regenerated, diff saved, files restored,
      diff presented to the human.
  - [x] Regenerated, diff saved (`/yolo/chronon-b1-review/crypto_callsite_snapshot.diff`, summary
        `snapshot_summary.md`), file restored; `trust_boundary_type_usage` unchanged. Awaiting human review.
        (2026-12-28 02:27)
- [ ] Gates: fmt, clippy (0 warnings), `cargo test --workspace --no-fail-fast`, Toppoli `--include-ignored`,
      `swarm_cli --include-ignored --test-threads=1`; 10-peer `start_local_peers.py` run: chain growth = clock.
  - [x] Run on `chronon-b1` with Phase 2 included: fmt and clippy clean; workspace 867 passed, 1 failed
        (`crypto_callsite_snapshot`, awaiting the human's snapshot approval); ctest green; Toppoli 16/17
        (`toppoli_l3_stamp` known-blocked); `swarm_cli` 6/6 three runs in a row; 10-peer run chain 61 in 60.9 s
        on every peer (`/yolo/chronon-b1-review/peers10_b1.md`).
        (2026-12-28 02:27)
- [ ] Verify all work is committed to `csync-p1`; merge into `chronon-sync`.

## Phase 2: Inbound stamp rate limit (S–M, ≈ 1–2 days) — always (B1 and B2)

- [ ] Create the phase worktree:
      `git worktree add -b csync-p2 /yolo/foretias/.claude/worktrees/csync-p2_5803 chronon-sync`
- [x] Tests first (spec §8.6 RL-7): token-bucket unit tests; handler refuses a burst with `-32005` +
      `retry_after_ms` and increments `stamps_rate_limited`; bucket table bounded (LRU); internal Calendar stamps
      exempt; under B2 / `Serialized`: 1,000 remote stamps in one clock chronon grow the chain by ≤ G + 1.
      (2026-12-28 02:19)
- [x] Implement RL-1..RL-6 in the server handler layer (before Chronomatter); config flags `--stamp-rate`,
      `--stamp-burst`, `--max-minted-per-chronon`.
      (2026-12-28 02:19)
- [ ] Verify all work is committed to `csync-p2`; merge into `chronon-sync`.

## Phase 1-alt: B2 path (only if Q1 = B2)

- [ ] Skip Phase 1; do Phase 2 with RL-2 applied to all families.
- [ ] Write the Phase 1 semantic tests now as `#[ignore = "chronon (B): lands with CNSA v2"]`.
- [ ] Hand the Phase 1 semantic tests to CNSA Phase 4 as acceptance tests (add a line to `CNSA2_PQC_MIGRATION_PLAN.md`
      Phase 4 "Tests first").

## Phase 3: Chronon descriptor (M, ≈ 2–3 days)

- [ ] Create the phase worktree:
      `git worktree add -b csync-p3 /yolo/foretias/.claude/worktrees/csync-p3_5803 chronon-sync`
- [ ] Tests first: canonical encoding golden vectors; strict-parse hostile inputs (over-long fields, trailing bytes,
      unknown source tag, > 4 KiB); tampered-signature tests (signed-record checklist, `rust_instructions.md`);
      version chain (`prev_descriptor_hash`, `effective_from_chronon` monotone); D-5 mismatch error.
- [ ] `core-engine/src/foretias/chronon_descriptor.rs`: types of spec §5.2–§5.3, canonical encoding, verification.
- [ ] Config: source kind from `chronon_ns` / `--serialized` / `--event-source`; operator `human_text`,
      discipline, stability flags.
- [ ] Chronomatter signs the descriptor (TBID Ed25519 half, domain label; spec §5.5) at start; Calendar/Communerd
      reference it by hash.
- [ ] `get_chronon_descriptor` JSON-RPC + libp2p request; `descriptor_hash` in the DHT TBID record; `wtdyh`/`status`
      return chronon + descriptor hash (X-1).
- [ ] Verify all work is committed to `csync-p3`; merge into `chronon-sync`.

## Phase 4: Human-facing output (M, ≈ 2 days)

- [ ] Create the phase worktree:
      `git worktree add -b csync-p4 /yolo/foretias/.claude/worktrees/csync-p4_5803 chronon-sync`
- [ ] Tests first: CLI output tests for `verify` / `verify-with-proof` JSON (`chronon` object, `explanation`), each
      rule H-1..H-7 (claimed vs witnessed separation, no unqualified wall time, pending/final, event/serialized
      sentences, missing descriptor).
- [ ] Implement the `chronon` object and `explanation` text (spec §6.2); human-readable output prints the
      explanation.
- [ ] Docs: HOWTO and CLI help gain the plain-language text of spec §6.1 (after human approval, Q8).
- [ ] Verify all work is committed to `csync-p4`; merge into `chronon-sync`.

## Phase 5: Inter-family chronon mapping (M–L, ≈ 3–4 days)

- [ ] Create the phase worktree:
      `git worktree add -b csync-p5 /yolo/foretias/.claude/worktrees/csync-p5_5803 chronon-sync`
- [ ] Tests first: property tests for the staircase (`lo_B`/`hi_B` monotone; adding constraints never widens;
      sound against simulated ground truth with drifting, step-changing and relativistic-like rate profiles;
      composition A→B→C sound); rate-ratio interval contains the true ratio in simulation; no interpolation.
- [ ] `core-engine/src/foretias/chronon_map.rs` (sans-I/O), fed with `CleanAuthenticated` evidence (X-4).
- [ ] Constraint extraction from existing attestation evidence (spec §7.2 table).
- [ ] `DescriptorViolation` observation (M-7) as a probity input (log + metric first; gossip later).
- [ ] Optional `ChrononMappingNote` (X-3) behind a config flag.
- [ ] `verify` output fills `witnessed.no_later_than` / `no_earlier_than` from the mapping.
- [ ] Verify all work is committed to `csync-p5`; merge into `chronon-sync`.

## Phase 6: L0 single-direction attestation (S–M, ≈ 1–2 days)

- [ ] Create the phase worktree:
      `git worktree add -b csync-p6 /yolo/foretias/.claude/worktrees/csync-p6_5803 chronon-sync`
- [ ] Tests first: unit tests of the canonical attestation payload (contains `open(B, k)` digest + descriptor hash);
      verification steps of spec §10; stale-record and mirror-sourced cases.
- [ ] Multi-process `swarm_cli` scenario `l0_one_way_witness`: 2 peers; A witnesses B via GNF push; B's
      `inspect-attestations` shows A's stamp on chronon k; constraint emitted; verify output shows a one-sided
      witnessed bound.
- [ ] Outbound attestation store (Group 6 terminology) with descriptor hashes (X-2).
- [ ] Verify all work is committed to `csync-p6`; merge into `chronon-sync`.

## Phase 7: L1 adjustments (S–M, ≈ 1–2 days)

- [ ] Create the phase worktree:
      `git worktree add -b csync-p7 /yolo/foretias/.claude/worktrees/csync-p7_5803 chronon-sync`
- [ ] Tests first: the payload A sends B carries `open(B, k)` digest + A's stamp; a third party rebuilds the
      sandwich from B's evidence alone; descriptor hashes recorded.
- [ ] Multi-process `swarm_cli` scenario `l1_mutual_sandwich`: 3 peers; after N clock chronons every pair has a
      two-sided bound; verify output shows `bound=two-sided`.
- [ ] Verify all work is committed to `csync-p7`; merge into `chronon-sync`.

## Gate: CNSA v2 Phase 4 merged (record format v2, Merkle-batched stamps)

- [ ] Wait for `CNSA2_PQC_MIGRATION_PLAN.md` Phase 4 to merge into its integration branch (and Phase 6 for
      ML-DSA-87 signed network records); merge alpha into `chronon-sync`.
- [ ] Re-sign the descriptor and round messages under ML-DSA-87 labels `foretias/v2/chronon-descriptor`,
      `foretias/v2/sync-*`; descriptor in `GenesisStatementV2`, `descriptor_hash` per record (if Q4 approved).
- [ ] Re-run the Phase 1 semantic tests against v2 (they must pass unchanged in intent).

## Phase 8: L2 pairwise synchronicity (L, ≈ 5–7 days)

- [ ] Create the phase worktree:
      `git worktree add -b csync-p8 /yolo/foretias/.claude/worktrees/csync-p8_5803 chronon-sync`
- [ ] Tests first:
  - [ ] Sans-I/O round state machine tests (spec §12.4): happy path; MISS_A (A's chronon closes first); B rebuilds M
        after its chronon advances; ABANDONED on timeout; replayed M rejected; wrong-chronon leaf not counted;
        invalid receipt → MISS + probity observation.
  - [ ] Crypto: HKDF/HMAC derivation golden vectors; commitment check; tag binding to role and `H(M)`;
        ML-KEM-1024 hostile ciphertext (implicit rejection) handled.
  - [ ] Third-party verifier: steps 1–5 of spec §12.5 before and after reveal.
  - [ ] Overlap proof property test with simulated delays: success iff `2d + processing < len_A(j)`.
- [ ] Wire messages via `CommunerdetteLine` (one TBID per line), Take 3 gates for every embedded head/receipt.
- [ ] Calendar task `DoSyncRound { target_tbid }` at priority 3; never blocks tick recording or verify.
- [ ] Rate limits for inbound PROPOSE (separate RL-1 class); in-flight cap.
- [ ] Multi-process `swarm_cli` scenario `l2_pairwise_sync`: 2 peers at 1 s chronons; ≥ 1 SYNC outcome; both
      calendars hold M, both receipts, revealed s; verify output shows `synchronous_with`; a third process verifies
      the round from exported evidence alone.
- [ ] Verify all work is committed to `csync-p8`; merge into `chronon-sync`.

## Phase 9: L3 n-way mutual attestation and round coordination (L–XL, ≈ 1–2 weeks)

- [ ] Create the phase worktree:
      `git worktree add -b csync-p9 /yolo/foretias/.claude/worktrees/csync-p9_5803 chronon-sync`
- [ ] Tests first:
  - [ ] Round coordinator state machine: INVITE/JOIN/MANIFEST/RECEIPT/OUTCOME; per-phase timeouts in local chronons.
  - [ ] Coordinator rotation function (deterministic, skips failed coordinator).
  - [ ] Fault injection: coordinator crash before and after MANIFEST; participant withholding; false head rejected;
        participant equivocation (two Ms) → evidence; coordinator equivocation (two Ms) → split subsets, both true,
        equivocation evidence; partition → two smaller true results.
  - [ ] `RoundOutcome` honesty: grades computed from receipts, never from outcome lists (G-1..G-3).
- [ ] Implement best-effort rounds with explicit partial outcomes (spec §14.3–§14.6).
- [ ] Aggregation trees behind a threshold (spec §14.7, Q14), with tests for path verification.
- [ ] Multi-process `swarm_cli` scenarios: `l3_round_5_peers` (all succeed; every pair two-sided after 2 rounds);
      `l3_coordinator_killed` (kill the coordinator after MANIFEST; survivors' evidence stands; next round rotates);
      `l3_partition` (block traffic between two halves via port selection; both halves produce partial outcomes).
- [ ] Verify all work is committed to `csync-p9`; merge into `chronon-sync`.

## Phase 10: L4 n-way synchronicity (L, ≈ 5–7 days)

- [ ] Create the phase worktree:
      `git worktree add -b csync-p10 /yolo/foretias/.claude/worktrees/csync-p10_5803 chronon-sync`
- [ ] Tests first: n-party secret (spec §15.3): per-member KEM wrap, nonce contribution, commitment, reveal; leaf in
      declared chronon required; late MANIFEST → member drops to L3 (`ChrononClosed`); overlap property test for all
      members of S; windowed variant (spec §17.1) with simulated long delays.
- [ ] Implement L4 on the Phase 9 coordinator.
- [ ] Multi-process `swarm_cli` scenarios: `l4_sync_5_peers` (1 s chronons; sync subset ≥ 4 of 5; third-party
      verification from exported evidence); `l4_partial_late_member` (one member delayed past its chronon; reported
      as missed, grade counts the rest).
- [ ] GoS report fields `bound` and `sync=[n, w]` (if Q9 approved) in verify/grade output.
- [ ] Verify all work is committed to `csync-p10`; merge into `chronon-sync`.

## Phase 11 (optional, per Q15/Q16)

- [ ] Q15: embedded symmetric key schedule variant for device-internal rounds.
- [ ] Q16: write a spec for threshold-endorsed manifests as GoS-4 epoch anchors.
- [ ] Collision-detection input "two opening records for (TBID, chronon)" (spec §18.5) wired to `CollisionDetector`.

## Merge and Finalize

- [ ] Verify all work is complete in `/yolo/foretias/.claude/worktrees/CHRONON_SYNCHRONICITY_PLAN_5803` and
      committed to `chronon-sync`.
- [ ] Full gate on `chronon-sync`: fmt, clippy, `cargo test --workspace --no-fail-fast`, Toppoli
      `--include-ignored`, `swarm_cli --include-ignored --test-threads=1` (all L0–L4 scenarios), 10-peer script.
- [ ] Merge `chronon-sync` to alpha (phases 1–7 may merge earlier as their own step, before the CNSA gate).
- [ ] Finalize:
  - [ ] Check that this PLAN.md has all but Finalize checkboxes completed.
  - [ ] Update INDEX.md status (coordinator).
  - [ ] Remove the integration and phase worktrees (`git worktree remove …`).
  - [ ] This is the last checkbox to be checked in this PLAN.md.

---

## Dependencies and Parallel Streams

| Phase | Depends on | Can run in parallel with |
|---|---|---|
| 1 (B1) | Phase 0, Q1 | 2 |
| 2 (rate limit) | Phase 0 | 1, 3 |
| 3 (descriptor) | 1 (source kinds) | 2 |
| 4 (human output) | 3 | 5 |
| 5 (mapping) | 1, 3 | 4, 6 |
| 6 (L0) | 1, 3 | 5 |
| 7 (L1) | 6 | 5 |
| CNSA gate | CNSA Phase 4 (+6) | — |
| 8 (L2) | gate, 5 | — |
| 9 (L3) | 8 (shares round plumbing) | — |
| 10 (L4) | 9 | — |

## Effort Summary

| Phase | Size | Agent-days (approx.) |
|---|---|---|
| 0 | S | 0.5 |
| 1 (B1) | M–L | 3–5 |
| 2 | S–M | 1–2 |
| 3 | M | 2–3 |
| 4 | M | 2 |
| 5 | M–L | 3–4 |
| 6 | S–M | 1–2 |
| 7 | S–M | 1–2 |
| 8 | L | 5–7 |
| 9 | L–XL | 7–10 |
| 10 | L | 5–7 |
| **Total** | | **≈ 31–45 agent-days**, of which ≈ 14–20 before the CNSA gate |

## Notes and Additions Log

- 2026-12-28: initial draft (Claude Code, claude-opus-5-5), from alpha `8a3af69`.
