# Backtest on your node's data in hftbacktest

[hftbacktest](https://github.com/nkaz001/hftbacktest) is an open-source backtester for market making and HFT. It can run on an order-by-order feed (it calls it L3, market by order) with a FIFO queue model. Its own Hyperliquid support is L2 snapshots and trades, which do not carry the queue (see ROADMAP M32). `hyperghost export hftbacktest` writes that L3 feed from your node's data, after checking every block against the node's checkpoints. It also writes it from the Oxford L4 hours.

## Run it

```text
hyperghost check ~/hl/data --checkpoints ~/l4_checkpoints   # which windows are safe
hyperghost export hftbacktest ~/hl/data --checkpoints ~/l4_checkpoints \
    --market SOL=2 --market BTC=5 --from 1260150001 --to 1260160000 --out feeds/
```

- `--market COIN=szDecimals`, once per market. `szDecimals` comes from the `meta` info request; HIP-3 coins take their dex prefix (`--market xyz:GOLD=4`). `--market COIN` alone works for BTC, ETH and SOL, or for any coin with `--markets <dir>` (saved metadata, `scripts/fetch_markets.sh`), as in every command. One file per market: `feeds/SOL.npy`, `feeds/xyz_GOLD.npy`.
- `--checkpoints` (optional when the checkpoints sit in the data directory, as in the bundled fixture) is a directory of L4 checkpoints named by block height (`hl-node compute-l4-snapshots` output), as for every other command. The export starts at the last checkpoint before `--from` and needs at least one more inside the range: nothing is written from blocks no checkpoint vouched for.
- The range is read one checkpoint interval (10,000 blocks) at a time. Each interval is verified before it is written, and each must start from the book the last one ended with. Memory is one interval. The output is 64 bytes per record: one per order resting at the start, and about one per book event after it (276,584 records for the fixture's 11,891 orders and 264,238 events).
- `--feed-latency-ns N` sets `local_ts = exch_ts + N`. Leave it at 0 to model feed latency inside hftbacktest.
- `--json` prints the report per market. Add `--audit` to include the number of verified windows, configured latency and observed bounds. Rust callers can use `export_files_audited`.

### Interpreting an audit

`audit.event_times_ns` and `audit.event_blocks` describe the first and last
verified **source events** for this market. Inactive blocks at the edges
can make this span shorter than the requested window. Heights are null
for Oxford. The feed bounds `exchange_times_ns` and `local_times_ns`
include synthetic seed adds and omit suppressed removes. A range with
no observations is null. A seed-only feed has exchange time zero.
Read JSON timestamps as 64-bit integers to preserve nanoseconds.

For node data, `check --clocks` can flag reversals in raw adjacent headers before export.
File exports require nondecreasing event times across windows and
`0 <= exch_ts <= local_ts < 9223372036854775807`. The pinned hftbacktest
reader reserves the upper limit for the end of the feed. Negative delays
would expose events before they happened. Rust callers streaming their
own events can use `Converter::push_checked` on each chunk. Low-level
`push`, `convert` and `export` retain their legacy saturating arithmetic.

### Replacing a feed

CLI and Python exports stage files beside their destinations. Allow
enough free space for all new feeds while the old ones remain. A failure
during input loading, verification, conversion or staging leaves existing
files in place. After all writers flush successfully, every staged file
is synced to disk, then each replaces its destination, then the
destination directories are synced: after a crash a destination holds
its old file or the whole new one, never an empty or partial one. If a later rename fails, earlier replacements
can remain. Use a fresh directory when publishing a set together and
only consume it after success. Keep output directories stable during export.

Staging requires a writable parent directory. Abrupt termination may leave
`.hyperghost-*.npy.partial` files there. Use distinct filenames even after replacing punctuation
and converting to lowercase. Links, directories and read-only targets are refused. On Unix a new
file follows the process umask and replacement preserves ordinary permission bits.
A replacement is a new file. Ownership, group and ACLs can change, and
other hard links keep pointing to the previous contents.

Oxford data (one hour, one coin):

```text
hyperghost export hftbacktest --oxford btc_20251201_00_book_diffs.jsonl.gz \
    btc_20251201_00_order_statuses.bin.gz btc_20251201_00_trades.jsonl.gz \
    --market BTC=5 --out feeds/
```

Python:

```python
import hyperghost

hyperghost.export_hftbacktest("~/hl/data", "~/l4_checkpoints", {"SOL": 2, "BTC": 5}, "feeds/")
# or from any replay already loaded:
r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
r.save_hftbacktest("SOL.npy")   # returns the report
```

## Load it in hftbacktest

Prices and sizes are written as decimals, so give hftbacktest the market's units: tick `10^-(6 - szDecimals)`, lot `10^-szDecimals` (SOL: 0.0001 and 0.01).

```python
from hftbacktest import BacktestAsset, HashMapMarketDepthBacktest

asset = (
    BacktestAsset()
    .data(["feeds/SOL.npy"])
    .linear_asset(1.0)
    .constant_order_latency(0, 0)
    .l3_fifo_queue_model()
    .no_partial_fill_exchange()
    .trading_value_fee_model(0.00015, 0.00045)
    .tick_size(0.0001)
    .lot_size(0.01)
)
hbt = HashMapMarketDepthBacktest([asset])
```

Checked with hftbacktest 2.4.4 (Python) on the bundled node fixture: after the last block its best bid and ask equal the replay's. In CI, `tests/hftbacktest_crate.rs` runs both fixtures inside the hftbacktest crate (0.9.4, `L3AssetBuilder`, `L3FIFOQueueModel`).

## What is in the file

A version 1.0 `.npy` of hftbacktest's 64-byte event record (`ev`, `exch_ts`, `local_ts`, `px`, `qty`, `order_id`, `ival`, `fval`), data aligned to 64 bytes as its reader requires. Every event carries `EXCH_EVENT | LOCAL_EVENT` and a side flag.

- The orders resting at the start come first, as adds in queue order, stamped with the first block's time.
- A node `new` diff is an add; a fill is a `FILL_EVENT` with the traded size, then a modify to the size left or a cancel when nothing is left; a resize is a modify; a remove is a cancel. Inside one block, a run of fills on one side is written as all its fills first and then the depth changes they cause, because hftbacktest uses its depth's best price when it fills backtest orders (`src/hftbacktest.rs` explains why).
- `exch_ts` is the block time in nanoseconds; every event of a block has the same one.

## What the format cannot carry

**Priority placements.** Since July 2026 a post-only order that pays a priority fee can go in front of orders placed less than 400 ms before it at its price; the node marks it with `insertBefore` ([priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees)). hftbacktest's L3 feed has no field for where an add goes, and its queue model appends every add to the back of its level. So these orders sit behind the orders they jumped. The export counts both:

| Node fixture (SOL, 10,000 blocks) | |
|---|---|
| book events | 264,238 |
| adds with `insertBefore` (`insert_before_adds`) | 16,451 |
| resting orders they jumped (`orders_jumped`) | 55,385 |

Sizes, prices and the set of resting orders stay exact: hftbacktest's book after the last block holds the node checkpoint's 11,939 orders, each with its side, price and size (tested). What is off is queue order inside a level. A backtest order that rests behind a jumped order has one paid order too few ahead of it, so it fills early; one resting ahead of the jump is not affected. hyperghost's own simulator places such adds ahead of a simulated post-only order for its first 400 ms.

Cancelling the jumped orders and adding them again behind the new one would fix the market orders' order, but it would put every backtest order resting behind them ahead of them, a larger error. The export does not do it.

**Blocks and batches.** hftbacktest has no blocks: a backtest order sent a nanosecond before a block is live for all of it. On Hyperliquid, orders in a block are sorted (cancels and post-only orders first) and a block can hold several batches.

## How the two simulators compare

The crate test sends the same one-lot post-only orders at the touch to hftbacktest and to hyperghost's simulator, and sorts every difference into a named reason, checked against the data:

| | Oxford BTC (Dec 2025, 3 min) | Node SOL (Dec 2026, 10,000 blocks) |
|---|---|---|
| test orders | 627 | 3,755 |
| filled at the same block time | 473 | 842 |
| hftbacktest later: it passes over an order resting alone at a better price | 15 | 20 |
| hftbacktest earlier or only: it fills against a post-only order (Hyperliquid would reject the cross) | 98 | 2,676 |
| rejected by hyperghost: that post-only order arrived in the order's first block | 2 | 37 |
| hftbacktest earlier: a TWAP slice at the head of the order's first block | 1 | 0 |
| hftbacktest earlier or only: a priority add went ahead of the order in hyperghost | 0 | 53 |
| hftbacktest earlier: a trade through the order in an earlier batch of its first block | 0 | 2 |
| filled in neither | 38 | 125 |

The node fixture has no order-status files, so the order type of most adds is unknown and hyperghost takes them as post-only (`adds_tif_guessed`). That guess is what makes the post-only row large there: with the statuses, the adds that were GTC would fill the test order in both. Pass `node_order_statuses_by_block` for exact types.

hyperghost's simulator counts no block on the node fixture where size traded behind a test order while it still had size ahead (`anomalies`). In 0.5.0 it counted 10: the 400 ms rule put a priority add ahead of the simulated order but left behind it the younger orders the add had skipped, which paid too and traded first. 0.5.1 explained those 10 the wrong way round (it kept the add behind as well, an optimistic queue; issue 57). From 0.5.2 the add and every order it skipped go ahead.

## Still can't do

- Express `insertBefore` in the feed (above): queue order is approximate on 2026 data, sizes exact.
- Export order types (post-only, GTC, IOC): hftbacktest's feed has no field for them.
- Write hftbacktest's snapshot files (`initial_snapshot`): the starting book is in the feed as adds instead.
- Export spot markets: perps only, main dex and HIP-3.
