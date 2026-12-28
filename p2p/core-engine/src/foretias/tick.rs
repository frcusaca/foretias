//! Foretias domain types: ChrononRecord, ForetisRecord, and stamp/verify operations.

use bon::Builder;
use serde::{Deserialize, Serialize};

use super::encoding::{FTByteArray, FTByteVector};
use super::types::Tbid;
use crate::clock::Clock;
use crate::core::rng::random_bytes;
use crate::crypto_server::CryptoServer;
use crate::error::NodeError;

/// A single entry in the Calendar, linking consecutive chronons via ForetisRecord attestations.
#[derive(Debug, Clone, Serialize, Deserialize, Builder)]
#[builder(finish_fn(vis = "", name = build_internal))]
pub struct ChrononRecord {
    /// The monotonically increasing chronon index.
    #[serde(rename = "tick_number")]
    pub(crate) chronon_number: u64,
    /// The public key active at this chronon.
    pub(crate) public_key: FTByteVector,
    /// Plain-text algorithm identifier for this chronon's key.
    #[serde(default = "default_sig_algorithm")]
    #[builder(default = "Ed25519".to_string())]
    pub(crate) signature_algorithm: String,
    /// Serialized ForetisRecord attesting forward to the next chronon.
    pub(crate) forward_foretis: FTByteVector,
    /// Serialized ForetisRecord attesting backward to the previous chronon.
    pub(crate) backward_foretis: FTByteVector,
    /// Cryptographic nonce (16 bytes) used in the auto-attestation blob for this chronon pair.
    /// This prevents replay attacks by ensuring each blob is unique even if the chronon data repeats.
    pub(crate) aa_nonce: FTByteArray<16>,
    /// Number of stamps signed by the previous chronon's pen (excluding auto-attestation itself,
    /// but including mutual attestations): record `k + 1` commits pen `k`'s count, inside the
    /// blob pen `k` signs as its last act (B1, CHRONON_SYNCHRONICITY_SPEC §8.2 item 3). Always 0
    /// for genesis. Records made before B1 counted the stamp that minted them. Persisted for
    /// blob reconstruction during verify_pair.
    #[builder(default)]
    pub(crate) chronon_stamp_count: u64,
    /// External attestations from other Time Families.
    #[serde(default)]
    #[builder(default)]
    pub(crate) external_attestations: Vec<super::external_attestation::ExternalAttestationRecord>,

    /// TBID protocol version: 0 = legacy (16-byte UUID), 1 = dual-key (96-byte).
    #[serde(default = "default_tb_version")]
    #[builder(default = 1)]
    pub(crate) tb_version: u32,
    /// Time Being ID — identifies which calendar this record belongs to.
    #[serde(default)]
    #[builder(default)]
    pub(crate) tbid: Tbid,
}

impl ChrononRecord {
    /// Create a validated ChrononRecord.
    ///
    /// # Errors
    /// Returns `NodeError::InvalidInput` if `chronon_number` is 0 or `public_key` is empty.
    #[deprecated(
        since = "0.2.0",
        note = "Use ChrononRecord::builder()...build() instead"
    )]
    #[doc(hidden)]
    pub fn new(
        chronon_number: u64,
        public_key: FTByteVector,
        signature_algorithm: String,
        forward_foretis: FTByteVector,
        backward_foretis: FTByteVector,
        aa_nonce: FTByteArray<16>,
        chronon_stamp_count: u64,
    ) -> Result<Self, NodeError> {
        if chronon_number == 0 {
            return Err(NodeError::InvalidInput("chronon_number must be > 0".into()));
        }
        if public_key.is_empty() {
            return Err(NodeError::InvalidInput(
                "public_key must not be empty".into(),
            ));
        }
        Ok(Self {
            chronon_number,
            public_key,
            signature_algorithm,
            forward_foretis,
            backward_foretis,
            aa_nonce,
            chronon_stamp_count,
            external_attestations: Vec::new(),
            tb_version: 0,
            tbid: Tbid::default(),
        })
    }

    /// Returns true if this record is the genesis chronon (tick 1).
    pub fn is_genesis(&self) -> bool {
        self.chronon_number == 1
    }

    pub fn chronon_number(&self) -> &u64 {
        &self.chronon_number
    }
    pub fn public_key(&self) -> &FTByteVector {
        &self.public_key
    }
    pub fn signature_algorithm(&self) -> &str {
        &self.signature_algorithm
    }
    pub fn forward_foretis(&self) -> &FTByteVector {
        &self.forward_foretis
    }
    pub fn backward_foretis(&self) -> &FTByteVector {
        &self.backward_foretis
    }
    pub fn aa_nonce(&self) -> &FTByteArray<16> {
        &self.aa_nonce
    }
    pub fn chronon_stamp_count(&self) -> &u64 {
        &self.chronon_stamp_count
    }
    pub fn external_attestations(
        &self,
    ) -> &[super::external_attestation::ExternalAttestationRecord] {
        &self.external_attestations
    }
    pub fn external_attestations_mut(
        &mut self,
    ) -> &mut Vec<super::external_attestation::ExternalAttestationRecord> {
        &mut self.external_attestations
    }
    pub fn tb_version(&self) -> &u32 {
        &self.tb_version
    }
    pub fn tbid(&self) -> &Tbid {
        &self.tbid
    }
}

/// Fallible builder for ChrononRecord — validates invariants before construction.
impl<S: chronon_record_builder::IsComplete> ChrononRecordBuilder<S> {
    /// Build a validated ChrononRecord.
    ///
    /// # Errors
    /// Returns `NodeError::InvalidInput` if `chronon_number` is 0 or `public_key` is empty.
    #[must_use = "ChrononRecord build may fail validation and the error must be handled"]
    pub fn build(self) -> Result<ChrononRecord, NodeError> {
        let record = self.build_internal();
        if record.chronon_number == 0 {
            return Err(NodeError::InvalidInput("chronon_number must be > 0".into()));
        }
        if record.public_key.is_empty() {
            return Err(NodeError::InvalidInput(
                "public_key must not be empty".into(),
            ));
        }
        Ok(record)
    }

    /// Build without validation. For test code that intentionally constructs invalid records.
    #[doc(hidden)]
    pub fn build_unchecked(self) -> ChrononRecord {
        self.build_internal()
    }
}

/// A cryptographically signed attestation of content at a specific chronon.
///
/// V2: signatures are carried by the trust-boundary wrapper (UnverifiedSignatureEnvelope),
/// not by the payload struct. Signing bytes are `postcard::to_allocvec(&foretis_payload)`.
#[derive(Debug, Clone, Serialize, Deserialize, Builder)]
#[builder(finish_fn(vis = "", name = build_internal))]
pub struct ForetisRecord {
    /// The chronon number at which this attestation was created.
    pub(crate) chronon_number: u64,
    /// SHA-256 hash of the attested content.
    pub(crate) content_hash: FTByteArray<32>,
    /// TimeBeing identifier of the signing node.
    pub(crate) tbid: Tbid,
    /// Echo string identifying the chronon (e.g. `"chronon-42"`).
    pub(crate) echo: String,
    /// TimeBeing name (human-readable identifier).
    pub(crate) tbn: String,
    /// Server wall-clock time at stamping, in `"UE+<nanoseconds>ns"` format.
    pub(crate) time_being_reference_time: String,
}

