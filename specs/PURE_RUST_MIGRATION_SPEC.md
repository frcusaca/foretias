# PURE_RUST_MIGRATION_SPEC.md

> **SUPERSEDED (2026-12-24).** The human abandoned the pure-Rust goal ("no rewrite; evolve foretias in place"; C implementations are acceptable behind our own crypto trait). This document is kept as reference: its §3 inventory and §3.6 findings are reused by `specs/CNSA2_PQC_MIGRATION_SPEC.md` §18, which supersedes it. The paired plan is canceled.

**Major:** Pure Rust Migration
**Paired plan:** `specs/PURE_RUST_MIGRATION_PLAN.md`
**Status:** SUPERSEDED by `CNSA2_PQC_MIGRATION_SPEC.md` (2026-12-24).
**Created:** 2026-12-15, from alpha `74e0912`, on branch `pure-rust-plan`.
**Human request (2026-12-15):** "After deduplications, I'd like to further simplify by ditching C++ code,
and turn foretias into a pure rust project. Let's start a document planning this and add to it as we
think of new aspects to be concerned about."

> **How to use this document.** Sections 1–8 are the current best understanding. Each one is grounded
> in code with `file:line` references taken at alpha `74e0912`. **§9 Open Concerns** is the living list:
> append new items at the end and never renumber old ones. **§10 Decisions Log** records each human
> decision as it is made. Embedded `(@human …)` / `(@agent …)` comments follow AGENTS.md conventions.
> Paths are relative to the repository root unless noted; `p2p/` is the Cargo workspace.

---

## 1. Summary

Foretias's cryptography currently lives in a C11 static library, `p2p/core/`. That library is built
on libsodium, OpenSSL (MD5/SHA-1 only) and liboqs 0.13.0. Rust reaches it through bindgen-generated
FFI (`p2p/core-engine/src/core/bindings.rs`) and roughly 90 `unsafe` sites. This Major replaces each
primitive with an audited or well-reviewed pure-Rust crate, behind the existing safe wrappers and the
`CryptoServer` trait. It then retires the C code, the C system libraries and the
bindgen/cc/cmake/liboqs build machinery.

**There is no C++ in Foretias.** The native code is C11. Evidence:

- `git ls-files` lists no `*.cpp`, `*.cc`, `*.cxx`, `*.hpp` or `*.hh` file.
- C++ appears in only two places, and neither is Foretias code:
  - the `#ifdef __cplusplus extern "C"` guards in `p2p/core/include/foretias_core.h:13-15,631-633`;
  - `cpp/sig_linking_test.cpp` inside the liboqs checkout that `build.rs` clones into
    `p2p/core-engine/deps/liboqs/`. That checkout is upstream code. It is never compiled, because
    liboqs declares `project(liboqs C ASM)` (`deps/liboqs/CMakeLists.txt:21`), so CMake enables no C++
    compiler. Note that the `-D` flags `build.rs:35-37` passes are **not liboqs options** (see F9), so
    they do not explain this.
- The only planned C++/CUDA-adjacent work is in `FORETIAS_4_GPU_CRYPTO_ACCELERATION.md` ("C11 + CUDA").
  It conflicts with this Major; see OC-24.

The work is high value but has real compatibility and security risk:

- Several primitives are not byte-compatible with their pure-Rust successors (§5).
- The secret-containment story in `SAFETY.md` Level 1 is written in terms of C ("the KEK never leaves C";
  "no linguistic access from Rust"). It must be re-argued for an all-Rust world (§6).

---

## 2. Motivation, Goals, Non-Goals

### 2.1 Motivation

- **Simplicity:** one language, one toolchain and one build system. Today a build needs four things:
  - `cmake`, used both to build liboqs and through the separate `p2p/core/CMakeLists.txt`;
  - a C compiler, invoked through `cc`;
  - `libclang`, for `bindgen`;
  - the system libraries `libsodium-dev` and `libssl-dev`.
- **Build reproducibility:**
  - `p2p/core-engine/build.rs:15-29` runs `git clone --depth 1 --branch 0.13.0` of liboqs over the
    network during the build when `deps/liboqs/src` is missing.
  - `deps/liboqs` is tracked as a gitlink (mode 160000) but there is no `.gitmodules`.
  - `build.rs:268-270` writes generated bindings into the source tree (`src/core/bindings.rs`), and
    that file is also committed.
  - `p2p/Cargo.lock` is gitignored (`.gitignore:64`), so crypto dependency versions are not pinned.
- **Developer and CI environment pain:**
  - Every CI workflow runs
    `sudo apt-get install build-essential cmake clang libsodium-dev libssl-dev`. See
    `.github/workflows/ci.yml:36,66,108`, `clippy.yml:16` and `secret-discipline.yml:74,105`.
  - On no-sudo slots, `~/.local/foretias-env.sh` needs cmake from pip plus libsodium 1.0.18
    hand-built into `~/.local/opt/libsodium`.
- **Build time:** AGENTS.md records that liboqs dominates `foretias-core` build time. Builds take 15–30
  minutes single-threaded, or 2–5 minutes with `CMAKE_BUILD_PARALLEL_LEVEL`.
- **Memory safety:** C memory-safety defects of exactly the kind Rust prevents were observed during this
  inventory (§3.6: an over-read in Noise key derivation and an unchecked-length over-read in TBID
  verify).
- **Fewer moving parts across the FFI seam:**
  - The C and Rust result codes are mapped by hand (`c_result_to_error`).
  - The structs are `#[repr(C)]`, and their Copy/Debug derives are post-processed by string
    replacement (`build.rs:245-257`).
  - Two parallel definitions of `ForetiasCurve` exist (`bindings.rs:72` and
    `crypto_server/mod.rs:13`).
- **Portability:** cross-compilation becomes possible, and possibly `wasm32` for a verifier/thin client
  (see OC-32). Today that is blocked by liboqs and libsodium.

### 2.2 Goals

- **G1.** Every Foretias-owned cryptographic operation runs in Rust. No `.c` or `.h` file remains in the
  repository, and no `cc`, `bindgen` or `cmake` build dependency remains in Foretias crates.
- **G2.** The C system libraries libsodium, OpenSSL and liboqs are no longer required to build, test or
  run Foretias.
- **G3.** Security properties are preserved, or knowingly re-specified with human sign-off. This covers
  HR-1…HR-5 (`SAFETY.md` Level 5, `HOW_SECRET_IS_SECURED_BY_SOFTWARE_SPEC.md` §1.1), the signing boundary,
  and the chronon key lifecycle. An expiring chronon's key must remain cryptographically disabled from
  making additional stamps after it produces its forward foretis.
- **G4.** Wire and disk compatibility is either preserved byte for byte, or broken deliberately and
  visibly through a version bump (`tb_version`, algorithm IDs). It is never broken silently.
- **G5.** The migration is incremental and reversible at each step until the final retirement phase.
- **G6.** `core-engine` reaches `#![forbid(unsafe_code)]`, or as close to it as the secret-memory decision
  (OC-14) allows. Any remaining unsafe must sit in one small, audited module.

### 2.3 Non-Goals

- New cryptographic features: no new algorithms beyond what replacement requires, and no
  FROST/P-256/BLAKE3 implementation unless a human decides to keep those APIs (OC-18).
- Reintroducing Python or Java bindings. They are backburnered (`SCOPE_REDUCTION_SPEC.md`).
- Re-architecting Communerd/Communerdette, the Take 3 type progression or the signing-boundary model.
  These are consumers of crypto and should see no API change beyond types.
- GPU acceleration. `FORETIAS_4` must be re-scoped separately (OC-24).
- Making libp2p itself pure Rust. That is an optional stretch phase, depending on the "pure Rust"
  definition in §2.4.

### 2.4 Definition of "pure Rust" (needs human decision, OC-17)

- **Tier A (proposed default).** No Foretias-owned C/C++, no system C library needed at build or run
  time, and no `cc`/`bindgen`/`cmake` in Foretias's own build scripts. Third-party crates may still
  compile vendored C or assembly internally.
- **Tier B.** Zero C or assembly anywhere in the dependency graph. Today this is violated by:
  - `ring 0.17.14`, reached through `snow 0.9.7` → `libp2p-noise 0.46.1` → `libp2p 0.56`. Confirmed
    with `cargo tree -i ring` against the slot's lockfile. The research agent reports that
    `libp2p-noise` selects snow's `ring-resolver` on native targets.
  - The `blake3` crate, which compiles assembly or C SIMD by default if adopted. Only the undocumented,
    unstable `pure` feature avoids it.

---

## 3. Inventory (ground truth at alpha `74e0912`)

### 3.1 C11 sources in `p2p/core/` (2,202 lines of `.c`, 633-line public header)

Each entry gives the source file and line count, what it does, and the library it calls. Unless stated
otherwise, every primitive is reached from Rust through `core-engine/src/core/*.rs` or
`crypto_server/*.rs`.

