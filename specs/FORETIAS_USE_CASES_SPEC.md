# FORETIAS_USE_CASES_SPEC.md
# Use Cases in Three Layers, Graded by Grade of Service (GoS)

**Scope:** Major (documentation + gap analysis). Paired plan: `FORETIAS_USE_CASES_PLAN.md`.
**Status:** Initial draft (2026-12-24). **NEEDS HUMAN REVIEW.** Nothing here changes protocol;
where this document proposes something new (the GoS ladder, a grade report, an evidence bundle),
it is marked **[PROPOSED]** and tracked as a gap in §10 and in the plan.
**Code baseline:** branch `swarm-enablement` (tip `61dcc54`), which is about to merge into `alpha`
(`45c14e3`). Where the two differ, this document follows `swarm-enablement` and says so. File paths
below are relative to the repository root.
**Coming change flagged throughout:** the parallel Major "CNSA 2.0 PQC Migration" (ML-DSA-87 for
every signature; stamps Merkle-batched per chronon; signed checkpoints, with walking from genesis
always kept possible). Paragraphs marked **[CNSA Δ]** describe how a use case changes when that
Major lands.

---

## 0. How to read this document

1. §1 Purpose, actors, glossary pointer.
2. §2 **What a stamp proves**. Read this first. Every use case depends on it.
3. §3 **Grades of Service (GoS)**: the ladder, how an adversary breaks each grade, and how a
   verifier computes the grade of a stamp.
4. §4 Status legend.
5. §5 **Layer 1**: human users and their applications (UC-L1-xx).
6. §6 **Layer 2**: what one time family exposes, to applications and to peers (inventory + UC-L2-xx).
7. §7 **Layer 3**: what the P2P network gives humans and foretias itself (UC-L3-xx).
8. §8 **Scale classes**: from embedded (inside one device) to interplanetary.
9. §9 Traceability matrix.
10. §10 Gaps and open questions for the human.

---

## 1. Purpose, actors, glossary

### 1.1 Purpose

Foretias has many specifications describing *mechanisms* (chronons, calendars, Communerdette,
mirroring, probity, epochs), but very few describing *who uses them, for what, and with what
guarantee*. This document organizes the use cases into three layers:

- **Layer 1, human user layer.** A person wants to show that an image, web page, document or
  release existed in a given form by a given time. What does their application do, step by step,
  and which foretias calls does it make?
- **Layer 2, inside one time family.** The APIs a `foretias serve` process exposes to human
  applications (CLI, JSON-RPC, client library) and to peers (libp2p protocols, PtP Noise transport,
  DHT records, gossip). What they are, how an operator runs them, and their real status in code.
- **Layer 3, the P2P network.** What needs (human and foretias-internal) are met only because
  many families cooperate: discovery, cross-peer verification, witnesses, durability, audit,
  reputation, consensus.

All three layers are graded by one measurable **Grade of Service (GoS)** (§3): how much
independent evidence stands behind a stamp, from how many peers, and how durable it is.

### 1.2 Actors

| Actor | Who | Typical layer |
|-------|-----|---------------|
| **End user** | A person who wants something stamped or checked; never sees foretias internals. | L1 |
| **Application developer** | Writes the program that stamps/verifies on the end user's behalf (desktop app, CI job, archive system, browser extension). | L1 → L2 |
| **Verifier / relying party** | Anyone checking a stamp later: a court, a reviewer, a customer, an auditor. May not run foretias. | L1, L3 |
| **Auditor** | A verifier that checks the network itself: calendars, witnesses, mirrors, storage proofs. | L2, L3 |
| **Family operator** | Runs one or more `foretias serve` processes (time families); handles persistence, monitoring, upgrades. | L2 |
| **Peer family** | Another time family: discovers, witnesses, mirrors, cross-verifies. | L2, L3 |
| **Mirror** | A peer family that agreed to keep a copy of another family's calendar. | L3 |
| **Epoch committee member** | A high-probity family that co-signs an epoch snapshot (specified, §7). | L3 |
| **Embedded component** | A chip, card or subsystem running its own chronomatter inside one device (§8). | L2, L3 |
| **Adversary** | Anyone trying to backdate, forge, suppress or make evidence unavailable (§3.3). | all |

### 1.3 Glossary

Terms (chronon, chronon record, pen, foretis/stamp, genesis, TBID, time family, Communerdette,
Take 3 gate, mirror, DHT, FB/GNF) follow `specs/foretias-v1.md` §2 and the glossary in the
2026-12-18 briefing (Part D). Terms new in this document:

- **Grade of Service (GoS):** §3. Written `GoS-n[parameters]`, e.g. `GoS-2[k=3, Δ=5c, dom=swarm]`.
- **Evidence bundle [PROPOSED]:** a self-contained file holding a stamp plus everything a verifier
  needs to compute its grade without contacting the issuer (§3.5, UC-L1-07).
- **Witness:** a peer family whose valid attestation of the issuer's chronon record is recorded.
- **Witness domain:** the set within which witnesses are counted as independent: `device`, `org`,
  `swarm`, `planet`, `system` (§3.2, §8).
- **Pen:** the per-chronon signing key. After its chronon the pen is cryptographically disabled
  from producing further signatures.

---

## 2. What a stamp proves (and what it does not)

### 2.1 Today (code on `swarm-enablement`)

`Chronomatter::stamp` (`p2p/core-engine/src/chronomatter/mod.rs` ~407) does, for each request:

1. advances the chronon counter (`current_tick += 1`), so **every stamp gets its own chronon k**;
2. generates a fresh pen for chronon k and builds chronon record k;
3. computes `content_hash = SHA-256(content)`;
4. builds `ForetisRecord { chronon_number: k, content_hash, tbid, echo, tbn,
   time_being_reference_time }` (`p2p/core-engine/src/foretias/tick.rs` ~170) and signs its
   postcard encoding with pen k (Ed25519);
5. returns `{foretis, signature, signature_algorithm}` immediately (`handlers.rs::handle_stamp`).

Stream E (R9) fixed the rule "a stamp at chronon k is signed by k's pen and produces record k"
(`ForetisRecord::signing_chronon()`).

**What this proves:**

- **Upper bound in the family's own order.** The content existed no later than the moment pen k
  was cryptographically disabled, i.e. before chronon record k+1 was produced (its
  `forward_foretis` is signed by pen k as the handover). Within one family's chain, a stamp at k is
  ordered after every stamp at < k and before every stamp at > k.
- **Wall-clock claim is self-asserted.** `time_being_reference_time` ("UE+<ns>ns") is inside the
  signed payload, so it cannot be altered after signing, but it is whatever the issuer's clock said.
  `chronon_number` is a sequence number, not a time (`CLAUDE_PRE_P2P_PRODUCT_AND_CODE_REVIEW.md`
  §2.2; `foretias-v1.md` §2.2 still says nanoseconds; divergence noted in §10).
- **Binding to real time comes only from outside.** Other families witnessing record k (or a later
  record) bound *when* the chain existed. That is GoS-2 (§3).

**What it does not prove:**

- **Not a lower bound.** A stamp never proves content was created *after* some time. For that, the
  content must embed something unpredictable and fresh, e.g. the hash of a recent chronon record of
  some family (UC-L1-14).
- **Not the stamp set.** Chronon records do not contain the stamped content hash; they contain only
  `chronon_stamp_count` inside the auto-attestation blob. A dishonest operator who secretly kept
  pen k (did not disable it) could sign *another* foretis for chronon k later, and nothing in the
  chain or in any witness's record would contradict it. Today, the "pen is disabled" property is
  an operator promise, enforced by honest software, not by evidence. **[CNSA Δ]** Merkle batching
  closes this: the root of all stamps of chronon k is signed at chronon close and becomes part of
  the chain, so a stamp not under that root is detectably not part of chronon k, and once peers
  witness the next record, the set is fixed in time by them too.
- **Not truth, legality or authorship** (`WHITEPAPER_SPEC.md` §7).

**Privacy note.** The CLI and client library send the **raw content** (hex) to the server, up to
1 GiB (`handlers.rs` `MAX_CONTENT_BYTES`). Applications that care about confidentiality should
stamp a digest of the document, not the document (UC-L1-02). The server then stamps
`SHA-256(digest)`; verification must present the same digest.

**Identity lifetime.** Per `FORETIAS_0_OVERVIEW.md` §0.1, a process start creates a new TBID; a
restart is a new, unrelated identity (`TimeFamilyServer::new_with_config` builds a fresh
Chronomatter). A stamp's issuer therefore lives only as long as one `serve` run. After that its
calendar survives only as a file (dormant serving) or at mirrors. This makes durability (GoS-3)
essential for any stamp meant to outlive the process.

### 2.2 **[CNSA Δ]** After the CNSA 2.0 PQC Migration

| Aspect | Today | After CNSA Major |
|--------|-------|------------------|
| Pen / stamp signature | Ed25519, 64 B | ML-DSA-87, 4,627 B (signs the batch root, not each stamp) |
| TBID | Ed25519 + SPHINCS+ (96 B) | ML-DSA-87 (public key 2,592 B) |
| Content hash | SHA-256 | SHA-384 |
| Stamps per chronon | one (each stamp opens its own chronon) | many; Merkle tree per chronon |
| Receipt returned | immediately, final | provisional ticket at request time; **final receipt at chronon close** (root signature + inclusion path), ≤ `chronon_ns` (60 s default) later |
| Receipt size | ~0.3 KB JSON | ~4.6 KB + 48 B × log2(stamps in chronon) |
| Chain anchoring (GoS-1) | walk from genesis (planned D1 option a) | signed checkpoints; walking from genesis kept as the proof of the checkpoints |
| Stamp-set integrity | operator promise | committed root; witnessed at GoS-2 |

