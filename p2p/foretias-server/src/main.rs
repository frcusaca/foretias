//! Foretias CLI — command-line interface for TimeFamilyServer.
#![cfg_attr(debug_assertions, allow(rustdoc::all))]

use std::path::PathBuf;
use std::sync::Arc;

use bon::Builder;
use clap::{Parser, Subcommand};
use serde::Deserialize;
use tracing_appender::rolling;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer};

use foretias_client::Foretias;
use foretias_core::config::{TimeFamilyCliConfig, TimeFamilyConfig};
use foretias_core::crypto_server;
use foretias_server::communerd::p2p::swarm::CommunerdRpcHandler;
use foretias_server::communerd::{DiscoveryRequest, RegistrationSigner};

use foretias_server::server::TimeFamilyServer;

#[derive(Parser)]
#[command(name = "foretias")]
#[command(about = "Foretias Time Integrity Attestation Service CLI")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the TimeFamilyServer
    Serve {
        /// Listen address (e.g., "127.0.0.1:4001")
        #[arg(short, long, default_value = "127.0.0.1:4001")]
        addr: String,
        /// Chronon length in nanoseconds (oscillator source). A chronon is the
        /// smallest unit of time this family vouches for: every stamp made during a
        /// chronon carries that chronon's number and is signed by its key, which is
        /// cryptographically disabled when the chronon ends. Stamps never start a
        /// new chronon; only this clock does. 0 means --serialized.
        #[arg(short, long, default_value_t = 60_000_000_000)]
        chronon_ns: u64,
        /// Serialized source: no clock; every stamp starts its own chronon
        /// (equivalent to --chronon-ns 0). Intended for local loggers and tests.
        #[arg(long, conflicts_with = "chronon_ns")]
        serialized: bool,
        /// Persist calendar to this directory (saved as <dir>/<TBID_HEX>.json). With
        /// --start-dormant it is instead the saved calendar FILE to load.
        #[arg(long)]
        persist_path: Option<String>,
        /// Start in dormant (verify-only) mode, loading the calendar FILE given by
        /// --persist-path (a directory is rejected). The node serves that calendar's
        /// TBID, never writes it back, and only discovers (no DHT self-registration,
        /// as it holds no TBID signing key).
        #[arg(long = "start-dormant", requires = "persist_path")]
        start_dormant: bool,
        /// Peer address for auto attestation (can specify multiple times)
        #[arg(long)]
        peer: Vec<String>,
        /// Mutual attestation frequency in chronons (default: 1 = every tick)
        #[arg(long, default_value_t = 1)]
        mutually_attest_every_chronons: u64,
        /// RPC request timeout in seconds (default: 5)
        #[arg(long, default_value_t = 5)]
        request_timeout_secs: u64,
        /// libp2p listen multiaddr (e.g. "/ip4/0.0.0.0/tcp/9901"). If omitted and --p2p-port-range is set, auto-select port.
        #[arg(long)]
        p2p_listen: Option<String>,
        /// Port range for auto-selection when --p2p-listen is omitted. Format: start..end (inclusive start, exclusive end). Default: 9900..9999
        #[arg(long, default_value = "9900..9999")]
        p2p_port_range: String,
        /// libp2p peer multiaddr to dial (repeatable, e.g. "/ip4/127.0.0.1/tcp/9901/p2p/<PeerId>")
        #[arg(long)]
        p2p_dial: Vec<String>,
        /// libp2p host:port of a known server (repeatable; its --p2p-listen port, not its RPC --addr). Node dials known servers, registers its address, and discovers peers via DHT.
        #[arg(long, short = 'k')]
        known_servers: Vec<String>,
        /// DHT namespace for Kademlia protocol isolation (default: "mainnet")
        #[arg(long, default_value = "mainnet")]
        dht_namespace: String,
        /// DHT bootstrap peer multiaddr (repeatable). Legacy mode — use --known-servers for auto-discovery.
        #[arg(long)]
        dht_bootstrap: Vec<String>,
        /// Maximum number of peers to auto-discover from DHT (default: 13)
        #[arg(long, default_value_t = 13)]
        max_discovered_peers: usize,
        /// Inbound stamp requests per second per source (libp2p peer or remote IP);
        /// loopback clients get 10x. Refused stamps get JSON-RPC -32005 with retry_after_ms.
        #[arg(long, default_value_t = foretias_server::server::rate_limit::DEFAULT_STAMP_RATE_PER_S,
              value_parser = clap::value_parser!(u32).range(1..))]
        stamp_rate: u32,
        /// Inbound stamp burst per source (loopback clients get 10x).
        #[arg(long, default_value_t = foretias_server::server::rate_limit::DEFAULT_STAMP_BURST,
              value_parser = clap::value_parser!(u32).range(1..))]
        stamp_burst: u32,
        /// Serialized source only: at most this many stamp-minted chronons per
        /// reference window. A serialized family has no clock chronon, so the window
        /// is one second (this is the family's maximum chronons per second).
        #[arg(long, default_value_t = foretias_server::server::rate_limit::DEFAULT_MAX_MINTED_PER_WINDOW,
              value_parser = clap::value_parser!(u32).range(1..))]
        max_minted_per_chronon: u32,
        /// Serialized source only (--serialized or --chronon-ns 0): also accept stamps
        /// from remote sources (default: local clients only, because every stamp grows
        /// a serialized chain). Ignored for an oscillator family.
        #[arg(long)]
        serialized_accept_remote: bool,
    },
    /// Stamp content via TimeFamilyServer.
    ///
    /// The stamp carries the number of the chronon open on the server when it was
    /// made and is signed by that chronon's key, which is cryptographically disabled
    /// when the chronon ends. Stamps made in the same chronon share its number; the
    /// next calendar record states how many there were. A stamp never starts a new
    /// chronon unless the server runs with --serialized.
    Stamp {
        /// Message to stamp
        #[arg(short, long)]
        message: Option<String>,
        /// Read message from file
        #[arg(short = 'M', long = "message-file")]
        message_file: Option<String>,
        /// Write stamp output to file (default: stdout)
        #[arg(short = 'o', long = "stamp-output")]
        stamp_output: Option<String>,
        /// Server address
        #[arg(short, long, default_value = "127.0.0.1:4001")]
        server: String,
    },
    /// Verify content against a ForetisRecord (server-side verification)
    Verify {
        /// Message to verify
        #[arg(short, long)]
        message: Option<String>,
        /// Read message from file
        #[arg(short = 'M', long = "message-file")]
        message_file: Option<String>,
        /// ForetisRecord JSON inline
        #[arg(short = 'f', long)]
        foretis: Option<String>,
        /// Read ForetisRecord from file
        #[arg(short = 'F', long = "foretis-file")]
        foretis_file: Option<String>,
        /// Signature (hex-encoded) for v2 wire format
        #[arg(long)]
        signature: Option<String>,
        /// Signature algorithm (default: Ed25519)
        #[arg(long = "signature-algorithm", default_value = "Ed25519")]
        signature_algorithm: String,
        /// Write verify output to file (default: stdout)
        #[arg(short = 'o', long = "verify-output")]
        verify_output: Option<String>,
        /// Server address
        #[arg(short, long, default_value = "127.0.0.1:4001")]
        server: String,
    },
    /// Download chronon from remote TimeBeing and verify locally (client-side proof)
    VerifyWithProof {
        /// Message to verify
        #[arg(short, long)]
        message: Option<String>,
        /// Read message from file
        #[arg(short = 'M', long = "message-file")]
        message_file: Option<String>,
        /// ForetisRecord JSON inline
        #[arg(short = 'f', long)]
        foretis: Option<String>,
        /// Read ForetisRecord from file
        #[arg(short = 'F', long = "foretis-file")]
        foretis_file: Option<String>,
        /// Write proof output to file (default: stdout)
        #[arg(short = 'o', long = "proof-output")]
        proof_output: Option<String>,
        /// Remote TimeBeing server address
        #[arg(short, long, default_value = "127.0.0.1:4001")]
        server: String,
    },
    /// Query a running server's status over the Noise transport and print it as JSON.
    ///
    /// Output (stdout, one JSON object): {"tbid": hex, "tbn": str, "tick_count": u64,
    /// "peer_count": usize, "discovered_tbids": [hex], "p2p_enabled": bool,
    /// "dormant": bool}. `peer_count` is the size of the server's Communerd peer pool:
    /// configured --peer entries plus DHT-discovered peers, not live connections (0
    /// when P2P is not enabled). `discovered_tbids` is the sorted list of other TBIDs
    /// whose DHT registration record passed validation (empty without P2P).
    /// Exits non-zero when the server cannot be reached.
    Status {
        /// Server address (the Noise JSON-RPC --addr of `serve`, not the libp2p port)
        #[arg(short, long, default_value = "127.0.0.1:4001")]
        server: String,
        /// RPC timeout in seconds
        #[arg(long, default_value_t = 10)]
        timeout_secs: u64,
    },
    /// Inspect external attestations in a persisted calendar
    InspectAttestations {
        /// Path to calendar JSON file
        #[arg(short, long)]
        calendar: String,
    },
}

