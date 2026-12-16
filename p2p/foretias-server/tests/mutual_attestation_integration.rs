//! Integration tests for the GNF/FB mutual attestation RPC methods.
//!
//! These tests start a real `TimeFamilyServer` with an HTTP JSON-RPC endpoint
//! and exercise the `stamp_my_chronon` and `stamp_my_chronon_block` RPC
//! methods end-to-end.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// ── helpers ──────────────────────────────────────────────────────────────────

/// Find an available TCP port by binding to port 0 and reading the assigned port.
fn find_available_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

/// Send a JSON-RPC POST request via raw HTTP/1.1 over TCP and parse the
/// JSON body from the response. Returns `Err` on any I/O or parse failure
/// so callers can retry (e.g. while waiting for the server to start).
async fn try_jsonrpc_call(addr: &str, method: &str, params: Value) -> Result<Value, String> {
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
        "id": 1,
    });
    let body_bytes = serde_json::to_vec(&body).map_err(|e| format!("serialize: {}", e))?;
    let content_length = body_bytes.len();

    let request = format!(
        "POST /jsonrpc HTTP/1.1\r\n\
         Host: {}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         \r\n",
        addr, content_length,
    );

    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .map_err(|e| format!("TCP connect: {}", e))?;
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("write headers: {}", e))?;
    stream
        .write_all(&body_bytes)
        .await
        .map_err(|e| format!("write body: {}", e))?;
    stream.flush().await.map_err(|e| format!("flush: {}", e))?;

    // Read the full response.
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .map_err(|e| format!("read response: {}", e))?;
    let response_str = String::from_utf8_lossy(&response);

    // Split headers and body. The JSON-RPC response lives after the
    // first blank line (`\r\n\r\n`).
    let body_start = response_str
        .find("\r\n\r\n")
        .ok_or_else(|| "HTTP response missing header/body separator".to_string())?
        + 4;
    let json_body = &response_str[body_start..];

    serde_json::from_str(json_body.trim())
        .map_err(|e| format!("parse JSON: {}\nraw: {}", e, json_body))
}

/// Send a JSON-RPC POST request and panic on failure. For use in test bodies
/// where the server is already known to be running.
async fn jsonrpc_call(addr: &str, method: &str, params: Value) -> Value {
    try_jsonrpc_call(addr, method, params)
        .await
        .expect("jsonrpc_call failed")
}

