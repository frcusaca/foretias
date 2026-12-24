# PURE_RUST_MIGRATION_PLAN.md

- [x] Canceled. The human abandoned the pure-Rust ambition (2026-12-24: "no rewrite; evolve foretias in place"; C implementations such as aws-lc-rs are acceptable). Superseded by `specs/CNSA2_PQC_MIGRATION_SPEC.md` / `specs/CNSA2_PQC_MIGRATION_PLAN.md`, which reuse this plan's crypto-surface inventory.
      (2026-12-24 11:23)

**Paired spec:** `specs/PURE_RUST_MIGRATION_SPEC.md`
**Major:** Pure Rust Migration
**Status:** CANCELED 2026-12-24 (see the box above). Superseded by `CNSA2_PQC_MIGRATION_PLAN.md`.
**Integration branch (future):** `pure-rust-migration`, branched from alpha after the gate below clears.

> **Worktree path deviation.** AGENTS.md prescribes `${HOME}/tmp/foretias-worktrees/...`. The organization
> slot policy (`/etc/claude-code/CLAUDE.md`) requires worktrees under
> `/yolo/foretias/.claude/worktrees/<name>`, and that policy takes precedence. The fixed suffix for this
> plan is `5829`:
>
> - integration worktree: `/yolo/foretias/.claude/worktrees/PURE_RUST_MIGRATION_PLAN_5829`
> - per-phase worktrees: `/yolo/foretias/.claude/worktrees/pure-rust-p<N>_5829`
>
> The planning documents themselves were drafted in `/yolo/foretias/.claude/worktrees/pure-rust-plan`
> (branch `pure-rust-plan`).

> **Sizing key** (rough, for one agent with human review): **S** ≈ < 1 day, **M** ≈ 1–3 days,
> **L** ≈ 3–7 days. Sizes assume the gate below has cleared and the decisions are made.

> **Rules that apply to every phase:**
>
> - Tests first: write the new tests and see them pass against the C path before switching anything.
> - `cargo clippy --workspace --all-targets` and `cargo fmt --check` stay green.
> - No `cargo insta accept`; any snapshot change goes to the human.
> - No phase starts while any test is broken (AGENTS.md Development Rules).
> - Commit messages state Major/Phase plus model (AGENTS.md).

---

## Specification and Planning

- [-] Specify. Iterate on `PURE_RUST_MIGRATION_SPEC.md` with the human until the decisions D1–D9 (spec
      §10) are recorded.
- [-] Plan. Revise this plan after the Specify step; confirm phase order and sizing.
- [-] Wait for Redundancy Elimination + Local Swarm Enablement to land.
  - [-] `REDUNDANCY_ELIMINATION_PLAN.md` complete and merged to alpha (15 open items as of 2026-12-15).
  - [-] `LOCAL_SWARM_ENABLEMENT_PLAN.md` complete and merged to alpha.
  - [-] Calendar Refactoring / Error Architecture specs (branch `redundancy-docs`) reviewed for crypto-error
        shape. Agree that `CryptoError` will not encode C result codes (spec OC-27).
- [-] Add a `PURE_RUST_MIGRATION` entry to `specs/INDEX.md`. This was deliberately deferred: `INDEX.md` is
      being edited concurrently on `redundancy-docs`; add the entry after that merges, to avoid conflicts.

## Phase 0: Preconditions and decisions (S, human-heavy)

- [-] D1: Tier A vs Tier B "pure Rust" (spec §2.4, OC-17).
- [-] D2: compatibility stance for v1 artifacts and existing peers (OC-1, OC-3).
- [-] D3: TBID v2 composition and crate choice (`slh-dsa` vs `fips205`).
- [-] D4: Dilithium3, SPHINCS+-128s and ML-KEM-768. Drop, or replace under new IDs.
- [-] D5: P-256, BLAKE3, FROST, MD5/SHA-1 APIs. Implement or drop.
- [-] D6: `SAFETY.md` Level 1 rewrite: the `foretias-secrets` privacy model and the memory-hardening minimum.
- [-] D7: custom Noise PtP transport. Port it to `snow`, or retire it in favour of libp2p direct.
- [-] D8: commit `p2p/Cargo.lock`?
- [-] D9: `FORETIAS_4` GPU spec. Re-scope, exception, or backburner?
- [-] Re-run the spec §3 inventory against post-dedup alpha (unsafe counts, bindgen-type users, call sites),
      and update the spec.
