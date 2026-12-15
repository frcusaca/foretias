# Calendar Refactoring Specification

**Generated:** 2026-12-15
**Origin:** `REDUNDANCY_ELIMINATION_SPEC.md` §6 "Calendar Refactoring Spec" — findings N1, N3, N4, N5, N6
and the @Human notes attached to them. Created by Redundancy Elimination Phase 15.
**Scope:** Major. `p2p/core-engine/`, `p2p/foretias-client/`, `p2p/foretias-server/`.
**Paired plan:** `CALENDAR_REFACTORING_PLAN.md`
**Status:** Specified, not started. Sequenced after Major "Local Swarm Enablement" (see §6).
**Line references:** alpha `74e0912` (2026-12-15). Re-verify before each phase; Local Swarm
Enablement Stream C is actively editing `calendar/task_queue.rs`, `calendar/mod.rs`, `server/mod.rs`.

---

## 1. Why this exists

Calendar exists today as three structs with the same name (N4), its mirror bookkeeping is keyed on raw
JSON-RPC connector strings (N1), its storage lives in four unrelated places (core `Calendar::save/load`,
`calendar_store/`, `MirrorStore`, `PersistedCalendar`), and its worker pool holds a direct
`Arc<Communerd>` — which `AGENTS.md` § Communerdette invariant 1 forbids. The human's direction
(REDUNDANCY_ELIMINATION_SPEC.md N4) is a five-component architecture in which Calendar is logic that is
*handed* its capabilities, the way `crypto_server` provides fundamentals to everything above it:

1. **Calendar API** in core-engine — store/retrieve chronon records, produce FB content, implement GNF logic.
2. **Calendar Storage API** in core-engine — the storage/search interface the Calendar API depends on.
3. **Calendar API implementation** in core-engine — logic only; receives handles (a `CommunerdetteLine`
   capability, a narrow `CommunerdLine` for mirror discovery, a Storage API instance, a task-execution
   handle). CLI and server can then start calendars with different performance characteristics and lifetimes.
4. **In-memory storage** in core-engine — first Storage API implementation.
5. **File-system storage** in foretias-server — implemented after in-memory is tested.

Also in scope: `TbidRecord` (N3), MirrorStore consolidation (N6), ProbityStore extraction (N5),
`MirrorDispatcher` returning TBIDs (N1), and the `PeerAddr` leakage fix (N1).

---

## 2. Current state (alpha 74e0912)

### 2.1 Inventory

