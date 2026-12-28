//! Server-side TBID identity proofs, checked end to end against the consumer gates.
//!
//! `channel_bind_challenge` (spec §12.0) and `authenticated_ping` (spec §12.2) are
//! where a node proves it holds its own TBID's keys. These tests pin:
//! - the signed bytes (`nonce ‖ channel_id ‖ responder_tbid_hex`, and
//!   `challenge ‖ responder_tbid_hex`), built here from literals rather than a
//!   shared helper;
//! - the signing key: the TBID key owned by the server's Chronomatter, compared
//!   byte for byte against a reference Ed25519 signature over the hand-built
//!   message (the Ed25519 half is deterministic);
//! - acceptance by the real requester-side gates (`verify_full` and
//!   `UnverifiedSignatureEnvelopeAuthenticatedPong::verify`);
//! - a clean JSON-RPC error, not a panic, on a dormant node (no TBID key).
//!
//! Lives under `communerd` because the gates are private to this module.

use std::collections::BTreeSet;
use std::sync::Arc;

use foretias_core::crypto_server::{new_software, CryptoServer, ForetiasCurve};

use super::communerdette::{
    ChannelBindingGate, UnverifiedSignatureEnvelopeAuthenticatedPong,
    UnverifiedSignatureEnvelopeChannelBinding,
};
use crate::server::handlers::{handle_authenticated_ping, handle_channel_bind_challenge};
use crate::server::TimeFamilyServer;

const ED25519_SIG_LEN: usize = 64;
const SLH_DSA_SIG_LEN: usize = 49_856;
const NONCE: [u8; 32] = [0x5A; 32];
const CHANNEL_ID: &str = "/ip4/127.0.0.1/tcp/24601";
const CHALLENGE: [u8; 32] = [0xC3; 32];

fn crypto() -> Arc<dyn CryptoServer> {
    Arc::from(new_software(ForetiasCurve::Ed25519).expect("libsodium"))
}

fn live_server() -> TimeFamilyServer {
    TimeFamilyServer::new("127.0.0.1:0", 1_000_000_000).expect("live server")
}

/// Reference: the Ed25519 half of the TBID owner's (Chronomatter's) signature
/// over the hand-built `msg`, via the independent DHT-registration signer (same
/// key, caller-supplied bytes), so the golden checks do not reuse the code
/// under test to build the signed bytes.
fn reference_fast_sig(server: &TimeFamilyServer, msg: &[u8]) -> Vec<u8> {
    server
        .chronomatter()
        .sign_registration_payload(msg)
        .expect("live Chronomatter holds its TBID key")
        .to_vec()
}

fn bind_params() -> serde_json::Value {
    serde_json::json!({
        "id": 7,
        "nonce": hex::encode(NONCE),
        "channel_id": CHANNEL_ID,
        "requester_tbid": "00",
    })
}

fn ping_params() -> serde_json::Value {
    serde_json::json!({
        "id": 8,
        "challenge": hex::encode(CHALLENGE),
        "sender_tbid": "00",
    })
}

fn keys(v: &serde_json::Value) -> BTreeSet<String> {
    v.as_object()
        .expect("result is a JSON object")
        .keys()
        .cloned()
        .collect()
}

fn hex_field(v: &serde_json::Value, key: &str) -> Vec<u8> {
    hex::decode(v[key].as_str().expect("string field")).expect("hex field")
}

#[test]
fn tbid_signing_halves_determinism_probe() {
    // Documents which halves of the TBID signature are byte-reproducible, so
    // the golden comparisons below know what they can pin exactly. The SLH-DSA
    // half is randomized (liboqs SPHINCS+), so it is checked by length and by
    // the dual-key `verify_full` gate instead of byte equality.
    let server = live_server();
    let a = server
        .prove_channel_binding(&NONCE, CHANNEL_ID)
        .expect("sign");
    let b = server
        .prove_channel_binding(&NONCE, CHANNEL_ID)
        .expect("sign");
    assert_eq!(a.as_bytes().len(), ED25519_SIG_LEN + SLH_DSA_SIG_LEN);
    assert_eq!(
        a.as_bytes()[..ED25519_SIG_LEN],
        b.as_bytes()[..ED25519_SIG_LEN],
        "Ed25519 is deterministic"
    );
}

