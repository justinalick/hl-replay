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

Add `--native-only` to run without the WebSocket server. The socket and the
revision are then required, and no port is opened.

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
one, and symbol, scales and revision must remain fixed. Exchange time and verified
height cannot decrease. The verified checkpoint cannot exceed the block height. On any error discard
the partial block, stop using the old book and reconnect with a fresh reader.
Reconcile missed executions from a separate recording before resuming any
stateful strategy. A new full snapshot alone cannot recover missed fills.
The publisher drops existing peers on stop or reseed. Pending data already
accepted by the kernel can arrive before EOF. Monitor freshness independently.

The client limit and pending-byte budget apply separately to each transport.
Each turn accepts at most one native connection, encodes once and attempts
one nonblocking write per peer. An overflowing peer is closed, even mid-frame.
If the socket becomes writable during continuous traffic, one vectored write
drains queued bytes ahead of the new block. The byte budget applies to the
unsent remainder. If a block cannot be represented, the publisher closes
all native peers, logs the gap and continues serving WebSocket clients.
Library callers should use `Publisher::publish` for the same fail-closed
capture behavior. A failure to capture or encode requires discarding the
scratch frame. Never send the previous buffer again.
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
price, u64 executed lots (positive). Executions follow the joined book
diff order, including repeated maker IDs and final fills. Resizes and removals
are not executions. Both the live and batch node readers match maker side
and price when supplied in addition to order ID and quantity. An unmatched
book fill stops live delivery and fails verified replay. Older inputs missing
those fields rely on the diff. Known transfers (backstop liquidations,
auto-deleveraging, nettings between vaults) are excluded before matching.
A label not seen before counts as a trade only if the book shows one. Divide price and lots by ten raised to their respective
decimal counts. Body length must equal `52 + S + 20*(B+A) + 25*F`.
The last byte completes the block. There is no partial update mode.

## Reproduce the measurements

```sh
cargo build --locked --release --features server --example serve_latency --example native_latency
taskset -c 1,2 target/release/examples/serve_latency --blocks 400
taskset -c 1,2 target/release/examples/native_latency
cargo test --features server --lib --test native_alloc --test server_fixture -- --nocapture
python3 scripts/test_native_reader.py target/release/examples/native_latency ./native_reader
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

### Original shared-host sample before review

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

### Review rerun

Same fixture, release profile and CPU affinity. The Rust stream matched the
pre-review build byte for byte (8,613,275 bytes). The independent check
compares all 931 executions with the raw maker rows, including order, side,
price and lots. A separate recorded-pace WebSocket run, concurrent with other
tests, returned 340 matched updates. Node write to book was 274 µs median,
book to client 457 µs and overall 795 µs (202.881 ms p99).

The benchmark now holds a reader for 1,024 blocks before timing the paired
runs. On resumption, 801,454 pending bytes drained in four additional blocks
with no idle flush. Every byte matched the expected ordered stream. The
count depends on kernel buffers. A client that exceeds its pending budget
must still reconnect.

After the tests finished, the four delivery rounds gave the following
microsecond percentiles. CPU units are as above.

| Round | Transport | p50 | p99 | p99.9 | CPU ticks |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 | WS-JSON | 19.930 | 137.989 | 420.286 | 33 |
| 1 | UDS-HGB1 | 10.936 | 28.533 | 143.938 | 17 |
| 2 | UDS-HGB1 | 10.726 | 26.770 | 42.965 | 17 |
| 2 | WS-JSON | 19.760 | 44.207 | 75.875 | 29 |
| 3 | WS-JSON | 19.429 | 40.041 | 61.212 | 29 |
| 3 | UDS-HGB1 | 10.516 | 25.037 | 51.138 | 14 |
| 4 | UDS-HGB1 | 2.464 | 532.195 | 1879.345 | 44 |
| 4 | WS-JSON | 19.455 | 139.126 | 179.357 | 31 |

Round four lost both tail comparisons. Fresh socket-pair recovery medians
were 2.674–3.175 µs. Warmed allocation counts and payload sizes were unchanged.

To check whether the higher medians came from the revision, we ran the
original and revised binaries in order original, revised, revised, original.
These are medians of eight round percentiles per build and transport in µs.

| Build | Transport | p50 | p99 | p99.9 |
| --- | --- | ---: | ---: | ---: |
| 72191c3 | WS-JSON | 19.224 | 44.395 | 87.545 |
| 72191c3 | UDS-HGB1 | 10.654 | 85.001 | 187.804 |
| Revised | WS-JSON | 19.104 | 57.350 | 185.268 |
| Revised | UDS-HGB1 | 10.486 | 28.779 | 76.183 |

The native medians were similar across builds. Both transports showed large
tail variation. Treat the observed 1.8× median advantage over matched JSON
as specific to this host. Recheck under production load before sizing queues
or setting stale-feed deadlines.

### Diagnosing tail latency and testing a restart

Run the release benchmark with the same CPU affinity in both modes.

```sh
taskset -c 1,2 target/release/examples/native_latency
taskset -c 1,2 target/release/examples/native_latency --serial
```

Both modes transfer the same frames over real sockets. The default uses a
reader thread. The serial control reads on the writer thread immediately
after sending each small fixture message, removing the thread handoff.
It is a diagnostic control only. The benchmark reports the slowest ten
blocks per round, with nanoseconds from start to send return, positive time
from send return to completed receive, and decode time. For WebSocket,
receive includes framing. For HGB1 it ends at the final read. Send and
receive may overlap. These wall times include scheduling delays and cannot
prove which kernel or runtime operation caused a spike.

During idle turns the server polls again when an incomplete native write
makes progress. A blocked peer alone cannot keep the loop spinning.
The Unix CI tests require filesystem binding. They exercise the server
binary twice with a new reader and revision after killing and reaping
the first process. A second bind must fail both during service and after
a crash until the supervisor removes its own stale socket. A local sandbox
that denies Unix socket creation can still run the connected-pair tests.

### Choosing a reader and CPU placement

`Reader::new(socket)` keeps the exact-read behavior. With a dedicated stream,
`Reader::buffered(socket)` fetches up to 8 KiB per refill, so a typical SOL
frame can arrive in one syscall. It handles fragmented and larger frames.
Keep the reader for the lifetime of the connection because it may already
hold later blocks. Always check block age before acting on buffered data.

For Linux burst consumers, the following example uses a bounded polling window
and an explicit CPU from the worker's allowed set.

```rust
use hyperghost::native::{Reader, linux::{BurstInput, pin_current_thread}};
use std::{io, os::unix::net::UnixStream, time::Duration};

