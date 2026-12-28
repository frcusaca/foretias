//! Forward chain walk: authenticate a TBID's chronon chain page by page.
//!
//! A chronon record fetched from another party is only trustworthy if it can be
//! linked, record by record, back to that TBID's genesis — whose signature the
//! TBID itself made (LOCAL_SWARM_ENABLEMENT R8). [`ChainWalk`] holds the last
//! authenticated record (the walk's *head*) and admits a fetched record only
//! through the Take 3 inbound gate: `verify(crypto, None)` for the genesis, and
//! `verify(crypto, Some(head))` for every later link. Nothing here constructs a
//! `CleanAuthenticated` any other way.
//!
//! The walk is sans-I/O: [`walk_forward`] and [`walk_to`] take a page-fetching
//! closure, so the server (through `CommunerdetteLine`) and the client
//! (`verify-with-proof`) share one verification loop. A walk starts either at
//! genesis ([`ChainWalk::from_genesis`]) or at a record already authenticated
//! by an earlier walk ([`ChainWalk::from_checkpoint`]); walking from genesis
//! must always remain possible (LOCAL_SWARM_ENABLEMENT D1 resolution).

use std::future::Future;

use sha2::{Digest as _, Sha256};

use super::clean_auth::{CleanAuthError, CleanAuthenticated, UnverifiedSignatureEnvelope};
use super::tick::ChrononRecord;
use super::types::Tbid;
use crate::crypto_server::CryptoServer;

/// Digest of the signed content of a chronon record.
///
/// Covers every field the chain signatures bind (TBID, version, chronon number,
/// key, algorithm, both foretis, nonce, stamp count) and excludes
/// `external_attestations`, which a calendar appends to a record after it was
/// signed. Two records with the same chronon number and different digests are
/// two different signed histories: an equivocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChrononDigest([u8; 32]);

impl ChrononDigest {
    /// Digest the signed fields of `record` (length-prefixed, big-endian).
    #[must_use]
    pub fn of(record: &ChrononRecord) -> Self {
        fn put_bytes(hasher: &mut Sha256, bytes: &[u8]) {
            hasher.update((bytes.len() as u64).to_be_bytes());
            hasher.update(bytes);
        }
        let mut hasher = Sha256::new();
        hasher.update(b"foretias/chronon-digest/v1");
        hasher.update(record.tb_version.to_be_bytes());
        hasher.update(record.tbid.raw_bytes());
        hasher.update(record.chronon_number.to_be_bytes());
        put_bytes(&mut hasher, &record.public_key);
        put_bytes(&mut hasher, record.signature_algorithm.as_bytes());
        put_bytes(&mut hasher, &record.forward_foretis);
        put_bytes(&mut hasher, &record.backward_foretis);
        hasher.update(&record.aa_nonce[..]);
        hasher.update(record.chronon_stamp_count.to_be_bytes());
        Self(hasher.finalize().into())
    }

    /// The raw 32 digest bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Why a chain walk stopped without delivering what was asked.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum ChainWalkError {
    /// A fetched record names a different TBID than the one being walked.
    #[error("record TBID {actual} is not the walked TBID {expected}")]
    TbidMismatch { expected: String, actual: String },
    /// A fetched record is structurally invalid (checked before any crypto).
    #[error("structurally invalid record: {0}")]
    Structural(String),
    /// The Take 3 gate rejected the record as the next link of the chain.
    #[error("chain link rejected at chronon {chronon}: {source}")]
    Rejected {
        chronon: u64,
        #[source]
        source: CleanAuthError,
    },
    /// The chain ended (or the peer stopped serving it) before the target.
    #[error("chain ended at chronon {reached:?} before reaching chronon {target}")]
    Truncated { target: u64, reached: Option<u64> },
    /// A page held more records than were requested.
    #[error("page holds {got} records, more than the {requested} requested")]
    OversizedPage { requested: u64, got: usize },
    /// A fetched record conflicts with an already-authenticated record of the
    /// same chronon: the TBID's owner signed two histories.
    #[error("equivocation by TBID {tbid} at chronon {chronon}: two different signed records")]
    Equivocation { tbid: String, chronon: u64 },
}

/// A failed walk: either fetching a page failed, or the chain did not verify.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum WalkFailure<E> {
    /// The page source failed (transport, timeout, decode).
    #[error("fetching a calendar page failed: {0}")]
    Fetch(E),
    /// The fetched records did not form an authenticated chain.
    #[error(transparent)]
    Chain(#[from] ChainWalkError),
}

