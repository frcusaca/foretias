//! Communerd — orchestrator for all extra-family P2P communication.
//!
//! A Communerd is a communard of a time family commune where timing information
//! is shared in communal communion between families, AND he's a nerd about communications.

pub mod capabilities;
mod chain_anchor;
mod communerdette;
pub mod dht_peer_source;
pub mod json_rpc_transport;
pub mod libp2p_transport;
pub mod p2p;
pub mod peer_pool;
pub mod registration;
#[cfg(test)]
mod tbid_proof_handler_tests;
pub mod tiers;
pub mod transport;

pub use communerdette::{
    ActiveRoute, CommunerdetteLine, CommunerdetteStats, CommunerdetteStatusSummary,
    TbidBindingStatus,
};
pub use registration::{DiscoveryRequest, RegistrationSigner};
pub use tiers::{CommunerdP2P, CommunerdServer};

use bon::Builder;
use dashmap::DashMap;
use rand::seq::SliceRandom;
use std::sync::{Arc, OnceLock};

use foretias_core::clock::{Clock, SystemClock};
use foretias_core::collision::{CollisionDetector, CollisionEvent};
use foretias_core::config::CommunerdConfig;
use foretias_core::core::bindings::ForetiasPubKey32;
use foretias_core::crypto_server::{new_software, CryptoServer, ForetiasCurve};
use foretias_core::error::NodeError;
use foretias_core::foretias::callbacks::{
    CommunityQuery, CommunityResponse, PeerAddr as CorePeerAddr, PeerChangeCallback, PeerMessenger,
    TransportError as CoreTransportError,
};
#[allow(unused_imports)]
use foretias_core::foretias::clean_auth::{
    CleanAuthenticated, CleanFullyAuthenticated, UnverifiedSignatureEnvelope,
};
use foretias_core::foretias::family_record::FamilyRecord;
use foretias_core::foretias::tick::{ChrononRecord, ForetisRecord};
use foretias_core::foretias::types::Tbid;

use self::communerdette::Communerdette;

use self::capabilities::PeerCapability;
use self::json_rpc_transport::JsonRpcTransport;
use self::libp2p_transport::Libp2pTransport;
use self::p2p::events::NetworkEvent;
use self::p2p::swarm::{build_and_spawn_swarm, CommunerdRpcHandler, SwarmCommand};
use self::peer_pool::PeerPool;
use self::registration::{RegistrationSchedule, RegistrationState};
use self::transport::{PeerAddr, PeerTransport, TransportError};
use crate::calendar::Calendar;
use crate::probity::{handle_gossip_message, ProbityReportRecord, ProbityStore};
use libp2p::kad;
use std::collections::HashMap;

/// Type alias for pending DHT lookup responses (peer registration records).
type PendingLookupMap = Arc<
    parking_lot::Mutex<
        HashMap<kad::RecordKey, tokio::sync::oneshot::Sender<Option<PeerRegistrationRecord>>>,
    >,
>;

/// Type alias for pending DHT family lookup responses (raw bytes).
type PendingFamilyLookupMap =
    Arc<parking_lot::Mutex<HashMap<kad::RecordKey, tokio::sync::oneshot::Sender<Option<Vec<u8>>>>>>;

/// Configuration for the gossip event loop.
#[derive(Builder)]
pub struct GossipLoopConfig {
    /// Event receiver for network events.
    pub events: tokio::sync::mpsc::UnboundedReceiver<NetworkEvent>,
    /// Command sender for swarm commands.
    pub cmd_tx: Option<tokio::sync::mpsc::UnboundedSender<SwarmCommand>>,
    /// Probity store for reputation tracking.
    pub probity_store: Arc<ProbityStore>,
    /// Cryptographic server for signing and verification.
    pub crypto: Arc<dyn CryptoServer>,
    /// Clock for timestamp generation.
    pub clock: Arc<dyn Clock>,
    /// Collision detector for identity collision detection.
    pub detector: Option<Arc<CollisionDetector>>,
    /// Peer pool for managing peer connections.
    pub peer_pool: PeerPool,
    /// TBID index for peer registration records.
    pub tbid_index: Arc<parking_lot::RwLock<HashMap<String, PeerRegistrationRecord>>>,
    /// Pending DHT lookup responses.
    pub pending_lookups: PendingLookupMap,
    /// Pending DHT family lookup responses.
    pub pending_family_lookups: PendingFamilyLookupMap,
    /// Communerd reference for accessing communerdette and other resources.
    pub communerd: Communerd,
}

impl GossipLoopConfig {
    /// Create a new GossipLoopConfig from the given parameters.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        events: tokio::sync::mpsc::UnboundedReceiver<NetworkEvent>,
        cmd_tx: Option<tokio::sync::mpsc::UnboundedSender<SwarmCommand>>,
        probity_store: Arc<ProbityStore>,
        crypto: Arc<dyn CryptoServer>,
        clock: Arc<dyn Clock>,
        detector: Option<Arc<CollisionDetector>>,
        peer_pool: PeerPool,
        tbid_index: Arc<parking_lot::RwLock<HashMap<String, PeerRegistrationRecord>>>,
        pending_lookups: PendingLookupMap,
        pending_family_lookups: PendingFamilyLookupMap,
        communerd: Communerd,
    ) -> Self {
        Self {
            events,
            cmd_tx,
            probity_store,
            crypto,
            clock,
            detector,
            peer_pool,
            tbid_index,
            pending_lookups,
            pending_family_lookups,
            communerd,
        }
    }
}

/// Peer registration record stored in the DHT for self-registration and peer discovery.
///
/// The `signature` field is an Ed25519 signature over `canonical_payload()` produced
/// by the TBID owner's signing key. Records without a signature are rejected
/// (D8: the legacy unsigned-record window is closed).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PeerRegistrationRecord {
    pub(crate) peer_id: String,
    pub(crate) tbid: String,
    pub(crate) multiaddr: String,
    pub(crate) json_rpc: String,
    pub(crate) chronon_ns: u64,
    pub(crate) registered_at_ns: u64,
    #[serde(default = "default_capabilities")]
    pub(crate) capabilities: Vec<PeerCapability>,
    /// Ed25519 signature over canonical_payload(). `#[serde(default)]` lets a
    /// legacy un-signed record deserialize so validation can reject it by name.
    #[serde(default)]
    pub(crate) signature: Vec<u8>,
}

fn default_capabilities() -> Vec<PeerCapability> {
    vec![PeerCapability::AttestWilling]
}

/// Phase 3.1: DHT bridge.
#[allow(dead_code)]
fn capability_discriminant(cap: &PeerCapability) -> u8 {
    match cap {
        PeerCapability::AttestWilling => 1,
        PeerCapability::MirrorWilling => 2,
        PeerCapability::VerifierWilling => 3,
    }
}

impl PeerRegistrationRecord {
    pub fn new(
        peer_id: String,
        tbid: String,
        multiaddr: String,
        json_rpc: String,
        chronon_ns: u64,
        registered_at_ns: u64,
        capabilities: Vec<PeerCapability>,
    ) -> Self {
        Self {
            peer_id,
            tbid,
            multiaddr,
            json_rpc,
            chronon_ns,
            registered_at_ns,
            capabilities,
            signature: Vec::new(),
        }
    }

    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }

    pub fn tbid(&self) -> &str {
        &self.tbid
    }

    pub fn multiaddr(&self) -> &str {
        &self.multiaddr
    }

    pub fn json_rpc(&self) -> &str {
        &self.json_rpc
    }

    pub fn chronon_ns(&self) -> u64 {
        self.chronon_ns
    }

    pub fn registered_at_ns(&self) -> u64 {
        self.registered_at_ns
    }

    pub fn capabilities(&self) -> &[PeerCapability] {
        &self.capabilities
    }

    pub fn signature(&self) -> &[u8] {
        &self.signature
    }

    pub fn set_signature(&mut self, sig: Vec<u8>) {
        self.signature = sig;
    }

    pub fn set_multiaddr(&mut self, addr: String) {
        self.multiaddr = addr;
        self.signature.clear();
    }

    pub fn set_peer_id(&mut self, id: String) {
        self.peer_id = id;
        self.signature.clear();
    }

    pub fn set_json_rpc(&mut self, addr: String) {
        self.json_rpc = addr;
        self.signature.clear();
    }

    pub fn set_capabilities(&mut self, caps: Vec<PeerCapability>) {
        self.capabilities = caps;
        self.signature.clear();
    }

    /// Canonical byte representation for signing — postcard encoding, signature excluded.
    pub fn canonical_payload(&self) -> Vec<u8> {
        let mut no_sig = self.clone();
        no_sig.signature = Vec::new();
        postcard::to_allocvec(&no_sig).expect("postcard serialize PeerRegistrationRecord")
    }
}

/// Structural + cryptographic validation for a DHT-retrieved PeerRegistrationRecord.
///
/// Returns Ok(true) for a record that passes both checks, Ok(false) for one that
/// fails structural or signature validation, and Err for an unexpected crypto error
/// (caller treats both Ok(false) and Err the same: skip the record with a warn log).
///
/// The TBID must be a well-formed 96-byte TBID, and the signature is required:
/// a legacy unsigned record proves nothing about who published it, so it is
/// rejected (D8; the transitional legacy-compat window is closed).
#[doc(hidden)]
pub fn validate_peer_registration(
    record: &PeerRegistrationRecord,
    crypto: &dyn CryptoServer,
) -> Result<bool, NodeError> {
    // Structural checks (unchanged).
    if record.peer_id.is_empty() {
        return Ok(false);
    }
    if Tbid::from_hex(&record.tbid).is_err() {
        return Ok(false);
    }
    if record.json_rpc.is_empty() {
        return Ok(false);
    }

    // Signature check.
    if record.signature.is_empty() {
        tracing::warn!(
            tbid = %record.tbid,
            "DHT record without signature (legacy); discarding"
        );
        return Ok(false);
    }
    let pubkey = match hex::decode(&record.tbid) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(tbid = %record.tbid, "DHT record TBID is not valid hex: {e}");
            return Ok(false);
        }
    };
    if pubkey.len() < 32 {
        tracing::warn!(tbid = %record.tbid, "DHT record TBID too short for Ed25519 pubkey extraction");
        return Ok(false);
    }
    let canonical = record.canonical_payload();
    let valid = crypto
        .verify_with(&pubkey[..32], "Ed25519", &canonical, &record.signature)
        .map_err(NodeError::Crypto)?;
    if !valid {
        tracing::warn!(
            tbid = %record.tbid,
            "DHT record signature verification failed; discarding"
        );
    }
    Ok(valid)
}

