//! DHT self-registration and peer discovery (LOCAL_SWARM_ENABLEMENT_SPEC R2, D8).
//!
//! Implements the `CLI_SPECIFIED.md` "Known Servers Flow": dial known servers
//! (libp2p host:port), wait (bounded) for the local listen address, then
//! publish a signed `PeerRegistrationRecord` and query the DHT for peers.
//! Registration is retried with bounded exponential backoff until a PUT is
//! confirmed, then refreshed periodically; discovery repeats on every round so
//! late joiners are found.
//!
//! # Key layout (D8)
//!
//! Every family must be discoverable, so no two families ever write the same
//! record key (a single shared key is last-writer-wins on every storing node):
//!
//! | Key | Kademlia store | Value |
//! |-----|----------------|-------|
//! | `/foretias/{ns}/registry/v1` | provider records | none: each registered node `start_providing`s it |
//! | `/foretias/{ns}/peer/{peer_id}/v1` | value record | that node's signed registration record |
//! | `/foretias/{ns}/tbid/{tbid}/v1` | value record | same record, for TBID → route lookups |
//!
//! Discovery: `get_providers(registry)` → for each provider, `get_record` its
//! per-peer key → [`accept_peer_record`] (size cap, strict decode, signature by
//! the claimed TBID's owner over `canonical_payload()`, record `peer_id` must
//! equal the key's PeerId) → admit. Provider and value records both expire
//! after [`REGISTRATION_TTL`] unless re-published every [`REFRESH_INTERVAL`],
//! so departed families age out of the DHT.
//!
//! Signing boundary: the record claims the local TBID, so it is signed by the
//! TBID owner (Chronomatter) through [`RegistrationSigner`] — Communerd never
//! signs for another component. Communerd only relays the signed bytes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use bon::Builder;
use foretias_core::chronomatter::Chronomatter;
use foretias_core::clock::Clock;
use foretias_core::error::NodeError;
use foretias_core::foretias::types::Tbid;
use libp2p::kad;

use super::capabilities::PeerCapability;
use super::p2p::swarm::SwarmCommand;
use super::{validate_peer_registration, PeerRegistrationRecord};
use foretias_core::crypto_server::CryptoServer;

/// Bound on waiting for the swarm to report its listen address.
pub(super) const LISTEN_ADDR_WAIT: Duration = Duration::from_secs(10);
/// First retry delay while registration is unconfirmed.
const BACKOFF_INITIAL: Duration = Duration::from_secs(1);
/// Upper bound on the retry delay while registration is unconfirmed.
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Discovery (GET) period once registration is confirmed.
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(15);
/// Re-publication period for a confirmed registration (records and provider).
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
/// Lifetime of registration value records and registry provider records.
///
/// Five refresh periods: a live family survives four lost refreshes, while a
/// departed family ages out of the DHT within five minutes.
pub const REGISTRATION_TTL: Duration = Duration::from_secs(5 * 60);
/// Provider records kept per key by each storing node.
///
/// libp2p's default (K = 20) silently drops further providers once full, which
/// would cap discoverable families at 20. 64 covers the 24-peer Toppoli scale
/// with margin while keeping a GET_PROVIDERS reply well under the 16 KiB
/// Kademlia packet limit.
pub const MAX_PROVIDERS_PER_KEY: usize = 64;
/// Upper bound on an encoded registration record accepted from the DHT.
///
/// An honest record is a few hundred bytes; the cap keeps a hostile value
/// (Kademlia allows up to 65 KiB) from reaching the JSON decoder.
pub const MAX_REGISTRATION_RECORD_BYTES: usize = 4096;
/// Ed25519 signature length — the fast-key prefix of a TBID signature.
const ED25519_SIG_LEN: usize = 64;

/// Signs DHT registration records on behalf of the TBID they claim.
///
/// Implementations must produce an Ed25519 signature that verifies under the
/// first 32 bytes of the claimed TBID (see `validate_peer_registration`).
pub trait RegistrationSigner: Send + Sync {
    /// Sign `canonical` (a record's `canonical_payload()`).
    ///
    /// # Errors
    /// Returns an error when the TBID signing key is unavailable or signing fails.
    fn sign_registration(&self, canonical: &[u8]) -> Result<Vec<u8>, NodeError>;
}