- [-] Triage findings F1–F8 (spec §3.6). File any bug that should be fixed **before** this Major, as
      separate small tasks:
  - [-] F4: regression test plus a length-bound fix for the TBID/PQ verify panic (remote input).
  - [-] F5: KEK nonce counter race (atomic counter in C, or document it as accepted until Phase 3).
  - [-] F6: doc drift: KEK cipher name in `SAFETY.md` and HOW_SECRET; "rts"; AGENTS.md "verified" claim
        and file counts.
  - [-] F9: replace the ineffective liboqs `-D` flags in `build.rs` with real liboqs options
        (`OQS_BUILD_ONLY_LIB`, minimal build). This is a build-time win available before the migration.
- [-] Record baseline measurements in this plan:
  - clean build time;
  - incremental `cargo check -p foretias-core`;
  - stripped release binary size;
  - test count and duration;
  - `cargo tree` C-dependency list.

## Phase 1: Native Rust types and golden vectors (M, no behaviour change)

- [-] Create the integration worktree:
      `git worktree add -b pure-rust-migration /yolo/foretias/.claude/worktrees/PURE_RUST_MIGRATION_PLAN_5829 alpha`
- [-] `cd /yolo/foretias/.claude/worktrees/PURE_RUST_MIGRATION_PLAN_5829`; reset the session working
      directory to the full worktree path.
- [-] Create the phase worktree:
      `git worktree add -b pure-rust-p1 /yolo/foretias/.claude/worktrees/pure-rust-p1_5829 pure-rust-migration`
- [-] Tests first: serialization-encoding tests (serde JSON, postcard, bincode where used) pinning the current
      byte encoding of every bindgen type used as a domain type: `ForetiasHash32`, `ForetiasSig64`,
      `ForetiasPubKey32`, `ForetiasPubKey33`, `ForetiasPeerID`, `ForetiasCurve`.
- [-] Introduce native Rust newtypes with identical encodings, migrate the `CryptoServer` trait and all users,
      and keep conversions to bindgen types private to the FFI wrappers.
- [-] Unify `ForetiasCurve` (bindgen `c_uint` alias vs `crypto_server::ForetiasCurve` enum), unless
      Redundancy Elimination already did.
- [-] Golden-vector harness (`core-engine/tests/golden/`):
  - capture deterministic outputs from the C path as committed fixtures: SHA-256, HMAC nullifier, HKDF seal
    key, Merkle roots, inclusion and range proofs, Ed25519 sign for fixed seeds/messages, TBID v1
    verify-accept for a fixed keypair/signature;
  - record liboqs version, commit and date in the fixture header.
- [-] Port the C tests (`p2p/core/tests/test_*.c`) to Rust tests against the current wrappers, so coverage
      survives the C retirement. Keep the edge cases from `test_merkle_range.c`, `test_pqc_bounds.c` and
      `test_privkey.c`.
- [-] Add the `crypto-differential` test feature scaffold, with a compile-time guard against release builds.
- [-] Verify all work is committed to `pure-rust-p1`; merge into `pure-rust-migration`.

## Phase 2: Low-risk byte-exact swaps; retire OpenSSL (M)

- [-] Create the phase worktree:
      `git worktree add -b pure-rust-p2 /yolo/foretias/.claude/worktrees/pure-rust-p2_5829 pure-rust-migration`
- [-] Tests first: NIST CAVP SHA-256/HMAC vectors and RFC 5869 HKDF vectors; differential property tests
      (C vs Rust) for SHA-256, HMAC nullifier, HKDF seal key and Merkle (random trees, n ≤ 4096).
- [-] SHA-256 → `sha2` (already a declared dependency, currently unused).
- [-] Nullifier and seal-key HKDF → `hmac` / `hkdf`.
- [-] Merkle → safe Rust port of `merkle.c`:
  - golden roots and proofs must match;
  - add Kani harnesses for bounds and absence of panics, replacing the Frama-C ACSL intent;
  - add `cargo-fuzz` targets for proof verification.