- **Version:** `src/version.c` (9). Returns a constant; `build_hash` is always `"unknown"`.
- **Ed25519 identity:**
  - `src/identity_ed25519.c` (36): keygen through libsodium `crypto_sign_seed_keypair`, and
    `PeerID = SHA-256(pub)` (`:34`).
  - `src/signing_ed25519.c` (39): `crypto_sign_detached` and `crypto_sign_verify_detached`. Signing
    re-derives the 64-byte secret from the 32-byte seed on every call (`:12`).
- **P-256:** `src/identity_p256.c` (20) and `src/signing_p256.c` (28) are **stubs** that return
  `FORETIAS_ERR_UNSUPPORTED`.
- **SHA-256:** `src/hash_sha256.c` (35), libsodium `crypto_hash_sha256` plus a two-input concat variant.
- **BLAKE3:** `src/hash_blake3.c` (8) is a **stub** returning `FORETIAS_ERR_UNSUPPORTED`.
- **Legacy MD5 / SHA-1:** `src/hash_legacy_insecure_md5.c` (23) and `src/hash_legacy_insecure_sha1.c`
  (23) use OpenSSL EVP. They are the only reason the **C core** links OpenSSL (`CMakeLists.txt:19-20`;
  `build.rs:134`). However, liboqs itself is built with `OQS_USE_OPENSSL=ON` and
  `OQS_USE_SHA2_OPENSSL=1` (F9), so OpenSSL stays a dependency until liboqs is retired. Their only Rust callers are the `HashOps` impls in `crypto_server/software.rs:283,287`;
  no production code calls them.
- **Noise_XX:** `src/noise_xx.c` (745) is a hand-written `Noise_XX_25519_ChaChaPoly_SHA256` (`:209`,
  `:285`).
  - Built from libsodium HMAC-SHA256 (HKDF), X25519 (`crypto_scalarmult`) and IETF ChaCha20-Poly1305.
  - Session secrets (chaining key, local static, send and receive keys) are KEK-encrypted inside
    `ForetiasNoiseState` (`foretias_core.h:260-283`).
  - The X25519 static key is derived from the Ed25519 seed by a custom HMAC construction with salt
    `"Noise_XX_static_key_ed25519"` (`:178-185`, `:252-258`). See §3.6 F1.
- **Merkle:** `src/merkle.c` (343) builds leaves as `SHA-256(0x00 ‖ data)` (`:33`) and internal nodes as
  `SHA-256(left ‖ right)` with no node prefix (`:11-15`). It also provides inclusion proofs (max depth
  32) and range proofs (max 64 leaves). It carries ACSL annotations, 15 `requires/ensures/assigns`
  clauses, for Frama-C WP.
- **FROST (Ed25519):** `src/frost_ed25519.c` (52) is a **stub**. Every function returns
  `UNSUPPORTED`, except that `destroy_round1` zeroes its state.
- **Nullifier:** `src/nullifier.c` (20) computes `HMAC-SHA256(key = 32-byte seed, msg = context)`
  (`:16`). There is also a handle-based variant in `privkey.c:219-221`.
- **RNG:** `src/rng_mix.c` (53) reads `/dev/urandom` (Windows: `BCryptGenRandom`). Despite the header
  comment, it does no mixing (`foretias_core.h:431-433`). Key generation elsewhere uses libsodium
  `randombytes_buf`, and liboqs uses its own RNG.
- **memzero:** `src/memzero.c` (4) wraps `sodium_memzero`.
- **Private-key containment, KEK:** `src/privkey.c` (306).
  - Holds a process-global 32-byte KEK in file-scope static memory (`:17-18`), generated at
    `foretias_privkey_init` (`:67-72`).
  - Encrypts with libsodium **`crypto_secretbox_easy`**, which is **XSalsa20-Poly1305**
    (`crypto_secretbox.h` → `crypto_secretbox_xsalsa20poly1305`), not ChaCha20-Poly1305 as the comments
    and `SAFETY.md` say. See OC-10.
  - Nonce = first 24 bytes of `SHA-256(key_gen_counter)` (`:25-30`), with a non-atomic `static uint64_t`
    counter (`:22`).
  - Opaque `ForetiasPrivKey` handle (`:57-62`) with Ed25519 sign, public key, nullifier, seed export
    (`get_seed`) and seal-key derivation by HKDF-SHA256 (`:243-256`; salt = 32 zero bytes, info =
    `"foretias-calendar-seal-v1"` from `software.rs:26`).
  - Generic `foretias_privkey_encrypt/decrypt` (`:275-306`), used by the PQC and TBID code.
- **SPHINCS+:** `src/signing_sphincs.c` (161) wraps liboqs `OQS_SIG_sphincs_sha2_128s_simple_*` and
  `OQS_SIG_sphincs_sha2_256f_simple_*`. These are **round-3 SPHINCS+**, not FIPS 205 SLH-DSA. Secrets
  are returned KEK-encrypted.
- **Dilithium3:** `src/signing_dilithium.c` (82) wraps liboqs `OQS_SIG_dilithium_3_*`. This is
  **round-3 CRYSTALS-Dilithium**, not FIPS 204 ML-DSA-65. Secrets are KEK-encrypted.
- **ML-KEM-768:** `src/kem_mlkem.c` (69) wraps liboqs `OQS_KEM_ml_kem_768_*`. The secret key is
  returned **in plaintext** to Rust (`crypto_server/kem_mlkem.rs:11`).
- **TBID V1 combiner:** `src/signing_tbid.c` (146) implements Ed25519 + SPHINCS+-SHA2-256f-simple:
  - pub = 32 + 64 = 96 B; secret = 240 B KEK-encrypted; sig = 64 + 49,856 = 49,920 B
    (`foretias_core.h:83-92`).
  - Verify requires both signatures (`:107-139`).
  - The Rust docs and types call the PQ half "SLH-DSA" (`foretias/types.rs:12,60,96`), but the bytes
    are round-3 SPHINCS+ (OC-2).
- **Platform header:** `src/platform.h` (31) holds includes and static asserts.
- **Orphan:** `p2p/core-engine/src/core/algorithms.c` (120) and `algorithms.h` (11) appear in neither
  `build.rs:82-103` nor `CMakeLists.txt:31-51`. They are dead code, yet they are the only definition of
  `foretias_sig_algorithm_id` and the other functions that the header declares at
  `foretias_core.h:165-169`.
- **C tests:** `p2p/core/tests/` holds 15 `test_*.c` files plus `test_all.c` and `test_runner.h`
  (~1,300 lines), wired as one ctest target (`tests/CMakeLists.txt:24-29`).
  - CMake does **not** compile `signing_tbid.c` (`CMakeLists.txt:31-51`), so ctest cannot cover TBID.
  - The cc build (`build.rs:116-128`) omits `-Werror`, while CMake uses it (`CMakeLists.txt:9`). Two
    divergent C builds exist.

### 3.2 Build machinery to retire

- `p2p/core-engine/build.rs` (271 lines):
  - Clones liboqs over the network if it is missing (`:15-29`).
  - Configures and builds liboqs with cmake through `sh -c` (`:33-75`).
  - Compiles 20 C files with `cc` (`:82-132`).
  - Links `sodium` and `crypto` (`:133-134`).
  - Runs `bindgen` with `.no_debug(...)` for six secret structs (`:136-152`).
  - Performs no-op self-renames (`:163-185`), rewrites `link_name` line by line (`:187-243`), and strips
    Copy/Clone from `ForetiasPrivKey32` by string replace. That strip now fails closed if rustfmt
    layout is absent (`:245-257`).
  - Writes the result into `src/core/bindings.rs` (`:268-270`).
- `p2p/core-engine/Cargo.toml`: `[build-dependencies] cc = "1.0"`, `bindgen = "0.70"`, and
  `crate-type = ["rlib", "staticlib"]`. The `staticlib` output exists for removed bindings; reassess it.
- `p2p/core-engine/src/core/bindings.rs`: 747 lines, committed **and** regenerated.
- `p2p/core-engine/deps/liboqs`: gitlink at `21b3f8b…` with no `.gitmodules`.
- `p2p/core/CMakeLists.txt`, `p2p/core/tests/CMakeLists.txt`, and `p2p/core/Makefile`. The Makefile
  includes the `frama-c-merkle` target (`Makefile:43-52`).
- The CI apt line in every workflow (§2.1) and the AGENTS.md "Build C11 dependencies" steps.
- Slot environment script `~/.local/foretias-env.sh`. This is not in the repo, but slot setup docs
  reference the pattern.

### 3.3 Rust code crossing the FFI

`unsafe` blocks, `unsafe fn` and `unsafe impl` counted per file (production code):

- `core-engine/src/core/hashing.rs`: 10
- `core-engine/src/core/identity.rs`: 17, including `unsafe impl Send/Sync for PrivKeyHandle` at
  `:21-22`
- `core-engine/src/core/merkle.rs`: 8
- `core-engine/src/core/rng.rs`: 2
- `core-engine/src/core/signing.rs`: 3
- `core-engine/src/crypto_server/kem_mlkem.rs`: 10
- `core-engine/src/crypto_server/signing_dilithium.rs`: 9
- `core-engine/src/crypto_server/signing_sphincs.rs`: 9
- `core-engine/src/crypto_server/signing_tbid.rs`: 11
- `core-engine/src/noise.rs`: 11
- **Total: 90 in production code**, plus 7 in `core-engine/tests/privkey_encrypt_decrypt.rs`.

