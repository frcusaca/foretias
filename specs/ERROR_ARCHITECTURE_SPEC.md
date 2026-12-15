# Error Architecture Specification

**Generated:** 2026-12-15
**Origin:** `REDUNDANCY_ELIMINATION_SPEC.md` findings M6 and M9, §5D, §5F and §6 "Error Architecture Spec",
including the @Human/@Agent conversation at M6 and M9. Created by Redundancy Elimination Phase 16.
**Scope:** Major (small). `p2p/core-engine/`, `p2p/foretias-client/`, `p2p/foretias-server/`.
**Paired plan:** `ERROR_ARCHITECTURE_PLAN.md`
**Status:** Specified, not started.
**Line references:** alpha `74e0912` (2026-12-15).

---

## 1. Goals

1. **Cause chains.** An error that escalates keeps its cause: `PtPError("noise handshake failed")` →
   `TransportError("connect to peer X failed")` → `ForetiasError("network")`, walkable with
   `std::error::Error::source()` (human, M6).
2. **Matchable at each layer.** Callers branch on the enum of the layer they call, never on strings
   (`rust_instructions.md` § Errors).
3. **No recursive wrapping.** The "wraps" relation between error types is acyclic (human + @Agent, M9).
4. **Per-component errors** (`CalendarError`, `ChronomatterError`, …) that convert into the crate error with `From`.
5. **Clock errors are first-class** (`M9`): no more `NodeError::Internal(format!("clock error: {e}"))`.

Non-goal: changing protocol behavior or JSON-RPC wire codes.

---

## 2. Current inventory (alpha 74e0912)

