use async_trait::async_trait;
use std::sync::Arc;
use zeroize::Zeroizing;

use axum::extract::{ConnectInfo, State};
use axum::routing::post;
use axum::Json;
use tokio::net::TcpListener;

use foretias_core::chronomatter::Chronomatter;
use foretias_core::config::CommunerdConfig;
use foretias_core::core::identity::generate_ed25519_keypair;
use foretias_core::crypto_server::{self, ForetiasCurve};
use foretias_core::error::NodeError;
use foretias_core::foretias::callbacks::{MutualAttestObserver, TickObserver};
use foretias_core::foretias::{
    types::{Tbid, TickNumber},
    ChrononRecord,
};
use foretias_core::noise;

use self::jsonrpc::JsonRpcResponse;
use super::calendar::{Calendar, MirrorStore};
use super::calendar_store::encrypted_jsonl::EncryptedJsonlCalendarStore;
use super::calendar_store::CalendarStore;
use super::communerd::p2p::swarm::CommunerdRpcHandler;
use super::communerd::transport::TransportError;
use super::communerd::Communerd;
use super::metrics::{MetricField, NodeMetrics};

struct NoOpObserver;
impl TickObserver for NoOpObserver {
    fn on_tick_advance(
        &self,
        _chronon_number: TickNumber,
        _public_key: &[u8],
        _tick_record: &ChrononRecord,
    ) {
    }
}

pub mod config;
pub mod handlers;
pub mod jsonrpc;
pub mod rate_limit;
pub mod request_origin;

pub use config::ForetiasServerConfig;
pub use rate_limit::{StampRateLimitConfig, StampRateLimiter};
pub use request_origin::{RequestOrigin, RequesterBindingError};

/// Maximum number of foreign TBIDs this node mirrors.
const MAX_MIRRORED_TBIDS: usize = 64;

/// Directory for this node's MirrorStore (R6: per-peer, never shared).
///
/// With a persist directory the mirrors live beside the calendar under
/// `<persist>/mirrors`; otherwise a per-TBID directory under the system temp
/// dir keeps several local peers from colliding on one host.
fn mirror_store_dir(persist_dir: Option<&std::path::Path>, tbid: &Tbid) -> std::path::PathBuf {
    match persist_dir {
        Some(dir) => dir.join("mirrors"),
        None => {
            let hex = tbid.to_hex();
            let prefix = hex.get(..32).unwrap_or(&hex);
            std::env::temp_dir().join(format!("foretias-mirrors-{prefix}"))
        }
    }
}

pub struct TimeFamilyServer {
    chronomatter: Arc<Chronomatter>,
    calendar: Arc<Calendar>,
    mirror_store: MirrorStore,
    calendar_store: Option<CalendarStore>,
    communerd: Option<Arc<Communerd>>,
    listen_addr: String,
    persist_path: Option<std::path::PathBuf>,
    metrics: Arc<NodeMetrics>,
    noise_static_priv: Zeroizing<[u8; 32]>,
    noise_static_pub: [u8; 32],
    /// Inbound stamp rate limit (spec §8.6), checked before Chronomatter.
    stamp_limiter: StampRateLimiter,
}

/// Limiter with default limits for a family whose chronons advance by `cm`'s source.
fn default_stamp_limiter(cm: &Chronomatter) -> StampRateLimiter {
    StampRateLimiter::new(
        StampRateLimitConfig::default(),
        cm.source(),
        cm.chronon_ns(),
        Arc::new(foretias_core::clock::SystemClock),
    )
}

impl TimeFamilyServer {
    #[must_use = "server creation may fail (e.g. crypto initialization); the error must be handled"]
    pub fn new(listen_addr: &str, chronon_ns: u64) -> Result<Self, NodeError> {
        Self::new_with_config(listen_addr, chronon_ns, None, None)
    }

    pub fn new_with_persist(
        listen_addr: &str,
        chronon_ns: u64,
        persist_path: Option<std::path::PathBuf>,
    ) -> Result<Self, NodeError> {
        Self::new_with_config(listen_addr, chronon_ns, persist_path, None)
    }