// ── Config file ─────────────────────────────────────────────────────────────

#[derive(Debug, Default, Deserialize)]
struct SettingsConfig {
    listen_addr: Option<String>,
    chronon_ns: Option<u64>,
}

fn load_config() -> SettingsConfig {
    let path = std::env::var("HOME")
        .map(|h| format!("{h}/.config/foretias/foretias.settings.json"))
        .unwrap_or_default();
    let path = PathBuf::from(path);

    if !path.exists() {
        return SettingsConfig::default();
    }

    let contents = std::fs::read_to_string(&path).unwrap_or_default();
    serde_json::from_str(&contents).unwrap_or_default()
}

/// Humanize a nanosecond duration into readable English.
///
/// Returns the most natural representation:
/// - Exact single units: "1 minute", "365 days"
/// - Mixed units: "1 hour, 23 minutes, and 45 seconds"
/// - Non-round values fall back to comma-delimited nanoseconds: "123,456,789 ns"
fn humanize_nanoseconds(ns: u64) -> String {
    if ns == 0 {
        return "0 ns".to_string();
    }

    let units = [
        ("century", 3_155_760_000_000_000_000u64),
        ("year", 31_557_600_000_000_000u64),
        ("day", 86_400_000_000_000u64),
        ("hour", 3_600_000_000_000u64),
        ("minute", 60_000_000_000u64),
        ("second", 1_000_000_000u64),
        ("millisecond", 1_000_000u64),
        ("microsecond", 1_000u64),
        ("nanosecond", 1u64),
    ];

    for (name, value) in &units {
        if ns.is_multiple_of(*value) && ns >= *value {
            let count = ns / value;
            if count == 1 {
                return format!("1 {name}");
            }
            return format!("{count} {name}s");
        }
    }

    let mut parts: Vec<String> = Vec::new();
    let mut remainder = ns;

    for (name, value) in &units {
        if remainder >= *value {
            let count = remainder / value;
            remainder %= value;
            if count == 1 {
                parts.push(name.to_string());
            } else {
                parts.push(format!("{count} {name}s"));
            }
        }
        if remainder == 0 {
            break;
        }
    }

    match parts.len() {
        0 => format_comma_delimited(ns, "ns"),
        1 => parts.into_iter().next().expect("parts has 1 element"),
        2 => format!("{} and {}", parts[0], parts[1]),
        _ => {
            let last = parts.pop().expect("parts.len() >= 3 in this arm");
            format!("{}, and {}", parts.join(", "), last)
        }
    }
}

/// Fallback: comma-delimited number for non-human-scale values.
fn format_comma_delimited(n: u64, unit: &str) -> String {
    let s = n.to_string();
    let mut result = String::with_capacity(s.len() + s.len() / 3);
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len();
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(c);
    }
    format!("{result} {unit}")
}

// ── Helpers ─────────────────────────────────────────────────────────────────

fn load_message(msg: Option<String>, msg_file: Option<String>) -> Result<Vec<u8>, std::io::Error> {
    match (msg, msg_file) {
        (Some(m), None) => Ok(m.into_bytes()),
        (None, Some(f)) => std::fs::read(&f),
        (None, None) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Must provide --message or --message-file",
        )),
        (Some(_), Some(_)) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Cannot specify both --message and --message-file",
        )),
    }
}

fn load_foretis(
    foretis: Option<String>,
    foretis_file: Option<String>,
) -> Result<String, std::io::Error> {
    match (foretis, foretis_file) {
        (Some(j), None) => Ok(j),
        (None, Some(f)) => std::fs::read_to_string(&f),
        (None, None) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Must provide --foretis or --foretis-file",
        )),
        (Some(_), Some(_)) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Cannot specify both --foretis and --foretis-file",
        )),
    }
}