/// Forward walk over one TBID's chain, holding the last authenticated record.
#[derive(Debug, Clone)]
pub struct ChainWalk {
    tbid: Tbid,
    head: Option<CleanAuthenticated<ChrononRecord>>,
}

impl ChainWalk {
    /// A walk that must begin with `tbid`'s genesis (chronon 1).
    #[must_use]
    pub fn from_genesis(tbid: Tbid) -> Self {
        Self { tbid, head: None }
    }

    /// A walk that continues from a record an earlier walk authenticated.
    #[must_use]
    pub fn from_checkpoint(checkpoint: CleanAuthenticated<ChrononRecord>) -> Self {
        Self {
            tbid: *checkpoint.tbid(),
            head: Some(checkpoint),
        }
    }

    /// The TBID whose chain is walked.
    #[must_use]
    pub fn tbid(&self) -> Tbid {
        self.tbid
    }

    /// The last authenticated record, if any.
    #[must_use]
    pub fn head(&self) -> Option<&CleanAuthenticated<ChrononRecord>> {
        self.head.as_ref()
    }

    /// Consume the walk, returning its last authenticated record.
    #[must_use]
    pub fn into_head(self) -> Option<CleanAuthenticated<ChrononRecord>> {
        self.head
    }

    /// The first chronon number the next fetched page must cover.
    #[must_use]
    pub fn next_start(&self) -> u64 {
        self.head
            .as_ref()
            .map_or(1, |head| head.chronon_number().saturating_add(1))
    }

    /// Admit `record` as the next link, through the Take 3 gate.
    ///
    /// # Errors
    /// `TbidMismatch` / `Structural` before any crypto; `Rejected` when the
    /// genesis gate (no head) or the chain-link gate (with head) refuses it.
    pub fn advance(
        &mut self,
        crypto: &dyn CryptoServer,
        record: ChrononRecord,
    ) -> Result<&CleanAuthenticated<ChrononRecord>, ChainWalkError> {
        if record.tbid != self.tbid {
            return Err(ChainWalkError::TbidMismatch {
                expected: self.tbid.to_hex(),
                actual: record.tbid.to_hex(),
            });
        }
        if record.chronon_number == 0 || record.public_key.is_empty() {
            return Err(ChainWalkError::Structural(
                "chronon_number == 0 or empty public_key".into(),
            ));
        }
        let chronon = record.chronon_number;
        let authenticated = UnverifiedSignatureEnvelope::from_parsed(record)
            .verify(crypto, self.head.as_ref())
            .map_err(|source| ChainWalkError::Rejected { chronon, source })?;
        Ok(self.head.insert(authenticated))
    }
}

/// Walk forward, collecting the first `count` records with chronon ≥ `start`.
///
/// `fetch(first, n)` must return up to `n` consecutive records of the walked
/// TBID with chronon ≥ `first` (the `get_calendar_slice` contract); a short
/// page means the chain ends there. Records before `start` are verified and
/// dropped. `observe` sees every authenticated record (e.g. to detect
/// equivocation against cached checkpoints) and may stop the walk.
///
/// Fewer than `count` records are returned when the chain ends first. Each
/// page holds at most `page` records; the caller bounds the total time.
///
/// # Errors
/// `WalkFailure::Fetch` when a page cannot be fetched, `WalkFailure::Chain`
/// when a page is oversized or a record does not authenticate as the next link.
pub async fn walk_forward<F, Fut, E, O>(
    walk: &mut ChainWalk,
    crypto: &dyn CryptoServer,
    start: u64,
    count: u64,
    page: u64,
    mut fetch: F,
    mut observe: O,
) -> Result<Vec<CleanAuthenticated<ChrononRecord>>, WalkFailure<E>>
where
    F: FnMut(u64, u64) -> Fut,
    Fut: Future<Output = Result<Vec<ChrononRecord>, E>>,
    O: FnMut(&CleanAuthenticated<ChrononRecord>) -> Result<(), ChainWalkError>,
{
    let page = page.max(1);
    let mut collected = Vec::new();
    while (collected.len() as u64) < count {
        let first = walk.next_start();
        let remaining = count - collected.len() as u64;
        let want = start
            .saturating_sub(first)
            .saturating_add(remaining)
            .clamp(1, page);
        let records = fetch(first, want).await.map_err(WalkFailure::Fetch)?;
        if records.len() as u64 > want {
            return Err(ChainWalkError::OversizedPage {
                requested: want,
                got: records.len(),
            }
            .into());
        }
        let end_of_chain = (records.len() as u64) < want;
        for record in records {
            let authenticated = walk.advance(crypto, record)?;
            observe(authenticated)?;
            if *authenticated.chronon_number() >= start {
                collected.push(authenticated.clone());
                if collected.len() as u64 == count {
                    return Ok(collected);
                }
            }
        }
        if end_of_chain {
            break;
        }
    }
    Ok(collected)
}

