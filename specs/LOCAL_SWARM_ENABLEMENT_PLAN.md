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
  - [x] `toppoli_l3_stamp` passes when the stamp fails — make it assert the stamp result
        (2026-12-24 12:12)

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
- [x] Create worktree `git worktree add -b swarm-e-genesis /yolo/foretias/.claude/worktrees/swarm-e-genesis_7316 swarm-enablement`
      (2026-12-24 12:12)
- [x] R8: KAT-style failing tests first; restore genesis verification for `tb_version >= 1`; report/fix `tb_version == 0` binding
      (2026-12-24 12:12)
- [x] R9: determine stamp/tick semantics; fix attestation fetch to use the producing record
      (2026-12-24 12:12)
- [x] Verify work committed to `swarm-e-genesis`; merge into `swarm-enablement`
      (2026-12-24 12:12)

## Stream F — Follow-ups found while merging A–D (owner: coordinator assigns)
- [x] `inspect-attestations` (main.rs): verify each attestation's signature against `attester_tick_record().public_key` + TBID match, not the local tick key/JSON (Stream A finding; field from Stream C now merged)
      (2026-12-24 12:12)
- [x] `foretias status`: expose discovered TBIDs (read-only) and switch `swarm_cli.rs` stage (a) from log scraping to it
      (2026-12-24 12:12)
- [x] `toppoli_l3_stamp` must assert the stamp result (passes on failure today — Stream B finding)
      (2026-12-24 12:12)
- [x] C's attestation path: `task_queue.rs` `get_calendar_slice(u64::MAX, 1)` → line method sending `latest: true` (Stream B finding)
      (2026-12-24 12:12)
- [x] Dormant mode: no TBID signing key → can never DHT-register (WARN every round); `--persist-path` file-vs-dir confusion; dormant shutdown likely saves nothing; dormant prints a fresh TBID/TBN (Streams A, D findings)
      (2026-12-24 12:12)
- [ ] Un-ignore acceptance stages (b)/(c) and `scheduled_attestation_records_external_attestation` once D1 is decided and implemented
  - [x] Acceptance stages (b)/(c) carry only the multi-process `swarm:` ignore (no longer blocked); pass in swarm_cli runs
        (2026-12-24 12:12)
  - [ ] `scheduled_attestation_records_external_attestation` stays ignored: the in-process harness never DHT-registers (production attestation covered by swarm_cli stage (c))

## Stream G — D1 slice anchoring (spec §5 D1, option (a) human-approved)
- [x] D1 decided: option (a) interim fetch-from-genesis with per-TBID cached authenticated checkpoints
      (2026-12-24 12:12)
- [x] `chain_walk.rs` (core-engine) + `chain_anchor.rs` (Communerd); client `verify-with-proof` walks from genesis
      (2026-12-24 12:12)
- [x] Verify work committed to `swarm-g-anchoring`; merge into `swarm-enablement` (a3a8cd5)
      (2026-12-24 12:12)

## Stream H — D8 per-family DHT registration (spec §5 D8, human-approved "fix now"), D7 SAFETY.md signer
- [x] D8 decided: provider records + per-peer value keys; shared `/peers/v1` key retired
      (2026-12-24 12:12)
- [x] D7: SAFETY.md key table names Chronomatter (TBID owner) as the DHT registration signer
      (2026-12-24 12:12)
- [x] Verify work committed to `swarm-h-dht`; merge into `swarm-enablement` (0b6f926)
      (2026-12-24 12:12)

## Stream I — chronon runaway, libp2p bind error, port blocks (on `swarm-enablement` directly)
- [x] Bug 1 root cause: a stamp mints its own chronon (R9, `Chronomatter::stamp`) and Calendar counted every recorded chronon toward `every_n_chronons` (`calendar/mod.rs` `on_tick_advance` → `schedule_attestation`); each attestation stamps locally and on its target, so attestations scheduled attestations (finalize 10-peer peer_0 calendar: 70 clock vs 2 479 stamp-minted chronons)
      (2026-12-27 18:50)
- [x] Bug 1 fix, option (A) (coordinator decision; no stamp semantics change): `TickObserver::on_clock_chronon`, called only by `Chronomatter::daemon_tick`; Calendar schedules attestation there. Tests first, observed failing (handlers: local stamp 5→1, remote `stamp` request 4→1, clock-only counting 3→2; swarm_cli stage (c) bound: before clock=12 stamp_minted=1553 attestations=768, after 12/21/10) (a51a9d7)
      (2026-12-27 18:50)
- [x] Bug 2: libp2p listen failure names the multiaddr and the OS error (`listen_error`, `swarm.rs`); regression test observed failing with `internal error: ` (cd62e6c)
      (2026-12-27 18:50)
- [x] swarm_cli / `start_local_peers.py` refuse port blocks overlapping the kernel ephemeral range; HOWTO documents it (c35bb8b)
      (2026-12-27 18:50)
- [x] Gates: fmt clean; clippy 0 warnings; `cargo test --workspace` passes except the two snapshot tests (candidate refreshed, Stream I = line shifts only); ctest 100%; Toppoli 16/17 (`toppoli_l3_stamp` known-blocked, TBID not in DHT); swarm_cli 3 consecutive runs 5/5 (+ port-guard unit test)
      (2026-12-27 18:50)
