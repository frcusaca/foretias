# CNSA2_PQC_MIGRATION_PLAN.md

**Paired spec:** `specs/CNSA2_PQC_MIGRATION_SPEC.md`
**Major:** CNSA 2.0 PQC Migration
**Status:** DRAFT. Specify and Plan are both open; nothing below is approved for execution.
**Supersedes:** `specs/PURE_RUST_MIGRATION_PLAN.md` (canceled 2026-12-24).
**Integration branch (future):** `cnsa2-pqc-migration`, branched from alpha after Phase 0 clears.

> **Worktree path deviation.** AGENTS.md prescribes `${HOME}/tmp/foretias-worktrees/...`. The slot policy
> (`/etc/claude-code/CLAUDE.md`) requires worktrees under `/yolo/foretias/.claude/worktrees/<name>`, and that
> policy takes precedence. The fixed suffix for this plan is `4271`:
>
> - integration worktree: `/yolo/foretias/.claude/worktrees/CNSA2_PQC_MIGRATION_PLAN_4271`
>   (branch `cnsa2-pqc-migration`)
> - per-phase worktrees: `/yolo/foretias/.claude/worktrees/cnsa2-p<N>_4271` (branch `cnsa2-p<N>`)
>
> The planning documents were drafted in `/yolo/foretias/.claude/worktrees/pqc-cnsa2-spec`
> (branch `pqc-cnsa2-spec`).

> **Sizing key** (one agent with human review): **S** ≈ < 1 day, **M** ≈ 1–3 days, **L** ≈ 3–7 days,
> **XL** ≈ 1–2 weeks. Sizes assume Phase 0 has cleared and the spec §23 questions are answered.

> **Rules for every phase:**
>
> - Tests first: write the new tests (KATs, golden vectors, hostile inputs) and see them fail or pass as
>   expected before switching behaviour.
> - `cargo clippy --workspace --all-targets` (zero warnings) and `cargo fmt --check` stay green.
> - No `cargo insta accept` / `INSTA_UPDATE=always`; snapshot and golden-vector changes go to the human.
> - No phase starts while any test is broken (AGENTS.md Development Rules).
> - Key-disablement wording follows AGENTS.md "Description is Important" in code comments and docs.
> - Commit messages state Major/Phase plus model (AGENTS.md).
> - Builds: `source ~/.local/foretias-env.sh`; plain `cargo` in the worktree; at most 3 parallel builds
>   (`/yolo` is a 32 GB tmpfs).

---

## Specification and Planning

- [ ] Specify. Iterate on `CNSA2_PQC_MIGRATION_SPEC.md` with the human until §23 Q1–Q16 are answered and
      recorded in the spec.
  - [x] Initial draft written (spec §1–§26, this plan), branch `pqc-cnsa2-spec`.
        (2026-12-24 11:23)
  - [ ] Human review of the spec; answers to Q1–Q16 recorded.
  - [ ] Re-check the NSA CNSA 2.0 PDFs directly (spec §25) and correct §5 if needed.
- [ ] Plan. Revise this plan after the Specify step; confirm phase order, streams and sizing.
- [ ] Coordinator: merge `pqc-cnsa2-spec` (docs only) to alpha and add the INDEX.md entry.
- [ ] Per Q12: mark `FORETIAS_3_PQC_INTEGRATION.md` superseded and `FORETIAS_4_GPU_CRYPTO_ACCELERATION.md`
      backburnered (AGENTS.md formats), if the human agrees.

## Phase 0: Wait for Local Swarm Enablement to merge to alpha (gate; S of agent time, elapsed time external)

- [ ] **Wait for Local Swarm Enablement to merge to alpha.**
  - [ ] `swarm-enablement` (Streams A–D) merged to alpha, `swarm_cli.rs` acceptance passing.
  - [ ] `swarm-e-genesis`, `swarm-f-followups` and `security-fixes` (bugs 1–2, and 3a/3b if approved) merged.
  - [ ] D1 (walk from genesis + cache) landed in whatever form the human chose; note the API for spec §15.3.