fn client_echo() -> String {
    use foretias_core::clock::Clock;
    let now_ns = foretias_core::clock::SystemClock.now_ns().unwrap_or(0);
    format!("UE+{now_ns}ns")
}

// ── Subcommands ─────────────────────────────────────────────────────────────

/// Configuration for the `serve` subcommand.
#[derive(Debug, Clone, Builder)]
struct ServeConfig {
    addr: String,
    chronon_ns: u64,
    /// `--serialized`: one chronon per stamp (forces `chronon_ns = 0`).
    #[builder(default)]
    serialized: bool,
    persist_path: Option<String>,
    #[builder(default)]
    start_dormant: bool,
    #[builder(default)]
    peers: Vec<String>,
    #[builder(default)]
    mutually_attest_every_chronons: u64,
    #[builder(default = default_request_timeout_secs())]
    request_timeout_secs: u64,
    p2p_listen: Option<String>,
    #[builder(default = default_p2p_port_range())]
    p2p_port_range: String,
    #[builder(default)]
    p2p_dial: Vec<String>,
    #[builder(default)]
    known_servers: Vec<String>,
    #[builder(default = default_dht_namespace())]
    dht_namespace: String,
    #[builder(default)]
    dht_bootstrap: Vec<String>,
    #[builder(default = default_max_discovered_peers())]
    max_discovered_peers: usize,
    /// Inbound stamp limits (`--stamp-rate`, `--stamp-burst`, …; spec §8.6).
    #[builder(default)]
    stamp_rate_limit: foretias_server::server::StampRateLimitConfig,
}

impl ServeConfig {
    /// True when any flag expresses P2P intent, so Communerd must attach (R1).
    ///
    /// `--peer` (PtP seed list) counts as intent as well as every libp2p flag.
    fn has_p2p_intent(&self) -> bool {
        !self.peers.is_empty() || self.wants_libp2p_swarm()
    }

    /// True when the libp2p swarm must run: any libp2p-specific flag is set.
    ///
    /// `--peer` alone stays PtP-only (Noise_XX JSON-RPC) and starts no swarm.
    fn wants_libp2p_swarm(&self) -> bool {
        self.p2p_listen.is_some()
            || !self.known_servers.is_empty()
            || !self.p2p_dial.is_empty()
            || !self.dht_bootstrap.is_empty()
    }
}

fn default_request_timeout_secs() -> u64 {
    15
}

fn default_p2p_port_range() -> String {
    "4002-4999".to_string()
}

fn default_dht_namespace() -> String {
    "foretias".to_string()
}

fn default_max_discovered_peers() -> usize {
    100
}

/// Build the TimeFamilyConfig from CLI args and config file.
fn build_time_family_config(
    config: &ServeConfig,
) -> Result<(String, u64, TimeFamilyConfig), Box<dyn std::error::Error>> {
    let cfg = load_config();
    let addr = if config.addr == "127.0.0.1:4001" {
        cfg.listen_addr.unwrap_or(config.addr.clone())
    } else {
        config.addr.clone()
    };
    let chronon_ns = if config.serialized {
        0
    } else if config.chronon_ns == 60_000_000_000 {
        cfg.chronon_ns.unwrap_or(config.chronon_ns)
    } else {
        config.chronon_ns
    };

    let tfc_path = TimeFamilyConfig::default_path();
    let tfc_path_opt = if std::path::Path::new(&tfc_path).exists() {
        Some(tfc_path.as_str())
    } else {
        None
    };
    let time_family_cfg = TimeFamilyConfig::from_cli_and_file(TimeFamilyCliConfig {
        listen_addr: addr.clone(),
        chronon_ns,
        persist_path: config.persist_path.clone().map(PathBuf::from),
        dormant: config.start_dormant,
        peers: config.peers.clone(),
        auto_attest_every_n: config.mutually_attest_every_chronons,
        request_timeout_secs: config.request_timeout_secs,
        p2p_listen: config.p2p_listen.clone(),
        p2p_port_range: {
            let r = parse_port_range(&config.p2p_port_range)?;
            [r.start, r.end]
        },
        p2p_dial: config.p2p_dial.clone(),
        known_servers: config.known_servers.clone(),
        dht_namespace: config.dht_namespace.clone(),
        dht_bootstrap: config.dht_bootstrap.clone(),
        max_discovered_peers: config.max_discovered_peers,
        config_file_path: tfc_path_opt.map(|s| s.to_string()),
    });

    Ok((addr, chronon_ns, time_family_cfg))
}

/// Create the TimeFamilyServer, either from a persisted calendar or fresh.
fn create_server(
    config: &ServeConfig,
    addr: &str,
    chronon_ns: u64,
) -> Result<TimeFamilyServer, Box<dyn std::error::Error>> {
    if config.start_dormant {
        let persist = config
            .persist_path
            .as_ref()
            .ok_or("--persist-path is required for --dormant mode")?;
        let json_path = PathBuf::from(persist);
        Ok(TimeFamilyServer::from_calendar(
            json_path
                .to_str()
                .ok_or_else(|| format!("persist path contains invalid UTF-8: {:?}", json_path))?,
            addr,
        )?)
    } else {
        let persist: Option<PathBuf> = config.persist_path.clone().map(PathBuf::from);
        Ok(TimeFamilyServer::new_with_persist(
            addr, chronon_ns, persist,
        )?)
    }
}

