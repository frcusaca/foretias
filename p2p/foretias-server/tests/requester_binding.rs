//! `stamp_my_chronon` requester binding over real transports
//! (`COMBINED_GROUP4_SPEC.md` §5.4 step 1).
//!
//! The claimed `requester_tbid` must be the connection's authenticated TBID:
//! - libp2p: the TBID whose owner-signed DHT registration names the connection's
//!   PeerId is accepted; another family's TBID or an unregistered TBID is refused;
//! - PtP Noise_XX TCP: the remote static key is bound to no TBID, so every
//!   requester-scoped request is refused.
//!
//! The libp2p test runs three in-process swarms (real TCP, real Kademlia).
//! Ports: Local Swarm finalize block 47400–47599 (`FORETIAS_BINDING_TEST_P2P_BASE`
//! moves the libp2p base; default 47400, uses base..base+2).

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;

use foretias_core::config::CommunerdConfig;
use foretias_core::crypto_server::{self, CryptoPublicKey, CryptoServer, ForetiasCurve};
use foretias_core::error::NodeError;
use foretias_core::foretias::types::Tbid;
use foretias_server::communerd::p2p::swarm::{CommunerdRpcHandler, SwarmCommand};
use foretias_server::communerd::transport::TransportError;
use foretias_server::communerd::{Communerd, DiscoveryRequest, RegistrationSigner};
use foretias_server::server::jsonrpc::REQUESTER_NOT_BOUND;
use foretias_server::server::TimeFamilyServer;

const NAMESPACE: &str = "requester-binding-test";
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(60);