    fn new_with_config(
        listen_addr: &str,
        chronon_ns: u64,
        persist_path: Option<std::path::PathBuf>,
        config: Option<CommunerdConfig>,
    ) -> Result<Self, NodeError> {
        let metrics = Arc::new(NodeMetrics::new());
        let calendar = Arc::new(Calendar::new(Tbid::default(), ""));
        let crypto: Arc<dyn crypto_server::CryptoServer> =
            Arc::from(crypto_server::new_software(ForetiasCurve::Ed25519)?);
        let mut cm = Chronomatter::new(
            chronon_ns,
            Arc::clone(&calendar) as Arc<dyn TickObserver>,
            crypto.clone(),
        )?;
        cm.set_mutual_attest_observer(Arc::clone(&metrics) as Arc<dyn MutualAttestObserver>);
        let (tbid, tbn) = (cm.tbid(), cm.tbn().to_string());
        let binding = calendar.inner();
        let mut cal_inner = binding.write();
        cal_inner.set_tbid(tbid);
        cal_inner.set_tbn(&tbn);
        let communerd = config.map(|c| {
            let com = Arc::new(Communerd::new(c));
            com.set_calendar(Arc::clone(&calendar));
            com
        });
        let (pub_key, mut priv_key) = generate_ed25519_keypair()?;
        let noise_static_priv = Zeroizing::new(priv_key.bytes);
        priv_key.bytes.fill(0);

        let calendar_store = persist_path.as_ref().map(|p| {
            let store_path = p.join("calendar_store.jsonl");
            let encrypted = EncryptedJsonlCalendarStore::new(store_path, crypto.clone());
            CalendarStore::new(Arc::new(encrypted))
        });

        let mirror_dir = mirror_store_dir(persist_path.as_deref(), &tbid);

        let stamp_limiter = default_stamp_limiter(&cm);
        Ok(Self {
            chronomatter: Arc::new(cm),
            calendar,
            mirror_store: MirrorStore::new(mirror_dir, MAX_MIRRORED_TBIDS),
            calendar_store,
            communerd,
            listen_addr: listen_addr.to_string(),
            persist_path,
            metrics,
            noise_static_priv,
            noise_static_pub: pub_key.bytes,
            stamp_limiter,
        })
    }

    #[must_use = "loading server from persisted calendar may fail; the error must be handled"]
    pub fn from_calendar(path: &str, listen_addr: &str) -> Result<Self, NodeError> {
        use foretias_core::crypto_server;
        use std::sync::Arc as StdArc;
        // Dormant `--persist-path` names the saved calendar FILE (AGENTS.md §6),
        // unlike a live server's persist directory.
        if std::path::Path::new(path).is_dir() {
            return Err(NodeError::InvalidInput(format!(
                "dormant mode needs the saved calendar FILE (e.g. <dir>/<TBID_HEX>.json), \
                 but {path} is a directory"
            )));
        }
        let crypto: StdArc<dyn crypto_server::CryptoServer> = StdArc::from(
            crypto_server::new_software(crypto_server::ForetiasCurve::Ed25519)?,
        );
        let mut cm = Chronomatter::from_calendar(path, crypto.clone(), Arc::new(NoOpObserver))?;
        let metrics = Arc::new(NodeMetrics::new());
        cm.set_mutual_attest_observer(Arc::clone(&metrics) as Arc<dyn MutualAttestObserver>);
        let calendar = Arc::new(Calendar::from_persisted(path)?);
        let (pub_key, mut priv_key) = generate_ed25519_keypair()?;
        let noise_static_priv = Zeroizing::new(priv_key.bytes);
        priv_key.bytes.fill(0);

        // `path` names the persisted calendar file; the calendar store and the
        // mirrors live beside it, as they do under a live server's persist dir.
        let persist_dir = std::path::Path::new(path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty());
        let calendar_store = {
            let store_path = persist_dir
                .unwrap_or_else(|| std::path::Path::new("."))
                .join("calendar_store.jsonl");
            let encrypted = EncryptedJsonlCalendarStore::new(store_path, crypto.clone());
            CalendarStore::new(Arc::new(encrypted))
        };
        let mirror_dir = mirror_store_dir(persist_dir, &cm.tbid());

        let stamp_limiter = default_stamp_limiter(&cm);
        Ok(Self {
            chronomatter: Arc::new(cm),
            calendar,
            mirror_store: MirrorStore::new(mirror_dir, MAX_MIRRORED_TBIDS),
            calendar_store: Some(calendar_store),
            communerd: None,
            listen_addr: listen_addr.to_string(),
            persist_path: None,
            metrics,
            noise_static_priv,
            noise_static_pub: pub_key.bytes,
            stamp_limiter,
        })
    }