/// Set up P2P connections: listen address, dials, bootstrap, known servers.
async fn setup_p2p(
    server: &Arc<TimeFamilyServer>,
    config: &ServeConfig,
    addr: &str,
    chronon_ns: u64,
) -> Result<Option<libp2p::Multiaddr>, Box<dyn std::error::Error>> {
    let port_range = parse_port_range(&config.p2p_port_range)?;

    let p2p_listen_addr: Option<libp2p::Multiaddr> = if let Some(ref listen_str) = config.p2p_listen
    {
        Some(
            listen_str
                .parse()
                .map_err(|e| format!("invalid --p2p-listen {listen_str}: {e}"))?,
        )
    } else if config.wants_libp2p_swarm() {
        let port = foretias_server::communerd::p2p::swarm::find_free_port(port_range.clone())
            .map_err(|e| {
                format!(
                    "failed to find free port in {}: {}",
                    config.p2p_port_range, e
                )
            })?;
        Some(
            format!("/ip4/0.0.0.0/tcp/{port}")
                .parse()
                .map_err(|e| format!("failed to parse auto listen address: {e}"))?,
        )
    } else {
        None
    };

    let dials: Vec<libp2p::Multiaddr> = config
        .p2p_dial
        .iter()
        .map(|s| {
            s.parse::<libp2p::Multiaddr>()
                .map_err(|e| format!("invalid --p2p-dial {s}: {e}"))
        })
        .collect::<Result<Vec<_>, String>>()?;

    if let Some(listen_ma) = &p2p_listen_addr {
        if let Some(communerd) = server.communerd() {
            let handler: Arc<dyn CommunerdRpcHandler> = server.clone();
            communerd
                .enable_p2p(
                    Some(listen_ma.clone()),
                    dials,
                    &config.dht_namespace,
                    Some(addr),
                    Some(handler),
                )
                .await
                .map_err(|e| format!("failed to start libp2p swarm: {e}"))?;
        }
    }

    let Some(communerd) = server.communerd() else {
        return Ok(p2p_listen_addr);
    };
    if communerd.local_peer_id().is_none() {
        // PtP-only (`--peer` without libp2p flags): no swarm, no DHT.
        return Ok(p2p_listen_addr);
    }

    if !config.dht_bootstrap.is_empty() {
        if let Err(e) = communerd.bootstrap_dht(config.dht_bootstrap.clone()).await {
            tracing::warn!(error = %e, "DHT bootstrap failed");
        }
    }

    // R2: self-register and discover whenever the swarm runs, so the first
    // node (no known servers) still learns of late joiners. The loop runs in
    // the background; RPC startup is not delayed. Without its TBID signing key
    // (dormant, verify-only) the node cannot sign a registration, so it only
    // discovers.
    let signer: Option<Arc<dyn RegistrationSigner>> = server
        .chronomatter()
        .has_tbid_signing_key()
        .then(|| server.chronomatter().clone() as Arc<dyn RegistrationSigner>);
    let request = DiscoveryRequest::builder()
        .known_servers(config.known_servers.clone())
        .namespace(config.dht_namespace.clone())
        .tbid(server.tbid())
        .chronon_ns(chronon_ns)
        .json_rpc_addr(addr.to_string())
        .max_peers(config.max_discovered_peers)
        .maybe_signer(signer)
        .build();
    if let Err(e) = communerd.register_and_discover(request) {
        tracing::warn!(error = %e, "DHT self-registration/discovery not started");
    }

    Ok(p2p_listen_addr)
}

/// Print server startup status information.
fn print_server_status(
    server: &TimeFamilyServer,
    config: &ServeConfig,
    addr: &str,
    chronon_ns: u64,
    time_family_cfg: &TimeFamilyConfig,
    p2p_listen_addr: &Option<libp2p::Multiaddr>,
) {
    println!("Foretias TimeFamilyServer starting...");
    println!("  Listen : {addr}");
    println!("  TBN    : {}", server.tbn());
    println!("  TBID   : {}", server.tbid().to_hex());
    println!(
        "  Config : TimeFamilyConfig v{version}",
        version = time_family_cfg.version
    );
    if config.start_dormant {
        println!("  Mode   : dormant (verify-only)");
    } else if chronon_ns == 0 {
        println!("  Chronon: serialized (every stamp starts its own chronon)");
    } else {
        println!(
            "  Chronon: {} (oscillator: stamps share the open chronon)",
            humanize_nanoseconds(chronon_ns)
        );
    }
    if server.communerd().is_some() {
        if let Some(ma) = p2p_listen_addr {
            println!("  P2P Listen : {ma}");
        }
        if let Some(peer_id) = server.communerd().and_then(|c| c.local_peer_id()) {
            println!("  PeerId     : {peer_id}");
        }
    }
    if !config.known_servers.is_empty() {
        println!("  Known Servers : {}", config.known_servers.join(", "));
    }
    if let Some(c) = server.communerd() {
        println!("  Peers  : {}", c.config().mutual_attest.peers.join(", "));
        println!(
            "  Mutual Attest Every: {} chronons",
            c.config().mutual_attest.every_n_chronons
        );
    }
}

async fn cmd_serve(config: ServeConfig) -> Result<(), Box<dyn std::error::Error>> {
    let (addr, chronon_ns, time_family_cfg) = build_time_family_config(&config)?;
    let server =
        create_server(&config, &addr, chronon_ns)?.with_stamp_rate_limit(config.stamp_rate_limit);

    let server = if config.has_p2p_intent() {
        Arc::new(server.with_communerd(time_family_cfg.communerd.clone()))
    } else {
        Arc::new(server)
    };

    let p2p_listen_addr = setup_p2p(&server, &config, &addr, chronon_ns).await?;
    print_server_status(
        &server,
        &config,
        &addr,
        chronon_ns,
        &time_family_cfg,
        &p2p_listen_addr,
    );

    let handle = server.clone().start()?;
    server.start_daemon_arc();

    tokio::select! {
        signal = shutdown_signal() => {
            match signal {
                Ok(name) => println!("\nShutting down ({name})..."),
                Err(e) => eprintln!("Warning: signal handler failed ({e}); shutting down"),
            }
        }
        _ = handle => {}
    }

    if let Some(communerd) = server.communerd() {
        communerd.stop_discovery();
    }
    server.stop_daemon_arc();

    if let Err(e) = server.save() {
        eprintln!("Warning: failed to persist calendar on shutdown: {e}");
    }

    Ok(())
}

/// Resolve on SIGINT (Ctrl-C) or SIGTERM, returning the signal name (R6).
///
/// Both trigger the same graceful path, so `kill <pid>` persists the calendar
/// exactly like Ctrl-C does.
async fn shutdown_signal() -> std::io::Result<&'static str> {
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        r = tokio::signal::ctrl_c() => r.map(|()| "SIGINT"),
        _ = sigterm.recv() => Ok("SIGTERM"),
    }
}

fn parse_port_range(range_str: &str) -> Result<std::ops::Range<u16>, String> {
    let parts: Vec<&str> = range_str.splitn(2, "..").collect();
    if parts.len() != 2 {
        return Err(format!(
            "invalid port range '{}', expected format: start..end",
            range_str
        ));
    }
    let start: u16 = parts[0]
        .trim()
        .parse()
        .map_err(|e| format!("invalid port range start '{}': {e}", parts[0]))?;
    let end: u16 = parts[1]
        .trim()
        .parse()
        .map_err(|e| format!("invalid port range end '{}': {e}", parts[1]))?;
    if start >= end {
        return Err(format!(
            "port range start ({}) must be less than end ({})",
            start, end
        ));
    }
    Ok(start..end)
}

