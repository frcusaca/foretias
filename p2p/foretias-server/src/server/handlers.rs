use serde_json::Value;

use super::jsonrpc::{self, JsonRpcResponse};
use super::{RequestOrigin, TimeFamilyServer};
use crate::metrics::MetricField;
use foretias_core::error::NodeError;
use foretias_core::foretias::clean_auth::{
    CleanAuthError, CleanAuthenticated, UnverifiedSignatureEnvelope,
};
use foretias_core::foretias::tick::{CalendarLookup, ChrononRecord, ForetisRecord};
use foretias_core::foretias::types::Tbid;

const MAX_CONTENT_BYTES: usize = 1_073_741_824;
const MAX_CALENDAR_SLICE_COUNT: usize = 10_000;

fn resp_success(server: &TimeFamilyServer, id: Option<Value>, result: Value) -> JsonRpcResponse {
    if server.is_dormant() {
        jsonrpc::JsonRpcResponse::dormant_success(id, result)
    } else {
        jsonrpc::JsonRpcResponse::success(id, result)
    }
}

fn resp_error(
    server: &TimeFamilyServer,
    id: Option<Value>,
    code: i32,
    message: String,
) -> JsonRpcResponse {
    if server.is_dormant() {
        jsonrpc::JsonRpcResponse::dormant_error(id, code, message)
    } else {
        jsonrpc::JsonRpcResponse::error(id, code, message)
    }
}

/// `stamp`: sign `content` in the open chronon.
///
/// The inbound rate limit (`rate_limit`, spec §8.6) runs before Chronomatter
/// is called, keyed by what `origin` authenticated about the sender.
pub fn handle_stamp(
    server: &TimeFamilyServer,
    params: Value,
    origin: &RequestOrigin,
) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let content_hex = match params.get("content").and_then(|v| v.as_str()) {
        Some(h) => h.to_string(),
        None => {
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                "missing or invalid 'content' (hex string)".into(),
            )
        }
    };

    let content = match hex::decode(&content_hex) {
        Ok(b) => b,
        Err(e) => {
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                format!("invalid hex: {e}"),
            )
        }
    };

    if content.len() > MAX_CONTENT_BYTES {
        return resp_error(
            server,
            id,
            jsonrpc::INVALID_PARAMS,
            format!("content exceeds maximum size of {MAX_CONTENT_BYTES} bytes"),
        );
    }

    let echo = params
        .get("echo")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let cm = server.chronomatter();
    if server.is_dormant() {
        return resp_error(server, id, jsonrpc::DORMANT_ERROR, "node is dormant".into());
    }
    if let Err(refusal) = server.stamp_limiter().check(origin.stamp_source()) {
        return stamp_refusal_response(server, id, refusal);
    }
    match cm.stamp(content, echo) {
        Ok(stamped) => {
            server.metrics().inc(MetricField::StampsTotal);
            if let Err(e) = server.save() {
                tracing::warn!("failed to persist calendar after stamp: {e}");
            }
            resp_success(
                server,
                id,
                serde_json::json!({
                    "foretis": stamped.foretis(),
                    "signature": hex::encode(stamped.signature_bytes()),
                    "signature_algorithm": stamped.signature_algorithm(),
                }),
            )
        }
        Err(e) => resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            format!("stamp failed: {e}"),
        ),
    }
}

/// JSON-RPC error for a stamp refused before Chronomatter (RL-4, Q5).
fn stamp_refusal_response(
    server: &TimeFamilyServer,
    id: Option<Value>,
    refusal: crate::server::rate_limit::StampRefusal,
) -> JsonRpcResponse {
    use crate::server::rate_limit::StampRefusal;
    match refusal {
        StampRefusal::RateLimited { retry_after_ms } => {
            server.metrics().inc(MetricField::StampsRateLimited);
            let mut resp = resp_error(server, id, jsonrpc::RATE_LIMITED, refusal.to_string());
            if let Some(err) = resp.error.as_mut() {
                err.data = Some(serde_json::json!({ "retry_after_ms": retry_after_ms }));
            }
            resp
        }
        StampRefusal::RemoteRefused => resp_error(
            server,
            id,
            jsonrpc::REMOTE_STAMP_REFUSED,
            refusal.to_string(),
        ),
    }
}

/// Parsed parameters for a routed stamp request.
struct RouteStampParams {
    target_tbid: String,
    content_hex: String,
    echo: String,
}

/// Parse and validate JSON-RPC parameters for a routed stamp.
fn parse_route_stamp_params(params: &Value) -> Result<RouteStampParams, String> {
    let target_tbid = params
        .get("target_tbid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing or invalid 'target_tbid' (hex string)".to_string())?
        .to_string();

    let content_hex = params
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing or invalid 'content' (hex string)".to_string())?
        .to_string();

    // Decoded only to validate the hex and enforce the size cap; the hex itself is
    // what gets forwarded to the routed peer.
    let content_len = hex::decode(&content_hex)
        .map_err(|e| format!("invalid hex: {e}"))?
        .len();

    if content_len > MAX_CONTENT_BYTES {
        return Err(format!(
            "content exceeds maximum size of {MAX_CONTENT_BYTES} bytes"
        ));
    }

    let echo = params
        .get("echo")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    Ok(RouteStampParams {
        target_tbid,
        content_hex,
        echo,
    })
}

/// Build the response JSON from a CleanAuthenticated ForetisRecord.
fn build_route_stamp_response(
    server: &TimeFamilyServer,
    id: Option<Value>,
    ca_foretis: CleanAuthenticated<ForetisRecord>,
) -> JsonRpcResponse {
    let sig_hex = ca_foretis
        .signature_bytes()
        .map(hex::encode)
        .unwrap_or_default();
    let sig_alg = ca_foretis
        .signature_algorithm()
        .unwrap_or("Ed25519")
        .to_string();
    resp_success(
        server,
        id,
        serde_json::json!({
            "foretis": ca_foretis.into_inner(),
            "signature": sig_hex,
            "signature_algorithm": sig_alg,
        }),
    )
}

pub async fn handle_route_stamp(
    server: &TimeFamilyServer,
    params: Value,
    origin: &RequestOrigin,
) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let rps = match parse_route_stamp_params(&params) {
        Ok(p) => p,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    // Self-route: delegate to local stamp handler
    if rps.target_tbid == server.tbid().to_hex() {
        return handle_stamp(server, params, origin);
    }

    let Some(cm) = server.communerd() else {
        return resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            "p2p not enabled".into(),
        );
    };

    match cm
        .route_stamp(&rps.target_tbid, &rps.content_hex, &rps.echo)
        .await
    {
        Ok(ca_foretis) => {
            server.metrics().inc(MetricField::StampsTotal);
            if let Err(e) = server.save() {
                tracing::warn!("failed to persist calendar after routed stamp: {e}");
            }
            build_route_stamp_response(server, id, ca_foretis)
        }
        Err(e) => resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            format!("route stamp failed: {e}"),
        ),
    }
}

/// Parsed and validated parameters for `handle_verify`.
struct VerifyParams {
    content: Vec<u8>,
    foretis: ForetisRecord,
    foretis_value: Value,
    signature: Vec<u8>,
    signature_algorithm: String,
    cross_node: bool,
}

/// Parse and validate the JSON-RPC parameters for a verify request.
fn parse_verify_params(params: &Value) -> Result<VerifyParams, String> {
    let content_hex = params
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing 'content'".to_string())?
        .to_string();

    let foretis_value = params
        .get("foretis")
        .cloned()
        .ok_or_else(|| "missing or invalid 'foretis'".to_string())?;

    let signature_hex = params
        .get("signature")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let signature_algorithm = params
        .get("signature_algorithm")
        .and_then(|v| v.as_str())
        .unwrap_or("Ed25519")
        .to_string();
    let signature =
        hex::decode(&signature_hex).map_err(|e| format!("invalid signature hex: {e}"))?;

    let content = hex::decode(&content_hex).map_err(|e| format!("invalid hex: {e}"))?;

    if content.len() > MAX_CONTENT_BYTES {
        return Err(format!(
            "content exceeds maximum size of {MAX_CONTENT_BYTES} bytes"
        ));
    }

    let foretis = serde_json::from_value(foretis_value.clone())
        .map_err(|e| format!("failed to parse foretis: {e}"))?;

    let cross_node = params
        .get("cross_node")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    Ok(VerifyParams {
        content,
        foretis,
        foretis_value,
        signature,
        signature_algorithm,
        cross_node,
    })
}

/// Verify a stamp issued by this server's own TBID against the local calendar.
///
/// Returns `false` when the content hash, the signature, or the chronon lookup fails.
fn try_local_verify(
    server: &TimeFamilyServer,
    foretis: &ForetisRecord,
    signature: &[u8],
    signature_algorithm: &str,
    content: &[u8],
) -> bool {
    let crypto = server.chronomatter().crypto_server();
    let calendar = server.calendar().inner();
    let cal_read = calendar.read();
    if let Ok(recs) = cal_read.get(*foretis.chronon_number(), 1) {
        !recs.is_empty()
            && foretias_core::foretias::tick::verify(
                crypto.as_ref(),
                foretis,
                signature,
                signature_algorithm,
                content,
                &*cal_read,
            )
            .unwrap_or(false)
    } else {
        false
    }
}

/// Verdict of checking a foreign-TBID stamp against its owner's authenticated chronon.
#[derive(Debug)]
enum CrossNodeVerdict {
    Valid,
    /// The owner's chronon was authenticated but the stamp does not verify against it.
    Invalid(String),
}

impl CrossNodeVerdict {
    /// Map the stamp gate's result to a verdict.
    ///
    /// Only a signature/content-hash failure is a `false` verdict; any other gate
    /// failure means no verdict could be reached and is reported as an error.
    fn from_gate(
        gate: Result<CleanAuthenticated<ForetisRecord>, CleanAuthError>,
    ) -> Result<Self, NodeError> {
        match gate {
            Ok(_) => Ok(Self::Valid),
            Err(e @ CleanAuthError::InvalidSignature) => Ok(Self::Invalid(e.to_string())),
            Err(e) => Err(NodeError::Internal(format!(
                "stamp could not be checked against the owner's chronon: {e}"
            ))),
        }
    }
}

/// Build the JSON-RPC response for a cross-node verify attempt.
///
/// A stamp that fails against the owner's authenticated chronon is `valid: false`;
/// failing to obtain that chronon at all is a JSON-RPC error, never `valid: false`.
async fn build_cross_node_verify_response(
    server: &TimeFamilyServer,
    id: Option<Value>,
    vp: VerifyParams,
) -> JsonRpcResponse {
    let envelope_json = serde_json::json!({
        "foretis": vp.foretis_value,
        "signature": hex::encode(&vp.signature),
        "signature_algorithm": vp.signature_algorithm,
    });
    let unproc_foretis =
        match UnverifiedSignatureEnvelope::<ForetisRecord>::from_json_value_v2(envelope_json) {
            Ok(f) => f,
            Err(e) => {
                return resp_error(
                    server,
                    id,
                    jsonrpc::INVALID_PARAMS,
                    format!("failed to parse foretis: {e}"),
                )
            }
        };
    let owner_tbid_hex = vp.foretis.tbid().to_hex();

    match cross_node_verify(server, unproc_foretis, &vp.content).await {
        Ok(CrossNodeVerdict::Valid) => resp_success(
            server,
            id,
            serde_json::json!({
                "valid": true,
                "method": "cross_node",
                "owner_tbid": owner_tbid_hex,
            }),
        ),
        Ok(CrossNodeVerdict::Invalid(reason)) => resp_success(
            server,
            id,
            serde_json::json!({
                "valid": false,
                "method": "cross_node",
                "owner_tbid": owner_tbid_hex,
                "note": format!("stamp does not verify against the owner's chronon: {reason}"),
            }),
        ),
        Err(e) => resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            format!("cross-node verify failed: {e}"),
        ),
    }
}

