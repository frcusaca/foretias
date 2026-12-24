# FORETIAS_USE_CASES_PLAN.md

**Pairs with:** `FORETIAS_USE_CASES_SPEC.md`
**Scope:** Major "Use Cases (3 layers x Grade of Service)".
**Status:** Initial draft — **NEEDS HUMAN REVIEW** before any task below the "Specify" phase starts.
Answers to the spec's open questions (§10.2 Q1–Q13) decide several tasks; tasks that depend on an
answer name the question.
**Dependencies:** Local Swarm Enablement decision D1 (slice anchoring) and D8 (DHT key);
the parallel Major "CNSA 2.0 PQC Migration" (batching, ML-DSA-87, checkpoints); the foretias2
rewrite decision (Q13: many gaps are cheaper to close in foretias2 than in foretias1).
**Worktree note:** the organization slot policy (`/etc/claude-code/CLAUDE.md`) requires worktrees
under `/yolo/foretias/.claude/worktrees/<name>`; it overrides the `${HOME}/tmp/foretias-worktrees/`
path in AGENTS.md. Implementation phases below use
`FULL_WORKTREE_PATH=/yolo/foretias/.claude/worktrees/FORETIAS_USE_CASES_PLAN_4827`.

---

## Phase 0 — Specify and review

- [x] Create worktree `git worktree add -b usecases-docs /yolo/foretias/.claude/worktrees/usecases-docs alpha` (docs-only phase)
      (2026-12-24 11:05)
- [x] Specify (initial draft): `FORETIAS_USE_CASES_SPEC.md` — actors, GoS ladder, L1/L2/L3 use cases, scale classes, traceability, gaps
      (2026-12-24 11:18)
- [x] README pointer to the use-case spec
      (2026-12-24 11:18)
- [ ] Human review of the spec; record answers to Q1–Q13 in the spec (resolve or keep as `(@agent …)` threads)
- [ ] Revise the spec after review (GoS ladder shape Q1/Q2, witness policy Q3, τ Q4)
- [ ] Plan: re-cut the phases below after review and after the foretias2 decision (Q13); mark tasks that move to foretias2 with "[-] don't do this" here and a pointer to the foretias2 plan
- [ ] Register this Major in `specs/INDEX.md` (human or a later INDEX-refresh task; not done in this draft by request)
- [ ] Verify all spec work is committed to `usecases-docs`; merge `usecases-docs` to alpha

## Phase 1 — Documentation fixes (no code)

- [ ] G17: correct `specs/foretias-v1.md` §2.2 (chronon numbers are sequence numbers in code) or record the decision to change the code
- [ ] G17: correct `specs/WHITEPAPER_SPEC.md` §2 ("no later than", not "no earlier than"; replace forbidden key-disablement wording per AGENTS.md MISC)
- [ ] G17: update `specs/CLI_SPECIFIED.md` (`verify-with-proof`, `status`; mark `info` as specified-only)
- [ ] Write a user-facing "How to stamp and verify, and what your grade means" section for `HOWTO.md` (digest-first pattern UC-L1-02, batching UC-L1-09, freshness UC-L1-14), after the GoS ladder is approved
- [ ] Document the identity-lifetime consequence (restart = new TBID; keep `--persist-path`; serve old calendars dormant) in `HOWTO.md`

## Phase 2 — Grade of Service computation (G1, G3, G4)

- [ ] Specify `GradeReport` (fields: `gos`, `as_of`, `k`, `f`, `delta`, `T_upper`, `dom`, `m`, `tau`, `failures`) and its JSON shape; extend `verify` result additively (D5 style) — depends on Q1–Q3
- [ ] Specify witness-independence policy (G6, Q3) — interim: distinct TBID + distinct DHT registration + optional probity floor
- [ ] Plan
- [ ] Create worktree `git worktree add -b usecases-gos /yolo/foretias/.claude/worktrees/FORETIAS_USE_CASES_PLAN_4827 alpha`
- [ ] `cd /yolo/foretias/.claude/worktrees/FORETIAS_USE_CASES_PLAN_4827`; reset current session work directory to be the full worktree path.
- [ ] Failing tests first: grade of a local stamp = GoS-0 via issuer, GoS-1 with chain evidence, GoS-2 with k recorded attestations (requires D1 implemented)
- [ ] Implement `grade()` in core-engine over a `GradeSources` trait (network or bundle), reusing `tick::verify`, `verify_pair`, the Take 3 gate and `inspect_calendar`
- [ ] CLI: `foretias verify … --grade` and `--require-gos N[k=..]` (non-zero exit when below)
- [ ] `verify-with-proof`: authenticate the slice back to genesis/checkpoint (D1) so it reports GoS-1 instead of GoS-0
- [ ] Family-side GoS summary in `status` (share of recent chronons at GoS-2/3) — G4
- [ ] Verify all work is complete in `/yolo/foretias/.claude/worktrees/FORETIAS_USE_CASES_PLAN_4827` and committed to `usecases-gos`
- [ ] Merge `usecases-gos` to alpha

