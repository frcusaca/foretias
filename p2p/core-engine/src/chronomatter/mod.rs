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
    /// Returns Ed25519_SIG(64) ‖ SLH-DSA_SIG(49856) = 49920 bytes. Private: the
    /// public signing surface is the narrow methods below, each of which builds
    /// its own signed bytes (P8 option (c), 2026-12-28).
    /// // SIGN(local-tbid, fast-key+slow-key)
    fn sign_tbid_message(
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

    /// Prove ownership of this TBID for a channel binding (spec §12.0).
    ///
    /// Signs `nonce ‖ channel_id ‖ tbid_hex` with both TBID halves and returns
    /// Ed25519_SIG(64) ‖ SLH-DSA_SIG(49856). Chronomatter builds the signed bytes
    /// itself, so callers cannot make the TBID key sign arbitrary bytes.
    ///
    /// # Errors
    /// Returns an error when this Chronomatter has no TBID signing key
    /// (dormant / verify-only) or signing fails.
    /// // SIGN(local-tbid, fast-key+slow-key)
    pub fn prove_channel_binding(
        &self,
        nonce: &[u8],
        channel_id: &str,
    ) -> Result<crate::foretias::types::SignatureBytes, NodeError> {
        let tbid_hex = self.tbid.to_hex();
        let mut msg = Vec::with_capacity(nonce.len() + channel_id.len() + tbid_hex.len());
        msg.extend_from_slice(nonce);
        msg.extend_from_slice(channel_id.as_bytes());
        msg.extend_from_slice(tbid_hex.as_bytes());
        self.sign_tbid_message(&msg)
    }

    /// Answer an authenticated-ping challenge (spec §12.2).
    ///
    /// Signs `challenge ‖ tbid_hex` and returns the Ed25519 (fast-key) half of
    /// the TBID signature. Chronomatter builds the signed bytes itself, so
    /// callers cannot make the TBID key sign arbitrary bytes.
    ///
    /// # Errors
    /// Returns an error when this Chronomatter has no TBID signing key
    /// (dormant / verify-only) or signing fails.
    /// // SIGN(local-tbid, fast-key)
    pub fn answer_ping(&self, challenge: &[u8]) -> Result<[u8; 64], NodeError> {
        let tbid_hex = self.tbid.to_hex();
        let mut msg = Vec::with_capacity(challenge.len() + tbid_hex.len());
        msg.extend_from_slice(challenge);
        msg.extend_from_slice(tbid_hex.as_bytes());
        self.sign_tbid_fast(&msg)
    }

    /// Sign a DHT `PeerRegistrationRecord` canonical payload with the TBID's
    /// Ed25519 (fast-key) half, for `RegistrationSigner` in foretias-server.
    ///
    /// Only the Ed25519 half is produced, so this cannot yield a dual-key
    /// channel-binding proof (LOCAL_SWARM_ENABLEMENT_SPEC §5 D7).
    ///
    /// # Errors
    /// Returns an error when this Chronomatter has no TBID signing key
    /// (dormant / verify-only) or signing fails.
    /// // SIGN(local-tbid, fast-key)
    pub fn sign_registration_payload(&self, canonical: &[u8]) -> Result<[u8; 64], NodeError> {
        self.sign_tbid_fast(canonical)
    }

    /// Ed25519 (fast-key) half of the TBID signature over `msg`.
    fn sign_tbid_fast(&self, msg: &[u8]) -> Result<[u8; 64], NodeError> {
        let combined = self.sign_tbid_message(msg)?;
        combined
            .as_bytes()
            .get(..64)
            .and_then(|fast| <[u8; 64]>::try_from(fast).ok())
            .ok_or_else(|| NodeError::Internal("TBID signature shorter than Ed25519".into()))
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

    #[test]
    fn two_stamps_share_same_tick_if_no_daemon_advance() {
        let (cm, _last, calendar) = make_chronomatter();
        let f1 = cm.stamp(b"one".to_vec(), "e1".to_string()).unwrap();
        let f2 = cm.stamp(b"two".to_vec(), "e2".to_string()).unwrap();
        assert_eq!(f1.foretis.chronon_number, 1);
        assert_eq!(f2.foretis.chronon_number, 2);
        assert_eq!(calendar.read().ticks.len(), 2);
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

    /// Channel-binding proof: Chronomatter signs exactly
    /// `nonce ‖ channel_id ‖ tbid_hex` (spec §12.0) with both TBID halves.
    #[test]
    fn prove_channel_binding_signs_nonce_channel_id_tbid_hex() {
        let (cm, _last, _cal) = make_chronomatter();
        let nonce = [0x5Au8; 32];
        let channel_id = "/ip4/127.0.0.1/tcp/24601";
        let proof = cm.prove_channel_binding(&nonce, channel_id).unwrap();
        assert_eq!(proof.as_bytes().len(), 64 + 49_856);

        let mut msg = nonce.to_vec();
        msg.extend_from_slice(channel_id.as_bytes());
        msg.extend_from_slice(cm.tbid().to_hex().as_bytes());
        let reference = cm.sign_tbid_message(&msg).unwrap();
        // Ed25519 is deterministic; the SLH-DSA half is randomized.
        assert_eq!(proof.as_bytes()[..64], reference.as_bytes()[..64]);
        let crypto = cm.crypto_server();
        assert!(crypto
            .verify_with(
                &cm.tbid().ed25519_public_key(),
                "Ed25519",
                &msg,
                &proof.as_bytes()[..64]
            )
            .unwrap());
    }

    /// Authenticated-ping answer: Ed25519 half of the TBID signature over
    /// exactly `challenge ‖ tbid_hex` (spec §12.2).
    #[test]
    fn answer_ping_signs_challenge_tbid_hex_with_fast_key() {
        let (cm, _last, _cal) = make_chronomatter();
        let challenge = [0xC3u8; 32];
        let answer = cm.answer_ping(&challenge).unwrap();

        let mut msg = challenge.to_vec();
        msg.extend_from_slice(cm.tbid().to_hex().as_bytes());
        let reference = cm.sign_tbid_message(&msg).unwrap();
        assert_eq!(answer[..], reference.as_bytes()[..64]);
        let crypto = cm.crypto_server();
        assert!(crypto
            .verify_with(&cm.tbid().ed25519_public_key(), "Ed25519", &msg, &answer)
            .unwrap());
    }

    /// Without its TBID key (dormant / verify-only) Chronomatter refuses both
    /// identity proofs with an error instead of panicking.
    #[test]
    fn identity_proofs_fail_without_tbid_key() {
        let (cm_init, _, cal_init) = make_chronomatter();
        cm_init.stamp(b"init".to_vec(), "init".to_string()).unwrap();
        let tmp = std::env::temp_dir().join(format!(
            "chronomatter_proof_test_{}.json",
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
        assert!(cm.prove_channel_binding(&[1u8; 32], "chan").is_err());
        assert!(cm.answer_ping(&[2u8; 32]).is_err());
    }

    #[test]
    fn integrity_check_empty_calendar() {
        let (cm, _last, calendar) = make_chronomatter();
        let results = cm.integrity_check(&*calendar.read(), None, None).unwrap();
        assert!(results.is_empty());
    }

    /// R9 probe: stamps racing daemon ticks must still give every chronon a
    /// record, each stamp must verify under its own chronon's key, and the
    /// chain must stay intact.
    #[test]
    fn concurrent_stamps_and_ticks_keep_chronon_records_consistent() {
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
        let cal = calendar.read();
        let numbers: Vec<u64> = cal.ticks.iter().map(|t| t.chronon_number).collect();
        let expected: Vec<u64> = (1..=(2 * ROUNDS) as u64).collect();
        assert_eq!(
            numbers, expected,
            "every chronon (stamp or tick) has a record"
        );
        for (i, stamped) in stamps.iter().enumerate() {
            let valid = cm
                .verify(
                    &stamped.foretis,
                    &stamped.signature_bytes,
                    &stamped.signature_algorithm,
                    format!("c{i}").as_bytes(),
                    &*cal,
                )
                .unwrap();
            assert!(valid, "stamp {i} verifies under its own chronon record");
        }
        let pairs = cm.integrity_check(&*cal, None, None).unwrap();
        assert!(pairs.iter().all(|&v| v), "auto-attestation chain intact");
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

    /// Stream I: the clock hook fires for daemon ticks only, after the record;
    /// stamp-minted chronons are recorded but never reported as clock chronons.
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
        let _ = cm.stamp(b"a".to_vec(), "e".into()).unwrap(); // 2 stamp
        let _ = cm.stamp(b"b".to_vec(), "e".into()).unwrap(); // 3 stamp
        cm.daemon_tick().unwrap(); // 4 clock
        let _ = cm.stamp(b"c".to_vec(), "e".into()).unwrap(); // 5 stamp
        cm.daemon_tick().unwrap(); // 6 clock
        assert_eq!(*log.advanced.lock(), vec![1, 2, 3, 4, 5, 6]);
        assert_eq!(*log.clock.lock(), vec![1, 4, 6]);
    }
}
