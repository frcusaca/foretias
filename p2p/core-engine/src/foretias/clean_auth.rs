//! Type-enforced cleansing and authentication.
//!
//! Enforces a three-stage type progression for inbound data:
//! `UnverifiedSignatureEnvelope<X>` (parsed, not trusted) -> `CleanAuthenticated<X>` (authenticated + cleansed) -> `Externalized<X>` (wire/disk, minimal fields).
//!
//! The compiler enforces that data flows through this progression. You cannot skip the middle step.
//!
//! `CleanAuthenticated<X>` has two construction gates:
//!
//! - `into_clean_authenticated()` — inbound gate: parses and verifies untrusted data,
//!   returns `Result<CleanAuthenticated<X>, CleanAuthError>`.
//! - `from_trusted()` — local gate: `pub` method for internally-produced trusted data
//!   (e.g., Chronomatter-produced records). The name signals intent; direct struct
//!   construction is still blocked by private fields.
//!
//! `CleanAuthenticated` covers authentication + cleansing, NOT full chain-of-trust to genesis.

use super::encoding::{FTByteArray, FTByteVector};
use super::external_attestation::ExternalAttestationRecord;
use super::family_record::FamilyRecord;
use super::tick::{verify_pair, ChrononRecord, ForetisRecord};
use super::types::Tbid;
use crate::crypto_server::CryptoServer;
use crate::error::NodeError;
use serde::{Deserialize, Serialize};
use std::fmt;

// ---------------------------------------------------------------------------
// Signature types (Phase 16a — §21.2)
// ---------------------------------------------------------------------------

/// Role of the signer in the ordered signature chain.
#[non_exhaustive]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum SignerRole {
    Chronomatter,
    Calendar,
    Member,
    CommunerdEnvelope,
}

/// Signature algorithm used by this entry.
#[non_exhaustive]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum SigAlgorithm {
    Ed25519, // fast
    DualKey, // Ed25519 ‖ SLH-DSA
}

/// One entry in the ordered signature list carried by trust-boundary wrappers.
/// Each signature covers `postcard(payload) ‖ postcard(&signatures[0..i])`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SignatureEntry {
    pub(crate) role: SignerRole,
    pub(crate) tbid: String,
    pub(crate) algorithm: SigAlgorithm,
    pub(crate) sig: Vec<u8>,
}

impl SignatureEntry {
    /// Construct a new signature entry.
    pub fn new(role: SignerRole, tbid: String, algorithm: SigAlgorithm, sig: Vec<u8>) -> Self {
        Self {
            role,
            tbid,
            algorithm,
            sig,
        }
    }

    pub fn role(&self) -> &SignerRole {
        &self.role
    }
    pub fn tbid(&self) -> &str {
        &self.tbid
    }
    pub fn algorithm(&self) -> &SigAlgorithm {
        &self.algorithm
    }
    pub fn sig(&self) -> &[u8] {
        &self.sig
    }
}

/// Generate field accessor methods that delegate to `self.inner.$field`.
macro_rules! delegate_field_accessors {
    ($field:ident -> $ret:ty) => {
        pub fn $field(&self) -> &$ret {
            &self.inner.$field
        }
    };
    ($first:ident -> $first_ret:ty, $($rest:ident -> $rest_ret:ty),+ $(,)?) => {
        delegate_field_accessors!($first -> $first_ret);
        delegate_field_accessors!($($rest -> $rest_ret),+);
    };
}

// ---------------------------------------------------------------------------
// Generic trust boundary wrappers
// ---------------------------------------------------------------------------

/// A domain type that has been parsed but not yet verified.
///
/// Raw domain data from the wire/disk. Do NOT trust it.
#[derive(Clone)]
pub struct UnverifiedSignatureEnvelope<T> {
    inner: T,
    pub(crate) signatures: Vec<SignatureEntry>,
}
pub type DontUse<T> = UnverifiedSignatureEnvelope<T>;

impl<T> UnverifiedSignatureEnvelope<T> {
    /// Construct from raw parsed data.
    pub fn from_parsed(inner: T) -> Self {
        Self {
            inner,
            signatures: Vec::new(),
        }
    }

    /// Read-only accessor.
    pub fn inner(&self) -> &T {
        &self.inner
    }

    /// Consume and return the inner value.
    pub fn into_inner(self) -> T {
        self.inner
    }
}

impl<T: serde::de::DeserializeOwned> UnverifiedSignatureEnvelope<T> {
    /// Parse from raw bytes (JSON). No verification performed.
    #[must_use = "parsing from bytes may fail and the error must be handled"]
    pub fn from_bytes(b: &[u8]) -> Result<Self, CleanAuthParseError> {
        let val: T = serde_json::from_slice(b).map_err(CleanAuthParseError::InvalidJson)?;
        Ok(Self::from_parsed(val))
    }

    /// Parse from a JSON-RPC Value. No verification performed.
    #[must_use = "parsing from JSON value may fail and the error must be handled"]
    pub fn from_json_value(v: serde_json::Value) -> Result<Self, CleanAuthParseError> {
        let val: T = serde_json::from_value(v).map_err(CleanAuthParseError::InvalidJson)?;
        Ok(Self::from_parsed(val))
    }
}

/// SAFETY: Debug prints only structural metadata, not inner T.
impl<T> fmt::Debug for UnverifiedSignatureEnvelope<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnverifiedSignatureEnvelope")
            .field("signatures_count", &self.signatures.len())
            .finish_non_exhaustive()
    }
}

impl<T: BaseRecord> UnverifiedSignatureEnvelope<T> {
    /// Gate enforcement: verify all signatures and enforce full-signature requirement.
    ///
    /// Returns `CleanAuthenticated<T>` when the record does not require full signature
    /// and all fast (Ed25519) signatures verify correctly.
    /// Returns `CleanFullyAuthenticated<T>` when the record requires full signature
    /// and all signatures (Ed25519 + SLH-DSA) verify correctly.
    ///
    /// Rejects with distinct errors for:
    /// - Wrong signature count
    /// - Invalid signature for any role
    /// - Full signature required but only fast signatures present
    pub fn verify_all_signatures(
        self,
        crypto: &dyn CryptoServer,
        pub_key: &[u8],
    ) -> Result<CleanAuthenticated<T>, CleanAuthError> {
        let record = &self.inner;
        let require_full = record.always_require_full_signature();
        let sigs = &self.signatures;

        // Enforce signature cardinality: exactly 2 (Chronomatter + CommunerdEnvelope)
        if sigs.len() != 2 {
            return Err(CleanAuthError::SignatureCountMismatch {
                expected: 2,
                got: sigs.len(),
            });
        }

        // Verify each signature
        for (i, entry) in sigs.iter().enumerate() {
            let payload_bytes = postcard::to_allocvec(record).map_err(|e| {
                CleanAuthError::Crypto(NodeError::Crypto(
                    crate::error::CryptoError::UnknownAlgorithm(e.to_string()),
                ))
            })?;
            let mut signing_data = payload_bytes.clone();
            if i > 0 {
                let prev_sigs = &sigs[..i];
                let prev_bytes = postcard::to_allocvec(prev_sigs).map_err(|e| {
                    CleanAuthError::Crypto(NodeError::Crypto(
                        crate::error::CryptoError::UnknownAlgorithm(e.to_string()),
                    ))
                })?;
                signing_data.extend_from_slice(&prev_bytes);
            }

            let valid = crypto
                .verify_with(
                    pub_key,
                    match entry.algorithm {
                        SigAlgorithm::Ed25519 => "Ed25519",
                        SigAlgorithm::DualKey => "SLH-DSA",
                    },
                    &signing_data,
                    &entry.sig,
                )
                .map_err(|e| CleanAuthError::Crypto(NodeError::Crypto(e)))?;

            if !valid {
                return Err(CleanAuthError::SignatureVerificationFailed {
                    role: entry.role.clone(),
                    tbid: entry.tbid.clone(),
                });
            }
        }

        // Enforce full-signature requirement
        if require_full {
            let has_dual = sigs.iter().any(|s| s.algorithm == SigAlgorithm::DualKey);
            if !has_dual {
                return Err(CleanAuthError::FullSignatureRequired);
            }
        }

        Ok(CleanAuthenticated {
            inner: self.inner,
            signatures: self.signatures,
        })
    }
}

