#!/usr/bin/env python3
"""
Foretias Local Peer Manager — Interactive peer spawning and control.

Spawns N `foretias serve` processes and provides an interactive REPL for
managing them: status, stats, peers, kill-random, kill-tbid, stamp, verify,
verify-with-proof, shutdown.

Each peer gets:
  - an RPC (Noise_XX + JSON-RPC) port:   --port-base + index
  - a pinned libp2p listen port:         --p2p-port-base + index
    (passed as --p2p-listen /ip4/127.0.0.1/tcp/<port>)
  - --known-servers pointing at the libp2p host:port of the first
    --bootstrap-count peers (never itself). Per CLI_SPECIFIED.md the
    known-servers address is dialed via libp2p, so it is a P2P port,
    NOT an RPC port.

A background stats thread tails peer logs for ERROR/WARN level lines and
tick counts, printing periodic summaries to stderr.

Peers are always shut down when the script exits: on `shutdown`, stdin EOF,
Ctrl-C, SIGTERM/SIGHUP, or an unexpected exception. Shutdown sends SIGINT
first (serve persists its calendar on SIGINT), then escalates to SIGTERM and
finally SIGKILL after timeouts.
"""

import argparse
import atexit
import concurrent.futures
import json
import os
import random
import re
import shlex
import signal
import statistics
import subprocess
import sys
import threading
import time


# ── Configuration ────────────────────────────────────────────────────────────

DEFAULT_PEERS = 50
DEFAULT_PORT_BASE = 5000
# P2P ports start well away from the RPC block so that hundreds of peers fit
# in both ranges without overlap (5000+N RPC, 20000+N P2P). Both blocks must
# stay below the kernel ephemeral range (Linux default 32768-60999): an
# outbound socket handed a port there before its peer binds it makes that peer
# fail to start. _parse_args refuses overlapping blocks.
DEFAULT_P2P_PORT_BASE = 20000
DEFAULT_BOOTSTRAP_COUNT = 3
DEFAULT_CHRONON_NS = 1_000_000_000  # 1 second
DEFAULT_DHT_NAMESPACE = "howto-demo"
DEFAULT_STATS_INTERVAL = 10  # seconds between stat prints
DEFAULT_STARTUP_TIMEOUT = 60.0  # seconds to wait for all peers to listen
STATS_POLL_INTERVAL = 3  # seconds between log polling
BATCH_SIZE = 10
BATCH_DELAY = 0.5  # seconds between batches
DEFAULT_PERSIST_BASE = "/tmp/foretias-local-peers-{pid}"
CLI_TIMEOUT = 30  # seconds for a single stamp/verify/status CLI call
SIGINT_GRACE = 10.0  # seconds to wait after SIGINT before SIGTERM
SIGTERM_GRACE = 3.0  # seconds to wait after SIGTERM before SIGKILL

# Flags the spawned `serve` command line relies on; a binary lacking them is stale.
REQUIRED_SERVE_FLAGS = ("--p2p-listen", "--known-servers")

LISTENING_RE = re.compile(r"TimeFamilyServer TCP listening on")
ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
# tracing fmt layout: "<timestamp> <LEVEL> message..."
LEVEL_RE = re.compile(r"^\S+\s+(ERROR|WARN|INFO|DEBUG|TRACE)\s")
PANIC_RE = re.compile(r"panicked at")
TICK_RE = re.compile(r"Tick\s+#?(\d+)")

# Log lines that are emitted at ERROR/WARN level for normal, expected events.
# They are counted separately as "benign" rather than as errors/warnings.
BENIGN_PATTERNS = [
    # A CLI client (stamp/verify/status) closed its connection after its reply.
    re.compile(r"read error: IO error: early eof"),
    re.compile(r"connection error: IO error: early eof"),
    # No other peer subscribed to the heartbeat gossip topic yet.
    re.compile(r"NoPeersSubscribedToTopic"),
]


def strip_ansi(s):
    return ANSI_RE.sub("", s)


def classify_log_line(line):
    """Classify one peer log line: 'error', 'warning', 'benign' or None."""
    clean = strip_ansi(line).rstrip("\n")
    if PANIC_RE.search(clean):
        return "error"
    m = LEVEL_RE.match(clean)
    if not m or m.group(1) not in ("ERROR", "WARN"):
        return None
    if any(p.search(clean) for p in BENIGN_PATTERNS):
        return "benign"
    return "error" if m.group(1) == "ERROR" else "warning"


# ── Binary Discovery ─────────────────────────────────────────────────────────

def _binary_supports_flags(path, flags):
    """Check if a binary's `serve --help` mentions every given flag."""
    try:
        result = subprocess.run(
            [path, "serve", "--help"], capture_output=True, text=True, timeout=10
        )
    except (OSError, subprocess.SubprocessError):
        return False
    text = result.stdout + result.stderr
    return all(f in text for f in flags)


def _cargo_target_dir(p2p_dir):
    """Ask cargo for the workspace target directory; None on any failure."""
    try:
        result = subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps"],
            cwd=p2p_dir, capture_output=True, text=True, timeout=60,
        )
        if result.returncode != 0:
            return None
        return json.loads(result.stdout).get("target_directory")
    except (OSError, subprocess.SubprocessError, ValueError):
        return None