impl ForetisRecord {
    /// Create a validated ForetisRecord.
    ///
    /// # Errors
    /// Returns `NodeError::InvalidInput` if `chronon_number` is 0.
    #[deprecated(
        since = "0.2.0",
        note = "Use ForetisRecord::builder()...build() instead"
    )]
    #[doc(hidden)]
    pub fn new(
        chronon_number: u64,
        content_hash: FTByteArray<32>,
        tbid: Tbid,
        echo: String,
        tbn: String,
        time_being_reference_time: String,
    ) -> Result<Self, NodeError> {
        if chronon_number == 0 {
            return Err(NodeError::InvalidInput("chronon_number must be > 0".into()));
        }
        Ok(Self {
            chronon_number,
            content_hash,
            tbid,
            echo,
            tbn,
            time_being_reference_time,
        })
    }

    pub fn chronon_number(&self) -> &u64 {
        &self.chronon_number
    }
    pub fn content_hash(&self) -> &FTByteArray<32> {
        &self.content_hash
    }
    pub fn tbid(&self) -> &Tbid {
        &self.tbid
    }
    pub fn echo(&self) -> &str {
        &self.echo
    }
    pub fn tbn(&self) -> &str {
        &self.tbn
    }
    pub fn time_being_reference_time(&self) -> &str {
        &self.time_being_reference_time
    }

    /// Chronon whose `ChrononRecord` holds the key that signed this stamp.
    ///
    /// A stamp made during chronon `k` is signed by pen `k`, whose public key
    /// is in record `k`; record `k + 1` commits pen `k`'s stamp count
    /// (CHRONON_SYNCHRONICITY_SPEC §8.2 item 4). So the producing record is
    /// exactly `k` — never `k - 1`. Fetch it by this number and reject any
    /// record whose `chronon_number` differs.
    pub fn signing_chronon(&self) -> u64 {
        self.chronon_number
    }

    /// Returns postcard-encoded canonical bytes for signing (v2 wire format).
    pub fn sig_input_bytes(&self) -> Vec<u8> {
        postcard::to_allocvec(self).expect("postcard serialize ForetisRecord")
    }
}

/// Fallible builder for ForetisRecord — validates invariants before construction.
impl<S: foretis_record_builder::IsComplete> ForetisRecordBuilder<S> {
    /// Build a validated ForetisRecord.
    ///
    /// # Errors
    /// Returns `NodeError::InvalidInput` if `chronon_number` is 0.
    #[must_use = "ForetisRecord build may fail validation and the error must be handled"]
    pub fn build(self) -> Result<ForetisRecord, NodeError> {
        let record = self.build_internal();
        if record.chronon_number == 0 {
            return Err(NodeError::InvalidInput("chronon_number must be > 0".into()));
        }
        Ok(record)
    }

    /// Build without validation. For test code that intentionally constructs invalid records.
    #[doc(hidden)]
    pub fn build_unchecked(self) -> ForetisRecord {
        self.build_internal()
    }
}

impl super::clean_auth::BaseRecord for ForetisRecord {
    fn always_require_full_signature(&self) -> bool {
        false
    }
}

/// Serialization algorithm used to encode content before stamping.
///
/// Controls how raw bytes are serialized before being hashed and signed.
/// `Postcard` is the canonical wire format for Foretias; `Bincode` is
/// provided for interoperability with systems that prefer bincode encoding.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SerializationAlgorithm {
    /// Postcard serialization (canonical, compact, no-field-names).
    Postcard,
    /// Bincode serialization (length-prefixed, big-endian).
    Bincode,
}

impl SerializationAlgorithm {
    #[must_use = "serialization may fail and the error must be handled"]
    pub fn serialize(&self, content: &[u8]) -> Result<Vec<u8>, NodeError> {
        match self {
            SerializationAlgorithm::Postcard => postcard::to_allocvec(content)
                .map_err(|e| NodeError::Internal(format!("postcard serialize: {e}"))),
            SerializationAlgorithm::Bincode => bincode::serialize(content)
                .map_err(|e| NodeError::Internal(format!("bincode serialize: {e}"))),
        }
    }

    /// Returns the human-readable name of this algorithm.
    pub fn name(&self) -> &'static str {
        match self {
            SerializationAlgorithm::Postcard => "postcard",
            SerializationAlgorithm::Bincode => "bincode",
        }
    }
}

impl std::fmt::Display for SerializationAlgorithm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name())
    }
}

impl std::str::FromStr for SerializationAlgorithm {
    type Err = NodeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "postcard" => Ok(SerializationAlgorithm::Postcard),
            "bincode" => Ok(SerializationAlgorithm::Bincode),
            other => Err(NodeError::InvalidInput(format!(
                "unknown serialization algorithm: '{other}' (expected 'postcard' or 'bincode')"
            ))),
        }
    }
}

/// Trait for looking up ChrononRecords from a calendar or calendar-like store.
///
/// Implemented by the Calendar component. Chronomatter uses this for verification
/// without owning calendar data.
pub trait CalendarLookup: Send + Sync {
    /// Retrieves up to `count` chronon records starting from `chronon_number`.
    fn get(&self, chronon_number: u64, count: usize) -> Result<Vec<ChrononRecord>, NodeError>;
    /// Returns the chronon number of the most recent record, if any.
    fn latest(&self) -> Option<u64>;
    /// Returns the TBID of this calendar's owner.
    fn tbid(&self) -> Tbid;
    /// Returns the TimeBeing name.
    fn tbn(&self) -> &str;
}

/// V2 StampedForetis: payload + signature carried separately by the trust-boundary wrapper.
///
/// The `ForetisRecord` payload is signature-free. The `signature_bytes` and `signature_algorithm`
/// are stored in the `UnverifiedSignatureEnvelope` / `CleanAuthenticated` wrappers.
#[derive(Clone)]
pub struct StampedForetis {
    pub(crate) foretis: ForetisRecord,
    pub(crate) signature_bytes: Vec<u8>,
    pub(crate) signature_algorithm: String,
}

impl StampedForetis {
    pub fn foretis(&self) -> &ForetisRecord {
        &self.foretis
    }
    pub fn signature_bytes(&self) -> &[u8] {
        &self.signature_bytes
    }
    pub fn signature_algorithm(&self) -> &str {
        &self.signature_algorithm
    }
    /// Consume self and return the parts: (foretis, signature_bytes, signature_algorithm).
    pub fn into_parts(self) -> (ForetisRecord, Vec<u8>, String) {
        (self.foretis, self.signature_bytes, self.signature_algorithm)
    }
}

/// Stamp content under the current tick's key.
///
/// V2: signing bytes are `postcard(&foretis_payload)`.
/// Returns the signature-free payload plus signature bytes for the wrapper.
pub fn stamp(
    server: &dyn CryptoServer,
    clock: &dyn Clock,
    tbid: &Tbid,
    chronon_number: u64,
    content: &[u8],
    echo: &str,
    tbn: &str,
) -> Result<StampedForetis, NodeError> {
    let content_hash = server.sha256(content)?;

    let now_ns = clock
        .now_ns()
        .map_err(|e| NodeError::Internal(format!("clock error: {e}")))?;
    let time_being_reference_time = format!("UE+{now_ns}ns");

    let foretis = ForetisRecord {
        chronon_number,
        content_hash: content_hash.bytes.into(),
        tbid: *tbid,
        echo: echo.to_string(),
        tbn: tbn.to_string(),
        time_being_reference_time,
    };

    // V2: sign postcard canonical bytes of the payload
    let sig_input = postcard::to_allocvec(&foretis)
        .map_err(|e| NodeError::Internal(format!("postcard serialize error: {e}")))?;

    let signature = server.sign(&sig_input)?;
    let sig_alg = server.signature_algorithm().to_id_string().to_string();

    Ok(StampedForetis {
        foretis,
        signature_bytes: signature.bytes.to_vec(),
        signature_algorithm: sig_alg,
    })
}