fn p2p_base() -> u16 {
    std::env::var("FORETIAS_BINDING_TEST_P2P_BASE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(47400)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .expect("ephemeral port")
}

/// A family's TBID owner that signs registrations with the TBID's Ed25519 key.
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
        // TBID = Ed25519 public key (32) ‖ SLH-DSA half (64, filler: registration
        // validation only consumes the Ed25519 half).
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

/// A bare family node (Communerd + swarm + registration) that knows `known`.
async fn start_family(p2p_port: u16, known: &str) -> (Communerd, Tbid) {
    let family = Arc::new(TestFamily::new());
    let tbid = family.tbid;
    let communerd = Communerd::new(CommunerdConfig::default());
    let listen = format!("/ip4/127.0.0.1/tcp/{p2p_port}")
        .parse()
        .expect("listen multiaddr");
    let rpc = format!("127.0.0.1:{}", free_port());
    communerd
        .enable_p2p(Some(listen), Vec::new(), NAMESPACE, Some(&rpc), None)
        .await
        .expect("enable_p2p");
    let request = DiscoveryRequest::builder()
        .known_servers(vec![known.to_string()])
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
    (communerd, tbid)
}

/// The receiving family: a full `TimeFamilyServer` wired as the libp2p RPC
/// handler exactly as `foretias serve` wires it (`main.rs` `setup_p2p`).
async fn start_server(p2p_port: u16) -> Arc<TimeFamilyServer> {
    let rpc = format!("127.0.0.1:{}", free_port());
    let server = Arc::new(
        TimeFamilyServer::new(&rpc, 1_000_000_000)
            .expect("server")
            .with_communerd(CommunerdConfig::default()),
    );
    server.calendar().start_task_queue();
    let communerd = server.communerd().expect("communerd").clone();
    let handler: Arc<dyn CommunerdRpcHandler> = server.clone();
    communerd
        .enable_p2p(
            Some(
                format!("/ip4/127.0.0.1/tcp/{p2p_port}")
                    .parse()
                    .expect("listen multiaddr"),
            ),
            Vec::new(),
            NAMESPACE,
            Some(&rpc),
            Some(handler),
        )
        .await
        .expect("enable_p2p");
    let request = DiscoveryRequest::builder()
        .known_servers(Vec::new())
        .namespace(NAMESPACE.to_string())
        .tbid(server.tbid())
        .chronon_ns(1_000_000_000)
        .json_rpc_addr(rpc)
        .max_peers(64)
        .signer(server.chronomatter().clone() as Arc<dyn RegistrationSigner>)
        .build();
    communerd
        .register_and_discover(request)
        .expect("register_and_discover");
    server
}

/// Send one JSON-RPC request from `from` to `to` over libp2p request-response.
async fn libp2p_call(
    from: &Communerd,
    to: libp2p::PeerId,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, TransportError> {
    let (reply, rx) = tokio::sync::oneshot::channel();
    from.p2p_cmd_tx()
        .expect("swarm running")
        .send(SwarmCommand::RequestResponse {
            peer_id: to,
            request: serde_json::json!({
                "jsonrpc": "2.0", "method": method, "params": params, "id": 1,
            }),
            reply,
        })
        .expect("swarm command channel open");
    tokio::time::timeout(Duration::from_secs(15), rx)
        .await
        .expect("libp2p RPC timed out")
        .expect("reply channel dropped")
}

fn assert_not_bound(result: Result<serde_json::Value, TransportError>, needle: &str) {
    match result {
        Err(TransportError::Rpc { code, message }) => {
            assert_eq!(code, REQUESTER_NOT_BOUND, "{message}");
            assert!(
                message.contains(needle),
                "expected {needle:?} in {message:?}"
            );
        }
        other => panic!("requester must be refused with REQUESTER_NOT_BOUND, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stamp_my_chronon_over_libp2p_binds_requester_to_authenticated_peer() {
    let base = p2p_base();
    let server = start_server(base).await;
    let known = format!("127.0.0.1:{base}");
    let (alice, alice_tbid) = start_family(base + 1, &known).await;
    let (carol, carol_tbid) = start_family(base + 2, &known).await;
    let server_com = server.communerd().expect("communerd").clone();
    let server_peer = server_com.local_peer_id().expect("server PeerId");

    let deadline = Instant::now() + DISCOVERY_TIMEOUT;
    loop {
        let found = server_com.discovered_tbids();
        if found.contains(&alice_tbid) && found.contains(&carol_tbid) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "server must discover both families' signed registrations"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // Alice claiming Carol's TBID: Carol's owner-signed registration names
    // Carol's PeerId, not the one libp2p authenticated for Alice.
    let impostor = libp2p_call(
        &alice,
        server_peer,
        "stamp_my_chronon",
        serde_json::json!({"requester_tbid": carol_tbid.to_hex(), "chronon_number": 1}),
    )
    .await;
    assert_not_bound(impostor, "different libp2p peer");

    let unregistered = libp2p_call(
        &alice,
        server_peer,
        "stamp_my_chronon",
        serde_json::json!({"requester_tbid": "cd".repeat(96), "chronon_number": 1}),
    )
    .await;
    assert_not_bound(unregistered, "no verified DHT registration");

    let block_impostor = libp2p_call(
        &alice,
        server_peer,
        "stamp_my_chronon_block",
        serde_json::json!({"requester_tbid": carol_tbid.to_hex(), "epoch_number": 1}),
    )
    .await;
    assert_not_bound(block_impostor, "different libp2p peer");

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        server.calendar().attestation_stats().attempted,
        0,
        "refused requests must not queue an attestation"
    );

    // The legitimate case: Alice claiming her own TBID.
    let own = libp2p_call(
        &alice,
        server_peer,
        "stamp_my_chronon",
        serde_json::json!({"requester_tbid": alice_tbid.to_hex(), "chronon_number": 1}),
    )
    .await
    .expect("a requester bound to its PeerId must be accepted");
    assert_eq!(own["status"], "queued");
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.calendar().attestation_stats().attempted == 0 {
        assert!(Instant::now() < deadline, "the queued attestation must run");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    for com in [&alice, &carol, server_com.as_ref()] {
        com.stop_discovery();
    }
}

/// One JSON-RPC call over PtP Noise_XX TCP (fresh client static key).
async fn noise_call(
    addr: &str,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, (i64, String)> {
    let addr = addr.to_string();
    let method = method.to_string();
    // NoiseSession is !Send: run it on a dedicated current-thread runtime.
    tokio::task::spawn_blocking(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        rt.block_on(async move {
            let stream = tokio::net::TcpStream::connect(&addr)
                .await
                .expect("connect");
            let (_pk, sk) =
                foretias_core::core::identity::generate_ed25519_keypair().expect("keygen");
            let (mut session, stream) =
                foretias_core::noise::noise_handshake(stream, &sk.bytes, None, true)
                    .await
                    .expect("noise handshake");
            let (reader, mut writer) = stream.into_split();
            let mut reader = tokio::io::BufReader::new(reader);
            let request = serde_json::json!({
                "jsonrpc": "2.0", "method": method, "params": params, "id": 1,
            });
            let ct = session
                .send(&serde_json::to_vec(&request).expect("serialize"))
                .expect("noise send");
            let len = u32::try_from(ct.len()).expect("frame size").to_le_bytes();
            writer.write_all(&len).await.expect("write len");
            writer.write_all(&ct).await.expect("write body");
            writer.flush().await.expect("flush");
            let mut len_buf = [0u8; 4];
            tokio::io::AsyncReadExt::read_exact(&mut reader, &mut len_buf)
                .await
                .expect("read len");
            let mut body = vec![0u8; u32::from_le_bytes(len_buf) as usize];
            tokio::io::AsyncReadExt::read_exact(&mut reader, &mut body)
                .await
                .expect("read body");
            let response: serde_json::Value =
                serde_json::from_slice(&session.recv(&body).expect("noise recv"))
                    .expect("response JSON");
            match response.get("error").filter(|e| !e.is_null()) {
                Some(err) => Err((
                    err["code"].as_i64().unwrap_or(0),
                    err["message"].as_str().unwrap_or("").to_string(),
                )),
                None => Ok(response["result"].clone()),
            }
        })
    })
    .await
    .expect("noise client thread")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stamp_my_chronon_over_ptp_noise_is_refused() {
    let addr = format!("127.0.0.1:{}", free_port());
    let server = Arc::new(TimeFamilyServer::new(&addr, 1_000_000_000).expect("server"));
    server.calendar().start_task_queue();
    let handle = Arc::clone(&server).start_tcp().expect("start_tcp");
    let deadline = Instant::now() + Duration::from_secs(10);
    while tokio::net::TcpStream::connect(&addr).await.is_err() {
        assert!(Instant::now() < deadline, "server must listen");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Even the server's own TBID cannot be claimed: nothing on this transport
    // binds the client's Noise static key to any TBID.
    for (method, params) in [
        (
            "stamp_my_chronon",
            serde_json::json!({"requester_tbid": server.tbid().to_hex(), "chronon_number": 1}),
        ),
        (
            "stamp_my_chronon_block",
            serde_json::json!({"requester_tbid": server.tbid().to_hex(), "epoch_number": 1}),
        ),
    ] {
        let (code, message) = noise_call(&addr, method, params)
            .await
            .expect_err("PtP Noise requester must be refused");
        assert_eq!(code, i64::from(REQUESTER_NOT_BOUND), "{method}: {message}");
        assert!(message.contains("PtP Noise"), "{method}: {message}");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.calendar().attestation_stats().attempted, 0);
    handle.abort();
}