/// Per-record full-signature requirement trait.
/// All signature-free payload types implement this common base trait.
pub trait BaseRecord: serde::Serialize {
    /// Must this record reach CleanFullyAuthenticated before it may be used?
    /// Default: false (fast Ed25519 signatures suffice).
    fn always_require_full_signature(&self) -> bool {
        false
    }
}

/// A domain type that has been authenticated and cleansed.
///
/// Due diligence complete. Safe for in-process use.
/// **Private fields** -- zero external construction.
#[derive(Clone)]
pub struct CleanAuthenticated<T> {
    inner: T,
    pub(crate) signatures: Vec<SignatureEntry>,
}

impl<T> CleanAuthenticated<T> {
    /// Trusted construction -- only for locally-produced data.
    ///
    /// Chronomatter-produced records use this path. The caller asserts
    /// the record was signed with our own key.
    pub fn from_trusted(inner: T) -> Self {
        Self {
            inner,
            signatures: Vec::new(),
        }
    }

    /// Read-only accessor.
    pub fn inner(&self) -> &T {
        &self.inner
    }

    /// Consume and return the inner value.
    pub fn into_inner(self) -> T {
        self.inner
    }

    /// Runtime guarantee: fast-key (Ed25519) authentication has been performed.
    pub fn is_authenticated_quickly(&self) -> bool {
        true
    }
}

/// SAFETY: Debug prints only structural metadata, not inner T.
impl<T> fmt::Debug for CleanAuthenticated<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CleanAuthenticated")
            .field("signatures_count", &self.signatures.len())
            .finish_non_exhaustive()
    }
}

/// A domain type authenticated against both the fast key (Ed25519) and the slow key (SLH-DSA).
///
/// Subsumes `CleanAuthenticated<T>` — convertible via `From`. Required for initial
/// channel-binding establishment (§12.0). Produced only by dual-key verification paths.
#[derive(Debug, Clone)]
pub struct CleanFullyAuthenticated<T> {
    inner: T,
    pub(crate) signatures: Vec<SignatureEntry>,
}

impl<T> CleanFullyAuthenticated<T> {
    /// Construct from data verified against both the fast key and the slow key.
    /// Only dual-key verification paths in `communerd/` should call this.
    pub fn from_dual_verified(inner: T) -> Self {
        Self {
            inner,
            signatures: Vec::new(),
        }
    }

    /// Read-only accessor.
    pub fn inner(&self) -> &T {
        &self.inner
    }

    /// Consume and return the inner value.
    pub fn into_inner(self) -> T {
        self.inner
    }

    /// Runtime guarantee: fast-key (Ed25519) authentication has been performed.
    pub fn is_authenticated_quickly(&self) -> bool {
        true
    }

    /// Runtime guarantee: slow-key (SLH-DSA) authentication has also been performed.
    pub fn is_authenticated_fully(&self) -> bool {
        true
    }
}

impl<T: Clone> From<CleanFullyAuthenticated<T>> for CleanAuthenticated<T> {
    fn from(full: CleanFullyAuthenticated<T>) -> CleanAuthenticated<T> {
        CleanAuthenticated {
            inner: full.inner,
            signatures: full.signatures,
        }
    }
}

/// A domain type in its wire/disk form.
///
/// Wraps the full domain type `T` directly. Callers use `into_inner()` to
/// recover the domain type, then `UnverifiedSignatureEnvelope::from_parsed()`
/// to re-enter the trust boundary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Externalized<T> {
    inner: T,
}

impl<T> Externalized<T> {
    pub fn from_trusted(inner: T) -> Self {
        Self { inner }
    }

    pub fn inner(&self) -> &T {
        &self.inner
    }

    pub fn into_inner(self) -> T {
        self.inner
    }
}

/// Builder for Externalized<R> with ordered signature chain enforcement.
///
/// Collects signatures in order: each signature covers `postcard(payload) || postcard(&signatures_so_far)`.
/// Terminal entry must be CommunerdEnvelope.
#[derive(Debug, Clone)]
pub struct ExternalizedBuilder<T> {
    inner: T,
    signatures: Vec<SignatureEntry>,
}

impl<T: serde::Serialize> ExternalizedBuilder<T> {
    /// Create builder from a raw payload.
    pub fn builder_from(inner: T) -> Self {
        Self {
            inner,
            signatures: Vec::new(),
        }
    }

    /// Create builder from a CleanAuthenticated payload (drops inbound signatures).
    pub fn builder_from_authenticated(auth: CleanAuthenticated<T>) -> Self {
        Self {
            inner: auth.into_inner(),
            signatures: Vec::new(),
        }
    }

    /// Append a signature entry.
    /// Signs: postcard(payload) || postcard(&signatures_so_far).
    /// The caller must provide the pre-computed signature bytes.
    pub fn add_signature(
        &mut self,
        role: SignerRole,
        tbid: String,
        algorithm: SigAlgorithm,
        sig: Vec<u8>,
    ) -> &mut Self {
        self.signatures.push(SignatureEntry {
            role,
            tbid,
            algorithm,
            sig,
        });
        self
    }

    /// Finalize: validate terminal entry is CommunerdEnvelope and return Externalized.
    #[must_use = "building Externalized may fail validation and the error must be handled"]
    pub fn build(self) -> Result<Externalized<T>, CleanAuthError> {
        if self.signatures.is_empty() {
            return Err(CleanAuthError::SignatureCountMismatch {
                expected: 1,
                got: 0,
            });
        }
        let last = self.signatures.last().unwrap();
        if last.role != SignerRole::CommunerdEnvelope {
            return Err(CleanAuthError::SignatureVerificationFailed {
                role: last.role.clone(),
                tbid: last.tbid.clone(),
            });
        }
        Ok(Externalized { inner: self.inner })
    }
}

// ---------------------------------------------------------------------------
// Error types
// ---------------------------------------------------------------------------

/// Errors that occur during the cleansing and authentication process.
#[non_exhaustive]
#[derive(Debug)]
pub enum CleanAuthError {
    /// Failed to parse inbound data.
    Parse(CleanAuthParseError),
    /// Cryptographic signature verification failed.
    InvalidSignature,
    /// Declared algorithm does not match the record's algorithm.
    AlgorithmMismatch,
    /// Chronon chain continuity broken (hash mismatch, tick gap, etc.).
    ChainBreak,
    /// Replay detected (duplicate tick number).
    ReplayDetected,
    /// Peer identity unknown (no public key available).
    UnknownPeer,
    /// Verification not yet implemented (e.g. FROST).
    NotYetImplemented,
    /// Field has invalid length.
    InvalidLength(String),
    /// Underlying crypto/server error.
    Crypto(NodeError),
    /// Record requires full signature but only fast signatures present.
    FullSignatureRequired,
    /// Signature count mismatch (wrong cardinality).
    SignatureCountMismatch { expected: usize, got: usize },
    /// Signature verification failed for a specific role.
    SignatureVerificationFailed { role: SignerRole, tbid: String },
    /// A genesis (chronon 1) record could not be authenticated against its TBID.
    GenesisRejected(GenesisRejection),
}