- [ ] Redundancy Elimination Phase 14 (`server/handlers.rs`) merged or explicitly folded into Phase 4 here.
- [ ] Error Architecture EA-3: agree the `CryptoError` / `VerifyError` shape of spec §12.2.
- [ ] Re-run the spec §18 inventory against post-merge alpha (file list, counts, new files such as
      `communerd/registration.rs`, `calendar/attestation.rs`) and update the spec.
- [ ] Baseline measurements recorded in this plan: clean build time, incremental `cargo check -p
      foretias-core`, stripped release binary size, test count and duration, `cargo tree` C-dependency list,
      and the crypto benchmarks of spec §19.9 on the CPU chosen in Q14.
- [ ] Confirm all tests green on alpha (AGENTS.md: no Major work while tests are broken).

## Phase 1: Crypto trait and aws-lc-rs provider (L; no behaviour change)

- [ ] Create the integration worktree:
      `git worktree add -b cnsa2-pqc-migration /yolo/foretias/.claude/worktrees/CNSA2_PQC_MIGRATION_PLAN_4271 alpha`
- [ ] `cd /yolo/foretias/.claude/worktrees/CNSA2_PQC_MIGRATION_PLAN_4271`; reset the session working directory
      to the full worktree path.
- [ ] Create the phase worktree:
      `git worktree add -b cnsa2-p1 /yolo/foretias/.claude/worktrees/cnsa2-p1_4271 cnsa2-pqc-migration`
- [ ] Tests first:
  - [ ] Commit NIST ACVP JSON vectors (ML-DSA-87 keyGen/sigGen/sigVer; ML-KEM-1024 keyGen/encapDecap) and
        CAVP SHA-384/512, AES-256-GCM, HMAC/HKDF-SHA-384 vectors under `core-engine/tests/vectors/` with
        source commit and date.
  - [ ] Wycheproof ML-DSA/ML-KEM invalid-case vectors.
  - [ ] Cross-provider property tests (spec §19.3): same seed → same key; mutual verification; ML-KEM
        encaps/decaps across providers.
- [ ] Add `core-engine/src/crypto/` with the typed keys/signatures/digests, `SigContext` labels,
      `Primitives`, `SecretOps` (interface only), `VerifyError` (spec §12.2).
- [ ] `provider-aws-lc` (default) implementing `Primitives` with aws-lc-rs ≥ 1.20 (`signature::PqdsaKeyPair`,
      `kem`, `aead`, `digest`, `hmac`, `hkdf`, `rand`).
- [ ] `provider-libcrux` and `provider-rustcrypto` as dev-dependency differential providers, with the
      release-build `compile_error!` guard (spec §12.3).
- [ ] Start-up self-test (one vector per primitive; fatal on failure).
- [ ] CI: clippy `disallowed-types`/`disallowed-methods` (and a grep) so only `crypto/` may name crypto crates
      (REQ-AG-1). Existing Ed25519/C paths are allow-listed until their phase retires them.
- [ ] Verify all work is committed to `cnsa2-p1`; merge into `cnsa2-pqc-migration`.

## Phase 2: Secrets in Rust (`foretias-secrets`) (L; security-critical) — parallel stream S1 with Phase 3

- [ ] Create the phase worktree:
      `git worktree add -b cnsa2-p2 /yolo/foretias/.claude/worktrees/cnsa2-p2_4271 cnsa2-pqc-migration`
- [ ] Tests first:
  - [ ] `trybuild` compile-fail tests: `SigningKeyHandle`, `DecapsKeyHandle`, seed buffers are not Debug, Clone,
        Copy, Serialize or Display; a disabled handle cannot be used (move semantics).
  - [ ] Real heap-scan test (REQ-Z8.3, replacing the no-op `heap_scan_post_tick.rs`), first as a baseline
        against today's C path.
  - [ ] KEK nonce-uniqueness under concurrency (port `kek_nonce_uniqueness.rs`).
  - [ ] Crash-injection test between close signing and disablement (spec §17.3).
