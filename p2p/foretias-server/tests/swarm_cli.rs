//! Swarm CLI acceptance test (LOCAL_SWARM_ENABLEMENT_SPEC.md §3).
//!
//! Unlike Toppoli (in-process servers), this harness launches real
//! `foretias serve` processes through the CLI binary, exactly as an operator or
//! `integration-tests/start_local_peers.py` would. It is the end-to-end gate
//! for the production `serve` path: Communerd attachment, libp2p dialing of
//! `--known-servers` (libp2p host:port, per `CLI_SPECIFIED.md`), DHT
//! self-registration and discovery, cross-peer verification, mutual
//! attestation, and shutdown persistence.
//!
//! Stages are separate test functions so each can be enabled as its stream
//! lands:
//!   (a) `swarm_peers_discover_each_other`            — Stream A (discovery)
//!   (b) `swarm_stamp_on_a_verifies_on_b_and_c`       — Stream B (verify path)
//!   (c) `swarm_calendars_record_external_attestations` — Stream C (attestation)
//!   (d) `swarm_sigterm_persists_calendar`             — Stream A (R6 SIGTERM)
//!       `swarm_survivors_verify_after_peer_loss`      — Stream B (cross verify)
//!
//! Every test is `#[ignore]`d (multi-process, tens of seconds). Run with:
//! `cargo test -p foretias-server --test swarm_cli -- --include-ignored`.
//!
//! Each test uses its own block of ports inside the Local Swarm Enablement
//! Stream A allocation (RPC 6100–6199, P2P 16100–16199) so the stages can run
//! in parallel within this binary. `FORETIAS_SWARM_RPC_BASE` /
//! `FORETIAS_SWARM_P2P_BASE` move the allocation (e.g. to another agent's port
//! block on a shared host); a base whose 100-port allocation overlaps the
//! kernel ephemeral range is refused (outbound sockets would steal listen
//! ports). Every child process gets its own `HOME` so the
//! config file and rolling log are never shared with other runs.

use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_foretias");
const DEFAULT_RPC_BASE: u16 = 6100;
const DEFAULT_P2P_BASE: u16 = 16100;
const PEERS: usize = 3;
/// Short chronon so attestation stages complete within the test budget.
const CHRONON_NS: u64 = 2_000_000_000;
/// Bound on waiting for a `serve` process to accept RPC connections.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
/// Time between spawning `serve` and its first clock chronon, at most.
const STARTUP_SLACK: Duration = Duration::from_secs(6);
/// Bound on waiting for every peer to discover at least one other peer.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(60);

// ── Harness ──────────────────────────────────────────────────────────────────

/// One `foretias serve` child process and its private directories.
struct Peer {
    idx: usize,
    rpc_port: u16,
    p2p_port: u16,
    dir: PathBuf,
    child: Option<Child>,
    /// When the `serve` process was spawned (clock-chronon budget).
    spawned: Instant,
}

impl Peer {
    fn rpc_addr(&self) -> String {
        format!("127.0.0.1:{}", self.rpc_port)
    }

    fn persist_dir(&self) -> PathBuf {
        self.dir.join("persist")
    }

    fn log_path(&self) -> PathBuf {
        self.dir.join("serve.log")
    }

    /// The `serve` stdout/stderr with ANSI colour sequences stripped.
    fn log(&self) -> String {
        strip_ansi(&std::fs::read_to_string(self.log_path()).unwrap_or_default())
    }

    /// TBID hex as printed by the `serve` startup banner (`  TBID   : <hex>`).
    fn tbid_hex(&self) -> Option<String> {
        self.log().lines().find_map(|l| {
            let rest = l.trim_start().strip_prefix("TBID")?;
            Some(rest.trim_start().strip_prefix(':')?.trim().to_string())
        })
    }

