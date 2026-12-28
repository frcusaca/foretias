# Foretias HOWTO

Foretias is a **decentralized time-integrity attestation service**. In plain terms: it cryptographically proves that a message existed at a specific tick in a specific calendar — and that calendar is replicated, verified, and signed by an entire network of peers.

This document shows you **four escalating demos** that prove foretias is:

1. **EASY** — start, stamp, verify in under 5 minutes
2. **PEERABLE** — hundreds of nodes, all auto-discovering and mutually attesting
3. **ACCESSIBLE** — connect from any Rust CLI to the swarm and query freely
4. **RESILIENT** — kill half the network and verification still works

---

## Prerequisites

### System Dependencies

```bash
sudo apt install build-essential cmake clang libsodium-dev libssl-dev
rustup install stable
```

### Full Clean Build

```bash
export CMAKE_BUILD_PARALLEL_LEVEL=10

# Cargo builds the C11 core (via build.rs) and the full Rust workspace:
cd p2p && cargo build --workspace --release
```

The release binary lives at `<target-dir>/release/foretias`, where `<target-dir>` is `$CARGO_TARGET_DIR` if set, otherwise `p2p/target`. When unsure, ask cargo:

```bash
cd p2p && cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])'
```

> **Note:** The C11 core has its own CMake build (`p2p/core`) for standalone use, but it requires `liboqs` installed system-wide. The cargo build handles this automatically by cloning and building liboqs from source.

For convenience, the rest of this document uses a shell alias:

```bash
alias foretias="p2p/target/release/foretias"   # adjust if your target dir differs
```

### Running Tests

```bash
# Rust workspace tests (unit + integration) — covers C11 core via FFI
cd p2p && cargo test --workspace
```

---

## Section 1: Quick Start — Single Server

> **This section takes under 2 minutes.**

### Step 1: Start a server

Open a terminal and start a TimeFamilyServer:

```bash
foretias serve --addr 127.0.0.1:4001 --chronon-ns 1000000000 --persist-path /tmp/foretias-cal
```

You'll see output like (log lines interleaved; the TBID is a long hex string, shortened here):

```
Foretias TimeFamilyServer starting...
  Listen : 127.0.0.1:4001
  TBN    : tf-8313a9ba430174bb
  TBID   : 8313a9ba430174bb23f738d644aeca51...
  Config : TimeFamilyConfig v0.3.0
  Chronon: 1 second (oscillator: stamps share the open chronon)
... INFO TimeFamilyServer TCP listening on 127.0.0.1:4001
... INFO Tick #1 tick=1
... INFO Tick #2 tick=2
```

The server is now ticking — creating new calendar entries every second. `--persist-path` is a **directory**: the calendar is saved there as `<TBID_HEX>.json` after every stamp and when the server stops with Ctrl-C. Leave this terminal running.

### Step 2: Stamp a message

Open a **second terminal** and stamp a message:

```bash
foretias stamp -m "hello world" -s 127.0.0.1:4001 -o /tmp/hello_world_stamp.json
```

This connects to the server over an encrypted Noise_XX channel, submits your message, and receives a **Foretis** — a cryptographically signed attestation containing the message hash, chronon number, signature, and the server's unique TBID (Time-Being ID). With `-o` the stamp is written to the file and nothing is printed; without `-o` it is printed to stdout.

Inspect the stamp:

```bash
cat /tmp/hello_world_stamp.json
```

```json
{
  "foretis": {
    "chronon_number": 5,
    "content_hash": "uU0nuZNNPgilLlLX2n2r-sSE7-N6U4DukIj3rOLvzek",
    "echo": "UE+1797377541332288071ns",
    "tbid": {
      "inner": "gxOpukMBdLsj9zjWRK7KUREjdHMlChvGCbh0Z5J2RKhl..."
    },
    "tbn": "tf-8313a9ba430174bb",
    "time_being_reference_time": "UE+1797377541447489255ns"
  },
  "signature": "e44b39c7ff9deb5561a8f80c1a664acdf768f3a7...",
  "signature_algorithm": "Ed25519"
}
```

The chronon number, content hash, Ed25519 signature, and the server's TBID — all in one self-contained JSON object.