#[test]
fn channel_bind_response_signs_the_canonical_bytes_with_the_tbid_key() {
    let server = live_server();
    let tbid = server.tbid();
    let resp = handle_channel_bind_challenge(&server, bind_params());
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
    let result = resp.result.expect("result");

    let expected_keys: BTreeSet<String> = [
        "responder_tbid",
        "nonce_echo",
        "channel_id",
        "fast_sig",
        "slow_sig",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(keys(&result), expected_keys, "wire format unchanged");
    assert_eq!(result["responder_tbid"], tbid.to_hex());
    assert_eq!(result["nonce_echo"], hex::encode(NONCE));
    assert_eq!(result["channel_id"], CHANNEL_ID);

    // Golden: nonce ‖ channel_id ‖ responder_tbid_hex, signed with the TBID key.
    let mut msg = NONCE.to_vec();
    msg.extend_from_slice(CHANNEL_ID.as_bytes());
    msg.extend_from_slice(tbid.to_hex().as_bytes());
    let reference = reference_fast_sig(&server, &msg);
    let fast = hex_field(&result, "fast_sig");
    let slow = hex_field(&result, "slow_sig");
    assert_eq!(fast, reference, "fast_sig bytes unchanged");
    assert_eq!(
        slow.len(),
        SLH_DSA_SIG_LEN,
        "slow_sig is randomized; length pinned"
    );

    let crypto = crypto();
    let gate =
        UnverifiedSignatureEnvelopeChannelBinding::from_json_value(result.clone()).expect("parse");
    assert!(matches!(
        gate.verify_fast_only(&*crypto, &NONCE, CHANNEL_ID, &tbid),
        Ok(true)
    ));
    let binding = gate
        .verify_full(&*crypto, &NONCE, CHANNEL_ID, &tbid)
        .expect("requester gate accepts the dual-key proof");
    assert!(binding.is_authenticated_fully());

    // The proof is bound to this nonce: a different one must not verify.
    let other = UnverifiedSignatureEnvelopeChannelBinding::from_json_value(result).expect("parse");
    assert!(other
        .verify_full(&*crypto, &[0x00; 32], CHANNEL_ID, &tbid)
        .is_err());
}

#[test]
fn authenticated_ping_response_signs_the_canonical_bytes_with_the_tbid_fast_key() {
    let server = live_server();
    let tbid = server.tbid();
    let resp = handle_authenticated_ping(&server, ping_params());
    assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);
    let result = resp.result.expect("result");

    let expected_keys: BTreeSet<String> = [
        "responder_tbid",
        "challenge_echo",
        "signature",
        "signature_algorithm",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(keys(&result), expected_keys, "wire format unchanged");
    assert_eq!(result["responder_tbid"], tbid.to_hex());
    assert_eq!(result["challenge_echo"], hex::encode(CHALLENGE));
    assert_eq!(result["signature_algorithm"], "Ed25519");

    // Golden: challenge ‖ responder_tbid_hex, Ed25519 half of the TBID signature.
    let mut msg = CHALLENGE.to_vec();
    msg.extend_from_slice(tbid.to_hex().as_bytes());
    let reference = reference_fast_sig(&server, &msg);
    assert_eq!(
        hex_field(&result, "signature"),
        reference,
        "signature bytes unchanged"
    );

    let crypto = crypto();
    let pong = UnverifiedSignatureEnvelopeAuthenticatedPong::from_json_value(result.clone())
        .expect("parse");
    assert!(
        pong.verify(&*crypto, &CHALLENGE, &tbid).is_ok(),
        "requester gate accepts the fast-key proof"
    );

    // The proof is bound to this challenge: a different one must not verify.
    let mut replayed = result;
    replayed["challenge_echo"] = serde_json::json!(hex::encode([0x00u8; 32]));
    let pong =
        UnverifiedSignatureEnvelopeAuthenticatedPong::from_json_value(replayed).expect("parse");
    assert!(pong.verify(&*crypto, &[0x00; 32], &tbid).is_err());
}

/// A dormant (verify-only) server loaded from a persisted calendar: no TBID key.
fn dormant_server(test: &str) -> TimeFamilyServer {
    let dir = std::env::temp_dir().join(format!("foretias_{test}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let live = TimeFamilyServer::new_with_persist("127.0.0.1:0", 1_000_000_000, Some(dir.clone()))
        .expect("live server");
    live.save().expect("save");
    let file = dir.join(format!("{}.json", live.tbid().to_hex()));
    let dormant = TimeFamilyServer::from_calendar(file.to_str().expect("utf-8"), "127.0.0.1:0")
        .expect("dormant server");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!dormant.chronomatter().has_tbid_signing_key());
    dormant
}

#[test]
fn dormant_channel_bind_returns_an_error() {
    let dormant = dormant_server("dormant_channel_bind");
    let resp = handle_channel_bind_challenge(&dormant, bind_params());
    assert!(resp.result.is_none(), "no proof without the TBID key");
    let err = resp.error.expect("JSON-RPC error");
    assert_eq!(err.code, -32000);
    assert!(err.message.contains("signing failed"), "{}", err.message);
}

#[test]
fn dormant_authenticated_ping_returns_an_error() {
    let dormant = dormant_server("dormant_auth_ping");
    let resp = handle_authenticated_ping(&dormant, ping_params());
    assert!(resp.result.is_none(), "no proof without the TBID key");
    let err = resp.error.expect("JSON-RPC error");
    assert_eq!(err.code, -32000);
    assert!(err.message.contains("signing failed"), "{}", err.message);
}

#[test]
fn generic_tbid_signer_is_not_reachable_from_server_or_handlers() {
    // P8 option (c), 2026-12-28: the identity-proof handlers go through the
    // narrow `TimeFamilyServer::{prove_channel_binding, answer_ping}`
    // pass-throughs, and Chronomatter builds the signed bytes itself. The
    // generic `Chronomatter::sign_tbid_message` is private to core-engine (so
    // the compiler already forbids calling it here); this scan also keeps the
    // server and handlers from reintroducing a generic signer or reaching
    // Chronomatter directly for the proofs. Needles are split so this file
    // does not match itself or the crypto call-site scan.
    let server_mod = include_str!("../server/mod.rs");
    let handlers = include_str!("../server/handlers.rs");
    let generic = concat!("sign_", "tbid_message");
    assert!(
        !server_mod.contains(generic),
        "TimeFamilyServer must not define or call {generic}"
    );
    assert!(
        !handlers.contains(generic),
        "handlers must not reach {generic}"
    );
    for narrow in [
        concat!("prove_", "channel_binding("),
        concat!("answer_", "ping("),
    ] {
        assert!(
            handlers.contains(&format!("server.{narrow}")),
            "handlers must use TimeFamilyServer::{narrow}"
        );
        assert!(
            !handlers.contains(&format!("chronomatter().{narrow}")),
            "handlers must not call Chronomatter::{narrow} directly"
        );
    }
}
