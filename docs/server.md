# Websocket server: live books for other programs

`hyperghost serve` runs [live mode](live.md) and serves its books over a websocket. Use it when a bot in another process or language needs a node's L4 or L2 book and how much has been checked. It needs a build with the `server` feature:

```
cargo install --locked hyperghost --features server
hyperghost serve ~/hl/data --checkpoints ~/hl/l4 --market SOL=2 --market xyz:GOLD=4 \
    --info-server 127.0.0.1:3001 --listen 127.0.0.1:8000
```

The options are those of `hyperghost live` (node data directory, `--checkpoints`, `--market`, `--markets`, `--info-server`, `--snapshot-every`, `--max-unverified`, `--no-statuses`, `--for`), plus `--listen <addr:port>` (default `127.0.0.1:8000`) `--max-clients <n>` (default 256), `--max-buffer-mb <n>` (default 64) and, as for `live`, `--metrics <addr:port>` with `--max-age <seconds>`. To leave it running as a service, with alerts and a proxy: [running-live.md](running-live.md). The server sends no user addresses, but anyone who can connect sees the books: if you listen beyond localhost, put it behind your own firewall or proxy. It has no TLS and no authentication.

For a local single-market Rust or C++ consumer, see [the opt-in binary block feed](native-feed.md).

## Requests

The request format is the one Hyperliquid's API and `order_book_server` use:

```json
{"method": "subscribe",   "subscription": {"type": "l4Book", "coin": "SOL"}}
{"method": "unsubscribe", "subscription": {"type": "l4Book", "coin": "SOL"}}
```

| `type` | Fields | Sends |
|---|---|---|
| `l2Book` | `coin`, `nLevels` (1 to 100, default 20) | the top levels after every poll that read new blocks |
| `l4Book` | `coin` | one `Snapshot`, then one `Updates` per block that changed the coin's book |
| `status` | none | serving or not, at subscribe, on every seed, match, stop or stall, and every 10 seconds |
| `orderQueue` | `coin`, `oid` | an order's price, size and the size ahead of it, at subscribe and when any of them changes |

Every reply has the shape `{"channel": ..., "data": ...}`. A subscribe or unsubscribe is answered on `subscriptionResponse` with the request echoed back. A bad request is answered on `error` with a message. Bad requests include an unknown coin, `nSigFigs` or `mantissa`, `trades`, and a repeat subscription.

## Messages