- [x] 10-peer scripted re-run (`/yolo/swarm-enablement-finalize/peers10_demo.md`): 9/9 discovery for all 10 peers, cross-verify true on peers 3/5/8, 44 attestations per peer all VALID; per peer in 46.0 s: 46 clock chronons (1.00/s), 80–90 stamp-minted (attestation stamps), `tick_count` ~3/s (was ~35/s)
      (2026-12-27 18:53)
- [x] Human: option (B) — timer-driven chronons, many stamps per chronon key (FORETIAS_2_P2P_2 §7, FORETIAS_2_P2P_5 "tick advance is timer-driven, not stamp-driven", foretias-v1 non-serialized) vs the per-stamp chronon of R9 / SCOPE_REDUCTION F5 / RUST_THREE_LEVEL F4 / THIN_CLIENT F5 — human 2026-12-28 (P4): a chronon is the smallest unit of time; events between clock ticks are signed to that chronon (optionally sequence-numbered). (B) is the meaning. Implementation tracked in `specs/CHRONON_SYNCHRONICITY_SPEC.md` (new Major)
      (2026-12-28 01:21)
- [ ] Open (tick-rate exhaustion, FORETIAS_2_P2P_5): under (A) a remote peer can still grow a family's chain by sending `stamp` requests (each mints a chronon); needs (B) or an inbound stamp rate limit

## Finalize
- [x] Merge `security-fixes` (Noise bugs 3a pinned remote static + constant-time compare, 3b well-defined static key derivation; human-authorized) into `swarm-enablement` (2dada3a); ctest passes incl. `test_pqc_bounds.c`
      (2026-12-24 12:12)
- [x] Security fix: `stamp_my_chronon` / `stamp_my_chronon_block` requester binding (COMBINED_GROUP4_SPEC §5.4 step 1) (138e33f)
      (2026-12-24 12:12)
  - [x] Detected (use-case review): any caller on any transport could make a family attest an arbitrary TBID
        (2026-12-24 12:12)
  - [x] libp2p: requester TBID must have a verified, TBID-owner-signed DHT registration naming the authenticated PeerId; PtP Noise and HTTP carry no TBID-bound identity and are refused (`REQUESTER_NOT_BOUND`, -32002)
        (2026-12-24 12:12)
  - [x] Human: confirm that a TBID-owner-signed registration (D7) counts as the "application-level binding proof" SAFETY.md requires before a DHT claim is trusted (otherwise refuse on libp2p too) — confirmed 2026-12-28 (P3: "if signature is via TBID seems fine")
        (2026-12-28 01:21)
  - [ ] `handle_channel_bind_challenge` / `handle_authenticated_ping` still call `TimeFamilyServer::sign_tbid_message` (not on the stamp_my_chronon path) — route through Chronomatter's signer
- [ ] On `swarm-enablement`: `cargo fmt --check`, `cargo clippy --workspace --all-targets` (0 warnings),
      `cargo test --workspace`, Toppoli `--include-ignored`, `swarm_cli` `--include-ignored` all pass
  - [x] fmt clean; clippy 0 warnings; `cargo test --workspace` passes except the two snapshot tests (pending human approval)
        (2026-12-24 12:12)
  - [ ] Toppoli 16/17: `toppoli_l3_stamp` is the known-blocked test (no TBID routing in Toppoli)
  - [x] `swarm_cli` 5/5 in 3 of 6 runs; every failure was a P2P listen-port bind collision with a kernel ephemeral port (finalize port block 47400–47599 lies inside 32768–60999); re-run on the default 6100/16100 block — Stream I: 3 consecutive runs, 5/5 each
        (2026-12-27 18:50)
  - [x] Human approves the regenerated `trust_boundary` and `crypto_callsite_snapshot` snapshots — approved 2026-12-28 (P1); accepted candidate byte-identical to the reviewed diff
        (2026-12-28 01:21)
- [x] Scripted `start_local_peers.py --peers 10` run: peers discovered, cross-verify true, attestations > 0
      (2026-12-24 12:12)
  - [ ] Observed in that run (`--attest-every 1`, 1 s chronon): `tick_count` reached ~2 500 per peer in ~70 s and each calendar held ~1 100–1 250 attestations, i.e. chronons advance ~35/s, not 1/s — attestation stamps consume chronons and appear to re-trigger scheduling. Decide whether `every_n_chronons` should count only clock ticks — interim (A) implemented (clock chronons only, Stream I a51a9d7); (B) pending human
- [x] Update `specs/INDEX.md` (correct Stream 4d status; register this Major) — Major registered/status updated on alpha 0d3f393
      (2026-12-28 01:23)
- [x] Verify all work is complete in `/yolo/foretias/.claude/worktrees/LOCAL_SWARM_ENABLEMENT_PLAN_7316` and committed to `swarm-enablement` — 846 passed / 0 failed after snapshot acceptance
      (2026-12-28 01:23)
- [x] Merge `swarm-enablement` to alpha — merged and pushed to GitHub (alpha b744ddd)
      (2026-12-28 01:23)
- [ ] Remove stream worktrees
