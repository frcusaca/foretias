# LOCAL_SWARM_ENABLEMENT_PLAN.md

Paired spec: `LOCAL_SWARM_ENABLEMENT_SPEC.md`. Major: Local Swarm Enablement.

> **Worktree path deviation:** AGENTS.md prescribes `${HOME}/tmp/foretias-worktrees/...`; the
> organization slot policy (`/etc/claude-code/CLAUDE.md`) requires worktrees under
> `/yolo/foretias/.claude/worktrees/<name>`, which takes precedence. Suffix `7316` is fixed for this plan.
> All streams branch from alpha **after** `gate-fixes` is merged (alpha green).
> Integration branch: `swarm-enablement`; each stream merges into it, then it merges to alpha.

- [x] Specify
      (2026-12-15 15:23)
- [x] Plan — scope approved by human ("Swarm first")
      (2026-12-15 15:23)

## Stream 0 — Integration branch + acceptance test (first)
- [x] Create worktree `git worktree add -b swarm-enablement /yolo/foretias/.claude/worktrees/LOCAL_SWARM_ENABLEMENT_PLAN_7316 alpha`
      (2026-12-15 15:23)
- [x] Write `foretias-server/tests/swarm_cli.rs` per spec §3 (ignored by default), observe it FAIL on
      (2026-12-15 16:24)
      discovery; commit the failing test (ignored) with the observed failure recorded here.

## Stream A — Discovery (owner files: `main.rs` cmd_serve/setup_p2p, `communerd/mod.rs` registration, `communerd/p2p/swarm.rs`)
- [x] Create worktree `git worktree add -b swarm-a-discovery /yolo/foretias/.claude/worktrees/swarm-a-discovery_7316 swarm-enablement`
      (2026-12-15 16:24)
- [x] R1: attach Communerd on any P2P intent (tests first)
      (2026-12-15 16:24)
- [x] R2: share/update local multiaddr on `ListenReady`; bounded wait before registration; retry w/ backoff
      (2026-12-15 16:24)
- [x] R2: replace `.ok()` on bootstrap/registration with WARN logging of cause
      (2026-12-15 16:24)
- [x] R3: `--known-servers` help text = libp2p host:port
      (2026-12-15 16:24)
- [x] R6: SIGTERM persists calendar; honor `--max-discovered-peers`
      (2026-12-15 16:24)
- [x] Acceptance test steps 1–2 pass
      (2026-12-15 16:24)
- [x] Verify work committed to `swarm-a-discovery`; merge into `swarm-enablement`
      (2026-12-15 16:24)

## Stream B — Verify path (owner files: `server/handlers.rs` verify/route_stamp/status, `foretias-client/src/foretias.rs`, new `status` subcommand fn in `main.rs`)
- [x] Create worktree `git worktree add -b swarm-b-verify /yolo/foretias/.claude/worktrees/swarm-b-verify_7316 swarm-enablement`
      (2026-12-15 16:18)
- [x] Regression test reproducing nested `block_on` panic (cross_node verify / route_stamp / status); then remove nested `block_on`
      (2026-12-15 16:18)
- [x] R5: client sends `cross_node`; CLI reports server's method/note
      (2026-12-15 16:18)
- [x] R5: `verify-with-proof` fetches by TBID, checks TBID match, errors on mismatch (test: tampered/foreign TBID)
      (2026-12-15 16:18)
- [x] R6: `foretias status --server` subcommand
      (2026-12-15 16:18)
- [x] Verify work committed to `swarm-b-verify`; merge into `swarm-enablement`
      (2026-12-15 16:18)
  - [x] Detected: cross-node verify / TBID-routed verify-with-proof blocked by the Take 3 slice gate (genesis → NotYetImplemented [R8]; mid-chain first record → ChainBreak) and by discovery [A]; end-to-end `valid: true` awaits the slice-anchoring decision (spec §5 D1)
      (2026-12-15 16:18)
  - [ ] `toppoli_l3_stamp` passes when the stamp fails — make it assert the stamp result

## Stream C — Attestation wiring (owner files: `calendar/task_queue.rs`, `calendar/mod.rs`, `server/mod.rs`)
- [x] Create worktree `git worktree add -b swarm-c-attest /yolo/foretias/.claude/worktrees/swarm-c-attest_7316 swarm-enablement`
      (2026-12-15 16:03)
- [x] R4: production pool constructed with Communerd + Chronomatter (tests first)
      (2026-12-15 16:03)
