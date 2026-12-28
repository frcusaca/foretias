//! Chain anchoring for remote TBIDs (LOCAL_SWARM_ENABLEMENT_SPEC §5 D1, option a).
//!
//! A remote chronon record becomes `CleanAuthenticated` only by being linked,
//! through the Take 3 gate, to its TBID's genesis. [`ChainAnchor`] says where a
//! walk starts when nothing about the TBID is cached: today only
//! [`ChainAnchor::GenesisWalk`] (fetch from chronon 1 and verify every link). A
//! later signed-checkpoint scheme becomes another variant; walking from genesis
//! stays supported and tested regardless.
//!
//! [`ChainAnchorCache`] keeps, per TBID, a few records that earlier walks
//! authenticated (*checkpoints*: every [`CHECKPOINT_STRIDE`]-th chronon passed
//! and the last record reached). A later fetch starts at the nearest checkpoint
//! strictly before what it needs and walks forward from there, so a cached
//! record is never handed out unverified — it is only ever a walk's starting
//! `prev`. A fetched record that conflicts with a checkpoint of the same chronon
//! is an equivocation: the walk fails closed and the cache is left unchanged.
//!
//! The cache is bounded ([`MAX_ANCHORED_TBIDS`] TBIDs, least recently used
//! evicted; [`MAX_CHECKPOINTS_PER_TBID`] checkpoints each, lowest chronon
//! evicted). The lock is never held across an `.await`.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;

use foretias_core::crypto_server::CryptoServer;
use foretias_core::foretias::chain_walk::{
    walk_forward, walk_to, ChainWalk, ChainWalkError, ChrononDigest, WalkFailure,
};
use foretias_core::foretias::clean_auth::CleanAuthenticated;
use foretias_core::foretias::tick::ChrononRecord;
use foretias_core::foretias::types::Tbid;
use parking_lot::Mutex;

/// TBIDs whose checkpoints are kept (least recently used evicted beyond this).
pub(crate) const MAX_ANCHORED_TBIDS: usize = 256;
/// Checkpoints kept per TBID (lowest chronon evicted beyond this).
pub(crate) const MAX_CHECKPOINTS_PER_TBID: usize = 16;
/// A walk keeps every record whose chronon number is a multiple of this.
pub(crate) const CHECKPOINT_STRIDE: u64 = 1024;
/// Records requested per page; below the server's 10 000-record slice limit.
pub(crate) const WALK_PAGE: u64 = 1000;

/// Where a walk starts for a TBID with no usable checkpoint.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ChainAnchor {
    /// Fetch from chronon 1; trust is rooted in the TBID's genesis signature.
    #[default]
    GenesisWalk,
}

impl ChainAnchor {
    /// The walk used when no cached checkpoint precedes the target.
    fn initial_walk(self, tbid: Tbid) -> ChainWalk {
        match self {
            Self::GenesisWalk => ChainWalk::from_genesis(tbid),
        }
    }
}

/// A record an earlier walk authenticated, with the digest of its signed fields.
struct Checkpoint {
    record: CleanAuthenticated<ChrononRecord>,
    digest: ChrononDigest,
}

#[derive(Default)]
struct TbidCheckpoints {
    by_chronon: BTreeMap<u64, Checkpoint>,
    last_used: u64,
}

#[derive(Default)]
struct CacheState {
    tbids: HashMap<Tbid, TbidCheckpoints>,
    use_counter: u64,
}

impl CacheState {
    fn touch(&mut self, tbid: &Tbid) -> Option<&mut TbidCheckpoints> {
        self.use_counter += 1;
        let now = self.use_counter;
        let entry = self.tbids.get_mut(tbid)?;
        entry.last_used = now;
        Some(entry)
    }
}

/// Bounded per-TBID cache of authenticated chain checkpoints.
pub(crate) struct ChainAnchorCache {
    anchor: ChainAnchor,
    max_tbids: usize,
    max_checkpoints: usize,
    state: Mutex<CacheState>,
}

impl Default for ChainAnchorCache {
    fn default() -> Self {
        Self::new(ChainAnchor::default())
    }
}

impl std::fmt::Debug for ChainAnchorCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChainAnchorCache")
            .field("anchor", &self.anchor)
            .field("anchored_tbids", &self.state.lock().tbids.len())
            .finish_non_exhaustive()
    }
}

