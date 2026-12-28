//! Calendar task queue — Group 4b Phases 4b.2 + 4b.4.
//!
//! Calendar's lower-priority responsibilities (priority 4 = persist family's
//! calendar via mirrors; priority 5 = mirror other calendars' ticks) are
//! driven by a bounded `tokio::sync::mpsc` channel and a small worker pool.
//!
//! Phase 4b.2 introduced the `CalendarTask` enum and the worker spawning
//! plumbing. Phase 4b.4 wires the workers to a `MirrorDispatcher` trait so
//! they can make real RPC calls without coupling Calendar to Communerd's
//! transport stack. Communerd implements the trait; Calendar receives an
//! `Arc<dyn MirrorDispatcher>` via `start_task_queue_with_dispatcher`.

use std::sync::Arc;

use async_trait::async_trait;
use foretias_core::clock::{Clock, SystemClock};
use foretias_core::foretias::callbacks::PeerAddr;
use foretias_core::foretias::tick::ChrononRecord;
use foretias_core::foretias::types::Tbid;
use rand::Rng;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::attestation::{AttestationOutcome, AttestationScheduler};

/// Default size of the Calendar worker pool. Each worker is a long-lived
/// `tokio::spawn` future that pulls one task at a time from the channel.
pub const DEFAULT_WORKER_COUNT: usize = 4;

/// Discrete unit of low-priority Calendar work.
///
/// All variants are bounded operations: a worker picks one off the queue,
/// runs it to completion (with internal timeouts), and returns to listen
/// for the next task. Tasks must NEVER hold Calendar's internal locks
/// across `.await` — they take snapshots via short critical sections.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub enum CalendarTask {
    /// Chronon-level mutual attestation with a specific TBID.
    ///
    /// Requests a chronon-level attestation stamp exchange. The target TBID
    /// identifies the remote TimeFamily to attest with.
    DoChrononAttestation { target_tbid: String },

    /// Epoch-level mutual attestation with a specific TBID.
    ///
    /// Requests an epoch-level attestation stamp exchange. The target TBID
    /// identifies the remote TimeFamily to attest with.
    DoEpochAttestation { target_tbid: String },

    /// Look for a new mirror because mirror count is below the configured
    /// target. Phase 4b.4 will call `query_community` and then issue a
    /// `mirror_announce` RPC to candidate peers.
    FindNewMirror,

    /// Stream full local Chrononchain history to `mirror`. Triggered after
    /// a mirror enrolls. Phase 4b.4 will chunk records via
    /// `history_dump_chunk`.
    InitiateDump { mirror: PeerAddr },

    /// Subscribe to local TickObserver and push each new record to
    /// `mirror` via the existing `stream_tick` RPC. Triggered after
    /// `InitiateDump` completes.
    StartStream { mirror: PeerAddr },

    /// Periodic health probe via `mirror_health_check` RPC. After N=3
    /// consecutive failures, the worker enqueues `ExpireMirror`.
    ExploreMirror { mirror: PeerAddr },

    /// Remove `mirror` from the active mirror list. If the active count
    /// drops below the configured minimum, the worker enqueues
    /// `FindNewMirror`.
    ExpireMirror { mirror: PeerAddr },

    /// Verify that a remote TBID's calendar records (including external
    /// attestations) are healthy. Picks a random chronon range, fetches
    /// it via `get_calendar_slice`, and logs coverage / attestation
    /// presence.
    VerifyFbRecorded { target_tbid: String },
}

impl CalendarTask {
    /// Short stable name for logging and metrics.
    pub fn kind(&self) -> &'static str {
        match self {
            CalendarTask::DoChrononAttestation { .. } => "do_chronon_attestation",
            CalendarTask::DoEpochAttestation { .. } => "do_epoch_attestation",
            CalendarTask::FindNewMirror => "find_new_mirror",
            CalendarTask::InitiateDump { .. } => "initiate_dump",
            CalendarTask::StartStream { .. } => "start_stream",
            CalendarTask::ExploreMirror { .. } => "explore_mirror",
            CalendarTask::ExpireMirror { .. } => "expire_mirror",
            CalendarTask::VerifyFbRecorded { .. } => "verify_fb_recorded",
        }
    }
}

/// Sender half of the Calendar task channel. Cloneable and `Send`.
///
/// Calendar exposes this via `enqueue_task` and (in Phase 4b.4) Communerd's
/// PeerChangeCallback uses it to push `FindNewMirror` when the peer pool
/// shrinks.
pub type CalendarTaskSender = mpsc::UnboundedSender<CalendarTask>;

/// MirrorDispatcher — the narrow surface Calendar's task workers use to make
/// network calls. Communerd implements this; Calendar holds it as
/// `Arc<dyn MirrorDispatcher>` so the worker pool can stay decoupled from
/// the transport stack.
///
/// All methods are async and bounded — implementations apply per-call
/// timeouts. The trait intentionally only exposes the small set of
/// operations needed by the six `CalendarTask` variants.
#[async_trait]
pub trait MirrorDispatcher: Send + Sync {
    /// Snapshot the currently-known peer pool. Source of candidates for
    /// `FindNewMirror`. Cheap; safe to call frequently.
    async fn known_peers(&self) -> Vec<PeerAddr>;

    /// "I have TBID X, will you mirror?" — Source → Candidate.
    /// Returns Ok(true) if the candidate accepted, Ok(false) if declined.
    async fn mirror_announce(&self, peer: &PeerAddr, local_tbid_hex: &str) -> Result<bool, String>;

    /// Stream a chunk of locally-authoritative ChrononRecords to a mirror.
    /// Returns the number the mirror reports as accepted, or an error.
    async fn history_dump_chunk(
        &self,
        peer: &PeerAddr,
        local_tbid_hex: &str,
        records: Vec<ChrononRecord>,
    ) -> Result<u64, String>;

    /// Mark end-of-dump. Returns the mirror's reported tick_count.
    async fn history_dump_complete(
        &self,
        peer: &PeerAddr,
        local_tbid_hex: &str,
        total_records: u64,
    ) -> Result<u64, String>;