def find_foretias_binary(binary_path):
    """Find the foretias binary, preferring release over debug.

    Search order: --binary, $CARGO_TARGET_DIR, `cargo metadata`
    target_directory (run from p2p/), then p2p/target. Binaries whose
    `serve --help` lacks the flags this script passes are skipped as stale.
    """
    if binary_path:
        if os.path.isfile(binary_path) and os.access(binary_path, os.X_OK):
            return binary_path
        print(f"ERROR: --binary {binary_path} is not an executable file", file=sys.stderr)
        sys.exit(1)

    repo_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    p2p_dir = os.path.join(repo_root, "p2p")

    target_dirs = []
    env_dir = os.environ.get("CARGO_TARGET_DIR")
    if env_dir:
        target_dirs.append(env_dir)
    meta_dir = _cargo_target_dir(p2p_dir)
    if meta_dir:
        target_dirs.append(meta_dir)
    target_dirs.append(os.path.join(p2p_dir, "target"))

    candidates = []
    for d in target_dirs:
        for profile in ("release", "debug"):
            path = os.path.join(d, profile, "foretias")
            if path not in candidates:
                candidates.append(path)

    for path in candidates:
        if not (os.path.isfile(path) and os.access(path, os.X_OK)):
            continue
        if _binary_supports_flags(path, REQUIRED_SERVE_FLAGS):
            return path
        print(
            f"  (skipping {path} — stale build, missing one of {REQUIRED_SERVE_FLAGS})",
            file=sys.stderr,
        )

    print(
        "ERROR: foretias binary not found or all binaries are stale.\n"
        f"  Searched: {', '.join(candidates)}\n"
        f"  Run: cd {p2p_dir} && cargo build --release -p foretias-server\n"
        "  Or specify: --binary /path/to/foretias",
        file=sys.stderr,
    )
    sys.exit(1)


# ── Peer Spawning ────────────────────────────────────────────────────────────

def peer_is_running(peer):
    """True if the peer process has not exited (reaps zombies via poll)."""
    proc = peer.get("process")
    if proc is None:
        return False
    return proc.poll() is None


def build_serve_cmd(args, binary, i, peer_persist):
    """Command line for peer #i."""
    rpc_port = args.port_base + i
    p2p_port = args.p2p_port_base + i
    # Bootstrap set: libp2p host:port of the first K peers, excluding self
    # (the binary's self-dial filter compares against the RPC address, so a
    # peer's own P2P address must not be listed).
    known_idx = [j for j in range(min(args.bootstrap_count, args.peers)) if j != i]
    if not known_idx and args.peers > 1:
        # With --bootstrap-count 1, peer 0 would otherwise know nobody and
        # never self-register; point it at peer 1 instead.
        known_idx = [1]
    known = [f"127.0.0.1:{args.p2p_port_base + j}" for j in known_idx]
    cmd = [
        binary,
        "serve",
        "--addr", f"127.0.0.1:{rpc_port}",
        "--persist-path", peer_persist,
        "--chronon-ns", str(args.chronon_ns),
        "--p2p-listen", f"/ip4/127.0.0.1/tcp/{p2p_port}",
        "--dht-namespace", args.dht_namespace,
        "--mutually-attest-every-chronons", str(args.attest_every),
    ]
    for addr in known:
        cmd.extend(["--known-servers", addr])
    return cmd, rpc_port, p2p_port


def _wait_until_listening(peers, timeout):
    """Wait until every peer logged its RPC listening line, or exited."""
    deadline = time.time() + timeout
    pending = [p for p in peers]
    while pending and time.time() < deadline:
        still = []
        for p in pending:
            if not peer_is_running(p):
                p["alive"] = False
                p["exited_at_startup"] = True
                continue
            try:
                with open(p["log_path"], "r", errors="replace") as f:
                    if LISTENING_RE.search(f.read()):
                        continue
            except OSError:
                pass
            still.append(p)
        pending = still
        if pending:
            time.sleep(0.25)
    return pending


def spawn_peers(args, binary, peers, persist_base):
    """Spawn N peer processes, appending each to `peers` as soon as it starts
    (so the shutdown path can always see every spawned process)."""
    total_batches = (args.peers + BATCH_SIZE - 1) // BATCH_SIZE
    for batch_idx in range(total_batches):
        start = batch_idx * BATCH_SIZE
        end = min(start + BATCH_SIZE, args.peers)

        for i in range(start, end):
            peer_persist = os.path.join(persist_base, f"peer_{i}")
            os.makedirs(peer_persist, exist_ok=True)
            log_path = os.path.join(peer_persist, "server.log")
            cmd, rpc_port, p2p_port = build_serve_cmd(args, binary, i, peer_persist)

            try:
                with open(log_path, "w") as log_f:
                    # setsid: a terminal Ctrl-C reaches only this script, which
                    # then shuts the peers down in order (see shutdown_peers).
                    proc = subprocess.Popen(
                        cmd, stdout=log_f, stderr=subprocess.STDOUT,
                        stdin=subprocess.DEVNULL, start_new_session=True,
                    )
            except OSError as e:
                print(f"  WARNING: Failed to start peer #{i}: {e}", file=sys.stderr)
                continue
            peers.append({
                "index": i,
                "tbid": "",
                "tbn": "",
                "rpc_port": rpc_port,
                "p2p_port": p2p_port,
                "pid": proc.pid,
                "alive": True,
                "killed": False,
                "exited_at_startup": False,
                "persist_path": peer_persist,
                "log_path": log_path,
                "chronon_ns": args.chronon_ns,
                "ticks": 0,
                "start_time": time.time(),
                "process": proc,
                "cmd": cmd,
            })

        if batch_idx < total_batches - 1:
            time.sleep(BATCH_DELAY)

    # Readiness: wait for each peer's own "listening" log line. We do NOT
    # probe the Noise port with a bare TCP connect — that produces a spurious
    # "noise handshake failed: early eof" in every peer log.
    print("  Waiting for peers to start listening...", file=sys.stderr)
    not_ready = _wait_until_listening(peers, args.startup_timeout)
    for p in not_ready:
        print(
            f"  WARNING: peer #{p['index']} not listening after "
            f"{args.startup_timeout:.0f}s (log: {p['log_path']})",
            file=sys.stderr,
        )

    for peer in peers:
        _parse_peer_startup(peer)
        if peer["exited_at_startup"]:
            print(
                f"  WARNING: peer #{peer['index']} exited during startup "
                f"(code {peer['process'].returncode}); see {peer['log_path']}",
                file=sys.stderr,
            )

    alive_count = sum(1 for p in peers if p["alive"])
    print(f"  Spawned {len(peers)} peers, {alive_count} alive.", file=sys.stderr)
    if peers:
        p0 = peers[0]
        print(
            f"  Persist base   : {persist_base}\n"
            f"  Stamps dir     : {os.path.join(persist_base, 'stamps')}\n"
            f"  First peer log : {p0['log_path']}\n"
            f"  First peer cmd : {shlex.join(p0['cmd'])}\n"
            f"  File logs      : ~/.local/share/foretias/log/ (tracing file layer)",
            file=sys.stderr,
        )