impl RegistrationSigner for Chronomatter {
    /// The Chronomatter owns the TBID key; only its Ed25519 fast-key portion is
    /// used so the record stays small and verifiable by `verify_with(Ed25519)`.
    // SIGN(local-tbid, fast-key)
    fn sign_registration(&self, canonical: &[u8]) -> Result<Vec<u8>, NodeError> {
        let combined = self.sign_tbid_message(canonical)?;
        combined
            .as_bytes()
            .get(..ED25519_SIG_LEN)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| NodeError::Internal("TBID signature shorter than Ed25519".into()))
    }
}

/// Everything needed to register this node in the DHT and discover peers.
#[derive(Builder)]
pub struct DiscoveryRequest {
    /// Known servers as libp2p `host:port` (CLI `--known-servers`).
    known_servers: Vec<String>,
    /// DHT namespace (`--dht-namespace`).
    namespace: String,
    /// TBID claimed by the registration record.
    tbid: Tbid,
    /// Chronon period advertised in the record.
    chronon_ns: u64,
    /// JSON-RPC address advertised in the record.
    json_rpc_addr: String,
    /// Cap on the peer pool size reachable through discovery.
    max_peers: usize,
    /// Signs the record as the TBID owner. `None` makes the node discover-only:
    /// a node without its TBID signing key (dormant, verify-only) cannot produce
    /// a valid registration, so it never publishes one.
    signer: Option<Arc<dyn RegistrationSigner>>,
}

impl DiscoveryRequest {
    /// Whether this node can sign (and so publish) its registration record.
    pub(super) fn can_register(&self) -> bool {
        self.signer.is_some()
    }

    pub(super) fn known_servers(&self) -> &[String] {
        &self.known_servers
    }

    pub(super) fn json_rpc_addr(&self) -> &str {
        &self.json_rpc_addr
    }

    pub(super) fn max_peers(&self) -> usize {
        self.max_peers
    }

    /// Build and sign the registration record for `multiaddr`.
    pub(super) fn signed_record(
        &self,
        peer_id: libp2p::PeerId,
        multiaddr: &libp2p::Multiaddr,
        registered_at_ns: u64,
    ) -> Result<PeerRegistrationRecord, NodeError> {
        let mut record = PeerRegistrationRecord::new(
            peer_id.to_string(),
            self.tbid.to_hex(),
            multiaddr.to_string(),
            self.json_rpc_addr.clone(),
            self.chronon_ns,
            registered_at_ns,
            vec![PeerCapability::AttestWilling],
        );
        let signer = self.signer.as_ref().ok_or_else(|| {
            NodeError::Internal("no TBID signing key: discover-only node cannot register".into())
        })?;
        let sig = signer.sign_registration(&record.canonical_payload())?;
        record.set_signature(sig);
        Ok(record)
    }

    /// Provider key every registered node of this namespace provides.
    pub(super) fn registry_key(&self) -> kad::RecordKey {
        registry_key(&self.namespace)
    }

    /// This node's own registration record key.
    pub(super) fn peer_key(&self, peer_id: &libp2p::PeerId) -> kad::RecordKey {
        peer_record_key(&self.namespace, peer_id)
    }

    /// Per-TBID index key: `/foretias/{ns}/tbid/{tbid}/v1`.
    pub(super) fn tbid_key(&self) -> kad::RecordKey {
        kad::RecordKey::new(&format!(
            "/foretias/{}/tbid/{}/v1",
            self.namespace,
            self.tbid.to_hex()
        ))
    }
}

const KEY_PREFIX: &str = "/foretias/";
const PEER_SEGMENT: &str = "/peer/";
const KEY_VERSION_SUFFIX: &str = "/v1";

/// Registry provider key for `namespace`: `/foretias/{ns}/registry/v1`.
#[must_use]
pub fn registry_key(namespace: &str) -> kad::RecordKey {
    kad::RecordKey::new(&format!(
        "{KEY_PREFIX}{namespace}/registry{KEY_VERSION_SUFFIX}"
    ))
}

/// Registration record key for `peer_id`: `/foretias/{ns}/peer/{peer_id}/v1`.
#[must_use]
pub fn peer_record_key(namespace: &str, peer_id: &libp2p::PeerId) -> kad::RecordKey {
    kad::RecordKey::new(&format!(
        "{KEY_PREFIX}{namespace}{PEER_SEGMENT}{peer_id}{KEY_VERSION_SUFFIX}"
    ))
}