/// Verify a ForetisRecord against content and calendar (V2: signature comes from wrapper).
pub fn verify(
    server: &dyn CryptoServer,
    foretis: &ForetisRecord,
    signature: &[u8],
    signature_algorithm: &str,
    content: &[u8],
    calendar: &dyn CalendarLookup,
) -> Result<bool, NodeError> {
    let recomputed = server.sha256(content)?;
    if recomputed.bytes != *foretis.content_hash {
        return Ok(false);
    }

    let records = calendar.get(foretis.chronon_number, 1)?;
    let rec = records.first().ok_or(NodeError::NotFound("tick"))?;

    // V2: verify postcard canonical bytes of the payload
    let sig_input = postcard::to_allocvec(foretis)
        .map_err(|e| NodeError::Internal(format!("postcard serialize error: {e}")))?;

    Ok(server.verify_with(&rec.public_key, signature_algorithm, &sig_input, signature)?)
}

/// Build auto-attestation blob: tbid || A.tick || A.pk || B.tick || B.pk || chronon_stamp_count || nonce
///
/// Returns the signed blob and the 16-byte nonce for storage in ChrononRecord.
/// The nonce ensures each blob is unique, preventing replay attacks.
/// `chronon_stamp_count` counts the stamps signed by the pen of tick A (excluding auto-attestation
/// itself, but including mutual attestations); A's forward signature over this blob is A's pen's
/// last signature, so the pen commits how many stamps it made (not which ones). This is knowable
/// only to the Chronomatter that produced the tick.
pub fn auto_attestation_blob_with_count(
    tbid: &str,
    a_tick: u64,
    a_pk: &[u8; 32],
    b_tick: u64,
    b_pk: &[u8; 32],
    chronon_stamp_count: u64,
) -> Result<(Vec<u8>, [u8; 16]), NodeError> {
    let mut nonce = [0u8; 16];
    random_bytes(&mut nonce)?;
    let mut blob = Vec::with_capacity(tbid.len() + 8 + 32 + 8 + 32 + 8 + 16);
    blob.extend_from_slice(tbid.as_bytes());
    blob.extend_from_slice(&a_tick.to_be_bytes());
    blob.extend_from_slice(a_pk);
    blob.extend_from_slice(&b_tick.to_be_bytes());
    blob.extend_from_slice(b_pk);
    blob.extend_from_slice(&chronon_stamp_count.to_be_bytes());
    blob.extend_from_slice(&nonce);
    Ok((blob, nonce))
}

/// Build auto-attestation blob: tbid || A.tick || A.pk || B.tick || B.pk || nonce
///
/// Returns the signed blob and the 16-byte nonce for storage in ChrononRecord.
/// The nonce ensures each blob is unique, preventing replay attacks.
pub fn auto_attestation_blob(
    tbid: &str,
    a_tick: u64,
    a_pk: &[u8; 32],
    b_tick: u64,
    b_pk: &[u8; 32],
) -> Result<(Vec<u8>, [u8; 16]), NodeError> {
    auto_attestation_blob_with_count(tbid, a_tick, a_pk, b_tick, b_pk, 0)
}

/// Build auto-attestation blob for genesis tick with embedded genesis signature:
/// tbid || A.tick || A.pk || B.tick || B.pk || genesis_sig || chronon_stamp_count || nonce
///
/// Returns the signed blob and the 16-byte nonce for storage in ChrononRecord.
/// The genesis_sig is included in the blob so both forward and backward foretis cover it.
pub fn auto_attestation_blob_with_genesis(
    tbid: &str,
    tick: u64,
    pk: &[u8; 32],
    genesis_sig: &[u8],
    chronon_stamp_count: u64,
) -> Result<(Vec<u8>, [u8; 16]), NodeError> {
    let mut nonce = [0u8; 16];
    random_bytes(&mut nonce)?;
    let blob = genesis_attestation_blob(tbid, tick, pk, genesis_sig, chronon_stamp_count, &nonce);
    Ok((blob, nonce))
}

/// Ed25519 signature length: the auto-attestation prefix of a genesis foretis.
pub const ED25519_SIG_LEN: usize = 64;

/// TBID V1 dual-key signature length: Ed25519 (64) ‖ SLH-DSA-SHA2-256f (49 856).
pub const TBID_V1_SIG_LEN: usize = crate::core::bindings::FORETIAS_TBID_V1_SIG_BYTES as usize;

/// Exact length of a `tb_version == 1` genesis `forward_foretis` / `backward_foretis`:
/// per-chronon Ed25519 auto-attestation signature ‖ TBID dual-key genesis signature.
pub const GENESIS_FORETIS_LEN: usize = ED25519_SIG_LEN + TBID_V1_SIG_LEN;

/// Message the TBID dual key signs at genesis: `tbid.raw_bytes() ‖ chronon_be ‖ public_key`.
///
/// This binds the first per-chronon key to the TBID; it is the only link between
/// a time being's identity and its chronon chain.
pub fn genesis_tbid_blob(tbid: &Tbid, chronon_number: u64, public_key: &[u8]) -> Vec<u8> {
    let raw = tbid.raw_bytes();
    let mut blob = Vec::with_capacity(raw.len() + 8 + public_key.len());
    blob.extend_from_slice(&raw);
    blob.extend_from_slice(&chronon_number.to_be_bytes());
    blob.extend_from_slice(public_key);
    blob
}

/// Message the genesis per-chronon key signs (auto-attestation with embedded genesis sig):
/// `tbid_hex ‖ tick ‖ pk ‖ tick ‖ pk ‖ genesis_sig ‖ chronon_stamp_count ‖ nonce`.
pub fn genesis_attestation_blob(
    tbid_hex: &str,
    tick: u64,
    pk: &[u8],
    genesis_sig: &[u8],
    chronon_stamp_count: u64,
    nonce: &[u8],
) -> Vec<u8> {
    let mut blob = Vec::with_capacity(
        tbid_hex.len() + 8 + pk.len() + 8 + pk.len() + genesis_sig.len() + 8 + nonce.len(),
    );
    blob.extend_from_slice(tbid_hex.as_bytes());
    blob.extend_from_slice(&tick.to_be_bytes());
    blob.extend_from_slice(pk);
    blob.extend_from_slice(&tick.to_be_bytes());
    blob.extend_from_slice(pk);
    blob.extend_from_slice(genesis_sig);
    blob.extend_from_slice(&chronon_stamp_count.to_be_bytes());
    blob.extend_from_slice(nonce);
    blob
}