User-visible consequences: applications must wait (or poll) up to one chronon for a final
receipt; receipts are larger; old Ed25519 stamps need a legacy verifier (open question Q11).

---

## 3. Grades of Service (GoS) **[PROPOSED]**

### 3.1 Principles

1. **A grade is computed by the verifier, from evidence it has checked itself.** "The server said
   valid" is evidence of only one thing: the server's word (GoS-0).
2. **Grades are cumulative.** A stamp has grade n only if every condition of grades 0..n holds.
3. **Every grade carries its parameters.** A report never says just "GoS-2"; it says
   `GoS-2[k=3, Δ=5c, dom=swarm]`, so a relying party can apply its own threshold.
4. **Grades describe evidence, not hope.** A grade can rise over time (witnesses arrive, mirrors
   accept) and can fall (mirrors expire, an algorithm is broken). A grade is always reported with
   the time it was computed (`as_of`).
5. **Tied to existing mechanisms.** Each grade maps to mechanisms already specified (chain
   verification, mutual attestation, mirroring + proof of storage, epoch consensus). Grades 5–6 are
   placeholders for scales nothing specifies yet.

### 3.2 The ladder

| GoS | Name | The verifier has checked | Guarantee in plain words | Mechanism |
|-----|------|--------------------------|--------------------------|-----------|
| **GoS-0** | Issuer-asserted | The issuer (or a library holding its calendar) answered `valid: true`; or the stamp signature verifies against a pen key taken from records the verifier has not authenticated. | "The family that issued this says it is real." | `verify` (method `local`), `verify-with-proof` today, standalone library |
| **GoS-1** | Chain-anchored | Stamp signature under pen k, and record k authenticated back to the TBID's genesis signature (walk) or to a signed checkpoint. | "TBID X stamped this at position k of X's own unbroken chain." No real-time claim beyond X's own clock. | `tick::verify`, `verify_pair`, Take 3 gate (`clean_auth.rs`), D1 anchoring, §19 checkpoints |
| **GoS-2** | Witnessed `[k, Δ, dom]` | GoS-1, plus valid attestations of X's record k' (k ≤ k' ≤ k+Δ) by **k distinct witness families**, each witness itself checked at GoS-1, independent within domain `dom`. | "At least k independent families saw X's chain reach this stamp, by their own times T₁..T_k." Real-time upper bound = the (f+1)-th earliest witness time, for tolerated f dishonest witnesses. | Mutual attestation (`COMBINED_GROUP4_SPEC.md` §5, `COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md` FB/GNF), `external_attestations` |
| **GoS-3** | Durable `[m, τ]` | GoS-2, plus X's chain segment (anchor..k', with its attestations) held by **m independent mirrors**, each of which passed a storage proof within the last τ. | "Even if X and its operator vanish, at least m others can still prove this stamp." | Mirroring (`COMBINED_GROUP4_SPEC.md` §3), proof of storage (§4), `/attest/{TBID}` providers (`COMBINED_GROUP7_COMMUNERDETTE_SPEC.md` §19.5) |
| **GoS-4** | Epoch-anchored `[t/n, E]` | GoS-3, plus X's chain head at ≥ k' is included in an epoch snapshot signed by a threshold t of an n-member committee, epoch length E. | "The swarm as a whole, through a threshold committee, has fixed X's chain up to this stamp." | Epoch consensus (`FORETIAS_2_P2P_8_epoch_consensus.md`); needs a calendar-heads field (not specified, §10 G9) |
| **GoS-5** | Planet-anchored `[r, A]` | GoS-4, plus the epoch snapshot (or X's head) witnessed in **r independent regions/networks**, or anchored in an external public anchor A. | "Families on different continents, operators and jurisdictions saw it." | **Not specified.** |
| **GoS-6** | Interplanetary `[bodies, L]` | GoS-5, plus anchoring across bodies with one-way light time L; time bounds widened by L. | "Witnessed on more than one world; the time bound accounts for light delay." | **Not specified.** |

**Witness domain** (`dom`) states where independence is counted: `device` (components of one
machine), `org` (families run by one organization), `swarm` (families of distinct operators in one
network namespace), `planet`, `system`. A `GoS-2[dom=device]` stamp protects against one faulty
component, not against the device owner (§8.1).

**Synchronicity and chronon semantics (cross-reference).** `specs/CHRONON_SYNCHRONICITY_SPEC.md` defines the
attestation progression L0 (one-way) → L1 (mutual) → L2 (pairwise synchronicity) → L3 (n-way mutual) → L4 (n-way
synchronicity) and maps it onto this ladder (its §9.3): all levels feed GoS-2, with two proposed GoS-2 parameters,
`bound` (one-sided / two-sided) and `sync=[n, w]`; partial round outcomes are graded only from the participants
with checked evidence. It also defines what a chronon means and how verify output explains it (its §3, §6).

**Durability is a different axis from authenticity.** GoS-3 adds survivability, not stronger
forgery resistance. It sits on the ladder because a stamp nobody can check in ten years is, for the
end user, as bad as a forged one. Open question Q2 asks whether to split it out as a second axis.

### 3.3 What an adversary must do to break each grade

| GoS | To make a false stamp pass (backdate / forge) | To make a true stamp fail (suppress / lose) | Residual risk today |
|-----|-----------------------------------------------|---------------------------------------------|---------------------|
| 0 | Control the issuer's answers, or the channel between verifier and issuer (the Noise remote-static pinning fixes 3a/3b await approval on `security-fixes`). | Take the issuer offline. | Full trust in one operator. |
| 1 | Be the operator of X: build a fresh TBID with a fabricated chain and any self-asserted times; or keep pen k to sign a new foretis for chronon k later (§2.1). Or obtain X's TBID key (genesis signer) and fork the chain. | Lose X's calendar (process exit without persistence or mirrors). | Operator can backdate inside its own chain; fresh-identity fabrication undetectable. |
| 2 | Collude with ≥ k witnesses (or ≥ f+1 for the time bound), or run k sybil identities that the verifier accepts as independent. Today also: retained-pen backdating by X alone is still possible (records do not commit the stamp set). **[CNSA Δ]** Batching closes that hole; then X needs witness collusion. | Witnesses withhold or lose their attestation evidence. | Sybil resistance: no operator identity, no `FamilyRecord` in production (§10 G6). |
| 3 | Same as GoS-2 (durability adds no authenticity). | Make all m mirrors and X lose or withhold data within τ, without failing storage proofs. | Mirrors not triggered in production `serve` (§6). |
| 4 | Corrupt ≥ t committee members of the epoch, plus everything for GoS-2. | Suppress the epoch snapshot (special elections, `FORETIAS_2_P2P_8` §9). | FROST is Ed25519 (not PQ); snapshot has no calendar heads. |
| 5–6 | Corrupt witnesses across r regions / bodies. | Partition regions longer than retention. | Unspecified. |

**Cryptographic break** (e.g. a large quantum computer against Ed25519): breaks every grade at once
for stamps whose evidence is only Ed25519. Defense: re-anchor old evidence bundles under a stronger
algorithm *before* the old one falls (UC-L1-11), and the CNSA Major.

### 3.4 Measurable parameters

| Parameter | Meaning | Unit | Suggested default for reports |
|-----------|---------|------|-------------------------------|
| `k` | distinct witness families (GoS-2) | count | relying party chooses; report actual |
| `f` | dishonest witnesses tolerated for the time bound | count | `f = floor((k-1)/2)` |
| `Δ` | how far after k the witnessed record k' may be | chronons (`c`) and seconds | report actual |
| `T_upper` | real-time upper bound: (f+1)-th earliest witness `time_being_reference_time` | UTC | report |
| `t_final` | seconds from stamp request to final receipt | s | today ~RTT; **[CNSA Δ]** ≤ `chronon_ns` |
| `t_witness` | seconds from stamp to the k-th witness | s | depends on `--mutually-attest-every-chronons` |
| `dom` | witness domain | enum | report |
| `m` | mirrors holding the segment | count | `DEFAULT_TARGET_MIRRORS = 3`, `DEFAULT_MIN_MIRRORS = 1` (`task_queue.rs` 201–202) |
| `τ` | max age of the last passed storage proof | s | open (Q4) |
| `t/n, E` | committee threshold/size, epoch length | count, s | E = 1 h (`FORETIAS_2_P2P_8` §1) |
| `r` | independent regions | count | unspecified |
| `L` | one-way light time between anchoring bodies | s | Earth–Mars 182–1,342 s |
| `as_of` | when the grade was computed | UTC | always |

### 3.5 How a verifier computes the grade of a stamp **[PROPOSED]**

Input: `content` (or its digest), the stamp (`foretis`, `signature`, `signature_algorithm`), and
either network access or an evidence bundle. Output: a **grade report**.

```text
fn grade(content, stamp, sources, policy) -> GradeReport:
    r = GradeReport { gos: none, as_of: now(), params: {}, failures: [] }

    # GoS-0: signature over the foretis, content hash matches
    rec_k = sources.chronon_record(stamp.tbid, k = stamp.signing_chronon())
    if !verify_sig(rec_k.public_key, stamp.foretis, stamp.signature): return r.fail("sig")
    if hash(content) != stamp.content_hash:                    return r.fail("content")
    r.gos = 0                                    # only the record's source vouches for rec_k

    # GoS-1: authenticate rec_k to the TBID
    anchor = sources.checkpoint_or_genesis(stamp.tbid)          # [CNSA Δ] signed checkpoint
    if !chain_verify(anchor, rec_k, sources):                   return r   # stays 0
    r.gos = 1

    # GoS-2: count independent witnesses of a record k' in [k, k+Δmax]
    ws = []
    for k' in k ..= k + policy.delta_max:
        for att in sources.chronon_record(stamp.tbid, k').external_attestations:
            w = att.attester_tbid
            if w == stamp.tbid or w in ws.ids: continue
            if !verify_attestation(att, sources.chain_of(w)):   continue   # witness at GoS-1
            if !policy.independent(w, ws, policy.domain):        continue
            ws.push((w, att.attester_time, k'))
    r.params.k = len(ws); r.params.delta = max(k' - k); r.params.T_upper = order_stat(ws.times, f+1)
    if len(ws) < policy.k_min:                                  return r
    r.gos = 2

    # GoS-3: mirrors with fresh storage proofs covering [anchor..k']
    ms = [m for m in sources.providers("/attest/" + stamp.tbid)
            if m != stamp.tbid and storage_proof_ok(m, range, max_age = policy.tau)]
    r.params.m = len(independent(ms))
    if r.params.m < policy.m_min:                               return r
    r.gos = 3

    # GoS-4: epoch snapshot with a calendar head of X at >= k'
    snap = sources.epoch_snapshot_covering(stamp.tbid, k')
    if snap and threshold_sig_ok(snap) and snap.head(stamp.tbid) >= k': r.gos = 4
    return r
```

`sources` is either the network (through a local family's CommunerdetteLines, Layer 3) or an
evidence bundle (offline). The same function serves both, so online and offline grades agree.
Today none of this exists as an API (§10 G1–G3). The pieces that exist: `tick::verify` (GoS-0
check), `verify_pair` + Take 3 genesis gate (GoS-1 building blocks, restored by Stream E R8),
`ChrononRecord.external_attestations` and `inspect-attestations` (GoS-2 building blocks),
`storage_proof_verify` (GoS-3 building block).

---

## 4. Status legend

Every use case and API in this document carries one status:

| Code | Meaning |
|------|---------|
| **OK** | Implemented and tested, works in production `foretias serve` (or the CLI against it). |
| **PART** | In the production path, but limited or blocked end-to-end (the note says why). |
| **WIRE** | Implemented (and usually unit-tested) but not wired into production `serve`. |
| **STUB** | Registered, but returns "not yet implemented" or a fixed answer. |
| **SPEC** | Specified only; no code. |
| **NONE** | Not yet specified. |

Blockers cited repeatedly (from `LOCAL_SWARM_ENABLEMENT_SPEC.md` §5 on branch `swarm-enablement`):
**D1** (slice anchoring: a fetched slice that starts mid-chain fails the Take 3 gate, so cross-peer
verify and attestation recording fail), **D8** (shared DHT key `/foretias/{ns}/peers/v1` is
last-writer-wins; discovery incomplete).

---

## 5. Layer 1 — Human users and their applications

Each use case lists: actor, goal, preconditions, the application's programming logic (with the
exact foretias calls), required and achievable GoS (today and after the CNSA Major), failure modes,
and status. Calls are written as CLI commands (`foretias …`, `p2p/foretias-server/src/main.rs`),
JSON-RPC methods (`server/mod.rs` dispatch ~618–651) or client-library calls
(`p2p/foretias-client/src/foretias.rs`).

Common application helper used below:

```text
fn digest(bytes) -> bytes:       # application side, never send private content
    return SHA-384(bytes)        # SHA-256 acceptable today; [CNSA Δ] SHA-384
```

### UC-L1-01 — Stamp a document

- **Actor / goal:** end user wants proof that `contract.pdf` existed in this exact form now.
- **Preconditions:** a reachable family (`foretias serve`) the user trusts or will later have
  graded; or the library in Standalone mode.
- **Logic:**
  ```text
  bytes  = read("contract.pdf")
  d      = digest(bytes)                                      # see UC-L1-02 for why
  stamp  = foretias stamp --message-file d.bin --server H:P --stamp-output contract.stamp.json
           # library: Foretias::connect_one(tbn, "H:P", None)?.stamp(&d, echo).await
           # JSON-RPC: stamp {content: hex(d), echo}
  store(contract.pdf, contract.stamp.json)                    # keep both together
  show("Stamped by TBID …, chronon k, issuer clock says <time_being_reference_time>")
  ```
- **GoS:** at issue time GoS-0 from the user's view (the receipt is signed, but nothing is checked
  yet). The stamp can later reach GoS-1/2 if evidence exists. **[CNSA Δ]** `stamp` returns a
  ticket; the app waits ≤ one chronon (default 60 s) for the final receipt, and must show
  "pending" until then.