def _parse_peer_startup(peer):
    """Parse TBID, TBN and latest tick from the peer's startup output."""
    try:
        with open(peer["log_path"], "r", errors="replace") as f:
            content = strip_ansi(f.read())
    except OSError:
        return

    m_tbid = re.search(r"^\s*TBID\s*:\s*([0-9a-fA-F]+)", content, re.MULTILINE)
    if m_tbid:
        peer["tbid"] = m_tbid.group(1)

    m_tbn = re.search(r"^\s*TBN\s*:\s*(\S+)", content, re.MULTILINE)
    if m_tbn:
        peer["tbn"] = m_tbn.group(1)

    ticks = [int(t) for t in TICK_RE.findall(content)]
    if ticks:
        peer["ticks"] = max(ticks)


# ── Stats Thread ─────────────────────────────────────────────────────────────

class StatsGatherer:
    """Background thread that tails peer logs and tracks errors/warnings/ticks.

    Only lines at ERROR/WARN level (or panics) are counted. Known-benign
    lines (normal client disconnects, etc.) are counted as 'benign'.
    """

    def __init__(self, peers, interval, stop_event):
        self.peers = peers
        self.interval = interval
        self.stop_event = stop_event
        self.lock = threading.Lock()
        self.thread = threading.Thread(target=self._run, daemon=True)

        self.per_peer = {}
        for p in peers:
            self.per_peer[p["index"]] = {
                "errors": 0,
                "warnings": 0,
                "benign": 0,
                "last_tick": p["ticks"],
                "last_log_pos": 0,
            }

        self.start_time = time.time()
        self.aggregate_errors = 0
        self.aggregate_warnings = 0
        self.aggregate_benign = 0

    def start(self):
        self.thread.start()

    def _run(self):
        last_print = time.time()
        while not self.stop_event.is_set():
            self._poll_all()
            now = time.time()
            if self.interval > 0 and (now - last_print) >= self.interval:
                self._print_summary()
                last_print = now
            self.stop_event.wait(STATS_POLL_INTERVAL)

    def _poll_all(self):
        with self.lock:
            for p in self.peers:
                idx = p["index"]
                state = self.per_peer[idx]
                lp = p["log_path"]
                try:
                    sz = os.path.getsize(lp)
                except OSError:
                    continue
                if sz <= state["last_log_pos"]:
                    continue

                try:
                    with open(lp, "r", errors="replace") as f:
                        f.seek(state["last_log_pos"])
                        new_lines = f.readlines()
                        state["last_log_pos"] = f.tell()
                except OSError:
                    continue

                for line in new_lines:
                    kind = classify_log_line(line)
                    if kind == "error":
                        state["errors"] += 1
                        self.aggregate_errors += 1
                    elif kind == "warning":
                        state["warnings"] += 1
                        self.aggregate_warnings += 1
                    elif kind == "benign":
                        state["benign"] += 1
                        self.aggregate_benign += 1
                    mt = TICK_RE.search(line)
                    if mt:
                        t = int(mt.group(1))
                        if t > state["last_tick"]:
                            state["last_tick"] = t
                            p["ticks"] = t

    def _print_summary(self):
        with self.lock:
            elapsed = time.time() - self.start_time
            alive = sum(1 for p in self.peers if p["alive"])
            total = len(self.peers)

            highest_tick = 0
            highest_peer = -1
            for p in self.peers:
                if p["ticks"] > highest_tick:
                    highest_tick = p["ticks"]
                    highest_peer = p["index"]

            avg_tps = 0.0
            if elapsed > 0 and alive > 0:
                avg_tps = highest_tick / elapsed

            msg = (
                f"\r--- Live Stats (elapsed {int(elapsed)}s) ---\n"
                f"  Alive: {alive}/{total}  |  Errors: {self.aggregate_errors}  |  "
                f"Warnings: {self.aggregate_warnings}  |  Benign: {self.aggregate_benign}\n"
                f"  Avg ticks/sec: {avg_tps:.1f}  |  Highest tick: {highest_tick} (peer #{highest_peer})\n"
            )
            sys.stderr.write(msg + "\n")
            sys.stderr.flush()

    def poll_now(self):
        self._poll_all()

    def get_stats_snapshot(self):
        """Return a snapshot of current stats for the REPL."""
        with self.lock:
            result = {}
            for p in self.peers:
                idx = p["index"]
                result[idx] = dict(self.per_peer[idx])
            return {
                "aggregate_errors": self.aggregate_errors,
                "aggregate_warnings": self.aggregate_warnings,
                "aggregate_benign": self.aggregate_benign,
                "per_peer": result,
            }