async fn cmd_stamp(
    message: Option<String>,
    message_file: Option<String>,
    stamp_output: Option<String>,
    server_addr: String,
) -> Result<(), Box<dyn std::error::Error>> {
    let content = load_message(message, message_file)?;
    let echo = client_echo();

    let client = Foretias::connect_one("cli-stamp".into(), server_addr.clone(), None)?;

    let (foretis, sig, sig_alg) = client
        .stamp(&content, echo)
        .await
        .map_err(|e| format!("stamp failed: {e}"))?;

    let output = serde_json::to_string_pretty(&serde_json::json!({
        "foretis": foretis,
        "signature": hex::encode(&sig),
        "signature_algorithm": sig_alg,
    }))?;
    match stamp_output {
        Some(path) => {
            std::fs::write(&path, &output).map_err(|e| format!("Failed to write {path}: {e}"))?
        }
        None => println!("{output}"),
    }
    Ok(())
}

/// Configuration for the `verify` subcommand.
#[derive(Debug, Clone, Builder)]
struct VerifyConfig {
    message: Option<String>,
    message_file: Option<String>,
    foretis: Option<String>,
    foretis_file: Option<String>,
    signature: Option<String>,
    #[builder(default = default_signature_algorithm())]
    signature_algorithm: String,
    verify_output: Option<String>,
    #[builder(default = default_verify_server_addr())]
    server_addr: String,
}

fn default_signature_algorithm() -> String {
    "Ed25519".to_string()
}

fn default_verify_server_addr() -> String {
    "127.0.0.1:4001".to_string()
}

async fn cmd_verify(config: VerifyConfig) -> Result<(), Box<dyn std::error::Error>> {
    let content = load_message(config.message, config.message_file)?;
    let stamp_str = load_foretis(config.foretis, config.foretis_file)?;
    let stamp_obj: serde_json::Value = serde_json::from_str(&stamp_str)?;
    let foretis: foretias_core::foretias::tick::ForetisRecord = serde_json::from_value(
        stamp_obj
            .get("foretis")
            .cloned()
            .unwrap_or(stamp_obj.clone()),
    )?;
    // v2: prefer CLI --signature, fall back to stamp object's signature field
    let sig_hex = config.signature.clone().unwrap_or_else(|| {
        stamp_obj
            .get("signature")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    });
    let signature_bytes = hex::decode(&sig_hex).unwrap_or_default();
    let sig_alg = if config.signature.is_some() {
        &config.signature_algorithm
    } else {
        stamp_obj
            .get("signature_algorithm")
            .and_then(|v| v.as_str())
            .unwrap_or("Ed25519")
    };

    let client = Foretias::connect_one("cli-verify".into(), config.server_addr.clone(), None)?;

    // Report the server's own verdict, method and note (e.g. "local" or "cross_node").
    let outcome = client
        .verify_detailed(&content, &foretis, &signature_bytes, sig_alg)
        .await
        .map_err(|e| format!("verify failed: {e}"))?;

    let output = serde_json::to_string_pretty(&outcome)?;
    match config.verify_output {
        Some(path) => {
            std::fs::write(&path, &output).map_err(|e| format!("Failed to write {path}: {e}"))?
        }
        None => println!("{output}"),
    }
    Ok(())
}

async fn cmd_verify_with_proof(
    message: Option<String>,
    message_file: Option<String>,
    foretis: Option<String>,
    foretis_file: Option<String>,
    proof_output: Option<String>,
    server_addr: String,
) -> Result<(), Box<dyn std::error::Error>> {
    let content = load_message(message, message_file)?;
    let stamp_str = load_foretis(foretis, foretis_file)?;
    let stamp_obj: serde_json::Value = serde_json::from_str(&stamp_str)?;
    let foretis: foretias_core::foretias::tick::ForetisRecord = serde_json::from_value(
        stamp_obj
            .get("foretis")
            .cloned()
            .unwrap_or(stamp_obj.clone()),
    )?;
    let sig_hex = stamp_obj
        .get("signature")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let signature = hex::decode(sig_hex).unwrap_or_default();
    let sig_alg = stamp_obj
        .get("signature_algorithm")
        .and_then(|v| v.as_str())
        .unwrap_or("Ed25519");

    let client = Foretias::connect_one("cli-verify-with-proof".into(), server_addr.clone(), None)?;

    let report = client
        .verify_with_proof(&content, &foretis, &signature, sig_alg)
        .await
        .map_err(|e| format!("verify with proof failed: {e}"))?;

    let result = serde_json::to_value(&report)?;
    let output = serde_json::to_string_pretty(&result)?;
    match proof_output {
        Some(path) => {
            std::fs::write(&path, &output).map_err(|e| format!("Failed to write {path}: {e}"))?
        }
        None => println!("{output}"),
    }
    Ok(())
}

/// Inspect external attestations in a persisted calendar file.
///
/// Prints one line per attestation plus a summary; exits 1 if any is invalid.
/// See [`inspect_calendar`] for what is (and is not) re-checked offline.
fn cmd_inspect_attestations(calendar_path: String) -> Result<(), Box<dyn std::error::Error>> {
    let contents = std::fs::read_to_string(&calendar_path)
        .map_err(|e| format!("Failed to read {calendar_path}: {e}"))?;

    let calendar: foretias_core::foretias::calendar::Calendar = serde_json::from_str(&contents)
        .map_err(|e| format!("Failed to parse calendar JSON: {e}"))?;

    let crypto = crypto_server::new_software(crypto_server::ForetiasCurve::Ed25519)?;
    let report = inspect_calendar(&calendar, &*crypto);
    print!("{report}");

    if report.invalid_count() > 0 {
        std::process::exit(1);
    }
    Ok(())
}

/// Offline verdict for one stored external attestation.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AttestationVerdict {
    /// The attester's stamp signature verifies against its stored tick key.
    Valid,
    /// A check failed; the reason is for humans only.
    Invalid(String),
}

/// One inspected attestation, as printed by `inspect-attestations`.
#[derive(Debug, Clone)]
struct InspectedAttestation {
    local_chronon: u64,
    attester_tbid: String,
    attester_tick: u64,
    stamp_chronon: u64,
    verdict: AttestationVerdict,
}