/// Outcome of offering a discovered peer to the peer pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Admission {
    /// Not yet in the pool and below the cap: add it.
    New,
    /// Already in the pool: nothing to do.
    Known,
    /// Pool is at `--max-discovered-peers`: skip.
    AtCapacity,
}

/// Communerd — all P2P traffic flows through this component.
///
/// Calendar calls Communerd for all extra-family communication.
/// Communerd knows nothing about Foretias semantics — it's a transparent RPC relay.
pub struct Communerd {
    transport: Arc<dyn PeerTransport>,
    libp2p_transport: Arc<Libp2pTransport>,
    peer_pool: PeerPool,
    config: CommunerdConfig,
    local_peer_id: Arc<OnceLock<libp2p::PeerId>>,
    p2p_events: Arc<OnceLock<tokio::sync::mpsc::UnboundedReceiver<NetworkEvent>>>,
    p2p_task: Arc<OnceLock<tokio::task::JoinHandle<()>>>,
    p2p_cmd_tx: Arc<OnceLock<tokio::sync::mpsc::UnboundedSender<SwarmCommand>>>,
    probity_store: Arc<ProbityStore>,
    crypto: Arc<dyn CryptoServer>,
    clock: Arc<dyn Clock>,
    namespace: Arc<parking_lot::Mutex<String>>,
    gossip_task: Arc<OnceLock<tokio::task::JoinHandle<()>>>,
    recompute_task: Arc<OnceLock<tokio::task::JoinHandle<()>>>,
    collision_task: Arc<OnceLock<tokio::task::JoinHandle<()>>>,
    heartbeat_task: Arc<OnceLock<tokio::task::JoinHandle<()>>>,
    _local_multiaddr_arc: Arc<parking_lot::Mutex<Option<libp2p::Multiaddr>>>,
    tbid_index: Arc<parking_lot::RwLock<HashMap<String, PeerRegistrationRecord>>>,
    pending_lookups: PendingLookupMap,
    pending_family_lookups: PendingFamilyLookupMap,
    calendar: Arc<parking_lot::RwLock<Option<Arc<Calendar>>>>,
    communerdettes: Arc<DashMap<Tbid, Arc<communerdette::Communerdette>>>,
    /// D1: authenticated chain checkpoints per remote TBID (bounded, LRU).
    chain_anchors: Arc<chain_anchor::ChainAnchorCache>,
    /// Family Cache: TBID → CleanFullyAuthenticated<FamilyRecord>.
    /// Indexed by every member TBID for fast reverse lookup.
    family_cache: Arc<DashMap<String, Arc<CleanFullyAuthenticated<FamilyRecord>>>>,
    /// Group 4b: peer-pool change callback (typically the Calendar).
    /// Fires after every peer add/remove with the current peer-pool snapshot.
    peer_change_cb: Arc<parking_lot::Mutex<Option<Arc<dyn PeerChangeCallback>>>>,
    /// R2: background DHT registration/discovery loop (owned; aborted by `stop_discovery`).
    registration_task: Arc<OnceLock<tokio::task::JoinHandle<()>>>,
    /// R2: set by the gossip loop when a registration PUT is confirmed.
    registration_state: Arc<RegistrationState>,
    /// R6: cap on peer-pool growth through DHT discovery (`--max-discovered-peers`).
    max_discovered_peers: Arc<std::sync::atomic::AtomicUsize>,
    /// Open libp2p connections (ConnectionEstablished minus ConnectionClosed).
    connection_count: Arc<std::sync::atomic::AtomicUsize>,
}

impl Clone for Communerd {
    fn clone(&self) -> Self {
        Self {
            transport: Arc::clone(&self.transport),
            libp2p_transport: Arc::clone(&self.libp2p_transport),
            peer_pool: self.peer_pool.clone(),
            config: self.config.clone(),
            local_peer_id: Arc::clone(&self.local_peer_id),
            p2p_events: Arc::clone(&self.p2p_events),
            p2p_task: Arc::clone(&self.p2p_task),
            p2p_cmd_tx: Arc::clone(&self.p2p_cmd_tx),
            probity_store: Arc::clone(&self.probity_store),
            crypto: Arc::clone(&self.crypto),
            clock: Arc::clone(&self.clock),
            namespace: Arc::clone(&self.namespace),
            gossip_task: Arc::clone(&self.gossip_task),
            recompute_task: Arc::clone(&self.recompute_task),
            collision_task: Arc::clone(&self.collision_task),
            heartbeat_task: Arc::clone(&self.heartbeat_task),
            _local_multiaddr_arc: Arc::clone(&self._local_multiaddr_arc),
            tbid_index: Arc::clone(&self.tbid_index),
            pending_lookups: Arc::clone(&self.pending_lookups),
            pending_family_lookups: Arc::clone(&self.pending_family_lookups),
            calendar: Arc::clone(&self.calendar),
            communerdettes: Arc::clone(&self.communerdettes),
            chain_anchors: Arc::clone(&self.chain_anchors),
            family_cache: Arc::clone(&self.family_cache),
            peer_change_cb: Arc::clone(&self.peer_change_cb),
            registration_task: Arc::clone(&self.registration_task),
            registration_state: Arc::clone(&self.registration_state),
            max_discovered_peers: Arc::clone(&self.max_discovered_peers),
            connection_count: Arc::clone(&self.connection_count),
        }
    }
}

