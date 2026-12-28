//! Calendar component — task-driven orchestrator for one TimeFamily's chrononchain.
//!
//! # Priority Hierarchy (Invariant — Group 4b)
//!
//! Calendar's responsibilities are explicitly ordered. Resource allocation, task
//! scheduling, and back-pressure decisions must respect this ordering: a lower
//! priority must NEVER cause a higher priority to miss its deadline.
//!
//! | # | Priority    | Responsibility                                                  |
//! |---|-------------|-----------------------------------------------------------------|
//! | 1 | Critical    | Record every tick for the family's chronomatter                 |
//! | 2 | High        | Support local verify requests (look up ticks, validate chains)  |
//! | 3 | Medium-High | Mutual attestation with peers                                   |
//! | 4 | Medium      | Persist family's calendar in the P2P network (find mirrors)     |
//! | 5 | Low         | Mirror other calendars' ticks (starvable)                       |
//!
//! Priorities 4–5 are driven by the task queue (see `calendar::task_queue`) and
//! receive peer-pool change notifications via [`PeerChangeCallback`] from
//! Communerd. Priorities 1–2 are synchronous (Chronomatter ticks the calendar
//! directly) and cannot be starved by mirror/replication work. Priority 3
//! (mutual attestation) is *decided* synchronously on the clock-chronon path —
//! every `every_n_chronons` clock chronons, see `calendar::attestation` — but
//! *executed* on the task queue, bounded by an in-flight cap that skips rather
//! than queues, so it can never delay priorities 1–2. Only clock chronons
//! (`TickObserver::on_clock_chronon`, D10) count. Under B1
//! (CHRONON_SYNCHRONICITY_SPEC §8.2) an oscillator family's stamps never mint
//! chronons, so the distinction only matters for a serialized family (every
//! stamp mints one and there is no clock); counting stamp-minted chronons
//! would let attestation stamps schedule more attestations.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub mod attestation;
pub mod task_queue;

use foretias_core::core::identity::PrivKeyHandle;
use foretias_core::error::NodeError;
use foretias_core::foretias::callbacks::TickObserver;
use foretias_core::foretias::tick::CalendarLookup;
use foretias_core::foretias::{
    types::{Tbid, TickNumber},
    Calendar as CoreCalendar, ChrononRecord,
};
use parking_lot::RwLock;
use rand::Rng;
use tracing::{debug, info, warn};

pub use attestation::{
    AttestationScheduler, AttestationStats, AttestationTargets, DEFAULT_MAX_IN_FLIGHT_ATTESTATIONS,
};
pub use foretias_client::calendar::mirror::{compute_hash_sanity, MirrorStore};
pub use foretias_core::foretias::callbacks::PeerChangeCallback;
pub use task_queue::{
    start_pool, AttestationHandles, CalendarTask, CalendarTaskSender, MirrorDispatcher,
    MirrorState, WorkerPool, DEFAULT_WORKER_COUNT,
};

/// Approximate 1-in-N chance of enqueuing a `VerifyFbRecorded` task on
/// each tick advance. Keeps FB verification spread across time rather than
/// happening at every tick.
const FB_VERIFY_INTERVAL: u32 = 20;

pub struct Calendar {
    inner: Arc<RwLock<CoreCalendar>>,
    tbn: String,
    /// Calendar's Ed25519 signing key — generated fresh per session.
    /// Wrapped in Arc so the worker pool can share it without creating a
    /// reference cycle (Calendar → WorkerPool → spawned tasks → Calendar).
    /// `None` only if key generation failed at construction time.
    signing_key: Arc<parking_lot::Mutex<Option<PrivKeyHandle>>>,
    /// Group 4b: low-priority work channel sender. `None` until
    /// `start_task_queue()` is called; once set, callers may enqueue
    /// `CalendarTask`s for the worker pool to process.
    task_tx: std::sync::Mutex<Option<CalendarTaskSender>>,
    /// Owned worker pool handles, kept here so Calendar drives the pool's
    /// lifetime. Phase 4b.6 will wire graceful shutdown through this field.
    worker_pool: std::sync::Mutex<Option<WorkerPool>>,
    /// Mirror-state handle returned by `task_queue::start_pool`.
    /// Callers can set the local TBID hex, target/min mirror counts, and
    /// inspect the active mirror set. `None` until the queue is started.
    mirror_state: std::sync::Mutex<Option<Arc<MirrorState>>>,
    /// Priority-3 scheduler: decides on the tick path, shared with the pool.
    attestation: Arc<AttestationScheduler>,
    /// Remote TBIDs eligible for attestation (Communerd in production).
    attestation_targets: RwLock<Option<Arc<dyn AttestationTargets>>>,
    /// True once the pool was started with Communerd + Chronomatter handles.
    attestation_wired: AtomicBool,
}

