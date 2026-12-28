//! Wire-level regression tests: malformed signature / key lengths arriving in
//! JSON-RPC requests must produce an error response, never a panic.
//!
//! Before the fix these handlers panicked inside the crypto wrappers:
//! - `verify` with no `signature` (it defaults to empty, algorithm defaults to
//!   "Ed25519") reached `SoftwareCryptoServer::verify_with`, which indexed
//!   `sig[..64]`.
//! - `verify` naming a PQ algorithm with a > 64 KiB signature indexed past the
//!   C `ForetiasSigVar` buffer.
//! - `ship_ack` with an unauthenticated tb_version-0 genesis followed by a
//!   second record reached `verify_pair` → `verify_with` with the genesis'
//!   attacker-chosen `public_key` (here 1 byte) and `signature_algorithm`.
//!
//! The handlers are called directly (`handle_verify` is async since Stream B
//! removed the nested `block_on`); the same functions serve Noise TCP,
//! HTTP `/jsonrpc` and the libp2p request-response path via
//! `process_request_from_value`.

use foretias_core::foretias::tick::ChrononRecord;
use foretias_server::server::handlers::{handle_ship_ack, handle_stamp, handle_verify};
use foretias_server::server::TimeFamilyServer;
use serde_json::{json, Value};

fn make_server() -> TimeFamilyServer {
    TimeFamilyServer::new("127.0.0.1:0", 1_000_000_000).expect("create server")
}

/// Stamp `content` and return the foretis JSON.
fn stamp(server: &TimeFamilyServer, content: &[u8]) -> Value {
    let resp = handle_stamp(
        server,
        json!({ "content": hex::encode(content), "echo": "t" }),
        &foretias_server::server::RequestOrigin::Http(None),
    );
    resp.result
        .expect("stamp succeeds")
        .get("foretis")
        .expect("foretis in stamp result")
        .clone()
}

fn assert_not_valid(resp: &foretias_server::server::jsonrpc::JsonRpcResponse, what: &str) {
    let valid = resp
        .result
        .as_ref()
        .and_then(|r| r.get("valid"))
        .and_then(Value::as_bool);
    assert_ne!(valid, Some(true), "{what}: must not report valid");
}

#[tokio::test]
async fn verify_without_signature_does_not_panic() {
    let server = make_server();
    let content = b"length-regression";
    let foretis = stamp(&server, content);

    // `signature` omitted: the handler defaults it to empty bytes and the
    // algorithm to "Ed25519".
    let resp = handle_verify(
        &server,
        json!({ "content": hex::encode(content), "foretis": foretis }),
    )
    .await;
    assert_not_valid(&resp, "missing signature");

    for len in [1usize, 63, 65] {
        let resp = handle_verify(
            &server,
            json!({
                "content": hex::encode(content),
                "foretis": foretis,
                "signature": hex::encode(vec![0u8; len]),
                "signature_algorithm": "Ed25519",
            }),
        )
        .await;
        assert_not_valid(&resp, &format!("Ed25519 signature of {len} bytes"));
    }
}

#[tokio::test]
async fn verify_with_oversized_pq_signature_does_not_panic() {
    let server = make_server();
    let content = b"length-regression-pq";
    let foretis = stamp(&server, content);
    let oversized = hex::encode(vec![0u8; 65_537]);

    for alg in [
        "SPHINCS+-SHA2-128s-simple",
        "SPHINCS+-SHA2-256f-simple",
        "Dilithium3",
    ] {
        let resp = handle_verify(
            &server,
            json!({
                "content": hex::encode(content),
                "foretis": foretis,
                "signature": oversized,
                "signature_algorithm": alg,
            }),
        )
        .await;
        assert_not_valid(&resp, alg);
    }
}

fn record_json(chronon: u64, public_key: Vec<u8>, tb_version: u32, alg: &str) -> Value {
    let record = ChrononRecord::builder()
        .chronon_number(chronon)
        .public_key(public_key.into())
        .forward_foretis(vec![].into())
        .backward_foretis(vec![].into())
        .aa_nonce([0u8; 16].into())
        .tb_version(tb_version)
        .build()
        .expect("record");
    let mut value = serde_json::to_value(&record).expect("serialize record");
    value["signature_algorithm"] = Value::String(alg.to_string());
    value
}

#[test]
fn ship_ack_with_short_genesis_key_does_not_panic() {
    let server = make_server();
    for (alg, key_len) in [("Ed25519", 1usize), ("SPHINCS+-SHA2-128s-simple", 2_049)] {
        let genesis = record_json(1, vec![0xAB; key_len], 0, alg);
        let second = record_json(2, vec![0xCD; 32], 0, alg);
        let resp = handle_ship_ack(&server, json!({ "tbid": "", "records": [genesis, second] }));
        assert!(
            resp.error.is_some(),
            "{alg}: malformed chain must be rejected, got {:?}",
            resp.result
        );
    }
}

/// A tb_version-1 record numbered 1 after the genesis takes the TBID genesis
/// branch of `verify_pair`, which hands the bytes after the first 64 of
/// `forward_foretis` to `signing_tbid::tbid_verify`. One byte over 49,920
/// indexed past the `ForetiasTbidV1Sig` buffer.
#[test]
fn ship_ack_with_oversized_tbid_genesis_signature_does_not_panic() {
    let server = make_server();
    let genesis = record_json(1, vec![0xAB; 32], 0, "Ed25519");
    let oversized = vec![0x5A; 64 + 49_921];
    let mut second = record_json(1, vec![0xCD; 32], 1, "Ed25519");
    let encoded = serde_json::to_value(foretias_core::foretias::encoding::FTByteVector::from(
        oversized,
    ))
    .expect("encode bytes");
    second["forward_foretis"] = encoded.clone();
    second["backward_foretis"] = encoded;
    let resp = handle_ship_ack(&server, json!({ "tbid": "", "records": [genesis, second] }));
    assert!(
        resp.error.is_some(),
        "oversized TBID genesis signature must be rejected, got {:?}",
        resp.result
    );
}

/// DHT registration records are validated inside Communerd's long-lived
/// `gossip_event_loop` task (`handle_record_retrieved` → `handle_peer_records`
/// → `validate_peer_registration` → `verify_with("Ed25519")`). An empty
/// signature is rejected outright (D8), but a 1..63-byte signature reached
/// `sig[..64]`: the panic ended the whole gossip/DHT event loop.
#[test]
fn dht_record_with_short_signature_does_not_panic() {
    use foretias_core::crypto_server::{self, ForetiasCurve};
    use foretias_server::communerd::{validate_peer_registration, PeerRegistrationRecord};

    let crypto = crypto_server::new_software(ForetiasCurve::Ed25519).expect("crypto");
    for len in [1usize, 32, 63] {
        let mut record = PeerRegistrationRecord::new(
            "peer-short-sig".to_string(),
            hex::encode([0x11u8; 96]),
            "/ip4/127.0.0.1/tcp/9911".to_string(),
            "127.0.0.1:4011".to_string(),
            60_000_000_000,
            1_700_000_000_000_000_000,
            Vec::new(),
        );
        record.set_signature(vec![0u8; len]);
        let result = validate_peer_registration(&record, &*crypto);
        assert!(
            !matches!(result, Ok(true)),
            "short DHT signature ({len} bytes) must not validate, got {result:?}"
        );
    }
}
