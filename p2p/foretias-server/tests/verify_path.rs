//! Verify-path regressions (Local Swarm Enablement, Stream B, spec R5/R6).
//!
//! These tests drive the real JSON-RPC entry points that production uses:
//! the Noise TCP listener (`start_tcp`, one dedicated thread + current-thread
//! runtime per connection) and the libp2p inbound `CommunerdRpcHandler`.
//! Handlers reachable from either path must never call
//! `Handle::current().block_on(..)`: inside an async context that panics with
//! "Cannot start a runtime from within a runtime", which drops the connection.
//!
//! Ports come from Stream B's block (RPC 6200–6299) so concurrent multi-process
//! test runs on the same host do not collide.

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Duration;

use foretias_core::config::CommunerdConfig;
use foretias_core::foretias::tick::ForetisRecord;
use foretias_server::communerd::p2p::swarm::CommunerdRpcHandler;
use foretias_server::noise_json_rpc;
use foretias_server::server::TimeFamilyServer;
use foretias_server::PtPError;
use foretias_server::{Foretias, ForetiasError};
use serde_json::{json, Value};

const RPC_TIMEOUT: Duration = Duration::from_secs(20);

/// Next candidate port; a shared counter keeps parallel tests in this binary
/// from probing (and then both binding) the same free port.
static NEXT_PORT: AtomicU16 = AtomicU16::new(6200);

/// Reserve a free RPC port inside Stream B's assigned block.
fn free_port_in_block() -> u16 {
    std::iter::from_fn(|| Some(NEXT_PORT.fetch_add(1, Ordering::Relaxed)))
        .take_while(|p| *p < 6300)
        .find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .expect("no free port in 6200..6300")
}

/// Start a Noise TCP server with Communerd attached; return it and its address.
async fn start_server_with_communerd() -> (Arc<TimeFamilyServer>, String) {
    let addr = format!("127.0.0.1:{}", free_port_in_block());
    let server = Arc::new(
        TimeFamilyServer::new(&addr, 1_000_000_000)
            .expect("server")
            .with_communerd(CommunerdConfig::default()),
    );
    let _listener = Arc::clone(&server).start_tcp().expect("start_tcp");
    wait_for_listener(&addr).await;
    (server, addr)
}

async fn wait_for_listener(addr: &str) {
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(addr).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("listener at {addr} never came up");
}

/// A stamp issued by an unrelated server (foreign TBID, no shared calendar).
fn foreign_stamp(content: &[u8]) -> Value {
    let issuer = TimeFamilyServer::new("127.0.0.1:0", 1_000_000_000).expect("issuer");
    let stamped = issuer
        .chronomatter()
        .stamp(content.to_vec(), "foreign".into())
        .expect("stamp");
    json!({
        "foretis": stamped.foretis(),
        "signature": hex::encode(stamped.signature_bytes()),
        "signature_algorithm": stamped.signature_algorithm(),
    })
}

