# CNSA2_PQC_MIGRATION_SPEC.md

**Major:** CNSA 2.0 PQC Migration
**Paired plan:** `specs/CNSA2_PQC_MIGRATION_PLAN.md`
**Status:** DRAFT (Specify, initial draft). Not approved for execution. Open questions are in §23.
**Created:** 2026-12-24, from alpha `45c14e3`, on branch `pqc-cnsa2-spec`.
**Supersedes:** `specs/PURE_RUST_MIGRATION_SPEC.md` / `_PLAN.md` (canceled 2026-12-24; its crypto-surface
inventory is reused in §18) and, once the human agrees (Q12), `specs/FORETIAS_3_PQC_INTEGRATION.md`.
**Human input:** `~/yolo/ANSWERS-2026-12-18.md` (answers to the 2026-12-16 briefing) plus the coordinator's
relay of the human's decisions on 2026-12-24 ("no rewrite; evolve foretias in place"). Replies to every
`(@agent …)` comment in the answers file are in §24.
**Measured data:** the 2026-12-16 provider spike on this host (Intel Xeon E7-8890 v4, Broadwell, AVX2 +
AES-NI, no SHA-NI, no AVX-512; Rust 1.100.1; one core pinned). The spike's working directory has since been
cleared from the scratch area; its numbers below were recovered verbatim from the spike's session record.

> **How to use this document.** §1–§4 state what and why. §5–§10 are the analysis the human asked for in the
> T8 comment (alternatives, performance, storage per decade, overhaul horizon, hardware). §11–§17 are the
> design. §18 is the call-site inventory. §19–§22 cover tests, compatibility, scalability and risks. §23 lists
> questions for the human; §24 answers the human's comments. Embedded `(@human …)` / `(@agent …)` comments
> follow AGENTS.md conventions. Paths are relative to the repository root unless they start with a crate name,
> in which case they are relative to `p2p/`. "This host" means the slot machine above.

---

## 1. Summary

Foretias will move, in place and in one coordinated format break, from Ed25519 + round-3 SPHINCS+ +
SHA-256/BLAKE3 + XSalsa20/ChaCha20 + X25519 to the **NSA CNSA 2.0** suite, pure post-quantum with no classical
half:

- **ML-DSA-87** (FIPS 204) for every signature: chronon pens, TBIDs of all three time beings, genesis,
  Calendar checkpoints, FamilyRecords, DHT records, envelopes, probity, heartbeat and snapshot signatures.
- **ML-KEM-1024** (FIPS 203) + **AES-256-GCM** for transport encryption on both the libp2p path and the PtP
  fallback, via TLS 1.3 with the pure `MLKEM1024` group, plus an ML-DSA-87 TBID channel binding.
- **SHA-384** (and SHA-512 where a 64-byte output is needed) for every fingerprint, hash chain and Merkle tree;
  HMAC/HKDF-SHA-384 for derivation; AES-256-GCM for keys at rest and the in-memory KEK.
- **Argon2id** stays for passphrase-to-key derivation, as a documented deviation (DV-1).

Three structural changes ride on the same break, because each one changes the record format anyway:

1. **Merkle-batched stamps** (F2-3 b): stamps of a chronon go into a SHA-384 Merkle tree; the pen signs the
   root once at chronon close. The chronomatter thereby attests, with one signature, to the complete ordered
   set of stamps it made in that chronon.
2. **Record format v2** (`tb_version = 2`): one pen public key and **one** close signature per record,
   chaining to the next pen by its SHA-384 hash ("Layout B", 37% smaller than porting today's two-signature
   layout). Each pen signs exactly once and is then cryptographically disabled.
3. **Signed checkpoints and FamilyRecord v2** (F2-7 a, Group 7 §19) from the first v2 record, with the
   **walk from genesis always possible and tested**.

All cryptography goes through one Foretias-owned trait (`crypto::{Primitives, SecretOps}`, §12), backed by
**aws-lc-rs** (ML-DSA stable since 1.18; FIPS 140-3 certificates #5595/#5596 for the AWS-LC 4 module cover
ML-DSA and ML-KEM), with libcrux and RustCrypto as test-only differential providers. The C11 core's
cryptography (libsodium, OpenSSL, liboqs) is retired (§11.4). The pure-Rust ambition is abandoned.

Headline numbers (details in §7–§9):