    /// RPC addresses of *other* peers this peer has added to its peer pool.
    ///
    /// TODO(stream B): switch to `foretias status --server <rpc>` (`peer_count`)
    /// once the `status` subcommand lands; until then discovery is observed
    /// through the PeerPool's `communerd: peer added` log line, which carries
    /// the added peer's JSON-RPC address. Own address and the empty address
    /// (DHT provider hits without a registration record) are excluded so the
    /// assertion cannot pass vacuously.
    fn discovered_rpc_peers(&self) -> BTreeSet<String> {
        let own = self.rpc_addr();
        self.log()
            .lines()
            .filter(|l| l.contains("communerd: peer added"))
            .filter_map(|l| field_value(l, "peer"))
            .filter(|p| !p.is_empty() && *p != own)
            .collect()
    }

    /// The peer's `foretias status` JSON, or `None` if it cannot be queried.
    fn status(&self) -> Option<serde_json::Value> {
        let o = run_cli(&[
            "status",
            "--server",
            &self.rpc_addr(),
            "--timeout-secs",
            "5",
        ]);
        if !o.status.success() {
            return None;
        }
        serde_json::from_slice(&o.stdout).ok()
    }

    /// TBIDs learned from validated DHT registration records, as reported by
    /// `foretias status` (`discovered_tbids`; excludes the peer's own TBID).
    /// Empty when the peer cannot be queried.
    fn discovered_tbids(&self) -> BTreeSet<String> {
        self.status()
            .and_then(|s| {
                s.get("discovered_tbids")?.as_array().map(|a| {
                    a.iter()
                        .filter_map(|t| t.as_str().map(str::to_string))
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    fn is_running(&mut self) -> bool {
        match self.child.as_mut() {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Send SIGTERM and wait (bounded) for the process to exit.
    fn sigterm_and_wait(&mut self, timeout: Duration) -> Option<ExitStatus> {
        let child = self.child.as_mut()?;
        let status = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .expect("spawn kill");
        assert!(status.success(), "kill -TERM failed for peer {}", self.idx);
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(Some(st)) = child.try_wait() {
                self.child = None;
                return Some(st);
            }
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Persisted calendar JSON written by `TimeFamilyServer::save`.
    fn calendar_json(&self) -> Option<PathBuf> {
        let tbid = self.tbid_hex()?;
        let p = self.persist_dir().join(format!("{tbid}.json"));
        p.exists().then_some(p)
    }
}

/// A set of `serve` processes; every child is killed on drop.
struct Swarm {
    peers: Vec<Peer>,
}

impl Drop for Swarm {
    fn drop(&mut self) {
        for p in &mut self.peers {
            if let Some(mut c) = p.child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

impl Swarm {
    /// Start `n` peers in port block `block` (each block is 10 ports wide).
    ///
    /// Every peer (including peer 0, which exercises self-recognition) is
    /// given `--known-servers 127.0.0.1:<peer 0 P2P port>` and a pinned
    /// `--p2p-listen`. No `--peer` is passed: the peer pool must be filled by
    /// discovery alone.
    fn start(test_name: &str, block: u16, n: usize) -> Self {
        let root = run_dir(test_name);
        let rpc0 = port_base("FORETIAS_SWARM_RPC_BASE", DEFAULT_RPC_BASE) + block * 10;
        let p2p0 = port_base("FORETIAS_SWARM_P2P_BASE", DEFAULT_P2P_BASE) + block * 10;
        let known = format!("127.0.0.1:{p2p0}");
        let mut swarm = Swarm { peers: Vec::new() };
        for idx in 0..n {
            let offset = u16::try_from(idx).expect("peer index fits u16");
            let rpc_port = rpc0 + offset;
            let p2p_port = p2p0 + offset;
            let dir = root.join(format!("peer_{idx}"));
            std::fs::create_dir_all(dir.join("home")).expect("create peer dir");
            let log = File::create(dir.join("serve.log")).expect("create serve.log");
            let log_err = log.try_clone().expect("clone log handle");
            let spawned = Instant::now();
            let child = Command::new(BIN)
                .env("HOME", dir.join("home"))
                .env("NO_COLOR", "1")
                .args([
                    "serve",
                    "--addr",
                    &format!("127.0.0.1:{rpc_port}"),
                    "--chronon-ns",
                    &CHRONON_NS.to_string(),
                    "--persist-path",
                    dir.join("persist").to_str().expect("utf-8 path"),
                    "--p2p-listen",
                    &format!("/ip4/127.0.0.1/tcp/{p2p_port}"),
                    "--known-servers",
                    &known,
                    "--mutually-attest-every-chronons",
                    "1",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::from(log))
                .stderr(Stdio::from(log_err))
                .spawn()
                .expect("spawn foretias serve");
            swarm.peers.push(Peer {
                idx,
                rpc_port,
                p2p_port,
                dir,
                child: Some(child),
                spawned,
            });
            // Stagger joins slightly so peer 0 is listening before others dial.
            std::thread::sleep(Duration::from_millis(300));
        }
        swarm.wait_ready();
        swarm
    }

    /// Wait until every peer logs that its RPC listener is up.
    fn wait_ready(&mut self) {
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        for p in &mut self.peers {
            loop {
                if p.log().contains("TCP listening on") {
                    break;
                }
                assert!(
                    p.is_running(),
                    "peer {} exited during startup; log:\n{}",
                    p.idx,
                    p.log()
                );
                assert!(
                    Instant::now() < deadline,
                    "peer {} not ready within {STARTUP_TIMEOUT:?}; log:\n{}",
                    p.idx,
                    p.log()
                );
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    /// Wait (bounded) until every running peer has discovered ≥1 other peer.
    /// Returns per-peer discovered RPC addresses at the moment of success or
    /// timeout.
    fn wait_discovery(&mut self, timeout: Duration) -> Vec<BTreeSet<String>> {
        let deadline = Instant::now() + timeout;
        loop {
            let found: Vec<BTreeSet<String>> =
                self.peers.iter().map(Peer::discovered_rpc_peers).collect();
            if found.iter().all(|f| !f.is_empty()) || Instant::now() > deadline {
                return found;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn describe(&self) -> String {
        self.peers
            .iter()
            .map(|p| {
                format!(
                    "--- peer {} (rpc {}, p2p {}) {} ---\n{}",
                    p.idx,
                    p.rpc_port,
                    p.p2p_port,
                    p.dir.display(),
                    tail(&p.log(), 60)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// ── CLI client helpers ───────────────────────────────────────────────────────

fn run_cli(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn foretias client command")
}

/// Stamp `message` on `server`, writing the stamp JSON to `out`.
fn stamp(server: &str, message: &str, out: &Path) {
    let o = run_cli(&[
        "stamp",
        "--message",
        message,
        "--server",
        server,
        "--stamp-output",
        out.to_str().expect("utf-8 path"),
    ]);
    assert!(
        o.status.success(),
        "stamp on {server} failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// Run `verify` against `server`; returns the parsed JSON output.
fn verify(server: &str, message: &str, stamp_file: &Path) -> serde_json::Value {
    let o = run_cli(&[
        "verify",
        "--message",
        message,
        "--foretis-file",
        stamp_file.to_str().expect("utf-8 path"),
        "--server",
        server,
    ]);
    assert!(
        o.status.success(),
        "verify on {server} failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    serde_json::from_slice(&o.stdout).expect("verify prints JSON")
}

/// Run `verify-with-proof` against `server`; returns the parsed JSON output.
fn verify_with_proof(server: &str, message: &str, stamp_file: &Path) -> serde_json::Value {
    let o = run_cli(&[
        "verify-with-proof",
        "--message",
        message,
        "--foretis-file",
        stamp_file.to_str().expect("utf-8 path"),
        "--server",
        server,
    ]);
    assert!(
        o.status.success(),
        "verify-with-proof on {server} failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    serde_json::from_slice(&o.stdout).expect("verify-with-proof prints JSON")
}

/// Total attestations reported by `inspect-attestations` for `calendar`.
fn attestation_count(calendar: &Path) -> u64 {
    let o = run_cli(&[
        "inspect-attestations",
        "--calendar",
        calendar.to_str().expect("utf-8 path"),
    ]);
    let out = strip_ansi(&String::from_utf8_lossy(&o.stdout));
    out.lines()
        .find_map(|l| l.strip_prefix("Total attestations:"))
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or_else(|| panic!("inspect-attestations output unparseable:\n{out}"))
}

/// Chronon facts of one persisted calendar.
///
/// Human definition (2026-12-28): "A Chronon has always been the smallest unit
/// of time for a time being. Between clock ticks, every single event is signed
/// to that chronon." Under B1 (CHRONON_SYNCHRONICITY_SPEC §8.2) an oscillator
/// family's chain grows by clock ticks only; stamps are signed to the open
/// chronon and record k+1 commits pen k's stamp count, so a record's
/// `chronon_stamp_count` no longer tells clock records from stamp-minted ones
/// (there are none).
#[derive(Debug, Clone)]
struct ChrononSplit {
    /// Records in the chain (every one a clock chronon for an oscillator family).
    chain_len: u64,
    /// Chronon numbers form `1..=chain_len` with no gap.
    contiguous: bool,
    /// Stamps committed by the chain (sum of `chronon_stamp_count`).
    stamps_committed: u64,
    /// Largest committed count of one chronon.
    max_stamps_per_chronon: u64,
    /// External attestations recorded on this calendar's records.
    attestations: u64,
    /// Echoes of the remote stamps recorded as external attestations.
    attestation_echoes: Vec<String>,
}

/// Read a persisted calendar's chronon facts.
fn chronon_split(calendar: &Path) -> ChrononSplit {
    let bytes = std::fs::read(calendar).expect("read persisted calendar");
    let json: serde_json::Value = serde_json::from_slice(&bytes).expect("calendar is JSON");
    let ticks = json["ticks"]
        .as_array()
        .expect("calendar has a ticks array");
    let numbers: Vec<u64> = ticks
        .iter()
        .map(|t| t["tick_number"].as_u64().expect("tick_number"))
        .collect();
    let counts: Vec<u64> = ticks
        .iter()
        .map(|t| {
            t["chronon_stamp_count"]
                .as_u64()
                .expect("chronon_stamp_count")
        })
        .collect();
    let attestation_echoes: Vec<String> = ticks
        .iter()
        .flat_map(|t| {
            t["external_attestations"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .map(|a| {
            a["foretis"]["echo"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    ChrononSplit {
        chain_len: numbers.len() as u64,
        contiguous: numbers.iter().copied().eq(1..=numbers.len() as u64),
        stamps_committed: counts.iter().sum(),
        max_stamps_per_chronon: counts.iter().copied().max().unwrap_or(0),
        attestations: attestation_echoes.len() as u64,
        attestation_echoes,
    }
}

// ── Small utilities ──────────────────────────────────────────────────────────

/// Port allocation base from `var`, or `default` when unset.
///
/// Panics when the allocation overlaps the kernel ephemeral port range: an
/// outbound socket (another peer's dial, the CLI client) can be handed a port
/// in that range before the peer that should listen there binds it, and the
/// peer then fails to start (3 of 6 finalize runs on 47400–47599 did).
fn port_base(var: &str, default: u16) -> u16 {
    let base = match std::env::var(var) {
        Ok(v) => v
            .parse()
            .unwrap_or_else(|e| panic!("{var}={v} is not a port: {e}")),
        Err(_) => default,
    };
    if let Some((lo, hi)) = ephemeral_port_range() {
        assert!(
            !overlaps(base, ALLOCATION_WIDTH, (lo, hi)),
            "{var}={base}: ports {base}..{} overlap the kernel ephemeral range {lo}-{hi} \
             (/proc/sys/net/ipv4/ip_local_port_range); choose a base below {lo}",
            u32::from(base) + u32::from(ALLOCATION_WIDTH) - 1
        );
    }
    base
}

/// Ports one port-base allocation spans (port blocks of 10, see `Swarm::start`).
const ALLOCATION_WIDTH: u16 = 100;

/// Kernel ephemeral (outbound) port range, where the OS exposes it.
fn ephemeral_port_range() -> Option<(u16, u16)> {
    let text = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").ok()?;
    let mut bounds = text.split_whitespace().map(str::parse::<u16>);
    Some((bounds.next()?.ok()?, bounds.next()?.ok()?))
}

/// Whether `width` ports from `base` intersect the inclusive range `lo..=hi`.
fn overlaps(base: u16, width: u16, (lo, hi): (u16, u16)) -> bool {
    let (start, end) = (u32::from(base), u32::from(base) + u32::from(width));
    start <= u32::from(hi) && end > u32::from(lo)
}

#[test]
fn default_port_blocks_stay_below_the_ephemeral_range() {
    assert!(overlaps(47400, ALLOCATION_WIDTH, (32768, 60999)));
    assert!(overlaps(32700, ALLOCATION_WIDTH, (32768, 60999)));
    assert!(!overlaps(32668, ALLOCATION_WIDTH, (32768, 60999)));
    assert!(!overlaps(61000, ALLOCATION_WIDTH, (32768, 60999)));
    // Linux default (32768-60999) and the IANA range (49152-65535). The live
    // host range is checked where it matters, in `port_base`, so this test
    // stays host-independent.
    for range in [(32768, 60999), (49152, 65535)] {
        for base in [DEFAULT_RPC_BASE, DEFAULT_P2P_BASE] {
            assert!(
                !overlaps(base, ALLOCATION_WIDTH, range),
                "{base} vs {range:?}"
            );
        }
    }
}

fn run_dir(test_name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("swarm_cli")
        .join(format!("{test_name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create run dir");
    dir
}

/// Remove ANSI CSI escape sequences (`ESC [ ... letter`).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Extract `key=value` (unquoted, whitespace-terminated) from a tracing line.
fn field_value(line: &str, key: &str) -> Option<String> {
    let needle = format!(" {key}=");
    let start = line.find(&needle)? + needle.len();
    let rest = &line[start..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    Some(rest[..end].trim_matches('"').to_string())
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

// ── Stage (a): discovery ─────────────────────────────────────────────────────

#[test]
#[ignore = "swarm: multi-process ~60s"]
fn swarm_peers_discover_each_other() {
    // Real discovery: every peer is told only about peer 0 (no `--peer`), so
    // every TBID a peer learns comes from a signed DHT registration record.
    // Required: full mesh — every peer learns every other peer's TBID
    // (including peers 1 and 2, never told about each other). D8: each family
    // has its own registration key, found through registry provider records.
    let swarm = Swarm::start("discovery", 0, PEERS);
    let tbids: Vec<String> = swarm
        .peers
        .iter()
        .map(|p| {
            let status = p
                .status()
                .expect("`foretias status` answers once RPC is up");
            let tbid = status["tbid"].as_str().expect("status.tbid").to_string();
            assert_eq!(p.tbid_hex().as_deref(), Some(tbid.as_str()), "banner TBID");
            tbid
        })
        .collect();
    let started = Instant::now();
    let deadline = started + DISCOVERY_TIMEOUT;
    let (found, ok) = loop {
        let found: Vec<BTreeSet<String>> = swarm.peers.iter().map(Peer::discovered_tbids).collect();
        let ok = found.iter().enumerate().all(|(i, f)| {
            tbids
                .iter()
                .enumerate()
                .all(|(j, t)| i == j || f.contains(t))
        });
        if ok || Instant::now() > deadline {
            break (found, ok);
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    eprintln!(
        "discovery loop ended after {:?} (full mesh = {ok})",
        started.elapsed()
    );
    for (p, f) in swarm.peers.iter().zip(&found) {
        eprintln!("peer {} discovered {} TBIDs", p.idx, f.len());
    }
    assert!(
        ok,
        "full-mesh discovery failed within {DISCOVERY_TIMEOUT:?}: tbids = {tbids:?}, \
         discovered = {found:?}\n{}",
        swarm.describe()
    );
}

// ── Stage (b): cross-peer verification ───────────────────────────────────────

#[test]
#[ignore = "swarm: multi-process ~60s"]
fn swarm_stamp_on_a_verifies_on_b_and_c() {
    let mut swarm = Swarm::start("verify", 1, PEERS);
    let found = swarm.wait_discovery(DISCOVERY_TIMEOUT);
    assert!(
        found.iter().all(|f| !f.is_empty()),
        "discovery prerequisite failed: {found:?}\n{}",
        swarm.describe()
    );
    let msg = "swarm-cli stage b";
    let stamp_file = swarm.peers[0].dir.join("stamp_b.json");
    stamp(&swarm.peers[0].rpc_addr(), msg, &stamp_file);
    for p in &swarm.peers[1..] {
        let v = verify(&p.rpc_addr(), msg, &stamp_file);
        assert_eq!(
            v.get("valid"),
            Some(&serde_json::Value::Bool(true)),
            "verify on peer {} must be valid: {v}",
            p.idx
        );
        let r = verify_with_proof(&p.rpc_addr(), msg, &stamp_file);
        assert_eq!(
            r.get("verified"),
            Some(&serde_json::Value::Bool(true)),
            "verify-with-proof on peer {} must be verified: {r}",
            p.idx
        );
    }
}

// ── Stage (c): mutual attestation ────────────────────────────────────────────

#[test]
#[ignore = "swarm: multi-process ~60s"]
fn swarm_calendars_record_external_attestations() {
    const CHRONONS: u64 = 10;
    const BURST: u64 = 30;
    let mut swarm = Swarm::start("attest", 2, PEERS);
    let found = swarm.wait_discovery(DISCOVERY_TIMEOUT);
    assert!(
        found.iter().all(|f| !f.is_empty()),
        "discovery prerequisite failed: {found:?}\n{}",
        swarm.describe()
    );
    // A stamp burst on peer 0: under B1 it must not grow the chain.
    let burst_dir = run_dir("attest_burst");
    std::fs::create_dir_all(&burst_dir).expect("burst dir");
    let rpc0 = swarm.peers[0].rpc_addr();
    for i in 0..BURST {
        stamp(
            &rpc0,
            &format!("burst-{i}"),
            &burst_dir.join(format!("s{i}.json")),
        );
    }
    std::thread::sleep(Duration::from_nanos(CHRONON_NS * CHRONONS));
    // Shutdown persists each calendar (R6) so inspect-attestations can read it.
    let mut lifetimes = Vec::with_capacity(swarm.peers.len());
    for p in &mut swarm.peers {
        let st = p.sigterm_and_wait(Duration::from_secs(20));
        assert!(st.is_some(), "peer {} did not exit on SIGTERM", p.idx);
        lifetimes.push(p.spawned.elapsed());
    }
    for (p, lifetime) in swarm.peers.iter().zip(&lifetimes) {
        let cal = p
            .calendar_json()
            .unwrap_or_else(|| panic!("peer {} calendar not persisted", p.idx));
        let n = attestation_count(&cal);
        assert!(
            n >= 1,
            "peer {} calendar must hold ≥1 external attestation after {CHRONONS} chronons, got {n}",
            p.idx
        );
        let split = chronon_split(&cal);
        // B1: chain length = clock chronons elapsed (± 1), whatever the stamp
        // volume (attestation stamps, peers' stamp requests, the burst).
        let elapsed_chronons = (lifetime.as_nanos() / u128::from(CHRONON_NS)) as u64;
        let startup_chronons = STARTUP_SLACK.as_nanos() as u64 / CHRONON_NS;
        eprintln!(
            "peer {}: lifetime {:.1}s elapsed_chronons={elapsed_chronons} chain={} \
             stamps_committed={} max_stamps_per_chronon={} attestations={}",
            p.idx,
            lifetime.as_secs_f64(),
            split.chain_len,
            split.stamps_committed,
            split.max_stamps_per_chronon,
            split.attestations
        );
        assert!(
            split.contiguous,
            "peer {}: chronon numbers have gaps",
            p.idx
        );
        assert!(
            split.chain_len <= elapsed_chronons + 1,
            "peer {}: chain {} exceeds clock chronons {elapsed_chronons} + 1: stamps mint chronons",
            p.idx,
            split.chain_len
        );
        assert!(
            split.chain_len + 1 + startup_chronons >= elapsed_chronons,
            "peer {}: chain {} far below clock chronons {elapsed_chronons}",
            p.idx,
            split.chain_len
        );
        // At most one scheduled attestation (and so one recorded remote
        // stamp) per clock chronon with --mutually-attest-every-chronons 1.
        assert!(
            split.attestations <= split.chain_len + 1,
            "peer {}: {split:?} records more attestations than clock chronons",
            p.idx
        );
        let unique: BTreeSet<&String> = split.attestation_echoes.iter().collect();
        assert_eq!(
            unique.len(),
            split.attestation_echoes.len(),
            "peer {}: attestation echoes must be unique per attempt",
            p.idx
        );
        if p.idx == 0 {
            assert!(
                split.stamps_committed >= BURST,
                "peer 0: {} stamps committed, burst alone was {BURST}",
                split.stamps_committed
            );
        }
    }
}

// ── Stage (d): peer loss and shutdown persistence ────────────────────────────

#[test]
#[ignore = "swarm: multi-process ~60s"]
fn swarm_sigterm_persists_calendar() {
    let mut swarm = Swarm::start("sigterm", 3, PEERS);
    // Let a few chronons accumulate so there is something to persist.
    std::thread::sleep(Duration::from_nanos(CHRONON_NS * 3));
    let victim = &mut swarm.peers[2];
    assert!(victim.tbid_hex().is_some(), "banner must print the TBID");
    // `<tbid>.json` may already exist (stamp handlers also save), so tie the
    // evidence to the signal: a clean exit, the SIGTERM shutdown line, and a
    // calendar file written at or after the moment the signal was sent.
    let signalled_at = SystemTime::now();
    let status = victim.sigterm_and_wait(Duration::from_secs(20));
    let log = victim.log();
    assert!(
        status.is_some_and(|s| s.success()),
        "SIGTERM'd serve must exit cleanly (got {status:?}); log tail:\n{}",
        tail(&log, 40)
    );
    assert!(
        log.contains("Shutting down (SIGTERM)"),
        "SIGTERM must take the graceful shutdown path; log tail:\n{}",
        tail(&log, 40)
    );
    let cal = victim.calendar_json().unwrap_or_else(|| {
        panic!(
            "SIGTERM'd peer must persist its calendar to {}; log tail:\n{}",
            victim.persist_dir().display(),
            tail(&log, 40)
        )
    });
    let written = std::fs::metadata(&cal)
        .and_then(|m| m.modified())
        .expect("calendar mtime");
    assert!(
        written >= signalled_at,
        "calendar must be (re)written by the SIGTERM shutdown, mtime {written:?} < signal {signalled_at:?}"
    );
    // Survivors keep running.
    for p in &mut swarm.peers[..2] {
        assert!(p.is_running(), "peer {} must survive peer loss", p.idx);
    }
}

#[test]
#[ignore = "swarm: multi-process ~60s"]
fn swarm_survivors_verify_after_peer_loss() {
    let mut swarm = Swarm::start("survivors", 4, PEERS);
    let found = swarm.wait_discovery(DISCOVERY_TIMEOUT);
    assert!(
        found.iter().all(|f| !f.is_empty()),
        "discovery prerequisite failed: {found:?}\n{}",
        swarm.describe()
    );
    let msg = "swarm-cli stage d";
    let stamp_file = swarm.peers[0].dir.join("stamp_d.json");
    stamp(&swarm.peers[0].rpc_addr(), msg, &stamp_file);
    let st = swarm.peers[2].sigterm_and_wait(Duration::from_secs(20));
    assert!(st.is_some(), "peer 2 did not exit on SIGTERM");
    for p in &swarm.peers[..2] {
        let v = verify(&p.rpc_addr(), msg, &stamp_file);
        assert_eq!(
            v.get("valid"),
            Some(&serde_json::Value::Bool(true)),
            "survivor peer {} must still verify: {v}",
            p.idx
        );
    }
}
