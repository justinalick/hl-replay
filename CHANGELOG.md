# Changelog

## 0.5.0 (2026-12-17)

Reads your own node's output (ROADMAP M26). **Breaking:** `Simulator::new` is removed (use `Simulator::verified`, or `Simulator::unverified` on purpose; #39); `replay::ReplayConfig` gains `check_heights`, so code that builds one with a struct literal needs it or `..ReplayConfig::default()`. On Oxford data every result is unchanged.

**Still can't do:**
- Follow a live node: files are read after they are written.
- Replay spot markets: perps only, main dex and HIP-3.
- Simulate over a range longer than one window in bounded memory: a simulation holds its window's events for one coin. Rebuilding and checking a long range can go one checkpoint interval at a time (`segments_from_node_dir`).
- Order a hypothetical taker among the takers of a block where one paid a priority fee: it goes after all of them (a bound); in other blocks it goes ahead of them, as before the fees, since arrival order is not in the data. A fee-paying add that jumped nobody carries no `insertBefore`, so it is not seen to pass a hypothetical order: queue places on 2026 data are slightly optimistic.
- Know an order's type without the order-status files: such adds are taken as post-only (`adds_tif_guessed`), right for most resting orders; a GTC order taken as post-only that rests across a simulated order's price is not counted as filling it.
- Count latency in milliseconds or chain blocks: it counts the blocks that touch the coin.
- Read `.lz4` files.
- Check checkpoint files' contents in `hl-replay check`: their heights come from file names. `WindowReader` is Rust-only.
- On Oxford data, count resting orders the data never touches: fill rates there stay an upper bound.

- **`hl-replay check` (ROADMAP M27), the first command-line tool** (`cargo install hl-replay`; `hl_replay.check(path)` in Python). Scans by-block node files and checkpoints for missing blocks, rewinds, repeated and conflicting blocks, cut-off and malformed lines, and blocks one stream has and another lacks; lists the replayable windows (in every stream, no conflict, from right after one checkpoint to a later one, so the replay is verified) with block ranges and times. `--json` for scripts; exit 0 clean, 1 problems, 2 errors. A repeated block is usable only if every copy has the same `block_time` and `events`; differing copies are never merged. `check::WindowReader` feeds a listed window to `NodeReader` from files with rewinds or gaps outside it. Docs: docs/check.md.
- **Node files (`node` module, `hl_replay.NodeReplay`).** Reads `--batch-by-block` raw book diffs, fills and optionally order statuses (plain, `.gz` or `.zst`, one file or a list of hourly files), seeded from an `hl-node compute-l4-snapshots` checkpoint, an info-server `l4Snapshots` file or a flat `.parquet` snapshot table. Every later checkpoint inside the window must equal the replayed book exactly, queue order included, or loading fails. `insertBefore` places priority adds in the queue.
- **Public 2026 fixture.** 10,000 blocks of SOL from our own node (2026-12-16), addresses replaced by pseudonyms (pseudonymized, not anonymized: matching fills to the public trade feed can link them back), with the two checkpoints that bound it; shipped in the wheel (`hl_replay.node_fixture_paths()`). CI reconciles it, checks the queue model on it (0 mismatches) and runs the README example on it.
- **Priority fees for hypothetical orders**, which pay none (DESIGN.md D7). From 2026-04-13, GTC and IOC orders run after the historical takers of a block where a taker paid a fee (`priorityGas` in the fills; `Simulator::with_paid_takers`); for 400 ms after a hypothetical order rests, any add at its level carrying `insertBefore` goes ahead of it.
- **Verified means verified (issues 49 to 52, from an audit).** The fills must have a line for every block of the diffs, so lost fills fail loudly instead of reading as resizes; `node::verified_replay` refuses a window in which no checkpoint after the seed was compared, or no block was read; adds of unknown type default to post-only, which was right for 93% of guessed adds still resting at the fixture's end, and never invents a fill.
- **Vendor archives of node output.** Hydromancer's `node_*_by_block` files are node output and read as they are; its `l4_snapshots` parquet files are accepted as checkpoints. No vendor data is in the repository.
- **One way to load data (`source` module).** `NodeDir` finds a node's hourly `node_*_by_block` files and checkpoints for a block range by itself; `NodeFiles` takes paths; `OxfordFiles` wraps the Oxford reader. `NodeReader::many` reads several coins in one pass over the files. Loading refuses fills that miss trades or show resizes on more than 5% of updates (`node::MAX_RESIZE_SHARE`), since those mean lost fills.
- **Long ranges one checkpoint interval at a time** (`NodeDir::segments`, `NodeReplay.segments_from_node_dir`): memory stays at 10,000 blocks whatever the range, and node directories with blocks a restarted node wrote twice load (`check::WindowReader`).
- **The book at any block or time (`snapshot` module; `book_at`, `l2_at`, `save_l4` in Python).** Every resting order with its queue place and size ahead, an L2 view, or an L4 file in the node's own checkpoint layout that seeds a later replay. Inside a verified window the rebuilt book is the one the checkpoints vouched for; the tests check it equals the node's checkpoint at its block.
- **Side by side with oxarchive 1.20.0 on node data** (`xval`, docs/cross-validation.md). On the public node fixture both rebuild the node's checkpoint order for order and level for level. oxarchive's reconstructor keeps each level as a hash set, so it does not represent queue order inside a level (a scope difference, not a bug: a FIFO on the same input matches all but 2 of 1,418 levels, `insertBefore` the rest); hl-replay matches all 1,418 and checks itself against the checkpoints. Apply only: 63 ms against 929-1,221 ms.
- **Docs start from "I run a node":** README, docs/usage.md and the PyPI page; Oxford moves to its own section.