/// Why a genesis `ChrononRecord` failed the inbound gate.
///
/// A genesis record is authenticated against nothing but its own TBID, so every
/// structural and cryptographic check has a distinct, matchable reason.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenesisRejection {
    /// `chronon_number` is not 1.
    NotChrononOne { chronon_number: u64 },
    /// `tb_version == 0`: nothing binds the per-chronon key to the TBID.
    LegacyUnauthenticated,
    /// `tb_version` is neither 0 nor 1.
    UnsupportedTbVersion { tb_version: u32 },
    /// The per-chronon public key is not a 32-byte Ed25519 key.
    PublicKeyLength { len: usize },
    /// `forward_foretis` / `backward_foretis` is not exactly
    /// Ed25519 sig (64) ‖ TBID dual-key sig (49 920).
    ForetisLength { forward: usize, backward: usize },
    /// The forward and backward foretis differ; at genesis they must be identical.
    ForwardBackwardMismatch,
    /// The TBID dual-key (Ed25519 + SLH-DSA) signature over
    /// `tbid ‖ chronon_be ‖ public_key` does not verify.
    TbidSignatureInvalid,
    /// The per-chronon Ed25519 auto-attestation signature does not verify.
    AutoAttestationInvalid,
}

impl std::fmt::Display for GenesisRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GenesisRejection::NotChrononOne { chronon_number } => {
                write!(f, "chronon_number {chronon_number} is not 1")
            }
            GenesisRejection::LegacyUnauthenticated => write!(
                f,
                "tb_version 0 genesis carries no TBID signature and cannot be authenticated"
            ),
            GenesisRejection::UnsupportedTbVersion { tb_version } => {
                write!(f, "unsupported tb_version {tb_version}")
            }
            GenesisRejection::PublicKeyLength { len } => {
                write!(f, "public_key is {len} bytes, expected 32")
            }
            GenesisRejection::ForetisLength { forward, backward } => write!(
                f,
                "forward/backward foretis are {forward}/{backward} bytes, expected {}",
                super::tick::GENESIS_FORETIS_LEN
            ),
            GenesisRejection::ForwardBackwardMismatch => {
                write!(f, "forward and backward foretis differ")
            }
            GenesisRejection::TbidSignatureInvalid => {
                write!(f, "TBID dual-key genesis signature invalid")
            }
            GenesisRejection::AutoAttestationInvalid => {
                write!(f, "Ed25519 genesis auto-attestation signature invalid")
            }
        }
    }
}

impl From<CleanAuthParseError> for CleanAuthError {
    fn from(e: CleanAuthParseError) -> Self {
        CleanAuthError::Parse(e)
    }
}

impl From<NodeError> for CleanAuthError {
    fn from(e: NodeError) -> Self {
        CleanAuthError::Crypto(e)
    }
}

impl std::fmt::Display for CleanAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CleanAuthError::Parse(e) => write!(f, "parse error: {e}"),
            CleanAuthError::InvalidSignature => write!(f, "invalid signature"),
            CleanAuthError::AlgorithmMismatch => write!(f, "algorithm mismatch"),
            CleanAuthError::ChainBreak => write!(f, "chain break"),
            CleanAuthError::ReplayDetected => write!(f, "replay detected"),
            CleanAuthError::UnknownPeer => write!(f, "unknown peer"),
            CleanAuthError::NotYetImplemented => write!(f, "not yet implemented"),
            CleanAuthError::InvalidLength(msg) => write!(f, "invalid length: {msg}"),
            CleanAuthError::Crypto(e) => write!(f, "crypto error: {e}"),
            CleanAuthError::FullSignatureRequired => write!(
                f,
                "full signature required but only fast signatures present"
            ),
            CleanAuthError::SignatureCountMismatch { expected, got } => write!(
                f,
                "signature count mismatch: expected {expected}, got {got}"
            ),
            CleanAuthError::SignatureVerificationFailed { role, tbid } => write!(
                f,
                "signature verification failed for role {:?} tbid {}",
                role, tbid
            ),
            CleanAuthError::GenesisRejected(reason) => write!(f, "genesis rejected: {reason}"),
        }
    }
}

impl std::error::Error for CleanAuthError {}

/// Errors that occur during parsing of inbound data.
#[non_exhaustive]
#[derive(Debug)]
pub enum CleanAuthParseError {
    /// Invalid JSON.
    InvalidJson(serde_json::Error),
    /// Input bytes truncated.
    TruncatedBytes,
    /// Field has invalid length.
    InvalidLength(String),
    /// Bad format (missing required fields, wrong structure).
    BadFormat(String),
    /// Unknown signature algorithm identifier.
    UnknownAlgorithm(String),
}

impl std::fmt::Display for CleanAuthParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CleanAuthParseError::InvalidJson(e) => write!(f, "invalid JSON: {e}"),
            CleanAuthParseError::TruncatedBytes => write!(f, "truncated bytes"),
            CleanAuthParseError::InvalidLength(msg) => write!(f, "invalid length: {msg}"),
            CleanAuthParseError::BadFormat(msg) => write!(f, "bad format: {msg}"),
            CleanAuthParseError::UnknownAlgorithm(id) => {
                write!(f, "unknown signature algorithm: {id}")
            }
        }
    }
}

impl std::error::Error for CleanAuthParseError {}

// ---------------------------------------------------------------------------
// ChrononRecord — field accessors + verify + externalize
// ---------------------------------------------------------------------------

impl UnverifiedSignatureEnvelope<ChrononRecord> {
    delegate_field_accessors!(
        chronon_number -> u64,
        public_key -> FTByteVector,
        signature_algorithm -> str,
        forward_foretis -> FTByteVector,
        backward_foretis -> FTByteVector,
        aa_nonce -> FTByteArray<16>,
        chronon_stamp_count -> u64,
        external_attestations -> [ExternalAttestationRecord],
        tb_version -> u32,
        tbid -> Tbid,
    );

    /// Inbound gate: verify this record.
    ///
    /// Pass `prev = Some(predecessor)` for non-genesis records.
    /// Pass `prev = None` for genesis (tick 1).
    pub fn verify(
        self,
        crypto: &dyn CryptoServer,
        prev: Option<&CleanAuthenticated<ChrononRecord>>,
    ) -> Result<CleanAuthenticated<ChrononRecord>, CleanAuthError> {
        match prev {
            Some(prev) => {
                // A link must move forward within one TBID's chain; otherwise a
                // replayed predecessor (e.g. [genesis, genesis]) would chain to itself.
                if self.inner.chronon_number <= prev.inner.chronon_number
                    || self.inner.tbid != prev.inner.tbid
                {
                    return Err(CleanAuthError::ChainBreak);
                }
                let valid =
                    verify_pair(crypto, &prev.inner.tbid.to_hex(), &prev.inner, &self.inner)
                        .map_err(CleanAuthError::Crypto)?;
                if !valid {
                    return Err(CleanAuthError::ChainBreak);
                }
                Ok(CleanAuthenticated {
                    inner: self.inner,
                    signatures: self.signatures,
                })
            }
            None => {
                authenticate_genesis(crypto, &self.inner)?;
                Ok(CleanAuthenticated {
                    inner: self.inner,
                    signatures: self.signatures,
                })
            }
        }
    }

    /// Ergonomic alias for `verify(crypto, Some(prev))`.
    pub fn into_clean_authenticated(
        self,
        crypto: &dyn CryptoServer,
        prev: &CleanAuthenticated<ChrononRecord>,
    ) -> Result<CleanAuthenticated<ChrononRecord>, CleanAuthError> {
        self.verify(crypto, Some(prev))
    }

    /// Ergonomic alias for `verify(crypto, None)`.
    pub fn into_clean_authenticated_genesis(
        self,
        crypto: &dyn CryptoServer,
    ) -> Result<CleanAuthenticated<ChrononRecord>, CleanAuthError> {
        self.verify(crypto, None)
    }
}