Every book message carries `height` (the block), `verified` (the height of the last checkpoint the book matched, order by order and in queue order) and `blocksSinceVerified`. Blocks since `verified` passed the book's own checks on every event. Whether they equal the exchange's state is only known at the next checkpoint (see [live.md](live.md#what-is-served)). Prices and sizes are decimal strings and `time` is block time in ms. The values below are illustrative.

```json
{"channel": "l2Book", "data": {"coin": "SOL", "time": 1770393602123, "height": 1260155000,
  "verified": 1260150000, "blocksSinceVerified": 5000,
  "levels": [[{"px": "84.12", "sz": "310.5", "n": 4}, ...], [{"px": "84.13", ...}, ...]]}}

{"channel": "l4Book", "data": {"Snapshot": {"coin": "SOL", "time": ..., "height": 1260155000,
  "verified": 1260150000, "blocksSinceVerified": 5000,
  "levels": [[{"coin": "SOL", "side": "B", "limitPx": "84.12", "sz": "12.5", "oid": 301889}, ...], [...]]}}}

{"channel": "l4Book", "data": {"Updates": {"coin": "SOL", "time": ..., "height": 1260155001,
  "verified": 1260150000, "blocksSinceVerified": 5001, "order_statuses": [],
  "book_diffs": [
    {"coin": "SOL", "oid": 301901, "side": "A", "px": "84.15", "raw_book_diff": {"new": {"sz": "3"}}},
    {"coin": "SOL", "oid": 301902, "side": "A", "px": "84.15", "raw_book_diff": {"new": {"sz": "1", "insertBefore": 301901}}},
    {"coin": "SOL", "oid": 301889, "side": "B", "px": "84.12", "raw_book_diff": {"update": {"origSz": "12.5", "newSz": "10"}}},
    {"coin": "SOL", "oid": 301877, "side": "B", "px": "84.11", "raw_book_diff": "remove"}]}}}

{"channel": "status", "data": {"serving": true, "verified": 1260150000, "blocksSinceVerified": 5001,
  "head": 1260155001, "time": ..., "headAgeMs": 412, "sinceLastBlockMs": 35, "markets": ["SOL"]}}
{"channel": "status", "data": {"serving": false, "reason": "...", "needCheckpointAtOrAfter": 1260157000, ...}}

{"channel": "orderQueue", "data": {"coin": "SOL", "oid": 301889, "height": 1260155001,
  "verified": 1260150000, "blocksSinceVerified": 5001,
  "resting": true, "side": "B", "px": "84.12", "sz": "10", "ahead": "0"}}
```

`headAgeMs` is the age of the newest block by its block time, and `sinceLastBlockMs` the time since the server last read one. A book can be exact and old: check them.

Snapshot orders are best price first, and in queue order within a level. Apply the `book_diffs` of an `Updates` in the order given. `new` rests an order at the back of its level, or directly in front of `insertBefore` (a post-only order that paid for priority). `update` changes a resting order's size, by a fill or a cut that is not a trade. `remove` takes the order off the book. A client that does this from the snapshot holds the server's book exactly; the test below checks that.

## When serving stops

A gap, a conflicting rewrite, a book error, a checkpoint mismatch or too long without a checkpoint stops serving (the rules are in [live.md](live.md#what-is-served)). Then:

1. Every client with a book subscription gets `{"channel": "error", "data": "STOPPED serving: <why>. ..."}`, and `status` subscribers get `serving: false`.
2. No book message is sent until a later checkpoint seeds the book again.
3. Each `l4Book` subscription then gets a new `Snapshot`. Throw away the old book. `l2Book` and `orderQueue` simply resume.

A mismatch can reseed within one poll, with no gap in the block numbers. The server still sends the error and a new `Snapshot`, never `Updates` on top of the old book.

## Compared with `order_book_server`

Hyperliquid's [`order_book_server`](https://github.com/hyperliquid-dex/order_book_server) is the example its docs point node operators to. Its docs page calls it "not actively maintained" ([Optimizing latency](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/optimizing-latency), last updated 2026-11-12). Its repository did add `insertBefore` handling on 2026-07-15. It has no license file, so none of its code is used here. Only its message format is followed, so that its clients need few changes:

| | `order_book_server` | `hyperghost serve` |
|---|---|---|
| Requests, envelope, `l2Book` and `l4Book` shapes | | same |
| User addresses | in snapshots, diffs and trades | never sent |
| `order_statuses` in `Updates` | the node's statuses | always empty |
| `l4Book` snapshot orders | full order (user, time, order type, trigger fields) | `coin`, `side`, `limitPx`, `sz`, `oid` |
| `book_diffs` entries | `user`, `oid`, `px`, `coin`, `raw_book_diff` | `coin`, `oid`, `side`, `px`, `raw_book_diff` |
| `trades` | yes | no |
| `l2Book` `nSigFigs`, `mantissa` | yes | no (exact price levels only) |
| `Updates` per block | blocks with updates | blocks that changed this coin's book |
| On a checkpoint mismatch | exits | stops serving, says so, serves again from the next checkpoint |
| How far from the last check | not said | `verified`, `blocksSinceVerified` on every message, and `status` |
| Queue position of one order | no | `orderQueue` |
| Compression | permessage-deflate | none |

## How it runs

One thread runs everything. After each poll of the node's files, the server accepts connections, sends what changed, then answers new requests with the state as of that block. All sockets are non-blocking. The book is only read between polls, so no lock is taken and a client never sees a half-applied block. Each message is built once per poll and shared by every client that needs it. A client that falls more than `--max-buffer-mb` (default 64) behind is disconnected, as is one that sends nothing for 60 seconds, not even an answer to the pings the server sends every 15 (websocket libraries answer them unasked), and one that has not finished its handshake in 10. A client may hold 1,000 subscriptions, and a request may be 64 KiB.

Tests: `tests/server_fixture.rs` (run with `cargo test --features server`) feeds the public SOL node fixture to the server as if a node were writing it. A websocket client rebuilds the L4 book from one `Snapshot` and about 7,000 `Updates`. It ends equal, order by order and in queue order, to the batch replay that matched the closing checkpoint. A second test files a wrong checkpoint: the client gets the `STOPPED` error, no `Updates` on top of its old book, and a fresh `Snapshot` once the next checkpoint matches.

## Decision trace on the bundled recordings

Build the example and install the bindings from the same revision. Run
from the repository root. Each run reconciles both complete fixtures
before starting a single-market experiment.

```sh
cargo build --release --features server --example serve_latency
python -m pip install ./python
python scripts/decision_trace.py --coin SOL --blocks 64 --age-ms 500 --silence-ms 200 --out sol.jsonl
python scripts/decision_trace.py --coin xyz:GOLD --blocks 64 --age-ms 500 --silence-ms 200 --stress --out gold-stress.jsonl
```

The script needs Python 3.11 or later. It plays recordings only: it needs no
node, account or orders.

The first block warms up the readers. One writer follows the original
chain cadence. The scheduled clock continues through stalls. Stress pauses
the writer for 300 ms, delays fills by 200 ms, rotates the hour file and
pauses the subscriber for 250 ms. An independent Python reader polls
depth one. The Rust reader drives a loopback L2 client. All three check
whether the best bid is below the best ask. This probe measures decision
overhead without submitting orders. It makes no claim about strategy PnL.

Each JSONL row retains the scheduled opportunity even if no decision was
received. Generation is one per fresh process. Key within a run by reader,
market, generation, height and local sequence. Receipt means the joined
lines entered decoding, including any time already spent waiting in
the input buffers in write-to-reader delay. Write is sampled immediately
before the final append. WebSocket shares Rust's apply span. All durations
are ns. Raw recorded timestamps are Unix ns. Other timestamps use the
driver monotonic clock. A bracketed UTC sample maps the Rust origin to
the driver on this same host. The report includes the calibration width
and the Python rows include the FFI sampling width. Do not combine hosts
or infer absolute UTC accuracy from these widths. Negative intervals
fail the run. Undrained backlog has no finite drain time.

Age adds the original node write lag to schedule-to-decision time.
Silence measures elapsed time between decisions including rejected ones.
The explicit limits above are illustrative. To freeze a strategy budget,
replace both limits with `--calibration plan.json`. Supply the following
fields from an earlier, held-out window, without using the evaluation rows.

- `strategy`, `coin`, `end_height` and the positive `clear_to` result from
  [break-even analysis](backtest.md). An inconclusive curve is refused.
- `horizon_ns` maps each tested active-block count (string key) to observed
  elapsed times across that many active blocks. `outbound_ns` reserves time
  for the outgoing action. `receipt_gaps_ns` contains observed feed gaps.

The age limit uses the lower fifth percentile at clear_to less the reserve.
Silence is capped at the smaller of that limit and the observed p99 gap.
This is a policy choice. Verify the provenance of those inputs separately.

### Short same-host check

Release build, shared Linux host, first 64 timed heights per run.
All 768 reader observations paired, no clock reversals. Every accepted
probe had an uncrossed touch. The node that recorded GOLD was about 14 minutes
behind the chain, so no GOLD block meets a 500 ms age limit and its Eligible
column says nothing about the readers. Both p99 and p99.9 are **provisional** and equal
the maximum here. The JSON report flags any percentile with fewer than
100 expected observations in its upper tail. Timings below are microseconds.

| Market | Stress | Reader | p50 | p99 / p99.9 / max | Longest blackout | Peak queued | Longest drain | Eligible / 64 |
|---|---|---|---:|---:|---:|---:|---:|---:|
| SOL | no | rust | 388 | 9528 | 142821 | 1 | 9528 | 64 |
| SOL | no | python | 432 | 11342 | 141724 | 1 | 11342 | 64 |
| SOL | no | websocket | 715 | 15581 | 142246 | 1 | 15581 | 64 |
| SOL | yes | rust | 532 | 301878 | 356030 | 5 | 302289 | 61 |
| SOL | yes | python | 583 | 300916 | 354594 | 5 | 301597 | 61 |
| SOL | yes | websocket | 1191 | 302412 | 356414 | 5 | 302447 | 60 |
| xyz:GOLD | no | rust | 457 | 12628 | 100330 | 1 | 12628 | 0 |
| xyz:GOLD | no | python | 491 | 15312 | 101147 | 1 | 15312 | 0 |
| xyz:GOLD | no | websocket | 795 | 13899 | 100569 | 1 | 13899 | 0 |
| xyz:GOLD | yes | rust | 409 | 300332 | 353113 | 5 | 301078 | 0 |
| xyz:GOLD | yes | python | 485 | 300366 | 353062 | 5 | 301059 | 0 |
| xyz:GOLD | yes | websocket | 916 | 300570 | 353115 | 5 | 301142 | 0 |

## Latency

`examples/serve_latency.rs` runs live mode, the server and one `l4Book` client on loopback. For each block it pairs two times: the node writing the block's line (its `local_time`) to the book holding it, and the book holding it to the client having parsed its `Updates` message.

```
cargo run --release --features server --example serve_latency -- [--blocks 3000]
cargo run --release --features server --example serve_latency -- \
    <node data dir> --checkpoints <dir> --market SOL=2 --for 600
```

| Where | Blocks | Node write to book p50 / p99 | Book to client p50 / p99 | Node write to client p50 / p99 |
|---|---|---|---|---|
| Fake node: SOL fixture at its recorded pace, cloud VM | 2,467 | 0.21 / 1.07 ms | 0.26 / 1.22 ms | 0.48 / 2.04 ms |
| Mainnet node, SOL, 10 min, 2026-12-17 | 6,755 | 91 ms / 1.24 s | 0.38 / 1.92 ms | 92 ms / 1.24 s |

The server's own hop is the book-to-client column: under 0.4 ms at the median and under 2 ms at p99 on both machines. On the mainnet node, the node write to book figure is not the server's or live mode's cost. That node ran about 74 s behind the chain and got blocks from one slow peer in bursts, so many blocks sat in the files before the next burst woke the reader. Over a 4-hour soak on the same node, live mode alone measured p50 57.6 ms and p99 2.97 s on 202,000 blocks. A node with good peers should give a much lower first column. That has not been measured.

## Still can't do

- Send trades, order statuses or user addresses.
- Aggregate `l2Book` levels (`nSigFigs`, `mantissa`).
- Place hypothetical orders over the websocket (use `Live::place` in Rust or Python).
- TLS, authentication or compression.
- Give a benchmark-grade node-write-to-client figure: the one real-node run above was on a node fed in batches by one slow peer.

## Opt in to one decision boundary per chain block

On a dedicated connection subscribe to each required `l4Book` first, then
send `{"method":"subscribe","subscription":{"type":"blockEnd"}}`. Keep
subscriptions fixed for that connection. The CLI polls one block at a time
while any such client is connected. This increases work for the entire
server during bursts. On the SOL recording, one such client raised the time to
catch up on 8,980 blocks from 0.23 to 0.47 s. Embedded servers should use `server.poll(&mut live)`
followed by `server.service(&live, &progress.notes)` on every turn.
The older batch loop can skip heights and must not drive decisions.

A marker follows the existing subscriptions' updates, including on blocks
with no changes to your markets. Its data includes `height`, `generation`,
`sequence`, `reset`, `blocksSinceVerified` and `timeNs` (decimal string,
chain time). Generation and sequence are scoped to the server process.
A serving reseed advances generation, resets sequence and sends new
snapshots. The first marker of a subscription is also flagged as a reset.
Expect consecutive marker heights and sequences within a generation.
A missing L4 change on a quiet block is normal. An unexpected marker gap
requires rebuilding. Discard all local books on STOPPED or disconnect.

### Supervising the consumer

`hyperghost.deadline.DecisionGate` accepts one connection's decoded messages.
Construct one per connection with your market list, bounded risk callback,
event recorder and explicit nanosecond limits. Example integration sketch:

```py
from hyperghost.deadline import DecisionGate

with DecisionGate(markets, risk_request, journal.append,
                  max_age_ns=age_limit, max_silence_ns=silence_limit,
                  max_unverified=block_limit, interval_ns=watch_interval) as gate:
    for message in messages:
        apply_or_clear_books(message)  # raise on an inconsistent update
        gate.observe(message)
        if message["channel"] == "blockEnd":
            key = gate.eligible()
            if key is not None:
                evaluate_shadow(key)
```

Recheck the key immediately before use. Reject decisions for prior keys.
The gate checks the complete set of snapshots, then marker continuity,
age and silence. It carries observed wall time forward with monotonic
elapsed time across checks and markers. A backward wall-clock step can
therefore block fresh markers for up to one age budget. The gate
inhibits during a partial update. On malformed input,
discard the connection and rebuild. It does not validate order quantities.
The watchdog runs on a separate thread. The detection delay includes
the check interval and scheduling. Both callbacks must be fast, bounded
and non-reentrant. An unacknowledged request latches the gate closed.
If the recorder raises, the gate latches closed with reason `record_failed`
and sends an emergency inhibit directly to the supervisor. This request
bypasses the failed recorder, as does the one sent on closing. Monitor the gate's failure flag and rebuild
with a new connection after restoring the journal.
A true acknowledgment means the supervisor accepted that transition.
It says nothing about outstanding orders. The supervisor must independently
expire its own lease if the process, callbacks or interpreter stop.