- [ ] Implement the process KEK (AES-256-GCM, 32-bit random field ‖ 64-bit atomic counter nonce, abort before
      wrap) and seed-only handles; `SecretOps` on the aws-lc-rs provider (`PqdsaKeyPair::from_seed`, `seed()`).
- [ ] `disable()` with `DisablementReceipt`; zeroize every buffer; no seed export outside the module.
- [ ] Passphrase-at-rest path: Argon2id → HKDF-SHA-384 → AES-256-GCM for TBID seeds (DV-1, or PBKDF2 per Q13).
- [ ] Memory hardening minimum: `PR_SET_DUMPABLE=0`, `RLIMIT_CORE=0`; optional `mlock`/`MADV_DONTDUMP`.
- [ ] Rust HR-4 gate replacing the `secret-discipline.yml` memcmp grep over C.
- [ ] Verify all work is committed to `cnsa2-p2`; merge into `cnsa2-pqc-migration`.

## Phase 3: SHA-384 everywhere and the Merkle tree (M) — parallel stream S1 with Phase 2

- [ ] Create the phase worktree:
      `git worktree add -b cnsa2-p3 /yolo/foretias/.claude/worktrees/cnsa2-p3_4271 cnsa2-pqc-migration`
- [ ] Tests first: RFC 9162 tree vectors re-instantiated with SHA-384 (golden roots and inclusion paths for
      n = 0…1,025 leaves); port the edge cases of `p2p/core/tests/test_merkle_range.c`; Kani harnesses for
      bounds; `cargo-fuzz` target for inclusion-proof verification (paths > 64 levels, index ≥ count).
- [ ] Rust Merkle with leaf prefix `0x00` and node prefix `0x01` (spec §14.2), append-only frontier
      accumulator, inclusion and range proofs.
- [ ] `TbidFingerprint` and all SHA-256 fingerprints/content hashes/PeerID derivations moved to SHA-384
      behind the new types (still fed by v1 data until Phase 4; no wire change yet where avoidable).
- [ ] Retire `HashOps::{sha256, blake3, legacy_insecure_md5, legacy_insecure_sha1}` call sites.
- [ ] Verify all work is committed to `cnsa2-p3`; merge into `cnsa2-pqc-migration`.

## Phase 4: Identity, record format v2, Merkle-batched stamps (XL; the format break)

- [ ] Create the phase worktree:
      `git worktree add -b cnsa2-p4 /yolo/foretias/.claude/worktrees/cnsa2-p4_4271 cnsa2-pqc-migration`
- [ ] Tests first:
  - [ ] Golden vectors (spec §19.2): fixed seeds → TBID fingerprints, genesis statement, records 1…N,
        stamp leaves, roots, receipts; reviewed by the human (no auto-accept).
  - [ ] Chain verifier tests: wrong `next_pen_pk_hash`, wrong `prev_statement_hash`, gap, duplicate chronon,
        two different closes for one chronon (equivocation), wrong suite, trailing bytes.
  - [ ] Receipt verify tests for every branch of spec §14.4 (malformed, content mismatch, bad inclusion, bad
        signature, unanchored → error not `false`).
  - [ ] Hostile-length fuzzing of record, leaf, receipt and path parsers (spec §19.4).
  - [ ] Pen lifecycle: exactly one signature per pen; disablement before record write; at most two pens alive
        (or the Q16 pool size).
- [ ] `TbidV2`, `TbidFingerprint`, `SuiteId`; retire `SignatureAlgorithm`/`KemAlgorithm` strings and the
      96-byte `Tbid` (`foretias/types.rs`).
- [ ] `ChrononRecordV2` canonical encoding, `GenesisStatementV2`, statement/record hashes (spec §13.4–13.5).
- [ ] Chronomatter: pen pre-generation, close signing (pipelinable), `StampLeafV2` accumulator,
      acknowledgement on stamp, receipts after close (spec §14), genesis v2 under the Chronomatter TBID.
- [ ] Take 3 gates for v2 records and receipts (`clean_auth.rs`); `verify_pair` replaced by the v2 chain
      verifier.