/// Handle `verify`.
///
/// Stamps issued by this server's TBID are checked against the local calendar
/// (`method: "local"`). Stamps of another TBID are checked, when the request
/// sets `cross_node: true`, against the owner's chronon fetched through
/// `CommunerdetteLine` (`method: "cross_node"`). Result:
/// `{ "valid": bool, "method": "local"|"cross_node", "note"?: str, "owner_tbid"?: hex }`.
pub async fn handle_verify(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let vp = match parse_verify_params(&params) {
        Ok(p) => p,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    if *vp.foretis.tbid() == server.tbid() {
        let valid = try_local_verify(
            server,
            &vp.foretis,
            &vp.signature,
            &vp.signature_algorithm,
            &vp.content,
        );
        let mut result = serde_json::json!({"valid": valid, "method": "local"});
        if !valid {
            result["note"] = Value::from(
                "content hash, signature, or chronon lookup failed in the local calendar",
            );
        }
        return resp_success(server, id, result);
    }

    if !vp.cross_node {
        return resp_success(
            server,
            id,
            serde_json::json!({
                "valid": false,
                "method": "local",
                "note": "foretis.tbid is not this server's TBID and cross_node was not requested",
            }),
        );
    }

    build_cross_node_verify_response(server, id, vp).await
}

/// Fetch the owner's chronon through `CommunerdetteLine` (Take 3 inbound gate)
/// and check the stamp against it.
///
/// # Errors
/// Returns `NodeError::Internal` when P2P is not enabled or the owner's chronon
/// cannot be obtained as `CleanAuthenticated` evidence.
async fn cross_node_verify(
    server: &TimeFamilyServer,
    unproc_foretis: UnverifiedSignatureEnvelope<ForetisRecord>,
    content: &[u8],
) -> Result<CrossNodeVerdict, NodeError> {
    let Some(com) = server.communerd() else {
        return Err(NodeError::Internal(
            "P2P not enabled: cannot reach the owner of foretis.tbid".into(),
        ));
    };
    let owner_tbid = *unproc_foretis.inner().tbid();
    let chronon_number = *unproc_foretis.inner().chronon_number();

    let chronon: CleanAuthenticated<ChrononRecord> = com
        .line_for_tbid(owner_tbid)
        .get_chronon(chronon_number)
        .await
        .map_err(|e| {
            NodeError::Internal(format!(
                "chronon {chronon_number} of TBID {} unavailable: {e}",
                owner_tbid.to_hex()
            ))
        })?;

    let crypto = server.chronomatter().crypto_server();
    CrossNodeVerdict::from_gate(unproc_foretis.into_clean_authenticated(
        crypto.as_ref(),
        content,
        &chronon,
    ))
}

/// Handle `get_calendar_slice`.
///
/// Params: `cal_chronon_start` (alias `cal_tick_start`), `count`, optional
/// `latest` (bool: when true, ignore the start and return the newest `count`
/// records, oldest first), and optional `tbid` (hex). Without `tbid`, or with
/// this server's own TBID, the slice comes
/// from the local calendar. With a foreign `tbid` the slice is fetched from that
/// TBID's owner through `CommunerdetteLine` (Take 3 inbound gate); when that is
/// impossible the response is a JSON-RPC error, never another TBID's records.
pub async fn handle_get_calendar_slice(
    server: &TimeFamilyServer,
    params: Value,
) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    // Accept both new name and legacy name for wire-format compat
    let cal_chronon_start = params
        .get("cal_chronon_start")
        .or_else(|| params.get("cal_tick_start"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let count = params.get("count").and_then(|v| v.as_u64()).unwrap_or(10) as usize;

    if count > MAX_CALENDAR_SLICE_COUNT {
        return resp_error(
            server,
            id,
            jsonrpc::INVALID_PARAMS,
            format!("count exceeds maximum of {MAX_CALENDAR_SLICE_COUNT}"),
        );
    }

    let latest = match params.get("latest") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                "invalid 'latest' (bool)".into(),
            )
        }
    };

    let requested_tbid = match params.get("tbid") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_str().map(Tbid::from_hex) {
            Some(Ok(tbid)) => Some(tbid),
            _ => {
                return resp_error(
                    server,
                    id,
                    jsonrpc::INVALID_PARAMS,
                    "invalid 'tbid' (hex string)".into(),
                )
            }
        },
    };
    if let Some(tbid) = requested_tbid.filter(|t| *t != server.tbid()) {
        if latest {
            // `latest` is answered only by the TBID's owner (the requester's
            // `CommunerdetteLine::get_latest_chronon` asks the owner directly);
            // refuse rather than proxy a third TBID's "latest".
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                "'latest' is only supported for this server's own calendar".into(),
            );
        }
        return foreign_calendar_slice(server, id, tbid, cal_chronon_start, count).await;
    }

    let calendar = server.calendar().inner();
    let cal = calendar.read();
    let start = if latest {
        match cal.latest() {
            // Chronons start at 1; the newest `count` records end at `newest`.
            Some(newest) => newest.saturating_sub(count.saturating_sub(1) as u64).max(1),
            None => return resp_success(server, id, Value::Array(Vec::new())),
        }
    } else {
        cal_chronon_start
    };
    let records = cal
        .get(start, count)
        .map_err(|e| NodeError::Internal(format!("calendar lookup failed: {e}")));

    match records {
        Ok(recs) => resp_success(
            server,
            id,
            serde_json::to_value(&recs).unwrap_or(Value::Null),
        ),
        Err(e) => resp_error(server, id, jsonrpc::INTERNAL_ERROR, format!("{e}")),
    }
}

/// Serve a calendar slice owned by another TBID, fetched via its `CommunerdetteLine`.
async fn foreign_calendar_slice(
    server: &TimeFamilyServer,
    id: Option<Value>,
    tbid: Tbid,
    start: u64,
    count: usize,
) -> JsonRpcResponse {
    let tbid_hex = tbid.to_hex();
    let Some(com) = server.communerd() else {
        return resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            format!(
                "calendar of TBID {tbid_hex} is not held by this server and P2P is not enabled"
            ),
        );
    };
    match com
        .line_for_tbid(tbid)
        .get_calendar_slice(start, count as u64)
        .await
    {
        Ok(authenticated) => {
            let records: Vec<ChrononRecord> = authenticated
                .into_iter()
                .map(|record| record.externalize().into_inner())
                .collect();
            resp_success(
                server,
                id,
                serde_json::to_value(&records).unwrap_or(Value::Null),
            )
        }
        Err(e) => resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            format!("calendar slice of TBID {tbid_hex} unavailable: {e}"),
        ),
    }
}

pub fn handle_integrity_check(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let start = params.get("start").and_then(|v| v.as_u64());
    let end = params.get("end").and_then(|v| v.as_u64());

    let cm = server.chronomatter();
    match cm.integrity_check(&*server.calendar().inner().read(), start, end) {
        Ok(results) => {
            let all_valid = results.iter().all(|&v| v);
            resp_success(
                server,
                id,
                serde_json::json!({
                    "all_valid": all_valid,
                    "pair_results": results,
                    "pairs_checked": results.len(),
                }),
            )
        }
        Err(e) => resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            format!("integrity check failed: {e}"),
        ),
    }
}

pub fn handle_ping(_server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    jsonrpc::JsonRpcResponse::success(id, serde_json::json!({"pong": true}))
}

/// Handle `channel_bind_challenge` — Phase 12.0 channel-binding establishment.
///
/// The remote Communerdette sends a nonce + channel_id + requester_tbid.
/// We sign (nonce ‖ channel_id ‖ responder_tbid_hex) with both the fast key
/// (Ed25519) and the slow key (SLH-DSA) and return the dual-signed response.
/// // SIGN(local-tbid, fast-key+slow-key)
pub fn handle_channel_bind_challenge(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let nonce_hex = match params.get("nonce").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => return jsonrpc::JsonRpcResponse::error(id, -32602, "missing nonce".to_string()),
    };
    let channel_id = match params.get("channel_id").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => {
            return jsonrpc::JsonRpcResponse::error(id, -32602, "missing channel_id".to_string())
        }
    };

    let responder_tbid_hex = server.tbid().to_hex();

    // Build the canonical message: nonce_bytes ‖ channel_id_bytes ‖ responder_tbid_hex_bytes
    let nonce_bytes = match hex::decode(&nonce_hex) {
        Ok(b) => b,
        Err(_) => return jsonrpc::JsonRpcResponse::error(id, -32602, "nonce not hex".to_string()),
    };
    let mut msg = Vec::new();
    msg.extend_from_slice(&nonce_bytes);
    msg.extend_from_slice(channel_id.as_bytes());
    msg.extend_from_slice(responder_tbid_hex.as_bytes());

    // Dual-sign with the TBID secret key (Ed25519 || SLH-DSA, 49920 bytes total)
    let combined_sig = match server.sign_tbid_message(&msg) {
        Ok(s) => s,
        Err(e) => {
            return jsonrpc::JsonRpcResponse::error(id, -32000, format!("signing failed: {e}"))
        }
    };
    let sig_bytes = combined_sig.as_bytes();
    if sig_bytes.len() < 64 {
        return jsonrpc::JsonRpcResponse::error(id, -32000, "signature too short".to_string());
    }
    // Split: first 64 bytes = Ed25519 fast sig; remaining = SLH-DSA slow sig
    let fast_sig = hex::encode(&sig_bytes[..64]);
    let slow_sig = hex::encode(&sig_bytes[64..]);

    jsonrpc::JsonRpcResponse::success(
        id,
        serde_json::json!({
            "responder_tbid": responder_tbid_hex,
            "nonce_echo": nonce_hex,
            "channel_id": channel_id,
            "fast_sig": fast_sig,
            "slow_sig": slow_sig,
        }),
    )
}

/// Handle `authenticated_ping` — Phase 12.3 L2 liveness.
///
/// Remote Communerdette sends a challenge hex. We sign (challenge ‖ responder_tbid_hex)
/// with the local TBID's Ed25519 fast key (first 64 bytes of sign_tbid_message output).
/// // SIGN(local-tbid, fast-key)
pub fn handle_authenticated_ping(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let challenge_hex = match params.get("challenge").and_then(|v| v.as_str()) {
        Some(s) => s.to_string(),
        None => {
            return jsonrpc::JsonRpcResponse::error(id, -32602, "missing challenge".to_string())
        }
    };
    let challenge = match hex::decode(&challenge_hex) {
        Ok(b) => b,
        Err(_) => {
            return jsonrpc::JsonRpcResponse::error(id, -32602, "challenge not hex".to_string())
        }
    };
    let responder_tbid_hex = server.tbid().to_hex();
    let mut msg = Vec::new();
    msg.extend_from_slice(&challenge);
    msg.extend_from_slice(responder_tbid_hex.as_bytes());

    // Sign with both keys; extract Ed25519 (fast-key) portion (first 64 bytes)
    let combined_sig = match server.sign_tbid_message(&msg) {
        Ok(s) => s,
        Err(e) => {
            return jsonrpc::JsonRpcResponse::error(id, -32000, format!("signing failed: {e}"))
        }
    };
    let sig_bytes = combined_sig.as_bytes();
    if sig_bytes.len() < 64 {
        return jsonrpc::JsonRpcResponse::error(id, -32000, "signature too short".to_string());
    }
    let fast_sig_hex = hex::encode(&sig_bytes[..64]);

    jsonrpc::JsonRpcResponse::success(
        id,
        serde_json::json!({
            "responder_tbid": responder_tbid_hex,
            "challenge_echo": challenge_hex,
            "signature": fast_sig_hex,
            "signature_algorithm": "Ed25519",
        }),
    )
}

/// Handle `status`.
///
/// Result: `{ "tbid": hex, "tbn": str, "tick_count": u64, "peer_count": usize,
/// "discovered_tbids": [hex], "p2p_enabled": bool, "dormant": bool }`. `peer_count`
/// is the size of Communerd's peer pool: configured `--peer` entries plus
/// DHT-discovered peers (0 when P2P is not enabled). It is not a count of live
/// connections. `discovered_tbids` lists, sorted, the other TBIDs whose DHT
/// registration passed `validate_peer_registration` (read-only; empty when P2P
/// is not enabled).
pub async fn handle_status(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let peer_count = match server.communerd() {
        Some(com) => com.known_peers().await.len(),
        None => 0,
    };
    let discovered_tbids = server
        .communerd()
        .map(|com| status_discovered_tbids(com.discovered_tbids(), &server.tbid()))
        .unwrap_or_default();
    resp_success(
        server,
        id,
        serde_json::json!({
            "tbid": server.tbid().to_hex(),
            "tbn": server.tbn(),
            "tick_count": server.current_tick(),
            "peer_count": peer_count,
            "discovered_tbids": discovered_tbids,
            "p2p_enabled": server.communerd().is_some(),
            "dormant": server.is_dormant(),
        }),
    )
}

/// Sorted hex TBIDs from Communerd's discovery index, excluding `own`.
fn status_discovered_tbids(discovered: Vec<Tbid>, own: &Tbid) -> Vec<String> {
    let mut hexes: Vec<String> = discovered
        .into_iter()
        .filter(|t| t != own)
        .map(|t| t.to_hex())
        .collect();
    hexes.sort_unstable();
    hexes.dedup();
    hexes
}

pub fn handle_collision_status(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let metrics = server.metrics();
    resp_success(
        server,
        id,
        serde_json::json!({
            "dormant": server.is_dormant(),
            "heartbeats_sent": metrics.heartbeats_sent.load(std::sync::atomic::Ordering::Relaxed),
            "heartbeats_received": metrics.heartbeats_received.load(std::sync::atomic::Ordering::Relaxed),
            "collisions_detected": metrics.collisions_detected.load(std::sync::atomic::Ordering::Relaxed),
            "dormant_transitions": metrics.dormant_transitions.load(std::sync::atomic::Ordering::Relaxed),
        }),
    )
}

pub fn handle_get_peer_score(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let peer_id = match params.get("peer_id").and_then(|v| v.as_str()) {
        Some(p) => p.to_string(),
        None => {
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                "missing 'peer_id'".into(),
            )
        }
    };
    if let Some(com) = server.communerd() {
        let (score, count) = com.get_peer_score(&peer_id);
        resp_success(
            server,
            id,
            serde_json::json!({
                "peer_id": peer_id,
                "score": score,
                "report_count": count,
            }),
        )
    } else {
        resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            "p2p not enabled".into(),
        )
    }
}

pub fn handle_get_latest_epoch(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    // FROST epoch data not yet implemented — return an error so callers handle the unimplemented state
    resp_error(
        server,
        id,
        jsonrpc::INTERNAL_ERROR,
        "FROST epoch data not yet implemented".into(),
    )
}

pub fn handle_verify_epoch_snapshot(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    // FROST epoch verification not yet implemented — always return invalid so callers handle the unimplemented state
    resp_success(
        server,
        id,
        serde_json::json!({
            "valid": false,
            "reason": "FROST epoch verification not yet implemented",
        }),
    )
}