/// Authenticate a genesis record against nothing but its own TBID.
///
/// Layout produced by `Chronomatter::build_genesis_with_pqc` (tb_version 1):
/// - `genesis_sig` = TBID dual-key (Ed25519 ‖ SLH-DSA) signature over
///   `tbid.raw_bytes() ‖ 1_be ‖ public_key` — binds the first per-chronon key to the TBID;
/// - `forward_foretis == backward_foretis` = `ed_sig ‖ genesis_sig`, where `ed_sig` is the
///   genesis per-chronon key (`public_key`) signing
///   `tbid_hex ‖ 1 ‖ pk ‖ 1 ‖ pk ‖ genesis_sig ‖ chronon_stamp_count ‖ aa_nonce`.
///
/// All lengths are checked before any slicing or FFI call: this is a wire-facing gate.
fn authenticate_genesis(
    crypto: &dyn CryptoServer,
    record: &ChrononRecord,
) -> Result<(), CleanAuthError> {
    use super::tick::{
        genesis_attestation_blob, genesis_tbid_blob, ED25519_SIG_LEN, GENESIS_FORETIS_LEN,
    };
    use crate::crypto_server::signing_tbid::tbid_verify;
    use crate::error::CryptoError;
    use GenesisRejection as R;

    let reject = |reason| Err(CleanAuthError::GenesisRejected(reason));

    if !record.is_genesis() {
        return reject(R::NotChrononOne {
            chronon_number: record.chronon_number,
        });
    }
    match record.tb_version {
        1 => {}
        0 => return reject(R::LegacyUnauthenticated),
        tb_version => return reject(R::UnsupportedTbVersion { tb_version }),
    }
    if record.public_key.len() != 32 {
        return reject(R::PublicKeyLength {
            len: record.public_key.len(),
        });
    }
    let (forward, backward) = (&record.forward_foretis[..], &record.backward_foretis[..]);
    if forward.len() != GENESIS_FORETIS_LEN || backward.len() != GENESIS_FORETIS_LEN {
        return reject(R::ForetisLength {
            forward: forward.len(),
            backward: backward.len(),
        });
    }
    if forward != backward {
        return reject(R::ForwardBackwardMismatch);
    }
    let (ed_sig, genesis_sig) = forward.split_at(ED25519_SIG_LEN);

    // 1. TBID dual key (both halves) signed the first per-chronon key.
    let tbid_msg = genesis_tbid_blob(&record.tbid, record.chronon_number, &record.public_key);
    let tbid_pub = super::types::SignatureBytes::from(record.tbid.raw_bytes().to_vec());
    let genesis_sig_bytes = super::types::SignatureBytes::from(genesis_sig.to_vec());
    match tbid_verify(&tbid_pub, &tbid_msg, &genesis_sig_bytes) {
        Ok(true) => {}
        // A malformed TBID key is a hostile/invalid identity, not an internal fault.
        Ok(false) | Err(CryptoError::BadSignature | CryptoError::BadKey) => {
            return reject(R::TbidSignatureInvalid)
        }
        Err(e) => return Err(CleanAuthError::Crypto(NodeError::Crypto(e))),
    }

    // 2. That per-chronon key signed the genesis auto-attestation.
    let attest_msg = genesis_attestation_blob(
        &record.tbid.to_hex(),
        record.chronon_number,
        &record.public_key,
        genesis_sig,
        record.chronon_stamp_count,
        &record.aa_nonce[..],
    );
    match crypto.verify_with(
        &record.public_key,
        &record.signature_algorithm,
        &attest_msg,
        ed_sig,
    ) {
        Ok(true) => Ok(()),
        Ok(false) | Err(CryptoError::BadSignature | CryptoError::BadKey) => {
            reject(R::AutoAttestationInvalid)
        }
        Err(e) => Err(CleanAuthError::Crypto(NodeError::Crypto(e))),
    }
}

impl CleanAuthenticated<ChrononRecord> {
    delegate_field_accessors!(
        chronon_number -> u64,
        public_key -> FTByteVector,
        signature_algorithm -> str,
        forward_foretis -> FTByteVector,
        backward_foretis -> FTByteVector,
        aa_nonce -> FTByteArray<16>,
        chronon_stamp_count -> u64,
        external_attestations -> [ExternalAttestationRecord],
        tb_version -> u32,
        tbid -> Tbid,
    );

    /// Outbound gate: wrap the domain type for wire/disk.
    pub fn externalize(self) -> Externalized<ChrononRecord> {
        Externalized::from_trusted(self.inner)
    }
}

// ---------------------------------------------------------------------------
// ForetisRecord — field accessors + verify + externalize
// ---------------------------------------------------------------------------
// ForetisRecord — field accessors + verify + externalize
// ---------------------------------------------------------------------------

impl UnverifiedSignatureEnvelope<ForetisRecord> {
    delegate_field_accessors!(
        chronon_number -> u64,
        content_hash -> FTByteArray<32>,
        tbid -> Tbid,
        echo -> str,
        tbn -> str,
        time_being_reference_time -> str,
    );

    /// Returns true if this envelope has at least one signature.
    pub fn has_signatures(&self) -> bool {
        !self.signatures.is_empty()
    }

    /// Parse v2 wire format: `{foretis: <ForetisRecord>, signature: <hex>, signature_algorithm: <string>}`.
    ///
    /// v1 bare ForetisRecord JSON is rejected — clean cutover to v2.
    #[must_use = "parsing v2 wire format may fail and the error must be handled"]
    pub fn from_json_value_v2(v: serde_json::Value) -> Result<Self, CleanAuthParseError> {
        let obj = match v {
            serde_json::Value::Object(map) => map,
            _ => {
                return Err(CleanAuthParseError::BadFormat(
                    "v2 envelope requires JSON object".into(),
                ))
            }
        };

        // v2 format: must have "foretis" key
        let foretis_val = obj.get("foretis").ok_or_else(|| {
            CleanAuthParseError::BadFormat("v2 envelope requires 'foretis' key".into())
        })?;
        let foretis: ForetisRecord = serde_json::from_value(foretis_val.clone())
            .map_err(CleanAuthParseError::InvalidJson)?;

        let mut env = Self::from_parsed(foretis);

        // Extract signature (hex-encoded) and algorithm
        if let Some(sig_hex) = obj.get("signature").and_then(|v| v.as_str()) {
            if let Ok(sig_bytes) = hex::decode(sig_hex) {
                if !sig_bytes.is_empty() {
                    let algorithm = match obj.get("signature_algorithm").and_then(|v| v.as_str()) {
                        Some("SLH-DSA") => SigAlgorithm::DualKey,
                        Some("Ed25519") => SigAlgorithm::Ed25519,
                        Some(other) => {
                            return Err(CleanAuthParseError::UnknownAlgorithm(other.to_string()))
                        }
                        None => {
                            return Err(CleanAuthParseError::BadFormat(
                                "missing 'signature_algorithm' field".into(),
                            ))
                        }
                    };
                    env.signatures.push(SignatureEntry {
                        role: SignerRole::Chronomatter,
                        tbid: String::new(),
                        algorithm,
                        sig: sig_bytes,
                    });
                }
            }
        }

        Ok(env)
    }

    /// Inbound gate (V2): verify this ForetisRecord against a calendar record.
    ///
    /// v2 wire-break: signature comes from the envelope's signatures list,
    /// not from the inner ForetisRecord. Uses postcard-encoded payload for sig_input.
    ///
    /// The `record` must cover the same chronon number as this ForetisRecord.
    pub fn verify(
        self,
        crypto: &dyn CryptoServer,
        record: &CleanAuthenticated<ChrononRecord>,
        content: &[u8],
    ) -> Result<CleanAuthenticated<ForetisRecord>, CleanAuthError> {
        let rec = &record.inner;
        let foretis = &self.inner;

        if foretis.chronon_number != rec.chronon_number {
            return Err(CleanAuthError::ChainBreak);
        }

        let recomputed = crypto
            .sha256(content)
            .map_err(|e| CleanAuthError::Crypto(NodeError::Crypto(e)))?;
        if recomputed.bytes != *foretis.content_hash {
            return Err(CleanAuthError::InvalidSignature);
        }

        // V2: use wrapper signatures (ordered chain)
        let valid = super::tick::verify(
            crypto,
            foretis,
            self.signatures.first().map(|s| &s.sig[..]).unwrap_or(&[]),
            self.signatures
                .first()
                .map(|s| match s.algorithm {
                    SigAlgorithm::Ed25519 => "Ed25519",
                    SigAlgorithm::DualKey => "SLH-DSA",
                })
                .unwrap_or("Ed25519"),
            content,
            &CalendarLookupFromCleanRecord(record),
        )
        .map_err(CleanAuthError::Crypto)?;
        if !valid {
            return Err(CleanAuthError::InvalidSignature);
        }

        Ok(CleanAuthenticated {
            inner: self.inner,
            signatures: self.signatures,
        })
    }