| Concern | Where | Notes |
|---|---|---|
| Core data store `Calendar` | `core-engine/src/foretias/calendar.rs:11` | `tbid`, `tbn`, `stamp_tbid`, `Vec<ChrononRecord>`. Append (`:94`), `integrity_check` (`:114`), **file I/O** `save` (`:148`), `load` with `.tmp` crash recovery (`:170`), `load_and_verify` (`:231`), `add_external_attestation` (`:255`, linear scan; **no production caller**). `impl CalendarLookup` (`:273`). |
| `CalendarLookup` trait | `core-engine/src/foretias/tick.rs:327` | `get`, `latest`, `tbid`, `tbn`. Read side used by verification. |
| Client `Calendar` | `foretias-client/src/calendar/mod.rs:19` | `Arc<RwLock<CoreCalendar>>` + `TickObserver` (`:87`) + `CalendarLookup` (`:103`). Persistence via core `load/save` (`:34`, `:50`). |
| Server `Calendar` | `foretias-server/src/calendar/mod.rs:50` | Same wrapper + Calendar Ed25519 signing key (`:57`), task channel (`:61`), worker pool (`:64`), `MirrorState` (`:68`). Duplicates client `save`/`save_as_persisted` (`:184`, `:195`). `TickObserver` enqueues `VerifyFbRecorded` 1-in-20 (`:262-294`). |
| Task queue | `foretias-server/src/calendar/task_queue.rs` | `CalendarTask` (`:35`) — 4 of 8 variants carry `PeerAddr` (`:56-70`); `MirrorDispatcher` (`:111`); `MirrorState` keyed on `json_rpc` strings (`:150-164`); `WorkerContext` holds `Option<Arc<Communerd>>` + `Option<Arc<Chronomatter>>` (`:223-239`); `start_pool` (`:1052`). |
| `MirrorDispatcher` impl | `foretias-server/src/communerd/mod.rs:1490` | `known_peers()` converts `transport::PeerAddr` → `callbacks::PeerAddr` (`:1497`). Errors are `String`. |
| `callbacks::PeerAddr` | `core-engine/src/foretias/callbacks.rs:26` | `{ json_rpc: String }`. Also in `CommunityQuery`/`CommunityResponse` (`:34-49`), `PeerMessenger` (`:74`), `PeerChangeCallback` (`:103`). |
| `PeerChangeCallback` | set at `communerd/mod.rs:633`, fired `:640-646` | **No production implementor** (only the test `CaptureCallback`, `communerd/mod.rs:1990`). |
| `PeerMessenger` | impl `communerd/mod.rs:1757` | `send_to_peer` is a stub returning an error; `query_community` used only via the trait. |
| `MirrorStore` | `foretias-client/src/calendar/mirror.rs:11` | In-memory `HashMap<String, Vec<ChrononRecord>>`; `base_dir` stored but never used for I/O (`:13`). Accepts **raw** `ChrononRecord` (`:47`). Server re-exports it (`calendar/mod.rs:38`); constructed with fixed `/tmp/foretias-mirrors` (`server/mod.rs:114`, `:149`). |
| Mirror handlers | `foretias-server/src/server/handlers.rs:702`, `:854-865`, `:898`, `:1141`, `:1333` | Verify through Take 3, then `record.into_inner()` before `insert_mirrored` (`:860`). |
| Encrypted calendar storage | `foretias-server/src/calendar_store/encrypted_jsonl.rs:75` | `EncryptedJsonlCalendarStore` — blocks of `Externalized<ChrononRecord>` (`:108`), Merkle roots (`:53`). |
| Storage-proof / lookup façade | `foretias-server/src/calendar_store/mod.rs:102` | `CalendarStore::prove_storage` (`:115`), `get_chronon` (`:135`), `get_chronon_chain` (`:160`) — full `read_all()` scan per call. |
| LRU policy | `foretias-server/src/calendar_store/lru.rs:28-67` | `CalendarBin`, `CalendarStoragePolicy`, `BinBasedLru`. Its metadata struct is named **`CalendarRecord`** (`:55`) yet is not a `BaseRecord` (naming collision with the `*Record` convention). |
| Core `ProbityStore` | `core-engine/src/probity/store.rs:7` | `HashMap<String, f32>` score cache. **Consumed by** `core-engine/src/epoch/committee.rs:5,10` (`CommitteeSelector::select(&ProbityStore)`). |
| Server `ProbityStore` | `foretias-server/src/probity/store.rs:10` | Report ingestion, dedup, U-shape aggregation; owned by Communerd (`communerd/mod.rs:78`). |
| `Tbid` | `core-engine/src/foretias/types.rs:16` | 96-byte identifier; `rust_instructions.md` lists it as "not a record". |

### 2.2 Current-state diagram

```
 foretias-server                                     foretias-client          core-engine
 ┌───────────────────────────────────────────┐       ┌──────────────────┐     ┌───────────────────────────┐
 │ TimeFamilyServer (server/mod.rs)           │       │ Calendar          │     │ Calendar (data + file I/O) │
 │  ├─ calendar: server::Calendar ────────────┼──┐    │  Arc<RwLock<Core>>│────▶│  save/load/.tmp recovery   │
 │  ├─ mirror_store: MirrorStore ◀────────────┼──┼────│ MirrorStore (mem) │     │  integrity_check           │
 │  ├─ calendar_store: CalendarStore          │  │    └──────────────────┘     │  CalendarLookup            │
 │  │    └─ EncryptedJsonlCalendarStore       │  │                             ├───────────────────────────┤
 │  └─ communerd: Arc<Communerd>              │  │                             │ ProbityStore (score cache) │◀─ epoch/committee
 │        │ impl MirrorDispatcher (PeerAddr)  │  │                             │ callbacks::PeerAddr{json_rpc}
 │        │ owns probity::ProbityStore        │  │                             └───────────────────────────┘
 │        ▼                                   │  │
 │ server::Calendar ── Arc<RwLock<Core>> ─────┼──┘
 │   └─ WorkerPool / WorkerContext            │
 │        ├─ dispatcher: Arc<dyn MirrorDispatcher>  ── returns Vec<PeerAddr{json_rpc}>   (N1 leak)
 │        ├─ communerd: Option<Arc<Communerd>>      ── full Communerd reachable (AGENTS inv. 1)
 │        ├─ chronomatter: Option<Arc<Chronomatter>>
 │        └─ MirrorState { mirrors: HashSet<json_rpc String>, health_failures: HashMap<json_rpc,…> }
 └───────────────────────────────────────────┘
```