impl Communerd {
    pub fn new(config: CommunerdConfig) -> Self {
        let transport: Arc<dyn PeerTransport> = Arc::new(JsonRpcTransport::new(
            config.mutual_attest.request_timeout_secs.max(1),
        ));
        let libp2p_transport = Arc::new(Libp2pTransport::new(
            config.mutual_attest.request_timeout_secs.max(1),
        ));
        let peers: Vec<PeerAddr> = config
            .mutual_attest
            .peers
            .iter()
            .map(|p| PeerAddr {
                json_rpc: p.clone(),
                peer_id: None,
                last_seen_ns: 0,
            })
            .collect();
        let peer_pool = PeerPool::new(peers, Arc::clone(&transport), 30);
        let crypto = Arc::from(
            new_software(ForetiasCurve::Ed25519).expect("libsodium must be available at runtime"),
        );
        Self {
            transport,
            libp2p_transport,
            peer_pool,
            config,
            local_peer_id: Arc::new(OnceLock::new()),
            p2p_events: Arc::new(OnceLock::new()),
            p2p_task: Arc::new(OnceLock::new()),
            p2p_cmd_tx: Arc::new(OnceLock::new()),
            probity_store: Arc::new(ProbityStore::new()),
            crypto,
            clock: Arc::new(SystemClock),
            namespace: Arc::new(parking_lot::Mutex::new("mainnet".to_string())),
            gossip_task: Arc::new(OnceLock::new()),
            recompute_task: Arc::new(OnceLock::new()),
            collision_task: Arc::new(OnceLock::new()),
            heartbeat_task: Arc::new(OnceLock::new()),
            _local_multiaddr_arc: Arc::new(parking_lot::Mutex::new(None)),
            tbid_index: Arc::new(parking_lot::RwLock::new(HashMap::new())),
            pending_lookups: Arc::new(parking_lot::Mutex::new(HashMap::new())),
            pending_family_lookups: Arc::new(parking_lot::Mutex::new(HashMap::new())),
            calendar: Arc::new(parking_lot::RwLock::new(None)),
            communerdettes: Arc::new(DashMap::new()),
            chain_anchors: Arc::new(chain_anchor::ChainAnchorCache::default()),
            family_cache: Arc::new(DashMap::new()),
            peer_change_cb: Arc::new(parking_lot::Mutex::new(None)),
            registration_task: Arc::new(OnceLock::new()),
            registration_state: Arc::new(RegistrationState::default()),
            max_discovered_peers: Arc::new(std::sync::atomic::AtomicUsize::new(usize::MAX)),
            connection_count: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    /// Returns a CommunerdetteLine for the given TBID, creating one if needed.
    pub fn line_for_tbid(&self, tbid: Tbid) -> CommunerdetteLine {
        let host: Arc<dyn communerdette::CommunerdetteHost> = Arc::new(self.clone());
        let crypto = Arc::clone(&self.crypto);
        let clock = Arc::clone(&self.clock);
        if let Some(entry) = self.communerdettes.get(&tbid) {
            CommunerdetteLine::new(
                tbid,
                Arc::clone(entry.value()),
                Arc::clone(&host),
                Arc::clone(&crypto),
                Arc::clone(&clock),
            )
        } else {
            let communerdette = Arc::new(Communerdette::new(tbid));
            self.communerdettes.insert(tbid, Arc::clone(&communerdette));
            CommunerdetteLine::new(tbid, communerdette, host, crypto, clock)
        }
    }

    /// Returns a CommunerdetteLine for the given TBID only if one already exists.
    pub fn try_line_for_tbid(&self, tbid: Tbid) -> Option<CommunerdetteLine> {
        let host: Arc<dyn communerdette::CommunerdetteHost> = Arc::new(self.clone());
        let crypto = Arc::clone(&self.crypto);
        let clock = Arc::clone(&self.clock);
        self.communerdettes.get(&tbid).map(|entry| {
            CommunerdetteLine::new(
                tbid,
                Arc::clone(entry.value()),
                Arc::clone(&host),
                Arc::clone(&crypto),
                Arc::clone(&clock),
            )
        })
    }

    /// Insert a verified FamilyRecord into the family cache.
    /// Indexes by every member TBID for O(1) reverse lookup.
    pub fn family_cache_insert(&self, record: Arc<CleanFullyAuthenticated<FamilyRecord>>) {
        for member_tbid_hex in record.inner().members().iter() {
            self.family_cache
                .insert(member_tbid_hex.clone(), Arc::clone(&record));
        }
    }

    /// Lookup a FamilyRecord by any member TBID.
    pub fn family_cache_lookup(
        &self,
        tbid_hex: &str,
    ) -> Option<Arc<CleanFullyAuthenticated<FamilyRecord>>> {
        self.family_cache
            .get(tbid_hex)
            .map(|entry| Arc::clone(entry.value()))
    }

    #[deprecated(note = "Use Communerdette L1 liveness loop (Phase 12.1) instead. \
        PeerPool liveness is superseded by per-TBID Communerdette-driven liveness.")]
    pub fn start_liveness_pings(&self) {
        if !self.config.mutual_attest.peers.is_empty() {
            let pool = self.peer_pool.clone();
            tokio::spawn(async move { pool.start_liveness_pings().await });
        }
    }

    /// Route a stamp request through Communerdette for the target TBID.
    ///
    /// Returns `CleanAuthenticated<ForetisRecord>` — fully gated through the Take 3
    /// inbound pipeline. Old direct-transport path was removed in Phase 4.3.
    pub async fn route_stamp(
        &self,
        target_tbid: &str,
        content_hex: &str,
        echo: &str,
    ) -> Result<
        foretias_core::foretias::clean_auth::CleanAuthenticated<ForetisRecord>,
        communerdette::CommunerdetteError,
    > {
        let content = hex::decode(content_hex).map_err(|e| {
            communerdette::CommunerdetteError::Structural(format!("content not hex: {e}"))
        })?;
        let tbid = Tbid::from_hex(target_tbid).map_err(|e| {
            communerdette::CommunerdetteError::Structural(format!("bad tbid hex: {e}"))
        })?;
        self.line_for_tbid(tbid)
            .stamp(content, echo.to_string())
            .await
    }

    /// Route a stamp request through Communerdette with serialization control.
    ///
    /// Serializes `content` using the specified algorithm, then routes through
    /// CommunerdetteLine. Returns `CleanAuthenticated<ForetisRecord>` through the
    /// Take 3 inbound gate.
    pub async fn stamp_chronon(
        &self,
        target_tbid: &str,
        content: &[u8],
        serialization: foretias_core::foretias::tick::SerializationAlgorithm,
        echo: &str,
    ) -> Result<
        foretias_core::foretias::clean_auth::CleanAuthenticated<ForetisRecord>,
        communerdette::CommunerdetteError,
    > {
        let tbid = Tbid::from_hex(target_tbid).map_err(|e| {
            communerdette::CommunerdetteError::Structural(format!("bad tbid hex: {e}"))
        })?;
        self.line_for_tbid(tbid)
            .stamp_chronon(content, serialization, echo.to_string())
            .await
    }

    pub async fn get_calendar_slice(
        &self,
        peer: &PeerAddr,
        tick_start: u64,
        count: u64,
    ) -> Result<Vec<ChrononRecord>, TransportError> {
        // TODO(Phase B.4): Add chain verification for returned ChrononRecords using
        // UnverifiedSignatureEnvelopeChrononRecord -> CleanAuthenticatedChrononRecord flow.
        if peer.peer_id.is_some() && self.p2p_cmd_tx.get().is_some() {
            match self
                .libp2p_transport
                .get_calendar_slice(peer, tick_start, count)
                .await
            {
                Ok(r) => {
                    tracing::debug!(peer = %peer, transport = "libp2p-direct", "communerd: get_calendar_slice succeeded");
                    return Ok(r);
                }
                Err(e) => {
                    tracing::debug!(peer = %peer, ?e, transport = "libp2p-direct", "communerd: get_calendar_slice via libp2p failed, falling back");
                }
            }
        }
        self.transport
            .get_calendar_slice(peer, tick_start, count)
            .await
    }

    pub async fn add_peer(&self, addr: PeerAddr) {
        self.peer_pool.add_peer(addr).await;
        self.notify_peer_change().await;
    }

    pub async fn remove_peer(&self, addr: &PeerAddr) {
        self.peer_pool.remove_peer(addr).await;
        self.notify_peer_change().await;
    }

    pub async fn known_peers(&self) -> Vec<PeerAddr> {
        self.peer_pool.known_peers().await
    }

    /// Register a callback that fires after every peer-pool change.
    ///
    /// Typically wired by `TimeFamilyServer` so the Calendar can react to
    /// peer-pool churn (Group 4b mirror discovery). Overwrites any prior
    /// callback; passing `None` clears it.
    pub fn set_peer_change_callback(&self, cb: Option<Arc<dyn PeerChangeCallback>>) {
        *self.peer_change_cb.lock() = cb;
    }

    /// Fire the peer-change callback (if registered) with the current snapshot
    /// of the peer pool. The snapshot is converted to `foretias_core` PeerAddr
    /// so Calendar code does not depend on Communerd transport types.
    async fn notify_peer_change(&self) {
        let cb = self.peer_change_cb.lock().clone();
        if let Some(cb) = cb {
            let peers = self.peer_pool.known_peers().await;
            let core_peers: Vec<CorePeerAddr> = peers.into_iter().map(CorePeerAddr::from).collect();
            cb.on_peer_change(core_peers);
        }
    }

    pub fn config(&self) -> &CommunerdConfig {
        &self.config
    }

    pub fn local_peer_id(&self) -> Option<libp2p::PeerId> {
        self.local_peer_id.get().copied()
    }

    pub fn probity_store(&self) -> &Arc<ProbityStore> {
        &self.probity_store
    }

    pub fn p2p_cmd_tx(&self) -> Option<tokio::sync::mpsc::UnboundedSender<SwarmCommand>> {
        self.p2p_cmd_tx.get().cloned()
    }

    pub fn crypto_server(&self) -> Arc<dyn CryptoServer> {
        Arc::clone(&self.crypto)
    }

    pub fn set_calendar(&self, calendar: Arc<Calendar>) {
        *self.calendar.write() = Some(calendar);
    }

    pub fn namespace(&self) -> String {
        self.namespace.lock().clone()
    }

    pub fn local_multiaddr(&self) -> Option<libp2p::Multiaddr> {
        self._local_multiaddr_arc.lock().clone()
    }

    pub async fn enable_p2p(
        &self,
        listen: Option<libp2p::Multiaddr>,
        dials: Vec<libp2p::Multiaddr>,
        namespace: &str,
        json_rpc_addr: Option<&str>,
        rpc_handler: Option<Arc<dyn CommunerdRpcHandler>>,
    ) -> Result<(), NodeError> {
        if self.local_peer_id.get().is_some() {
            return Ok(());
        }

        *self.namespace.lock() = namespace.to_string();

        let handle =
            build_and_spawn_swarm(listen, dials, namespace, json_rpc_addr, rpc_handler).await?;

        let init = handle.extract_for_init();
        let peer_id = init.local_peer_id;
        let _ = self.local_peer_id.set(peer_id);
        let _ = self.p2p_task.set(init.task);
        let _ = self.p2p_cmd_tx.set(init.cmd_tx.clone());
        let _ = self.libp2p_transport.set_cmd_tx(init.cmd_tx);
        *self._local_multiaddr_arc.lock() = init.local_multiaddr.lock().clone();

        tracing::info!(component = "communerd", peer = %peer_id, "communerd: libp2p swarm started");

        // Create collision detector (shared between gossip loop and heartbeat broadcaster)
        let pub_key = self.crypto.public_key();
        let my_pub_key = match pub_key {
            foretias_core::crypto_server::CryptoPublicKey::Ed25519(pk) => pk,
            _ => ForetiasPubKey32 { bytes: [0u8; 32] },
        };
        let detector = Arc::new(CollisionDetector::new(
            peer_id.to_string(),
            my_pub_key,
            self.config.collision.nonce_window,
        ));

        // Start gossip event loop
        let events = init.events;
        let cmd_tx = self.p2p_cmd_tx.get().cloned();
        let probity_store = Arc::clone(&self.probity_store);
        let crypto = Arc::clone(&self.crypto);
        let clock_gossip = Arc::clone(&self.clock);
        let det = Arc::clone(&detector);
        let peer_pool = self.peer_pool.clone();
        let tbid_index = Arc::clone(&self.tbid_index);
        let pending_lookups = Arc::clone(&self.pending_lookups);
        let pending_family_lookups = Arc::clone(&self.pending_family_lookups);
        let communerd_ref = self.clone();
        let task = tokio::spawn(async move {
            Self::gossip_event_loop(GossipLoopConfig {
                events,
                cmd_tx,
                probity_store,
                crypto,
                clock: clock_gossip,
                detector: Some(det),
                peer_pool,
                tbid_index,
                pending_lookups,
                pending_family_lookups,
                communerd: communerd_ref,
            })
            .await;
        });
        let _ = self.gossip_task.set(task);

        // Start probity score recompute timer
        let probity_store = Arc::clone(&self.probity_store);
        let clock_rt = Arc::clone(&self.clock);
        let recompute_task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                interval.tick().await;
                let now_ns = clock_rt.now_ns().unwrap_or(0);
                probity_store.recompute_all(now_ns);
            }
        });
        let _ = self.recompute_task.set(recompute_task);

        // Start heartbeat broadcast task
        let cmd_tx = self.p2p_cmd_tx.get().cloned();
        let ns = self.namespace.clone();
        let interval_secs = self.config.collision.heartbeat_interval_secs.max(5);
        let crypto_hb = Arc::clone(&self.crypto);
        let clock_hb = Arc::clone(&self.clock);
        let peer_id_str = peer_id.to_string();
        let det_hb = Arc::clone(&detector);
        let heartbeat_broadcaster = tokio::spawn(async move {
            Self::heartbeat_broadcast_loop(
                cmd_tx,
                ns,
                interval_secs,
                crypto_hb,
                clock_hb,
                peer_id_str,
                det_hb,
            )
            .await;
        });
        let _ = self.heartbeat_task.set(heartbeat_broadcaster);