impl ChainAnchorCache {
    /// A cache with the default bounds.
    pub(crate) fn new(anchor: ChainAnchor) -> Self {
        Self::with_limits(anchor, MAX_ANCHORED_TBIDS, MAX_CHECKPOINTS_PER_TBID)
    }

    /// A cache with explicit bounds (each at least 1).
    pub(crate) fn with_limits(
        anchor: ChainAnchor,
        max_tbids: usize,
        max_checkpoints: usize,
    ) -> Self {
        Self {
            anchor,
            max_tbids: max_tbids.max(1),
            max_checkpoints: max_checkpoints.max(1),
            state: Mutex::new(CacheState::default()),
        }
    }

    /// Fetch and authenticate the first `count` records of `tbid` with chronon ≥ `start`.
    ///
    /// # Errors
    /// See [`walk_forward`]; plus `ChainWalkError::Equivocation` when a record
    /// conflicts with a checkpoint.
    pub(crate) async fn anchored_slice<F, Fut, E>(
        &self,
        crypto: &dyn CryptoServer,
        tbid: Tbid,
        start: u64,
        count: u64,
        fetch: F,
    ) -> Result<Vec<CleanAuthenticated<ChrononRecord>>, WalkFailure<E>>
    where
        F: FnMut(u64, u64) -> Fut,
        Fut: Future<Output = Result<Vec<ChrononRecord>, E>>,
    {
        let mut walk = self.walk_before(tbid, start);
        let result = walk_forward(&mut walk, crypto, start, count, WALK_PAGE, fetch, |r| {
            self.admit(r, is_stride(r))
        })
        .await;
        self.finish(&walk, result)
    }

    /// Fetch and authenticate exactly chronon `target` of `tbid`.
    ///
    /// # Errors
    /// See [`walk_to`]; plus `ChainWalkError::Equivocation`.
    pub(crate) async fn anchored_chronon<F, Fut, E>(
        &self,
        crypto: &dyn CryptoServer,
        tbid: Tbid,
        target: u64,
        fetch: F,
    ) -> Result<CleanAuthenticated<ChrononRecord>, WalkFailure<E>>
    where
        F: FnMut(u64, u64) -> Fut,
        Fut: Future<Output = Result<Vec<ChrononRecord>, E>>,
    {
        let mut walk = self.walk_before(tbid, target);
        let result = walk_to(&mut walk, crypto, target, WALK_PAGE, fetch, |r| {
            self.admit(r, is_stride(r))
        })
        .await;
        self.finish(&walk, result)
    }

    /// Authenticate `latest`, a record the TBID's owner reported as its newest.
    ///
    /// When a checkpoint sits immediately before it, `latest` is verified as
    /// that checkpoint's successor without fetching; otherwise the chain is
    /// walked to its chronon and the walked record must match `latest`.
    ///
    /// # Errors
    /// `TbidMismatch` for a record of another TBID; `Equivocation` when the
    /// walked record differs from `latest`; otherwise as [`walk_to`].
    pub(crate) async fn anchored_latest<F, Fut, E>(
        &self,
        crypto: &dyn CryptoServer,
        tbid: Tbid,
        latest: ChrononRecord,
        fetch: F,
    ) -> Result<CleanAuthenticated<ChrononRecord>, WalkFailure<E>>
    where
        F: FnMut(u64, u64) -> Fut,
        Fut: Future<Output = Result<Vec<ChrononRecord>, E>>,
    {
        if *latest.tbid() != tbid {
            return Err(ChainWalkError::TbidMismatch {
                expected: tbid.to_hex(),
                actual: latest.tbid().to_hex(),
            }
            .into());
        }
        let target = *latest.chronon_number();
        let reported = ChrononDigest::of(&latest);
        let mut walk = self.walk_before(tbid, target);
        let result = if walk.next_start() == target {
            walk.advance(crypto, latest)
                .map_err(WalkFailure::from)
                .and_then(|r| self.admit(r, true).map(|()| r.clone()).map_err(Into::into))
        } else {
            walk_to(&mut walk, crypto, target, WALK_PAGE, fetch, |r| {
                self.admit(r, is_stride(r))
            })
            .await
        };
        let record = self.finish(&walk, result)?;
        if ChrononDigest::of(record.inner()) != reported {
            return Err(equivocation(tbid, target).into());
        }
        Ok(record)
    }

