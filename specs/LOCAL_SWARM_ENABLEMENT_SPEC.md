# LOCAL_SWARM_ENABLEMENT_SPEC.md

**Scope:** Major — make a multi-process local P2P swarm of `foretias serve` processes actually
discover each other, mutually attest, and cross-verify, as promised by `HOWTO.md` §2–§4.
**Status:** Approved for implementation (2026-12-15). R8/R9 added 2026-12-15 after Stream C findings. Paired plan: `LOCAL_SWARM_ENABLEMENT_PLAN.md`.
**Authority:** This spec does not invent protocol. Every behavior below is already specified in
`CLI_SPECIFIED.md`, `FORETIAS_CLI_SPEC.md`, `COMBINED_GROUP4_SPEC.md` §5, and
`COMBINED_GROUP7_COMMUNERDETTE_SPEC.md`; this spec records where the production `serve` path diverges
from them and what must change.

---

## 1. Why this exists

A read-only reconnaissance on 2026-12-15 (rustc 1.100, alpha `7cbd295`) ran
`integration-tests/start_local_peers.py` at 3 and 10 peers and hand-launched meshes. Findings:

- Peers start, tick, and stamp/verify against the **issuing** peer.
- **No peer discovers another**, **no calendar records an external attestation**, and **a stamp issued
  by A never verifies on B** (`valid: false`, exit 0).
- Toppoli (16/16 pass) does not exercise the CLI `serve` path: it never calls `enable_p2p` or
  `register_and_discover`, and constructs servers in-process. This is how Stream 4d was recorded as
  COMPLETE in `INDEX.md` while being unwired in production.

Git history confirms the periodic attestation trigger was never implemented (no commit ever consumed
`every_n_chronons` outside tests/config) — this is unbuilt specified work, not a regression.

## 2. Requirements

### R1 — Communerd attachment (discovery prerequisite)
`cmd_serve` attaches Communerd only when `--peer` is non-empty (`main.rs` `cmd_serve`). Communerd MUST be
attached whenever any P2P intent is expressed: `--peer`, `--known-servers`, `--p2p-listen`,
`--p2p-dial`, or `--dht-bootstrap`.

### R2 — DHT self-registration actually happens
Per `CLI_SPECIFIED.md` "Known Servers Flow": dial known servers, then self-register in the DHT and
discover peers. Today:
- the local listen multiaddr is copied once at swarm start (still `None`) instead of being shared/updated
  (`communerd/mod.rs` `_local_multiaddr_arc`), and `NetworkEvent::ListenReady` is ignored;
- `register_and_discover` therefore always errors, and `main.rs` discards both the bootstrap and
  registration results with `.ok()`.

Required: the listen address MUST be known before registration (wait for `ListenReady` with a bounded
timeout); registration/bootstrap failures MUST be logged at WARN with cause (never silently dropped);
registration SHOULD be retried with backoff so late-joining peers still register.
Records remain signed per `rust_instructions.md` (signed DHT records, `canonical_payload`).

### R3 — `--known-servers` semantics (resolved by existing spec)
`CLI_SPECIFIED.md` defines `--known-servers host:port` as an address dialed via libp2p
(`SwarmCommand::Dial`; example `192.168.1.1:9901`, a P2P port). The code follows this. The **script and
HOWTO are wrong** (they pass RPC ports). Fix the tooling/docs, not the code. Help text SHOULD say
"libp2p host:port of a known server". `FORETIAS_HOWTO_SPEC.md:85` is corrected accordingly.