    /// Liveness probe. Returns Ok(tick_count) on success; Err on RPC failure.
    /// Drives `ExploreMirror`'s consecutive-failure counter.
    async fn mirror_health_check(
        &self,
        peer: &PeerAddr,
        local_tbid_hex: &str,
    ) -> Result<u64, String>;
}

/// State the worker pool keeps between tasks: which peers are active
/// mirrors, the local TBID being mirrored, and a small consecutive-failure
/// counter per mirror for the `ExploreMirror` task.
#[derive(Debug, Default)]
pub struct MirrorState {
    /// Hex TBID of the local TimeFamily being mirrored. Set by
    /// `Calendar::set_local_tbid` before the queue is useful.
    pub(crate) local_tbid_hex: parking_lot::RwLock<String>,
    /// Active mirrors that have accepted the relationship.
    pub(crate) mirrors: parking_lot::RwLock<std::collections::HashSet<String>>,
    /// Per-mirror consecutive failures from `mirror_health_check`. After
    /// `MAX_HEALTH_FAILURES`, the worker enqueues `ExpireMirror`.
    pub(crate) health_failures: parking_lot::RwLock<std::collections::HashMap<String, u32>>,
    /// Lower-bound mirror count target. Below this, `ExpireMirror` enqueues
    /// a fresh `FindNewMirror`.
    pub(crate) min_mirrors: parking_lot::RwLock<usize>,
    /// Upper-bound mirror count target. `FindNewMirror` stops when reached.
    pub(crate) target_mirrors: parking_lot::RwLock<usize>,
}

impl MirrorState {
    /// Read-only snapshot of the local TBID hex.
    pub fn local_tbid_hex(&self) -> String {
        self.local_tbid_hex.read().clone()
    }

    /// Read-only snapshot of the active mirror set.
    pub fn mirrors(&self) -> std::collections::HashSet<String> {
        self.mirrors.read().clone()
    }

    /// Read-only snapshot of per-mirror health failure counts.
    pub fn health_failures(&self) -> std::collections::HashMap<String, u32> {
        self.health_failures.read().clone()
    }

    /// Current minimum mirror count target.
    pub fn min_mirrors(&self) -> usize {
        *self.min_mirrors.read()
    }

    /// Current maximum mirror count target.
    pub fn target_mirrors(&self) -> usize {
        *self.target_mirrors.read()
    }
}

/// Threshold for `mirror_health_check` failures before a mirror is expired.
pub const MAX_HEALTH_FAILURES: u32 = 3;

/// Default mirror count target. Calendars can override via
/// `set_target_mirrors` after `start_task_queue_with_dispatcher`.
pub const DEFAULT_MIN_MIRRORS: usize = 1;
pub const DEFAULT_TARGET_MIRRORS: usize = 3;

/// Bounded chunk size for history dumps. Spec §3.3 target: 64 records or
/// 1 MB, whichever comes first. The current server-side per-connection cap
/// is `MAX_REQUEST_LINE_BYTES = 4096` (plaintext), which only fits a handful
/// of records. A follow-up will raise that cap (and the cipher cap) to
/// allow the spec-target 64-record chunks; for now we ship one record per
/// chunk so the dump correctly traverses the existing transport.
pub const DUMP_CHUNK_SIZE: usize = 1;

/// Internal handle returned by `spawn_workers` so callers can join the pool
/// during shutdown (currently unused — workers run for the lifetime of the
/// process; Phase 4b.6 wires graceful shutdown).
#[derive(Debug)]
pub struct WorkerPool {
    pub handles: Vec<tokio::task::JoinHandle<()>>,
}

/// Handles the mutual-attestation handlers need. Production wiring
/// (`TimeFamilyServer::start_daemon_arc`) always supplies both.
///
/// The handlers use `communerd` only to obtain a per-TBID
/// `CommunerdetteLine` (`line_for_tbid`); they never touch transports.
#[derive(Clone)]
pub struct AttestationHandles {
    pub communerd: Arc<crate::communerd::Communerd>,
    pub chronomatter: Arc<foretias_core::chronomatter::Chronomatter>,
}

/// Per-worker context: dispatcher, mirror state, and a self-reference to the
/// task sender so handlers can enqueue follow-up work.
///
/// `communerd` and `chronomatter` are optional: production wiring sets them
/// via the `TimeFamilyServer`; test/placeholder mode leaves them `None`.
#[derive(Clone)]
pub struct WorkerContext {
    pub(crate) dispatcher: Option<Arc<dyn MirrorDispatcher>>,
    pub(crate) mirror_state: Arc<MirrorState>,
    pub(crate) task_tx: CalendarTaskSender,
    pub(crate) calendar_lookup: Arc<parking_lot::RwLock<foretias_core::foretias::Calendar>>,
    /// Communerd reference — needed by `DoChrononAttestation` to obtain a
    /// `CommunerdetteLine` for a target TBID. `None` in placeholder mode.
    pub(crate) communerd: Option<Arc<crate::communerd::Communerd>>,
    /// Chronomatter reference — needed by `DoChrononAttestation` to produce
    /// an internal ForetisRecord (stamp-free, within trust boundary). `None` in
    /// placeholder mode.
    pub(crate) chronomatter: Option<Arc<foretias_core::chronomatter::Chronomatter>>,
    /// Calendar's Ed25519 signing key, shared via Arc from Calendar.
    /// Used by attestation handlers to sign stamp payloads.
    pub(crate) signing_key:
        Option<Arc<parking_lot::Mutex<Option<foretias_core::core::identity::PrivKeyHandle>>>>,
    /// Priority-3 attestation scheduler shared with Calendar; handlers report
    /// outcomes here so the in-flight slot is released.
    pub(crate) attestation: Arc<AttestationScheduler>,
    /// Source of the local receive time stamped onto recorded attestations.
    pub(crate) clock: Arc<dyn Clock>,
}

impl WorkerContext {
    pub fn dispatcher(&self) -> Option<&Arc<dyn MirrorDispatcher>> {
        self.dispatcher.as_ref()
    }

    pub fn mirror_state(&self) -> &Arc<MirrorState> {
        &self.mirror_state
    }

    pub fn task_tx(&self) -> &CalendarTaskSender {
        &self.task_tx
    }