- [x] R4: Calendar schedules `DoChrononAttestation` every `every_n_chronons` via `CommunerdetteLine`; evidence recorded as `CleanAuthenticated<R>`
      (2026-12-15 16:03)
- [x] R4: Toppoli test: N peers, attestations recorded > 0, tick recording unaffected (priority invariant)
      (2026-12-15 16:03)
  - [x] Detected: recording blocked by 5 causes (DHT TBID index empty [A]; latest-tick slice semantics [B]; genesis verify NotYetImplemented [R8]; stamp↔tick gap [R9]; inspect-attestations verifies wrong content [A]). Priority-invariant Toppoli passes; `scheduled_attestation_records_external_attestation` ignored as blocked.
      (2026-12-15 16:03)
  - [ ] Un-ignore `scheduled_attestation_records_external_attestation` once A, B, E land
- [x] R6: per-peer MirrorStore path; disconnect logs below ERROR; heartbeat NoPeers rate-limited
      (2026-12-15 16:03)
- [x] Verify work committed to `swarm-c-attest`; merge into `swarm-enablement`
      (2026-12-15 16:03)

## Stream D — Tooling + docs (owner files: `integration-tests/start_local_peers.py`, `HOWTO.md`, AGENTS.md CLI section, `specs/FORETIAS_HOWTO_SPEC.md`)
- [x] Create worktree `git worktree add -b swarm-d-tooling /yolo/foretias/.claude/worktrees/swarm-d-tooling_7316 swarm-enablement`
      (2026-12-15 15:55)
- [x] R7: binary discovery, shutdown on EOF/exception, unique stamp files, summary counts, SIGINT
      (2026-12-15 15:55)
- [x] R7: pinned `--p2p-listen` + libp2p `--known-servers`; `peers` via `foretias status` (after B)
      (2026-12-15 15:55)
- [x] R7: correct HOWTO.md + AGENTS.md CLI section against the built binary
      (2026-12-15 15:55)
- [x] Verify work committed to `swarm-d-tooling`; merge into `swarm-enablement`
      (2026-12-15 15:55)

## Stream E — Genesis verification + stamp/tick correspondence (owner files: core-engine `foretias/clean_auth.rs` genesis path, `foretias/tick.rs` genesis blob helpers, `chronomatter/mod.rs` read-only unless R9 requires)
- [ ] Create worktree `git worktree add -b swarm-e-genesis /yolo/foretias/.claude/worktrees/swarm-e-genesis_7316 swarm-enablement`
- [ ] R8: KAT-style failing tests first; restore genesis verification for `tb_version >= 1`; report/fix `tb_version == 0` binding
- [ ] R9: determine stamp/tick semantics; fix attestation fetch to use the producing record
- [ ] Verify work committed to `swarm-e-genesis`; merge into `swarm-enablement`

## Stream F — Follow-ups found while merging A–D (owner: coordinator assigns)
- [ ] `inspect-attestations` (main.rs): verify each attestation's signature against `attester_tick_record().public_key` + TBID match, not the local tick key/JSON (Stream A finding; field from Stream C now merged)
- [ ] `foretias status`: expose discovered TBIDs (read-only) and switch `swarm_cli.rs` stage (a) from log scraping to it
- [ ] `toppoli_l3_stamp` must assert the stamp result (passes on failure today — Stream B finding)
- [ ] C's attestation path: `task_queue.rs` `get_calendar_slice(u64::MAX, 1)` → line method sending `latest: true` (Stream B finding)
- [ ] Dormant mode: no TBID signing key → can never DHT-register (WARN every round); `--persist-path` file-vs-dir confusion; dormant shutdown likely saves nothing; dormant prints a fresh TBID/TBN (Streams A, D findings)
- [ ] Un-ignore acceptance stages (b)/(c) and `scheduled_attestation_records_external_attestation` once D1 is decided and implemented

## Finalize
- [ ] On `swarm-enablement`: `cargo fmt --check`, `cargo clippy --workspace --all-targets` (0 warnings),
      `cargo test --workspace`, Toppoli `--include-ignored`, `swarm_cli` `--include-ignored` all pass
- [ ] Scripted `start_local_peers.py --peers 10` run: peers discovered, cross-verify true, attestations > 0
- [ ] Update `specs/INDEX.md` (correct Stream 4d status; register this Major)
- [ ] Verify all work is complete in `/yolo/foretias/.claude/worktrees/LOCAL_SWARM_ENABLEMENT_PLAN_7316` and committed to `swarm-enablement`
- [ ] Merge `swarm-enablement` to alpha
- [ ] Remove stream worktrees