| Quantity | Value |
|---|---|
| v2 record (ML-DSA-87, Layout B) | ≈ 7.5 KB (today's layout ported: ≈ 12.0 KB) |
| Storage per decade at 60 s / 1 s / 100 ms / 1 ms | 39 GB / 2.4 TB / 24 TB / 2.4 PB per copy |
| Pen work per chronon (keygen + close sign) | ≈ 282 µs on this 2016 host; ≈ 91 µs on a 2025 server core |
| Shortest chronon one core can sustain (pen work only) | ≈ 0.3 ms here, ≈ 0.1 ms on a current core; shorter needs pipelining across cores, hardware, or hierarchy (§7) |
| Genesis walk per decade at 60 s | ≈ 7.5 core-minutes of verification, ≈ 39 GB download |
| Receipt | ≈ 0.3–1.1 KB compact, ≈ 8 KB self-contained |
| Estimated service life before a complete public-key overhaul | about 2–3 Earth decades (to ~2050), with a review each decade; symmetric/hash layer 4+ decades (§9) |

---

## 2. Scope and Relation to Other Work

### 2.1 In scope

- The crypto trait and provider layer; secret containment in Rust; record format v2; Merkle-batched stamps;
  checkpoints; FamilyRecord v2; all signed network records; PQ transport for libp2p and PtP; retirement of the
  C11 core's cryptography and build machinery; tests, benchmarks and the PQ swarm acceptance run.

### 2.2 Out of scope (this Major)

- Group 4b/4c mirror features that AGENTS.md defers (StartStream, proof-of-storage follow-ups). When they
  resume they use v2 formats. Mirror *storage* of full history is assumed (F2-10).
- Epoch consensus / FROST (P2P sub-spec 8): FROST is dropped (no standardised PQ threshold signature); epoch
  snapshot signing is Q11.
- GPU acceleration (`FORETIAS_4`): its design (C11 + CUDA, SPHINCS+-128s, AES-128 PMAC, SHA-256) is not
  CNSA-compatible; §10 says what GPU work would look like now. Recommend backburnering it (Q12).
- The foretias2 rewrite and repo move (briefing T12/T13): **not pursued**; the human chose to evolve foretias
  in place.

### 2.3 Gates and interactions

| Work | Relation |
|---|---|
| Local Swarm Enablement (`swarm-enablement`, plus `swarm-e-genesis`, `swarm-f-followups`, `security-fixes`) | **Hard gate** (Plan Phase 0). It rewrites the same files (`chronomatter/mod.rs`, `clean_auth.rs`, `communerdette.rs`, `handlers.rs`, `registration.rs`) and supplies the walk-from-genesis + cache (D1 a) that §15.3 builds on and the swarm acceptance test reused in §19.8. |
| Redundancy Elimination Phase 14 | Touches `server/handlers.rs`; sequence it before Phase 4 of this plan or fold it in. |
| Calendar Refactoring / Error Architecture | `CryptoError` / `VerifyError` shape (§12.2) should be agreed with Error Architecture EA-3. Calendar Refactoring's priority queue is where the checkpoint and genesis-walk tasks land. |
| Group 7 §19 (Time Family model) | Adopted with the changes in §13.6 and §15.4 (single algorithm; redefined fast/full wrappers). |
| `HOW_SECRET_IS_SECURED_BY_SOFTWARE_SPEC.md`, `SAFETY.md` Level 1–2 | Rewritten in Phase 2/8 (secrets in Rust, AES-256-GCM KEK, new key table §17.1). |
| `FORETIAS_6_HTTPS_TRANSPORT_SPEC.md` | If ever built, reuses the §16.4 rustls configuration. |

---

## 3. Requirements

| ID | Requirement |
|---|---|
| REQ-ALG-1 | Every signature that carries trust is ML-DSA-87 (pure ML-DSA; not HashML-DSA). No Ed25519, SPHINCS+/SLH-DSA, Dilithium3 or P-256 remains on any v2 trust path. |
| REQ-ALG-2 | Every key establishment is ML-KEM-1024. Every symmetric encryption is AES-256-GCM. |
| REQ-ALG-3 | Every fingerprint, hash chain, Merkle tree and content hash is SHA-384 (SHA-512 only where 64 bytes are needed). BLAKE3, SHA-256 (general use), MD5, SHA-1, XSalsa20 and ChaCha20 leave the v2 code. |
| REQ-ALG-4 | Deviations from CNSA 2.0 are listed, justified and approved (§5.4). |
| REQ-AG-1 | All cryptography goes through the Foretias crypto trait (§12); no other module imports a crypto library. |
| REQ-AG-2 | Providers are swappable without changing any byte on the wire or on disk; cross-provider tests prove it. |
| REQ-AG-3 | Every signed or hashed structure names its suite (`SuiteId`), so a future suite can be added without ambiguity (§9.4). |
| REQ-REC-1 | New record format `tb_version = 2`, canonical binary encoding, strict parsing (§13). |
| REQ-STP-1 | Stamps are Merkle-batched per chronon; the pen signs the root once at close (§14). |
| REQ-CK-1..3 | Signed checkpoints from the first v2 record; walking from genesis always possible and tested (§15). |
| REQ-TR-1..5 | PQ transport for libp2p and PtP; ML-DSA-87 channel binding; standard protocols only (§16). |
| REQ-KEY-1 | Secrets live in `Zeroizing`/handle types from allocation to hand-off; pens are stored as seeds only, never persisted, and cryptographically disabled after their one signature (§17). |
| REQ-TST-1 | NIST ACVP/KAT, cross-provider, hostile-length, chain/checkpoint/genesis-walk and PQ swarm acceptance tests pass before merge (§19). |
| REQ-PERF-1 | The 60 s default and 1 s demo chronons run with < 1% of one core spent on pen work; §7 states the limits for shorter chronons. |

---

## 4. Decisions

### 4.1 Human decisions (binding)

| ID | Decision | Source |
|---|---|---|
| H-1 | No rewrite; evolve foretias in place. Pure-Rust ambition abandoned; `PURE_RUST_MIGRATION_PLAN.md` canceled. | coordinator relay 2026-12-24; ANSWERS T11 comment |
| H-2 | CNSA 2.0, pure PQ, assuming at least beta-quality implementations. | ANSWERS F2-1 |
| H-3 | ML-DSA-87 for chronon pens. | ANSWERS F2-2 |
| H-4 | ML-DSA-87 for TBIDs (replacing Ed25519 and SPHINCS+ everywhere). | ANSWERS T2 comment, F2-4 |
| H-5 | Own crypto trait/service, backed by libraries of our choice; C implementations acceptable; prefer aws-lc-rs; when all options are pre-release, the most popular/active/audited. | ANSWERS T11, F2-5 |
| H-6 | Merkle-batched stamps. | ANSWERS F2-3 (b) |
| H-7 | Signed checkpoints from the start; walking from genesis must always remain possible. | ANSWERS F2-7 |
| H-8 | PQ transport encryption for P2P too, not only application-level signing. | ANSWERS F2-6 |
| H-9 | SHA-384 everywhere, AES-256-GCM, retire BLAKE3 and XSalsa20. | ANSWERS F2-8 (a) |
| H-10 | 60 s default chronon; 1 s only for demos; mirrors keep full history. | ANSWERS F2-10 (a) |

### 4.2 Derived decisions (proposed here; the human may overrule)

| ID | Decision | Rationale | See |
|---|---|---|---|
| D-1 | Record Layout B: one pen key + one close signature per record, next pen committed by SHA-384 hash. | 37% smaller, one verification per record, one signature per pen; enabled by H-6. | §13.3 |
| D-2 | Chain the hash of the *unsigned* statement, so closes can be signed in a pipeline. | Lets high-resolution chronomatters scale across cores. | §13.4, §7.3 |
| D-3 | `TbidFingerprint` = SHA-384 of the TBID key is the identifier everywhere; full keys travel only where first needed. | Saves 2.6 KB per stamp and per record. | §13.2 |
| D-4 | Domain-separation label prepended to every signed message; FIPS 204 context left empty. | aws-lc-rs FIPS module rejects non-empty contexts. | §12.2 |
| D-5 | aws-lc-rs as the single release provider; libcrux + RustCrypto as differential test providers. | H-5; ML-DSA stable; FIPS certificates cover ML-DSA/ML-KEM; fastest measured. | §11 |
| D-6 | TLS 1.3 (rustls + aws-lc-rs, pure `MLKEM1024`, `TLS13_AES_256_GCM_SHA384`) as the libp2p security upgrade and as the PtP transport; ML-DSA-87 channel binding. | Standard protocol, CNSA group, covers DHT/gossip too. | §16 |
| D-7 | Retire the C11 core's cryptography and the custom Noise_XX. | Everything it provides is replaced; it carries known bugs and a second build system. | §11.4 |
| D-8 | Clean break to v2; no v1 reading in v2 nodes; optional legacy verifier = a tagged v1 binary. | Nothing is deployed. | §20 |
| D-9 | Checkpoint every 64 records by default, hierarchical above that. | about 1% storage overhead at 60 s; logarithmic anchoring. | §15.2 |
| D-10 | Calendar keeps per-chronon leaf hashes at least until receipts are delivered (retention policy Q4). | Needed to serve inclusion paths. | §14.5 |

---

## 5. CNSA 2.0, and What It Means for Foretias

### 5.1 The suite

From NSA's CNSA 2.0 algorithms advisory (May 2025) and FAQ (v2.1, Dec 2024), as reproduced by the sources in
§26 (NSA's own PDFs returned HTTP 403 to automated fetching on 2026-12-24, so the table rests on secondary
reproductions and the IETF CNSA 2.0 TLS profile draft; **re-check against the NSA PDFs before quoting**):

| Purpose | Algorithm | Parameters | Notes |
|---|---|---|---|
| Symmetric encryption | AES (FIPS 197) | 256-bit key | |
| Key establishment | ML-KEM (FIPS 203) | ML-KEM-1024 only | pre-FIPS "Kyber" does not comply |
| Signatures | ML-DSA (FIPS 204) | ML-DSA-87 only | HashML-DSA not permitted; pre-FIPS "Dilithium" does not comply |
| Hashing | SHA-2 (FIPS 180-4) | SHA-384 or SHA-512 | SHA-256 only inside LMS/XMSS parameter sets; SHA-3 only for internal hardware integrity |
| Software/firmware signing | LMS, XMSS (SP 800-208) | single-tree only (no HSS, no XMSS^MT); LMS SHA-256/192 recommended | |
| Not in the suite | SLH-DSA, FN-DSA (NSA says later NIST PQC standards will not be added) | | |

Hybrid is **not required**; the CNSA 2.0 TLS profile draft uses pure ML-KEM-1024 and ML-DSA-87.

### 5.2 Timeline

| Category (closest foretias analogue) | Support and prefer by | Exclusively use by |
|---|---|---|
| Software/firmware signing (release signing) | 2025 | 2030 |
| Web browsers/servers, cloud services (a foretias node serving stamps) | 2025 | 2033 |
| Traditional networking equipment | 2026 | 2030 |
| Operating systems | 2027 | 2033 |
| Niche equipment (embedded families) | 2030 | 2033 |
| Custom applications and legacy | update or replace by 2033 | |

NSS acquisitions must be CNSA 2.0 compliant from 1 Jan 2027; NSA's goal is all NSS quantum-resistant by 2035.
NIST IR 8547 (final, 27 Oct 2026) deprecates quantum-vulnerable public-key algorithms (including Ed25519)
after 2030 and disallows them after 2035, at every strength.

### 5.3 What changes in foretias, item by item

| Today | v2 | Where |
|---|---|---|
| Ed25519 per-chronon pens | ML-DSA-87 pens, one signature each | §13, §17 |
| TBID = Ed25519 ‖ SPHINCS+-SHA2-256f (round 3), 96 B | TBID = ML-DSA-87 key, 2,592 B; 48-byte SHA-384 fingerprint as identifier | §13.2 |
| Two Ed25519 signatures per record | One ML-DSA-87 close signature per record | §13.3 |
| Per-stamp signature | Merkle-batched, one root signature per chronon | §14 |
| SHA-256 content hashes, PeerIDs, Merkle (no node prefix) | SHA-384 everywhere; RFC 9162-style tree with leaf/node prefixes | §14.2 |
| BLAKE3 stub, MD5/SHA-1 legacy APIs | dropped | §12.2 |
| XSalsa20-Poly1305 KEK (C), ChaCha20-Poly1305 calendar seal | AES-256-GCM | §17.4 |
| X25519 + ChaCha20 (libp2p-noise; custom C Noise_XX) | TLS 1.3, `MLKEM1024` + `TLS13_AES_256_GCM_SHA384`, ML-DSA-87 binding | §16 |
| Dilithium3 / SPHINCS+-128s optional stamp algorithms; ML-KEM-768 | dropped (single suite) | §11.4 |
| HMAC-SHA256 nullifier, HKDF-SHA256 seal key | HMAC/HKDF-SHA-384 | §12.2 |
| Argon2id (snapshot keys, passphrases) | kept (DV-1) | §5.4 |

### 5.4 Deviations from CNSA 2.0 (for approval)

CNSA 2.0 formally binds US national security systems; for an open project it is a benchmark chosen by the
human. These are the places where v2 does not meet it literally:

| ID | Deviation | Why | Alternative |
|---|---|---|---|
| DV-1 | **Argon2id** derives keys from passphrases (TBID seed at rest, snapshot-test keys). Not a NIST-approved KDF. | Memory-hard; much stronger against GPU/ASIC guessing than PBKDF2. Its output only feeds HKDF-SHA-384 and AES-256-GCM, so the CNSA primitives still do the cryptography. | PBKDF2-HMAC-SHA-384 (SP 800-132) with a high iteration count, for strict compliance (Q13). |
| DV-2 | The default build uses aws-lc-rs **without** its FIPS feature; the algorithms are CNSA, the module is not a validated build. | The FIPS build needs CMake + Go and pins an older module line; not needed for an open project today. | `provider-aws-lc-fips` build profile (Q8). |
| DV-3 | The libp2p **PeerId and TLS certificate stay classical** (Ed25519 identity, ECDSA P-256 certificate in libp2p-tls). | rust-libp2p has no PQ identity keys. The PeerId is used as a routing label only; all trust comes from ML-DSA-87 TBID binding over the PQ channel (§16.4). | Wait for upstream PQ identity; or carry a libp2p fork (large). |

Not deviations: HMAC-SHA-384 and HKDF-SHA-384 (NIST-approved constructions over a CNSA hash); AES-256-GCM
deterministic nonces (SP 800-38D §8.2.1); ML-DSA hedged signing (FIPS 204 default).

---

## 6. Compliant PQC Alternatives and Their Tradeoffs (human request, T8)

### 6.1 How much choice CNSA 2.0 leaves

Very little at the algorithm level: one signature scheme for general use (ML-DSA-87), one KEM (ML-KEM-1024),
one cipher (AES-256), two hashes (SHA-384/512), and LMS/XMSS only for software/firmware signing. The real
choices for foretias are therefore (a) *how* the one signature scheme is used (§6.2), and (b) whether to accept
a documented deviation for a specific job (§6.3). Non-compliant schemes are listed for comparison, because the
human asked for tradeoffs and because a future suite may need them (§9.4).

### 6.2 Compliant design alternatives (all ML-DSA-87)

| Alternative | Pen signatures per chronon | Bytes per record | Receipt | Finality | Verdict |
|---|---|---|---|---|---|
| A1. Today's design ported: per-stamp pen signature, two signatures per record | stamps + 2 | ≈ 12.0 KB | ≈ 4.6 KB signature + key reference | immediate | Works, but stores one 4.6 KB signature per stamp and keeps the "many signatures per pen" model. |
| A2. Merkle batching, Layout A (two record signatures) | 2 | ≈ 12.0 KB | 0.3–1.1 KB compact | ≤ 1 chronon | Possible, but the second signature buys nothing once the next key is pre-committed. |
| **A3. Merkle batching, Layout B (one close signature, hash-chained next key)** | **1** | **≈ 7.5 KB** | **0.3–1.1 KB compact, ≈ 8 KB self-contained** | **≤ 1 chronon** | **Recommended (D-1, H-6).** |
| A4. A3 plus provisional per-stamp receipts (F2-3 c) | stamps + 1 | ≈ 7.5 KB | provisional 4.6 KB, then final | immediate (provisional) | Human chose (b); not adopted. Possible later as an option for low-latency clients. |
| A5. "Pen epochs": one pen per M chronons, chronon records hash-chained inside an epoch | 1 per M chronons | ≈ 7.5 KB / M + ≈ 150 B per chronon | same as A3 | ≤ 1 chronon | Only for very high resolution; weakens disablement granularity to M chronons (§7.4). |

### 6.3 Deviating and non-compliant alternatives, compared

Sizes in bytes; timings from the spike on this host (single core, median; ML-DSA via aws-lc-rs unless noted;
hash-based via RustCrypto). "Layout" refers to §13.3.

| Scheme | CNSA 2.0 | pk | sig | keygen | sign | verify | Fit for pens | Fit for TBID / checkpoints |
|---|---|---|---|---|---|---|---|---|
| **ML-DSA-87** | **yes** | 2,592 | 4,627 | 86 µs | 166 µs (mean 195) | 85 µs | good | good |
| ML-DSA-65 | no (level 3) | 1,952 | 3,309 | 55 µs | 133 µs | 55 µs | good, 26% smaller record | good |
| ML-DSA-44 | no (level 2) | 1,312 | 2,420 | 32 µs | 80 µs | 33 µs | good, 46% smaller | weak margin for decades-long identity |
| FN-DSA-1024 (Falcon, draft FIPS 206) | no (NSA will not add it) | 1,793 | ≈ 1,280 | ms-range (not measured) | ≈ 10⁻¹ ms (not measured) | fast | smallest lattice record; floating-point, side-channel-hard to implement | possible later |
| SLH-DSA-SHA2-128s | no | 32 | 7,856 | 109 ms | 823 ms | 0.77 ms | poor: signing too slow | **good as a non-lattice hedge** (Q9) |
| SLH-DSA-SHA2-256s | no | 64 | 29,792 | 99 ms | 1.2 s | 1.7 ms | poor | hedge, but 30 KB signatures |
| LMS H10/W8 tree per chronon (SHA-256/M32) | firmware only | 56 | 1,452 | 3.2 s | 1.5 ms | 1.6 ms | poor: per-chronon tree keygen 3 s; 1,024-stamp cap without batching; state | n/a |
| LM-OTS W8 one-time pen (N32 or N24), with A3 | firmware only (and OTS alone is not a listed mode) | 56 / 48 | 1,124 / 652 | ≈ 3 ms (est. from H5 keygen / 32) | ≈ 1.5 ms | ≈ 1.5 ms | **technically ideal with A3 (one signature per pen)**; smallest records (≈ 1.0–1.5 KB); pure hash security | n/a |
| Ed25519 (today) | no (quantum-vulnerable; NIST disallows after 2035) | 32 | 64 | — | — | — | — | — |
| ML-KEM-1024 | **yes** | ek 1,568 | ct 1,568 | 21 µs | encaps 23 µs | decaps 28 µs | transport | — |
| HQC (selected 2025, FIPS 207 draft pending) | no | — | — | — | — | — | future KEM hedge (code-based) | — |

Observations:

- Inside CNSA 2.0 there is no alternative to ML-DSA-87 for pens or identities. The only lever on size is the
  record layout (A3 saves 37%) and checkpoint/receipt design.
- With A3, each pen signs exactly once, so a **one-time hash-based signature** (LM-OTS/WOTS+) becomes a sound
  pen design: 5–8× smaller records and security resting only on SHA-2. It is outside CNSA 2.0 (LMS is limited
  to firmware signing and one-time use outside a tree is not a listed mode), so it is not recommended now. It is
  the natural candidate for a future "hash-only" suite (§9.4) or for embedded families where storage dominates.
  The v2 record shape does not preclude it (`SuiteId` would change).
- SLH-DSA is the standard non-lattice hedge. A dual-signed TBID (ML-DSA-87 + SLH-DSA-128s) would protect
  identities and checkpoints against a lattice break at ≈ 8 KB extra per signature on rare records. Outside
  CNSA; offered as Q9, not proposed by default.
- Lower ML-DSA levels save 26–46% but are not CNSA 2.0; rejected under H-2.

---

## 7. Runtime Performance and High-Resolution Chronomatters

### 7.1 Measured and published operation costs (ML-DSA-87)

| Platform / implementation | keygen | sign (median; mean) | verify | Source |
|---|---|---|---|---|
| This host, aws-lc-rs 1.20 | 86 µs | 166; 195 µs | 85 µs (cold) | spike 2026-12-16 |
| This host, liboqs 0.13 | 86 µs | 147; 176 µs | 84 µs | spike |
| This host, libcrux-ml-dsa 0.0.13 | 140 µs | 269; 324 µs | 143 µs | spike |
| This host, RustCrypto ml-dsa 0.1.3 | 351 µs | 588; 793 µs | 301 µs cold / 106 µs warm | spike |
| AMD EPYC Zen 5, mldsa-native AVX2 (cycles → µs at 3 GHz) | 81.7 k (27 µs) | 190.6 k (64 µs) | 84.8 k (28 µs) | mldsa-native CI 2026-12-23 |
| Intel Sapphire Rapids, mldsa-native | 86.7 k (29 µs) | 220.0 k (73 µs) | 88.0 k (29 µs) | same |
| Apple M1, mldsa-native Neon | 125.4 k | 267.5 k | 129.8 k | same |
| Raspberry Pi 5 (Cortex-A76) | 300.9 k | 726.1 k | 299.6 k | same |
| Cortex-M55 (STM32N657) | 6.5 M | 25.1 M | 6.9 M | same |
| Cortex-M4 (pqm4 m4f) | 4.28 M (≈ 25 ms at 168 MHz) | 7.95 M | 4.19 M | pqm4 |
| Caliptra Adams Bridge v3 (masked, 600 MHz) | 17.4 k (29 µs) | 126.9 k avg (212 µs) | 18.3 k (30 µs) | CHIPS Alliance docs |
| FPGA, Virtex UltraScale+ 256 MHz (Beckwith et al. 2021) | 55 µs | 215 µs avg | 57 µs | GMU FPT 2021 |

ML-KEM-1024 costs 20–50 µs per operation everywhere, which is irrelevant next to network latency. SHA-384 of a
64-byte input costs ≈ 0.3 µs here (no SHA-512 instructions on this host); AES-256-GCM runs at ≈ 3 GiB/s with
aws-lc-rs.

### 7.2 Per-chronon budget

In v2 the pen work per chronon is one keygen (for the *next* pen) plus one close signature, plus a Merkle
root (O(log N) hashes, negligible) and a ≈ 7.5 KB write. Using the mean signing time:

| Chronon length | Records per decade | Share of one core, this host (282 µs) | Share of one core, Zen 5 (91 µs) | Adams Bridge (241 µs, offloaded) | Cortex-M4 168 MHz (73 ms) | Chain growth |
|---|---|---|---|---|---|---|
| 60 s (default) | 5.26 M | 0.0005% | 0.0002% | 0.0004% | 0.12% | 0.13 KB/s |
| 1 s (demo) | 316 M | 0.03% | 0.009% | 0.02% | 7.3% | 7.5 KB/s |
| 100 ms | 3.16 G | 0.28% | 0.09% | 0.24% | 73% | 75 KB/s |
| 10 ms | 31.6 G | 2.8% | 0.9% | 2.4% | impossible | 0.75 MB/s |
| 1 ms | 316 G | 28% | 9% | 24% | impossible | 7.5 MB/s |
| 100 µs | 3.16 T | 2.8 cores | 0.9 core | 2.4 units | — | 75 MB/s |
| 10 µs | 31.6 T | 28 cores | 9 cores | 24 units | — | 750 MB/s |
| 1 µs | 316 T | 282 cores | 91 cores | 241 units | — | 7.5 GB/s |

Reading the table:

- The 60 s default and the 1 s demo are far inside budget on any platform, including an MCU at 1 s.
- **Per-chronon ML-DSA keygen is not the first wall; the close signature is larger (≈ 2.3× keygen), and both
  are dwarfed at high rates by storage.** At 1 ms a single chain writes 7.5 MB/s, 237 TB/year.
- Below ≈ 0.3 ms (this host) or ≈ 0.1 ms (a current server core), one core cannot keep up even with zero
  overhead. Sub-100 µs chronons need parallel hardware *and* a different storage model.

### 7.3 Where the latency floor is

- **Keygen** is off the critical path: the next pen can be generated any time during the current chronon, on
  any core, or ahead of time in a pool (§7.4). ML-DSA keygen is deterministic in time (no rejection loop) and
  dominated by SHAKE (ExpandA is ≈ 85% of its Keccak work), so it speeds up with Keccak hardware.
- **Signing** has variable time (rejection sampling; FIPS 204 averages ≈ 3.85 rounds for ML-DSA-87, so the
  tail matters: plan on the mean, not the median).
- **Pipelining** is possible because D-2 chains the *unsigned* statement hash: close n+1 does not wait for the
  signature of close n. With P signing cores the sustainable chronon length is ≈ (mean sign + keygen) / P, and
  the receipt latency is still ≈ one sign time.
- **Storage and verification** do not parallelise away: every record is ≈ 7.5 KB, and a verifier pays ≈ 85 µs
  per record (this host) to walk it.

### 7.4 Options for high-resolution families (sub-second, ms, µs)

| Option | What it does | Cost / caveat | Range |
|---|---|---|---|
| Key pre-generation pool | Generate pens ahead (seeds only, 32 B each) on idle cores; commit `H(pk_{n+1})` from the pool | Removes keygen from latency, not from throughput. More future pens exist in memory (§17.3). | ≥ 1 ms on one core |
| Pipelined signing (D-2) | Sign consecutive closes on different cores | Throughput scales with cores; storage unchanged | 100 µs – 1 ms with a few cores |
| Hardware offload | Caliptra/Adams Bridge, FPGA, HSM for pen keygen/sign (§10) | ≈ 30 µs keygen, ≈ 60–210 µs sign per unit; many units in parallel | 100 µs and up, per unit |
| Pen epochs (A5) | One pen per M chronons; chronon records inside an epoch are hash-chained and Merkle-committed by the epoch's single close signature | Forward-secure disablement holds at epoch granularity; ordering and claimed times inside an epoch are attested by the epoch signature but a compromise during the epoch can rewrite that epoch | µs chronons with ms epochs |
| **Hierarchical time families (recommended scaling path)** | A fast child chronomatter (e.g. a component on PCIe) keeps a short-horizon chain; the parent family stamps the child's chain head every parent chronon (a Merkle leaf in the parent's batch); the child's detailed history can be summarised once anchored | Detailed child history is kept only as long as policy says; anchoring gives the parent's forward-secure guarantee to everything before each anchor | from embedded µs clocks up to planet-scale families (§21) |
| Symmetric real-time attestation inside a machine | Components exchange AES-256-GCM / HMAC-SHA-384 tags under ML-KEM-established keys for µs-scale mutual attestation; periodic ML-DSA anchoring as above | MACs are not third-party verifiable; fine between two components, not for public stamps | µs and below |
| GPU batch | cuPQC-class batch keygen/verify (§10.2) | ms latency per batch; useful for bulk verification (genesis walks, mirrors), not for one pen per µs | verification throughput |

Recommendation: v2 supports the 60 s default, 1 s demos and, with pre-generation and pipelining, chronons down to
≈ 1 ms on server hardware. Anything shorter is a hierarchical time family (Q10), not a single chain with tiny
chronons. The config validates `chronon_ns` against the measured `CryptoServerCapabilities` (§12.2) and refuses
lengths the host cannot sustain.

---

## 8. Storage Requirements per Decade (human request, T8)

### 8.1 Method

