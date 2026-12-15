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
use foretias_server::communerd::p2p::swarm::CommunerdRpcHandler;
use foretias_server::noise_json_rpc;
use foretias_server::server::TimeFamilyServer;
use foretias_server::PtPError;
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
    let resp = CommunerdRpcHandler::handle(&server, "status", json!({}))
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
