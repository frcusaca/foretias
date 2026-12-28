//! Priority-3 mutual-attestation scheduling (COMBINED_GROUP4_SPEC §5.3).
//!
//! Calendar decides locally when to attest ("Initiation is local"): every
//! `MutualAttestConfig.every_n_chronons` clock chronons it picks one remote
//! TBID and enqueues `CalendarTask::DoChrononAttestation`. Clock chronons are
//! counted (`TickObserver::on_clock_chronon`, D10). Under B1
//! (CHRONON_SYNCHRONICITY_SPEC §8.2) an oscillator family's stamps never mint
//! chronons, so every recorded chronon is a clock chronon; a serialized family
//! has no clock and schedules nothing. Before B1 stamps minted chronons and
//! counting them made attestations schedule attestations (Stream I: a 10-peer
//! swarm ran at ~35 chronons/s on a 1 s chronon); the clock-only count keeps
//! that impossible. This module holds
//! the pure scheduling decision and its bookkeeping so it can be unit-tested
//! without a network; the task handler lives in `task_queue`.
//!
//! Back-pressure is a bounded in-flight set: at most `max_in_flight`
//! attestations run at once and never two against the same TBID. When the
//! set is full a tick's attestation is skipped (counted), never queued, so a
//! slow or unreachable peer cannot grow the queue or delay tick recording.
//!
//! Target selection (the spec is silent): round-robin over the sorted
//! candidate TBIDs reported by an [`AttestationTargets`] source, excluding the
//! local TBID and any target with an attempt already in flight.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use foretias_core::foretias::types::Tbid;

/// Default cap on concurrently running scheduled attestations.
pub const DEFAULT_MAX_IN_FLIGHT_ATTESTATIONS: usize = 2;

/// Source of remote TBIDs eligible for mutual attestation.
///
/// Communerd implements this from its DHT-verified TBID index. Implementations
/// must be cheap and non-blocking: they are called from the tick path.
pub trait AttestationTargets: Send + Sync {
    /// Snapshot of remote TBIDs that may be attested right now.
    fn attestation_candidates(&self) -> Vec<Tbid>;
}

impl AttestationTargets for crate::communerd::Communerd {
    fn attestation_candidates(&self) -> Vec<Tbid> {
        self.discovered_tbids()
    }
}

/// Read-only counters describing attestation activity.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AttestationStats {
    /// Attestations enqueued by the clock-driven scheduler.
    pub scheduled: u64,
    /// Scheduling points skipped because the in-flight set was full.
    pub skipped_busy: u64,
    /// Scheduling points skipped because no remote TBID was known.
    pub no_candidates: u64,
    /// `DoChrononAttestation` handler runs that finished (any outcome).
    pub attempted: u64,
    /// Runs whose remote stamp passed the Take 3 gate.
    pub completed: u64,
    /// Remote stamps recorded into the local calendar.
    pub recorded: u64,
    /// Runs that ended with an error before recording.
    pub failed: u64,
}

/// Outcome of one `DoChrononAttestation` run, for bookkeeping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttestationOutcome {
    /// Remote stamp authenticated and recorded in the local calendar.
    Recorded,
    /// Remote stamp authenticated but recording failed.
    CompletedNotRecorded,
    /// The run failed before a remote stamp was authenticated.
    Failed,
}

/// Clock-driven scheduler state shared by Calendar (scheduling) and the
/// worker pool (completion).
#[derive(Debug)]
pub struct AttestationScheduler {
    /// 0 disables scheduling.
    every_n_chronons: AtomicU64,
    clock_chronons: AtomicU64,
    max_in_flight: usize,
    in_flight: parking_lot::Mutex<HashSet<Tbid>>,
    round_robin: AtomicUsize,
    scheduled: AtomicU64,
    skipped_busy: AtomicU64,
    no_candidates: AtomicU64,
    attempted: AtomicU64,
    completed: AtomicU64,
    recorded: AtomicU64,
    failed: AtomicU64,
    /// Attempt counter that makes each attestation's echo unique (spec §8.2 item 6).
    echo_seq: AtomicU64,
}

