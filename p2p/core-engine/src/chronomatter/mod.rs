//! Chronomatter — autonomous ticking, stamping, and verification.
//!
//! Chronomatter (*Chronos fidelis authenticus*) is a time being with its own TBID.
//! It owns autonomous tick timer, per-tick keypair generation, stamping, and verification.
//! Calendar receives tick notifications via `TickObserver` callback.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};

use crate::clock::Clock;
use crate::core::identity::PrivKeyHandle;
use crate::crypto_server::CryptoServer;
use crate::error::NodeError;
use crate::foretias::callbacks::{MutualAttestObserver, TickObserver};
use crate::foretias::tick::genesis_tbid_blob;
use crate::foretias::tick::CalendarLookup;
use crate::foretias::tick::StampedForetis;
use crate::foretias::types::{Tbid, TbidSecret, TickNumber};
use crate::foretias::{
    auto_attestation_blob_with_count, auto_attestation_blob_with_genesis, ChrononRecord,
    ForetisRecord,
};

struct TickKeyPair {
    pub_key: [u8; 32],
    priv_key: PrivKeyHandle,
}

pub struct Chronomatter {
    tbid: Tbid,
    /// Dual-key TBID secret — used for genesis tick signing and Ed25519 tick key derivation.
    tbid_secret: Option<TbidSecret>,
    tbn: String,
    current_tick: AtomicU64,
    keypairs: RwLock<Vec<TickKeyPair>>,
    crypto: Arc<dyn CryptoServer>,
    clock: Arc<dyn Clock>,
    tick_observer: Arc<dyn TickObserver>,
    mutual_attest_observer: Option<Arc<dyn MutualAttestObserver>>,
    chronon_ns: u64,
    daemon_handle: Mutex<Option<JoinHandle<()>>>,
    is_dormant: AtomicBool,
    /// Per-tick stamp counter — counts user-initiated stamps since last tick advance.
    /// Does not include auto-attestation itself, but may include mutual attestations.
    chronon_stamp_count: AtomicU64,
    /// Serializes chronon production (stamp and daemon tick). Each produced
    /// chronon takes the next number, generates its key, signs with the
    /// current/previous keys by relative index and emits its record; without
    /// this, a racing stamp and tick interleave those steps, so records reach
    /// the observer out of order (and are dropped by the Calendar) or are signed
    /// with another chronon's key.
    production: Mutex<()>,
}

/// Result of building an auto-attestation: (signature, slow_signature, nonce, stamp_count).
type AutoAttestationResult = (Vec<u8>, Vec<u8>, [u8; 16], u64);

/// Genesis attestation parts: (forward, backward, nonce, stamps, tb_version).
type GenesisAttestationParts = (Vec<u8>, Vec<u8>, [u8; 16], u64, u32);

impl Chronomatter {
    pub fn new(
        chronon_ns: u64,
        tick_observer: Arc<dyn TickObserver>,
        crypto: Arc<dyn CryptoServer>,
    ) -> Result<Self, NodeError> {
        let (tbid, tbid_secret) = TbidSecret::generate().map_err(NodeError::Crypto)?;
        let tbn = format!("tf-{}", &tbid.to_hex()[..16]);

        Ok(Self {
            tbid,
            tbid_secret: Some(tbid_secret),
            tbn,
            current_tick: AtomicU64::new(0),
            keypairs: RwLock::new(Vec::new()),
            crypto,
            clock: Arc::new(crate::clock::SystemClock),
            tick_observer,
            mutual_attest_observer: None,
            chronon_ns,
            daemon_handle: Mutex::new(None),
            is_dormant: AtomicBool::new(false),
            chronon_stamp_count: AtomicU64::new(0),
            production: Mutex::new(()),
        })
    }

    /// Create from a persisted calendar (dormant, verify-only mode).
    ///
    /// The calendar is loaded for verification, but this Chronomatter
    /// gets its own unique TBID — a dormant time being never reuses
    /// the original TBID from the loaded calendar.
    pub fn from_calendar(
        path: &str,
        crypto: Arc<dyn CryptoServer>,
        tick_observer: Arc<dyn TickObserver>,
    ) -> Result<Self, NodeError> {
        use crate::foretias::Calendar;
        let calendar_data = Calendar::load(path)?;
        let latest_tick = CalendarLookup::latest(&calendar_data).unwrap_or(0);

        // Dormant (verify-only) mode serves the loaded calendar, so it speaks
        // for that calendar's TBID/TBN; it holds no TBID signing key.
        let tbid = *calendar_data.tbid();
        let tbn = calendar_data.tbn().to_string();

        Ok(Self {
            tbid,
            tbid_secret: None,
            tbn,
            current_tick: AtomicU64::new(latest_tick),
            keypairs: RwLock::new(Vec::new()),
            crypto,
            clock: Arc::new(crate::clock::SystemClock),
            tick_observer,
            mutual_attest_observer: None,
            chronon_ns: 0,
            daemon_handle: Mutex::new(None),
            is_dormant: AtomicBool::new(true),
            chronon_stamp_count: AtomicU64::new(0),
            production: Mutex::new(()),
        })
    }

    pub fn is_dormant(&self) -> bool {
        self.is_dormant.load(SeqCst)
    }

    /// Whether this Chronomatter holds its TBID signing key.
    ///
    /// False for a Chronomatter loaded from a persisted calendar (dormant,
    /// verify-only): it can verify but never sign as its TBID.
    pub fn has_tbid_signing_key(&self) -> bool {
        self.tbid_secret.is_some()
    }

    pub fn set_dormant(&self, dormant: bool) {
        self.is_dormant.store(dormant, SeqCst);
    }