    pub fn calendar_lookup(&self) -> &Arc<parking_lot::RwLock<foretias_core::foretias::Calendar>> {
        &self.calendar_lookup
    }

    pub fn communerd(&self) -> Option<&Arc<crate::communerd::Communerd>> {
        self.communerd.as_ref()
    }

    pub fn chronomatter(&self) -> Option<&Arc<foretias_core::chronomatter::Chronomatter>> {
        self.chronomatter.as_ref()
    }

    /// Sign data with Calendar's Ed25519 key. Returns `None` if the key is
    /// not available or signing fails.
    pub fn sign_with_calendar_key(&self, data: &[u8]) -> Option<Vec<u8>> {
        let signing_key = self.signing_key.as_ref()?;
        let guard = signing_key.lock();
        let key = guard.as_ref()?;
        match key.sign(data) {
            Ok(sig) => Some(sig.bytes.to_vec()),
            Err(e) => {
                warn!(error = %e, "calendar key signing failed");
                None
            }
        }
    }
}

/// Spawn `worker_count` worker tasks that pull from `rx`, dispatch via the
/// provided context (with optional MirrorDispatcher). The returned
/// `WorkerPool` owns the join handles so callers can shut down later.
pub fn spawn_workers(
    mut rx: mpsc::UnboundedReceiver<CalendarTask>,
    worker_count: usize,
    ctx: WorkerContext,
) -> WorkerPool {
    let rx = Arc::new(tokio::sync::Mutex::new(rx_take(&mut rx)));
    let mut handles = Vec::with_capacity(worker_count);
    for worker_id in 0..worker_count {
        let rx = Arc::clone(&rx);
        let ctx = ctx.clone();
        let handle = tokio::spawn(async move {
            loop {
                let task_opt = {
                    let mut guard = rx.lock().await;
                    guard.recv().await
                };
                let Some(task) = task_opt else {
                    debug!(worker_id, "calendar task channel closed; worker exiting");
                    break;
                };
                handle_task(worker_id, task, &ctx).await;
            }
        });
        handles.push(handle);
    }
    WorkerPool { handles }
}

/// Workaround helper: move the receiver out of its existing position.
fn rx_take(
    rx: &mut mpsc::UnboundedReceiver<CalendarTask>,
) -> mpsc::UnboundedReceiver<CalendarTask> {
    let (_placeholder_tx, placeholder_rx) = mpsc::unbounded_channel();
    std::mem::replace(rx, placeholder_rx)
}

/// Real dispatch — Phase 4b.4. Each variant has its own handler function
/// to keep this top-level dispatch readable.
async fn handle_task(worker_id: usize, task: CalendarTask, ctx: &WorkerContext) {
    debug!(
        worker_id,
        task_kind = task.kind(),
        "calendar worker dispatching task"
    );
    match task {
        CalendarTask::FindNewMirror => handle_find_new_mirror(worker_id, ctx).await,
        CalendarTask::InitiateDump { mirror } => handle_initiate_dump(worker_id, mirror, ctx).await,
        CalendarTask::StartStream { mirror } => {
            // Phase 4b.4c: subscribe to TickObserver and push via stream_tick.
            // Currently a structural stub — InitiateDump covers the initial
            // history transfer; ongoing streaming relies on Chronomatter's
            // existing stream_tick path which already runs on tick advance.
            debug!(worker_id, mirror = %mirror.json_rpc, "start_stream placeholder (Phase 4b.4c follow-up)");
        }
        CalendarTask::ExploreMirror { mirror } => {
            handle_explore_mirror(worker_id, mirror, ctx).await
        }
        CalendarTask::ExpireMirror { mirror } => handle_expire_mirror(worker_id, mirror, ctx).await,
        CalendarTask::DoChrononAttestation { target_tbid } => {
            handle_do_chronon_attestation(worker_id, &target_tbid, ctx).await
        }
        CalendarTask::DoEpochAttestation { target_tbid } => {
            handle_do_epoch_attestation(worker_id, &target_tbid, ctx).await
        }
        CalendarTask::VerifyFbRecorded { target_tbid } => {
            handle_verify_fb_recorded(worker_id, &target_tbid, ctx).await
        }
    }
}

/// Chronon-level mutual attestation with a specific TBID.
///
/// Full flow:
/// 1. Obtain a `CommunerdetteLine` for `target_tbid` via Communerd
/// 2. Fetch the target's latest chronon via `line.get_latest_chronon()`
/// 3. Internally stamp via Chronomatter (stamp-free, within trust boundary)
/// 4. Sign the ForetisRecord with Calendar's key
/// 5. Transmit the stamped content to the target via `line.stamp()`
/// 6. Verify attestation was recorded on the target (best-effort)
///
/// Gracefully degrades when Communerd or Chronomatter are not wired into the
/// `WorkerContext` (placeholder mode). Every run reports its outcome to the
/// attestation scheduler, which frees the target's in-flight slot.
async fn handle_do_chronon_attestation(worker_id: usize, target_tbid: &str, ctx: &WorkerContext) {
    let outcome = run_chronon_attestation(worker_id, target_tbid, ctx).await;
    let target = Tbid::from_hex(target_tbid).ok();
    ctx.attestation.finish(target.as_ref(), outcome);
}

async fn run_chronon_attestation(
    worker_id: usize,
    target_tbid: &str,
    ctx: &WorkerContext,
) -> AttestationOutcome {
    // ── Resource gate ────────────────────────────────────────────────────
    let Some(ref communerd) = ctx.communerd else {
        warn!(
            worker_id,
            target_tbid, "do_chronon_attestation: no Communerd in WorkerContext; skipping"
        );
        return AttestationOutcome::Failed;
    };
    let Some(ref chronomatter) = ctx.chronomatter else {
        warn!(
            worker_id,
            target_tbid, "do_chronon_attestation: no Chronomatter in WorkerContext; skipping"
        );
        return AttestationOutcome::Failed;
    };

    let tbid = match Tbid::from_hex(target_tbid) {
        Ok(t) => t,
        Err(e) => {
            warn!(
                worker_id,
                target_tbid, error = %e, "do_chronon_attestation: invalid target TBID hex"
            );
            return AttestationOutcome::Failed;
        }
    };

    // ── Step 2: Request target's latest chronon ──────────────────────────
    let line = communerd.line_for_tbid(tbid);
    let target_record = match line.get_latest_chronon().await {
        Ok(record) => record,
        Err(e) => {
            warn!(
                worker_id,
                target_tbid, error = %e, "do_chronon_attestation: get_latest_chronon failed"
            );
            return AttestationOutcome::Failed;
        }
    };
    let target_chronon = *target_record.inner().chronon_number();
    info!(
        worker_id,
        target_tbid, target_chronon, "do_chronon_attestation: fetched target's latest chronon"
    );

    // ── Steps 3-4: Stamp and sign ────────────────────────────────────────
    let Some((stamped, calendar_signature)) =
        stamp_and_sign_chronon_attestation(worker_id, target_tbid, ctx, chronomatter)
    else {
        return AttestationOutcome::Failed;
    };

    // ── Steps 5-6: Transmit and record the remote's gated stamp ──────────
    transmit_chronon_attestation(
        worker_id,
        target_tbid,
        &line,
        stamped,
        calendar_signature,
        ctx,
    )
    .await
}

