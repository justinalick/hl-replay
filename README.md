# hl-replay

[![CI](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml/badge.svg)](https://github.com/justinalick/hl-replay/actions/workflows/ci.yml)

An execution simulator for Hyperliquid's order-by-order (L4) book, in Rust with Python bindings. It replays the open Oxford L4 dataset block by block with Hyperliquid's in-block ordering (post-only orders, then cancels, then takers), tracks exact queue position, and fills your hypothetical orders against real flow with latency counted in blocks.

Rebuilding the book from L4 data is a solved problem. hl-replay is about what comes after: **would my order have filled, when, and what was the queue in front of it?**

## Results in one screen

All numbers are on real data from the Oxford L4 dataset: the first three rows on two hours of BTC, 2025-12-01 00:00 to 02:00 UTC, the study on 681 coin-hours of BTC, ETH and SOL (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720, CC BY 4.0). The first three minutes are committed as a fixture, and CI runs the same checks on it.

| | |
|---|---|
| **Correct** | Every fill in the replay is the next trade in Oxford's trade file, with the same order, price and size: **141,934 fills** in the two hours, no trade left over. 28 named checks tie the book diffs, the order statuses and the trades to each other after every one of 75,519 blocks. A virtual twin at the queue position of each of 106,740 orders that traded fills **exactly** as the real order did: **0 mismatches**. The checks are tested too: of 23 kinds of error injected into the fixture, 20 are caught every time, and the three that can get through are named. |
| **Deterministic** | The same replay digest on Linux x86 and macOS ARM in CI, every run. |
| **Fast** | **78 ns p50, 327 ns p99** per book update over a full hour (5.0 M updates), **18.7 M updates/s** for the replay, **zero heap allocations** in it (tested on the fixture and both hours). From compressed files to a verified replay that hour takes 7 s: parsing, joining and checking are the slow part, not the book. |
| **Useful** | Study: Hyperliquid runs a block's cancels before its takers. With **takers before cancels**, makers would have filled **9.35% more** notional (95% interval 8.4% to 10.3%), all of it on quotes that were being pulled. Those extra fills mark worse than the maker fills that happened: **-0.38 bps** [-0.46, -0.31] at 1 s, negative and significant after Holm correction for BTC, ETH and SOL separately, and negative on all 30 coin-days. At 10 s and 60 s the gap stays negative but is significant only for SOL at 10 s. BTC, ETH and SOL over every hour of 10 hash-drawn days of December 2025 (681 coin-hours, plan committed before the run), a ceiling and not what the rule is worth, behavior held fixed: [method, intervals, concentration and caveats](docs/cancel-first.md). The two hours above, studied first, had overstated it at 13.4% and 13.75%. |

**More studies on the same 681 coin-hours** (each with a plan committed before its run, M9's day-clustered bootstrap, Holm across its tests; all before fees, no market impact):

| Question | Answer, pooled over BTC, ETH, SOL | Report |
|---|---|---|
| What is the front of the queue worth over joining the back? | **+0.125 bps** per place held for 10 s [+0.094, +0.156]; every coin and horizon significant. Every place still loses to the mid; the front loses less. | [queue-value.md](docs/queue-value.md) |
| What does one more block of latency cost a post-only quoter? | **-0.077 bps** of 1 s markout per fill for the first block [-0.087, -0.068], -0.300 by five. The quoter loses at every latency. | [latency.md](docs/latency.md) |
| What does "post-only before takers" hand to fresh post-only orders? | **10.5%** of traded size [9.3, 11.8], marking **+0.55 bps** better than the average maker fill at 1 s [+0.39, +0.71]: the mirror of the cancel rule. | [priority-rules.md](docs/priority-rules.md) |
| Which takers are expensive for makers? | **TWAP slices are cheap:** maker fills against them mark +0.44 bps at 10 s against -0.53 for other takers; significant in 5 of 9 coin-horizons. Taker size and sweep depth: no detectable difference after Holm. | [toxicity.md](docs/toxicity.md) |

Version 0.3.0 adds a strategy runner with fees and modifies, an opt-in market-impact mode, an executable spec, the four studies above and the node-action check of in-block order. Version 0.2.0 added the multi-day study, the viewer, the node-fill check of the block unit and the oxarchive cross-check, and fixed the queue order of seeded orders: [CHANGELOG.md](CHANGELOG.md). Version 0.1.2 answered an audit of 0.1.1 that found seven problems ([issues 6 to 12](https://github.com/justinalick/hl-replay/issues?q=label%3Aaudit)): it fixed the two blockers and four majors, the minor one in part, and withdrew 0.1.1's study headline and its fixture-only benchmark numbers.

## See it

[![The replay viewer: a depth ladder of Hyperliquid's BTC book with a taker sweeping eleven ask levels, and the trade tape](docs/img/viewer.png)](https://justinalick.com/projects/hl-replay/viewer/)

[Open the viewer](https://justinalick.com/projects/hl-replay/viewer/). `viewer/` plays one minute of the fixture in the browser, block by block: the depth ladder, adds and cancels at each level, a trade tape, and the levels a taker sweeps. It is static files with a precomputed clip (`cargo run --example viewer_clip`); a test decodes the clip and checks every level against the engine after every block. Run it locally with `python3 -m http.server -d viewer` and open <http://localhost:8000>.

## Architecture in five minutes

```mermaid
flowchart LR
    A["Oxford L4 files<br/>order statuses (54-byte records)<br/>book diffs (JSON lines)<br/>trades (JSON lines)"] --> B["ingest + join<br/>src/oxford"]
    B -->|"timestamped events + seed orders"| C["reconcile<br/>src/reconcile"]
    C -->|"verified or the run fails"| D["block replay<br/>src/replay"]
    D --> E["Book<br/>src/book"]
    D -->|"observer hooks per phase"| F["simulator<br/>src/sim"]
    D --> G["cancel-first study<br/>src/study"]
    D --> H["hftbacktest .npy export<br/>src/hftbacktest"]
    D --> I["Python / Polars<br/>python/"]
```

1. **Join three streams.** Oxford's book diffs say what changed but carry no time and no reason. Its order statuses carry both, and its trade file dates every fill and names the two orders. Each diff takes the time and reason of its order's matching status, and each fill the time of its trade (DESIGN.md section 5). Orders resting before the window are seeded from the first time the data touches them.
2. **Reconcile before anything else.** The data has no snapshots, so correctness is checked two ways: book invariants after every block (linked lists, level totals, no empty order or level, an uncrossed book), and each stream against the other two on every event (an add against its status, a fill against its trade and against the first order of the best level, what an order took against what its statuses report). That is 28 named checks, each with a unit test that feeds it a failing input (DESIGN.md section 6). The benches, the examples and the Python bindings run them first and stop on any violation.
3. **Replay block by block.** The unit of time is the block: every event that carries one block time. Inside a block Hyperliquid sorts the actions: those that place no GTC or IOC order (post-only orders among them), then cancels, then GTC and IOC orders. A modify is sorted by the order it places. The data lists events in execution order, and 99% of blocks are one sorted run. The replay cuts the others into batches where the order starts again (DESIGN.md section 7 and D3).
4. **The book.** Prices and sizes are exact integers (no floats). Orders live in a slab with intrusive doubly linked FIFO levels, so add, fill, cancel and insert-before are O(1) after one hash lookup. Price levels are a sorted `Vec` with the best price at the end, so the touch is the cheap end. The book is sized for the most orders and levels that rest at once, so the hot path never allocates.
5. **Hypothetical orders.** A simulated order never changes historical flow. It records the historical orders ahead of it at its price. It fills when trades consume that queue and reach orders behind it, when trades print through its price, or when a taker order comes to rest through its price. Cancels ahead move it up but never fill it. Actions land `k` blocks after submission, in the phase the sort puts them in. The model is validated against every historical trade (`sim::validate_queue_model`). A modify cancels and places a replacement at the back of its level, as Hyperliquid's modifies do in the data.
6. **Strategies.** A `Strategy` (Rust trait, or a Python class) is called after every block with the book, its orders and its new fills, and returns submits, cancels and modifies through its context. Profit is reported gross and net of maker and taker fees. The runner is checked to add nothing: a strategy that does nothing reproduces the golden replay digest, and the hot path stays allocation-free.

Full design, data formats and the decisions behind them: [DESIGN.md](DESIGN.md).

## Benchmarks

Every bench reconciles its input before timing it. The hour is 2025-12-01 00:00 to 01:00 UTC.

| Measure | Fixture (173,367 updates) | Hour (5,008,093 updates) |
|---|---:|---:|
| Per-update latency, p50 / p90 / p99 / p99.9 | 66 / 87 / 187 / 325 ns | 78 / 120 / 327 / 827 ns |
| Replay throughput (hot path) | 25.3 M updates/s | 18.7 M updates/s |
| Heap allocations in the replay | 0 | 0 |
| Compressed files to a verified replay | 0.15 s | 6.96 s |
| Peak memory | 65 MB | 1,830 MB |

Machine: shared 4-vCPU cloud VM (Intel Xeon @ 2.30 GHz), Linux, rustc 1.100.1. Each latency and throughput figure is the median of 9 runs on the fixture and 7 on the hour; the last two rows are medians of 5 and 3 runs, taken after the ingest speedup of 2026-12-14 with rustc 1.97.0. Medians, because the machine has slow spells in which everything is 30% worse. Latency includes a 22 ns timer pair. Treat the numbers as indicative. The spread, per-stage throughput, the ingest speedup and the comparison with 0.1.1: [docs/benchmarks.md](docs/benchmarks.md). Reproduce: `cargo bench --bench latency` and `cargo bench --bench replay`.

## How correctness is checked

- **Reconciliation:** 28 named checks after every block, on the fixture in CI, on the two Dec 1 hours, and on all 681 hours of the study (24.4 M blocks, 1.03 B book events). Every check has a unit test with an input that fails it. What they pin:
  - *Fills:* each is the next trade of the trade file (order, price, size) and takes the first order of the best level.
  - *Adds:* an order rests with its status size minus what it took on arrival, exactly, for every order type but two. A reduce-only order may rest with less, because the exchange clips it to the position, so its size is pinned only by a later cancel or fill. A position TP/SL of size zero is not checked.
  - *Cancels:* each removes exactly the size its status reports.
  - *Queue order:* adds arrive in the order of their ids, so time priority inside a level is the exchange's.
- **Fault injection:** `examples/inject_errors.rs` corrupts one record per trial and counts what gets past the join, the reconciliation and the queue model. Of 23 kinds of error, 20 are caught in every trial. DESIGN.md section 6 has the table and says why the other three can pass (14 of 400, 2 of 312 and 27 of 51 trials).
- **Queue model against history:** a twin of every traded order must match its fills by the end of every block (fixture in CI: 3,246 trades; the two hours: 141,688; the 681 study hours: 6.67 M trades of 4.83 M orders; 0 mismatches everywhere). Orders that were resized or skipped by the matching engine are left out: 1,417 in the two hours.
- **Fill times:** every fill is dated by its trade. A second record confirms that time for 98% of the fills in the first hour and 95% in the second; the rest are TWAP slices that leave the order resting, and the run reports their count.
- **Second reconstructor:** oxarchive's L4 reconstructor (separate code, `f64`), fed the same Oxford diffs, matches the book's oid sets, order sizes and level totals at all 1,776 fixture blocks. Both read the same input, so this is a second opinion, not ground truth ([docs/cross-validation.md](docs/cross-validation.md)).
- **Executable spec of the simulator:** a plain reference matcher written from the design notes, not from the engine, must agree with it after every block of random block sequences with random hypothetical orders, cancels and modifies (book, orders, fills, queue positions). Thirteen seeded engine bugs, five of them in the opt-in market-impact mode, each fail it, in CI. Its first run found two engine bugs, now fixed.
- **Property tests** of the book against a simple reference model, and of every Oxford parser: arbitrary bytes and wrongly typed records give an error, never a panic (proptest).
- **What each source is checked to:** Oxford diffs, statuses and trades against each other, every block (the 28 checks). Hyperliquid's public node fills against Oxford's block times: every BTC, ETH and SOL trade of the two Dec 1 hours joins to exactly one chain block (DESIGN.md S8). oxarchive against hl-replay's book, on the fixture. No source with book snapshots is public, so no state is checked against a snapshot.
- **Golden digest** of the replay's output after every block, the same on Linux and macOS.
- **Allocation test:** a counting allocator shows the replay allocates nothing.
- **hftbacktest:** the export runs inside the hftbacktest crate in a test. hftbacktest rebuilds the same resting orders from it, and test orders sent to both simulators fill at the same block time except where the two fill rules differ; the test checks each difference against the data.
- **Mutation testing:** `cargo-mutants` makes 1,208 versions of the library with one change each, and 1,095 of them build. The tests fail on 1,085 of those and never finish on one, where the change makes a loop endless. The other 9 pass, and none of them can change a result (DESIGN.md section 6 lists them). Code added since (the unfilled-IOC arm and the ETH and SOL scales) makes 98 more, and 95 build: the tests fail on 90, never finish on 2, and 3 pass that cannot change a result either. The three fixes that the M9 run prompted make 20 more, and the tests fail on all 20.

## Quick start

Rust, placing a simulated post-only bid at the touch on the committed fixture (the crate doctest in `src/lib.rs`):

```rust
use std::num::NonZeroU64;
use std::path::Path;

use hl_replay::oxford::{self, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::replay::{Replay, ReplayConfig};
use hl_replay::sim::{SimConfig, Simulator, Tif};
use hl_replay::{Scale, Side, Sz};

let dir = Path::new("tests/fixtures/oxford");
let scale = Scale::for_coin("BTC").unwrap();
let statuses = oxford::parse_statuses(&oxford::read_gz(&dir.join("btc_20251201_00_order_statuses.bin.gz"))?)?;
let diffs = parse_diffs(&oxford::read_gz(&dir.join("btc_20251201_00_book_diffs.jsonl.gz"))?, "BTC", scale)?;
let trades = oxford::parse_trades(&oxford::read_gz(&dir.join("btc_20251201_00_trades.jsonl.gz"))?, "BTC", scale)?;
let joined = oxford::join(&diffs, &statuses, &trades, scale);
replay_oxford(&joined, &statuses, scale)?; // fails on any inconsistency

let replay = Replay::new(joined.seeded_book()?, &joined.events, ReplayConfig::default());
let cfg = SimConfig { latency: NonZeroU64::new(2).unwrap(), ..SimConfig::default() };
let mut sim = Simulator::new(replay, cfg).with_order_rules(scale); // reject what Hyperliquid rejects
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

The Rust API does not force the `replay_oxford` call. Make it: everything in this repository does.

Python (`pip install hl-replay`, or `pip install ./python` from a clone):

```python
import hl_replay

r = hl_replay.OxfordReplay(
    "tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz",
    "tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz",
    "tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz",
    coin="BTC",
)                              # raises if the three files do not reconcile
events = r.events()            # Polars: one row per book event
top = r.top_of_book(depth=5)   # Polars: one row per block, top five levels
```

A strategy in Python: rest a bid of 0.001 BTC at the touch and move it to every new best bid (a modify goes to the back of the queue).

```python
class Chase(hl_replay.Strategy):
    def __init__(self):
        self.id = None

    def on_block(self, ctx):              # after every block
        if self.id not in ctx.open:       # never placed, filled or rejected
            self.id = ctx.submit("bid", ctx.best_bid, 0.001, "alo")
        elif self.id in ctx.resting and ctx.resting[self.id][1] != ctx.best_bid:
            self.id = ctx.modify(self.id, ctx.best_bid, 0.001)

sim = r.simulate(Chase(), latency=2, maker_fee=0.00015, taker_fee=0.00045)
sim.fills, sim.orders          # Polars frames
sim.pnl["gross"], sim.pnl["net"]
```

Export to [hftbacktest](https://github.com/nkaz001/hftbacktest)'s L3 feed format:

```text
cargo run --release --example export_hftbacktest -- \
    tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz \
    tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz \
    tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz BTC btc_l3.npy
```

Reproduce the study's pooled numbers from the committed per-hour sums in seconds with `scripts/m9_reproduce.sh sums /tmp/m9`, or from Zenodo in hours with `scripts/m9_reproduce.sh full <dir>`. Both check every number against `docs/m9-results.json` and every extract against the SHA-256 in `docs/m9-hours.tsv`. Run the study on one hour:

```text
python3 -I scripts/extract_oxford_fixture.py --seconds 3590 --out data/oxford_h0
cargo run --release --example cancel_first -- \
    data/oxford_h0/btc_20251201_00_book_diffs.jsonl.gz \
    data/oxford_h0/btc_20251201_00_order_statuses.bin.gz \
    data/oxford_h0/btc_20251201_00_trades.jsonl.gz BTC
```

## Limitations

- **Oxford data only.** The replay reads no node output. Hyperliquid's public node fills were used only to check the block unit (below); node book diffs and snapshots are not public, so exact snapshot reconciliation is not done.
- **BTC, ETH and SOL.** Each coin needs its size decimals; these three, the coins Oxford has full data for, are verified against data.
- **Blocks come from block times.** Oxford has no block heights, so a block is every event with one block time. Hyperliquid's node fills confirm that each such time is exactly one chain block (265,294 trades over two hours, DESIGN.md S8). The replay sees only blocks that touch the coin, about 1 in 1.2 chain blocks for BTC, so a latency of `k` blocks is at least `k` chain blocks. In 1.1% and 0.5% of the two hours' blocks the events are not one sorted run. Hyperliquid's ordered node actions explain 592 of those 599 blocks: the join gives some events the wrong class (DESIGN.md S9, D3). Relabeling them moves the study's share by at most 0.3 points on those hours.
- **No market impact by default.** Simulated orders do not change what historical traders did. An opt-in mode (`SimConfig::impact`) lets simulated takers deplete the book and simulated resting orders take fills ahead of historical ones; nobody reacts to them in either mode.
- **Orders the data never touches are invisible.** An order resting untouched through the whole window cannot be seen, so a simulated order may have more queue ahead than the replay shows. Longer windows shrink this.
- **Reconciliation has known blind spots**, listed in DESIGN.md section 6: for example the size of a reduce-only order until a cancel or a fill pins it.
- **Plain FIFO.** Correct for the December 2025 data. Hyperliquid added priority fees in 2026, which the event type supports (`insert_before`) but the Oxford data does not contain.
- **Nothing streams.** The three files are read whole, so memory grows with the input: an hour of BTC needs 2 GB.
- **The studies are one month, before priority fees.** December 2025, three coins. 39 of the 720 sampled coin-hours could not be replayed because Oxford's files are broken there (listed in docs/m9-hours.tsv).

## Status

Version 0.3.0. Scope and acceptance criteria: [ROADMAP.md](ROADMAP.md). Changes by version: [CHANGELOG.md](CHANGELOG.md).

Building needs Rust 1.85 or later. Running the tests needs Rust 1.91.1 or later, because the hftbacktest crate that one test runs the export through does.

Contributing: [CONTRIBUTING.md](CONTRIBUTING.md). Every commit is scanned for secrets by gitleaks, before the commit (pre-commit hook) and in CI.

## Data

Fixtures come only from the Oxford dataset, cut by [scripts/extract_oxford_fixture.py](scripts/extract_oxford_fixture.py) (byte-reproducible). The diffs and trades in the fixture are stripped of wallet addresses, but the order statuses keep the dataset's numeric user ids (the join compares them to recognize a modify), and the dataset's own `users.csv` maps those ids back to addresses. The fixture is not anonymized. No vendor data is used or redistributed.

J. Albers, M. Cucuringu, S. Howison, A. Y. Shestopaloff, "An Open Book: Level 4 Order Book Data from the Hyperliquid Exchange," SSRN 6465720 (2026). Data: [doi:10.5281/zenodo.18184441](https://doi.org/10.5281/zenodo.18184441), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

This license covers the code. The Oxford data in this repository, `tests/fixtures/oxford/` and `viewer/clip.json`, is not under MIT or Apache-2.0: it is a modified extract of the Oxford L4 dataset, licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/); see [ATTRIBUTION.md](tests/fixtures/oxford/ATTRIBUTION.md) for the credit and the changes made. Releases after 0.1.2 leave the fixture out of the crates.io package and the PyPI sdist.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