    pub fn crypto_server(&self) -> Arc<dyn CryptoServer> {
        Arc::clone(&self.crypto)
    }

    pub fn tbid(&self) -> Tbid {
        self.tbid
    }

    pub fn tbn(&self) -> &str {
        &self.tbn
    }

    pub fn current_tick(&self) -> u64 {
        self.current_tick.load(SeqCst)
    }

    /// Return the chronon interval in nanoseconds.
    pub fn chronon_ns(&self) -> u64 {
        self.chronon_ns
    }

    /// Sign a message with this TBID's secret key (Ed25519 + SLH-DSA combined).
    ///
    /// Returns Ed25519_SIG(64) ‖ SLH-DSA_SIG(49856) = 49920 bytes.
    /// Used by channel-binding and authenticated-ping handlers to prove TBID ownership.
    /// // SIGN(local-tbid, fast-key+slow-key)
    pub fn sign_tbid_message(
        &self,
        msg: &[u8],
    ) -> Result<crate::foretias::types::SignatureBytes, crate::error::NodeError> {
        self.tbid_secret
            .as_ref()
            .ok_or(crate::error::NodeError::Crypto(
                crate::error::CryptoError::BadInput("no TBID signing key"),
            ))?
            .sign(msg)
            .map_err(crate::error::NodeError::Crypto)
    }

    /// Return the public key of the most recently generated tick keypair, if any.
    pub fn latest_public_key(&self) -> Option<[u8; 32]> {
        self.keypairs.read().last().map(|kp| kp.pub_key)
    }

    /// Set the mutual-attestation observer (for metrics).
    pub fn set_mutual_attest_observer(&mut self, observer: Arc<dyn MutualAttestObserver>) {
        self.mutual_attest_observer = Some(observer);
    }

    fn generate_and_store_keypair(&self) -> Result<(), NodeError> {
        let handle = PrivKeyHandle::generate().map_err(NodeError::Crypto)?;
        let pub_key = handle.public_key().map_err(NodeError::Crypto)?;
        let kp = TickKeyPair {
            pub_key,
            priv_key: handle,
        };
        let mut keypairs = self.keypairs.write();
        keypairs.push(kp);
        // REQ-Z4.3: retain only current + previous; evict older.
        while keypairs.len() > 2 {
            let _ = keypairs.remove(0);
        }
        Ok(())
    }

    fn sign_with_keypair(&self, relative_idx: usize, msg: &[u8]) -> Result<Vec<u8>, NodeError> {
        let keypairs = self.keypairs.read();
        let len = keypairs.len();
        let idx = len.checked_sub(relative_idx + 1).ok_or_else(|| {
            NodeError::Internal(format!(
                "keypair relative index {} out of range (len={})",
                relative_idx, len
            ))
        })?;
        let kp = keypairs
            .get(idx)
            .ok_or_else(|| NodeError::Internal(format!("keypair index {idx} out of range")))?;
        let sig = kp.priv_key.sign(msg).map_err(NodeError::Crypto)?;
        Ok(sig.bytes.to_vec())
    }

    /// Public keys of the pens this Chronomatter can still sign with.
    #[cfg(test)]
    fn retained_pen_public_keys(&self) -> Vec<[u8; 32]> {
        self.keypairs.read().iter().map(|kp| kp.pub_key).collect()
    }

    fn keypair_pub(&self, relative_idx: usize) -> Option<[u8; 32]> {
        let keypairs = self.keypairs.read();
        let len = keypairs.len();
        let idx = len.checked_sub(relative_idx + 1)?;
        keypairs.get(idx).map(|kp| kp.pub_key)
    }

    fn build_auto_attestation(
        &self,
        tick: u64,
        new_pub: [u8; 32],
    ) -> Result<AutoAttestationResult, NodeError> {
        let tbid_str = self.tbid.to_hex();
        let stamps = self.chronon_stamp_count.swap(0, SeqCst);

        if tick == 1 {
            let (attest_blob, nonce) = auto_attestation_blob_with_count(
                &tbid_str, tick, &new_pub, tick, &new_pub, stamps,
            )?;
            let sig = self.sign_with_keypair(0, &attest_blob)?;
            Ok((sig.clone(), sig, nonce, stamps))
        } else {
            let prev_pub = self
                .keypair_pub(1)
                .ok_or_else(|| NodeError::Internal("missing previous keypair".into()))?;

            let (attest_blob, nonce) = auto_attestation_blob_with_count(
                &tbid_str,
                tick - 1,
                &prev_pub,
                tick,
                &new_pub,
                stamps,
            )?;
            let forward_sig = self.sign_with_keypair(1, &attest_blob)?;
            let backward_sig = self.sign_with_keypair(0, &attest_blob)?;
            Ok((forward_sig, backward_sig, nonce, stamps))
        }
    }

    fn build_tick_record(&self, tick: u64, new_pub: [u8; 32]) -> Result<ChrononRecord, NodeError> {
        if tick == 1 {
            self.build_genesis_tick_record(tick, new_pub)
        } else {
            self.build_regular_tick_record(tick, new_pub)
        }
    }