/// The transport must deliver a JSON-RPC answer. A JSON-RPC error object
/// (`PtPError::Rpc`) is an answer; a dropped connection, Noise failure or
/// timeout means the handler thread died (the nested `block_on` panic).
fn assert_answered(method: &str, outcome: &Result<Value, PtPError>) {
    match outcome {
        Ok(_) | Err(PtPError::Rpc { .. }) => {}
        Err(e) => panic!("{method}: connection failed instead of answering: {e:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_over_noise_tcp_with_communerd_answers() {
    let (server, addr) = start_server_with_communerd().await;
    let outcome = noise_json_rpc(&addr, "status", json!({}), RPC_TIMEOUT).await;
    assert_answered("status", &outcome);
    let result = outcome.expect("status must succeed");
    assert_eq!(
        result.get("tbid").and_then(Value::as_str),
        Some(server.tbid().to_hex().as_str())
    );
    assert_eq!(result.get("peer_count").and_then(Value::as_u64), Some(0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_via_libp2p_inbound_handler_with_communerd_answers() {
    let server = TimeFamilyServer::new("127.0.0.1:0", 1_000_000_000)
        .expect("server")
        .with_communerd(CommunerdConfig::default());
    let resp = CommunerdRpcHandler::handle(&server, libp2p::PeerId::random(), "status", json!({}))
        .await
        .expect("libp2p inbound status must answer");
    assert!(
        resp.get("result").is_some(),
        "status result missing: {resp}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_node_verify_over_noise_tcp_answers() {
    let (_server, addr) = start_server_with_communerd().await;
    let content = b"cross-node-verify-regression";
    let mut params = foreign_stamp(content);
    params["content"] = json!(hex::encode(content));
    params["cross_node"] = json!(true);
    let outcome = noise_json_rpc(&addr, "verify", params, RPC_TIMEOUT).await;
    assert_answered("verify(cross_node)", &outcome);
    // No peer knows the owner TBID here: that is an error, never `valid: false`.
    match outcome {
        Err(PtPError::Rpc { message, .. }) => {
            assert!(
                message.contains("unavailable"),
                "unexpected error: {message}"
            );
        }
        other => panic!("unreachable owner must be a JSON-RPC error, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn route_stamp_to_foreign_tbid_over_noise_tcp_answers() {
    let (_server, addr) = start_server_with_communerd().await;
    let foreign = TimeFamilyServer::new("127.0.0.1:0", 1_000_000_000).expect("foreign");
    let params = json!({
        "target_tbid": foreign.tbid().to_hex(),
        "content": hex::encode(b"route-me"),
    });
    let outcome = noise_json_rpc(&addr, "route_stamp", params, RPC_TIMEOUT).await;
    assert_answered("route_stamp", &outcome);
}

// ── Client verify / verify-with-proof over the real Noise transport ──────────

/// Start a plain Noise TCP server (no Communerd); return it and its address.
async fn start_plain_server() -> (Arc<TimeFamilyServer>, String) {
    let addr = format!("127.0.0.1:{}", free_port_in_block());
    let server = Arc::new(TimeFamilyServer::new(&addr, 1_000_000_000).expect("server"));
    let _listener = Arc::clone(&server).start_tcp().expect("start_tcp");
    wait_for_listener(&addr).await;
    (server, addr)
}

/// Parse a stamp envelope (`{foretis, signature, signature_algorithm}`).
fn stamp_parts(stamp: &Value) -> (ForetisRecord, Vec<u8>, String) {
    let foretis = serde_json::from_value(stamp["foretis"].clone()).expect("foretis");
    let signature = hex::decode(stamp["signature"].as_str().expect("sig")).expect("hex");
    let algorithm = stamp["signature_algorithm"]
        .as_str()
        .expect("alg")
        .to_string();
    (foretis, signature, algorithm)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_verify_own_stamp_reports_server_method() {
    let (_server, addr) = start_plain_server().await;
    let client = Foretias::connect_one("vp-own".into(), addr, None).expect("client");
    let content = b"own stamp";
    let (foretis, sig, alg) = client.stamp(content, String::new()).await.expect("stamp");

    let outcome = client
        .verify_detailed(content, &foretis, &sig, &alg)
        .await
        .expect("verify");
    assert!(outcome.valid());
    assert_eq!(outcome.method(), "local");

    let report = client
        .verify_with_proof(content, &foretis, &sig, &alg)
        .await
        .expect("verify-with-proof of the server's own stamp");
    assert!(report.verified);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_verify_with_proof_wrong_content_is_false_not_error() {
    let (_server, addr) = start_plain_server().await;
    let client = Foretias::connect_one("vp-wrong".into(), addr, None).expect("client");
    let (foretis, sig, alg) = client
        .stamp(b"original", String::new())
        .await
        .expect("stamp");
    let report = client
        .verify_with_proof(b"tampered", &foretis, &sig, &alg)
        .await
        .expect("evidence is available, so a verdict is expected");
    assert!(!report.verified);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_verify_with_proof_peer_without_calendar_is_error() {
    let (_server, addr) = start_plain_server().await;
    let client = Foretias::connect_one("vp-foreign".into(), addr, None).expect("client");
    // The queried server has its own records at this chronon, but not the issuer's.
    client.stamp(b"filler", String::new()).await.expect("stamp");
    let content = b"issued elsewhere";
    let (foretis, sig, alg) = stamp_parts(&foreign_stamp(content));

    let result = client
        .verify_with_proof(content, &foretis, &sig, &alg)
        .await;
    assert!(
        result.is_err(),
        "a peer without the issuer's calendar must not yield a verdict: {result:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_verify_foreign_stamp_without_p2p_is_error() {
    let (_server, addr) = start_plain_server().await;
    let client = Foretias::connect_one("vp-foreign-verify".into(), addr, None).expect("client");
    let content = b"issued elsewhere";
    let (foretis, sig, alg) = stamp_parts(&foreign_stamp(content));

    let result = client.verify_detailed(content, &foretis, &sig, &alg).await;
    assert!(
        matches!(result, Err(ForetiasError::Network(ref m)) if m.contains("P2P not enabled")),
        "client must request cross_node and surface the server's error: {result:?}"
    );
}

// ── CLI (`foretias` binary) ──────────────────────────────────────────────────

/// Run the `foretias` binary off the async runtime; return (success, stdout, stderr).
async fn run_cli(args: Vec<String>) -> (bool, String, String) {
    tokio::task::spawn_blocking(move || {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_foretias"))
            .args(&args)
            .output()
            .expect("run foretias binary");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    })
    .await
    .expect("join")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_status_prints_status_json() {
    let (server, addr) = start_server_with_communerd().await;
    let (ok, stdout, stderr) = run_cli(vec!["status".into(), "--server".into(), addr]).await;
    assert!(ok, "status must succeed: {stderr}");
    let status: Value = serde_json::from_str(&stdout).expect("stdout must be pure JSON");
    assert_eq!(status["tbid"], Value::from(server.tbid().to_hex()));
    assert_eq!(status["p2p_enabled"], Value::Bool(true));
    assert!(status["peer_count"].is_u64());
    assert!(status["tick_count"].is_u64());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_status_unreachable_server_fails() {
    let addr = format!("127.0.0.1:{}", free_port_in_block());
    let args = vec![
        "status".into(),
        "--server".into(),
        addr,
        "--timeout-secs".into(),
        "2".into(),
    ];
    let (ok, _stdout, _stderr) = run_cli(args).await;
    assert!(!ok, "status against nothing must exit non-zero");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_verify_reports_server_method() {
    let (_server, addr) = start_plain_server().await;
    let scratch = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("verify_path_cli_{}", std::process::id()));
    std::fs::create_dir_all(&scratch).expect("scratch dir");
    let stamp_file = scratch.join("stamp.json").to_string_lossy().into_owned();

    let stamp_args = vec![
        "stamp".into(),
        "--message".into(),
        "cli verify".into(),
        "--server".into(),
        addr.clone(),
        "--stamp-output".into(),
        stamp_file.clone(),
    ];
    let (ok, _, stderr) = run_cli(stamp_args).await;
    assert!(ok, "stamp must succeed: {stderr}");

    let verify_args = vec![
        "verify".into(),
        "--message".into(),
        "cli verify".into(),
        "--foretis-file".into(),
        stamp_file,
        "--server".into(),
        addr,
    ];
    let (ok, stdout, stderr) = run_cli(verify_args).await;
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(ok, "verify must succeed: {stderr}");
    let result: Value = serde_json::from_str(&stdout).expect("stdout must be pure JSON");
    assert_eq!(result["valid"], Value::Bool(true));
    assert_eq!(
        result["method"], "local",
        "must be the server's method: {result}"
    );
}