    /// A walk positioned at the newest checkpoint strictly before `target`,
    /// or the anchor's initial walk when there is none.
    fn walk_before(&self, tbid: Tbid, target: u64) -> ChainWalk {
        let mut state = self.state.lock();
        let checkpoint = state.touch(&tbid).and_then(|entry| {
            entry
                .by_chronon
                .range(..target)
                .next_back()
                .map(|(_, c)| c.record.clone())
        });
        match checkpoint {
            Some(record) => ChainWalk::from_checkpoint(record),
            None => self.anchor.initial_walk(tbid),
        }
    }

    /// Check `record` against the checkpoints; keep it as one when `keep`.
    ///
    /// # Errors
    /// `ChainWalkError::Equivocation` (logged) when a checkpoint of the same
    /// chronon has a different digest; the cache is then left unchanged.
    fn admit(
        &self,
        record: &CleanAuthenticated<ChrononRecord>,
        keep: bool,
    ) -> Result<(), ChainWalkError> {
        let tbid = *record.tbid();
        let chronon = *record.chronon_number();
        let digest = ChrononDigest::of(record.inner());
        let mut state = self.state.lock();
        let cached = state
            .tbids
            .get(&tbid)
            .and_then(|entry| entry.by_chronon.get(&chronon))
            .map(|cached| cached.digest);
        match cached {
            Some(cached) if cached != digest => return Err(equivocation(tbid, chronon)),
            Some(_) => return Ok(()),
            None => {}
        }
        if !keep {
            return Ok(());
        }
        if !state.tbids.contains_key(&tbid) {
            self.make_room_for_tbid(&mut state);
        }
        state.use_counter += 1;
        let now = state.use_counter;
        let entry = state.tbids.entry(tbid).or_default();
        entry.last_used = now;
        entry.by_chronon.insert(
            chronon,
            Checkpoint {
                record: record.clone(),
                digest,
            },
        );
        while entry.by_chronon.len() > self.max_checkpoints {
            entry.by_chronon.pop_first();
        }
        Ok(())
    }

    /// Keep the walk's final head as a checkpoint, unless the walk equivocated.
    fn finish<T, E>(
        &self,
        walk: &ChainWalk,
        result: Result<T, WalkFailure<E>>,
    ) -> Result<T, WalkFailure<E>> {
        if matches!(
            result,
            Err(WalkFailure::Chain(ChainWalkError::Equivocation { .. }))
        ) {
            return result;
        }
        if let Some(head) = walk.head() {
            self.admit(head, true)?;
        }
        result
    }

    /// Evict least-recently-used TBIDs until one more fits.
    fn make_room_for_tbid(&self, state: &mut CacheState) {
        while state.tbids.len() >= self.max_tbids {
            let Some(oldest) = state
                .tbids
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(tbid, _)| *tbid)
            else {
                return;
            };
            state.tbids.remove(&oldest);
        }
    }

    /// Chronon numbers of `tbid`'s checkpoints, ascending.
    #[cfg(test)]
    pub(crate) fn checkpoint_chronons(&self, tbid: &Tbid) -> Vec<u64> {
        self.state
            .lock()
            .tbids
            .get(tbid)
            .map(|entry| entry.by_chronon.keys().copied().collect())
            .unwrap_or_default()
    }

    /// Number of TBIDs with checkpoints.
    #[cfg(test)]
    pub(crate) fn anchored_tbids(&self) -> usize {
        self.state.lock().tbids.len()
    }
}

/// Test seam: record `record` as a checkpoint whose digest is `digest`, as if
/// an earlier walk had authenticated a different record at that chronon. A
/// genuine same-TBID fork needs the TBID owner's keys, which tests do not hold.
#[cfg(test)]
impl ChainAnchorCache {
    fn plant_checkpoint(&self, record: CleanAuthenticated<ChrononRecord>, digest: ChrononDigest) {
        let mut state = self.state.lock();
        let entry = state.tbids.entry(*record.tbid()).or_default();
        entry
            .by_chronon
            .insert(*record.chronon_number(), Checkpoint { record, digest });
    }
}

fn is_stride(record: &CleanAuthenticated<ChrononRecord>) -> bool {
    record.chronon_number().is_multiple_of(CHECKPOINT_STRIDE)
}