Module-level `#[expect(unsafe_code, reason = "safe FFI wrapper over the C11 core")]` appears at:

- `core/mod.rs:11-19`: hashing, identity, merkle, rng, signing
- `crypto_server/mod.rs:278-284`: kem_mlkem, signing_dilithium, signing_sphincs, signing_tbid
- `lib.rs:16`: noise
- the test file

The workspace lint is `unsafe_code = "warn"` (`p2p/Cargo.toml:8-9`).

Files that import `bindings::` or bindgen types:

- 15 in `core-engine/src`
- `foretias-server/src/communerd/mod.rs`
- `foretias-server/src/communerd/p2p/tbid_handshake.rs`

Bindgen types used as **domain types** (references outside `bindings.rs`):

- `ForetiasHash32`: 31
- `ForetiasPubKey32`: 23
- `ForetiasSig64`: 15
- `ForetiasPeerID`: 4
- `ForetiasPubKey33`: 4
- `ForetiasPrivKey32`: 3

These appear in the `CryptoServer` trait signatures (`crypto_server/mod.rs:122-219`). They must become
native Rust types with identical encodings before any primitive swap (Plan Phase 1).

Noise callers: `core-engine/src/noise.rs` (`NoiseSession`) is used by `foretias-client/src/noise_ptp.rs`,
`foretias-server/src/server/mod.rs` and `foretias-server/src/communerd/json_rpc_transport.rs`. This is the
"Noise_XX TCP (custom)" fallback transport (`COMMUNERD_LIBP2P_DIRECT_SPEC.md:18`).

### 3.4 Pure-Rust crypto already in the tree, and duplication

- `ed25519-dalek 2` (lock: 2.2.0) is used by `snapshot_signature.rs:38,95` with Argon2id-derived seeds.
  The C path also does Ed25519, so **Ed25519 is implemented twice**.
- `chacha20poly1305 0.10` provides the calendar seal/unseal (`software.rs:5-7,293,307`). The C path
  does IETF ChaCha20-Poly1305 inside Noise and XSalsa20-Poly1305 for the KEK.
- `argon2 0.5` (snapshot signing keys).
- `zeroize 1`, used with `Zeroizing` throughout.
- `sha2 0.10` is declared in `core-engine/Cargo.toml` but has **no `use` in any `.rs` file**: an unused
  dependency today, and a ready-made replacement tomorrow.
- `rand_core 0.6`.
- Transitively through libp2p: `curve25519-dalek 4.1.3`, `x25519-dalek 2.0.1`, `hmac 0.12.1`,
  `hkdf 0.12.4`, `snow 0.9.7`, `getrandom 0.2/0.3/0.4` and `rand_core 0.6/0.9/0.10`.
- `libp2p-noise` (Rust) already encrypts every libp2p connection. Its "C11 deviation" is documented in
  `COMMUNERD_LIBP2P_DIRECT_SPEC.md:29`. **The project therefore already runs two Noise_XX
  implementations**: custom C and libp2p's snow.
- The `SoftwareCryptoServer` (`crypto_server/software.rs`, feature `software-crypto`, the default) is
  named "software" but routes through C for everything except sealing.
- Duplication that Redundancy Elimination should remove first: the `ForetiasCurve` dual definition, the
  `PublicKeyBytes` dual definition (`REDUNDANCY_ELIMINATION_SPEC.md:48`), the
  `SoftwareCryptoServer::generate/from_seed` duplication (C5), and the TBID secret reconstruction
  (C11).

### 3.5 Tests and CI gates tied to C

- **`core-engine/tests/secret_no_debug.rs`:** `assert_not_impl_any!` on bindgen structs
  (`ForetiasPrivKey32`, `ForetiasSecretKeyVar`, `ForetiasKemSecretKey`, `ForetiasTbidV1SecretKey`,
  `ForetiasNoiseState`, `ForetiasFrostRound1`) and `NoiseSession: !Send`. It goes **vacuous or
  non-compiling** once the bindgen types are retired. Replace it with assertions on the new Rust secret
  types.
- **`core-engine/tests/privkey_encrypt_decrypt.rs`:** raw FFI test of the KEK path.
- **`core-engine/tests/heap_scan_post_tick.rs`:** a **no-op scaffold** (`:6-17`). REQ-Z8.3 is not
  actually tested today.
- **`.github/workflows/secret-discipline.yml:53-55`:** HR-4 `memcmp` grep over `p2p/core/src/*.c` with
  `2>/dev/null`. It **passes silently** once the directory is gone, so it needs a Rust replacement
  (e.g. a clippy `disallowed-methods` or `disallowed-types` rule on secret-typed `==`, or `subtle`
  enforcement).
- **ctest** `foretias_core_tests`. The C KATs and edge tests in it, for example
  `test_merkle_range.c` and `test_pqc_bounds.c`, must be ported as Rust tests **before** deletion.

### 3.6 Findings observed during inventory (to verify; not yet triaged)

- **F1. Out-of-bounds read in Noise static-key derivation.**
  - `noise_xx.c:178-181` and `:252-254` pass the 28-byte string literal
    `"Noise_XX_static_key_ed25519"` (27 chars + NUL) as the **key** argument of
    `crypto_auth_hmacsha256`.
  - That argument is a fixed `crypto_auth_hmacsha256_KEYBYTES = 32` bytes (libsodium
    `crypto_auth_hmacsha256.h:19`), so 4 bytes beyond the literal are read.
  - The result is undefined behaviour, and the derived X25519 static key depends on adjacent `.rodata`,
    so it may differ between compilers and builds.
  - **A Rust port cannot and must not reproduce this byte for byte.** See OC-6.
- **F2. Pinned remote static is overwritten, not compared.** `noise_xx.c:207,283` stores the caller's
  `their_static_pub` into `state->remote_static`, and `:403,622` overwrite it with the static received in
  the handshake. There is no equality check. Verify whether TBID/peer binding is checked at a higher
  layer (OC-7).
- **F3. Unchecked upper length in TBID verify (C).** `signing_tbid.c:116-135` checks only
  `sig->len < FORETIAS_TBID_V1_SIG_BYTES`, then copies `sig->len - 64` bytes out of a buffer of exactly
  49,920 bytes. That is an over-read if `len` is larger.
- **F4. Remote-input panic in the Rust TBID verify wrapper.**
  - `crypto_server/signing_tbid.rs:108-131` (`tbid_verify`) checks only `sig.len() < 49920`, then
    indexes `sig_struct.bytes[..sig.len()]` (`:131`) on a 49,920-byte array. An over-long signature
    **panics**.
  - The SPHINCS+/Dilithium verify wrappers (`signing_sphincs.rs:68,71`, `signing_dilithium.rs:60,63`)
    likewise index fixed arrays with caller lengths.
  - Reachability from the wire is to be verified. `rust_instructions.md` "Panics & assertions" forbids
    this. Add a regression test now, independent of this Major (OC-26).
- **F5. Non-atomic KEK nonce counter.**
  - `privkey.c:22` `static uint64_t key_gen_counter` is incremented without synchronisation (`:103,140,283`).
  - Meanwhile `PrivKeyHandle` is `Send + Sync` (`identity.rs:21-22`), and the PQC/TBID keygen paths
    call `foretias_privkey_encrypt` from arbitrary threads.
  - A data race here can produce **nonce reuse under the KEK**. Verify, and note that the Rust
    replacement fixes it with an atomic or a mutex (OC-12).
- **F6. Documentation drift.**
  - `SAFETY.md` Level 1 and HOW_SECRET HR-1 say ChaCha20-Poly1305 for the KEK, but the code uses
    XSalsa20-Poly1305.
  - HOW_SECRET §1.2 describes "rts" KEK obfuscation, which has zero occurrences in `privkey.c`.
  - The `foretias_privkey_ed25519_from_seed` doc says the caller's seed is zeroed
    (`foretias_core.h:468-469`), but `privkey.c:121-157` does not do this. That is correct, since Rust
    passes `&[u8;32]`, but the doc is wrong.
  - `rng_mix.c` claims mixing it does not do.
  - AGENTS.md claims "15 .c files, 14 test files"; there are 20 and 15 + runner.
  - `FORETIAS_3` lists Dilithium3 signature as 3,309 B, which is the ML-DSA-65 size. liboqs round-3
    `dilithium_3` is 3,293 B (sk 4,000, pk 1,952), per the built liboqs header
    `deps/liboqs/build/include/oqs/sig_dilithium.h:22-24`.
  - Several HOW_SECRET REQ-Z statuses are stale. PQC secrets are already KEK-encrypted, and REQ-Z4.3
    (bounded retention) is implemented at `chronomatter/mod.rs:181-186`.
  - `foretias_core.h:54` calls SPHINCS+-128s the "Default PQ signing" algorithm, but the default stamp
    algorithm is Ed25519 (`config/chronomatter.rs:55-57`, `config/node.rs:95-96`,
    `software.rs:174-176`). PQ stamping is opt-in through configuration.
