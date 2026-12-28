# CHRONON_SYNCHRONICITY_SPEC.md

**Major:** Chronon Semantics and Synchronicity
**Paired plan:** `specs/CHRONON_SYNCHRONICITY_PLAN.md`
**Status:** DRAFT (Specify, initial draft). Not approved for execution. Open questions are in §O.
**Created:** 2026-12-28, from alpha `8a3af69`, on branch `chronon-sync-spec`.
**Human input (binding):** the human's statement of 2026-12-28, quoted in §0.2, and the decision recorded as
P4 / D10 in `LOCAL_SWARM_ENABLEMENT_SPEC.md` §5 "Human confirmations".
**Related specs:** `CNSA2_PQC_MIGRATION_SPEC.md` (record format v2, Merkle-batched stamps, checkpoints),
`FORETIAS_USE_CASES_SPEC.md` (Grade of Service ladder, scale classes), `COMBINED_GROUP4_SPEC.md` §5 and
`COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md` (GNF/FB mutual attestation), `FORETIAS_2_P2P_2_direct_p2p_mutual_attestation.md`
§6–§7, `FORETIAS_2_P2P_5_hardening.md` §3 (tick-rate exhaustion), `FORETIAS_2_P2P_7_collision_detection.md`,
`FORETIAS_2_P2P_8_epoch_consensus.md`, `foretias-v1.md` §2.

> **How to use this document.** §0–§2 state the human's words, the summary of decisions, and today's state.
> **Part I** (§3–§8) defines what a chronon is, how a family declares its chronon, how the meaning is shown to
> people, how families relate their chronons to each other, and how the code migrates from "a stamp is its own
> chronon" to the defined meaning. **Part II** (§9–§16) defines the progression of attestation levels L0–L4,
> including the coordination protocol for n parties. §17 covers scale classes, §18 security, §O open questions,
> §R references. Paths are relative to the repository root unless they start with a crate name, in which case
> they are relative to `p2p/`. "v1 format" means today's Ed25519 records (`tb_version` 0/1); "v2 format" means
> `tb_version = 2` from the CNSA Major.

---

## 0. Origin

### 0.1 Why this Major exists

Local Swarm Enablement Stream I (D10) found that a stamp mints its own chronon (R9), so attestations scheduled
attestations, and a remote peer can grow any family's chain at will by sending `stamp` requests
(tick-rate exhaustion, `FORETIAS_2_P2P_5_hardening.md` §3.2). Stream I fixed the feedback loop with an interim
(option A: attestation counts only clock chronons). The human then defined the chronon (option B), and asked
for three chronon requirements and a progression of attestation levels. This Major specifies both.

### 0.2 The human's words (2026-12-28, binding)

> "A Chronon has always been the smallest unit of time for a time being. Between clock ticks, every single event
> is signed to that chronon and is largely indistinguishable from each other (although optionally ordered due to
> stamping mechanism where we attach a sequence number to the stamps). Unless we defined something else for that
> purpose, that should be the meaning of a chronon. It is as yet undecided whether chronon should be
> standardized. But AT LEAST, 1.) each time family should share the same chronon concept, and 2.) the meaning of
> the chronon is explained to human, 3.) developing system to communicate different chronons between time
> families. I'll give one particular example, is that supposing a spaceship is traveling and repeatedly
> slingshotting around large stars and speeding up. The chronon for a time family ON the spaceship is
> essentially 'the best our electronics can keep time' (as it almost always is, but one can also imagine a
> chronon that ticks in response to an external physical event). But if that time family is mutually attested
> with other devices, its chronon may not behave in a linear way that we expect them to, due to relativistic
> effects. But nonetheless, those chronons can be described and operated on by time families. Another project
> is to work on a progression of mutual attestations. There is single direction attestation, mutual
> attestations, and we want to start to introduce synchronicity features: this is where two time families
> arrange to both stamp their stamps during their next respective chronon, not only with their own stamps, but
> also with a shared secret key; it indicates that two chronons are roughly synchronized and that extra stamp
> proves it. And we want to introduce n-way mutual attestation, and after that n-way synchronicity. Something
> needs to be worked out, à la 2PC or other strategies for dealing with network communication issues."

Requirements derived from it, used as traceability tags throughout:

| Tag | Requirement | Where |
|---|---|---|
| HC-1 | A chronon is the smallest unit of time of a time being; every event between clock ticks is signed to that chronon | §3 |
| HC-2 | Stamps within a chronon may carry a sequence number (optional ordering) | §3.3 |
| HC-3 | Every time family shares one chronon concept | §5 |
| HC-4 | The meaning of a chronon is explained to people | §6 |
| HC-5 | Families can communicate and operate on each other's (different, possibly non-linear) chronons | §7 |
| HC-6 | Standardisation of the chronon stays undecided; the design must allow a later standard | §7.8 |
| HC-7 | Attestation progression: single-direction → mutual → pairwise synchronicity → n-way mutual → n-way synchronicity | Part II |
| HC-8 | Coordination under network failure ("à la 2PC or other strategies") | §14 |

---

## 1. Summary of Decisions and Recommendations

1. **Normative chronon (§3).** A chronon is the interval of a time being's history between the event that opens
   it (its pen becomes the current pen) and the event that closes it (its pen makes its last signature and is
   cryptographically disabled). Every stamp made in that interval belongs to that chronon. Chronon numbers are a
   sequence, not a clock reading. Stamps inside one chronon are ordered only by an optional per-chronon
   sequence number; that order is attested by the chronomatter, while the chronon number is the forward-secure
   claim.
2. **Three clock sources (§4):** `Oscillator` ("the best our electronics can keep time"), `Event` (a chronon
   closes when a declared external physical event occurs), and `Serialized` (a chronon per stamp, the
   `serialized = True` mode of `foretias-v1.md` §2.1). A fourth, `Derived`, names a child family whose chronon is
   anchored in a parent family (the hierarchical families of `CNSA2_PQC_MIGRATION_SPEC.md` §7.4).
3. **Chronon descriptor (§5).** Each family publishes one signed `ChrononDescriptor` (source, nominal length,
   bounds, stability, discipline, reference-frame notes, origin claim). All time beings of the family endorse the
   same descriptor hash (HC-3). Changes are new descriptor versions that take effect at a chronon committed in
   the chain; history keeps every version.
4. **Human-facing output (§6).** `verify` and friends say, in words and in JSON, which family, which chronon,
   what that family's chronon is, what is self-asserted, and what other families bound.
5. **Inter-family mapping (§7).** Every attestation is a causal constraint between two timelines. A mapping
   between two families is the monotone envelope of all such constraints, never a fitted line. Rate ratios are
   published as intervals over stated windows, with the evidence that produced them. This works without any
   assumption of linearity, so the slingshotting spaceship and event-driven chronons are ordinary cases.
6. **Migration to (B) (§8). Recommendation: do (B) now in the v1 format ("B1"), with a small inbound-stamp rate
   limit, and let the CNSA v2 format inherit the semantics.** B1 is a medium-sized change (about 3–5 agent-days
   including tests) that closes tick-rate exhaustion structurally, makes attestation evidence placement exact,
   and turns the R9/F4/F5 tests into semantic tests that carry over to v2. The v2 format remains the place where
   the *set* of stamps in a chronon becomes committed (Merkle root); B1 does not attempt that. If the human prefers
   to wait for v2, the rate limit of §8.6 is the interim and is specified completely.
7. **Attestation levels L0–L4 (Part II).** L0 one-way, L1 mutual (existing), L2 pairwise synchronicity, L3 n-way
   mutual, L4 n-way synchronicity. Synchronicity is proved by causality, not by trusting clocks: a **round
   manifest** that contains the opening evidence of every participant's current chronon, and that every
   participant stamps inside that same chronon, is an event that lies inside all of those chronons. The shared
   secret (ML-KEM-1024 → HKDF/HMAC-SHA-384) adds live participation, exclusive pairing and unlinkability until
   it is revealed; commit–reveal makes the round checkable by third parties.
8. **Coordination for L3/L4 (§14). Recommendation: best-effort rounds with an explicit partial outcome, driven
   by a rotating coordinator, with no atomic commit.** Safety comes from the evidence (each stamp is
   independently true and causality cannot be forged), so 2PC/3PC/Paxos-style agreement buys nothing for safety
   and costs liveness. Coordinator failure, partitions, Byzantine withholding and coordinator equivocation can
   only shrink the successful subset, never create a false synchronicity claim. Outcomes are graded from the
   subset that has evidence.
9. **Sequencing (plan).** B1 + rate limit → descriptor and human output → mapping → L0 → L1 adjustments → (CNSA
   v2 Phase 4 lands) → L2 → L3 → L4. L2–L4 security claims depend on v2's committed stamp set; they are not built
   on the v1 format.

---

## 2. Current State (alpha `8a3af69`)

### 2.1 What the code does

- `Chronomatter::stamp` (`core-engine/src/chronomatter/mod.rs` ~407): takes the production lock, advances the
  chronon counter (`current_tick.fetch_add(1)`), increments `chronon_stamp_count`, generates the pen for the new
  chronon k, signs the `ForetisRecord` with pen k, builds chronon record k (whose auto-attestation blob carries the
  stamp count, so record k counts its own stamp), and notifies the observer. **A stamp is its own chronon (R9).**
- `Chronomatter::daemon_tick` (~576): same production lock; advances the counter, generates the pen, builds the
  record, notifies `on_tick_advance` and then `on_clock_chronon` (Stream I). Only the clock produces clock
  chronons.
- In the v1 format, record k is produced when chronon k **opens**: it carries pen k's public key, a forward
  signature by pen k−1 and a backward signature by pen k, both over the auto-attestation blob
  (`tick.rs` `auto_attestation_blob_with_count`). Pen k therefore signs: every stamp of chronon k, record k's
  backward signature, record k+1's forward signature (the handover). After that it is evicted (REQ-Z4.3 keeps
  only current + previous).
- `ForetisRecord::signing_chronon()` (`tick.rs` ~242) returns `chronon_number`; the record holding the key that
  signed a stamp at k is record k. `tick::verify` fetches record k and checks the pen-k signature.
- Calendar schedules attestation from `on_clock_chronon` (`calendar/attestation.rs`). The attestation handler
  (`calendar/task_queue.rs` ~480–600) fetches the remote's latest record, stamps it locally (minting a local
  chronon), sends the local foretis to the remote for stamping (minting a remote chronon), fetches the remote
  record `signing_chronon()`, and records the remote stamp on the local latest record ≤ the local stamp's chronon
  (D3).
- `metrics.rs` defines `StampsRateLimited` / `stamps_rate_limited`, but **nothing increments it**: there is no
  inbound stamp rate limit.
- With `chronon_ns == 0` the daemon does not start (`start_daemon` warns and returns); stamps then mint
  chronons, which is the `serialized = True` mode of `foretias-v1.md` §2.1.

### 2.2 Specs that disagree today