**What the chronon number means.** A chronon is the smallest unit of time this time family vouches for. Every stamp
made during one chronon carries that chronon's number and is signed by that chronon's key; the key is
cryptographically disabled when the chronon ends, so nothing can be added to it afterwards. The stamp therefore
says the message existed no later than the end of chronon 5 of this family, and that it came after everything
the family stamped in earlier chronons. Stamps never start a new chronon: only the server's clock does (every
`--chronon-ns`). Several stamps in the same second get the same chronon number; the next calendar record states
how many stamps the previous chronon's key made. A server started with `--serialized` (or `--chronon-ns 0`) has no
clock and starts a new chronon for every stamp instead; by default it accepts stamps from local clients only.
(Definition: `specs/CHRONON_SYNCHRONICITY_SPEC.md` §3; the plain-language wording of §6.1 awaits review, §O Q8.)

A server limits inbound stamp requests per source (default 20 per second, burst 40, ten times that for clients on
the same machine; `--stamp-rate`, `--stamp-burst`). A refused request gets JSON-RPC error `-32005` with
`retry_after_ms`.

### Step 3: Verify — Success case

Verify the stamp against the **same** server:

```bash
# Pass the stamp as a file:
foretias verify -m "hello world" -F /tmp/hello_world_stamp.json -s 127.0.0.1:4001

# Or inline from the shell:
foretias verify -m "hello world" -f "$(cat /tmp/hello_world_stamp.json)" -s 127.0.0.1:4001
```

Expected output:

```json
{
  "method": "remote",
  "valid": true
}
```

**That's it.** You just proved that `"hello world"` existed at a specific tick in a specific calendar, signed by a known key.

### Step 4: Verify — Failure case

Now try with the **wrong content**:

```bash
foretias verify -m "tampered message" -F /tmp/hello_world_stamp.json -s 127.0.0.1:4001
```

Expected output:

```json
{
  "method": "remote",
  "valid": false
}
```

The content hash doesn't match. The stamp is immutable. Foretias caught the tampering.

### Step 5: Verify with proof — Client-side cryptographic proof

Download the chronon from the server and verify locally without trusting the server's answer:

```bash
foretias verify-with-proof -m "hello world" -F /tmp/hello_world_stamp.json -s 127.0.0.1:4001
```

This fetches the relevant calendar record from the server, runs full cryptographic verification locally (content hash check + Ed25519 signature verification), and prints the record(s) used for verification. This proves the stamp is valid **without trusting the server's answer** — the strongest form of verification, because the client does all the cryptographic work.

Expected output (long values shortened):

```json
{
  "calendar_records": [
    {
      "aa_nonce": "wXstVPF7TQoAyq0t2nbKeA",
      "backward_foretis": "Wy4BBBscIIMCV1fOa3lIbb0rwLLQKEHN...",
      "chronon_stamp_count": 0,
      "external_attestations": [],
      "forward_foretis": "t2LMVcByr1MJ6imPSDi-vSC9FmzNGqKJ...",
      "public_key": "-XF3_ObNu9sPrkOyfkgkfiI6W3QSFYhu...",
      "signature_algorithm": "Ed25519",
      "tb_version": 0,
      "tbid": { "inner": "gxOpukMBdLsj9zjWRK7KUREjdHMlChvG..." },
      "tick_number": 5
    }
  ],
  "chronon_number": 5,
  "foretis": { "chronon_number": 5, "content_hash": "...", "echo": "...", "tbid": { "inner": "..." }, "tbn": "tf-8313a9ba430174bb", "time_being_reference_time": "..." },
  "method": "verify_with_proof",
  "verified": true
}
```

With the wrong message the same command prints `"verified": false`.

`chronon_stamp_count` of record 5 counts the stamps made by chronon 4's key; the stamps of chronon 5 are counted in
record 6, which chronon 5's key signs as its last act.

Each calendar record contains the `public_key` that was used to verify the stamp stored in `/tmp/hello_world_stamp.json`; this server held the only functioning secret key able to produce a stamp verifiable by this public key, and the expiring chronon is cryptographically disabled from making additional stamps once it produces its `forward_foretis`.

### Step 6: Stop the server and inspect the persisted calendar

Press **Ctrl-C** in the server terminal. The server prints `Shutting down...` and saves its calendar to `/tmp/foretias-cal/<TBID_HEX>.json`. Inspect the external attestations recorded in it:

```bash
foretias inspect-attestations --calendar /tmp/foretias-cal/<TBID_HEX>.json
```

```
--- Summary ---
Total attestations: 0
Valid:              0
Invalid:            0
Note: each signature is checked against the attester tick stored with it; the attester's chain and the stamped content are not re-checkable offline.
```