### R4 — Mutual attestation is scheduled and wired in production
Per `COMBINED_GROUP4_SPEC.md` §5 ("Initiation is local"; "Calendar enqueues these tasks based on
`MutualAttestConfig.every_n_chronons`"):
- the production worker pool MUST be constructed with `Communerd` and `Chronomatter` handles
  (today `start_default_pool_with_dispatcher` passes `None, None`, so every attestation handler skips:
  log `verify_fb_recorded: no Communerd in WorkerContext`);
- Calendar MUST enqueue `DoChrononAttestation` every `every_n_chronons` ticks (from
  `--mutually-attest-every-chronons`, currently read only by the startup banner) against peers selected
  from the peer pool, via `CommunerdetteLine` only;
- received FB/GNF evidence MUST enter Calendar only as `CleanAuthenticated<R>` through Communerdette's
  Take 3 gate, and be recorded so `inspect-attestations` shows a non-zero count;
- priority invariant (calendar/mod.rs doc; AGENTS.md): attestation is priority 3 and MUST NOT block
  tick recording or local verify.

### R5 — Cross-peer verify works and cannot panic
- The client (`foretias-client` `verify_remote`) MUST send `cross_node: true` when the stamp's TBID is not
  the server's own (or always, letting the server decide); the CLI MUST report the server's actual
  method/note rather than hard-coding `"method": "remote"`.
- `tokio::runtime::Handle::current().block_on(...)` inside handlers that run within the per-connection
  current-thread runtime (`handlers.rs` cross-node verify, route_stamp, `status`; also reachable from
  libp2p inbound) MUST be eliminated (make handlers async or restructure). A failing regression test MUST
  reproduce the panic first.
- `verify-with-proof` against a non-issuing peer MUST fetch the slice **by TBID**, check
  `records[0].tbid == foretis.tbid`, and return an **error** (not `false`) on mismatch/unavailability.

### R6 — Operability for local swarms
- `serve` MUST persist the calendar on SIGTERM as on SIGINT.
- Per-peer state MUST NOT collide on one host: MirrorStore path derives from `--persist-path`
  (not the fixed `/tmp/foretias-mirrors`); log destination SHOULD be per-peer or configurable; ANSI color
  disabled when stdout is not a TTY.
- `--max-discovered-peers` MUST be honored (currently ignored `_max_peers`).
- Normal client disconnects MUST NOT log at ERROR; `NoPeersSubscribedToTopic` heartbeat failures SHOULD
  be rate-limited/DEBUG.
- A `foretias status --server host:port` CLI subcommand exposes the existing `status` JSON-RPC (peer
  count, tick, TBID) so tooling stops POSTing HTTP to a Noise port.

### R7 — Tooling and docs
`start_local_peers.py`: honor `$CARGO_TARGET_DIR`/`cargo metadata` for binary discovery; pin per-peer
`--p2p-listen` ports and pass `--known-servers` as libp2p addresses; use `foretias status` for `peers`;
always shut down peers on EOF/exception (`finally`/`atexit`); send SIGINT or rely on R6 SIGTERM; unique
stamp filenames; summary counts. Correct `HOWTO.md` and the `AGENTS.md` CLI section (flag spellings,
`verify-with-proof`, persisted file names, output shapes) to match the binary.

### R8 — Genesis verification restored (Take 3 gate)
`UnverifiedSignatureEnvelope<ChrononRecord>::verify(crypto, None)` (core-engine `clean_auth.rs` ~592) returns
`NotYetImplemented` for every `tb_version >= 1` genesis, which is what production Chronomatter creates — so no remote
chronon chain (and no attestation evidence anchored on it) can become `CleanAuthenticated` in production. This is a
**regression**, not new protocol: `TBID_SPHINCS_KEY_PLAN.md` Tasks 2.3–2.4 specified and (2026-05-10) implemented
`verify_genesis_signature` over `tbid.raw_bytes() || tick_be || per_tick_public_key` with the TBID dual-key; when
`CHRONON_RECORD_CLEANUP_SPEC.md` Fix 3 moved the genesis signature into `forward_foretis`/`backward_foretis`
(signing side: `chronomatter/mod.rs` `build_genesis_with_pqc`), the verifier was not carried over.
Required: verify the embedded genesis signature against the record's TBID (both halves of the dual key) and the
Ed25519 auto-attestation signature, reject on any mismatch, with KAT-style tests (valid genesis, tampered pubkey,
tampered TBID, truncated/over-long signature, wrong tb_version). Also report what binds a `tb_version == 0` genesis to
its TBID (today: only "public_key non-empty") and fix or flag.

### R9 — Stamp ↔ tick correspondence for attestation fetches
> **Superseded (2026-12-28)** for oscillator (and future event) sources by `CHRONON_SYNCHRONICITY_SPEC.md` §3 and
> §8.2 (B1, branch `chronon-b1`): a stamp no longer mints a chronon; it is signed by the open chronon's pen and record
> k+1 commits pen k's stamp count. "A stamp is its own chronon" remains true only for the `Serialized` source.
Stream C observed that each stamp consumes a chronon number that never gets a tick record, so fetching "the tick that
produced a stamp" returns the next tick. Determine the intended Chronomatter semantics (stamps vs ticks vs
`chronon_stamp_count`; AGENTS.md MISC: an expiring chronon is cryptographically disabled from making additional
stamps after producing its forward_foretis) and make the attestation fetch path use the correct record, without
changing signing semantics unless the spec requires it.

## 3. Acceptance (the definition of done)
A multi-process integration test (`foretias-server/tests/swarm_cli.rs`, using
`env!("CARGO_BIN_EXE_foretias")`, `#[ignore = "swarm: multi-process, ~60s"]` like Toppoli) that:
1. starts 3 `serve` processes with pinned P2P ports and `--known-servers` pointing at peer 0;
2. waits (bounded) until each reports ≥1 discovered peer via `foretias status`;
3. stamps on A and verifies on B and C with `verify` and `verify-with-proof` → valid/verified true;
4. after N chronons, each calendar shows ≥1 external attestation (`inspect-attestations`);
5. kills one peer; survivors still verify existing stamps; SIGTERM'd peer's calendar is persisted.
This test MUST be written first and observed failing.
Plus: `start_local_peers.py --peers 10` scripted run shows non-zero peer counts and cross-verify success.

