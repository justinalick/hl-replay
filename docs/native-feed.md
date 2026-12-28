# Local binary block feed (HGB1)

Use this opt-in Unix stream when a local consumer needs the best 20 levels per
side and every maker execution at each chain height. The ordinary
[WebSocket server](server.md) stays available, including L4 and status.
The binary stream has no order identities beyond maker order IDs in fills,
no authentication and no replay request. Restrict the directory to your process.

```sh
cargo build --locked --release --features server
dir=$(mktemp -d)
target/release/hyperghost serve ~/hl/data --checkpoints ~/hl/l4 --market SOL=2 \
  --native-socket "$dir/sol.sock" --native-revision 1 \
  --max-clients 8 --max-buffer-mb 1
```

Supply exactly one market. Assign a positive revision in your instrument
registry and bump it whenever the definition changes. Validate the first
frame against that registry, including the symbol and both scales. Start
with a fresh private path on restart. The publisher never unlinks an existing
socket. Remove retired paths after the old process has stopped.

The server advances one joined block at a time when enabled. A new connection
receives the next completed block, including during validated startup catch-up.
Each message replaces both sides and contains fills for only that block.
A quiet block has zero fills. Check exchange age and checkpoint distance before
acting. Set a read deadline and treat silence past the deadline as stale.

```rust
use hyperghost::native::Reader;
use std::{os::unix::net::UnixStream, time::Duration};

fn consume(path: &str) -> std::io::Result<()> {
    let socket = UnixStream::connect(path)?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = Reader::new(socket);
    loop {
        let block = reader.read()?;
        // Validate desk-specific freshness and definition before use.
        println!("{} {} {:?}", block.coin, block.height, block.bids.first());
    }
}
```

For C++17, compile the streaming example and pass the connected socket on
stdin. The process exits nonzero at EOF, even after a valid final frame.

```sh
c++ -std=c++17 -O2 examples/native_reader.cpp -o native_reader
socat -u UNIX-CONNECT:"$dir/sol.sock" - | ./native_reader
```

## Continuity and failure handling

Every connection starts a new interval. Within it heights must increment by
one, and symbol, scales and revision must remain fixed. On any error discard
the partial block, stop using the old book and reconnect with a fresh reader.
Reconcile missed executions from a separate recording before resuming any
stateful strategy. A new full snapshot alone cannot recover missed fills.
The publisher drops existing peers on stop or reseed. Pending data already
accepted by the kernel can arrive before EOF. Monitor freshness independently.

The client limit and pending-byte budget apply separately to each transport.
Each turn accepts at most one native connection, encodes once and attempts
one nonblocking write per peer. An overflowing peer is closed, even mid-frame.
An unrepresentable block terminates the serving command with an error.
The default WebSocket-only loop is unchanged when the flags are absent.

## Wire contract

Little endian, no alignment padding. The first u32 counts the following
bytes (maximum 1 MiB). Offsets below start **after** that length.
Read exactly the body before exposing any fields. Reject unknown versions,
nonzero flags, bad counts, invalid sides and trailing bytes.

| Offset | Field |
| --- | --- |
| 0 | Four ASCII bytes `HGB1` |
| 4 | u64 instrument revision |
| 12 | u64 block height |
| 20 | u64 exchange timestamp in ns |
| 28 | u64 last verified checkpoint height |
| 36 | u32 price decimals |
| 40 | u32 size decimals |
| 44 | u8 symbol byte count S (1–255), u8 bid count B, u8 ask count A (each 0–20), u8 flags (0) |
| 48 | u32 execution count F |
| 52 | S bytes of UTF-8 symbol, then B bids, A asks and F executions |

Each level is i64 price, u64 total lots, u32 order count, best first.
Each execution is u64 maker order ID, u8 maker side (0 bid, 1 ask), i64
price, u64 executed lots. Preserve input order, including repeated maker IDs
and final fills. Divide price and lots by ten raised to their respective
decimal counts. Body length must equal `52 + S + 20*(B+A) + 25*F`.
The last byte completes the block. There is no partial update mode.

## Reproduce the measurements

```sh
cargo build --locked --release --features server --example serve_latency --example native_latency
taskset -c 1,2 target/release/examples/serve_latency --blocks 400
taskset -c 1,2 target/release/examples/native_latency
cargo test --features server --lib --test native_alloc --test server_fixture -- --nocapture
target/release/examples/native_latency --stream | ./native_reader
```

The first benchmark uses the existing l4Book subscription at recorded pace.
The second replays 10,000 SOL blocks from checkpoint 1260150000, including
931 maker executions. It precomputes identical logical frames to isolate
delivery. A producer thread starts timing before encoding and a consumer
timestamps after full decode. Both check every decoded frame against the same
source, outside the timed interval. One frame is in flight. Four rounds
alternate order. JSON uses serde and tungstenite text frames over loopback TCP
with TCP_NODELAY. HGB1 uses the publisher and reader over a connected Unix
socket pair. This JSON schema is a benchmark control. The public l4Book
channel carries different data. Neither benchmark measures trading latency.

### Shared-host sample

Linux VM on AMD EPYC 9V74 with process affinity restricted to CPUs 1 and 2.
These CPUs were shared. The recorded-pace WebSocket profile on the original
build produced 341 matched updates from 400 blocks. Node write to book was
329 µs median and 137 ms p99. Book to client was 402 µs median and 112.787 ms
p99. Overall latency was 851 µs median and 179.705 ms p99. These intervals
include wakeups and scheduling. Do not subtract the controlled transport
numbers below from this profile to forecast production latency.

Matched delivery runs follow. The CPU column counts user plus system time for
the entire process including validation and acknowledgements, in 10 ms ticks
per 10,000 blocks. Each latency column is in microseconds.

| Round | Transport | p50 | p99 | p99.9 | CPU ticks |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 | WS-JSON | 12.649 | 45.018 | 78.949 | 17 |
| 1 | UDS-HGB1 | 3.325 | 9.535 | 40.912 | 6 |
| 2 | UDS-HGB1 | 3.305 | 17.896 | 41.983 | 7 |
| 2 | WS-JSON | 12.409 | 45.028 | 1054.635 | 18 |
| 3 | WS-JSON | 13.090 | 48.293 | 74.141 | 18 |
| 3 | UDS-HGB1 | 3.085 | 28.503 | 368.728 | 9 |
| 4 | UDS-HGB1 | 3.285 | 9.414 | 43.516 | 5 |
| 4 | WS-JSON | 12.620 | 46.360 | 66.080 | 17 |

The median of the four p50s was 3.295 µs for native and 12.635 µs for JSON
(3.8×). Native improved p99 each time. Round three had a worse native p99.9.
Repeat on the target desk host under realistic load before setting a latency
budget. These comparisons change both transport and serialization.

* Application payloads averaged 861 bytes native and 821 bytes compact JSON,
  excluding WebSocket framing. Fixed-width binary cost more bytes on SOL.
* The separate allocation test counted zero heap allocations over 100 warmed
  HGB1 encode/decode cycles and 1,400 over 100 JSON cycles with 40 levels
  and one execution. This excludes live ingestion and socket internals.
* Creating a fresh socket pair, attaching and decoding a first block took
  2.974–4.076 µs median across rounds (1,000 attempts each). This excludes
  filesystem connect, waiting for new data and any reconciliation.
* A hot in-memory frame copy took 40 ns median and 60 ns p99 including timer
  overhead. This alone provides little reason to introduce shared memory.