    /// Build a genesis tick record (tick == 1) with optional PQC signing.
    fn build_genesis_tick_record(
        &self,
        tick: u64,
        new_pub: [u8; 32],
    ) -> Result<ChrononRecord, NodeError> {
        let alg = self.crypto.signature_algorithm().to_id_string().to_string();

        if let Some(ref obs) = self.mutual_attest_observer {
            obs.on_mutual_attest_sent();
        }

        let (forward_foretis, backward_foretis, aa_nonce, stamps, tb_version) =
            if let Some(secret) = &self.tbid_secret {
                self.build_genesis_with_pqc(tick, new_pub, secret)?
            } else {
                warn!("no TBID secret available for genesis tick signing");
                self.build_genesis_without_pqc(tick, new_pub)?
            };

        if let Some(ref obs) = self.mutual_attest_observer {
            obs.on_mutual_attest_ok();
        }

        ChrononRecord::builder()
            .chronon_number(tick)
            .public_key(new_pub.to_vec().into())
            .signature_algorithm(alg)
            .forward_foretis(forward_foretis.into())
            .backward_foretis(backward_foretis.into())
            .aa_nonce(aa_nonce.into())
            .chronon_stamp_count(stamps)
            .tb_version(tb_version)
            .tbid(self.tbid)
            .build()
    }

    /// Build genesis auto-attestation with PQC genesis signature.
    fn build_genesis_with_pqc(
        &self,
        tick: u64,
        new_pub: [u8; 32],
        secret: &TbidSecret,
    ) -> Result<GenesisAttestationParts, NodeError> {
        let genesis_blob = genesis_tbid_blob(&self.tbid, tick, &new_pub);
        let genesis_sig = secret.sign(&genesis_blob).map_err(NodeError::Crypto)?;
        info!(
            genesis_blob_len = genesis_blob.len(),
            sig_len = genesis_sig.len(),
            "signed genesis tick"
        );

        let stamps_count = self.chronon_stamp_count.swap(0, SeqCst);
        let tbid_str = self.tbid.to_hex();
        let (attest_blob, nonce) = auto_attestation_blob_with_genesis(
            &tbid_str,
            tick,
            &new_pub,
            &genesis_sig,
            stamps_count,
        )?;

        let ed_sig = self.sign_with_keypair(0, &attest_blob)?;

        let mut forward = Vec::with_capacity(ed_sig.len() + genesis_sig.len());
        forward.extend_from_slice(&ed_sig);
        forward.extend_from_slice(&genesis_sig);
        let mut backward = Vec::with_capacity(ed_sig.len() + genesis_sig.len());
        backward.extend_from_slice(&ed_sig);
        backward.extend_from_slice(&genesis_sig);

        Ok((forward, backward, nonce, stamps_count, 1u32))
    }

    /// Build genesis auto-attestation without PQC (tb_version = 0).
    fn build_genesis_without_pqc(
        &self,
        tick: u64,
        new_pub: [u8; 32],
    ) -> Result<GenesisAttestationParts, NodeError> {
        let result = self.build_auto_attestation(tick, new_pub);
        if let Some(ref obs) = self.mutual_attest_observer {
            match &result {
                Ok(_) => obs.on_mutual_attest_ok(),
                Err(_) => obs.on_mutual_attest_failed(),
            }
        }
        let (fwd, bwd, nonce, stamps_count) = result?;
        Ok((fwd, bwd, nonce, stamps_count, 0u32))
    }

    /// Build a regular tick record (tick > 1) using auto-attestation.
    fn build_regular_tick_record(
        &self,
        tick: u64,
        new_pub: [u8; 32],
    ) -> Result<ChrononRecord, NodeError> {
        let alg = self.crypto.signature_algorithm().to_id_string().to_string();

        if let Some(ref obs) = self.mutual_attest_observer {
            obs.on_mutual_attest_sent();
        }

        let result = self.build_auto_attestation(tick, new_pub);
        if let Some(ref obs) = self.mutual_attest_observer {
            match &result {
                Ok(_) => obs.on_mutual_attest_ok(),
                Err(_) => obs.on_mutual_attest_failed(),
            }
        }
        let (forward_foretis, backward_foretis, aa_nonce, stamps) = result?;

        ChrononRecord::builder()
            .chronon_number(tick)
            .public_key(new_pub.to_vec().into())
            .signature_algorithm(alg)
            .forward_foretis(forward_foretis.into())
            .backward_foretis(backward_foretis.into())
            .aa_nonce(aa_nonce.into())
            .chronon_stamp_count(stamps)
            .tb_version(0u32)
            .tbid(self.tbid)
            .build()
    }

    fn notify_observer(&self, tick: u64, pk: &[u8; 32], record: &ChrononRecord) {
        self.tick_observer
            .on_tick_advance(TickNumber(tick), pk, record);
    }

    // ── Stamp ────────────────────────────────────────────────────────────────

    #[must_use = "stamping may fail (e.g. dormant mode, crypto error); the error must be handled"]
    pub fn stamp(&self, content: Vec<u8>, echo: String) -> Result<StampedForetis, NodeError> {
        if self.is_dormant.load(SeqCst) {
            return Err(NodeError::Internal(
                "Cannot stamp: Chronomatter is in verify-only mode".into(),
            ));
        }

        let _producing = self.production.lock();
        let tick = self.current_tick.fetch_add(1, SeqCst) + 1;

        // Increment stamp counter — this count is included in the auto-attestation blob
        self.chronon_stamp_count.fetch_add(1, SeqCst);

        self.create_foretis(tick, content, echo)
    }