/// Result of inspecting every external attestation in a calendar.
#[derive(Debug, Default)]
struct InspectReport {
    attestations: Vec<InspectedAttestation>,
}

impl InspectReport {
    fn total(&self) -> usize {
        self.attestations.len()
    }

    fn valid_count(&self) -> usize {
        self.attestations
            .iter()
            .filter(|a| a.verdict == AttestationVerdict::Valid)
            .count()
    }

    fn invalid_count(&self) -> usize {
        self.total() - self.valid_count()
    }
}

impl std::fmt::Display for InspectReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for a in &self.attestations {
            let sig = match &a.verdict {
                AttestationVerdict::Valid => "sig=VALID".to_string(),
                AttestationVerdict::Invalid(reason) => format!("sig=INVALID ({reason})"),
            };
            writeln!(
                f,
                "tick={} attester={} attester_tick={} stamp_chronon={} {sig} \
                 content=not-re-checkable-offline",
                a.local_chronon, a.attester_tbid, a.attester_tick, a.stamp_chronon
            )?;
        }
        writeln!(f, "\n--- Summary ---")?;
        writeln!(f, "Total attestations: {}", self.total())?;
        writeln!(f, "Valid:              {}", self.valid_count())?;
        writeln!(f, "Invalid:            {}", self.invalid_count())?;
        writeln!(
            f,
            "Note: each signature is checked against the attester tick stored with it; \
             the attester's chain and the stamped content are not re-checkable offline."
        )
    }
}

/// Re-check every external attestation in `calendar` without network access.
///
/// For each attestation: the attester TBID must equal the stamp's and the stored
/// attester tick's TBID and differ from this calendar's own, the tick must not be
/// later than the stamp, and the stamp signature must verify against the stored
/// attester tick's `public_key`. The stamped content (this calendar's own stamp)
/// is not stored, so the content hash cannot be re-checked offline.
fn inspect_calendar(
    calendar: &foretias_core::foretias::calendar::Calendar,
    crypto: &dyn crypto_server::CryptoServer,
) -> InspectReport {
    let attestations = calendar
        .ticks()
        .iter()
        .flat_map(|tick| {
            tick.external_attestations()
                .iter()
                .map(move |att| (*tick.chronon_number(), att))
        })
        .map(|(local_chronon, att)| InspectedAttestation {
            local_chronon,
            attester_tbid: att.attester_tbid().to_string(),
            attester_tick: *att.attester_tick_record().chronon_number(),
            stamp_chronon: *att.foretis().chronon_number(),
            verdict: check_attestation(calendar.tbid(), att, crypto),
        })
        .collect();
    InspectReport { attestations }
}

/// Offline checks for one attestation; see [`inspect_calendar`].
fn check_attestation(
    own_tbid: &foretias_core::foretias::types::Tbid,
    att: &foretias_core::foretias::external_attestation::ExternalAttestationRecord,
    crypto: &dyn crypto_server::CryptoServer,
) -> AttestationVerdict {
    use AttestationVerdict::Invalid;
    let foretis = att.foretis();
    let tick = att.attester_tick_record();
    let Ok(attester) = foretias_core::foretias::types::Tbid::from_hex(att.attester_tbid()) else {
        return Invalid("attester TBID is not valid hex".into());
    };
    if *foretis.tbid() != attester {
        return Invalid("stamp TBID differs from attester TBID".into());
    }
    if *tick.tbid() != attester {
        return Invalid("attester tick TBID differs from attester TBID".into());
    }
    if attester == *own_tbid {
        return Invalid("attester is this calendar's own TBID".into());
    }
    if tick.chronon_number() > foretis.chronon_number() {
        return Invalid("attester tick is later than the stamp".into());
    }
    if tick.public_key().is_empty() {
        return Invalid("attester tick has no public key".into());
    }
    // VERIFY(remote-chronon, fast-key)
    match crypto.verify_with(
        tick.public_key(),
        att.signature_algorithm(),
        &foretis.sig_input_bytes(),
        att.signature(),
    ) {
        Ok(true) => AttestationVerdict::Valid,
        Ok(false) => Invalid("signature does not verify against attester tick key".into()),
        Err(e) => Invalid(format!("verify error: {e}")),
    }
}

fn init_tracing_with_file() -> Result<(), Box<dyn std::error::Error>> {
    let logging = TimeFamilyConfig::default().logging;
    let log_dir = PathBuf::from(&logging.log_dir);
    std::fs::create_dir_all(&log_dir)?;

    let env_filter = {
        let mut filter = EnvFilter::try_new(&logging.level)?;
        for comp_level in &logging.component_levels {
            if let Ok(directive) = comp_level.parse() {
                filter = filter.add_directive(directive);
            }
        }
        filter
    };

    let file_appender = rolling::daily(&log_dir, "foretias");
    let file_layer = fmt::layer()
        .with_ansi(false)
        .with_writer(file_appender)
        .with_target(false)
        .with_level(true)
        .with_filter(env_filter.clone());

    let stdout_layer = fmt::layer()
        .with_target(false)
        .with_level(true)
        .with_filter(env_filter);

    tracing_subscriber::Registry::default()
        .with(file_layer)
        .with(stdout_layer)
        .init();
    Ok(())
}

// ── Entry point ─────────────────────────────────────────────────────────────

/// Initialize tracing based on the command being executed.
fn init_tracing_for_command(cmd: &Commands) -> Result<(), Box<dyn std::error::Error>> {
    match cmd {
        Commands::Serve { .. } => init_tracing_with_file()?,
        Commands::Stamp { .. }
        | Commands::Verify { .. }
        | Commands::VerifyWithProof { .. }
        | Commands::Status { .. } => {
            // No tracing for client commands — stdout must be clean JSON for pipe consumption
        }
        _ => {
            fmt().with_target(false).with_level(true).init();
        }
    }
    Ok(())
}