    /// Replace the inbound stamp limits (`--stamp-rate`, `--stamp-burst`, …).
    #[must_use]
    pub fn with_stamp_rate_limit(mut self, config: StampRateLimitConfig) -> Self {
        self.stamp_limiter = StampRateLimiter::new(
            config,
            self.chronomatter.source(),
            self.chronomatter.chronon_ns(),
            Arc::new(foretias_core::clock::SystemClock),
        );
        self
    }

    /// The inbound stamp limiter (RL-1..RL-6).
    pub fn stamp_limiter(&self) -> &StampRateLimiter {
        &self.stamp_limiter
    }

    pub fn with_communerd(mut self, config: CommunerdConfig) -> Self {
        let com = Arc::new(Communerd::new(config));
        com.set_calendar(Arc::clone(&self.calendar));
        self.communerd = Some(com);
        self
    }

    #[must_use = "creating server from config may fail; the error must be handled"]
    pub fn with_config(config: ForetiasServerConfig) -> Result<Self, NodeError> {
        let mut server = Self::new_with_config(
            &config.listen_addr,
            config.chronon_ns(),
            config.persist_path().map(|p| p.to_path_buf()),
            None,
        )?;
        let com = Arc::new(Communerd::new(CommunerdConfig {
            mutual_attest: foretias_core::config::MutualAttestConfig {
                peers: config.p2p.ptp.peers.clone(),
                every_n_chronons: 1,
                request_timeout_secs: config.p2p.ptp.timeout_secs,
            },
            ..Default::default()
        }));
        com.set_calendar(Arc::clone(&server.calendar));
        server.communerd = Some(com);
        Ok(server)
    }

    pub fn tbid(&self) -> Tbid {
        self.chronomatter.tbid()
    }

    /// Sign a message with this server's TBID secret key (Ed25519 + SLH-DSA).
    /// Returns the combined 49920-byte signature for use in channel-binding and
    /// authenticated-ping handlers.
    /// // SIGN(local-tbid, fast-key+slow-key)
    pub fn sign_tbid_message(
        &self,
        msg: &[u8],
    ) -> Result<foretias_core::foretias::types::SignatureBytes, foretias_core::error::NodeError>
    {
        self.chronomatter.sign_tbid_message(msg)
    }

    pub fn tbn(&self) -> &str {
        self.chronomatter.tbn()
    }

    pub fn is_dormant(&self) -> bool {
        self.chronomatter.is_dormant()
    }

    pub fn chronomatter(&self) -> &Arc<Chronomatter> {
        &self.chronomatter
    }

    pub fn calendar(&self) -> &Calendar {
        &self.calendar
    }

    pub fn mirror_store(&self) -> &MirrorStore {
        &self.mirror_store
    }

    pub fn calendar_store(&self) -> Option<&CalendarStore> {
        self.calendar_store.as_ref()
    }

    pub fn communerd(&self) -> Option<&Arc<Communerd>> {
        self.communerd.as_ref()
    }

    pub fn metrics(&self) -> &Arc<NodeMetrics> {
        &self.metrics
    }

    pub fn noise_static_pub(&self) -> [u8; 32] {
        self.noise_static_pub
    }

    pub fn current_tick(&self) -> u64 {
        self.chronomatter.current_tick()
    }

    pub fn integrity_check(
        &self,
        start: Option<u64>,
        end: Option<u64>,
    ) -> Result<Vec<bool>, NodeError> {
        self.chronomatter
            .integrity_check(&*self.calendar, start, end)
    }