| Source | Says | Status after this Major |
|---|---|---|
| `foretias-v1.md` §2.1 | non-serialized: daemon advances chronons, `stamp()` signs under the current chronon; serialized: chronon advances only on stamp | **Kept.** §3–§4 make it normative and add the descriptor. |
| `foretias-v1.md` §2.2 | chronon number = nanoseconds since Unix epoch | **Superseded** (already divergent, `FORETIAS_USE_CASES_SPEC.md` G17): the number is a sequence; wall-clock claims are separate fields (§3.4). |
| `FORETIAS_2_P2P_2` §7 (@human note) | timer-driven chronons, many stamps per chronon key | **Kept** (this is (B)). |
| `FORETIAS_2_P2P_5` §3.2 | tick advance is timer-driven, not stamp-driven | **Kept**; B1 implements it. |
| `LOCAL_SWARM_ENABLEMENT_SPEC.md` R9 | a stamp is its own chronon | **Superseded** for oscillator/event sources; true only for `Serialized`. |
| `SCOPE_REDUCTION_SPEC.md` F5, `RUST_THREE_LEVEL_INSTANTIATION_SPEC.md` F4/F5, `THIN_CLIENT_SPEC.md` F5 | two stamps produce different `tick_number`; tick increases with each stamp | **Superseded** (§8.3); replaced by "different foretis; chronon non-decreasing". |
| `COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md` glossary | "One chronon = one tick on a Calendar's chrononchain. There is no wall-clock cadence in Foretias semantics" | Compatible: a chronon is a tick of the chain; its relation to physical time is what the descriptor declares (§5). |

---

# PART I — CHRONON SEMANTICS

## 3. Normative Definition

### 3.1 Definitions

- **Pen.** The one-chronon signing key of a chronomatter (`CNSA2_PQC_MIGRATION_SPEC.md` §17 calls it `sk_n`;
  the v1 code calls it the per-tick keypair).
- **Opening event `S_X(k)`.** The event in family X's history at which pen k becomes the current pen and the
  chain commits to it. In the v1 format this is the production of record k (it carries `pk_k`). In the v2 format
  it is the production of record k−1's close (which commits `H(pk_k)`; `CNSA2_PQC_MIGRATION_SPEC.md` §13.3).
  The record produced at `S_X(k)` is called the **opening evidence** of chronon k, written `open(X, k)`.
- **Closing event `E_X(k)`.** The event at which pen k makes its last signature and is then cryptographically
  disabled. In v1 this is pen k's forward signature on record k+1; in v2 it is pen k's close signature. In both
  formats `E_X(k)` coincides with `S_X(k+1)`: the chain has no gaps between chronons.
- **Chronon k of X.** The part of X's history from `S_X(k)` to `E_X(k)`.
- **Stamp.** Any event a chronomatter signs on behalf of anyone (a client's content, another family's record,
  a synchronicity round value, an internal attestation).

### 3.2 Normative rules

- **C-1 (smallest unit; HC-1).** The chronon is the smallest unit of time of a time being. The chain makes no
  forward-secure statement about time finer than one chronon.
- **C-2 (membership).** A stamp belongs to chronon k if and only if it is signed (v1) or committed (v2, Merkle
  leaf under the close root) by pen k. Every stamp made between `S_X(k)` and `E_X(k)` belongs to chronon k.
- **C-3 (chronons advance only by the declared source).** For `Oscillator` and `Event` sources, chronons advance
  only by that source (§4). A stamp request never advances the chronon. Only the `Serialized` source advances
  the chronon per stamp.
- **C-4 (disablement).** At `E_X(k)` pen k is cryptographically disabled. No signature by pen k may exist that
  was made after `E_X(k)`. (Proving this to third parties requires the v2 committed stamp set; in v1 it is a
  property of honest software, `FORETIAS_USE_CASES_SPEC.md` §2.1 and G7.)
- **C-5 (what a stamp proves).** A stamp in chronon k proves that the stamped content existed no later than
  `E_X(k)`, and that it is ordered after every stamp of chronons < k and before every stamp of chronons > k in
  X's chain. It does not prove a lower bound unless the content embeds something unpredictable (§7.2, UC-L1-14).
- **C-6 (chronon numbers are a sequence).** Chronon numbers start at 1 (genesis) and increase by 1. They are not
  clock readings. Any relation to physical time comes from the descriptor (self-declared, §5) and from other
  families (witnessed, §7).
- **C-7 (indistinguishable within a chronon; HC-1).** Within one chronon, all stamps carry the same forward-secure
  time. Any finer claim (sequence number, claimed receive time) is attested by the chronomatter only, and is
  labelled as such everywhere it is shown (§6).

### 3.3 Sequence numbers within a chronon (HC-2)

- **C-8.** A chronomatter MAY attach to each stamp a per-chronon sequence number `seq` (0, 1, 2, … in the order
  it accepted the stamps). In the v2 format this is `StampLeafV2.leaf_index` and is mandatory, because the
  Merkle tree needs it (`CNSA2_PQC_MIGRATION_SPEC.md` §14.2). In the v1 format the `ForetisRecord` has no field
  for it; B1 does not add one (it would change the postcard encoding and the Stream E KAT), and ordering inside a
  chronon in v1 is the claimed `time_being_reference_time` only (§8.3 item 11, Q3).
- **C-9.** `seq` order is a claim of the chronomatter. In v2 it is bound by the close signature (the chronomatter
  cannot reorder a closed chronon without equivocating), but it is still the chronomatter's own order, not a
  witnessed one.
- **C-10.** Within one chronon, a chronomatter accepts the same `(content_hash, echo)` pair at most once per
  client request; a repeated identical request in the same chronon is a separate stamp with a larger `seq` (v2) or
  a later claimed time (v1). Whether to de-duplicate instead is Q3 (it bears on `foretias-v1.md` §2.1's invariant
  "never two different signatures for the same (chronon, content_hash) pair").

### 3.4 Time fields that are not the chronon

| Field | Today | Meaning under this spec |
|---|---|---|
| `chronon_number` | sequence | the chronon (C-6) |
| `ForetisRecord.time_being_reference_time` ("UE+<ns>ns") | wall clock at stamping | chronomatter's claimed time of the stamp (C-7) |
| `ChrononRecordV2.close_time_ns` | — (v2) | chronomatter's claimed time of `E_X(k)` |
| `StampLeafV2.received_ns` | — (v2) | claimed time of receipt within the chronon |
| `ChrononRecordV2.chronon_ns` | — (v2) | nominal length in force (must match the descriptor, §5.4) |

All of these are **self-asserted** and are shown as such (§6). None of them is a forward-secure time.

---

## 4. Clock Sources

### 4.1 Kinds

| Kind | A chronon closes when … | Typical family | Notes |
|---|---|---|---|
| `Oscillator` | the local clock says the nominal length has elapsed | servers, desktops, spacecraft ("the best our electronics can keep time") | Length varies with oscillator quality, discipline (NTP, IEEE 1588 Precision Time Protocol, GNSS), load, and the local frame (relativity, §7.6). |
| `Event` | a declared external physical event is observed (e.g. a pulsar pulse train count, a detector trigger, a sensor threshold, a PPS edge from an external reference, a mechanical revolution) | scientific instruments, sensors, IoT | Lengths may be very irregular. The descriptor names the event and the expected bounds, if any. A minimum length MAY be enforced to bound chain growth (§4.3). |
| `Serialized` | a stamp is made (one chronon per stamp) | embedded loggers, the v1 "serialized" mode, tests | Chain growth equals stamp rate. Unsafe to expose to untrusted stamp sources (§4.3, Q5). |
| `Derived` | the parent family's chronon closes, or a fixed ratio of child ticks per parent anchoring | hierarchical child families (fast components on a bus, `CNSA2_PQC_MIGRATION_SPEC.md` §7.4) | The child's chronon is defined relative to a named parent family and its descriptor. |

A family has exactly **one** clock source kind at a time (C-3). Mixed behaviour, such as today's daemon plus
per-stamp chronons, is not a valid source; it is what B1 corrects (§8).

### 4.2 How each is declared

Every source is declared by the `ChrononDescriptor` (§5). Per kind:

- `Oscillator { nominal_ns, discipline, stability }`: the nominal length; the discipline (free-running, NTP, IEEE 1588,
  GNSS, external reference, other); the claimed fractional frequency stability (§5.2).
- `Event { event_class, description, min_ns, max_ns }`: a short machine-readable class (`pps`, `pulsar`,
  `detector`, `sensor`, `mechanical`, `other`), a human description, and bounds (`min_ns` = the minimum enforced
  length, `max_ns` = a liveness bound after which the chronomatter closes anyway and records that it did so, or
  absent).
- `Serialized { max_rate_per_s }`: the maximum number of chronons per second the family accepts (a rate limit is
  mandatory for this kind if any stamp source is not local, §8.6).
- `Derived { parent: TbidFingerprint, parent_descriptor_hash, ratio }`: the parent and how the child's chronons
  relate to it (e.g. "1000 child chronons per parent chronon, nominal"); the anchoring stamps in the parent chain
  are the evidence (§7).

### 4.3 Chain-growth bounds per kind

| Kind | Who controls chain growth | Bound |
|---|---|---|
| `Oscillator` | the family's own clock | `1 / nominal_ns`, plus clock error |
| `Event` | the external world | `1 / min_ns` (enforced) |
| `Serialized` | whoever may stamp | `max_rate_per_s` (enforced by rate limit, §8.6) |
| `Derived` | the child's clock or parent | as declared; a parent bounds what it anchors |

This table is the structural answer to tick-rate exhaustion: only `Serialized` lets a stamp source grow the chain,
and it must declare and enforce a rate.

---

## 5. Family-Wide Chronon Concept (HC-3)

### 5.1 What every time being of a family must agree on

A time family has one Chronomatter (today; `COMBINED_GROUP7_COMMUNERDETTE_SPEC.md` §19 allows several members of
each role in the future). Calendar and Communerd do not own chronons; they *speak in* the Chronomatter's
chronons: Calendar's priorities and attestation cadence (`every_n_chronons`), checkpoints (`first_chronon ..
last_chronon`), the FB/GNF epoch length (`epoch_length_chronons`), Communerd's `wtdyh` answers. So the family's
chronon concept is the Chronomatter's descriptor, and every member must:

1. **Name the same descriptor** (by hash) in the FamilyRecord (k×k endorsement covers it).
2. **Use it for every chronon-denominated quantity** (attestation cadence, epoch length, checkpoint ranges,
   timeouts expressed in chronons, §14.4).
3. **Report it** wherever chronons are shown to people or peers (§6, `wtdyh`, `status`).

A family that would need two different chronon concepts (e.g. a µs component and a 60 s service) is **two
families**, the faster one `Derived` from the slower (hierarchical, `CNSA2_PQC_MIGRATION_SPEC.md` §7.4 and Q10).
If a future family has several Chronomatters, they must all declare the same descriptor hash, or the FamilyRecord
is invalid.

### 5.2 The `ChrononDescriptor`

```rust
/// Canonical encoding as CNSA2_PQC_MIGRATION_SPEC §13.4 (fixed order, big-endian, length-prefixed variable
/// fields, strict parsing). Signed by the Chronomatter's TBID key with domain label
/// "foretias/v2/chronon-descriptor" (v2) or the TBID Ed25519 half with label "foretias/v1/chronon-descriptor"
/// (B1 interim, §5.5).
pub struct ChrononDescriptor {
    descriptor_version: u32,              // 1, 2, … per family; strictly increasing
    schema_version: u16,                  // this struct's layout; 1 for this spec
    chronomatter: TbidFingerprint,        // whose chronons these are (v1: 96-byte TBID)
    effective_from_chronon: u64,          // first chronon this version governs (1 for the first)
    prev_descriptor_hash: Option<Digest>, // hash of the previous version; None for version 1
    source: ClockSource,                  // §4.2: Oscillator | Event | Serialized | Derived
    nominal_ns: Option<u64>,              // None for Event/Serialized without a nominal length
    min_ns: Option<u64>,                  // enforced lower bound on chronon length
    max_ns: Option<u64>,                  // liveness bound (chronon closed at the latest after this)
    stability_ppb: Option<u64>,           // claimed |fractional frequency error| bound, parts per 10^9
    discipline: Discipline,               // FreeRunning | Ntp | Ieee1588 | Gnss | ExternalRef | Other
    reference_frame: ReferenceFrame,      // §5.3
    origin: Option<OriginClaim>,          // claimed wall-clock time of S_X(effective_from_chronon), ± uncertainty
    human_text: String,                   // ≤ 512 bytes, UTF-8, shown verbatim to people (§6)
    extensions: Vec<(u16, Vec<u8>)>,      // tagged, for a future standard (§7.8); unknown tags preserved
}