        Ok(())
    }

    async fn heartbeat_broadcast_loop(
        cmd_tx: Option<tokio::sync::mpsc::UnboundedSender<SwarmCommand>>,
        ns: Arc<parking_lot::Mutex<String>>,
        interval_secs: u64,
        crypto: Arc<dyn CryptoServer>,
        clock: Arc<dyn Clock>,
        peer_id_str: String,
        detector: Arc<CollisionDetector>,
    ) {
        let _ = detector;
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(interval_secs));
        loop {
            interval.tick().await;
            let mut nonce = [0u8; 16];
            if let Err(e) = crypto.random_bytes(&mut nonce) {
                tracing::warn!("heartbeat nonce generation failed: {e}");
                continue;
            }
            detector.register_own_nonce(nonce);
            let timestamp_ns = clock.now_ns().unwrap_or(0);
            let mut hb = foretias_core::collision::Heartbeat::new(
                peer_id_str.clone(),
                timestamp_ns,
                nonce.into(),
                1,
                vec![].into(),
            );
            if let Ok(sig) = crypto.sign(&hb.canonical()) {
                *hb.signature_mut() = sig.bytes.to_vec().into();
            }
            if let Some(ref tx) = cmd_tx {
                let n = ns.lock().clone();
                let _ = tx.send(SwarmCommand::PublishHeartbeat {
                    heartbeat: hb,
                    namespace: n,
                });
            }
        }
    }

    async fn gossip_event_loop(config: GossipLoopConfig) {
        let GossipLoopConfig {
            mut events,
            cmd_tx,
            probity_store,
            crypto,
            clock,
            detector,
            peer_pool,
            tbid_index,
            pending_lookups,
            pending_family_lookups,
            communerd,
        } = config;
        while let Some(event) = events.recv().await {
            match event {
                NetworkEvent::GossipMessage { data, .. } => {
                    let now_ns = clock.now_ns().unwrap_or(0);
                    if let Err(e) =
                        handle_gossip_message(&data, &probity_store, crypto.as_ref(), now_ns)
                    {
                        tracing::warn!("gossip message rejected: {e}");
                    }
                }
                NetworkEvent::HeartbeatMessage { data, .. } => {
                    Self::handle_heartbeat(&data, &detector, &crypto, &cmd_tx);
                }
                NetworkEvent::RecordRetrieved { key, records } => {
                    Self::handle_record_retrieved(
                        &key,
                        &records,
                        &crypto,
                        &clock,
                        &peer_pool,
                        &tbid_index,
                        &pending_lookups,
                        &pending_family_lookups,
                        &communerd,
                    )
                    .await;
                }
                NetworkEvent::DhtPeerDiscovered {
                    peer_id,
                    addresses: _,
                } => {
                    Self::handle_dht_peer_discovered(&peer_id, &peer_pool, &clock, &communerd)
                        .await;
                }
                NetworkEvent::ProvidersFound { key, providers } => {
                    communerd
                        .handle_providers_found(&key, &providers, &peer_pool, &clock)
                        .await;
                }
                NetworkEvent::ListenReady { multiaddr } => {
                    communerd.record_listen_addr(multiaddr);
                }
                NetworkEvent::RecordPutOk { key } => {
                    if communerd.registration_state.confirm_put(&key) {
                        tracing::info!(
                            component = "communerd",
                            "communerd: DHT self-registration confirmed"
                        );
                    }
                }
                NetworkEvent::RecordPutError { key, error } => {
                    tracing::warn!(
                        component = "communerd",
                        key = %String::from_utf8_lossy(&key.to_vec()),
                        %error,
                        "communerd: DHT record PUT failed"
                    );
                }
                NetworkEvent::Connected { .. } => {
                    communerd
                        .connection_count
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                NetworkEvent::Disconnected { .. } => {
                    communerd
                        .connection_count
                        .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
                }
                NetworkEvent::Identified { .. }
                | NetworkEvent::PingSuccess { .. }
                | NetworkEvent::DhtBootstrapComplete
                | NetworkEvent::DhtPeerDiscoveredByCapability { .. }
                | NetworkEvent::PeerRegistrationRetrieved { .. } => {}
            }
        }
    }

    fn handle_heartbeat(
        data: &[u8],
        detector: &Option<Arc<CollisionDetector>>,
        crypto: &Arc<dyn CryptoServer>,
        cmd_tx: &Option<tokio::sync::mpsc::UnboundedSender<SwarmCommand>>,
    ) {
        let Ok(hb) = serde_json::from_slice::<foretias_core::collision::Heartbeat>(data) else {
            return;
        };
        let Some(det) = detector else { return };
        let Some(CollisionEvent::Confirmed { foreign_heartbeat }) =
            det.on_heartbeat(&hb, crypto.as_ref())
        else {
            return;
        };
        tracing::error!(
            peer_id = %foreign_heartbeat.peer_id(),
            nonce = ?foreign_heartbeat.nonce(),
            "identity collision detected! entering dormancy"
        );
        if let Some(ref tx) = cmd_tx {
            let _ = tx.send(SwarmCommand::EnterDormancy);
            tracing::warn!("EnterDormancy command sent to swarm");
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_record_retrieved(
        key: &libp2p::kad::RecordKey,
        records: &[libp2p::kad::Record],
        crypto: &Arc<dyn CryptoServer>,
        clock: &Arc<dyn Clock>,
        peer_pool: &PeerPool,
        tbid_index: &Arc<
            parking_lot::RwLock<std::collections::HashMap<String, PeerRegistrationRecord>>,
        >,
        pending_lookups: &PendingLookupMap,
        pending_family_lookups: &PendingFamilyLookupMap,
        communerd: &Communerd,
    ) {
        if let Some(key_owner) = registration::peer_record_key_owner(key) {
            Self::handle_peer_records(
                &key_owner, records, crypto, clock, peer_pool, tbid_index, communerd,
            )
            .await;
        }
        let key_bytes = key.to_vec();
        if !key_bytes.ends_with(b"/v1") {
            return;
        }
        let key_str = String::from_utf8_lossy(&key_bytes);
        if key_str.contains("/family/") {
            if let Some(sender) = pending_family_lookups.lock().remove(key) {
                let raw_value: Option<Vec<u8>> = records.first().map(|r| r.value.clone());
                let _ = sender.send(raw_value);
            }
        }
        if key_str.contains("/tbid/") {
            Self::handle_tbid_records(records, crypto, tbid_index, pending_lookups, communerd)
                .await;
        }
    }

    /// Admit validated per-peer registration records into the peer pool.
    ///
    /// `key_owner` is the PeerId the record key belongs to. Skips anything
    /// [`registration::accept_peer_record`] rejects (oversized, undecodable,
    /// unsigned/invalid, stored under another peer's key, own record) and
    /// anything beyond the `--max-discovered-peers` cap. Valid records also
    /// feed the TBID index and Communerdette route candidates, exactly as
    /// `/tbid/` records do.
    async fn handle_peer_records(
        key_owner: &libp2p::PeerId,
        records: &[libp2p::kad::Record],
        crypto: &Arc<dyn CryptoServer>,
        clock: &Arc<dyn Clock>,
        peer_pool: &PeerPool,
        tbid_index: &Arc<
            parking_lot::RwLock<std::collections::HashMap<String, PeerRegistrationRecord>>,
        >,
        communerd: &Communerd,
    ) {
        let local_peer_id = communerd.local_peer_id();
        for record in records {
            let peer_record = match registration::accept_peer_record(
                &record.value,
                key_owner,
                crypto.as_ref(),
                local_peer_id.as_ref(),
            ) {
                Ok(r) => r,
                Err(registration::RecordRejection::OwnRecord) => continue,
                Err(reason) => {
                    tracing::warn!(component = "communerd", peer = %key_owner, ?reason, "communerd: DHT registration record rejected, skipping");
                    continue;
                }
            };
            tbid_index
                .write()
                .insert(peer_record.tbid.clone(), peer_record.clone());
            communerd.bridge_dht_to_communerdette(&peer_record.tbid, &peer_record);
            let peer_addr = PeerAddr {
                json_rpc: peer_record.json_rpc.clone(),
                peer_id: peer_record.peer_id.parse().ok(),
                last_seen_ns: clock.now_ns().unwrap_or(0),
            };
            match communerd.admit_discovered(peer_pool, &peer_addr).await {
                Admission::New => {
                    peer_pool.add_peer(peer_addr).await;
                    tracing::info!(component = "communerd", peer = %peer_record.peer_id, rpc = %peer_record.json_rpc, tbid = %peer_record.tbid, "communerd: DHT-discovered peer added to pool");
                }
                Admission::Known | Admission::AtCapacity => {}
            }
        }
    }

    /// Decide whether a discovered `addr` may enter the pool (R6 cap).
    ///
    /// New addresses are admitted only while the pool is below
    /// `--max-discovered-peers`; already-known addresses never grow the pool.
    async fn admit_discovered(&self, peer_pool: &PeerPool, addr: &PeerAddr) -> Admission {
        let max = self
            .max_discovered_peers
            .load(std::sync::atomic::Ordering::Relaxed);
        let known = peer_pool.known_peers().await;
        if known.iter().any(|p| p.json_rpc == addr.json_rpc) {
            return Admission::Known;
        }
        if known.len() >= max {
            tracing::debug!(component = "communerd", max, rpc = %addr.json_rpc, "communerd: max discovered peers reached; not adding");
            return Admission::AtCapacity;
        }
        Admission::New
    }

    /// Record the swarm's listen address the first time it is reported.
    fn record_listen_addr(&self, multiaddr: libp2p::Multiaddr) {
        let mut slot = self._local_multiaddr_arc.lock();
        if slot.is_none() {
            tracing::info!(component = "communerd", %multiaddr, "communerd: libp2p listen address ready");
            *slot = Some(multiaddr);
        }
    }

    async fn handle_tbid_records(
        records: &[libp2p::kad::Record],
        crypto: &Arc<dyn CryptoServer>,
        tbid_index: &Arc<
            parking_lot::RwLock<std::collections::HashMap<String, PeerRegistrationRecord>>,
        >,
        pending_lookups: &PendingLookupMap,
        communerd: &Communerd,
    ) {
        let mut valid_results = Vec::new();
        for record in records {
            let Ok(peer_record) = serde_json::from_slice::<PeerRegistrationRecord>(&record.value)
            else {
                continue;
            };
            match validate_peer_registration(&peer_record, crypto.as_ref()) {
                Ok(true) => {}
                Ok(false) | Err(_) => {
                    tracing::warn!(component = "communerd", tbid = %peer_record.tbid, "communerd: DHT TBID record failed validation, skipping");
                    continue;
                }
            }
            let tbid_hex = peer_record.tbid.clone();
            tbid_index
                .write()
                .insert(tbid_hex.clone(), peer_record.clone());
            tracing::debug!(tbid = %tbid_hex, "TBID index record cached");
            communerd.bridge_dht_to_communerdette(&tbid_hex, &peer_record);
            valid_results.push(peer_record);
        }
        if let Some((_key, sender)) = pending_lookups.lock().drain().next() {
            let result = valid_results.into_iter().next();
            let _ = sender.send(result);
        }
    }

    /// Route a GET_PROVIDERS step: registry providers are fetched by their
    /// per-peer registration key (D8); providers of any other key keep the
    /// capability-provider path.
    async fn handle_providers_found(
        &self,
        key: &kad::RecordKey,
        providers: &[libp2p::PeerId],
        peer_pool: &PeerPool,
        clock: &Arc<dyn Clock>,
    ) {
        let namespace = self.namespace();
        if *key != registration::registry_key(&namespace) {
            for peer_id in providers {
                Self::handle_dht_peer_discovered(peer_id, peer_pool, clock, self).await;
            }
            return;
        }
        let Some(cmd_tx) = self.p2p_cmd_tx.get() else {
            return;
        };
        let local = self.local_peer_id();
        for peer_id in providers.iter().filter(|p| Some(**p) != local) {
            let _ = cmd_tx.send(SwarmCommand::GetRecord {
                key: registration::peer_record_key(&namespace, peer_id),
            });
        }
    }

    async fn handle_dht_peer_discovered(
        peer_id: &libp2p::PeerId,
        peer_pool: &PeerPool,
        clock: &Arc<dyn Clock>,
        communerd: &Communerd,
    ) {
        let peer_addr = PeerAddr {
            json_rpc: String::new(),
            peer_id: Some(*peer_id),
            last_seen_ns: clock.now_ns().unwrap_or(0),
        };
        match communerd.admit_discovered(peer_pool, &peer_addr).await {
            Admission::New => peer_pool.add_peer(peer_addr).await,
            Admission::Known | Admission::AtCapacity => return,
        }
        tracing::info!(component = "communerd", peer = %peer_id, "communerd: DHT-discovered peer added to pool");
    }

    #[must_use = "DHT bootstrap may fail (e.g. invalid addresses); the error must be handled"]
    pub async fn bootstrap_dht(&self, bootstrap_addrs: Vec<String>) -> Result<(), NodeError> {
        let Some(cmd_tx) = self.p2p_cmd_tx.get() else {
            return Ok(());
        };
        for addr_str in bootstrap_addrs {
            let bootstrap_addr: libp2p::Multiaddr = addr_str
                .parse()
                .map_err(|e| NodeError::Internal(format!("invalid dht_bootstrap addr: {e}")))?;
            let _ = cmd_tx.send(SwarmCommand::Dial {
                addr: bootstrap_addr,
            });
        }
        let _ = cmd_tx.send(SwarmCommand::Bootstrap);
        Ok(())
    }

    pub async fn publish_attest_willing(&self, namespace: &str) {
        if let Some(cmd_tx) = self.p2p_cmd_tx.get() {
            let key = kad::RecordKey::new(&format!("{namespace}/foretias/attest-willing/v1"));
            let _ = cmd_tx.send(SwarmCommand::Provide { key });
        }
    }

    pub fn report_probity(&self, subject: &str, attribute: &str, value: f32) {
        let now_ns = self.clock.now_ns().unwrap_or(0);
        let reporter = match self.local_peer_id() {
            Some(pid) => pid.to_string(),
            None => return,
        };
        let crypto = self.crypto.clone();
        let mut report = ProbityReportRecord::new(
            subject.to_string(),
            reporter.clone(),
            attribute.to_string(),
            value,
            now_ns,
            vec![],
            1u8,
            vec![],
        );
        if let Ok(sig) = crypto.sign(&report.canonical()) {
            report.set_signature(sig.bytes.to_vec());
        }
        let _ = self.probity_store.ingest(report.clone());
        if let Some(cmd_tx) = self.p2p_cmd_tx.get() {
            let ns = self.namespace.lock().clone();
            let _ = cmd_tx.send(SwarmCommand::PublishProbity {
                report,
                namespace: ns,
            });
        }
    }

    pub fn get_peer_score(&self, peer_id: &str) -> (f32, usize) {
        let score = self.probity_store.score(peer_id);
        let count = self.probity_store.report_count(peer_id);
        (score, count)
    }

    /// Dial known servers, then self-register in the DHT and discover peers.
    ///
    /// Implements the `CLI_SPECIFIED.md` "Known Servers Flow". Validates the
    /// request synchronously (P2P enabled, known-server addresses parse), then
    /// spawns the registration loop as a Communerd-owned background task so the
    /// caller (e.g. `serve` startup) is not blocked. The loop waits (bounded)
    /// for the listen address, retries with bounded backoff until a PUT is
    /// confirmed, and keeps discovering so late joiners are found. Failures are
    /// logged at WARN with cause. Calling it again while a loop runs is a no-op.
    ///
    /// # Errors
    /// Returns an error if P2P is not enabled or a known-server address is invalid.
    pub fn register_and_discover(&self, req: DiscoveryRequest) -> Result<(), NodeError> {
        let Some(cmd_tx) = self.p2p_cmd_tx.get().cloned() else {
            return Err(NodeError::Internal("P2P not enabled".into()));
        };
        let peer_id = self
            .local_peer_id
            .get()
            .copied()
            .ok_or_else(|| NodeError::Internal("PeerId not available".into()))?;

        // Legacy self-recognition by RPC address, then resolve to libp2p addrs.
        let mut servers: Vec<libp2p::Multiaddr> = req
            .known_servers()
            .iter()
            .filter(|s| s.as_str() != req.json_rpc_addr())
            .map(|s| resolve_known_server(s))
            .collect::<Result<_, _>>()?;
        servers.shuffle(&mut rand::thread_rng());

        self.max_discovered_peers
            .store(req.max_peers(), std::sync::atomic::Ordering::Relaxed);

        if self.registration_task.get().is_some() {
            return Ok(());
        }
        self.registration_state.set_own_key(req.peer_key(&peer_id));
        if !req.can_register() {
            tracing::info!(
                component = "communerd",
                "communerd: no TBID signing key (verify-only); DHT discovery only, self-registration disabled"
            );
        }
        let communerd = self.clone();
        let task = tokio::spawn(async move {
            communerd
                .registration_loop(cmd_tx, peer_id, servers, req)
                .await;
        });
        if let Err(dup) = self.registration_task.set(task) {
            dup.abort();
        }
        Ok(())
    }

    /// Stop the background registration/discovery loop, if running.
    pub fn stop_discovery(&self) {
        if let Some(task) = self.registration_task.get() {
            task.abort();
        }
    }

    /// Wait (bounded) until the swarm reports a listen address.
    async fn wait_for_listen_addr(
        &self,
        timeout: std::time::Duration,
    ) -> Option<libp2p::Multiaddr> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(ma) = self.local_multiaddr() {
                return Some(ma);
            }
            if tokio::time::Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    async fn registration_loop(
        &self,
        cmd_tx: tokio::sync::mpsc::UnboundedSender<SwarmCommand>,
        peer_id: libp2p::PeerId,
        servers: Vec<libp2p::Multiaddr>,
        req: DiscoveryRequest,
    ) {
        let mut schedule = RegistrationSchedule::default();
        loop {
            let confirmed = registration::round_settled(
                req.can_register(),
                self.registration_state.is_confirmed(),
                self.connection_count
                    .load(std::sync::atomic::Ordering::Relaxed)
                    > 0,
            );
            if let Err(e) = self
                .registration_round(&cmd_tx, peer_id, &servers, &req, &mut schedule, confirmed)
                .await
            {
                tracing::warn!(component = "communerd", error = %e, "communerd: DHT registration round failed; will retry");
            }
            if cmd_tx.is_closed() {
                tracing::warn!(
                    component = "communerd",
                    "communerd: swarm stopped; registration loop exiting"
                );
                return;
            }
            tokio::time::sleep(schedule.next_delay(confirmed)).await;
        }
    }

    /// One round: dial (until confirmed), bootstrap, PUT (when due), GET peers.
    async fn registration_round(
        &self,
        cmd_tx: &tokio::sync::mpsc::UnboundedSender<SwarmCommand>,
        peer_id: libp2p::PeerId,
        servers: &[libp2p::Multiaddr],
        req: &DiscoveryRequest,
        schedule: &mut RegistrationSchedule,
        confirmed: bool,
    ) -> Result<(), NodeError> {
        let my_multiaddr = self
            .wait_for_listen_addr(registration::LISTEN_ADDR_WAIT)
            .await
            .ok_or_else(|| {
                NodeError::Internal(format!(
                    "no libp2p listen address after {:?}",
                    registration::LISTEN_ADDR_WAIT
                ))
            })?;
        let closed = || NodeError::Internal("swarm command channel closed".into());
        if !confirmed {
            for addr in servers
                .iter()
                .filter(|a| !registration::is_self_address(a, Some(&my_multiaddr)))
            {
                cmd_tx
                    .send(SwarmCommand::Dial { addr: addr.clone() })
                    .map_err(|_| closed())?;
            }
        }
        cmd_tx.send(SwarmCommand::Bootstrap).map_err(|_| closed())?;
        // D8: every registered family provides the registry key; each
        // provider's own record is then fetched by its per-peer key.
        cmd_tx
            .send(SwarmCommand::GetProviders {
                key: req.registry_key(),
            })
            .map_err(|_| closed())?;
        if self
            .connection_count
            .load(std::sync::atomic::Ordering::Relaxed)
            == 0
        {
            // A PUT with no connected peer always fails quorum; wait for a dial
            // to land (or a peer to dial us) instead of logging a failure.
            tracing::debug!(
                component = "communerd",
                "communerd: no libp2p connections yet; deferring self-registration"
            );
            return Ok(());
        }
        if req.can_register() && schedule.should_put(confirmed) {
            let record = req.signed_record(
                peer_id,
                &my_multiaddr,
                registration::registered_at(self.clock.as_ref()),
            )?;
            registration::put_registration(cmd_tx, req, &record, peer_id)?;
            schedule.put_issued();
            tracing::info!(component = "communerd", peer = %peer_id, multiaddr = %my_multiaddr, "communerd: self-registration published");
        }
        Ok(())
    }

    /// TBIDs that have a signature-validated DHT registration in the local
    /// index. Used by Calendar to pick mutual-attestation targets.
    pub fn discovered_tbids(&self) -> Vec<Tbid> {
        self.tbid_index
            .read()
            .keys()
            .filter_map(|hex| Tbid::from_hex(hex).ok())
            .collect()
    }

    pub fn lookup_tbid_cached(&self, tbid_hex: &str) -> Option<PeerRegistrationRecord> {
        self.tbid_index.read().get(tbid_hex).cloned()
    }

    /// Test hook: index `record` as if it had passed `validate_peer_registration`.
    #[cfg(test)]
    pub(crate) fn index_verified_registration_for_test(&self, record: PeerRegistrationRecord) {
        self.tbid_index.write().insert(record.tbid.clone(), record);
    }

    pub async fn lookup_tbid(
        &self,
        tbid_hex: &str,
        namespace: &str,
    ) -> Option<PeerRegistrationRecord> {
        if let Some(record) = self.lookup_tbid_cached(tbid_hex) {
            return Some(record);
        }
        let cmd_tx = self.p2p_cmd_tx.get()?;
        let key = kad::RecordKey::new(&format!("/foretias/{namespace}/tbid/{tbid_hex}/v1"));
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.pending_lookups.lock().insert(key.clone(), tx);
        let _ = cmd_tx.send(SwarmCommand::GetRecord { key: key.clone() });
        match tokio::time::timeout(std::time::Duration::from_secs(5), rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => {
                tracing::debug!(tbid = %tbid_hex, "TBID lookup channel closed");
                None
            }
            Err(_) => {
                tracing::debug!(tbid = %tbid_hex, "TBID lookup timed out");
                self.pending_lookups.lock().remove(&key);
                None
            }
        }
    }

    /// Publish a FamilyRecord to the DHT under the `/family/{tbid}/v1` key.
    /// Called once per family by the Communerd that owns it.
    pub fn publish_family_record(&self, ns: &str, record: &FamilyRecord) {
        let Some(peer_id) = self.local_peer_id.get().cloned() else {
            return;
        };
        let Some(cmd_tx) = self.p2p_cmd_tx.get() else {
            return;
        };
        let value = match serde_json::to_vec(record) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("failed to serialize FamilyRecord for DHT: {e}");
                return;
            }
        };
        // Publish under each member's family key
        for member_tbid_hex in record.members() {
            let key = kad::RecordKey::new(&format!("/foretias/{ns}/family/{member_tbid_hex}/v1"));
            let kad_record = kad::Record {
                key: key.clone(),
                value: value.clone(),
                publisher: Some(peer_id),
                expires: None,
            };
            let _ = cmd_tx.send(SwarmCommand::PutRecord {
                key,
                record: kad_record,
            });
        }
        tracing::debug!(component = "communerd", members = %record.members().len(), "communerd: FamilyRecord published to DHT");
    }

    /// Fetch FamilyRecord from DHT, verify (full gate), insert into family cache.
    /// Returns the cached record on success, None on any failure.
    pub async fn fetch_and_cache_family_record(
        &self,
        tbid_hex: &str,
        ns: &str,
    ) -> Option<Arc<CleanFullyAuthenticated<FamilyRecord>>> {
        // Check local cache first
        if let Some(cached) = self.family_cache_lookup(tbid_hex) {
            return Some(cached);
        }
        // DHT lookup
        let key = kad::RecordKey::new(&format!("/foretias/{ns}/family/{tbid_hex}/v1"));
        let cmd_tx = self.p2p_cmd_tx.get()?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.pending_family_lookups.lock().insert(key.clone(), tx);
        let _ = cmd_tx.send(SwarmCommand::GetRecord { key: key.clone() });
        let raw_bytes = match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
            Ok(Ok(Some(record))) => serde_json::to_vec(&record).ok()?,
            Ok(Ok(None)) | Ok(Err(_)) => {
                tracing::debug!(tbid = %tbid_hex, "FamilyRecord not found in DHT");
                return None;
            }
            Err(_) => {
                tracing::debug!(tbid = %tbid_hex, "FamilyRecord DHT lookup timed out");
                self.pending_lookups.lock().remove(&key);
                return None;
            }
        };
        let family_record: FamilyRecord = match serde_json::from_slice(&raw_bytes) {
            Ok(fr) => fr,
            Err(e) => {
                tracing::warn!(tbid = %tbid_hex, "failed to deserialize FamilyRecord: {e}");
                return None;
            }
        };
        let envelope = UnverifiedSignatureEnvelope::from_parsed(family_record);
        // Derive Ed25519 public key from TBID hex (first 64 hex chars = 32 bytes)
        let pubkey_bytes: Vec<u8> = match hex::decode(&tbid_hex[..64.min(tbid_hex.len())]) {
            Ok(bytes) if bytes.len() == 32 => bytes,
            _ => {
                tracing::warn!(tbid = %tbid_hex, "FamilyRecord: TBID too short or invalid hex for Ed25519 pubkey");
                return None;
            }
        };
        // Full gate verification
        let ca = match envelope.verify_family_record(&*self.crypto, &pubkey_bytes) {
            Ok(cfa) => cfa,
            Err(e) => {
                tracing::warn!(tbid = %tbid_hex, "FamilyRecord gate verification failed: {e}");
                return None;
            }
        };
        let arc = Arc::new(ca);
        self.family_cache_insert(Arc::clone(&arc));
        Some(arc)
    }

    /// Phase 9: Shutdown all Communerdette relationships.
    ///
    /// Cancels all per-relationship tasks, drops cancellation tokens.
    /// After this call, all CommunerdetteLines for affected TBIDs
    /// will report their shutdown tokens as cancelled.
    pub fn shutdown_relationships(&self) {
        tracing::info!(
            component = "communerd",
            "shutting down all communerdette relationships"
        );
        for entry in self.communerdettes.iter() {
            entry.value().shutdown();
        }
    }

    /// Phase 6: PeerPool migration bridge.
    ///
    /// When DHT or PeerPool state changes, update the relevant Communerdette
    /// so that relationship-local memory stays current.
    ///
    /// This is called from the gossip event loop when a TBID record is retrieved.
    /// Phase 3.1: DHT bridge.
    #[allow(dead_code)]
    pub(super) fn bridge_dht_to_communerdette(
        &self,
        tbid_hex: &str,
        record: &PeerRegistrationRecord,
    ) {
        let tbid = match Tbid::from_hex(tbid_hex) {
            Ok(t) => t,
            Err(_) => {
                tracing::warn!(tbid = %tbid_hex, "invalid TBID in DHT bridge, skipping");
                return;
            }
        };
        let communerdette = self
            .communerdettes
            .entry(tbid)
            .or_insert_with(|| Arc::new(communerdette::Communerdette::new(tbid)));
        let now_ns = self.clock.now_ns().unwrap_or(0);
        communerdette.mark_binding_claimed_by_dht(
            Some(record.peer_id.clone()),
            Some(record.json_rpc.clone()),
            now_ns,
        );
        communerdette.add_route_candidate(record.clone());
    }

    /// Get calendar slice by TBID via CommunerdetteLine.
    pub async fn get_calendar_slice_by_tbid(
        &self,
        tbid_hex: &str,
        tick_start: u64,
        count: u64,
    ) -> Result<Vec<ChrononRecord>, TransportError> {
        let tbid = Tbid::from_hex(tbid_hex)
            .map_err(|e| TransportError::Decode(format!("invalid TBID: {e}")))?;
        let _line = self.line_for_tbid(tbid);
        let owner = self
            .lookup_tbid(tbid_hex, &self.namespace())
            .await
            .ok_or_else(|| TransportError::Decode(format!("TBID {tbid_hex} not found in DHT")))?;
        let peer = PeerAddr {
            json_rpc: owner.json_rpc,
            peer_id: owner.peer_id.parse().ok(),
            last_seen_ns: 0,
        };
        self.get_calendar_slice(&peer, tick_start, count).await
    }
}