    fn create_foretis(
        &self,
        tick: u64,
        content: Vec<u8>,
        echo: String,
    ) -> Result<StampedForetis, NodeError> {
        use crate::foretias::tick::StampedForetis;

        let tbid = self.tbid;
        let tbn = self.tbn.clone();

        self.generate_and_store_keypair()?;
        let new_pub = self
            .keypair_pub(0)
            .ok_or_else(|| NodeError::Internal("keypair not found after generation".into()))?;

        let content_hash = self.crypto.sha256(&content)?;

        let now_ns = self
            .clock
            .now_ns()
            .map_err(|e| NodeError::Internal(format!("clock error: {e}")))?;
        let time_being_reference_time = format!("UE+{now_ns}ns");

        // V2: ForetisRecord payload is signature-free
        let foretis = ForetisRecord {
            chronon_number: tick,
            content_hash: content_hash.bytes.into(),
            tbid,
            echo,
            tbn,
            time_being_reference_time,
        };

        // V2: sign postcard canonical bytes with the per-tick keypair
        let sig_input = postcard::to_allocvec(&foretis)
            .map_err(|e| NodeError::Internal(format!("postcard serialize error: {e}")))?;

        let signature_bytes = self.sign_with_keypair(0, &sig_input)?;
        let sig_alg = self.crypto.signature_algorithm().to_id_string().to_string();

        let record = self.build_tick_record(tick, new_pub)?;
        self.notify_observer(tick, &new_pub, &record);

        Ok(StampedForetis {
            foretis,
            signature_bytes,
            signature_algorithm: sig_alg,
        })
    }

    // ── Verify ───────────────────────────────────────────────────────────────

    pub fn verify(
        &self,
        foretis: &ForetisRecord,
        signature: &[u8],
        signature_algorithm: &str,
        content: &[u8],
        calendar: &dyn CalendarLookup,
    ) -> Result<bool, NodeError> {
        crate::foretias::tick::verify(
            self.crypto.as_ref(),
            foretis,
            signature,
            signature_algorithm,
            content,
            calendar,
        )
    }

    /// Verify an unprocessed ForetisRecord against the local calendar.
    ///
    /// Accepts `UnverifiedSignatureEnvelope<ForetisRecord>` (parsed, not trusted) and returns
    /// `CleanAuthenticated<ForetisRecord>` (authenticated + cleansed) on success.
    /// The calendar record for the matching chronon must exist and be trusted
    /// by construction (locally produced or previously verified).
    pub fn verify_unprocessed(
        &self,
        unprocessed: crate::foretias::clean_auth::UnverifiedSignatureEnvelope<
            crate::foretias::tick::ForetisRecord,
        >,
        content: &[u8],
        calendar: &dyn CalendarLookup,
    ) -> Result<
        crate::foretias::clean_auth::CleanAuthenticated<crate::foretias::tick::ForetisRecord>,
        NodeError,
    > {
        // Look up the calendar record for this chronon
        let records = calendar
            .get(unprocessed.inner().chronon_number, 1)
            .map_err(|e| NodeError::Internal(format!("calendar lookup failed: {e}")))?;
        let rec = records.first().ok_or_else(|| {
            NodeError::Internal(format!(
                "chronon {} not found in calendar for verification",
                unprocessed.inner().chronon_number
            ))
        })?;

        // Wrap the calendar record as CleanAuthenticated (trusted by construction)
        let clean_rec =
            crate::foretias::clean_auth::CleanAuthenticated::<ChrononRecord>::from_trusted(
                rec.clone(),
            );

        // Verify and authenticate
        unprocessed
            .into_clean_authenticated(self.crypto.as_ref(), content, &clean_rec)
            .map_err(|e| NodeError::Internal(format!("verification failed: {e}")))
    }

    // ── Daemon Tick Loop ────────────────────────────────────────────────────