impl Default for AttestationScheduler {
    fn default() -> Self {
        Self::new(0, DEFAULT_MAX_IN_FLIGHT_ATTESTATIONS)
    }
}

impl AttestationScheduler {
    /// Create a scheduler; `every_n_chronons == 0` leaves it disabled.
    pub fn new(every_n_chronons: u64, max_in_flight: usize) -> Self {
        Self {
            every_n_chronons: AtomicU64::new(every_n_chronons),
            clock_chronons: AtomicU64::new(0),
            max_in_flight: max_in_flight.max(1),
            in_flight: parking_lot::Mutex::new(HashSet::new()),
            round_robin: AtomicUsize::new(0),
            scheduled: AtomicU64::new(0),
            skipped_busy: AtomicU64::new(0),
            no_candidates: AtomicU64::new(0),
            attempted: AtomicU64::new(0),
            completed: AtomicU64::new(0),
            recorded: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            echo_seq: AtomicU64::new(0),
        }
    }

    /// Next attempt number for an attestation echo (1, 2, …).
    pub(crate) fn next_echo_seq(&self) -> u64 {
        self.echo_seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Set the attestation period in chronons (0 disables).
    pub fn set_every_n_chronons(&self, every_n_chronons: u64) {
        self.every_n_chronons
            .store(every_n_chronons, Ordering::Relaxed);
    }

    /// Current attestation period in chronons (0 = disabled).
    pub fn every_n_chronons(&self) -> u64 {
        self.every_n_chronons.load(Ordering::Relaxed)
    }

    /// Count one clock chronon; true when it is a scheduling point (every
    /// `every_n_chronons`-th clock chronon). Always false while disabled.
    /// Stamp-minted chronons must not be counted here (Stream I).
    pub fn record_clock_chronon(&self) -> bool {
        let every_n = self.every_n_chronons();
        if every_n == 0 {
            return false;
        }
        let count = self.clock_chronons.fetch_add(1, Ordering::Relaxed) + 1;
        count.is_multiple_of(every_n)
    }

    /// Pick the attestation target for a due scheduling point. On
    /// `Some(target)` the target is reserved in the in-flight set; the caller
    /// must enqueue it or call [`Self::release`].
    pub fn select_target(&self, own_tbid: &Tbid, candidates: &[Tbid]) -> Option<Tbid> {
        let mut eligible: Vec<Tbid> = candidates
            .iter()
            .filter(|t| *t != own_tbid)
            .copied()
            .collect();
        if eligible.is_empty() {
            self.no_candidates.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        eligible.sort_unstable_by_key(Tbid::to_hex);
        eligible.dedup();

        let mut in_flight = self.in_flight.lock();
        eligible.retain(|t| !in_flight.contains(t));
        if in_flight.len() >= self.max_in_flight || eligible.is_empty() {
            self.skipped_busy.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let idx = self.round_robin.fetch_add(1, Ordering::Relaxed) % eligible.len();
        let target = eligible[idx];
        in_flight.insert(target);
        self.scheduled.fetch_add(1, Ordering::Relaxed);
        Some(target)
    }

    /// Return a reserved target to the pool without recording an attempt
    /// (e.g. the enqueue failed).
    pub fn release(&self, target: &Tbid) {
        self.in_flight.lock().remove(target);
    }

    /// Record the outcome of a `DoChrononAttestation` run and free its slot.
    /// Safe to call for runs that were not scheduled here (inbound
    /// `stamp_my_chronon` requests): removing an absent target is a no-op.
    pub fn finish(&self, target: Option<&Tbid>, outcome: AttestationOutcome) {
        if let Some(target) = target {
            self.release(target);
        }
        self.attempted.fetch_add(1, Ordering::Relaxed);
        match outcome {
            AttestationOutcome::Recorded => {
                self.completed.fetch_add(1, Ordering::Relaxed);
                self.recorded.fetch_add(1, Ordering::Relaxed);
            }
            AttestationOutcome::CompletedNotRecorded => {
                self.completed.fetch_add(1, Ordering::Relaxed);
            }
            AttestationOutcome::Failed => {
                self.failed.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Number of attestations currently in flight.
    pub fn in_flight_count(&self) -> usize {
        self.in_flight.lock().len()
    }

    /// Snapshot of the activity counters.
    pub fn stats(&self) -> AttestationStats {
        AttestationStats {
            scheduled: self.scheduled.load(Ordering::Relaxed),
            skipped_busy: self.skipped_busy.load(Ordering::Relaxed),
            no_candidates: self.no_candidates.load(Ordering::Relaxed),
            attempted: self.attempted.load(Ordering::Relaxed),
            completed: self.completed.load(Ordering::Relaxed),
            recorded: self.recorded.load(Ordering::Relaxed),
            failed: self.failed.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tbid(b: u8) -> Tbid {
        Tbid::from_raw([b; 96])
    }

    /// Drive one clock chronon; returns the selected target if due.
    fn tick(s: &AttestationScheduler, candidates: &[Tbid]) -> Option<Tbid> {
        if s.record_clock_chronon() {
            s.select_target(&tbid(1), candidates)
        } else {
            None
        }
    }

    #[test]
    fn disabled_scheduler_never_selects() {
        let s = AttestationScheduler::new(0, 2);
        for _ in 0..10 {
            assert_eq!(tick(&s, &[tbid(2)]), None);
        }
        assert_eq!(s.stats(), AttestationStats::default());
    }

    #[test]
    fn due_every_n_recorded_ticks() {
        let s = AttestationScheduler::new(3, 8);
        let due: Vec<bool> = (0..9).map(|_| s.record_clock_chronon()).collect();
        assert_eq!(
            due,
            vec![false, false, true, false, false, true, false, false, true]
        );
    }

    #[test]
    fn never_selects_own_tbid_and_counts_no_candidates() {
        let s = AttestationScheduler::new(1, 2);
        assert_eq!(tick(&s, &[tbid(1)]), None);
        assert_eq!(tick(&s, &[]), None);
        let stats = s.stats();
        assert_eq!(stats.no_candidates, 2);
        assert_eq!(stats.skipped_busy, 0);
        assert_eq!(stats.scheduled, 0);
    }

    #[test]
    fn round_robin_covers_every_candidate() {
        let s = AttestationScheduler::new(1, 1);
        let candidates = [tbid(4), tbid(2), tbid(3)];
        let mut seen = HashSet::new();
        for _ in 0..3 {
            let t = tick(&s, &candidates).expect("target");
            s.finish(Some(&t), AttestationOutcome::Recorded);
            seen.insert(t);
        }
        assert_eq!(seen.len(), 3, "round-robin must visit each peer once");
    }

    #[test]
    fn in_flight_cap_skips_instead_of_queueing() {
        let s = AttestationScheduler::new(1, 2);
        let candidates = [tbid(2), tbid(3), tbid(4)];
        assert!(tick(&s, &candidates).is_some());
        assert!(tick(&s, &candidates).is_some());
        assert_eq!(tick(&s, &candidates), None);
        assert_eq!(s.in_flight_count(), 2);
        assert_eq!(s.stats().skipped_busy, 1);
    }

    #[test]
    fn same_target_is_not_attested_twice_concurrently() {
        let s = AttestationScheduler::new(1, 4);
        let first = tick(&s, &[tbid(2)]);
        assert_eq!(first, Some(tbid(2)));
        assert_eq!(tick(&s, &[tbid(2)]), None);
        s.finish(first.as_ref(), AttestationOutcome::Failed);
        assert_eq!(tick(&s, &[tbid(2)]), Some(tbid(2)));
    }

    #[test]
    fn finish_updates_counters_and_frees_slot() {
        let s = AttestationScheduler::new(1, 1);
        let t = tick(&s, &[tbid(2)]).expect("target");
        s.finish(Some(&t), AttestationOutcome::Recorded);
        s.finish(None, AttestationOutcome::Failed);
        s.finish(None, AttestationOutcome::CompletedNotRecorded);
        let stats = s.stats();
        assert_eq!(stats.attempted, 3);
        assert_eq!(stats.completed, 2);
        assert_eq!(stats.recorded, 1);
        assert_eq!(stats.failed, 1);
        assert_eq!(s.in_flight_count(), 0);
    }
}