Each attestation line has the form `tick=<local> attester=<TBID_HEX> attester_tick=<n> stamp_chronon=<m> sig=VALID content=not-re-checkable-offline`.

A lone server has no peers, so it has no external attestations yet — that changes in Section 2. The saved calendar can also be served read-only:

```bash
foretias serve --addr 127.0.0.1:4002 --start-dormant --persist-path /tmp/foretias-cal/<TBID_HEX>.json
```

(In dormant mode `--persist-path` is the calendar **file**, not the directory.) Stamps issued earlier still verify against it with `verify` and `verify-with-proof`.

> **Quick start complete.** You've stamped, verified, and proven a stamp in under 2 minutes. Now let's scale.

---

## Section 2: Peering — Hundreds of Nodes

> **Status (2026-12-15):** peer discovery, mutual attestation, and cross-peer verification (Steps 3 and 5 below, and Sections 3–4) require the **Local Swarm Enablement** work (`specs/LOCAL_SWARM_ENABLEMENT_SPEC.md`). Until it is merged, every peer starts, ticks, and stamps/verifies against **itself**, but the `foretias status` subcommand (and therefore the REPL `peers` command) is not yet available, and a stamp verifies only on the peer that issued it.

A single server is fine for local demos. But foretias is designed for **networks**. This section shows how to spin up a swarm of peers, all auto-discovering and mutually attesting each other.

### Step 1: Start the peer manager

Foretias ships with an interactive peer manager script:

```bash
python3 integration-tests/start_local_peers.py --peers 20
```

This spawns **20 foretias servers** on your local machine, each with:

- A unique identity (random Ed25519 keypair) and a unique calendar
- A unique RPC port (`--port-base` + index: 5000–5019) — the port the `foretias` CLI talks to
- A unique, pinned libp2p port (`--p2p-port-base` + index: 20000–20019), passed as `--p2p-listen /ip4/127.0.0.1/tcp/<port>`
- `--known-servers` pointing at the **libp2p** host:port of the first 3 peers (`--bootstrap-count`); everything else is discovered through the DHT
- Its own persist directory `<persist-dir>/peer_<index>/` holding `server.log` and the calendar `<TBID_HEX>.json`

> **Keep both port blocks below the kernel ephemeral range.** Outbound TCP sockets (peers dialing each
> other, every `foretias` CLI call) get a source port from the ephemeral range — on Linux
> `cat /proc/sys/net/ipv4/ip_local_port_range`, default `32768 60999`. If a peer's RPC or libp2p port
> lies inside it, an outbound socket can take that port first and the peer fails to start
> (`libp2p cannot listen on /ip4/127.0.0.1/tcp/<port>: Address already in use (os error 98)`). The
> defaults (5000+ RPC, 20000+ libp2p) are below it, and the script refuses `--port-base` /
> `--p2p-port-base` values whose block overlaps it. Check a block is free first with
> `ss -ltn`. The same rule applies to the `swarm_cli` test's `FORETIAS_SWARM_RPC_BASE` /
> `FORETIAS_SWARM_P2P_BASE` (defaults 6100 / 16100; each allocation is 100 ports wide).

Each peer is started roughly as:

```bash
foretias serve --addr 127.0.0.1:5003 --persist-path <persist-dir>/peer_3 --chronon-ns 1000000000 \
    --p2p-listen /ip4/127.0.0.1/tcp/20003 --dht-namespace howto-demo --mutually-attest-every-chronons 1 \
    --known-servers 127.0.0.1:20000 --known-servers 127.0.0.1:20001 --known-servers 127.0.0.1:20002
```

The script enters an interactive REPL:

```
foretias> help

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
```

The REPL also reads commands from a pipe, which makes scripted runs easy. Whenever the script exits — `shutdown`, end of input, Ctrl-C, or SIGTERM — it stops every peer it started (SIGINT first, so each peer saves its calendar; then SIGTERM/SIGKILL if a peer does not exit in time).

### Step 2: Check the network

```
foretias> status
```

You'll see a table of all peers with their TBIDs, ports, and tick counts:

```
 Idx              TBID     RPC     P2P   Alive   Ticks
------------------------------------------------------
   0  54456d5f797c5f70    5000   20000     YES       7
   1  646e4d201c4ef493    5001   20001     YES       7
   2  5bdd1cedfb7c92c0    5002   20002     YES       6
   ...
```

