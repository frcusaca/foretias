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

<!-- Part II (§9–§18) follows in the next commit. -->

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
