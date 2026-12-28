# Foretias — Open Work Index

**Generated:** 2026-12-15 (refreshed; previous refresh 2026-06-18, alpha `74e0912`); partial update 2026-12-27 (new Majors 0a/0b, Pure Rust canceled, swarm status)
**Purpose:** Single reference for all plans/specs with open tasks, organized by urgency and dependency order. Deferred and backburnered features at the end.

---

## Open TODOs for Human (index discrepancies found 2026-12-15)

These were found while refreshing the index. Nothing was ticked or unticked to "fix" them; each needs a human decision.

- [ ] TODO:human — `specs/CLIPPY_FIX_PLAN.md` is recorded COMPLETE (merged `086db4ba`) but has **205 unchecked / 25 checked** boxes. Confirm and tick with evidence, or reopen.
- [ ] TODO:human — `specs/COMBINED_GROUP5_PLAN.md` is recorded COMPLETE but has **30 unchecked / 20 checked** boxes. Confirm and tick, or reopen.
- [ ] TODO:human — `specs/RUST_COLLOQUIAL_AUDIT_PLAN.md`: Phase 1–3 work is committed (`8f7b998..c2c22ea`, 2026-06-11) but Items 1.1, 1.2, 1.3, 2.6, 2.8 remain unchecked; Item 2.10 is partly checked; Item 2.11 (`mod.rs` → path modules) is genuinely open (15 `mod.rs` files remain).
- [ ] TODO:human — **TinmanSuite** (rustdoc-JSON semantic check in `core-engine/tests/trust_boundary_type_usage.rs`) has never actually run — blocked by rustdoc JSON format 61 vs pinned `rustdoc-types` 0.57 (expects format 57) and by the `core-engine/build.rs` fail-closed guard under nightly without rustfmt. The test prints "TinmanSuite skipped" and passes. (Group 2's "trust_boundary_type_usage test passes" therefore covers only the syn-based half.)
- [ ] TODO:human — C11 `p2p/core/tests/test_pqc_bounds.c` never includes `<oqs/oqs.h>`, so the `OQS_ENABLE_SIG_*` macros are never defined and its 3 cases always print SKIP.
- [ ] TODO:human — Redundancy Elimination Phase 13 ticks "Document accessor naming convention in `rust_instructions.md`", but `rust_instructions.md` contains no such section; and N7 asked for `MirrorDispatcher::known_peers()` → `get_known_peers()`, which the code does not have (Phase 13 instead renamed `get_peers()` → `known_peers()`). Decide which naming is intended and document it.
- [ ] TODO:human — `rust_instructions.md` § Project baseline declares edition 2024 (worded for the `foolish/` workspace); the Foretias `p2p/` crates (all three `Cargo.toml`) and `rustfmt.toml` are on `2021`. Migrate or add a Foretias baseline line (see `rust_language_development_upkeep.md` UPK-2).
- [ ] TODO:human — `REDUNDANCY_ELIMINATION_SPEC.md` M4 (`P2PNodeConfig` hierarchy) and M9 (error architecture) @Agent replies await LGTM. M9 now carries an `(@Human, … LGTM to resolve?)` pointer to `ERROR_ARCHITECTURE_SPEC.md`; M4 is about config and no spec carries it yet.

---

## How to Read This Index

- **Urgency** = how soon the work blocks other work or is needed
- **Dependency** = what must finish before this can start
- Each entry lists: spec/plan pair, open task count, status, dependencies, and a brief description

---

## TIER 1 — URGENT (active work, immediate blockers)

### 0. Local Swarm Enablement — **ACTIVE**

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/LOCAL_SWARM_ENABLEMENT_PLAN.md` | — | — | **MERGED to alpha 2026-12-28** — Streams A–I + security fixes; 10-peer run: 9/9 discovery, cross-verify, attestations VALID, 1.00 chronon/s. Remaining small items: `sign_tbid_message` in two handlers; chronon semantics (B) → `CHRONON_SYNCHRONICITY_SPEC.md` |
| `specs/LOCAL_SWARM_ENABLEMENT_SPEC.md` | — | — | Spec (paired), approved 2026-12-15 |


**Dependencies:** Gate Repair (merged).
**Blocks:** Redundancy Phase 14 (after Stream B), Calendar Refactoring, Error Architecture implementation.

**Description:** Make a multi-process local swarm of `foretias serve` processes discover each other, mutually attest, and cross-verify. Streams: **A** discovery (Communerd attachment, DHT self-registration), **B** verify path (`handlers.rs` nested `block_on` removal, cross-node verify, `foretias status`), **C** attestation wiring (production `WorkerContext` gets Communerd + Chronomatter; `DoChrononAttestation` scheduled every `every_n_chronons`), **D** tooling/docs. Acceptance: `foretias-server/tests/swarm_cli.rs` (multi-process, ignored by default). Its Finalize step also edits this INDEX.md (expect a merge conflict with the 2026-12-15 refresh; keep both).

---

### 1. POST7 Audit & Cleanup

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/POST7_AUDIT_CLEANUP_PLAN.md` | 0 | 94 | **COMPLETE** — all 5 phases done |
| `specs/POST7_AUDIT_CLEANUP_SPEC.md` | — | — | Spec (paired) |

**Completed 2026-06-02:**
- Phase 1: ✅ 3 unwrap/expect fixes (P0-P1)
- Phase 2: ✅ ~65 mutex poison migration calls (std → parking_lot)
- Phase 3: ✅ 15 dead code stubs addressed
- Phase 4: ✅ Pre-P2P finding resolved (already correct)
- Phase 5: ✅ Final verification — all tests green

---

### 2. Group 7 — Communerdette (SIGNING ARCHITECTURE + REMNANTS)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/COMBINED_GROUP7_COMMUNERDETTE_PLAN.md` | 0 | 318 | **COMPLETE** — all open items resolved |
| `specs/COMBINED_GROUP7_COMMUNERDETTE_SPEC.md` | — | — | Spec (paired) |

**Dependencies:** None (self-contained)
**Blocks:** Group 4 (mirror), Group 6 (mutual attestation) — **unblocked**

**Completed 2026-06-01:**
- Phase 4.4: ✅ Verified `handle_route_stamp` response shape — **BROKEN**, then **FIXED** (added `signature_bytes()`/`signature_algorithm()` accessors to `CleanAuthenticated<Foretis>`)
- Phase 8.2: ✅ Calendar `DoAttestation` explored — 5 blockers identified. All resolved by Group 4 Streams 4d/4e.
- Phase 10: ✅ Removed obsolete direct peer-call paths (`stamp_peer`, `PeerTransport::stamp`, tier wrappers). 571 tests pass.
- Phase 18.6: ✅ Unwrap/expect audit complete — `docs/security/unwrap-audit.md` with 10 ranked items, 1 Critical, 2 Moderate

**Completed 2026-06-02:**
- Signing boundary enforced: ✅ Calendar now owns its own Ed25519 signing key (per AGENTS.md § Signing Boundary)
- Documentation: ✅ SAFETY.md § Per-Component Key Ownership + AGENTS.md implementation status note
- Phase 10: ✅ Removed obsolete direct peer-call paths (`stamp_peer`, `PeerTransport::stamp`, tier wrappers). 571 tests pass.
- Phase 18.6: ✅ Unwrap/expect audit complete — `docs/security/unwrap-audit.md` with 10 ranked items, 1 Critical, 2 Moderate

**Key design decisions (resolved 2026-05-31):**
- Signing boundary: internal calls don't need signing; external boundary does
- Signing initiation: Communerdette requests signing when external transmission needed
- Key ownership: signing key stays with the time being having the TBID
- `sign_response` parameter pattern replaces `sign_tbid_message`
- `Externalized<T>` is the canonical outbound type (concrete types removed)
- `stamp_chronon` API gives Communerd serialization control

### 0a. CNSA 2.0 PQC Migration — **SPECIFIED (initial draft), awaiting human review**

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/CNSA2_PQC_MIGRATION_SPEC.md` | — | — | Initial draft 2026-12-24; 16 open questions (§23) |
| `specs/CNSA2_PQC_MIGRATION_PLAN.md` | Phases 0–10 | — | Phase 0 = wait for Local Swarm Enablement merge |

**Dependencies:** Local Swarm Enablement merged to alpha; human answers to spec §23.
**Description:** Human decision 2026-12-18 (no foretias2 rewrite; evolve in place): CNSA 2.0 pure PQ — ML-DSA-87 for pens and TBIDs, ML-KEM-1024, AES-256-GCM, SHA-384 — behind a project crypto trait backed by aws-lc-rs; record format v2 with Merkle-batched stamps signed at chronon close; signed checkpoints while walking from genesis always remains possible; PQ transport (TLS 1.3 MLKEM1024) for P2P and PtP. Supersedes Pure Rust Migration (8e).

### 0b. Use Cases (3 layers × Grade of Service) — **SPECIFIED (initial draft), awaiting human review**

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/FORETIAS_USE_CASES_SPEC.md` | — | — | Initial draft 2026-12-24; 43 use cases, GoS-0…6 ladder, 18 gaps, Q1–Q12 open (Q13 resolved) |
| `specs/FORETIAS_USE_CASES_PLAN.md` | — | Specify | Plan re-cut after review |

**Dependencies:** none for review; several gaps close via 0 and 0a.
**Description:** Human-requested use-case documentation in three layers (human application, time-family APIs, P2P network), graded by Grade of Service, across scale classes from embedded (PCIe) to interplanetary.

### 0c. Chronon Semantics and Synchronicity — **SPECIFIED (initial draft), awaiting human review**

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/CHRONON_SYNCHRONICITY_SPEC.md` | — | — | Initial draft 2026-12-28; Q1–Q17 open (§O) |
| `specs/CHRONON_SYNCHRONICITY_PLAN.md` | Phases 0–12 | — | B1 (timer-driven chronons in today's format) + inbound stamp rate limit recommended first |

**Dependencies:** none for B1/rate limit; L2–L4 synchronicity after CNSA 2.0 Phase 4.
**Description:** Human definition 2026-12-28: a chronon is the smallest unit of time of a time being; all events between clock ticks are signed to it. Chronon descriptor shared per family, human-facing explanation, inter-family chronon mapping (incl. event-driven and relativistic clocks), and the attestation progression L0 single-direction → L1 mutual → L2 pairwise synchronicity → L3 n-way mutual → L4 n-way synchronicity (best-effort rounds with explicit partial outcomes).

---

## TIER 2 — HIGH PRIORITY (blocked on Group 7 completion)

### 2. Group 4 — Calendar Active Mirroring + Proof of Storage + GNF/FB

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/COMBINED_GROUP4_PLAN.md` | 3 | 118 | **COMPLETE in handlers; NOT wired in production** — 3 items deferred (see below); Stream 4d production wiring via LOCAL_SWARM_ENABLEMENT |
| `specs/COMBINED_GROUP4_SPEC.md` | — | — | Spec (paired, revised) |
| `specs/CALENDAR_ACTIVE_MIRRORING_PLAN.md` | 18 | 0 | **DEPRECATED** → superseded by Group 4 |
| `specs/CALENDAR_PROOF_OF_STORAGE_PLAN.md` | 26 | 0 | **DEPRECATED** → superseded by Group 4 |

**Deferred (3 items):**
- `StartStream` handler — live calendar streaming to mirrors (Phase 4b.4c)
- `MirrorDispatcher` extension for mutual attestation — handlers call `communerd.line_for_tbid()` directly
- `MirrorDispatcher` extension for chronon retrieval — same reason |

**Completed 2026-06-02:**
- **4a:** ✅ Libp2p unit tests
- **4b:** ✅ Calendar Active Mirroring (4b.1-4b.5 merged, StartStream placeholder deferred)
- **4c:** ✅ Calendar Proof of Storage (C11 merkle, FFI, CalendarBlock, prove_storage, handlers, probity, integration tests)
- **4d:** ⚠️ GNF/FB Mutual Attestation — **implemented in handlers; production wiring via LOCAL_SWARM_ENABLEMENT.** Correction 2026-12-15: production `serve` never schedules mutual attestation (`every_n_chronons` is read only by the startup banner) and never wires Communerd/Chronomatter into the worker pool (`start_default_pool_with_dispatcher` passes `None, None`, `calendar/task_queue.rs:1046`), so the handlers only ever ran in tests. Toppoli does not exercise the CLI `serve` path.
- **4e:** ⚠️ Chronon Retrieval + FB Verification (get_chronon/chain, VerifyFbRecorded, integration tests) — the `get_chronon`/`get_chronon_chain` RPCs work, but the `VerifyFbRecorded` task has the same `ctx.communerd` gate as 4d (`calendar/task_queue.rs:881`), so in production `serve` it logs "no Communerd in WorkerContext" and skips; fixed by the same LOCAL_SWARM_ENABLEMENT Stream C wiring.
- **Calendar signing key:** ✅ Calendar now owns its own Ed25519 signing key (per AGENTS.md signing boundary)

**Calendar signing key implementation:**
- `Calendar::sign_foretis()` — signs with Calendar's own key
- `Calendar::calendar_public_key()` — exposes public key
- DoChrononAttestation/DoEpochAttestation handlers sign before transmission
- Documented in SAFETY.md § Per-Component Key Ownership

---

### 3. Group 6 — Mutual Attestation

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md` | — | — | **SUPERSEDED** — mutual attestation now specified in Group 4 Stream 4d |

**Dependencies:** N/A — superseded
**Blocks:** Nothing

**Note:** The mutual attestation protocol (GNF/FB) is now specified in `COMBINED_GROUP4_SPEC.md` §5 (Stream 4d) and planned in `COMBINED_GROUP4_PLAN.md` (Phases 4d.1–4d.8). This Group 6 spec is superseded and can be archived.

---

## TIER 3 — MEDIUM PRIORITY (foundational work, partially complete)

### 4. Group 3 — P2P Major Features

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/COMBINED_GROUP3_PLAN.md` | 0 | 45 | **COMPLETE** — all 4 branches merged |

**Completed 2026-05-23 (checkboxes marked 2026-06-02):**
- g3-b-noise-send: ✅ Removed `unsafe impl Send for NoiseSession` (kept `PrivKeyHandle` with justified safety comment)
- g3-f-secretbytes: ✅ Zeroizing wrap on TBID secret_bytes
- g3-e-unwrap-sweep: ✅ Bounded unwrap sweep (6 sites)
- g3-d-dht-sign: ✅ DHT record sign+verify (PeerRegistrationRecord)

---

### 5. Group 5 — Architectural Foundations

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/COMBINED_GROUP5_PLAN.md` | 30 | 20 | **Recorded COMPLETE** — g5-c closed (mTLS not needed). ⚠️ Plan file has 30 unchecked boxes (TODO:human, see top) |

**Status:**
- g5-b (crash recovery): ✅ merged
- g5-d (AGENTS.md): ✅ merged
- g5-a (clock injection): ✅ merged
- g5-c (JSON-RPC auth): **CLOSED** — mTLS not needed for open project. TLS + TBID stamps sufficient.

---

### 6. Group 1 — Type-Based Safety Enforcement (Take 3)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/COMBINED_GROUP1_TYPE_BASED_SAFETY_ENFORCEMENT_TAKE_3_PLAN.md` | 0 | 69 | **COMPLETE** — merged 2026-05-23, checkboxes marked 2026-06-02 |

**Status:** All types (`Unprocessed<T>`, `CleanAuthenticated<T>`, `Externalized<T>`) implemented and used throughout the codebase.

---

### 7. Type-Enforced Cleansing and Authentication (Legacy)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/TYPE_ENFORCED_CLEANSING_AND_AUTHENTICATION_PLAN.md` | 0 | 74 | **COMPLETE** — merged (Phases A-F), superseded by Group 1 Take 3 |

**Status:** All work merged to alpha. Superseded by `COMBINED_GROUP1_TYPE_BASED_SAFETY_ENFORCEMENT_TAKE_3_PLAN.md`. Checkboxes marked 2026-06-02.

---

## TIER 4 — LOW PRIORITY (improvements, tooling)

### 8. Redundancy Elimination

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/REDUNDANCY_ELIMINATION_PLAN.md` | 4 | 75 | **NEARLY COMPLETE** — Phases 1–13 merged on alpha (code verified 2026-12-15: e.g. `delegate_field_accessors!`, server `MirrorStore` copy gone, `From<transport::PeerAddr>`); Phases 15–17 done 2026-12-15 on branch `redundancy-docs`; **Phase 14 (JSON-RPC param helpers) queued after Local Swarm Enablement Stream B** (both rewrite `server/handlers.rs`) |
| `specs/REDUNDANCY_ELIMINATION_SPEC.md` | — | — | Spec (paired, with @Human responses; M4 and M9 @Agent replies await LGTM) |

**Dependencies:** Phase 14 → Local Swarm Enablement Stream B merged.
**Blocks:** Nothing critical.

**Spun-out Majors (Phases 15–16):** `CALENDAR_REFACTORING_SPEC/PLAN.md`, `ERROR_ARCHITECTURE_SPEC/PLAN.md` (§8a, §8b below). Phase 17 created `rust_language_development_upkeep.md` (repo root).

**Description:** Comprehensive code review found 37 redundancy findings (11 naming, 12 mechanism, 14 code) totaling ~1,470 estimated duplicated lines. Highest-impact: MirrorStore deletion (~276 lines), PQC signing macro (~190 lines), clean_auth accessor macro (~184 lines), PublicKeyBytes/SignatureBytes macro (~130 lines). Includes a bug vector: divergent default values across config files.

---

### 8a. Calendar Refactoring (from Redundancy N1, N3, N4, N5, N6)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/CALENDAR_REFACTORING_SPEC.md` | — | — | **SPECIFIED** 2026-12-15 |
| `specs/CALENDAR_REFACTORING_PLAN.md` | 53 | 2 | **QUEUED** — gated on Local Swarm Enablement merge, Error Architecture EA-3, human answers Q1–Q6; mirror phases also gated on AGENTS.md Group 4 deferral |

**Description:** 5-component Calendar (Calendar API, Storage API, `CalendarService` implementation receiving `CommunerdLine`/`TbidLine`, storage and executor handles; in-memory storage in core-engine; file-system storage in foretias-server). Also `TbidRecord`, MirrorStore consolidation, ProbityStore extraction behind a `ProbityScores` trait, `MirrorDispatcher` → TBID-keyed lines (removes `PeerAddr` from Calendar and the `Arc<Communerd>` in `WorkerContext`).

### 8b. Error Architecture (from Redundancy M6, M9)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/ERROR_ARCHITECTURE_SPEC.md` | — | — | **SPECIFIED** 2026-12-15 |
| `specs/ERROR_ARCHITECTURE_PLAN.md` | 39 | 2 | **QUEUED** — gated on Local Swarm Enablement merge and human answers Q1–Q4; Phase EA-3 unblocks Calendar Refactoring |

**Description:** Acyclic, layer-following error wrap graph; `PtPError → TransportError → ForetiasError` cause chain via a boxed `#[source]` on core `TransportError`; `NodeError → CoreError` rename with deprecated alias; `Clock` variant; `CalendarError`/`ChronomatterError`/`StorageError`/`LineError`; removal of 8 unused `NodeError` variants; triage of 21 `now_ns().unwrap_or(0)` sites.

---

### 8c. Rust Colloquial Safety & Idiom Audit

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/RUST_COLLOQUIAL_AUDIT_PLAN.md` | 139 | 48 | **Phases 1–3 largely done** (commits `8f7b998..c2c22ea`, 2026-06-11); **Phase 4 open** (investigation / user discussion: Miri, edition 2024 survey, fuzz/property gaps, `parking_lot` vs `tokio::sync`, Toppoli coverage, cargo audit/deny, `from_trusted()` design review) |
| `specs/RUST_COLLOQUIAL_AUDIT_SPEC.md` | — | — | Spec (paired) |

**Discrepancy:** checkbox state lags the commits (see TODO:human at top). Item 2.11 (`mod.rs` → path-based modules) is genuinely not done. Boxes were deliberately not bulk-ticked.

---

### 8d. Protocol Authoring Research

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/PROTOCOL_AUTHORING_RESEARCH_SPEC_PLAN.md` | 1 | 0 | **PROPOSED** — human answered questions inline 2026-05-27 (`938ff10`); awaiting go-ahead to start Phase 0/1 |

**Description:** Research project (no production code): survey how successful protocol corpora are written (Bitcoin/Ethereum, TLS/QUIC, USB, Bluetooth, …) to recommend the style and document family for a future Foretias Protocol corpus.

---

### 8e. Pure Rust Migration

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/PURE_RUST_MIGRATION_SPEC.md` | — | — | **CANCELED** 2026-12-18 — superseded by `CNSA2_PQC_MIGRATION_SPEC.md` (0a) |
| `specs/PURE_RUST_MIGRATION_PLAN.md` | 0 | — | **CANCELED** — all items `[-]` |

**Description:** Retire the C11 core and libsodium/OpenSSL/liboqs in favor of a pure-Rust workspace, after deduplication (Redundancy Elimination) settles the crypto surface. Interacts with `rust_language_development_upkeep.md` UPK-3 (`pq_signing_suite!` FFI macros).

---

### 9. Peering v1 (Auto-Port, Self-Registration, DHT Discovery)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/PEERING_V1_PLAN.md` | 8 | 17 | Phase 2 & 3 verified, Phase 4 partial, Phase 5 pending |

**Dependencies:** DHT discovery (done)
**Blocks:** Nothing critical

**Open items (8):**
- Python/Java bindings for auto-port (4 items) — blocked on bindings reintroduction
- Cross-language DHT discovery tests (4 items) — blocked on bindings reintroduction

---

### 10. Code Quality Tooling (Baseline + CI)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/CODE_QUALITY_TOOLING_PLAN.md` | 15 | 56 | **COMPLETE** — Phases 0-5, 9 done; Phase 7 deferred (test impl) |

**Dependencies:** None
**Blocks:** Nothing

**Completed 2026-06-04:**
- Phase 0: ✅ Worktree setup + baseline verified
- Phase 1: ✅ clippy.toml, rustfmt.toml, .editorconfig created
- Phase 2: ✅ Clippy baseline (150 warnings), pedantic scan (1920), documented
- Phase 3: ✅ cargo-geiger baseline (foretias-server: 302/1075 unsafe)
- Phase 4: ✅ CI workflows (clippy.yml, rustfmt.yml)
- Phase 5: ✅ Final verification, AGENTS.md updated
- Phase 6: ✅ Already completed in POST7 Audit & Cleanup
- Phase 7: ⏸️ Deferred — substantial test implementation, separate scope
- Phase 8: ✅ Already completed in Group 7 Communerdette
- Phase 9: ✅ Toppoli docs (already existed), code quality docs added

**Files delivered:**
- `p2p/clippy.toml` — too-many-lines-threshold=100, too-many-arguments-threshold=7
- `p2p/rustfmt.toml` — max_width=100, tab_spaces=4, edition=2021
- `.editorconfig` — 4-space indent, LF, UTF-8
- `docs/security/clippy-baseline.md` — 150 unique warnings, 1920 pedantic
- `docs/security/cargo-geiger-baseline.md` — unsafe code scan
- `.github/workflows/clippy.yml` — CI gate for clippy
- `.github/workflows/rustfmt.yml` — CI gate for formatting
- `AGENTS.md` — Code Quality Tooling section added

---

### 11. Clippy Fix (Warning Remediation + Refactoring)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/CLIPPY_FIX_PLAN.md` | 205 | 25 | **Recorded COMPLETE** — all waves done, merged to alpha. ⚠️ Plan file has 205 unchecked boxes (TODO:human, see top) |
| `specs/CLIPPY_FIX_SPEC.md` | — | — | Spec (paired) |

**Completed 2026-06-04:**
- Wave 1: ✅ Auto-fixable mechanical fixes (A1-A37) — 166→48 warnings
- Wave 2-3: ✅ Struct extraction (GossipLoopConfig, RegistrationConfig), type aliases, visibility, large_enum_variant, dead_code
- Wave 4a: ✅ Simple fixes (doc list, push, collapsible, question_mark)
- Wave 4b-f: ✅ Struct extractions for too_many_arguments (TimeFamilyCliConfig, CommunerdConfig, etc.)
- Wave 5: ✅ Migrate ed25519_sign → ed25519_sign_with_handle (15 calls)
- Wave 6: ✅ Final doc list indentation fix

**Result:** Zero clippy warnings, 266 tests pass, merged to alpha (086db4ba)

**Functions requiring refactoring (too_many_lines > 100):**
| Function | File | Lines | Sub-Functions |
|----------|------|-------|---------------|
| `verify_pair` | `core-engine/src/foretias/tick.rs:405` | ~120 | 4 |
| `handle_storage_proof_verify` | `foretias-server/src/server/handlers.rs:1177` | ~130 | 4 |
| `handle_do_chronon_attestation` | `foretias-server/src/calendar/task_queue.rs:305` | ~155 | 5 |
| `handle_do_epoch_attestation` | `foretias-server/src/calendar/task_queue.rs:470` | ~120 | 2 (shared) |
| `handle_verify_fb_recorded` | `foretias-server/src/calendar/task_queue.rs:781` | ~135 | 4 |
| `gossip_event_loop` | `foretias-server/src/communerd/mod.rs:551` | ~110 | struct + extraction |

**Test strategy:** Tests written BEFORE refactoring for each function. Regression tests verify behavior preservation.

---

### 12. Improve Builders and Big Functions

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/IMPROVE_BUILDERS_AND_BIG_FNS_PLAN.md` | 0 | ~35 | **COMPLETE** — all 8 waves done, merged to alpha |
| `specs/IMPROVE_BUILDERS_AND_BIG_FNS_SPEC.md` | — | — | Spec (paired) |

**Completed 2026-06-06:**
- Wave 0: ✅ Setup — `bon = "3.9"` dependency added
- Wave 1: ✅ ChrononRecord builder with fallible build
- Wave 2: ✅ Chronomatter uses builder (replace struct literals)
- Wave 3: ✅ Foretis→ForetisRecord, ExternalAttestation→ExternalAttestationRecord (rename + builders)
- Wave 4: ✅ RecordBase→BaseRecord, EpochSnapshot→EpochSnapshotRecord, ProbityReport→ProbityReportRecord
- Wave 5: ✅ Config struct builders (GossipLoopConfig, RegistrationConfig, ServeConfig, VerifyConfig)
- Wave 6: ✅ TimeFamilyCliConfig builder
- Wave 7: ✅ Migrate ::new() constructors to builders, deprecate old methods
- Wave 8: ✅ Final verification — clippy clean, fmt clean, all tests pass, merged to alpha

---

### 13. Group 2 — Workspace Hygiene (Verification Only)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/COMBINED_GROUP2_PLAN.md` | 0 | 16 | **COMPLETE** — all verification checks pass |

**Verified 2026-06-02:**
- ✅ No safety-related TODOs/FIXMEs/HACKs in production code
- ✅ All workspace tests pass (0 failures)
- ✅ trust_boundary_type_usage test passes (⚠️ 2026-12-15: its TinmanSuite half has never run — see TODO:human at top)
- ✅ No regressions in CI gates

---

### 13a. Gate Repair (toolchain 1.100 drift)

| File | Open | Done | Status |
|------|------|------|--------|
| (no spec/plan pair — tracked in commits) | 0 | — | **COMPLETE** — merged to alpha 2026-12-15 (`74e0912`) |

**Delivered:** test harness honours `CARGO_TARGET_DIR` (`CARGO_BIN_EXE` test paths); `build.rs` fails closed on unformatted bindgen output and rustfmt skips generated bindings; 11 unused dependencies removed (including the `oqs` crate); workspace lints inherited by every crate; clippy gate (lint inheritance, unreachable derive, dead field); machine-independent snapshot content, snapshots re-approved by the human 2026-12-15. Result: 639 pass / 0 fail / 18 ignored, clippy 0 warnings, fmt clean, C11 ctest 1/1.

---

## TIER 5 — DEFERRED / BACKBURNERED

These features are explicitly out of active scope. They remain as specifications for future reintroduction.

### Enterprise mTLS for Mirror-Only Peers

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/ENT_MTLS_SPEC.md` | ~10 | 0 | **PROPOSED** — enterprise feature, optional for corporate deployments |

**Description:** Optional mTLS layer for mirror connections. When enabled, mirror server requires client certificate. Uses rustls + tokio-rustls + rcgen. Not needed for open network.

### Gossip Rate Tracking and Peer Alerting

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/GOSSIP_RATE_TRACKING_SPEC.md` | ~12 | 0 | **PROPOSED** — per-TBID rate tracking with gossip alerts |

**Description:** Track request rates per TBID across multiple time windows. When thresholds exceeded, gossip signed alert to peers. Receiving peers apply lower threshold. Local throttling with cooldown.

### Encapsulation Remediation

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/ENCAPSULATION_REMEDIATION_PLAN.md` | 0 | ~50 | **COMPLETE** — all 8 waves done, merged to alpha |
| `specs/ENCAPSULATION_REMEDIATION_SPEC.md` | — | — | Spec (paired) |

**Completed 2026-06-07:**
- Wave 1: ✅ ChrononRecord — 10 fields pub(crate), ~60 access sites fixed
- Wave 2: ✅ ForetisRecord — 6 fields pub(crate), ~25 access sites fixed
- Wave 3: ✅ ExternalAttestationRecord + StampedForetis + Heartbeat + FamilyRecord — accessors + private fields
- Wave 4: ✅ Calendar — 4 fields pub(crate), ticks() accessor prevents append() bypass
- Wave 5: ✅ WorkerContext + PeerRegistrationRecord + MirrorState + LivenessCycleFlags — signing_key protected
- Wave 6: ✅ SignatureEntry + ProbityReportRecord + EpochSnapshotRecord — pub(crate) fields
- Wave 7: ✅ SoftwareCryptoServer + lower risk types — private fields + accessors

**Result:** Zero clippy warnings, 588 tests pass, merged to alpha (f284df58)

### Encapsulation Review Fixes (OCR Findings)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/ENCAPSULATION_REVIEW_FIXES_PLAN.md` | 0 | ~25 | **COMPLETE** — all 8 waves done, merged to alpha |
| `specs/ENCAPSULATION_REVIEW_FIXES_SPEC.md` | — | — | Spec (paired) |

**Completed 2026-06-08:**
- Wave 1: ✅ Setters clear signature on canonical-payload mutation
- Wave 2: ✅ Internal signing flow uses setter methods
- Wave 3: ✅ handlers.rs uses is_genesis()
- Wave 4: ✅ Calendar setters have debug_assert! validation
- Wave 5: ✅ tick_at() uses binary search O(log n)
- Wave 6: ✅ LivenessCycleFlags uses Acquire/Release ordering
- Wave 7: ✅ Removed unnecessary clone, documented dead code
- Wave 8: ✅ Final verification — zero clippy warnings, 593 tests pass

**Result:** Zero clippy warnings, 593 tests pass, merged to alpha (9acabce7)

---

### Python Bindings (Thin Client)

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/PYTHON_BINDINGS_THIN_PLAN.md` | 33 | 1 | **BACKBURNERED** |
| `specs/PYTHON_BINDINGS_THIN_SPEC.md` | — | — | Spec (paired) |
| `specs/THIN_CLIENT_SPEC.md` | — | — | Thin client specification |
| `specs/PYTHON_REMOVAL_PLAN.md` | — | — | Removal plan (executed) |

**Reason:** Removed from active scope per `SCOPE_REDUCTION_SPEC.md`. Python shim (`src/foretias/`), PyO3 bindings (`p2p/foretias-python/`), and tests (`tests/`) are not built or maintained.

**Reintroduction path:** See `SCOPE_REDUCTION_SPEC.md`. The Rust library API (`foretias-server`) exposes all protocol logic. Python bindings are a thin wrapper over this stack.

---

### Java Bindings

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/PEERING_V1_PLAN.md` (lines 534-541) | — | — | **BACKBURNERED** |

**Reason:** Removed from active scope per `SCOPE_REDUCTION_SPEC.md`. Java JNI crate (`p2p/foretias-java/`) is not built or maintained.

---

### Whitepaper

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/WHITEPAPER_PLAN.md` | 1 | 1 | **BACKBURNERED** |
| `specs/WHITEPAPER_SPEC.md` | — | — | Spec (paired) |

---

### HTTPS Transport

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/FORETIAS_6_HTTPS_TRANSPORT_PLAN.md` | 66 | 22 | **BACKBURNERED** |
| `specs/FORETIAS_6_HTTPS_TRANSPORT_SPEC.md` | — | — | Spec (paired) |

---

### Centralize P2P Documentation

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/CENTRALIZE_DEFINITION_DOCUMENTATION_OF_P2P_PLAN.md` | 0 | 0 | **BACKBURNERED** |

---

### DHT Stress Test Analysis

| File | Open | Done | Status |
|------|------|------|--------|
| `specs/DHT_STRESS_TEST_ANALYSIS_PLAN.md` | 0 | 1 | **BACKBURNERED** |

---

### Code Quality Tooling Spec

| File | Status |
|------|--------|
| `specs/CODE_QUALITY_TOOLING_SPEC.md` | **BACKBURNERED** |

### Calendar Refactoring / Error Architecture

Moved to TIER 4 (§8a, §8b) — specified 2026-12-15 by Redundancy Elimination Phases 15–16; queued, not deferred.

### fn_delegation Feature Tracking (continuing task)

| File | Status |
|------|--------|
| `rust_language_development_upkeep.md` (repo root) | **LIVING DOC** — created 2026-12-15 (Redundancy Elimination Phase 17); item UPK-1 |

**Description:** Track `#![feature(fn_delegation)]` (tracking issue [rust-lang/rust#118212](https://github.com/rust-lang/rust/issues/118212), RFC rust-lang/rfcs#3530 open; nightly-only as of 2026-12-15). Current approach: `macro_rules! delegate_field_accessors` (`core-engine/src/foretias/clean_auth.rs:86`) for passthrough accessors on trust-boundary wrappers. Evaluate migration when stable against the file's switch criteria (correctness → readability → efficiency). Review every stable release / quarterly. The same file tracks UPK-2 (edition 2024) and UPK-3 (duplicate `pq_signing_suite!`).

---

## Dependency Graph (Simplified)

```
Group 2 (pre-flight)
  └── Group 1 (Take 3 types) ──────────────────┐
       └── Group 5 (arch foundations) ──────────┤
            └── Group 3 (P2P features) ─────────┤
                 └── Group 7 (Communerdette) ◄──┘  [COMPLETE ✅]
                      │
                      ├──► Group 4 (Mirror + PoS + GNF/FB) [COMPLETE in handlers]
                      │    ├── Stream 4a: Libp2p unit tests ✅
                      │    ├── Stream 4b: Active Mirroring ✅ (4b.4c StartStream, 4b.6 deferred)
                      │    ├── Stream 4c: Proof of Storage ✅
                      │    ├── Stream 4d: GNF/FB Mutual Attestation ⚠️ handlers only → LOCAL_SWARM_ENABLEMENT
                      │    └── Stream 4e: Chronon Retrieval ✅ / VerifyFbRecorded task ⚠️ (same wiring gap)
                      │
                      ├──► POST7 Audit & Cleanup [COMPLETE ✅]
                      │
                      └──► Redundancy Elimination [Phases 1–13 ✅ alpha; 15–17 ✅; 14 queued]
                                │
Gate Repair (toolchain 1.100) [COMPLETE ✅ 74e0912]
  └──► Local Swarm Enablement [ACTIVE — Streams A–D]
         ├── Stream B ──► Redundancy Phase 14 (JSON-RPC helpers; both rewrite handlers.rs)
         └── merge ────► Error Architecture ── EA-3 ──► Calendar Refactoring
                                                        (mirror phases also gated on AGENTS.md Group 4 deferral)

Redundancy Elimination (dedup) ──► Pure Rust Migration [PLANNING]
```

---

## Quick Reference: What to Work On Next

| Priority | Item | Action |
|----------|------|--------|
| **1** | Local Swarm Enablement | Finish Streams A–D on `swarm-enablement`; `swarm_cli.rs` acceptance test; merge to alpha |
| **2** | Redundancy Elimination Phase 14 | JSON-RPC param helpers + error-return unification in `handlers.rs`, after Swarm Stream B merges |
| **3** | Pure Rust Migration | Finish planning (spec + plan on `pure-rust-plan`), human review |
| **4** | Calendar Refactoring / Error Architecture | Implement per their plans after Swarm merges; Error Architecture EA-3 first; human answers open questions |
| **5** | Index TODOs for human | Resolve the discrepancies listed at the top (Clippy Fix / Group 5 boxes, Colloquial Audit boxes, TinmanSuite, `test_pqc_bounds.c`, naming convention, edition) |
| **6** | Group 4 StartStream | Live calendar streaming to mirrors (deferred — Phase 4b.4c; AGENTS.md deferral) |
| **7** | Peering v1 | 8 items blocked on bindings reintroduction |
| **8** | Code Quality Tooling Phase 7 | 15 deferred test implementation items |
| — | Protocol Authoring Research | Awaiting human go-ahead |