impl Calendar {
    pub fn new(tbid: Tbid, tbn: &str) -> Self {
        info!(component = "calendar", tbid = %tbid.to_hex(), tbn = %tbn, "calendar initialized");
        let signing_key = generate_calendar_signing_key();
        Self {
            inner: Arc::new(RwLock::new(CoreCalendar::new(tbid, tbn))),
            tbn: tbn.to_string(),
            signing_key: Arc::new(parking_lot::Mutex::new(signing_key)),
            task_tx: std::sync::Mutex::new(None),
            worker_pool: std::sync::Mutex::new(None),
            mirror_state: std::sync::Mutex::new(None),
            attestation: Arc::new(AttestationScheduler::default()),
            attestation_targets: RwLock::new(None),
            attestation_wired: AtomicBool::new(false),
        }
    }

    #[must_use = "loading calendar from persisted file may fail; the error must be handled"]
    pub fn from_persisted(path: &str) -> Result<Self, NodeError> {
        let cal = CoreCalendar::load(path)?;
        let tbid = cal.tbid();
        let tbn = cal.tbn().to_string();
        info!(component = "calendar", tbid = %tbid.to_hex(), tbn = %tbn, "calendar loaded from persisted: {}", path);
        let signing_key = generate_calendar_signing_key();
        Ok(Self {
            inner: Arc::new(RwLock::new(cal)),
            tbn,
            signing_key: Arc::new(parking_lot::Mutex::new(signing_key)),
            task_tx: std::sync::Mutex::new(None),
            worker_pool: std::sync::Mutex::new(None),
            mirror_state: std::sync::Mutex::new(None),
            attestation: Arc::new(AttestationScheduler::default()),
            attestation_targets: RwLock::new(None),
            attestation_wired: AtomicBool::new(false),
        })
    }

    /// Start the Group 4b task queue in placeholder mode (no MirrorDispatcher).
    /// Useful for tests of the queue plumbing that don't exercise network
    /// behavior. Production callers should use `start_task_queue_with_dispatcher`.
    pub fn start_task_queue(&self) {
        let (tx, pool, state) = task_queue::start_pool(
            self.inner(),
            None,
            None,
            Arc::clone(&self.attestation),
            Some(self.signing_key_handle()),
        );
        // The mirror state carries the local TBID — populate it from the
        // calendar's current TBID so worker handlers can address themselves.
        let local_tbid = self.tbid().to_hex();
        *state.local_tbid_hex.write() = local_tbid;
        *self.task_tx.lock().unwrap() = Some(tx);
        *self.worker_pool.lock().unwrap() = Some(pool);
        *self.mirror_state.lock().unwrap() = Some(state);
        debug!(
            component = "calendar",
            worker_count = task_queue::DEFAULT_WORKER_COUNT,
            "calendar task queue started (placeholder mode)"
        );
    }

    /// Start the Group 4b task queue with a `MirrorDispatcher`. This is the
    /// production wiring: TimeFamilyServer passes Communerd as the
    /// dispatcher so worker handlers can make real RPC calls. Returns the
    /// `MirrorState` Arc so the caller can adjust target/min mirror counts
    /// or read the active mirror set for diagnostics.
    pub fn start_task_queue_with_dispatcher(
        &self,
        dispatcher: Arc<dyn MirrorDispatcher>,
    ) -> Arc<MirrorState> {
        self.start_task_queue_with_handles(dispatcher, None)
    }