/// Verify the auto-attestation between two consecutive tick records.
///
/// Rebuilds the blob from the two ticks using the nonce stored in `curr.aa_nonce`,
/// then verifies that both signatures cover the same blob.
/// At tick 1, extracts the genesis signature from forward/backward foretis and verifies it.
pub fn verify_pair(
    crypto: &dyn CryptoServer,
    tbid_str: &str,
    prev: &ChrononRecord,
    curr: &ChrononRecord,
) -> Result<bool, NodeError> {
    let nonce = curr.aa_nonce;
    let stamps = curr.chronon_stamp_count;

    let (forward_sig, backward_sig, attest_blob, genesis_valid) =
        if curr.chronon_number == 1 && curr.tb_version == 1 {
            let (forward_sig, backward_sig, forward_genesis, backward_genesis) =
                validate_and_split_genesis(&curr.forward_foretis, &curr.backward_foretis)?;

            let genesis_valid = verify_genesis(
                &forward_genesis,
                &backward_genesis,
                prev,
                curr,
                curr.tb_version,
            )?;

            let attest_blob =
                build_genesis_attest_blob(tbid_str, curr, &forward_genesis, stamps, &nonce[..]);

            (forward_sig, backward_sig, attest_blob, genesis_valid)
        } else {
            let attest_blob = build_normal_attest_blob(tbid_str, prev, curr, stamps, &nonce[..]);

            (
                curr.forward_foretis.clone().into(),
                curr.backward_foretis.clone().into(),
                attest_blob,
                true,
            )
        };

    // Records reach here from the wire: check fixed Ed25519 sizes before
    // `verify_with`, which slices them as fixed-size arrays.
    if curr.signature_algorithm == "Ed25519" {
        let key_ok = prev.public_key.len() == 32 && curr.public_key.len() == 32;
        let sig_ok = forward_sig.len() == ED25519_SIG_LEN && backward_sig.len() == ED25519_SIG_LEN;
        if !key_ok || !sig_ok {
            return Err(NodeError::InvalidInput(
                "chronon pair has a wrong-length Ed25519 key or signature".into(),
            ));
        }
    }

    let forward_valid = crypto.verify_with(
        &prev.public_key,
        &curr.signature_algorithm,
        &attest_blob,
        &forward_sig,
    )?;

    let backward_valid = crypto.verify_with(
        &curr.public_key,
        &curr.signature_algorithm,
        &attest_blob,
        &backward_sig,
    )?;

    Ok(forward_valid && backward_valid && genesis_valid)
}

fn validate_and_split_genesis(
    forward: &[u8],
    backward: &[u8],
) -> Result<
    (
        super::types::SignatureBytes,
        super::types::SignatureBytes,
        Vec<u8>,
        Vec<u8>,
    ),
    NodeError,
> {
    // Exact length: an over-long genesis signature would otherwise reach
    // `tbid_verify`, whose fixed-size copy is not safe for hostile lengths.
    if forward.len() != GENESIS_FORETIS_LEN {
        return Err(NodeError::InvalidInput(
            "forward_foretis is not a genesis foretis (wrong length)".into(),
        ));
    }
    if backward.len() != GENESIS_FORETIS_LEN {
        return Err(NodeError::InvalidInput(
            "backward_foretis is not a genesis foretis (wrong length)".into(),
        ));
    }

    let forward_ed_sig = super::types::SignatureBytes::from(forward[..ED25519_SIG_LEN].to_vec());
    let forward_genesis = forward[ED25519_SIG_LEN..].to_vec();
    let backward_ed_sig = super::types::SignatureBytes::from(backward[..ED25519_SIG_LEN].to_vec());
    let backward_genesis = backward[ED25519_SIG_LEN..].to_vec();

    Ok((
        forward_ed_sig,
        backward_ed_sig,
        forward_genesis,
        backward_genesis,
    ))
}

/// Verify the genesis signature between prev TBID and curr tick.
fn verify_genesis(
    forward_genesis: &[u8],
    backward_genesis: &[u8],
    prev: &ChrononRecord,
    curr: &ChrononRecord,
    tb_version: u32,
) -> Result<bool, NodeError> {
    let genesis_match = forward_genesis == backward_genesis;

    if !forward_genesis.is_empty() && genesis_match {
        let genesis_blob = build_genesis_blob(prev, curr);
        let pub_bytes = crate::foretias::types::SignatureBytes::from(prev.tbid.raw_bytes());
        let sig = crate::foretias::types::SignatureBytes::from(forward_genesis.to_vec());
        crate::crypto_server::signing_tbid::tbid_verify(&pub_bytes, &genesis_blob, &sig)
            .map_err(NodeError::Crypto)
    } else {
        Ok(forward_genesis.is_empty() && tb_version == 0)
    }
}

/// Build the genesis blob: prev_tbid || curr_chronon || curr_public_key.
fn build_genesis_blob(prev: &ChrononRecord, curr: &ChrononRecord) -> Vec<u8> {
    genesis_tbid_blob(&prev.tbid, curr.chronon_number, &curr.public_key)
}

/// Build the attestation blob for genesis tick 1.
fn build_genesis_attest_blob(
    tbid_str: &str,
    curr: &ChrononRecord,
    forward_genesis: &[u8],
    stamps: u64,
    nonce: &[u8],
) -> Vec<u8> {
    let mut attest_blob = if !forward_genesis.is_empty() {
        Vec::with_capacity(tbid_str.len() + 8 + 32 + 8 + 32 + forward_genesis.len() + 8 + 16)
    } else {
        Vec::with_capacity(tbid_str.len() + 8 + 32 + 8 + 32 + 8 + 16)
    };
    attest_blob.extend_from_slice(tbid_str.as_bytes());
    attest_blob.extend_from_slice(&curr.chronon_number.to_be_bytes());
    attest_blob.extend_from_slice(&curr.public_key);
    attest_blob.extend_from_slice(&curr.chronon_number.to_be_bytes());
    attest_blob.extend_from_slice(&curr.public_key);
    if !forward_genesis.is_empty() {
        attest_blob.extend_from_slice(forward_genesis);
    }
    attest_blob.extend_from_slice(&stamps.to_be_bytes());
    attest_blob.extend_from_slice(nonce);
    attest_blob
}

/// Build the attestation blob for normal (non-genesis) ticks.
fn build_normal_attest_blob(
    tbid_str: &str,
    prev: &ChrononRecord,
    curr: &ChrononRecord,
    stamps: u64,
    nonce: &[u8],
) -> Vec<u8> {
    let mut attest_blob = Vec::with_capacity(
        tbid_str.len() + 8 + prev.public_key.len() + 8 + curr.public_key.len() + 8 + 16,
    );
    attest_blob.extend_from_slice(tbid_str.as_bytes());
    attest_blob.extend_from_slice(&prev.chronon_number.to_be_bytes());
    attest_blob.extend_from_slice(&prev.public_key);
    attest_blob.extend_from_slice(&curr.chronon_number.to_be_bytes());
    attest_blob.extend_from_slice(&curr.public_key);
    attest_blob.extend_from_slice(&stamps.to_be_bytes());
    attest_blob.extend_from_slice(nonce);
    attest_blob
}

impl super::clean_auth::BaseRecord for ChrononRecord {
    fn always_require_full_signature(&self) -> bool {
        false
    }
}

fn default_sig_algorithm() -> String {
    "Ed25519".to_string()
}