- **F7. The secret boundary is already porous.**
  - The calendar seal key lives in Rust as plaintext `Zeroizing<[u8;32]>` (`software.rs:40`;
    REQ-Z2.2A open).
  - The ML-KEM secret key is plaintext in Rust (`kem_mlkem.rs:11`).
  - `foretias_privkey_ed25519_get_seed` is exported through bindgen (`bindings.rs:667`).
  - `TimeFamilyServer::noise_static_priv` holds a plaintext copy of an Ed25519 seed as
    `Zeroizing<[u8; 32]>` (`foretias-server/src/server/mod.rs:57,102,137`). The REQ-Z4.1 interim is
    done; REQ-Z4.1A, a handle, is open.
  - Treat these as the real baseline, so the migration is measured against reality rather than against
    `SAFETY.md`'s ideal.
- **F8. Startup cost.** `SoftwareCryptoServer::generate` and `from_seed` generate SPHINCS+-128s,
  Dilithium3, SPHINCS+-256f and ML-KEM-768 keypairs on every construction (`software.rs:58-80`,
  `:120-140`), whether or not they are used.
- **F9. The liboqs build flags are not liboqs options.**
  - `build.rs:35-37` passes `-Doqs_enable_open_ssl=OFF -Denable_test=OFF -Denable_benchmark=OFF
    -Denable_samples=OFF -DENABLE_EXPERIMENTAL=OFF`.
  - In the slot's `deps/liboqs/build/CMakeCache.txt`, these appear as `UNINITIALIZED`, i.e. variables no
    liboqs CMake code reads.
  - The real options are `OQS_USE_OPENSSL`, `OQS_BUILD_ONLY_LIB` and `OQS_DIST_BUILD`
    (`CMakeLists.txt:23-24`, `.CMake/alg_support.cmake:57-71`).
  - Consequences:
    - liboqs is built **with OpenSSL** (`OQS_USE_OPENSSL:BOOL=ON`; `oqsconfig.h:36,38` define
      `OQS_USE_OPENSSL` and `OQS_USE_SHA2_OPENSSL`).
    - liboqs **test and example binaries are built** on every clean build (`build/tests/test_sig`,
      `kat_sig`, …), which inflates build time.
    - Every algorithm is compiled in.
  - A cheap interim build-time win, independent of this Major, is `-DOQS_BUILD_ONLY_LIB=ON
    -DOQS_MINIMAL_BUILD=…`. The exact flag names are to be checked against liboqs 0.13 `CONFIGURE.md`.

---

## 4. Primitive-by-Primitive Replacement Matrix

Crate facts below come from a 2026-12-15 web/crates.io/RustSec survey. Items marked **UNVERIFIED** need
confirmation before use. "Audit" means a published third-party audit named by the project itself.

### 4.1 SHA-256 (hashing, PeerID, Merkle, nullifier/HKDF inner hash)

- **Candidate:** `sha2` (RustCrypto).
  - Latest 0.11.3 (2026-11); the tree currently pins 0.10. MIT/Apache.
  - Pure Rust, `no_std`. No audit claimed.
  - Old RUSTSEC-2021-0100 affected 0.9.7 only.
- **Constant time:** not relevant (public data).
- **Compatibility:** standard FIPS 180-4, so byte-exact. Verify with NIST CAVP vectors plus a
  differential test against the C path.
- **Risk:** lowest.

### 4.2 HMAC-SHA256 / HKDF-SHA256 (nullifier, seal-key derivation, Noise HKDF)

- **Candidates:** `hmac` 0.13 and `hkdf` 0.13 (RustCrypto; the tree has 0.12 transitively).
- **Compatibility:**
  - The nullifier (`nullifier.c:16`) is plain HMAC(key = seed, msg = context).
  - The seal key (`privkey.c:243-256`) is RFC 5869 HKDF with a 32-zero salt and single-block expand.
    The `hkdf` crate reproduces it exactly. Require RFC 5869 vectors plus a differential test.
  - The Noise static-key derivation is not reproducible (F1).

### 4.3 Ed25519 (tick keys, TBID classical half, DHT records, probity reports, handshakes)

- **Candidate:** `ed25519-dalek`, already in the tree at 2.2.0; latest 3.0.0 (2026-07). BSD-3,
  `no_std`. Constant-time signing per its README; zeroize on drop.
  - RUSTSEC-2022-0093 is fixed in ≥ 2.
  - `curve25519-dalek` latest 5.1.0:
    - RUSTSEC-2024-0344 (timing) is fixed at ≥ 4.1.3.
    - RUSTSEC-2026-0620 (AVX-512 backend miscomputes scalar multiplication, 1.1.0–5.0.0) is fixed in
      5.1.0. **The tree is on 4.1.3.** Evaluate exposure; the AVX-512 backend may need an opt-in.
      UNVERIFIED.
  - Verus verification covers part of curve25519-dalek 4.1.3. A Quarkslab 2019 audit is often cited
    but UNVERIFIED from the README.
- **Compatibility:**
  - Signing is deterministic per RFC 8032, so signatures should match libsodium byte for byte.
  - **Verification acceptance differs at the edges.** libsodium rejects small-order public keys and
    non-canonical encodings in specific ways, while ed25519-dalek has both `verify` (cofactorless,
    permissive) and `verify_strict`.
  - Divergent acceptance between peers on DHT records, probity reports or ticks is a consensus split.
  - Require a differential test on edge vectors (e.g. the "Taming the many EdDSAs" vectors), and pick
    the dalek verify mode that matches libsodium's accept set, or document the deliberate change.
    UNVERIFIED which mode matches; experiment in Plan Phase 4.

### 4.4 X25519 + ChaCha20-Poly1305 + HKDF inside Noise_XX (custom PtP fallback transport)

- **Candidate A: `snow`.**
  - Latest 0.10.3; the tree has 0.9.7 through libp2p. Apache/MIT.
  - Its default resolver is pure Rust; `ring` is optional.
  - Audited by Trail of Bits in March 2024 (minor findings).
  - RUSTSEC-2024-0011 is fixed in ≥ 0.9.5. RUSTSEC-2026-0626 (failed-handshake state enabling DoS or a
    possible key leak) is fixed in ≥ 0.10.2 / ^0.9.7.
- **Candidate B: `clatter` 2.3.0.** MIT, pure Rust, adds hybrid PQ Noise. Its README states no formal
  audit.
- **Candidate C: a direct port of `noise_xx.c`** onto `x25519-dalek`, `chacha20poly1305` and `hkdf`.
  This is not recommended; rust_instructions says "never invent cryptographic protocols".
- **Compatibility:**
  - Whether the C implementation interoperates with `snow` for `Noise_XX_25519_ChaChaPoly_SHA256` is
    **unknown**; it is the first experiment of Plan Phase 5.
  - The custom Ed25519→X25519 static derivation (F1) is outside Noise and is broken. The replacement
    should either derive X25519 from the Ed25519 key by the standard birational map, or generate an
    independent per-run static key. Because XX transmits statics in the handshake, a changed derivation
    breaks only peers that pin the static.
- **Alternative to consider:** retire the custom Noise transport entirely in favour of the libp2p
  request_response path, which COMMUNERD_LIBP2P_DIRECT already prefers (OC-8).

### 4.5 Merkle (inclusion and range proofs)

- **Candidate:** keep Foretias's own algorithm and port `merkle.c` (343 lines) to safe Rust on `sha2`.
  `rs_merkle` 1.5.0 is unaudited and does not match the leaf/node layout.
- **Compatibility:** roots must be **byte-exact**: leaf `0x00‖data`, node with no prefix, and the
  odd-node handling exactly as `merkle.c`. Roots and proofs are persisted in calendars and exchanged on
  the wire. Require golden vectors from the C implementation, a differential property test over random
  trees, and a port of `test_merkle.c` / `test_merkle_range.c`.
- **Verification:** port the ACSL memory-safety properties to Kani harnesses (bounds, no panics for
  `n ≤ 2^32`) and keep the "root purity" property as a property test (§6.4).

### 4.6 RNG

- **Candidate:** `getrandom` (0.4.4 latest; several versions are already in the tree) through
  `rand_core::OsRng`.
- **Compatibility:** not applicable (non-deterministic).
- **Notes:**
  - Unify all key generation on one OS-RNG path. Today there are three: `/dev/urandom` in `rng_mix.c`,
    `randombytes_buf`, and liboqs's RNG.
  - Keep the `RngOps` trait so tests can inject a deterministic RNG.
  - On wasm, getrandom needs the `wasm_js` feature, enabled in binaries only.

### 4.7 Secure zeroing

- **Candidate:** `zeroize` 1.9.x (already in the tree), with `Zeroizing<T>` and `ZeroizeOnDrop`.
- **Caveat:** zeroing is best effort. Moves and stack copies are not covered, so §6 adds discipline:
  boxing secrets, avoiding moves, and a heap-scan test.

### 4.8 KEK in-memory encryption (replaces `privkey.c`)