# ── Session state ────────────────────────────────────────────────────────────

class Session:
    """Everything the REPL and the shutdown path need."""

    def __init__(self, binary, persist_base):
        self.binary = binary
        self.persist_base = persist_base
        self.stamps_dir = os.path.join(persist_base, "stamps")
        self.peers = []
        self.start_time = time.time()
        self.stamps_made = 0
        self.stamps_failed = 0
        self.verifies_done = 0
        self.verifies_valid = 0
        self.last_stamp_file = None
        self.stop_event = threading.Event()
        self.stats = None
        self._shutdown_lock = threading.Lock()
        self._shut_down = False
        self._status_supported = None

    def find_peer_by_port(self, port):
        for p in self.peers:
            if p["rpc_port"] == port:
                return p
        return None


# ── REPL Commands ────────────────────────────────────────────────────────────

def refresh_liveness(peers):
    for p in peers:
        if p["alive"] and not peer_is_running(p):
            p["alive"] = False


def cmd_status(session):
    """Print status table of all peers."""
    refresh_liveness(session.peers)
    if session.stats is not None:
        session.stats.poll_now()
    header = (
        f"{'Idx':>4}  {'TBID':>16}  {'RPC':>6}  {'P2P':>6}  {'Alive':>6}  {'Ticks':>6}"
    )
    print(header)
    print("-" * len(header))
    for p in sorted(session.peers, key=lambda x: x["index"]):
        tbid_short = p["tbid"][:16] if p["tbid"] else "--------"
        alive = "YES" if p["alive"] else ("KILLED" if p["killed"] else "NO")
        print(
            f"{p['index']:>4}  {tbid_short:>16}  {p['rpc_port']:>6}  {p['p2p_port']:>6}  "
            f"{alive:>6}  {p['ticks']:>6}"
        )


def cmd_stats(session):
    """Print full per-peer stats breakdown."""
    session.stats.poll_now()
    snapshot = session.stats.get_stats_snapshot()
    print(
        f"\nAggregate: errors={snapshot['aggregate_errors']} "
        f"warnings={snapshot['aggregate_warnings']} "
        f"benign={snapshot['aggregate_benign']}\n"
    )
    header = f"{'Idx':>4}  {'Errors':>6}  {'Warns':>6}  {'Benign':>6}  {'Ticks':>6}  {'TBID':>16}"
    print(header)
    print("-" * len(header))
    for p in sorted(session.peers, key=lambda x: x["index"]):
        idx = p["index"]
        ps = snapshot["per_peer"].get(idx, {})
        tbid_short = p["tbid"][:16] if p["tbid"] else "--------"
        print(
            f"{idx:>4}  {ps.get('errors', 0):>6}  {ps.get('warnings', 0):>6}  "
            f"{ps.get('benign', 0):>6}  {ps.get('last_tick', p['ticks']):>6}  {tbid_short:>16}"
        )


def stop_peer(peer, first_signal=signal.SIGINT):
    """Stop one peer: first_signal, then SIGTERM, then SIGKILL; always reaps.

    serve persists its calendar on SIGINT, so SIGINT is the default first
    signal. Returns the signal name that finally stopped it (or None if it
    had already exited).
    """
    proc = peer.get("process")
    if proc is None or proc.poll() is not None:
        peer["alive"] = False
        return None
    ladder = [(first_signal, SIGINT_GRACE)]
    if first_signal != signal.SIGTERM:
        ladder.append((signal.SIGTERM, SIGTERM_GRACE))
    ladder.append((signal.SIGKILL, SIGTERM_GRACE))
    used = None
    for sig, grace in ladder:
        try:
            # Peers are session leaders (start_new_session), so pgid == pid.
            os.killpg(proc.pid, sig)
        except ProcessLookupError:
            break
        except PermissionError:
            proc.send_signal(sig)
        used = sig
        try:
            proc.wait(timeout=grace)
            break
        except subprocess.TimeoutExpired:
            continue
    peer["alive"] = False
    return signal.Signals(used).name if used is not None else None


def _kill_peers(targets):
    """User-requested kill (simulated node loss): SIGTERM, escalate to SIGKILL."""
    threads = []
    for p in targets:
        p["killed"] = True
        t = threading.Thread(target=stop_peer, args=(p, signal.SIGTERM))
        t.start()
        threads.append(t)
    for t in threads:
        t.join()