/// Walk forward to exactly chronon `target` and return it authenticated.
///
/// # Errors
/// As [`walk_forward`], plus `ChainWalkError::Truncated` when the chain ends
/// before `target` or has no record numbered `target`.
pub async fn walk_to<F, Fut, E, O>(
    walk: &mut ChainWalk,
    crypto: &dyn CryptoServer,
    target: u64,
    page: u64,
    fetch: F,
    observe: O,
) -> Result<CleanAuthenticated<ChrononRecord>, WalkFailure<E>>
where
    F: FnMut(u64, u64) -> Fut,
    Fut: Future<Output = Result<Vec<ChrononRecord>, E>>,
    O: FnMut(&CleanAuthenticated<ChrononRecord>) -> Result<(), ChainWalkError>,
{
    let found = walk_forward(walk, crypto, target, 1, page, fetch, observe)
        .await?
        .pop();
    match found {
        Some(record) if *record.chronon_number() == target => Ok(record),
        _ => Err(ChainWalkError::Truncated {
            target,
            reached: walk.head().map(|head| *head.chronon_number()),
        }
        .into()),
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::sync::{Arc, OnceLock};

    use parking_lot::Mutex;

    use super::*;
    use crate::chronomatter::Chronomatter;
    use crate::crypto_server::{self, ForetiasCurve};
    use crate::foretias::callbacks::TickObserver;
    use crate::foretias::external_attestation::ExternalAttestationRecord;
    use crate::foretias::tick::ForetisRecord;
    use crate::foretias::types::TickNumber;

    #[derive(Default)]
    struct Capture(Mutex<Vec<ChrononRecord>>);

    impl TickObserver for Capture {
        fn on_tick_advance(&self, _: TickNumber, _: &[u8], record: &ChrononRecord) {
            self.0.lock().push(record.clone());
        }
    }

    fn crypto() -> Arc<dyn CryptoServer> {
        Arc::from(crypto_server::new_software(ForetiasCurve::Ed25519).expect("libsodium"))
    }

    fn produce(ticks: usize) -> Vec<ChrononRecord> {
        let capture = Arc::new(Capture::default());
        let cm = Chronomatter::new(1_000_000_000, Arc::clone(&capture) as _, crypto())
            .expect("chronomatter");
        for _ in 0..ticks {
            cm.daemon_tick().expect("tick");
        }
        let records = capture.0.lock().clone();
        records
    }

    /// One honest chain of 40 records, shared (genesis signing is slow).
    fn chain() -> &'static [ChrononRecord] {
        static CHAIN: OnceLock<Vec<ChrononRecord>> = OnceLock::new();
        CHAIN.get_or_init(|| produce(40))
    }

    fn other_chain() -> &'static [ChrononRecord] {
        static CHAIN: OnceLock<Vec<ChrononRecord>> = OnceLock::new();
        CHAIN.get_or_init(|| produce(3))
    }

    /// `get_calendar_slice` semantics over `records`, logging each request.
    fn source(
        records: Vec<ChrononRecord>,
        log: &Mutex<Vec<(u64, u64)>>,
    ) -> impl FnMut(u64, u64) -> std::future::Ready<Result<Vec<ChrononRecord>, Infallible>> + '_
    {
        move |first, n| {
            log.lock().push((first, n));
            let page = records
                .iter()
                .filter(|r| r.chronon_number >= first)
                .take(n as usize)
                .cloned()
                .collect();
            std::future::ready(Ok(page))
        }
    }

    fn no_observe(_: &CleanAuthenticated<ChrononRecord>) -> Result<(), ChainWalkError> {
        Ok(())
    }

    fn tbid() -> Tbid {
        chain()[0].tbid
    }

    #[tokio::test]
    async fn walk_from_genesis_reaches_a_mid_chain_target_in_pages() {
        let log = Mutex::new(Vec::new());
        let mut walk = ChainWalk::from_genesis(tbid());
        let record = walk_to(
            &mut walk,
            crypto().as_ref(),
            25,
            10,
            source(chain().to_vec(), &log),
            no_observe,
        )
        .await
        .expect("honest chain walks to 25");
        assert_eq!(*record.chronon_number(), 25);
        assert_eq!(*walk.head().expect("head").chronon_number(), 25);
        assert_eq!(*log.lock(), vec![(1, 10), (11, 10), (21, 5)]);
    }

    #[tokio::test]
    async fn walk_from_checkpoint_fetches_only_forward() {
        let log = Mutex::new(Vec::new());
        let mut first = ChainWalk::from_genesis(tbid());
        let at_20 = walk_to(
            &mut first,
            crypto().as_ref(),
            20,
            100,
            source(chain().to_vec(), &log),
            no_observe,
        )
        .await
        .expect("walk to 20");
        log.lock().clear();
        let mut resumed = ChainWalk::from_checkpoint(at_20);
        let slice = walk_forward(
            &mut resumed,
            crypto().as_ref(),
            30,
            3,
            100,
            source(chain().to_vec(), &log),
            no_observe,
        )
        .await
        .expect("resume from checkpoint");
        let numbers: Vec<u64> = slice.iter().map(|r| *r.chronon_number()).collect();
        assert_eq!(numbers, vec![30, 31, 32]);
        assert_eq!(*log.lock(), vec![(21, 12)], "never re-fetches genesis");
    }

    #[tokio::test]
    async fn a_mid_chain_first_record_is_not_a_genesis() {
        // A peer that serves from chronon 5 when asked for genesis: refused.
        let log = Mutex::new(Vec::new());
        let mut walk = ChainWalk::from_genesis(tbid());
        let result = walk_to(
            &mut walk,
            crypto().as_ref(),
            6,
            10,
            source(chain()[4..].to_vec(), &log),
            no_observe,
        )
        .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::Rejected {
                    chronon: 5,
                    source: CleanAuthError::GenesisRejected(_)
                }))
            ),
            "got {result:?}"
        );
        assert!(walk.head().is_none());
    }

    #[tokio::test]
    async fn tampered_middle_record_breaks_the_chain() {
        let mut records = chain().to_vec();
        let mut key = records[9].public_key.to_vec();
        key[0] ^= 0x01;
        records[9].public_key = key.into();
        let log = Mutex::new(Vec::new());
        let mut walk = ChainWalk::from_genesis(tbid());
        let result = walk_to(
            &mut walk,
            crypto().as_ref(),
            20,
            100,
            source(records, &log),
            no_observe,
        )
        .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::Rejected {
                    chronon: 10,
                    ..
                }))
            ),
            "got {result:?}"
        );
        assert_eq!(*walk.head().expect("head").chronon_number(), 9);
    }

    #[tokio::test]
    async fn a_skipped_record_breaks_the_chain() {
        let mut records = chain().to_vec();
        records.remove(14); // chronon 15 withheld; 16 must not link to 14.
        let log = Mutex::new(Vec::new());
        let mut walk = ChainWalk::from_genesis(tbid());
        let result = walk_to(
            &mut walk,
            crypto().as_ref(),
            20,
            100,
            source(records, &log),
            no_observe,
        )
        .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::Rejected {
                    chronon: 16,
                    ..
                }))
            ),
            "got {result:?}"
        );
    }

    #[tokio::test]
    async fn records_of_another_tbid_are_refused_before_crypto() {
        let log = Mutex::new(Vec::new());
        let mut walk = ChainWalk::from_genesis(tbid());
        let result = walk_to(
            &mut walk,
            crypto().as_ref(),
            2,
            10,
            source(other_chain().to_vec(), &log),
            no_observe,
        )
        .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::TbidMismatch { .. }))
            ),
            "got {result:?}"
        );
    }

    #[tokio::test]
    async fn a_chain_that_ends_before_the_target_is_truncated() {
        let log = Mutex::new(Vec::new());
        let mut walk = ChainWalk::from_genesis(tbid());
        let result = walk_to(
            &mut walk,
            crypto().as_ref(),
            30,
            8,
            source(chain()[..12].to_vec(), &log),
            no_observe,
        )
        .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::Truncated {
                    target: 30,
                    reached: Some(12)
                }))
            ),
            "got {result:?}"
        );
    }

    #[tokio::test]
    async fn an_empty_first_page_is_truncated_with_nothing_reached() {
        let log = Mutex::new(Vec::new());
        let mut walk = ChainWalk::from_genesis(tbid());
        let result = walk_to(
            &mut walk,
            crypto().as_ref(),
            1,
            8,
            source(Vec::new(), &log),
            no_observe,
        )
        .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::Truncated {
                    target: 1,
                    reached: None
                }))
            ),
            "got {result:?}"
        );
    }

    #[tokio::test]
    async fn an_oversized_page_is_refused() {
        let mut walk = ChainWalk::from_genesis(tbid());
        let everything = chain().to_vec();
        let result = walk_to(
            &mut walk,
            crypto().as_ref(),
            3,
            2,
            |_, _| std::future::ready(Ok::<_, Infallible>(everything.clone())),
            no_observe,
        )
        .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::OversizedPage {
                    requested: 2,
                    got: 40
                }))
            ),
            "got {result:?}"
        );
    }

    #[tokio::test]
    async fn a_slice_past_the_end_returns_what_exists() {
        let log = Mutex::new(Vec::new());
        let mut walk = ChainWalk::from_genesis(tbid());
        let slice = walk_forward(
            &mut walk,
            crypto().as_ref(),
            38,
            10,
            16,
            source(chain().to_vec(), &log),
            no_observe,
        )
        .await
        .expect("slice");
        let numbers: Vec<u64> = slice.iter().map(|r| *r.chronon_number()).collect();
        assert_eq!(numbers, vec![38, 39, 40]);
    }

    #[tokio::test]
    async fn observe_can_stop_the_walk() {
        let log = Mutex::new(Vec::new());
        let mut walk = ChainWalk::from_genesis(tbid());
        let result = walk_to(
            &mut walk,
            crypto().as_ref(),
            10,
            100,
            source(chain().to_vec(), &log),
            |record: &CleanAuthenticated<ChrononRecord>| {
                if *record.chronon_number() == 4 {
                    Err(ChainWalkError::Equivocation {
                        tbid: record.tbid().to_hex(),
                        chronon: 4,
                    })
                } else {
                    Ok(())
                }
            },
        )
        .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::Equivocation {
                    chronon: 4,
                    ..
                }))
            ),
            "got {result:?}"
        );
    }

    #[test]
    fn digest_ignores_external_attestations_but_binds_signed_fields() {
        let record = chain()[5].clone();
        let base = ChrononDigest::of(&record);

        let mut with_attestation = record.clone();
        with_attestation.external_attestations = vec![ExternalAttestationRecord {
            attester_tbid: "attester".into(),
            foretis: ForetisRecord {
                chronon_number: 3,
                content_hash: [0x55u8; 32].into(),
                tbid: Tbid::default(),
                echo: "e".into(),
                tbn: "tbn".into(),
                time_being_reference_time: "UE+1ns".into(),
            },
            signature: vec![0u8; 64].into(),
            signature_algorithm: "Ed25519".into(),
            attester_tick_record: chain()[1].clone(),
            received_at_ns: 7,
        }];
        assert_eq!(ChrononDigest::of(&with_attestation), base);

        let mut other_nonce = record.clone();
        let mut nonce = *other_nonce.aa_nonce;
        nonce[0] ^= 0x01;
        other_nonce.aa_nonce = nonce.into();
        assert_ne!(ChrononDigest::of(&other_nonce), base);

        let mut other_count = record;
        other_count.chronon_stamp_count += 1;
        assert_ne!(ChrononDigest::of(&other_count), base);
    }

    /// First-contact walk cost (LOCAL_SWARM_ENABLEMENT D1): genesis gate plus
    /// every link to the newest record, each 1000-record page round-tripped
    /// through JSON as on the wire. Network latency is not included.
    #[tokio::test]
    #[ignore = "timing measurement, not a correctness test"]
    async fn measure_first_contact_walk_cost() {
        let records = produce(10_000);
        let crypto = crypto();
        for len in [1_000usize, 10_000] {
            let wire: Vec<ChrononRecord> = records[..len].to_vec();
            let started = std::time::Instant::now();
            let mut walk = ChainWalk::from_genesis(tbid_of(&wire));
            let record = walk_to(
                &mut walk,
                crypto.as_ref(),
                len as u64,
                1_000,
                |first, n| {
                    let page: Vec<ChrononRecord> = wire
                        .iter()
                        .filter(|r| r.chronon_number >= first)
                        .take(n as usize)
                        .cloned()
                        .collect();
                    let bytes = serde_json::to_vec(&page).expect("encode");
                    std::future::ready(
                        serde_json::from_slice::<Vec<ChrononRecord>>(&bytes)
                            .map_err(|e| e.to_string()),
                    )
                },
                no_observe,
            )
            .await
            .expect("walk");
            let elapsed = started.elapsed();
            assert_eq!(*record.chronon_number(), len as u64);
            let page_bytes = serde_json::to_vec(&wire[1..len.min(1_000)])
                .expect("encode")
                .len();
            eprintln!(
                "first-contact walk: {len} records in {elapsed:?} ({:.1} us/record); \
                 ~{page_bytes} JSON bytes per 1000-record page (excl. genesis)",
                elapsed.as_secs_f64() * 1e6 / len as f64
            );
        }
    }

    fn tbid_of(records: &[ChrononRecord]) -> Tbid {
        records[0].tbid
    }
}