### 2.3 Defects this refactor removes

- **D1 (N1, security-relevant).** Calendar identifies mirrors by transport string. Two TBIDs behind one
  address collapse into one mirror; one TBID that moves address becomes a "new" mirror; no TBID binding is
  ever checked for a mirror. AGENTS.md invariant 6 says trust-bearing decisions must be TBID-scoped.
- **D2.** `WorkerContext.communerd: Arc<Communerd>` (`task_queue.rs:230`) gives Calendar code the whole
  Communerd surface. Today it is `None` in production (`start_default_pool_with_dispatcher`,
  `task_queue.rs:1046`); Local Swarm Enablement Stream C (R4) makes it `Some` in production, so after that
  Major lands this becomes a live invariant breach rather than a latent one.
- **D3 (N4).** Three `Calendar` types; client and server duplicate `save`/`save_as_persisted`.
- **D4 (N6).** `MirrorStore` lives in the thin-client crate, ignores `base_dir`, and stores raw
  `ChrononRecord` after the trust gate has been passed (the `CleanAuthenticated` proof is discarded at
  `handlers.rs:860`).
- **D5 (N5).** core-engine holds a mutable score store although core-engine should be logic-only.
- **D6.** `add_external_attestation` is never called from production, so evidence from mutual attestation
  is never recorded (this is the Local Swarm Enablement R4 symptom; that Major fixes the wiring, this one
  fixes the API shape so it can only accept `CleanAuthenticated` evidence).
- **D7.** `PeerChangeCallback` and `PeerMessenger` have no production consumer; `PeerMessenger::send_to_peer`
  is a stub. They are the only remaining users of `CommunityQuery`/`CommunityResponse`.

---

## 3. Target architecture

### 3.1 Crate-direction constraint (design decision CR-1)

Dependency direction is `foretias-server → foretias-client → foretias-core`. `CommunerdetteLine`
(`communerdette.rs:1979`) and `CommunerdetteError` (`communerdette.rs:971`) live in foretias-server, so
**a core-engine Calendar implementation cannot name them.** The core side therefore defines *capability
traits*, and foretias-server implements them:

| Core-engine trait (new) | Implemented by (server) | Replaces |
|---|---|---|
| `TbidLine` — one external TBID's services: `get_chronon`, `get_calendar_slice`, `stamp`, `status_summary` | `CommunerdetteLine` | Calendar's direct `communerd.line_for_tbid(...)` calls (`task_queue.rs:396`, `:902`) |
| `CommunerdLine` — narrow discovery: `candidate_mirror_tbids()`, `line_for(tbid) -> impl TbidLine`, mirror RPCs keyed by `Tbid` | a `CommunerdLine` struct wrapping `Arc<Communerd>` privately in `communerd/` | `MirrorDispatcher`, `WorkerContext.communerd`, `PeerChangeCallback` (D7) |
| `CalendarStorage` (§3.3) | `InMemoryCalendarStorage` (core), `FsCalendarStorage` (server) | core `Calendar` vectors + file I/O, `calendar_store::CalendarStore` façade |
| `ProbityScores` (§3.7) | server `ProbityStore` | core `ProbityStore` |

Errors returned through these traits use a core-level error type (`LineError`, see
`ERROR_ARCHITECTURE_SPEC.md` §3 R8); `CommunerdetteError` converts into it with `From`. This is the coupling
point between Phase 15 and Phase 16 of Redundancy Elimination.

Trait style follows `rust_instructions.md` §1b.5/§2: generics over `dyn`. `CalendarService<S, L>` is
generic over storage `S: CalendarStorage` and line provider `L: CommunerdLine`. Async trait methods are
written as `fn …(&self, …) -> impl Future<Output = …> + Send` (return-position `impl Trait` in traits), not
bare `async fn`: bare `async fn` in a trait does not promise a `Send` future, and the workers are
`tokio::spawn`ed (`task_queue.rs:295`), which requires `Send`. core-engine already depends on `tokio`
(`full`); it does **not** depend on `async-trait`. If a
`dyn` handle proves necessary (heterogeneous storage chosen at runtime by CLI flags), that is decided in the
plan's Phase CR-3 with a measured reason, not by default.

### 3.2 Calendar API (component 1)