fn worker(path: &str, cpu: usize) -> io::Result<()> {
    pin_current_thread(cpu)?;
    let socket = UnixStream::connect(path)?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    let input = BurstInput::new(socket, Duration::from_micros(10))?;
    let mut reader = Reader::buffered(input);
    loop {
        let block = reader.read()?;
        // Enforce age, definition and risk checks here before acting.
        std::hint::black_box(block);
    }
}
```

Polling uses per-call nonblocking receives, then falls back to a blocking read.
The budget is per refill, capped at 1 ms. The socket timeout starts with the
blocking fallback. A zero budget disables polling. Use a blocking socket.
A quiet feed usually outlasts a short polling window. The next arrival still
needs a wakeup, so measure your actual interarrival pattern and CPU cost.

Affinity is optional and affects only the calling thread and threads it
subsequently creates. Pin dedicated workers after spawning their siblings.
Use an allowed CPU, check for contention and avoid assuming that adjacent
CPU IDs are separate physical cores. This changes neither scheduling
priority nor CPU isolation.

On Linux, compare exact reads, buffered reads, and 10 and 50 µs polling
windows with identical messages. The benchmark rotates the four variants.
Use CPUs available in your own affinity mask.

```sh
bench=target/release/examples/native_latency
taskset -c 1,2 "$bench" --handoff
HG_BENCH_CPUS=1,2 taskset -c 1,2 "$bench" --handoff
HG_BENCH_CPUS=1,2 HG_GAP_US=100 taskset -c 1,2 "$bench" --handoff
```

The CPU pair assigns writer then reader. The optional gap sleeps before
timing each send. Actual sleep can exceed the requested interval. CPU
ticks include both threads, validation and acknowledgement. Compare
multiple runs and check the slowest samples as well as round percentiles.

### Concurrent workloads

On Linux, add `--native-cpus 1,2` to the native serve command when CPUs 1
and 2 and at least one other CPU are allowed. The first CPU runs the
publisher and the WebSocket loop. The second is for a **separate reader**.
Pin that reader yourself with `pin_current_thread(2)` or `taskset -c 2`.
The server starts the monitor and live helpers with both CPUs excluded
from their inherited mask. Helpers it starts later, to read a checkpoint,
compare the book with it or ask the info server, leave the publisher's CPU
before they do any work. Duplicate, unavailable or insufficient CPUs
fail startup. Launch without this flag to retain the existing placement.

This cannot reserve cores or move unrelated jobs. Check physical core and
SMT topology, host steal time and container CPU quotas. Put analytics,
replay, compression and other CPU-intensive jobs on the remaining cores.
To reproduce contention on a test host with logical CPUs 1 through 4,
run this Bash control with the release binary. It keeps both load
processes alive during each measurement. Repeat in reverse order.

```bash
bench=target/release/examples/native_latency
compare_load() (
    set -e
    taskset -c "$1" yes >/dev/null & first=$!
    taskset -c "$2" yes >/dev/null & second=$!
    trap 'kill "$first" "$second" 2>/dev/null || true' EXIT
    HG_BENCH_CPUS=1,2 taskset -c 1-4 "$bench" --handoff
)
compare_load 1 2
compare_load 3 4
```

### Embedded HGB1 consumers

If the strategy already shares the publisher's thread and receives
complete binary packets, keep one `InlineReader` per uninterrupted stream.
It borrows the packet during decoding and reuses storage for the result.
Pass exactly one length-prefixed packet. On any error, stop using the
reader and reconcile missed fills before resuming with a fresh snapshot.
Discard it on a stop or reseed even if the next height looks contiguous.

```rust
use hyperghost::native::InlineReader;

fn consume(packets: &[Vec<u8>]) -> std::io::Result<()> {
    let mut reader = InlineReader::default();
    for packet in packets {
        let frame = reader.read(packet)?;
        // Apply the same instrument, freshness and risk checks as for UDS.
        std::hint::black_box(frame);
    }
    Ok(())
}
```

The Linux handoff benchmark also reports `inline-HGB1` for encode through
validated decode on the writer CPU. It excludes socket delivery, reader
wakeup, ingestion and strategy work. An embedded consumer can stall its
producer, so keep blocking I/O off that thread. If you already have a
typed Frame and need no binary boundary, borrow it directly. Separate
processes should use the socket reader.