/// Wait until the HTTP JSON-RPC endpoint responds to a ping, up to `timeout`.
async fn wait_for_http(addr: &str, timeout: Duration) {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if try_jsonrpc_call(addr, "ping", serde_json::json!({}))
            .await
            .is_ok()
        {
            return;
        }
        if tokio::time::Instant::now() > deadline {
            panic!(
                "HTTP server did not become ready on {} within {:?}",
                addr, timeout
            );
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// A valid hex-encoded TBID (192 hex chars = 96 bytes).
fn sample_tbid_hex() -> String {
    "aa".repeat(96)
}

/// Start a server with its calendar task queue active, listening for HTTP
/// requests on a random port. Returns (http_addr, server_arc, join_handle).
async fn start_server_with_task_queue() -> (
    String,
    Arc<foretias_server::server::TimeFamilyServer>,
    tokio::task::JoinHandle<()>,
) {
    use foretias_server::server::TimeFamilyServer;

    let listen_port = find_available_port();
    let listen_addr = format!("127.0.0.1:{}", listen_port);
    let http_port = find_available_port();
    let http_addr = format!("127.0.0.1:{}", http_port);

    let server: Arc<TimeFamilyServer> = Arc::new(
        TimeFamilyServer::new(&listen_addr, 100_000_000).expect("failed to create server"),
    );

    // Start the calendar task queue so enqueue_task succeeds.
    server.calendar().start_task_queue();

    let handle = server
        .clone()
        .start_http(&http_addr)
        .expect("failed to start HTTP server");

    wait_for_http(&http_addr, Duration::from_secs(10)).await;

    (http_addr, server, handle)
}

// ── tests ────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn stamp_my_chronon_queues_task() {
    let (http_addr, _server, handle) = start_server_with_task_queue().await;

    let resp = jsonrpc_call(
        &http_addr,
        "stamp_my_chronon",
        serde_json::json!({
            "requester_tbid": sample_tbid_hex(),
            "chronon_number": 42,
        }),
    )
    .await;

    // Expect success: { "result": { "status": "queued" } }
    assert!(
        resp.get("error").is_none() || resp["error"].is_null(),
        "stamp_my_chronon should succeed, got error: {:?}",
        resp.get("error")
    );
    let result = resp.get("result").expect("response missing 'result' field");
    assert_eq!(
        result.get("status").and_then(|v| v.as_str()),
        Some("queued"),
        "expected {{\"status\": \"queued\"}}, got: {}",
        result
    );

    handle.abort();
}

#[tokio::test]
async fn stamp_my_chronon_block_queues_task() {
    let (http_addr, _server, handle) = start_server_with_task_queue().await;

    let resp = jsonrpc_call(
        &http_addr,
        "stamp_my_chronon_block",
        serde_json::json!({
            "requester_tbid": sample_tbid_hex(),
            "epoch_number": 7,
        }),
    )
    .await;

    assert!(
        resp.get("error").is_none() || resp["error"].is_null(),
        "stamp_my_chronon_block should succeed, got error: {:?}",
        resp.get("error")
    );
    let result = resp.get("result").expect("response missing 'result' field");
    assert_eq!(
        result.get("status").and_then(|v| v.as_str()),
        Some("queued"),
        "expected {{\"status\": \"queued\"}}, got: {}",
        result
    );

    handle.abort();
}

#[tokio::test]
async fn stamp_my_chronon_invalid_tbid() {
    let (http_addr, _server, handle) = start_server_with_task_queue().await;

    let resp = jsonrpc_call(
        &http_addr,
        "stamp_my_chronon",
        serde_json::json!({
            "requester_tbid": "zzzz",
            "chronon_number": 1,
        }),
    )
    .await;

    // Expect error: { "error": { "code": -32602, "message": "invalid hex in 'requester_tbid'" } }
    assert!(
        resp.get("error").is_some() && !resp["error"].is_null(),
        "stamp_my_chronon with invalid TBID should return error, got: {}",
        resp
    );
    let error = resp.get("error").unwrap();
    assert_eq!(
        error.get("code").and_then(|v| v.as_i64()),
        Some(-32602),
        "expected INVALID_PARAMS error code (-32602), got: {}",
        error
    );
    let message = error.get("message").and_then(|v| v.as_str()).unwrap_or("");
    assert!(
        message.contains("invalid hex"),
        "error message should mention invalid hex, got: {}",
        message
    );

    handle.abort();
}

// ── Local Swarm Enablement R4: production wiring + scheduling ───────────────

fn communerd_config(every_n_chronons: u64) -> foretias_core::config::CommunerdConfig {
    foretias_core::config::CommunerdConfig {
        mutual_attest: foretias_core::config::MutualAttestConfig {
            peers: vec![],
            every_n_chronons,
            request_timeout_secs: 2,
        },
        ..Default::default()
    }
}

/// Regression for R4: `start_daemon_arc` used to start the worker pool with
/// `None` Communerd/Chronomatter, so every attestation handler skipped.
/// It must wire both handles and take the period from the Communerd config
/// (`--mutually-attest-every-chronons`).
#[tokio::test]
async fn production_pool_is_wired_for_attestation() {
    use foretias_server::server::TimeFamilyServer;

    let addr = format!("127.0.0.1:{}", find_available_port());
    let server = Arc::new(
        TimeFamilyServer::new(&addr, 100_000_000)
            .expect("server")
            .with_communerd(communerd_config(3)),
    );
    assert!(!server.calendar().attestation_wired());

    server.start_daemon_arc();

    assert!(
        server.calendar().attestation_wired(),
        "worker pool must hold Communerd + Chronomatter handles"
    );
    assert_eq!(server.calendar().attestation_every_n_chronons(), 3);
    server.stop_daemon_arc();
}

struct StaticTargets(Vec<foretias_core::foretias::types::Tbid>);

impl foretias_server::calendar::AttestationTargets for StaticTargets {
    fn attestation_candidates(&self) -> Vec<foretias_core::foretias::types::Tbid> {
        self.0.clone()
    }
}

/// End-to-end R4 recording: three in-process servers over real TCP attest
/// each other every chronon; each calendar must record >= 1 external
/// attestation.
///
/// BLOCKED (2026-12-15). Observed: every run fails at step 2 with
/// `TBID <hex> not found in DHT` (cause 1). Causes 2-5 are from code reading
/// and would surface once cause 1 is fixed:
/// 1. TBID routing: `CommunerdetteLine` resolves a TBID only through the DHT
///    TBID index, which in-process servers without `enable_p2p` + working
///    registration (Stream A, R2) never populate.
/// 2. `get_chronon(u64::MAX)` ("latest") is not honored by
///    `handle_get_calendar_slice` (it filters `>= start`, so the slice is
///    empty).
/// 3. Take 3 gate: `gate_chronon_records` verifies the first record of a
///    slice with `prev = None`, which only accepts a genesis. Genesis
///    verification itself is restored (R8, Stream E); a lone mid-chain
///    record (step 2's "latest", `execute_stamp`'s tick fetch for k > 1)
///    still has no anchor — mid-chain anchoring is an open protocol decision.
/// 4. (Resolved, R9 Stream E.) A stamp at chronon k produces record k and is
///    signed by k's key; the recording path now fetches exactly k. A racing
///    stamp and daemon tick could drop a record (Calendar append rejects
///    out-of-order records); Chronomatter production is now serialized.
/// 5. `inspect-attestations` re-verifies each attestation against the
///    serialized local tick, not against what was actually stamped.
#[tokio::test]
#[ignore = "blocked: TBID routing needs DHT registration (R2), and the Take 3 gate has no anchor for a lone mid-chain chronon (open protocol decision)"]
async fn scheduled_attestation_records_external_attestation() {
    use foretias_server::server::TimeFamilyServer;

    // Surface the failing step: RUST_LOG=foretias_server::calendar=warn
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();

    let servers: Vec<Arc<TimeFamilyServer>> = (0..3)
        .map(|_| {
            let addr = format!("127.0.0.1:{}", find_available_port());
            Arc::new(
                TimeFamilyServer::new(&addr, 100_000_000)
                    .expect("server")
                    .with_communerd(communerd_config(1)),
            )
        })
        .collect();
    let handles: Vec<_> = servers
        .iter()
        .map(|s| {
            s.start_daemon_arc();
            Arc::clone(s).start().expect("start TCP")
        })
        .collect();
    let tbids: Vec<_> = servers.iter().map(|s| s.tbid()).collect();
    for s in &servers {
        let own = s.tbid();
        let others = tbids.iter().copied().filter(|t| *t != own).collect();
        s.calendar()
            .enable_mutual_attestation(1, Arc::new(StaticTargets(others)));
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let all_recorded = || {
        servers
            .iter()
            .all(|s| s.calendar().attestation_stats().recorded >= 1)
    };
    while !all_recorded() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    for s in &servers {
        let stats = s.calendar().attestation_stats();
        let recorded_in_calendar: usize = s
            .calendar()
            .inner()
            .read()
            .ticks()
            .iter()
            .map(|t| t.external_attestations().len())
            .sum();
        assert!(
            stats.recorded >= 1 && recorded_in_calendar >= 1,
            "no external attestation recorded: {stats:?}"
        );
    }
    for (s, h) in servers.iter().zip(handles) {
        s.stop_daemon_arc();
        h.abort();
    }
}