fn equivocation(tbid: Tbid, chronon: u64) -> ChainWalkError {
    let tbid = tbid.to_hex();
    tracing::error!(
        target_tbid = %tbid,
        chronon,
        "chain equivocation: a fetched record conflicts with an authenticated checkpoint; \
         failing closed, cache unchanged"
    );
    ChainWalkError::Equivocation { tbid, chronon }
}

#[cfg(test)]
pub(crate) mod test_chains {
    //! Honest chains produced by a real Chronomatter (dual-key signed genesis).

    use std::sync::{Arc, OnceLock};

    use foretias_core::chronomatter::Chronomatter;
    use foretias_core::crypto_server::{self, CryptoServer, ForetiasCurve};
    use foretias_core::foretias::callbacks::TickObserver;
    use foretias_core::foretias::tick::ChrononRecord;
    use foretias_core::foretias::types::TickNumber;
    use parking_lot::Mutex;

    #[derive(Default)]
    struct Capture(Mutex<Vec<ChrononRecord>>);

    impl TickObserver for Capture {
        fn on_tick_advance(&self, _: TickNumber, _: &[u8], record: &ChrononRecord) {
            self.0.lock().push(record.clone());
        }
    }

    pub(crate) fn crypto() -> Arc<dyn CryptoServer> {
        Arc::from(crypto_server::new_software(ForetiasCurve::Ed25519).expect("libsodium"))
    }

    /// A fresh honest chain `[1..=ticks]` of a new TBID.
    pub(crate) fn produce(ticks: usize) -> Vec<ChrononRecord> {
        let capture = Arc::new(Capture::default());
        let cm = Chronomatter::new(1_000_000_000, Arc::clone(&capture) as _, crypto())
            .expect("chronomatter");
        for _ in 0..ticks {
            cm.daemon_tick().expect("tick");
        }
        let records = capture.0.lock().clone();
        records
    }

    /// Shared honest chains A, B, C of 40 records each (genesis signing is slow).
    pub(crate) fn chain(which: usize) -> &'static [ChrononRecord] {
        static CHAINS: OnceLock<[Vec<ChrononRecord>; 3]> = OnceLock::new();
        &CHAINS.get_or_init(|| [produce(40), produce(40), produce(40)])[which]
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::future::{ready, Ready};

    use super::test_chains::{chain, crypto};
    use super::*;

    type Requests = Mutex<Vec<(u64, u64)>>;

