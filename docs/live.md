# Live mode: a verified L4 book from a running node

`hl-replay live` (Python `hl_replay.Live`, Rust `hl_replay::live::Live`) follows the files a non-validator node writes with `--write-raw-book-diffs --write-fills --batch-by-block` (and `--write-order-statuses`, used when present) and keeps one order-by-order book per market up to date as each block lands. It is a library with a polling loop plus a CLI that prints the book; `hl-replay serve` puts the same books behind a websocket ([server.md](server.md)). Hyperliquid's docs point node operators to `order_book_server`, which they describe as not actively maintained, and tell them to write their own; its public websocket has no L4 feed (issue #45).

```
hl-replay live ~/hl/data --checkpoints ~/hl/l4 --market SOL=2 --market xyz:GOLD=4 \
    --info-server 127.0.0.1:3001 --snapshot-every 600 --depth 5
```

```python
live = hl_replay.Live("~/hl/data", "~/hl/l4", {"SOL": 2}, info_server="127.0.0.1:3001")
for u in live.updates(seconds=60, every_ms=500):
    print(u["block"], u["health"], live.l2("SOL", 1))
```

## What is served

A book is served only after it was seeded from a checkpoint and every block since was read from every stream with no gap, no conflicting copy and no book error. Each event is checked by the book as it is applied: a remove or update of an unknown order, a size that does not match, or an `insertBefore` naming an order not at that level is an error. At every checkpoint that appears, the book is compared with it order by order, queue order included, as `verified_replay` does.

**Blocks after the last matched checkpoint are not yet verified.** `health()` (`Health::Serving { verified }`) gives the height of the last checkpoint matched, and `blocks_since_verified` says how many blocks the book has run past it. Those blocks passed the book's own checks; whether they equal the exchange's state is known at the next checkpoint. The CLI prints both on every line.

Anything below stops serving (`book()` returns `None`, the CLI prints `STOPPED serving: <reason>`) until a checkpoint at or after the bad block arrives. The book is then seeded from it and the blocks read since are applied. The rules are those of `hl-replay check` ([check.md](check.md)):

| Event | What happens |
|---|---|
| A stream skips blocks (a writer stall dropped them, node #154) | stop; reseed from a checkpoint past the gap |
| A block written again with the same content (a restart rewinds the output, node #136) | dropped, noted once per run |
| A block written again with different content | stop; never merged |
| A line cut off at the end of an hour file the node has left | dropped and noted; its block then counts as a gap if no copy follows |
| A malformed line, or maker fills with no matching `update` diff | stop |
| A checkpoint that differs from the book | stop, then reseed from that checkpoint and say so |
| No checkpoint for `--max-unverified` blocks (default 30,000) | stop: a book that can't be checked isn't served |
| One stream behind the others, or nothing new, for 5 s | a stall note; the book stays served, exact as of its head |

## Checkpoints

Files in `--checkpoints` named by height are used as they appear (scanned once a second, read on a background thread so a large one does not hold up the book): `hl-node compute-l4-snapshots` output from the node's periodic state, or info-server snapshots. With `--info-server`, live mode asks the node's info server for a `fileSnapshot` with `l4Snapshots` every `--snapshot-every` seconds and files it there by height. Those snapshots include user addresses: keep the directory private. On start, the book is seeded from the newest checkpoint whose next block the files hold; with none, it waits.

## Your orders and hypothetical ones

- `queue_ahead(coin, oid)`: size resting ahead of a real order at its level. `watch_cloid(cloid)` then `cloid_oid(cloid)` finds the oid from the node's order statuses.
- `place(coin, side, px, sz, latency, tif="alo")` (Rust `place_order`): a hypothetical order that pays no priority fee arrives `latency` blocks later and is sorted into that block as the offline simulator sorts it: into the block's last batch, post-only after the batch's post-only adds, GTC and IOC after its cancels and before its takers (after them when one of its takers paid a priority fee). A post-only order that would cross is rejected (`dropped`, with the reason); otherwise it rests at the back of its level. A GTC or IOC order takes what crosses, level by level, from the book as it stands at that point (`taker_fills`: block, price, size); a GTC remainder rests, an IOC remainder expires (`expired`). Taking does not change the real book (no impact: later events still trade the size it took). A resting order's place and fills are tracked with the simulator's own queue model (`sim::Queue`, including its post-only priority window). A test checks that seven orders of every kind end live exactly as `Simulator` ends them on the same fixture blocks. A stop in serving drops open hypothetical orders.

## Latency and cost

`--for <seconds>` ends a run and prints, per block: node write to book updated (the line's `local_time`, written by the node, to the moment the book holds the block, both on the same machine's clock; only blocks read while the node was writing them count), and decode plus apply time. Live mode polls the files every 2 ms (`LiveConfig::poll_every`), which bounds the first figure from below.

| Where | Write to book p50 / p99 | Decode + apply per block p50 / p99 |
|---|---|---|
| Simulated writer, SOL fixture at 20 blocks/s, cloud VM | 1.14 / 2.16 ms | 32 / 221 µs |
| Mainnet node (16 vCPU, SOL + xyz:GOLD, 3.5 min, 477 blocks read at the tip), 2026-12-17 | 106 ms / 1.41 s | 1.8 / 8.7 ms (plus 1.5 ms reading) |

On the mainnet node the book was seeded from an info-server snapshot and matched the next two snapshots exactly, about 1,250 blocks apart; nothing stopped it. Per-block cost there covers every coin's lines (the node writes all markets), so it is far above the fixture's. Mainnet blocks come about every 80 ms, so the reader keeps up with room to spare; it caught up 47,587 blocks in 210 s. The write-to-book figure is a small sample and its tail includes the end of the catch-up; the node itself wrote each block about 70 s after its block time on that machine, which no reader can recover.

## Still can't do

- Hypothetical orders that pay a priority fee, or whose taking changes the book (the offline simulator's impact mode).
- Read compressed (`.gz`, `.zst`) files as they grow: those are read as finished hours, for catch-up only.
- Notice a new file faster than the poll interval: no inotify.
- Serve a book between a stop and the next checkpoint, or verify blocks between checkpoints against anything but the book's own rules.
- Run without checkpoints: give `--info-server`, or run `compute-l4-snapshots` on each periodic state.