fn stamp_and_sign_chronon_attestation(
    worker_id: usize,
    target_tbid: &str,
    ctx: &WorkerContext,
    chronomatter: &foretias_core::chronomatter::Chronomatter,
) -> Option<(
    foretias_core::foretias::tick::StampedForetis,
    foretias_core::foretias::types::SignatureBytes,
)> {
    let stamp_content = format!("chronon-attest-{target_tbid}");
    let stamped = chronomatter
        .stamp(
            stamp_content.into_bytes(),
            "chronon-attestation".to_string(),
        )
        .ok()
        .inspect(|s| {
            debug!(
                worker_id,
                target_tbid,
                local_chronon = *s.foretis().chronon_number(),
                "do_chronon_attestation: local ForetisRecord produced"
            )
        })?;

    let calendar_signature: foretias_core::foretias::types::SignatureBytes =
        sign_with_calendar_key(ctx, &stamped.foretis().sig_input_bytes())?.into();
    debug!(
        worker_id,
        target_tbid,
        sig_len = calendar_signature.len(),
        "do_chronon_attestation: calendar signature produced"
    );
    Some((stamped, calendar_signature))
}

async fn transmit_chronon_attestation(
    worker_id: usize,
    target_tbid: &str,
    line: &crate::communerd::CommunerdetteLine,
    stamped: foretias_core::foretias::tick::StampedForetis,
    _calendar_signature: foretias_core::foretias::types::SignatureBytes,
    ctx: &WorkerContext,
) -> AttestationOutcome {
    let foretis_bytes = stamped.foretis().sig_input_bytes();
    let local_stamp_chronon = *stamped.foretis().chronon_number();
    let echo = attestation_echo("attest", target_tbid, ctx.attestation.next_echo_seq());
    match line.stamp(foretis_bytes, echo).await {
        Ok(remote_foretis) => {
            info!(
                worker_id,
                target_tbid,
                remote_chronon = *remote_foretis.inner().chronon_number(),
                "do_chronon_attestation: mutual attestation complete"
            );
            record_chronon_attestation(
                worker_id,
                target_tbid,
                line,
                local_stamp_chronon,
                &remote_foretis,
                ctx,
            )
            .await
        }
        Err(e) => {
            warn!(
                worker_id,
                target_tbid, error = %e, "do_chronon_attestation: line.stamp() failed"
            );
            AttestationOutcome::Failed
        }
    }
}

/// Echo for an attestation stamp request: `{kind}-{target prefix}-{seq}`.
///
/// Under B1 many attestations share one local chronon, so the chronon number
/// alone (`attest-{chronon}`) no longer identifies an attempt (spec §8.2 item 6).
pub(crate) fn attestation_echo(kind: &str, target_tbid: &str, seq: u64) -> String {
    let prefix = target_tbid.get(..16).unwrap_or(target_tbid);
    format!("{kind}-{prefix}-{seq}")
}

/// The local chronon that holds attestation evidence: exactly the chronon of
/// the local stamp (spec §8.2 item 6). Under B1 that chronon's record exists
/// before the stamp is signed, so a missing record is an error, never a
/// reason to fall back to an earlier chronon (the D3 heuristic is retired).
///
/// # Errors
/// `NodeError::Internal` when the calendar holds no record for the chronon.
pub(crate) fn attestation_local_chronon(
    calendar: &foretias_core::foretias::Calendar,
    local_stamp_chronon: u64,
) -> Result<u64, foretias_core::error::NodeError> {
    calendar
        .tick_at(local_stamp_chronon)
        .map(|_| local_stamp_chronon)
        .ok_or_else(|| {
            foretias_core::error::NodeError::Internal(format!(
                "no local record for the attestation stamp's chronon {local_stamp_chronon}"
            ))
        })
}

/// Record the remote's gated stamp on the local stamp's exact chronon. The
/// remote's record for its stamp's chronon is fetched through the same
/// `CommunerdetteLine`, so both enter Calendar as `CleanAuthenticated`.
async fn record_chronon_attestation(
    worker_id: usize,
    target_tbid: &str,
    line: &crate::communerd::CommunerdetteLine,
    local_stamp_chronon: u64,
    remote_foretis: &foretias_core::foretias::clean_auth::CleanAuthenticated<
        foretias_core::foretias::tick::ForetisRecord,
    >,
    ctx: &WorkerContext,
) -> AttestationOutcome {
    let remote_chronon = *remote_foretis.inner().chronon_number();
    // A stamp made during chronon k is signed by pen k, whose public key is in
    // record k (`ForetisRecord::signing_chronon`). The calendar rejects the
    // pair unless the numbers match exactly.
    let attester_tick_number = remote_foretis.inner().signing_chronon();
    let attester_tick = match line.get_chronon(attester_tick_number).await {
        Ok(tick) => tick,
        Err(e) => {
            warn!(
                worker_id,
                target_tbid,
                remote_chronon,
                error = %e,
                "do_chronon_attestation: attester tick fetch failed; not recorded"
            );
            return AttestationOutcome::CompletedNotRecorded;
        }
    };
    let received_at_ns = ctx.clock.now_ns().unwrap_or_default();

    // Short critical section: never held across `.await`.
    let result = {
        let mut calendar = ctx.calendar_lookup.write();
        attestation_local_chronon(&calendar, local_stamp_chronon).and_then(|local_chronon| {
            calendar
                .record_external_attestation(
                    local_chronon,
                    remote_foretis,
                    &attester_tick,
                    received_at_ns,
                )
                .map(|()| local_chronon)
        })
    };
    match result {
        Ok(local_chronon) => {
            info!(
                worker_id,
                target_tbid,
                local_chronon,
                remote_chronon,
                "do_chronon_attestation: external attestation recorded"
            );
            AttestationOutcome::Recorded
        }
        Err(e) => {
            warn!(
                worker_id,
                target_tbid, error = %e, "do_chronon_attestation: recording failed"
            );
            AttestationOutcome::CompletedNotRecorded
        }
    }
}

