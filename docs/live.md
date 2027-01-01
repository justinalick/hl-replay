# Live mode: a verified L4 book from a running node

`hyperghost live` (Python `hyperghost.Live`, Rust `hyperghost::live::Live`) follows the files a non-validator node writes with `--write-raw-book-diffs --write-fills --batch-by-block` (and `--write-order-statuses`, used when present) and keeps one order-by-order book per market up to date as each block lands. It is a library with a read loop (woken by inotify when the node writes, polling as a fallback) plus a CLI that prints the book; `hyperghost serve` puts the same books behind a websocket ([server.md](server.md)). Hyperliquid's docs point node operators to `order_book_server`, which they describe as not actively maintained, and tell them to write their own; its public websocket has no L4 feed (issue #45).

```
hyperghost live ~/hl/data --checkpoints ~/hl/l4 --market SOL=2 --market xyz:GOLD=4 \
    --info-server 127.0.0.1:3001 --snapshot-every 600 --depth 5
```

```python
live = hyperghost.Live("~/hl/data", "~/hl/l4", {"SOL": 2}, info_server="127.0.0.1:3001")
for u in live.updates(seconds=60, every_ms=500):
    print(u["block"], u["health"], live.l2("SOL", 1))
```

## Every block and execution

Build from the repository root with `python -m pip install ./python ./terminal`. Use a dedicated reader for the [terminal](../terminal/README.md#live-queue-monitor) or for your own consumer.

```python
import hyperghost

reader = hyperghost.Live("~/hl/data", "~/hl/l4", {"SOL": 2})
for update in reader.block_updates(depth=5):
    if update["reset"]:
        print("reset", update["notes"])
    if update["block"] is None:
        continue
    frame = update["markets"]["SOL"]
    print(update["block"], update["block_time_ns"], frame["l2"])
    for fill in frame["executions"]:
        print(fill["maker_oid"], fill["side"], fill["px"], fill["sz"])
```

- Pass `include_l4=False` to `poll_block` or `block_updates` to skip building per-order rows. The `l4` key is absent in this mode. The reader still tracks every order and delivers every block, aggregate level within depth and execution. The default includes queues.
- `Live.poll_block(depth)` is the non-waiting version. A null block can indicate a control message, checkpoint loading or idle time. `blocks` counts newly decoded blocks. It can be zero while delivering a buffered block. Always check `block` for delivery.
- Rust callers use `Live::poll_block()` to borrow one `LiveBlock` and its market books until the next poll. Each market exposes the native event slice and an `executions()` iterator over maker fill events and quantities. Repeated calls drain a burst. Only wait when no frame, decoded block or note was returned.
- The stream begins after the seed checkpoint. Block timestamps survive empty markets and checkpoint catch-up. During catch-up read the returned frame because ordinary head accessors can already be ahead. Avoid mixing this cursor with `poll`, `run` or `updates` on the same reader. Those methods retain their latest-state semantics.
- Each market frame contains `l2` and `l4` in the same tuple formats as the corresponding live accessors, scoped to the selected levels. Executions cover all prices and retain native event order. Side B means an aggressive buy and A a sell. Only matched maker fills count. A resize, cancellation, hypothetical fill or final removal after a fill never creates another print. The terminal trade key combines height and native sequence per market. It is a local identifier.
- Reset local state before consuming a frame with `reset=True`. Only serving books are published. A gap or checkpoint mismatch can invalidate prior observations. A new checkpoint establishes a fresh boundary. Recover missing periods from verified archives where available. Monitor verified height, lag and disk usage when consuming bursts.

## Can I still use the last frame?

A serving reader can be catching up. Use the timestamp of the delivered
frame. A strategy that checks only on arrival cannot notice silence.
With a build from this checkout, run the following on a single thread
on **every timer tick**, even when there is no new block. Supply your own
limits. On our mainnet node the newest block was 0.84 s old at the median, and
the distance to the last matched checkpoint climbs past 10,000 blocks with the
node's own checkpoints (about 8,700 with a snapshot every 10 minutes). Limits
below those block most frames.

```python
from hyperghost.freshness import FrameGuard

guard = FrameGuard(max_age_ns=3_000_000_000, max_silence_ns=2_000_000_000,
                   max_unverified=12_000)
latest = None

def tick(reader):
    global latest
    update = reader.poll_block(depth=5)
    guard.observe(update)
    if update["reset"]:
        latest = None  # also clear any rolling strategy state here
    if update["block"] is not None:
        latest = update
    reason = guard.reason()
    return (latest if reason is None else None), reason
```

Call `guard.reason()` again immediately before using a cached frame. Idle
polls leave the monotonic expiry running. A stale, future-dated or too
distant frame stays blocked until a new eligible frame. A skipped,
duplicate or reversed height, or loss of serving state, requires a serving
reset or a fresh reader and guard. Discard both on a poll exception.
If the host clock is set back, blocks can read `stale` for up to one more
`max_age_ns`, because the guard keeps the later time until then.
Use a synchronized host clock. The guard cannot detect a consistently
wrong clock, validate fills or withdraw outstanding orders. Keep an
independent watchdog for a stalled reader thread. Continue recording all
frames for research even when suppressing decisions.

## No node? Try it on a fake one

`--demo` plays a recorded node fixture into a temporary directory exactly as a node writes it (hourly files under `node_*_by_block/hourly/`, block by block at the recorded block pace, each line's `local_time` stamped as it is written, the closing checkpoint dropped in when its block lands) and follows it. From a clone of the repository:

```
hyperghost live --demo tests/fixtures/node --speed 20
```

With only pip: `LiveDemo` uses the bundled SOL fixture (`hyperghost live --demo "$(python -c 'import hyperghost; print(hyperghost.node_fixture_dir())')"` does the same from the CLI).

```python
with hyperghost.LiveDemo(speed=20) as demo:
    for u in demo.live.updates(seconds=60, every_ms=1000):
        print(u["block"], demo.live.health(), demo.live.l2("SOL", 1))
```

It seeds from the opening checkpoint, serves, and ends with `book matches checkpoint 1260160000` after the 10,000 blocks (about 12 minutes at `--speed 1`). `tests/fixtures/node_hip3` (xyz:GOLD, with order statuses) plays the same way.

## What is served

A book is served only after it was seeded from a checkpoint and every block since was read from every stream with no gap, no conflicting copy and no book error. Each event is checked by the book as it is applied: a remove or update of an unknown order, a size that does not match, or an `insertBefore` naming an order not at that level is an error. At every checkpoint that appears, the book is compared with it order by order, queue order included, as `verified_replay` does.

**Blocks after the last matched checkpoint are not yet verified.** `health()` (`Health::Serving { verified }`) gives the height of the last checkpoint matched, and `blocks_since_verified` says how many blocks the book has run past it. Those blocks passed the book's own checks; whether they equal the exchange's state is known at the next checkpoint. The CLI prints both on every line.

To run it as a service with a health check and alerts, see [running-live.md](running-live.md).

Anything below stops serving (`book()` returns `None`, the CLI prints `STOPPED serving: <reason>`) until a checkpoint at or after the bad block arrives. The book is then seeded from it and the blocks read since are applied. The rules are those of `hyperghost check` ([check.md](check.md)):

| Event | What happens |
|---|---|
| A stream skips blocks (a writer stall dropped them, node #154) | stop; reseed from a checkpoint past the gap |
| A block written again with the same content (a restart rewinds the output, node #136) | dropped, noted once per run |
| A block written again with different content | stop; never merged |
| A line cut off at the end of an hour file the node has left | dropped and noted; its block then counts as a gap if no copy follows |
| A malformed line, or maker fills with no matching `update` diff | stop |
| A block whose block time is earlier than the latest block time read (equal is fine) | stop before the block reaches the book or the log a checkpoint replays; reseed from a checkpoint at or after the last such block. The latest block time is a high-water mark that is never lowered, not even by a reseed: after a block time that is too high, every later block stays refused (the reason says so) until block time passes it, so no block is ever served with a time earlier than one served before |
| A checkpoint that differs from the book | stop, then reseed from that checkpoint and say so |
| No checkpoint for `--max-unverified` blocks (default 30,000) | stop: a book that can't be checked isn't served |
| A checkpoint file that can't be read | noted once; read again when its size or time changes, so a file still being copied in is not lost |
| One stream behind the others, or nothing new, for 5 s | a stall note; the book stays served, exact as of its head |

A finished compressed hour (`.gz` or `.zst`) is decoded to its end, every gzip member and CRC or every zstd frame and its checksum, before any of its blocks is used. A damaged hour (cut off, a bad checksum, a bad block or later frame, junk after the last frame) is then an error from `poll` (Python raises), naming the file, with no block of that hour applied; the hours before it are served whole first, and later polls check the hour again, so a repaired file is picked up. The check and the read use one open file, rewound between them, so the bytes served are the bytes checked even if the file is replaced at its path meanwhile (a file rewritten in place is not guarded). The check runs on a thread per stream, and `poll` returns without new blocks while it runs. It costs a second decode of each finished compressed hour during catch-up and no disk space. Measured: a 1.58 GB (decoded, 115 MB compressed) zstd hour of repeated fixture lines took 8.8 to 10.7 s to check on a loaded 8-core machine, 150 to 180 MB/s decoded (`zstd -t` takes 3.5 s on the same file). Opening inside a compressed hour decodes it twice (the check, then the read from its top to the start block); a reseed from a checkpoint reads no file again. The plain hour being written is read as before: a fault there is found where it is read.

While one stream waits for another, at most 64 MB of lines per stream are read ahead (`LiveConfig::max_read_ahead`), so a stalled stream or a long catch-up does not grow the memory. An hour may be compressed or deleted by a cron job while it is followed: `16` and `16.gz` are one hour.

## Checkpoints

With file watching enabled, live mode can discover a checkpoint on a rename into place or a write close. Publish completed files by atomic rename. Live mode still scans once a second to recover from missing notifications or a full queue. A notification only schedules a file for normal loading and verification.

A background thread reads height-named files in `--checkpoints`, including `hl-node compute-l4-snapshots` output from the node's periodic state, or info-server snapshots. With `--info-server`, live mode asks the node's info server for a `fileSnapshot` with `l4Snapshots` every `--snapshot-every` seconds and files it there by height. Those snapshots include user addresses: keep the directory private. Each is about 330 MB on mainnet, so once a later one has matched, live mode deletes the ones it took itself (about 2 GB an hour otherwise at the default interval); those a killed run left behind are deleted by the next one, which finds them listed in `.hyperghost-snapshots` in that directory. `--keep-snapshots` (Python `keep_snapshots=True`) keeps them. Files it did not ask for are never deleted. When serving stops, it asks for a snapshot at once instead of waiting for the next one due, and after a failure again in 10 seconds, then 20, 40, 80 and every 2 minutes. On start, the book is seeded from the newest checkpoint whose next block the files hold. With none, or one more than 10,000 blocks behind the files, and `--info-server` given, live mode first asks the info server for a snapshot and starts right after its height, jumping into the hour file by bisection on its block numbers rather than reading the hour from its top (on mainnet an all-coin hour of diffs is gigabytes; the real-node run below spent 210 s catching up 47,587 blocks this way before this change). With neither, it starts at the newest hour and waits for a checkpoint.

## Your orders and hypothetical ones

- `queue_ahead(coin, oid)`: size resting ahead of a real order at its level. `watch_cloid(cloid)` then `cloid_oid(cloid)` finds the oid from the node's order statuses.
- `place(coin, side, px, sz, latency, tif="alo")` (Rust `place_order`): a hypothetical order arrives `latency` chain blocks later and is sorted into that block as the offline simulator sorts it (an order Hyperliquid rejects for its price or size, as `simulate` does, raises `ValueError`: off the coin's grid, not positive, more than 5 significant figures for a fractional price, or under $10; so does a `latency` that would carry the arrival past the largest block height): into the block's last batch, post-only after the batch's post-only adds, GTC and IOC after its cancels and before its takers (after them when one of its takers paid a priority fee). A post-only order that would cross is rejected (`dropped`, with the reason); otherwise it rests at the back of its level. A GTC or IOC order takes what crosses, level by level, from the book as it stands at that point (`taker_fills`: block, price, size); a GTC remainder rests, an IOC remainder expires (`expired`). Taking does not change the real book (no impact: later events still trade the size it took). A resting order's place and fills are tracked with the simulator's own queue model (`sim::Queue`, including its post-only priority window). Live `latency` counts chain blocks; `Simulator`, `simulate` and `own-orders` count only blocks that touch the coin, so the same `latency` lands later offline wherever the coin skips blocks (on the bundled fixtures, SOL touches 82.6% of blocks and xyz:GOLD 44.2%: on GOLD, offline latency 3 lands about 6.8 chain blocks out). A test checks that seven orders of every kind end live exactly as `Simulator` ends them on the same fixture blocks, for an arrival block whose predecessor also touches the coin, where the two units agree. A stop in serving drops open hypothetical orders.
- `place(..., rate_bps=)` (Rust `place_order_paying`): the order pays for priority, by the rules the simulator uses ([priority-fees.md](priority-fees.md)). `virtual_order` then gives `priority_fee` (USDC), `priority_jumped` and `priority_passed`.
  - **Post-only:** needs what the others pay, read from the node's own `replica_cmds` as it writes them: `Live(..., replica_cmds="~/hl/data/replica_cmds", asset_ids={...})` (BTC, ETH and SOL are built in), Rust `LiveConfig::priority`. The node must run with `--replica-cmds-style actions-and-responses`; the default style leaves out the responses, which name the orders. A block waits up to 200 ms for its rates, only while a hypothetical order's place depends on them. If they come later than that, `rates_missing` counts the block, and in it only adds the data shows jumping (`insertBefore`) go ahead of your order. After a late block, blocks wait again once the feed's newest block is no more than the wait older than the block before the one being read; a feed further behind is not waited for. The files are read in turn, each from where the last one ended, so a reader held up while the node wrote two files does not pass over the first. `priority_error()` says why the feed ended, if it did.
  - **IOC:** ranked against the takers of its block by the rates in `replica_cmds`, or by the fees on their fills with `hype_px=` (keep it current with `set_hype_px`). With neither, it runs after every taker that paid.
  - **GTC** orders can't pay, on Hyperliquid or here.
  - Tests check both kinds against the simulator, order for order: IOC orders at four rates in every SOL fixture block where a taker paid, and post-only orders at four rates through 3,000 blocks of xyz:GOLD with the rates arriving file by file.

## Latency and cost

`--for <seconds>` ends a run and prints, per block: node write to book updated (the line's `local_time`, written by the node, to the moment the book holds the block, both on the same machine's clock; only blocks read while the node was writing them count), and decode plus apply time.

Live mode watches the stream and checkpoint directories (inotify on Linux, through the `notify` crate) and reads as soon as the node writes; with no notification for 100 ms (`LiveConfig::rescan_every`) it reads anyway, so a missed one costs at most that. If the watch can't be set up (no inotify, a filesystem that sends no events, the watch limit reached), it says so and polls every 2 ms (`LiveConfig::poll_every`), as before; `watch=False` forces that. Rerun the first table rows with `cargo run --release --example live_latency [-- --poll]`.

| Where | Write to book p50 / p99 | Decode + apply per block p50 / p99 |
|---|---|---|
| Fake node (`--demo`), SOL fixture at its recorded pace, 3,000 blocks, cloud VM, watching | 0.47 / 1.77 ms | 47 / 336 µs |
| The same, polling every 2 ms (0.5.2's only mode) | 1.14 / 2.32 ms | 48 / 316 µs |
| Mainnet node (16 vCPU, SOL + xyz:GOLD, 3.5 min, 477 blocks read at the tip), 2026-12-17 | 106 ms / 1.41 s | 1.8 / 8.7 ms (plus 1.5 ms reading) |
| Mainnet node, 4 h soak (16 vCPU, BTC + ETH + SOL + xyz:GOLD, 202,408 blocks, 23 M events), 2026-12-17 | 57.6 ms / 2.97 s | 2.0 / 12.2 ms (plus 1.7 ms reading) |

On the mainnet node the book was seeded from an info-server snapshot and matched the next two snapshots exactly, about 1,250 blocks apart; nothing stopped it. Per-block cost there covers every coin's lines (the node writes all markets), so it is far above the fixture's. Mainnet blocks come about every 80 ms, so the reader keeps up with room to spare; it caught up 47,587 blocks in 210 s. The write-to-book figure is a small sample and its tail includes the end of the catch-up; the node itself wrote each block about 70 s after its block time on that machine, which no reader can recover.

**4-hour soak (2026-12-17, 08:27 to 12:27 UTC).** Started with an empty checkpoint directory and `--info-server`: the snapshot (block 1260818123) was on disk 1.0 s after start, and the book served after catching up 45 blocks. Over 4 hours it matched all 23 later info-server snapshots exactly (every 10 minutes, about 8,700 blocks apart), across 4 hour rollovers on each of the three streams, with 0 stops, gaps, conflicting copies, cut-off lines or unusable checkpoints; the directory watch stayed on throughout. It kept serving through two node outages of about 4 minutes each (reported as stalls; 16 more stalls of 5 to 8 s were the node writing fills late). Memory was 81 MB at start and flat at 237 MB from the second hour, peaking at 562 MB while reading a snapshot. That node was a poor feed: it synced from one slow peer, ran about 74 s behind the chain all day and delivered blocks in bursts, so its write-to-book figure says more about the node than about hyperghost. The fake-node rows are the reader's own latency. On the same node `hyperghost serve` added 0.38 ms p50 (1.9 ms p99) from book to websocket client ([server.md](server.md)).

## Still can't do

- Hypothetical orders whose taking changes the book (the offline simulator's impact mode). Resting ones do share each traded lot, as offline; `Live(flow="per_order")` (Rust `LiveConfig::flow`) fills each on its own.
- Show that the rates keep up on a mainnet node: `replica_cmds` is about 2 GB compressed per 10,000 blocks, and the feed was tested on the fixtures only.
- Read compressed (`.gz`, `.zst`) files as they grow: those are read as finished hours, for catch-up only.
- Wake on change where the OS sends no file events (some network filesystems): it falls back to reading every 100 ms while watching, or every 2 ms with `watch=False`.
- Serve a book between a stop and the next checkpoint, or verify blocks between checkpoints against anything but the book's own rules.
- Run without checkpoints: give `--info-server`, or run `compute-l4-snapshots` on each periodic state.

### Ordered fault delivery and integrity counters

Read-ahead may see a later gap before the consumer has received earlier blocks. A fault now waits behind the valid prefix and stops delivery at its affected height. A conflict involving an already delivered height invalidates continuity immediately. Reset downstream state and use verified archives for repairs.

`Live.stream_counts()` in Rust and `live.stats()["integrity"]` in Python report cumulative per-input counters. Each Python block update also carries `integrity`. Expected is received advancing heights plus intervening missing heights. Duplicate lines include conflicting copies and are counted separately. Counts include input read-ahead and can exceed the delivered height count. They cover the observed range of each file stream and cannot certify data before its first line.