The public face Chronomatter, verify paths, and the server see. Owned by core-engine
(`core-engine/src/foretias/calendar/api.rs` — path-based module, no new `mod.rs`).

Operations (names follow the N7 convention: bare names for in-memory, `get_` only across a time-being /
Communerd boundary):

- `record_tick(CleanAuthenticated<ChrononRecord>)` — priority 1. Synchronous, never awaits, never blocked
  by tasks. Replaces `TickObserver::on_tick_advance` body (`server/calendar/mod.rs:262`).
- `chronon(n)`, `chronons(start, count)`, `latest()`, `tbid()`, `tbn()` — priority 2 local verify; the
  `CalendarLookup` trait (`tick.rs:327`) becomes a supertrait/alias of this read side.
- `integrity_check(range)` — moved logic from `calendar.rs:114`.
- `record_external_attestation(chronon, CleanAuthenticated<ExternalAttestationRecord>)` — the **only** way
  mutual-attestation evidence enters a calendar (fixes D6 shape; AGENTS.md Take 3).
- `fb_content(target)` / `gnf_content(...)` — FB/GNF payload production, moved out of
  `task_queue.rs:432-690`. Signing stays with Calendar's own key per AGENTS.md § Signing Boundary; the
  signing key handle is an input to the implementation, never exported.
- `enqueue(CalendarTask)` — priorities 3–5.

### 3.3 Calendar Storage API (component 2)

```rust
// core-engine — sketch, not final signatures
pub trait CalendarStorage: Send + Sync {
    fn append(&self, owner: &Tbid, record: CleanAuthenticated<ChrononRecord>) -> Result<(), StorageError>;
    fn chronon(&self, owner: &Tbid, n: u64) -> Result<Option<CleanAuthenticated<ChrononRecord>>, StorageError>;
    fn range(&self, owner: &Tbid, start: u64, count: u64) -> Result<Vec<CleanAuthenticated<ChrononRecord>>, StorageError>;
    fn latest(&self, owner: &Tbid) -> Result<Option<u64>, StorageError>;
    fn attach_attestation(&self, owner: &Tbid, n: u64, att: CleanAuthenticated<ExternalAttestationRecord>) -> Result<(), StorageError>;
    fn owners(&self) -> Vec<Tbid>;          // own calendar + mirrored calendars
    fn usage(&self) -> StorageUsage;        // for LRU / capacity decisions
}
```

Rules:
- **One store, many owners.** The local calendar and mirrored calendars are the same abstraction keyed by
  owner `Tbid`. This is how MirrorStore is consolidated (§3.6) rather than kept as a parallel structure.
- **Trust boundary.** The API accepts and returns `CleanAuthenticated<_>` only. Implementations that persist
  convert to `Externalized<_>` at the disk edge and back through the inbound gate (`load_and_verify`
  semantics, `calendar.rs:231`) on read. `Unprocessed<_>` never appears (AGENTS.md trust-boundary table).
- **Strict ordering.** `append` enforces strictly increasing chronon numbers per owner (today
  `calendar.rs:94-105`), so every implementation shares the invariant and its tests.
- **Bounded reads.** `range` caps `count`; the current `CalendarStore::get_chronon_chain` full-scan
  (`calendar_store/mod.rs:160`) becomes an implementation detail of the FS store with an index.

### 3.4 Calendar API implementation (component 3)

`CalendarService<S: CalendarStorage, L: CommunerdLine>` in core-engine. Constructed with:

| Handle | Purpose | Lifetime owner |
|---|---|---|
| `storage: Arc<S>` | records | caller (CLI or server) |
| `lines: L` | TBID-scoped network capability; `None`-equivalent `OfflineLine` for Standalone | caller |
| `executor: TaskExecutor` | priority 3–5 work: worker count, queue bound, `tokio::runtime::Handle` | caller |
| `signing_key: CalendarSigningKey` | Calendar's own key (moved from `server/calendar/mod.rs:57`) | Calendar |
| `clock: Arc<dyn Clock>` | deterministic time (rust_instructions § Time handling) | caller |

The worker pool logic (`task_queue.rs:285-353`) moves here unchanged in behavior. `WorkerContext` loses
`communerd` and `chronomatter` fields: attestation handlers receive a `TbidLine` from `lines.line_for(tbid)`
and an internal-stamp callback (`Attester`, `callbacks.rs:19`) rather than `Arc<Chronomatter>`. Every
spawned task keeps a `JoinHandle` and a shutdown path (closes Group 4 Phase 4b.6 shape, but see §6 gating).

