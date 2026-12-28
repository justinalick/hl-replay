# Usage

## Install

```text
pip install hyperghost     # Python 3.9+: NodeReplay, OxfordReplay, Live, check, extract, and the `hyperghost` command
```

The wheel carries the `hyperghost` command (check, extract, manifest, own-orders, order-latency, export, live, priority-fees and the execution tools), so no Rust is needed; from Python, `hyperghost.cli.main(["check", path])` runs it and returns the exit status. Only `serve` needs a Rust build: `cargo install --locked hyperghost --features server` (Rust 1.87+), which gives the same command without Python. To try the commands before you have a node, point them at the SOL fixture inside the Python package:

```text
FIX=$(python3 -c 'import hyperghost; print(hyperghost.node_fixture_dir())')
hyperghost check "$FIX"
hyperghost extract "$FIX" --market SOL --out sol
hyperghost own-orders "$FIX" --market SOL --user 0x000000000000000000000000000000000000000f
```

A HIP-3 market, `xyz:GOLD` with order statuses, is in `node_hip3` next to it (`hyperghost.node_fixture_dir("xyz:GOLD")`; `tests/fixtures/node_hip3` in a clone). Every command names a market the same way, `--market xyz:GOLD=4` (`szDecimals` from the `meta` info request; BTC, ETH and SOL are built in, and `--markets <dir>` reads saved metadata for any coin, see `scripts/fetch_markets.sh`). Without a clone, save that metadata with one `perpDexs` request, one `meta` request for the main dex, and one `meta` request for **every** HIP-3 dex `perpDexs` lists, saved as `meta_<name>.json` (`--markets` reads them all, and stops on a missing one, whichever coin you replay):

```text
mkdir markets
info() { curl -sSf -X POST https://api.hyperliquid.xyz/info -H 'Content-Type: application/json' -d "$1"; }
info '{"type":"perpDexs"}' > markets/perpDexs.json
info '{"type":"meta"}' > markets/meta.json
python3 -c 'import json; [print(d["name"]) for d in json.load(open("markets/perpDexs.json"))[1:] if d]' |
  while read -r dex; do info "{\"type\":\"meta\",\"dex\":\"$dex\"}" > "markets/meta_$dex.json"; done
```

(Not run in CI: it calls the public API. It is `scripts/fetch_markets.sh` from the repository, inline.)

Up to 0.5.2, `extract` and `own-orders` spell it `--coins`/`--sz-decimals xyz:GOLD=4` and `--coin`/`--sz-decimals 4`, which still work.

## Data without a node