- [ ] External attestations as v2 receipts committed through `attestations_digest`.
- [ ] Server/client: `stamp` returns an acknowledgement; new `get_receipt`; `verify` on receipts; CLI writes
      receipt files; `prove-verification` and `inspect-attestations` on v2.
- [ ] Config: suite fixed; `chronon_ns` validated against measured capabilities (spec §7.4); 1 s gated behind
      `--demo` (H-10); receipt/leaf retention per Q4.
- [ ] `snapshot_signature.rs` to ML-DSA-87 from Argon2id seed.
- [ ] Present all snapshot/fixture changes to the human.
- [ ] Verify all work is committed to `cnsa2-p4`; merge into `cnsa2-pqc-migration`.

## Phase 5: Checkpoints, FamilyRecord v2, genesis walk, Calendar store v2 (L)

- [ ] Create the phase worktree:
      `git worktree add -b cnsa2-p5 /yolo/foretias/.claude/worktrees/cnsa2-p5_4271 cnsa2-pqc-migration`
- [ ] Tests first (spec §15.3, §19.5):
  - [ ] Property test: checkpoints and the genesis walk agree for random chains (including hierarchical
        levels).
  - [ ] Tamper tests per field class (record, key hash, root, checkpoint, FamilyRecord responsibility).
  - [ ] Regression test that the genesis walk is reachable in every build (not feature-gated).
  - [ ] Checkpoint by a Calendar not responsible per FamilyRecord → rejected.
- [ ] `CalendarCheckpointV2` production every K records (Q3), hierarchical levels, `get_checkpoint` RPC;
      Calendar signs at the `CommunerdetteLine` boundary (SAFETY.md Level 2).
- [ ] `FamilyRecord` v2 (ML-DSA-87 k×k matrix, full member keys, `calendar_responsible_for`), DoS bound kept.
- [ ] `verify_chain_from_genesis` with resumable `verified_through` cache, building on the D1 code from
      Local Swarm Enablement; `foretias audit --from-genesis`; Calendar priority-5 background audit task.
- [ ] Communerdette `get_tick` / slice anchoring via checkpoint + FamilyRecord (spec §14.4 step 6b).
- [ ] Calendar store: AES-256-GCM with a key derived on demand (closes REQ-Z2.2A); v2 canonical encoding;
      SHA-384 proof-of-storage Merkle.
- [ ] Verify all work is committed to `cnsa2-p5`; merge into `cnsa2-pqc-migration`.

## Phase 6: Signed network records under ML-DSA-87 (M) — after Phase 4; parallel with Phase 5

- [ ] Create the phase worktree:
      `git worktree add -b cnsa2-p6 /yolo/foretias/.claude/worktrees/cnsa2-p6_4271 cnsa2-pqc-migration`
- [ ] Tests first: tampered-record tests for every record type (rust_instructions.md security review list);
      size test of DHT records against the Kademlia maximum packet size.
- [ ] DHT pointer records keyed by fingerprint, signed by the owning TBID (D7 carried forward); confirm or raise
      the Kademlia packet limit, else fingerprint-only records (spec §16.4).
- [ ] Probity reports (single signature; drop `slow_signature`), heartbeats, mutual-attestation requests,
      signed `/verify` results, Communerd envelopes per Q6.
- [ ] Epoch snapshot per Q11 (list of ML-DSA-87 signatures) or leave backburnered; retire FROST stubs.
- [ ] Update SAFETY.md Level 2 key table to spec §17.1.
- [ ] Verify all work is committed to `cnsa2-p6`; merge into `cnsa2-pqc-migration`.

## Phase 7: PQ transport (L, ≈ 3 weeks) — parallel stream S2, may start right after Phase 1

- [ ] Create the phase worktree:
      `git worktree add -b cnsa2-p7 /yolo/foretias/.claude/worktrees/cnsa2-p7_4271 cnsa2-pqc-migration`