/// The PeerId a registration record key belongs to, if `key` has that shape.
///
/// Inverse of [`peer_record_key`] for any namespace; `None` for every other key
/// (TBID index, family, capability, legacy `/peers/v1`).
#[must_use]
pub fn peer_record_key_owner(key: &kad::RecordKey) -> Option<libp2p::PeerId> {
    let key = std::str::from_utf8(key.as_ref()).ok()?;
    let rest = key
        .strip_prefix(KEY_PREFIX)?
        .strip_suffix(KEY_VERSION_SUFFIX)?;
    let (namespace, peer) = rest.rsplit_once(PEER_SEGMENT)?;
    if namespace.is_empty() {
        return None;
    }
    peer.parse().ok()
}

/// Why a DHT registration value was not admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordRejection {
    /// Larger than [`MAX_REGISTRATION_RECORD_BYTES`].
    Oversized,
    /// Not a JSON-encoded `PeerRegistrationRecord`.
    Undecodable,
    /// Failed structural or signature validation (`validate_peer_registration`).
    Invalid,
    /// Validly signed, but for a different PeerId than the key it was stored
    /// under (e.g. a replayed record of another family).
    KeyMismatch,
    /// The local node's own record.
    OwnRecord,
}

/// Decode and validate one registration value stored under `key_owner`'s key.
///
/// Every check runs before any field is trusted; a hostile value is reported,
/// never propagated as a panic, so the DHT event loop keeps running.
///
/// # Errors
/// Returns the [`RecordRejection`] reason when the value must be skipped.
pub fn accept_peer_record(
    value: &[u8],
    key_owner: &libp2p::PeerId,
    crypto: &dyn CryptoServer,
    local_peer_id: Option<&libp2p::PeerId>,
) -> Result<PeerRegistrationRecord, RecordRejection> {
    if value.len() > MAX_REGISTRATION_RECORD_BYTES {
        return Err(RecordRejection::Oversized);
    }
    let record = serde_json::from_slice::<PeerRegistrationRecord>(value)
        .map_err(|_| RecordRejection::Undecodable)?;
    if !matches!(validate_peer_registration(&record, crypto), Ok(true)) {
        return Err(RecordRejection::Invalid);
    }
    if record.peer_id() != key_owner.to_string() {
        return Err(RecordRejection::KeyMismatch);
    }
    if local_peer_id == Some(key_owner) {
        return Err(RecordRejection::OwnRecord);
    }
    Ok(record)
}

/// Delay policy for the registration loop.
///
/// Unconfirmed: exponential backoff from 1 s, capped at 30 s. Confirmed: GET
/// every 15 s and re-PUT every 60 s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationSchedule {
    backoff: Duration,
    since_put: Duration,
}

impl Default for RegistrationSchedule {
    fn default() -> Self {
        Self {
            backoff: BACKOFF_INITIAL,
            since_put: Duration::ZERO,
        }
    }
}

impl RegistrationSchedule {
    /// Whether this round must (re-)publish the record.
    #[must_use]
    pub fn should_put(&self, confirmed: bool) -> bool {
        !confirmed || self.since_put >= REFRESH_INTERVAL
    }

    /// Record that a PUT was issued this round.
    pub fn put_issued(&mut self) {
        self.since_put = Duration::ZERO;
    }

    /// Delay before the next round, advancing the backoff state.
    #[must_use]
    pub fn next_delay(&mut self, confirmed: bool) -> Duration {
        let delay = if confirmed {
            self.backoff = BACKOFF_INITIAL;
            DISCOVERY_INTERVAL
        } else {
            let d = self.backoff;
            self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
            d
        };
        self.since_put = self.since_put.saturating_add(delay);
        delay
    }
}

/// Whether a registration round runs at the settled cadence (no dials,
/// periodic discovery GETs).
///
/// A registering node settles once its PUT is confirmed. A discover-only node
/// never PUTs, so it settles once it has a libp2p connection; until then it
/// keeps dialing known servers with backoff.
#[must_use]
pub fn round_settled(can_register: bool, registration_confirmed: bool, connected: bool) -> bool {
    if can_register {
        registration_confirmed
    } else {
        connected
    }
}