- **Candidates:**
  - `chacha20poly1305` (`XChaCha20Poly1305`, already in the tree family; NCC 2020 audit of an earlier
    version, exact version UNVERIFIED).
  - The `crypto_secretbox` / `xsalsa20poly1305` crates (RustCrypto), if byte-compatibility with
    libsodium secretbox were needed.
- **Compatibility:** **not required.** The KEK is random per process (`privkey.c:67-72`). By invariant
  0.3 of `FORETIAS_0_OVERVIEW.md`, private keys are never persisted. `TbidSecret` derives no
  `Serialize` (`foretias/types.rs:91-100`), and no code writes KEK-encrypted blobs to disk.
  The task's "KEK-encrypted key files" therefore have no on-disk instance today (verify again in Phase
  0). Choose the cipher on merit; XChaCha20-Poly1305 is recommended.
- **Required fix:** an atomic or lock-protected nonce counter, or random 24-byte nonces (F5).

### 4.9 SPHINCS+ / SLH-DSA (TBID V1 PQ half; optional stamping algorithm)

- **What the code uses:** round-3 `SPHINCS+-SHA2-256f-simple` (TBID) and `SPHINCS+-SHA2-128s-simple`
  (optional stamping, selectable through `sign_with`, `software.rs` match arms at `:188,:202`), both from
  liboqs 0.13.0.
- **Candidates (FIPS 205 SLH-DSA only):**
  - `slh-dsa` (RustCrypto) 0.2.0. Unaudited, pre-1.0.
  - `fips205` (integritychain) 0.5.0. `no_std`, no heap, no unsafe; explicit constant-time claims with
    dudect tests; unaudited.
- **Compatibility:** **SPHINCS+ round 3.x ≠ SLH-DSA (FIPS 205) byte for byte.** Quarkslab
  crypto-condor docs confirm this. Changes listed from memory (UNVERIFIED in detail) include:
  - H_msg/MGF1 input changes for the SHA2 variants;
  - FORS index bit order;
  - the context-string prefix for pure SLH-DSA.

  Key and signature **sizes are identical** (pk 64, sk 128, sig 49,856 for 256f), so length checks will
  not catch the mismatch.
  - No maintained, permissively licensed pure-Rust round-3 SPHINCS+ was found.
    `pqc_sphincsplus` 0.2.0 (2023) is stale and its repository may be gone.
- **Consequence:** switching the TBID PQ half changes TBID V1 semantics. Proposed: a **new
  `tb_version` (2)** = Ed25519 + SLH-DSA-SHA2-256f (FIPS 205, empty context) with honest algorithm IDs.
  `tb_version` 1 is then either verified by a retained legacy verifier or declared unverifiable (OC-1,
  OC-3). Note that `Unprocessed<ChrononRecord>::verify` already returns `NotYetImplemented` for
  `tb_version >= 1` (AGENTS.md "Known Limitations"), so no v1 PQ verification happens today.

### 4.10 Dilithium3 / ML-DSA-65 (optional stamping algorithm)

- **What the code uses:** round-3 `dilithium_3` from liboqs 0.13.0. liboqs removed Dilithium after
  0.14.0 (per the research survey), so the current dependency is on a frozen, superseded scheme.
- **Candidates (FIPS 204 ML-DSA only):**
  - `ml-dsa` (RustCrypto) 0.1.3. Unaudited; RUSTSEC-2025-0144 timing issue fixed.
  - `fips204` 0.5.1. Unaudited; RUSTSEC-2026-0682 fixed in 0.5.1.
  - `libcrux-ml-dsa` 0.0.13. Arithmetic verified with hax/F*, but 0.0.x with several 2026 advisories.
  - `crystals-dilithium` 2.0.0 has round-3 support, but it is GPL-3.0-only (licence conflict to check
    against `LICENSE`) and its round-3 revision is UNVERIFIED.
- **Compatibility:** **Dilithium3 ≠ ML-DSA-65.** NIST's FIPS 204 presentation confirms that tr and c̃
  changed length and that SampleInBall changed. Sizes differ: round-3 sk 4000 / sig 3293 (confirmed from
  the liboqs header, F6) vs ML-DSA-65 sk 4032 / sig 3309 (FIPS 204, per the survey). The public key
  stays at 1952.
- **Proposed:** drop Dilithium3 as a selectable algorithm, or replace it by `ML-DSA-65` under a **new
  algorithm ID string** (never reuse `"Dilithium3"`). Decision D4.

### 4.11 ML-KEM-768 (optional KEM)

- **Candidates:**
  - `ml-kem` (RustCrypto) 0.3.8. Unaudited.
  - `fips203` 0.5.0.
  - `libcrux-ml-kem`. Verified arithmetic, pre-1.0.
- **Compatibility:** liboqs 0.13 `ml_kem_768` is expected to be FIPS 203 final, and so interoperable.
  This is **UNVERIFIED** and is a Phase 6 differential experiment. KEM material is ephemeral per
  session, so the only constraint is mixed-version sessions.
- **Usage check needed:** confirm whether ML-KEM is used on any live path, or only generated at startup
  (F8). If unused, consider dropping it.

### 4.12 Stubs: P-256, BLAKE3, FROST

These are not ports; each is **implement or drop** (D5).

- **P-256:** the `p256` crate is 0.14.0 and never independently audited. Its README reportedly carries a
  "December 2026 security notice" advising against P-256 for new applications. That notice is
  UNVERIFIED by me; a human should read it. Recommendation: drop the P-256 API surface
  (`ForetiasCurve::P256`, `verify_p256`, `ecdh_p256`, `ForetiasPubKey33`).
- **BLAKE3:** the `blake3` crate is not pure Rust by default; it builds assembly or C SIMD (Tier B
  concern). Recommendation: drop it until a consumer exists.
- **FROST:** `frost-ed25519` / `frost-core` 3.0.0 (Zcash Foundation). NCC audited v0.6.0 in 2023; 3.0
  is far past the audited version. RFC 9591 conformance is UNVERIFIED. Recommendation: drop the stub
  API and the `frost_shares` map now. Specify FROST anew if and when epoch committees need it.

### 4.13 Legacy MD5 / SHA-1

- **Candidates:** `md-5` and `sha1` (RustCrypto), or **drop** (recommended). There are no production
  callers outside the trait impl (§3.1). Dropping them retires the C core's direct OpenSSL use. OpenSSL
  as a whole goes only when liboqs goes (F9, Phase 6), unless liboqs is first rebuilt with
  `OQS_USE_OPENSSL=OFF`.

---

## 5. Compatibility Constraints (critical)

Before any primitive switch, establish what must stay byte-exact. The baseline question is OC-1:
**are there any deployed peers, or any persisted `tb_version` 1 calendars or foretis records, whose
validity must survive?** Its answer decides between "byte-exact" and "version bump" for every item
below. Do not assume either.

- **Signatures over ticks, foretis and stamps (Ed25519):** must stay byte-exact. Deterministic RFC 8032
  should give exactly this; verify by differential test. Verification acceptance must match (§4.3).
- **TBID derivation and encoding:** the TBID is the raw 96 bytes `Ed25519_pk ‖ PQ_pk`
  (`types.rs:12-17`), and `PeerID = SHA-256(ed25519_pk)` (`identity_ed25519.c:34`). Derivation is
  trivially portable. **The meaning of the PQ half changes** if SLH-DSA replaces SPHINCS+, even though
  the length is the same, so a `tb_version` bump is required (§4.9).
- **TBID combined signature:** the 64 + 49,856 byte layout can be kept, but the PQ bytes change
  semantics.
- **Algorithm ID strings on the wire and disk:** `"SPHINCS+-SHA2-256f-simple"` (e.g.
  `encoding_tests.rs:649`), `"SPHINCS+-SHA2-128s-simple"`, `"Dilithium3"` and `"ML-KEM-768"`
  (`foretias_core.h:66-71`). New algorithms get **new IDs**, and old IDs keep their old meaning.
- **Merkle roots and proofs:** byte-exact (§4.5).
- **Nullifiers:** byte-exact HMAC (§4.2), if nullifiers are persisted or compared across peers. Verify
  whether they are.
- **Calendar seal (encrypted JSONL):**
  - The seal key is `HKDF(seed, "foretias-calendar-seal-v1")`. The cipher is already Rust
    `chacha20poly1305`.
  - The seed is ephemeral per run, so blocks are readable only by the producing process or a
    `from_seed` reconstruction.
  - Keep the HKDF byte-exact anyway: it is cheap, and `from_seed` exists.
- **Snapshot signatures:** already pure Rust (ed25519-dalek + Argon2), so unaffected. Insta snapshots
  that embed algorithm names or sizes need **human approval** if changed; agents never auto-accept them.
- **DHT records (`PeerRegistrationRecord`) and probity reports:** Ed25519 over `canonical_payload()`.
  Byte-exact signing; acceptance must match.
- **Noise transcripts with existing peers:** if the custom C Noise interoperates with snow, a mixed C/Rust
  rollout is possible. If not, the PtP fallback transport needs a protocol version or a flag day. The
  custom static-key derivation is not reproducible in any case (F1).