- **Failures:** server unreachable → `stamp failed: Foretias network error`; dormant server →
  JSON-RPC `DORMANT_ERROR` "node is dormant"; content > 1 GiB → invalid params.
- **Status:** **OK** (GoS-0 receipt). Not recorded in the chain by content (§2.1).

### UC-L1-02 — Stamp a private image without disclosing it

- **Actor / goal:** a photographer stamps an unpublished photo; the family operator must not see it.
- **Logic:** stamp `digest(image)` only (UC-L1-01). Keep the image, the digest algorithm name and
  the stamp. Verification presents the digest again.
- **GoS:** as UC-L1-01.
- **Failures:** a verifier who hashes the image with a different algorithm, or presents the image
  instead of the digest, gets `valid: false`. The app must record the digest algorithm with the
  stamp.
- **Status:** **PART**: works, but the CLI/library default sends raw content; the digest-first
  pattern is not documented or offered as a flag (§10 G12).

### UC-L1-03 — Stamp a website snapshot

- **Actor / goal:** a journalist proves what a web page showed at a moment.
- **Logic:**
  ```text
  capture = fetch_and_archive(url)                 # e.g. WARC: HTML + resources + HTTP headers
  manifest = canonical_json({url, fetched_at_local, files: [(path, digest(f)) for f in capture]})
  stamp = foretias stamp --message-file digest(manifest) …
  store(capture, manifest, stamp)
  ```
- **GoS:** as UC-L1-01. The stamp proves the *capture* existed; that the capture is faithful to
  the site is the capturing tool's claim (WHITEPAPER §7).
- **Failures:** non-canonical manifest → later verifiers cannot rebuild the same digest.
- **Status:** **PART**: the stamping call works; no manifest format or capture guidance exists
  (§10 G13).

### UC-L1-04 — Verify online against the issuer

- **Actor / goal:** a verifier checks `contract.pdf` + `contract.stamp.json` with the family that
  issued it.
- **Logic:**
  ```text
  out = foretias verify --message-file digest(contract.pdf) --foretis-file contract.stamp.json \
                        --server ISSUER:P
        # JSON-RPC: verify {content, foretis, signature, signature_algorithm, cross_node: true}
  # out = {"valid": bool, "method": "local", "note"?: …}
  ```
- **GoS:** **GoS-0** (the issuer's word).
- **Failures:** `valid: false` means signature or content mismatch only; "could not check" is now an
  error, not `false` (D5, `ForetiasError::ProofUnavailable`/`Network`).
- **Status:** **OK**.

### UC-L1-05 — Verify through a different family (issuer offline or untrusted)

- **Actor / goal:** the issuer is gone or the verifier prefers another node.
- **Logic:** `foretias verify … --server OTHER:P`. The other node sees a foreign TBID, resolves it
  via the DHT and fetches the issuer's chronon via `CommunerdetteLine` (`handle_verify`,
  method `cross_node`).
- **GoS:** intended GoS-1 (the answering node authenticates the chain), but the verifier still
  receives only that node's word: GoS-0 from the verifier's view unless it checks evidence itself.
- **Failures:** issuer unreachable → error (not `false`); mid-chain slice rejected by the Take 3
  gate (D1) → error.
- **Status:** **PART**: blocked by D1 and needs the issuer to be online (no mirror serves it yet).

### UC-L1-06 — Verify with proof (client-side check)