/// Epoch-level mutual attestation with a specific TBID.
///
/// Full flow:
/// 1. Obtain a `CommunerdetteLine` for `target_tbid` via Communerd
/// 2. Fetch the target's latest epoch via `line.get_latest_chronon()`
/// 3. Internally stamp via Chronomatter (stamp-free, within trust boundary)
/// 4. Sign the ForetisRecord with Calendar's key
/// 5. Transmit the stamped content to the target via `line.stamp()`
///
/// Gracefully degrades when Communerd or Chronomatter are not wired into the
/// `WorkerContext` (placeholder mode).
async fn handle_do_epoch_attestation(worker_id: usize, target_tbid: &str, ctx: &WorkerContext) {
    // ── Resource gate ────────────────────────────────────────────────────
    let Some(ref communerd) = ctx.communerd else {
        warn!(
            worker_id,
            target_tbid, "do_epoch_attestation: no Communerd in WorkerContext; skipping"
        );
        return;
    };
    let Some(ref chronomatter) = ctx.chronomatter else {
        warn!(
            worker_id,
            target_tbid, "do_epoch_attestation: no Chronomatter in WorkerContext; skipping"
        );
        return;
    };

    let tbid = match Tbid::from_hex(target_tbid) {
        Ok(t) => t,
        Err(e) => {
            warn!(
                worker_id,
                target_tbid, error = %e, "do_epoch_attestation: invalid target TBID hex"
            );
            return;
        }
    };

    // ── Step 2: Fetch target's latest epoch ──────────────────────────────
    let line = communerd.line_for_tbid(tbid);
    let _target_chronon = match get_target_latest_epoch(worker_id, target_tbid, &line).await {
        Some(v) => v,
        None => return,
    };

    // ── Steps 3-4: Stamp and sign ────────────────────────────────────────
    let Some((stamped, calendar_signature)) =
        stamp_and_sign_epoch_attestation(worker_id, target_tbid, ctx, chronomatter)
    else {
        return;
    };

    // ── Step 5: Transmit ────────────────────────────────────────────────
    transmit_epoch_attestation(
        worker_id,
        target_tbid,
        &line,
        stamped,
        calendar_signature,
        ctx.attestation.next_echo_seq(),
    )
    .await;
}

async fn get_target_latest_epoch(
    worker_id: usize,
    target_tbid: &str,
    line: &crate::communerd::CommunerdetteLine,
) -> Option<u64> {
    let target_record = line
        .get_latest_chronon()
        .await
        .inspect_err(|e| {
            warn!(
                worker_id,
                target_tbid, error = %e, "do_epoch_attestation: latest chronon fetch failed"
            );
        })
        .ok()?;

    let target_chronon = *target_record.inner().chronon_number();
    info!(
        worker_id,
        target_tbid, target_chronon, "do_epoch_attestation: fetched target's latest epoch"
    );
    Some(target_chronon)
}

fn stamp_and_sign_epoch_attestation(
    worker_id: usize,
    target_tbid: &str,
    ctx: &WorkerContext,
    chronomatter: &foretias_core::chronomatter::Chronomatter,
) -> Option<(
    foretias_core::foretias::tick::StampedForetis,
    foretias_core::foretias::types::SignatureBytes,
)> {
    let stamp_content = format!("epoch-attest-{target_tbid}");
    let stamped = chronomatter
        .stamp(stamp_content.into_bytes(), "epoch-attestation".to_string())
        .ok()
        .inspect(|s| {
            debug!(
                worker_id,
                target_tbid,
                local_chronon = *s.foretis().chronon_number(),
                "do_epoch_attestation: local ForetisRecord produced"
            )
        })?;

    let calendar_signature: foretias_core::foretias::types::SignatureBytes =
        sign_with_calendar_key(ctx, &stamped.foretis().sig_input_bytes())?.into();
    debug!(
        worker_id,
        target_tbid,
        sig_len = calendar_signature.len(),
        "do_epoch_attestation: calendar signature produced"
    );
    Some((stamped, calendar_signature))
}

async fn transmit_epoch_attestation(
    worker_id: usize,
    target_tbid: &str,
    line: &crate::communerd::CommunerdetteLine,
    stamped: foretias_core::foretias::tick::StampedForetis,
    _calendar_signature: foretias_core::foretias::types::SignatureBytes,
    echo_seq: u64,
) {
    let foretis_bytes = stamped.foretis().sig_input_bytes();
    let echo = attestation_echo("epoch-attest", target_tbid, echo_seq);
    match line.stamp(foretis_bytes, echo).await {
        Ok(remote_foretis) => {
            info!(
                worker_id,
                target_tbid,
                remote_chronon = *remote_foretis.inner().chronon_number(),
                "do_epoch_attestation: mutual attestation complete"
            );
        }
        Err(e) => {
            warn!(
                worker_id,
                target_tbid, error = %e, "do_epoch_attestation: line.stamp() failed"
            );
        }
    }
}

fn sign_with_calendar_key(ctx: &WorkerContext, data: &[u8]) -> Option<Vec<u8>> {
    ctx.sign_with_calendar_key(data)
}