def cmd_kill_random(session, n_or_pct_str):
    """Kill N random alive peers, or N% of alive peers."""
    refresh_liveness(session.peers)
    alive = [p for p in session.peers if p["alive"]]
    if not alive:
        print("  No alive peers to kill.")
        return
    try:
        if n_or_pct_str.endswith("%"):
            pct = int(n_or_pct_str[:-1])
            count = max(1, len(alive) * pct // 100)
        else:
            count = int(n_or_pct_str)
    except ValueError:
        print("  Usage: kill-random N|N%")
        return

    count = max(0, min(count, len(alive)))
    targets = random.sample(alive, count)
    _kill_peers(targets)
    killed = sorted(p["index"] for p in targets)
    print(f"  Killed {count} peers: indices {killed}")


def cmd_kill_tbid(session, prefix):
    """Kill peers matching TBID prefix."""
    if not prefix:
        print("  Usage: kill-tbid <hex-prefix>")
        return
    refresh_liveness(session.peers)
    matches = [p for p in session.peers if p["alive"] and p["tbid"].startswith(prefix)]
    if not matches:
        print(f"  No alive peers with TBID starting with '{prefix}'.")
        return
    _kill_peers(matches)
    killed = sorted(p["index"] for p in matches)
    print(f"  Killed {len(matches)} peers: indices {killed}")


def _check_target_port(session, port_str):
    """Parse a port and warn if it belongs to a known-dead peer."""
    try:
        port = int(port_str)
    except ValueError:
        print(f"  Error: '{port_str}' is not a port number")
        return None
    peer = session.find_peer_by_port(port)
    if peer is not None and not peer_is_running(peer):
        peer["alive"] = False
        print(f"  Note: peer #{peer['index']} on port {port} is not running.")
    return port


def _run_cli(cmd):
    print(f"  $ {shlex.join(cmd)}")
    try:
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=CLI_TIMEOUT)
    except subprocess.TimeoutExpired:
        print(f"  Error: command timed out after {CLI_TIMEOUT}s")
        return None
    if result.stdout:
        print(result.stdout.rstrip())
    if result.returncode != 0:
        err = result.stderr.strip()
        print(f"  Error (exit {result.returncode}): {err}" if err else
              f"  Error: exit {result.returncode}")
    return result


def cmd_stamp(session, port_str, message):
    """Run `foretias stamp` against a peer and save the stamp to a unique file."""
    port = _check_target_port(session, port_str)
    if port is None:
        return
    os.makedirs(session.stamps_dir, exist_ok=True)
    seq = session.stamps_made + session.stamps_failed + 1
    path = os.path.join(session.stamps_dir, f"stamp_{seq:04d}_p{port}.json")
    cmd = [session.binary, "stamp", "-m", message, "-s", f"127.0.0.1:{port}", "-o", path]
    result = _run_cli(cmd)
    if result is not None and result.returncode == 0 and os.path.isfile(path):
        session.stamps_made += 1
        session.last_stamp_file = path
        try:
            with open(path) as f:
                foretis = json.load(f).get("foretis", {})
            print(f"  Stamped: chronon_number={foretis.get('chronon_number')} "
                  f"tbn={foretis.get('tbn')}")
        except (OSError, ValueError, AttributeError):
            pass
        print(f"  Saved to: {path}")
    else:
        session.stamps_failed += 1


def _resolve_stamp_file(session, stamp_file):
    if stamp_file in ("last", "-"):
        if session.last_stamp_file is None:
            print("  Error: no stamp made yet in this session")
            return None
        return session.last_stamp_file
    if not os.path.isfile(stamp_file):
        print(f"  Error: no such stamp file '{stamp_file}'")
        return None
    return stamp_file


def _verify_common(session, subcommand, port_str, message, stamp_file, result_key):
    port = _check_target_port(session, port_str)
    if port is None:
        return
    stamp_file = _resolve_stamp_file(session, stamp_file)
    if stamp_file is None:
        return
    cmd = [session.binary, subcommand, "-m", message, "-F", stamp_file,
           "-s", f"127.0.0.1:{port}"]
    result = _run_cli(cmd)
    session.verifies_done += 1
    if result is not None and result.returncode == 0:
        try:
            if json.loads(result.stdout).get(result_key) is True:
                session.verifies_valid += 1
        except (ValueError, AttributeError):
            pass


def cmd_verify(session, port_str, message, stamp_file):
    """Run `foretias verify` (server-side verification) against a peer."""
    _verify_common(session, "verify", port_str, message, stamp_file, "valid")


def cmd_verify_with_proof(session, port_str, message, stamp_file):
    """Run `foretias verify-with-proof` (client-side verification) against a peer."""
    _verify_common(session, "verify-with-proof", port_str, message, stamp_file, "verified")


def cmd_demo_cli(session):
    """Print ready-to-use CLI examples for common operations."""
    alive = [p for p in session.peers if peer_is_running(p)]
    p = alive[0] if alive else None
    q = alive[1] if len(alive) > 1 else None
    rpc = p["rpc_port"] if p else 4001
    rpc2 = q["rpc_port"] if q else 4002
    stamp = os.path.join(session.stamps_dir, "demo_stamp.json")
    print("")
    print("=== Foretias CLI Examples ===")
    print("")
    if p:
        print("# Start a server (already running in this demo):")
        print(shlex.join(["foretias"] + p["cmd"][1:]))
        print("")
    print("# Stamp a message")
    print(f'foretias stamp -m "hello world" -s 127.0.0.1:{rpc} -o {stamp}')
    print("")
    print("# Verify a stamp (server-side)")
    print(f'foretias verify -m "hello world" -F {stamp} -s 127.0.0.1:{rpc}')
    print("")
    print("# Verify with proof (client-side: fetches the calendar slice, verifies locally)")
    print(f'foretias verify-with-proof -m "hello world" -F {stamp} -s 127.0.0.1:{rpc}')
    print("")
    print("# Verify on a different peer")
    print(f'foretias verify -m "hello world" -F {stamp} -s 127.0.0.1:{rpc2}')
    print("")
    print("# Query a peer's status (tick, TBID, peer-pool size; needs the `status` subcommand)")
    print(f"foretias status --server 127.0.0.1:{rpc}")
    print("")
    print("=== Two-Peer Swarm by Hand ===")
    print("# --known-servers takes the libp2p host:port of another peer (its --p2p-listen")
    print("# port), NOT its RPC port.")
    print("")
    print("# Terminal 1:")
    print("foretias serve --addr 127.0.0.1:4001 --chronon-ns 1000000000 \\")
    print("    --p2p-listen /ip4/127.0.0.1/tcp/9901 --known-servers 127.0.0.1:9902")
    print("")
    print("# Terminal 2:")
    print("foretias serve --addr 127.0.0.1:4002 --chronon-ns 1000000000 \\")
    print("    --p2p-listen /ip4/127.0.0.1/tcp/9902 --known-servers 127.0.0.1:9901")
    print("")
    print("# Stamp on peer 1, verify on peer 2:")
    print('foretias stamp -m "cross-peer test" -s 127.0.0.1:4001 -o /tmp/cross_stamp.json')
    print('foretias verify -m "cross-peer test" -F /tmp/cross_stamp.json -s 127.0.0.1:4002')
    print("")