- **Actor / goal:** a verifier wants to check the signature itself instead of trusting a `valid`.
- **Logic:** `foretias verify-with-proof --message-file … --foretis-file … --server H:P`. The client
  fetches records k..k+1 of the stamp's TBID (`get_calendar_slice {tbid, cal_chronon_start: k,
  count: 2}`), checks the records' TBID field matches, and runs `tick::verify` locally
  (`Foretias::verify_with_proof`).
- **GoS:** **GoS-0**: the two records are not authenticated back to genesis; the TBID check reads a
  server-supplied field (D1 note). Becomes GoS-1 once D1 anchoring lands in the client.
- **Failures:** foreign TBID unavailable → `ProofUnavailable` error.
- **Status:** **PART**. Spec name in `CLI_SPECIFIED.md` §3.4 is `prove-verification`; the binary
  (on `alpha` and `swarm-enablement`) says `verify-with-proof`.

### UC-L1-07 — Verify offline from an evidence bundle

- **Actor / goal:** a verifier with no network (air-gapped court system, a reader decades later)
  checks a stamp.
- **Logic [PROPOSED]:**
  ```text
  bundle = {stamp, chain_segment: [anchor..k'], checkpoints, witness_records: {tbid: segment},
            storage_proofs, epoch_snapshot?, algorithms, created_at}
  report = foretias grade --bundle stamp.bundle --message-file …      # no network
  ```
  The producer side would export it: `foretias export-evidence --foretis-file … --server …`.
- **GoS:** whatever the bundle proves (up to GoS-4).
- **Status:** **NONE**: no bundle format, no offline verify command. Pieces: `inspect-attestations`
  checks attestations inside a calendar file offline (§10 G2).

### UC-L1-08 — Prove a version existed before a dispute (priority claim)

- **Actor / goal:** an inventor shows a design existed before a competitor's filing date D.
- **Logic:**
  ```text
  # at creation time
  s = stamp(digest(design_v3))
  # at dispute time
  report = grade(design_v3, s, sources=network or bundle, policy{k_min: 3, dom: swarm})
  claim  = report.gos >= 2 and report.T_upper < D
  ```
- **GoS:** needs **GoS-2** at least: an adversarial counterparty will argue the issuer backdated
  (GoS-1 cannot exclude that, §3.3). GoS-3 if the dispute comes years later.
- **Failures:** too few witnesses; witnesses not independent; issuer chain lost.
- **Status:** **PART**: stamping works; GoS-2 evidence is not recorded in the swarm yet (D1), and
  no grade report exists. **[CNSA Δ]** after batching, GoS-2 also excludes retained-pen backdating.

### UC-L1-09 — Batch-stamp many files

- **Actor / goal:** stamp 100,000 photos or log segments at once.
- **Logic (application-side Merkle tree, works today):**
  ```text
  leaves = [digest(f) for f in files]
  root, paths = merkle(leaves)                 # store each file's path
  s = stamp(root)                              # one stamp
  for f: store(f, path_f, s)                   # proof = path_f + s
  # verify: recompute root from digest(f) and path_f, then verify(root, s)
  ```
  Stamping each file separately also works, but today each stamp opens a new chronon and a new
  pen (one keypair generation and one record per stamp), which is slow and bloats the calendar.
- **GoS:** as the root stamp.
- **Status:** **PART**: the stamp call works; there is no client helper or proof format for
  app-side batching (§10 G13). **[CNSA Δ]** the family batches internally per chronon; apps may still
  batch client-side for very large sets, and every receipt carries its own inclusion path.

### UC-L1-10 — Stamp a software release in a CI pipeline

- **Actor / goal:** a CI job stamps release artifacts so users can check them later.
- **Logic:**
  ```text
  root = merkle([digest(a) for a in artifacts])
  foretias stamp --message-file root.bin --server $FORETIAS --stamp-output release.stamp.json || fail
  publish(artifacts, release.stamp.json, merkle_paths)
  # gate (optional): foretias verify … ; exit code != 0 fails the build
  ```
- **GoS:** GoS-0 at build time; release consumers want GoS-2.
- **Failures:** non-zero exit on network failure; CI must retry or fail.
- **Status:** **PART**: stamping and verify exit codes work; no grade gate (`--require-gos`),
  no "wait for witnesses" mode (§10 G1). **[CNSA Δ]** the job must wait ≤ one chronon for the final
  receipt.

### UC-L1-11 — Long-term archival verification (decades)

- **Actor / goal:** an archive must still prove in 2056 that a record existed in 2026.
- **Logic [PROPOSED]:**
  ```text
  s = stamp(digest(record)); wait until grade(s) >= GoS-3
  bundle = export_evidence(s)                    # UC-L1-07
  every N years or when an algorithm weakens:
      s2 = stamp(digest(bundle))                 # re-anchor under the current algorithms
      bundle = bundle + s2                       # chain of custody of the evidence
  ```
- **GoS:** GoS-3 minimum (the issuing process has long exited, §2.1 identity lifetime).
- **Failures:** mirrors expired; evidence only in Ed25519 after Ed25519 is broken.
- **Status:** **NONE** (bundle, re-anchoring procedure) / **WIRE** (mirroring). **[CNSA Δ]**
  essential: today's Ed25519 evidence is exactly what a future quantum computer can forge.

### UC-L1-12 — Third-party verification without running foretias

- **Actor / goal:** a customer or judge receives a stamp and has no foretias installation.
- **Logic [PROPOSED]:** a standalone verifier (single static binary, or WebAssembly page) that runs
  `grade()` on an evidence bundle, or a public verify endpoint run by any family.
- **GoS:** offline verifier: whatever the bundle proves. Public endpoint: GoS-0 (that endpoint's word).
- **Status:** **NONE** (standalone verifier); **WIRE** (an HTTP JSON-RPC listener exists,
  `TimeFamilyServer::start_http`, but `serve` never starts it; `FORETIAS_6_HTTPS_TRANSPORT_SPEC.md`
  is SPEC).

### UC-L1-13 — Show which of two parties acted first

- **Actor / goal:** two organizations dispute whose bid arrived first.
- **Logic:** each stamps its bid; the comparison needs a common timeline.
  ```text
  if sA.tbid == sB.tbid: order by chronon_number          # same chain: exact order
  else: compare T_upper(sA) vs T_lower(sB) from witness evidence (GoS-2 on both)
  ```
- **GoS:** same family: GoS-1 suffices for order. Different families: GoS-2 on both, and the answer
  can be "undecidable" when the bounds overlap.
- **Status:** **PART**: same-family order works today (verify each, compare chronon numbers);
  cross-family needs GoS-2 (D1) and a lower bound (UC-L1-14).

### UC-L1-14 — Prove content was created *after* a time (freshness)

- **Actor / goal:** prove a photo was taken after an event (proof of "no earlier than").
- **Logic:**
  ```text
  latest = get_calendar_slice {latest: true, count: 1}        # any family's newest record
  embed(hash(latest), into the photo metadata or the manifest)
  s = stamp(digest(photo_with_embedded))
  # lower bound = time latest was produced (witnessed), upper bound = T_upper(s)
  ```
- **GoS:** the lower bound is as strong as the evidence that `latest` was not predictable earlier
  (witnessed record → GoS-2 quality).
- **Status:** **PART**: `get_calendar_slice {latest: true}` exists (Stream B/F) over JSON-RPC and
  the library's `calendar_slice`; no CLI command or helper (§10 G14).

### UC-L1-15 — Seal an append-only log or audit trail

- **Actor / goal:** a regulated service proves its logs were not altered later.
- **Logic:**
  ```text
  every minute: h = hash(h_prev || new_log_lines); s = stamp(h); append(s)
  audit: recompute h-chain; verify each s; grade the last s
  ```
- **GoS:** GoS-2 for audits by outside parties.
- **Status:** **PART**: stamping works; GoS-2 blocked (D1).

### UC-L1-16 — Stamp sensor data on a device (no network)

- **Actor / goal:** a logger or IoT device stamps its own readings with no server
  (`THIN_CLIENT_SPEC.md` §4.1 Level 1 use case).
- **Logic:** `Foretias::new(tbn, Some(path))?.stamp(&digest(reading), echo)`; persist calendar;
  later upload the calendar for mirroring/witnessing.
- **GoS:** GoS-0/1 locally (self-attested). Rises only after the calendar is witnessed later, and
  then only for chronons after the first witness (earlier chronons could have been fabricated).
- **Status:** **OK** (Standalone level; `Foretias::from_persist` gives verify-only reload).
  Uploading for later witnessing: **NONE**.

---

## 6. Layer 2 — Inside one time family

### 6.1 Inventory: what a family exposes

**Transports into one dispatch table.** The same JSON-RPC method table
(`p2p/foretias-server/src/server/mod.rs` `process_request_from_value`, ~590–651) is reached by:
(a) **PtP Noise_XX TCP** on `--addr` (C11 Noise_XX; 4-byte length prefix; used by the CLI and by
`foretias-client`'s `noise_ptp`), (b) **libp2p request_response** `/foretias/{ns}/rpc/1.0.0`
(`communerd/p2p/rpc_protocol.rs`; `impl CommunerdRpcHandler for TimeFamilyServer`), and (c) an
**HTTP** listener (`start_http`, axum) that `serve` does not start. There is **no split between
methods for human applications and methods for peers, and no per-method authorization**: every
method is reachable by every caller on every transport (§10 G5).

#### 6.1.1 CLI (`p2p/foretias-server/src/main.rs`, `swarm-enablement`)

| Command | Purpose | Status |
|---------|---------|--------|
| `serve` | Run a time family: `--addr`, `--chronon-ns`, `--persist-path`, `--start-dormant`, `--peer`, `--mutually-attest-every-chronons`, `--request-timeout-secs`, `--p2p-listen`, `--p2p-port-range`, `--p2p-dial`, `--known-servers/-k`, `--dht-namespace`, `--dht-bootstrap`, `--max-discovered-peers` | **OK** |
| `stamp` | Stamp content (`-m`, `-M`, `-o`, `-s`) | **OK** |
| `verify` | Server-side verify; prints `{valid, method, note}` | **OK** local / **PART** cross-node (D1) |
| `verify-with-proof` | Fetch k..k+1 by TBID, verify locally | **PART** (no chain anchoring) |
| `status` | `{tbid, tbn, tick_count, peer_count, discovered_tbids, p2p_enabled, dormant}` (new on `swarm-enablement`) | **OK** |
| `inspect-attestations` | Offline check of external attestations in a calendar file against the attester's own tick key | **OK** (real swarm records 0 attestations until D1) |
| `info` | Node information (`CLI_SPECIFIED.md` §3.6) | **SPEC** |
| `grade`, `export-evidence`, offline verify | §3.5, UC-L1-07 | **NONE** |

#### 6.1.2 JSON-RPC methods (`server/mod.rs` ~618–651; handlers in `server/handlers.rs`)

| Method | Intended caller | Purpose | Status |
|--------|-----------------|---------|--------|
| `ping` | any | liveness | **OK** |
| `channel_bind_challenge` | peer Communerdette | channel binding, dual-signed (Ed25519 + SLH-DSA) nonce response | **OK** (Toppoli L2) |
| `authenticated_ping` | peer Communerdette | L2 liveness signed by TBID fast key | **OK** |
| `stamp` | app, peer | stamp content | **OK** |
| `route_stamp` | app, peer | stamp on a target TBID (self → local; foreign → via Communerd) | **OK** self / **PART** foreign (DHT TBID resolution, D8) |
| `verify` | app, peer | verify; `cross_node` for foreign TBIDs | **OK** / **PART** (D1) |
| `status` | app, operator | status JSON | **OK** |
| `get_calendar_slice` | app, peer | records; `tbid`, `latest` params (D5) | **OK** local / **PART** foreign (D1) |
| `integrity_check` | operator, auditor | chain check over a range | **OK** |
| `get_chronon` | peer, auditor | one record from the persisted CalendarStore (needs `--persist-path`) | **OK** (handler) / no production caller |
| `get_chronon_chain` | peer, auditor | range from CalendarStore, with coverage | **OK** (handler) / no production caller |
| `get_peer_score` | operator | probity score of a peer | **OK** (scores mostly empty in practice) |
| `collision_status` | operator | heartbeat/collision counters, dormant flag | **OK** |
| `get_latest_epoch` | any | FROST epoch data | **STUB** (always error) |
| `verify_epoch_snapshot` | any | verify snapshot | **STUB** (always `valid: false`) |
| `stamp_my_chronon` | peer | ask us to attest the requester's chronon; enqueues `DoChrononAttestation` | **PART**: does **not** check `requester_tbid` against the authenticated connection (`COMBINED_GROUP4_SPEC.md` §5.4 step 1) — §10 G5 |
| `stamp_my_chronon_block` | peer | epoch-level attestation; enqueues `DoEpochAttestation` | **PART** (same gap) |
| `mirror_announce` | source family | "will you mirror TBID X?" | **OK** responder / **WIRE** initiator (no trigger, below) |
| `history_dump_request` / `_ack` / `_chunk` / `_complete` | source family | ship history; each chunk record passes the Take 3 chain gate | **OK** responder (`mirror_integration` test un-ignored by Stream E) / **WIRE** initiator |
| `mirror_health_check` | source family | mirror liveness + tick count | **OK** responder / **WIRE** initiator |
| `storage_proof_request` / `storage_proof_verify` | challenger | Merkle range proof over CalendarStore blocks | **WIRE**: handlers registered; no challenger task, no probity emission (`COMBINED_GROUP4_SPEC.md` §4.5) |
| `mirror_request`, `mirror_accept`, `ship_batch`, `ship_ack`, `stream_tick`, `stream_ack`, `mirror_mutual`, `mirror_reconcile` | source family | older mirror replication surface | **WIRE** responder only; the Communerdette initiator side returns "not yet implemented" (`communerdette.rs` ~862–877) |
| `wtdyh`, `witness_attestation`, `bruderschaft_init`, `fb_stamp_demand`, `is_fast_buddy` | peer | FB/GNF protocol (`COMBINED_GROUP6_MUTUAL_ATTESTATION_SPEC.md`) | **SPEC** |
| family-record request (FamilyRecord over connection) | peer | `COMBINED_GROUP7_COMMUNERDETTE_SPEC.md` §19.3–19.4 | **SPEC** |
| signed checkpoint fetch | peer, verifier | Calendar-signed blocks (§19.6/§19.9; CNSA Major) | **SPEC** |
| `get_stamp_receipt` (final batched receipt) | app | **[CNSA Δ]** | **NONE** |
| `grade` / evidence export | app, verifier | §3.5 | **NONE** |

#### 6.1.3 libp2p protocols, gossip topics, DHT keys (`p2p/foretias-server/src/communerd/`)

| Item | Name | Purpose | Status |
|------|------|---------|--------|
| Request/response | `/foretias/{ns}/rpc/1.0.0` (`p2p/behaviour.rs` ~63, `rpc_protocol.rs`) | JSON-RPC between families (same dispatch table) | **OK** |
| Kademlia | `/foretias/kad/{ns}/1.0.0` (`behaviour.rs` ~42); forced server mode (D9) | DHT | **OK** |
| Identify | `/foretias/0.4.0` | address exchange | **OK** |
| Ping | libp2p ping | connection liveness | **OK** |
| TBID proof handshake | `p2p/tbid_handshake.rs` | prove TBID after libp2p Noise | **WIRE** (only tests construct it; channel binding uses `channel_bind_challenge` instead) |
| Gossip | `/foretias/{ns}/heartbeat/v1` (`p2p/gossip.rs`) | signed heartbeats → collision detection → dormancy | **OK** when the swarm runs (`Communerd::enable_p2p` spawns the broadcaster; not exercised in a multi-process swarm test) |
| Gossip | `/foretias/{ns}/probity/v1` | signed probity reports, U-shape aggregation | **PART**: receive/aggregate wired; emission only from Communerdette liveness outcomes (`communerdette.rs` ~1071) |
| DHT record | `/foretias/{ns}/tbid/{tbid}/v1` (`registration.rs` ~138) | signed `PeerRegistrationRecord` (signed by Chronomatter with the TBID Ed25519 half, D7) | **OK** (dormant nodes only discover) |
| DHT record | `/foretias/{ns}/peers/v1` (`registration.rs` ~148) | shared peer list | **PART** (D8, last-writer-wins) |
| DHT record | `/foretias/{ns}/family/{tbid}/v1` (`communerd/mod.rs` ~1406) | FamilyRecord publication/fetch | **WIRE** (`publish_family_record` never called by `serve`; note §19.2 says FamilyRecord should travel over the connection, not the DHT) |
| DHT provider | `{ns}/foretias/mirror-willing/v1`, `{ns}/foretias/verifier-willing/v1` (`capabilities.rs`) | capability discovery | **WIRE** (tests only) |
| DHT provider | `/foretias/{ns}/attest/{TBID}` | who can verify TBID's stamps | **SPEC** (§19.5) |

#### 6.1.4 Client library (`p2p/foretias-client/src/`)

| API | Purpose | Status |
|-----|---------|--------|
| `Foretias::new(tbn, persist)` / `with_config(Standalone)` | Level 1, in-process family | **OK** |
| `Foretias::from_persist(path)` | verify-only reload | **OK** |
| `Foretias::connect` / `connect_one` / `with_config` (PtP variant) | Level 2, PtP Noise client | **OK** |
| `Foretias::join` / `with_config` (P2P variant) | Level 3, P2P | **PART**: builds a PtP client with a stored config; does not join a swarm (`THIN_CLIENT_SPEC.md` §4.3 is SPEC) |
| `stamp`, `verify`, `verify_detailed` (`VerifyOutcome{valid, method, note}`) | operations | **OK** |
| `verify_with_proof` → `VerificationReport` | client-side check | **PART** (GoS-0, UC-L1-06) |
| `calendar_slice`, `remote_status`, `status`, `tbid`, `tbn`, `current_tick` | accessors | **OK** |
| `CommunerdReader` | outbound-only PtP tier | **OK** |
| `noise_json_rpc`, `noise_json_rpc_typed` | raw PtP JSON-RPC | **OK** |
| Grade / evidence-bundle API | §3.5 | **NONE** |

#### 6.1.5 Internal capability handle (not an external API, listed for completeness)

`CommunerdetteLine` (`communerd/communerdette.rs` ~1939–2095): `get_calendar_slice`, `get_chronon`,
`get_latest_chronon`, `stamp`, `stamp_chronon`, `status_summary`; 15 s bounded requests; replies
enter as `CleanAuthenticated<R>` only. **OK** as a mechanism; end-to-end use blocked by D1.

### 6.2 Operational use cases (UC-L2-xx)

#### UC-L2-01 — Run a time family

- **Actor:** operator. **Goal:** a family that ticks and accepts stamps.
- **Steps:** `foretias serve --addr 0.0.0.0:4001 --chronon-ns 60000000000 --persist-path /var/lib/foretias`.
  Banner prints TBN, TBID, chronon, P2P listen address and PeerId.
- **GoS provided:** GoS-0/1 to its own stamps.
- **Status:** **OK**. Note: a restart creates a new TBID (§2.1); the previous calendar file
  `<persist>/<TBID_HEX>.json` stays on disk for dormant serving.

#### UC-L2-02 — Persist and restore

- **Steps:** with `--persist-path DIR`, the calendar is saved after each stamp and on SIGINT/SIGTERM
  (R6) to `DIR/<TBID_HEX>.json`; an encrypted `DIR/calendar_store.jsonl` (CalendarStore) backs
  `get_chronon*` and storage proofs; mirrors received live under `DIR/mirrors`.
- **Restore:** there is no "resume as the same TBID"; restore means serving the old file dormant
  (UC-L2-03) or from mirrors.
- **Status:** **OK** (save); resume-same-identity is excluded by design (`FORETIAS_0_OVERVIEW.md` §0.1).

#### UC-L2-03 — Start dormant (verify-only)

- **Steps:** `foretias serve --start-dormant --persist-path DIR/<TBID_HEX>.json`. Serves that
  calendar's TBID, never writes it, cannot stamp, only discovers in the DHT (holds no TBID key).
- **Use:** keep old stamps verifiable after the issuing run ended (UC-L1-04/05).
- **Status:** **OK** (Stream F dormant fixes). Serving *several* old TBIDs from one dormant
  process (the human note in `FORETIAS_0_OVERVIEW.md` §0.1): **NONE**.

#### UC-L2-04 — Key handling

- **Facts:** pens live in memory only and are cryptographically disabled after their chronon
  (zeroized handles, `docs/threat_model_v0_5.md` §2); the TBID key signs genesis and the DHT
  registration (D7); the Noise static key is per process; the CalendarStore is encrypted under a KEK
  (atomic nonce counter fix on `security-fixes`, merged into `swarm-enablement`).
- **Operator actions:** none required; there is no key export or import.
- **Gap:** no hardware-backed key option (TPM/HSM/enclave) for operators who need evidence that pens
  were disabled (`CLAUDE_PRE_P2P_PRODUCT_AND_CODE_REVIEW.md` §8.4) — §10 G15.
- **Status:** **OK** (software keys).

#### UC-L2-05 — Status and monitoring

- **Steps:** `foretias status --server H:P` (peer count, discovered TBIDs, tick count, dormant);
  JSON-RPC `collision_status`, `get_peer_score`, `integrity_check`; logs via `tracing`.
- **Gap:** no metrics endpoint, no per-family GoS summary ("how many of my recent chronons reached
  GoS-2/3?") — §10 G4.
- **Status:** **OK** (basic).

#### UC-L2-06 — Serve verification to applications

- **Steps:** answer `verify`, `get_calendar_slice`, `get_chronon`, `get_chronon_chain`,
  `integrity_check` for local TBIDs; for foreign TBIDs fetch through `CommunerdetteLine`.
- **Status:** **OK** local / **PART** foreign (D1).

#### UC-L2-07 — Accept and route stamp requests

- **Steps:** `stamp` locally; `route_stamp {target_tbid}` forwards to another family.
- **Gap:** no rate limiting or quota per client (`docs/threat_model_v0_5.md` §6.2 recommends a
  queue cap) — §10 G5.
- **Status:** **OK** / **PART** (routing needs DHT resolution).

#### UC-L2-08 — Join a swarm

- **Steps:** `serve --p2p-listen /ip4/0.0.0.0/tcp/9901 --known-servers A:9901` (libp2p host:port,
  R3). The family dials known servers, publishes its signed registration
  `/foretias/{ns}/tbid/{tbid}/v1`, retries with backoff, and discovers peers.
- **Status:** **OK** (`swarm_cli.rs::swarm_peers_discover_each_other`), incomplete at 10 peers (D8).

#### UC-L2-09 — Respond to attestation requests and attest others

- **Steps:** Calendar enqueues `DoChrononAttestation` every `--mutually-attest-every-chronons`
  against peers chosen round-robin (D2); inbound `stamp_my_chronon` enqueues the same task; the
  remote's stamp of our record is stored on our record as `external_attestations` (D3).
- **GoS provided:** builds GoS-2 for the family's own stamps (evidence lives in the issuer's own
  calendar, FB-style).
- **Status:** **PART**: wired and scheduled (Stream C); recording blocked by D1
  (`scheduled_attestation_records_external_attestation` ignored). FB/GNF protocol: **SPEC**.

#### UC-L2-10 — Accept mirror duty

- **Steps:** answer `mirror_announce` (accept iff `MirrorStore::can_accept_mirror`), then
  `history_dump_*` chunks, each record through the Take 3 chain gate, then `mirror_health_check`.
- **Status:** responder **OK**; as a *source*, the family never starts: the first `FindNewMirror` is
  only enqueued by a `PeerChangeCallback` that production never installs
  (`Communerd::set_peer_change_callback` is called only in tests) or after a mirror expires →
  **WIRE**. Live streaming (`StartStream`) is a placeholder (Group 4 deferred). `DUMP_CHUNK_SIZE = 1`.

#### UC-L2-11 — Answer storage-proof challenges

- **Steps:** `storage_proof_request {tbid, chronon_start, chronon_end}` → Merkle range proof from
  CalendarStore; `storage_proof_verify` with `known_roots`.
- **Status:** **WIRE** (no challenger schedule; probity attributes `storage_verified` /
  `storage_partial` / `storage_failed` not emitted).

#### UC-L2-12 — Audit a calendar offline

- **Steps:** `foretias inspect-attestations --calendar DIR/<TBID>.json` (exit 1 if any invalid).
- **Status:** **OK**. Does not compute a grade or check the attesters' chains.

#### UC-L2-13 — Prove identity to a peer and keep the channel alive

- **Steps:** `channel_bind_challenge` (dual-signed), `authenticated_ping`; Communerdette L1/L2/L3
  liveness tasks.
- **Status:** **OK** (Toppoli L1/L2 tests); TBID binding stays `ClaimedByDht` until application
  binding proof (AGENTS.md Communerdette invariant 6).

#### UC-L2-14 — Advertise capabilities (mirror-willing, verifier-willing, attest provider)

- **Status:** **WIRE** (capability provider keys) / **SPEC** (`/attest/{TBID}`).

#### UC-L2-15 — Separate the application API from the peer API

- **Need:** human applications should reach `stamp`, `verify`, `status`, `get_calendar_slice`,
  grade; peers should additionally reach attestation/mirror/proof methods, after channel binding.
- **Status:** **NONE** (§10 G5).

---

## 7. Layer 3 — What the P2P network provides

Each item: the need, for whom, which GoS it enables, mechanism, status.

### UC-L3-01 — Find other families (discovery)

- **Need:** without discovery, every relationship is hand-configured; witnesses and mirrors cannot
  be chosen at random, which weakens independence.
- **For:** foretias (GoS-2+), operators.
- **Mechanism:** Kademlia, signed `PeerRegistrationRecord`s (`FORETIAS_2_P2P_4_dht_discovery.md`,
  `registration.rs`).
- **Status:** **PART** (D8: 10 peers each found 1–6 of 9).

### UC-L3-02 — Find who can verify a TBID's stamps

- **Need:** the issuer has exited; a verifier needs any holder of its chain.
- **For:** verifiers (GoS-3, UC-L1-05/11).
- **Mechanism:** `/foretias/{ns}/attest/{TBID}` provider records (`COMBINED_GROUP7` §19.5).
- **Status:** **SPEC**.

### UC-L3-03 — Verify a stamp anywhere (cross-peer verification)

- **Need:** "every verifier must reach the issuer" is a single point of failure.
- **For:** humans (UC-L1-05).
- **Mechanism:** `verify {cross_node: true}`, `get_calendar_slice {tbid}` via `CommunerdetteLine`,
  Take 3 gate.
- **Status:** **PART** (D1).

### UC-L3-04 — Independent witnesses (mutual attestation)

- **Need:** a lone operator can fabricate a whole chain under a fresh identity; only outside
  witnesses bound the chain in real time.
- **For:** humans (GoS-2 claims: UC-L1-08/13/15), foretias (probity input).
- **Mechanism:** scheduled `DoChrononAttestation` (Group 4 §5), FB (bilateral, epoch-boundary) and
  GNF (random, one-way) cadences (`COMBINED_GROUP6`), Calendar signature at the boundary
  (D4: not transmitted today).
- **Status:** **PART** (wired; recording blocked by D1; FB/GNF **SPEC**).

### UC-L3-05 — Keep calendars alive after their family exits (mirroring)

- **Need:** a TBID lives for one process run (§2.1); its stamps must outlive it.
- **For:** humans (GoS-3, archival), foretias (priority 4/5 in Calendar's hierarchy).
- **Mechanism:** Group 4b mirroring (`COMBINED_GROUP4_SPEC.md` §3), MirrorStore.
- **Status:** **WIRE** (source side not triggered; StartStream deferred).

### UC-L3-06 — Check that mirrors really keep the data (proof of storage)

- **Need:** a mirror could claim and quietly drop.
- **For:** GoS-3's freshness parameter τ.
- **Mechanism:** Group 4c Merkle range proofs, probity attributes.
- **Status:** **WIRE**.

### UC-L3-07 — Choose honest, independent peers (probity)

- **Need:** GoS-2 counts *independent* witnesses; the network needs a signal of who behaves.
- **For:** foretias (witness/mirror selection, sybil damping), verifiers (independence policy).
- **Mechanism:** signed probity reports on gossip, U-shape aggregation, reporter credibility
  (`FORETIAS_2_P2P_6_probity_gossip.md`; `FORETIAS_0_OVERVIEW.md` §0.4–0.5: social enforcement).
- **Status:** **PART**.

### UC-L3-08 — Detect cloned identities (collision detection)

- **Need:** two processes signing as one TBID corrupt every chain that references it.
- **For:** foretias integrity; verifiers (a dormant flag on responses).
- **Mechanism:** signed heartbeats with nonces → `CollisionDetector` → dormancy
  (`FORETIAS_2_P2P_7_collision_detection.md`).
- **Status:** **OK** in code when the swarm runs; not covered by a multi-process test; liege
  escalation is a stub.

### UC-L3-09 — Swarm-wide agreement per epoch

- **Need:** a compact, threshold-signed fact the whole swarm agrees on, so a verifier needs one
  signature instead of many witness chains.
- **For:** GoS-4; long-term verifiers (smaller bundles).
- **Mechanism:** epoch snapshot by a k-of-n committee (`FORETIAS_2_P2P_8_epoch_consensus.md`).
  Today the snapshot is specified to carry **probity scores only**; GoS-4 needs it to also carry
  calendar heads (TBID → chronon, record hash): **NONE**. FROST-Ed25519 is not post-quantum
  **[CNSA Δ]**; a PQ threshold or multi-signature replacement is needed.
- **Status:** **STUB** (`get_latest_epoch`, `verify_epoch_snapshot`).

### UC-L3-10 — Know who a family is (family records, checkpoints)

- **Need:** short trust paths (signed checkpoints instead of walking every record) and knowing which
  Calendar speaks for which Chronomatter.
- **For:** GoS-1 at scale **[CNSA Δ]** (walking a year of ML-DSA-87 records is ~6 GB).
- **Mechanism:** `FamilyRecord` k×k cross-signing, Calendar-signed slices (`COMBINED_GROUP7`
  §19.1–19.10).
- **Status:** **SPEC** (partial code: `publish_family_record`, family cache — **WIRE**).

### UC-L3-11 — Anchor across regions and worlds

- **Need:** GoS-5/6; survive regional partitions; bound time across light delay.
- **Status:** **NONE** (§8.4–8.5).

### UC-L3-12 — Protect the network from abuse

- **Need:** bounded resources against floods and amplification (`stamp_my_chronon` can be called by
  anyone for any TBID, §6.1.2).
- **Mechanism:** threat model recommendations (`docs/threat_model_v0_5.md` §6), gossip rate tracking
  (`GOSSIP_RATE_TRACKING_SPEC.md`).
- **Status:** **PART**.

### 7.1 Network needs per grade

| GoS | Network services it needs | Today |
|-----|---------------------------|-------|
| 0 | none | OK |
| 1 | chain fetch (local or via L3-03), checkpoints at scale (L3-10) | local OK; remote D1 |
| 2 | discovery (L3-01), witnesses (L3-04), probity for independence (L3-07), collision detection (L3-08) | PART |
| 3 | + mirrors (L3-05), storage proofs (L3-06), attest providers (L3-02) | WIRE / SPEC |
| 4 | + epoch consensus with heads (L3-09) | STUB / NONE |
| 5–6 | + cross-region / interplanetary anchoring (L3-11) | NONE |

---

## 8. Scale classes

The long-term goal grows foretias from microscopic to interplanetary. For each class: what applies,
what changes, what is missing.

### 8.1 Embedded / intra-device families

- **Picture:** one machine; CPU, GPU, NIC, storage controller, TPM each run their own chronomatter
  and mutually attest over PCIe or a future interconnect. Chronons of micro- to milliseconds.
- **Applies:** L2 (each component is a family), L3-04 (witnesses = other components),
  L3-08 (a cloned component identity), GoS-2`[dom=device]`.
- **Use:** a device proves the order of internal events (firmware loads, sensor readings, storage
  writes) even if one component lies; later the device's calendars are witnessed by outside families,
  lifting chronons after that point to `dom=swarm`.
- **What changes:** transport is a bus, not TCP/libp2p; no DHT (membership fixed at boot); very
  short chronons make per-chronon keypair generation and signature size the bottleneck
  **[CNSA Δ]** (ML-DSA-87 at µs chronons is ~1 GB/day per component at 1 s chronons already; batching
  and checkpoints are mandatory; LMS/XMSS may fit firmware-class components, which CNSA allows for
  firmware signing).
- **Missing today:** a transport abstraction below Communerd that is not network-based; a
  no-alloc/embedded core (`CLAUDE_PRE_P2P_PRODUCT_AND_CODE_REVIEW.md` §8.2); hardware key storage;
  a fixed-membership "family of components" record. All **NONE**.

### 8.2 Human / desktop scale

- **Picture:** one person or small organization runs a family; stamps documents, photos, releases.
- **Applies:** all of Layer 1; L2-01..07; GoS-0/1 alone, GoS-2+ only with a swarm.
- **Missing today:** grade reporting, evidence bundles, digest-first defaults, a standalone verifier.

### 8.3 Local swarm (LAN, lab, one organization)

- **Picture:** 3–100 families on one network (`integration-tests/start_local_peers.py`,
  `swarm_cli.rs`).
- **Applies:** L2-08/09/10, L3-01..08; GoS-2`[dom=org]`, GoS-3.
- **Missing today:** D1, D8, mirror trigger, FB/GNF. Independence is weak (`dom=org` at best when one
  operator runs every node).

### 8.4 Planet-wide swarm

- **Picture:** thousands of families, many operators and jurisdictions, NAT, churn.
- **Applies:** everything in L3; GoS-2`[dom=swarm]`..GoS-5.
- **What changes:** sybil resistance becomes central (independence of witnesses); NAT traversal and
  relays (libp2p features not enabled today); DHT records per family, not shared (D8); epoch
  committees; region diversity for GoS-5; data volume **[CNSA Δ]** (~17 MB/day per family at 60 s,
  times mirrors).
- **Missing today:** operator identity / independence policy (G6), NAT traversal, epoch heads,
  region metadata. **NONE**/**SPEC**.

### 8.5 Interplanetary (light delay)

- **Picture:** families on Earth, Moon (~1.3 s one way), Mars (3–22 min one way), deep space.
- **Applies:** L3 with partitions as the normal state; GoS-6.
- **What changes:**
  - Attestation round trips take ≥ 2L, so a witness of record k arrives ≥ 2L later: `t_witness`
    grows by light time and `T_upper` must be stated per body.
  - A remote witness's time bound must be corrected: it saw record k no earlier than L after it was
    produced; time claims become intervals `[t_local, t_local + L]`.
  - Partition tolerance: each body keeps its own swarm and epoch; cross-body anchoring is periodic
    (store-and-forward, delay-tolerant networking), not interactive.
  - 15 s request timeouts, liveness pings and DHT lookups assume Earth latencies.
- **Missing today:** everything (delay-tolerant transport, per-body epochs, light-time-aware grade
  computation). **NONE**.

### 8.6 Scale × layer summary

| Scale | Chronon | Transport | Discovery | Max GoS reachable (design) | Today |
|-------|---------|-----------|-----------|-----------------------------|-------|
| Embedded | µs–ms | bus (PCIe…) | fixed at boot | GoS-2[dom=device] (+ later outside witnesses) | NONE |
| Desktop | 60 s | PtP Noise | none / known server | GoS-1 (alone) | GoS-0/1 |
| Local swarm | 1–60 s | libp2p + PtP | DHT | GoS-3[dom=org] | GoS-0 remote (D1) |
| Planet | 60 s | libp2p + relays | DHT + providers | GoS-5 | not deployed |
| Interplanetary | 60 s+ per body | delay-tolerant | per-body | GoS-6 | NONE |

---

## 9. Traceability matrix

| Use case | Layer | GoS needed / reached today | API / feature | Spec reference | Status |
|----------|-------|----------------------------|---------------|----------------|--------|
| UC-L1-01 stamp document | 1 | 0 / 0 | `stamp`, `Foretias::stamp` | `THIN_CLIENT_SPEC.md` §3.1; `CLI_SPECIFIED.md` §3.2 | OK |
| UC-L1-02 private image | 1 | 0 / 0 | digest-first | this spec §2.1 | PART |
| UC-L1-03 website snapshot | 1 | 0–2 / 0 | `stamp` + manifest | — (G13) | PART |
| UC-L1-04 verify at issuer | 1 | 0 / 0 | `verify` (`local`) | `THIN_CLIENT_SPEC.md` §3.2 | OK |
| UC-L1-05 verify elsewhere | 1 | 1 / — | `verify {cross_node}` | `LOCAL_SWARM_ENABLEMENT_SPEC.md` R5, D1 | PART |
| UC-L1-06 verify with proof | 1 | 1 / 0 | `verify-with-proof` | `THIN_CLIENT_SPEC.md` §3.3; `CLI_SPECIFIED.md` §3.4 | PART |
| UC-L1-07 offline bundle | 1 | any / — | `grade`, `export-evidence` | this spec §3.5 | NONE |
| UC-L1-08 priority claim | 1 | 2 / 0 | grade report | `COMBINED_GROUP4_SPEC.md` §5 | PART |
| UC-L1-09 batch stamp | 1 | 0+ / 0 | app Merkle; **[CNSA Δ]** family batching | CNSA Major (parallel) | PART |
| UC-L1-10 CI release | 1 | 2 / 0 | `stamp`, exit codes | `WHITEPAPER_SPEC.md` §6 | PART |
| UC-L1-11 archival | 1 | 3 / — | bundle, re-anchoring, mirrors | `COMBINED_GROUP4_SPEC.md` §3–4 | NONE |
| UC-L1-12 third-party verifier | 1 | any / — | standalone verifier, HTTP | `FORETIAS_6_HTTPS_TRANSPORT_SPEC.md` | NONE |
| UC-L1-13 who was first | 1 | 1 (same family) / 2 | compare chronons / bounds | this spec §2.1 | PART |
| UC-L1-14 freshness (after) | 1 | 2 / — | `get_calendar_slice {latest}` | `LOCAL_SWARM_ENABLEMENT_SPEC.md` D5 | PART |
| UC-L1-15 log sealing | 1 | 2 / 0 | `stamp` | `WHITEPAPER_SPEC.md` §6 | PART |
| UC-L1-16 device standalone | 1 | 0–1 / 1 | `Foretias::new`, `from_persist` | `THIN_CLIENT_SPEC.md` §4.1 | OK |
| UC-L2-01 run family | 2 | provides 0–1 | `serve` | `CLI_SPECIFIED.md` §3.1 | OK |
| UC-L2-02 persist/restore | 2 | — | `--persist-path`, SIGTERM save | `FORETIAS_0_OVERVIEW.md` §0.1, §0.3; R6 | OK |
| UC-L2-03 dormant | 2 | keeps 0–1 | `--start-dormant` | `FORETIAS_2_P2P_7` §5; Stream F | OK |
| UC-L2-04 keys | 2 | basis of all | Chronomatter, KEK | `SAFETY.md`; `HOW_SECRET_IS_SECURED_BY_SOFTWARE_SPEC.md` | OK |
| UC-L2-05 monitoring | 2 | — | `status`, `collision_status`, `get_peer_score` | R6 | OK |
| UC-L2-06 serve verification | 2 | 0–1 | `verify`, `get_calendar_slice`, `get_chronon*` | `COMBINED_GROUP4_SPEC.md` §6 | OK/PART |
| UC-L2-07 accept/route stamps | 2 | 0 | `stamp`, `route_stamp` | `COMBINED_GROUP7` | OK/PART |
| UC-L2-08 join swarm | 2 | enables 2+ | `--known-servers`, DHT | `CLI_SPECIFIED.md` Known Servers Flow; R1–R3 | OK (D8) |
| UC-L2-09 attest | 2 | builds 2 | `DoChrononAttestation`, `stamp_my_chronon` | `COMBINED_GROUP4_SPEC.md` §5; `COMBINED_GROUP6` | PART |
| UC-L2-10 mirror duty | 2 | builds 3 | `mirror_announce`, `history_dump_*` | `COMBINED_GROUP4_SPEC.md` §3 | WIRE |
| UC-L2-11 storage proofs | 2 | builds 3 | `storage_proof_*` | `COMBINED_GROUP4_SPEC.md` §4 | WIRE |
| UC-L2-12 offline audit | 2 | checks 2 parts | `inspect-attestations` | `CLI_SPECIFIED.md` §3.5 | OK |
| UC-L2-13 bind/liveness | 2 | enables 1+ | `channel_bind_challenge`, `authenticated_ping` | `COMBINED_GROUP7` Phase 12 | OK |
| UC-L2-14 capabilities | 2 | enables 3 | provider keys | `FORETIAS_2_P2P_4_5_dht_multipurpose.md`; `COMBINED_GROUP7` §19.5 | WIRE/SPEC |
| UC-L2-15 API separation | 2 | protects all | — | — (G5) | NONE |
| UC-L3-01 discovery | 3 | 2+ | Kademlia, registrations | `FORETIAS_2_P2P_4_dht_discovery.md` | PART |
| UC-L3-02 attest providers | 3 | 3 | `/attest/{TBID}` | `COMBINED_GROUP7` §19.5 | SPEC |
| UC-L3-03 cross-peer verify | 3 | 1 | `CommunerdetteLine` | `COMBINED_GROUP7`; D1 | PART |
| UC-L3-04 witnesses | 3 | 2 | attestation, FB/GNF | `COMBINED_GROUP4_SPEC.md` §5; `COMBINED_GROUP6` | PART |
| UC-L3-05 mirroring | 3 | 3 | Group 4b | `COMBINED_GROUP4_SPEC.md` §3 | WIRE |
| UC-L3-06 proof of storage | 3 | 3 (τ) | Group 4c | `COMBINED_GROUP4_SPEC.md` §4 | WIRE |
| UC-L3-07 probity | 3 | 2 (independence) | gossip probity | `FORETIAS_2_P2P_6_probity_gossip.md` | PART |
| UC-L3-08 collision detection | 3 | protects 1+ | heartbeats | `FORETIAS_2_P2P_7_collision_detection.md` | OK (untested multi-process) |
| UC-L3-09 epoch consensus | 3 | 4 | epoch snapshot | `FORETIAS_2_P2P_8_epoch_consensus.md` | STUB |
| UC-L3-10 family records | 3 | 1 at scale | FamilyRecord, checkpoints | `COMBINED_GROUP7` §19 | SPEC |
| UC-L3-11 cross-region/world | 3 | 5–6 | — | — | NONE |
| UC-L3-12 abuse protection | 3 | protects all | rate limits | `docs/threat_model_v0_5.md` §6 | PART |

**Counts.** Layer 1: 16 (OK 3, PART 10, NONE 3). Layer 2: 15 (OK 10, PART 1, WIRE 3 incl. one
WIRE/SPEC, NONE 1; UC-L2-06/07/08 counted OK although their foreign-TBID or 10-peer paths are PART).
Layer 3: 12 (OK 1, PART 5, WIRE 2, SPEC 2, STUB 1, NONE 1).

---

## 10. Gaps and open questions

### 10.1 Gaps (each has a task in `FORETIAS_USE_CASES_PLAN.md`)

- **G1 — No grade report.** `verify` returns `{valid, method, note}`; nothing reports GoS, k, Δ,
  T_upper, m. Needed by UC-L1-08/10/11/13 and the CLI (`--require-gos`).
- **G2 — No evidence bundle / offline verification.** UC-L1-07/11/12.
- **G3 — GoS-1 is not reachable remotely** until D1 is decided and built; `verify-with-proof` reads
  an unauthenticated TBID field (`LOCAL_SWARM_ENABLEMENT_SPEC.md` D1).
- **G4 — No family-side GoS view** ("what share of my chronons reached GoS-2/3").
- **G5 — No API separation or per-method authorization.** All methods on all transports;
  `stamp_my_chronon[_block]` lacks the spec'd requester-TBID check (amplification: anyone can make a
  family attest arbitrary TBIDs); no per-client stamp quota.
- **G6 — Witness independence is undefined.** No operator identity, no FamilyRecord in production;
  GoS-2 counts TBIDs, and one operator can run many.
- **G7 — Stamp set not committed in the chain** (retained-pen backdating undetectable). Closed by
  the CNSA Major's batching; until then GoS-2 is "chain witnessed", not "stamp witnessed".
- **G8 — Mirroring never starts in production** (`set_peer_change_callback` test-only; initial
  `FindNewMirror` never enqueued); proof of storage has no challenger.
- **G9 — Epoch snapshots carry no calendar heads**; FROST-Ed25519 is not PQ.
- **G10 — `/attest/{TBID}` providers and capability provider keys not published.**
- **G11 — Level 3 client (`Foretias::join`) does not join a swarm.**
- **G12 — Raw content goes to the server by default** (privacy); no `--digest` flag.
- **G13 — No manifest / batch proof formats** for website captures and app-side batching.
- **G14 — No CLI for freshness (lower bound)** (`get_calendar_slice {latest}` wrapper).
- **G15 — No hardware-backed pens**; disablement is a software promise.
- **G16 — Scale gaps:** no non-network transport (embedded), no delay-tolerant transport, no region
  metadata, no light-time-aware grades.
- **G17 — Doc drift:** `foretias-v1.md` §2.2 says chronon numbers are nanoseconds (code: sequence);
  `WHITEPAPER_SPEC.md` §2 says "no earlier than the moment it claims" (a stamp is an upper bound,
  "no later than") and uses wording AGENTS.md forbids for key disablement; `CLI_SPECIFIED.md` still
  lists `prove-verification` and `info`.
- **G18 — `serve` never starts the HTTP listener**, so browser/third-party access needs a native
  client.

### 10.2 Open questions for the human

- **Q1.** Is the GoS ladder (0 issuer-asserted, 1 chain-anchored, 2 witnessed, 3 durable, 4
  epoch-anchored, 5 planet, 6 interplanetary) the right shape? Should GoS be computed only by the
  verifier (as proposed), or also advertised by families?
- **Q2.** Keep durability (GoS-3) on the same ladder, or report it as a second axis
  (authenticity grade × durability grade)?
- **Q3.** Default witness policy for reports: `k_min`, `f`, `Δmax`, and what counts as
  independent (distinct TBID? distinct FamilyRecord? probity ≥ p? registration age ≥ A?).
- **Q4.** Storage-proof freshness τ for GoS-3, and how often mirrors are challenged.
- **Q5.** Should epoch snapshots carry calendar heads (TBID → chronon, record hash) so they become
  GoS-4 anchors? And which PQ threshold/multi-signature replaces FROST-Ed25519 under CNSA?
- **Q6.** Evidence bundle: one file format for all grades, versioned, signed by the exporter? Who may
  export (any family holding the chain, or only the issuer/mirrors)?
- **Q7.** **[CNSA Δ]** Receipt flow under batching: blocking `stamp` that returns at chronon close,
  or immediate ticket + `get_stamp_receipt`/push? Should a provisional (unbatched) receipt exist at
  all (briefing F2-3 option c was declined)?
- **Q8.** Should the server accept only digests (`content_hash` from the client) instead of raw
  content, making UC-L1-02 the default? That changes `stamp` params.
- **Q9.** API separation (G5): two listeners (application port / peer port), or one listener with
  per-method roles after channel binding?
- **Q10.** Planet/interplanetary grades: which external anchors are acceptable for GoS-5 (other
  foretias regions only, or also RFC 3161 TSAs / public ledgers)? Is per-body epoch consensus the
  intended model for GoS-6?
- **Q11.** How long must today's (Ed25519, tb_version 1) stamps stay verifiable after the CNSA 2.0
  migration, and by what (legacy read-only verifier, re-anchoring service)?
- **Q12.** Embedded scale: should a "family of components" be a FamilyRecord variant with fixed
  membership, and should firmware-class components use LMS/XMSS (CNSA-allowed for firmware) instead
  of ML-DSA-87?
- **Q13.** *Resolved 2026-12-18 by the human: no foretias2 rewrite — foretias evolves in place. These
  use cases are foretias' own acceptance scenarios; gaps are closed here, many of them through the
  CNSA 2.0 PQC Migration Major.*