async fn handle_find_new_mirror(worker_id: usize, ctx: &WorkerContext) {
    let Some(dispatcher) = ctx.dispatcher.as_ref() else {
        debug!(worker_id, "find_new_mirror: no dispatcher wired; skipping");
        return;
    };
    let target = *ctx.mirror_state.target_mirrors.read();
    let current = ctx.mirror_state.mirrors.read().len();
    if current >= target {
        debug!(
            worker_id,
            current, target, "find_new_mirror: at target; skipping"
        );
        return;
    }

    let local_tbid = ctx.mirror_state.local_tbid_hex.read().clone();
    if local_tbid.is_empty() {
        warn!(
            worker_id,
            "find_new_mirror: local_tbid not set on Calendar; cannot announce"
        );
        return;
    }

    let candidates = dispatcher.known_peers().await;
    let already_mirroring = ctx.mirror_state.mirrors.read().clone();

    for peer in candidates {
        if already_mirroring.contains(&peer.json_rpc) {
            continue;
        }
        match dispatcher.mirror_announce(&peer, &local_tbid).await {
            Ok(true) => {
                info!(worker_id, peer = %peer.json_rpc, "mirror_announce accepted; enrolling and enqueueing InitiateDump");
                ctx.mirror_state
                    .mirrors
                    .write()
                    .insert(peer.json_rpc.clone());
                let _ = enqueue(
                    &ctx.task_tx,
                    CalendarTask::InitiateDump {
                        mirror: peer.clone(),
                    },
                );
                if ctx.mirror_state.mirrors.read().len() >= *ctx.mirror_state.target_mirrors.read()
                {
                    break;
                }
            }
            Ok(false) => {
                debug!(worker_id, peer = %peer.json_rpc, "mirror_announce declined; trying next");
            }
            Err(e) => {
                warn!(worker_id, peer = %peer.json_rpc, "mirror_announce failed: {e}");
            }
        }
    }
}

async fn handle_initiate_dump(worker_id: usize, mirror: PeerAddr, ctx: &WorkerContext) {
    let Some(dispatcher) = ctx.dispatcher.as_ref() else {
        debug!(worker_id, "initiate_dump: no dispatcher wired; skipping");
        return;
    };
    let local_tbid = ctx.mirror_state.local_tbid_hex.read().clone();
    if local_tbid.is_empty() {
        warn!(worker_id, mirror = %mirror.json_rpc, "initiate_dump: local_tbid not set");
        return;
    }

    // Snapshot the calendar — clone the records out of the read lock so we
    // don't hold the lock across the dispatcher's awaits.
    let records: Vec<ChrononRecord> = {
        let cal = ctx.calendar_lookup.read();
        cal.ticks().to_vec()
    };
    if records.is_empty() {
        debug!(worker_id, mirror = %mirror.json_rpc, "initiate_dump: no records to send");
        let _ = dispatcher
            .history_dump_complete(&mirror, &local_tbid, 0)
            .await;
        return;
    }

    let total = records.len();
    let mut sent: u64 = 0;
    for chunk in records.chunks(DUMP_CHUNK_SIZE) {
        match dispatcher
            .history_dump_chunk(&mirror, &local_tbid, chunk.to_vec())
            .await
        {
            Ok(accepted) => sent += accepted,
            Err(e) => {
                warn!(worker_id, mirror = %mirror.json_rpc, "history_dump_chunk failed: {e}; aborting dump");
                return;
            }
        }
    }
    match dispatcher
        .history_dump_complete(&mirror, &local_tbid, total as u64)
        .await
    {
        Ok(reported_count) => {
            info!(worker_id, mirror = %mirror.json_rpc, sent, reported_count, "initiate_dump complete; enqueueing StartStream");
            let _ = enqueue(
                &ctx.task_tx,
                CalendarTask::StartStream {
                    mirror: mirror.clone(),
                },
            );
        }
        Err(e) => {
            warn!(worker_id, mirror = %mirror.json_rpc, "history_dump_complete failed: {e}");
        }
    }
}

async fn handle_explore_mirror(worker_id: usize, mirror: PeerAddr, ctx: &WorkerContext) {
    let Some(dispatcher) = ctx.dispatcher.as_ref() else {
        debug!(worker_id, "explore_mirror: no dispatcher wired; skipping");
        return;
    };
    let local_tbid = ctx.mirror_state.local_tbid_hex.read().clone();
    if local_tbid.is_empty() {
        return;
    }
    match dispatcher.mirror_health_check(&mirror, &local_tbid).await {
        Ok(tick_count) => {
            debug!(worker_id, mirror = %mirror.json_rpc, tick_count, "mirror health ok");
            ctx.mirror_state
                .health_failures
                .write()
                .insert(mirror.json_rpc.clone(), 0);
        }
        Err(e) => {
            let failures = {
                let mut guard = ctx.mirror_state.health_failures.write();
                let entry = guard.entry(mirror.json_rpc.clone()).or_insert(0);
                *entry += 1;
                *entry
            };
            warn!(worker_id, mirror = %mirror.json_rpc, failures, "mirror_health_check failed: {e}");
            if failures >= MAX_HEALTH_FAILURES {
                info!(worker_id, mirror = %mirror.json_rpc, failures, "mirror exceeded MAX_HEALTH_FAILURES; expiring");
                let _ = enqueue(
                    &ctx.task_tx,
                    CalendarTask::ExpireMirror {
                        mirror: mirror.clone(),
                    },
                );
            }
        }
    }
}

async fn handle_expire_mirror(worker_id: usize, mirror: PeerAddr, ctx: &WorkerContext) {
    {
        let mut mirrors = ctx.mirror_state.mirrors.write();
        if !mirrors.remove(&mirror.json_rpc) {
            debug!(worker_id, mirror = %mirror.json_rpc, "expire_mirror: not active; noop");
            return;
        }
    }
    ctx.mirror_state
        .health_failures
        .write()
        .remove(&mirror.json_rpc);
    info!(worker_id, mirror = %mirror.json_rpc, "mirror expired");
    // If the active mirror count fell below min_mirrors, enqueue a fresh
    // FindNewMirror to refill the pool.
    let active = ctx.mirror_state.mirrors.read().len();
    let min = *ctx.mirror_state.min_mirrors.read();
    if active < min {
        debug!(
            worker_id,
            active, min, "active mirrors below min; enqueueing FindNewMirror"
        );
        let _ = enqueue(&ctx.task_tx, CalendarTask::FindNewMirror);
    }
}