// ── Group 4b: MirrorDispatcher implementation ─────────────────────────────

#[async_trait::async_trait]
impl crate::calendar::MirrorDispatcher for Communerd {
    async fn known_peers(&self) -> Vec<foretias_core::foretias::callbacks::PeerAddr> {
        self.peer_pool
            .known_peers()
            .await
            .into_iter()
            .filter(|p| !p.json_rpc.is_empty())
            .map(CorePeerAddr::from)
            .collect()
    }

    async fn mirror_announce(
        &self,
        peer: &foretias_core::foretias::callbacks::PeerAddr,
        local_tbid_hex: &str,
    ) -> Result<bool, String> {
        let resp = mirror_rpc(
            &self.json_rpc_transport(),
            peer,
            "mirror_announce",
            serde_json::json!({ "tbid": local_tbid_hex }),
        )
        .await?;
        Ok(resp
            .get("status")
            .and_then(|s| s.as_str())
            .map(|s| s == "accept")
            .unwrap_or(false))
    }

    async fn history_dump_chunk(
        &self,
        peer: &foretias_core::foretias::callbacks::PeerAddr,
        local_tbid_hex: &str,
        records: Vec<ChrononRecord>,
    ) -> Result<u64, String> {
        let resp = mirror_rpc(
            &self.json_rpc_transport(),
            peer,
            "history_dump_chunk",
            serde_json::json!({
                "tbid": local_tbid_hex,
                "records": records,
            }),
        )
        .await?;
        Ok(resp
            .get("accepted_count")
            .and_then(|c| c.as_u64())
            .unwrap_or(0))
    }