## Phase 3 — Evidence bundle and offline verification (G2)

- [ ] Specify the evidence-bundle format (versioned; stamp, chain segment, checkpoints, witness segments, storage proofs, epoch snapshot; exporter signature?) — Q6
- [ ] Specify re-anchoring procedure for archives (UC-L1-11) — with the CNSA Major and Q11
- [ ] Plan
- [ ] `foretias export-evidence` and `foretias grade --bundle` (offline)
- [ ] Standalone verifier (static binary; WebAssembly page as a follow-up) — UC-L1-12

## Phase 4 — API surface and safety (G5, G12, G14, G18)

- [ ] Specify application-vs-peer API separation and per-method roles (Q9)
- [ ] `stamp_my_chronon[_block]`: enforce requester TBID == authenticated channel TBID (`COMBINED_GROUP4_SPEC.md` §5.4 step 1); failing test first
- [ ] Per-client stamp quota / queue cap (`docs/threat_model_v0_5.md` §6.2)
- [ ] Decide digest-only stamping (Q8); at minimum add `foretias stamp --digest sha384` that hashes locally
- [ ] CLI wrapper for freshness: `foretias latest --server …` (prints newest chronon record hash) — UC-L1-14
- [ ] Decide whether `serve` exposes the HTTP listener (or HTTPS per `FORETIAS_6_HTTPS_TRANSPORT_SPEC.md`) for third-party verification

## Phase 5 — Network services behind GoS-2/3 (G6, G8, G10, G11)

- [ ] D1 decision and implementation (owned by `LOCAL_SWARM_ENABLEMENT_PLAN.md`; prerequisite for GoS-1 remote and GoS-2)
- [ ] D8 per-family DHT keys or provider records (owned by `LOCAL_SWARM_ENABLEMENT_PLAN.md`)
- [ ] Mirroring trigger in production: install the `PeerChangeCallback` / enqueue the initial `FindNewMirror` in `serve` (G8) — gated by AGENTS.md Group 4 deferral (needs the `COMBINED_GROUP4_*` revision first)
- [ ] Storage-proof challenger schedule + probity emission (`COMBINED_GROUP4_SPEC.md` §4.5) — same gate
- [ ] Publish `/attest/{TBID}` providers and capability provider keys (G10; `COMBINED_GROUP7` §19.5)
- [ ] FB/GNF protocol (`COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md`) — gated on Communerdette completion per its status line
- [ ] Level 3 client: make `Foretias::join` join a swarm, or rename/document it as PtP-only (G11)

## Phase 6 — Higher grades and scale classes (G9, G15, G16)

- [ ] Specify calendar heads in epoch snapshots and a PQ threshold/multi-signature replacement for FROST-Ed25519 (Q5, CNSA Major)
- [ ] Specify hardware-backed pen option (TPM/HSM/enclave) and what evidence of disablement it yields (G15)
- [ ] Specify embedded scale: non-network transport under Communerd, fixed-membership family of components, signature scheme choice (Q12)
- [ ] Specify planet-wide anchoring: region metadata, GoS-5 anchors (Q10)
- [ ] Specify interplanetary operation: delay-tolerant transport, per-body epochs, light-time-aware grade computation (Q10)

## Phase 7 — CNSA 2.0 alignment (cross-Major)

- [ ] When the CNSA Major's batching spec lands, update every **[CNSA Δ]** paragraph in `FORETIAS_USE_CASES_SPEC.md` to the final receipt flow (Q7)
- [ ] Re-state GoS-2 as "stamp witnessed" once batch roots are committed (G7 closed)
- [ ] Add receipt-wait behaviour to UC-L1-01/09/10 examples and to the CLI help

## Finalize

- [ ] Check that this _PLAN.md has all but Cleanup checkboxes completed
- [ ] Remove the implementation worktree(s) after merge
- [ ] This is the last checkbox to be checked in my _PLAN.md