- [ ] Spike (S), result recorded in spec §16.4: can `libp2p-tls` (0.7/0.8) be given a rustls
      `CryptoProvider` restricted to `MLKEM1024` + `TLS13_AES_256_GCM_SHA384`, and does its upgrade output expose
      `export_keying_material`? If not: `[patch.crates-io]` fork + upstream PR; if neither is sustainable,
      escalate to the human with option (iv).
- [ ] Tests first (spec §19.7): classical-only and hybrid-only peers refused; binding replayed on another
      connection rejected; PeerId without TBID binding never `Verified`.
- [ ] Swap `libp2p-noise` for the PQ TLS security upgrade in `communerd/p2p/swarm.rs` / `behaviour.rs`.
- [ ] `TbidBindingV2` channel-binding handshake (ML-DSA-87 over the TLS exporter) in `tbid_handshake.rs`;
      `TbidBindingStatus::Verified` only after it.
- [ ] PtP: replace C Noise_XX with `tokio-rustls` using the same provider config and binding code
      (`json_rpc_transport.rs`, `server/mod.rs::start_tcp`, `foretias-client/src/noise_ptp.rs`); retire
      `core-engine/src/noise.rs` and the `NoiseSession: !Send` workaround.
- [ ] Toppoli and swarm runs over PQ transport.
- [ ] Verify all work is committed to `cnsa2-p7`; merge into `cnsa2-pqc-migration`.

## Phase 8: Retire the C11 core and its build machinery (M)

- [ ] Create the phase worktree:
      `git worktree add -b cnsa2-p8 /yolo/foretias/.claude/worktrees/cnsa2-p8_4271 cnsa2-pqc-migration`
- [ ] Tag the last C-capable commit on `cnsa2-pqc-migration` as `pre-c-retirement` (rollback anchor).
- [ ] Confirm every C test has a passing Rust replacement (spec §11.4, §18.4) before retiring the C sources.
- [ ] Retire `p2p/core/`, `core-engine/build.rs`, `core/bindings.rs`, `core/algorithms.c/.h`, the
      `deps/liboqs` gitlink, the `cc`/`bindgen` build-dependencies, `crypto_server/signing_*.rs`,
      `kem_mlkem.rs`, `core/{identity,signing,hashing,rng,merkle}.rs` C wrappers.
- [ ] `core-engine`: `#![forbid(unsafe_code)]` except any audited secrets shim; re-baseline
      `docs/security/cargo-geiger-baseline.md`.
- [ ] CI: drop `cmake clang libsodium-dev libssl-dev` installs; add the aws-lc-rs toolchain needs; optional
      FIPS job per Q8.
- [ ] Docs: AGENTS.md (structure, build steps, prerequisites, architecture diagram, peer transport table),
      SAFETY.md Level 1 rewrite, HOW_SECRET REQ-Z table, `rust_instructions.md` "FFI and C11 core boundaries"
      and DHT-record rule (Ed25519 → ML-DSA-87), HOWTO.md, README.md.
- [ ] Final measurements vs the Phase 0 baseline.
- [ ] Verify all work is committed to `cnsa2-p8`; merge into `cnsa2-pqc-migration`.

## Phase 9: PQ swarm acceptance, performance and storage validation (M)

- [ ] Create the phase worktree:
      `git worktree add -b cnsa2-p9 /yolo/foretias/.claude/worktrees/cnsa2-p9_4271 cnsa2-pqc-migration`
- [ ] `swarm_cli.rs` with v2 (spec §19.8): N = 3 and N = 10 families; discovery over PQ transport; mutual
      attestation with batched stamps; cross-verify via checkpoints; late joiner anchors by checkpoint and
      confirms by genesis walk.
- [ ] Criterion benchmarks (spec §19.9) on the Q14 CPU; record per-chronon CPU, bytes per record, receipt
      latency distribution; update spec §7–§8 with measured values.
- [ ] High-resolution bench: pre-generation pool + pipelined signing at 10 ms and 1 ms chronons; confirm the
      `chronon_ns` capability check refuses unsustainable values.
- [ ] Provider-swap replay test (spec §19.3) with libcrux and RustCrypto providers.
- [ ] Verify all work is committed to `cnsa2-p9`; merge into `cnsa2-pqc-migration`.