    async fn history_dump_complete(
        &self,
        peer: &foretias_core::foretias::callbacks::PeerAddr,
        local_tbid_hex: &str,
        total_records: u64,
    ) -> Result<u64, String> {
        let resp = mirror_rpc(
            &self.json_rpc_transport(),
            peer,
            "history_dump_complete",
            serde_json::json!({
                "tbid": local_tbid_hex,
                "total_records": total_records,
            }),
        )
        .await?;
        Ok(resp.get("tick_count").and_then(|c| c.as_u64()).unwrap_or(0))
    }

    async fn mirror_health_check(
        &self,
        peer: &foretias_core::foretias::callbacks::PeerAddr,
        local_tbid_hex: &str,
    ) -> Result<u64, String> {
        let resp = mirror_rpc(
            &self.json_rpc_transport(),
            peer,
            "mirror_health_check",
            serde_json::json!({ "tbid": local_tbid_hex }),
        )
        .await?;
        Ok(resp.get("tick_count").and_then(|c| c.as_u64()).unwrap_or(0))
    }
}

impl Communerd {
    /// Borrow the JsonRpcTransport for direct RPC use. Used by
    /// MirrorDispatcher to invoke methods that don't fit the legacy
    /// `PeerTransport` surface (mirror_announce, history_dump_*, etc.).
    fn json_rpc_transport(&self) -> Arc<JsonRpcTransport> {
        // Concrete transport — for MirrorDispatcher we always want the
        // direct Noise_XX TCP path because mirror methods are not yet
        // wired into the libp2p request_response surface.
        Arc::new(JsonRpcTransport::new(
            self.config.mutual_attest.request_timeout_secs.max(1),
        ))
    }
}

/// Issue a JSON-RPC call via the Noise_XX TCP transport and return the
/// "result" object on success.
async fn mirror_rpc(
    transport: &JsonRpcTransport,
    peer: &foretias_core::foretias::callbacks::PeerAddr,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let transport_peer = PeerAddr {
        json_rpc: peer.json_rpc.clone(),
        peer_id: None,
        last_seen_ns: 0,
    };
    transport
        .json_rpc_call(&transport_peer, method, params)
        .await
        .map_err(|e| format!("{e}"))
}

// ── Phase 3.3: CommunerdetteHost trait implementation ────────────────────

#[async_trait::async_trait]
impl communerdette::CommunerdetteHost for Communerd {
    async fn host_lookup_tbid(
        &self,
        tbid_hex: &str,
        namespace: &str,
    ) -> Option<PeerRegistrationRecord> {
        self.lookup_tbid(tbid_hex, namespace).await
    }