    /// Start the task queue with a `MirrorDispatcher` and the Communerd +
    /// Chronomatter handles the mutual-attestation handlers require. This is
    /// the full production wiring used by `TimeFamilyServer`.
    pub fn start_task_queue_with_handles(
        &self,
        dispatcher: Arc<dyn MirrorDispatcher>,
        handles: Option<AttestationHandles>,
    ) -> Arc<MirrorState> {
        let wired = handles.is_some();
        let (tx, pool, state) = task_queue::start_pool(
            self.inner(),
            Some(dispatcher),
            handles,
            Arc::clone(&self.attestation),
            Some(self.signing_key_handle()),
        );
        self.attestation_wired.store(wired, Ordering::Release);
        let local_tbid = self.tbid().to_hex();
        *state.local_tbid_hex.write() = local_tbid;
        *self.task_tx.lock().unwrap() = Some(tx);
        *self.worker_pool.lock().unwrap() = Some(pool);
        let returned = Arc::clone(&state);
        *self.mirror_state.lock().unwrap() = Some(state);
        info!(
            component = "calendar",
            worker_count = task_queue::DEFAULT_WORKER_COUNT,
            attestation_wired = wired,
            "calendar task queue started with mirror dispatcher"
        );
        returned
    }

    /// True when the worker pool can run mutual attestation (it was started
    /// with Communerd + Chronomatter handles).
    pub fn attestation_wired(&self) -> bool {
        self.attestation_wired.load(Ordering::Acquire)
    }

    /// Enable clock-driven mutual attestation (COMBINED_GROUP4_SPEC §5.3):
    /// every `every_n_chronons` clock chronons, one target from `targets` is
    /// attested. Stamp-minted chronons never count. `every_n_chronons == 0`
    /// disables scheduling.
    pub fn enable_mutual_attestation(
        &self,
        every_n_chronons: u64,
        targets: Arc<dyn AttestationTargets>,
    ) {
        *self.attestation_targets.write() = Some(targets);
        self.attestation.set_every_n_chronons(every_n_chronons);
        info!(
            component = "calendar",
            every_n_chronons, "calendar mutual attestation scheduling enabled"
        );
    }

    /// Configured attestation period in chronons (0 = disabled).
    pub fn attestation_every_n_chronons(&self) -> u64 {
        self.attestation.every_n_chronons()
    }

    /// Snapshot of mutual-attestation activity counters.
    pub fn attestation_stats(&self) -> AttestationStats {
        self.attestation.stats()
    }

    /// Number of attestations currently in flight.
    pub fn attestation_in_flight(&self) -> usize {
        self.attestation.in_flight_count()
    }

    /// Priority-3 scheduling point, called once per clock chronon after its
    /// record is appended. Cheap when not due; never blocks on I/O.
    fn schedule_attestation(&self, chronon_number: u64, own_tbid: &Tbid) {
        if !self.attestation.record_clock_chronon() {
            return;
        }
        let Some(targets) = self.attestation_targets.read().clone() else {
            return;
        };
        let candidates = targets.attestation_candidates();
        let Some(target) = self.attestation.select_target(own_tbid, &candidates) else {
            debug!(
                component = "calendar",
                tick = chronon_number,
                candidates = candidates.len(),
                "calendar: attestation due but no eligible target"
            );
            return;
        };
        let task = CalendarTask::DoChrononAttestation {
            target_tbid: target.to_hex(),
        };
        if self.enqueue_task(task).is_err() {
            self.attestation.release(&target);
            return;
        }
        debug!(
            component = "calendar",
            tick = chronon_number,
            target_tbid = %target.to_hex(),
            "calendar: enqueued DoChrononAttestation"
        );
    }

    /// Read-only access to the MirrorState (if the queue has been started).
    pub fn mirror_state(&self) -> Option<Arc<MirrorState>> {
        self.mirror_state.lock().unwrap().clone()
    }

    /// Enqueue a calendar task. Returns `Err` if the task queue hasn't been
    /// started (callers should call `start_task_queue` once at construction
    /// time) or if the channel was closed.
    #[must_use = "enqueuing a task may fail if the queue is not started; the error must be handled"]
    pub fn enqueue_task(&self, task: CalendarTask) -> Result<(), CalendarTask> {
        let guard = self.task_tx.lock().unwrap();
        match guard.as_ref() {
            Some(tx) => task_queue::enqueue(tx, task),
            None => {
                debug!(
                    component = "calendar",
                    task_kind = task.kind(),
                    "task queue not started; dropping enqueue"
                );
                Err(task)
            }
        }
    }