- Decade = 10 × 365.25 days = 315,576,000 s. Decimal units (1 GB = 10⁹ B). One copy (each mirror adds a copy).
- Layout A = 1 pk + 2 signatures + 130 B fixed fields (today's shape). Layout B = 1 pk + 1 signature + 280 B
  fixed fields (§13.4: suite, version, fingerprints, root, hashes, counters). The "hash of the next public key"
  optimisation is Layout B.
- Excludes: per-stamp leaf hashes (48 B per stamp, retention policy Q4), external-attestation bodies, indexes.
  Checkpoint overhead is in §8.3.
- ML-DSA and SLH-DSA signatures and keys are high-entropy and do not compress.

### 8.2 Chain storage per decade

| Scheme | Layout | Bytes/record | 60 s | 1 s | 100 ms | 1 ms |
|---|---|---|---|---|---|---|
| **ML-DSA-87 (CNSA)** | A | 11,976 | 63.0 GB | 3.8 TB | 37.8 TB | 3.8 PB |
| **ML-DSA-87 (CNSA)** | **B** | **7,499** | **39.4 GB** | **2.4 TB** | **23.7 TB** | **2.4 PB** |
| ML-DSA-65 | A | 8,700 | 45.8 GB | 2.7 TB | 27.5 TB | 2.7 PB |
| ML-DSA-65 | B | 5,541 | 29.1 GB | 1.7 TB | 17.5 TB | 1.7 PB |
| ML-DSA-44 | A | 6,282 | 33.0 GB | 2.0 TB | 19.8 TB | 2.0 PB |
| ML-DSA-44 | B | 4,012 | 21.1 GB | 1.3 TB | 12.7 TB | 1.3 PB |
| FN-DSA-1024 | A | 4,483 | 23.6 GB | 1.4 TB | 14.1 TB | 1.4 PB |
| FN-DSA-1024 | B | 3,353 | 17.6 GB | 1.1 TB | 10.6 TB | 1.1 PB |
| SLH-DSA-SHA2-256s | A | 59,778 | 314 GB | 18.9 TB | 189 TB | 18.9 PB |
| SLH-DSA-SHA2-256s | B | 30,136 | 159 GB | 9.5 TB | 95.1 TB | 9.5 PB |
| SLH-DSA-SHA2-128s | A | 15,874 | 83.5 GB | 5.0 TB | 50.1 TB | 5.0 PB |
| SLH-DSA-SHA2-128s | B | 8,168 | 43.0 GB | 2.6 TB | 25.8 TB | 2.6 PB |
| LMS H10/W8 tree per chronon | A | 3,090 | 16.3 GB | 975 GB | 9.8 TB | 975 TB |
| LM-OTS W8 N32 one-time pen | B | 1,460 | 7.7 GB | 461 GB | 4.6 TB | 461 TB |
| LM-OTS W8 N24 one-time pen | B | 980 | 5.2 GB | 309 GB | 3.1 TB | 309 TB |
| Ed25519 (today, for reference) | A | 290 | 1.5 GB | 91.5 GB | 915 GB | 91.5 TB |

Consequences:

- At the **60 s default, a CNSA chain costs ≈ 39 GB per decade per copy** (≈ 4 GB/year): one commodity disk
  holds a century. Mirrors keeping full history (H-10) multiply this by the number of mirrors.
- At the **1 s demo rate, 2.4 TB per decade** — fine for a demo, heavy for a long-running node; hence "1 s only
  for demos" (H-10) is well-founded.
- **100 ms and faster are not viable as single full-history chains** (24 TB to 2.4 PB per decade per copy);
  they need hierarchical families with summarised child history (§7.4, Q10).
- Layout B saves 37% for ML-DSA-87 at every rate. The saving comes from dropping the second signature; carrying
  `H(pk_{n+1})` instead of `pk_{n+1}` is what makes that safe.

### 8.3 Checkpoints, receipts and leaves

| Item | Size | Per decade |
|---|---|---|
| Checkpoint (ML-DSA-87 signature + ≈ 400 B fields) | ≈ 5 KB | K = 64 at 60 s: 0.4 GB (≈ 1%); K = 1,024: 26 MB. At 1 s with K = 4,096: 0.4 GB. At 1 ms with K = 65,536: 24 GB (≈ 0.001%) |
| Per-stamp leaf hash kept by the Calendar | 48 B | 1 M stamps/day for a decade ≈ 175 GB, if kept forever (Q4) |
| Receipt held by the client | 0.3–1.1 KB compact; ≈ 8 KB self-contained | client side |

---

## 9. How Long Before Cryptography Needs a Complete Overhaul (in Earth decades)

### 9.1 Evidence

- **Security margin.** ML-DSA-87 and ML-KEM-1024 are NIST Category 5: breaking them should cost at least an
  AES-256 key search (≈ 2²⁷² classical gates by NIST's yardstick). AES-256 under Grover keeps ≈ 128-bit
  quantum security; SHA-384 collision search is NIST's Category 4 reference.
- **Quantum progress hits classical public keys first.** Gidney (2025) estimates RSA-2048 falls to fewer than
  one million noisy qubits in under a week (down from ≈ 20 million in 2019). The Global Risk Institute's 2025
  expert survey puts a cryptographically relevant quantum computer at 28–49% likely within 10 years and
  51–70% within 15 years. None of these estimates apply to lattices or AES-256; they say Ed25519 has perhaps
  one to two decades left, which is why this Major exists.
- **Lattice cryptanalysis history.** NTRU dates from 1996, LWE from 2005, Module-LWE from about 2012. Known
  attacks improve by a few bits at a time (lattice sieving); the one dramatic claim, Chen's 2024 quantum LWE
  algorithm, was withdrawn by its author within eight days. No break of ML-KEM or ML-DSA is known as of
  Dec 2026.
- **But young assumptions can fall abruptly.** SIKE (a NIST round-4 KEM) was broken classically in 2022 in about
  an hour, and Rainbow (a round-3 signature finalist) in a weekend on a laptop (both from memory; ePrint
  2022/975 and 2022/214, UNVERIFIED this session). Neither was lattice-based, but they show why a hedge and an
  agility plan matter.
- **Historical lifetimes of standards**, from publication to practical break or retirement: MD5 ≈ 12 years
  (1992–2004); SHA-1 ≈ 22 years to a public collision (1995–2017) and 35 years to NIST's full retirement
  (2030); DES ≈ 28 years (1977–2005); RSA-1024 ≈ 20 years of mainstream use until disallowed for signing after
  2013. AES (2001) and SHA-2 (2001) are 25 years old and unbroken.

### 9.2 Estimate

| Layer | Expected service life | Reasoning |
|---|---|---|
| AES-256, SHA-384/512 | **4–8 Earth decades** (to the 2060s–2100s) | No quantum attack beyond Grover; 25 years of unbroken service; large margin. |
| ML-DSA-87, ML-KEM-1024 | **2–3 Earth decades** of planned service (to ≈ 2045–2055) before a *complete* public-key overhaul should be expected | Category 5 margin absorbs incremental cryptanalysis; standards historically last 12–28 years; lattice schemes are young as deployed standards, so plan for at least one parameter or algorithm revision within that window. |
| Practical planning cadence | **Review each decade**; keep a ready second suite (hash-based signatures for chains/identities, HQC as a second KEM) | Cheap insurance against an abrupt break. |

This is a judgement, not a sourced prediction; NIST has published no expected lifetime for its PQC standards.

### 9.3 Why the horizon is shorter for a timestamping service

A timestamp must stay convincing **after** the algorithm that made it weakens. Foretias therefore needs
*evidence renewal*, as in the IETF Evidence Record Syntax (RFC 4998): while suite S is still trusted, a newer
suite S' signs (or stamps) the roots of the old evidence, so old stamps inherit S' security. With hierarchical
checkpoints (§15.2) this is cheap: one S' signature per top-level checkpoint root re-anchors an entire chain.
Renewal must happen **before** S becomes doubtful, so the operational horizon is "renew roughly every decade",
even though the algorithms are expected to last longer.

### 9.4 Agility built into v2

- `SuiteId` on every signed/hashed structure (REQ-AG-3); verifiers dispatch on it.
- The crypto trait isolates algorithms (§12); a new suite is a new provider implementation plus new typed keys.
- A renewal record type (`SuiteRenewalV1`: new-suite signature over old-suite checkpoint roots) is reserved in
  the format but not implemented in this Major (Q15).
- No negotiation of weaker suites on the wire.

---

## 10. Hardware Support

### 10.1 CPUs

- **x86-64 AVX2** is the mainstream fast path. mldsa-native (used inside AWS-LC 5 and liboqs) has AVX2 assembly
  proved correct with HOL-Light; ML-DSA-87 keygen 82–130 k cycles on server cores from 2021–2025 (§7.1).
  The portable C build is 2.5–3.6× slower.
- **AVX-512** gives 34–51% more on Dilithium kernels in research code (arXiv 2306.01989), capped below 2× by
  hashing; end-to-end gains in production libraries are small (OpenJDK reports ≤ 5%).
- **SHA-2 instructions:** Intel SHA-NI covers only SHA-1/SHA-256. SHA-512 instructions exist on Intel Arrow Lake
  / Lunar Lake (2024+) and on ARMv8.2 `FEAT_SHA512` (Graviton3: SHA-512 from 6.1 to 2.5 cycles/byte; Apple M1
  supports it). On hosts without them, SHA-384 runs at ≈ 0.5 GB/s in software, still negligible per stamp.
- **AES-NI / VAES + VPCLMULQDQ:** AES-256-GCM at ≈ 0.64 cycles/byte on Ice Lake and later.
- **ARM Neon:** mldsa-native has proved AArch64 Neon assembly (Apple M1 keygen 125 k cycles; Graviton5 136 k).
  **SVE/SVE2:** research shows sizeable signing gains on ARMv9 (ePrint 2025/2208); not in production libraries.
- **RISC-V:** vector (RVV 1.0) implementations exist in research (TCHES 2025); production code is portable C
  (SpacemiT K1: 1.5 M cycles keygen).

### 10.2 GPUs

- **NVIDIA cuPQC** supports ML-KEM-512/768/1024, ML-DSA-44/65/87, SHA-2/SHA-3 and Merkle trees. Published
  throughput is for ML-DSA-65 on H100: ≈ 6.5 M keygen/s, ≈ 1 M sign/s, ≈ 5–5.7 M verify/s, batched; **no
  ML-DSA-87 numbers are published**.
- Academic: cuDilithium (ePrint 2024/1365) ≈ 0.4–1 M signatures/s on A100/RTX 4090 across parameter sets.
- Latency is milliseconds per batch, so GPUs suit **bulk verification** (genesis walks, mirror ingestion,
  auditing a decade of chain in seconds) and bulk pen pre-generation, not a pen per microsecond.
- A GPU provider would implement the `BatchVerifier` adaptor (§12.2). This replaces the `FORETIAS_4` design.

### 10.3 FPGA and ASIC

- **Caliptra 2.0/2.1** (CHIPS Alliance open-source silicon root of trust) includes the **Adams Bridge**
  accelerator: ML-DSA-87 (2.0) and ML-KEM-1024 (2.1). Masked ML-DSA-87: keygen ≈ 29 µs, sign ≈ 212 µs
  average, verify ≈ 30 µs at 600 MHz; ≈ 0.05 mm² at 5 nm. This is exactly the profile of an *embedded time
  family*: a component's root of trust could host its chronomatter's TBID and pens. Caveat: a practical
  side-channel key-recovery attack on Adams Bridge's ML-KEM (v2.0.3) was published in 2026 (ePrint 2026/3027).
- **FPGA:** Beckwith/Nguyen/Gaj (2021) ML-DSA-87-class design: keygen 55 µs, sign 215 µs average, verify 57 µs
  on Virtex UltraScale+ at 256 MHz; open-source ML-DSA-OSH (2026) improves signing latency by 16–36%.
- **Commercial IP:** Rambus QSE-IP-86 (up to ≈ 1,400 ML-DSA-87 signatures/s at 1 GHz, CAVP-listed), Synopsys
  Agile PQC PKA (ML-KEM, ML-DSA, SLH-DSA, LMS, XMSS; CAVP-validated).
- **PCIe/CXL attestation:** DMTF **SPDM 1.4** (May 2025) adds ML-DSA, ML-KEM and SLH-DSA. Inside one computer,
  components that speak SPDM 1.4 could carry foretias attestations over PCIe with the same algorithms.

### 10.4 HSM, TPM, smartcards, security keys

| Class | Status (Dec 2026) |
|---|---|
| Thales Luna 7.9 | native ML-DSA/ML-KEM; CMVP #5450 lists both (firmware coverage UNVERIFIED) |
| Entrust nShield 5 | CAVP for ML-DSA/ML-KEM/SLH-DSA (fw 13.8, Aug 2025); FIPS 140-3 status UNVERIFIED |
| Marvell LiquidSecurity 2 | PQC under FIPS 140-3 L3 #4703 (secondary source) |
| AWS KMS | ML-DSA-44/65/87 in FIPS 140-3 L3 HSMs since June 2025 (external-µ for large messages) |
| Google Cloud KMS | ML-DSA, SLH-DSA, ML-KEM generally available (2026) |
| TPM 2.0 | TCG Library spec v1.85 adds ML-KEM/ML-DSA commands; final publication status UNVERIFIED; no shipping PQ TPM found (Infineon roadmap) |
| Java Card | 3.2 preview: ML-KEM-512/768/1024, ML-DSA-44/65/87 |
| YubiKey | PQC beta (ML-DSA, ML-KEM) from Nov 2026 |

Use in foretias: TBID keys (long-lived, low signing rate) are the right thing to put in an HSM/TPM/KMS. Pens are
not: they are generated and disabled every chronon, which is a poor fit for HSM key-management overheads, and
the security value of a pen comes from its short life, not from hardware custody. The `provider-hw-*` slot in
§12.3 is for TBID and checkpoint signing.

### 10.5 Embedded MCUs

- Cortex-M4 (pqm4): ML-DSA-87 keygen 4.3 M cycles (≈ 25 ms at 168 MHz), sign 7.9 M, verify 4.2 M; the speed
  variant needs ≈ 100 KB RAM, the stack-optimised variant ≈ 4–8 KB at 2–3× the cycles. ML-KEM-1024 ≈ 1 M
  cycles per operation in 3–7 KB.
- Cortex-M55 (mldsa-native): keygen 6.5 M cycles (≈ 16 ms at 400 MHz).
- MCUs with PQC hardware: Microchip MEC175xB (ML-DSA, ML-KEM, LMS verify; CNSA 2.0 secure boot); ST X-CUBE-PQC
  is a validated firmware library; Infineon PSOC announces PQC support from 2026.
- An MCU chronomatter can sustain chronons down to ≈ 0.1–0.2 s of pen work alone, but storage (2.4 TB/decade at
  1 s) rules out full local history; embedded families anchor into a parent (§7.4, §21).

---

## 11. Provider Selection

### 11.1 Criteria (H-5)

1. Standards conformance (FIPS 203/204 final, not round-3) and test coverage (ACVP/KAT/Wycheproof).
2. Assurance: FIPS validation path, formal verification, audits, advisory history.
3. Stability: 1.x API, release cadence, deployment breadth.
4. Features foretias needs: keygen-from-seed and seed export (§17.2), hedged signing, zeroization.
5. Performance (§7.1). 6. Build cost (C toolchain is acceptable per H-5).

### 11.2 Matrix

| Primitive | Release provider | Differential (test-only) | Notes |
|---|---|---|---|
| ML-DSA-87 | **aws-lc-rs** `signature::PqdsaKeyPair` (stable since 1.18) | libcrux-ml-dsa, RustCrypto `ml-dsa` | byte-compatible (spike: same seed → same key; deterministic signatures identical between libcrux and RustCrypto) |
| ML-KEM-1024 | **aws-lc-rs** `kem` (stable) | libcrux-ml-kem, RustCrypto `ml-kem` | |
| AES-256-GCM | **aws-lc-rs** `aead` | RustCrypto `aes-gcm` | |
| SHA-384/512, HMAC, HKDF | **aws-lc-rs** `digest`, `hmac`, `hkdf` | RustCrypto `sha2`, `hmac`, `hkdf` | |
| RNG | **aws-lc-rs** `rand::SystemRandom` | — | |
| TLS 1.3 + `MLKEM1024` | **rustls** with aws-lc-rs provider; `libp2p-tls`; `tokio-rustls` | — | §16 |
| Argon2id | RustCrypto `argon2` (already in tree) | — | DV-1 |
| Reference vectors | NIST ACVP JSON, Wycheproof | — | replaces liboqs as the reference |

### 11.3 aws-lc-rs status (checked 2026-12-24)

- Version 1.20.0 (12 Dec 2026). **ML-DSA is stable** since 1.18.0 (moved from `unstable::signature` to
  `signature`; the old path remains as deprecated aliases) and is available with the `fips` feature.
- `PqdsaKeyPair::from_seed(&[u8; 32])` and `seed()` exist (1.20.0); PKCS#8 v1 export holds the seed only. This is
  what §17.2 needs.
- `sign_with_context` / `verify_with_context` exist only behind `unstable`, and **the FIPS module rejects
  non-empty contexts**; hence D-4 (label in the message). External-µ is not exposed (not needed).
- `kem` (ML-KEM-512/768/1024) is stable.
- **FIPS 140-3:** AWS-LC FIPS 3.x (certificates #5298, #5314) covers ML-KEM; the **AWS-LC 4 module
  (certificates #5595 dynamic / #5596 static, validated 19 Nov 2026) covers ML-DSA key generation and signing
  and ML-KEM**, and corresponds to aws-lc-rs ≥ 1.20.0 with `aws-lc-fips-sys` ≥ 0.14.5. A FIPS 5.0 module
  (switching to mldsa-native) is submitted, not yet validated.
- Inside AWS-LC, ML-KEM and ML-DSA come from the PQ Code Package (mlkem-native/mldsa-native), whose C is
  CBMC-checked and whose AArch64/x86-64 assembly is HOL-Light-verified (scope per their SOUNDNESS.md).
- Costs: C/assembly build via `aws-lc-sys` (the FIPS build additionally needs CMake and Go); ≈ +2.5 MiB binary
  (spike); deployed widely (≈ 381 M downloads). Five 2026 advisories in aws-lc-sys, none in PQ code.

Why not libcrux as primary: 0.0.x API; ML-DSA had six verification-correctness advisories in 2026; signing keys
not zeroized; organisation change (Cryspen → CE Labs); published critiques of parts of its proofs (ePrint
2026/192). It stays as a strong differential implementation. Why not RustCrypto: never audited, slowest, and
zeroization is opt-in. Why not liboqs: its own README still says not for production.

### 11.4 Fate of the C11 core (`p2p/core/`) and its libraries

| Component | Fate | Why |
|---|---|---|
| libsodium: Ed25519, X25519, ChaCha20-Poly1305, XSalsa20-Poly1305 KEK, HMAC-SHA256, SHA-256, randombytes | **retired** | every use is replaced by an ML-DSA/ML-KEM/AES-256-GCM/SHA-384 path in the provider |
| OpenSSL (MD5, SHA-1 legacy APIs; liboqs SHA-2 backend) | **retired** | the legacy hash APIs have no production caller; liboqs leaves |
| liboqs (round-3 SPHINCS+, Dilithium3, ML-KEM-768) | **retired** | pre-FIPS variants; not CNSA; replaced by aws-lc-rs; liboqs is no longer needed even as a reference (ACVP vectors are) |
| `noise_xx.c` (custom Noise_XX) | **retired** | replaced by TLS 1.3 (§16); it carried F1/F2 bugs |
| `merkle.c` (ACSL-annotated) | **ported to Rust** with SHA-384 and node prefixes; Kani harnesses + fuzzing replace the Frama-C intent | |
| `privkey.c` (KEK, opaque handles) | **ported to Rust** `foretias-secrets` with AES-256-GCM (§17.4) | |
| `frost_ed25519.c` (stub), P-256/BLAKE3 stubs, `version.c`, orphan `algorithms.c` | **retired** | stubs or dead code |
| C tests (`p2p/core/tests/`) | **ported** as Rust tests before the C sources are retired (edge cases from `test_merkle_range.c`, `test_pqc_bounds.c`, `test_privkey.c`) | coverage must survive |
| `build.rs` (liboqs clone + cmake + bindgen), `bindings.rs`, `deps/liboqs` gitlink | **retired** | |

Nothing in the C11 core keeps a role after Phase 8. C remains in the dependency graph through aws-lc-sys, which
H-5 accepts. Rollback anchor: the tag `pre-c-retirement` (Plan Phase 8).

---

## 12. Crypto Trait Design (`foretias-crypto`)

### 12.1 Goals

- **One door.** Every cryptographic operation in the workspace goes through one module, `core-engine/src/crypto/`
  (working name `foretias-crypto`; it may become its own crate in Phase 8). No other module names
  `aws_lc_rs`, `libcrux_*`, `ml_dsa`, `sha2` or `aes_gcm` directly. A CI grep and a clippy
  `disallowed-types`/`disallowed-methods` rule enforce this (REQ-AG-1).
- **Algorithms are types, not strings.** The current `verify_with(pub_key: &[u8], alg_id: &str, …)` and
  `SignatureAlgorithm::from_id_string` pattern is replaced by typed keys and signatures with fixed lengths.
  A wrong-length input is a parse error at the boundary, never an index panic (closes the class of F3/F4 bugs
  in `PURE_RUST_MIGRATION_SPEC.md` §3.6).
- **Providers are swappable.** The trait is implemented by one *provider* per algorithm. The provider is
  chosen at compile time (cargo feature) with a runtime self-test at start-up. Swapping the provider must not
  change one byte of any wire or disk format; cross-provider tests prove this (§19.3).
- **Secrets never cross the trait as bytes.** Signing keys are handles owned by `foretias-secrets` (§17); the
  trait signs *with a handle*. Seeds are produced and consumed inside the secrets module.
- **Agility without negotiation.** Every signed or hashed structure carries an algorithm suite identifier
  (`SuiteId`, §13.1). There is exactly one suite in v2 (`CNSA2-v1`). A future suite (§9.4) is added as a new
  `SuiteId`; verifiers dispatch on it. There is no on-the-wire negotiation of weaker options (no downgrade
  surface).

### 12.2 Shape

The existing `CryptoServer` composite (`crypto_server/mod.rs:262-277`) mixes three concerns: the node's own
identity (`IdentityOps`, `SignOps`), stateless primitives (`VerifyOps`, `HashOps`, `RngOps`) and dead or
stub surface (`FrostOps`, `KexOps`, P-256, BLAKE3, MD5/SHA-1). v2 splits it:

```rust
// core-engine/src/crypto/mod.rs  (sketch; names are working names)

/// Fixed-size, validated public types. Construction from bytes checks length (and, where
/// the provider supports it, encoding validity). No `Default`, no zero-filled sentinels.
pub struct MlDsa87PublicKey([u8; 2592]);
pub struct MlDsa87Signature([u8; 4627]);
pub struct MlKem1024EncapsKey([u8; 1568]);
pub struct MlKem1024Ciphertext([u8; 1568]);
pub struct Sha384Digest([u8; 48]);
pub struct TbidFingerprint(Sha384Digest);      // §13.2

/// Domain separation is mandatory: every signed message is
///   label ‖ 0x00 ‖ canonical(payload), e.g. label = b"foretias/v2/chronon-close".
/// The label is prepended to the *message*; the FIPS 204 `ctx` string stays empty, because
/// aws-lc-rs exposes non-empty contexts only behind `unstable` and its FIPS module rejects
/// them (§11.3). There is no API that signs without a label.
pub struct SigContext(&'static [u8]);

/// Stateless primitives. Object-safe; one implementation per provider.
pub trait Primitives: Send + Sync {
    fn sha384(&self, parts: &[&[u8]]) -> Sha384Digest;
    fn sha512(&self, parts: &[&[u8]]) -> [u8; 64];
    fn hmac_sha384(&self, key: &SecretRef<'_>, parts: &[&[u8]]) -> Sha384Digest;
    fn hkdf_sha384(&self, ikm: &SecretRef<'_>, salt: &[u8], info: &[u8], out: &mut SecretBuf);
    fn mldsa87_verify(&self, pk: &MlDsa87PublicKey, ctx: SigContext, msg: &[u8],
                      sig: &MlDsa87Signature) -> Result<(), VerifyError>;
    fn mlkem1024_encapsulate(&self, ek: &MlKem1024EncapsKey)
        -> Result<(MlKem1024Ciphertext, SharedSecret32), CryptoError>;
    fn aes256gcm_seal(&self, key: &SecretRef<'_>, nonce: &[u8; 12], aad: &[u8],
                      plaintext: &[u8]) -> Result<Vec<u8>, CryptoError>;
    fn aes256gcm_open(&self, key: &SecretRef<'_>, nonce: &[u8; 12], aad: &[u8],
                      ciphertext: &[u8]) -> Result<SecretVec, CryptoError>;
    fn fill_random(&self, out: &mut [u8]) -> Result<(), CryptoError>;
    fn provider_info(&self) -> ProviderInfo;   // name, version, fips_mode: bool
}

/// Operations that need a secret. Implemented only inside `foretias-secrets`;
/// takes handles, never raw key bytes.
pub trait SecretOps: Send + Sync {
    fn mldsa87_generate(&self, purpose: KeyPurpose) -> Result<(SigningKeyHandle, MlDsa87PublicKey), CryptoError>;
    fn mldsa87_sign(&self, key: &SigningKeyHandle, ctx: SigContext, msg: &[u8])
        -> Result<MlDsa87Signature, CryptoError>;
    fn mlkem1024_generate(&self) -> Result<(DecapsKeyHandle, MlKem1024EncapsKey), CryptoError>;
    fn mlkem1024_decapsulate(&self, dk: &DecapsKeyHandle, ct: &MlKem1024Ciphertext)
        -> Result<SharedSecret32, CryptoError>;
    /// Cryptographic disablement: the handle is consumed; its seed and any expanded key
    /// are overwritten; afterwards no API can produce a signature under it (§17.3).
    fn disable(&self, key: SigningKeyHandle) -> DisablementReceipt;
}
```

- `VerifyError` is a single opaque variant for "signature invalid" plus distinct variants for malformed input.
  It is never `Ok(false)`: "could not check" and "forged" stay different (matches the D5 decision in
  `LOCAL_SWARM_ENABLEMENT_SPEC.md` §5).
- `SignOps::sign_with(msg, alg)`, `VerifyOps::verify_ed25519/verify_p256/verify_with`, `KexOps`, `FrostOps`,
  `HashOps::{sha256, blake3, legacy_insecure_md5, legacy_insecure_sha1}`, `SealOps` (ChaCha20-Poly1305) and
  `IdentityOps::curve()` are retired. `ProofOps::backend_self_proof` stays as an optional capability for
  hardware providers (HSM/TPM/Caliptra, §10).
- `CryptoServerCapabilities` keeps `backend_name`, gains `provider_info`, `fips_mode` and measured
  `mldsa87_keygen_us/sign_us/verify_us` (filled by the start-up self-test, used by the high-resolution
  scheduler in §7.4), and drops `curve`/`typical_ecdh_us`.
- The trait is synchronous. Hardware providers that are naturally asynchronous (HSM over network, GPU batch)
  are wrapped by a `BatchVerifier` adaptor (§7.4, §10) rather than making every call site `async`.

### 12.3 Providers

| Provider (cargo feature) | Role | Ships in release? |
|---|---|---|
| `provider-aws-lc` (default) | All primitives (§11.2) | yes |
| `provider-aws-lc-fips` | Same API, aws-lc-rs `fips` feature (FIPS 140-3 module build; needs CMake + Go) | optional build profile (Q8) |
| `provider-libcrux` | ML-DSA-87, ML-KEM-1024, SHA-3 internals | test/CI differential only (dev-dependency) |
| `provider-rustcrypto` | ML-DSA-87 (`ml-dsa`), ML-KEM-1024 (`ml-kem`), `sha2`, `aes-gcm`, `hkdf`, `hmac` | test/CI differential only |
| `provider-hw-*` (future) | HSM / TPM / Caliptra / FPGA offload of TBID and checkpoint signing | future, per §10 |

- Exactly one provider is linked into a release binary. A compile-time guard (`#[cfg(all(not(test),
  feature = "provider-libcrux"))] compile_error!`) keeps the differential providers out of release builds,
  in the same way the pure-Rust plan's `crypto-differential` scaffold intended.
- Start-up self-test: each provider runs one ACVP vector per primitive (keyGen-from-seed, sigVer, encap/decap,
  SHA-384, AES-256-GCM) before the node accepts work. Failure is fatal. This doubles as the FIPS power-on
  self-test hook when `fips_mode` is on.

### 12.4 Why not keep the `CryptoServer` name and shape

The name is kept for the composite that the node holds (`Arc<dyn CryptoServer>` appears across the server
crate), so call-site churn is mechanical. The sub-traits change because the current ones encode algorithm
choice in method names (`verify_ed25519`, `sha256`) and stringly-typed dispatch (`verify_with(.., alg_id: &str,
..)`), which is exactly what made provider swaps and length checks error-prone. The REDUNDANCY_ELIMINATION
`pq_signing_suite!` macro and `rust_language_development_upkeep.md` UPK-3 become moot: the PQ FFI wrappers they
deduplicate are retired.

---

## 13. Identity and Record Format v2 (`tb_version = 2`)

### 13.1 Suite identifier

`SuiteId::Cnsa2V1 = 0x0002` names the whole bundle: ML-DSA-87 signatures (FIPS 204, pure ML-DSA, not
HashML-DSA, which CNSA 2.0 does not permit; hedged signing; empty FIPS 204 context with the domain label
prepended to the message, §12.2), SHA-384 for all fingerprints, chains and Merkle trees, HMAC/HKDF-SHA-384,
AES-256-GCM, ML-KEM-1024. Records carry the `SuiteId`, not per-field algorithm strings. The legacy
`signature_algorithm: String` field (`foretias/tick.rs:22-25`) disappears in v2.

### 13.2 TBID v2 and the fingerprint

- **TBID v2 = one ML-DSA-87 public key (2,592 B)**, tagged with the suite. It replaces the 96-byte
  `Ed25519 ‖ SPHINCS+-256f` TBID (`foretias/types.rs:11-19`). Every time being (Chronomatter, Calendar,
  Communerd) has its own TBID v2, per the signing-boundary rule.
- **`TbidFingerprint` = SHA-384("foretias/v2/tbid" ‖ SuiteId ‖ pk), 48 B.** This is the identifier used in
  records, stamps, DHT keys, logs, hex strings and maps. It is `Copy`, cheap to compare, and 96 hex characters
  (shorter than today's 192-character hex TBID).
- The full public key travels only where a verifier needs it the first time: the genesis record, the
  FamilyRecord, DHT pointer records and the TBID handshake. Verifiers cache `fingerprint → pk` after
  checking `fingerprint == SHA-384(..pk)`.
- Rationale: carrying 2,592 B of TBID in every `ForetisRecord` and `ChrononRecord` (as the 96-byte TBID is
  carried today, `tick.rs:46-49`, `tick.rs:176-177`) would add 2.6 KB per record and per stamp for no
  security gain.

### 13.3 Record layout options

Today a record holds one chronon public key and **two** signatures over the same auto-attestation blob: a
*forward* signature by the previous pen and a *backward* signature by the new pen
(`chronomatter/mod.rs:213-244`, `tick.rs:437-456`). The backward signature is a proof of possession of the new
key at record creation.

- **Layout A ("1 pk + 2 signatures", today's shape, ported to ML-DSA-87):** ≈ 11.9 KB/record.
- **Layout B ("hash-chained close", recommended):** each record carries the pen public key `pk_n` and **one**
  signature, the *close signature* by `sk_n`, made when chronon n closes. The close statement commits to
  `H(pk_{n+1})` (the next pen, generated in advance), the stamp Merkle root, and the hash of the previous
  record. ≈ 7.5 KB/record, **37% smaller**, and one verification per record instead of two.

Why Layout B keeps the security property:

- Forward integrity: record n's close signature commits to `H(pk_{n+1})`. Nobody can substitute a different
  pen for chronon n+1 without forging `sk_n`'s signature or finding a SHA-384 second preimage.
- Proof of possession of `pk_{n+1}` arrives one chronon later, as record n+1's own close signature. A chain whose
  next close signature never arrives ends at n (that is detectable, and it is the same outcome as a
  stalled chronomatter today).
- Disablement: `sk_n` produces exactly **one** signature in its life (the close), then is cryptographically
  disabled (§17.3). "One pen, one signature" is a stronger and easier-to-test statement than today's
  "many signatures within one chronon".
- One signature per pen also makes **one-time signature schemes** (LM-OTS/WOTS+) technically usable for pens,
  which keeps a hash-based alternative open for the future (§6.3) without changing the record shape.

Layout B is only possible together with Merkle-batched stamps (§14): if each stamp were signed individually by
the pen, the pen would sign many times. The two decisions reinforce each other.

### 13.4 `ChrononRecordV2` (canonical encoding)

```rust
/// Canonical encoding: fixed field order, big-endian integers, fixed-size arrays,
/// length-prefixed (u32) variable fields, no optional fields, no trailing bytes.
/// Hashing and signing use this encoding, never serde_json.
pub struct ChrononRecordV2 {
    suite: SuiteId,                     // 2 B   = Cnsa2V1
    tb_version: u16,                    // 2 B   = 2
    chronomatter: TbidFingerprint,      // 48 B
    chronon_number: u64,                // 8 B   (genesis = 1)
    chronon_ns: u64,                    // 8 B   chronon length in force for this record
    close_time_ns: u64,                 // 8 B   chronomatter clock at close (claimed time)
    pen_pk: MlDsa87PublicKey,           // 2,592 B  pk_n
    prev_statement_hash: Sha384Digest,  // 48 B  H(close statement n-1, i.e. record n-1 WITHOUT its signature);
                                        //       at record 1: H(genesis statement ‖ genesis signature)
    next_pen_pk_hash: Sha384Digest,     // 48 B  H("foretias/v2/pen" ‖ pk_{n+1})
    stamp_root: Sha384Digest,           // 48 B  Merkle root of this chronon's stamps (§14), empty-tree root if none
    stamp_count: u64,                   // 8 B
    attestations_digest: Sha384Digest,  // 48 B  hash of the external-attestation list committed at close
    close_signature: MlDsa87Signature,  // 4,627 B by sk_n, label "foretias/v2/chronon-close",
                                        //          over the canonical encoding of all fields above
}
// Fixed part ≈ 7,495 B. External attestation bodies are stored next to the record
// (they are themselves signed stamps from other families) and committed via attestations_digest.
```

- `statement_hash(n) = SHA-384("foretias/v2/statement" ‖ canonical(record n without close_signature))` and
  `record_hash(n) = SHA-384("foretias/v2/record" ‖ canonical(record n))` (signature included; used by
  checkpoints, §15.2). The hash chain over `prev_statement_hash` and the signature chain over
  `next_pen_pk_hash` are two independent links; a verifier checks both.
- Chaining the *statement* hash rather than the full record hash is deliberate: close signature n does not
  depend on close signature n−1, so consecutive closes can be signed on different cores in a pipeline. This is
  what lets high-resolution chronomatters scale with cores (§7.3). Content binding is unchanged, because every
  statement is itself signed and checkpoints commit to full record hashes.
- The `aa_nonce` field is dropped: replay of a record is already prevented by `chronon_number` +
  `prev_statement_hash`, and hedged ML-DSA signing randomises signatures.
- `chronon_stamp_count` survives as `stamp_count`, now bound to the Merkle root instead of being a bare
  counter.

### 13.5 Genesis

Genesis is record 1 plus a **genesis statement** signed by the Chronomatter's TBID key:

```
GenesisStatementV2 = {
  suite, tb_version = 2,
  chronomatter_tbid_pk: MlDsa87PublicKey,   // full TBID key, carried once
  created_at_ns, chronon_ns,
  first_pen_pk_hash: H(pk_1),
  family_hint: Option<TbidFingerprint>,      // Communerd fingerprint, if known at creation
}
genesis_signature = ML-DSA-87.Sign(tbid_sk, label "foretias/v2/genesis", canonical(GenesisStatementV2))
```

Record 1's `prev_statement_hash` is `H(genesis statement ‖ genesis_signature)`. The current
`build_genesis_with_pqc` path (`chronomatter/mod.rs:292-330`), which signs `tbid ‖ tick ‖ new_pub` with the
dual TBID key and embeds the 49,920-byte signature in the auto-attestation blob, is replaced.

### 13.6 Other signed structures in v2

All of these become ML-DSA-87 under the owning time being's TBID, with distinct domain labels (§12.2):

| Structure | Signer (owner) | Domain label | Today |
|---|---|---|---|
| Genesis statement | Chronomatter TBID | `foretias/v2/genesis` | dual TBID (Ed25519 ‖ SPHINCS+-256f) |
| Chronon close | Pen `sk_n` | `foretias/v2/chronon-close` | two Ed25519 signatures per record |
| Calendar checkpoint (§15) | Calendar TBID | `foretias/v2/checkpoint` | does not exist |
| FamilyRecord matrix entry (§15.4) | each member TBID | `foretias/v2/family-endorse` | dual TBID, 49,920 B each |
| Communerd envelope (§19.9 of Group 7) | Communerd TBID | `foretias/v2/envelope` | Ed25519 "fast key" |
| DHT pointer record | owning TBID (D7) | `foretias/v2/dht-record` | Ed25519 half of TBID |
| Signed `/verify` result | Chronomatter TBID | `foretias/v2/verify-result` | unsigned |
| Probity report | Calendar TBID | `foretias/v2/probity` | Ed25519 + `slow_signature` |
| Heartbeat | Communerd TBID | `foretias/v2/heartbeat` | Ed25519 (64-byte field) |
| Epoch snapshot | committee: list of ML-DSA-87 signatures (Q11) | `foretias/v2/epoch-snapshot` | FROST stub |
| Snapshot-test signatures | Argon2id-derived ML-DSA-87 seed | `foretias/v2/snapshot-test` | ed25519-dalek |
| Mutual-attestation request | requesting Calendar TBID | `foretias/v2/attest-request` | Calendar session Ed25519 key |

The two-signature "fast"/"full" split of Group 7 §19.10 (`CleanAuthenticated` = fast Ed25519 envelope,
`CleanFullyAuthenticated` = dual-key envelope) no longer maps onto two algorithms: there is one algorithm. The
wrappers stay, with a redefinition: `CleanAuthenticated<R>` = envelope and inner signature verified;
`CleanFullyAuthenticated<R>` = additionally, the record's inner multi-party or chain proofs verified (k×k
matrix for FamilyRecord; checkpoint chain or genesis walk for chain-derived data). See Q6 for whether every
message still needs a per-message envelope once the channel itself is PQ-authenticated (§16).

---

## 14. Merkle-Batched Stamps (decision F2-3 b)

### 14.1 What changes

Today `Chronomatter::stamp` (`chronomatter/mod.rs:390-456`) signs each stamp immediately with the current pen,
and `chronon_stamp_count` records only how many stamps there were. In v2:

1. A stamp request arrives during chronon n. Chronomatter builds the **stamp leaf**, appends it to the
   chronon's Merkle accumulator, and returns an **acknowledgement** (not evidence) with
   `(chronomatter fingerprint, chronon n, leaf index i)`.
2. At chronon close, the accumulator yields `stamp_root` and `stamp_count`; both go into the close statement,
   which the pen signs once (§13.4).
3. Receipts are issued after close. A client either long-polls the stamp call until close or fetches the
   receipt later with `get_receipt(chronon n, leaf i)`.

This is the expansion the human welcomed: **the chronomatter now attests, with one signature, to the complete
and ordered set of stamps it made during the chronon.** It cannot later add a stamp to a closed chronon, drop
one, or reorder them without producing a second, conflicting close signature for the same chronon number,
which is equivocation and is detectable by any two holders of the two closes (input to collision detection,
`FORETIAS_2_P2P_7`).

> **Chronon semantics (cross-reference).** The meaning of "chronon" that this batching implements (smallest unit of
> time of a time being; all stamps of a chronon committed by that chronon's pen; `leaf_index` as the optional
> per-chronon sequence number) is defined normatively in `specs/CHRONON_SYNCHRONICITY_SPEC.md` Part I (§3), which
> also recommends landing those semantics earlier in the v1 format ("B1", §8) and proposes two v2 amendments:
> the chronon descriptor in `GenesisStatementV2` and a `descriptor_hash` field in `ChrononRecordV2` (§5.4, Q4).
> Its Part II (synchronicity rounds L2–L4) depends on this section's committed stamp set.

### 14.2 Stamp leaf and tree

```
StampLeafV2 = {
  suite,
  content_hash: Sha384Digest,        // SHA-384 of the client's content (client may send only the hash)
  client_nonce: [u8; 16],            // optional blinding chosen by the client; zeros if unused
  echo_hash: Sha384Digest,           // H(echo string), keeps leaves fixed-size
  received_ns: u64,                  // chronomatter clock at receipt (claimed sub-chronon time)
  leaf_index: u64,                   // arrival order within the chronon
}
leaf_hash  = SHA-384(0x00 ‖ canonical(StampLeafV2))
node_hash  = SHA-384(0x01 ‖ left ‖ right)
```

- Tree shape and inclusion proofs follow RFC 9162 §2.1 (the Certificate Transparency v2 Merkle tree, which
  handles any leaf count without padding), instantiated with SHA-384. Leaf and node prefixes fix the current
  C Merkle's missing node prefix (`merkle.c:11-15`, PURE_RUST §3.1), a known second-preimage weakness class.
- The accumulator is an append-only frontier: O(log N) hashes per append and O(log N) to produce the root, so
  closing a chronon with a million stamps costs about 20 hashes, not a full rebuild. Inclusion paths are
  produced after close from the stored leaf hashes.
- Ordering by `leaf_index` gives **attested ordering within a chronon** for free. `received_ns` is a claimed
  sub-chronon time, attested as "claimed by the chronomatter", not as a forward-secure time like the chronon
  number.
- `client_nonce` lets a client make its leaf unlinkable to a guessed document (content hashes of small or
  predictable documents are otherwise brute-forceable by anyone who sees the leaf).

### 14.3 What a receipt contains

| Part | Size (B) | Purpose |
|---|---|---|
| `StampLeafV2` | ≈ 130 | the client's stamp, as committed |
| Inclusion path | 48 × ⌈log2 N⌉ (N = stamps in that chronon; 20 levels at 1 M stamps = 960) | leaf → `stamp_root` |
| Close statement fields of record n (everything except `pen_pk` and `close_signature`) | ≈ 280 | binds root to chronon n and chain position |
| `pen_pk` (pk_n) | 2,592 | key that made the close signature |
| `close_signature` | 4,627 | the pen's one signature |
| **Self-contained receipt** | **≈ 7.6–8.6 KB** | verifiable against a trusted chain position |
| Compact receipt (leaf + path + `(chronomatter, n)` reference) | ≈ 0.3–1.1 KB | requires fetching record n from the Calendar or a mirror |

A **portable proof** adds the anchoring evidence for pk_n: either (a) a Calendar checkpoint covering record n plus
the record's inclusion path in the checkpoint block (§15.2) and the Calendar's FamilyRecord, or (b) nothing,
when the verifier holds or walks the chain itself (§15.3).

Compared with option (a) of F2-3 (per-stamp ML-DSA-87 signature, ≈ 4.6 KB signature per receipt plus the
pen key), the compact receipt is 4–15× smaller, and the Calendar no longer stores one signature per stamp.

### 14.4 How verify works

```
verify(receipt, content):
  1. parse strictly (lengths, suite, no trailing bytes)                 → else MalformedReceipt
  2. leaf.content_hash == SHA-384(content)                              → else ContentMismatch (valid=false)
  3. root' = fold(leaf_hash(leaf), path, leaf.leaf_index, stamp_count)  → RFC 9162 §2.1.3.2
  4. root' == close.stamp_root and leaf_index < stamp_count             → else BadInclusion (valid=false)
  5. ML-DSA-87.Verify(pen_pk, "foretias/v2/chronon-close", close, sig)  → else BadSignature (valid=false)
  6. anchor pen_pk at chain position n (one of):
       a. local Calendar already holds a verified chain through n       (fast path)
       b. checkpoint C covering n: verify Calendar TBID signature on C,
          Calendar ∈ FamilyRecord(chronomatter's family).calendar_tbids,
          record n's hash is in C's block root                           (§15.2)
       c. walk from genesis to n (slow path, always available)           (§15.3)
     → else Unanchored (an error: "could not check", never valid=false)
```

Step 6 is the D1 problem (`ANSWERS` T3) in its v2 form; §15 answers it with checkpoints from the first v2
record, while keeping (c) always possible.

### 14.5 Finality latency

- A stamp is **final when its chronon closes**: latency between 0 and one chronon length, plus close
  processing (one Merkle root + one ML-DSA-87 signature ≈ 0.2–0.4 ms on this host, §7.1), plus Calendar
  persistence. At the 60 s default the mean wait is 30 s, the worst case about 60 s.
- Mutual attestation inherits the same latency on the attesting side: family A's stamp of family B's head is
  final when A's chronon closes. Attestation scheduling (`every_n_chronons`) is unaffected.
- The acknowledgement in step 1 of §14.1 is **not** a foretis. It is a promise of inclusion, authenticated by
  the PQ channel (§16) and, if Q5 decides so, signed by the Communerd envelope so a client can prove a broken
  promise. The human chose (b), not (c), so there is no provisional pen-signed receipt.
- High-volume consequence: the Calendar keeps the leaf hashes of each chronon long enough to serve receipts
  (48 B per stamp; 1 M stamps/chronon = 48 MB per chronon). Retention policy for leaf hashes after receipts
  are delivered is open (§23, Q4); the root in the record is permanent either way.

---

## 15. Signed Checkpoints, FamilyRecord v2 and the Genesis Walk (decision F2-7 a)

### 15.1 Requirements

- REQ-CK-1: From the first v2 record, the Calendar responsible for a Chronomatter's chain publishes signed
  checkpoints.
- REQ-CK-2: A verifier can anchor any record n with a checkpoint + the family record, without downloading the
  chain prefix.
- REQ-CK-3: **Walking from genesis must always remain possible and tested** (human, F2-7). Every record since
  genesis stays available from the origin Calendar and from mirrors (mirrors keep full history, F2-10). The
  genesis walk *proves* the checkpoints: an auditor who walks from genesis recomputes every checkpoint's block
  root and flags any checkpoint that does not match.

### 15.2 Checkpoint format

```
CalendarCheckpointV2 = {
  suite,
  calendar: TbidFingerprint,           // signer
  chronomatter: TbidFingerprint,       // whose chain
  family_record_hash: Sha384Digest,    // FamilyRecord version under which Calendar is responsible
  first_chronon: u64, last_chronon: u64,
  block_root: Sha384Digest,            // RFC 9162 Merkle root over record_hash(first..=last)
  last_record_hash: Sha384Digest,      // = record_hash(last_chronon), for chaining to the next block
  prev_checkpoint_hash: Sha384Digest,  // checkpoints form their own hash chain
  issued_ns: u64,
}
checkpoint_signature = ML-DSA-87.Sign(calendar_tbid_sk, "foretias/v2/checkpoint", canonical(...))
```

- Default block size **K = 64 records** (about one hour at 60 s; Q3). Overhead ≈ 5 KB per checkpoint, about
  0.4 GB per decade at 60 s, i.e. about 1% of the chain. At 1 s a block of 4,096 records keeps the overhead
  similar in proportion (§8.3).
- A record's anchoring proof = checkpoint + inclusion path of `record_hash(n)` in `block_root` (6 levels ×
  48 B at K = 64).
- Checkpoints are also hierarchical when chains get long: a level-2 checkpoint signs the roots of 64 level-1
  checkpoints, and so on. A decade at 60 s (5.26 M records) needs three levels; a decade at 1 ms
  (3.2 × 10^11 records) needs about seven. This keeps "anchor any record" logarithmic (§21).
- The Calendar signs a checkpoint only after it has itself verified the block from its own trusted state
  (the chain it received from its own Chronomatter intra-family, unsigned, per the signing boundary).
  `Calendar → CommunerdetteLine` is the boundary at which the checkpoint signature is produced, per SAFETY.md
  Level 2.

### 15.3 The genesis walk (always available, always tested)

- `verify_chain_from_genesis(chronomatter, up_to)` streams records from genesis, checking per record: suite,
  `chronon_number` continuity, `prev_statement_hash`, `H(pk_n) == record(n-1).next_pen_pk_hash`, and the close
  signature. Every K records it recomputes the block root and compares it with the published checkpoint;
  a mismatch is a **checkpoint fraud** finding (probity input) even if each record is individually valid.
- Result is cached as `verified_through[chronomatter] = (n, record_hash(n))` (the interim D1 option (a) of
  Local Swarm Enablement, carried forward); later walks resume from the cache.
- Cost (ML-DSA-87, Layout B, one verification per record; aws-lc-rs 85 µs, this host): **7.5 core-minutes per
  decade at 60 s; 7.5 core-hours per decade at 1 s**; parallelisable across cores because each record's
  signature check is independent once the key hashes are linked. Download volume equals the chain size
  (≈ 39 GB per decade at 60 s, §8).
- Exposed as `foretias audit --from-genesis --chronomatter <fp>` and as a low-priority Calendar background
  task for every chain it mirrors (priority 5, starvable, matching the Calendar priority invariant).
- Tests (§19.5): (1) a property test that checkpoints and the genesis walk agree for random chains;
  (2) a tamper test for each field class (record, key hash, root, checkpoint) that the walk detects;
  (3) a swarm test where a fresh node anchors via checkpoint and then confirms via genesis walk;
  (4) a regression test that **no code path can disable the genesis walk** (it is not behind a feature flag).

### 15.4 FamilyRecord v2

- Same k×k cross-endorsement design as Group 7 §19.4, with every entry an ML-DSA-87 signature (4,627 B)
  instead of a 49,920-byte dual signature. k = 3 (one Communerd, one Calendar, one Chronomatter): 9 entries,
  ≈ 42 KB, versus ≈ 449 KB today. `MAX_FAMILY_MEMBERS = 64` (`family_record.rs:14`) still bounds k² = 4,096
  verifications (≈ 0.35 s), acceptable for a rare record.
- New fields: each member's full TBID v2 public key (so the record is self-contained), its role, and the
  Communerd's ML-KEM-1024 *static* encapsulation key if option (iv) of §16 is ever used. Members are listed by
  fingerprint in canonical order.
- `calendar_responsible_for: Vec<(calendar_fp, chronomatter_fp)>` makes the §19.1 "Calendar is responsible for
  this chain" statement explicit; checkpoint verification looks it up.
- The FamilyRecord's temporal anchor (Group 7 §19.4 "Foretis") is a v2 stamp receipt.

### 15.5 Interaction with Local Swarm Enablement D1

Local Swarm Enablement is deciding D1 for today's (Ed25519) chain: walk-from-genesis + cache is recommended
there (`ANSWERS` F1-3 a). That code is the seed of §15.3. This Major adds checkpoints and changes the record
format; it does not replace the walk.

---

## 16. PQ Transport Encryption (decision F2-6 a + PQC P2P transport)

### 16.1 What we have

| Path | Today | CNSA 2.0? |
|---|---|---|
| libp2p swarm (Kademlia, GossipSub, identify, ping, request_response) | `libp2p-noise` XX: X25519 + ChaChaPoly + SHA-256; identity Ed25519 (`foretias-server/Cargo.toml:40-41`) | no |
| Custom PtP fallback (stamp/verify/calendar slice JSON-RPC over TCP) | hand-written C `Noise_XX_25519_ChaChaPoly_SHA256` (`p2p/core/src/noise_xx.c`), called via `core-engine/src/noise.rs`, `foretias-client/src/noise_ptp.rs`, `foretias-server/src/communerd/json_rpc_transport.rs`, `server/mod.rs` | no; also had F1/F2 bugs (fixed on `security-fixes`) |
| HTTPS transport spec (`FORETIAS_6_HTTPS_TRANSPORT_SPEC.md`) | not built | n/a |

### 16.2 Requirements

- REQ-TR-1: Confidentiality of every foretias connection (libp2p and PtP) rests on **ML-KEM-1024** key
  establishment and **AES-256-GCM**, with SHA-384-based key derivation. No classical-only key exchange.
- REQ-TR-2: Peer authentication that carries trust uses **ML-DSA-87** under the peer's TBID (Communerd TBID for
  the family), bound to the specific channel (channel binding), so an attacker cannot relay or splice
  authenticated sessions.
- REQ-TR-3: Use a **standard, analysed protocol** for the channel; do not invent one (rust_instructions.md
  "Never invent cryptographic protocols").
- REQ-TR-4: The libp2p `PeerId` (an Ed25519 key in rust-libp2p) is demoted to a routing label; it is never a
  trust anchor. TBID ↔ PeerId binding is proven by an ML-DSA-87 signature over the channel binding value.
- REQ-TR-5: Application-level signatures stay (records remain verifiable after they leave the channel).

### 16.3 Options

Facts used below (sources in §26; checked 2026-12-24):

- rustls 0.23.x with the aws-lc-rs provider offers the **pure `MLKEM1024`** TLS 1.3 group (codepoint 0x0202,
  `draft-ietf-tls-mlkem`, IESG-approved), as well as hybrids. Pure groups are off by default and are enabled
  by setting `CryptoProvider::kx_groups`. `TLS13_AES_256_GCM_SHA384` is a standard TLS 1.3 suite.
- `libp2p-tls` 0.7.0 (released) already uses aws-lc-rs and prefers `X25519MLKEM768`; 0.8.0 (unreleased, on
  master) adds `require_post_quantum`, which accepts only `X25519MLKEM768`. It builds its rustls config
  internally; a public hook for a custom provider was **not confirmed** (UNVERIFIED). Its certificate is a
  self-signed ECDSA P-256 certificate carrying a libp2p identity-key signature, so its *authentication* is
  classical.
- `libp2p-noise` 0.47 is X25519-only; no PQ Noise work was found in rust-libp2p or libp2p/specs.
- PQNoise (Angel et al., CCS 2022) gives KEM-based versions of all Noise patterns; the Rust crate `clatter`
  implements it. Noise "hfs" (hybrid forward secrecy) is a draft extension, not part of the core spec.
- A CNSA 2.0 TLS profile draft (`draft-becker-cnsa2-tls-profile`) requires pure ML-KEM-1024 and ML-DSA-87.

| # | Option | Confidentiality | Authentication | Covers | Standard? | Effort | Verdict |
|---|---|---|---|---|---|---|---|
| i | Custom libp2p security upgrade implementing a PQ Noise pattern (PQNoise `pqXX` with ML-KEM-1024, AES-256-GCM, SHA-384), e.g. via `clatter` | ML-KEM-1024 + AES-256-GCM | KEM-based static keys (ML-KEM), TBID binding still needed for ML-DSA | all libp2p streams | academic (CCS 2022 proofs), no IETF standard, young implementation | L (3–5 weeks: upgrade trait impl, cipher-suite plumbing, interop and fuzz tests) | Not recommended: closest to "inventing protocol details"; we would own the implementation. |
| ii | Hybrid Noise (`XXhfs`, X25519 + Kyber1024) via `snow` | pre-FIPS Kyber + X25519, ChaChaPoly | classical | all libp2p streams | draft extension | M | Rejected: not CNSA (ChaChaPoly, pre-FIPS Kyber, classical half; human chose pure PQ). |
| iii | **libp2p-tls security upgrade with rustls + aws-lc-rs restricted to `MLKEM1024` and `TLS13_AES_256_GCM_SHA384`, plus an ML-DSA-87 TBID channel binding over the TLS exporter** | ML-KEM-1024 + AES-256-GCM (CNSA) | TLS layer: classical (libp2p cert, label only). Trust layer: ML-DSA-87 signatures by each side's Communerd TBID over `TLS-Exporter("EXPORTER-foretias-tbid-binding", 48)` | all libp2p streams (Kademlia, GossipSub, identify, request_response); QUIC later via the same rustls config | yes: TLS 1.3 (RFC 8446), ML-KEM TLS draft (IESG-approved), RFC 5705/8446 exporters | M (1.5–2.5 weeks: small libp2p-tls change or fork to accept a provider/kx list, upstream PR modelled on `require_post_quantum`; binding handshake; tests) | **Recommended for libp2p.** |
| iv | PQ channel *above* libp2p for request/response only: ML-KEM-1024 encapsulation to the peer's static KEM key from its FamilyRecord, HKDF-SHA-384, AES-256-GCM framing, ML-DSA-87 transcript signatures | ML-KEM-1024 + AES-256-GCM, request/response only | ML-DSA-87 | request/response only; DHT and gossip stay on classical libp2p-noise | no: our own protocol | M (2 weeks) + ongoing protocol-review burden | Fallback only, if (iii) cannot be landed or forked sustainably. Leaves discovery metadata classical. |
| v | **TLS 1.3 (tokio-rustls, same provider config as iii) for the PtP fallback transport**, replacing the C Noise_XX | same as iii | ML-DSA-87 binding over exporter (same code as iii) | stamp/verify/slice JSON-RPC over TCP, thin client, CLI | yes | S (3–5 days once iii's config and binding exist) | **Recommended for PtP.** |
| vi | Retire the PtP fallback; route everything through libp2p request_response | via iii | via iii | — | — | S–M (thin client and CLI must link libp2p) | Possible later simplification; keep v for now because the thin client should stay light. |

### 16.4 Recommendation

**Recommendation: (iii) for libp2p + (v) for PtP, sharing one rustls configuration and one TBID-binding module.
Total effort ≈ 3 weeks of agent time (Phase 7 of the plan), plus upstream review latency.**

Why:

- It uses a standard, widely analysed protocol (TLS 1.3) with the exact CNSA 2.0 group and cipher suite, from
  the same provider (aws-lc-rs) as the rest of foretias, and with a FIPS-validated path. Nothing about the
  channel is invented here (REQ-TR-3).
- Because it is a libp2p *security upgrade*, every libp2p stream on the connection is PQ-encrypted, including
  Kademlia and GossipSub. That removes the "metadata privacy on discovery is classical" residue that option (a)
  of F2-6 accepted, and it satisfies the human's request for PQC P2P transport encryption, not only
  application-level signing.
- Authentication that carries trust is ML-DSA-87 under the Communerd TBID, bound to the channel by the TLS
  exporter, so it cannot be relayed (REQ-TR-2). The libp2p certificate and `PeerId` remain classical: they are
  routing labels only (REQ-TR-4), and this is recorded as deviation DV-3 (§5.4). If rust-libp2p ever gains PQ
  identity keys, the label can become PQ without changing the trust design.
- The same rustls config and binding code serve the PtP fallback (v), so the hand-written C Noise_XX, its
  libsodium dependency and the `!Send` `NoiseSession` constraint all disappear.

Binding handshake (runs on a dedicated libp2p stream / the first PtP frame, before any other request):

```
exporter = TLS-Exporter(label = "EXPORTER-foretias-tbid-binding", context = "", length = 48)
each side sends: TbidBindingV2 {
   suite, communerd_tbid_pk (or fingerprint if already cached),
   family_record_hash, role (initiator|responder), exporter,
   signature = ML-DSA-87.Sign(communerd_tbid_sk, "foretias/v2/channel-binding" ‖ canonical(above))
}
receiver: recompute exporter locally; reject on mismatch; verify signature; bind (peer_id, TBID) as
          TbidBindingStatus::Verified for the life of this connection only.
```

Implementation notes and risks:

- Phase 7 starts with a spike (S): confirm that the rust-libp2p TLS upgrade output exposes the rustls
  connection for `export_keying_material`, and that a provider with only `MLKEM1024` can be injected. If not,
  carry a small fork (`[patch.crates-io]`) and open the upstream PR. If upstream declines, the fork is a few
  hundred lines to maintain; option (iv) is the fallback.
- Mixed networks: a v2 node refuses classical-only peers. There is no downgrade path (REQ-TR-1). Because nothing
  is deployed, this is acceptable (§20).
- Handshake cost: ML-KEM-1024 keygen + encaps + decaps ≈ 70 µs, plus two ML-DSA-87 signatures and verifications
  for the binding ≈ 0.5 ms on this host; negligible next to network RTT.
- Kademlia records grow (an ML-DSA-87-signed pointer record with the TBID public key is ≈ 7.5 KB). rust-libp2p
  Kademlia has a configurable maximum packet size (believed to default to 16 KiB; UNVERIFIED); Phase 6 checks
  and, if needed, raises it or switches the record to carry only the fingerprint (the key is then fetched with
  the FamilyRecord over the connection, Group 7 §19.2 "thin DHT, fat record").

---

## 17. Key Lifecycle

### 17.1 Inventory of v2 keys

| Key | Owner | Kind | Lifetime | At rest | In memory |
|---|---|---|---|---|---|
| Chronomatter TBID | Chronomatter | ML-DSA-87 | life of the time being | 32-byte seed ξ, AES-256-GCM under a passphrase-derived key (Argon2id → HKDF-SHA-384) or in an HSM/TPM (§10) | seed handle under process KEK; expanded only during a sign |
| Calendar TBID | Calendar | ML-DSA-87 | life | same | same |
| Communerd TBID | Communerd | ML-DSA-87 | life | same | same |
| Pen `sk_n` | Chronomatter | ML-DSA-87 | from close of n−1 (pre-generated) until close of n | **never persisted** | 32-byte seed handle under KEK; at most two alive (current + next), or a bounded pool (§7.4) |
| Process KEK | `foretias-secrets` | AES-256 key | process | never | `OnceLock`, locked page if available |
| Transport session keys | rustls / transport | AES-256-GCM traffic keys from ML-KEM-1024 | connection | never | inside the TLS library (zeroized on close) |
| ML-KEM-1024 ephemeral | transport | ML-KEM-1024 | one handshake | never | inside the TLS library |
| Calendar store key | Calendar | AES-256-GCM key, HKDF-SHA-384 from Calendar TBID seed, info `foretias/v2/calendar-store` | life | derived, not stored | derived on demand (closes REQ-Z2.2A) |
| Snapshot-test key | developer | ML-DSA-87 from Argon2id(passphrase) seed | per use | never | `Zeroizing` |

The Calendar "session Ed25519 key" and the Communerd "DHT registration key" rows of SAFETY.md Level 2 are
retired: the Calendar signs with its TBID (Group 7 §19.7), and DHT records are signed by the owning TBID (D7).

### 17.2 Seed-only storage

ML-DSA-87 key generation is deterministic from a 32-byte seed ξ (FIPS 204 Algorithm 6, `ML-DSA.KeyGen_internal`).
Storing only ξ (32 B) instead of the 4,896-byte expanded secret key shrinks every secret at rest by 150× and
shrinks the surface that must be zeroized. The expanded key is rebuilt inside the sign call (≈ keygen cost,
86 µs with aws-lc-rs here) and overwritten before return; for the pen, which signs once, this costs nothing
extra. For TBID keys that sign often (Communerd envelope, Calendar checkpoints) the secrets module may cache
the expanded key under the KEK. The provider must support keygen-from-seed and seed export inside the secrets
module only (aws-lc-rs status: §11.3). ML-KEM-1024 decapsulation keys are likewise stored as their 64-byte
seed (d ‖ z).

### 17.3 Cryptographic disablement of pens

The wording rule of AGENTS.md applies: a pen is *cryptographically disabled*, never described with the banned
verbs. Mechanism:

1. At close of chronon n, `SecretOps::mldsa87_sign(&pen_n, close_ctx, close_bytes)` produces the single close
   signature.
2. `SecretOps::disable(pen_n)` consumes the handle (Rust move semantics: no further borrow is possible),
   overwrites the KEK-encrypted seed blob and any expanded key buffer with `zeroize`, and returns a
   `DisablementReceipt { chronon: n, pen_pk_hash }` for logging and tests.
3. The record for chronon n is written only after step 2 has returned. A crash between steps 1 and 2 leaves a
   seed that was never persisted (pens are memory-only), so a restart cannot recover it.
4. The pen's `SigningKeyHandle` is `!Clone`, `!Copy`, `!Debug`, `!Serialize`; `trybuild` compile-fail tests
   assert this (replacing the bindgen-based `core-engine/tests/secret_no_debug.rs`).
5. Tests: (a) after `disable`, a sign attempt with any retained reference is a compile error (type-level);
   (b) a heap-scan test (finally implementing REQ-Z8.3, today a no-op scaffold in
   `core-engine/tests/heap_scan_post_tick.rs`) searches process memory for the seed bytes after close;
   (c) a crash-injection test between sign and disable.

Pre-generated pens (the next pen, or a pool for high-resolution families, §7.4) are a deliberate trade:
compromise of the process exposes the pool's future pens, which is no worse than compromise of the current pen
(an attacker who owns the process can stamp now). Past pens stay disabled either way, which is the property
foretias exists for.

### 17.4 KEK and in-memory encryption

The C KEK (`p2p/core/src/privkey.c`, XSalsa20-Poly1305, with the non-atomic nonce counter fixed on
`security-fixes`) moves to Rust `foretias-secrets` with **AES-256-GCM** and deterministic 96-bit nonces built
per SP 800-38D §8.2.1: a 32-bit random per-process field ‖ a 64-bit atomic `fetch_add` counter
(rust_instructions.md "Atomic counter idioms"). The process aborts before the counter could wrap. This
satisfies HR-1 in Rust and is what PURE_RUST Phase 3 planned, with the cipher changed to the CNSA one.

---

## 18. Call-Site Migration Inventory

Ground truth is alpha `45c14e3`. Paths are relative to `p2p/`. "Swarm" marks files that
`swarm-enablement` (`61dcc54`) also changes; Phase 0 re-runs this inventory after it merges. Counts come from
`grep -cE` and are indicative.

### 18.1 Primitives (core-engine)

| File | What it does today | v2 action | Phase |
|---|---|---|---|
| `core-engine/src/crypto_server/mod.rs` | `CryptoServer` composite; Ed25519/P-256/BLAKE3/MD5/SHA-1/FROST trait surface | Replace with `crypto::{Primitives, SecretOps}` (§12) | 1 |
| `core-engine/src/crypto_server/software.rs` | Ed25519 via C, ChaCha20-Poly1305 seal, eager SPHINCS+/Dilithium3/ML-KEM-768 keygen at start-up (F8) | Replace by aws-lc-rs provider; no eager PQ keygen | 1 |
| `core-engine/src/crypto_server/signing_tbid.rs` | Ed25519 ‖ SPHINCS+-256f TBID keygen/sign/verify via C (Swarm) | ML-DSA-87 TBID in secrets module | 4 |
| `core-engine/src/crypto_server/signing_sphincs.rs`, `signing_dilithium.rs`, `kem_mlkem.rs` | liboqs round-3 SPHINCS+, Dilithium3, ML-KEM-768 FFI (Swarm) | Retire | 8 |
| `core-engine/src/core/identity.rs` | `PrivKeyHandle` over C KEK, Ed25519 keygen, PeerID = SHA-256(pub) | `SigningKeyHandle` (Rust secrets); fingerprints SHA-384 | 2 |
| `core-engine/src/core/signing.rs` | Ed25519 sign/verify via C | Retire (ML-DSA-87 via provider) | 4 |
| `core-engine/src/core/hashing.rs` | SHA-256 / BLAKE3 stub / MD5 / SHA-1 via C | SHA-384/512 via provider; legacy hashes dropped | 3 |
| `core-engine/src/core/merkle.rs` + `p2p/core/src/merkle.c` | SHA-256 Merkle, no node prefix, inclusion + range proofs | RFC 9162-style SHA-384 tree in Rust (§14.2); range proofs ported | 3 |
| `core-engine/src/core/rng.rs` | `/dev/urandom` via C | provider `fill_random` | 2 |
| `core-engine/src/core/bindings.rs`, `core/algorithms.c/.h`, `build.rs` | bindgen output, orphan C, liboqs clone + cmake | Retire | 8 |
| `core-engine/src/noise.rs` | `NoiseSession` over C Noise_XX | Retire (§16.4) | 7 |
| `core-engine/src/snapshot_signature.rs` | ed25519-dalek with Argon2id-derived seed | ML-DSA-87 from Argon2id → HKDF-SHA-384 seed | 4 |
| `core-engine/Cargo.toml` | `ed25519-dalek`, `sha2`, `chacha20poly1305`, `argon2`, `cc`, `bindgen` | add `aws-lc-rs`; dev-deps `libcrux-ml-dsa`, `libcrux-ml-kem`, `ml-dsa`, `ml-kem`, `aes-gcm`, `sha2`; drop the rest except `argon2`, `zeroize` | 1, 8 |

### 18.2 Domain and chain (core-engine)

| File | Today | v2 action | Phase |
|---|---|---|---|
| `core-engine/src/foretias/types.rs` | `Tbid` (96 B, Copy), `TbidSecret`, `SignatureAlgorithm` strings, `KemAlgorithm` | `TbidV2`, `TbidFingerprint`, `SuiteId`; string algorithm IDs retired | 4 |
| `core-engine/src/foretias/tick.rs` | `ChrononRecord` (pk + 2 sigs, `aa_nonce`, `tbid`), `ForetisRecord` (SHA-256 content hash, full TBID), `stamp()`, `verify_pair()`, auto-attestation blobs (Swarm) | `ChrononRecordV2`, `StampLeafV2`, receipts, close statement, chain verifier (§13–14) | 4 |
| `core-engine/src/chronomatter/mod.rs` | per-tick Ed25519 keypair, two signatures per record, genesis with dual TBID, immediate per-stamp signing (Swarm) | pen lifecycle (§17.3), stamp accumulator, close signing, genesis v2 | 4 |
| `core-engine/src/foretias/clean_auth.rs` | Take 3 gates; `NotYetImplemented` for `tb_version >= 1` (fixed on `swarm-e-genesis`) (Swarm) | gates for v2 records, receipts, checkpoints, FamilyRecord v2 | 4–5 |
| `core-engine/src/foretias/calendar.rs` | calendar slices, chain checks with Ed25519 | v2 chain + checkpoint production hooks | 5 |
| `core-engine/src/foretias/family_record.rs` | k×k matrix of dual-key signatures | ML-DSA-87 matrix, explicit responsibilities (§15.4) | 5 |
| `core-engine/src/foretias/external_attestation.rs` | attestation evidence on a record | v2 receipts + `attestations_digest` | 4 |
| `core-engine/src/probity/report.rs` | `signature` + `slow_signature` | single ML-DSA-87 signature | 6 |
| `core-engine/src/collision/heartbeat.rs`, `collision/detector.rs` | 64-byte Ed25519 signatures | ML-DSA-87; equivocation evidence = two closes for one chronon | 6 |
| `core-engine/src/epoch/snapshot.rs`, `epoch/frost_bridge.rs` | FROST stub | list of ML-DSA-87 committee signatures, or keep backburnered (Q11) | 6 |
| `core-engine/src/config/node.rs`, `config/chronomatter.rs` | algorithm selection strings (SPHINCS+, Ed25519 default) | suite fixed; checkpoint K, pen pool size, receipt retention | 4 |

### 18.3 Server, client and network

| File | Today | v2 action | Phase |
|---|---|---|---|
| `foretias-server/src/communerd/communerdette.rs` | per-TBID relationship, Ed25519 checks on replies (87 Ed25519 refs) (Swarm) | v2 gates; fingerprint keys; checkpoint anchoring in `get_tick`/slice | 5–6 |
| `foretias-server/src/communerd/mod.rs` | `PeerRegistrationRecord`, `validate_peer_registration` (Ed25519 half of TBID) (Swarm) | ML-DSA-87 DHT pointer records keyed by fingerprint | 6 |
| `foretias-server/src/communerd/registration.rs` (Swarm only) | Chronomatter signs DHT records with TBID Ed25519 half (D7) | ML-DSA-87; record size check vs Kademlia packet limit | 6 |
| `foretias-server/src/communerd/p2p/tbid_handshake.rs` | Ed25519 TBID handshake over libp2p | ML-DSA-87 channel-binding handshake (§16.4) | 7 |
| `foretias-server/src/communerd/p2p/swarm.rs`, `p2p/behaviour.rs`, `p2p/mod.rs` | libp2p with `noise` security | PQ security upgrade (§16.4) | 7 |
| `foretias-server/src/communerd/dht_peer_source.rs` | libp2p Ed25519 identity handling | identity = routing label only | 7 |
| `foretias-server/src/communerd/json_rpc_transport.rs`, `server/mod.rs` (`start_tcp`) | C Noise_XX TCP fallback | PQ TLS 1.3 PtP or retire (§16.4) | 7 |
| `foretias-server/src/probity/gossip_handler.rs` | Ed25519 verify of probity reports | ML-DSA-87 | 6 |
| `foretias-server/src/calendar/mod.rs`, `calendar/task_queue.rs`, `calendar/attestation.rs` (Swarm) | Calendar session Ed25519 key, attestation signing | Calendar TBID; checkpoint task; genesis-walk audit task | 5 |
| `foretias-server/src/calendar_store/encrypted_jsonl.rs`, `calendar_store/mod.rs` | ChaCha20-Poly1305 sealed JSONL; SHA-256 Merkle for proof of storage | AES-256-GCM, v2 canonical encoding, SHA-384 proofs | 5 |
| `foretias-server/src/server/handlers.rs` | stamp/verify/slice handlers (Swarm) | ack + `get_receipt`, v2 verify, checkpoint RPCs | 4–5 |
| `foretias-server/src/main.rs` | CLI (stamp/verify/prove-verification/inspect-attestations) (Swarm) | receipt files, `audit --from-genesis`, `checkpoint` inspection | 4–5 |
| `foretias-client/src/noise_ptp.rs`, `foretias-client/src/foretias.rs`, `calendar/mirror.rs` | Noise PtP client, SHA-256 | PQ TLS client; receipts; SHA-384 | 4, 7 |

### 18.4 Tests and CI tied to the old crypto

`core-engine/tests/secret_no_debug.rs` (bindgen types), `privkey_encrypt_decrypt.rs` (raw FFI),
`heap_scan_post_tick.rs` (no-op), `kek_nonce_uniqueness.rs` and `pq_input_length_bounds.rs` (Swarm, C KEK and
liboqs lengths), `foretias-server/tests/dht_record_signature.rs`, `crypto_callsite_snapshot.rs`,
`verify_input_length_regression.rs` (Swarm), `toppoli.rs`, `swarm_cli.rs` (Swarm), the C tests in
`p2p/core/tests/`, and `.github/workflows/secret-discipline.yml` (HR-4 grep over C). Each is ported or replaced
in the phase that retires what it tests; none is retired before its replacement passes (§19).

---

## 19. Test Strategy

### 19.1 Known-answer tests

- **NIST ACVP JSON vectors** (from `usnistgov/ACVP-Server`, committed under `core-engine/tests/vectors/acvp/`
  with source commit and date): ML-DSA-87 keyGen (from seed), sigGen (deterministic and hedged-with-supplied-
  randomness where the provider exposes it), sigVer (including invalid cases); ML-KEM-1024 keyGen, encapDecap
  (including decapsulation of malformed ciphertexts, implicit rejection); SHA-384/512 (CAVP); AES-256-GCM
  (CAVP); HMAC-SHA-384 and HKDF-SHA-384 (RFC 4231 / RFC 5869-style vectors).
- **Wycheproof** ML-DSA and ML-KEM vectors where available.
- Each provider (release and differential) runs the full vector set in CI.

### 19.2 Foretias golden vectors

Fixed seeds → expected TBID fingerprints, genesis statements, records, Merkle roots, inclusion paths,
checkpoints and receipts, committed as human-readable files. Because ML-DSA signing is hedged, golden
*signatures* are checked by verification, while golden *keys, hashes and roots* are checked byte for byte.
These files are the natural einmo "checked → verified" artefacts (`ANSWERS` T12); until einmo exists, they are
reviewed snapshot files and never auto-accepted (rust_instructions.md Testing).

### 19.3 Cross-provider tests

- For random seeds and messages: `pk_aws == pk_libcrux == pk_rustcrypto`; each provider verifies every other
  provider's signatures; ML-KEM encapsulation by one provider decapsulates with every other; AES-256-GCM and
  SHA-384 outputs agree. The 2026-12-16 spike already showed byte compatibility of ML-DSA-87 and ML-KEM-1024
  across RustCrypto, libcrux, aws-lc-rs and liboqs (65 interop checks, 0 failures).
- A **provider-swap test** builds the node with a differential provider in place of aws-lc-rs and replays a
  recorded chain + receipts + checkpoints: every artefact must verify unchanged. This is the test that makes
  "swap providers as libraries mature" a small change.

### 19.4 Hostile input

- Every parser (record, receipt, inclusion path, checkpoint, FamilyRecord, DHT record, handshake message) is
  fuzzed with `cargo-fuzz` and property-tested for: wrong lengths (0, 1, n−1, n+1, 2n, 64 KiB, 16 MiB), truncated
  and over-long signatures and keys, trailing bytes, wrong suite, out-of-range leaf index, path longer than
  64 levels, `stamp_count` 0 with non-empty path, k > `MAX_FAMILY_MEMBERS`. Each must return an error, never
  panic, and never allocate unboundedly (the T5 crash class).
- Signature-malleability and edge cases from the advisories found in the spike (repeated hint indices,
  `UseHint` bounds, norm checks) are present in Wycheproof/ACVP invalid cases and run against every provider.
- DoS budgets: maximum verification work per inbound message is bounded (e.g. a FamilyRecord costs at most
  k² verifications with k ≤ 64; a slice request at most `MAX_SLICE` records).

### 19.5 Chain, checkpoint and genesis-walk tests

Listed in §15.3. Plus: equivocation detection (two different closes for one chronon), wrong next-key hash,
missing record, checkpoint over a forked block, and a checkpoint signed by a Calendar not listed as
responsible in the FamilyRecord.

### 19.6 Key lifecycle tests

Listed in §17.3, plus KEK nonce uniqueness under concurrency (ported from `kek_nonce_uniqueness.rs`), and
trybuild compile-fail tests for every secret handle type.

### 19.7 Transport tests

- Handshake succeeds only with ML-KEM-1024 and TLS_AES_256_GCM_SHA384; a peer offering only X25519 or
  X25519MLKEM768 is refused (configuration test).
- Channel binding: an ML-DSA-87 binding signature captured on one connection is rejected on another
  (relay/splice test).
- PeerId ≠ TBID: a peer presenting a valid libp2p identity but no valid TBID binding gets
  `TbidBindingStatus::ClaimedByDht` at most, never `Verified` (Group 7 invariant 6).

### 19.8 Swarm acceptance under PQ

Re-run Local Swarm Enablement's `foretias-server/tests/swarm_cli.rs` (multi-process, real `serve`) with v2:
N = 3 and N = 10 families discover each other over PQ transport, mutually attest (Merkle-batched stamps),
cross-verify receipts through checkpoints, and one late joiner anchors by checkpoint then confirms by genesis
walk. Toppoli equivalents run in-process. Measurements recorded: per-family CPU, bytes per chronon on disk and
on the wire, receipt latency distribution.

### 19.9 Performance regression

Criterion benchmarks for keygen, sign, verify, close, receipt build, genesis walk per 10,000 records, and
handshake, run on the deployment CPU (Q14) and stored as a baseline.

---

## 20. Compatibility Policy

- **Clean break (D-8).** A v2 node reads, writes, serves and verifies only `tb_version = 2` artefacts. It does not
  parse v1 records, v1 stamps, Ed25519/SPHINCS+ TBIDs or Noise_XX connections, and it refuses classical-only
  transport peers. Rationale: nothing is deployed (briefing T6: nothing pushed), so dual-format code would be
  pure risk.
- **Existing calendars** (developer and test data) are not migrated. A v2 time being starts a new genesis. If the
  human wants continuity for a specific v1 chain, a one-off "v1 head anchored as a v2 stamp" bridge is possible:
  the v2 chronomatter stamps the SHA-384 of the last v1 record, which proves the v1 chain existed by that v2
  chronon (it does not upgrade v1's quantum-vulnerable signatures).
- **Legacy verifier (optional, Q7).** Recommended form: tag the last v1 commit (`foretias-v1-final`) and keep its
  release binary as the read-only v1 verifier. No v1 code in v2. Alternative: a small `foretias-legacy-verify`
  binary using `ed25519-dalek` plus a round-3 SPHINCS+ implementation; not recommended (round-3 SPHINCS+ has no
  maintained Rust implementation, so it would re-import liboqs).
- **Wire identifiers.** v2 JSON-RPC methods keep their names where semantics are unchanged; changed semantics get
  new names (`stamp` returns an acknowledgement; `get_receipt` is new; `get_checkpoint` is new). Version
  negotiation is by `SuiteId`, with no fallback.
- **Snapshot and fixture changes** (sizes, algorithm IDs, encodings) are presented to the human, never
  auto-accepted.

---

## 21. Scalability Toward the Long-Term Goal

The human's long-term goal is to grow foretias from embedded time families (components of one computer, each with
its own chronomatter, attesting over PCIe or future interconnects) to human scale, swarms, the planet, the solar
system and beyond. How the v2 choices scale:

| Scale | Typical chronon | What dominates | v2 answer |
|---|---|---|---|
| Embedded (components on PCIe/CXL) | µs – ms | pen work, storage, power | Hierarchical families: fast child chains anchored into a parent's Merkle batch; symmetric MACs for µs-scale component-to-component attestation; Caliptra/Adams Bridge-class silicon for TBID and pens (≈ 30 µs keygen); SPDM 1.4 already carries ML-DSA/ML-KEM over PCIe (§7.4, §10.3). |
| Human scale (one host, LAN) | 1–60 s | nothing | v2 default; < 0.03% of a core; 39 GB/decade at 60 s. |
| Swarm (tens–thousands of families) | 60 s | DHT record size, handshake cost, attestation fan-out | Thin DHT pointer records keyed by 48-byte fingerprints; PQ TLS handshakes ≈ 0.5 ms; Merkle batching keeps attestation cost at one leaf per request. |
| Planet (millions of families) | 60 s | verification of other chains, gossip volume, storage of mirrors | Checkpoints make anchoring logarithmic; GPU batch verification for auditors; receipts are self-contained so verifiers need not contact origins; mirrors scale storage linearly (39 GB/decade/chain at 60 s). |
| Solar system (light delay: Earth–Moon ≈ 1.3 s; Earth–Mars ≈ 3–22 min one way) | local | latency, intermittent links | Families are local to a body; cross-body mutual attestation is asynchronous (a stamp of a remote head is final when the *local* chronon closes, regardless of light delay); portable proofs (receipt + checkpoint + FamilyRecord) verify offline; hierarchical checkpoints let a remote body sync a decade of anchoring in kilobytes. |
| Beyond (decades to centuries) | — | algorithm lifetime | Suite agility and evidence renewal (§9.3–§9.4): re-anchor top-level checkpoint roots under each new suite roughly every decade. |

The single most important scaling property is that **every layer of foretias is a Merkle aggregation of the layer
below** (stamps → chronon close → checkpoint block → higher checkpoint → parent family stamp → renewal), each
sealed by one ML-DSA-87 signature. Cost grows with the number of *roots*, not the number of events, which is what
makes the same design usable from a PCIe card to a solar-system network.

---

## 22. Risks

| # | Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|---|
| R1 | Implementation bug in a young ML-DSA/ML-KEM implementation (verification accepting invalid signatures, as in 2026 libcrux/RustCrypto advisories) | medium | high | aws-lc-rs (validated module, verified PQ code package); ACVP + Wycheproof invalid cases; cross-provider differential tests in CI |
| R2 | Structural cryptanalytic break of lattice schemes | low (per decade) | very high | Suite agility, evidence renewal, Q9 hash-based hedge, decade review (§9) |
| R3 | libp2p-tls cannot be configured for pure `MLKEM1024` or does not expose the exporter | medium | medium | Phase 7 starts with a spike; small fork + upstream PR; option (iv) fallback (§16.3) |
| R4 | Storage growth surprises operators (1 s demos left running) | medium | medium | Config warnings with projected decade size; 1 s gated behind a `--demo` flag (H-10) |
| R5 | Receipt latency (≤ 60 s) breaks client expectations | medium | low | Acknowledgement with leaf index; `get_receipt` polling; documented; A4 available later |
| R6 | Merge conflicts with Local Swarm Enablement / Calendar Refactoring | high | medium | Phase 0 gate; inventory re-run; v2 lands in phases on an integration branch |
| R7 | Seed-only pens: a provider without keygen-from-seed | low | medium | aws-lc-rs has `from_seed`; differential providers too |
| R8 | KEK/secret handling regressions while moving from C to Rust | medium | high | trybuild + heap-scan + concurrency tests before any secret moves (§17, Phase 2) |
| R9 | DHT record size exceeds Kademlia limits | medium | low | fingerprint-only records + FamilyRecord over the connection (§16.4) |
| R10 | aws-lc-sys build friction on some platforms (C toolchain, FIPS needs Go) | low | low | non-FIPS default; CI matrix; H-5 accepts C |
| R11 | High-resolution use cases expect single chains at µs chronons | medium | medium | Refuse unsustainable `chronon_ns`; hierarchical families (Q10) |
| R12 | NSA document details differ from secondary sources | low | low | Re-read NSA PDFs before claiming compliance (§25) |

---

## 23. Open Questions for the Human

- **Q1 (DV-3).** Accept that the libp2p PeerId and libp2p-tls certificate stay classical, used as routing labels
  only, with all trust from ML-DSA-87 TBID channel binding? *Recommended: yes.*
- **Q2 (D-1).** Accept Layout B: one close signature per record, next pen committed by hash, no "backward"
  proof-of-possession signature? *Recommended: yes (37% smaller, one signature per pen).*
- **Q3 (D-9).** Checkpoint every 64 records (≈ hourly at 60 s, ≈ 1% storage) or less often (e.g. 1,024, ≈ 17 h,
  ≈ 0.06%)? *Recommended: 64.*
- **Q4 (D-10).** How long does the Calendar keep per-stamp leaf hashes (48 B each)? (a) until receipts are
  fetched + 30 days; (b) forever (supports re-issuing receipts; ≈ 175 GB/decade at 1 M stamps/day); (c) mirrors
  keep them too. *Recommended: (b) at the origin, (a) at mirrors.*
- **Q5.** Should the immediate stamp acknowledgement be signed by the Communerd envelope (so a client can prove
  a broken inclusion promise), or only authenticated by the PQ channel? *Recommended: signed.*
- **Q6.** With PQ-authenticated channels, keep Group 7 §19.9's per-message Communerd envelope signature on every
  message, or sign envelopes only on forwardable/stored records (FamilyRecord, checkpoints, verify results,
  probity, acknowledgements)? *Recommended: the latter (saves ≈ 4.6 KB and ≈ 0.2 ms per message).*
- **Q7.** Legacy v1 verifier: tagged v1 binary (recommended), a separate small verifier, or none?
- **Q8 (DV-2).** Do you want an optional FIPS-validated build profile (`provider-aws-lc-fips`; needs CMake + Go)?
  *Recommended: provide it as an optional CI job, not the default.*
- **Q9.** Add a non-lattice hedge (SLH-DSA-128s co-signature) on TBIDs, genesis and checkpoints? Outside CNSA;
  ≈ 8 KB extra on rare records. *Recommended: not now; reserve the format slot.*
- **Q10.** Accept hierarchical time families as the scaling path for sub-millisecond resolution, and cap single
  chains at the sustainable `chronon_ns` (≈ 1 ms on server hardware)? Should embedded child chains be allowed to
  summarise (not keep) detailed history once anchored — an exception to "mirrors keep full history" for that
  class only?
- **Q11.** FROST is dropped. Should epoch snapshots (P2P sub-spec 8) be signed by a list of ML-DSA-87 committee
  signatures, or stay backburnered?
- **Q12.** Mark `FORETIAS_3_PQC_INTEGRATION.md` superseded by this spec and `FORETIAS_4_GPU_CRYPTO_ACCELERATION.md`
  backburnered (its CUDA design is not CNSA-compatible)?
- **Q13 (DV-1).** Keep Argon2id for passphrases (recommended), or switch to PBKDF2-HMAC-SHA-384 for strict
  compliance?
- **Q14.** Which CPU should the capacity numbers be re-measured on (this 2016 Broadwell host is 2–3× slower than
  a current server core)?
- **Q15.** Design the evidence-renewal record (`SuiteRenewalV1`, §9.4) in this Major, or reserve the slot and
  design it later? *Recommended: reserve now, design later.*
- **Q16.** For high-resolution families, how many pre-generated pens may exist at once (each is a future signing
  capability in memory)? *Recommended: at most 64, configurable.*

---

## 24. Responses to Human Comments (ANSWERS-2026-12-18)

Each `(@agent …)` comment in `~/yolo/ANSWERS-2026-12-18.md`, quoted briefly, and where it is addressed.

| # | Where in the answers file | Comment (abridged) | Response | Addressed in |
|---|---|---|---|---|
| 1 | Line 1 | "I have embedded comments like this within parenthesis…" | Acknowledged; every comment is answered below. | this section |
| 2 | T2 (identity) | "We obviously need to replace all of these with PQC, in this case ML-DSA (FIPS 204)" | Agreed: every TBID (Chronomatter, Calendar, Communerd) becomes one ML-DSA-87 key; Ed25519 and SPHINCS+ leave all trust paths. | §5.3, §13.2, §13.6, §17.1 |
| 3 | T8 | "expand on this section, listing several compliant PQC alternatives, and compare their tradeoffs? runtime performance … high resolution chronomatters … storage … each decade … how long before cryptography needs a complete overhaul … hardware support such as GPU, CPU" | Done: alternatives and tradeoffs; runtime per chronon from 60 s down to 1 µs; storage per decade at 1 min / 1 s / 100 ms / 1 ms for each scheme, with and without the next-key-hash layout; overhaul estimate (public-key layer ≈ 2–3 decades, symmetric 4+, renew evidence each decade); CPU/GPU/FPGA/ASIC/HSM/TPM/MCU support. | §6, §7, §8, §9, §10 |
| 4 | T11 | "abandon rust-only implementation ambitions … aws-lc-rs where applicable … when everyone is pre-release, choose most popular/activity/audited … make our system receptive to these libraries" | aws-lc-rs is the release provider (ML-DSA is now stable and FIPS-certified in the AWS-LC 4 module); libcrux and RustCrypto are differential test providers; the trait makes providers swappable with cross-provider tests. `PURE_RUST_MIGRATION_PLAN.md` is canceled. | §11, §12, §19.3 |
| 5 | F2-1 | "go with recommended CNSA 2.0 pure PQ, assuming … at least beta-quality implementations?" | Adopted. The chosen implementation is better than beta: a FIPS 140-3 validated module covers ML-DSA and ML-KEM. Three small deviations are listed for approval. | §4.1 H-2, §5.4, §11.3 |
| 6 | F2-2 | "sgtm" (ML-DSA-87 pens) | Adopted, with Layout B so each pen signs once. | §13.3, §17.3 |
| 7 | F2-3 | "B. This seems to expand chronomatter capability to attest to all the stamps it made during a chronon, I welcome this if it is possible." | It is possible, and it is specified: one close signature commits to the complete, ordered stamp set of a chronon; adding, dropping or reordering stamps later would need a second, conflicting close, which is detectable equivocation. Includes finality latency (≤ 1 chronon), receipt contents and the verify algorithm. | §14 |
| 8 | F2-4 | "sgtm" (ML-DSA-87 TBID) | Adopted. | §13.2 |
| 9 | F2-5 | "no, we should have our own trait or crypto service … backed by a library of our choice … forced to use c implementations" | Own trait (`crypto::{Primitives, SecretOps}`) restructuring `CryptoServer`; aws-lc-rs (C/assembly) behind it; C11 core's own crypto retired. | §11, §12 |
| 10 | F2-6 | "a. then. What about transport, we should use PQC [P2P] transport layer encryption as well" (casing normalised per AGENTS.md) | Yes: TLS 1.3 with pure ML-KEM-1024 and AES-256-GCM as the libp2p security upgrade (covering DHT and gossip too) and for the PtP fallback, plus ML-DSA-87 channel binding. Options compared with effort; ≈ 3 weeks. | §16 |
| 11 | F2-7 | "a., but we should always be able to walk from genesis" | Checkpoints from the first v2 record; the genesis walk is always available (not feature-gated), proves the checkpoints, runs as a background audit, and is tested, including a test that it cannot be disabled. | §15 |
| 12 | F2-8 | "ok a." | SHA-384 everywhere, AES-256-GCM, BLAKE3/XSalsa20 retired; Argon2id kept as DV-1 (Q13). | §5.3, §5.4 |
| 13 | F2-10 | "ok" (60 s default, 1 s demos, mirrors keep full history) | Adopted; storage per decade confirms why (39 GB at 60 s vs 2.4 TB at 1 s). | §4.1 H-10, §8 |

Questions in the answers file without an `(@agent …)` comment (F2-9 milestone scope, F2-11 porting/review
process, F2-12 project rules) belonged to the foretias2 rewrite, which is not pursued. Their in-place analogues:
v2 milestone = the plan's phases through the PQ swarm acceptance run; review = phase-by-phase human review of
golden-vector files (§19.2).

---

## 25. Items Not Verified in This Draft

- NSA CNSA 2.0 algorithm table, timeline and hybrid stance: taken from secondary reproductions and the IETF
  CNSA 2.0 TLS profile draft; the NSA PDFs returned HTTP 403 to automated fetches.
- Exact text of NIST IR 8547 final tables (PDF text not extractable; summarised from secondary coverage).
- FIPS 206 (FN-DSA) and FIPS 207 (HQC) draft status as of Dec 2026.
- Whether rust-libp2p's TLS upgrade exposes a provider hook and the TLS exporter (Phase 7 spike).
- rust-libp2p Kademlia default maximum packet size (believed 16 KiB).
- ML-DSA-87 numbers on GPUs (cuPQC publishes ML-DSA-65 only).
- Firmware coverage of HSM certificates (Thales #5450, Entrust); TPM 2.0 v1.85 final status.
- SIKE/Rainbow break citations and DES/MD5/RSA-1024 dates (from memory).
- LM-OTS keygen/sign/verify times (estimated from the spike's LMS H5 numbers, not measured individually).
- FN-DSA-1024 timings (not measured).
- All spike numbers are from a 2016 Broadwell host under shared load; re-measure on the deployment CPU (Q14).

---

## 26. References

Standards and guidance
- NIST FIPS 203 (ML-KEM), FIPS 204 (ML-DSA), FIPS 205 (SLH-DSA), SP 800-208 (LMS/XMSS), SP 800-38D (GCM),
  SP 800-132 (PBKDF2): https://csrc.nist.gov/publications
- NIST IR 8547 (final, 27 Oct 2026): https://csrc.nist.gov/pubs/ir/8547/final
- NIST PQC security categories: https://csrc.nist.gov/projects/post-quantum-cryptography/post-quantum-cryptography-standardization/evaluation-criteria/security-(evaluation-criteria)
- NSA CNSA 2.0 algorithms CSA (May 2025): https://media.defense.gov/2025/May/30/2003728741/-1/-1/0/CSA_CNSA_2.0_ALGORITHMS.PDF
- CNSA 2.0 FAQ v2.1 summary: https://postquantum.com/security-pqc/nsa-cnsa-2-0-faq-v2-1-update/
- CNSA summary table: https://en.wikipedia.org/wiki/Commercial_National_Security_Algorithm_Suite
- CNSA 2.0 TLS profile draft: https://www.ietf.org/archive/id/draft-becker-cnsa2-tls-profile-06.html
- Pure ML-KEM in TLS: https://datatracker.ietf.org/doc/draft-ietf-tls-mlkem/
- Hybrid ML-KEM groups in TLS, RFC 10024: https://www.rfc-editor.org/rfc/rfc10024.html
- ML-DSA in X.509, RFC 9881: https://www.rfc-editor.org/info/rfc9881
- Certificate Transparency v2 Merkle tree, RFC 9162: https://www.rfc-editor.org/rfc/rfc9162
- Evidence Record Syntax, RFC 4998: https://www.rfc-editor.org/rfc/rfc4998
- Hash-based signature state management, RFC 10033: https://datatracker.ietf.org/doc/rfc10033/
- HQC selection: https://www.nist.gov/news-events/news/2025/03/nist-selects-hqc-fifth-algorithm-post-quantum-encryption
- DMTF SPDM 1.4: https://www.dmtf.org/sites/default/files/standards/documents/DSP0274_1.4.0.pdf

Libraries
- aws-lc-rs docs and releases: https://docs.rs/aws-lc-rs/latest/aws_lc_rs/ ; https://github.com/aws/aws-lc-rs/releases
- `PqdsaKeyPair`: https://docs.rs/aws-lc-rs/latest/aws_lc_rs/signature/struct.PqdsaKeyPair.html
- aws-lc-rs `kem`: https://docs.rs/aws-lc-rs/latest/aws_lc_rs/kem/index.html
- CMVP #5595 / #5596 (AWS-LC 4): https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5595
- AWS-LC FIPS 3.0 with ML-KEM: https://aws.amazon.com/blogs/security/aws-lc-fips-3-0-first-cryptographic-library-to-include-ml-kem-in-fips-140-3-validation
- rustls aws-lc-rs kx groups: https://docs.rs/rustls/latest/rustls/crypto/aws_lc_rs/kx_group/index.html
- rust-libp2p TLS changelog: https://raw.githubusercontent.com/libp2p/rust-libp2p/master/transports/tls/CHANGELOG.md
- mldsa-native / mlkem-native: https://github.com/pq-code-package/mldsa-native ; benchmarks https://pq-code-package.github.io/mldsa-native/dev/bench/
- liboqs: https://github.com/open-quantum-safe/liboqs
- libcrux: https://github.com/celabshq/libcrux ; critique https://eprint.iacr.org/2026/192
- RustCrypto ml-dsa: https://github.com/RustCrypto/signatures/tree/master/ml-dsa
- PQNoise (CCS 2022): https://www.cryptojedi.org/papers/pqnoise-20220519.pdf ; clatter: https://docs.rs/crate/clatter/latest

Threat and lifetime evidence
- Gidney 2025, RSA-2048 with < 1 M qubits: https://arxiv.org/abs/2505.15917
- Global Risk Institute, Quantum Threat Timeline Report 2025: https://globalriskinstitute.org/publication/quantum-threat-timeline-report-2025b/
- Chen 2024 (withdrawn claim): https://eprint.iacr.org/2024/555.pdf
- NIST retires SHA-1: https://www.nist.gov/news-events/news/2022/12/nist-retires-sha-1-cryptographic-algorithm

Hardware
- NVIDIA cuPQC: https://developer.nvidia.com/cupqc ; https://developer.nvidia.com/blog/introducing-nvidia-cupqc-for-gpu-accelerated-post-quantum-cryptography
- cuDilithium: https://eprint.iacr.org/2024/1365
- Caliptra versions and Adams Bridge: https://chipsalliance.github.io/caliptra-web/versioning ; https://chipsalliance.github.io/caliptra-web/docs/2.1/hardware/adams_bridge_mldsa.html ; https://chipsalliance.github.io/caliptra-web/docs/2.1/hardware/adams_bridge_mlkem.html
- Adams Bridge side-channel attack: https://eprint.iacr.org/2026/3027
- Beckwith/Nguyen/Gaj FPGA Dilithium: https://people-ece.vse.gmu.edu/~kgaj/publications/conferences/GMU_FPT_2021_Dilithium.pdf
- AVX-512 Dilithium: https://arxiv.org/abs/2306.01989
- SVE2 ML-DSA: https://eprint.iacr.org/2025/2208
- pqm4 benchmarks: https://github.com/mupq/pqm4
- Rambus QSE-IP-86: https://www.rambus.com/quantum-safe-cryptography/qse-ip-86/
- Synopsys Agile PQC PKA: https://www.synopsys.com/designware-ip/security-ip/cryptography-ip/agile-pqc-pka.html
- Thales Luna CMVP #5450: https://csrc.nist.gov/projects/cryptographic-module-validation-program/certificate/5450
- AWS KMS ML-DSA: https://docs.aws.amazon.com/kms/latest/developerguide/mldsa.html
- TPM 2.0 v1.85 PQC (wolfSSL): https://www.wolfssl.com/wolftpm-post-quantum-cryptography-release-ml-dsa-and-ml-kem-support-via-tcg-tpm-2-0-library-specification-v1-85/
- Java Card PQC: https://blogs.oracle.com/java/java-card-development-kit-26-1-post-quantum-cryptography-and-a-more-interactive-development-workflow
- YubiKey PQC beta: https://www.yubico.com/pqc-beta-program
- Microchip MEC175xB: https://www.microchip.com/en-us/about/news-releases/products/microchip-brings-hardware-quantum-resistance-to-embedded-control

Project documents
- `specs/PURE_RUST_MIGRATION_SPEC.md` §3 (inventory reused in §18), `specs/COMBINED_GROUP7_COMMUNERDETTE_SPEC.md`
  §19, `specs/FORETIAS_3_PQC_INTEGRATION.md`, `specs/FORETIAS_4_GPU_CRYPTO_ACCELERATION.md`, `SAFETY.md`,
  `rust_instructions.md`, `LOCAL_SWARM_ENABLEMENT_SPEC.md` §5 (on branch `swarm-enablement`).

---

## Notes and Additions Log

- 2026-12-24: Initial draft (Claude Code, claude-opus-5-5). Web facts checked 2026-12-24; spike numbers from
  2026-12-16.