    fn host_lookup_tbid_cached(&self, tbid_hex: &str) -> Option<PeerRegistrationRecord> {
        self.lookup_tbid_cached(tbid_hex)
    }

    fn host_namespace(&self) -> String {
        self.namespace()
    }

    fn host_swarm_available(&self) -> bool {
        self.p2p_cmd_tx().is_some()
    }

    fn host_local_peer_id(&self) -> Option<libp2p::PeerId> {
        self.local_peer_id()
    }

    async fn host_execute_stamp(
        &self,
        peer: &PeerAddr,
        target_tbid: &str,
        content_hex: &str,
        echo: &str,
    ) -> Result<serde_json::Value, TransportError> {
        if peer.peer_id.is_some() && self.p2p_cmd_tx().is_some() {
            match self
                .libp2p_transport
                .route_stamp(peer, target_tbid, content_hex, echo)
                .await
            {
                Ok(r) => Ok(r),
                Err(e) => {
                    tracing::debug!(%peer, ?e, "communerdette: libp2p stamp failed, falling back");
                    self.transport
                        .route_stamp(peer, target_tbid, content_hex, echo)
                        .await
                }
            }
        } else {
            self.transport
                .route_stamp(peer, target_tbid, content_hex, echo)
                .await
        }
    }

    async fn host_execute_calendar_slice(
        &self,
        peer: &PeerAddr,
        tick_start: u64,
        count: u64,
    ) -> Result<Vec<ChrononRecord>, TransportError> {
        if peer.peer_id.is_some() && self.p2p_cmd_tx().is_some() {
            match self
                .libp2p_transport
                .get_calendar_slice(peer, tick_start, count)
                .await
            {
                Ok(r) => Ok(r),
                Err(e) => {
                    tracing::debug!(%peer, ?e, "communerdette: libp2p calendar_slice failed, falling back");
                    self.transport
                        .get_calendar_slice(peer, tick_start, count)
                        .await
                }
            }
        } else {
            self.transport
                .get_calendar_slice(peer, tick_start, count)
                .await
        }
    }

    async fn host_execute_latest_calendar_slice(
        &self,
        peer: &PeerAddr,
        target_tbid: &str,
        count: u64,
    ) -> Result<Vec<ChrononRecord>, TransportError> {
        if peer.peer_id.is_some() && self.p2p_cmd_tx().is_some() {
            match self
                .libp2p_transport
                .get_latest_calendar_slice(peer, target_tbid, count)
                .await
            {
                Ok(r) => return Ok(r),
                Err(e) => {
                    tracing::debug!(%peer, ?e, "communerdette: libp2p latest slice failed, falling back");
                }
            }
        }
        self.transport
            .get_latest_calendar_slice(peer, target_tbid, count)
            .await
    }

    async fn host_execute_channel_bind_challenge(
        &self,
        peer: &PeerAddr,
        nonce_hex: &str,
        channel_id: &str,
        requester_tbid_hex: &str,
    ) -> Result<serde_json::Value, TransportError> {
        // TODO(externalized): wrap params as Externalized<R> before dispatch (Phase 11.4).
        self.transport
            .channel_bind_challenge(peer, nonce_hex, channel_id, requester_tbid_hex)
            .await
    }

    async fn host_execute_ping(&self, peer: &PeerAddr) -> Result<(), TransportError> {
        self.transport.ping(peer).await
    }

    fn host_sign_probity_report(
        &self,
        report: &crate::probity::ProbityReportRecord,
    ) -> Result<Vec<u8>, String> {
        let canonical = report.canonical();
        self.crypto
            .sign(&canonical)
            .map(|sig| sig.bytes.to_vec())
            .map_err(|e| format!("signing failed: {e}"))
    }

    fn host_publish_probity_report(&self, signed_bytes: Vec<u8>) {
        tracing::debug!(
            len = signed_bytes.len(),
            "communerd: probity report published (stub)"
        );
    }

    fn host_chain_anchors(&self) -> Option<Arc<chain_anchor::ChainAnchorCache>> {
        Some(Arc::clone(&self.chain_anchors))
    }
}

fn resolve_known_server(addr_str: &str) -> Result<libp2p::Multiaddr, NodeError> {
    let parts: Vec<&str> = addr_str.rsplitn(2, ':').collect();
    if parts.len() != 2 {
        return Err(NodeError::Internal(format!(
            "invalid known server address: {}",
            addr_str
        )));
    }
    let port: u16 = parts[0]
        .parse()
        .map_err(|e| NodeError::Internal(format!("invalid port in known server: {e}")))?;
    let host = parts[1];

    if host.parse::<std::net::Ipv4Addr>().is_ok() {
        Ok(format!("/ip4/{host}/tcp/{port}")
            .parse()
            .map_err(|e| NodeError::Internal(format!("invalid multiaddr parse: {e}")))?)
    } else if host.parse::<std::net::Ipv6Addr>().is_ok() {
        Ok(format!("/ip6/{host}/tcp/{port}")
            .parse()
            .map_err(|e| NodeError::Internal(format!("invalid multiaddr parse: {e}")))?)
    } else {
        Ok(format!("/dns/{host}/tcp/{port}")
            .parse()
            .map_err(|e| NodeError::Internal(format!("invalid multiaddr parse: {e}")))?)
    }
}

impl PeerMessenger for Communerd {
    fn send_to_peer(
        &self,
        _addr: &CorePeerAddr,
        _method: &str,
        _params: serde_json::Value,
    ) -> Result<serde_json::Value, CoreTransportError> {
        Err(CoreTransportError::Connect(
            "sync PeerMessenger not implemented; use async methods".into(),
        ))
    }

    fn query_community(
        &self,
        query: foretias_core::foretias::callbacks::CommunityQuery,
    ) -> Result<foretias_core::foretias::callbacks::CommunityResponse, CoreTransportError> {
        match query {
            CommunityQuery::KnownPeers => {
                // Bridge sync trait → async PeerPool via tokio block_on.
                // SAFETY: we hold no async-unsafe locks here, and get_peers() is a
                // non-blocking read (tokio::sync::RwLock::read is future-based).
                let peers = match tokio::runtime::Handle::try_current() {
                    Ok(handle) => handle.block_on(async { self.peer_pool.known_peers().await }),
                    Err(_) => {
                        tracing::warn!("query_community: no tokio runtime available, returning empty peer list");
                        Vec::new()
                    }
                };
                // Map our PeerAddr (with json_rpc, peer_id, last_seen_ns) to core PeerAddr (json_rpc only)
                let core_peers: Vec<CorePeerAddr> = peers
                    .into_iter()
                    .filter(|p| !p.json_rpc.is_empty())
                    .map(CorePeerAddr::from)
                    .collect();
                Ok(CommunityResponse::KnownPeers(core_peers))
            }
            CommunityQuery::PeerByAddr(addr) => {
                // Check liveness: is this peer in our pool and does it have a recent last_seen_ns?
                let alive = match tokio::runtime::Handle::try_current() {
                    Ok(handle) => handle.block_on(async {
                        let peers = self.peer_pool.known_peers().await;
                        peers
                            .iter()
                            .any(|p| p.json_rpc == addr.json_rpc && p.last_seen_ns > 0)
                    }),
                    Err(_) => false,
                };
                Ok(CommunityResponse::PeerStatus { peer: addr, alive })
            }
            _ => Err(CoreTransportError::Connect(
                "unhandled CommunityQuery variant".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foretias_core::config::MutualAttestConfig;

    fn make_config() -> CommunerdConfig {
        CommunerdConfig {
            mutual_attest: MutualAttestConfig {
                peers: vec!["127.0.0.1:4002".into()],
                every_n_chronons: 1,
                request_timeout_secs: 5,
            },
            ..Default::default()
        }
    }

    #[test]
    fn communerd_creates_with_peers() {
        let config = make_config();
        let communerd = Communerd::new(config);
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let peers = communerd.known_peers().await;
            assert_eq!(peers.len(), 1);
            assert_eq!(peers[0].json_rpc, "127.0.0.1:4002");
        });
    }

    #[test]
    fn communerd_add_peer() {
        let communerd = Communerd::new(make_config());
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            communerd
                .add_peer(PeerAddr {
                    json_rpc: "127.0.0.1:4003".into(),
                    peer_id: None,
                    last_seen_ns: 0,
                })
                .await;
            let peers = communerd.known_peers().await;
            assert_eq!(peers.len(), 2);
        });
    }