- [-] RNG → `getrandom`/`OsRng`; keep `RngOps` injectable.
- [-] memzero → `zeroize`.
- [-] Per D5: drop MD5/SHA-1 (or move to `md-5`/`sha1`); drop the P-256, BLAKE3 and FROST stubs and their
      trait methods. The **C core no longer links OpenSSL** (`build.rs:134`, `CMakeLists.txt:19-20`).
      liboqs still uses it for SHA-2 (spec F9), so OpenSSL leaves only in Phase 6.
- [-] Remove this phase's cfg branches; C stays only for the primitives that are not yet migrated.
- [-] Verify all work is committed to `pure-rust-p2`; merge into `pure-rust-migration`.

## Phase 3: Secret containment in Rust, `foretias-secrets` (L, security-critical)

- [-] Create the phase worktree:
      `git worktree add -b pure-rust-p3 /yolo/foretias/.claude/worktrees/pure-rust-p3_5829 pure-rust-migration`
- [-] Tests first:
  - [-] `static_assertions` plus `trybuild` compile-fail tests: handle types are not Debug, Clone, Copy,
        Serialize or Display, and do not Deref. These replace the bindgen-based `secret_no_debug.rs`
        assertions (spec OC-22).
  - [-] A real heap-scan test (REQ-Z8.3), run first against the C path as a baseline: after a chronon
        expires, its seed bytes are not findable in process memory.
  - [-] A chronon-key disablement test: after the handle of an expired chronon is dropped, no API can produce
        a signature with that key.
  - [-] A concurrency test for KEK nonce uniqueness across threads (F5).
- [-] Two-KEK interim (spec OC-38). This phase moves only secrets that Rust already holds in plaintext:
      the seal key, `TimeFamilyServer::noise_static_priv` and the ML-KEM secret. C-held secrets move with
      their primitive: Ed25519 handles in Phase 4, Noise in Phase 5, PQ/TBID in Phase 6. No plaintext
      secret ever crosses the FFI.
- [-] Implement `foretias-secrets` (crate or private module, per D6):
  - process KEK in a `OnceLock`;
  - XChaCha20-Poly1305 with an atomic counter or random nonces;
  - `PrivKeyHandle`, `TbidSecretHandle`, `PqSecretHandle` and `NoiseStaticHandle`;
  - decrypt-use-zero into `Zeroizing<Box<…>>`;
  - **no seed export**.
- [-] Close the porous-baseline gaps: the seal key is derived on demand rather than stored (REQ-Z2.2A); the
      ML-KEM secret goes behind a handle; `SignatureBytes` is no longer used to carry secrets.
- [-] Memory-hardening minimum per D6: `PR_SET_DUMPABLE=0`, `RLIMIT_CORE=0`, and optionally an `mlock` /
      `MADV_DONTDUMP` shim with Miri and a `// SAFETY:` audit.
- [-] Rust-native HR-4 gate replacing the `secret-discipline.yml` memcmp grep (e.g. clippy
      `disallowed-methods`, or a `subtle`-only comparison API on secret-derived types).
- [-] Rewrite `SAFETY.md` Level 1, and update the HOW_SECRET REQ-Z table (supersede C-specific REQs), after
      the human approves D6.
- [-] Verify all work is committed to `pure-rust-p3`; merge into `pure-rust-migration`.

## Phase 4: Ed25519 on `ed25519-dalek`; retire libsodium signing (S–M)

- [-] Create the phase worktree:
      `git worktree add -b pure-rust-p4 /yolo/foretias/.claude/worktrees/pure-rust-p4_5829 pure-rust-migration`
- [-] Tests first:
  - RFC 8032 vectors;
  - an edge-vector differential (small-order keys, non-canonical R/S, mixed-order points) comparing the
    libsodium accept set with dalek `verify` and `verify_strict`; record which matches (spec OC-5);
  - byte-exact signature differential on random seeds and messages.
- [-] Move `PrivKeyHandle` (chronon tick keys, Calendar session key, DHT registration key) from the C KEK
      to a `foretias-secrets` handle. Keep the bounded retention (`chronomatter/mod.rs:181-186`) and the
      disablement test from Phase 3 green.
- [-] Switch Ed25519 sign (inside `foretias-secrets` handles) and verify (`VerifyOps`, DHT records, probity,
      ticks) to dalek. Document the chosen verify mode in `SAFETY.md`.