Two open datasets are on Zenodo, both CC BY 4.0: ten perps in July 2026, with priority fees (`hyperghost.data.fetch_july_2026`), and BTC, ETH and SOL in December 2025, before them (Oxford, `hyperghost.data.fetch_oxford`). Each fetcher reads one window with range requests, checks the request against the coverage before any network I/O, and writes the three files `OxfordReplay` takes, with a manifest of sources, changes and SHA-256. `fetch_july_2026_hours` fetches whole days, which sweeps and backtests run as one ([data.md](data.md#many-hours-of-july-2026)). `hyperghost.data.coverage()` lists every source and the bundled fixtures. Any other month or market needs your own node. Costs, attribution and what a node adds: [data.md](data.md).

```py
from hyperghost import data
import hyperghost

paths = data.fetch_july_2026("SOL", "2026-07-25T07:00Z", dest="data/july")  # downloads: not run in CI
r = hyperghost.OxfordReplay(*paths, coin="SOL")
```

## From your node

No node yet? [Record a short node window](record-a-node-window.md) goes from renting a server to a verified replay. Run a non-validator ([hyperliquid-dex/node](https://github.com/hyperliquid-dex/node)) with the book diffs and fills written one block per line:

```text
hl-visor run-non-validator --write-raw-book-diffs --write-fills --write-order-statuses --batch-by-block
```

It writes hourly files under `~/hl/data/node_raw_book_diffs_by_block/hourly/{date}/{hour}`, `node_fills_by_block/...` and `node_order_statuses_by_block/...`. Before replaying, run `hyperghost check ~/hl/data` (or `hyperghost.check(path)`): node writers drop and repeat blocks without an error, and it lists the block windows that are safe to replay ([docs/check.md](check.md)). A replay starts from a checkpoint: the node saves its state every 10,000 blocks (`~/hl/data/periodic_abci_states/{date}/{height}.rmp`), and `hl-node compute-l4-snapshots` turns one into an L4 book. Name the output by its height; it is the book after that block, so the replay starts at the next one. An info-server `fileSnapshot` with `l4Snapshots` works too; [Making checkpoints](#making-checkpoints) gives both as commands. Pass every later checkpoint you have: each must match the replayed book exactly, queue order included, or loading fails. The replay ends at the last checkpoint checked (`report["verified_to"]`); blocks after it were never checked, so they are left out and counted in `report["blocks_unchecked"]`.

```python
import hyperghost

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())  # bundled: 10,000 blocks of SOL
# yours, by block range: hyperghost.NodeReplay.from_node_dir("~/hl/data", "checkpoints/", "SOL", 2,
#     from_block=1_260_150_001, to_block=1_260_160_000)
# or by file: hyperghost.NodeReplay(diffs="node_raw_book_diffs_by_block/hourly/20261216/19",
#     fills="node_fills_by_block/hourly/20261216/19",
#     checkpoints=["l4_1260150000.json", "l4_1260160000.json"],
#     coin="SOL", sz_decimals=2, statuses="node_order_statuses_by_block/hourly/20261216/19")
print(r.report)        # blocks, events, checkpoints_checked, insert_before, fills, ...
events = r.events()    # Polars: one row per book event, with its block height
```

`sz_decimals` is the coin's `szDecimals` from the `meta` info request; perps only. Files may be plain, `.gz` or `.zst`; pass a list of hourly files, in order, to span hours. A checkpoint may also be a `.parquet` table with one row per resting order (`block_number`, `coin`, `side`, `oid`, `px`, `sz`, queue order within a level), the layout of Hydromancer's `l4_snapshots` archive; its `node_*_by_block` files are node output and read as they are. Without `statuses`, an add with no priority placement and no trade in its block is taken as post-only (`report["adds_tif_guessed"]`): most resting orders are, and a post-only order never trades with a simulated one, so the guess never invents a fill; pass the statuses for exact order types. The fills must have a line for every block of the diffs (the node writes one even when empty), and at least one checkpoint after the first must fall inside the files: otherwise loading fails rather than call an unchecked replay verified. Simulated orders pay no priority fee, and the simulator places them the way Hyperliquid would ([priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees)): on data from 2026-04-13 on, a GTC or IOC order runs after the real takers of a block where one of them paid a fee (fills carry `priorityGas`; `report["priority_fills"]`), and ahead of them elsewhere; for 400 ms after a post-only order rests, any add at its level that paid a fee (it carries `insertBefore`) goes ahead of it, with the younger orders it skipped, which paid too. Payers the data never shows stay behind, so queue places are a lower bound; `Simulator::assume_window_adds_paid` in Rust gives the upper one.

### Making checkpoints

Every command and every replay needs at least two L4 checkpoints: one to start from and one to check against. Two ways to get them from your own node:

```text
# 1. From the state the node saves every 10,000 blocks (command from hl-node's README; about 20 s each):
./hl-node --chain Mainnet compute-l4-snapshots \
    ~/hl/data/periodic_abci_states/20261216/1260150000.rmp ~/l4_checkpoints/1260150000.json

# 2. From a node run with --serve-info, at the height it is at now. The file is [height, books];
#    write it outside the checkpoint directory, then move it in under its height:
curl -s -X POST localhost:3001/info -H 'Content-Type: application/json' -d '{"type": "fileSnapshot",
  "request": {"type": "l4Snapshots", "includeUsers": false, "includeTriggerOrders": false},
  "outPath": "/tmp/l4_now.json", "includeHeightInOutput": true}'
mv /tmp/l4_now.json ~/l4_checkpoints/$(head -c 40 /tmp/l4_now.json | grep -o '[0-9]\+' | head -1).json
```

A checkpoint directory is scanned by file name: hyperghost takes the height from the **last run of six or more digits** in the name and stops with an error naming any file with none (`1260150000.json`, `sol_1260150000_l4_checkpoint.json.gz` and `l4_1260150000.json` all work; `latest.json` is refused; `1260150000_20261216.json` would be read as height 20261216). `compute-l4-snapshots` output does not record its block, so name it after the `.rmp` file it came from. `hyperghost live --info-server` makes the second kind for you on a timer and names it. Releases up to 0.5.2 can't read the `[height, books]` shape. Info-server snapshots with `includeUsers` carry every user's address: keep them private.

Rust:

```rust
use hyperghost::node::{NodeReader, read_checkpoint_file, verified_replay};
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::{SimConfig, Simulator};
use hyperghost::Scale;

let scale = Scale::perp(2); // SOL
let seed = read_checkpoint_file("l4_1260150000.json", "SOL", scale, Some(1_260_150_000))?;
let end = read_checkpoint_file("l4_1260160000.json", "SOL", scale, Some(1_260_160_000))?;
let data = NodeReader::new("SOL", scale)
    .blocks(Some(seed.height + 1), None)
    .read_files("diffs/19", "fills/19")?;
let (window, report) = verified_replay(&data, &[seed, end], ReplayConfig::default())?;
let sim = Simulator::verified(window, SimConfig::default()).with_order_rules(scale);
```

For long ranges, `hyperghost.NodeReplay.segments_from_node_dir(...)` (same arguments) yields one verified replay per checkpoint interval (10,000 blocks), each seeded from the checkpoint the previous one was checked against, so memory stays at one interval whatever the range. Rust: `NodeDir::segments(window)`, then `load` each.

### Many hours with the memory of one

`hyperghost.simulate_segments(windows, strategy, ...)` runs one strategy across those intervals: the book, the strategy object and every hypothetical order, queue position and pending action carry from one interval to the next, and only one interval's events are in memory. The fills, orders, PnL and risk are the ones `simulate` gives over all the intervals at once (`python/tests/test_segments.py` checks this on the fixture cut in two). Options are those of `simulate`.

```py
windows = hyperghost.NodeReplay.segments_from_node_dir("~/hl/data", "~/l4_checkpoints", "BTC", 5,
                                                      from_block=1260140001, to_block=1260230000)
sim = hyperghost.simulate_segments(windows, MyQuoter(), latency=2, maker_fee=0.00015)
sim.assumptions["segments"]        # every interval: seed height, verified to, checkpoints compared
```

It works the same with `NodeReplay.segments_from_archive(...)` and `hyperghost.data.node_segments(paths)` for an archive built with `scripts/build_dataset.py` ([build and share an archive](build-an-archive.md)). A gap is never crossed: if an interval does not start at the checkpoint the one before ended at, or its seed is not the book the run carried, it raises and names the missing blocks. To go on past a gap, run each side as its own simulation and label them. Rust: `Runner::suspend` and `Runner::resume` (and the same on `Simulator` and `Replay`).

Measured memory: [benchmarks.md](benchmarks.md#memory-across-hours).

### Rebuild the book at any block

The replay is also a book rebuilder: ask for the book after any block height (or any time) and get every resting order, in queue order, as a frame; or the price levels; or an L4 file in the node's own checkpoint layout, which seeds a later replay. Inside a window whose checkpoints matched, the rebuilt book is the one they vouched for; at a checkpoint's own block it equals the checkpoint, order for order (tested in CI on the fixture).

```python
import hyperghost

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
book = r.book_at(block=1_260_155_000)   # side, px, sz, oid, level (0 = best), place (0 = front), size_ahead
print(book.head(3))
l2 = r.l2_at(10, time_ns=1_797_448_947_223_476_533)  # top ten levels; that time is block 1,260,155,000
r.save_l4("sol_1260155000.json", "SOL", block=1_260_155_000)  # gzip if the name ends in .gz
```

Rust: `hyperghost::snapshot::{book_at, l2, write_l2_csv, write_l4}` on a verified window (`book_at(window, At::Block(h))`).

### Check the simulator on your own orders

If you trade, replay your own orders: each one goes through the simulator as a twin with the real order hidden, and its fills are set beside yours, at latency k = 1 to 6 blocks. Give your address (matched in the book diffs, never in any output), an API export, or oids; with your send times, k becomes a fitted latency. Details and how to read the table: [own-orders.md](own-orders.md).

```python
import hyperghost

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
own = r.own_orders(users=["0x000000000000000000000000000000000000000f"])  # a pseudonym in the fixture
print(own.summary.select("k", "recall", "false_fills", "size_error"))     # best k: own.best_k
```

CLI: `hyperghost own-orders <data dir> [--checkpoints <dir>] --market SOL --users-file me.txt [--sent sent.csv]`. Rust: `hyperghost::own::own_orders` on a verified window.

To set the simulator's `latency` from your own orders instead of assuming it, `hyperghost order-latency <data dir> --market SOL --sent orders.csv` (Python `hyperghost.order_latency`) reports how many blocks passed between the last block your node had written when you sent each order and the block it landed in. It needs the raw book diffs and your send times, no checkpoint. Read its limits first, above all that it trusts your clock: [order-latency.md](order-latency.md). To draw each order's delay from those measured and get a range of PnL instead of one number, see [random-delays.md](random-delays.md).

## From the Oxford dataset

Moved from the README in 0.4.0.

Rust, placing a simulated post-only bid at the touch on the committed fixture (the crate doctest in `src/lib.rs`):

```rust
use std::num::NonZeroU64;
use std::path::Path;

use hyperghost::oxford;
use hyperghost::reconcile::verified_replay;
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::{Scale, Side, Sz};

let dir = Path::new("tests/fixtures/oxford");
let scale = Scale::for_coin("BTC").unwrap();
let files = oxford::read_window(
    &[&dir.join("btc_20251201_00_book_diffs.jsonl.gz")],
    &[&dir.join("btc_20251201_00_order_statuses.bin.gz")],
    &[&dir.join("btc_20251201_00_trades.jsonl.gz")],
    "BTC",
    scale,
)?; // the three files, read and parsed side by side
let joined = oxford::join(&files.diffs, &files.statuses, &files.trades, scale);
let window = verified_replay(&joined, &files.statuses, scale, ReplayConfig::default())?; // fails on any inconsistency

let cfg = SimConfig { latency: NonZeroU64::new(2).unwrap(), ..SimConfig::default() };
let mut sim = Simulator::verified(window, cfg).with_order_rules(scale); // reject what Hyperliquid rejects
let bid = sim.book().best_bid().unwrap();
let id = sim.submit(Side::Bid, bid, Sz(100), Tif::Alo); // 0.001 BTC, live two blocks later
while let Some(block) = sim.step() {
    block?;
    if sim.order(id).filled.0 > 0 {
        break;
    }
}
println!("{:?}, queue: {:?}", sim.order(id), sim.queue_position(id));
```

`Simulator::verified` takes only a window that `verified_replay` reconciled. `Simulator::unverified` skips the check on purpose (hand-built events in tests). (`Simulator::new` was removed in 0.5.0.)

Python (`pip install hyperghost`, or `pip install ./python` from a clone). The package ships the three-minute BTC fixture; `hyperghost.fixture_paths()` returns its three paths:

```python
import hyperghost

r = hyperghost.OxfordReplay(*hyperghost.fixture_paths(), coin="BTC")
                               # the bundled 3 min of BTC; raises if files do not reconcile
# your own Oxford hour: hyperghost.OxfordReplay(diffs_path, statuses_path, trades_path, coin="ETH")
#     (fetch one with hyperghost.data.fetch_oxford, see data.md)
events = r.events()            # Polars: one row per book event
top = r.top_of_book(depth=5)   # Polars: one row per block, top five levels
```

`events()` takes 0.3 s for the three million rows of an hour of BTC when NumPy is installed and 0.7 s when it is not. NumPy is optional: `pip install numpy` ([benchmarks](benchmarks.md#the-events-table)).

A strategy in Python: rest a bid of 0.001 BTC at the touch and move it to every new best bid (a modify goes to the back of the queue).

On Oxford and July 2026 data the seed book holds only the orders resting before the window that some event in the window later fills, resizes or cancels; orders that rested untouched through the window never appear. The book and queue a strategy sees (`ctx.best_bid`, `ctx.bid_size`, the size ahead in `ctx.resting`; `Ctx::book` and `Ctx::queue_position` in Rust) are therefore conditioned on future events: every seed order is touched (filled, resized or cancelled) at least once in the window, and a strategy can exploit that without meaning to. Node data seeds from a checkpoint that lists every resting order, so use [node data](#from-your-node) for strategy research and read Oxford strategy results with this bias in mind.

```python
class Chase(hyperghost.Strategy):
    def __init__(self):
        self.id = None

    def on_block(self, ctx):              # after every block
        if self.id not in ctx.open:       # never placed, filled or rejected
            self.id = ctx.submit("bid", ctx.best_bid, 0.001, "alo")
        elif self.id in ctx.resting and ctx.resting[self.id][1] != ctx.best_bid:
            self.id = ctx.modify(self.id, ctx.best_bid, 0.001)

sim = r.simulate(Chase(), latency=2, maker_fee=0.00015, taker_fee=0.00045)
print(sim.fills, sim.orders)   # Polars frames
print(sim.pnl["gross"], sim.pnl["net"])
```

Every call gets a `ctx` of its own, and what you do on it runs when the call returns. Keep the ids, not the `ctx`: one kept and used in a later call still shows what its call saw, and its `submit`, `cancel` and `modify` raise `ValueError`.

To see losses that recovered before the final mark, request a risk summary
on the same run.

```python
sim = r.simulate(Chase(), latency=2, maker_fee=0.00015, taker_fee=0.00045, risk=True)
risk = sim.risk
assert risk["final_net"] == sim.pnl["net"]
print(risk["peak_abs_position"], risk["max_drawdown"])
print(risk["marked_blocks"], risk["unmarked_blocks"])
```

The peak position is the largest absolute inventory in coins after any fill,
including positions closed within a block. Drawdown samples net P&L in quote
currency at each coin block end, starting from zero before the first block.
It includes rebates and priority fees on orders that rested, even without
fills. The mark uses the historical midpoint, including half ticks. This
measure excludes intrablock losses, funding and the cost of liquidating inventory.

`peak_block` and `trough_block` locate the first worst decline using zero-based
block indices, even when timestamps tie. The earliest equal peak wins.
The opening peak has index `None`. Both indices are `None` for zero drawdown.
An open position with a missing midpoint makes the full `max_drawdown` and
both indices unavailable. Flat blocks need no midpoint. `observed_drawdown`
uses only the seed and valued observations and can understate losses in gaps.
A nonfinite fee or valuation raises `ValueError`.

Export to [hftbacktest](https://github.com/nkaz001/hftbacktest)'s L3 (market-by-order) feed, verified first, one file per market ([docs/hftbacktest.md](hftbacktest.md)):

```text
hyperghost export hftbacktest ~/hl/data --checkpoints ~/l4_checkpoints --market SOL=2 --out feeds/
```

Reproduce the study's pooled numbers from the committed per-hour sums in seconds with `scripts/m9_reproduce.sh sums /tmp/m9`, or from Zenodo in hours with `scripts/m9_reproduce.sh full <dir>`. Both check every number against `docs/m9-results-0.4.0.json` (`sums-0.3.0` reproduces the 0.3.0 numbers against `docs/m9-results.json`) and every extract against the SHA-256 in `docs/m9-hours.tsv`. Run the study on one hour (from Python, `hyperghost.data.fetch_oxford("BTC", "2025-12-01T00:00Z", minutes=60, dest="data/oxford_h0")` writes the same three files; see [data.md](data.md)):

```text
python3 -I scripts/extract_oxford_fixture.py --seconds 3590 --out data/oxford_h0
cargo run --release --example cancel_first -- \
    data/oxford_h0/btc_20251201_00_book_diffs.jsonl.gz \
    data/oxford_h0/btc_20251201_00_order_statuses.bin.gz \
    data/oxford_h0/btc_20251201_00_trades.jsonl.gz BTC
```

## From an agent (MCP)

`mcp/` is an MCP server over the Python bindings: load a verified window, read the book, simulate one order, follow its queue position. It refuses windows that do not reconcile, and every result carries the model's limits. In Claude Code:

```text
/plugin marketplace add justinalick/hyperghost
/plugin install hyperghost@hyperghost
```

Details: [mcp/README.md](../mcp/README.md).

## Verify a browser replay clip

From a checkout, reproduce a clip from the original Oxford files and compare
it with a saved copy. This command leaves the file untouched.

```sh
p=tests/fixtures/oxford/btc_20251201_00
cargo run --release --example viewer_clip -- --verify \
  "${p}_book_diffs.jsonl.gz" "${p}_order_statuses.bin.gz" \
  "${p}_trades.jsonl.gz" BTC 60 120 viewer/clip.json
```

The offsets are whole seconds from the first joined event. The start is
inclusive and the end exclusive. Both modes reconcile the inputs and reject
an empty selection. Omit `--verify` to write the clip, replacing the named
file. Keep the dataset attribution with any published copy.

- Exit 0 means the JSON bytes match exactly. The report gives the requested
  window and the first and last observed event times in nanoseconds.
- Exit 1 means the file differs. Diagnostics compare metadata, initial depth,
  then block boundaries and events in replay order, using zero-based indices.
  Whitespace changes alone also fail. Files larger than twice the expected
  length plus 1 MiB fail without detailed comparison.
- Exit 2 indicates an error such as invalid arguments, unreadable inputs,
  failed reconciliation or JSON that cannot decode as a clip.

Several windows can include the same blocks. A match checks reproducibility
with this generator. It cannot establish a unique window, source provenance
or agreement with exchange state. The version 1 format keeps the exact
`t0_ns` integer in JSON, which JavaScript can round. Use the CLI report for
exact bounds. The viewer uses relative millisecond offsets for playback.