    /// True if the task queue has been started.
    pub fn task_queue_started(&self) -> bool {
        self.task_tx.lock().unwrap().is_some()
    }

    pub fn inner(&self) -> Arc<RwLock<CoreCalendar>> {
        self.inner.clone()
    }

    #[must_use = "saving the calendar may fail (e.g. I/O error); the error must be handled"]
    pub fn save(&self, path: &str) -> Result<(), NodeError> {
        let cal = self.inner.read();
        let tick_count = cal.tick_count();
        cal.save(path)?;
        info!(component = "calendar", tbid = %cal.tbid().to_hex(), tick_count, "calendar saved to: {}", path);
        Ok(())
    }

    /// Save the calendar wrapped in `PersistedCalendar` format (with metadata header).
    /// This is an additional save format alongside the raw JSON `save()` method.
    #[must_use = "saving the calendar as persisted format may fail (e.g. I/O or serialization error); the error must be handled"]
    pub fn save_as_persisted(&self, path: &str) -> Result<(), NodeError> {
        use foretias_core::config::{CalendarConfig, CalendarMetadata, PersistedCalendar};

        let cal = self.inner.read();
        let persisted = PersistedCalendar {
            config: CalendarMetadata {
                tbid: cal.tbid().to_hex(),
                tbn: cal.tbn().to_string(),
                stamp_tbid: cal.tbid().to_hex(),
                persisted_by: env!("CARGO_PKG_VERSION").to_string(),
                calendar_config: CalendarConfig::default(),
            },
            ticks: cal
                .ticks()
                .iter()
                .map(|t| serde_json::to_value(t).unwrap_or_default())
                .collect(),
        };
        let json = serde_json::to_string_pretty(&persisted).map_err(|e| {
            NodeError::Internal(format!("failed to serialize persisted calendar: {e}"))
        })?;
        std::fs::write(path, json)
            .map_err(|e| NodeError::Internal(format!("failed to write persisted calendar: {e}")))?;
        Ok(())
    }

    /// Sign `foretis_bytes` with Calendar's Ed25519 key. Returns the 64-byte
    /// signature. Fails if the signing key was not generated at construction.
    #[must_use = "signing a Foretis may fail (e.g. signing key not initialized); the error must be handled"]
    pub fn sign_foretis(&self, foretis_bytes: &[u8]) -> Result<Vec<u8>, NodeError> {
        let guard = self.signing_key.lock();
        let key = guard
            .as_ref()
            .ok_or_else(|| NodeError::Internal("calendar signing key not initialized".into()))?;
        let sig = key.sign(foretis_bytes)?;
        Ok(sig.bytes.to_vec())
    }

    /// Return the 32-byte Ed25519 public key for Calendar's signing key.
    pub fn calendar_public_key(&self) -> Option<[u8; 32]> {
        let guard = self.signing_key.lock();
        let key = guard.as_ref()?;
        key.public_key().ok()
    }

    /// Clone the Arc holding the signing key so the worker pool can share it.
    pub(crate) fn signing_key_handle(&self) -> Arc<parking_lot::Mutex<Option<PrivKeyHandle>>> {
        Arc::clone(&self.signing_key)
    }
}

/// Generate a fresh Calendar signing key. Calls `PrivKeyHandle::init()` first
/// (idempotent) so callers don't need to worry about initialization order.
fn generate_calendar_signing_key() -> Option<PrivKeyHandle> {
    PrivKeyHandle::init();
    match PrivKeyHandle::generate() {
        Ok(key) => {
            debug!(component = "calendar", "calendar signing key generated");
            Some(key)
        }
        Err(e) => {
            warn!(component = "calendar", error = %e, "failed to generate calendar signing key");
            None
        }
    }
}