/// True when `candidate` is this node's own libp2p listen address.
#[must_use]
pub fn is_self_address(candidate: &libp2p::Multiaddr, local: Option<&libp2p::Multiaddr>) -> bool {
    local.is_some_and(|l| l == candidate)
}

/// Shared state between the registration loop and the gossip event loop.
#[derive(Debug, Default)]
pub(super) struct RegistrationState {
    confirmed: AtomicBool,
    /// This node's registration record key, set once the loop starts.
    own_key: OnceLock<kad::RecordKey>,
}

impl RegistrationState {
    pub(super) fn is_confirmed(&self) -> bool {
        self.confirmed.load(Ordering::Acquire)
    }

    /// Remember which record key confirms registration (first call wins).
    pub(super) fn set_own_key(&self, key: kad::RecordKey) {
        let _ = self.own_key.set(key);
    }

    /// Mark registration confirmed if `put_ok_key` is this node's record key.
    ///
    /// Returns true only on the transition to confirmed.
    pub(super) fn confirm_put(&self, put_ok_key: &kad::RecordKey) -> bool {
        if self.own_key.get() != Some(put_ok_key) {
            return false;
        }
        !self.confirmed.swap(true, Ordering::AcqRel)
    }
}

/// The DHT value records publishing `record`, each expiring at `expires`.
///
/// One record under this node's per-peer key (discovery) and one under its
/// TBID key (TBID → route lookups); never a key shared with other families.
pub(super) fn registration_records(
    req: &DiscoveryRequest,
    record: &PeerRegistrationRecord,
    peer_id: libp2p::PeerId,
    expires: Instant,
) -> Result<Vec<kad::Record>, NodeError> {
    let value = serde_json::to_vec(record)
        .map_err(|e| NodeError::Internal(format!("serialize registration record: {e}")))?;
    Ok([req.peer_key(&peer_id), req.tbid_key()]
        .into_iter()
        .map(|key| kad::Record {
            key,
            value: value.clone(),
            publisher: Some(peer_id),
            expires: Some(expires),
        })
        .collect())
}

/// Publish (or refresh) this node's registration: both value records plus the
/// registry provider record.
pub(super) fn put_registration(
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<SwarmCommand>,
    req: &DiscoveryRequest,
    record: &PeerRegistrationRecord,
    peer_id: libp2p::PeerId,
) -> Result<(), NodeError> {
    let closed = || NodeError::Internal("swarm command channel closed".into());
    let expires = Instant::now() + REGISTRATION_TTL;
    for kad_record in registration_records(req, record, peer_id, expires)? {
        cmd_tx
            .send(SwarmCommand::PutRecord {
                key: kad_record.key.clone(),
                record: kad_record,
            })
            .map_err(|_| closed())?;
    }
    cmd_tx
        .send(SwarmCommand::Provide {
            key: req.registry_key(),
        })
        .map_err(|_| closed())
}