pub fn handle_mirror_request(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let tbid = match params.get("tbid").and_then(|v| v.as_str()) {
        Some(t) => t.to_string(),
        None => return resp_error(server, id, jsonrpc::INVALID_PARAMS, "missing 'tbid'".into()),
    };

    let mirror_store = server.mirror_store();
    if !mirror_store.can_accept_mirror(&tbid) {
        return resp_error(server, id, jsonrpc::INVALID_PARAMS, "mirror_reject".into());
    }

    let cal = server.calendar().inner();
    let cal_read = cal.read();
    let tick_count = cal_read.tick_count() as u64;
    let latest_tick = cal_read.latest().unwrap_or(0);
    let hash_sanity = crate::calendar::compute_hash_sanity(cal_read.ticks());
    drop(cal_read);

    resp_success(
        server,
        id,
        serde_json::json!({
            "status": "accept",
            "tick_count": tick_count,
            "latest_tick": latest_tick,
            "hash_sanity": hash_sanity,
        }),
    )
}

pub fn handle_mirror_accept(_server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let tbid = params
        .get("tbid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let tick_count = params
        .get("tick_count")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let latest_tick = params
        .get("latest_tick")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let hash_sanity = params
        .get("hash_sanity")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mirror_store = _server.mirror_store();
    mirror_store.mirrored_tbids();

    resp_success(
        _server,
        id,
        serde_json::json!({
            "status": "accepted",
            "tbid": tbid,
            "tick_count": tick_count,
            "latest_tick": latest_tick,
            "hash_sanity": hash_sanity,
        }),
    )
}

pub fn handle_ship_batch(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let tick_start = params
        .get("tick_start")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let count = params.get("count").and_then(|v| v.as_u64()).unwrap_or(10) as usize;

    if count > MAX_CALENDAR_SLICE_COUNT {
        return resp_error(
            server,
            id,
            jsonrpc::INVALID_PARAMS,
            format!("count exceeds maximum of {MAX_CALENDAR_SLICE_COUNT}"),
        );
    }

    let cal = server.calendar().inner();
    let cal_read = cal.read();
    let records = cal_read
        .get(tick_start, count)
        .map_err(|e| NodeError::Internal(format!("calendar lookup failed: {e}")));
    drop(cal_read);

    match records {
        Ok(recs) => {
            let batch_hash = crate::calendar::compute_hash_sanity(&recs);
            resp_success(
                server,
                id,
                serde_json::json!({
                    "records": recs,
                    "batch_hash": batch_hash,
                    "count": recs.len(),
                }),
            )
        }
        Err(e) => resp_error(server, id, jsonrpc::INTERNAL_ERROR, format!("{e}")),
    }
}

/// Parse and validate the records array from a ship_ack request.
fn parse_ship_ack_records(
    params: &Value,
) -> Result<Vec<UnverifiedSignatureEnvelope<ChrononRecord>>, String> {
    let empty_vec: Vec<Value> = vec![];
    let raw_records = params
        .get("records")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty_vec);

    raw_records
        .iter()
        .map(|v| UnverifiedSignatureEnvelope::<ChrononRecord>::from_json_value(v.clone()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("failed to parse records: {e}"))
}

/// Chain-verify a batch of unprocessed ChrononRecords against the crypto server.
/// The first record must be genesis; subsequent records are verified against the
/// previous authenticated record in the chain.
fn verify_ship_ack_chain(
    crypto: &dyn foretias_core::crypto_server::CryptoServer,
    unprocessed: Vec<UnverifiedSignatureEnvelope<ChrononRecord>>,
) -> Result<Vec<CleanAuthenticated<ChrononRecord>>, String> {
    let mut verified: Vec<CleanAuthenticated<ChrononRecord>> = Vec::new();
    for (i, unproc) in unprocessed.into_iter().enumerate() {
        let clean: Result<CleanAuthenticated<ChrononRecord>, _> = if i == 0 {
            if unproc.inner().is_genesis() {
                unproc.into_clean_authenticated_genesis(crypto)
            } else {
                return Err("batch first record is not genesis (chronon_number != 1)".to_string());
            }
        } else {
            let prev = verified.last().ok_or_else(|| {
                "chain verification: missing previous record (internal invariant violation)"
                    .to_string()
            })?;
            unproc.into_clean_authenticated(crypto, prev)
        };
        match clean {
            Ok(v) => verified.push(v),
            Err(e) => return Err(format!("chain verification failed at record {i}: {e}")),
        }
    }
    Ok(verified)
}

/// Insert verified records into the mirror store and return the updated tick count.
fn insert_ship_ack_records(
    mirror_store: &crate::calendar::MirrorStore,
    tbid: &str,
    verified: Vec<CleanAuthenticated<ChrononRecord>>,
) -> u64 {
    for record in verified {
        if let Err(e) = mirror_store.insert_mirrored(tbid, record.into_inner()) {
            tracing::warn!("mirror insert failed for {tbid}: {e}");
        }
    }
    mirror_store.mirror_tick_count(tbid)
}

pub fn handle_ship_ack(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let tbid = params
        .get("tbid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let unprocessed = match parse_ship_ack_records(&params) {
        Ok(r) => r,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    if unprocessed.is_empty() {
        return resp_success(
            server,
            id,
            serde_json::json!({
                "status": "acked",
                "tbid": tbid,
                "tick_count": server.mirror_store().mirror_tick_count(&tbid),
            }),
        );
    }

    let crypto = server.chronomatter().crypto_server();
    let verified = match verify_ship_ack_chain(crypto.as_ref(), unprocessed) {
        Ok(v) => v,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    let mirror_store = server.mirror_store();
    let tick_count = insert_ship_ack_records(mirror_store, &tbid, verified);

    resp_success(
        server,
        id,
        serde_json::json!({
            "status": "acked",
            "tbid": tbid,
            "tick_count": tick_count,
        }),
    )
}

/// Parse stream_tick parameters: tbid, chronon_number, and the unverified record.
fn parse_stream_tick_params(
    params: &Value,
) -> Result<(String, u64, UnverifiedSignatureEnvelope<ChrononRecord>), String> {
    let tbid = params
        .get("tbid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let chronon_number = params
        .get("chronon_number")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let unproc = params
        .get("record")
        .ok_or_else(|| "missing 'record'".to_string())?;
    let unproc = UnverifiedSignatureEnvelope::<ChrononRecord>::from_json_value(unproc.clone())
        .map_err(|e| format!("failed to parse record: {e}"))?;

    Ok((tbid, chronon_number, unproc))
}

/// Verify a single record against the mirror store's latest record (or genesis).
fn verify_stream_tick_record(
    crypto: &dyn foretias_core::crypto_server::CryptoServer,
    mirror_store: &crate::calendar::MirrorStore,
    tbid: &str,
    unproc: UnverifiedSignatureEnvelope<ChrononRecord>,
) -> Result<CleanAuthenticated<ChrononRecord>, String> {
    let latest = mirror_store.latest_record(tbid);
    let result: Result<CleanAuthenticated<ChrononRecord>, _> = match latest {
        Some(trusted_rec) => {
            let prev = CleanAuthenticated::<ChrononRecord>::from_trusted(trusted_rec);
            unproc.into_clean_authenticated(crypto, &prev)
        }
        None => {
            if unproc.inner().is_genesis() {
                unproc.into_clean_authenticated_genesis(crypto)
            } else {
                return Err("non-genesis record without predecessor".to_string());
            }
        }
    };
    result.map_err(|e| format!("verification failed: {e}"))
}

pub fn handle_stream_tick(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let (tbid, chronon_number, unproc) = match parse_stream_tick_params(&params) {
        Ok(p) => p,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    let crypto = server.chronomatter().crypto_server();
    let mirror_store = server.mirror_store();

    let verified = match verify_stream_tick_record(&*crypto, mirror_store, &tbid, unproc) {
        Ok(v) => v,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    if let Err(e) = mirror_store.insert_mirrored(&tbid, verified.into_inner()) {
        return resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            format!("mirror insert failed: {e}"),
        );
    }

    let tick_count = mirror_store.mirror_tick_count(&tbid);

    resp_success(
        server,
        id,
        serde_json::json!({
            "status": "acked",
            "tbid": tbid,
            "chronon_number": chronon_number,
            "tick_count": tick_count,
        }),
    )
}

pub fn handle_stream_ack(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let chronon_number = params
        .get("chronon_number")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    resp_success(
        server,
        id,
        serde_json::json!({
            "status": "acked",
            "chronon_number": chronon_number,
        }),
    )
}

pub fn handle_mirror_mutual(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let peer_addr = params
        .get("peer_addr")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let my_tbid = params
        .get("my_tbid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let peer_tbid = params
        .get("peer_tbid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mirror_store = server.mirror_store();
    if !mirror_store.can_accept_mirror(&peer_tbid) {
        return resp_error(
            server,
            id,
            jsonrpc::INVALID_PARAMS,
            "cannot accept mirror: limit exceeded".into(),
        );
    }

    let cal = server.calendar().inner();
    let cal_read = cal.read();
    let my_tick_count = cal_read.tick_count() as u64;
    let my_latest_tick = cal_read.latest().unwrap_or(0);
    let my_hash_sanity = crate::calendar::compute_hash_sanity(cal_read.ticks());
    drop(cal_read);

    resp_success(
        server,
        id,
        serde_json::json!({
            "status": "ready",
            "my_addr": &server.listen_addr,
            "my_tbid": my_tbid,
            "peer_tbid": peer_tbid,
            "my_tick_count": my_tick_count,
            "my_latest_tick": my_latest_tick,
            "my_hash_sanity": my_hash_sanity,
            "peer_addr": peer_addr,
        }),
    )
}

pub fn handle_mirror_reconcile(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let tbid = params
        .get("tbid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let peer_tick_count = params
        .get("peer_tick_count")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let _peer_latest_tick = params
        .get("peer_latest_tick")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let peer_hash_sanity = params
        .get("peer_hash_sanity")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mirror_store = server.mirror_store();
    let my_info = mirror_store.mirror_info(&tbid);

    let result = match my_info {
        Some((my_tick_count, my_latest_tick, my_hash)) => {
            let status = if my_tick_count == peer_tick_count && my_hash == peer_hash_sanity {
                "in_sync"
            } else if my_tick_count < peer_tick_count {
                "behind"
            } else if my_tick_count > peer_tick_count {
                "ahead"
            } else {
                "diverged"
            };

            let divergence_tick = if status == "behind" || status == "diverged" {
                Some(my_latest_tick + 1)
            } else {
                None
            };

            serde_json::json!({
                "status": status,
                "my_tick_count": my_tick_count,
                "my_latest_tick": my_latest_tick,
                "my_hash_sanity": my_hash,
                "divergence_tick": divergence_tick,
            })
        }
        None => {
            serde_json::json!({
                "status": "not_mirrored",
                "my_tick_count": 0u64,
                "my_latest_tick": 0u64,
                "my_hash_sanity": String::new(),
                "divergence_tick": None::<u64>,
            })
        }
    };

    resp_success(server, id, result)
}

// ── Group 4b: Active Mirroring wire handlers ───────────────────────────────
//
// Six JSON-RPC methods that drive the active-mirror dance defined in
// COMBINED_GROUP4_SPEC.md §3.4. These run on the *receiving* side of each
// arrow in that table; sender-side flow is driven by Calendar's task queue
// (Phase 4b.4) which constructs requests and processes responses.

/// `mirror_announce` — a source node asking this node "I have TBID X, will
/// you mirror?". Response status is "accept" if MirrorStore has capacity for
/// the requested TBID; "reject" otherwise.
pub fn handle_mirror_announce(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let tbid = match params.get("tbid").and_then(|v| v.as_str()) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => {
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                "missing or empty 'tbid'".into(),
            );
        }
    };

    let mirror_store = server.mirror_store();
    if mirror_store.can_accept_mirror(&tbid) {
        resp_success(
            server,
            id,
            serde_json::json!({
                "status": "accept",
                "tbid": tbid,
                "current_tick_count": mirror_store.mirror_tick_count(&tbid),
            }),
        )
    } else {
        resp_success(
            server,
            id,
            serde_json::json!({
                "status": "reject",
                "tbid": tbid,
                "reason": "mirror capacity exhausted",
            }),
        )
    }
}

/// `history_dump_request` — source asking mirror to open a chunked dump
/// stream for chronons [start..=end]. Response is accept/reject.
pub fn handle_history_dump_request(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let tbid = match params.get("tbid").and_then(|v| v.as_str()) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => {
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                "missing or empty 'tbid'".into(),
            );
        }
    };
    let chronon_start = params
        .get("chronon_start")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let chronon_end = params
        .get("chronon_end")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    if chronon_end < chronon_start {
        return resp_error(
            server,
            id,
            jsonrpc::INVALID_PARAMS,
            format!("chronon_end ({chronon_end}) < chronon_start ({chronon_start})"),
        );
    }

    let mirror_store = server.mirror_store();
    if !mirror_store.can_accept_mirror(&tbid) {
        return resp_success(
            server,
            id,
            serde_json::json!({
                "status": "reject",
                "tbid": tbid,
                "reason": "mirror capacity exhausted",
            }),
        );
    }

    resp_success(
        server,
        id,
        serde_json::json!({
            "status": "accept",
            "tbid": tbid,
            "chronon_start": chronon_start,
            "chronon_end": chronon_end,
            "current_tick_count": mirror_store.mirror_tick_count(&tbid),
        }),
    )
}

/// `history_dump_ack` — mirror acknowledging a dump request to the source.
/// Server-side this is a passthrough echo (the source consumes the ack on
/// its side). Provided for dispatch-table symmetry.
pub fn handle_history_dump_ack(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let tbid = params
        .get("tbid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let status = params
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("accept")
        .to_string();
    resp_success(
        server,
        id,
        serde_json::json!({
            "status": "noted",
            "tbid": tbid,
            "echoed_status": status,
        }),
    )
}

/// Parse history_dump_chunk parameters: tbid, records array, and chunk size validation.
fn parse_history_dump_chunk_params(
    params: &Value,
) -> Result<(String, Vec<UnverifiedSignatureEnvelope<ChrononRecord>>), String> {
    let tbid = params
        .get("tbid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing or empty 'tbid'".to_string())?
        .to_string();

    let empty_vec: Vec<Value> = vec![];
    let raw_records = params
        .get("records")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty_vec);

    if raw_records.len() > MAX_CALENDAR_SLICE_COUNT {
        return Err(format!(
            "chunk size exceeds maximum of {MAX_CALENDAR_SLICE_COUNT}"
        ));
    }

    let unprocessed: Result<Vec<UnverifiedSignatureEnvelope<ChrononRecord>>, _> = raw_records
        .iter()
        .map(|v| UnverifiedSignatureEnvelope::<ChrononRecord>::from_json_value(v.clone()))
        .collect();
    let unprocessed = unprocessed.map_err(|e| format!("failed to parse records: {e}"))?;

    Ok((tbid, unprocessed))
}

/// Chain-verify a chunk of records against the mirror store's latest record.
/// Each record is verified against the previous authenticated record in the chunk,
/// or the mirror store's latest record for the first record, or genesis verification
/// if no predecessor exists.
fn verify_history_dump_chunk(
    crypto: &dyn foretias_core::crypto_server::CryptoServer,
    mirror_store: &crate::calendar::MirrorStore,
    tbid: &str,
    unprocessed: Vec<UnverifiedSignatureEnvelope<ChrononRecord>>,
) -> Result<Vec<CleanAuthenticated<ChrononRecord>>, String> {
    let mut verified: Vec<CleanAuthenticated<ChrononRecord>> = Vec::new();
    for (i, unproc) in unprocessed.into_iter().enumerate() {
        let clean: Result<CleanAuthenticated<ChrononRecord>, _> =
            if let Some(prev_record) = verified.last() {
                unproc.into_clean_authenticated(crypto, prev_record)
            } else if let Some(prev_trusted) = mirror_store.latest_record(tbid) {
                let prev = CleanAuthenticated::<ChrononRecord>::from_trusted(prev_trusted);
                unproc.into_clean_authenticated(crypto, &prev)
            } else if unproc.inner().is_genesis() {
                unproc.into_clean_authenticated_genesis(crypto)
            } else {
                return Err("non-genesis record without predecessor in store".to_string());
            };
        match clean {
            Ok(v) => verified.push(v),
            Err(e) => {
                return Err(format!("chain verification failed at record {i}: {e}"));
            }
        }
    }
    Ok(verified)
}

/// `history_dump_chunk` — source delivering one chunk of N
/// Externalized<ChrononRecord>. Each record is parsed as
/// `UnverifiedSignatureEnvelopeChrononRecord` and chain-verified against the previous
/// authenticated record (or genesis) before insertion into the mirror
/// store. Preserves the trust boundary.
pub fn handle_history_dump_chunk(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let (tbid, unprocessed) = match parse_history_dump_chunk_params(&params) {
        Ok(p) => p,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    let crypto = server.chronomatter().crypto_server();
    let mirror_store = server.mirror_store();

    let verified = match verify_history_dump_chunk(&*crypto, mirror_store, &tbid, unprocessed) {
        Ok(v) => v,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    let accepted = verified.len();
    for record in verified {
        if let Err(e) = mirror_store.insert_mirrored(&tbid, record.into_inner()) {
            tracing::warn!(tbid = %tbid, "mirror insert failed: {e}");
        }
    }

    resp_success(
        server,
        id,
        serde_json::json!({
            "status": "ok",
            "tbid": tbid,
            "accepted_count": accepted,
            "tick_count": mirror_store.mirror_tick_count(&tbid),
        }),
    )
}

/// `history_dump_complete` — source marking end-of-stream for a dump.
/// Mirror finalizes and returns its current tick count for sanity check.
pub fn handle_history_dump_complete(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let tbid = params
        .get("tbid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let claimed_total = params.get("total_records").and_then(|v| v.as_u64());

    let mirror_store = server.mirror_store();
    let tick_count = mirror_store.mirror_tick_count(&tbid);

    resp_success(
        server,
        id,
        serde_json::json!({
            "status": "complete",
            "tbid": tbid,
            "tick_count": tick_count,
            "claimed_total": claimed_total,
        }),
    )
}

/// `mirror_health_check` — liveness probe from source. Mirror echoes the
/// current tick count + latest tick number for the TBID under mirror.
pub fn handle_mirror_health_check(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let tbid = match params.get("tbid").and_then(|v| v.as_str()) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => {
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                "missing or empty 'tbid'".into(),
            );
        }
    };
    let mirror_store = server.mirror_store();
    let tick_count = mirror_store.mirror_tick_count(&tbid);
    let info = mirror_store.mirror_info(&tbid);
    let latest = info.as_ref().map(|(_, latest, _)| *latest);
    resp_success(
        server,
        id,
        serde_json::json!({
            "alive": true,
            "tbid": tbid,
            "tick_count": tick_count,
            "latest_tick": latest,
        }),
    )
}

// ── Chronon attestation handlers ───────────────────────────────────────────

/// A rejected requester-scoped request: JSON-RPC error code and message.
type RequestRejection = (i32, String);

/// Parse `requester_tbid` and bind it to the request's authenticated origin.
///
/// `COMBINED_GROUP4_SPEC.md` §5.4 step 1: the claimed requester must be the
/// connection's authenticated TBID, otherwise any caller could make this family
/// attest (and spend chronons on) an arbitrary identity. Only libp2p carries a
/// TBID-bound identity; see [`RequestOrigin::bind_requester`].
fn bound_requester_tbid(
    server: &TimeFamilyServer,
    params: &Value,
    origin: &RequestOrigin,
) -> Result<Tbid, RequestRejection> {
    let invalid = |msg: &str| (jsonrpc::INVALID_PARAMS, msg.to_string());
    let hex_str = match params.get("requester_tbid").and_then(Value::as_str) {
        Some(h) if !h.is_empty() => h,
        _ => return Err(invalid("missing or empty 'requester_tbid' (hex string)")),
    };
    if hex::decode(hex_str).is_err() {
        return Err(invalid("invalid hex in 'requester_tbid'"));
    }
    let requester =
        Tbid::from_hex(hex_str).map_err(|_| invalid("'requester_tbid' is not a 96-byte TBID"))?;
    if let Err(e) = origin.bind_requester(&requester, server.communerd().map(|com| com.as_ref())) {
        tracing::warn!(
            component = "server",
            transport = origin.transport_name(),
            requester = %requester.to_hex(),
            reason = %e,
            "requester-scoped request rejected: requester_tbid not bound to connection"
        );
        return Err((jsonrpc::REQUESTER_NOT_BOUND, e.to_string()));
    }
    Ok(requester)
}

/// Validate a requester-scoped request: the required `u64` parameter `name`
/// (value unused today) and a bound `requester_tbid`.
fn requester_scoped_request(
    server: &TimeFamilyServer,
    params: &Value,
    origin: &RequestOrigin,
    name: &str,
) -> Result<Tbid, RequestRejection> {
    if params.get(name).and_then(Value::as_u64).is_none() {
        return Err((
            jsonrpc::INVALID_PARAMS,
            format!("missing or invalid '{name}' (u64)"),
        ));
    }
    bound_requester_tbid(server, params, origin)
}

/// Enqueue a requester-scoped attestation task; `{ "status": "queued" }` on success.
fn enqueue_attestation(
    server: &TimeFamilyServer,
    id: Option<Value>,
    task: crate::calendar::CalendarTask,
) -> JsonRpcResponse {
    match server.calendar().enqueue_task(task) {
        Ok(()) => resp_success(server, id, serde_json::json!({"status": "queued"})),
        Err(_) => resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            "task queue not started or closed".into(),
        ),
    }
}

/// `stamp_my_chronon` — enqueue a chronon-level mutual attestation with the
/// requester. The requester provides its TBID hex and the chronon number; the
/// TBID must be bound to the authenticated connection (§5.4 step 1, see
/// [`bound_requester_tbid`]). The handler enqueues `DoChrononAttestation` to
/// Calendar's task queue and returns immediately with `{ "status": "queued" }`.
pub fn handle_stamp_my_chronon(
    server: &TimeFamilyServer,
    params: Value,
    origin: &RequestOrigin,
) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let requester = match requester_scoped_request(server, &params, origin, "chronon_number") {
        Ok(t) => t,
        Err((code, message)) => return resp_error(server, id, code, message),
    };
    let task = crate::calendar::CalendarTask::DoChrononAttestation {
        target_tbid: requester.to_hex(),
    };
    enqueue_attestation(server, id, task)
}

/// `stamp_my_chronon_block` — enqueue an epoch-level mutual attestation with
/// the requester. Same requester binding as [`handle_stamp_my_chronon`]; the
/// handler enqueues `DoEpochAttestation` and returns `{ "status": "queued" }`.
pub fn handle_stamp_my_chronon_block(
    server: &TimeFamilyServer,
    params: Value,
    origin: &RequestOrigin,
) -> JsonRpcResponse {
    let id = params.get("id").cloned();
    let requester = match requester_scoped_request(server, &params, origin, "epoch_number") {
        Ok(t) => t,
        Err((code, message)) => return resp_error(server, id, code, message),
    };
    let task = crate::calendar::CalendarTask::DoEpochAttestation {
        target_tbid: requester.to_hex(),
    };
    enqueue_attestation(server, id, task)
}

// ── Storage proof handlers ─────────────────────────────────────────────────

/// Parse storage_proof_request parameters: tbid, chronon_start, chronon_end.
fn parse_storage_proof_request_params(
    params: &Value,
) -> Result<crate::calendar_store::StorageProofRequest, String> {
    let tbid = params
        .get("tbid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing or empty 'tbid'".to_string())?
        .to_string();

    let chronon_start = params
        .get("chronon_start")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing or invalid 'chronon_start' (u64)".to_string())?;

    let chronon_end = params
        .get("chronon_end")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing or invalid 'chronon_end' (u64)".to_string())?;

    Ok(crate::calendar_store::StorageProofRequest {
        tbid,
        chronon_start,
        chronon_end,
    })
}

/// Build the JSON response from a StorageProofResponse.
fn build_storage_proof_response(
    server: &TimeFamilyServer,
    id: Option<Value>,
    resp: crate::calendar_store::StorageProofResponse,
) -> JsonRpcResponse {
    let blocks_json: Vec<Value> = resp
        .blocks
        .iter()
        .map(|bp| {
            serde_json::json!({
                "block_id": bp.block_id,
                "merkle_root": hex::encode(bp.merkle_root),
                "leaves": bp.leaves.iter().take(bp.leaf_count)
                    .map(hex::encode).collect::<Vec<_>>(),
                "siblings": bp.siblings.iter().take(bp.sibling_count)
                    .map(hex::encode).collect::<Vec<_>>(),
                "leaf_count": bp.leaf_count,
                "sibling_count": bp.sibling_count,
                "n": bp.n,
            })
        })
        .collect();

    resp_success(
        server,
        id,
        serde_json::json!({
            "blocks": blocks_json,
            "coverage_ratio": resp.coverage_ratio,
        }),
    )
}

/// `storage_proof_request` — generate a Merkle storage proof covering a
/// chronon range. Returns per-block proofs with Merkle range evidence, or
/// an error if no CalendarStore is configured or no data covers the range.
pub fn handle_storage_proof_request(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let req = match parse_storage_proof_request_params(&params) {
        Ok(r) => r,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    let Some(store) = server.calendar_store() else {
        return resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            "no calendar store configured (requires --persist-path)".into(),
        );
    };

    match store.prove_storage(&req) {
        Some(resp) => build_storage_proof_response(server, id, resp),
        None => resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            "no storage proof available for the requested range".into(),
        ),
    }
}

/// `storage_proof_verify` — verify a storage proof against the original
/// request and optional known Merkle roots. Returns whether all block
/// proofs verified and the coverage ratio.
pub fn handle_storage_proof_verify(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    use crate::calendar_store::{verify_storage_proof, StorageProofResponse as Resp};

    let id = params.get("id").cloned();

    let req = match parse_storage_proof_request(&params) {
        Ok(r) => r,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    let (coverage_ratio, blocks_val) = match parse_storage_proof_response(&params) {
        Ok(v) => v,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    let blocks = match parse_storage_proof_blocks(blocks_val) {
        Ok(v) => v,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    let resp = Resp {
        blocks,
        coverage_ratio,
    };

    let known_roots = match parse_known_roots(&params) {
        Ok(v) => v,
        Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
    };

    let result = verify_storage_proof(&req, &resp, &known_roots);

    resp_success(
        server,
        id,
        serde_json::json!({
            "verified": result.verified,
            "coverage_ratio": result.coverage_ratio,
        }),
    )
}

fn parse_storage_proof_request(
    params: &Value,
) -> Result<crate::calendar_store::StorageProofRequest, String> {
    let req_val = params
        .get("request")
        .ok_or_else(|| "missing 'request'".to_string())?;

    let tbid = match req_val.get("tbid").and_then(|v| v.as_str()) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => return Err("missing or empty 'request.tbid'".into()),
    };
    let chronon_start = req_val
        .get("chronon_start")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing or invalid 'request.chronon_start'".to_string())?;
    let chronon_end = req_val
        .get("chronon_end")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing or invalid 'request.chronon_end'".to_string())?;

    Ok(crate::calendar_store::StorageProofRequest {
        tbid,
        chronon_start,
        chronon_end,
    })
}

fn parse_storage_proof_response(params: &Value) -> Result<(f64, &Vec<Value>), String> {
    let resp_val = params
        .get("response")
        .ok_or_else(|| "missing 'response'".to_string())?;
    let coverage_ratio = resp_val
        .get("coverage_ratio")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let blocks_val = resp_val
        .get("blocks")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "missing or invalid 'response.blocks'".to_string())?;

    Ok((coverage_ratio, blocks_val))
}

fn parse_storage_proof_blocks(
    blocks_val: &[serde_json::Value],
) -> Result<Vec<crate::calendar_store::BlockProof>, String> {
    let mut blocks = Vec::new();
    for (i, bv) in blocks_val.iter().enumerate() {
        let block_id = bv.get("block_id").and_then(|v| v.as_u64()).unwrap_or(0);

        let merkle_root = match bv.get("merkle_root").and_then(|v| v.as_str()) {
            Some(h) => {
                let bytes = hex::decode(h).unwrap_or_default();
                if bytes.len() != 32 {
                    return Err(format!("blocks[{i}].merkle_root must be 64-char hex"));
                }
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                arr
            }
            None => return Err(format!("missing blocks[{i}].merkle_root")),
        };

        let leaf_count = bv.get("leaf_count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let mut leaves = [[0u8; 32]; 64];
        if let Some(leaves_val) = bv.get("leaves").and_then(|v| v.as_array()) {
            for (j, lv) in leaves_val.iter().take(leaf_count.min(64)).enumerate() {
                if let Some(h) = lv.as_str() {
                    if let Ok(bytes) = hex::decode(h) {
                        if bytes.len() == 32 {
                            leaves[j].copy_from_slice(&bytes);
                        }
                    }
                }
            }
        }

        let sibling_count = bv
            .get("sibling_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let mut siblings = [[0u8; 32]; 32];
        if let Some(siblings_val) = bv.get("siblings").and_then(|v| v.as_array()) {
            for (j, sv) in siblings_val.iter().take(sibling_count.min(32)).enumerate() {
                if let Some(h) = sv.as_str() {
                    if let Ok(bytes) = hex::decode(h) {
                        if bytes.len() == 32 {
                            siblings[j].copy_from_slice(&bytes);
                        }
                    }
                }
            }
        }

        let n = bv.get("n").and_then(|v| v.as_u64()).unwrap_or(0) as usize;

        blocks.push(crate::calendar_store::BlockProof {
            block_id,
            merkle_root,
            leaves,
            siblings,
            leaf_count,
            sibling_count,
            n,
        });
    }
    Ok(blocks)
}

fn parse_known_roots(params: &Value) -> Result<Vec<[u8; 32]>, String> {
    let known_roots_val = params
        .get("known_roots")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut known_roots: Vec<[u8; 32]> = Vec::new();
    for (i, rv) in known_roots_val.iter().enumerate() {
        if let Some(h) = rv.as_str() {
            let bytes = hex::decode(h).unwrap_or_default();
            if bytes.len() != 32 {
                return Err(format!("known_roots[{i}] must be 64-char hex"));
            }
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&bytes);
            known_roots.push(arr);
        }
    }
    Ok(known_roots)
}

// ── Chronon query handlers ─────────────────────────────────────────────────

/// `get_chronon` — look up a single chronon record by number from the
/// persisted CalendarStore. Returns `{ "status": "found", "record": ... }`
/// if the chronon exists, or `{ "status": "not_found" }` otherwise.
pub fn handle_get_chronon(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let tbid = match params.get("tbid").and_then(|v| v.as_str()) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => {
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                "missing or empty 'tbid'".into(),
            )
        }
    };

    let chronon_number = match params.get("chronon_number").and_then(|v| v.as_u64()) {
        Some(n) => n,
        None => {
            return resp_error(
                server,
                id,
                jsonrpc::INVALID_PARAMS,
                "missing or invalid 'chronon_number' (u64)".into(),
            )
        }
    };

    let include_attestations = params
        .get("include_attestations")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let Some(store) = server.calendar_store() else {
        return resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            "no calendar store configured (requires --persist-path)".into(),
        );
    };

    match store.get_chronon(&tbid, chronon_number, include_attestations) {
        Some(record) => {
            let record_json = serde_json::to_value(record.inner()).unwrap_or(Value::Null);
            resp_success(
                server,
                id,
                serde_json::json!({
                    "status": "found",
                    "record": record_json,
                }),
            )
        }
        None => resp_success(
            server,
            id,
            serde_json::json!({
                "status": "not_found",
            }),
        ),
    }
}

/// Parse get_chronon_chain parameters: tbid, chronon_start, chronon_end, include_attestations.
fn parse_chronon_chain_params(params: &Value) -> Result<(String, u64, u64, bool), String> {
    let tbid = params
        .get("tbid")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing or empty 'tbid'".to_string())?
        .to_string();

    let chronon_start = params
        .get("chronon_start")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing or invalid 'chronon_start' (u64)".to_string())?;

    let chronon_end = params
        .get("chronon_end")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing or invalid 'chronon_end' (u64)".to_string())?;

    let include_attestations = params
        .get("include_attestations")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    Ok((tbid, chronon_start, chronon_end, include_attestations))
}

/// Build the JSON response from a ChrononChainResult.
fn build_chronon_chain_response(
    server: &TimeFamilyServer,
    id: Option<Value>,
    result: crate::calendar_store::ChrononChainResult,
) -> JsonRpcResponse {
    use crate::calendar_store::ChrononChainResult;

    match result {
        ChrononChainResult::Complete { records, coverage } => {
            let records_json: Vec<Value> = records
                .iter()
                .map(|r| serde_json::to_value(r.inner()).unwrap_or(Value::Null))
                .collect();
            resp_success(
                server,
                id,
                serde_json::json!({
                    "status": "complete",
                    "records": records_json,
                    "coverage": {
                        "requested": coverage.requested,
                        "returned": coverage.returned,
                    },
                }),
            )
        }
        ChrononChainResult::Partial {
            records,
            coverage,
            gaps,
        } => {
            let records_json: Vec<Value> = records
                .iter()
                .map(|r| serde_json::to_value(r.inner()).unwrap_or(Value::Null))
                .collect();
            let gaps_json: Vec<Value> = gaps
                .iter()
                .map(|g| serde_json::json!({"start": g.start, "end": g.end}))
                .collect();
            resp_success(
                server,
                id,
                serde_json::json!({
                    "status": "partial",
                    "records": records_json,
                    "coverage": {
                        "requested": coverage.requested,
                        "returned": coverage.returned,
                    },
                    "gaps": gaps_json,
                }),
            )
        }
        ChrononChainResult::None { coverage } => resp_success(
            server,
            id,
            serde_json::json!({
                "status": "none",
                "records": [],
                "coverage": {
                    "requested": coverage.requested,
                    "returned": coverage.returned,
                },
            }),
        ),
    }
}

/// `get_chronon_chain` — look up a range of chronon records by number from
/// the persisted CalendarStore. Returns `{ "status": "complete"/"partial"/"none",
/// "records": [...], "coverage": { "requested": N, "returned": M } }`.
pub fn handle_get_chronon_chain(server: &TimeFamilyServer, params: Value) -> JsonRpcResponse {
    let id = params.get("id").cloned();

    let (tbid, chronon_start, chronon_end, include_attestations) =
        match parse_chronon_chain_params(&params) {
            Ok(p) => p,
            Err(e) => return resp_error(server, id, jsonrpc::INVALID_PARAMS, e),
        };

    let Some(store) = server.calendar_store() else {
        return resp_error(
            server,
            id,
            jsonrpc::INTERNAL_ERROR,
            "no calendar store configured (requires --persist-path)".into(),
        );
    };

    let result = store.get_chronon_chain(&tbid, chronon_start, chronon_end, include_attestations);
    build_chronon_chain_response(server, id, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loopback application client (its own rate-limit bucket, RL-1).
    const LOCAL: RequestOrigin =
        RequestOrigin::Http(Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)));

    #[test]
    fn max_content_bytes_is_1gb() {
        assert_eq!(MAX_CONTENT_BYTES, 1_073_741_824);
    }

    #[test]
    fn max_calendar_slice_count_is_10k() {
        assert_eq!(MAX_CALENDAR_SLICE_COUNT, 10_000);
    }

    fn make_server() -> TimeFamilyServer {
        TimeFamilyServer::new("127.0.0.1:0", 1_000_000_000).expect("failed to create server")
    }

    #[test]
    fn handle_stamp_missing_content_returns_error() {
        let server = make_server();
        let params = serde_json::json!({});
        let resp = handle_stamp(&server, params, &LOCAL);
        assert!(resp.error.is_some());
        assert!(resp.result.is_none());
    }

    #[test]
    fn handle_stamp_invalid_hex_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"content": "not-hex"});
        let resp = handle_stamp(&server, params, &LOCAL);
        assert!(resp.error.is_some());
    }

    #[test]
    fn handle_stamp_valid_content_returns_foretis() {
        let server = make_server();
        let params = serde_json::json!({
            "content": hex::encode(b"hello"),
            "echo": "test-stamp"
        });
        let resp = handle_stamp(&server, params, &LOCAL);
        assert!(resp.error.is_none());
        assert!(resp.result.is_some());
        let result = resp.result.unwrap();
        assert!(
            result.get("foretis").is_some(),
            "v2 response must have foretis field"
        );
        assert!(
            result.get("signature").is_some(),
            "v2 response must have signature field"
        );
        assert!(
            result.get("signature_algorithm").is_some(),
            "v2 response must have signature_algorithm field"
        );
        let foretis = result.get("foretis").unwrap();
        assert!(foretis.get("chronon_number").is_some());
        assert!(foretis.get("content_hash").is_some());
    }

    #[test]
    fn handle_stamp_empty_content_succeeds() {
        let server = make_server();
        let params = serde_json::json!({
            "content": hex::encode(b""),
        });
        let resp = handle_stamp(&server, params, &LOCAL);
        assert!(resp.error.is_none());
    }

    #[tokio::test]
    async fn handle_verify_missing_content_returns_error() {
        let server = make_server();
        let params = serde_json::json!({});
        let resp = handle_verify(&server, params).await;
        assert!(resp.error.is_some());
    }

    #[tokio::test]
    async fn handle_verify_missing_foretis_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"content": hex::encode(b"test")});
        let resp = handle_verify(&server, params).await;
        assert!(resp.error.is_some());
    }

    /// g3-e regression: a malformed `foretis` field (e.g., an object with the
    /// wrong shape or a string instead of an object) must produce INVALID_PARAMS
    /// rather than panicking or silently returning a 500. Verifies the
    /// `UnverifiedSignatureEnvelope::<ForetisRecord>::from_json_value` error surfaces correctly.
    #[tokio::test]
    async fn handle_verify_malformed_foretis_returns_invalid_params() {
        let server = make_server();
        // 'foretis' is a string instead of the expected object shape.
        let params = serde_json::json!({
            "content": hex::encode(b"test"),
            "foretis": "this-is-not-a-foretis-object",
        });
        let resp = handle_verify(&server, params).await;
        let err = resp
            .error
            .expect("malformed foretis must produce an error response");
        assert_eq!(
            err.code,
            jsonrpc::INVALID_PARAMS,
            "expected INVALID_PARAMS (-32602), got {} ({})",
            err.code,
            err.message
        );
    }

    #[tokio::test]
    async fn handle_verify_valid_foretis_returns_valid_true() {
        let server = make_server();
        let stamp_params = serde_json::json!({
            "content": hex::encode(b"verify-me"),
            "echo": "verify-test"
        });
        let stamp_resp = handle_stamp(&server, stamp_params, &LOCAL);
        let stamp_result = stamp_resp.result.unwrap();
        let foretis_json = stamp_result.get("foretis").unwrap().clone();
        let signature_hex = stamp_result
            .get("signature")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        let sig_alg = stamp_result
            .get("signature_algorithm")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();

        let verify_params = serde_json::json!({
            "content": hex::encode(b"verify-me"),
            "foretis": foretis_json,
            "signature": signature_hex,
            "signature_algorithm": sig_alg,
        });
        let verify_resp = handle_verify(&server, verify_params).await;
        assert!(
            verify_resp.error.is_none(),
            "verify should succeed: {:?}",
            verify_resp.error
        );
        let result = verify_resp.result.unwrap();
        assert_eq!(result.get("valid").and_then(|v| v.as_bool()), Some(true));
    }

    #[tokio::test]
    async fn handle_verify_wrong_content_returns_valid_false() {
        let server = make_server();
        let stamp_params = serde_json::json!({
            "content": hex::encode(b"original"),
            "echo": "verify-test"
        });
        let stamp_resp = handle_stamp(&server, stamp_params, &LOCAL);
        let stamp_result = stamp_resp.result.unwrap();
        let foretis_json = stamp_result.get("foretis").unwrap().clone();
        let signature_hex = stamp_result
            .get("signature")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        let sig_alg = stamp_result
            .get("signature_algorithm")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();

        let verify_params = serde_json::json!({
            "content": hex::encode(b"tampered"),
            "foretis": foretis_json,
            "signature": signature_hex,
            "signature_algorithm": sig_alg,
        });
        let verify_resp = handle_verify(&server, verify_params).await;
        assert!(
            verify_resp.error.is_none(),
            "verify should succeed: {:?}",
            verify_resp.error
        );
        let result = verify_resp.result.unwrap();
        assert_eq!(result.get("valid").and_then(|v| v.as_bool()), Some(false));
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_returns_records() {
        let server = make_server();
        for i in 0..3 {
            let params = serde_json::json!({
                "content": hex::encode(format!("item-{i}").as_bytes()),
            });
            // Grows the chain by one clock chronon per stamp: under B1 stamps
            // alone never add records (CHRONON_SYNCHRONICITY_SPEC §8.2).
            server.chronomatter().daemon_tick().expect("tick");
            handle_stamp(&server, params, &LOCAL);
        }

        let params = serde_json::json!({"cal_chronon_start": 0, "count": 10});
        let resp = handle_get_calendar_slice(&server, params).await;
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        let records = result.as_array().unwrap();
        assert_eq!(records.len(), 3);
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_exceeds_count_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"cal_chronon_start": 0, "count": 10_001});
        let resp = handle_get_calendar_slice(&server, params).await;
        assert!(resp.error.is_some());
    }

    #[test]
    fn handle_integrity_check_empty_calendar() {
        let server = make_server();
        let params = serde_json::json!({});
        let resp = handle_integrity_check(&server, params);
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        assert_eq!(
            result.get("all_valid").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            result.get("pairs_checked").and_then(|v| v.as_u64()),
            Some(0)
        );
    }

    #[test]
    fn handle_integrity_check_after_stamps() {
        let server = make_server();
        for i in 0..3 {
            let params = serde_json::json!({
                "content": hex::encode(format!("item-{i}").as_bytes()),
            });
            // Grows the chain by one clock chronon per stamp: under B1 stamps
            // alone never add records (CHRONON_SYNCHRONICITY_SPEC §8.2).
            server.chronomatter().daemon_tick().expect("tick");
            handle_stamp(&server, params, &LOCAL);
        }

        let params = serde_json::json!({});
        let resp = handle_integrity_check(&server, params);
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        assert_eq!(
            result.get("all_valid").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            result.get("pairs_checked").and_then(|v| v.as_u64()),
            Some(2)
        );
    }

    #[test]
    fn handle_integrity_check_with_range() {
        let server = make_server();
        for i in 0..5 {
            let params = serde_json::json!({
                "content": hex::encode(format!("item-{i}").as_bytes()),
            });
            // Grows the chain by one clock chronon per stamp: under B1 stamps
            // alone never add records (CHRONON_SYNCHRONICITY_SPEC §8.2).
            server.chronomatter().daemon_tick().expect("tick");
            handle_stamp(&server, params, &LOCAL);
        }

        let params = serde_json::json!({"start": 1, "end": 4});
        let resp = handle_integrity_check(&server, params);
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        assert_eq!(
            result.get("all_valid").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            result.get("pairs_checked").and_then(|v| v.as_u64()),
            Some(3)
        );
    }

    #[test]
    fn handle_collision_status_returns_metrics() {
        let server = make_server();
        let params = serde_json::json!({});
        let resp = handle_collision_status(&server, params);
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        assert_eq!(result["dormant"], false);
        assert_eq!(result["heartbeats_sent"], 0);
        assert_eq!(result["collisions_detected"], 0);
    }

    #[test]
    fn handle_verify_epoch_snapshot_returns_valid_false() {
        let server = make_server();
        let params = serde_json::json!({"snapshot": {"epoch": 1}});
        let resp = handle_verify_epoch_snapshot(&server, params);
        assert!(resp.error.is_none());
        assert!(resp.result.is_some());
        let result = resp.result.unwrap();
        assert_eq!(result.get("valid").and_then(|v| v.as_bool()), Some(false));
        let reason = result.get("reason").and_then(|v| v.as_str()).unwrap();
        assert!(reason.contains("FROST epoch verification not yet implemented"));
    }

    #[test]
    fn handle_get_latest_epoch_returns_error() {
        let server = make_server();
        let params = serde_json::json!({});
        let resp = handle_get_latest_epoch(&server, params);
        assert!(resp.error.is_some());
        assert!(resp.result.is_none());
        let error = resp.error.unwrap();
        assert_eq!(error.code, jsonrpc::INTERNAL_ERROR);
        assert!(error
            .message
            .contains("FROST epoch data not yet implemented"));
    }

    // ── Group 4b: mirror wire handler tests ─────────────────────────────────

    fn sample_tbid_hex() -> String {
        // 96 bytes, all 0xAB → 192-char lowercase hex.
        "ab".repeat(96)
    }

    #[test]
    fn handle_mirror_announce_accepts_when_capacity_available() {
        let server = make_server();
        let params = serde_json::json!({ "tbid": sample_tbid_hex() });
        let resp = handle_mirror_announce(&server, params);
        let result = resp.result.expect("expected success on accept");
        assert_eq!(
            result.get("status").and_then(|v| v.as_str()),
            Some("accept")
        );
    }

    #[test]
    fn handle_mirror_announce_rejects_missing_tbid() {
        let server = make_server();
        let resp = handle_mirror_announce(&server, serde_json::json!({}));
        let err = resp.error.expect("missing tbid must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_history_dump_request_accepts_valid_range() {
        let server = make_server();
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "chronon_start": 1,
            "chronon_end": 10,
        });
        let resp = handle_history_dump_request(&server, params);
        let result = resp.result.expect("expected success");
        assert_eq!(
            result.get("status").and_then(|v| v.as_str()),
            Some("accept")
        );
    }

    #[test]
    fn handle_history_dump_request_rejects_inverted_range() {
        let server = make_server();
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "chronon_start": 100,
            "chronon_end": 10,
        });
        let resp = handle_history_dump_request(&server, params);
        let err = resp.error.expect("inverted range must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_history_dump_ack_echoes_status() {
        let server = make_server();
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "status": "accept",
        });
        let resp = handle_history_dump_ack(&server, params);
        let result = resp.result.expect("expected success");
        assert_eq!(result.get("status").and_then(|v| v.as_str()), Some("noted"));
        assert_eq!(
            result.get("echoed_status").and_then(|v| v.as_str()),
            Some("accept")
        );
    }

    #[test]
    fn handle_history_dump_chunk_with_empty_records_succeeds() {
        let server = make_server();
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "records": Vec::<Value>::new(),
        });
        let resp = handle_history_dump_chunk(&server, params);
        let result = resp.result.expect("empty chunk should succeed");
        assert_eq!(
            result.get("accepted_count").and_then(|v| v.as_u64()),
            Some(0)
        );
    }

    #[test]
    fn handle_history_dump_chunk_rejects_non_genesis_first_record() {
        use foretias_core::foretias::tick::ChrononRecord;
        let server = make_server();
        let bad_record = ChrononRecord::builder()
            .chronon_number(999)
            .public_key(vec![0u8; 32].into())
            .forward_foretis(vec![].into())
            .backward_foretis(vec![].into())
            .aa_nonce([0u8; 16].into())
            .tb_version(0)
            .build()
            .expect("bad_record");
        let bad_json = serde_json::to_value(&bad_record).expect("serialize bad record");
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "records": [bad_json],
        });
        let resp = handle_history_dump_chunk(&server, params);
        let err = resp.error.expect("non-genesis first record must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
        assert!(
            err.message.contains("genesis") || err.message.contains("predecessor"),
            "unexpected error message: {}",
            err.message
        );
    }

    #[test]
    fn handle_history_dump_chunk_rejects_oversized() {
        let server = make_server();
        // Construct a fake records array exceeding MAX_CALENDAR_SLICE_COUNT.
        let bloat: Vec<Value> = (0..(MAX_CALENDAR_SLICE_COUNT + 1))
            .map(|_| serde_json::json!({}))
            .collect();
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "records": bloat,
        });
        let resp = handle_history_dump_chunk(&server, params);
        let err = resp.error.expect("oversized chunk must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
        assert!(err.message.contains("exceeds maximum"));
    }

    #[test]
    fn handle_history_dump_complete_returns_tick_count() {
        let server = make_server();
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "total_records": 42,
        });
        let resp = handle_history_dump_complete(&server, params);
        let result = resp.result.expect("expected success");
        assert_eq!(
            result.get("status").and_then(|v| v.as_str()),
            Some("complete")
        );
        assert_eq!(
            result.get("claimed_total").and_then(|v| v.as_u64()),
            Some(42)
        );
    }

    #[test]
    fn handle_mirror_health_check_reports_alive() {
        let server = make_server();
        let params = serde_json::json!({ "tbid": sample_tbid_hex() });
        let resp = handle_mirror_health_check(&server, params);
        let result = resp.result.expect("expected success");
        assert_eq!(result.get("alive").and_then(|v| v.as_bool()), Some(true));
        assert!(result.get("tick_count").is_some());
    }

    #[test]
    fn handle_mirror_health_check_rejects_missing_tbid() {
        let server = make_server();
        let resp = handle_mirror_health_check(&server, serde_json::json!({}));
        let err = resp.error.expect("missing tbid must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    /// Regression: handle_route_stamp must return the same envelope shape as handle_stamp.
    ///
    /// When target_tbid matches the server's own TBID, handle_route_stamp delegates
    /// to handle_stamp, so the response must include foretis, signature, and
    /// signature_algorithm fields — not a bare ForetisRecord object.
    #[tokio::test]
    async fn handle_route_stamp_self_route_returns_envelope_shape() {
        let server = make_server();
        let my_tbid = server.tbid().to_hex();
        let params = serde_json::json!({
            "target_tbid": my_tbid,
            "content": hex::encode(b"route-test"),
            "echo": "route-shape-check"
        });
        let resp = handle_route_stamp(&server, params, &LOCAL).await;
        assert!(
            resp.error.is_none(),
            "self-route should succeed: {:?}",
            resp.error
        );
        let result = resp.result.expect("expected result");
        assert!(result.get("foretis").is_some(), "must have foretis field");
        assert!(
            result.get("signature").is_some(),
            "must have signature field"
        );
        assert!(
            result.get("signature_algorithm").is_some(),
            "must have signature_algorithm field"
        );
        let foretis = result.get("foretis").unwrap();
        assert!(foretis.get("chronon_number").is_some());
        assert!(foretis.get("content_hash").is_some());
    }

    #[test]
    fn handle_storage_proof_request_missing_tbid_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"chronon_start": 0, "chronon_end": 10});
        let resp = handle_storage_proof_request(&server, params);
        let err = resp.error.expect("missing tbid must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_storage_proof_request_missing_chronon_start_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"tbid": "abc", "chronon_end": 10});
        let resp = handle_storage_proof_request(&server, params);
        let err = resp.error.expect("missing chronon_start must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_storage_proof_request_no_calendar_store_returns_error() {
        let server = make_server();
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "chronon_start": 0,
            "chronon_end": 10,
        });
        let resp = handle_storage_proof_request(&server, params);
        let err = resp.error.expect("no calendar store must error");
        assert_eq!(err.code, jsonrpc::INTERNAL_ERROR);
        assert!(err.message.contains("calendar store"));
    }

    #[test]
    fn handle_storage_proof_verify_missing_request_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"response": {}});
        let resp = handle_storage_proof_verify(&server, params);
        let err = resp.error.expect("missing request must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_storage_proof_verify_missing_response_returns_error() {
        let server = make_server();
        let params =
            serde_json::json!({"request": {"tbid": "abc", "chronon_start": 0, "chronon_end": 5}});
        let resp = handle_storage_proof_verify(&server, params);
        let err = resp.error.expect("missing response must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_storage_proof_verify_empty_proof_returns_verified_true() {
        let server = make_server();
        let params = serde_json::json!({
            "request": {
                "tbid": sample_tbid_hex(),
                "chronon_start": 0,
                "chronon_end": 5,
            },
            "response": {
                "blocks": [],
                "coverage_ratio": 0.0,
            },
            "known_roots": [],
        });
        let resp = handle_storage_proof_verify(&server, params);
        assert!(
            resp.error.is_none(),
            "empty proof should succeed: {:?}",
            resp.error
        );
        let result = resp.result.unwrap();
        assert_eq!(result.get("verified").and_then(|v| v.as_bool()), Some(true));
    }

    #[test]
    fn handle_storage_proof_verify_invalid_known_root_hex_returns_error() {
        let server = make_server();
        let params = serde_json::json!({
            "request": {
                "tbid": sample_tbid_hex(),
                "chronon_start": 0,
                "chronon_end": 5,
            },
            "response": {
                "blocks": [],
                "coverage_ratio": 0.0,
            },
            "known_roots": ["zzzz"],
        });
        let resp = handle_storage_proof_verify(&server, params);
        let err = resp.error.expect("invalid hex must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_storage_proof_verify_invalid_merkle_root_length_returns_error() {
        let server = make_server();
        let params = serde_json::json!({
            "request": {
                "tbid": sample_tbid_hex(),
                "chronon_start": 0,
                "chronon_end": 5,
            },
            "response": {
                "blocks": [{
                    "block_id": 0,
                    "merkle_root": "abcd",
                    "leaves": [],
                    "siblings": [],
                    "leaf_count": 0,
                    "sibling_count": 0,
                    "n": 0,
                }],
                "coverage_ratio": 0.0,
            },
            "known_roots": [],
        });
        let resp = handle_storage_proof_verify(&server, params);
        let err = resp.error.expect("short merkle_root must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
        assert!(err.message.contains("merkle_root"));
    }

    // ── stamp_my_chronon / stamp_my_chronon_block tests ──────────────────

    /// A server with Communerd whose TBID index binds `sample_tbid_hex()` to a
    /// fresh libp2p PeerId (as a verified DHT registration would). Returns the
    /// server and the origin of that legitimately bound peer.
    fn server_with_bound_requester() -> (TimeFamilyServer, RequestOrigin) {
        let server =
            make_server().with_communerd(foretias_core::config::CommunerdConfig::default());
        let peer = libp2p::PeerId::random();
        server
            .communerd()
            .expect("communerd attached")
            .index_verified_registration_for_test(crate::communerd::PeerRegistrationRecord::new(
                peer.to_string(),
                sample_tbid_hex(),
                "/ip4/127.0.0.1/tcp/1".into(),
                "127.0.0.1:2".into(),
                1_000_000_000,
                0,
                Vec::new(),
            ));
        (server, RequestOrigin::Libp2pPeer(peer))
    }

    fn chronon_params() -> Value {
        serde_json::json!({"requester_tbid": sample_tbid_hex(), "chronon_number": 42})
    }

    fn block_params() -> Value {
        serde_json::json!({"requester_tbid": sample_tbid_hex(), "epoch_number": 3})
    }

    /// Give queued tasks time to reach a worker, then report how many
    /// `DoChrononAttestation` runs finished.
    async fn attestation_runs_after_settle(server: &TimeFamilyServer) -> u64 {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        server.calendar().attestation_stats().attempted
    }

    #[test]
    fn handle_stamp_my_chronon_missing_requester_tbid_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"chronon_number": 1});
        let resp = handle_stamp_my_chronon(&server, params, &RequestOrigin::Http(None));
        let err = resp.error.expect("missing requester_tbid must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_stamp_my_chronon_invalid_hex_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"requester_tbid": "zzzz", "chronon_number": 1});
        let resp = handle_stamp_my_chronon(&server, params, &RequestOrigin::Http(None));
        let err = resp.error.expect("invalid hex must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_stamp_my_chronon_missing_chronon_number_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"requester_tbid": sample_tbid_hex()});
        let resp = handle_stamp_my_chronon(&server, params, &RequestOrigin::Http(None));
        let err = resp.error.expect("missing chronon_number must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_stamp_my_chronon_non_tbid_hex_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"requester_tbid": "abcd", "chronon_number": 1});
        let resp = handle_stamp_my_chronon(&server, params, &RequestOrigin::Http(None));
        let err = resp.error.expect("a 2-byte requester_tbid is not a TBID");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_stamp_my_chronon_queue_not_started_returns_error() {
        let (server, origin) = server_with_bound_requester();
        let resp = handle_stamp_my_chronon(&server, chronon_params(), &origin);
        let err = resp.error.expect("queue not started must error");
        assert_eq!(err.code, jsonrpc::INTERNAL_ERROR);
        assert!(err.message.contains("task queue not started"));
    }

    /// §5.4 step 1: a libp2p peer claiming another family's TBID is refused and
    /// nothing is queued or attested.
    #[tokio::test]
    async fn stamp_my_chronon_rejects_requester_tbid_of_another_peer() {
        let (server, _owner) = server_with_bound_requester();
        server.calendar().start_task_queue();
        let impostor = RequestOrigin::Libp2pPeer(libp2p::PeerId::random());
        let resp = handle_stamp_my_chronon(&server, chronon_params(), &impostor);
        let err = resp.error.expect("impostor must be rejected");
        assert_eq!(err.code, jsonrpc::REQUESTER_NOT_BOUND);
        assert!(
            err.message.contains("different libp2p peer"),
            "{}",
            err.message
        );
        assert_eq!(
            attestation_runs_after_settle(&server).await,
            0,
            "nothing may be attested"
        );
    }

    #[tokio::test]
    async fn stamp_my_chronon_rejects_unregistered_requester_tbid() {
        let (server, origin) = server_with_bound_requester();
        server.calendar().start_task_queue();
        let params = serde_json::json!({"requester_tbid": "cd".repeat(96), "chronon_number": 1});
        let resp = handle_stamp_my_chronon(&server, params, &origin);
        let err = resp.error.expect("unregistered requester must be rejected");
        assert_eq!(err.code, jsonrpc::REQUESTER_NOT_BOUND);
        assert!(
            err.message.contains("no verified DHT registration"),
            "{}",
            err.message
        );
        assert_eq!(attestation_runs_after_settle(&server).await, 0);
    }

    /// PtP Noise and HTTP carry no TBID-bound identity, so they can never
    /// satisfy §5.4 step 1 — even for a TBID that is registered.
    #[tokio::test]
    async fn stamp_my_chronon_rejects_transports_without_authenticated_tbid() {
        let (server, _owner) = server_with_bound_requester();
        server.calendar().start_task_queue();
        for origin in [RequestOrigin::NoisePtp(None), RequestOrigin::Http(None)] {
            let resp = handle_stamp_my_chronon(&server, chronon_params(), &origin);
            let err = resp
                .error
                .expect("unauthenticated transport must be rejected");
            assert_eq!(err.code, jsonrpc::REQUESTER_NOT_BOUND);
            assert!(
                err.message.contains("no authenticated TBID"),
                "{}",
                err.message
            );
        }
        assert_eq!(attestation_runs_after_settle(&server).await, 0);
    }

    /// The legitimate case: the requester's own registered PeerId is queued and
    /// the attestation task runs (it then fails here only because this server
    /// has no network wiring — the run proves the task was enqueued).
    #[tokio::test]
    async fn stamp_my_chronon_queues_attestation_for_bound_requester() {
        let (server, origin) = server_with_bound_requester();
        server.calendar().start_task_queue();
        let resp = handle_stamp_my_chronon(&server, chronon_params(), &origin);
        assert!(
            resp.error.is_none(),
            "bound requester must be accepted: {:?}",
            resp.error
        );
        assert_eq!(resp.result.expect("result")["status"], "queued");
        assert_eq!(attestation_runs_after_settle(&server).await, 1);
    }

    // ── Stream I / B1: only clock chronons drive attestation scheduling ─────
    //
    // Before Stream I a stamp minted its own chronon (R9) and every minted
    // chronon counted toward `every_n_chronons`: a feedback loop that ran a
    // 10-peer swarm at ~35 chronons/s with a 1 s chronon. Under B1
    // (CHRONON_SYNCHRONICITY_SPEC §8.2, human definition 2026-12-28: "Between
    // clock ticks, every single event is signed to that chronon") stamps of an
    // oscillator family never mint chronons at all; these tests pin both.

    /// No eligible target: every due scheduling point is counted as
    /// `no_candidates`, synchronously, with nothing left in flight.
    struct NoAttestationTargets;
    impl crate::calendar::AttestationTargets for NoAttestationTargets {
        fn attestation_candidates(&self) -> Vec<Tbid> {
            Vec::new()
        }
    }

    fn server_attesting_every(every_n_chronons: u64) -> TimeFamilyServer {
        let server = make_server();
        server
            .calendar()
            .enable_mutual_attestation(every_n_chronons, std::sync::Arc::new(NoAttestationTargets));
        server
    }

    /// Scheduling points that came due, whatever happened to them next.
    fn attestation_due_points(server: &TimeFamilyServer) -> u64 {
        let s = server.calendar().attestation_stats();
        s.scheduled + s.skipped_busy + s.no_candidates
    }

    fn clock_chronon(server: &TimeFamilyServer) {
        server
            .chronomatter()
            .daemon_tick()
            .expect("daemon tick succeeds");
    }

    /// The attestation's own local stamp goes through `Chronomatter::stamp`.
    #[test]
    fn local_stamp_minted_chronons_never_schedule_attestation() {
        let server = server_attesting_every(1);
        clock_chronon(&server);
        assert_eq!(attestation_due_points(&server), 1, "genesis clock chronon");
        for i in 0..4 {
            server
                .chronomatter()
                .stamp(
                    format!("attest-{i}").into_bytes(),
                    "chronon-attestation".into(),
                )
                .expect("stamp succeeds");
        }
        assert_eq!(
            server.calendar().latest(),
            Some(1),
            "stamps are signed to the open chronon; they never mint one (B1)"
        );
        assert_eq!(
            attestation_due_points(&server),
            1,
            "a stamp-minted chronon must not schedule an attestation"
        );
    }

    /// A peer's attestation reaches us as a plain `stamp` request.
    #[test]
    fn incoming_remote_stamp_never_schedules_attestation() {
        let server = server_attesting_every(1);
        clock_chronon(&server);
        for i in 0..3 {
            let params = serde_json::json!({"content": hex::encode(format!("remote-{i}"))});
            let resp = handle_stamp(&server, params, &LOCAL);
            assert!(resp.error.is_none(), "stamp must succeed: {:?}", resp.error);
        }
        assert_eq!(server.calendar().latest(), Some(1));
        assert_eq!(
            attestation_due_points(&server),
            1,
            "an incoming stamp request must not schedule an attestation"
        );
    }

    // ── Phase 2: inbound stamp rate limit (spec §8.6, RL-7) ────────────────

    fn remote_origin(last: u8) -> RequestOrigin {
        RequestOrigin::NoisePtp(Some(std::net::IpAddr::from([10, 0, 0, last])))
    }

    fn stamp_from(server: &TimeFamilyServer, i: usize, origin: &RequestOrigin) -> JsonRpcResponse {
        let params = serde_json::json!({"content": hex::encode(format!("rl-{i}"))});
        handle_stamp(server, params, origin)
    }

    /// RL-1/RL-4: a burst beyond the limit is refused with `-32005` and
    /// `retry_after_ms`, `stamps_rate_limited` counts it, and the refused
    /// stamp never reaches Chronomatter.
    #[test]
    fn burst_beyond_limit_is_refused_with_rate_limited() {
        let server = make_server();
        clock_chronon(&server);
        let origin = remote_origin(7);
        let burst = crate::server::rate_limit::DEFAULT_STAMP_BURST as usize;
        for i in 0..burst {
            let resp = stamp_from(&server, i, &origin);
            assert!(
                resp.error.is_none(),
                "stamp {i} within burst: {:?}",
                resp.error
            );
        }
        let stamps_before = server
            .metrics()
            .stamps_total
            .load(std::sync::atomic::Ordering::Relaxed);
        let resp = stamp_from(&server, burst, &origin);
        let err = resp.error.expect("refused");
        assert_eq!(err.code, jsonrpc::RATE_LIMITED);
        assert_eq!(err.code, -32005);
        let retry = err.data.expect("data")["retry_after_ms"]
            .as_u64()
            .expect("retry_after_ms");
        assert!(retry > 0);
        let m = server.metrics();
        assert_eq!(
            m.stamps_rate_limited
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        assert_eq!(
            m.stamps_total.load(std::sync::atomic::Ordering::Relaxed),
            stamps_before,
            "a refused stamp is not stamped"
        );
        assert!(
            stamp_from(&server, burst + 1, &remote_origin(8))
                .error
                .is_none(),
            "another source is unaffected"
        );
    }

    /// RL-5: inbound stamp requests from libp2p peers (including mutual
    /// attestation requests) are limited; Calendar's internal attestation
    /// stamps call Chronomatter directly and are not.
    #[test]
    fn peer_requests_are_limited_but_internal_stamps_are_exempt() {
        let server = make_server();
        clock_chronon(&server);
        let peer = RequestOrigin::Libp2pPeer(libp2p::PeerId::random());
        let burst = crate::server::rate_limit::DEFAULT_STAMP_BURST as usize;
        for i in 0..burst {
            assert!(stamp_from(&server, i, &peer).error.is_none());
        }
        let err = stamp_from(&server, burst, &peer)
            .error
            .expect("peer limited");
        assert_eq!(err.code, jsonrpc::RATE_LIMITED);
        for i in 0..100 {
            server
                .chronomatter()
                .stamp(
                    format!("internal-{i}").into_bytes(),
                    "chronon-attestation".into(),
                )
                .expect("internal stamp is never rate limited");
        }
    }

    /// Q5 default: a serialized family refuses remote stamps, accepts local ones.
    #[test]
    fn serialized_family_refuses_remote_stamps() {
        let server = TimeFamilyServer::new("127.0.0.1:0", 0).expect("serialized server");
        let err = stamp_from(&server, 0, &remote_origin(9))
            .error
            .expect("refused");
        assert_eq!(err.code, jsonrpc::REMOTE_STAMP_REFUSED);
        assert_eq!(server.calendar().latest(), None, "nothing minted");
        assert!(stamp_from(&server, 1, &LOCAL).error.is_none());
        assert_eq!(server.calendar().latest(), Some(1));
    }

    /// RL-2 / RL-7: 1,000 remote stamps from 250 sources within one window grow
    /// a serialized family's chain by at most G + 1.
    #[test]
    fn serialized_family_remote_flood_grows_chain_by_at_most_g_plus_one() {
        let config = crate::server::StampRateLimitConfig {
            serialized_accept_remote: true,
            ..crate::server::StampRateLimitConfig::default()
        };
        let server = TimeFamilyServer::new("127.0.0.1:0", 0)
            .expect("serialized server")
            .with_stamp_rate_limit(config);
        let refused = (0..1_000usize)
            .filter(|i| {
                let origin = remote_origin((i % 250) as u8);
                stamp_from(&server, *i, &origin).error.is_some()
            })
            .count();
        let chain = server.calendar().latest().unwrap_or(0);
        let g = u64::from(config.max_minted_per_window);
        assert!(chain <= g + 1, "chain {chain} must be <= G + 1 = {}", g + 1);
        assert_eq!(refused as u64, 1_000 - chain);
        assert_eq!(
            server
                .metrics()
                .stamps_rate_limited
                .load(std::sync::atomic::Ordering::Relaxed),
            refused as u64
        );
    }

    /// Spec §8.4: tick-rate exhaustion is closed structurally. Remote `stamp`
    /// requests to an oscillator family never change its `tick_count`; every
    /// stamp carries the open chronon's number.
    #[test]
    fn remote_stamps_do_not_change_tick_count_of_oscillator_family() {
        let server = make_server();
        clock_chronon(&server);
        clock_chronon(&server);
        let tick_count = || server.calendar().inner().read().tick_count();
        let before = tick_count();
        for i in 0..50 {
            let params = serde_json::json!({"content": hex::encode(format!("peer-{i}"))});
            let resp = handle_stamp(&server, params, &LOCAL);
            let result = resp.result.expect("stamp succeeds");
            assert_eq!(
                result["foretis"]["chronon_number"], 2,
                "stamp {i} in chronon 2"
            );
        }
        assert_eq!(tick_count(), before);
        assert_eq!(server.chronomatter().current_tick(), 2);
    }

    /// Clock (C) and stamp (S) chronons interleaved: C S S C S C C. Four
    /// clock chronons with `every_n_chronons = 2` are exactly two due points.
    #[test]
    fn every_n_chronons_counts_only_clock_chronons() {
        let server = server_attesting_every(2);
        for step in "CSSCSCC".chars() {
            match step {
                'C' => clock_chronon(&server),
                _ => {
                    let _ = server
                        .chronomatter()
                        .stamp(b"user".to_vec(), "e".into())
                        .expect("stamp succeeds");
                }
            }
        }
        assert_eq!(
            server.calendar().latest(),
            Some(4),
            "four clock chronons only"
        );
        assert_eq!(attestation_due_points(&server), 2);
    }

    #[test]
    fn handle_stamp_my_chronon_block_missing_requester_tbid_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"epoch_number": 3});
        let resp = handle_stamp_my_chronon_block(&server, params, &RequestOrigin::Http(None));
        let err = resp.error.expect("missing requester_tbid must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_stamp_my_chronon_block_invalid_hex_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"requester_tbid": "zzzz", "epoch_number": 3});
        let resp = handle_stamp_my_chronon_block(&server, params, &RequestOrigin::Http(None));
        let err = resp.error.expect("invalid hex must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_stamp_my_chronon_block_missing_epoch_number_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"requester_tbid": sample_tbid_hex()});
        let resp = handle_stamp_my_chronon_block(&server, params, &RequestOrigin::Http(None));
        let err = resp.error.expect("missing epoch_number must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_stamp_my_chronon_block_queue_not_started_returns_error() {
        let (server, origin) = server_with_bound_requester();
        let resp = handle_stamp_my_chronon_block(&server, block_params(), &origin);
        let err = resp.error.expect("queue not started must error");
        assert_eq!(err.code, jsonrpc::INTERNAL_ERROR);
        assert!(err.message.contains("task queue not started"));
    }

    #[tokio::test]
    async fn stamp_my_chronon_block_rejects_unbound_requesters() {
        let (server, _owner) = server_with_bound_requester();
        server.calendar().start_task_queue();
        for origin in [
            RequestOrigin::Libp2pPeer(libp2p::PeerId::random()),
            RequestOrigin::NoisePtp(None),
            RequestOrigin::Http(None),
        ] {
            let resp = handle_stamp_my_chronon_block(&server, block_params(), &origin);
            let err = resp.error.expect("unbound requester must be rejected");
            assert_eq!(err.code, jsonrpc::REQUESTER_NOT_BOUND, "{origin:?}");
        }
    }

    #[tokio::test]
    async fn stamp_my_chronon_block_queues_for_bound_requester() {
        let (server, origin) = server_with_bound_requester();
        server.calendar().start_task_queue();
        let resp = handle_stamp_my_chronon_block(&server, block_params(), &origin);
        assert!(
            resp.error.is_none(),
            "bound requester must be accepted: {:?}",
            resp.error
        );
        assert_eq!(resp.result.expect("result")["status"], "queued");
    }

    // ── get_chronon tests ───────────────────────────────────────────────────

    #[test]
    fn handle_get_chronon_missing_tbid_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"chronon_number": 1});
        let resp = handle_get_chronon(&server, params);
        let err = resp.error.expect("missing tbid must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_get_chronon_missing_chronon_number_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"tbid": "abc"});
        let resp = handle_get_chronon(&server, params);
        let err = resp.error.expect("missing chronon_number must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_get_chronon_no_calendar_store_returns_error() {
        let server = make_server();
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "chronon_number": 0,
        });
        let resp = handle_get_chronon(&server, params);
        let err = resp.error.expect("no calendar store must error");
        assert_eq!(err.code, jsonrpc::INTERNAL_ERROR);
        assert!(err.message.contains("calendar store"));
    }

    // ── get_chronon_chain tests ─────────────────────────────────────────────

    #[test]
    fn handle_get_chronon_chain_missing_tbid_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"chronon_start": 0, "chronon_end": 5});
        let resp = handle_get_chronon_chain(&server, params);
        let err = resp.error.expect("missing tbid must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_get_chronon_chain_missing_chronon_start_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"tbid": "abc", "chronon_end": 5});
        let resp = handle_get_chronon_chain(&server, params);
        let err = resp.error.expect("missing chronon_start must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_get_chronon_chain_missing_chronon_end_returns_error() {
        let server = make_server();
        let params = serde_json::json!({"tbid": "abc", "chronon_start": 0});
        let resp = handle_get_chronon_chain(&server, params);
        let err = resp.error.expect("missing chronon_end must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[test]
    fn handle_get_chronon_chain_no_calendar_store_returns_error() {
        let server = make_server();
        let params = serde_json::json!({
            "tbid": sample_tbid_hex(),
            "chronon_start": 0,
            "chronon_end": 5,
        });
        let resp = handle_get_chronon_chain(&server, params);
        let err = resp.error.expect("no calendar store must error");
        assert_eq!(err.code, jsonrpc::INTERNAL_ERROR);
        assert!(err.message.contains("calendar store"));
    }

    // ── Verify path (Local Swarm Enablement, Stream B) ───────────────────

    /// Stamp `content` on `issuer` and return complete `verify` params for it.
    fn verify_params_for(issuer: &TimeFamilyServer, content: &[u8]) -> Value {
        let stamped = handle_stamp(
            issuer,
            serde_json::json!({"content": hex::encode(content), "echo": "vp"}),
            &LOCAL,
        )
        .result
        .expect("stamp must succeed");
        let mut params = stamped;
        params["content"] = Value::from(hex::encode(content));
        params
    }

    #[tokio::test]
    async fn handle_verify_foreign_tbid_without_cross_node_is_false_with_note() {
        let issuer = make_server();
        let verifier = make_server();
        let params = verify_params_for(&issuer, b"foreign");
        let result = handle_verify(&verifier, params)
            .await
            .result
            .expect("must answer");
        assert_eq!(result["valid"], Value::Bool(false));
        assert_eq!(result["method"], "local");
        assert!(
            result["note"]
                .as_str()
                .is_some_and(|n| n.contains("cross_node")),
            "note must explain why: {result}"
        );
    }

    #[tokio::test]
    async fn handle_verify_foreign_tbid_cross_node_without_p2p_is_error_not_false() {
        let issuer = make_server();
        let verifier = make_server();
        let mut params = verify_params_for(&issuer, b"foreign");
        params["cross_node"] = Value::Bool(true);
        let resp = handle_verify(&verifier, params).await;
        assert!(resp.result.is_none(), "must not report a verdict");
        let err = resp.error.expect("unreachable owner must be an error");
        assert_eq!(err.code, jsonrpc::INTERNAL_ERROR);
        assert!(err.message.contains("P2P not enabled"), "{}", err.message);
    }

    #[tokio::test]
    async fn handle_verify_own_tbid_with_cross_node_still_verifies_locally() {
        let server = make_server();
        let mut params = verify_params_for(&server, b"own");
        params["cross_node"] = Value::Bool(true);
        let result = handle_verify(&server, params)
            .await
            .result
            .expect("must answer");
        assert_eq!(result["valid"], Value::Bool(true));
        assert_eq!(result["method"], "local");
    }

    #[tokio::test]
    async fn handle_verify_invalid_signature_hex_returns_invalid_params() {
        let server = make_server();
        let mut params = verify_params_for(&server, b"sig");
        params["signature"] = Value::from("zz-not-hex");
        let err = handle_verify(&server, params)
            .await
            .error
            .expect("bad signature hex must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_own_tbid_serves_local_records() {
        let server = make_server();
        handle_stamp(
            &server,
            serde_json::json!({"content": hex::encode(b"x")}),
            &LOCAL,
        );
        let params = serde_json::json!({
            "cal_chronon_start": 1,
            "count": 1,
            "tbid": server.tbid().to_hex(),
        });
        let result = handle_get_calendar_slice(&server, params)
            .await
            .result
            .expect("own TBID slice must succeed");
        let records: Vec<ChrononRecord> = serde_json::from_value(result).expect("records");
        assert_eq!(records.len(), 1);
        assert_eq!(*records[0].tbid(), server.tbid());
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_foreign_tbid_without_p2p_is_error() {
        let server = make_server();
        handle_stamp(
            &server,
            serde_json::json!({"content": hex::encode(b"x")}),
            &LOCAL,
        );
        let foreign = make_server();
        let params = serde_json::json!({
            "cal_chronon_start": 1,
            "count": 1,
            "tbid": foreign.tbid().to_hex(),
        });
        let resp = handle_get_calendar_slice(&server, params).await;
        assert!(resp.result.is_none(), "must never serve its own records");
        let err = resp.error.expect("foreign TBID without P2P must error");
        assert!(
            err.message.contains("not held by this server"),
            "{}",
            err.message
        );
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_invalid_tbid_returns_invalid_params() {
        let server = make_server();
        let params = serde_json::json!({"cal_chronon_start": 1, "count": 1, "tbid": "nothex"});
        let err = handle_get_calendar_slice(&server, params)
            .await
            .error
            .expect("bad tbid must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[tokio::test]
    async fn handle_status_reports_identity_tick_and_peers() {
        let server = make_server();
        let result = handle_status(&server, serde_json::json!({}))
            .await
            .result
            .expect("status must succeed");
        assert_eq!(result["tbid"], Value::from(server.tbid().to_hex()));
        assert_eq!(result["peer_count"], Value::from(0));
        assert_eq!(result["p2p_enabled"], Value::Bool(false));
        assert_eq!(result["discovered_tbids"], serde_json::json!([]));
        assert!(result["tick_count"].is_u64());
    }

    #[tokio::test]
    async fn handle_status_with_communerd_reports_empty_discovery() {
        let server = make_server().with_communerd(Default::default());
        let result = handle_status(&server, serde_json::json!({}))
            .await
            .result
            .expect("status must succeed");
        assert_eq!(result["p2p_enabled"], Value::Bool(true));
        assert_eq!(result["discovered_tbids"], serde_json::json!([]));
    }

    #[test]
    fn status_discovered_tbids_sorted_deduped_without_own() {
        let own = Tbid::from_raw([0x11; 96]);
        let a = Tbid::from_raw([0x22; 96]);
        let b = Tbid::from_raw([0x33; 96]);
        let listed = status_discovered_tbids(vec![b, own, a, b], &own);
        assert_eq!(listed, vec![a.to_hex(), b.to_hex()]);
    }

    #[test]
    fn cross_node_verdict_only_signature_failure_is_false() {
        assert!(matches!(
            CrossNodeVerdict::from_gate(Err(CleanAuthError::InvalidSignature)),
            Ok(CrossNodeVerdict::Invalid(_))
        ));
        assert!(CrossNodeVerdict::from_gate(Err(CleanAuthError::ChainBreak)).is_err());
        assert!(CrossNodeVerdict::from_gate(Err(CleanAuthError::NotYetImplemented)).is_err());
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_latest_with_own_tbid_is_served_locally() {
        let server = make_server();
        for i in 0..3u8 {
            handle_stamp(
                &server,
                serde_json::json!({"content": hex::encode([i])}),
                &LOCAL,
            );
        }
        let newest = server.current_tick();
        let params =
            serde_json::json!({"latest": true, "count": 1, "tbid": server.tbid().to_hex()});
        let result = handle_get_calendar_slice(&server, params)
            .await
            .result
            .expect("latest for own TBID must succeed");
        let records: Vec<ChrononRecord> = serde_json::from_value(result).expect("records");
        let chronons: Vec<u64> = records.iter().map(|r| *r.chronon_number()).collect();
        assert_eq!(chronons, vec![newest]);
        assert_eq!(*records[0].tbid(), server.tbid());
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_latest_for_foreign_tbid_is_refused() {
        let server = make_server();
        let foreign = Tbid::from_raw([0x5a; 96]).to_hex();
        let params = serde_json::json!({"latest": true, "count": 1, "tbid": foreign});
        let err = handle_get_calendar_slice(&server, params)
            .await
            .error
            .expect("latest for a foreign TBID must be refused");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_latest_returns_newest_records() {
        let server = make_server();
        for i in 0..4u8 {
            // Grows the chain by one clock chronon per stamp: under B1 stamps
            // alone never add records (CHRONON_SYNCHRONICITY_SPEC §8.2).
            server.chronomatter().daemon_tick().expect("tick");
            handle_stamp(
                &server,
                serde_json::json!({"content": hex::encode([i])}),
                &LOCAL,
            );
        }
        let newest = server.current_tick();
        let params = serde_json::json!({"latest": true, "count": 2});
        let result = handle_get_calendar_slice(&server, params)
            .await
            .result
            .expect("latest slice must succeed");
        let records: Vec<ChrononRecord> = serde_json::from_value(result).expect("records");
        let chronons: Vec<u64> = records.iter().map(|r| *r.chronon_number()).collect();
        assert_eq!(chronons, vec![newest - 1, newest]);
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_latest_on_empty_calendar_is_empty() {
        let server = make_server();
        let params = serde_json::json!({"latest": true, "count": 1});
        let result = handle_get_calendar_slice(&server, params)
            .await
            .result
            .expect("must answer");
        assert_eq!(result, serde_json::json!([]));
    }

    #[tokio::test]
    async fn handle_get_calendar_slice_latest_must_be_bool() {
        let server = make_server();
        let params = serde_json::json!({"latest": "yes", "count": 1});
        let err = handle_get_calendar_slice(&server, params)
            .await
            .error
            .expect("non-bool latest must error");
        assert_eq!(err.code, jsonrpc::INVALID_PARAMS);
    }
}