    #[must_use = "saving the calendar may fail (e.g. I/O error); the error must be handled"]
    pub fn save(&self) -> Result<(), NodeError> {
        if let Some(ref p) = self.persist_path {
            let json_path = p.join(format!("{}.json", self.tbid().to_hex()));
            std::fs::create_dir_all(p)?;
            self.calendar
                .save(json_path.to_str().ok_or(NodeError::Internal(
                    "persist path contains invalid UTF-8".into(),
                ))?)?;
            self.metrics.inc(MetricField::CalendarFlushCount);
        }
        Ok(())
    }

    #[must_use = "daemon tick may fail (e.g. keypair generation, signing); the error must be handled"]
    pub fn daemon_tick(&self) -> Result<(), NodeError> {
        self.chronomatter.daemon_tick()
    }

    pub fn start_daemon_arc(self: &Arc<Self>) {
        self.chronomatter.start_daemon();
        if let Some(ref communerd) = self.communerd {
            // Phase 12.2: liveness now handled by Communerdette L1/L2/L3 tasks
            // spawned per-TBID when channels are established. start_liveness_pings removed.
            // Group 4b: wire the Calendar's task queue to use Communerd as
            // its MirrorDispatcher. Idempotent — starting twice replaces
            // the existing pool but keeps the channel open.
            if !self.calendar.task_queue_started() {
                let dispatcher: Arc<dyn crate::calendar::MirrorDispatcher> =
                    Arc::clone(communerd) as Arc<dyn crate::calendar::MirrorDispatcher>;
                // R4: attestation handlers need Communerd (for per-TBID
                // CommunerdetteLines only) and Chronomatter (internal stamp).
                let handles = crate::calendar::AttestationHandles {
                    communerd: Arc::clone(communerd),
                    chronomatter: Arc::clone(&self.chronomatter),
                };
                let _state = self
                    .calendar
                    .start_task_queue_with_handles(dispatcher, Some(handles));
                let every_n = communerd.config().mutual_attest.every_n_chronons;
                let targets: Arc<dyn crate::calendar::AttestationTargets> =
                    Arc::clone(communerd) as Arc<dyn crate::calendar::AttestationTargets>;
                self.calendar.enable_mutual_attestation(every_n, targets);
                tracing::info!(
                    component = "server",
                    every_n_chronons = every_n,
                    "calendar task queue wired with Communerd (mirror dispatcher + attestation)"
                );
            }
        }
    }

    pub fn stop_daemon_arc(&self) {
        self.chronomatter.stop_daemon();
    }

    #[must_use = "starting the server may fail (e.g. bind error); the error must be handled"]
    pub fn start(self: Arc<Self>) -> Result<tokio::task::JoinHandle<()>, NodeError> {
        Self::start_tcp(self)
    }

    #[must_use = "starting the TCP server may fail (e.g. bind error); the error must be handled"]
    pub fn start_tcp(self: Arc<Self>) -> Result<tokio::task::JoinHandle<()>, NodeError> {
        let addr = self.listen_addr.clone();

        Ok(tokio::spawn(async move {
            let listener = match TcpListener::bind(&addr).await {
                Ok(l) => l,
                Err(e) => {
                    tracing::error!("failed to bind to {}: {}", addr, e);
                    return;
                }
            };
            tracing::info!("TimeFamilyServer TCP listening on {}", addr);
            loop {
                match listener.accept().await {
                    Ok((stream, _addr)) => {
                        let server = Arc::clone(&self);
                        // INVARIANT: NoiseSession is !Send (mutable nonce counters).
                        // Each connection gets a dedicated blocking thread with its own
                        // current_thread runtime — the session never crosses thread boundaries.
                        tokio::task::spawn_blocking(move || {
                            let rt = tokio::runtime::Builder::new_current_thread()
                                .enable_io()
                                .enable_time()
                                .build()
                                .expect("current_thread runtime");
                            // Clean client disconnects return Ok; anything
                            // else is a per-connection fault, not a server
                            // fault, so it is a WARN (R6).
                            if let Err(e) = rt.block_on(handle_connection(server, stream)) {
                                tracing::warn!("connection error: {}", e);
                            }
                        });
                    }
                    Err(e) => {
                        tracing::error!("accept error: {}", e);
                    }
                }
            }
        }))
    }