| Type | Location | Derive / impl | Wraps (source) | Notes |
|---|---|---|---|---|
| `NodeError` | `core-engine/src/error.rs:8` | `thiserror`, `#[non_exhaustive]` | `CryptoError` (`#[from]`), `std::io::Error`, `serde_json::Error` | **19 variants** (the redundancy spec's "16" is stale). Used 264× across 28 files (core 119/11, client 19/3, server 126/14). |
| `CryptoError` | `core-engine/src/error.rs:71` | `thiserror` | — (leaf) | `c_result_to_error` (`:110`) maps C11 codes. |
| `ClockError` | `core-engine/src/clock.rs:12` | manual `Display`/`Error`, `pub String` field | — (leaf) | No `From` into `NodeError`. |
| `TransportError` | `core-engine/src/foretias/callbacks.rs:54` | `thiserror` | — (leaf; no cause) | Unified in Redundancy Phase 7; server re-exports it. |
| `CleanAuthError` | `core-engine/src/foretias/clean_auth.rs:443` | manual `Display`/`Error`; **no `source()`** | `CleanAuthParseError`, **`NodeError`** (`Crypto(NodeError)`, `:461`; `From<NodeError>` `:476`) | Every construction site wraps `NodeError::Crypto(CryptoError)` (`clean_auth.rs:189,197,214`; `probity/report.rs:172,221`). |
| `CleanAuthParseError` | `clean_auth.rs:516` | manual | `serde_json::Error` | |
| `FamilyError` | `core-engine/src/foretias/family_record.rs:19` | manual | — | |
| `SnapshotSuiteError` | `core-engine/src/snapshot_suite.rs:33` | manual | — | test-harness only |
| `SnapshotSignatureError` | `core-engine/src/snapshot_signature.rs:43` | manual; no `source()` | `argon2::Error` | |
| `PtPError` | `foretias-client/src/noise_ptp.rs:18` | manual `Display`/`Error`; no `source()` | `CryptoError` flattened to `Noise(String)` (`:40`) | |
| `ForetiasError` | `foretias-client/src/foretias.rs:37` | manual; all variants `String` | flattens `NodeError` (`:59`, uses a `_ =>` catch-all), `CryptoError` (`:71`), `PtPError` (`:77`) | Every cause is lost. |
| `CommunerdetteError` | `foretias-server/src/communerd/communerdette.rs:971` | `thiserror` | `TransportError`, `CleanAuthError`, `NodeError` (`#[from]`) | |
| `JsonRpcError` | `foretias-server/src/server/jsonrpc.rs:34` | serde struct | — | wire object, not a Rust error chain |
| `Box<dyn Error>` | `foretias-server/src/main.rs:337,385,412,535,604` | — | — | application layer |
| `Result<_, String>` | 17 sites: `calendar/task_queue.rs` (4, `MirrorDispatcher`), `communerd/mod.rs` (5), `server/handlers.rs` (5), `noise_ptp.rs`, `config/node.rs`, `snapshot_suite.rs` | — | — | stringly typed |

**Unused `NodeError` variants** (no construction outside `error.rs`): `NotImplemented`, `IntegrityFailure`,
`TransportConnect`, `TransportTimeout`, `TransportDecode`, `AttestationVerificationFailed`, `QueueFull`,
`AlgorithmMismatch`. `NodeError::Internal` is constructed 68×; three of those are clock failures
(`calendar_store/encrypted_jsonl.rs:112`, `foretias/tick.rs:380`, `chronomatter/mod.rs:425`).

**Silent clock fallbacks:** 21 sites call `clock.now_ns().unwrap_or(0)` (e.g. `epoch/scheduler.rs:43`,
`communerd/mod.rs:757,807,845,970,1021,1052,1152`, `communerdette.rs:1069,1373,1381,1543,1913,1938,1967,4620`,
`main.rs:283`). A clock failure becomes timestamp 0 — including in `registered_at_ns` of DHT registration
records (`communerd/mod.rs:1152`). This violates `rust_instructions.md` § Time handling ("never compare
timestamps without knowing which kind they are") in spirit and is recorded here; the fix is Phase EA-4.

**Display duplication:** `NodeError::Crypto` is `#[error("crypto operation failed: {0}")] Crypto(#[from] CryptoError)`
— the cause is both interpolated and exposed as `source()`, so any chain-walking reporter prints it twice.

### 2.1 Current wrap graph

```
 foretias-client                      core-engine                              foretias-server
 ForetiasError ─(string)─▶ PtPError   NodeError ──▶ CryptoError, io, serde       CommunerdetteError ──▶ TransportError
      │                     │          ▲                                                  ├──────────▶ CleanAuthError
      ├─(string)──▶ NodeError          │                                                  └──────────▶ NodeError
      └─(string)──▶ CryptoError   CleanAuthError ──▶ NodeError, CleanAuthParseError
                    PtPError ─(string)─▶ CryptoError        TransportError (leaf)   ClockError (leaf, orphan)
```

"(string)" = cause flattened to text; the chain is broken there.

---

## 3. Design rules

### R1 — The wrap graph is a DAG that follows crate layering

An error type may wrap (hold as `#[source]`) only:
- leaf errors (`CryptoError`, `ClockError`, `TransportError`, `std::io::Error`, `serde_json::Error`, third-party), or
- error types of the **same or a lower** layer, where layers are
  `leaf < component (core) < crate error (core) < client < server < application`.

A component error never wraps its own crate error. Consequence for the existing code:
`CleanAuthError::Crypto(NodeError)` must become `CleanAuthError::Crypto(CryptoError)` before `CoreError`
may wrap `CleanAuthError` — every current construction site already starts from a `CryptoError`
(see inventory), and a 2026-12-15 scan of `src/` found no implicit `?` conversion from `NodeError` into
`CleanAuthError` (the `From<NodeError>` impl at `clean_auth.rs:476` serves only those explicit sites), so this
appears mechanical; `cargo check --workspace` in plan EA-1 is the proof.

**Correction to the M9 @Agent reply.** The reply said mutual wrapping causes "infinite recursion in
`Display`/`Debug`". That is not what happens: a directly self-containing enum does not compile without
`Box`, and with `Box` any *value* is a finite chain. The real hazards of a cyclic *type* graph are:
(a) `From` impls in both directions make `?` conversions ambiguous or able to bounce an error between
layers, nesting it repeatedly; (b) messages and matching become order-dependent (is the `CalendarError`
inside the `CoreError` or vice versa?); (c) the hierarchy stops describing which layer failed. R1 removes
all three. The conclusion of the @Agent reply (do not let domain errors contain the crate error) stands.

### R2 — Preserve causes with `#[source]`; print each cause once

- Wrapping variants use `#[source]` or `#[from]` (thiserror). Never flatten a typed cause to `String` when
  crossing a layer.
- A variant either is `#[error(transparent)]` (pure pass-through) **or** has its own message that does
  **not** interpolate the source. Reporters (tracing, CLI) walk `source()` for detail.
- Manual `impl Error` blocks are replaced by `thiserror` derives so `source()` is correct
  (`CleanAuthError`, `CleanAuthParseError`, `PtPError`, `ForetiasError`, `ClockError`, `FamilyError`,
  `SnapshotSignatureError`).

### R3 — Matchability lives on the layer's own variants

Callers branch on the enum they received, not on its causes. Downcasting a `source()` is allowed only in
tests and diagnostics.

### R4 — Cross-crate causes use a boxed source (design decision EA-1)

The human's chain `PtPError → TransportError → ForetiasError` cannot be written as
`TransportError { cause: Option<Box<PtPError>> }` (M6 recommendation): `TransportError` is in core-engine
(`callbacks.rs:54`, after Redundancy Phase 7) and `PtPError` is in foretias-client, which depends on
core-engine, not the reverse.

Options considered:

| Option | Effect | Verdict |
|---|---|---|
| A. Move `PtPError` into core-engine | core gains knowledge of the client's PtP framing; `noise_ptp.rs` stays in client | Rejected: layering inversion for one type |
| B. `TransportError` variants carry `#[source] Option<Box<dyn std::error::Error + Send + Sync + 'static>>` | core stays independent; chain preserved; matching still on `TransportError` variants (R3) | **Chosen** |
| C. Generic `TransportError<C>` | infects every signature and `CommunerdetteError` | Rejected |

So: `impl From<PtPError> for TransportError` lives in foretias-client, mapping
`Connect → Connect`, `Timeout → Timeout`, `Noise → Connect`, `Decode → Decode`, `Rpc → Rpc`, each boxing the
original `PtPError` as source. `TransportError` stays `#[non_exhaustive]`; constructors
(`TransportError::connect(msg)`, `.with_source(e)`) keep call sites short.

**Blast radius.** Every variant changes shape (e.g. unit `Timeout` gains a source field, or becomes
`Timeout { source: Option<…> }`), touching roughly the ~130 `TransportError` call sites that Redundancy
Phase 7 migrated (`communerd/` + 5 test files). Constructors make most of these one-line edits; matches
use `{ .. }` patterns. Plan EA-5 does this in one commit and must not run concurrently with other
`communerd/` work.

### R5 — Crate error naming: `NodeError` → `CoreError` (design decision EA-2)

Evaluation (human, M9: "Why not just `CoreError`?"):
- For: the type is core-engine's crate error, not a "node" error; client and server do not define a
  "node". The name misleads (human: "`NodeError` is not obvious").
- Against: 264 occurrences in 28 files; churn collides with any open branch.
- **Decision:** rename to `CoreError` with `#[deprecated(note = "use CoreError")] pub type NodeError = CoreError;`
  for one release so the rename lands as one mechanical commit and stragglers on other branches still
  compile with a warning. The rename is its own phase, run when no other Major has open branches touching
  more than a handful of these files (it is scheduled last; see plan).

### R6 — `CoreError` shape

- Keep variants with real constructors; **delete the 8 unused variants** listed in §2 (the `Transport*`
  trio duplicates `TransportError`; transport failures reach core logic only as `LineError`, R8).
  `#[non_exhaustive]` is retained, so removal is the only breaking part and is internal to the workspace.
- Add `Clock(#[from] ClockError)` — see R7.
- Add `Calendar(#[from] CalendarError)`, `Chronomatter(#[from] ChronomatterError)`, `Storage(#[from] StorageError)`,
  `CleanAuth(#[from] CleanAuthError)` (only after R1's `CleanAuthError` change).
- `Internal(String)` stays as the last resort; new code may not add `Internal` for a failure that has a
  component variant (review checklist item).

### R7 — Clock

The human (M9) asked for `Clock(String)` + `From<ClockError>`. This spec recommends
`Clock(#[from] ClockError)` instead: `ClockError` is a leaf, so R1 permits it, and R2 prefers a typed cause
over a string. The observable effect (a `Clock` variant, `?` on `now_ns()`) is identical. Open question Q1.
`ClockError` gains `thiserror` and a constructor; its `pub String` field becomes private.
The 21 `unwrap_or(0)` sites are triaged (plan EA-4): protocol/record timestamps propagate the error;
pure logging/metrics sites may keep a fallback with a `// why` comment.

### R8 — Per-component errors

Core-engine component errors, each `thiserror`, `#[non_exhaustive]`, wrapping only leaves:

| Type | Replaces | Examples |
|---|---|---|
| `CalendarError` | `Internal("tick number … not strictly greater …")` (`calendar.rs:97`), `"tick … not found for external attestation"` (`:266`), integrity failure (`:243`) | `NonMonotonic { last, got }`, `ChrononNotFound(u64)`, `IntegrityFailed { invalid, total }` |
| `ChronomatterError` | Chronomatter `Internal`/`Dormant` strings | `Dormant`, `KeyUnavailable`, `Clock(ClockError)` |
| `StorageError` | file I/O in `Calendar::save/load` | `Io(#[source] io::Error)`, `Corrupt { path }`, `Full` |
| `LineError` | `MirrorDispatcher`'s `Result<_, String>`; Calendar's view of `CommunerdetteError` | `Transport(#[from] TransportError)`, `Unverified(#[from] CleanAuthError)`, `NoRoute`, `Unsupported(&'static str)`, `Timeout` |

`StorageError` and `LineError` are the two error types `CALENDAR_REFACTORING_SPEC.md` §3.1 depends on.
`impl From<CommunerdetteError> for LineError` lives in foretias-server.

### R9 — Client and server errors

- `ForetiasError` (client) becomes `thiserror` with typed sources:
  `Network(#[from] TransportError)`, `Core(#[from] CoreError)`, `Crypto(#[from] CryptoError)`. There is no
  separate `Dormant` variant (it could not coexist with a blanket `#[from] CoreError`); instead
  `ForetiasError::is_dormant()` answers by matching `Core(CoreError::Dormant(_))` /
  `Core(CoreError::Chronomatter(ChronomatterError::Dormant))` (rust_instructions: a type answers questions
  about itself).
  The `_ =>` arm in `From<NodeError>` (`foretias.rs:59-69`) disappears because the whole `CoreError` is kept
  as source rather than re-classified. `PtPError` reaches `ForetiasError` via `TransportError` (R4),
  giving the human's three-level chain.
- `CommunerdetteError` keeps its variants (already R1-compliant: server wraps core).
- **JSON-RPC mapping** in one place: `impl From<&CoreError> for JsonRpcError` (and for `CommunerdetteError`)
  in `server/jsonrpc.rs`, so handlers stop choosing codes ad hoc. This is shared with Redundancy Phase 14
  (unifying `resp_error` vs `JsonRpcResponse::error`, REDUNDANCY_ELIMINATION_SPEC §5C) and must be done
  in that phase or after it, not in parallel.
- `main.rs` keeps an opaque application error (`Box<dyn Error>` today). `rust_instructions.md` names `anyhow`
  as "already in the workspace", but no crate depends on it (0 occurrences). Open question Q3.

### 3.1 Target wrap graph

```
 application   main.rs: Box<dyn Error> | anyhow (Q3)
                    │
 server        CommunerdetteError ──▶ TransportError, CleanAuthError, CoreError
               JsonRpcError ◀─(mapping, not wrapping)── CoreError, CommunerdetteError
                    │
 client        ForetiasError ──▶ TransportError ──(boxed source)──▶ PtPError ──▶ CryptoError
                            └──▶ CoreError
                    │
 core crate    CoreError ──▶ CalendarError, ChronomatterError, StorageError, CleanAuthError,
                             CryptoError, ClockError, io, serde
 core comp.    CalendarError, ChronomatterError, StorageError ──▶ leaves only
               LineError ──▶ TransportError, CleanAuthError
               CleanAuthError ──▶ CryptoError, CleanAuthParseError
 leaves        CryptoError, ClockError, TransportError, io::Error, serde_json::Error
```

Every edge points down or sideways-to-leaf; no cycles.

---

## 4. Guarding the rules

- **Unit tests** per chain: construct the bottom error, convert with `?`, assert the `source()` chain
  types and that `to_string()` of each level does not contain its source's text (R2).
- **Review checklist** additions (to `rust_instructions.md` § Security review additions): new error enums
  derive `thiserror`; no `String` flattening of typed causes across a layer; no new `Internal` where a
  component variant exists; wrap graph stays acyclic.
- No compile-time DAG check is proposed (it would need a custom lint); the chain tests plus review are the gate.

## 5. Interaction with other Majors

- **Calendar Refactoring** needs `StorageError` and `LineError` (plan Gate G3): Phase EA-3 must merge first.
- **Local Swarm Enablement** (in progress) edits `handlers.rs`, `foretias-client/src/foretias.rs` (Stream B),
  `main.rs`, and Calendar files. EA phases that touch those files start after it merges.
- **Redundancy Phase 14** owns the `handlers.rs` error-return unification; the JSON-RPC mapping (R9) goes with or after it.
- **Pure Rust migration** will replace `c_result_to_error` (`error.rs:110`) and most `CryptoError` codes;
  EA does not touch `CryptoError` variants so the two do not conflict.

## 6. Open questions for the human

- **Q1.** `Clock(#[from] ClockError)` (typed cause, recommended) vs `Clock(String)` as written in M9?
- **Q2.** Approve the `NodeError → CoreError` rename with a one-release deprecated alias (R5)?
- **Q3.** Application layer: keep `Box<dyn Error>` in `main.rs`, or add `anyhow` (and correct
  `rust_instructions.md`, which says it is already in the workspace)?
- **Q4.** Which of the 21 `now_ns().unwrap_or(0)` sites, if any, are intentional (e.g. best-effort metrics)?