A background stats thread prints live summaries to stderr every 10 seconds. Only log lines at ERROR/WARN level count; expected events such as a CLI client closing its connection are counted as **Benign**:

```
--- Live Stats (elapsed 45s) ---
  Alive: 20/20  |  Errors: 0  |  Warnings: 2  |  Benign: 14
  Avg ticks/sec: 1.0  |  Highest tick: 47 (peer #12)
```

### Step 3: Check peer connections

```
foretias> peers
```

This runs `foretias status --server 127.0.0.1:<rpc port>` against every alive peer and prints each peer's tick count, peer-pool size (`peer_count`) and number of other TBIDs it learned from validated DHT registrations (`Discovered`, the length of `discovered_tbids`; `-` for a binary that does not report it), then the distribution (numbers illustrative):

```
 Idx     RPC     Ticks   Peer Count  Discovered
-----------------------------------------------
   0    5000        52           12          11
   1    5001        52            9           8
   ...

  Queried 20 peers, 0 unreachable.
  Tick distribution:  min=51  max=52  mean=51.6
  Peer distribution:  min=2  max=12  mean=6.3  stdev=2.87
  Discovered TBIDs:   min=2  max=11  mean=6.0
```

This tells you how well-connected the P2P mesh is. Higher average = better replication.

### Step 4: Stamp on one peer (via REPL)

```
foretias> stamp 5000 "this is a network test"
```

Output:

```
  $ foretias stamp -m 'this is a network test' -s 127.0.0.1:5000 -o <persist-dir>/stamps/stamp_0001_p5000.json
  Stamped: chronon_number=12 tbn=tf-54456d5f797c5f70
  Saved to: <persist-dir>/stamps/stamp_0001_p5000.json
```

Every stamp gets its own file under `<persist-dir>/stamps/` (`stamp_<sequence>_p<port>.json`); `last` refers to the most recent one.

### Step 5: Verify on a DIFFERENT peer (via REPL)

Stamp on peer #0, verify on peer #10:

```
foretias> sleep 5
foretias> verify 5010 "this is a network test" last
foretias> verify-with-proof 5010 "this is a network test" last
```

When peers mutually attest each other, their calendars cross-reference. A stamp from one peer becomes verifiable from another. This is the foundation of decentralized trust.

> **Peering complete.** 20 nodes, zero configuration, auto-discovery, mutual attestation. Now let's access the swarm from a standalone CLI.

---

## Section 3: External CLI Access — Query the Swarm

The peer manager REPL is convenient for demos. But the real power is connecting **any** `foretias` CLI instance to any peer in the swarm — just like a production client would.

Keep the peer manager running from Section 2 (or start a fresh one):

```bash
# Terminal 1 — swarm manager:
python3 integration-tests/start_local_peers.py --peers 10
```

Open a **second terminal** and use the `foretias` binary directly. Every peer listens on its own RPC port (5000–5009 by default). Connect to any of them:

### Step 1: Stamp against the swarm

```bash
# Stamp against peer #0 (port 5000):
foretias stamp -m "external CLI test" -s 127.0.0.1:5000 -o /tmp/swarm_stamp.json
```

The CLI connects over Noise_XX, submits the message, and receives a Foretis. The stamp is recorded in peer #0's calendar.

### Step 2: Verify against a DIFFERENT peer

Wait a moment for the stamp to propagate via mutual attestation, then verify against peer #5 (port 5005):

```bash
sleep 3
foretias verify -m "external CLI test" -F /tmp/swarm_stamp.json -s 127.0.0.1:5005
```

Expected output:

```json
{
  "method": "remote",
  "valid": true
}
```

The stamp was created on peer #0 but verified on peer #5. The attestation was replicated through the P2P mesh.

### Step 3: Verify with proof against the swarm

Client-side proof — fetch the calendar slice for the stamp's TBID from peer #7 and verify locally:

```bash
foretias verify-with-proof -m "external CLI test" -F /tmp/swarm_stamp.json -s 127.0.0.1:5007
```

The CLI downloads the relevant calendar records from peer #7, verifies them locally, and prints them (`calendar_records`) alongside the result (`"method": "verify_with_proof"`, `"verified": true`) — confirming the stamp's integrity without trusting any single peer's answer.

### Step 4: Check a peer's status

```bash
foretias status --server 127.0.0.1:5007
```