/// Handle the `serve` subcommand.
async fn cmd_serve_main(cmd: Commands) -> Result<(), Box<dyn std::error::Error>> {
    let Commands::Serve {
        addr,
        chronon_ns,
        serialized,
        persist_path,
        start_dormant,
        peer,
        mutually_attest_every_chronons,
        request_timeout_secs,
        p2p_listen,
        p2p_port_range,
        p2p_dial,
        known_servers,
        dht_namespace,
        dht_bootstrap,
        max_discovered_peers,
        stamp_rate,
        stamp_burst,
        max_minted_per_chronon,
        serialized_accept_remote,
    } = cmd
    else {
        unreachable!()
    };
    cmd_serve(ServeConfig {
        addr,
        chronon_ns,
        serialized,
        persist_path,
        start_dormant,
        peers: peer,
        mutually_attest_every_chronons,
        request_timeout_secs,
        p2p_listen,
        p2p_port_range,
        p2p_dial,
        known_servers,
        dht_namespace,
        dht_bootstrap,
        max_discovered_peers,
        stamp_rate_limit: foretias_server::server::StampRateLimitConfig {
            rate_per_s: stamp_rate,
            burst: stamp_burst,
            max_minted_per_window: max_minted_per_chronon,
            serialized_accept_remote,
            ..foretias_server::server::StampRateLimitConfig::default()
        },
    })
    .await
}

/// Handle the `stamp` subcommand.
async fn cmd_stamp_main(cmd: Commands) -> Result<(), Box<dyn std::error::Error>> {
    let Commands::Stamp {
        message,
        message_file,
        stamp_output,
        server,
    } = cmd
    else {
        unreachable!()
    };
    cmd_stamp(message, message_file, stamp_output, server).await
}

/// Handle the `verify` subcommand.
async fn cmd_verify_main(cmd: Commands) -> Result<(), Box<dyn std::error::Error>> {
    let Commands::Verify {
        message,
        message_file,
        foretis,
        foretis_file,
        signature,
        signature_algorithm,
        verify_output,
        server,
    } = cmd
    else {
        unreachable!()
    };
    cmd_verify(VerifyConfig {
        message,
        message_file,
        foretis,
        foretis_file,
        signature,
        signature_algorithm,
        verify_output,
        server_addr: server,
    })
    .await
}

/// Handle the `verify-with-proof` subcommand.
async fn cmd_verify_with_proof_main(cmd: Commands) -> Result<(), Box<dyn std::error::Error>> {
    let Commands::VerifyWithProof {
        message,
        message_file,
        foretis,
        foretis_file,
        proof_output,
        server,
    } = cmd
    else {
        unreachable!()
    };
    cmd_verify_with_proof(
        message,
        message_file,
        foretis,
        foretis_file,
        proof_output,
        server,
    )
    .await
}