    #[test]
    fn communerd_remove_peer() {
        let communerd = Communerd::new(make_config());
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            communerd
                .remove_peer(&PeerAddr {
                    json_rpc: "127.0.0.1:4002".into(),
                    peer_id: None,
                    last_seen_ns: 0,
                })
                .await;
            assert!(communerd.known_peers().await.is_empty());
        });
    }

    #[test]
    fn communerd_clone_shares_state() {
        let communerd = Communerd::new(make_config());
        let c2 = communerd.clone();
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            c2.add_peer(PeerAddr {
                json_rpc: "127.0.0.1:4004".into(),
                peer_id: None,
                last_seen_ns: 0,
            })
            .await;
            let peers = communerd.known_peers().await;
            assert_eq!(peers.len(), 2);
        });
    }

    #[test]
    fn communerd_config_access() {
        let config = make_config();
        let communerd = Communerd::new(config.clone());
        assert_eq!(
            communerd.config().mutual_attest.peers,
            config.mutual_attest.peers
        );
        assert_eq!(communerd.config().mutual_attest.every_n_chronons, 1);
    }

    #[test]
    fn probity_store_default_score_is_zero() {
        let communerd = Communerd::new(make_config());
        let (score, count) = communerd.get_peer_score("unknown-peer");
        assert_eq!(score, 0.0);
        assert_eq!(count, 0);
    }

    #[test]
    fn line_for_tbid_creates_and_returns_line() {
        let communerd = Communerd::new(make_config());
        let tbid = Tbid::from_raw([0u8; 96]);
        let line = communerd.line_for_tbid(tbid);
        assert_eq!(line.target_tbid(), tbid);
    }

    #[test]
    fn same_tbid_returns_shared_state() {
        let communerd = Communerd::new(make_config());
        let tbid = Tbid::from_raw([1u8; 96]);
        let line1 = communerd.line_for_tbid(tbid);
        let line2 = communerd.line_for_tbid(tbid);
        assert_eq!(line1.target_tbid(), line2.target_tbid());
    }

    #[test]
    fn try_line_for_tbid_returns_none_for_unknown() {
        let communerd = Communerd::new(make_config());
        let tbid = Tbid::from_raw([0u8; 96]);
        assert!(communerd.try_line_for_tbid(tbid).is_none());
    }

    #[test]
    fn try_line_for_tbid_returns_some_after_line_for_tbid() {
        let communerd = Communerd::new(make_config());
        let tbid = Tbid::from_raw([5u8; 96]);
        communerd.line_for_tbid(tbid);
        assert!(communerd.try_line_for_tbid(tbid).is_some());
    }

    #[test]
    fn different_tbids_get_different_lines() {
        let communerd = Communerd::new(make_config());
        let tbid_a = Tbid::from_raw([10u8; 96]);
        let tbid_b = Tbid::from_raw([20u8; 96]);
        let line_a = communerd.line_for_tbid(tbid_a);
        let line_b = communerd.line_for_tbid(tbid_b);
        assert_ne!(line_a.target_tbid(), line_b.target_tbid());
    }

    #[test]
    fn clone_shares_communerdette_registry() {
        let communerd = Communerd::new(make_config());
        let tbid = Tbid::from_raw([42u8; 96]);
        communerd.line_for_tbid(tbid);
        let c2 = communerd.clone();
        assert!(c2.try_line_for_tbid(tbid).is_some());
    }

    #[test]
    fn shutdown_relationships_cancels_all() {
        let communerd = Communerd::new(make_config());
        let tbid = Tbid::from_raw([100u8; 96]);
        let line = communerd.line_for_tbid(tbid);
        assert!(!line.shutdown_token().is_cancelled());

        communerd.shutdown_relationships();
        assert!(line.shutdown_token().is_cancelled());
    }

    #[test]
    fn shutdown_relationships_does_not_affect_new_lines() {
        let communerd = Communerd::new(make_config());
        communerd.shutdown_relationships();

        let tbid = Tbid::from_raw([200u8; 96]);
        let line = communerd.line_for_tbid(tbid);
        assert!(!line.shutdown_token().is_cancelled());
    }

    // ── Group 4b: peer-change callback ──────────────────────────────────────

    /// Captures `on_peer_change` invocations for assertions.
    #[derive(Default)]
    struct CaptureCallback {
        events: parking_lot::Mutex<Vec<Vec<CorePeerAddr>>>,
    }

    impl PeerChangeCallback for CaptureCallback {
        fn on_peer_change(&self, peers: Vec<CorePeerAddr>) {
            self.events.lock().push(peers);
        }
    }

    impl CaptureCallback {
        fn events(&self) -> Vec<Vec<CorePeerAddr>> {
            self.events.lock().clone()
        }
    }

    #[tokio::test]
    async fn peer_change_callback_fires_on_add_peer() {
        let communerd = Communerd::new(make_config());
        let cb = Arc::new(CaptureCallback::default());
        communerd.set_peer_change_callback(Some(Arc::clone(&cb) as Arc<dyn PeerChangeCallback>));

        let starting = cb.events().len();
        communerd
            .add_peer(PeerAddr {
                json_rpc: "127.0.0.1:7777".into(),
                peer_id: None,
                last_seen_ns: 0,
            })
            .await;

        let events = cb.events();
        assert!(
            events.len() > starting,
            "add_peer must fire at least one peer-change event"
        );
        let latest = events.last().expect("at least one event");
        assert!(
            latest.iter().any(|p| p.json_rpc == "127.0.0.1:7777"),
            "snapshot must include the newly-added peer"
        );
    }

    #[tokio::test]
    async fn peer_change_callback_fires_on_remove_peer() {
        let communerd = Communerd::new(make_config());
        let new_peer = PeerAddr {
            json_rpc: "127.0.0.1:8888".into(),
            peer_id: None,
            last_seen_ns: 0,
        };
        communerd.add_peer(new_peer.clone()).await;

        let cb = Arc::new(CaptureCallback::default());
        communerd.set_peer_change_callback(Some(Arc::clone(&cb) as Arc<dyn PeerChangeCallback>));

        communerd.remove_peer(&new_peer).await;

        let events = cb.events();
        assert!(
            !events.is_empty(),
            "remove_peer must fire a peer-change event"
        );
        let latest = events.last().expect("at least one event");
        assert!(
            !latest.iter().any(|p| p.json_rpc == "127.0.0.1:8888"),
            "snapshot after remove_peer must not include the removed peer"
        );
    }

    #[tokio::test]
    async fn peer_change_callback_can_be_cleared() {
        let communerd = Communerd::new(make_config());
        let cb = Arc::new(CaptureCallback::default());
        communerd.set_peer_change_callback(Some(Arc::clone(&cb) as Arc<dyn PeerChangeCallback>));

        // Clear the callback before any pool change.
        communerd.set_peer_change_callback(None);
        communerd
            .add_peer(PeerAddr {
                json_rpc: "127.0.0.1:9999".into(),
                peer_id: None,
                last_seen_ns: 0,
            })
            .await;

        assert!(
            cb.events().is_empty(),
            "cleared callback must not receive events"
        );
    }

    // ── Local Swarm Enablement R2/R6: discovery admission ───────────────────

    /// Signed registration value for a fresh TBID, as Chronomatter signs it.
    fn signed_peer_value(peer_id: &libp2p::PeerId, rpc: &str) -> (Tbid, Vec<u8>) {
        let (tbid, secret) =
            foretias_core::foretias::types::TbidSecret::generate().expect("tbid keypair");
        let mut record = PeerRegistrationRecord::new(
            peer_id.to_string(),
            tbid.to_hex(),
            "/ip4/127.0.0.1/tcp/47380".to_string(),
            rpc.to_string(),
            1_000_000_000,
            1,
            vec![PeerCapability::AttestWilling],
        );
        let sig = secret.sign(&record.canonical_payload()).expect("tbid sign");
        record.set_signature(sig.as_bytes()[..64].to_vec());
        (tbid, serde_json::to_vec(&record).expect("serialize"))
    }

    #[test]
    fn chronomatter_signed_registration_is_accepted_under_its_key() {
        let communerd = Communerd::new(make_config());
        let crypto = communerd.crypto_server();
        let peer = libp2p::PeerId::random();
        let (tbid, value) = signed_peer_value(&peer, "127.0.0.1:47381");
        let record = registration::accept_peer_record(&value, &peer, crypto.as_ref(), None)
            .expect("TBID-owner-signed record accepted");
        assert_eq!(record.tbid(), tbid.to_hex());
    }

    fn kad_record(key: &kad::RecordKey, value: Vec<u8>) -> kad::Record {
        kad::Record {
            key: key.clone(),
            value,
            publisher: None,
            expires: None,
        }
    }

    /// D8 regression: malformed, oversized, unsigned and replayed records must
    /// never stop the long-lived DHT event loop; later valid records still land.
    #[tokio::test]
    async fn hostile_registration_records_do_not_stop_the_dht_loop() {
        let communerd = Communerd::new(make_config());
        let ns = communerd.namespace();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let loop_task = tokio::spawn(Communerd::gossip_event_loop(GossipLoopConfig::new(
            rx,
            None,
            Arc::clone(&communerd.probity_store),
            communerd.crypto_server(),
            Arc::clone(&communerd.clock),
            None,
            communerd.peer_pool.clone(),
            Arc::clone(&communerd.tbid_index),
            Arc::clone(&communerd.pending_lookups),
            Arc::clone(&communerd.pending_family_lookups),
            communerd.clone(),
        )));

        let attacker = libp2p::PeerId::random();
        let victim = libp2p::PeerId::random();
        let (victim_tbid, victim_value) = signed_peer_value(&victim, "127.0.0.1:47382");
        let mut unsigned: PeerRegistrationRecord =
            serde_json::from_slice(&signed_peer_value(&attacker, "127.0.0.1:47383").1)
                .expect("decode");
        unsigned.set_signature(Vec::new());
        let attacker_key = registration::peer_record_key(&ns, &attacker);
        let hostile = vec![
            kad_record(&attacker_key, Vec::new()),
            kad_record(&attacker_key, b"\xff\x00 not json".to_vec()),
            kad_record(&attacker_key, vec![b'['; 64 * 1024]),
            kad_record(
                &attacker_key,
                serde_json::to_vec(&unsigned).expect("encode"),
            ),
            // A victim's valid record replayed under the attacker's key.
            kad_record(&attacker_key, victim_value.clone()),
        ];
        tx.send(NetworkEvent::RecordRetrieved {
            key: attacker_key.clone(),
            records: hostile,
        })
        .expect("loop alive");
        // Records under a key of no recognised shape are ignored too.
        tx.send(NetworkEvent::RecordRetrieved {
            key: kad::RecordKey::new(&"/foretias/x/peer/garbage/v1"),
            records: vec![kad_record(&attacker_key, victim_value.clone())],
        })
        .expect("loop alive");
        let (good_tbid, good_value) = signed_peer_value(&victim, "127.0.0.1:47382");
        let victim_key = registration::peer_record_key(&ns, &victim);
        tx.send(NetworkEvent::RecordRetrieved {
            key: victim_key.clone(),
            records: vec![kad_record(&victim_key, good_value)],
        })
        .expect("loop alive after hostile records");

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while communerd.discovered_tbids().is_empty() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(!loop_task.is_finished(), "DHT event loop must keep running");
        assert_eq!(
            communerd.discovered_tbids(),
            vec![good_tbid],
            "only the valid record under its own key is admitted"
        );
        assert_ne!(victim_tbid, good_tbid);
        drop(tx);
        loop_task
            .await
            .expect("loop exits cleanly when the swarm closes");
    }

    #[tokio::test]
    async fn max_discovered_peers_caps_pool_growth() {
        let communerd = Communerd::new(make_config()); // pool seeded with 1 peer
        communerd
            .max_discovered_peers
            .store(2, std::sync::atomic::Ordering::Relaxed);
        let pool = communerd.peer_pool.clone();
        let addr = |rpc: &str| PeerAddr {
            json_rpc: rpc.to_string(),
            peer_id: None,
            last_seen_ns: 0,
        };
        assert_eq!(
            communerd
                .admit_discovered(&pool, &addr("127.0.0.1:6101"))
                .await,
            Admission::New
        );
        pool.add_peer(addr("127.0.0.1:6101")).await;
        assert_eq!(
            communerd
                .admit_discovered(&pool, &addr("127.0.0.1:6102"))
                .await,
            Admission::AtCapacity,
            "pool at cap must not grow"
        );
        assert_eq!(
            communerd
                .admit_discovered(&pool, &addr("127.0.0.1:6101"))
                .await,
            Admission::Known
        );
    }
}