pub struct OriginClaim { utc_ns: i128, uncertainty_ns: u64, source: Discipline }
```

Rules:

- **D-1.** Every claim in a descriptor is a **declaration by the family**, not evidence. Verifiers display it and
  use it to interpret evidence; they never treat it as a witnessed bound (§7).
- **D-2.** `stability_ppb` is a claimed bound on the rate error relative to the family's declared reference
  (§5.3). A family that violates its own declared bounds, as shown by witnessed constraints (§7.5), is reported
  (probity input, `FORETIAS_2_P2P_6_probity_gossip.md`), not punished by the protocol.
- **D-3.** `human_text` is free text written by the operator and is shown inside quotation marks, attributed to
  the family. It is never interpreted.
- **D-4.** Descriptor size is bounded (≤ 4 KiB encoded, strict parse) to keep it in DHT records and genesis.

### 5.3 Reference frame notes

```rust
pub enum ReferenceFrame {
    /// The family's own proper time: whatever its oscillator measures where it is. The normal case.
    ProperTime { body: Option<String> },               // e.g. "Earth surface", "spacecraft"
    /// The family steers its chronons to a named coordinate time scale.
    Coordinate { scale: TimeScale, steering: String }, // TT, TAI, UTC, TCB, TDB, TCL/LTC, other
    /// The family's chronons are physical events, not a time scale (Event source).
    EventDefined,
    Unspecified,
}
```

The spaceship of §0.2 declares `ProperTime { body: Some("spacecraft") }`: its oscillator measures its own proper
time, and relativistic effects appear only when its chronons are compared with other families' (§7.6). A
family steered to UTC (e.g. via GNSS) declares `Coordinate { scale: UTC, … }`. Foretias does not convert between
time scales; it records what a family claims and what others witnessed (§7).

### 5.4 Where the descriptor lives

| Format | Location | Binding |
|---|---|---|
| **B1 (v1 format)** | Served by a new `get_chronon_descriptor { tbid, version? }` JSON-RPC/libp2p method and published in the family's DHT record `/foretias/{ns}/tbid/{tbid}/v1` (the record gains a `descriptor_hash` field); signed by the Chronomatter TBID Ed25519 half (the D7 signer). The genesis record cannot carry it without a format change. | Signature by the TBID; `descriptor_version` chain via `prev_descriptor_hash`. Weak link to the chain: nothing in a v1 record commits to the descriptor (Q4). |
| **v2** | `GenesisStatementV2` gains `chronon_descriptor: ChrononDescriptor` (version 1). Each `ChrononRecordV2` gains `descriptor_hash: Sha384Digest` (48 B, 0.6% of a record) naming the version in force; a new version takes effect at the first record whose `descriptor_hash` changes, and that record's `chronon_number` must equal the new version's `effective_from_chronon`. FamilyRecord v2 lists the hash. | Signed by genesis/TBID and committed per record by the close signature. Proposed as a CNSA §13.4/§13.5 amendment (§8.5, Q4). |

- **D-5.** `ChrononRecordV2.chronon_ns` MUST equal the descriptor's `nominal_ns` when present; a mismatch is a
  verification error (`DescriptorMismatch`).
- **D-6 (versioning).** A descriptor change (e.g. a different oscillator, a discipline lost, a spacecraft changing
  frame notes) is a new version: `descriptor_version + 1`, `prev_descriptor_hash` set, `effective_from_chronon` ≥
  the chronon in which it was published. Versions are never rewritten. Verifiers interpret chronon k under the
  version whose range contains k.
- **D-7.** Changing `source` kind is allowed only between `Oscillator` and `Event`; switching to or from
  `Serialized` or `Derived` requires a new family (the chain-growth model changes, §4.3). (Q6.)

### 5.5 B1 interim signature

Until v2, the descriptor is signed with the Chronomatter TBID's Ed25519 half, with the domain label prefixed, the
same signer as DHT registration records (D7, P3). This is a new signed network record and follows
`rust_instructions.md` "signed DHT records" (canonical payload, length caps, tampered-record tests).

---

## 6. Explaining the Chronon to People (HC-4)

### 6.1 Plain-language explanation (normative text for docs, `--help`, and the HOWTO)

> **What is a chronon?** A time family keeps time by counting chronons: numbered steps, one after another. A
> chronon is the smallest step of time that family can vouch for. Everything the family stamps during one
> chronon gets that chronon's number, and the family's signing key for that chronon is cryptographically
> disabled when the chronon ends, so nothing can be added to that chronon afterwards.
>
> **What does a stamp at chronon 1 204 557 tell me?** That the content existed no later than the end of chronon
> 1 204 557 of that family, and that it came after everything the family stamped in earlier chronons. It does not
> tell you, by itself, what time it was on your clock.
>
> **How long is a chronon?** Each family says what its chronon is: for most families, "about 60 seconds by our
> computer's clock"; for some, "one pulse of an external signal"; for a few, "one chronon per stamp". That
> statement is the family's own claim.
>
> **How do I know what time it really was?** Other families witness the chain. Each witness says, by its own
> chronons, when it saw this family's chain. When several independent witnesses agree, you get a bound on when
> the stamp was made, stated by their clocks, not only by the issuer's.
>
> **Why can't chronons just be seconds?** Clocks disagree: they drift, they are set wrong, and in fast-moving or
> distant places (a spacecraft, another planet) time itself passes at a different rate. Foretias never pretends
> two clocks are the same. It records what each family claimed and what others saw, and it shows you both.

### 6.2 What `verify` output must say

Every verify-like command (`verify`, `verify-with-proof`, the future `grade` of `FORETIAS_USE_CASES_SPEC.md`
§3.5) adds a `chronon` object and an `explanation` string. JSON (field names normative):

```json
{
  "valid": true,
  "chronon": {
    "family": "tf-3fa1c09e…",
    "chronomatter": "<fingerprint or TBID hex>",
    "number": 1204557,
    "seq": 12,                                   // v2 only; omitted in B1
    "final": true,                               // the chronon has closed (pen disabled)
    "descriptor": {
      "version": 1, "hash": "<hex>",
      "source": "oscillator", "nominal": "60 s", "discipline": "ntp",
      "stability": "±50 ppm (claimed)", "frame": "proper time, Earth surface",
      "text": "\"Rack 4 server, chrony to pool.ntp.org\""
    },
    "claimed": {                                 // self-asserted by the issuer
      "stamp_time_utc": "2026-12-28T14:03:41.208Z",
      "chronon_start_utc": "2026-12-28T14:03:00Z ± 0.5 s",
      "chronon_end_utc":   "2026-12-28T14:04:00Z ± 0.5 s"
    },
    "witnessed": {                               // from §7 constraints; empty at GoS-0/1
      "no_later_than": [ { "by_family": "tf-77b2…", "their_chronon": 88123, "their_claimed_utc": "2026-12-28T14:05:12Z" } ],
      "no_earlier_than": [],
      "synchronous_with": []                     // L2/L4 rounds (Part II)
    }
  },
  "explanation": "Stamped by family tf-3fa1c09e… in its chronon 1 204 557 (closed). This family's chronon is, in its own words, about 60 s of an NTP-disciplined server clock (claimed stability ±50 ppm). The family's clock puts that chronon at 2026-12-28 14:03:00–14:04:00 UTC (±0.5 s, self-asserted). Family tf-77b2… witnessed this chain by its chronon 88 123, which its clock puts at 14:05:12 UTC. The content therefore existed no later than then, according to that witness."
}
```

Rules:

- **H-1.** Self-asserted values and witnessed values are in separate objects and separate sentences. The word
  "claimed" or "self-asserted" appears next to every self-asserted time.
- **H-2.** Never print a single unqualified wall-clock time for a stamp. Print an interval, with whose clock.
- **H-3.** Witness times are reported in the witness's chronons first, its claimed UTC second.
- **H-4.** When the chronon has not closed (`final: false`), say so: "the family's key for this chronon is still
  active; the stamp becomes final when chronon N ends."
- **H-5.** `Event` and `Serialized` sources get their own sentence: "This family's chronons are triggered by
  <event description>; their length is not a fixed time." / "This family starts a new chronon for every stamp."
- **H-6.** Human-readable CLI output (non-JSON) prints the `explanation` string; JSON output prints both.
- **H-7.** B1 families without a published descriptor print "this family has not declared its chronon" and no
  claimed chronon interval.

---

## 7. Communicating Chronons Between Families (HC-5)

### 7.1 Principle

Two families never share a clock. What they can share is **evidence of causality**: if family A signed, in its
chronon j, something that could only exist after family B's chronon k began, then B's chronon k began before A's
chronon j ended. Each such fact is a constraint between the two timelines. A mapping between two families is
what all their constraints jointly allow, and nothing more. Causal precedence is the same for every observer in
relativity, so these constraints remain valid for moving and distant families (§7.6).

### 7.2 Constraints from evidence

Write `x ≺ y` for "event x causally precedes event y". From verified evidence (each item checked at GoS-1 for
both families):

| Evidence | Constraint |
|---|---|
| A stamped, in chronon j, content containing (the hash of) `open(B, k)` or any B artifact produced in chronon ≥ k | `S_B(k) ≺ E_A(j)` ("B's k began before A's j ended") |
| A stamped, in chronon j, content containing a B artifact produced in chronon k (e.g. a stamp receipt of B's chronon k, after it closed) | `E_B(k) ≺ E_A(j)` if the artifact exists only after `E_B(k)` (v2 receipts, close records), else `S_B(k) ≺ E_A(j)` |
| B stamped A's artifact likewise | symmetric |
| A's content embeds an unpredictable value first published by B in chronon k (UC-L1-14 freshness) | same as row 1 |
| L2/L4 round (Part II) | `∀ i, k ∈ S: S_k(j_k) ≺ M ≺ E_i(j_i)` |

The existing mutual attestation flow already produces a two-sided pair: A stamps `open(B, k)` in chronon j
(`S_B(k) ≺ E_A(j)`), sends that foretis to B, and B stamps it in chronon m (`S_A(j) ≺ E_B(m)`, in fact
`stamp_A ≺ E_B(m)`). So A's stamp is sandwiched between B's chronons k and m.

### 7.3 The mapping envelope

For a pair (A, B) and a set C of constraints, define for each A-chronon j:

- `lo_B(j)` = max { k : `S_B(k) ≺ E_A(j'')` ∈ C, j'' ≤ j } — A's chronon j ends after B's chronon `lo_B(j)` began.
- `hi_B(j)` = min { m : `S_A(j') ≺ E_B(m)` ∈ C, j' ≥ j } — A's chronon j began before B's chronon `hi_B(j)` ended.

Then chronon j of A cannot lie entirely before B's chronon `lo_B(j)` or entirely after B's chronon `hi_B(j)`.
`lo_B` and `hi_B` are monotone non-decreasing step functions (the "staircase"); they need no model of either
clock. Undefined values (no constraint yet) are reported as unbounded, never interpolated.

- **M-1.** A mapping MUST be recomputable by any verifier from the evidence alone (constraint list + GoS-1
  anchoring of each evidence item). Published mappings (§7.7) are caches, not authorities.