- **KEK-encrypted blobs:** no on-disk instance exists (§4.8), so there is no compatibility constraint.
- **In-memory secret layout (240-byte `TbidSecret`, `encrypted||nonce` `SignatureBytes`):** internal
  only, so it is free to change. It is a candidate for replacing `SignatureBytes`-as-secret with a typed
  secret handle.

**Required test evidence before switching any byte-exact primitive:**

1. **Published KATs:** NIST CAVP (SHA-256, HMAC), RFC 5869 (HKDF), RFC 8032 + edge vectors (Ed25519),
   FIPS 203/204/205 ACVP vectors for whatever replaces ML-KEM, ML-DSA and SLH-DSA, and the Noise test
   vectors (cacophony / snow vectors).
2. **Golden vectors captured from the C implementation** while it still exists: deterministic inputs to
   outputs, committed as fixtures, so tests stay meaningful after the C is gone.
3. **Differential tests:** C and Rust side by side over random inputs (property tests), run under the
   `crypto-differential` feature (§7.3).
4. **Cross-implementation interop:** a Rust-signed artifact verified by C and the reverse; a Rust↔C
   Noise handshake; a mixed-version Toppoli run.
5. **Explicit experiments, not assumptions:**
   - Does RustCrypto `slh-dsa` or `fips205` verify a liboqs-0.13 SPHINCS+-256f signature? Expected
     answer: no.
   - Does `ml-kem` decapsulate liboqs-0.13 ciphertexts? Expected answer: yes. UNVERIFIED.

---

## 6. Security-Property Preservation

### 6.1 What the C layer currently provides (honest baseline)

- **KEK hiding.** The KEK sits in a file-scope static in one translation unit (`privkey.c:17`).
  - It is **not** obfuscated; "rts" is absent (F6).
  - It is **not** `mlock`ed (REQ-Z0.3 deferred).
  - The nonce counter is racy (F5).
- **Opaque handle.** `PrivKeyHandle(ManuallyDrop<NonNull<ForetiasPrivKey>>)` (`identity.rs:15`) has no
  Deref, Debug, Clone or Copy. However, `get_seed` exists in the FFI surface (F7).
- **Decrypt-use-zero.** Every C signing path decrypts into a stack buffer and `sodium_memzero`s it
  (e.g. `signing_tbid.c:70-95`).
- **HR-3 through bindgen `.no_debug`** plus the Copy-strip post-processing (`build.rs:144-149,245-257`).
- **Gaps already present (F7):** plaintext seal key and ML-KEM secret in Rust; `SignatureBytes` derives
  `Serialize` and is used to carry encrypted secrets (`types.rs:158`).

### 6.2 What changes in an all-Rust world

`SAFETY.md` Level 1 "No Linguistic or Programmatic Access: … the KEK lives only in C … the higher
language never sees raw bytes" **cannot survive as written**. With one language, "linguistic" separation
must be re-argued as **module/crate privacy**. The proposal, which needs human approval (D6):

- A dedicated crate or module **`foretias-secrets`** is the only code that ever holds plaintext secret
  bytes. It owns:
  - the process KEK (`static` inside a private module, initialised once, behind `OnceLock`);
  - the nonce counter (`AtomicU64`) or random XChaCha nonces;
  - the opaque handle types (`PrivKeyHandle`, `TbidSecretHandle`, `PqSecretHandle`, `NoiseStaticHandle`).
- Handles have private fields and implement no Deref, Debug, Clone, Copy, Serialize or Display. They
  are `!Unpin` if useful. `ZeroizeOnDrop` applies to every plaintext transient.
- The public API takes `&Handle` and returns public outputs only: signatures, public keys, derived
  public values. **No `get_seed` / export function.** The current `foretias_privkey_ed25519_get_seed`
  has no counterpart.
- Decrypt-use-zero is kept: decrypt into `Zeroizing<Box<[u8; N]>>` (heap, no move copies), use it,
  then drop.
- The crate is `#![forbid(unsafe_code)]`, except possibly a tiny `mlock` shim (OC-14).
- Compile-time enforcement through `static_assertions::assert_not_impl_any!` and `trybuild` compile-fail
  tests (`format!("{:?}", handle)` must not compile; REQ-Z8.4).

### 6.3 Memory hardening options (OC-14)

Each option below is listed with its trade-off.

- **`zeroize` only (current Rust practice):** best effort; does not cover swap or core dumps.
- **`mlock`/`madvise(MADV_DONTDUMP)` on the KEK and handle arena:** needs `libc` plus `unsafe`, or the
  `region` crate (4.0.2, cross-platform) / `memsec` (0.7.0, stale since 2024-06). The `secrets` crate
  wraps libsodium `sodium_malloc` (guard pages), so it is **not** pure Rust.
- **Guard pages:** only through `unsafe` mmap or a non-pure-Rust crate. Likely out of scope for Tier A.
- **Process-level:** `prctl(PR_SET_DUMPABLE, 0)` and `RLIMIT_CORE = 0` at startup. Cheap, and
  independent of language.

### 6.4 "Verified C11 core": what is actually lost, and what replaces it

- **Today's verification:**
  - ACSL contracts in `merkle.c` (15 clauses) plus a `make frama-c-merkle` target (`Makefile:43-52`).
  - **No proof artifacts are committed** (`p2p/core/proofs/` does not exist, contrary to the
    `FORETIAS_2_P2P_5_hardening.md:50` acceptance criterion), and Frama-C is not run in CI.
  - The rest of the "verified C11 core" relies on libsodium's and liboqs's own assurance.
- **What is lost:** essentially the merkle.c memory-safety proof, which Rust's safe subset provides by
  construction, and the libsodium/liboqs provenance.
- **Replacements, in order of value:**
  1. Safe Rust plus `#![forbid(unsafe_code)]`, which gives memory safety by construction.
  2. KATs, golden vectors and differential tests (§5).
  3. **Kani** harnesses for Merkle bounds and absence of panics, TBID length handling and encoding
     round-trips.
  4. `cargo-fuzz` on every decoder and verifier taking remote input (TBID verify, Merkle proof verify,
     Noise message parsing).
  5. Constant-time checks: `dudect-bencher` on Ed25519 sign, KEK decrypt and the HR-4 comparisons.
  6. Optional: prefer formally-verified crates where mature. `libcrux-*` arithmetic is verified with
     hax/F*, and curve25519-dalek's `fiat` backend is verified. Prusti and Creusot are research-grade.
  7. Miri on any remaining `unsafe` (e.g. an `mlock` shim).

### 6.5 Chronon key lifecycle (wording invariant)