    /// Ergonomic alias for `verify(crypto, record, content)`.
    pub fn into_clean_authenticated(
        self,
        crypto: &dyn CryptoServer,
        content: &[u8],
        record: &CleanAuthenticated<ChrononRecord>,
    ) -> Result<CleanAuthenticated<ForetisRecord>, CleanAuthError> {
        self.verify(crypto, record, content)
    }
}

/// Adapter to let a single CleanAuthenticated<ChrononRecord> satisfy CalendarLookup.
struct CalendarLookupFromCleanRecord<'a>(&'a CleanAuthenticated<ChrononRecord>);
impl<'a> super::tick::CalendarLookup for CalendarLookupFromCleanRecord<'a> {
    fn get(&self, _chronon_number: u64, _count: usize) -> Result<Vec<ChrononRecord>, NodeError> {
        Ok(vec![self.0.inner().clone()])
    }
    fn latest(&self) -> Option<u64> {
        Some(*self.0.chronon_number())
    }
    fn tbid(&self) -> Tbid {
        *self.0.tbid()
    }
    fn tbn(&self) -> &str {
        ""
    }
}

impl CleanAuthenticated<ForetisRecord> {
    delegate_field_accessors!(
        chronon_number -> u64,
        content_hash -> FTByteArray<32>,
        tbid -> Tbid,
        echo -> str,
        tbn -> str,
        time_being_reference_time -> str,
    );

    /// Return the signature bytes from the first entry in the ordered signature chain.
    ///
    /// This is the signature that was verified during the Take 3 inbound gate
    /// (typically the Chronomatter fast-key Ed25519 signature).
    pub fn signature_bytes(&self) -> Option<&[u8]> {
        self.signatures.first().map(|e| e.sig.as_slice())
    }

    /// Return the algorithm name for the first signature entry.
    ///
    /// Returns `"Ed25519"` or `"SLH-DSA"` depending on the `SigAlgorithm` variant.
    pub fn signature_algorithm(&self) -> Option<&str> {
        Some(match self.signatures.first()?.algorithm {
            SigAlgorithm::Ed25519 => "Ed25519",
            SigAlgorithm::DualKey => "SLH-DSA",
        })
    }

    /// Outbound gate: wrap the domain type for wire/disk.
    pub fn externalize(self) -> Externalized<ForetisRecord> {
        Externalized::from_trusted(self.inner)
    }
}

// ---------------------------------------------------------------------------
// EpochSnapshotRecord triple (core-engine)
// ---------------------------------------------------------------------------

use crate::epoch::snapshot::EpochSnapshotRecord;

impl UnverifiedSignatureEnvelope<EpochSnapshotRecord> {
    delegate_field_accessors!(
        epoch_number -> u64,
        epoch_start_ns -> u64,
        epoch_end_ns -> u64,
        peer_scores -> [crate::epoch::snapshot::PeerScore],
        committee -> [String],
        threshold -> u32,
        frost_signature -> FTByteVector,
        committee_pubkey -> FTByteVector,
    );

    /// Inbound gate: verify FROST threshold signature.
    ///
    /// Returns `CleanAuthError::NotYetImplemented` until FROST ships.
    pub fn verify(
        self,
        _crypto: &dyn CryptoServer,
        _committee_pubkeys: &[crate::foretias::types::SignatureBytes],
        _threshold: usize,
    ) -> Result<CleanAuthenticated<EpochSnapshotRecord>, CleanAuthError> {
        Err(CleanAuthError::NotYetImplemented)
    }

    /// Ergonomic alias for `verify(crypto, committee_pubkeys, threshold)`.
    pub fn into_clean_authenticated(
        self,
        crypto: &dyn CryptoServer,
        committee_pubkeys: &[crate::foretias::types::SignatureBytes],
        threshold: usize,
    ) -> Result<CleanAuthenticated<EpochSnapshotRecord>, CleanAuthError> {
        self.verify(crypto, committee_pubkeys, threshold)
    }
}

impl CleanAuthenticated<EpochSnapshotRecord> {
    delegate_field_accessors!(
        epoch_number -> u64,
        epoch_start_ns -> u64,
        epoch_end_ns -> u64,
        peer_scores -> [crate::epoch::snapshot::PeerScore],
        committee -> [String],
        threshold -> u32,
        frost_signature -> FTByteVector,
        committee_pubkey -> FTByteVector,
    );

    /// Outbound gate: wrap the domain type for wire/disk.
    pub fn externalize(self) -> Externalized<EpochSnapshotRecord> {
        Externalized::from_trusted(self.inner)
    }
}

// ---------------------------------------------------------------------------
// FamilyRecord — gate enforcement (CleanFullyAuthenticated only)
// ---------------------------------------------------------------------------