Configuration examples the design must allow (human's stated goal):
- CLI `stamp`/`verify`: in-memory storage, `OfflineLine`, 0 workers.
- Thin client PtP: in-memory or FS storage, a PtP-only line, 1 worker.
- Server: FS storage, Communerd line, `DEFAULT_WORKER_COUNT` (4) workers.

### 3.5 Storage implementations (components 4 and 5)

- **`InMemoryCalendarStorage`** (core-engine): `HashMap<Tbid, Vec<…>>` behind `parking_lot::RwLock`, binary
  search per owner (behavior of `calendar.rs:42`). Built first; the shared storage conformance test suite
  (plan CR-1) is written against the trait and run against it.
- **`FsCalendarStorage`** (foretias-server): wraps `EncryptedJsonlCalendarStore` (`encrypted_jsonl.rs:75`),
  owns the LRU policy (`lru.rs`), Merkle `prove_storage` (`calendar_store/mod.rs:115`), and the `.tmp`
  crash-recovery logic now in core `Calendar::load` (`calendar.rs:170`). Must pass the same conformance suite.
- `BinBasedLru`'s metadata struct `CalendarRecord` (`lru.rs:55`) is renamed `CalendarCacheEntry`; it is not
  signed, stored as a record, or transmitted, so it must not carry the `*Record` suffix
  (`rust_instructions.md` § BaseRecord).

### 3.6 MirrorStore consolidation (N6)

Interim step already done on alpha (Redundancy Phase 1: server copy deleted, `latest_record()` merged into
client copy). Target:
- Mirrored calendars are owners in `CalendarStorage` (§3.3). `MirrorStore`'s capacity check
  (`can_accept_mirror`, `mirror.rs:26`) becomes a `MirrorPolicy` over `storage.owners()` + `usage()`.
- `insert_mirrored` takes `CleanAuthenticated<ChrononRecord>`; `handlers.rs:860` stops calling
  `into_inner()`.
- `compute_hash_sanity` (`mirror.rs:110`) moves to core-engine alongside the storage trait.
- `foretias-client/src/calendar/mirror.rs` is retired; the client no longer owns server-side mirror state.
- The per-peer mirror path fix (Local Swarm R6: path derived from `--persist-path`) is preserved by
  `FsCalendarStorage` taking its root from config.

### 3.7 ProbityStore extraction (N5)

- Core-engine keeps the **algorithms** (`probity/report.rs`, and the aggregator if it moves down) and a
  read-only trait: `pub trait ProbityScores { fn score(&self, peer: &Tbid) -> f32; fn snapshot(&self) -> Vec<(Tbid, f32)>; }`.
- `epoch/committee.rs:10` changes from `&ProbityStore` to `&impl ProbityScores` (generic, not `dyn`).
- The core `ProbityStore` struct (`probity/store.rs:7`) is removed; the server `ProbityStore`
  (`foretias-server/src/probity/store.rs:10`) implements `ProbityScores`. Tests in core that need scores use
  a small test-only implementor.
- Keys become `Tbid`, not `String` peer ids, consistent with §3.8 (open question Q4 if probity is
  intentionally keyed by libp2p `PeerId`).

### 3.8 MirrorDispatcher → TBIDs; PeerAddr leakage fix (N1)

- `CommunerdLine::candidate_mirror_tbids() -> Vec<Tbid>` replaces `MirrorDispatcher::known_peers() -> Vec<PeerAddr>`.
  Communerd selects transport internally (Communerdette route choice; AGENTS.md "Communerdette and per-TBID
  relationships").
- Mirror RPCs become `TbidLine` methods (`mirror_announce`, `history_dump_chunk`, `history_dump_complete`,
  `mirror_health_check`) so they are scoped to one TBID by construction (Communerdette invariant 2).
  AGENTS.md requires new line methods to return `CleanAuthenticated<R>` or `Unsupported`. Today these RPCs
  return remote-asserted `bool`/`u64` (`task_queue.rs:118-143`) that nothing authenticates. Target: each
  returns a small signed reply record (`MirrorAckRecord { mirror_tbid, subject_tbid, accepted, tick_count,
  … }`, `BaseRecord`, signed by the mirror's Calendar key) delivered as `CleanAuthenticated<MirrorAckRecord>`
  through the Take 3 gate; until that record exists the methods return `LineError::Unsupported` in
  production paths rather than an unauthenticated success. Open question Q6.
- `CalendarTask::{InitiateDump, StartStream, ExploreMirror, ExpireMirror}` carry `Tbid`, not `PeerAddr`.
- `MirrorState.mirrors` / `health_failures` are keyed on `Tbid` (`task_queue.rs:155-158`).
- **Peers without a known TBID** (discovered by address only, `TbidBindingStatus::Unknown`, `communerdette.rs:103`) are
  not mirror candidates. A peer at `ClaimedByDht` may be *asked* (announce is not trust-bearing) but a dump
  is only sent after the mirror's binding reaches `Verified`; until binding proof ships this means
  mirroring requires the application-level binding proof (AGENTS.md invariant 6). Open question Q2.
- `callbacks::PeerAddr`, `CommunityQuery`, `CommunityResponse`, `PeerMessenger`, `PeerChangeCallback`
  (`callbacks.rs:24-107`) are deleted once their last consumer is gone (D7). `transport::PeerAddr` stays
  inside `communerd/`; the `From` impl added in Redundancy Phase 6 (`transport.rs:27`) is removed with it.

### 3.9 TbidRecord (N3)

The human asked for a Record type for TBID data because it is stored (by Calendar), transmitted (by all),
participates in verification/authentication/signing chains, and can be embedded in other records.

- **Name.** Code name `TbidRecord` (RFC 430 casing per `rust_instructions.md` § Do's: acronyms as words;
  compare `Tbid`). Prose may say "TBID record". Open question Q1 — the human wrote `TBIDRecord`.
- **Shape.** `Tbid` (identifier) stays a plain value type, as `rust_instructions.md` § BaseRecord already
  states. `TbidRecord` is the *signed statement about* a TBID: the TBID, its public keys per algorithm
  (`PublicKeyBytes` from `types.rs`, never the `crypto_server::CryptoPublicKey` enum — N3/Redundancy
  Phase 12), `tb_version`, TBN, optional family membership reference (`FamilyRecord`,
  `family_record.rs`), creation chronon, and a self-signature over `canonical_payload()`.
- **Discipline.** Implements `BaseRecord`; private constructor; `#[derive(Builder)]` (bon, as other records);
  `always_require_full_signature() == true` (dual-key) — consistent with `FamilyRecord`.
- **Uses.** Stored by Calendar as the owner header of each calendar (replaces `CalendarMetadata` tbid/tbn
  strings in `PersistedCalendar`, `server/calendar/mod.rs:199-206`); carried in `PeerRegistrationRecord`
  DHT records (still signed per `rust_instructions.md` § signed DHT records); the input to binding proof.
- The `crypto_server::CryptoPublicKey` enum is made `pub(crate)` once `TbidRecord` provides the public
  surface (completes N3's "make crypto_server enum private").

### 3.10 Target diagram

```
 foretias-server                                     core-engine
 ┌─────────────────────────────────────┐            ┌──────────────────────────────────────────────┐
 │ TimeFamilyServer                     │            │ Calendar API  (record_tick, chronon(s),      │
 │  ├─ calendar: CalendarService<       │───────────▶│   record_external_attestation, fb_content,   │
 │  │      FsCalendarStorage,           │            │   enqueue)                                   │
 │  │      CommunerdLineImpl>           │            │ CalendarService<S, L>  (logic + workers)     │
 │  ├─ FsCalendarStorage ──implements──┼───────────▶│ trait CalendarStorage  ◀── InMemoryCalendarStorage
 │  │    (encrypted JSONL, LRU, Merkle) │            │ trait CommunerdLine / TbidLine  (Tbid-keyed) │
 │  └─ communerd/                       │            │ trait ProbityScores    ◀── epoch/committee   │
 │       ├─ CommunerdLineImpl ─implements┼──────────▶│ TbidRecord (BaseRecord)                       │
 │       ├─ CommunerdetteLine ─implements┼──────────▶│ LineError / StorageError (see ERROR_ARCH)    │
 │       └─ ProbityStore ──────implements┼──────────▶│                                              │
 └─────────────────────────────────────┘            └──────────────────────────────────────────────┘
 foretias-client: thin wrapper that builds CalendarService<InMemory|Fs?, PtPLine|OfflineLine> (Q3)
 No Calendar code can reach Communerd, transports, PeerPool, or PeerAddr.
```

---

## 4. Invariants preserved

1. Priority hierarchy (AGENTS.md § Calendar Active Mirroring; `server/calendar/mod.rs:3-20`) — priorities 1–2
   are synchronous calls on storage; 3–5 run on the executor and can never hold a storage lock across `.await`.
2. Type-enforced trust boundary — Storage and Line traits carry only `CleanAuthenticated<_>`.
3. Signing boundary — Calendar signs with its own key only; Communerd never signs for Calendar.
4. Communerdette invariants 1–7 — Calendar holds only `CommunerdLine`/`TbidLine` capabilities.
5. Behavior parity — every existing test in `calendar/`, `calendar_store/`, `mirror.rs`, `probity/`,
   `mirror_integration.rs`, Toppoli, and (after Local Swarm Enablement) `swarm_cli.rs` keeps passing.

## 5. Out of scope

StartStream (Group 4 Phase 4b.4c), Proof-of-Storage protocol changes, PQC genesis verification
(`clean_auth.rs` `NotYetImplemented` for `tb_version >= 1`), DHT redesign, Python/Java bindings.

## 6. Interaction with other Majors

- **Local Swarm Enablement** (TIER 1, in progress 2026-12-15; specs on branch `swarm-enablement`, not yet on
  alpha). Stream C owns `calendar/task_queue.rs`, `calendar/mod.rs`, `server/mod.rs` and wires
  `Communerd` + `Chronomatter` into the production `WorkerContext` and schedules `DoChrononAttestation`.
  This refactor rewrites exactly those files. Doing it first would (a) conflict on every Stream C file,
  (b) remove the behavior Stream C needs to prove with `swarm_cli.rs`, and (c) refactor without the only
  test that exercises the production `serve` path. Therefore: **Calendar Refactoring starts after
  `swarm-enablement` merges to alpha**, and Stream C's `swarm_cli.rs` + Toppoli attestation test become this
  refactor's regression gate.
- **AGENTS.md Group 4 deferral.** AGENTS.md forbids further mirror work until Communerdette reaches feature
  completion and the `COMBINED_GROUP4_*` files are revised to integrate with `MirrorDispatcher` /
  `CommunerdetteLine`. §3.6 and §3.8 *are* that integration. The plan gates its mirror phases on a human
  decision that this spec (plus a Group 4 revision note) satisfies the condition; it does not assume it.
- **Error Architecture** (`ERROR_ARCHITECTURE_SPEC.md`) supplies `StorageError`/`LineError` and the
  `CommunerdetteError → LineError` conversion; its Phase EA-3 precedes CR-1 (plan Gate G3).
- **Pure Rust migration** (planning) replaces the C11 core beneath `crypto_server`; it does not touch the
  Calendar surface, but if it lands first the `CalendarSigningKey` wrapper must follow its key-handle type.
- **Redundancy Elimination Phase 14** (JSON-RPC param helpers) rewrites `handlers.rs`; the mirror handlers
  touched in §3.6 should be migrated after Phase 14 to avoid double churn.

## 7. Open questions for the human

- **Q1.** Name: `TbidRecord` (RFC 430, matches `Tbid`) vs `TBIDRecord` as written in N3?
- **Q2.** Mirror eligibility: may Calendar dump history to a mirror whose TBID binding is only
  `ClaimedByDht`, or must it wait for `Verified` (which today is never reached because binding proof is
  unimplemented — that would disable mirroring until it ships)?
- **Q3.** Thin-client persistence: today `foretias-client` persists via core `Calendar::save/load`
  (`client calendar/mod.rs:34,50`). With FS storage only in foretias-server, the client loses persistence.
  Options: (a) put `FsCalendarStorage` (plaintext JSON + `.tmp` recovery) in foretias-client and the
  encrypted/LRU store in server; (b) keep a minimal file store in core-engine, contradicting "core-engine is
  logic only"; (c) client becomes memory-only. Recommendation: (a).
- **Q4.** Probity keys: should `ProbityScores` be keyed by `Tbid` (recommended) or by libp2p `PeerId` as the
  gossip layer sees peers?
- **Q5.** Is `stamp_tbid` (`calendar.rs:17`, always equal to `tbid` today) still needed, or does `TbidRecord`
  subsume it?
- **Q6.** Mirror replies: approve a signed `MirrorAckRecord` for `mirror_announce` / dump / health replies
  (§3.8), or accept unauthenticated counts for liveness-only uses (health check) as a documented exception?