/// Verify that a remote TBID's calendar records are healthy.
///
/// 1. Obtain a `CommunerdetteLine` for `target_tbid`
/// 2. Fetch the target's latest chronon to determine the available range
/// 3. Pick a random chronon range (chronon 1 to latest, capped at 100 records)
/// 4. Call `get_calendar_slice` (with attestations) for that range
/// 5. Log coverage results; warn if coverage is poor or attestations are missing
async fn handle_verify_fb_recorded(worker_id: usize, target_tbid: &str, ctx: &WorkerContext) {
    let Some(ref communerd) = ctx.communerd else {
        warn!(
            worker_id,
            target_tbid, "verify_fb_recorded: no Communerd in WorkerContext; skipping"
        );
        return;
    };

    let tbid = match Tbid::from_hex(target_tbid) {
        Ok(t) => t,
        Err(e) => {
            warn!(
                worker_id,
                target_tbid,
                error = %e,
                "verify_fb_recorded: invalid target TBID hex"
            );
            return;
        }
    };

    let line = communerd.line_for_tbid(tbid);

    let latest_chronon = match get_verify_latest_chronon(worker_id, target_tbid, &line).await {
        Some(v) => v,
        None => return,
    };

    let (start, count) = pick_verify_range(latest_chronon);
    log_verify_fetch(worker_id, target_tbid, latest_chronon, start, count);

    let records = match line.get_calendar_slice(start, count).await {
        Ok(r) => r,
        Err(e) => {
            warn!(
                worker_id,
                target_tbid, start, count, error = %e,
                "verify_fb_recorded: get_calendar_slice failed"
            );
            return;
        }
    };

    log_verify_coverage(worker_id, target_tbid, start, count, records);
}

async fn get_verify_latest_chronon(
    worker_id: usize,
    target_tbid: &str,
    line: &crate::communerd::CommunerdetteLine,
) -> Option<u64> {
    let record = line.get_latest_chronon().await.ok()?;
    let latest_chronon = *record.inner().chronon_number();
    if latest_chronon == 0 {
        info!(
            worker_id,
            target_tbid, "verify_fb_recorded: target has no ticks; nothing to verify"
        );
        return None;
    }
    Some(latest_chronon)
}

fn pick_verify_range(latest_chronon: u64) -> (u64, u64) {
    let max_records: u64 = 100;
    let start = if latest_chronon <= 1 {
        1
    } else {
        rand::thread_rng().gen_range(1..=latest_chronon)
    };
    let count = std::cmp::min(max_records, latest_chronon.saturating_sub(start) + 1);
    (start, count)
}

fn log_verify_fetch(
    worker_id: usize,
    target_tbid: &str,
    latest_chronon: u64,
    start: u64,
    count: u64,
) {
    info!(
        worker_id,
        target_tbid,
        latest_chronon,
        start,
        count,
        "verify_fb_recorded: fetching chronon range from target"
    );
}

fn log_verify_coverage(
    worker_id: usize,
    target_tbid: &str,
    start: u64,
    count: u64,
    records: Vec<foretias_core::foretias::clean_auth::CleanAuthenticated<ChrononRecord>>,
) {
    let requested = count;
    let returned = records.len() as u64;
    let coverage_ratio = if requested > 0 {
        returned as f64 / requested as f64
    } else {
        1.0
    };

    let records_with_attestations = records
        .iter()
        .filter(|r| !r.inner().external_attestations().is_empty())
        .count();

    info!(
        worker_id,
        target_tbid,
        start,
        requested,
        returned,
        coverage_ratio,
        records_with_attestations,
        "verify_fb_recorded: coverage results"
    );

    if coverage_ratio < 0.5 {
        warn!(
            worker_id,
            target_tbid,
            start,
            requested,
            returned,
            coverage_ratio,
            "verify_fb_recorded: poor coverage (< 50%)"
        );
    }

    if returned > 0 && records_with_attestations == 0 {
        warn!(
            worker_id,
            target_tbid, start, returned, "verify_fb_recorded: no attestations in returned records"
        );
    }
}

/// Convenience: build the channel + spawn the default-sized worker pool with
/// no dispatcher (placeholder mode — used by Phase 4b.2 tests that don't
/// exercise the network path).
pub fn start_default_pool(
    calendar_lookup: Arc<parking_lot::RwLock<foretias_core::foretias::Calendar>>,
    signing_key: Option<
        Arc<parking_lot::Mutex<Option<foretias_core::core::identity::PrivKeyHandle>>>,
    >,
) -> (CalendarTaskSender, WorkerPool, Arc<MirrorState>) {
    start_pool(
        calendar_lookup,
        None,
        None,
        Arc::new(AttestationScheduler::default()),
        signing_key,
    )
}

/// Full-context pool constructor. Production callers (e.g. `TimeFamilyServer`)
/// pass a dispatcher and [`AttestationHandles`] so task handlers can reach
/// P2P (via `CommunerdetteLine`) and internal stamping. Test/placeholder
/// callers pass `None`. `attestation` is shared with Calendar's clock-driven
/// scheduler so handler completions release in-flight slots.
pub fn start_pool(
    calendar_lookup: Arc<parking_lot::RwLock<foretias_core::foretias::Calendar>>,
    dispatcher: Option<Arc<dyn MirrorDispatcher>>,
    handles: Option<AttestationHandles>,
    attestation: Arc<AttestationScheduler>,
    signing_key: Option<
        Arc<parking_lot::Mutex<Option<foretias_core::core::identity::PrivKeyHandle>>>,
    >,
) -> (CalendarTaskSender, WorkerPool, Arc<MirrorState>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let mirror_state = Arc::new(MirrorState::default());
    *mirror_state.min_mirrors.write() = DEFAULT_MIN_MIRRORS;
    *mirror_state.target_mirrors.write() = DEFAULT_TARGET_MIRRORS;
    let (communerd, chronomatter) = match handles {
        Some(AttestationHandles {
            communerd,
            chronomatter,
        }) => (Some(communerd), Some(chronomatter)),
        None => (None, None),
    };
    let ctx = WorkerContext {
        dispatcher,
        mirror_state: Arc::clone(&mirror_state),
        task_tx: tx.clone(),
        calendar_lookup,
        communerd,
        chronomatter,
        signing_key,
        attestation,
        clock: Arc::new(SystemClock),
    };
    let pool = spawn_workers(rx, DEFAULT_WORKER_COUNT, ctx);
    (tx, pool, mirror_state)
}