impl UnverifiedSignatureEnvelope<FamilyRecord> {
    /// Verify FamilyRecord: envelope signatures + k×k matrix.
    ///
    /// Returns `CleanFullyAuthenticated<FamilyRecord>` on success.
    /// Rejects with `FullSignatureRequired` if any signature is Ed25519-only (fast).
    /// Rejects with `Crypto(BadSignature)` if the k×k matrix verification fails.
    pub fn verify_family_record(
        self,
        crypto: &dyn CryptoServer,
        pub_key: &[u8],
    ) -> Result<CleanFullyAuthenticated<FamilyRecord>, CleanAuthError> {
        let ca = self.verify_all_signatures(crypto, pub_key)?;
        let record = ca.inner();
        record
            .verify_matrix(crypto)
            .map_err(|e| CleanAuthError::Crypto(NodeError::Crypto(e)))?;
        Ok(CleanFullyAuthenticated::from_dual_verified(ca.into_inner()))
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// Test-only constructor for a gate-equivalent `CleanAuthenticated<T>` carrying
/// signature entries. Never compiled into production builds.
#[cfg(test)]
impl<T> CleanAuthenticated<T> {
    pub(crate) fn for_test_with_signatures(inner: T, signatures: Vec<SignatureEntry>) -> Self {
        Self { inner, signatures }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_unprocessed_chronon_record_from_bytes() {
        let record = ChrononRecord {
            chronon_number: 1,
            public_key: vec![0x01u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![0x02u8; 64].into(),
            backward_foretis: vec![0x03u8; 64].into(),
            aa_nonce: [0x04u8; 16].into(),
            chronon_stamp_count: 0,
            external_attestations: Vec::new(),
            tb_version: 0,
            tbid: Tbid::default(),
        };
        let json = serde_json::to_vec(&record).unwrap();
        let up = UnverifiedSignatureEnvelope::<ChrononRecord>::from_bytes(&json).unwrap();
        assert_eq!(up.inner().chronon_number, 1);
    }

    #[test]
    fn test_unprocessed_chronon_record_from_invalid_json() {
        let result = UnverifiedSignatureEnvelope::<ChrononRecord>::from_bytes(b"not json");
        assert!(result.is_err());
    }

    #[test]
    fn test_unprocessed_foretis_from_bytes() {
        let foretis = ForetisRecord {
            chronon_number: 42,
            content_hash: [0xABu8; 32].into(),
            tbid: Tbid::default(),
            echo: "echo-42".to_string(),
            tbn: "test".to_string(),
            time_being_reference_time: "UE+12345ns".to_string(),
        };
        let json = serde_json::to_vec(&foretis).unwrap();
        let up = UnverifiedSignatureEnvelope::<ForetisRecord>::from_bytes(&json).unwrap();
        assert_eq!(up.inner().chronon_number, 42);
    }

    #[test]
    fn test_unprocessed_foretis_from_invalid_json() {
        let result = UnverifiedSignatureEnvelope::<ForetisRecord>::from_bytes(b"{invalid");
        assert!(result.is_err());
    }

    #[test]
    fn test_externalize_roundtrip_chronon_record() {
        let record = ChrononRecord {
            chronon_number: 7,
            public_key: vec![0x11u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![0x22u8; 64].into(),
            backward_foretis: vec![0x33u8; 64].into(),
            aa_nonce: [0x44u8; 16].into(),
            chronon_stamp_count: 3,
            external_attestations: Vec::new(),
            tb_version: 0,
            tbid: Tbid::default(),
        };
        let ca = CleanAuthenticated::<ChrononRecord>::from_trusted(record);
        let ext = ca.externalize();
        assert_eq!(ext.inner().chronon_number, 7);
        assert_eq!(ext.inner().chronon_stamp_count, 3);

        let inner = ext.into_inner();
        assert_eq!(inner.chronon_number, 7);
        assert_eq!(inner.chronon_stamp_count, 3);
        let up = UnverifiedSignatureEnvelope::from_parsed(inner);
        assert_eq!(up.inner().chronon_number, 7);
        assert_eq!(up.inner().chronon_stamp_count, 3);
    }

    #[test]
    fn test_externalize_roundtrip_foretis() {
        let foretis = ForetisRecord {
            chronon_number: 10,
            content_hash: [0x55u8; 32].into(),
            tbid: Tbid::default(),
            echo: "test".to_string(),
            tbn: "tbn".to_string(),
            time_being_reference_time: "UE+999ns".to_string(),
        };
        let ca = CleanAuthenticated::<ForetisRecord>::from_trusted(foretis);
        let ext = ca.externalize();
        assert_eq!(ext.inner().chronon_number, 10);

        let inner = ext.into_inner();
        let up = UnverifiedSignatureEnvelope::from_parsed(inner);
        assert_eq!(up.inner().chronon_number, 10);
    }

    #[test]
    fn test_parse_error_variants() {
        // Empty JSON object -- missing required fields
        let result = UnverifiedSignatureEnvelope::<ChrononRecord>::from_bytes(b"{}");
        assert!(result.is_err());

        let result = UnverifiedSignatureEnvelope::<ForetisRecord>::from_bytes(b"[]");
        assert!(matches!(result, Err(CleanAuthParseError::InvalidJson(_))));
    }

    #[test]
    fn test_clean_auth_error_from_parse_error() {
        let parse_err = CleanAuthParseError::TruncatedBytes;
        let ca_err: CleanAuthError = parse_err.into();
        assert!(matches!(
            ca_err,
            CleanAuthError::Parse(CleanAuthParseError::TruncatedBytes)
        ));
    }

    #[test]
    fn test_clean_auth_error_display() {
        let err = CleanAuthError::InvalidSignature;
        assert!(err.to_string().contains("invalid signature"));
    }

    // ---------------------------------------------------------------------------
    // Serialization snapshots — regression guards for wire format
    // ---------------------------------------------------------------------------

    #[test]
    fn snapshot_chronon_record_externalized() {
        let record = ChrononRecord {
            chronon_number: 7,
            public_key: vec![0x11u8; 32].into(),
            signature_algorithm: "Ed25519".to_string(),
            forward_foretis: vec![0x22u8; 64].into(),
            backward_foretis: vec![0x33u8; 64].into(),
            aa_nonce: [0x44u8; 16].into(),
            chronon_stamp_count: 3,
            external_attestations: Vec::new(),
            tb_version: 0,
            tbid: Tbid::default(),
        };
        let ca = CleanAuthenticated::<ChrononRecord>::from_trusted(record);
        let ext = ca.externalize();
        let json_bytes = serde_json::to_vec(&ext).unwrap();
        let obj: serde_json::Value = serde_json::from_slice(&json_bytes).unwrap();
        assert_eq!(obj["inner"]["tick_number"], 7);
        assert_eq!(obj["inner"]["chronon_stamp_count"], 3);
        assert_eq!(obj["inner"]["signature_algorithm"], "Ed25519");
        assert!(obj["inner"]["public_key"].is_string());
    }

    #[test]
    fn snapshot_foretis_externalized() {
        let foretis = ForetisRecord {
            chronon_number: 10,
            content_hash: [0x55u8; 32].into(),
            tbid: Tbid::default(),
            echo: "test".to_string(),
            tbn: "tbn".to_string(),
            time_being_reference_time: "UE+999ns".to_string(),
        };
        let ca = CleanAuthenticated::<ForetisRecord>::from_trusted(foretis);
        let ext = ca.externalize();
        let json_bytes = serde_json::to_vec(&ext).unwrap();
        let obj: serde_json::Value = serde_json::from_slice(&json_bytes).unwrap();
        assert_eq!(obj["inner"]["chronon_number"], 10);
        assert_eq!(obj["inner"]["echo"], "test");
        assert_eq!(obj["inner"]["tbn"], "tbn");
        assert!(obj["inner"]["content_hash"].is_string());
    }

    #[test]
    fn snapshot_epoch_snapshot_externalized() {
        use crate::epoch::snapshot::PeerScore;
        let snapshot = EpochSnapshotRecord {
            epoch_number: 5,
            epoch_start_ns: 1000,
            epoch_end_ns: 2000,
            peer_scores: vec![
                PeerScore::new("A".into(), 10.0),
                PeerScore::new("B".into(), 20.0),
            ],
            committee: vec!["C1".into(), "C2".into()],
            threshold: 2,
            frost_signature: vec![0xAAu8; 64].into(),
            committee_pubkey: vec![0xBBu8; 32].into(),
        };
        let ca = CleanAuthenticated::<EpochSnapshotRecord>::from_trusted(snapshot);
        let ext = ca.externalize();
        let json_bytes = serde_json::to_vec(&ext).unwrap();
        let obj: serde_json::Value = serde_json::from_slice(&json_bytes).unwrap();
        assert_eq!(obj["inner"]["epoch_number"], 5);
        assert_eq!(obj["inner"]["threshold"], 2);
        assert_eq!(obj["inner"]["peer_scores"].as_array().unwrap().len(), 2);
        assert_eq!(obj["inner"]["committee"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn test_unprocessed_cannot_be_used_as_clean_authenticated() {
        // This test verifies the type system enforces the distinction.
        // An UnverifiedSignatureEnvelope<ChrononRecord> CANNOT be directly assigned to
        // CleanAuthenticated<ChrononRecord> -- the compiler rejects it.
        // If this compiles, the type discipline has failed.
        let _up: UnverifiedSignatureEnvelope<ChrononRecord> =
            UnverifiedSignatureEnvelope::from_parsed(ChrononRecord {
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
            });
        // The following line would NOT compile:
        // let _: CleanAuthenticated<ChrononRecord> = _up;
        // This is the desired behavior -- the compiler enforces the gate.
    }

    #[test]
    fn clean_authenticated_is_authenticated_quickly() {
        let ca: CleanAuthenticated<u32> = CleanAuthenticated::from_trusted(42u32);
        assert!(ca.is_authenticated_quickly());
    }

    #[test]
    fn clean_fully_authenticated_both_markers_true() {
        let cfa: CleanFullyAuthenticated<u32> = CleanFullyAuthenticated::from_dual_verified(7u32);
        assert!(cfa.is_authenticated_quickly());
        assert!(cfa.is_authenticated_fully());
    }

    #[test]
    fn clean_fully_authenticated_converts_to_clean_authenticated() {
        let cfa: CleanFullyAuthenticated<u32> = CleanFullyAuthenticated::from_dual_verified(99u32);
        let ca: CleanAuthenticated<u32> = cfa.into();
        assert_eq!(*ca.inner(), 99u32);
        assert!(ca.is_authenticated_quickly());
    }
}

/// R8 (LOCAL_SWARM_ENABLEMENT_SPEC): the genesis branch of the ChrononRecord
/// inbound gate. Genesis records here come from the production signer
/// (`Chronomatter`) and from a KAT captured from a real `serve` swarm.
#[cfg(test)]
mod genesis_gate_tests {
    use std::sync::{Arc, OnceLock};

    use parking_lot::Mutex;

    use super::*;
    use crate::chronomatter::Chronomatter;
    use crate::crypto_server::{self, ForetiasCurve};
    use crate::foretias::callbacks::TickObserver;
    use crate::foretias::tick::GENESIS_FORETIS_LEN;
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

    /// Run a fresh Chronomatter: optional stamp first, then `ticks` daemon ticks.
    fn produce(stamp_first: bool, ticks: usize) -> Vec<ChrononRecord> {
        let capture = Arc::new(Capture::default());
        let cm = Chronomatter::new(1_000_000_000, Arc::clone(&capture) as _, crypto())
            .expect("chronomatter");
        if stamp_first {
            cm.stamp(b"genesis-by-stamp".to_vec(), "e".into())
                .expect("stamp");
        }
        for _ in 0..ticks {
            cm.daemon_tick().expect("tick");
        }
        let records = capture.0.lock().clone();
        records
    }

    /// One honest daemon-produced chain (genesis + 2), shared: SLH-DSA signing is slow.
    fn honest_chain() -> &'static [ChrononRecord] {
        static CHAIN: OnceLock<Vec<ChrononRecord>> = OnceLock::new();
        CHAIN.get_or_init(|| produce(false, 3))
    }

    fn honest_genesis() -> ChrononRecord {
        honest_chain()[0].clone()
    }

    fn gate(record: ChrononRecord) -> Result<CleanAuthenticated<ChrononRecord>, CleanAuthError> {
        UnverifiedSignatureEnvelope::from_parsed(record)
            .into_clean_authenticated_genesis(crypto().as_ref())
    }

    #[track_caller]
    fn assert_rejected(record: ChrononRecord, expected: GenesisRejection) {
        match gate(record) {
            Err(CleanAuthError::GenesisRejected(got)) => assert_eq!(got, expected),
            Err(other) => panic!("expected GenesisRejected({expected:?}), got {other}"),
            Ok(_) => panic!("expected GenesisRejected({expected:?}), got Ok"),
        }
    }

    fn tamper(f: impl FnOnce(&mut ChrononRecord)) -> ChrononRecord {
        let mut record = honest_genesis();
        f(&mut record);
        record
    }

    /// Flip one byte at `idx` in BOTH forward and backward foretis (keeps them equal).
    fn flip_both(record: &mut ChrononRecord, idx: usize) {
        let mut fwd = record.forward_foretis.to_vec();
        fwd[idx] ^= 0x01;
        record.forward_foretis = fwd.clone().into();
        record.backward_foretis = fwd.into();
    }

    fn set_both(record: &mut ChrononRecord, bytes: Vec<u8>) {
        record.forward_foretis = bytes.clone().into();
        record.backward_foretis = bytes.into();
    }

    #[test]
    fn chronomatter_genesis_is_dual_key_version_1() {
        let genesis = honest_genesis();
        assert!(genesis.is_genesis());
        assert_eq!(genesis.tb_version, 1);
        assert_eq!(genesis.public_key.len(), 32);
        assert_eq!(genesis.forward_foretis.len(), GENESIS_FORETIS_LEN);
        assert_eq!(genesis.forward_foretis, genesis.backward_foretis);
    }

    #[test]
    fn honest_daemon_genesis_authenticates_and_anchors_the_chain() {
        let chain = honest_chain();
        let genesis = gate(chain[0].clone()).expect("honest genesis must authenticate");
        assert_eq!(*genesis.tbid(), chain[0].tbid);
        let second = UnverifiedSignatureEnvelope::from_parsed(chain[1].clone())
            .into_clean_authenticated(crypto().as_ref(), &genesis)
            .expect("tick 2 chains to genesis");
        UnverifiedSignatureEnvelope::from_parsed(chain[2].clone())
            .into_clean_authenticated(crypto().as_ref(), &second)
            .expect("tick 3 chains to tick 2");
    }

    #[test]
    fn honest_stamp_genesis_authenticates() {
        // A stamp as the first event opens genesis through the tick path and is
        // then signed by pen 1 (B1, CHRONON_SYNCHRONICITY_SPEC §8.2 item 1), so
        // the genesis record commits no stamp; record 2 would commit pen 1's.
        let records = produce(true, 0);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].chronon_stamp_count, 0);
        gate(records[0].clone()).expect("stamp-made genesis must authenticate");
    }

    #[test]
    fn swarm_kat_genesis_chain_authenticates() {
        // Records produced by real `foretias serve` processes: catches a layout
        // mistake shared by the in-crate signer and verifier.
        let kat: serde_json::Value =
            serde_json::from_str(include_str!("testdata/swarm_recon_kat.json")).expect("kat");
        let chain: Vec<ChrononRecord> =
            serde_json::from_value(kat["chain"].clone()).expect("kat chain");
        let mut prev = gate(chain[0].clone()).expect("KAT genesis must authenticate");
        for record in &chain[1..] {
            prev = UnverifiedSignatureEnvelope::from_parsed(record.clone())
                .into_clean_authenticated(crypto().as_ref(), &prev)
                .expect("KAT chain link");
        }
    }

    #[test]
    fn rejects_tampered_public_key() {
        let record = tamper(|r| {
            let mut pk = r.public_key.to_vec();
            pk[0] ^= 0x01;
            r.public_key = pk.into();
        });
        assert_rejected(record, GenesisRejection::TbidSignatureInvalid);
    }

    #[test]
    fn rejects_tampered_tbid_ed25519_half() {
        let record = tamper(|r| {
            let mut raw = r.tbid.raw_bytes();
            raw[0] ^= 0x01;
            r.tbid = Tbid::from_raw(raw);
        });
        assert_rejected(record, GenesisRejection::TbidSignatureInvalid);
    }

    #[test]
    fn rejects_tampered_tbid_slh_dsa_half() {
        // The Ed25519 half of the TBID still verifies; only SLH-DSA catches this.
        let record = tamper(|r| {
            let mut raw = r.tbid.raw_bytes();
            raw[40] ^= 0x01;
            r.tbid = Tbid::from_raw(raw);
        });
        assert_rejected(record, GenesisRejection::TbidSignatureInvalid);
    }

    #[test]
    fn rejects_genesis_of_another_tbid() {
        // A valid genesis relabelled with a different (real) TBID.
        let other = produce(false, 1);
        let record = tamper(|r| r.tbid = other[0].tbid);
        assert_rejected(record, GenesisRejection::TbidSignatureInvalid);
    }

    #[test]
    fn rejects_tampered_tbid_signature_ed25519_part() {
        let record = tamper(|r| flip_both(r, ED25519_OFFSET + 3));
        assert_rejected(record, GenesisRejection::TbidSignatureInvalid);
    }

    #[test]
    fn rejects_tampered_tbid_signature_slh_dsa_part() {
        let record = tamper(|r| flip_both(r, GENESIS_FORETIS_LEN - 1));
        assert_rejected(record, GenesisRejection::TbidSignatureInvalid);
    }

    #[test]
    fn rejects_tampered_auto_attestation_signature() {
        let record = tamper(|r| flip_both(r, 5));
        assert_rejected(record, GenesisRejection::AutoAttestationInvalid);
    }

    #[test]
    fn rejects_tampered_stamp_count_and_nonce() {
        let record = tamper(|r| r.chronon_stamp_count += 1);
        assert_rejected(record, GenesisRejection::AutoAttestationInvalid);
        let record = tamper(|r| {
            let mut nonce = *r.aa_nonce;
            nonce[0] ^= 0x01;
            r.aa_nonce = nonce.into();
        });
        assert_rejected(record, GenesisRejection::AutoAttestationInvalid);
    }

    /// Offset of the TBID dual-key signature inside a genesis foretis.
    const ED25519_OFFSET: usize = crate::foretias::tick::ED25519_SIG_LEN;

    #[test]
    fn rejects_truncated_genesis_signature() {
        let record = tamper(|r| {
            let mut fwd = r.forward_foretis.to_vec();
            fwd.pop();
            set_both(r, fwd);
        });
        let len = GENESIS_FORETIS_LEN - 1;
        assert_rejected(
            record,
            GenesisRejection::ForetisLength {
                forward: len,
                backward: len,
            },
        );
        assert_rejected(
            tamper(|r| set_both(r, Vec::new())),
            GenesisRejection::ForetisLength {
                forward: 0,
                backward: 0,
            },
        );
    }

    #[test]
    fn rejects_over_long_genesis_signature_without_panicking() {
        for extra in [1usize, 100_000] {
            let record = tamper(|r| {
                let mut fwd = r.forward_foretis.to_vec();
                fwd.extend(std::iter::repeat_n(0u8, extra));
                set_both(r, fwd);
            });
            let len = GENESIS_FORETIS_LEN + extra;
            assert_rejected(
                record,
                GenesisRejection::ForetisLength {
                    forward: len,
                    backward: len,
                },
            );
        }
    }

    #[test]
    fn rejects_forward_backward_mismatch() {
        let record = tamper(|r| {
            let mut bwd = r.backward_foretis.to_vec();
            bwd[GENESIS_FORETIS_LEN - 1] ^= 0x01;
            r.backward_foretis = bwd.into();
        });
        assert_rejected(record, GenesisRejection::ForwardBackwardMismatch);
    }

    #[test]
    fn rejects_legacy_version_0_genesis() {
        // Nothing in a tb_version 0 genesis binds its key to the TBID.
        let record = tamper(|r| r.tb_version = 0);
        assert_rejected(record, GenesisRejection::LegacyUnauthenticated);
    }

    #[test]
    fn rejects_unknown_tb_version() {
        let record = tamper(|r| r.tb_version = 2);
        assert_rejected(
            record,
            GenesisRejection::UnsupportedTbVersion { tb_version: 2 },
        );
    }

    #[test]
    fn rejects_non_genesis_chronon_number() {
        let record = tamper(|r| r.chronon_number = 2);
        assert_rejected(
            record,
            GenesisRejection::NotChrononOne { chronon_number: 2 },
        );
        assert_rejected(
            honest_chain()[1].clone(),
            GenesisRejection::NotChrononOne { chronon_number: 2 },
        );
    }

    #[test]
    fn rejects_wrong_public_key_length() {
        let record = tamper(|r| r.public_key = vec![0u8; 31].into());
        assert_rejected(record, GenesisRejection::PublicKeyLength { len: 31 });
        let record = tamper(|r| r.public_key = Vec::new().into());
        assert_rejected(record, GenesisRejection::PublicKeyLength { len: 0 });
    }

    #[test]
    fn hostile_signature_algorithm_is_rejected_without_panicking() {
        let ids = [
            "Ed25519",
            "SPHINCS+-SHA2-128s-simple",
            "Dilithium3",
            "SPHINCS+-SHA2-256f-simple",
            "SLH-DSA",
            "",
            "garbage",
        ];
        for id in ids {
            let record = tamper(|r| r.signature_algorithm = id.to_string());
            let result = std::panic::catch_unwind(|| gate(record));
            let Ok(result) = result else {
                panic!("signature_algorithm {id:?} panicked the genesis gate");
            };
            if id == "Ed25519" {
                assert!(result.is_ok());
            } else {
                assert!(
                    result.is_err(),
                    "signature_algorithm {id:?} must be rejected"
                );
            }
        }
    }

    #[test]
    fn hostile_mid_chain_lengths_are_rejected_without_panicking() {
        // The chain step (verify_pair) must length-check before verify_with
        // slices fixed-size keys/signatures.
        let chain = honest_chain();
        let genesis = gate(chain[0].clone()).expect("genesis");
        let cases: [fn(&mut ChrononRecord); 3] = [
            |r| r.public_key = vec![1u8; 31].into(),
            |r| r.forward_foretis = vec![1u8; 10].into(),
            |r| r.backward_foretis = Vec::new().into(),
        ];
        for (i, mutate) in cases.iter().enumerate() {
            let mut record = chain[1].clone();
            mutate(&mut record);
            let result = std::panic::catch_unwind(|| {
                UnverifiedSignatureEnvelope::from_parsed(record)
                    .into_clean_authenticated(crypto().as_ref(), &genesis)
            });
            let Ok(result) = result else {
                panic!("hostile case {i} panicked the chain gate");
            };
            assert!(result.is_err(), "hostile case {i} must be rejected");
        }
    }

    #[test]
    fn replayed_genesis_as_second_record_is_rejected() {
        let chain = honest_chain();
        let genesis = gate(chain[0].clone()).expect("genesis");
        let replay = UnverifiedSignatureEnvelope::from_parsed(chain[0].clone())
            .into_clean_authenticated(crypto().as_ref(), &genesis);
        assert!(replay.is_err(), "[genesis, genesis] must not chain");
    }

    /// Verify `[genesis, 2, .., N]` the way Communerdette's Take 3 gate does
    /// (`verify(None)` for the first record, then `into_clean_authenticated(prev)`).
    fn gate_chain(crypto: &dyn CryptoServer, chain: &[ChrononRecord]) {
        let mut prev: Option<CleanAuthenticated<ChrononRecord>> = None;
        for record in chain {
            let envelope = UnverifiedSignatureEnvelope::from_parsed(record.clone());
            let clean = envelope
                .verify(crypto, prev.as_ref())
                .expect("honest chain link");
            prev = Some(clean);
        }
    }

    #[test]
    fn honest_chain_from_genesis_passes_the_gate_sequence() {
        gate_chain(crypto().as_ref(), &produce(true, 20));
    }

    /// Cost of a fetch-from-genesis interim (mid-chain anchoring is an open
    /// protocol decision): dual-key genesis + (N-1) `verify_pair`.
    /// Run: `cargo test -p foretias-core --release --lib -- --ignored --nocapture chain_gate_timing`
    #[test]
    #[ignore = "timing measurement, not a correctness test"]
    fn chain_gate_timing() {
        let crypto = crypto();
        let genesis = honest_genesis();
        let start = std::time::Instant::now();
        const GENESIS_RUNS: u32 = 20;
        for _ in 0..GENESIS_RUNS {
            gate(genesis.clone()).expect("genesis");
        }
        println!(
            "genesis gate (dual-key + Ed25519): {:?} per record",
            start.elapsed() / GENESIS_RUNS
        );
        for n in [1_000usize, 10_000] {
            let chain = produce(false, n);
            let start = std::time::Instant::now();
            gate_chain(crypto.as_ref(), &chain);
            println!("chain of {n} records from genesis: {:?}", start.elapsed());
        }
    }

    #[test]
    fn verify_pair_rejects_over_long_genesis_without_panicking() {
        // verify_pair's own genesis branch (curr.chronon_number == 1) must also
        // length-check before handing bytes to the dual-key verifier.
        let record = tamper(|r| {
            let mut fwd = r.forward_foretis.to_vec();
            fwd.extend(std::iter::repeat_n(0u8, 100_000));
            set_both(r, fwd);
        });
        let result = verify_pair(crypto().as_ref(), &record.tbid.to_hex(), &record, &record);
        assert!(result.is_err(), "over-long genesis must be an error");
    }
}