    pub fn start_http(
        self: Arc<Self>,
        http_addr: &str,
    ) -> Result<tokio::task::JoinHandle<()>, NodeError> {
        let http_addr = http_addr.to_string();
        let app = axum::Router::new()
            .route("/jsonrpc", post(jsonrpc_handler))
            .with_state(Arc::clone(&self));

        Ok(tokio::spawn(async move {
            let listener = match tokio::net::TcpListener::bind(&http_addr).await {
                Ok(l) => l,
                Err(e) => {
                    tracing::error!("failed to bind HTTP to {}: {}", http_addr, e);
                    return;
                }
            };
            tracing::info!("TimeFamilyServer HTTP listening on {}", http_addr);
            let service = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
            if let Err(e) = axum::serve(listener, service).await {
                tracing::error!("HTTP server error: {}", e);
            }
        }))
    }
}

#[async_trait]
impl CommunerdRpcHandler for TimeFamilyServer {
    async fn handle(
        &self,
        peer: libp2p::PeerId,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, TransportError> {
        let mut jsonrpc_request_envelope = serde_json::Map::new();
        jsonrpc_request_envelope.insert("jsonrpc".into(), serde_json::Value::String("2.0".into()));
        jsonrpc_request_envelope.insert(
            "method".into(),
            serde_json::Value::String(method.to_string()),
        );
        jsonrpc_request_envelope.insert("params".into(), params);
        let req_val = serde_json::Value::Object(jsonrpc_request_envelope);

        match process_request_from_value(self, req_val, RequestOrigin::Libp2pPeer(peer)).await {
            Ok(resp) => {
                Ok(serde_json::to_value(&resp)
                    .map_err(|e| TransportError::Decode(e.to_string()))?)
            }
            Err(e) => Err(TransportError::Rpc {
                code: jsonrpc::INTERNAL_ERROR,
                message: e.to_string(),
            }),
        }
    }
}

async fn jsonrpc_handler(
    State(server): State<Arc<TimeFamilyServer>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    Json(req): Json<serde_json::Value>,
) -> Json<serde_json::Value> {
    let resp = process_request_from_value(&server, req, RequestOrigin::Http(Some(peer.ip())))
        .await
        .unwrap_or_else(|e| {
            jsonrpc::JsonRpcResponse::error(None, jsonrpc::INTERNAL_ERROR, e.to_string())
        });
    Json(serde_json::to_value(resp).unwrap_or(serde_json::Value::Null))
}

/// Maximum plaintext size for an incoming JSON-RPC request line. Sized to
/// admit Group 4b mirror-dump chunks (a small batch of ChrononRecords with
/// real ForetisRecord signatures) while still bounded against memory exhaustion.
/// 8 MiB lets a 64-record chunk with PQC-sized signatures fit comfortably.
const MAX_REQUEST_LINE_BYTES: usize = 8 * 1024 * 1024;

async fn handle_connection(
    server: Arc<TimeFamilyServer>,
    stream: tokio::net::TcpStream,
) -> Result<(), NodeError> {
    let static_priv = &*server.noise_static_priv;

    let (mut session, stream) = match noise::noise_handshake(stream, static_priv, None, false).await
    {
        Ok(res) => res,
        Err(e) => {
            tracing::warn!(component = "server", tbid = %server.tbid().to_hex(), "noise handshake failed: {}", e);
            return Err(NodeError::Internal("noise handshake failed".into()));
        }
    };
    let peer_ip = stream.peer_addr().ok().map(|a| a.ip());
    let peer_addr = stream.peer_addr().ok().map(|a| a.to_string());
    tracing::info!(component = "server", tbid = %server.tbid().to_hex(), peer = %peer_addr.as_deref().unwrap_or("unknown"), "noise handshake: success");

    let (reader, writer) = stream.into_split();
    let mut reader = tokio::io::BufReader::new(reader);
    let mut writer = writer;

    loop {
        let ciphertext = match read_length_prefixed(&mut reader).await {
            Ok(Frame::Message(ct)) => ct,
            Ok(Frame::Closed) => {
                tracing::debug!(component = "server", peer = %peer_addr.as_deref().unwrap_or("unknown"), "client disconnected");
                return Ok(());
            }
            Err(e) => {
                tracing::warn!("read error: {}", e);
                return Err(e);
            }
        };

        let plaintext = match session.recv(&ciphertext) {
            Ok(pt) => pt,
            Err(e) => {
                tracing::warn!("noise decrypt failed: {}", e);
                break;
            }
        };

        let line = match String::from_utf8(plaintext) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("invalid UTF-8 in decrypted message: {}", e);
                break;
            }
        };