/// Convenience: enqueue a task. Returns Err if the receiver has been dropped
/// (which only happens after Calendar shutdown).
#[must_use = "enqueuing a task may fail if the channel is closed; the error must be handled"]
pub fn enqueue(sender: &CalendarTaskSender, task: CalendarTask) -> Result<(), CalendarTask> {
    sender.send(task).map_err(|e| {
        warn!("calendar task channel closed; cannot enqueue {:?}", e.0);
        e.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_task_kind_is_stable_for_each_variant() {
        assert_eq!(
            CalendarTask::DoChrononAttestation {
                target_tbid: "abc123".into()
            }
            .kind(),
            "do_chronon_attestation"
        );
        assert_eq!(
            CalendarTask::DoEpochAttestation {
                target_tbid: "abc123".into()
            }
            .kind(),
            "do_epoch_attestation"
        );
        assert_eq!(CalendarTask::FindNewMirror.kind(), "find_new_mirror");
        assert_eq!(
            CalendarTask::InitiateDump {
                mirror: PeerAddr {
                    json_rpc: "x".into()
                }
            }
            .kind(),
            "initiate_dump"
        );
        assert_eq!(
            CalendarTask::StartStream {
                mirror: PeerAddr {
                    json_rpc: "x".into()
                }
            }
            .kind(),
            "start_stream"
        );
        assert_eq!(
            CalendarTask::ExploreMirror {
                mirror: PeerAddr {
                    json_rpc: "x".into()
                }
            }
            .kind(),
            "explore_mirror"
        );
        assert_eq!(
            CalendarTask::ExpireMirror {
                mirror: PeerAddr {
                    json_rpc: "x".into()
                }
            }
            .kind(),
            "expire_mirror"
        );
        assert_eq!(
            CalendarTask::VerifyFbRecorded {
                target_tbid: "abc123".into()
            }
            .kind(),
            "verify_fb_recorded"
        );
    }

    #[tokio::test]
    async fn workers_drain_enqueued_tasks() {
        use foretias_core::foretias::types::Tbid;
        let cal = Arc::new(parking_lot::RwLock::new(
            foretias_core::foretias::Calendar::new(Tbid::default(), "queue-test"),
        ));
        let (tx, _pool, _state) = start_default_pool(cal, None);
        for i in 0..5 {
            enqueue(
                &tx,
                CalendarTask::DoChrononAttestation {
                    target_tbid: format!("tbid-{i}"),
                },
            )
            .expect("enqueue");
            enqueue(
                &tx,
                CalendarTask::DoEpochAttestation {
                    target_tbid: format!("tbid-{i}"),
                },
            )
            .expect("enqueue");
        }
        // Give workers a moment to drain.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        // No assertion on side-effects — workers run the real Phase 4b.4
        // handlers but in placeholder mode (no dispatcher), so all variants
        // are processed without panic or deadlock.
    }

    #[tokio::test]
    async fn enqueue_after_channel_close_returns_err() {
        let (tx, rx) = mpsc::unbounded_channel::<CalendarTask>();
        drop(rx);
        let result = enqueue(&tx, CalendarTask::FindNewMirror);
        assert!(result.is_err(), "enqueue must surface the closed channel");
    }
}

#[cfg(test)]
mod b1_attestation_tests {
    use super::*;
    use foretias_core::chronomatter::Chronomatter;
    use foretias_core::foretias::callbacks::TickObserver;
    use foretias_core::foretias::types::TickNumber;
    use foretias_core::foretias::Calendar as CoreCalendar;

    struct Append(Arc<parking_lot::RwLock<CoreCalendar>>);
    impl TickObserver for Append {
        fn on_tick_advance(&self, _: TickNumber, _: &[u8], record: &ChrononRecord) {
            self.0.write().append(record.clone()).expect("append");
        }
    }

    /// Spec §8.2 item 6: evidence goes on the exact local chronon of the
    /// local stamp. A stamp's chronon always has a record under B1, so there
    /// is no fallback to an earlier chronon (the D3 heuristic is retired).
    #[test]
    fn attestation_evidence_lands_on_the_exact_local_chronon() {
        let cal = Arc::new(parking_lot::RwLock::new(CoreCalendar::new(
            Tbid::from_raw([0u8; 96]),
            "",
        )));
        let crypto: Arc<dyn foretias_core::crypto_server::CryptoServer> = Arc::from(
            foretias_core::crypto_server::new_software(
                foretias_core::crypto_server::ForetiasCurve::Ed25519,
            )
            .expect("crypto"),
        );
        let cm = Chronomatter::new(1_000_000_000, Arc::new(Append(Arc::clone(&cal))), crypto)
            .expect("chronomatter");
        cm.daemon_tick().expect("tick 1");
        cm.daemon_tick().expect("tick 2");
        let stamped = cm.stamp(b"attest".to_vec(), "e".into()).expect("stamp");
        cm.daemon_tick().expect("tick 3");
        let k = *stamped.foretis().chronon_number();
        assert_eq!(k, 2);
        assert_eq!(attestation_local_chronon(&cal.read(), k).expect("exact"), 2);
        assert!(
            attestation_local_chronon(&cal.read(), 5).is_err(),
            "no record for the stamp's chronon: refuse, never fall back to an earlier one"
        );
    }

    /// Spec §8.2 item 6: `attest-{chronon}` is no longer unique once many
    /// attestations share a chronon; the echo names the target and a counter.
    #[test]
    fn attestation_echo_is_unique_per_attempt_and_names_the_target() {
        let t1 = "ab".repeat(96);
        let t2 = "cd".repeat(96);
        let a = attestation_echo("attest", &t1, 1);
        let b = attestation_echo("attest", &t1, 2);
        let c = attestation_echo("attest", &t2, 1);
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with("attest-abababababababab-"), "{a}");
        assert!(attestation_echo("epoch-attest", &t1, 1).starts_with("epoch-attest-abab"));
    }
}