- **M-2.** No interpolation and no extrapolation beyond the constraints. A verifier MAY additionally show a
  *descriptor-based estimate* (from both families' `nominal_ns` and `stability_ppb`), but labelled "estimate
  from claims", never merged into the evidence envelope.
- **M-3.** Composition: mappings compose along chains of families (A→B→C) by composing staircases; the result is
  looser but still sound. This gives transitive witnessing without a global clock.
- **M-4.** Bound width: the width `hi_B(j) − lo_B(j)` is at least the round-trip signal time between A and B
  divided by B's chronon length, plus the attestation cadence gap. This is a physical floor (Lundelius and
  Lynch: delay uncertainty u limits synchronisation precision to about u(1 − 1/n), [R7]), not an implementation
  weakness.

### 7.4 Rate ratios

The ratio "how many B chronons per A chronon" is useful for operators (detect a broken oscillator) and for
interpreting a family with non-constant chronons. For a window [j1, j2] of A chronons with constraints at both ends:

```
ρ_min(j1, j2) = max(0, lo_B(j2) − hi_B(j1) − 1) / (j2 − j1 + 1)     // B chronons that certainly fit
ρ_max(j1, j2) = (hi_B(j2) − lo_B(j1) + 1) / max(1, j2 − j1 − 1)      // B chronons that could fit
```

- **M-5.** Rate ratios are published only as intervals `[ρ_min, ρ_max]` with the window, the constraint count,
  and the evidence digest. A point estimate MAY be shown (e.g. the midpoint) but always next to the interval.
- **M-6.** Windows are chosen by the reader. Long windows give tight averages and hide changes; short windows show
  changes and are loose. Reports show both a long and a short window by default (Q7).
- **M-7.** A family whose witnessed ratio leaves the interval implied by its own descriptor and its witness's
  descriptor (both `stability_ppb`) gets a `DescriptorViolation` observation (D-2), stating the window and
  evidence.

### 7.5 Never assume linearity

The envelope is piecewise and monotone. It represents equally well a steady 60 s server, an oscillator whose
temperature drifts daily, an `Event` family whose chronons follow a detector's irregular triggers, and a
spacecraft whose rate changes along its trajectory. Nothing in the protocol fits a line. Implementations that want
a model (e.g. to predict when to attest next) keep it local and never publish it as evidence.

### 7.6 Relativity: the slingshotting spaceship

- A family's `Oscillator` measures its own **proper time** (time along its own path). Two families compare proper
  times only through signals, and the comparison depends on their paths and on gravity. Known magnitudes: GPS
  satellite clocks gain about 38 µs/day relative to ground clocks (+45 µs gravitational, −7 µs velocity) [R3];
  clocks on the Moon gain about 56 µs/day relative to Earth (secular term of TL−TT, with periodic terms near
  0.5 µs), which is why NASA is defining Coordinated Lunar Time [R4][R5]. A craft at 1% of light speed runs slow
  by about 5 × 10⁻⁵, about 4.3 s/day, visible at 1 s chronons within a day; during a gravity-assist the rate
  changes over hours.
- **None of this breaks the constraints of §7.2**: causal precedence is frame-independent. It changes the
  *shape* of the staircase (the ratio varies along the trajectory) and its *width* (light delay, §7.3 M-4).
- The spaceship family declares `ReferenceFrame::ProperTime { body: "spacecraft …" }`. A family that wants to
  publish the expected ratio from its trajectory (ephemeris) may attach it as a descriptor extension (§7.8) or as
  a separate signed "frame note"; verifiers show it as an "estimate from claims" (M-2) next to the evidence
  envelope.
- Verifiers never convert the spacecraft's chronons to UTC by themselves. They report, for example: "family S
  (proper time, spacecraft) chronon 51 220 lies between Earth family E's chronons 9 811 and 9 840 (evidence:
  7 attestation pairs; one-way light time at the time ≈ 41 s)."

### 7.7 Exchanging descriptors and publishing mappings

- **X-1.** `wtdyh` (`COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md`) and `status` return the responder's current
  chronon number and descriptor hash; a peer fetches unknown descriptors with `get_chronon_descriptor`.
- **X-2.** Attestation evidence (Part II) records both families' descriptor hashes in force, so a later reader
  interprets each side under the right version.
