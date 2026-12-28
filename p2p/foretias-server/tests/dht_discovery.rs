//! D8 regression (LOCAL_SWARM_ENABLEMENT_SPEC §5 D8): every family is discoverable.
//!
//! Before D8, every family wrote its `PeerRegistrationRecord` to one shared
//! Kademlia key (`/foretias/{ns}/peers/v1`); each storing node kept only the
//! last write, so a family discovered a varying subset of the others. These
//! tests run several in-process libp2p Communerds (real TCP, real Kademlia, no
//! mocks) that each claim a distinct TBID, and require a full mesh of
//! signature-validated discoveries.
//!
//! Multi-swarm, tens of seconds: `#[ignore]`d like Toppoli. Run with
//! `cargo test -p foretias-server --test dht_discovery -- --include-ignored`.
//! Ports: Stream H block 47300–47399 (`FORETIAS_DHT_TEST_P2P_BASE` moves it).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use foretias_core::config::CommunerdConfig;
use foretias_core::crypto_server::{self, CryptoPublicKey, CryptoServer, ForetiasCurve};
use foretias_core::error::NodeError;
use foretias_core::foretias::types::Tbid;
use foretias_server::communerd::p2p::swarm::SwarmCommand;
use foretias_server::communerd::registration::{peer_record_key, registry_key};
use foretias_server::communerd::{
    Communerd, DiscoveryRequest, PeerRegistrationRecord, RegistrationSigner,
};

const NAMESPACE: &str = "dht-discovery-test";
const DEFAULT_P2P_BASE: u16 = 47300;
/// Bound on reaching a full mesh (registration round cadence is 15 s).
const MESH_TIMEOUT: Duration = Duration::from_secs(60);