        if line.len() > MAX_REQUEST_LINE_BYTES {
            tracing::warn!(
                "request line exceeds {} bytes, dropping connection",
                MAX_REQUEST_LINE_BYTES
            );
            break;
        }

        let response = match process_request(&server, &line, RequestOrigin::NoisePtp(peer_ip)).await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("request processing error: {}", e);
                jsonrpc::JsonRpcResponse::error(None, jsonrpc::INTERNAL_ERROR, e.to_string())
            }
        };

        let response_line = serde_json::to_string(&response)?;
        let ciphertext = match session.send(response_line.as_bytes()) {
            Ok(ct) => ct,
            Err(e) => {
                tracing::warn!("noise encrypt failed: {}", e);
                break;
            }
        };

        write_length_prefixed(&mut writer, &ciphertext).await?;
    }

    Ok(())
}

/// One read from a length-prefixed connection.
#[derive(Debug, PartialEq, Eq)]
enum Frame {
    /// A complete frame body.
    Message(Vec<u8>),
    /// The peer closed the connection at (or inside) the length prefix —
    /// a normal client disconnect, not an error.
    Closed,
}

async fn read_length_prefixed<R>(reader: &mut R) -> Result<Frame, NodeError>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut len_buf = [0u8; 4];
    match tokio::io::AsyncReadExt::read_exact(reader, &mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(Frame::Closed),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_REQUEST_LINE_BYTES + 65535 {
        return Err(NodeError::Internal("oversized message".into()));
    }
    let mut buf = vec![0u8; len];
    tokio::io::AsyncReadExt::read_exact(reader, &mut buf).await?;
    Ok(Frame::Message(buf))
}

async fn write_length_prefixed(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    data: &[u8],
) -> Result<(), NodeError> {
    let len = (data.len() as u32).to_le_bytes();
    tokio::io::AsyncWriteExt::write_all(writer, &len).await?;
    tokio::io::AsyncWriteExt::write_all(writer, data).await?;
    tokio::io::AsyncWriteExt::flush(writer).await?;
    Ok(())
}