/// Current wall-clock nanoseconds for `registered_at_ns` (observation time).
pub(super) fn registered_at(clock: &dyn Clock) -> u64 {
    clock.now_ns().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconfirmed_backoff_doubles_and_caps() {
        let mut s = RegistrationSchedule::default();
        let delays: Vec<u64> = (0..8).map(|_| s.next_delay(false).as_secs()).collect();
        assert_eq!(delays, vec![1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[test]
    fn unconfirmed_always_puts() {
        let mut s = RegistrationSchedule::default();
        assert!(s.should_put(false));
        s.put_issued();
        let _ = s.next_delay(false);
        assert!(s.should_put(false));
    }

    #[test]
    fn confirmed_discovers_periodically_and_refreshes_every_minute() {
        let mut s = RegistrationSchedule::default();
        s.put_issued();
        assert_eq!(s.next_delay(true), DISCOVERY_INTERVAL);
        assert!(!s.should_put(true), "no re-PUT 15 s after a PUT");
        let _ = s.next_delay(true);
        let _ = s.next_delay(true);
        let _ = s.next_delay(true);
        assert!(s.should_put(true), "re-PUT once 60 s have elapsed");
        s.put_issued();
        assert!(!s.should_put(true));
    }

    #[test]
    fn backoff_resets_after_confirmation() {
        let mut s = RegistrationSchedule::default();
        let _ = s.next_delay(false);
        let _ = s.next_delay(false);
        let _ = s.next_delay(true);
        assert_eq!(s.next_delay(false), BACKOFF_INITIAL);
    }

    #[test]
    fn registering_node_settles_only_on_confirmed_put() {
        assert!(!round_settled(true, false, true));
        assert!(round_settled(true, true, false));
    }

    #[test]
    fn discover_only_node_settles_once_connected() {
        assert!(!round_settled(false, false, false));
        assert!(round_settled(false, false, true));
        // A discover-only node never confirms a PUT; confirmation is ignored.
        assert!(!round_settled(false, true, false));
    }

    #[test]
    fn discover_only_settled_cadence_is_periodic_discovery() {
        let mut s = RegistrationSchedule::default();
        let settled = round_settled(false, false, true);
        assert_eq!(s.next_delay(settled), DISCOVERY_INTERVAL);
        assert_eq!(s.next_delay(settled), DISCOVERY_INTERVAL);
    }

    struct NoSigner;
    impl RegistrationSigner for NoSigner {
        fn sign_registration(&self, _canonical: &[u8]) -> Result<Vec<u8>, NodeError> {
            Ok(vec![0u8; ED25519_SIG_LEN])
        }
    }

    fn request(signer: Option<Arc<dyn RegistrationSigner>>) -> DiscoveryRequest {
        DiscoveryRequest::builder()
            .known_servers(Vec::new())
            .namespace("test".into())
            .tbid(Tbid::from_raw([1u8; 96]))
            .chronon_ns(1)
            .json_rpc_addr("127.0.0.1:6600".into())
            .max_peers(1)
            .maybe_signer(signer)
            .build()
    }

    #[test]
    fn discover_only_request_cannot_sign_a_record() {
        let peer = libp2p::PeerId::random();
        let addr: libp2p::Multiaddr = "/ip4/127.0.0.1/tcp/16600".parse().expect("multiaddr");
        let without = request(None);
        assert!(!without.can_register());
        assert!(without.signed_record(peer, &addr, 1).is_err());
        let with = request(Some(Arc::new(NoSigner)));
        assert!(with.can_register());
        assert!(with.signed_record(peer, &addr, 1).is_ok());
    }

    // ── D8: key layout ───────────────────────────────────────────────────────

    #[test]
    fn peer_record_key_round_trips_to_its_owner() {
        let peer = libp2p::PeerId::random();
        for ns in ["mainnet", "dev/with/slashes", "a"] {
            let key = peer_record_key(ns, &peer);
            assert_eq!(peer_record_key_owner(&key), Some(peer), "namespace {ns}");
        }
    }

    #[test]
    fn distinct_families_never_share_a_record_key() {
        let a = libp2p::PeerId::random();
        let b = libp2p::PeerId::random();
        assert_ne!(peer_record_key("ns", &a), peer_record_key("ns", &b));
        assert_ne!(registry_key("ns"), peer_record_key("ns", &a));
        assert_ne!(
            registry_key("ns"),
            kad::RecordKey::new(&"/foretias/ns/peers/v1"),
            "the registry is a provider key, not the legacy shared record key"
        );
    }

    #[test]
    fn non_registration_keys_have_no_owner() {
        let peer = libp2p::PeerId::random();
        for key in [
            "/foretias/ns/peers/v1".to_string(),
            "/foretias/ns/registry/v1".to_string(),
            format!("/foretias/ns/tbid/{}/v1", "ab".repeat(96)),
            format!("/foretias/ns/family/{}/v1", "ab".repeat(96)),
            "/foretias/ns/peer/not-a-peer-id/v1".to_string(),
            format!("/foretias//peer/{peer}/v1"),
            format!("/foretias/peer/{peer}/v1"),
            format!("/foretias/ns/peer/{peer}/v2"),
            format!("/other/ns/peer/{peer}/v1"),
        ] {
            let key = kad::RecordKey::new(&key);
            assert_eq!(peer_record_key_owner(&key), None, "{key:?}");
        }
        let non_utf8 = kad::RecordKey::new(&vec![0xFFu8, 0xFE, 0x00]);
        assert_eq!(peer_record_key_owner(&non_utf8), None);
    }

    // ── D8: record validation on the new key layout ──────────────────────────

    struct Family {
        crypto: Box<dyn CryptoServer>,
        tbid: Tbid,
    }

    impl Family {
        fn new() -> Self {
            use foretias_core::crypto_server::{new_software, CryptoPublicKey, ForetiasCurve};
            let crypto = new_software(ForetiasCurve::Ed25519).expect("libsodium");
            let CryptoPublicKey::Ed25519(pk) = crypto.public_key() else {
                panic!("software crypto must expose an Ed25519 key");
            };
            let mut raw = [0u8; 96];
            raw[..32].copy_from_slice(&pk.bytes);
            Self {
                crypto,
                tbid: Tbid::from_raw(raw),
            }
        }

        fn record(&self, peer: &libp2p::PeerId) -> PeerRegistrationRecord {
            let mut r = PeerRegistrationRecord::new(
                peer.to_string(),
                self.tbid.to_hex(),
                "/ip4/127.0.0.1/tcp/47390".into(),
                "127.0.0.1:47391".into(),
                1,
                1,
                vec![PeerCapability::AttestWilling],
            );
            let sig = self.crypto.sign(&r.canonical_payload()).expect("sign");
            r.set_signature(sig.bytes.to_vec());
            r
        }

        fn value(&self, peer: &libp2p::PeerId) -> Vec<u8> {
            serde_json::to_vec(&self.record(peer)).expect("encode")
        }
    }

    #[test]
    fn valid_record_under_its_own_key_is_accepted() {
        let fam = Family::new();
        let peer = libp2p::PeerId::random();
        let rec = accept_peer_record(&fam.value(&peer), &peer, fam.crypto.as_ref(), None)
            .expect("valid record accepted");
        assert_eq!(rec.tbid(), fam.tbid.to_hex());
    }

    #[test]
    fn replayed_record_under_another_peers_key_is_rejected() {
        let fam = Family::new();
        let honest = libp2p::PeerId::random();
        let attacker = libp2p::PeerId::random();
        assert_eq!(
            accept_peer_record(&fam.value(&honest), &attacker, fam.crypto.as_ref(), None)
                .map(|_| ()),
            Err(RecordRejection::KeyMismatch)
        );
    }

    #[test]
    fn own_record_is_not_admitted() {
        let fam = Family::new();
        let me = libp2p::PeerId::random();
        assert_eq!(
            accept_peer_record(&fam.value(&me), &me, fam.crypto.as_ref(), Some(&me)).map(|_| ()),
            Err(RecordRejection::OwnRecord)
        );
    }

    #[test]
    fn hostile_values_are_rejected_without_panicking() {
        let fam = Family::new();
        let other = Family::new();
        let peer = libp2p::PeerId::random();
        let crypto = fam.crypto.as_ref();

        let mut unsigned = fam.record(&peer);
        unsigned.set_signature(Vec::new());
        let mut short_sig = fam.record(&peer);
        short_sig.set_signature(vec![7u8; 10]);
        let mut long_sig = fam.record(&peer);
        long_sig.set_signature(vec![7u8; 200]);
        let mut tampered = fam.record(&peer);
        let sig = tampered.signature().to_vec();
        tampered.set_json_rpc("10.6.6.6:1".into());
        tampered.set_signature(sig);
        let mut foreign_signer = fam.record(&peer);
        let sig = other
            .crypto
            .sign(&foreign_signer.canonical_payload())
            .expect("sign");
        foreign_signer.set_signature(sig.bytes.to_vec());
        let mut short_tbid = fam.record(&peer);
        short_tbid.tbid = fam.tbid.to_hex()[..64].to_string();
        let mut padded = serde_json::to_vec(&fam.record(&peer)).expect("encode");
        padded.extend(std::iter::repeat_n(b' ', MAX_REGISTRATION_RECORD_BYTES));

        let enc = |r: &PeerRegistrationRecord| serde_json::to_vec(r).expect("encode");
        let cases: Vec<(&str, Vec<u8>, RecordRejection)> = vec![
            ("empty", Vec::new(), RecordRejection::Undecodable),
            (
                "garbage",
                b"\x00\xffnot json".to_vec(),
                RecordRejection::Undecodable,
            ),
            (
                "json array",
                b"[1,2,3]".to_vec(),
                RecordRejection::Undecodable,
            ),
            (
                "oversized",
                vec![b'{'; 65 * 1024],
                RecordRejection::Oversized,
            ),
            (
                "valid but padded past cap",
                padded,
                RecordRejection::Oversized,
            ),
            (
                "unsigned (legacy)",
                enc(&unsigned),
                RecordRejection::Invalid,
            ),
            ("short signature", enc(&short_sig), RecordRejection::Invalid),
            ("long signature", enc(&long_sig), RecordRejection::Invalid),
            (
                "tampered after signing",
                enc(&tampered),
                RecordRejection::Invalid,
            ),
            (
                "signed by another TBID",
                enc(&foreign_signer),
                RecordRejection::Invalid,
            ),
            ("truncated TBID", enc(&short_tbid), RecordRejection::Invalid),
        ];
        for (name, value, want) in cases {
            assert_eq!(
                accept_peer_record(&value, &peer, crypto, None).map(|_| ()),
                Err(want),
                "{name}"
            );
        }
    }

    // ── D8/D9: refresh and expiry ────────────────────────────────────────────

    #[test]
    fn registration_outlives_several_missed_refreshes_then_expires() {
        assert!(REGISTRATION_TTL >= 4 * REFRESH_INTERVAL);
        assert!(REGISTRATION_TTL <= Duration::from_secs(10 * 60));
    }

    #[test]
    fn registration_records_use_per_family_keys_and_expire() {
        let fam = Family::new();
        let peer = libp2p::PeerId::random();
        let req = request(None);
        let record = fam.record(&peer);
        let expires = Instant::now() + REGISTRATION_TTL;
        let records = registration_records(&req, &record, peer, expires).expect("records");
        let keys: Vec<_> = records.iter().map(|r| r.key.clone()).collect();
        assert_eq!(keys, vec![req.peer_key(&peer), req.tbid_key()]);
        assert_eq!(peer_record_key_owner(&keys[0]), Some(peer));
        for r in &records {
            assert_eq!(r.expires, Some(expires), "every record must expire");
            assert_eq!(r.publisher, Some(peer));
            assert_eq!(
                accept_peer_record(&r.value, &peer, fam.crypto.as_ref(), None).map(|_| ()),
                Ok(()),
                "published value validates under its key owner"
            );
        }
    }

    #[test]
    fn put_registration_refreshes_records_and_provider() {
        let fam = Family::new();
        let peer = libp2p::PeerId::random();
        let req = request(None);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        put_registration(&tx, &req, &fam.record(&peer), peer).expect("put");
        let mut puts = Vec::new();
        let mut provides = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                SwarmCommand::PutRecord { key, record } => {
                    assert!(record.expires.is_some());
                    puts.push(key);
                }
                SwarmCommand::Provide { key } => provides.push(key),
                _ => panic!("unexpected swarm command"),
            }
        }
        assert_eq!(puts, vec![req.peer_key(&peer), req.tbid_key()]);
        assert_eq!(provides, vec![registry_key("test")]);
    }

    #[test]
    fn only_own_record_put_confirms_registration_once() {
        let me = libp2p::PeerId::random();
        let state = RegistrationState::default();
        let own = peer_record_key("ns", &me);
        assert!(!state.confirm_put(&own), "no key set yet");
        state.set_own_key(own.clone());
        assert!(!state.confirm_put(&peer_record_key("ns", &libp2p::PeerId::random())));
        assert!(!state.confirm_put(&kad::RecordKey::new(&"/foretias/ns/peers/v1")));
        assert!(!state.is_confirmed());
        assert!(state.confirm_put(&own), "transition to confirmed");
        assert!(!state.confirm_put(&own), "already confirmed");
        assert!(state.is_confirmed());
    }

    #[test]
    fn self_address_detection() {
        let own: libp2p::Multiaddr = "/ip4/127.0.0.1/tcp/16100".parse().expect("multiaddr");
        let other: libp2p::Multiaddr = "/ip4/127.0.0.1/tcp/16101".parse().expect("multiaddr");
        assert!(is_self_address(&own, Some(&own)));
        assert!(!is_self_address(&other, Some(&own)));
        assert!(!is_self_address(&own, None));
    }
}