- **Several markets and HIP-3 in one replay (M30, part).** `market::Markets` reads saved `perpDexs` and `meta` responses (`scripts/fetch_markets.sh`): size decimals, HIP-3 `dex:COIN` names and asset ids, growth mode, deployer fee scale. A coin not in them is refused. `multi::MultiReplay` steps one verified replay per market in block order, so the same oid in two coins never collides; allocation-free. `Market::fees` applies Hyperliquid's documented HIP-3 deployer-fee rule; `Pnl::of_fills_on` reports the deployer's share in the new field `Pnl::deployer_fees` (**breaking** for code that builds `Pnl` with a struct literal). docs/multi-market.md. Still can't do: simulate several markets in one `Simulator`, model shared margin or liquidations, or test on a real HIP-3 recording.
- **MCP server and Claude Code plugin (B17, issue 34).** `mcp/` is a separate Python package, `hl-replay-mcp`, with four read-only tools on the bindings: `load_window` (reconciles or refuses), `book`, `simulate_order` and `queue_position`. Tool descriptions and results state the model's limits. `plugin/` and `.claude-plugin/marketplace.json` install it in Claude Code with two skills. The crate and the `hl-replay` wheel are unchanged. Still can't do: install the server from PyPI (it installs from this repository with `uvx`), or use it on any data but Oxford L4 (BTC, ETH, SOL, December 2025).

## 0.4.1 (2026-12-17)

Usability fixes from the 2026-12-17 review (issues 36 to 39; ROADMAP M24). No result changes.

**Still can't do:**
- Replay any data after December 2025, or any market other than Oxford's BTC, ETH and SOL.
- Model Hyperliquid's 2026 priority fees: ALO orders inserted ahead (`insertBefore`) and fee-sorted IOCs. Queue positions on 2026 data would be wrong.
- Read node output, vendor data or a live feed.
- Load less than a whole file: a BTC hour still needs about 2 GB.
- Count resting orders the data never touches: queues are longer than shown, so fill rates are an upper bound.