/// Dispatch one JSON-RPC request to its handler.
///
/// Async because handlers that consult Communerd must `.await` it: every caller
/// (Noise TCP per-connection runtime, libp2p inbound, axum) already runs inside a
/// tokio runtime, where `Handle::current().block_on(..)` panics.
///
/// `origin` is what the transport authenticated about the sender; handlers that
/// act on behalf of a claimed TBID check it (`RequestOrigin::bind_requester`).
pub(crate) async fn process_request_from_value(
    server: &TimeFamilyServer,
    req: serde_json::Value,
    origin: RequestOrigin,
) -> Result<JsonRpcResponse, NodeError> {
    let jsonrpc = req
        .get("jsonrpc")
        .and_then(|v| v.as_str())
        .ok_or_else(|| NodeError::Internal("missing jsonrpc field".into()))?;
    if jsonrpc != "2.0" {
        return Ok(jsonrpc::JsonRpcResponse::error(
            req.get("id").cloned(),
            jsonrpc::INVALID_REQUEST,
            "invalid jsonrpc version",
        ));
    }

    let id = req.get("id");
    let method = req
        .get("method")
        .and_then(|v| v.as_str())
        .ok_or_else(|| NodeError::Internal("missing method field".into()))?;
    let params = req
        .get("params")
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    match method {
        "ping" => Ok(handlers::handle_ping(server, params)),
        "channel_bind_challenge" => Ok(handlers::handle_channel_bind_challenge(server, params)),
        "authenticated_ping" => Ok(handlers::handle_authenticated_ping(server, params)),
        "stamp" => Ok(handlers::handle_stamp(server, params, &origin)),
        "route_stamp" => Ok(handlers::handle_route_stamp(server, params, &origin).await),
        "verify" => Ok(handlers::handle_verify(server, params).await),
        "status" => Ok(handlers::handle_status(server, params).await),
        "get_calendar_slice" => Ok(handlers::handle_get_calendar_slice(server, params).await),
        "integrity_check" => Ok(handlers::handle_integrity_check(server, params)),
        "get_peer_score" => Ok(handlers::handle_get_peer_score(server, params)),
        "collision_status" => Ok(handlers::handle_collision_status(server, params)),
        "get_latest_epoch" => Ok(handlers::handle_get_latest_epoch(server, params)),
        "verify_epoch_snapshot" => Ok(handlers::handle_verify_epoch_snapshot(server, params)),
        "mirror_request" => Ok(handlers::handle_mirror_request(server, params)),
        "mirror_accept" => Ok(handlers::handle_mirror_accept(server, params)),
        "ship_batch" => Ok(handlers::handle_ship_batch(server, params)),
        "ship_ack" => Ok(handlers::handle_ship_ack(server, params)),
        "stream_tick" => Ok(handlers::handle_stream_tick(server, params)),
        "stream_ack" => Ok(handlers::handle_stream_ack(server, params)),
        "mirror_mutual" => Ok(handlers::handle_mirror_mutual(server, params)),
        "mirror_reconcile" => Ok(handlers::handle_mirror_reconcile(server, params)),
        // Group 4b — Active Mirroring wire methods
        "mirror_announce" => Ok(handlers::handle_mirror_announce(server, params)),
        "history_dump_request" => Ok(handlers::handle_history_dump_request(server, params)),
        "history_dump_ack" => Ok(handlers::handle_history_dump_ack(server, params)),
        "history_dump_chunk" => Ok(handlers::handle_history_dump_chunk(server, params)),
        "history_dump_complete" => Ok(handlers::handle_history_dump_complete(server, params)),
        "mirror_health_check" => Ok(handlers::handle_mirror_health_check(server, params)),
        "storage_proof_request" => Ok(handlers::handle_storage_proof_request(server, params)),
        "storage_proof_verify" => Ok(handlers::handle_storage_proof_verify(server, params)),
        "stamp_my_chronon" => Ok(handlers::handle_stamp_my_chronon(server, params, &origin)),
        "stamp_my_chronon_block" => Ok(handlers::handle_stamp_my_chronon_block(
            server, params, &origin,
        )),
        "get_chronon" => Ok(handlers::handle_get_chronon(server, params)),
        "get_chronon_chain" => Ok(handlers::handle_get_chronon_chain(server, params)),
        _ => Ok(jsonrpc::JsonRpcResponse::error(
            id.cloned(),
            jsonrpc::METHOD_NOT_FOUND,
            format!("method '{method}' not found"),
        )),
    }
}