fn p2p_base() -> u16 {
    std::env::var("FORETIAS_DHT_TEST_P2P_BASE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_P2P_BASE)
}

/// A family's TBID owner: signs registration records with the TBID's Ed25519 key.
struct TestFamily {
    crypto: Arc<dyn CryptoServer>,
    tbid: Tbid,
}

impl TestFamily {
    fn new() -> Self {
        let crypto: Arc<dyn CryptoServer> =
            Arc::from(crypto_server::new_software(ForetiasCurve::Ed25519).expect("libsodium"));
        let CryptoPublicKey::Ed25519(pk) = crypto.public_key() else {
            panic!("software crypto must expose an Ed25519 public key");
        };
        // TBID layout: Ed25519 public key (32) ‖ SLH-DSA half (64, filler here:
        // registration validation only consumes the Ed25519 half).
        let mut raw = [0u8; 96];
        raw[..32].copy_from_slice(&pk.bytes);
        raw[32..].fill(0x5A);
        Self {
            crypto,
            tbid: Tbid::from_raw(raw),
        }
    }
}

impl RegistrationSigner for TestFamily {
    fn sign_registration(&self, canonical: &[u8]) -> Result<Vec<u8>, NodeError> {
        Ok(self
            .crypto
            .sign(canonical)
            .map_err(NodeError::Crypto)?
            .bytes
            .to_vec())
    }
}

/// One in-process node: Communerd + libp2p swarm + registration loop.
struct Node {
    communerd: Communerd,
    tbid: Tbid,
}

impl Node {
    async fn start(p2p_port: u16, known_servers: Vec<String>) -> Self {
        let family = Arc::new(TestFamily::new());
        let tbid = family.tbid;
        let communerd = Communerd::new(CommunerdConfig::default());
        let listen = format!("/ip4/127.0.0.1/tcp/{p2p_port}")
            .parse()
            .expect("listen multiaddr");
        let rpc = format!("127.0.0.1:{}", p2p_port + 50);
        communerd
            .enable_p2p(Some(listen), Vec::new(), NAMESPACE, Some(&rpc), None)
            .await
            .expect("enable_p2p");
        let request = DiscoveryRequest::builder()
            .known_servers(known_servers)
            .namespace(NAMESPACE.to_string())
            .tbid(tbid)
            .chronon_ns(1_000_000_000)
            .json_rpc_addr(rpc)
            .max_peers(64)
            .signer(family as Arc<dyn RegistrationSigner>)
            .build();
        communerd
            .register_and_discover(request)
            .expect("register_and_discover");
        Self { communerd, tbid }
    }

    fn discovered(&self) -> BTreeSet<String> {
        self.communerd
            .discovered_tbids()
            .iter()
            .filter(|t| **t != self.tbid)
            .map(Tbid::to_hex)
            .collect()
    }
}

/// Start `n` nodes on consecutive ports from `base`; nodes 1.. know only node 0.
async fn start_nodes(base: u16, n: u16) -> Vec<Node> {
    let mut nodes = Vec::with_capacity(usize::from(n));
    nodes.push(Node::start(base, Vec::new()).await);
    for i in 1..n {
        nodes.push(Node::start(base + i, vec![format!("127.0.0.1:{base}")]).await);
    }
    nodes
}

/// Poll until every node has discovered every other node's TBID (or timeout).
async fn wait_full_mesh(nodes: &[Node], timeout: Duration) -> (bool, Vec<BTreeSet<String>>) {
    let deadline = Instant::now() + timeout;
    loop {
        let found: Vec<BTreeSet<String>> = nodes.iter().map(Node::discovered).collect();
        let full = nodes.iter().zip(&found).all(|(me, f)| {
            nodes
                .iter()
                .filter(|o| o.tbid != me.tbid)
                .all(|o| f.contains(&o.tbid.to_hex()))
        });
        if full || Instant::now() > deadline {
            return (full, found);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "dht: in-process multi-swarm ~20-60s"]
async fn every_family_discovers_every_other_family() {
    const N: u16 = 5;
    let started = Instant::now();
    let nodes = start_nodes(p2p_base(), N).await;
    let (full, found) = wait_full_mesh(&nodes, MESH_TIMEOUT).await;
    let counts: Vec<usize> = found.iter().map(BTreeSet::len).collect();
    eprintln!(
        "full mesh = {full} after {:?}; per-node discovered counts = {counts:?}",
        started.elapsed()
    );
    assert!(
        full,
        "each of {N} families must discover the other {}: counts = {counts:?}",
        N - 1
    );
    for node in &nodes {
        node.communerd.stop_discovery();
    }
}

/// A node that joins the registry with a hostile registration value under its
/// own per-peer key (it provides the registry key like an honest node).
async fn start_adversary(p2p_port: u16, bootstrap_port: u16, value: Vec<u8>) -> Communerd {
    let communerd = Communerd::new(CommunerdConfig::default());
    let listen = format!("/ip4/127.0.0.1/tcp/{p2p_port}")
        .parse()
        .expect("listen multiaddr");
    let dial = format!("/ip4/127.0.0.1/tcp/{bootstrap_port}")
        .parse()
        .expect("dial multiaddr");
    communerd
        .enable_p2p(Some(listen), vec![dial], NAMESPACE, None, None)
        .await
        .expect("enable_p2p");
    let peer = communerd.local_peer_id().expect("peer id");
    let cmd_tx = communerd.p2p_cmd_tx().expect("swarm running");
    tokio::spawn(async move {
        // Re-publish a few times so the value lands once routing settles.
        for _ in 0..6 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let key = peer_record_key(NAMESPACE, &peer);
            let record = libp2p::kad::Record {
                key: key.clone(),
                value: value.clone(),
                publisher: Some(peer),
                expires: None,
            };
            let _ = cmd_tx.send(SwarmCommand::Bootstrap);
            let _ = cmd_tx.send(SwarmCommand::PutRecord { key, record });
            let _ = cmd_tx.send(SwarmCommand::Provide {
                key: registry_key(NAMESPACE),
            });
        }
    });
    communerd
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "dht: in-process multi-swarm ~20-60s"]
async fn hostile_registry_entries_do_not_block_discovery() {
    let base = p2p_base() + 20;
    let mut nodes = start_nodes(base, 3).await;

    // Unsigned (legacy) record claiming a fresh, never-registered TBID.
    let ghost = TestFamily::new();
    let unsigned = PeerRegistrationRecord::new(
        "placeholder".into(),
        ghost.tbid.to_hex(),
        format!("/ip4/127.0.0.1/tcp/{}", base + 10),
        format!("127.0.0.1:{}", base + 60),
        1_000_000_000,
        1,
        Vec::new(),
    );
    let adversaries = [
        start_adversary(
            base + 10,
            base,
            serde_json::to_vec(&unsigned).expect("encode"),
        )
        .await,
        start_adversary(base + 11, base, b"\x00\xff definitely not json".to_vec()).await,
        start_adversary(base + 12, base, vec![b'{'; 8 * 1024]).await,
    ];

    // A late honest joiner must still be found by everyone, and find everyone.
    tokio::time::sleep(Duration::from_secs(8)).await;
    nodes.push(Node::start(base + 3, vec![format!("127.0.0.1:{base}")]).await);

    let (full, found) = wait_full_mesh(&nodes, MESH_TIMEOUT).await;
    let counts: Vec<usize> = found.iter().map(BTreeSet::len).collect();
    assert!(
        full,
        "honest full mesh despite hostile entries: counts = {counts:?}"
    );
    for (i, f) in found.iter().enumerate() {
        assert!(
            !f.contains(&ghost.tbid.to_hex()),
            "node {i} admitted an unsigned registration"
        );
        assert_eq!(f.len(), nodes.len() - 1, "node {i}: only honest families");
    }
    for node in &nodes {
        node.communerd.stop_discovery();
    }
    drop(adversaries);
}