impl TickObserver for Calendar {
    fn on_tick_advance(
        &self,
        chronon_number: TickNumber,
        _public_key: &[u8],
        tick_record: &ChrononRecord,
    ) {
        // Priority 1: record the tick. The write lock is released before
        // any lower-priority scheduling work below.
        let own_tbid = {
            let mut cal = self.inner.write();
            if let Err(e) = cal.append(tick_record.clone()) {
                tracing::error!(component = "calendar", tbid = %cal.tbid().to_hex(), tick = chronon_number.0, "calendar: on_tick_advance failed: {}", e);
                return;
            }
            debug!(component = "calendar", tbid = %cal.tbid().to_hex(), tick = chronon_number.0, tick_count = cal.tick_count(), "calendar: heartbeat");
            *cal.tbid()
        };

        // Randomized FB verification: on each successful tick advance,
        // enqueue a VerifyFbRecorded task with ~1/FB_VERIFY_INTERVAL
        // probability.
        if rand::thread_rng().gen_ratio(1, FB_VERIFY_INTERVAL) {
            let task = CalendarTask::VerifyFbRecorded {
                target_tbid: own_tbid.to_hex(),
            };
            let guard = self.task_tx.lock().unwrap();
            if let Some(tx) = guard.as_ref() {
                let _ = task_queue::enqueue(tx, task);
                debug!(
                    component = "calendar",
                    tick = chronon_number.0,
                    "calendar: enqueued VerifyFbRecorded"
                );
            }
        }
    }

    fn on_clock_chronon(&self, chronon_number: TickNumber) {
        // Priority 3: mutual attestation scheduling (bounded, skip-if-busy),
        // counted in clock chronons only.
        let own_tbid = *self.inner.read().tbid();
        self.schedule_attestation(chronon_number.0, &own_tbid);
    }
}

impl CalendarLookup for Calendar {
    fn get(&self, chronon_number: u64, count: usize) -> Result<Vec<ChrononRecord>, NodeError> {
        self.inner.read().get(chronon_number, count)
    }

    fn latest(&self) -> Option<u64> {
        self.inner.read().latest()
    }

    fn tbid(&self) -> Tbid {
        *self.inner.read().tbid()
    }