This prints the peer's `status` as JSON: its `tbid`, `tbn`, `tick_count`, `peer_count` (the number of peers in its peer pool), `discovered_tbids` (sorted hex TBIDs of other peers learned from validated DHT registration records; read-only, empty without P2P), `p2p_enabled`, and `dormant`. The REPL `peers` command runs this against every peer.

### Step 5: Stamp from a file

```bash
echo "Important document content" > /tmp/document.txt
foretias stamp -M /tmp/document.txt -s 127.0.0.1:5003 -o /tmp/doc_stamp.json
```

### Step 6: Print CLI examples from the REPL

Back in the peer manager REPL, get ready-to-copy CLI commands:

```
foretias> demo-cli
```

This prints all the common CLI commands with the correct ports for your current swarm.

> **External CLI complete.** You can connect any `foretias` binary to any peer in the swarm, stamp, verify, and prove verification — exactly as a production client would.

---

## Section 4: Resilience — Kill 50% of the Network

Foretias is designed to survive catastrophic failure. Let's prove it.

### Step 1: Start a swarm and stamp from the external CLI

```bash
# Terminal 1 — peer manager:
python3 integration-tests/start_local_peers.py --peers 20

# Terminal 2 — stamp from external CLI:
foretias stamp -m "resilience test message" -s 127.0.0.1:5000 -o /tmp/resilience_stamp.json
```

Wait for the stamp to propagate:

```bash
sleep 5
```

### Step 2: Verify from the external CLI before killing

```bash
# Verify on peer #0:
foretias verify -m "resilience test message" -F /tmp/resilience_stamp.json -s 127.0.0.1:5000

# Verify on peer #10 (different peer):
foretias verify -m "resilience test message" -F /tmp/resilience_stamp.json -s 127.0.0.1:5010
```

Both should return `{"valid": true}`.

### Step 3: Kill half the network

In the peer manager REPL:

```
foretias> kill-random 50%
```

10 out of 20 peers are terminated (SIGTERM, escalating to SIGKILL if a peer does not exit). The stats thread reflects the new state at its next print:

```
--- Live Stats (elapsed 60s) ---
  Alive: 10/20  |  Errors: 0  |  Warnings: 5  |  Benign: 40
  Avg ticks/sec: 1.0  |  Highest tick: 58 (peer #7)
```

### Step 4: Verify still works from the external CLI

```bash
# Try peer #0 (might be dead):
foretias verify -m "resilience test message" -F /tmp/resilience_stamp.json -s 127.0.0.1:5000
# → Error: "verify failed: Foretias network error: Connection refused (os error 111)"  (if peer #0 was killed)

# Try peer #15 (likely alive):
foretias verify -m "resilience test message" -F /tmp/resilience_stamp.json -s 127.0.0.1:5015
```

Expected output from a surviving peer:

```json
{
  "method": "remote",
  "valid": true
}
```

The stamp was created on peer #0. Peer #0 may have been killed. But the attestation was replicated to peer #15 (and others) via mutual attestation. **The calendar survives because it's decentralized.**

### Step 5: Kill more — prove the limit

```
foretias> kill-random 7
```

Only 3 peers remain. Verification against any surviving peer still works — as long as at least one peer has the attestation in its calendar.

```bash
# Check which peers are alive:
foretias> status

# Try verify on each surviving peer until one responds:
foretias verify -m "resilience test message" -F /tmp/resilience_stamp.json -s 127.0.0.1:5007
```

### Step 6: Clean shutdown

```
foretias> shutdown
```

```
========================================
=== Session Summary (shutdown command) ===
Peers started:          20
Peers killed (by user): 17
Peers died unexpectedly: 0
Peers stopped at exit:  3 (SIGINT: 3)
Stamps made:            1
Verifications:          2 (2 valid/verified)
Duration:               3m 15s
Persist base:           /tmp/foretias-local-peers-12345
========================================
```

The remaining peers are stopped with SIGINT, so each saves its calendar to `<persist-dir>/peer_<index>/<TBID_HEX>.json`. Inspect a calendar's external attestations with:

```bash
foretias inspect-attestations --calendar /tmp/foretias-local-peers-12345/peer_3/<TBID_HEX>.json
```

> **Resilience complete.** 85% of the network is dead. The data survives. The stamps are still verifiable. This is what decentralized trust looks like.

---

## Appendix A: Peer Manager Flags