- **X-3.** A Calendar MAY publish a signed `ChrononMappingNote { a, b, window, lo/hi staircase digest,
  [ρ_min, ρ_max], evidence_root }` for families it attests often (operators' dashboards, probity). By M-1 it is a
  cache; verifiers recompute before relying on it.
- **X-4.** Mapping computation lives in core-engine as a sans-I/O module (`foretias/chronon_map.rs`), fed with
  `CleanAuthenticated` evidence only (trust boundary, SAFETY.md Level 3).

### 7.8 Standardisation stays open (HC-6)

This spec deliberately standardises **how a chronon is described and related**, not **what a chronon is in
seconds**. A future standard ("a Foretias standard chronon is 60 s of TT, ±1 ppm") can be layered on by:
(1) a new `ReferenceFrame::Coordinate` scale and a descriptor extension tag naming the standard; (2) a policy in
verifiers ("treat families declaring standard S whose witnessed ratio to my family stays within S's tolerance as
synchronous at chronon granularity"); (3) GoS parameters that state conformance. None of these needs a format
change, because descriptors carry tagged extensions and verifiers already compute everything from evidence.

---

## 8. Migration from Per-Stamp Chronons to (B)

### 8.1 The two options

- **B1 — implement (B) now in the v1 format.** `Chronomatter::stamp` stops advancing the chronon and signs with
  the current pen (oscillator/event sources); `Serialized` keeps per-stamp chronons; the stamp count of chronon k
  is committed in record k+1 (pen k's forward signature covers it). v2 (CNSA Phase 4) later replaces per-stamp
  pen signatures with the Merkle-batched close, keeping the same semantics.
- **B2 — wait and fold (B) into the CNSA v2 format.** Keep R9 until CNSA Phase 4; add the interim inbound-stamp
  rate limit (§8.6) to cap tick-rate exhaustion meanwhile.

### 8.2 B1 in detail (v1 format)

1. **Stamp path.** In `Chronomatter::stamp`, for `Oscillator`/`Event` sources: take the production lock, read
   `current_tick` (no `fetch_add`), increment `chronon_stamp_count`, sign the `ForetisRecord { chronon_number:
   current }` with the current pen (`keypair_pub(0)` is pen k: record k carries it), return. No record is built,
   no observer is notified. If no chronon is open yet (no genesis), the stamp first opens chronon 1 through the
   same code path as `daemon_tick` (genesis), then signs with pen 1.
2. **Serialized source** (`chronon_ns == 0`, or an explicit `--serialized` flag): today's behaviour (a chronon per
   stamp) stays, now as a declared source (§4), with the mandatory rate (§4.2, §8.6).
3. **Stamp count.** `build_auto_attestation` for record k+1 swaps `chronon_stamp_count`: record k+1's
   `chronon_stamp_count` = the number of stamps pen k signed. Document this in `tick.rs` and in the blob doc (today
   it says "during tick B"; under B1 it is "signed by the pen of tick A"). The forward signature by pen k covers
   the count: the pen's final act commits how many stamps it made. It does not commit *which* stamps (v2 does).
4. **`signing_chronon` unchanged.** A stamp at k is still signed by pen k, whose public key is in record k. Its doc
   comment changes from "a stamp is its own chronon" to "a stamp made during chronon k is signed by pen k (record
   k); record k+1 commits pen k's stamp count".
5. **Finality.** A stamp at k is final at `E(k)` (record k+1 produced). `verify` output reports `final` (§6, H-4).
   Today's finality is the same in substance (pen k also lives until record k+1); only the waiting time changes
   from "until the next stamp or tick" to "until the next tick".
6. **Attestation (D3).** Evidence is recorded on the exact local chronon of the local stamp (it no longer mints a
   chronon); "latest tick ≤ local stamp" becomes "chronon == local stamp's chronon". The remote producing record is
   still fetched by `signing_chronon()`. The echo `attest-{chronon}` is no longer unique per attestation; add the
   target TBID prefix and a counter.
7. **D10.** `on_clock_chronon` stays; every non-serialized chronon is now a clock chronon, so the distinction
   becomes moot but harmless. The scheduler code needs no change.
8. **Descriptor.** B1 ships the descriptor (version 1) with `source` set from config (§5.4 row B1).
9. **Concurrency.** The production lock already serialises stamp and tick; a stamp that races the tick lands in
   whichever chronon holds the lock first, and is signed by that chronon's pen. A test pins this (§8.3 item 7).

### 8.3 Blast radius (both options)

| # | Item | B1 (now, v1) | B2 (in v2) |
|---|---|---|---|
| 1 | `Chronomatter::stamp` / `create_foretis` | ~60 lines changed; per-source branch | rewritten anyway (accumulator + ack) |
| 2 | R9 `ForetisRecord::signing_chronon` | doc change only | replaced by receipt → close of chronon k |
| 3 | `tick.rs` test `chronomatter_stamp_between_ticks_is_signed_by_its_own_record` | rewritten to (B): ticks 1,2; stamp at 2; tick 3; record 3 count = 1; stamp verifies under record 2 only | rewritten for receipts |
| 4 | Stream E KAT `swarm_kat_stamp_is_signed_by_its_own_chronon_record` + fixture `testdata/swarm_recon_kat.json` | fixture is historical captured data: the signature check stays valid; the `own.chronon_stamp_count == 1` assertion is per-stamp-specific. **Keep the fixture byte-identical** as a "v1 per-stamp historical vector" (renamed test, count assertion documented as historical) and **add a new B1 KAT** captured from a B1 `serve` run. Fixture changes are presented to the human (never auto-accepted). | KAT retired with v1 (replaced by v2 golden vectors, CNSA §19.2) |
| 5 | `core-engine/tests/concurrent_stamp_stress.rs` (asserts distinct ticks) | rewritten: N concurrent stamps between two ticks share one chronon; counts sum to N; chain length = clock ticks + 1 | rewritten for accumulator |
| 6 | F4/F5 family (SCOPE_REDUCTION F5, RUST_THREE_LEVEL F4/F5, THIN_CLIENT F5) and the tests implementing them | spec rows and tests change to "two stamps give different foretis; chronon non-decreasing; equal when in the same chronon" | same change, later |
| 7 | New tests | stamp flood cannot grow the chain (chain length bounded by clock ticks); race stamp vs tick; serialized source still mints per stamp; count in record k+1 | same tests carried over |
| 8 | Verify paths (`tick::verify`, `verify_unprocessed`, cross-node verify, `verify-with-proof`, chain walk) | unchanged (record k still holds the signing key) | rewritten (receipt verify, CNSA §14.4) |
| 9 | Attestation evidence placement (`record_chronon_attestation`, D3) | exact chronon; echo uniqueness | rewritten (`attestations_digest`) |
| 10 | `swarm_cli` stage (c) bounds, 10-peer script | stamp-minted chronon count → 0 for oscillator families; `tick_count` ≈ clock rate; update assertions (tests first) | same |
| 11 | Ordering inside a chronon (HC-2) | v1 has no `seq` field; claimed `time_being_reference_time` only (C-8) | `leaf_index` |
| 12 | Snapshot tests (`crypto_callsite_snapshot`, `trust_boundary`) | likely line shifts in `chronomatter/mod.rs`; regenerate candidate, present to human | large changes anyway |

### 8.4 Security comparison

| Threat | Today (A) | B1 | B2 until v2 (rate limit) | v2 |
|---|---|---|---|---|
| Tick-rate exhaustion (remote grows chain) | open: one chronon per remote stamp | **closed structurally** (only the clock advances) | capped (§8.6), not closed | closed |
| Stamp flood (CPU, bandwidth) | open | open (one Ed25519 sign per stamp, cheap) → rate limit still useful | capped | accumulator append is cheaper; rate limit still useful |
| Retained-pen backdating (pen k kept, more stamps signed for k later) | possible, undetectable (G7) | same: pen k signs individual stamps; the committed *count* in record k+1 makes extra stamps contradict the count once a verifier collects them, a small improvement | same as today | **closed** (close commits the root) |
| Attestation feedback loop | fixed by D10 | impossible (stamps do not mint) | fixed by D10 | impossible |
| Pen lifetime | until next stamp or tick | one full chronon (≤ `nominal_ns`) | as today | one chronon |

The longer pen lifetime under B1 (a full chronon) is the intended meaning (C-4): a pen covers its chronon. It does
not widen exposure beyond today's worst case, where a pen already lived until the next tick when no stamps arrived.

### 8.5 Double work

- B1's code change is small and lives in code v2 rewrites anyway (the stamp path); that part is thrown away. Its
  tests are written against **semantics** ("stamps between ticks share a chronon", "a stamp flood does not grow
  the chain", "serialized mints per stamp", "the count/root of chronon k is committed by the next record/close"),
  and carry over to v2 with only their fixtures changed.
- The descriptor, human output (§6) and mapping (§7) are format-independent: built once in B1, re-signed with
  ML-DSA-87 in v2 (CNSA Phase 6 "signed network records" covers it).
- CNSA amendments proposed by this spec (to be agreed in CNSA's Specify step): `GenesisStatementV2` carries the
  descriptor; `ChrononRecordV2` carries `descriptor_hash`; `StampLeafV2` is unchanged (it already has
  `leaf_index` = `seq`, `received_ns`).

### 8.6 Inbound stamp rate limit (needed in both options)

Needed by B2 as the interim cap on chain growth, and by B1 (and v2) as defence against stamp floods. Small (S).

- **RL-1 (per-source bucket).** A token bucket per stamp source: the authenticated TBID when the request arrives
  over libp2p or a bound channel; otherwise the remote IP address (PtP). Defaults: 20 stamps/s, burst 40;
  configurable (`--stamp-rate`, `--stamp-burst`). Loopback application clients get their own bucket with 10× the
  defaults (API separation is G5 of `FORETIAS_USE_CASES_SPEC.md`; until then loopback is the best available
  distinction).
- **RL-2 (global chain-growth cap; B2 and `Serialized` only).** At most `G` stamp-minted chronons per clock
  chronon (default 16) for families whose stamps mint chronons. Beyond `G`, stamps are refused (not queued).
  Under B1 this applies only to the `Serialized` source, where it implements `max_rate_per_s`.
- **RL-3 (bounded table).** Bucket table capped (e.g. 4,096 sources, LRU), so the limiter itself is not a memory
  exhaustion vector.
- **RL-4 (refusal).** A refused stamp returns JSON-RPC error `-32005` "rate limited" with `retry_after_ms`;
  increments `stamps_rate_limited` (the metric that exists today and is never incremented); logs at DEBUG with
  per-source rate-limited summaries at most once per chronon at INFO.
- **RL-5 (internal stamps exempt).** Calendar's internal attestation stamps (intra-family, no network) bypass the
  limiter; inbound `stamp` requests from peers for mutual attestation do not.
- **RL-6 (placement).** The check runs in the server handler before Chronomatter is called (Communerd/handler
  layer), so the priority invariant holds: refusing a stamp never blocks tick recording or local verify.
- **RL-7 (tests first).** Unit tests for the bucket; a handler test that a burst beyond the limit is refused with
  `-32005` and the counter increments; under B2 a test that 1,000 remote stamps in one clock chronon grow the
  chain by at most G + 1.

### 8.7 Recommendation

**B1 now, with RL-1..RL-7, then v2 inherits.** Reasons:

1. It is what the human defined (P4), and it is small: about 3–5 agent-days for B1 including tests and the
   KAT/fixture handling, plus 1–2 days for the rate limit.
2. It closes tick-rate exhaustion **structurally**, instead of capping it, months before the CNSA format break
   (CNSA is still DRAFT with 16 open questions and its Phase 4 is XL).
3. It makes attestation evidence exact (D3 heuristic retired) and the swarm's chain growth equal to the clock, which
   the descriptor, the human output, the mapping and L0/L1 all build on.
4. Double work is limited to about 60 lines of stamp-path code; the semantic tests carry over.
5. B1 does not claim what only v2 gives: the committed stamp set (retained-pen backdating stays open until v2,
   and L2–L4 wait for v2, §9.4).

If the human prefers B2, RL-1..RL-7 (with RL-2 on all families) is the interim, and B1's semantic tests are
written as `#[ignore = "chronon (B): lands with CNSA v2"]` so they are ready (Q1).

---

# PART II — ATTESTATION PROGRESSION

## 9. Common Framework

### 9.1 Levels at a glance

| Level | Name | Parties | What the evidence proves (in §7 notation) | Builds on |
|---|---|---|---|---|
| **L0** | Single-direction attestation | A witnesses B | `S_B(k) ≺ E_A(j)`: B's chain had reached chronon k before A's chronon j ended | stamp |
| **L1** | Mutual attestation | A ⇄ B | a sandwich: `S_B(k) ≺ E_A(j)` and `S_A(j) ≺ E_B(m)` (A's chronon j lies between B's k and m) | L0 twice, linked |
| **L2** | Pairwise synchronicity | A, B in one round | A's chronon j and B's chronon k **overlap**: one event (the round manifest) lies inside both | L1 + round manifest + shared secret |
| **L3** | n-way mutual attestation | n families in one round | every pair has an L1-quality sandwich from one round, with O(n) messages and stamps | L1, aggregated |
| **L4** | n-way synchronicity | n families in one round | every participant in the successful subset S has a chronon that contains the round manifest: all |S| chronons overlap | L2, aggregated + L3 coordination |

### 9.2 Evidence and where it is stored

- **Stamp evidence** is a stamp (v1: pen-signed foretis; v2: receipt = leaf + inclusion path + close) plus the
  opening evidence it refers to. Every item enters a Calendar only as `CleanAuthenticated<R>` through
  Communerdette's Take 3 gate (AGENTS.md "Communerdette" invariant 4).
- **Outbound** evidence (what we witnessed about others) and **inbound** evidence (what others witnessed about us)
  are kept apart, following `COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md` ("outbound attestation store" vs
  `external_attestations`).
- **Round records** (L2–L4) are stored by every participant: the manifest, its own receipt, the receipts it
  collected, and the outcome (§12.4, §15.4). In v2 they are committed via `attestations_digest`.
- Each evidence item records the descriptor hashes in force on both sides (X-2).

### 9.3 Mapping to the Grade of Service ladder (`FORETIAS_USE_CASES_SPEC.md` §3)

Synchronicity is not a new grade of authenticity; it is a **tightness** property of the GoS-2 time bound. This
spec proposes two new GoS-2 parameters (Q9):

| Parameter | Meaning |
|---|---|
| `bound` | `one-sided` (L0 only), `two-sided` (L1+) |
| `sync` | `[n_s, w]`: the stamp's chronon is in an L2/L4 round with n_s − 1 other independent families; `w` = the round's overlap guarantee, i.e. min chronon length among participants, in the reader's chosen unit |

| Level | GoS contribution | Report example |
|---|---|---|
| L0 | GoS-2 witness with a one-sided bound (upper bound in the witness's time) | `GoS-2[k=1, Δ=3c, bound=one-sided]` |
| L1 | GoS-2 witness, two-sided | `GoS-2[k=1, bound=two-sided]` |
| L2 | GoS-2 with `sync` | `GoS-2[k=1, sync=[2, 60 s]]` |
| L3 | GoS-2 with k = (successful participants − 1) from one round | `GoS-2[k=7, bound=two-sided]` |
| L4 | GoS-2 with k and `sync` from one round | `GoS-2[k=7, sync=[8, 1 s]]` |

Grades are computed by the verifier from the evidence it checked (GoS principle 1). A round's *intended* n never
appears in a grade; only the subset with evidence does (§14.6). A large L3/L4 round whose manifest is endorsed by
a threshold committee is also GoS-4 material (§18.6).

### 9.4 Dependency on the v2 format

L0 and L1 work in the v1 format (B1) with their present caveat (retained-pen backdating, G7). L2–L4 claim that a
stamp lies inside a specific chronon *and could not have been added later*; in v1 a pen that was not disabled
could sign the round value into chronon j after the fact. The claim is therefore sound only with the committed
stamp set of v2 (close signature over the Merkle root). **L2–L4 are specified now and implemented after CNSA
Phase 4.** Prototypes on v1 are allowed in tests only, labelled "honest-software grade" (Q10).

---

## 10. L0 — Single-Direction Attestation

**Definition.** Family A stamps, in its chronon j, a value that contains `open(B, k)` (or any later B artifact).
A did not need B's cooperation beyond publishing its chain.

**Proves.** `S_B(k) ≺ E_A(j)`: "B's chain had reached chronon k before A's chronon j ended" (an upper bound on
B's chronon k in A's time). With A's descriptor and A's own witnesses, that becomes a bound in physical time.

**Does not prove.** Anything about when B's chronon k ended, or that A stamped promptly (A may have stamped an old
B record; the bound is still true, only loose). It does not prove B is honest; it proves B's chain existed.

**Messages.** `get_latest_chronon` / `wtdyh` (A→B, through `CommunerdetteLine`, or from a mirror); optionally
`witness_attestation` (A→B, GNF push).

**Recorded.** A: outbound store `{target: B, their_chronon: k, open_digest, our_chronon: j, our_stamp}`. B (if
pushed): `external_attestations` on chronon k: A's stamp evidence (gated).

**Verification.**
1. A's stamp evidence verifies at GoS-1 in A's chain (receipt/foretis anchored).
2. The stamped content parses as a canonical attestation payload containing `open(B, k)`'s digest.
3. `open(B, k)` verifies at GoS-1 in B's chain.
4. Emit constraint `S_B(k) ≺ E_A(j)`.

**Failure modes.** B unreachable (A can use a mirror); stale record (loose bound, not wrong); A's stamp not final
yet (report pending); B's record fails the gate (no evidence, probity input).

## 11. L1 — Mutual Attestation (existing; summary)

**Definition.** Group 4 §5 / Group 6 FB and GNF, as built by Local Swarm Enablement: A fetches `open(B, k)`,
stamps it in chronon j, sends the stamp to B, B stamps it in chronon m and returns the stamp; each side records
the other's gated stamp. FB is the bilateral epoch-boundary cadence; GNF the random one-way-per-exchange cadence
(`COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md`). This spec does not redesign them.

**Proves.** The sandwich `S_B(k) ≺ stamp_A(j) ≺ E_B(m)`, so A's chronon j is bounded on both sides in B's chronons,
and, if B also initiates, B's chronons in A's. It does not prove overlap of any particular pair of chronons.

**Changes from this spec.**
- B1: no chronon is minted by attestation; evidence is placed on the exact chronon (§8.2 item 6).
- Evidence entries record both descriptor hashes (X-2) and feed `chronon_map` (§7.7 X-4).
- The nested structure is made explicit: the payload A sends B carries `open(B, k)` digest and A's stamp, so a
  third party can rebuild the sandwich from B's evidence alone.

**Failure modes.** As implemented (timeouts 15 s, in-flight cap, skipped-busy counters,
`calendar/attestation.rs`); D4 (Calendar signature not transmitted) remains open in Group 4.

---

## 12. L2 — Pairwise Synchronicity

### 12.1 Definition

Two families A and B run a **synchronicity round**. Each stamps, during its own current chronon (A: j, B: k), the
round's **manifest digest** and a **round tag** derived from a secret only the two of them hold. The round
succeeds when both stamps land in the chronons whose opening evidence is in the manifest.

### 12.2 Why it proves overlap (the core argument)

Let M be the round manifest created by B (the responder) during its chronon k, containing `open(A, j)` and
`open(B, k)`. A stamps `H(M)` in chronon j; B stamps `H(M)` in chronon k.

- M contains `open(A, j)`, so `S_A(j) ≺ M`. M contains `open(B, k)`, so `S_B(k) ≺ M`.
- A stamped `H(M)` in chronon j, so `M ≺ E_A(j)`. B stamped `H(M)` in chronon k, so `M ≺ E_B(k)`.
- Therefore the creation of M is an event that is after the opening and before the closing of **both** chronons:
  chronon j of A and chronon k of B overlap, and M lies in the overlap.

This argument uses only causality: no clock, no linearity, no simultaneity convention. It holds for distant and
moving families (causal order is frame-independent). Neither party can fake it alone: `open(X, ·)` cannot be
produced before X produces it, and a stamp in chronon j cannot be produced after `E_A(j)` (v2, §9.4).

### 12.3 What the shared secret adds (and what it does not)

The overlap of §12.2 needs no secret: cross-stamping one manifest that contains both chain heads is enough. The
shared secret is still worth its cost, for four reasons, and the spec is explicit about each:

1. **Live, consenting participation.** A manifest can be built from records fetched from mirrors, without the
   other family taking part. The round tag can only be computed by a party that completed the ML-KEM exchange with
   both nonces in this round, so a valid tag in each calendar proves both families were *live and consenting* in
   this round. This is what "they arranged to both stamp" means.
2. **Exclusive and unambiguous pairing.** Until the secret is revealed, nobody else can produce a stamp that
   claims membership in the round. A third family that stamps a valid tag before reveal proves a leak or collusion
   (evidence). After reveal, membership is checkable by anyone.
3. **Unlinkability until reveal.** Leaves carry only a MAC tag and `H(M)`; observers of either chain cannot tell
   which family the other side was until the outcome is published. Families may keep relationships private for a
   while (Q11: reveal delay).
4. **Contributory freshness.** The round secret mixes randomness from both families (KEM randomness from A, nonce
   from B, nonce from A). Neither can steer or precompute the round value; with a public value chosen by one side,
   that side could pre-stamp it.

What it does **not** add: tighter time bounds (those come from chronon lengths and signal delay, §12.6), or
protection against collusion between A and B (two colluding families can run a genuine round whenever they like;
the round only proves what happened).

### 12.4 Protocol

Roles: initiator A (its Calendar), responder B (its Calendar). Transport: `CommunerdetteLine` (one TBID per line).
All messages are signed by the sender's Calendar TBID (v2: ML-DSA-87, label `foretias/v2/sync-*`), carry
`round_id` (32 random bytes chosen by A) and both fingerprints, and are bounded (size caps, strict parse).

```
1. SYNC_PROPOSE  A → B  { round_id, A, B, open(A, j) digest + chronon j, nonce_A (32 B),
                          ct = ML-KEM-1024.Encaps(ek_B) , deadline_A (in A chronons: "j only") ,
                          A.descriptor_hash }
   B: verify signature, open(A, j) at GoS-1 (fetch/walk as needed), ek_B is B's published key
      (FamilyRecord v2), j is A's latest chronon as far as B can tell.
   B: ss = ML-KEM-1024.Decaps(dk_B, ct); choose nonce_B;
      s  = HKDF-SHA-384(ikm = ss, salt = nonce_A ‖ nonce_B, info = "foretias/sync/v1" ‖ round_id ‖ A ‖ B)
      c  = SHA-384("foretias/sync/commit" ‖ s)                       // commitment, revealed later
2. B builds M = { round_id, A, B, open(A, j) digest, j, open(B, k) digest, k, nonce_A, nonce_B, H(ct), c,
                  A.descriptor_hash, B.descriptor_hash }   signed by B's Calendar.
   B stamps, in its current chronon k (which must be the k named in M):
      leaf_B = { "sync", H(M), tag_B = HMAC-SHA-384(s, "B" ‖ H(M)) }
   B → A  SYNC_ACCEPT { M, sig_M, ack_B (leaf index promise, v2 acknowledgement) }
3. A: verify M (signature, its own open(A, j) and j, open(B, k) at GoS-1, nonce_A, H(ct), c consistent),
      derive s, check c. If A's chronon j is still open:
      stamp leaf_A = { "sync", H(M), tag_A = HMAC-SHA-384(s, "A" ‖ H(M)) } in chronon j.
      Else (j already closed): the round MISSES for A (§12.5); A MAY still stamp in its current chronon,
      which yields L1-quality evidence only.
   A → B  SYNC_CONFIRM { round_id, ack_A or MISS }
4. After each side's chronon closes: exchange receipts.
   A → B, B → A  SYNC_RECEIPT { round_id, receipt of leaf (v2: leaf + path + close of j / k) }
   Each side verifies the other's receipt (GoS-1), that the leaf contains H(M) and a tag valid under s.
5. Outcome and reveal (after both receipts verified, or at the deadline):
   SYNC_OUTCOME { round_id, M, receipts present, result ∈ {SYNC, MISS_A, MISS_B, ABANDONED}, s (revealed) }
   signed by the side that publishes it; each side stores M, both receipts, the outcome, and s.
   Revealing s exposes nothing else: s is derived per round from a fresh KEM ciphertext (no long-term pair
   secret exists or is reused). Reveal MAY be delayed by policy (Q11); third-party verifiability starts at reveal.
```

Primitive choices follow CNSA 2.0 as adopted by `CNSA2_PQC_MIGRATION_SPEC.md` §5: ML-KEM-1024 for the per-round
secret, HKDF-SHA-384 for derivation, HMAC-SHA-384 for tags, SHA-384 for commitments and digests. KMAC is not used
(not in that Major's suite). A store-and-forward deployment (§17.1) works unchanged because the KEM uses B's
published encapsulation key, not a live TLS session. Where both sides already share a PQ TLS session (CNSA §16),
an implementation MAY replace the KEM step with the TLS exporter (`label "foretias sync"`, context `round_id ‖
nonce_A ‖ nonce_B`); the rest is unchanged (Q12).

### 12.5 Data recorded and verification

**Each calendar keeps** (both sides, identical except own/peer labels): M and its signature; its own receipt; the
peer's receipt; the outcome; s after reveal; both descriptor hashes.

**Third-party verification of a SYNC outcome:**
1. Verify M's signature by B's Calendar, and that B's Calendar is responsible for B's chronomatter (FamilyRecord).
2. Verify `open(A, j)` and `open(B, k)` at GoS-1 and that their chronon numbers equal j and k in M.
3. Verify A's receipt: leaf in chronon j of A, final, GoS-1; leaf contains `H(M)`. Same for B in chronon k.
4. After reveal: `SHA-384("foretias/sync/commit" ‖ s) == c`; both tags verify under s.
5. Conclude: chronon j of A and chronon k of B overlap (§12.2); both families took part live (tags).

Before reveal, steps 1–3 already prove overlap; step 4 adds participation and pairing.

**Failure modes.**

| Failure | Outcome | Evidence kept |
|---|---|---|
| A's chronon j closes before SYNC_ACCEPT arrives | `MISS_A` | B's stamp of M (L0: A's chronon j began before M ≺ E_B(k)); A's later stamp if any (L1) |
| B's chronon closes between building M and stamping | B must rebuild M with its new k before stamping (M names k; a stamp in a different chronon does not count) | none extra |
| Message loss / timeout (deadline: A's chronon j; B's: k + 1) | `ABANDONED` or `MISS_*` | whatever landed |
| One side never reveals | overlap still provable (steps 1–3); participation proved only to the two parties | outcome without s |
| A or B sends an invalid receipt | `MISS_*` for that side; probity observation | invalid item logged, not stored as evidence |
| Replay of an old M | fails: M names chronons j, k; a stamp in any other chronon does not satisfy step 3 | — |

### 12.6 How tight is "roughly synchronized"?

- The guarantee is **overlap** of chronon j and chronon k. Translated to the families' own clocks, the starts of
  j and k differ by less than max(len_A(j), len_B(k)), and the same holds for the ends.
- **Feasibility needs signal delay below chronon length.** Let d be the one-way delay. B's chronon k must still be
  open when B stamps (immediate) and A's chronon j must still be open when SYNC_ACCEPT arrives: from `S_A(j)` A
  needs PROPOSE out, B's processing, ACCEPT back, so roughly `2d + processing < len_A(j)`. With d = 100 ms
  (intercontinental), 60 s chronons succeed almost always and 1 s chronons usually; with d = 1.28 s (Earth–Moon)
  chronons must exceed about 3 s; with d = 3–22 min (Earth–Mars) single chronons of 60 s cannot overlap provably,
  and windowed synchronicity is used (§17.1).
- **Physical floor.** No protocol can prove a tighter coincidence than the delay uncertainty allows (Lundelius and
  Lynch [R7]); Roughtime-style chaining [R2] and TrueTime-style intervals [R6] face the same floor. Foretias
  states the bound in chronons and lets readers convert with descriptors, rather than claiming a time error
  number it cannot prove.
- Rounds may target a chronon chosen to be "the next one": A schedules PROPOSE right after `S_A(j)` so the full
  chronon is available, which maximises success at a given d.

### 12.7 Replay and precomputation resistance

`round_id` random; both fingerprints, both chronon numbers and both opening digests inside M; contributory nonces
and KEM randomness inside s; tags bind role and `H(M)`; leaves in v2 are under a close signature that cannot be
produced after `E`. An attacker who records a round cannot reuse it for different chronons, and neither party can
prepare a round value in advance.

---

## 13. L3 — n-Way Mutual Attestation

### 13.1 Definition

A **round** among participants P = {1..n}. Each participant i contributes its chain head `open(i, j_i)`; a
coordinator publishes a manifest M containing all heads; every participant stamps `H(M)` (one leaf) in its current
chronon c_i; in the next round, the manifest contains every receipt of the previous round. A recurring sequence of
rounds gives every pair an L1-quality sandwich, with one leaf per participant per round instead of n − 1.

### 13.2 What it proves

For each participant i whose leaf with `H(M_r)` verifies in chronon c_i:
- lower side: `S_x(j_x) ≺ M_r ≺ E_i(c_i)` for every x whose head is in M_r: i's chronon c_i ended after every
  listed chronon began;
- upper side (from round r+1): `E_i(c_i) ≺ M_{r+1} ≺ E_y(c'_y)` for every y that stamped `M_{r+1}` (which contains
  i's receipt): i's chronon c_i ended before every y's chronon c'_y ended.

So i's chronon c_i is sandwiched by every other successful participant, from two manifests. It does not prove
overlap (L3 does not require c_i = j_i); that is L4.

### 13.3 Messages (star, coordinator C; detailed coordination in §14)

```
INVITE    C → P   { round_id, participant list, deadlines (in C chronons + claimed wall hint), prev outcome ref }
JOIN      i → C   { round_id, open(i, j_i) digest + j_i, receipts of i's leaf in round r−1, descriptor_hash } signed by i
MANIFEST  C → P   M_r = { round_id, joined set with heads and prior receipts' digests, prev M digest } signed by C
STAMP     each i stamps H(M_r) in its current chronon; ACK i → C (promise), later RECEIPT i → C
OUTCOME   C → P   { round_id, M_r digest, receipts received, per-participant status } signed by C (cache; §14.6)
```

### 13.4 Recorded

Each participant: M_r, its own receipt, the outcome, and the subset of other receipts it needs for its own
upper bounds (receipts of round r+1 that include its own). Coordinators additionally keep all receipts of their
rounds until the next round's outcome. In v2 all of it is committed via `attestations_digest`.

---

## 14. Coordination Under Network Failure (L3 and L4)

### 14.1 What actually needs agreement

Atomic commitment protocols exist so that a set of parties either all apply a change or none does. Attestation
evidence is different in three ways that decide the design:

1. **Each stamp is independently true.** A leaf in chronon c_i containing `H(M)` proves its constraints whether or
   not anyone else stamped. Nothing must be rolled back when a participant fails.
2. **Evidence is monotone.** More evidence only adds constraints; it never invalidates earlier evidence.
3. **The only shared object is M**, and M is a signed document of one author. Participants do not need to agree on
   M beforehand; each stamps the M it received. If two Ms exist for one round (coordinator equivocation), each M
   still yields true constraints for the participants who stamped it (§14.5).

So **safety comes from evidence, not from agreement**. Coordination only affects *liveness* (how many participants
succeed) and *cost*.

### 14.2 Options compared

| Approach | Fault model | Blocking | Messages (n parties) | Latency | Fit |
|---|---|---|---|---|---|
| **2PC** | crash; F = 0 coordinators | blocks if the coordinator fails after prepare [R1] | ≈ 4n | 2 round trips + forced writes | Gives all-or-nothing, which this problem does not need; coordinator failure stalls the round for no safety gain. |
| **3PC** | crash, no partitions | non-blocking for crashes, still blocking under partitions [R1, NSF summary] | ≈ 6n | 3 round trips | More rounds, still wrong under partition, still all-or-nothing. |
| **Paxos Commit / Raft-style commit** | crash; 2F+1 coordinators, F faults | non-blocking with a majority [R1] | more than 2PC (acceptor fan-out) | as 2PC in the fault-free case | Tolerates coordinator failure, but adds machinery to agree on a value we do not need to agree on; not Byzantine. |
| **BFT agreement (PBFT-class)** | Byzantine, n ≥ 3f+1 | non-blocking under partial synchrony | O(n²) | 3+ round trips | Pays quadratic cost for agreement that evidence already makes unnecessary. |
| **Gossip / threshold aggregation** | crash + Byzantine (with signatures) | non-blocking | O(n log n) | log n hops | Good for large n; aggregation trees fit as a scaling variant of the chosen design (§14.7). |
| **Best-effort with explicit partial outcome (recommended)** | crash, partition, Byzantine (safety from evidence) | never blocks: every phase has a timeout in local chronons | ≈ 4n + n (outcome) | 2 round trips within one chronon | Matches the problem: independent, monotone evidence; partial success is still true and is reported as such. |

### 14.3 Recommendation

**Best-effort rounds with explicit partial outcomes, coordinator-driven, coordinator rotating per round, with
optional aggregation trees for large n.** No atomic commit, no consensus on M. Every participant's success or
failure is recorded and graded individually.

### 14.4 Timeouts, coordinator failure, rotation

- **Timeouts are in local chronons** (family-wide chronon concept, §5.1), plus a wall-clock hint for logs. Defaults
  (Q13): JOIN within the invitee's current chronon; MANIFEST must arrive while the participant's declared chronon
  j_i is open (L4) or within 2 chronons (L3); RECEIPT within 2 chronons after the participant's chronon closes;
  OUTCOME within 4 chronons of the coordinator.
- **Coordinator failure** before MANIFEST: participants abandon the round (nothing stamped, nothing lost). After
  MANIFEST: participants already stamped; their evidence stands; they publish their own receipts to each other
  (or to the next coordinator), so the OUTCOME is recoverable by anyone. The outcome is a cache (M-1-style), so a
  missing outcome loses nothing but convenience.
- **Rotation.** Coordinator of round r for a group G = the participant whose
  `SHA-384("foretias/round-coord" ‖ group_id ‖ r ‖ fingerprint)` is smallest among live members. Any member can
  compute it; a failed coordinator is skipped in round r+1 by the same rule. No election protocol is needed.
- **Group membership** comes from the existing peer pool, FB relationships, or configuration; a round's participant
  list is in INVITE and M. Membership changes take effect at the next round.

### 14.5 Partitions, Byzantine participants, equivocation

- **Partitions.** Each side of a partition may run rounds among its reachable members (its own rotation result).
  Both produce true, smaller results. After healing, ordinary rounds (or L1 between the sides) relate them.
- **Withholding participant.** Excluded from that round's success set; others unaffected.
- **False head.** A JOIN whose `open(i, j_i)` fails GoS-1 is rejected by the coordinator and would be rejected by
  every verifier anyway.
- **Stamping in the wrong chronon (L4).** Counts as L3 evidence only.
- **Participant equivocation.** A participant that stamps two different Ms of one round, or JOINs with two
  different heads for one chronon, produces two signed contradictory statements: evidence for probity, and for
  collision detection if the heads differ for the same chronon (§18.5).
- **Coordinator equivocation.** Two Ms for one `round_id`, both signed by C, split participants. Each subset's
  evidence stays true (the causal argument is per M); the two signed Ms are equivocation evidence against C.
  Participants exchange `H(M)` in RECEIPT/OUTCOME, so equivocation is detected within the round.
- **Sybil participants** inflate n but cannot create false constraints; whether they count as independent is the
  GoS independence policy (`dom`, probity, FamilyRecord; `FORETIAS_USE_CASES_SPEC.md` Q3).

### 14.6 Recording and grading partial outcomes honestly

```
RoundOutcome {
  round_id, level: L3 | L4, coordinator, M_digest,
  intended: Vec<Fingerprint>,                        // from INVITE
  joined:   Vec<Fingerprint>,                        // heads in M
  stamped:  Vec<(Fingerprint, chronon, receipt_digest)>,
  sync_subset: Vec<Fingerprint>,                     // L4: stamped in the chronon named in M
  missed:   Vec<(Fingerprint, reason)>,              // NoJoin | LateManifest | ChrononClosed | NoReceipt | InvalidEvidence
  equivocation: Vec<EvidenceRef>,
}
```

- **G-1.** Grades use only `stamped` / `sync_subset` members whose evidence the verifier checked (§9.3).
- **G-2.** Reports state "k of n intended" so a reader sees partial success, e.g. `GoS-2[k=5 of 8 invited,
  sync=[4, 60 s]]`.
- **G-3.** A verifier never trusts `RoundOutcome` lists; it recomputes membership from receipts and M (the outcome
  is a cache).

### 14.7 Scaling: aggregation trees

For n beyond what one coordinator can serve within one chronon (Q14: default cap 64 per star), sub-coordinators
collect JOINs from their members and send a signed sub-manifest; the root manifest contains the sub-manifest
digests; each participant stamps `H(M_root)` and keeps the path `M_root → sub-manifest → own head`. The causal
argument composes: every head is inside a sub-manifest, inside M_root, so `S_x ≺ M_root ≺ E_i` for all x, i.
Depth d costs about 2d one-way delays more per round, which must fit inside the participants' chronons (L4) or a
few chronons (L3).

---

## 15. L4 — n-Way Synchronicity

### 15.1 Definition

An L3 round with two extra rules: (a) each participant stamps `H(M)` **in the chronon whose opening evidence it put
in M** (j_i), and (b) the round carries a round secret, so every leaf has a tag that only round members can make.

### 15.2 Why it proves overlap of all successful chronons

For every i, x in the sync subset S: `S_x(j_x) ≺ M` (x's head is in M) and `M ≺ E_i(j_i)` (i stamped `H(M)` in
j_i). So for all i, x: `S_x(j_x) ≺ E_i(j_i)`, and the creation of M lies inside every chronon j_i, i ∈ S. All |S|
chronons overlap, with M as a common witness event. (On a single time line this is also Helly's property for
intervals; the causal form does not need a common time line.)

### 15.3 Round secret for n parties

- Each participant's JOIN carries `nonce_i`. The coordinator chooses a fresh 32-byte `seed`, and in MANIFEST sends,
  per participant, `ct_i = ML-KEM-1024.Encaps(ek_i)` together with `AES-256-GCM(k_i, seed)` where
  `k_i = HKDF-SHA-384(ss_i, info = "foretias/sync-n/wrap" ‖ round_id ‖ i)`.
- Round secret: `s = HKDF-SHA-384(ikm = seed, salt = H(nonce_1 ‖ … ‖ nonce_n in M order), info =
  "foretias/sync-n/v1" ‖ round_id ‖ H(M_without_ct))`; M carries the commitment `c = SHA-384("foretias/sync/commit" ‖ s)`.
- Leaf of i: `{ "sync-n", H(M), tag_i = HMAC-SHA-384(s, i ‖ j_i ‖ H(M)) }`.
- The per-participant `ct_i` and wrapped seed travel in the MANIFEST message but outside the signed core of M
  (M carries their digest), keeping M small (one ML-KEM-1024 ciphertext is 1,568 B).
- Reveal: the coordinator (or, if it fails, any member) publishes s in the OUTCOME; anyone checks c and the tags.
- Contribution: participants contribute nonces, so the coordinator alone cannot choose s; it can still withhold the
  seed from some participants, which only removes them from the sync subset (liveness, not safety).

### 15.4 Recorded, verified, failure modes

Recorded as L3 (§13.4) plus `sync_subset`, s after reveal, and the commitment. Verification: §12.5 steps 1–5
generalised: M signed by C; every head in M at GoS-1; each member's receipt in exactly the chronon named in M; tag
valid under the revealed s; conclusion per §15.2 for the members that pass. Failure modes: those of §12.5 and
§14.5; in particular a participant whose declared chronon closes before MANIFEST arrives drops to L3 for that
round (`missed: ChrononClosed`).

---

## 16. Cost per Level and n

Assumptions (v2): ML-DSA-87 signature 4,627 B, verify ≈ 85 µs, sign ≈ 195 µs (this host,
`CNSA2_PQC_MIGRATION_SPEC.md` §7.1); a stamp is a Merkle leaf (≈ 130 B, no extra pen signature); receipt ≈ 0.3–1.1 KB
compact; ML-KEM-1024 encaps/decaps 20–50 µs, ciphertext 1,568 B; a head reference ≈ 100 B (fingerprint + chronon +
digest).

| Level | Messages per round | New ML-DSA-87 signatures | KEM ops | Leaves (stamps) | Stored per participant per round |
|---|---|---|---|---|---|
| L0 | 1 fetch (+1 push) | 0 (+1 if push is signed) | 0 | 1 | ≈ 1 KB (receipt + head ref) |
| L1 (per pair) | 2 fetch + 2 stamp req/resp | 1–2 (request envelopes, CNSA Q6) | 0 | 2 | ≈ 2 KB |
| L2 (per pair) | 6 (PROPOSE, ACCEPT, CONFIRM, 2×RECEIPT, OUTCOME) | 3–4 (PROPOSE, M, OUTCOME, opt. CONFIRM) | 1 encaps + 1 decaps | 2 | ≈ 17 KB (M + sig ≈ 5 KB, 2 receipts, outcome ≈ 5 KB) |
| L3 (n, star) | ≈ 5n (INVITE, JOIN, MANIFEST, ACK/RECEIPT, OUTCOME) | n (JOINs) + 2 (M, OUTCOME) | 0 | n | M ≈ 5 KB + 0.1 KB·n, own receipt, outcome ≈ 5 KB + 0.05 KB·n |
| L4 (n, star) | ≈ 5n | n + 2 | n encaps (C) + n decaps | n | as L3 + 1.6 KB (own ct) + s |
| Pairwise L1 among n (for comparison) | ≈ 4n(n−1) | up to 2n(n−1) | 0 | 2n(n−1) | ≈ 2 KB·(n−1) |

Worked numbers: n = 64, one round per chronon: L4 costs the coordinator 64 encaps (≈ 3 ms), 66 signatures
(≈ 13 ms sign for its own 2, ≈ 5.5 ms to verify 64 JOINs), a MANIFEST ≈ 11 KB core plus 64 × ≈ 1.7 KB per-member
parts; each member stores ≈ 20 KB per round. Pairwise L1 among 64 would need 8,064 stamps and ≈ 16,000 messages
per full sweep. At 60 s chronons and a round every 10 chronons, a member of a 64-family L4 group stores ≈ 1 GB per
decade for round records: about 2.6% of its own chain (39 GB/decade, CNSA §8).

---

## 17. Scale Classes

Classes as in `FORETIAS_USE_CASES_SPEC.md` §8. "Feasible" for L2/L4 requires chronon length > ≈ 2 × one-way delay
+ processing (§12.6).

| Class | One-way delay | Typical chronon | L0/L1 | L2 | L3 | L4 |
|---|---|---|---|---|---|---|
| Embedded / PCIe | ns–µs | µs–ms (often `Derived`) | yes; symmetric tags inside a device (CNSA §7.4) with ML-DSA anchoring upward | yes, tightest (µs overlap); KEM per round may be replaced by a boot-time device key schedule (Q15) | fixed membership, fixed coordinator (root complex / TPM) | yes; one bus round within a µs–ms chronon |
| Desktop / LAN | 0.1–1 ms | 1–60 s | yes | yes | yes | yes, n up to the star cap per chronon |
| Planet-wide | 50–300 ms | 60 s | yes | yes (≥ 1 s chronons reliable) | yes, trees for large n | yes with depth-1–2 trees at 60 s |
| Earth–Moon | ≈ 1.28 s | 60 s | yes | yes at 60 s; not at 1 s | yes | yes at 60 s with small trees |
| Interplanetary (Mars 3–22 min, deep space) | minutes–hours | 60 s | yes, store-and-forward (DTN Bundle Protocol, RFC 9171 [R9]) | **windowed** only (§17.1) | yes (rounds span many chronons) | windowed only |

### 17.1 Windowed synchronicity for long delays

When delay exceeds chronon length, L2/L4 prove overlap of **windows** instead of single chronons: a window is W
consecutive chronons (e.g. a local epoch, `epoch_length_chronons`). The opening evidence is that of the window's
first chronon; "stamp inside the declared chronon" becomes "stamp inside the declared window". The causal argument
is unchanged with S = opening of the window's first chronon and E = closing of its last. The report states the
window length (`sync=[n, W chronons]`). For Mars at 60 s chronons, W ≈ 60 (one hour) covers the worst-case one-way
delay of ≈ 22 min (2d + processing < 60 min); the descriptor's reference-frame notes and light-time estimates appear as "estimates from claims" (M-2).

Relativistic rate differences (§7.6) never affect feasibility, only the staircase shape: at 56 µs/day (Moon) or
38 µs/day (GPS) the effect is below one 60 s chronon over centuries; for a fast spacecraft it is visible within
days and the mapping shows it.

---

## 18. Security Analysis

### 18.1 Collusion

- Two colluding families can produce genuine L1/L2 evidence at will; they cannot produce evidence of a **false**
  causal order, because opening evidence cannot precede its production and a v2 stamp cannot follow its chronon's
  close. What collusion buys is *selective* evidence (attesting only convenient chronons) and *loose* evidence, not
  false evidence.
- Collusion that defeats GoS-2 is a witness-independence problem (k colluding witnesses), handled by the GoS
  independence policy, not by the protocol.

### 18.2 Sybil witnesses

Rounds make sybils cheap to include. Sybils cannot create false constraints, but they inflate k. Grades count only
independent witnesses per policy (`dom`, probity score, FamilyRecord/operator identity, registration age;
`FORETIAS_USE_CASES_SPEC.md` G6, Q3). L3/L4 reports list members, so policies can be applied after the fact.

### 18.3 Equivocation

- Coordinator: two Ms per round (§14.5). Participant: two JOIN heads for one chronon, two Ms stamped, two closes for
  one chronon (v2 equivocation, CNSA §14.1). All are pairs of signed contradictory statements, retained as evidence
  and fed to probity; the last two also to collision detection (§18.5).
- Equivocation never creates a false overlap or false order claim; it only splits or shrinks success sets.

### 18.4 Replay and precomputation

Bound by round_id, fingerprints, chronon numbers, heads, contributory nonces and KEM randomness (§12.7). Old
evidence replayed to a verifier is still true evidence of what it claims (stamps are not invalidated by age); it
cannot be relabelled to other chronons.

### 18.5 Relation to collision detection (`FORETIAS_2_P2P_7`)

A cloned identity (two processes with one TBID) produces two different heads for one chronon number, or two
closes. JOINs and Ms collect heads from many families in one place, so rounds raise the chance that two heads of
one TBID meet; the detector gains a new input: "two valid opening records for (TBID, chronon) with different
digests" → `CollisionEvent::Confirmed` (signed proof, as with heartbeats). Dormancy rules are unchanged.

### 18.6 Relation to epoch consensus (`FORETIAS_2_P2P_8`)

An L3/L4 manifest is a snapshot of chain heads, which is exactly the "calendar heads" field GoS-4 lacks
(`FORETIAS_USE_CASES_SPEC.md` G9). If a threshold of an epoch committee signs the manifest digest (list of
ML-DSA-87 signatures, CNSA Q11), the round becomes an epoch anchor. This spec does not specify that; it records
the fit (Q16). FROST is not used (dropped by the CNSA Major).

### 18.7 Denial of service

Rounds are initiated only toward peers reached through `CommunerdetteLine`; inbound PROPOSE/INVITE/JOIN are rate
limited like stamps (§8.6 RL-1 buckets, separate class), bounded in size, and refused when the in-flight cap is
reached (as attestation today). A synchronicity round never blocks tick recording or local verify (priority 3).
ML-KEM decapsulation of hostile ciphertexts is constant-time with implicit rejection (FIPS 203), so a flood costs
≈ 50 µs per message at worst before the rate limit.

### 18.8 Trust boundary

All inbound round messages are `Unprocessed<...>` in Communerd handlers, become `CleanAuthenticated<...>` only
after signature, size, and GoS-1 checks of every embedded head and receipt, and are stored as `Externalized<...>`.
Calendar signs its own messages (PROPOSE, M, OUTCOME) at the boundary; Chronomatter signs/commits leaves; no
component signs for another (AGENTS.md signing boundary).

---

## O. Open Questions for the Human

- **Q1 (§8.7).** Approve B1 now (recommended) or wait for v2 (B2 with the rate limit)?
- **Q2 (§3).** Approve the normative definition C-1..C-10, including "chronon numbers are a sequence, not a
  clock reading" (supersedes `foretias-v1.md` §2.2's nanosecond numbering)?
- **Q3 (§3.3, C-10).** Within one chronon, should a repeated identical `(content_hash, echo)` request return the
  existing stamp (de-duplicate, keeps `foretias-v1.md`'s "never two signatures for the same (chronon,
  content_hash)") or create a second stamp with a later `seq`? *Recommended: de-duplicate within a chronon in
  B1 (no `seq` exists), and allow distinct leaves in v2 (they differ by `seq`), restating the invariant as
  "(chronon, seq)".*
- **Q4 (§5.4).** Amend the CNSA v2 format so `GenesisStatementV2` carries the descriptor and every
  `ChrononRecordV2` carries `descriptor_hash` (48 B)? *Recommended: yes.* In B1, is a TBID-signed descriptor
  without a chain commitment acceptable as an interim?
- **Q5 (§4.1).** May a `Serialized` family accept stamps from remote peers at all (with RL-2), or only from local
  clients? *Recommended: local only by default; remote with an explicit flag.*
- **Q6 (§5.4, D-7).** Allow source changes between `Oscillator` and `Event` within a family, and require a new
  family for `Serialized`/`Derived`?
- **Q7 (§7.4).** Default windows for published rate ratios (e.g. last 60 and last 1,440 chronons)?
- **Q8 (§6).** Is the plain-language text of §6.1 the voice you want in docs and CLI help?
- **Q9 (§9.3).** Add the GoS-2 parameters `bound` (one-sided / two-sided) and `sync=[n, w]`, or report
  synchronicity as a separate axis?
- **Q10 (§9.4).** Agree that L2–L4 are implemented only after CNSA Phase 4 (committed stamp set), with v1 prototypes
  allowed in tests only?
- **Q11 (§12.4).** Reveal the round secret immediately after the round (third-party verifiable at once), or after a
  configurable delay (privacy of relationships)? *Recommended: immediately by default.*
- **Q12 (§12.4).** Allow the TLS exporter instead of a per-round ML-KEM encapsulation when a PQ TLS session exists?
  *Recommended: yes, as an optimisation; KEM is normative.*
- **Q13 (§14.4).** Default round timeouts (in chronons) and the default round cadence (every N clock chronons)?
- **Q14 (§14.7).** Star cap per coordinator (proposed 64) before aggregation trees are used?
- **Q15 (§17).** Inside a device (embedded class), may synchronicity rounds use a boot-time symmetric key schedule
  instead of a KEM per round, with periodic ML-DSA anchoring to the parent family?
- **Q16 (§18.6).** Should a later Major make threshold-endorsed L3/L4 manifests the GoS-4 epoch anchor (calendar
  heads)?
- **Q17 (§14.3).** Approve best-effort rounds with explicit partial outcomes (no atomic commit) as the L3/L4
  coordination model?

## R. References

- [R1] Gray, J. and Lamport, L., "Consensus on Transaction Commit", MSR-TR-2003-96; ACM TODS 31(1), 2006.
  https://arxiv.org/abs/cs/0408036 , https://www.microsoft.com/en-us/research/publication/consensus-on-transaction-commit/
- [R2] Ladd, W. and Dansarie, M., "Roughtime", draft-ietf-ntp-roughtime-19 (March 2026, Experimental).
  https://datatracker.ietf.org/doc/html/draft-ietf-ntp-roughtime-19
- [R3] Penn State GEOG 862, "The Satellite Clock" (GPS relativistic offset ≈ 38 µs/day: +45 gravitational, −7
  velocity). https://courses.ems.psu.edu/geog862/node/1714 ; Ashby, N., "Relativity in the Global Positioning
  System", Living Reviews in Relativity 6:1 (2003). https://link.springer.com/article/10.12942%2Flrr-2003-1
- [R4] NASA, "A Time Standard for the Moon" (Coordinated Lunar Time). https://www.nasa.gov/communicating-with-missions/lunar-time/
- [R5] JPL authors, lunar time transformation TL−TT (secular 56.0256 µs/day, periodic ≈ 0.47 µs),
  arXiv:2406.16147. https://arxiv.org/abs/2406.16147 ; Ashby and Patla framework (≈ 56 µs/day), summarised in APS Physics 17, 140 (2024). https://physics.aps.org/articles/v17/140
- [R6] Corbett, J. et al., "Spanner: Google's Globally-Distributed Database", OSDI 2012 (TrueTime intervals,
  commit wait). https://www.cs.princeton.edu/courses/archive/fall15/cos518/papers/spanner.pdf
- [R7] Lundelius, J. and Lynch, N., "An upper and lower bound for clock synchronization", Information and
  Control 62(2–3):190–204, 1984; summarised in https://arxiv.org/pdf/2502.20468
- [R8] Mills, D., NTP vs IEEE 1588 comparison (NTP: µs with PPS to tens of ms on dispersed Internet paths; IEEE 1588: sub-µs on
  Ethernet; offset error = half the path asymmetry). https://www.cis.udel.edu/~mills/ptp.html ; ACM Queue article on IEEE 1588
  (detail id 2354406). https://queue.acm.org/detail.cfm?id=2354406