    pub fn start_daemon(self: &Arc<Self>) {
        if self.chronon_ns == 0 {
            warn!("chronon_ns is 0, daemon will not start");
            return;
        }

        let chronon_ms = self.chronon_ns / 1_000_000;
        let duration =
            tokio::time::Duration::from_millis(if chronon_ms > 0 { chronon_ms } else { 1 });
        let this = Arc::clone(self);

        let tbid = this.tbid();
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(duration);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            loop {
                interval.tick().await;
                let tick_before = this.current_tick.load(SeqCst);
                debug!(tbid = %tbid.to_hex(), tick = tick_before, "chronomatter: heartbeat");
                if let Err(e) = this.daemon_tick() {
                    error!(tbid = %tbid.to_hex(), "chronomatter: daemon tick failed: {}", e);
                }
            }
        });

        let mut daemon = self.daemon_handle.lock();
        *daemon = Some(handle);
        info!(tbid = %self.tbid.to_hex(), component = "chronomatter", "chronomatter daemon started with chronon interval: {} ms", chronon_ms);
    }

    pub fn stop_daemon(&self) {
        let mut daemon = self.daemon_handle.lock();
        if let Some(handle) = daemon.take() {
            handle.abort();
            info!("chronomatter daemon stopped");
        }
    }

    #[must_use = "daemon tick may fail (e.g. keypair generation, signing); the error must be handled"]
    pub fn daemon_tick(&self) -> Result<(), NodeError> {
        if self.is_dormant.load(SeqCst) {
            return Ok(());
        }

        let _producing = self.production.lock();
        let tick = self.current_tick.fetch_add(1, SeqCst) + 1;

        self.generate_and_store_keypair()?;
        let new_pub = self
            .keypair_pub(0)
            .ok_or_else(|| NodeError::Internal("keypair not found after generation".into()))?;

        let record = self.build_tick_record(tick, new_pub)?;
        self.notify_observer(tick, &new_pub, &record);
        // Only the clock produces clock chronons; `stamp` never reaches here.
        self.tick_observer.on_clock_chronon(TickNumber(tick));
        info!(tick = tick, "Tick #{}", tick);

        Ok(())
    }

    // ── Integrity Check ─────────────────────────────────────────────────────

    pub fn integrity_check(
        &self,
        calendar: &dyn CalendarLookup,
        start: Option<u64>,
        end: Option<u64>,
    ) -> Result<Vec<bool>, NodeError> {
        use crate::foretias::tick::verify_pair;

        let records = calendar.get(start.unwrap_or(0), 10_000)?;
        if records.is_empty() {
            return Ok(Vec::new());
        }

        let start_tick = start.unwrap_or(0);
        let end_tick = end.unwrap_or(u64::MAX);

        let filtered: Vec<&ChrononRecord> = records
            .iter()
            .filter(|t| t.chronon_number >= start_tick && t.chronon_number <= end_tick)
            .collect();

        if filtered.is_empty() {
            return Ok(Vec::new());
        }

        let mut results = Vec::with_capacity(filtered.len());

        // Verify auto-attestation pairs between consecutive ticks
        if filtered.len() >= 2 {
            let tbid_str = calendar.tbid().to_hex();
            for i in 0..filtered.len() - 1 {
                let valid = verify_pair(
                    self.crypto.as_ref(),
                    &tbid_str,
                    filtered[i],
                    filtered[i + 1],
                )?;
                results.push(valid);
            }
        }

        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto_server;
    use crate::foretias::types::TickNumber;
    use crate::foretias::Calendar;
    use parking_lot::RwLock;
    use std::sync::atomic::AtomicU64 as AtomicU64Std;

    struct DummyObserver {
        last_tick: Arc<AtomicU64Std>,
        calendar: Arc<RwLock<Calendar>>,
    }
    impl TickObserver for DummyObserver {
        fn on_tick_advance(
            &self,
            chronon_number: TickNumber,
            _public_key: &[u8],
            tick_record: &ChrononRecord,
        ) {
            self.last_tick.store(chronon_number.0, SeqCst);
            self.calendar
                .write()
                .append(tick_record.clone())
                .expect("test calendar append should succeed");
        }
    }

    fn make_chronomatter() -> (Arc<Chronomatter>, Arc<AtomicU64Std>, Arc<RwLock<Calendar>>) {
        let last_tick = Arc::new(AtomicU64Std::new(0));
        let calendar = Arc::new(RwLock::new(Calendar::new(Tbid::from_raw([0u8; 96]), "")));
        let observer = Arc::new(DummyObserver {
            last_tick: Arc::clone(&last_tick),
            calendar: Arc::clone(&calendar),
        });
        let crypto: Arc<dyn crate::crypto_server::CryptoServer> =
            Arc::from(crypto_server::new_software(crypto_server::ForetiasCurve::Ed25519).unwrap());
        let cm = Chronomatter::new(1_000_000_000, observer, crypto)
            .expect("failed to create Chronomatter");
        calendar.write().set_tbid(cm.tbid());
        calendar.write().set_tbn(cm.tbn());
        (Arc::new(cm), last_tick, calendar)
    }

    #[test]
    fn stamp_returns_foretis_with_correct_tick() {
        let (cm, _last, calendar) = make_chronomatter();
        let foretis = cm.stamp(b"hello".to_vec(), "echo".to_string()).unwrap();
        assert_eq!(foretis.foretis.chronon_number, 1);
        assert_eq!(foretis.foretis.echo, "echo");
        assert!(!foretis.signature_bytes.is_empty());
        // Calendar received the tick record via observer
        assert_eq!(calendar.read().ticks.len(), 1);
    }

    /// Human definition (2026-12-28): "A Chronon has always been the smallest
    /// unit of time for a time being. Between clock ticks, every single event
    /// is signed to that chronon." Two stamps with no clock tick between them
    /// share chronon 1 (the first stamp opened genesis); the chain does not grow.
    #[test]
    fn two_stamps_share_same_tick_if_no_daemon_advance() {
        let (cm, _last, calendar) = make_chronomatter();
        let f1 = cm.stamp(b"one".to_vec(), "e1".to_string()).unwrap();
        let f2 = cm.stamp(b"two".to_vec(), "e2".to_string()).unwrap();
        assert_eq!(f1.foretis.chronon_number, 1);
        assert_eq!(f2.foretis.chronon_number, 1);
        assert_ne!(f1.signature_bytes, f2.signature_bytes);
        assert_eq!(calendar.read().ticks.len(), 1);
    }

    #[test]
    fn verify_succeeds_for_valid_stamp() {
        let (cm, _last, calendar) = make_chronomatter();
        let content = b"verify-me".to_vec();
        let foretis = cm.stamp(content.clone(), "v".to_string()).unwrap();
        let valid = cm
            .verify(
                &foretis.foretis,
                &foretis.signature_bytes,
                &foretis.signature_algorithm,
                &content,
                &*calendar.read(),
            )
            .unwrap();
        assert!(valid);
    }

    #[test]
    fn verify_fails_for_wrong_content() {
        let (cm, _last, calendar) = make_chronomatter();
        let foretis = cm.stamp(b"original".to_vec(), "v".to_string()).unwrap();
        let valid = cm
            .verify(
                &foretis.foretis,
                &foretis.signature_bytes,
                &foretis.signature_algorithm,
                b"tampered",
                &*calendar.read(),
            )
            .unwrap();
        assert!(!valid);
    }

    #[test]
    fn stamp_uses_crypto_server_algorithm() {
        let (cm, _last, _calendar) = make_chronomatter();
        let foretis = cm.stamp(b"algo-test".to_vec(), "e".to_string()).unwrap();
        let expected_alg = cm.crypto_server().signature_algorithm().to_id_string();
        assert_eq!(foretis.signature_algorithm, expected_alg.to_string());
    }

    #[test]
    fn daemon_tick_advances_and_notifies_observer() {
        let (cm, last_tick, calendar) = make_chronomatter();
        cm.daemon_tick().unwrap();
        assert_eq!(cm.current_tick(), 1);
        assert_eq!(last_tick.load(SeqCst), 1);
        assert_eq!(calendar.read().ticks.len(), 1);
    }

    #[test]
    fn keypair_changes_on_each_tick() {
        let (cm, _last, calendar) = make_chronomatter();
        cm.daemon_tick().unwrap();
        let pk1 = calendar.read().ticks[0].public_key.clone();
        cm.daemon_tick().unwrap();
        let pk2 = calendar.read().ticks[1].public_key.clone();
        assert_ne!(pk1, pk2, "keypairs should differ between ticks");
    }

    #[test]
    fn dormant_cannot_stamp() {
        let last_tick = Arc::new(AtomicU64Std::new(0));
        let calendar = Arc::new(RwLock::new(Calendar::new(
            Tbid::from_raw([0u8; 96]),
            "dormant-test",
        )));
        let observer = Arc::new(DummyObserver {
            last_tick: Arc::clone(&last_tick),
            calendar: Arc::clone(&calendar),
        });
        let crypto =
            Arc::from(crypto_server::new_software(crypto_server::ForetiasCurve::Ed25519).unwrap());
        let tmp =
            std::env::temp_dir().join(format!("chronomatter_test_{}.json", std::process::id()));
        {
            let (cm_init, _, cal_init) = make_chronomatter();
            cm_init.stamp(b"init".to_vec(), "init".to_string()).unwrap();
            std::fs::write(&tmp, serde_json::to_string(&*cal_init.read()).unwrap()).unwrap();
        }
        let cm = Chronomatter::from_calendar(tmp.to_str().unwrap(), crypto, observer).unwrap();
        assert!(cm.is_dormant());
        let result = cm.stamp(b"should-fail".to_vec(), "e".to_string());
        assert!(result.is_err());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn from_calendar_adopts_loaded_identity_without_signing_key() {
        let (cm_init, _, cal_init) = make_chronomatter();
        cm_init.stamp(b"init".to_vec(), "init".to_string()).unwrap();
        assert!(cm_init.has_tbid_signing_key());
        let tmp = std::env::temp_dir().join(format!(
            "chronomatter_identity_test_{}.json",
            std::process::id()
        ));
        std::fs::write(&tmp, serde_json::to_string(&*cal_init.read()).unwrap()).unwrap();
        let crypto =
            Arc::from(crypto_server::new_software(crypto_server::ForetiasCurve::Ed25519).unwrap());
        let observer = Arc::new(DummyObserver {
            last_tick: Arc::new(AtomicU64Std::new(0)),
            calendar: Arc::new(RwLock::new(Calendar::new(cm_init.tbid(), cm_init.tbn()))),
        });
        let cm = Chronomatter::from_calendar(tmp.to_str().unwrap(), crypto, observer).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(cm.tbid(), *cal_init.read().tbid());
        assert_eq!(cm.tbn(), cal_init.read().tbn());
        assert!(!cm.has_tbid_signing_key());
    }

    #[test]
    fn integrity_check_empty_calendar() {
        let (cm, _last, calendar) = make_chronomatter();
        let results = cm.integrity_check(&*calendar.read(), None, None).unwrap();
        assert!(results.is_empty());
    }

    /// Spec §8.2 item 9: the production lock serialises stamp and tick, so a
    /// stamp racing the clock lands in whichever chronon held the lock first
    /// and is signed by that chronon's pen. The chain grows by clock ticks
    /// only (plus genesis, if a stamp opened it), and every stamp verifies
    /// under its own chronon's record.
    #[test]
    fn stamp_races_tick_lands_in_one_chronon() {
        const ROUNDS: usize = 300;
        let (cm, _last, calendar) = make_chronomatter();
        let stamps = std::thread::scope(|s| {
            let ticker = s.spawn(|| {
                for _ in 0..ROUNDS {
                    cm.daemon_tick().unwrap();
                }
            });
            let stamps: Vec<StampedForetis> = (0..ROUNDS)
                .map(|i| cm.stamp(format!("c{i}").into_bytes(), "e".into()).unwrap())
                .collect();
            ticker.join().expect("ticker thread");
            stamps
        });
        cm.daemon_tick().unwrap(); // close the last chronon so its count is committed
        let cal = calendar.read();
        let numbers: Vec<u64> = cal.ticks.iter().map(|t| t.chronon_number).collect();
        let len = numbers.len();
        assert!(
            len == ROUNDS + 1 || len == ROUNDS + 2,
            "chain grows by clock ticks only (+1 if a stamp opened genesis): {len}"
        );
        let expected: Vec<u64> = (1..=len as u64).collect();
        assert_eq!(numbers, expected, "no gaps, no duplicates");
        let committed: u64 = cal.ticks.iter().map(|t| t.chronon_stamp_count).sum();
        assert_eq!(committed, ROUNDS as u64, "records k+1 commit every pen-k stamp");
        for (i, stamped) in stamps.iter().enumerate() {
            let k = stamped.foretis.signing_chronon();
            for rec in cal.ticks.iter() {
                let verifies = crate::foretias::tick::verify(
                    cm.crypto.as_ref(),
                    &stamped.foretis,
                    &stamped.signature_bytes,
                    &stamped.signature_algorithm,
                    format!("c{i}").as_bytes(),
                    &SingleRecord(rec),
                )
                .unwrap_or(false);
                assert_eq!(
                    verifies,
                    rec.chronon_number == k,
                    "stamp {i} (chronon {k}) verifies under record {} only",
                    rec.chronon_number
                );
            }
        }
        let pairs = cm.integrity_check(&*cal, None, None).unwrap();
        assert!(pairs.iter().all(|&v| v), "auto-attestation chain intact");
    }

    /// A lookup that answers every chronon with one fixed record, so a stamp
    /// can be checked against each record in turn.
    struct SingleRecord<'a>(&'a ChrononRecord);
    impl CalendarLookup for SingleRecord<'_> {
        fn get(&self, _: u64, _: usize) -> Result<Vec<ChrononRecord>, NodeError> {
            Ok(vec![self.0.clone()])
        }
        fn latest(&self) -> Option<u64> {
            Some(self.0.chronon_number)
        }
        fn tbid(&self) -> Tbid {
            self.0.tbid
        }
        fn tbn(&self) -> &str {
            ""
        }
    }

    fn verifies_only_under(cm: &Chronomatter, s: &StampedForetis, content: &[u8], cal: &Calendar) {
        let k = s.foretis.chronon_number;
        for rec in &cal.ticks {
            let ok = crate::foretias::tick::verify(
                cm.crypto.as_ref(),
                &s.foretis,
                &s.signature_bytes,
                &s.signature_algorithm,
                content,
                &SingleRecord(rec),
            )
            .unwrap_or(false);
            assert_eq!(ok, rec.chronon_number == k, "record {}", rec.chronon_number);
        }
    }

    /// Human definition (2026-12-28), oscillator source: tick, tick, 5 stamps,
    /// tick. All five stamps belong to chronon 2, verify under record 2 only,
    /// and record 3 commits pen 2's stamp count.
    #[test]
    fn stamps_between_ticks_share_a_chronon() {
        let (cm, _last, calendar) = make_chronomatter();
        cm.daemon_tick().unwrap();
        cm.daemon_tick().unwrap();
        let stamps: Vec<StampedForetis> = (0..5)
            .map(|i| cm.stamp(format!("s{i}").into_bytes(), "e".into()).unwrap())
            .collect();
        assert_eq!(calendar.read().ticks.len(), 2, "stamps never add records");
        cm.daemon_tick().unwrap();
        let cal = calendar.read();
        assert_eq!(cal.ticks.len(), 3);
        for (i, s) in stamps.iter().enumerate() {
            assert_eq!(s.foretis.chronon_number, 2);
            assert_eq!(s.foretis.signing_chronon(), 2);
            verifies_only_under(&cm, s, format!("s{i}").as_bytes(), &cal);
        }
        assert_eq!(cal.ticks[1].chronon_stamp_count, 0, "record 2 opened before any stamp");
        assert_eq!(cal.ticks[2].chronon_stamp_count, 5, "record 3 commits pen 2's count");
        assert!(cm.integrity_check(&*cal, None, None).unwrap().iter().all(|&v| v));
    }

    /// Tick-rate exhaustion closed structurally: 1,000 stamps between two
    /// ticks do not grow the chain.
    #[test]
    fn stamp_flood_does_not_grow_chain() {
        let (cm, _last, calendar) = make_chronomatter();
        cm.daemon_tick().unwrap();
        for i in 0..1_000 {
            let s = cm.stamp(format!("flood-{i}").into_bytes(), "e".into()).unwrap();
            assert_eq!(s.foretis.chronon_number, 1);
        }
        assert_eq!(calendar.read().ticks.len(), 1);
        assert_eq!(cm.current_tick(), 1);
        cm.daemon_tick().unwrap();
        let cal = calendar.read();
        assert_eq!(cal.ticks.len(), 2);
        assert_eq!(cal.ticks[1].chronon_stamp_count, 1_000);
    }

    /// Spec §8.2 item 1: a stamp before the first tick opens chronon 1
    /// (genesis) through the tick path, then signs with pen 1; the next tick's
    /// record commits that stamp.
    #[test]
    fn stamp_before_genesis_opens_chronon_one() {
        let (cm, _last, calendar) = make_chronomatter();
        let s = cm.stamp(b"early".to_vec(), "e".into()).unwrap();
        assert_eq!(s.foretis.chronon_number, 1);
        {
            let cal = calendar.read();
            assert_eq!(cal.ticks.len(), 1);
            assert!(cal.ticks[0].is_genesis());
            assert_eq!(cal.ticks[0].chronon_stamp_count, 0, "genesis opened before the stamp");
            verifies_only_under(&cm, &s, b"early", &cal);
        }
        let s2 = cm.stamp(b"early-2".to_vec(), "e".into()).unwrap();
        assert_eq!(s2.foretis.chronon_number, 1, "second stamp stays in chronon 1");
        cm.daemon_tick().unwrap();
        let cal = calendar.read();
        assert_eq!(cal.ticks.len(), 2);
        assert_eq!(cal.ticks[1].chronon_stamp_count, 2);
        assert!(cm.integrity_check(&*cal, None, None).unwrap().iter().all(|&v| v));
    }

    /// Serialized source (`chronon_ns == 0`, `foretias-v1.md` §2.1
    /// `serialized = True`): one chronon per stamp is kept. Record k+1 commits
    /// pen k's count (1), as for every source.
    #[test]
    fn serialized_source_mints_per_stamp() {
        let calendar = Arc::new(RwLock::new(Calendar::new(Tbid::from_raw([0u8; 96]), "")));
        let observer = Arc::new(DummyObserver {
            last_tick: Arc::new(AtomicU64Std::new(0)),
            calendar: Arc::clone(&calendar),
        });
        let crypto: Arc<dyn crate::crypto_server::CryptoServer> =
            Arc::from(crypto_server::new_software(crypto_server::ForetiasCurve::Ed25519).unwrap());
        let cm = Chronomatter::new(0, observer, crypto).unwrap();
        calendar.write().set_tbid(cm.tbid());
        let stamps: Vec<StampedForetis> = (0..3)
            .map(|i| cm.stamp(format!("z{i}").into_bytes(), "e".into()).unwrap())
            .collect();
        let numbers: Vec<u64> = stamps.iter().map(|s| s.foretis.chronon_number).collect();
        assert_eq!(numbers, vec![1, 2, 3]);
        let cal = calendar.read();
        assert_eq!(cal.ticks.len(), 3);
        for (i, s) in stamps.iter().enumerate() {
            verifies_only_under(&cm, s, format!("z{i}").as_bytes(), &cal);
        }
        let counts: Vec<u64> = cal.ticks.iter().map(|t| t.chronon_stamp_count).collect();
        assert_eq!(counts, vec![0, 1, 1], "record k+1 commits pen k's single stamp");
    }

    /// C-4: at E(k) (pen k's forward signature on record k+1) pen k is
    /// cryptographically disabled. After the tick the Chronomatter retains
    /// exactly one pen, the one whose public key record k+1 carries; no
    /// further signature by pen k can be produced.
    #[test]
    fn pen_is_disabled_after_its_chronon_closes() {
        let (cm, _last, calendar) = make_chronomatter();
        cm.daemon_tick().unwrap();
        let _ = cm.stamp(b"in-1".to_vec(), "e".into()).unwrap();
        cm.daemon_tick().unwrap();
        let pk2: [u8; 32] = calendar.read().ticks[1]
            .public_key
            .as_slice()
            .try_into()
            .unwrap();
        assert_eq!(
            cm.retained_pen_public_keys(),
            vec![pk2],
            "only the open chronon's pen remains signable"
        );
        let after = cm.stamp(b"in-2".to_vec(), "e".into()).unwrap();
        assert_eq!(after.foretis.chronon_number, 2, "no stamp can be signed into chronon 1");
    }

    /// Q3 default (spec §O, recommended for B1): a repeated identical
    /// `(content_hash, echo)` request within one chronon returns the existing
    /// stamp and is counted once; in the next chronon it is a new stamp.
    #[test]
    fn duplicate_request_in_one_chronon_returns_existing_stamp() {
        let (cm, _last, calendar) = make_chronomatter();
        cm.daemon_tick().unwrap();
        let a = cm.stamp(b"same".to_vec(), "e".into()).unwrap();
        let b = cm.stamp(b"same".to_vec(), "e".into()).unwrap();
        assert_eq!(a.foretis.sig_input_bytes(), b.foretis.sig_input_bytes());
        assert_eq!(a.signature_bytes, b.signature_bytes);
        let c = cm.stamp(b"same".to_vec(), "other-echo".into()).unwrap();
        assert_ne!(a.signature_bytes, c.signature_bytes, "different echo, different stamp");
        cm.daemon_tick().unwrap();
        assert_eq!(calendar.read().ticks[1].chronon_stamp_count, 2, "duplicate counted once");
        let d = cm.stamp(b"same".to_vec(), "e".into()).unwrap();
        assert_eq!(d.foretis.chronon_number, 2);
        assert_ne!(a.signature_bytes, d.signature_bytes);
    }

    #[test]
    fn integrity_check_after_ticks() {
        let (cm, _last, calendar) = make_chronomatter();
        for _ in 0..3 {
            cm.daemon_tick().unwrap();
        }
        let results = cm.integrity_check(&*calendar.read(), None, None).unwrap();
        // 2 pair checks (1→2, 2→3) = 2
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|&v| v));
    }

    /// Records which chronons reach each observer hook.
    #[derive(Default)]
    struct HookLog {
        advanced: parking_lot::Mutex<Vec<u64>>,
        clock: parking_lot::Mutex<Vec<u64>>,
    }
    impl TickObserver for HookLog {
        fn on_tick_advance(&self, chronon_number: TickNumber, _: &[u8], _: &ChrononRecord) {
            self.advanced.lock().push(chronon_number.0);
        }
        fn on_clock_chronon(&self, chronon_number: TickNumber) {
            self.clock.lock().push(chronon_number.0);
        }
    }

    /// D10 kept (spec §8.2 item 7): the clock hook fires for daemon ticks
    /// only, after the record. Under B1 stamps no longer mint chronons, so
    /// every recorded chronon of an oscillator family is a clock chronon.
    #[test]
    fn clock_hook_fires_only_for_daemon_ticks() {
        let log = Arc::new(HookLog::default());
        let crypto: Arc<dyn crate::crypto_server::CryptoServer> =
            Arc::from(crypto_server::new_software(crypto_server::ForetiasCurve::Ed25519).unwrap());
        let cm = Chronomatter::new(
            1_000_000_000,
            Arc::clone(&log) as Arc<dyn TickObserver>,
            crypto,
        )
        .unwrap();
        cm.daemon_tick().unwrap(); // 1 clock
        let _ = cm.stamp(b"a".to_vec(), "e".into()).unwrap(); // in chronon 1
        let _ = cm.stamp(b"b".to_vec(), "e".into()).unwrap(); // in chronon 1
        cm.daemon_tick().unwrap(); // 2 clock
        let _ = cm.stamp(b"c".to_vec(), "e".into()).unwrap(); // in chronon 2
        cm.daemon_tick().unwrap(); // 3 clock
        assert_eq!(*log.advanced.lock(), vec![1, 2, 3]);
        assert_eq!(*log.clock.lock(), vec![1, 2, 3]);
    }
}