    /// `get_calendar_slice` semantics over `records`, logging each request.
    fn source<'a>(
        records: &'a [ChrononRecord],
        log: &'a Requests,
    ) -> impl FnMut(u64, u64) -> Ready<Result<Vec<ChrononRecord>, Infallible>> + 'a {
        move |first, n| {
            log.lock().push((first, n));
            ready(Ok(records
                .iter()
                .filter(|r| *r.chronon_number() >= first)
                .take(n as usize)
                .cloned()
                .collect()))
        }
    }

    fn tbid_of(which: usize) -> Tbid {
        *chain(which)[0].tbid()
    }

    async fn fetch_chronon(
        cache: &ChainAnchorCache,
        which: usize,
        target: u64,
        log: &Requests,
    ) -> Result<CleanAuthenticated<ChrononRecord>, WalkFailure<Infallible>> {
        cache
            .anchored_chronon(
                crypto().as_ref(),
                tbid_of(which),
                target,
                source(chain(which), log),
            )
            .await
    }

    #[tokio::test]
    async fn fresh_walk_starts_at_genesis_and_caches_the_head() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        let record = fetch_chronon(&cache, 0, 20, &log).await.expect("walk");
        assert_eq!(*record.chronon_number(), 20);
        assert_eq!(log.lock()[0].0, 1, "first page starts at genesis");
        assert_eq!(cache.checkpoint_chronons(&tbid_of(0)), vec![20]);
    }

    #[tokio::test]
    async fn cached_head_makes_the_next_walk_forward_only() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        fetch_chronon(&cache, 0, 20, &log)
            .await
            .expect("walk to 20");
        log.lock().clear();
        let record = fetch_chronon(&cache, 0, 25, &log)
            .await
            .expect("walk to 25");
        assert_eq!(*record.chronon_number(), 25);
        assert_eq!(*log.lock(), vec![(21, 5)]);
        assert_eq!(cache.checkpoint_chronons(&tbid_of(0)), vec![20, 25]);
    }

    #[tokio::test]
    async fn earlier_chronon_rewalks_from_the_nearest_checkpoint_before_it() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        fetch_chronon(&cache, 0, 20, &log)
            .await
            .expect("walk to 20");
        fetch_chronon(&cache, 0, 30, &log)
            .await
            .expect("walk to 30");

        // 25 lies between checkpoints 20 and 30: walk from 20, not from genesis.
        log.lock().clear();
        let record = fetch_chronon(&cache, 0, 25, &log)
            .await
            .expect("walk to 25");
        assert_eq!(*record.chronon_number(), 25);
        assert_eq!(*log.lock(), vec![(21, 5)]);

        // A checkpoint itself is re-verified from the one before it, never handed out.
        log.lock().clear();
        let record = fetch_chronon(&cache, 0, 20, &log)
            .await
            .expect("walk to 20");
        assert_eq!(*record.chronon_number(), 20);
        assert_eq!(
            log.lock()[0].0,
            1,
            "nothing before 20 is cached: genesis walk"
        );
    }

    #[tokio::test]
    async fn walk_from_genesis_is_always_available() {
        // Genesis itself, with checkpoints cached above it, is fetched through
        // the genesis gate again.
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        fetch_chronon(&cache, 0, 30, &log)
            .await
            .expect("walk to 30");
        log.lock().clear();
        let genesis = fetch_chronon(&cache, 0, 1, &log).await.expect("genesis");
        assert_eq!(*genesis.chronon_number(), 1);
        assert_eq!(*log.lock(), vec![(1, 1)]);
    }

    #[tokio::test]
    async fn conflicting_record_is_an_equivocation_and_leaves_the_cache_unchanged() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        let tbid = tbid_of(0);
        // Authenticate 20 honestly, then pretend an earlier walk had accepted a
        // different signed record 20 (digest of 19 stands in for "different").
        let at_20 = fetch_chronon(&ChainAnchorCache::default(), 0, 20, &log)
            .await
            .expect("honest 20");
        cache.plant_checkpoint(at_20, ChrononDigest::of(&chain(0)[18]));
        let before = cache.checkpoint_chronons(&tbid);

        // Only a walk that passes chronon 20 can compare it: one starting below
        // it (here from genesis). A walk *from* checkpoint 20 trusts it.
        for (start, count) in [(20, 1), (15, 10)] {
            let result = cache
                .anchored_slice(
                    crypto().as_ref(),
                    tbid,
                    start,
                    count,
                    source(chain(0), &log),
                )
                .await;
            assert!(
                matches!(
                    result,
                    Err(WalkFailure::Chain(ChainWalkError::Equivocation {
                        chronon: 20,
                        ..
                    }))
                ),
                "slice ({start}, {count}): got {result:?}"
            );
            assert_eq!(cache.checkpoint_chronons(&tbid), before, "cache unchanged");
        }
    }

    #[tokio::test]
    async fn latest_reply_differing_from_the_walked_record_is_an_equivocation() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        let mut forged = chain(0)[29].clone();
        // Deserialize a copy with a different nonce: same chronon, different digest.
        let mut value = serde_json::to_value(&forged).expect("json");
        value["aa_nonce"] = serde_json::to_value(chain(0)[5].aa_nonce()).expect("nonce");
        forged = serde_json::from_value(value).expect("record");
        let result = cache
            .anchored_latest(
                crypto().as_ref(),
                tbid_of(0),
                forged,
                source(chain(0), &log),
            )
            .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::Equivocation {
                    chronon: 30,
                    ..
                }))
            ),
            "got {result:?}"
        );
    }

    #[tokio::test]
    async fn latest_after_a_checkpoint_is_verified_without_fetching() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        fetch_chronon(&cache, 0, 29, &log)
            .await
            .expect("walk to 29");
        log.lock().clear();
        let latest = cache
            .anchored_latest(
                crypto().as_ref(),
                tbid_of(0),
                chain(0)[29].clone(),
                source(chain(0), &log),
            )
            .await
            .expect("successor of the checkpoint");
        assert_eq!(*latest.chronon_number(), 30);
        assert!(log.lock().is_empty(), "no page fetched");
        assert_eq!(cache.checkpoint_chronons(&tbid_of(0)), vec![29, 30]);
    }

    #[tokio::test]
    async fn latest_of_another_tbid_is_refused() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        let result = cache
            .anchored_latest(
                crypto().as_ref(),
                tbid_of(0),
                chain(1)[0].clone(),
                source(chain(0), &log),
            )
            .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::TbidMismatch { .. }))
            ),
            "got {result:?}"
        );
        assert!(log.lock().is_empty());
    }

    #[tokio::test]
    async fn tampered_middle_record_fails_but_keeps_verified_progress() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        let mut records = chain(0).to_vec();
        let mut value = serde_json::to_value(&records[14]).expect("json");
        value["aa_nonce"] = serde_json::to_value(records[3].aa_nonce()).expect("nonce");
        records[14] = serde_json::from_value(value).expect("record");
        let result = cache
            .anchored_chronon(crypto().as_ref(), tbid_of(0), 20, source(&records, &log))
            .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::Rejected {
                    chronon: 15,
                    ..
                }))
            ),
            "got {result:?}"
        );
        // Records 1..=14 were authenticated before the tampered one.
        assert_eq!(cache.checkpoint_chronons(&tbid_of(0)), vec![14]);
    }

    #[tokio::test]
    async fn records_of_the_wrong_tbid_are_refused() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        let result = cache
            .anchored_chronon(crypto().as_ref(), tbid_of(0), 5, source(chain(1), &log))
            .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::TbidMismatch { .. }))
            ),
            "got {result:?}"
        );
        assert_eq!(cache.anchored_tbids(), 0);
    }

    #[tokio::test]
    async fn truncated_chain_is_an_error_for_an_exact_chronon() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        let result = cache
            .anchored_chronon(
                crypto().as_ref(),
                tbid_of(0),
                30,
                source(&chain(0)[..10], &log),
            )
            .await;
        assert!(
            matches!(
                result,
                Err(WalkFailure::Chain(ChainWalkError::Truncated {
                    target: 30,
                    reached: Some(10)
                }))
            ),
            "got {result:?}"
        );
    }

    #[tokio::test]
    async fn slice_from_mid_chain_is_anchored() {
        let cache = ChainAnchorCache::default();
        let log = Requests::default();
        let slice = cache
            .anchored_slice(crypto().as_ref(), tbid_of(0), 10, 3, source(chain(0), &log))
            .await
            .expect("slice");
        let numbers: Vec<u64> = slice.iter().map(|r| *r.chronon_number()).collect();
        assert_eq!(numbers, vec![10, 11, 12]);
        assert_eq!(*log.lock(), vec![(1, 12)]);
    }

    #[tokio::test]
    async fn checkpoints_per_tbid_are_bounded_lowest_first() {
        let cache = ChainAnchorCache::with_limits(ChainAnchor::GenesisWalk, 4, 2);
        let log = Requests::default();
        for target in [10, 20, 30] {
            fetch_chronon(&cache, 0, target, &log).await.expect("walk");
        }
        assert_eq!(cache.checkpoint_chronons(&tbid_of(0)), vec![20, 30]);
    }

    #[tokio::test]
    async fn tbids_are_evicted_least_recently_used() {
        let cache = ChainAnchorCache::with_limits(ChainAnchor::GenesisWalk, 2, 4);
        let log = Requests::default();
        fetch_chronon(&cache, 0, 5, &log).await.expect("A");
        fetch_chronon(&cache, 1, 5, &log).await.expect("B");
        fetch_chronon(&cache, 0, 6, &log)
            .await
            .expect("A again (most recent)");
        fetch_chronon(&cache, 2, 5, &log).await.expect("C evicts B");
        assert_eq!(cache.anchored_tbids(), 2);
        assert!(!cache.checkpoint_chronons(&tbid_of(0)).is_empty(), "A kept");
        assert!(
            cache.checkpoint_chronons(&tbid_of(1)).is_empty(),
            "B evicted"
        );
        assert!(!cache.checkpoint_chronons(&tbid_of(2)).is_empty(), "C kept");

        // An evicted TBID still works: it is walked from genesis again.
        log.lock().clear();
        fetch_chronon(&cache, 1, 7, &log)
            .await
            .expect("B from genesis");
        assert_eq!(log.lock()[0].0, 1);
    }
}