fn default_tb_version() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::SystemClock;
    use crate::crypto_server;
    use crate::foretias::calendar::Calendar;
    use crate::foretias::clean_auth::BaseRecord;
    use postcard;

    fn make_server() -> Box<dyn CryptoServer> {
        crypto_server::new_software(crate::crypto_server::ForetiasCurve::Ed25519)
            .expect("failed to create software crypto server")
    }

    fn make_cal(server: &dyn CryptoServer) -> Calendar {
        let tbid = Tbid::from_raw([0xAA; 96]);
        let mut cal = Calendar::new(tbid, "test-cal");
        let chronon_number = 1;
        let content = b"init";
        let foretis = stamp(
            server,
            &SystemClock,
            &tbid,
            chronon_number,
            content,
            "init",
            "test-cal",
        )
        .expect("stamp init tick");
        let public_key = match server.public_key() {
            crate::crypto_server::CryptoPublicKey::Ed25519(pk) => pk.bytes.to_vec(),
            crate::crypto_server::CryptoPublicKey::P256Compressed(pk) => pk.bytes.to_vec(),
        };
        cal.append(ChrononRecord {
            chronon_number,
            public_key: public_key.into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: serde_json::to_vec(&foretis.foretis).unwrap().into(),
            backward_foretis: vec![].into(),
            aa_nonce: [0u8; 16].into(),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),

            tb_version: 0,
            tbid: Tbid::default(),
        })
        .unwrap();
        cal
    }

    #[test]
    fn stamp_creates_valid_foretis() {
        let server = make_server();
        let tbid = Tbid::from_raw([1u8; 96]);
        let foretis = stamp(
            server.as_ref(),
            &SystemClock,
            &tbid,
            42,
            b"hello",
            "echo-42",
            "tbn",
        )
        .expect("stamp should succeed");
        assert_eq!(foretis.foretis.chronon_number, 42);
        assert_eq!(foretis.foretis.tbid, tbid);
        assert_eq!(foretis.foretis.echo, "echo-42");
        assert_eq!(foretis.foretis.tbn, "tbn");
        assert!(!foretis.signature_bytes.is_empty());
        assert!(!foretis.foretis.time_being_reference_time.is_empty());
    }

    #[test]
    fn stamp_different_content_different_hash() {
        let server = make_server();
        let tbid = Tbid::from_raw([2u8; 96]);
        let f1 = stamp(server.as_ref(), &SystemClock, &tbid, 1, b"aaa", "e", "t").unwrap();
        let f2 = stamp(server.as_ref(), &SystemClock, &tbid, 1, b"bbb", "e", "t").unwrap();
        assert_ne!(f1.foretis.content_hash, f2.foretis.content_hash);
    }

    #[test]
    fn stamp_empty_content_produces_valid_stamp() {
        let server = make_server();
        let tbid = Tbid::from_raw([3u8; 96]);
        let foretis = stamp(server.as_ref(), &SystemClock, &tbid, 1, b"", "empty", "t").unwrap();
        assert_eq!(foretis.foretis.chronon_number, 1);
        assert!(!foretis.signature_bytes.is_empty());
    }

    #[test]
    fn verify_succeeds_with_correct_content() {
        let server = make_server();
        let cal = make_cal(server.as_ref());
        let tbid = Tbid::from_raw([0xAA; 96]);
        let content = b"init";
        let foretis = stamp(
            server.as_ref(),
            &SystemClock,
            &tbid,
            1,
            content,
            "init",
            "test-cal",
        )
        .expect("stamp");
        let valid = verify(
            server.as_ref(),
            &foretis.foretis,
            &foretis.signature_bytes,
            &foretis.signature_algorithm,
            content,
            &cal,
        )
        .expect("verify should not error");
        assert!(valid);
    }

    #[test]
    fn verify_fails_with_wrong_content() {
        let server = make_server();
        let cal = make_cal(server.as_ref());
        let tbid = Tbid::from_raw([0xAA; 96]);
        let content = b"init";
        let foretis = stamp(
            server.as_ref(),
            &SystemClock,
            &tbid,
            1,
            content,
            "init",
            "test-cal",
        )
        .expect("stamp");
        let valid = verify(
            server.as_ref(),
            &foretis.foretis,
            &foretis.signature_bytes,
            &foretis.signature_algorithm,
            b"wrong",
            &cal,
        )
        .expect("verify should not error");
        assert!(!valid);
    }

    #[test]
    fn verify_fails_with_wrong_public_key() {
        let server = make_server();
        let tbid = Tbid::from_raw([0xBB; 96]);
        let mut cal = Calendar::new(tbid, "bad-cal");
        cal.append(ChrononRecord {
            chronon_number: 1,
            public_key: vec![0u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![].into(),
            backward_foretis: vec![].into(),
            aa_nonce: [0u8; 16].into(),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),

            tb_version: 0,
            tbid: Tbid::default(),
        })
        .unwrap();
        let content = b"test";
        let foretis = stamp(
            server.as_ref(),
            &SystemClock,
            &tbid,
            1,
            content,
            "e",
            "bad-cal",
        )
        .expect("stamp");
        let result = verify(
            server.as_ref(),
            &foretis.foretis,
            &foretis.signature_bytes,
            &foretis.signature_algorithm,
            content,
            &cal,
        );
        if let Ok(valid) = result {
            assert!(!valid);
        }
    }

    #[test]
    fn verify_pair_valid_returns_true() {
        let server = make_server();
        let tbid = Tbid::from_raw([0xCC; 96]);
        let tbid_str = tbid.to_hex();
        let pub_key = match server.public_key() {
            crate::crypto_server::CryptoPublicKey::Ed25519(pk) => pk.bytes,
            crate::crypto_server::CryptoPublicKey::P256Compressed(pk) => {
                pk.bytes[..32].try_into().unwrap()
            }
        };

        let (attest_blob, nonce) =
            auto_attestation_blob_with_count(&tbid_str, 1, &pub_key, 2, &pub_key, 0).unwrap();
        let sig = server.sign(&attest_blob).unwrap();
        let sig_bytes = sig.bytes.to_vec();

        let sig_alg = "Ed25519".to_string();

        let prev = ChrononRecord {
            chronon_number: 1,
            public_key: pub_key.to_vec().into(),
            signature_algorithm: sig_alg.clone(),
            forward_foretis: vec![].into(),
            backward_foretis: vec![].into(),
            aa_nonce: [0u8; 16].into(),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),

            tb_version: 0,
            tbid: Tbid::default(),
        };
        let curr = ChrononRecord {
            chronon_number: 2,
            public_key: pub_key.to_vec().into(),
            signature_algorithm: sig_alg.clone(),
            forward_foretis: FTByteVector::from(sig_bytes.clone()),
            backward_foretis: FTByteVector::from(sig_bytes),
            aa_nonce: FTByteArray::from(nonce),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),

            tb_version: 0,
            tbid: Tbid::default(),
        };

        let valid = verify_pair(server.as_ref(), &tbid_str, &prev, &curr).unwrap();
        assert!(valid);
    }

    #[test]
    fn verify_pair_tampered_returns_false() {
        let server = make_server();
        let tbid = Tbid::from_raw([0xDD; 96]);
        let tbid_str = tbid.to_hex();
        let pub_key = match server.public_key() {
            crate::crypto_server::CryptoPublicKey::Ed25519(pk) => pk.bytes,
            crate::crypto_server::CryptoPublicKey::P256Compressed(pk) => {
                pk.bytes[..32].try_into().unwrap()
            }
        };

        let (attest_blob, nonce) =
            auto_attestation_blob_with_count(&tbid_str, 1, &pub_key, 2, &pub_key, 0).unwrap();
        let sig = server.sign(&attest_blob).unwrap();
        let mut sig_bytes = sig.bytes.to_vec();
        let sig_alg = "Ed25519".to_string();

        let prev = ChrononRecord {
            chronon_number: 1,
            public_key: pub_key.to_vec().into(),
            signature_algorithm: sig_alg.clone(),
            forward_foretis: vec![].into(),
            backward_foretis: vec![].into(),
            aa_nonce: [0u8; 16].into(),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),

            tb_version: 0,
            tbid: Tbid::default(),
        };
        let curr = ChrononRecord {
            chronon_number: 2,
            public_key: pub_key.to_vec().into(),
            signature_algorithm: sig_alg.clone(),
            forward_foretis: FTByteVector::from(sig_bytes.clone()),
            backward_foretis: FTByteVector::from(sig_bytes.clone()),
            aa_nonce: FTByteArray::from(nonce),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),

            tb_version: 0,
            tbid: Tbid::default(),
        };

        assert!(verify_pair(server.as_ref(), &tbid_str, &prev, &curr).unwrap());

        sig_bytes[0] ^= 0xFF;
        let curr_tampered = ChrononRecord {
            chronon_number: 2,
            public_key: pub_key.to_vec().into(),
            signature_algorithm: sig_alg,
            forward_foretis: FTByteVector::from(sig_bytes),
            backward_foretis: vec![0u8; 64].into(),
            aa_nonce: FTByteArray::from(nonce),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),

            tb_version: 0,
            tbid: Tbid::default(),
        };

        let valid = verify_pair(server.as_ref(), &tbid_str, &prev, &curr_tampered).unwrap();
        assert!(!valid);
    }

    #[test]
    fn verify_pair_rejects_short_genesis_foretis() {
        let server = make_server();
        let tbid = Tbid::from_raw([0xEE; 96]);
        let tbid_str = tbid.to_hex();

        let prev = ChrononRecord {
            chronon_number: 0,
            public_key: vec![0u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![].into(),
            backward_foretis: vec![].into(),
            aa_nonce: [0u8; 16].into(),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),
            tb_version: 0,
            tbid: Tbid::default(),
        };
        let curr = ChrononRecord {
            chronon_number: 1,
            public_key: vec![0u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![0u8; 50].into(),
            backward_foretis: vec![0u8; 70].into(),
            aa_nonce: [0u8; 16].into(),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),
            tb_version: 1,
            tbid: Tbid::default(),
        };

        let result = verify_pair(server.as_ref(), &tbid_str, &prev, &curr);
        assert!(
            result.is_err(),
            "verify_pair should reject forward_foretis shorter than 64 bytes at genesis"
        );
    }

    #[test]
    fn auto_attestation_blob_nonce_is_unique() {
        let tbid = Tbid::from_raw([0x12; 96]);
        let tbid_str = tbid.to_hex();
        let pk = [0xABu8; 32];

        let (blob1, nonce1) =
            auto_attestation_blob_with_count(&tbid_str, 1, &pk, 2, &pk, 0).unwrap();
        let (blob2, nonce2) =
            auto_attestation_blob_with_count(&tbid_str, 1, &pk, 2, &pk, 0).unwrap();

        assert_ne!(nonce1, nonce2, "nonces must be unique");
        assert_eq!(blob1.len(), tbid_str.len() + 8 + 32 + 8 + 32 + 8 + 16);
        assert_ne!(blob1, blob2, "blobs with different nonces must differ");
    }

    #[test]
    fn auto_attestation_blob_nonce_is_present() {
        let tbid = Tbid::from_raw([0x34; 96]);
        let tbid_str = tbid.to_hex();
        let pk = [0xCDu8; 32];

        let (blob, nonce) = auto_attestation_blob_with_count(&tbid_str, 5, &pk, 6, &pk, 0).unwrap();
        let nonce_pos = blob.len() - 16;
        assert_eq!(&blob[nonce_pos..], &nonce, "nonce must be appended to blob");
    }

    #[test]
    fn chronon_record_deserialize_requires_chronon_stamp_count() {
        let record = ChrononRecord {
            chronon_number: 1,
            public_key: vec![0x01u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![0x02u8; 64].into(),
            backward_foretis: vec![0x03u8; 64].into(),
            aa_nonce: [0x04u8; 16].into(),
            chronon_stamp_count: 5,
            external_attestations: Vec::new(),
            tb_version: 1,
            tbid: Tbid::default(),
        };
        let json = serde_json::to_string(&record).unwrap();
        let json_missing = json.replace(r#""chronon_stamp_count":5"#, "");
        let json_missing = if json_missing.contains(r#"":}"#) {
            json_missing.replace(r#"":}"#, r#"}}"#)
        } else {
            json_missing.replace(r#"": ,"#, r#"},"#)
        };

        let result = serde_json::from_str::<ChrononRecord>(&json_missing);
        assert!(
            result.is_err(),
            "deserialization must fail when chronon_stamp_count is omitted; got: {json_missing}"
        );
    }

    #[test]
    fn chronon_record_deserialize_succeeds_with_chronon_stamp_count_zero() {
        let record = ChrononRecord {
            chronon_number: 1,
            public_key: vec![0x01u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![0x02u8; 64].into(),
            backward_foretis: vec![0x03u8; 64].into(),
            aa_nonce: [0x04u8; 16].into(),
            chronon_stamp_count: 7,
            external_attestations: Vec::new(),
            tb_version: 1,
            tbid: Tbid::default(),
        };
        let json = serde_json::to_string(&record).unwrap();
        let json_with_zero =
            json.replace(r#""chronon_stamp_count":7"#, r#""chronon_stamp_count":0"#);

        let result = serde_json::from_str::<ChrononRecord>(&json_with_zero);
        assert!(
            result.is_ok(),
            "deserialization must succeed when chronon_stamp_count is explicitly zero"
        );
        assert_eq!(result.unwrap().chronon_stamp_count, 0);
    }

    #[test]
    fn postcard_round_trip_chronon_record() {
        let record = ChrononRecord {
            chronon_number: 1,
            public_key: vec![0x01u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![0x02u8; 64].into(),
            backward_foretis: vec![0x03u8; 64].into(),
            aa_nonce: [0x04u8; 16].into(),
            chronon_stamp_count: 7,
            external_attestations: Vec::new(),
            tb_version: 1,
            tbid: Tbid::default(),
        };
        let bytes = postcard::to_allocvec(&record).expect("postcard serialize");
        let decoded: ChrononRecord = postcard::from_bytes(&bytes).expect("postcard deserialize");
        assert_eq!(decoded.chronon_number, record.chronon_number);
        assert_eq!(decoded.public_key.as_slice(), record.public_key.as_slice());
        assert_eq!(decoded.signature_algorithm, record.signature_algorithm);
        assert_eq!(
            decoded.forward_foretis.as_slice(),
            record.forward_foretis.as_slice()
        );
        assert_eq!(
            decoded.backward_foretis.as_slice(),
            record.backward_foretis.as_slice()
        );
        assert_eq!(decoded.aa_nonce.as_slice(), record.aa_nonce.as_slice());
        assert_eq!(decoded.chronon_stamp_count, record.chronon_stamp_count);
        assert_eq!(decoded.tb_version, record.tb_version);
        assert_eq!(decoded.tbid, record.tbid);
    }

    #[test]
    fn postcard_determinism_chronon_record() {
        let record = ChrononRecord {
            chronon_number: 42,
            public_key: vec![0xABu8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![0xCDu8; 64].into(),
            backward_foretis: vec![0xEFu8; 64].into(),
            aa_nonce: [0x12u8; 16].into(),
            chronon_stamp_count: 99,
            external_attestations: Vec::new(),
            tb_version: 1,
            tbid: Tbid::default(),
        };
        let bytes1 = postcard::to_allocvec(&record).expect("serialize 1");
        let bytes2 = postcard::to_allocvec(&record).expect("serialize 2");
        assert_eq!(
            bytes1, bytes2,
            "postcard must produce deterministic output for the same input"
        );
    }

    #[test]
    fn record_base_always_require_full_signature_default() {
        let record = ChrononRecord {
            chronon_number: 1,
            public_key: vec![0x01u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![0x02u8; 64].into(),
            backward_foretis: vec![0x03u8; 64].into(),
            aa_nonce: [0x04u8; 16].into(),
            chronon_stamp_count: 7,
            external_attestations: Vec::new(),
            tb_version: 1,
            tbid: Tbid::default(),
        };
        assert!(
            !record.always_require_full_signature(),
            "ChrononRecord should not require full signature by default"
        );
    }

    #[test]
    fn serialization_algorithm_postcard_roundtrip() {
        let content = b"hello chronon world";
        let serialized = SerializationAlgorithm::Postcard.serialize(content).unwrap();
        assert!(!serialized.is_empty());
        assert_ne!(serialized, content);
        let deserialized: Vec<u8> = postcard::from_bytes(&serialized).unwrap();
        assert_eq!(deserialized, content);
    }

    #[test]
    fn serialization_algorithm_bincode_roundtrip() {
        let content = b"hello chronon world";
        let serialized = SerializationAlgorithm::Bincode.serialize(content).unwrap();
        assert!(!serialized.is_empty());
        assert_ne!(serialized, content);
        let deserialized: Vec<u8> = bincode::deserialize(&serialized).unwrap();
        assert_eq!(deserialized, content);
    }

    #[test]
    fn serialization_algorithm_postcard_and_bincode_produce_different_bytes() {
        let content = b"same input, different encoding";
        let postcard_bytes = SerializationAlgorithm::Postcard.serialize(content).unwrap();
        let bincode_bytes = SerializationAlgorithm::Bincode.serialize(content).unwrap();
        assert_ne!(postcard_bytes, bincode_bytes);
    }

    #[test]
    fn serialization_algorithm_from_str_roundtrip() {
        assert_eq!(
            "postcard".parse::<SerializationAlgorithm>().unwrap(),
            SerializationAlgorithm::Postcard
        );
        assert_eq!(
            "bincode".parse::<SerializationAlgorithm>().unwrap(),
            SerializationAlgorithm::Bincode
        );
        assert_eq!(
            "Postcard".parse::<SerializationAlgorithm>().unwrap(),
            SerializationAlgorithm::Postcard
        );
        assert_eq!(
            "BINCODE".parse::<SerializationAlgorithm>().unwrap(),
            SerializationAlgorithm::Bincode
        );
    }

    #[test]
    fn serialization_algorithm_from_str_rejects_unknown() {
        let result = "json".parse::<SerializationAlgorithm>();
        assert!(result.is_err());
        let result = "protobuf".parse::<SerializationAlgorithm>();
        assert!(result.is_err());
        let result = "".parse::<SerializationAlgorithm>();
        assert!(result.is_err());
    }

    #[test]
    fn serialization_algorithm_display() {
        assert_eq!(SerializationAlgorithm::Postcard.to_string(), "postcard");
        assert_eq!(SerializationAlgorithm::Bincode.to_string(), "bincode");
    }

    #[test]
    fn serialization_algorithm_name() {
        assert_eq!(SerializationAlgorithm::Postcard.name(), "postcard");
        assert_eq!(SerializationAlgorithm::Bincode.name(), "bincode");
    }

    #[test]
    fn serialization_algorithm_empty_content() {
        let content = b"";
        let postcard_bytes = SerializationAlgorithm::Postcard.serialize(content).unwrap();
        let bincode_bytes = SerializationAlgorithm::Bincode.serialize(content).unwrap();
        assert!(!postcard_bytes.is_empty());
        assert!(!bincode_bytes.is_empty());

        let deserialized_p: Vec<u8> = postcard::from_bytes(&postcard_bytes).unwrap();
        let deserialized_b: Vec<u8> = bincode::deserialize(&bincode_bytes).unwrap();
        assert_eq!(deserialized_p, content);
        assert_eq!(deserialized_b, content);
    }

    #[test]
    fn serialization_algorithm_large_content() {
        let content = vec![0xABu8; 10_000];
        let postcard_bytes = SerializationAlgorithm::Postcard
            .serialize(&content)
            .unwrap();
        let bincode_bytes = SerializationAlgorithm::Bincode.serialize(&content).unwrap();

        let deserialized_p: Vec<u8> = postcard::from_bytes(&postcard_bytes).unwrap();
        let deserialized_b: Vec<u8> = bincode::deserialize(&bincode_bytes).unwrap();
        assert_eq!(deserialized_p, content);
        assert_eq!(deserialized_b, content);
    }

    // ── bon builder tests ──

    #[test]
    fn bon_builder_local_construction() {
        let record = ChrononRecord::builder()
            .chronon_number(1)
            .public_key(vec![0x01u8; 32].into())
            .forward_foretis(vec![0x02u8; 64].into())
            .backward_foretis(vec![0x03u8; 64].into())
            .aa_nonce([0x04u8; 16].into())
            .build()
            .expect("build with all required fields should succeed");

        assert_eq!(record.chronon_number, 1);
        assert_eq!(record.public_key.as_slice(), &[0x01u8; 32]);
        assert_eq!(record.forward_foretis.as_slice(), &[0x02u8; 64]);
        assert_eq!(record.backward_foretis.as_slice(), &[0x03u8; 64]);
        assert_eq!(record.aa_nonce.as_slice(), &[0x04u8; 16]);
    }

    #[test]
    fn bon_builder_defaults_applied() {
        let record = ChrononRecord::builder()
            .chronon_number(5)
            .public_key(vec![0xABu8; 32].into())
            .forward_foretis(vec![0xCDu8; 64].into())
            .backward_foretis(vec![0xEFu8; 64].into())
            .aa_nonce([0x12u8; 16].into())
            .build()
            .expect("build with only required fields should apply defaults");

        assert_eq!(record.signature_algorithm, "Ed25519");
        assert_eq!(record.chronon_stamp_count, 0);
        assert!(record.external_attestations.is_empty());
        assert_eq!(record.tb_version, 1);
        assert_eq!(record.tbid, Tbid::default());
    }

    #[test]
    fn bon_builder_validation_zero_chronon() {
        let result = ChrononRecord::builder()
            .chronon_number(0)
            .public_key(vec![0x01u8; 32].into())
            .forward_foretis(vec![].into())
            .backward_foretis(vec![].into())
            .aa_nonce([0u8; 16].into())
            .build();

        assert!(
            result.is_err(),
            "build with chronon_number=0 must return an error"
        );
        let err = result.unwrap_err();
        let err_str = format!("{err}");
        assert!(
            err_str.contains("chronon_number"),
            "error message should mention chronon_number, got: {err_str}"
        );
    }

    #[test]
    fn bon_builder_validation_empty_pubkey() {
        let result = ChrononRecord::builder()
            .chronon_number(1)
            .public_key(vec![].into())
            .forward_foretis(vec![].into())
            .backward_foretis(vec![].into())
            .aa_nonce([0u8; 16].into())
            .build();

        assert!(
            result.is_err(),
            "build with empty public_key must return an error"
        );
        let err = result.unwrap_err();
        let err_str = format!("{err}");
        assert!(
            err_str.contains("public_key"),
            "error message should mention public_key, got: {err_str}"
        );
    }

    #[test]
    fn foretis_builder_validation() {
        // Build with chronon_number=0 must fail
        let result = ForetisRecord::builder()
            .chronon_number(0)
            .content_hash([0u8; 32].into())
            .tbid(Tbid::default())
            .echo("test".to_string())
            .tbn("test".to_string())
            .time_being_reference_time("UE+123ns".to_string())
            .build();

        assert!(
            result.is_err(),
            "ForetisRecord::builder().build() with chronon_number=0 must return an error"
        );
        let err = result.unwrap_err();
        let err_str = format!("{err}");
        assert!(
            err_str.contains("chronon_number"),
            "error message should mention chronon_number, got: {err_str}"
        );

        // Build with valid chronon_number must succeed
        let record = ForetisRecord::builder()
            .chronon_number(1)
            .content_hash([0u8; 32].into())
            .tbid(Tbid::default())
            .echo("test".to_string())
            .tbn("test".to_string())
            .time_being_reference_time("UE+123ns".to_string())
            .build()
            .expect("build with chronon_number=1 should succeed");

        assert_eq!(record.chronon_number, 1);
        assert_eq!(record.echo, "test");
    }

    // ── R9: stamp ↔ chronon correspondence ──────────────────────────────

    fn stamp_verifies_under(
        server: &dyn CryptoServer,
        foretis: &ForetisRecord,
        sig: &[u8],
        record: &ChrononRecord,
    ) -> bool {
        server
            .verify_with(
                &record.public_key,
                "Ed25519",
                &foretis.sig_input_bytes(),
                sig,
            )
            .unwrap_or(false)
    }

    /// Historical v1 per-stamp vector (Stream E, LOCAL_SWARM_ENABLEMENT R9),
    /// captured before chronon semantics (B1, CHRONON_SYNCHRONICITY_SPEC §8.2)
    /// when a stamp minted its own chronon. The fixture stays byte-identical.
    /// The signature checks remain valid under B1 (pen k signs a stamp at k,
    /// record k carries pen k); the `chronon_stamp_count == 1` assertion is
    /// historical: under B1 record k+1, not record k, commits pen k's count.
    #[test]
    fn swarm_kat_v1_per_stamp_historical_vector() {
        // Captured from a real `serve` swarm: stamp at chronon 79.
        let kat: serde_json::Value =
            serde_json::from_str(include_str!("testdata/swarm_recon_kat.json")).expect("kat");
        let foretis: ForetisRecord =
            serde_json::from_value(kat["stamp"]["foretis"].clone()).expect("foretis");
        let sig = hex::decode(kat["stamp"]["signature"].as_str().expect("sig")).expect("hex");
        let own: ChrononRecord =
            serde_json::from_value(kat["stamp_chronon_record"].clone()).expect("record");
        let preceding: ChrononRecord =
            serde_json::from_value(kat["preceding_chronon_record"].clone()).expect("record");
        let server = make_server();

        assert_eq!(foretis.signing_chronon(), own.chronon_number);
        assert_eq!(
            own.chronon_stamp_count, 1,
            "historical (per-stamp chronons): the stamp was counted in its own record"
        );
        assert!(stamp_verifies_under(&*server, &foretis, &sig, &own));
        assert!(
            !stamp_verifies_under(&*server, &foretis, &sig, &preceding),
            "chronon k-1 must not verify a stamp made at chronon k"
        );
    }

    /// B1 KAT, captured from a real `serve` run (fixture pending human review):
    /// three stamps made during chronon k all verify under record k only, and
    /// record k+1 commits pen k's count (3) inside the auto-attestation blob
    /// that pen k signed as its last act.
    #[test]
    fn b1_kat_stamps_share_their_chronon_and_the_next_record_commits_the_count() {
        let kat: serde_json::Value =
            serde_json::from_str(include_str!("testdata/b1_chronon_kat.json")).expect("kat");
        let prev: ChrononRecord =
            serde_json::from_value(kat["previous_chronon_record"].clone()).expect("record");
        let own: ChrononRecord =
            serde_json::from_value(kat["stamp_chronon_record"].clone()).expect("record");
        let next: ChrononRecord =
            serde_json::from_value(kat["next_chronon_record"].clone()).expect("record");
        let server = make_server();
        let stamps = kat["stamps"].as_array().expect("stamps");
        assert_eq!(stamps.len(), 3);
        for stamp in stamps {
            let foretis: ForetisRecord =
                serde_json::from_value(stamp["foretis"].clone()).expect("foretis");
            let sig = hex::decode(stamp["signature"].as_str().expect("sig")).expect("hex");
            assert_eq!(foretis.signing_chronon(), own.chronon_number);
            assert!(stamp_verifies_under(&*server, &foretis, &sig, &own));
            for other in [&prev, &next] {
                assert!(!stamp_verifies_under(&*server, &foretis, &sig, other));
            }
        }
        assert_eq!(
            own.chronon_stamp_count, 0,
            "record k opened before its stamps"
        );
        assert_eq!(
            next.chronon_stamp_count, 3,
            "record k+1 commits pen k's count"
        );
        let tbid_hex = own.tbid.to_hex();
        assert!(verify_pair(&*server, &tbid_hex, &prev, &own).expect("pair k-1,k"));
        assert!(verify_pair(&*server, &tbid_hex, &own, &next).expect("pair k,k+1"));
        let mut miscounted = next.clone();
        miscounted.chronon_stamp_count = 2;
        assert!(
            !verify_pair(&*server, &tbid_hex, &own, &miscounted).expect("pair"),
            "the committed count is covered by pen k's forward signature"
        );
    }

    /// Human definition (2026-12-28): "Between clock ticks, every single event
    /// is signed to that chronon." Ticks 1, 2; a stamp lands in chronon 2 and
    /// is signed by pen 2 (record 2); tick 3's record commits pen 2's count.
    #[test]
    fn chronomatter_stamp_between_ticks_is_signed_by_its_chronon_record() {
        use crate::chronomatter::Chronomatter;
        use crate::foretias::callbacks::TickObserver;
        use crate::foretias::types::TickNumber;
        use parking_lot::Mutex;
        use std::sync::Arc;

        #[derive(Default)]
        struct Capture(Mutex<Vec<ChrononRecord>>);
        impl TickObserver for Capture {
            fn on_tick_advance(&self, _: TickNumber, _: &[u8], record: &ChrononRecord) {
                self.0.lock().push(record.clone());
            }
        }

        let capture = Arc::new(Capture::default());
        let server: Arc<dyn CryptoServer> = Arc::from(make_server());
        let cm = Chronomatter::new(
            1_000_000_000,
            Arc::clone(&capture) as _,
            Arc::clone(&server),
        )
        .expect("chronomatter");
        cm.daemon_tick().expect("tick 1");
        cm.daemon_tick().expect("tick 2");
        let stamped = cm.stamp(b"r9".to_vec(), "e".into()).expect("stamp");
        cm.daemon_tick().expect("tick 3");

        let records = capture.0.lock().clone();
        let numbers: Vec<u64> = records.iter().map(|r| r.chronon_number).collect();
        assert_eq!(
            numbers,
            vec![1, 2, 3],
            "a stamp never adds a chronon record"
        );
        let k = stamped.foretis.signing_chronon();
        assert_eq!(k, 2);
        let own = &records[1];
        assert_eq!(own.chronon_number, k);
        assert_eq!(own.chronon_stamp_count, 0);
        assert_eq!(
            records[2].chronon_stamp_count, 1,
            "record k+1 commits pen k's count"
        );
        assert!(stamp_verifies_under(
            &*server,
            &stamped.foretis,
            &stamped.signature_bytes,
            own
        ));
        for other in [&records[0], &records[2]] {
            assert!(!stamp_verifies_under(
                &*server,
                &stamped.foretis,
                &stamped.signature_bytes,
                other
            ));
        }
    }
}