- [-] Decide the dalek version (2.x vs 3.x) together with libp2p's pinned curve25519-dalek (OC-29, OC-30).
- [-] Mixed-version Toppoli run: a C-Ed25519 node and a Rust-Ed25519 node attest each other.
- [-] Verify all work is committed to `pure-rust-p4`; merge into `pure-rust-migration`.

## Phase 5: Noise PtP transport (M–L; per D7)

- [-] Create the phase worktree:
      `git worktree add -b pure-rust-p5 /yolo/foretias/.claude/worktrees/pure-rust-p5_5829 pure-rust-migration`
- [-] Experiment (record the result in the spec): does the C `noise_xx.c` complete a handshake and transport
      round-trip with `snow` (`Noise_XX_25519_ChaChaPoly_SHA256`) in both roles?
- [-] Confirm where the remote static/TBID binding is authenticated for the PtP fallback (F2, OC-7). Add a
      test that a peer presenting an unexpected static is rejected.
- [-] **If D7 = port:**
  - [-] `NoiseSession` on `snow` (default resolver, ≥ 0.10.2 / ^0.9.7 for RUSTSEC-2026-0626), with the static
        key from a `NoiseStaticHandle`;
  - [-] a standard Ed25519→X25519 derivation or an independent per-run static (F1/OC-6);
  - [-] Noise test vectors;
  - [-] Rust↔Rust and (if the experiment passed) C↔Rust interop tests;
  - [-] keep the `NoiseSession: !Send` assertion or re-justify it.
- [-] **If D7 = retire:** route all PtP JSON-RPC over libp2p request_response, then delete `NoiseSession`,
      `noise_ptp.rs` and the `JsonRpcTransport` Noise path, with Toppoli coverage of the fallback cases.
- [-] **libsodium is no longer linked.**
- [-] Verify all work is committed to `pure-rust-p5`; merge into `pure-rust-migration`.

## Phase 6: Post-quantum; retire liboqs (L)

- [-] Create the phase worktree:
      `git worktree add -b pure-rust-p6 /yolo/foretias/.claude/worktrees/pure-rust-p6_5829 pure-rust-migration`
- [-] Experiments (record results in the spec):
  - [-] Does the chosen SLH-DSA crate verify a liboqs-0.13 SPHINCS+-SHA2-256f-simple signature? Expected no.
  - [-] Does `ml-kem` (or the chosen crate) interoperate with liboqs-0.13 `ml_kem_768` (encaps↔decaps)?
- [-] Tests first: FIPS 203/204/205 ACVP KATs for the chosen crates; property tests; fuzz the TBID v2 verify
      (lengths, truncation, over-long input, which must return an error rather than panic).
- [-] Introduce `tb_version` 2 = Ed25519 + SLH-DSA-SHA2-256f (FIPS 205, empty context):
  - honest algorithm IDs (new strings; old IDs keep their old meaning);
  - `TBIDRecord`/`ChrononRecord` carry `tb_version` explicitly;
  - genesis verification for v2 implemented, replacing the current `NotYetImplemented`.
- [-] Handle v1 per D2: either legacy-unverifiable with an explicit error, or a time-boxed legacy verifier.
- [-] Per D4: drop or replace Dilithium3 / SPHINCS+-128s / ML-KEM-768. Remove the four-keypair startup
      generation (F8) or make it lazy.
- [-] Present snapshot changes (algorithm IDs, sizes) to the human for approval; no auto-accept.
- [-] Benchmarks: SLH-DSA-256f sign/verify and startup time vs the Phase 0 baseline.
- [-] **liboqs is no longer linked**; the `deps/liboqs` gitlink is unused.
- [-] Verify all work is committed to `pure-rust-p6`; merge into `pure-rust-migration`.

## Phase 7: Retire the C core and build machinery (M)

- [-] Create the phase worktree:
      `git worktree add -b pure-rust-p7 /yolo/foretias/.claude/worktrees/pure-rust-p7_5829 pure-rust-migration`