async fn process_request(
    server: &TimeFamilyServer,
    line: &str,
    origin: RequestOrigin,
) -> Result<JsonRpcResponse, NodeError> {
    let req: serde_json::Value =
        serde_json::from_str(line).map_err(|e| NodeError::Internal(format!("JSON parse: {e}")))?;
    process_request_from_value(server, req, origin).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_dir_derives_from_persist_path() {
        let tbid = Tbid::from_raw([0x01; 96]);
        let a = mirror_store_dir(Some(std::path::Path::new("/data/peer-a")), &tbid);
        let b = mirror_store_dir(Some(std::path::Path::new("/data/peer-b")), &tbid);
        assert_eq!(a, std::path::Path::new("/data/peer-a/mirrors"));
        assert_ne!(
            a, b,
            "peers with distinct persist paths must not share mirrors"
        );
    }

    /// A live server's calendar persisted under a fresh per-test directory.
    /// Returns `(dir, calendar_file, live_tbid, live_tbn)`.
    fn persisted_calendar(test: &str) -> (std::path::PathBuf, std::path::PathBuf, Tbid, String) {
        let dir = std::env::temp_dir().join(format!("foretias_{test}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let live =
            TimeFamilyServer::new_with_persist("127.0.0.1:0", 1_000_000_000, Some(dir.clone()))
                .expect("live server");
        live.chronomatter()
            .stamp(b"persist me".to_vec(), "e".into())
            .expect("stamp");
        live.save().expect("save");
        let file = dir.join(format!("{}.json", live.tbid().to_hex()));
        assert!(file.is_file(), "save writes <dir>/<TBID_HEX>.json");
        (dir, file, live.tbid(), live.tbn().to_string())
    }

    #[test]
    fn dormant_server_speaks_for_the_loaded_calendar() {
        let (dir, file, tbid, tbn) = persisted_calendar("dormant_identity");
        let dormant = TimeFamilyServer::from_calendar(file.to_str().expect("utf-8"), "127.0.0.1:0")
            .expect("dormant server");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(dormant.is_dormant());
        assert_eq!(dormant.tbid(), tbid, "dormant must not invent a fresh TBID");
        assert_eq!(dormant.tbn(), tbn);
        assert!(!dormant.chronomatter().has_tbid_signing_key());
    }

    #[test]
    fn dormant_server_rejects_a_directory_with_an_explicit_error() {
        let (dir, _file, _, _) = persisted_calendar("dormant_dir");
        let result = TimeFamilyServer::from_calendar(dir.to_str().expect("utf-8"), "127.0.0.1:0");
        let _ = std::fs::remove_dir_all(&dir);
        match result {
            Err(NodeError::InvalidInput(msg)) => {
                assert!(msg.contains("FILE") && msg.contains("directory"), "{msg}")
            }
            Err(other) => panic!("expected InvalidInput, got {other}"),
            Ok(_) => panic!("a directory must be rejected in dormant mode"),
        }
    }

    #[test]
    fn dormant_shutdown_save_leaves_loaded_calendar_untouched() {
        let (dir, file, _, _) = persisted_calendar("dormant_save");
        let before = std::fs::read(&file).expect("read before");
        let dormant = TimeFamilyServer::from_calendar(file.to_str().expect("utf-8"), "127.0.0.1:0")
            .expect("dormant server");
        dormant.save().expect("dormant save is a no-op");
        let after = std::fs::read(&file).expect("read after");
        let entries = std::fs::read_dir(&dir).expect("read dir").count();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            before, after,
            "dormant shutdown must not rewrite the calendar"
        );
        assert_eq!(entries, 1, "dormant shutdown must not write new files");
    }

    #[test]
    fn mirror_dir_without_persist_path_is_per_tbid() {
        let a = mirror_store_dir(None, &Tbid::from_raw([0x01; 96]));
        let b = mirror_store_dir(None, &Tbid::from_raw([0x02; 96]));
        assert_ne!(a, b, "peers without persist paths must not share mirrors");
        assert!(a.starts_with(std::env::temp_dir()));
        assert_ne!(a, std::path::Path::new("/tmp/foretias-mirrors"));
    }

    #[tokio::test]
    async fn clean_eof_before_frame_is_a_disconnect_not_an_error() {
        let mut empty: &[u8] = &[];
        assert_eq!(
            read_length_prefixed(&mut empty).await.unwrap(),
            Frame::Closed
        );
        let mut partial_prefix: &[u8] = &[5, 0];
        assert_eq!(
            read_length_prefixed(&mut partial_prefix).await.unwrap(),
            Frame::Closed
        );
    }

    #[tokio::test]
    async fn eof_inside_frame_body_is_an_error() {
        let mut truncated: &[u8] = &[4, 0, 0, 0, 1, 2];
        assert!(read_length_prefixed(&mut truncated).await.is_err());
    }

    #[tokio::test]
    async fn complete_frame_is_returned() {
        let mut framed: &[u8] = &[3, 0, 0, 0, 7, 8, 9];
        assert_eq!(
            read_length_prefixed(&mut framed).await.unwrap(),
            Frame::Message(vec![7, 8, 9])
        );
    }
}