    fn tbn(&self) -> &str {
        &self.tbn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_tick(chronon_number: u64) -> ChrononRecord {
        ChrononRecord::builder()
            .chronon_number(chronon_number)
            .public_key(vec![0u8; 32].into())
            .forward_foretis(vec![].into())
            .backward_foretis(vec![].into())
            .aa_nonce([0u8; 16].into())
            .tb_version(0)
            .build()
            .expect("make_tick")
    }

    #[test]
    fn tick_observer_appends_record() {
        let cal = Calendar::new(Tbid::from_raw([0x01; 96]), "observer-test");
        let tick = make_tick(1);

        cal.on_tick_advance(TickNumber(1), &[0u8; 32], &tick);

        assert_eq!(cal.latest(), Some(1));
        let records = cal.get(1, 10).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(*records[0].chronon_number(), 1);
    }

    #[test]
    fn tick_observer_rejects_duplicate() {
        let cal = Calendar::new(Tbid::from_raw([0x02; 96]), "dup-test");
        let tick = make_tick(5);

        cal.on_tick_advance(TickNumber(5), &[0u8; 32], &tick);
        cal.on_tick_advance(TickNumber(5), &[0u8; 32], &tick);

        assert_eq!(cal.latest(), Some(5));
        let records = cal.get(5, 10).unwrap();
        assert_eq!(records.len(), 1);
    }

    #[test]
    fn calendar_lookup_get_returns_ticks() {
        let cal = Calendar::new(Tbid::from_raw([0x03; 96]), "lookup-test");
        cal.on_tick_advance(TickNumber(1), &[0u8; 32], &make_tick(1));
        cal.on_tick_advance(TickNumber(2), &[0u8; 32], &make_tick(2));
        cal.on_tick_advance(TickNumber(3), &[0u8; 32], &make_tick(3));

        let records = cal.get(2, 10).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(*records[0].chronon_number(), 2);
        assert_eq!(*records[1].chronon_number(), 3);
    }

    #[test]
    fn calendar_lookup_get_respects_count() {
        let cal = Calendar::new(Tbid::from_raw([0x04; 96]), "count-test");
        cal.on_tick_advance(TickNumber(1), &[0u8; 32], &make_tick(1));
        cal.on_tick_advance(TickNumber(2), &[0u8; 32], &make_tick(2));
        cal.on_tick_advance(TickNumber(3), &[0u8; 32], &make_tick(3));

        let records = cal.get(1, 2).unwrap();
        assert_eq!(records.len(), 2);
    }

    #[test]
    fn calendar_lookup_latest_on_empty() {
        let cal = Calendar::new(Tbid::from_raw([0x05; 96]), "empty-test");
        assert_eq!(cal.latest(), None);
    }

    #[test]
    fn calendar_lookup_tbid() {
        let tbid = Tbid::from_raw([0xAB; 96]);
        let cal = Calendar::new(tbid, "tbid-test");
        assert_eq!(cal.tbid(), tbid);
    }

    #[test]
    fn calendar_lookup_tbn() {
        let cal = Calendar::new(Tbid::from_raw([0x06; 96]), "my-name");
        assert_eq!(cal.tbn(), "my-name");
    }

    #[test]
    fn calendar_save_and_load() {
        let cal = Calendar::new(Tbid::from_raw([0x07; 96]), "persist-test");
        cal.on_tick_advance(TickNumber(1), &[0u8; 32], &make_tick(1));
        cal.on_tick_advance(TickNumber(2), &[0u8; 32], &make_tick(2));

        let path = "/tmp/foretias-test-calendar.json";
        cal.save(path).unwrap();

        let loaded = Calendar::from_persisted(path).unwrap();
        assert_eq!(loaded.latest(), Some(2));
        assert_eq!(loaded.tbn(), "persist-test");
        let records = loaded.get(1, 10).unwrap();
        assert_eq!(records.len(), 2);

        std::fs::remove_file(path).ok();
    }

    #[test]
    fn inner_returns_arc() {
        let cal = Calendar::new(Tbid::from_raw([0x08; 96]), "arc-test");
        let inner = cal.inner();
        assert_eq!(inner.read().tick_count(), 0);
    }

    // ── Group 4b: task queue scaffolding ────────────────────────────────────

    #[test]
    fn task_queue_starts_in_inactive_state() {
        let cal = Calendar::new(Tbid::from_raw([0x09; 96]), "queue-test");
        assert!(!cal.task_queue_started());
    }

    #[test]
    fn enqueue_before_start_returns_err() {
        let cal = Calendar::new(Tbid::from_raw([0x0A; 96]), "queue-test");
        let result = cal.enqueue_task(CalendarTask::FindNewMirror);
        assert!(
            result.is_err(),
            "enqueue must fail before start_task_queue is called"
        );
    }

    #[tokio::test]
    async fn task_queue_accepts_all_variants_after_start() {
        use foretias_core::foretias::callbacks::PeerAddr;
        let cal = Calendar::new(Tbid::from_raw([0x0B; 96]), "queue-test");
        cal.start_task_queue();
        assert!(cal.task_queue_started());

        let peer = PeerAddr {
            json_rpc: "127.0.0.1:6001".to_string(),
        };
        let variants = vec![
            CalendarTask::DoChrononAttestation {
                target_tbid: "tbid-abc".into(),
            },
            CalendarTask::DoEpochAttestation {
                target_tbid: "tbid-abc".into(),
            },
            CalendarTask::FindNewMirror,
            CalendarTask::InitiateDump {
                mirror: peer.clone(),
            },
            CalendarTask::StartStream {
                mirror: peer.clone(),
            },
            CalendarTask::ExploreMirror {
                mirror: peer.clone(),
            },
            CalendarTask::ExpireMirror {
                mirror: peer.clone(),
            },
        ];
        for task in variants {
            cal.enqueue_task(task)
                .expect("enqueue after start succeeds");
        }
        // Give the worker pool a tick to drain placeholder dispatches.
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // ── Local Swarm Enablement R4 / Stream I: clock-driven attestation scheduling ──

    struct StaticTargets(Vec<Tbid>);
    impl AttestationTargets for StaticTargets {
        fn attestation_candidates(&self) -> Vec<Tbid> {
            self.0.clone()
        }
    }

    /// Record chronon `n` as a clock (daemon) chronon, as Chronomatter does.
    fn clock_chronon(cal: &Calendar, n: u64) {
        cal.on_tick_advance(TickNumber(n), &[0u8; 32], &make_tick(n));
        cal.on_clock_chronon(TickNumber(n));
    }

    async fn wait_for(predicate: impl Fn() -> bool) -> bool {
        for _ in 0..100 {
            if predicate() {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        predicate()
    }

    #[tokio::test]
    async fn calendar_schedules_attestation_every_n_chronons() {
        let own = Tbid::from_raw([0x0C; 96]);
        let cal = Calendar::new(own, "attest-sched");
        cal.start_task_queue();
        let peers = vec![own, Tbid::from_raw([0x0D; 96]), Tbid::from_raw([0x0E; 96])];
        cal.enable_mutual_attestation(2, Arc::new(StaticTargets(peers)));

        for n in 1..=6 {
            clock_chronon(&cal, n);
            // Let the placeholder worker finish so the in-flight slot frees.
            assert!(wait_for(|| cal.attestation_in_flight() == 0).await);
        }

        let stats = cal.attestation_stats();
        assert_eq!(stats.scheduled, 3, "ticks 2, 4, 6 are scheduling points");
        assert_eq!(stats.attempted, 3);
        // Placeholder pool has no Communerd/Chronomatter: every run fails.
        assert_eq!(stats.failed, 3);
        assert!(!cal.attestation_wired());
        assert_eq!(cal.latest(), Some(6), "tick recording is unaffected");
    }

    #[tokio::test]
    async fn attestation_counts_clock_chronons_despite_stamp_minted_gaps() {
        // Chronons recorded without the clock hook (a serialized family's
        // stamp-minted chronons, or pre-B1 per-stamp chronons) never count:
        // here the clock produced the odd chronons. Only the four clock
        // chronons count (D10).
        let own = Tbid::from_raw([0x12; 96]);
        let cal = Calendar::new(own, "attest-gaps");
        cal.start_task_queue();
        cal.enable_mutual_attestation(2, Arc::new(StaticTargets(vec![Tbid::from_raw([0x13; 96])])));
        for n in 1u64..=7 {
            if n % 2 == 1 {
                clock_chronon(&cal, n);
            } else {
                cal.on_tick_advance(TickNumber(n), &[0u8; 32], &make_tick(n));
            }
            assert!(wait_for(|| cal.attestation_in_flight() == 0).await);
        }
        assert_eq!(cal.attestation_stats().scheduled, 2);
        assert_eq!(cal.latest(), Some(7), "every chronon is still recorded");
    }

    /// Stream I: recording a chronon without the clock hook (a stamp-minted
    /// chronon) never reaches a scheduling point.
    #[test]
    fn recorded_chronons_without_clock_hook_never_schedule() {
        let cal = Calendar::new(Tbid::from_raw([0x14; 96]), "attest-stamps");
        cal.enable_mutual_attestation(1, Arc::new(StaticTargets(vec![Tbid::from_raw([0x15; 96])])));
        for n in 1..=5 {
            cal.on_tick_advance(TickNumber(n), &[0u8; 32], &make_tick(n));
        }
        let stats = cal.attestation_stats();
        assert_eq!(
            stats.scheduled + stats.skipped_busy + stats.no_candidates,
            0
        );
        assert_eq!(cal.latest(), Some(5));
    }

    #[test]
    fn attestation_disabled_by_default() {
        let cal = Calendar::new(Tbid::from_raw([0x0F; 96]), "attest-off");
        for n in 1..=4 {
            clock_chronon(&cal, n);
        }
        assert_eq!(cal.attestation_stats().scheduled, 0);
    }

    #[test]
    fn failed_enqueue_releases_reserved_target() {
        // Queue never started: enqueue fails, the slot must not leak.
        let cal = Calendar::new(Tbid::from_raw([0x10; 96]), "attest-noqueue");
        cal.enable_mutual_attestation(1, Arc::new(StaticTargets(vec![Tbid::from_raw([0x11; 96])])));
        for n in 1..=3 {
            clock_chronon(&cal, n);
        }
        assert_eq!(cal.attestation_in_flight(), 0);
        assert_eq!(cal.latest(), Some(3));
    }
}