- Today each chronon's Ed25519 key is held only through an opaque handle: `TickKeyPair.priv_key:
  PrivKeyHandle` (`chronomatter/mod.rs:29`). A new handle is generated per tick (`:175`).
- Retention is bounded to current + previous (`:181-186`, REQ-Z4.3): older entries are evicted with
  `keypairs.remove(0)`, which drops the handle. `PrivKeyHandle::drop` → `foretias_privkey_free` zeroes
  the ciphertext (`identity.rs:131-138`, `privkey.c:267-272`).
- When a chronon expires and its forward foretis has been produced, its handle must be dropped. The
  handle's ciphertext is zeroized and the plaintext never outlives a single signing call. The expiring
  chronon is thereby **cryptographically disabled** from making additional stamps.
- The Rust design must preserve this as a provable property: there is no API that can re-materialise a
  dropped handle, and no copy of the seed exists outside the handle. A test asserts that signing after
  disablement is unrepresentable or returns an error.
- Per AGENTS.md, describe this property only with disable/impair/incapacitate/debilitate vocabulary.

---

## 7. Migration Strategy

### 7.1 Principles

- **Dedup first.** Per the human's instruction, this Major starts only after Redundancy Elimination lands,
  and after Local Swarm Enablement (currently active) lands.
- **Tests first** for every phase: golden/KAT/differential tests land and pass against C **before** the
  Rust implementation is switched on.
- **One primitive at a time**, behind the existing seams: the safe wrappers in `core/*.rs` /
  `crypto_server/*.rs` and the `CryptoServer` sub-traits (`crypto_server/mod.rs:122-219`). Callers do not
  change.
- **Reversible until retirement.** C stays buildable until the final phase, and the default flips per
  primitive.

### 7.2 Ordering, by risk and benefit (detail in the plan)

0. **Preconditions and decisions** (D1–D9) and an inventory re-check after dedup lands.
1. **Native Rust types and golden-vector capture.** Replace bindgen domain types (`ForetiasHash32`,
   `ForetiasSig64`, `ForetiasPubKey32`, `ForetiasPeerID`, …) with Rust newtypes of identical
   serialization, and unify `ForetiasCurve`. Capture golden vectors from C. No behaviour change.
2. **Low-risk, byte-exact swaps:** SHA-256, HMAC/HKDF (nullifier, seal key), Merkle, RNG, memzero.
   Drop MD5/SHA-1, which retires the C core's direct OpenSSL use; liboqs still uses OpenSSL until
   step 6 (F9). Drop the P-256/BLAKE3/FROST stubs per D5.
3. **Secret containment in Rust** (`foretias-secrets`): KEK, handle framework, decrypt-use-zero, new
   HR-3/HR-4 gates and a real heap-scan test. **Two-KEK interim (OC-38):** every C primitive decrypts
   with the C KEK internally (`privkey.c`, `signing_*.c`, `noise_xx.c`), so a Rust KEK cannot feed C
   primitives without moving plaintext across the FFI, which is forbidden. Phase 3 therefore moves only
   secrets already held in Rust (seal key, `noise_static_priv`, ML-KEM secret). Each C-held secret
   moves into a Rust handle **in the same phase that moves its primitive**: Ed25519 handles in step 4,
   the Noise static and session in step 5, and PQ/TBID secrets in step 6. Until then, two KEKs coexist,
   each guarding only its own side's secrets.
4. **Ed25519 on ed25519-dalek** with edge-vector differential tests. This **retires libsodium signing**.
5. **Noise:** run the interop experiment, then choose snow, or retire the custom transport. This
   **retires the remaining libsodium use**.
6. **PQC:** `tb_version` 2 (Ed25519 + SLH-DSA FIPS 205), ML-KEM on a Rust crate or dropped,
   Dilithium3/SPHINCS+-128s dropped or replaced under new IDs. This **retires liboqs**.
7. **Retire C:** delete `p2p/core/`, `build.rs`, `bindings.rs`, the `deps/liboqs` gitlink and
   `algorithms.c/h`; drop `cc`/`bindgen`; clean CI apt lines; update docs; set
   `#![forbid(unsafe_code)]`.
8. **(Optional, Tier B)** eliminate `ring` from the graph and run a wasm32 verifier spike.

### 7.3 Feature flags and dual-run

- `c-core` (default during migration) keeps C linked. Per-primitive cfgs select the implementation; the
  flag is removed in Phase 7.
- `crypto-differential` is a test/CI-only feature. Each wrapped call runs both implementations and
  asserts equality on deterministic outputs (hashes, HMAC, Merkle, Ed25519 signatures) and on accept/reject
  for verifies. It must never be enabled in release builds; add a compile-time guard.
- These flags are temporary scaffolding. Each phase's exit criteria include deleting its cfg branches,
  so the codebase does not accumulate dead paths (rust_instructions "Don'ts").

### 7.4 Interaction with concurrent work

- **Redundancy Elimination** (`REDUNDANCY_ELIMINATION_SPEC/PLAN.md`; 15 open items on alpha; follow-up
  docs on branch `redundancy-docs`):
  - Must land first.
  - Its crypto-adjacent findings shrink this Major's surface: the `PublicKeyBytes`/`ForetiasCurve`
    duplicates, C5 `SoftwareCryptoServer` generate/from_seed, C11 TBID secret reconstruction, and 5B
    double crypto instantiation.
- **Calendar Refactoring / Error Architecture** (being drafted on `redundancy-docs`):
  - `CryptoError` today is shaped by C result codes (`c_result_to_error`, the `rc == -1 → Ok(false)`
    convention in the verify wrappers). The error architecture should define crypto errors
    independently of C codes.
  - The proposed `TBIDRecord` should carry `tb_version` and the algorithm ID explicitly, which this
    Major needs for the v1→v2 transition.
  - Coordinate so neither spec bakes in C-specific shapes.
- **Local Swarm Enablement** (branch `swarm-enablement`, active): touches `main.rs`, Communerd and the
  handlers, not crypto internals. The only overlap is the TBID handshake and Noise JSON-RPC transport
  (`json_rpc_transport.rs`); sequence after it.
- **HOW_SECRET_IS_SECURED_BY_SOFTWARE** spec/plan: many REQ-Z items target C (`.no_debug`, KEK
  encryption in C structs, `sodium_memzero`). They become **superseded** and must be re-expressed for
  `foretias-secrets`. Update that spec's REQ table rather than leaving contradictory open items.
- **FORETIAS_3_PQC_INTEGRATION:** §0.2 "Why liboqs in C11" becomes obsolete, and its algorithm table
  needs FIPS names, IDs and sizes.
- **FORETIAS_4_GPU_CRYPTO_ACCELERATION:** built on "C11 + CUDA" (§0.3). It conflicts with G1 (OC-24).

---

## 8. Performance, Binary Size, Compile Time

- **Compile time:** liboqs dominates today (AGENTS.md: 15–30 min single-threaded, 2–5 min parallel).
  Pure-Rust PQC crates compile in seconds to a minute. Expect a large clean-build win, and the
  `CMAKE_BUILD_PARALLEL_LEVEL` guidance becomes obsolete. Measure before and after: clean build and
  incremental `cargo check -p foretias-core`.
- **Runtime:**
  - Ed25519, SHA-256 and ChaCha20 on RustCrypto/dalek are generally comparable to libsodium; measure
    anyway.
  - PQC is the open question. liboqs ships AVX2-optimised SPHINCS+/Dilithium, while the RustCrypto
    `slh-dsa`/`ml-dsa` performance is UNVERIFIED.
  - The default stamp algorithm is Ed25519 (F6). SLH-DSA-256f signing happens once per run (genesis)
    plus TBID uses, and verification per remote
    genesis, so even a 2–5× slowdown is probably acceptable. Benchmark the
    `SoftwareCryptoServer::generate` startup path (F8), which today generates four PQC keypairs.
- **Benchmarks to add** (criterion, `benches/`): Ed25519 sign/verify, SHA-256 1 KiB/1 MiB, Merkle root of
  10^4 leaves, SLH-DSA-256f sign/verify, ML-KEM encaps/decaps, KEK seal/unseal, and the full stamp/verify
  path.
- **Binary size:** dropping liboqs (all schemes compiled in, since `build.rs` does not restrict them) should
  shrink `foretias`. Measure the stripped release size.
- **GPU spec:** see OC-24. If GPU acceleration is revived, the Rust-native options are CUDA through
  `cudarc`/`cust`, or `wgpu` compute. Either way it would be a separate, optional crate with its own unsafe
  budget, not part of `foretias-core`.

---

## 9. Open Concerns / To Think About (living list: append at the end, do not renumber)

- **OC-1. Compatibility stance (blocking, human).** Must any deployed peers, persisted `tb_version` 1
  calendars or foretis records, or stamps signed with Dilithium3/SPHINCS+ stay verifiable? The answer
  decides byte-exact vs version bump for TBID, PQC and Noise.
- **OC-2. Algorithm naming honesty.** Code and docs call the TBID PQ half "SLH-DSA" while the bytes are
  round-3 SPHINCS+ (`types.rs:12,60,96`; `signing_tbid.rs:1-10`). The wire ID string
  `"SPHINCS+-SHA2-256f-simple"` is honest. Never reuse an old ID for FIPS bytes.
- **OC-3. No pure-Rust round-3 verifier.** No maintained, permissive pure-Rust round-3 SPHINCS+/Dilithium
  exists. If v1 artifacts must stay verifiable, the options are:
  - keep liboqs for legacy verify only (violates G2);
  - port the round-3 reference verifier to Rust (inventing crypto, risky);
  - declare v1 legacy (v1 PQ verify is already `NotYetImplemented`).
- **OC-4. Unaudited PQC crates.** `ml-dsa` 0.1, `slh-dsa` 0.2 and `ml-kem` 0.3 are unaudited and
  pre-1.0. `fips20x` are unaudited but carry dudect tests. `libcrux` is verified but 0.0.x with many 2026
  advisories. Choose with criteria (audit, CT evidence, MSRV, maintenance), and pin exact versions.
- **OC-5. Ed25519 verify semantics.** libsodium vs dalek `verify`/`verify_strict` acceptance sets differ at
  the edges, and a divergence is a consensus split for DHT records, probity reports and ticks.
- **OC-6. Noise static key derived with UB (F1).** Existing C builds may derive different X25519 statics
  from the same seed. Decide on a standard derivation or an independent static, and on mixed-version
  policy.
- **OC-7. Remote static not compared (F2).** Confirm where the peer static or TBID binding is
  authenticated for the PtP fallback transport. The replacement must define it explicitly.
- **OC-8. Keep or retire the custom Noise PtP transport?** libp2p request_response is already
  preferred. Retiring the custom transport would turn Phase 5 from a port into a deletion.
- **OC-9. SAFETY.md Level 1 rewrite (human).** Without C, "no linguistic access" becomes crate and
  module privacy (§6.2). This needs explicit human acceptance and a new `SAFETY.md` Level 1.
- **OC-10. KEK cipher doc drift (F6).** XSalsa20-Poly1305 in code, ChaCha20-Poly1305 in docs. Fix the docs
  now, and pick XChaCha20-Poly1305 for Rust.
- **OC-11. "rts" KEK obfuscation is documented but not implemented (F6).** Decide whether REQ-Z1.2A, a
  proper KEK derivation, belongs in `foretias-secrets`.
- **OC-12. KEK nonce counter race (F5).** It is an existing bug and may justify a fix before this Major.
- **OC-13. Porous baseline (F7).** Measure the migration against the real baseline, and close REQ-Z2.2A
  (seal key) and the ML-KEM plaintext gap inside `foretias-secrets`.
- **OC-14. mlock/guard pages.** These need `unsafe`/libc, `region`, or the stale `memsec`. The `secrets`
  crate is not pure Rust. Decide on a minimum (proposal: `MADV_DONTDUMP` + `PR_SET_DUMPABLE=0` + `mlock`
  of the KEK page through a ≤ 50-line audited shim).
- **OC-15. Zeroize is best effort; the heap-scan test is a no-op.** Implement REQ-Z8.3 for real (against C
  first, as a baseline) so the Rust version can be compared.
- **OC-16. "Verified" claim.** Only `merkle.c` ACSL with no committed proofs and no CI run. Update AGENTS.md
  ("C11 verified cryptographic primitives") to say what is actually verified, and decide the Rust
  verification bar (Kani, fuzz, dudect).
- **OC-17. Definition of "pure Rust" (human).** Tier A vs Tier B (§2.4). `ring` is in the graph through
  `snow` → `libp2p-noise`.
- **OC-18. Stubs (P-256, BLAKE3, FROST).** Implement or drop? Note the reported `p256` December 2026
  security notice (UNVERIFIED by me). frost-ed25519 3.0 is far past its audited 0.6.
- **OC-19. Unpinned dependencies.** `p2p/Cargo.lock` is gitignored. For reproducible builds of a binary
  with crypto deps, consider committing it (human). Pin exact versions of every new crypto crate.
- **OC-20. Build-time network access and in-tree generation.** The `build.rs` clone, the gitlink without
  `.gitmodules`, and `build.rs` writing `src/core/bindings.rs` all go away with the C. Until then, they
  are a reproducibility and supply-chain risk.
- **OC-21. Dead and divergent C build.** `algorithms.c/h` is dead. CMake omits `signing_tbid.c`. cc and
  CMake flags differ (`-Werror`).
- **OC-22. CI gates that go vacuous.** The `secret-discipline.yml` memcmp grep and `secret_no_debug.rs`
  bindgen assertions need Rust-native replacements **in the same phase** that retires their subject.
- **OC-23. Constant time in Rust binaries.** LLVM can undo source-level constant-time code. Add dudect
  checks for secret-dependent paths. libsodium's hand-tuned guarantees no longer apply.
- **OC-24. GPU spec conflict.** `FORETIAS_4` (C11 + CUDA in `p2p/core`) contradicts G1. Options: re-scope
  it to a Rust GPU crate, keep a narrowly-scoped CUDA FFI crate as an explicit exception, or backburner
  it.
- **OC-25. PQC spec staleness.** `FORETIAS_3` §0.2 rationale, sizes (Dilithium3 3,309 vs 3,293) and the
  "identical params" claim for ML-DSA-65 need rewriting.
- **OC-26. Remote-input panic and over-read in TBID/PQ verify (F3, F4).** Verify reachability from the wire,
  and add regression tests now, before the migration.
- **OC-27. Error model.** C result codes leak into Rust (`c_result_to_error`, `rc == -1`). Coordinate with
  the Error Architecture spec.
- **OC-28. MSRV and edition.** New crates (e.g. `ml-dsa`, `ed25519-dalek` 3) may require a newer
  MSRV/edition. `rust_instructions.md` says edition 2024, while all crates are on 2021. Reconcile.
- **OC-29. Version churn.** Several `rand_core` (0.6/0.9/0.10) and `getrandom` (0.2/0.3/0.4) versions are
  already in the graph. Upgrading dalek to 3.x or sha2 to 0.11 may duplicate further while libp2p lags.
  Plan the upgrade alongside libp2p.
- **OC-30. curve25519-dalek AVX-512 advisory (RUSTSEC-2026-0620)** affects 1.1.0–5.0.0, and the tree has
  4.1.3. Check whether the AVX-512 backend is enabled (it is believed to be opt-in), and plan the upgrade.
  UNVERIFIED.
- **OC-31. Startup PQC keygen (F8).** Four PQC keypairs per `SoftwareCryptoServer`. Benchmark under Rust,
  and consider lazy generation.
- **OC-32. wasm32 as a goal?** A browser or WASI verifier would become possible (getrandom `wasm_js`).
  libp2p TCP does not apply there. Is this a goal or a non-goal (human)?
- **OC-33. Snapshot tests.** Any insta snapshot embedding algorithm names or sizes changes with
  `tb_version` 2. Snapshot updates need explicit human approval.
- **OC-34. Licence check.** Every new crate's licence must be compatible with Foretias's `LICENSE`. Note
  that `crystals-dilithium` is GPL-3.0-only.
- **OC-35. `staticlib` crate type.** `core-engine` builds `["rlib", "staticlib"]`. Is a C-consumable
  artifact still needed after bindings were backburnered? It affects build time.
- **OC-36. Platform coverage.** `rng_mix.c` has a Windows path (BCrypt). Confirm which platforms are
  supported; getrandom covers all of them.
- **OC-37. liboqs build flags are ineffective, and liboqs uses OpenSSL (F9).** OpenSSL cannot be retired
  before liboqs unless liboqs is reconfigured. The ignored flags also mean liboqs tests and examples are
  built on every clean build. A small fix could land before this Major.
- **OC-38. Two-KEK interim / phase ordering of secret handles.** C primitives decrypt with the C KEK
  internally, so Rust-held KEK ciphertext cannot be used by C without passing plaintext over the FFI.
  Each secret must migrate together with its primitive (§7.2 step 3). Two KEKs coexist until Phase 6.

---

## 10. Decisions Log

Record each decision as `YYYY-MM-DD HH:MM — D# — decision — decided by — rationale/links`.

Pending decisions (proposed numbering):

- D1 — Definition of "pure Rust": Tier A or Tier B (OC-17).
- D2 — Compatibility stance for v1 artifacts and existing peers (OC-1, OC-3).
- D3 — TBID v2 composition: Ed25519 + SLH-DSA-SHA2-256f (FIPS 205)? Which crate (`slh-dsa` vs `fips205`)?
- D4 — Fate of Dilithium3 and SPHINCS+-128s stamping options (drop / ML-DSA-65 / SLH-DSA-128s under new
  IDs), and of ML-KEM-768.
- D5 — Fate of the P-256, BLAKE3, FROST and MD5/SHA-1 APIs (implement / drop).
- D6 — `SAFETY.md` Level 1 rewrite: `foretias-secrets` privacy model and memory hardening minimum
  (OC-9, OC-14).
- D7 — Custom Noise PtP transport: port to snow, or retire in favour of libp2p direct (OC-8).
- D8 — Commit `p2p/Cargo.lock` (OC-19).
- D9 — `FORETIAS_4` GPU spec: re-scope, exception, or backburner (OC-24).

Decisions taken:

- *(none yet)*

---

## 11. Items Not Verified in This Draft

- Crate versions, advisories and audit claims come from a 2026-12-15 survey (crates.io API, READMEs and a
  RustSec advisory-db clone). The following were not independently re-checked:
  - the `p256` December 2026 notice;
  - the Quarkslab dalek audit;
  - the NCC chacha20poly1305 audited version;
  - libp2p-noise using `ring-resolver` natively (the lockfile does show `snow → ring`);
  - frost RFC 9591 conformance.
- The exact FIPS 204/205 change lists (beyond "not byte-compatible", which is confirmed) are from
  memory.
- Whether liboqs 0.13.0 `ml_kem_768` is byte-compatible with FIPS 203 final is to be tested.
- Whether `ed25519-dalek` `verify` or `verify_strict` matches libsodium's accept set is to be tested.
- Whether the custom C Noise interoperates with `snow` is to be tested.
- Whether F4's panic is reachable from the wire, and whether F5's race occurs in practice.
- Whether nullifiers are persisted or compared across peers.
- Whether ML-KEM is used on any live path.

---

## 12. References

- Code: `p2p/core/**`, `p2p/core-engine/build.rs`, `p2p/core-engine/src/core/**`,
  `p2p/core-engine/src/crypto_server/**`, `p2p/core-engine/src/noise.rs`, `p2p/core-engine/tests/**`,
  `.github/workflows/*.yml`.
- Specs: `SAFETY.md`, `rust_instructions.md`, `HOW_SECRET_IS_SECURED_BY_SOFTWARE_SPEC.md`,
  `FORETIAS_3_PQC_INTEGRATION.md`, `FORETIAS_4_GPU_CRYPTO_ACCELERATION.md`, `FORETIAS_0_OVERVIEW.md`
  (invariant 0.3), `COMMUNERD_LIBP2P_DIRECT_SPEC.md`, `FORETIAS_2_P2P_5_hardening.md`,
  `REDUNDANCY_ELIMINATION_SPEC.md`.
- External:
  - FIPS 203/204/205 (nvlpubs.nist.gov);
  - the NIST FIPS 204 PQC2024 presentation (Perlner);
  - Quarkslab crypto-condor SLH-DSA notes;
  - the Trail of Bits 2024 snow review;
  - the NCC 2020 RustCrypto AEAD review;
  - the NCC 2023 ZF FROST audit;
  - rustsec/advisory-db.