- **`pip install hl-replay` alone runs the quick start.** The wheel ships the three-minute BTC fixture with its CC BY 4.0 attribution; `hl_replay.fixture_paths()` returns its three paths (#36).
- **PyPI page.** It said the simulator was Rust-only; it now documents `Strategy`, `Context`, `simulate`, `fills`, `orders` and `pnl` and states the fill-rate caveat. CI fails if a Python name used in docs/usage.md is missing from it (#37).
- **README first screen.** The headline question now has a runnable answer with its real output, the invisible-queue caveat and the data scope beside it. A CI job builds the wheel, installs it in a clean environment outside the checkout and runs the README, usage and PyPI examples word for word; the README output must match exactly (#38).
- **Simulator on reconciled data only, by default (Rust).** `Simulator::verified` takes a `reconcile::Reconciled`, which only `reconcile::verified_replay` can make. `Simulator::unverified` names the unchecked path for hand-built events. `Simulator::new` still works but is deprecated and will be removed in 0.5.0 (#39). Not breaking.

## 0.4.0 (2026-12-16)

Corrections from an outside audit and from the audit of 0.3.0. The cancel-first headline changes: see the dated addenda in docs/cancel-first.md and docs/priority-rules.md. **Breaking:** `study::Arm` and `study::SpanArm` have a new public field, `by_source`, so code that builds them with struct literals must add it; `study_sums` output gains `by_source` per arm and minute.

- **Cancel-first study: joint arm fixed.** A canceled quote that lost a claim to a better-priced one had its size used up anyway and missed later trades. Each twin now keeps its own queue per joint arm, and each event's flow is shared among them in price then queue order. Fixture: joint arm 20.40 -> 21.75 BTC, with unfilled IOCs 26.72 -> 27.39 BTC. Found by an outside audit. Rerun on all 681 coin-hours from the raw data (dated addendum in docs/cancel-first.md): the share rises from 9.35% to 11.26% of maker notional, of which 10.34% is displaced from other makers and at most 0.92% added; the 1 s markout gap widens from -0.38 to -0.49 bps. New sums `study/m9/m9_sums_040.tar.gz`, results `docs/m9-results-0.4.0.json`; `m9_reproduce.sh sums` now checks these, `sums-0.3.0` the old ones. The M16 cancel arm, rerun the same way, matches at n = 1; at n = 4 and 8 it falls (n = 8: 101.5% -> 56.3%), because 0.3.0 also paid owed size outside the shared flow and so double-counted lots in merged windows (docs/priority-rules.md addendum). The post-only arm is unchanged.
- **Order rules.** `Simulator::with_order_rules(scale)` rejects a fractional price with more than 5 significant figures, a zero size and an order worth under $10, as Hyperliquid does (`Scale::check_order`). Always on in the Python bindings.
- **Study fills by source.** `Arm::by_source` and `SpanArm::by_source` split every hypothetical fill into prints moved from other makers (no added volume), takers that rested in the data, and unfilled IOCs (`study::Source`); `study_sums` writes the split per minute, `m9_pooled.py` reports displaced and added shares with intervals, and `cancel_first` prints it. Fixture: 21.75 BTC displaced, 5.64 BTC added at most, of 27.39. Found by an outside audit.
- **No p-value where none is defined.** The pooled scripts gave an arm with no variation a NaN estimate and p = 1/(B+1); they now report the value with null interval and p and a `status` reason, Holm refuses a missing p, and every results JSON is written strict (`allow_nan=False`, checked in CI by `scripts/check_strict_json.py`). Found by an outside audit.
- **README cut to 800 words.** Correctness detail moved to docs/correctness.md and usage to docs/usage.md. Doc fixes from the 0.3.0 audit: the queue check's exclusions per coin, Dec 1 shares compared within one arm, queue value as front versus joining at the back, merged-block figures called mechanical rather than lower bounds, per-block latency not compared across coins, Holm's scope stated.
- **Issue 30, two-hour bound.** Node-action labels on the two Dec 1 BTC hours move the post-only share by at most 0.49 points (18.87% -> 19.36%) and leave its 1 s markout in place; the paid 10-hour sample is deferred and the README's post-only row stays provisional (DESIGN.md D3).
- **Study reruns can't mix code versions.** The five `scripts/*_run.sh` runners skipped hours already in the output directory whatever code wrote them. They now write `run_manifest.txt` (git commit and tree, binary and mirror SHA-256) and refuse to resume a directory that lacks it or differs, and refuse a dirty work tree unless `HLR_ALLOW_DIRTY=1`. Found by an outside audit.

## 0.3.0 (2026-12-15)

Breaking: `sim::SimConfig` gains `impact` (code that builds one with a struct literal needs it, or `..SimConfig::default()`); `sim::SimOrder` gains `replaces` and `sim::Status` gains `NotModified`, so code that builds a `SimOrder` or matches every `Status` needs the new field or arm. `study::Report` gains `post_only` and `study::Span` gains `post_only`, so code that builds either with a struct literal needs the new field.

- **Strategy runner.** `strategy::Strategy` (called before the first block and after every block, acting through `Ctx`: submit, cancel, modify) and `strategy::Runner`. A strategy that never acts reproduces the golden digest; a strategy's fills equal the same calls made by hand; the hot path stays allocation-free with a no-op strategy.
- **Fees and PnL.** `strategy::Fees` (maker and taker rates as fractions of notional, negative maker rate for a rebate) and `strategy::Pnl` (cash, inventory at the mid, fees, gross and net). `study::Markout` gains `net_pnl` and `net_bps`.
- **Modify for hypothetical orders.** `Simulator::modify` cancels an order and places a replacement as one action, sorted by the replacement (DESIGN.md S2) and queued at the back of its level, as an observed modify is. `Simulator::orders` and `Simulator::open_orders` list the orders.
- **Python strategies.** `OxfordReplay.simulate(strategy, latency, cancel_timing, maker_fee, taker_fee)` runs a `hl_replay.Strategy` subclass through the same runner and returns fills and orders as Polars frames and the PnL gross and net.
- **Queue-value twins (M14).** `queue_value::run` places a one-lot twin in front of every order at the best bid and ask at fixed instants, plus one at the back, holds them through the queue model and records fill times and mids; `examples/queue_value_twins` and `scripts/queue_value.py` run the plan in `docs/queue-value-plan.md`.
- **In-block residual explained (M19).** `examples/split_blocks` writes the blocks that are not one sorted run; `scripts/m19_explain.py` matches their events to Hyperliquid's ordered node actions. On BTC 2025-12-01 00:00 and 01:00 UTC, 592 of 599 such blocks are one run once each action is sorted by what it was: the second runs come from the class the join gives modifies' cancels and post-only orders sent with takers. 7 blocks stay listed as unexplained (DESIGN.md S9, D3). Counts in `docs/m19-split-blocks.json`; no node file is committed.
- **Toxicity result (M17).** `docs/toxicity.md`: maker fills against TWAP slices mark better than against other takers at every coin and horizon (pooled +0.44 vs -0.53 bps at 10 s), significant after Holm in 5 of 9 tests; taker execution size and the number of prices crossed show no detectable difference after Holm. Sums in `study/m17/m17_sums.tar.gz`.
- **Priority-rule result (M16).** `docs/priority-rules.md`: post-only first hands orders placed post-only earlier in the same batch 10.54% [9.33, 11.76] of traded size (pooled), at a markout +0.55 bps [+0.39, +0.71] better than all maker fills at 1 s, significant for every coin at 1 s after Holm. Merging blocks n at a time grows the cancel arm faster than the window (10.9 times at n = 8) and the post-only arm slower (2.8 times). At n = 1 it reproduces the cancel-first numbers exactly. `scripts/priority_rules.py` now pools shares by notional, as M9 does. Sums in `study/m16/m16_sums.tar.gz`.
- **Latency result (M15).** `docs/latency.md`: each extra block of latency worsens a fixed post-only quoter's 1 s fill markout, pooled -0.077 bps [-0.087, -0.068] at one block and -0.300 [-0.332, -0.268] at five, significant for every coin and k after Holm; the quoter loses money at every latency. After a sweep, a maker action at the swept prices comes in the next block in 18% of cases against 46% at an ordinary touch, median 3 blocks. Sums in `study/m15/m15_sums.tar.gz`.
- **Queue-value result (M14).** `docs/queue-value.md`: over the 681 coin-hours of the cancel-first study, holding the front place at the best price is worth +0.125 bps [+0.094, +0.156] more than joining the back at 10 s, pooled (+0.009 at 1 s, +0.284 at 60 s), significant for every coin and horizon after Holm. Every place loses to the mid before fees; the front loses less. Sums in `study/m14/sums.json`.
- **Latency in blocks (M15).** `latency::reaction_delays` measures the blocks from each sweep to the first owner action at the swept prices, against a placebo; `latency::Quoter` is a fixed inventory-limited quoter for the runner. `examples/latency_sums` and `scripts/latency.py` run the plan in `docs/latency-plan.md`.
- **Priority-rule arms (M16).** `study::priority_rules` adds the post-only arm (`Report::post_only`: fills of orders placed post-only in the same batch, which takers before post-only placements would not give them) and a window of n blocks treated as one batch. A window of 1 is the cancel-first study unchanged. `examples/priority_sums` and `scripts/priority_rules.py` run the plan in `docs/priority-rules-plan.md`.
- **Market-impact mode (M18).** `SimConfig::impact` (Python: `simulate(..., impact=True)`), off by default, where nothing changes. With it on, hypothetical takers take size from the orders they hit for every later event, historical fills trade only what is left, and each lot of historical flow fills at most one hypothetical order, in price-time priority. First order only (DESIGN.md section 7). The executable spec and its reference matcher cover both modes.
- **Maker fill toxicity by taker type (M17).** `toxicity::run` tags every maker fill by the execution that took it (all trades of one taker oid in one block): TWAP slice or not, traded notional in USD buckets, and distinct prices crossed, from trade fields only, and sums its markouts by side per bucket. `examples/toxicity_sums` and `scripts/toxicity.py` run the plan in `docs/toxicity-plan.md`.
- **Executable spec (M13).** `tests/spec/reference.rs` is a plain reference matcher written from DESIGN.md section 7, not from the engine. `tests/spec.rs` runs random block sequences with random hypothetical orders, cancels and modifies through both and requires them to agree on the book, every order, every fill, every queue position and the anomaly count after every block. `scripts/spec_mutants.sh` (a CI job) seeds thirteen bugs into `src/sim.rs`, five of them in impact mode, and checks that the spec fails on each.
- **Fixed: a second cancel of the same order was dropped.** When a cancel ran, an equal cancel still waiting for a later block was removed with it, so a strategy that canceled again after a missed cancel left its order resting. Found by the spec.
- **Fixed: `Simulator::queue_position` of an order that left.** It returned the queue as it was when the order was filled or canceled; it now returns `None` for any order that is not resting. Found by the spec.
- **Fixed: a failed replay now ends.** After `Replay::step` or `Simulator::step` returns an error, every later call returns `None`. Before, each call returned an error again, so a loop that ignored errors never ended (issue 12).
- **Faster ingest.** From compressed files to verified events, an hour of BTC takes 7.0 s instead of 13.4 s, and the fixture 0.15 s instead of 0.25 s (docs/benchmarks.md). The join and reconciliation share one index of order statuses by oid instead of eight separate maps, with one lookup per event, and use FxHash; the join gives each event its class as it dates it; book diff lines in Oxford's own layout are read without serde, and any other line still goes through serde. Every output is bit-identical to before on the fixture and on the hour. The replay itself is unchanged.
- **CI.** Windows joins Ubuntu and macOS in the Rust job, which covers the Windows wheel's code on every push. A new job checks that both libraries build on Rust 1.85, the declared `rust-version`. CONTRIBUTING.md documents the gitleaks pre-commit hook.

## 0.2.0 (2026-12-14)

Breaking: `study::Span`, `reconcile::Report` and `oxford::join::SeedOrder` gain fields, so code that builds one with a struct literal needs the new fields. Nothing is removed or renamed.

- **Replay viewer.** `clip::Clip` and `examples/viewer_clip` record a replay as a compact clip for the browser viewer in `viewer/`; `Replay::position` gives the index of the next event. A test checks every level of the clip against the engine after every block.
- **ETH and SOL.** `Scale::for_coin` knows ETH (4 size decimals) and SOL (2), checked on 227 hours of each.
- **Block unit checked against node data.** Every BTC, ETH and SOL trade of the two 2025-12-01 hours joins to exactly one block of Hyperliquid's public node fills, with the same time (`scripts/check_node_blocks.py`, DESIGN.md S8). No node data is shipped.
- **Cross-check against oxarchive.** `xval/`, a separate crate, replays the fixture through oxarchive's reconstructor and compares the books after every block: 1,776 of 1,776 agree (`docs/cross-validation.md`).
- **Cancel-first study: unfilled IOC takers.** `study::cancels_before_takers_with_iocs` and `study::unfilled_iocs` add an arm, `Report::joint_ioc`: the joint arm plus the fills that IOC orders which traded nothing would have had against the twins. `Span` gains `joint_ioc`, `share_ioc` and `gap_ioc_bps` (a breaking change for code that builds a `Span` by hand). Every other arm is unchanged. On the 2025-12-01 00:00 hour the arm adds 206 BTC to the joint arm's 1,296.
- **Fixed: queue order of seeded orders.** Orders resting before the data are queued by oid, which is the order they were placed in. 0.1.2 sorted them by `ts - timestampDiff` in nanoseconds, which is only good to the millisecond, and counted a seed with no status in the data as created at time 0, putting it at the front of its level. Either way the time-priority check could fail. The fixture's results and those of the 2025-12-01 00:00 and 01:00 hours are unchanged.
- **Reconciliation: triggered orders.** A trigger order's add is checked against the price of its first status after the trigger, which is where it rests; without one, a stop or take-profit market order may rest up to 10% through its trigger price, Hyperliquid's slippage tolerance for them. A status price of all ones (too large for the record) is not compared. `Report` gains `adds_triggered_repriced` and `adds_px_unrepresentable`. A seed that had triggered before the data queues by the time it triggered.
- **Reconciliation: first block.** A seed may have its `open` status in the window's first block, where Oxford's status and diff files can split one block between two orders (`Report::seeds_opened_in_first_block`).
- **Extractor: window edge.** `scripts/extract_oxford_fixture.py` ended the diffs at the first `new` past the window and could keep a `remove` or fill from just after it. It now stops at the first `new` or `remove` with no status inside the window, and moves the cut back to an `update` that matches no resting trade in the window, but one just after it, when nothing dated inside the window follows. It refuses an extract that stops more than 10 s before the cutoff and records why it stopped in the manifest. Existing extracts are byte-identical. It also keeps an hour's trades from before its first status, where an hour opens with a block that has a TWAP fill and no status (SOL, 2025-12-11 01:00).
- **Parser robustness tests.** `tests/oxford_parsers_prop.rs` feeds every Oxford parser (book diffs, trades, order statuses, gzip) arbitrary bytes, records with fields of the wrong JSON type, and arbitrary strings where numbers and times go: each returns an error, never a panic. No parser change was needed.
- **Cancel-first study at scale (M9).** `docs/cancel-first.md` now reports BTC, ETH and SOL over every hour of 10 hash-drawn days of December 2025, analysed as pre-registered in `docs/m9-analysis-plan.md`: 681 coin-hours, 0 queue-model mismatches. Takers before cancels would add 9.35% [8.42, 10.29] to traded notional, and those fills mark 0.38 bps [0.31, 0.46] below the maker fills that happened at 1 s. This replaces the two-hour headline (13.40%, 13.75%), which is kept as seen data. 39 coin-hours are excluded for faults in Oxford's files, each named in `docs/m9-hours.tsv`. The per-hour sums are committed (`study/m9/m9_sums.tar.gz`, `docs/m9-results.json`), and `scripts/m9_reproduce.sh` rebuilds the numbers from them or from Zenodo.
- **M9 tooling.** `examples/study_sums` writes an hour's per-minute sums as JSON; `scripts/mirror_oxford.py` copies the chosen days' Oxford members over many connections; `scripts/m9_coverage_sim.py` checks interval coverage (`docs/m9-coverage.json`).
- **Licensing of the Oxford data.** The crates.io package and the PyPI sdist no longer ship `tests/fixtures/oxford/` (0.1.1 and 0.1.2 carried it, with its CC BY 4.0 notice, under a package license of MIT OR Apache-2.0). The README now says the data is CC BY 4.0, not MIT or Apache, and that the fixture's numeric user ids are not anonymous. The viewer links the license and lists the changes made to the data.

## 0.1.2 (2026-12-13)

This release answers an audit of 0.1.1 that found seven problems (issues #6 to #12): two blockers and four majors are fixed, and the minor one is fixed in part, with the rest left open on its issue.

**It breaks the 0.1.1 API, in a patch release, on purpose.** 0.1.1 stamped part of the fills with the previous block's time and stepped by a unit that does not exist on the exchange. Keeping its signatures would have kept those errors, so the trade file is now a required input and the replay steps by block. Do not use 0.1.1.

### Withdrawn from 0.1.1

- **The study headline** ("the rule screens out fills about 1.2 bps worse than average", "roughly $14 k per hour"). It came from one hour, had no interval, and called takers before cancels "without the rule". On two hours, with intervals, what holds is the volume share: 13.40% [11.5%, 15.3%] and 13.75% [9.6%, 17.9%] of the traded size. The markout gap is negative in both hours but its interval excludes zero only in the second (#9, `docs/cancel-first.md`).
- **The benchmark numbers**, which were measured on the three-minute fixture only. On a full hour the audit measured 0.1.1 at 7.6 M updates/s, against 20.9 M on the fixture (#11).
- **"Latency in batches".** The batch of 0.1.1 split blocks wherever a post-only order followed a cancel. Those pairs are modifies, which the exchange sorts as one action (#6).

### Fixed

- **Replay unit (#6, blocker).** The unit of time and of latency is the block: every event with one block time. A modify (a cancel directly followed by the same user's new order) takes the class of the order it places. Events the exchange runs itself (scheduled cancels, TWAP slices) form a `Lead` class at the head of the block. 99% of blocks are then one run in Hyperliquid's sort order; the rest are cut into batches.
- **Fill times (#7, blocker).** Every fill is dated by its trade in Oxford's trade file. 0.1.1 gave a fill that had no status of its own the time of the event before it, which stamped 5% and 7% of the fills of two hours with the previous block's time. `best_bid` and `best_ask` no longer return a level that fills have emptied.
- **Reconciliation (#8, major).** 28 named checks (`reconcile::CHECKS`) tie the three streams to each other, each with a unit test that feeds it a failing input. Fault injection (`examples/inject_errors.rs`) catches 20 of 23 kinds of error in every trial; 0.1.1 caught 4 of the 15 kinds it could be given. Size owed by a matching-engine skip settles inside its block.
- **Cancel-first study (#9, major).** Rerun on two hours with the corrected replay. Each figure has a 95% interval from a jackknife over five-minute spans, and its range with any one minute left out. The counterfactual is called takers before cancels. The caveats state that taker orders that found nothing to trade with are not modeled.
- **hftbacktest export (#10, major).** A sweep's fills are written before the depth changes they cause, which is the order hftbacktest needs. A test runs the export inside hftbacktest 0.9.4. The simulator also fills a resting hypothetical order when a taker order comes to rest through its price.
- **Benchmarks (#11, major).** The seeded book is sized for the most orders that rest at once, where 0.1.1 sized it for every order the input adds, and a copy of a book keeps its reserved room. The benches and the allocation test run on any extract (`HL_REPLAY_DATA`), and `docs/benchmarks.md` reports a full hour next to the fixture.
- **Release safety (#12, minor).** The release workflow checks that the tag and every version string agree, builds on five platforms, and installs and tests each wheel and the sdist before anything is uploaded. Wheels carry both license files.

### Changed (breaking)

Rust:

- `oxford::join(diffs, statuses, trades, scale)` takes the trades (`oxford::parse_trades`, `oxford::Trade`).
- `Replay::step` and `Simulator::step` return a `replay::Block`; `Replay::run` calls back once per block. `batches_done` is `blocks_done`, `effective_batch` is `effective_block`, `Digest::write_batch` is `Digest::write_block`. `replay::Batch` is now a sorted run inside a block (`Block::iter_batches`, `next_batch`, `next_block`).
- `SimConfig::latency` counts blocks.
- `Class` gains `Lead`. `RemoveReason::Cancel(u8)` is split into `Cancel` (by the user) and `SystemCancel(u8)` (by the exchange, with its status id).
- `study::Markout::bps` and `study::Arm::side_balanced_bps` return `Option<f64>`: `None` where a side has no fills.
- `sim::OWED_WINDOW_NS` is gone.
- `reconcile::Report` counts blocks (`blocks`, `blocks_with_several_batches`) and has new counts (`modifies`, `fills`, `fills_time_confirmed`, `fills_size_confirmed`, `resizes` and others); `ts_groups` is gone.
- The golden digest of the fixture replay changed from `0xd272e83b306c16c3` to `0x88c799c25215d96f`, because the events and their order changed.

Python:

- `OxfordReplay(diffs, statuses, trades, coin="BTC")` takes the trade file.
- `blocks(depth, chunk_blocks)` replaces `batches(depth, chunk_batches)`. Its frames have one row per block, with `block`, `batches` and the counts `n_lead`, `n_maker`, `n_cancel`, `n_taker`. `top_of_book` has one row per block.
- In `events()`, `class` can be `lead` and `remove_reason` can be `system_cancel`.

### Added

- `study::Report::minutes`, `Report::spans` and `Report::jackknife`, with the types `Span`, `SpanArm`, `Estimate`, `MarkoutEstimates` and `Jackknife`.
- `reconcile::CHECKS`, the names of the 28 checks.
- `examples/inject_errors.rs`.
- `scripts/check_version.sh`.
- The fixture's trade file, `btc_20251201_00_trades.jsonl.gz`, with every field that identifies a trader removed.

## 0.1.1 (2026-12-13)

First release on crates.io and PyPI. Superseded by 0.1.2 the same day and yanked from both registries; see above.

## 0.1.0 (2026-12-13)

Tagged on GitHub, never published to a registry.
