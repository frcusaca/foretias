//! DHT self-registration and peer discovery (LOCAL_SWARM_ENABLEMENT_SPEC R2).
//!
//! Implements the `CLI_SPECIFIED.md` "Known Servers Flow": dial known servers
//! (libp2p host:port), wait (bounded) for the local listen address, then
//! publish a signed `PeerRegistrationRecord` and query the DHT for peers.
//! Registration is retried with bounded exponential backoff until a PUT is
//! confirmed, then refreshed periodically; discovery GETs repeat on every
//! round so late joiners are found.
//!
//! Signing boundary: the record claims the local TBID, so it is signed by the
//! TBID owner (Chronomatter) through [`RegistrationSigner`] — Communerd never
//! signs for another component. Communerd only relays the signed bytes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bon::Builder;
use foretias_core::chronomatter::Chronomatter;
use foretias_core::clock::Clock;
use foretias_core::error::NodeError;
use foretias_core::foretias::types::Tbid;
use libp2p::kad;

use super::capabilities::PeerCapability;
use super::p2p::swarm::SwarmCommand;
use super::PeerRegistrationRecord;

/// Bound on waiting for the swarm to report its listen address.
pub(super) const LISTEN_ADDR_WAIT: Duration = Duration::from_secs(10);
/// First retry delay while registration is unconfirmed.
const BACKOFF_INITIAL: Duration = Duration::from_secs(1);
/// Upper bound on the retry delay while registration is unconfirmed.
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Discovery (GET) period once registration is confirmed.
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(15);
/// Re-publication period for a confirmed registration record.
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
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
    /// Signs the record as the TBID owner.
    signer: Arc<dyn RegistrationSigner>,
}

impl DiscoveryRequest {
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
        let sig = self.signer.sign_registration(&record.canonical_payload())?;
        record.set_signature(sig);
        Ok(record)
    }

    /// Shared discovery key: `/foretias/{ns}/peers/v1`.
    pub(super) fn peers_key(&self) -> kad::RecordKey {
        peers_key(&self.namespace)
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

/// Shared discovery key for `namespace`.
pub(super) fn peers_key(namespace: &str) -> kad::RecordKey {
    kad::RecordKey::new(&format!("/foretias/{namespace}/peers/v1"))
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

/// True when `candidate` is this node's own libp2p listen address.
#[must_use]
pub fn is_self_address(candidate: &libp2p::Multiaddr, local: Option<&libp2p::Multiaddr>) -> bool {
    local.is_some_and(|l| l == candidate)
}

/// Shared state between the registration loop and the gossip event loop.
#[derive(Debug, Default)]
pub(super) struct RegistrationState {
    confirmed: AtomicBool,
}

impl RegistrationState {
    pub(super) fn is_confirmed(&self) -> bool {
        self.confirmed.load(Ordering::Acquire)
    }

    pub(super) fn mark_confirmed(&self) {
        self.confirmed.store(true, Ordering::Release);
    }
}

/// Send one PUT for each registration key. Returns false if the swarm is gone.
pub(super) fn put_registration(
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<SwarmCommand>,
    req: &DiscoveryRequest,
    record: &PeerRegistrationRecord,
    peer_id: libp2p::PeerId,
) -> Result<(), NodeError> {
    let value = serde_json::to_vec(record)
        .map_err(|e| NodeError::Internal(format!("serialize registration record: {e}")))?;
    for key in [req.peers_key(), req.tbid_key()] {
        let kad_record = kad::Record {
            key: key.clone(),
            value: value.clone(),
            publisher: Some(peer_id),
            expires: None,
        };
        cmd_tx
            .send(SwarmCommand::PutRecord {
                key,
                record: kad_record,
            })
            .map_err(|_| NodeError::Internal("swarm command channel closed".into()))?;
    }
    Ok(())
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
    fn self_address_detection() {
        let own: libp2p::Multiaddr = "/ip4/127.0.0.1/tcp/16100".parse().expect("multiaddr");
        let other: libp2p::Multiaddr = "/ip4/127.0.0.1/tcp/16101".parse().expect("multiaddr");
        assert!(is_self_address(&own, Some(&own)));
        assert!(!is_self_address(&other, Some(&own)));
        assert!(!is_self_address(&own, None));
    }
}