/// Handle the `status` subcommand: print the server's `status` JSON-RPC result.
async fn cmd_status_main(cmd: Commands) -> Result<(), Box<dyn std::error::Error>> {
    let Commands::Status {
        server,
        timeout_secs,
    } = cmd
    else {
        unreachable!()
    };
    // Going through the client also initializes the crypto backend that the
    // Noise handshake needs.
    let client = Foretias::connect(
        "cli-status".into(),
        vec![server.clone()],
        timeout_secs,
        None,
    )?;
    let result = client
        .remote_status()
        .await
        .map_err(|e| format!("status failed for {server}: {e}"))?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

/// Handle the `inspect-attestations` subcommand.
fn cmd_inspect_attestations_main(cmd: Commands) -> Result<(), Box<dyn std::error::Error>> {
    let Commands::InspectAttestations { calendar } = cmd else {
        unreachable!()
    };
    cmd_inspect_attestations(calendar)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    init_tracing_for_command(&cli.command)?;

    match cli.command {
        Commands::Serve { .. } => cmd_serve_main(cli.command).await,
        Commands::Stamp { .. } => cmd_stamp_main(cli.command).await,
        Commands::Verify { .. } => cmd_verify_main(cli.command).await,
        Commands::VerifyWithProof { .. } => cmd_verify_with_proof_main(cli.command).await,
        Commands::Status { .. } => cmd_status_main(cli.command).await,
        Commands::InspectAttestations { .. } => cmd_inspect_attestations_main(cli.command),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> ServeConfig {
        ServeConfig::builder()
            .addr("127.0.0.1:4001".into())
            .chronon_ns(1_000_000_000)
            .build()
    }

    // ── inspect-attestations ────────────────────────────────────────────────

    use foretias_core::foretias::calendar::Calendar as CoreCalendar;
    use foretias_core::foretias::external_attestation::ExternalAttestationRecord;
    use foretias_core::foretias::tick::{ChrononRecord, StampedForetis};

    fn crypto() -> Box<dyn crypto_server::CryptoServer> {
        crypto_server::new_software(crypto_server::ForetiasCurve::Ed25519).expect("crypto")
    }

    /// A real server's calendar snapshot after `stamps` stamps, each in its
    /// own clock chronon (under B1 stamps alone never add chronon records).
    fn stamped_server(stamps: usize) -> (TimeFamilyServer, Vec<StampedForetis>) {
        let server = TimeFamilyServer::new("127.0.0.1:0", 1_000_000_000).expect("server");
        let stamped = (0..stamps)
            .map(|i| {
                server.chronomatter().daemon_tick().expect("tick");
                server
                    .chronomatter()
                    .stamp(format!("m{i}").into_bytes(), format!("e{i}"))
                    .expect("stamp")
            })
            .collect();
        (server, stamped)
    }

    fn snapshot(server: &TimeFamilyServer) -> CoreCalendar {
        server.calendar().inner().read().clone()
    }

    fn attestation(stamp: &StampedForetis, tick: ChrononRecord) -> ExternalAttestationRecord {
        ExternalAttestationRecord::builder()
            .attester_tbid(stamp.foretis().tbid().to_hex())
            .foretis(stamp.foretis().clone())
            .signature(stamp.signature_bytes().to_vec().into())
            .signature_algorithm(stamp.signature_algorithm().to_string())
            .attester_tick_record(tick)
            .received_at_ns(1)
            .build()
            .expect("attestation")
    }

    /// Local calendar with one attestation from a real remote stamp, whose
    /// attester tick is the remote's record for the stamp's chronon.
    fn calendar_with_attestation() -> (CoreCalendar, StampedForetis, ChrononRecord) {
        let (local, _) = stamped_server(2);
        let (remote, stamps) = stamped_server(1);
        let stamp = stamps.into_iter().next().expect("one stamp");
        let tick = snapshot(&remote)
            .tick_at(*stamp.foretis().chronon_number())
            .cloned()
            .expect("remote tick for the stamp's chronon");
        let mut cal = snapshot(&local);
        let local_chronon = *cal.ticks()[0].chronon_number();
        cal.add_external_attestation(local_chronon, attestation(&stamp, tick.clone()))
            .expect("attach");
        (cal, stamp, tick)
    }

    #[test]
    fn inspect_accepts_genuine_remote_attestation() {
        let (cal, _, _) = calendar_with_attestation();
        let report = inspect_calendar(&cal, &*crypto());
        assert_eq!(report.total(), 1);
        assert_eq!(
            report.attestations[0].verdict,
            AttestationVerdict::Valid,
            "a remote stamp must verify against the remote tick key, not the local one"
        );
        assert_eq!(report.invalid_count(), 0);
        let text = report.to_string();
        assert!(
            text.contains("sig=VALID content=not-re-checkable-offline"),
            "{text}"
        );
        assert!(text.contains("Total attestations: 1"), "{text}");
    }

    #[test]
    fn inspect_rejects_tampered_stamp() {
        let (local, _) = stamped_server(1);
        let (remote, stamps) = stamped_server(1);
        let stamp = &stamps[0];
        let tick = snapshot(&remote)
            .tick_at(*stamp.foretis().chronon_number())
            .cloned()
            .expect("remote tick");
        let mut json = serde_json::to_value(attestation(stamp, tick)).expect("to json");
        json["foretis"]["echo"] = serde_json::Value::from("tampered");
        let tampered: ExternalAttestationRecord = serde_json::from_value(json).expect("from json");
        let mut cal = snapshot(&local);
        cal.add_external_attestation(1, tampered).expect("attach");

        let report = inspect_calendar(&cal, &*crypto());
        assert_eq!(report.invalid_count(), 1);
        assert!(matches!(
            report.attestations[0].verdict,
            AttestationVerdict::Invalid(_)
        ));
    }

    #[test]
    fn inspect_rejects_tick_key_from_other_tbid() {
        let (cal, stamp, _) = calendar_with_attestation();
        // A tick from a third TBID: TBID mismatch even before the key check.
        let (other, _) = stamped_server(1);
        let foreign_tick = snapshot(&other).ticks()[0].clone();
        let mut cal2 = cal.clone();
        cal2.add_external_attestation(1, attestation(&stamp, foreign_tick))
            .expect("attach");
        let report = inspect_calendar(&cal2, &*crypto());
        assert_eq!(report.total(), 2);
        assert_eq!(report.valid_count(), 1);
        assert_eq!(
            report.attestations[1].verdict,
            AttestationVerdict::Invalid("attester tick TBID differs from attester TBID".into())
        );
    }

    /// Evidence for R9/D3 (still true under B1): a stamp at chronon N is
    /// signed by pen N, whose key is in the remote's record N, so an
    /// attestation stored with record N-1 cannot verify offline.
    #[test]
    fn inspect_rejects_previous_tick_key() {
        let (local, _) = stamped_server(1);
        let (remote, stamps) = stamped_server(2);
        let stamp = &stamps[1];
        let n = *stamp.foretis().chronon_number();
        let previous = snapshot(&remote)
            .ticks()
            .iter()
            .rev()
            .find(|t| *t.chronon_number() < n)
            .cloned()
            .expect("an earlier remote tick");
        let mut cal = snapshot(&local);
        cal.add_external_attestation(1, attestation(stamp, previous))
            .expect("attach");
        let report = inspect_calendar(&cal, &*crypto());
        assert_eq!(
            report.attestations[0].verdict,
            AttestationVerdict::Invalid(
                "signature does not verify against attester tick key".into()
            )
        );
    }

    #[test]
    fn inspect_rejects_self_attestation() {
        let (local, stamps) = stamped_server(2);
        let mut cal = snapshot(&local);
        let tick = cal
            .tick_at(*stamps[1].foretis().chronon_number())
            .cloned()
            .expect("own tick");
        cal.add_external_attestation(1, attestation(&stamps[1], tick))
            .expect("attach");
        let report = inspect_calendar(&cal, &*crypto());
        assert_eq!(
            report.attestations[0].verdict,
            AttestationVerdict::Invalid("attester is this calendar's own TBID".into())
        );
    }

    #[test]
    fn inspect_unknown_algorithm_is_invalid_not_panic() {
        let (cal, _, _) = calendar_with_attestation();
        let mut json = serde_json::to_value(&cal).expect("to json");
        let ticks = json["ticks"].as_array_mut().expect("ticks");
        let att = ticks
            .iter_mut()
            .find_map(|t| {
                t["external_attestations"]
                    .as_array_mut()
                    .and_then(|a| a.first_mut())
            })
            .expect("attestation");
        att["signature_algorithm"] = serde_json::Value::from("NoSuchAlg");
        let cal: CoreCalendar = serde_json::from_value(json).expect("from json");
        let report = inspect_calendar(&cal, &*crypto());
        assert_eq!(report.invalid_count(), 1);
    }

    #[test]
    fn inspect_empty_calendar_reports_zero() {
        let (local, _) = stamped_server(1);
        let report = inspect_calendar(&snapshot(&local), &*crypto());
        assert_eq!(report.total(), 0);
        assert!(report.to_string().contains("Total attestations: 0"));
    }

    #[test]
    fn no_p2p_flags_means_no_communerd() {
        let c = base();
        assert!(!c.has_p2p_intent());
        assert!(!c.wants_libp2p_swarm());
    }

    #[test]
    fn peer_alone_attaches_communerd_without_swarm() {
        let c = ServeConfig {
            peers: vec!["127.0.0.1:4002".into()],
            ..base()
        };
        assert!(c.has_p2p_intent());
        assert!(!c.wants_libp2p_swarm());
    }

    #[test]
    fn every_libp2p_flag_attaches_communerd_and_starts_swarm() {
        let cases = [
            ServeConfig {
                known_servers: vec!["127.0.0.1:16100".into()],
                ..base()
            },
            ServeConfig {
                p2p_listen: Some("/ip4/127.0.0.1/tcp/16100".into()),
                ..base()
            },
            ServeConfig {
                p2p_dial: vec!["/ip4/127.0.0.1/tcp/16100".into()],
                ..base()
            },
            ServeConfig {
                dht_bootstrap: vec!["/ip4/127.0.0.1/tcp/16100".into()],
                ..base()
            },
        ];
        for c in cases {
            assert!(c.has_p2p_intent(), "{c:?} must attach Communerd (R1)");
            assert!(c.wants_libp2p_swarm(), "{c:?} must start the swarm");
        }
    }
}