## 4. Out of scope
StartStream / MirrorDispatcher extensions (Group 4 deferred; gated by AGENTS.md on a Group 4 spec
revision), DHT shared-key
last-writer-wins redesign (record as a finding if observed), bindings.

## 5. Flagged decisions (awaiting human confirmation)

- **D1 — Slice anchoring (BLOCKING acceptance §3 steps 3–4).** `gate_chronon_records` verifies the first record of
  every fetched slice as genesis (`verify(crypto, None)`); a mid-chain first record fails (`ChainBreak`). The spec'd
  model (`COMBINED_GROUP7_COMMUNERDETTE_SPEC.md` §19.6/§19.9/§19.10: Communerd envelope fast gate + Calendar-signed
  slice checked against the family's `calendar_tbids`) is unbuilt (no response envelope signature, no
  `ResolvedFamily` routing). Options: (a) interim fetch-from-genesis with a per-TBID cached authenticated head (no new
  protocol; trust rooted in the TBID genesis signature, R8); (b) build §19.6/§19.9 now; (c) ship with cross-peer
  verify/attestation returning explicit errors. Relaxing the idx==0 rule or `from_trusted` on remote data is NOT an
  option. Client-side `verify-with-proof` has the same anchoring question (it checks `records[0].tbid`, a
  server-supplied field — not authentication).

  **D1 resolution (human-approved option (a); Stream G, 2026-12-24).** Interim fetch-from-genesis with a per-TBID
  cached authenticated head, behind an anchoring interface; no new wire protocol.
  - core-engine `foretias/chain_walk.rs`: sans-I/O `ChainWalk` + `walk_forward` / `walk_to`. A walk starts at genesis
    (`verify(crypto, None)`, the R8 gate) or at a record an earlier walk authenticated, and admits each fetched record
    only through `verify(crypto, Some(head))`. The idx==0 genesis rule is unchanged and nothing uses `from_trusted`.
    `ChrononDigest` = SHA-256 over the signed fields (excludes `external_attestations`, appended after signing).
  - foretias-server `communerd/chain_anchor.rs`: `ChainAnchor` (today only `GenesisWalk`; a signed-checkpoint scheme
    becomes another variant) and `ChainAnchorCache`, owned by Communerd and reached by Communerdette through
    `CommunerdetteHost::host_chain_anchors`. Per TBID it keeps ≤16 checkpoints (every 1024th chronon passed and each
    walk's final head; lowest evicted), for ≤256 TBIDs (LRU). A fetch starts from the nearest checkpoint *strictly
    before* the target — a checkpoint is never handed out, only used as a walk's `prev` — or from genesis; pages are
    1000 records (server limit 10 000); the whole walk is bounded by the call timeout (15 s). A fetched record whose
    digest differs from a checkpoint of the same chronon (or a `latest` reply that differs from the walked record) is
    `CommunerdetteError::Equivocation`, logged at ERROR; the cache is left unchanged. A walk *from* a checkpoint can
    only detect a fork as a broken link (`CleanAuth`), which also fails closed.
  - `get_chronon` (now exact-chronon), `get_calendar_slice`, `get_latest_chronon` and `stamp` (its producing-record
    fetch) all go through the anchor; attestation and cross-node verify use these line methods.
  - Client `verify-with-proof` walks the stamp TBID's chain from genesis with the same core-engine walker
    (`ForetiasError::ProofUnavailable` on any chain failure); the server-supplied `tbid` field is no longer trusted.
  - Walking from genesis remains supported and tested (fresh cache, evicted TBID, target below every checkpoint).
  - Cost: see the Stream G report (`chain_walk::tests::measure_first_contact_walk_cost`).
- **D2 — Attestation peer selection (Stream C):** round-robin over sorted verified-DHT-registered TBIDs, excluding self.
- **D3 — Attestation evidence placement (Stream C):** initiator stores the remote's verified stamp on its own latest
  tick ≤ its own stamp; remote tick fetched as `remote_chronon - 1` (heuristic, to be replaced by R9).
- **D4 — Calendar signature not transmitted (Stream C):** Calendar signs its attestation stamp but §5.5 defines no
  wire field; existing behavior kept.
- **D5 — Wire/behavior changes (Stream B):** new request params `tbid`, `latest` on `get_calendar_slice`; new result
  fields `owner_tbid`, `p2p_enabled`; client always sends `cross_node: true`; `verify()` now returns an error (not
  `Ok(false)`) when the server omits `valid` or the owner is unreachable; `valid: false` only for signature/content
  failures; new `ForetiasError::ProofUnavailable`.
- **D6 — Single FIFO task queue (Stream C):** attestation and mirror tasks share one queue (no priority ordering);
  attestation is skipped (not queued) when its concurrency cap is hit.
- **D7 — DHT registration signer (Stream A):** `PeerRegistrationRecord`s were signed with Communerd's random key and so
  always failed `validate_peer_registration` (which verifies against the claimed TBID's Ed25519 half). Chronomatter
  (the TBID owner) now signs them with the Ed25519 half of its TBID signature (first 64 bytes). Consistent with
  `rust_instructions.md` and the signing boundary; conflicts with the `SAFETY.md` key table that lists a Communerd
  "DHT registration key". Alternatives: give Communerd its own TBID (§19.2–19.4 model, larger), or unsigned records
  (rejected).
- **D8 — Shared `/foretias/{ns}/peers/v1` key is last-writer-wins (Stream A):** discovery is incomplete (3 peers: not
  full mesh within 60 s; 10 peers: each found 1–6 of 9). Mitigated (lookup before publish); redesign (per-peer keys or
  provider records) needs a decision.
  - **D8 resolution (Stream H, 2026-12-24; human-approved "fix now").** No two families write the same record key.
    Each registered family `start_providing`s the provider key `/foretias/{ns}/registry/v1` and PUTs its signed
    record under `/foretias/{ns}/peer/{peer_id}/v1` (plus the existing `/foretias/{ns}/tbid/{tbid}/v1`); the shared
    `/peers/v1` key is no longer written or read. Discovery = `get_providers(registry)` → `get_record` each provider's
    per-peer key → `registration::accept_peer_record` (4 KiB cap, strict decode, unchanged signature validation by
    the claimed TBID's owner over `canonical_payload()`, record `peer_id` must equal the key's PeerId so a replayed
    record of another family is rejected) → admit. Registration is confirmed by a PUT of the node's own per-peer
    key. Value and provider records expire after 5 min (`REGISTRATION_TTL`) and are refreshed with the 60 s D9
    re-publish (kad provider republication also 60 s); `max_providers_per_key` raised 20 → 64 (libp2p silently drops
    providers beyond the cap). Legacy unsigned records are now **rejected** (legacy-compat window closed) and a TBID
    must parse as a 96-byte TBID. Result: `swarm_cli` stage (a) asserts full mesh; `start_local_peers.py --peers 10`
    reached 9/9 for every family in 5/5 runs within 2.6–17.2 s of launch (25 peers: 24/24 within 23 s).
    Why provider records + per-peer keys rather than alternatives: a provider record carries no payload in
    libp2p-kad 0.48 (libp2p 0.56), so it alone cannot carry the signed binding; keying the value record by PeerId
    lets a provider hit be resolved without knowing the TBID in advance.
- **D9 — Kademlia forced to server mode; registration retries never stop (capped 30 s backoff, re-publish 60 s,
  lookup 15 s) (Stream A).**
- **D10 — Attestation counts clock chronons only (Stream I, interim option A; option B pending human).**
  Today `Chronomatter::stamp` mints a chronon per stamp (a stamp is its own chronon, R9). Counting every recorded
  chronon toward `every_n_chronons` (R4) created a feedback loop: each attestation's local and remote stamps
  minted chronons that scheduled further attestations (~35 chronons/s at a 1 s chronon in a 10-peer run).
  Resolution (A): R4's "every `every_n_chronons` ticks" means **clock (daemon) chronons**; Calendar schedules
  from `TickObserver::on_clock_chronon`, never from stamp-minted chronons. Stamp semantics unchanged.
  Still open: a remote peer can grow a family's chain by sending `stamp` requests (FORETIAS_2_P2P_5
  "tick-rate exhaustion"). Option (B), timer-driven chronons with many stamps per pen (FORETIAS_2_P2P_2 §7
  @human note), conflicts with older per-stamp tests and R9; recommended to land with the CNSA 2.0 record
  format v2 (Merkle-batched stamps), which already has that shape. Human decision pending.

### Human confirmations (2026-12-28)
- P1: snapshot candidate approved (accepted byte-identical to the reviewed diff).
- P2: Noise 3a/3b merge, rejection of unsigned DHT registration records, and the recommended D2–D9 defaults confirmed.
- P3: a TBID-owner-signed DHT registration naming the PeerId is accepted as the binding proof for
  `stamp_my_chronon` on libp2p.
- P4 / D10: the human defined the chronon as the smallest unit of time of a time being; all events between clock
  ticks are signed to that chronon (optionally ordered by a stamp sequence number). Option (B) is therefore the
  intended semantics; D10's (A) is an interim. Follow-up Major: `specs/CHRONON_SYNCHRONICITY_SPEC.md`.