def _status_subcommand_supported(session):
    if session._status_supported is None:
        try:
            r = subprocess.run(
                [session.binary, "status", "--help"],
                capture_output=True, text=True, timeout=10,
            )
            session._status_supported = (r.returncode == 0)
        except (OSError, subprocess.SubprocessError):
            session._status_supported = False
    return session._status_supported


def query_status(binary, rpc_port):
    """Run `foretias status --server` and return the status dict, or None."""
    try:
        r = subprocess.run(
            [binary, "status", "--server", f"127.0.0.1:{rpc_port}"],
            capture_output=True, text=True, timeout=CLI_TIMEOUT,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if r.returncode != 0:
        return None
    try:
        data = json.loads(r.stdout)
    except ValueError:
        return None
    if isinstance(data, dict) and isinstance(data.get("result"), dict):
        data = data["result"]
    return data if isinstance(data, dict) else None


def cmd_peers(session):
    """Query all alive peers (via `foretias status`) for tick and peer counts."""
    if not _status_subcommand_supported(session):
        print(
            "  'peers' needs the `foretias status --server <host:port>` subcommand, which\n"
            f"  this binary does not provide ({session.binary}).\n"
            "  Rebuild from a branch that includes it (Local Swarm Enablement, Stream B)."
        )
        return
    refresh_liveness(session.peers)
    alive = sorted((p for p in session.peers if p["alive"]), key=lambda x: x["index"])
    if not alive:
        print("  No alive peers to query.")
        return

    with concurrent.futures.ThreadPoolExecutor(max_workers=16) as pool:
        results = list(pool.map(lambda p: query_status(session.binary, p["rpc_port"]), alive))

    rows = []
    for p, st in zip(alive, results):
        if st is None:
            rows.append((p["index"], p["rpc_port"], "?", "?", "?"))
        else:
            rows.append((p["index"], p["rpc_port"], st.get("tick_count", "?"),
                         st.get("peer_count", "?"), _discovered_count(st)))

    print("")
    header = (f"{'Idx':>4}  {'RPC':>6}  {'Ticks':>8}  {'Peer Count':>11}  "
              f"{'Discovered':>10}")
    print(header)
    print("-" * len(header))
    for idx, port, ticks, pc, disc in rows:
        print(f"{idx:>4}  {port:>6}  {str(ticks):>8}  {str(pc):>11}  {str(disc):>10}")

    unreachable = sum(1 for r in results if r is None)
    tick_values = [t for _, _, t, _, _ in rows
                   if isinstance(t, (int, float)) and not isinstance(t, bool)]
    peer_counts = [c for _, _, _, c, _ in rows
                   if isinstance(c, (int, float)) and not isinstance(c, bool)]
    discovered = [d for _, _, _, _, d in rows if isinstance(d, int)]
    print("")
    print(f"  Queried {len(rows)} peers, {unreachable} unreachable.")
    if tick_values:
        print(f"  Tick distribution:  min={min(tick_values)}  max={max(tick_values)}  "
              f"mean={statistics.mean(tick_values):.1f}")
    if peer_counts:
        stdev = statistics.pstdev(peer_counts) if len(peer_counts) > 1 else 0.0
        print(f"  Peer distribution:  min={min(peer_counts)}  max={max(peer_counts)}  "
              f"mean={statistics.mean(peer_counts):.1f}  stdev={stdev:.2f}")
    if discovered:
        print(f"  Discovered TBIDs:   min={min(discovered)}  max={max(discovered)}  "
              f"mean={statistics.mean(discovered):.1f}")
    print("")


def _discovered_count(status):
    """Number of DHT-discovered TBIDs in a status dict, or "-" if not reported.

    Older binaries do not return `discovered_tbids`; show "-" rather than fail.
    """
    tbids = status.get("discovered_tbids")
    return len(tbids) if isinstance(tbids, list) else "-"


def shutdown_peers(session, reason):
    """Idempotent: stop every remaining peer and print the session summary."""
    with session._shutdown_lock:
        if session._shut_down:
            return
        session._shut_down = True
    session.stop_event.set()
    # A second Ctrl-C / SIGTERM must not abort the shutdown half-way and
    # leave peers running.
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        try:
            signal.signal(sig, signal.SIG_IGN)
        except (ValueError, OSError):
            pass  # not in the main thread

    refresh_liveness(session.peers)
    died = [p for p in session.peers if not p["alive"] and not p["killed"]]
    running = [p for p in session.peers if p["alive"]]
    if running:
        print(f"  Stopping {len(running)} peers (SIGINT, then SIGTERM/SIGKILL after "
              f"{SIGINT_GRACE:.0f}s)...", file=sys.stderr)
    outcomes = {}
    lock = threading.Lock()

    def _stop(p):
        how = stop_peer(p, signal.SIGINT)
        with lock:
            outcomes[how] = outcomes.get(how, 0) + 1

    threads = [threading.Thread(target=_stop, args=(p,)) for p in running]
    for t in threads:
        t.start()
    for t in threads:
        t.join()

    duration = time.time() - session.start_time
    mins, secs = divmod(int(duration), 60)
    killed = sum(1 for p in session.peers if p["killed"])
    how = ", ".join(f"{k}: {v}" for k, v in sorted(outcomes.items(), key=lambda kv: str(kv[0])))

    print("")
    print("=" * 40)
    print(f"=== Session Summary ({reason}) ===")
    print(f"Peers started:          {len(session.peers)}")
    print(f"Peers killed (by user): {killed}")
    print(f"Peers died unexpectedly: {len(died)}")
    print(f"Peers stopped at exit:  {len(running)}" + (f" ({how})" if how else ""))
    print(f"Stamps made:            {session.stamps_made}"
          + (f" ({session.stamps_failed} failed)" if session.stamps_failed else ""))
    print(f"Verifications:          {session.verifies_done} ({session.verifies_valid} valid/verified)")
    print(f"Duration:               {mins}m {secs}s")
    print(f"Persist base:           {session.persist_base}")
    print("=" * 40)
    if died:
        print("Unexpected exits: " + ", ".join(
            f"#{p['index']} (code {p['process'].returncode})" for p in died))
    sys.stdout.flush()


# ── REPL Loop ────────────────────────────────────────────────────────────────

HELP_TEXT = """
Commands:
  status                  Show peer status table (TBID, RPC/P2P ports, alive, ticks)
  stats                   Show per-peer log stats (errors, warnings, benign, ticks)
  peers                   Query every peer via `foretias status` (tick + peer count distribution)
  sleep <seconds>         Pause for N seconds
  kill-random N|N%        Kill N random alive peers (or N% of alive)
  kill-tbid <hex-prefix>  Kill peers matching TBID prefix
  stamp <port> <message>  Stamp a message via the peer on that RPC port
  verify <port> <msg> <stamp.json|last>        Server-side verify via that peer
  verify-with-proof <port> <msg> <stamp.json|last>  Client-side verify (fetches proof)
  demo-cli                Print ready-to-use CLI examples
  help                    Show this help
  shutdown / quit         Graceful shutdown and summary (also on EOF / Ctrl-C)
"""


def repl_loop(session):
    """Interactive REPL for managing peers. Returns the shutdown reason."""
    print(HELP_TEXT)

    while True:
        try:
            line = input("foretias> ").strip()
        except EOFError:
            print("")
            return "stdin EOF"

        if not line or line.startswith("#"):
            continue

        parts = line.split(None, 1)
        cmd = parts[0].lower()
        args_str = parts[1] if len(parts) > 1 else ""

        if cmd in ("shutdown", "quit", "exit"):
            return "shutdown command"
        elif cmd == "help":
            print(HELP_TEXT)
        elif cmd == "status":
            cmd_status(session)
        elif cmd == "stats":
            cmd_stats(session)
        elif cmd == "peers":
            cmd_peers(session)
        elif cmd == "demo-cli":
            cmd_demo_cli(session)
        elif cmd == "kill-random":
            cmd_kill_random(session, args_str.strip())
        elif cmd == "kill-tbid":
            cmd_kill_tbid(session, args_str.strip())
        elif cmd == "sleep":
            try:
                secs = float(args_str.strip())
                print(f"  Sleeping for {secs}s...")
                time.sleep(secs)
            except ValueError:
                print("  Usage: sleep <seconds>")
        elif cmd == "stamp":
            try:
                sp = shlex.split(args_str.strip())
            except ValueError:
                sp = args_str.strip().split(None, 1)
            if len(sp) < 2:
                print("  Usage: stamp <port> <message>")
                continue
            cmd_stamp(session, sp[0], " ".join(sp[1:]))
        elif cmd in ("verify", "verify-with-proof"):
            try:
                sp = shlex.split(args_str.strip())
            except ValueError:
                sp = args_str.strip().split(None, 2)
            if len(sp) != 3:
                print(f"  Usage: {cmd} <port> <message> <stamp.json|last>"
                      "  (quote multi-word messages)")
                continue
            if cmd == "verify":
                cmd_verify(session, sp[0], sp[1], sp[2])
            else:
                cmd_verify_with_proof(session, sp[0], sp[1], sp[2])
        else:
            print(f"  Unknown command: {cmd}. Type 'help' for options.")


# ── Main ─────────────────────────────────────────────────────────────────────

def _parse_args():
    parser = argparse.ArgumentParser(
        description="Foretias Local Peer Manager — spawn and manage local peers",
    )
    parser.add_argument("--peers", type=int, default=DEFAULT_PEERS, help="Number of peers to spawn")
    parser.add_argument("--port-base", type=int, default=DEFAULT_PORT_BASE,
                        help="Starting RPC port (peer #i listens on port-base + i)")
    parser.add_argument("--p2p-port-base", type=int, default=DEFAULT_P2P_PORT_BASE,
                        help="Starting libp2p port (peer #i: --p2p-listen /ip4/127.0.0.1/tcp/<base + i>)")
    parser.add_argument("--p2p-range", type=str, default=None,
                        help="Deprecated: START..END; START is used as --p2p-port-base")
    parser.add_argument("--bootstrap-count", type=int, default=DEFAULT_BOOTSTRAP_COUNT,
                        help="Every peer gets --known-servers for the libp2p address of the "
                             "first K peers (excluding itself)")
    parser.add_argument("--chronon-ns", type=int, default=DEFAULT_CHRONON_NS, help="Chronon period in ns")
    parser.add_argument("--attest-every", type=int, default=1,
                        help="--mutually-attest-every-chronons passed to each peer")
    parser.add_argument("--dht-namespace", type=str, default=DEFAULT_DHT_NAMESPACE, help="DHT namespace")
    parser.add_argument("--binary", type=str, default=None, help="Path to foretias binary")
    parser.add_argument("--persist-dir", type=str, default=None, help="Base directory for persist paths")
    parser.add_argument("--stats-interval", type=int, default=DEFAULT_STATS_INTERVAL,
                        help="Seconds between stat prints (0 disables)")
    parser.add_argument("--startup-timeout", type=float, default=DEFAULT_STARTUP_TIMEOUT,
                        help="Seconds to wait for all peers to start listening")
    args = parser.parse_args()

    if args.p2p_range:
        m = re.fullmatch(r"(\d+)\s*(?:\.\.|-)\s*(\d+)", args.p2p_range.strip())
        if not m:
            parser.error("--p2p-range must look like START..END")
        start, end = int(m.group(1)), int(m.group(2))
        if end - start < args.peers:
            parser.error(f"--p2p-range {args.p2p_range} has fewer than {args.peers} ports")
        args.p2p_port_base = start
        print("  Note: --p2p-range is deprecated; using --p2p-port-base "
              f"{start}", file=sys.stderr)

    if args.peers < 1:
        parser.error("--peers must be >= 1")
    if args.bootstrap_count < 1:
        parser.error("--bootstrap-count must be >= 1")
    rpc = range(args.port_base, args.port_base + args.peers)
    p2p = range(args.p2p_port_base, args.p2p_port_base + args.peers)
    if rpc.stop > 65536 or p2p.stop > 65536:
        parser.error("port range exceeds 65535; lower --port-base/--p2p-port-base or --peers")
    if rpc.start < p2p.stop and p2p.start < rpc.stop:
        parser.error(f"RPC ports {rpc.start}-{rpc.stop - 1} overlap P2P ports "
                     f"{p2p.start}-{p2p.stop - 1}")
    ephemeral = ephemeral_port_range()
    if ephemeral:
        lo, hi = ephemeral
        for name, ports in (("RPC", rpc), ("P2P", p2p)):
            if ports.start <= hi and ports.stop > lo:
                parser.error(
                    f"{name} ports {ports.start}-{ports.stop - 1} overlap the kernel ephemeral "
                    f"range {lo}-{hi} ({EPHEMERAL_RANGE_FILE}); outbound connections can take "
                    f"a listen port before its peer binds it. Choose a base below {lo}.")
    return args


EPHEMERAL_RANGE_FILE = "/proc/sys/net/ipv4/ip_local_port_range"


def ephemeral_port_range():
    """Kernel ephemeral (outbound) port range as (lo, hi), or None if unknown."""
    try:
        with open(EPHEMERAL_RANGE_FILE) as f:
            lo, hi = (int(x) for x in f.read().split()[:2])
    except (OSError, ValueError):
        return None
    return lo, hi


def main():
    args = _parse_args()
    binary = find_foretias_binary(args.binary)

    persist_base = args.persist_dir or DEFAULT_PERSIST_BASE.format(pid=os.getpid())
    persist_base = os.path.abspath(persist_base)
    os.makedirs(persist_base, exist_ok=True)
    session = Session(binary, persist_base)

    # Whatever happens from here on, peers are stopped exactly once.
    atexit.register(shutdown_peers, session, "exit")

    def _terminate(signum, _frame):
        raise SystemExit(128 + signum)

    signal.signal(signal.SIGTERM, _terminate)
    signal.signal(signal.SIGHUP, _terminate)
    # SIGINT keeps Python's default (KeyboardInterrupt), handled below.

    print("=" * 50)
    print(" Foretias Local Peer Manager")
    print(f" Peers: {args.peers} | RPC ports: {args.port_base}-{args.port_base + args.peers - 1}"
          f" | P2P ports: {args.p2p_port_base}-{args.p2p_port_base + args.peers - 1}")
    print(f" Chronon: {args.chronon_ns / 1_000_000_000:.1f}s | DHT: {args.dht_namespace}"
          f" | Bootstrap peers: {min(args.bootstrap_count, args.peers)}")
    print(f" Binary: {binary}")
    print("=" * 50)
    print("")
    sys.stdout.flush()

    reason = "exception"
    try:
        print("[1] Spawning peers...", file=sys.stderr)
        spawn_peers(args, binary, session.peers, persist_base)

        session.stats = StatsGatherer(session.peers, args.stats_interval, session.stop_event)
        session.stats.start()

        print("[2] Entering REPL. Type 'help' for commands.", file=sys.stderr)
        print("")
        reason = repl_loop(session)
    except KeyboardInterrupt:
        print("\n  Caught interrupt, shutting down...", file=sys.stderr)
        reason = "interrupt"
    except SystemExit as e:
        reason = f"signal (exit {e.code})"
        raise
    finally:
        shutdown_peers(session, reason)


if __name__ == "__main__":
    main()