## Phase 10 (optional, per Q7/Q10/Q15)

- [ ] Q7: tag `foretias-v1-final` on alpha before the integration merge and publish its binary as the
      read-only v1 verifier.
- [ ] Q10: write a spec for hierarchical time families (child chain anchoring, summarisation policy).
- [ ] Q15: design `SuiteRenewalV1` (evidence renewal under a future suite).
- [ ] Q9: SLH-DSA hedge co-signature on TBIDs/genesis/checkpoints, if approved.

## Merge and Finalize

- [ ] Verify all work is complete in `/yolo/foretias/.claude/worktrees/CNSA2_PQC_MIGRATION_PLAN_4271` and
      committed to `cnsa2-pqc-migration`.
- [ ] Full gate on `cnsa2-pqc-migration`: `cargo test --workspace`; Toppoli `--include-ignored`; `swarm_cli.rs`;
      clippy (zero warnings) and fmt; fuzz targets for a fixed time budget; ACVP vectors on every provider.
- [ ] Merge `cnsa2-pqc-migration` to alpha.
- [ ] Finalize:
  - [ ] Check that this plan has all but the cleanup checkboxes completed.
  - [ ] Remove the merged phase worktrees and branches.
  - [ ] Update `specs/INDEX.md` status.
  - [ ] This is the last checkbox to be checked in this plan.

---

## Dependencies and Parallel Streams

```
Phase 0 (gate: Local Swarm Enablement merged)
   │
Phase 1 (crypto trait + aws-lc-rs provider)
   ├──────────────┬───────────────────────────┐
Phase 2 (secrets) Phase 3 (SHA-384, Merkle)   Phase 7 (PQ transport)   ← streams S1 and S2
   └──────┬───────┘                            │
       Phase 4 (TBID v2, record v2, batched stamps)
          ├──────────────┐                     │
       Phase 5         Phase 6                 │
       (checkpoints,   (network records)       │
        genesis walk)    │                     │
          └──────┬───────┴─────────────────────┘
              Phase 8 (retire C11 core) → Phase 9 (PQ swarm acceptance) → Merge
```

- Up to three agents can work at once after Phase 1 (S1: Phases 2+3; S2: Phase 7; later Phases 5 and 6 in
  parallel). The 3-parallel-build limit of `/yolo` applies.
- Phase 7 touches `communerd/p2p/*` and transport files only; Phase 4–6 touch domain, Calendar and record code.
  The overlap is `tbid_handshake.rs` (Phase 7) vs TBID types (Phase 4): Phase 7 codes against the Phase 1 typed
  keys and rebases onto Phase 4 before merge.

## Effort Summary

| Phase | Size | Agent time (rough) |
|---|---|---|
| 0 | S + external wait | 0.5 day |
| 1 | L | 4–6 days |
| 2 | L | 4–6 days |
| 3 | M | 2–3 days |
| 4 | XL | 8–12 days |
| 5 | L | 5–7 days |
| 6 | M | 2–3 days |
| 7 | L | ≈ 3 weeks incl. spike and upstream PR |
| 8 | M | 2–3 days |
| 9 | M | 2–3 days |
| **Total** | | **≈ 9–12 weeks of agent time serial; ≈ 6–8 weeks with streams S1/S2 in parallel, plus human review** |

## Rollback Strategy

- Phases 1–3 add the new layer beside the old one; rollback is reverting a phase merge on the integration branch.
- Phase 4 is the format break. Before it, tag `pre-v2-format` on `cnsa2-pqc-migration`. alpha is untouched until
  the final merge.
- Phase 8 contains retirements only; rollback is reverting its merge (anchor `pre-c-retirement`).
- Wire/disk formats cannot be rolled back once artefacts exist outside test data; nothing is deployed today,
  which is why the break is taken now.

---

## Notes and Additions Log

- 2026-12-24: Initial draft (Claude Code, claude-opus-5-5), together with the spec. Supersedes
  `PURE_RUST_MIGRATION_PLAN.md`.