| Flag | Default | Description |
|------|---------|-------------|
| `--peers N` | 50 | Number of peers to spawn |
| `--port-base N` | 5000 | Starting RPC port (peer #0 = 5000, peer #1 = 5001, ...) |
| `--p2p-port-base N` | 20000 | Starting libp2p port; peer #i gets `--p2p-listen /ip4/127.0.0.1/tcp/<N+i>` (must not overlap the RPC range; neither block may overlap the kernel ephemeral range) |
| `--bootstrap-count K` | 3 | Every peer gets `--known-servers 127.0.0.1:<libp2p port>` for the first K peers (never itself) |
| `--p2p-range START..END` | — | Deprecated; START is used as `--p2p-port-base` |
| `--chronon-ns N` | 1000000000 | Tick interval in nanoseconds (1s = fast demo) |
| `--attest-every N` | 1 | Passed to each peer as `--mutually-attest-every-chronons` |
| `--stats-interval N` | 10 | Seconds between live stat prints (0 disables) |
| `--startup-timeout S` | 60 | Seconds to wait for every peer's "listening" log line |
| `--dht-namespace` | howto-demo | DHT namespace for Kademlia isolation |
| `--persist-dir DIR` | `/tmp/foretias-local-peers-<pid>` | Per-peer dirs (`peer_<i>/server.log`, calendar) and `stamps/` |
| `--binary PATH` | auto-detect | Path to the `foretias` binary. Auto-detect searches `$CARGO_TARGET_DIR`, then cargo's `target_directory` (`cargo metadata`), then `p2p/target` (release before debug) |

### Common Launch Patterns

```bash
# Quick demo with 5 peers:
python3 integration-tests/start_local_peers.py --peers 5

# Large swarm with no stats noise:
python3 integration-tests/start_local_peers.py --peers 100 --stats-interval 0

# Scripted run (commands from a pipe; peers are stopped at end of input):
printf '%s\n' 'sleep 5' 'stamp 5000 hello' 'verify 5001 hello last' 'peers' | \
    python3 integration-tests/start_local_peers.py --peers 5

# Fast ticking (500ms chronon):
python3 integration-tests/start_local_peers.py --peers 10 --chronon-ns 500000000
```

---

## Appendix B: REPL Commands

| Command | Description |
|---------|-------------|
| `status` | Peer table: index, TBID (short), RPC port, P2P port, alive/KILLED/NO, ticks |
| `stats` | Per-peer log breakdown: errors, warnings, benign, ticks |
| `peers` | Runs `foretias status` on every peer: tick and peer-count distribution (min/max/mean/stdev) |
| `sleep N` | Pause for N seconds (stats thread still runs) |
| `kill-random N\|N%` | Kill N random alive peers, or N% of alive |
| `kill-tbid <hex>` | Kill peers matching TBID prefix |
| `stamp <port> <msg>` | Stamp a message via the peer at that RPC port; saved to `<persist-dir>/stamps/stamp_<seq>_p<port>.json` |
| `verify <port> <msg> <file\|last>` | Server-side verify via the peer at that RPC port (quote multi-word messages) |
| `verify-with-proof <port> <msg> <file\|last>` | Client-side verify (fetches calendar records) via that peer |
| `demo-cli` | Print ready-to-copy-paste CLI examples for your swarm |
| `help` | Show this command list |
| `shutdown` / `quit` | Graceful shutdown with session summary (also on end of input, Ctrl-C, SIGTERM) |

---

## Appendix C: External CLI Quick Reference

When the peer manager is running, any `foretias` CLI can connect to any peer using its port:

```bash
# Stamp (connect to peer #N on port 5000+N):
foretias stamp -m "message" -s 127.0.0.1:5000 -o /tmp/stamp.json

# Verify (server-side — can be any peer):
foretias verify -m "message" -F /tmp/stamp.json -s 127.0.0.1:5005

# Verify with proof (client-side — downloads calendar records, verifies cryptographically):
foretias verify-with-proof -m "message" -F /tmp/stamp.json -s 127.0.0.1:5005

# Peer status (tick, TBID, peer-pool size):
foretias status --server 127.0.0.1:5005

# Stamp from file:
foretias stamp -M /tmp/document.txt -s 127.0.0.1:5000 -o /tmp/stamp.json
```

All CLI connections use the encrypted Noise_XX protocol on the RPC port. No raw JSON-RPC is exposed, so plain HTTP/`curl` to that port does not work. The libp2p ports (`--p2p-listen`) are for P2P traffic only; `--known-servers` takes a libp2p host:port, `-s/--server` takes an RPC host:port.

---

*Foretias — time integrity that survives.*