- [-] Tag the last C-capable commit on `pure-rust-migration` as `pre-c-retirement` (rollback anchor).
- [-] Delete:
  - `p2p/core/` (sources, header, tests, CMake, Makefile);
  - `p2p/core-engine/build.rs`, `src/core/bindings.rs`, `src/core/algorithms.c/h`;
  - the `deps/liboqs` gitlink;
  - the `cc`/`bindgen` build-dependencies, the `c-core` feature and the remaining `crypto-differential`
    C-side code.
- [-] Reassess the `crate-type = ["rlib", "staticlib"]` (OC-35).
- [-] `core-engine`: replace the module-level `#[expect(unsafe_code)]` items with `#![forbid(unsafe_code)]`,
      except for the audited secrets shim if D6 kept one.
- [-] CI: remove the `apt-get install … cmake clang libsodium-dev libssl-dev` lines from all workflows;
      replace the HR-4 memcmp grep (done in Phase 3); confirm that `secret_no_debug.rs` asserts on Rust types.
- [-] Docs:
  - AGENTS.md (project structure, build steps, prerequisites, `CMAKE_BUILD_PARALLEL_LEVEL`, architecture
    diagram, peer transport table);
  - `SAFETY.md`, HOW_SECRET, `FORETIAS_3_PQC_INTEGRATION.md`, `FORETIAS_1_MVP_SPEC.md` references;
  - `rust_instructions.md` "FFI and C11 core boundaries" section;
  - `README.md`/`HOWTO.md`;
  - `docs/security/cargo-geiger-baseline.md` (unsafe count re-baselined).
- [-] Final measurements vs the Phase 0 baseline: build time, binary size, tests, `cargo tree` C list.
- [-] Verify all work is committed to `pure-rust-p7`; merge into `pure-rust-migration`.

## Phase 8 (optional, per D1 = Tier B): residual C in the dependency graph (M)

- [-] Track whether `libp2p-noise` can use snow's pure-Rust resolver natively (upstream feature or patch);
      otherwise record `ring` as an accepted exception.
- [-] If BLAKE3 was kept: build with `features = ["pure"]` (an unstable feature; document the risk), or
      drop it.
- [-] wasm32 verifier spike (if OC-32 is accepted as a goal): build `foretias-core` verify paths for
      `wasm32-unknown-unknown` / WASI.

## Merge and Finalize

- [-] Verify all work is complete in `/yolo/foretias/.claude/worktrees/PURE_RUST_MIGRATION_PLAN_5829`
      and committed to `pure-rust-migration`.
- [-] Full gate on `pure-rust-migration`:
  - `cargo test --workspace`;
  - Toppoli `--include-ignored`;
  - clippy (zero warnings) and fmt;
  - the secret-discipline workflow locally.
- [-] Merge `pure-rust-migration` to alpha.
- [-] Finalize:
  - [-] Check that this plan has all but the cleanup checkboxes completed.
  - [-] Remove the phase worktrees and branches that have been merged.
  - [-] Update `specs/INDEX.md` status.
  - [-] This is the last checkbox to be checked in this plan.

---

## Rollback Strategy

- **Phases 1–6:** the C implementation stays linked behind the default-on `c-core` feature.
  - Each phase flips one primitive's default. Rollback is a one-line feature or default change plus a
    revert of that phase's merge commit on `pure-rust-migration`.
  - alpha is untouched until the final merge.
- **Before Phase 7:** `pre-c-retirement` tag. Rolling back after Phase 7 means reverting the Phase 7 merge;
  this is feasible because Phase 7 contains deletions only, no logic changes.
- **Wire-format changes (tb_version 2, new algorithm IDs):** these cannot be rolled back once artifacts
  exist. That is why they are gated on D2/D3 and land last (Phase 6), after the reversible phases have
  soaked.
- **Soak:** run each merged phase on the integration branch through the Toppoli suite and a local swarm
  run (Local Swarm Enablement acceptance test) before starting the next phase.

## Rough Total

Phases 0–7: about 4–7 weeks of agent time plus human review, dominated by Phase 3 (secrets) and Phase 6
(PQC). Phase 5 shrinks to S if D7 = retire.

---

## Notes and Additions Log

Append dated notes here as new aspects come up. Mirror substantive concerns into spec §9.

- 2026-12-15: Initial draft (Claude Code, claude-opus-5-5). Spec seeded with OC-1…OC-36 and findings
  F1–F8.
