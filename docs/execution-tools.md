# Local execution tools

Install with `pip install hyperghost` (its `hyperghost` command includes every tool), or `cargo install --locked hyperghost --features tools` for access to `review` and `benchmark` from a Rust build. The default build includes `cost` and `matching`. Examples that read files under `tests/` or `scripts/` need a clone of the repository. The examples below work offline after installation. No wallet address, signing key or running node is required for the examples. Reports are experimental schema 1 except for multi-order matching (schemas 2 and 3). Keep account files and traces private.

The repository also holds [`live/`](https://github.com/justinalick/hyperghost/tree/main/live), a separate package that rehearses sending orders offline: risk, signing, journal and recovery. It cannot send an order, and it is not part of `pip install hyperghost`.

## P0 • 01 • How much can I trade?

```sh
hyperghost cost --demo SOL --side buy --quote-budget 50000 --limit-bps 20 --fee-bps 3 --json
```

The synthetic SOL example fills 499.49, spends 49,999.898 before fees, leaves 0.102 and stops at lot rounding. The estimated fee is 14.9999694 in quote units. If fees must fit inside the cash balance, reserve them separately. Check stop and residual before interpreting VWAP.

```python
import hyperghost as hl

book = {"market":"X","sz_decimals":0,"bids":[["99","2"]],
        "asks":[["101","2"],["102","3"]]}
print(hl.cost("buy", book=book, size=4, fee_bps=3))
r = hl.OxfordReplay(*hl.fixture_paths())
print(r.cost("buy", time_ns=1764547207612373282, size="0.002"))
```

Pass the same JSON object to `--book FILE`. Optional `time_ns` is an unsigned decimal string. Each price level occurs once per side. The replay method takes exactly one source timestamp or node block height. On node data a height outside the verified range, from the seed checkpoint to the last checkpoint compared, raises `ValueError`, as in `cost_series`, `book_at`, `l2_at` and `save_l4`; in 0.10.1 and earlier the scalar `cost` answered with the seed or the last book and a warning. Timestamp queries have no verified clock bounds. Before the first event a timestamp gives the seed book, with a warning because that book carries no time. A timestamp after the tape silently carries the last observed book forward. Check the returned timestamp and use the bounded series method for historical studies. Oxford has incomplete initial visibility.

- Supply exactly one of `--size` and buy-only `--quote-budget`. An absolute `--limit` or integer `--limit-bps` from mid protects price. The request uses exact decimal strings on the perpetual price and size grids. Quote budgets have six decimals. Enter base sizes, displayed depth and budgets on their exact grids. The calculator accepts trailing zeros and rejects any nonzero digits beyond the grid, even when a float would round to a whole lot. This calculation does not validate submission rules such as minimum order value.
- The Rust walk reads levels in price order, using widened tick-lot products, doubled mid and integer division for affordable lots. It never changes the book. Capacity bands measure all displayed liquidity within 1, 5, 10 and 25 bp of mid independently of the requested order.
- Cost in bp is 10,000 times signed VWAP deviation divided by reference. Buy sign is +1 and sell sign is −1. Fee estimates and ratios use floating point. One-sided books lack mid metrics. Empty walks lack VWAP. Hidden liquidity, arrival delay and reactions are outside the snapshot.

**Acceptance.** In the example book, four units cost 406 at 101.5, or 150 bp over mid. Fees are 0.1218. Limit 101 leaves two units. Budget 250 leaves 48. The tests mirror sells and reject ambiguous, zero and fractional whole-lot requests.

### Compare costs across verified node heights

Use `NodeReplay.cost_series` to price the same hypothetical order at several heights in one forward replay. This example uses the bundled SOL recording.

```python
import hyperghost as hl

node = hl.NodeReplay(**hl.node_fixture_paths())
rows = node.cost_series(
    "buy", blocks=[1260160000, 1260150000, 1260150500, 1260150500],
    quote_budget="50000", fee_bps=3,
)
for row in rows:
    print(row["requested_block"], row["block"], row["event_age_blocks"], row["filled"])
```

Each height includes all events through the end of that block. Do not use that book to price a decision made earlier in the same block. Requests can be unsorted or repeated. Results follow input order, and repeated rows are independent dictionaries. An empty sequence validates the order parameters and returns an empty list. The entire call fails if any requested height lies outside the inclusive checkpoint range or if a requested book cannot be priced, for example because it is crossed. Dropping a failed height may bias a study, so investigate the failure before changing the sample. Use the same size, budget, limit and fee options as `cost`.

Each row contains the single-query cost plus `requested_block`, `seed_height`, `verified_to`, `seeded` and `event_age_blocks`. The existing `block` and `time_ns` describe the last applied coin event. Until the first event, `seeded` is true and both fields and the age are null. Afterwards, age is the requested height minus that event's height. A quiet market can have a large age even with complete data. Checkpoint reconciliation establishes agreement at checkpoints and cannot certify every intervening event.

## P0 • 02 • What did execution actually cost?

```sh
printf '%s\n' '[{"coin":"X","side":"B","parent":"a","oid":1,"tid":2,"px":"101","sz":"6","fee":"0.60","feeToken":"USDC","crossed":true}]' > fills.json
printf '%s\n' 'coin,side,parent,target,decision_px,deadline_px,quote' 'X,buy,a,10,100,103,USDC' > intent.csv
hyperghost review --fills fills.json --intent intent.csv --json
```

Use `hl.review("fills.json", intent="intent.csv")` or lists of dictionaries. Each file accepts a JSON array or headered CSV. Monetary inputs are decimal strings. Use one account per invocation. Side is B/buy or A/sell. A negative fee is a rebate. Optional crossed is true for takers and false for makers. Absent liquidity flags are counted as unknown.

Identity is (coin, tid, oid). Exact duplicate rows are counted once. A changed duplicate, invalid row, ambiguous intent, unmatched parent or overfill aborts the report. Fix the source and rerun. Fill-only input groups by coin and side. Parent analysis requires the same explicit parent on both files. Never infer parent intent from adjacent executions. An intent without fills is retained. One-based row references replace raw IDs. The report omits addresses and orders but includes market, execution amounts and fee assets. Inspect stdout before sharing.

Signed execution cost is signed gross less signed decision value of executed quantity. Residual cost is signed unfilled quantity times deadline minus decision price. Shortfall includes both plus quote fees. Divide by intended decision notional for bp. Nonzero fees in other assets disable quote totals. Missing deadline on an incomplete order disables total shortfall. Largest positive cost component is reported when all components are known. No opening inventory or realized PnL is inferred.

**Acceptance.** Execution costs 6, residual costs 12, fees cost 0.60, and the total is 18.60 or 186 bp. Remove the deadline to get partial cost 6.60 and null total. A full fill needs no deadline.

For time-aligned diagnostics, use `hl.review(fills, replay=r, horizon_ms=1000, tolerance_ms=500)` on a single matching coin with exchange `time` in milliseconds. The pre-fill mid strictly precedes the recorded millisecond. The forward mid is the first at or after the target. Stale or unavailable marks are null. Effective spread is twice signed fill deviation from the pre-fill mid, in bp. Markout uses signed future-mid change relative to fill price. Neither identifies exact arrival.

```sh
# Use an archive made by hyperghost extract, with fills for its market
printf '%s\n' '{"kind":"archive","archive":"local-archive","coin":"SOL"}' > source.json
python -m hyperghost review --source source.json --options '{"fills":"sol.json"}'
```

## P0 • 03 • Verify a benchmark

```sh
hyperghost benchmark --html > benchmark.html
hyperghost benchmark --csv > hours.csv
hyperghost benchmark --inputs > inventory.csv
hyperghost benchmark --verify extracts
python -m hyperghost score-hour --extracts extracts --options '{"label":"BTC_20251202_06"}'
```

Open the HTML locally. Its volume tab uses published sums at e6e2f1b. The markout tab uses three short bundled fixtures. Price times simulated size divided by price times actual size can exceed 100% with excess fills. It is different from matched recall. [Oxford dataset](https://doi.org/10.5281/zenodo.18184441) by Albers, Cucuringu, Howison and Shestopaloff, CC BY 4.0. See [fixture provenance](../tests/fixtures/oxford/ATTRIBUTION.md) and [node notes](../tests/fixtures/node/README.md).

- `hl.benchmark("html")`, `hl.benchmark("csv")` and `hl.benchmark("inputs")` return text. `hl.benchmark("verify", directory="extracts")` returns complete labels, missing files and mismatches. CLI verification exits 1 on incomplete or damaged inventory, 2 on invalid input. Inventory hashes bind the compressed bytes of local flat files. Recompression can change them.
- Run `python scripts/public_inventory.py` from the checkout to rebuild both CSVs from the committed study sums and hour index. Expect 120 labels, 200 distinct source members and 360 extracts. The HTML is a frozen publication. Rebuilding the CSVs does not refresh it.
- `hyperghost.selection.score_hour(directory, label)` verifies the three pinned files before loading. It reuses the original FNV-1a label seed and native 20,000-order sample. Compare actual and predicted quote totals within 0.00001. CLI exits 1 if the baseline differs. The included three-minute BTC excerpt is outside this 120-hour catalog. A successful single-hour comparison covers one hour only.

#### How much does the fill ratio vary by date?

Run `hyperghost benchmark --uncertainty` or call `hyperghost.benchmark("uncertainty")`. The metric divides total predicted fill USD by total actual fill USD. The bundled 120 coin-hours span just ten dates. The estimate is 61.19% with an exploratory 95% bootstrap interval of 56.50% to 65.96%. The report includes separate BTC, ETH and SOL estimates.

Each of 10,000 draws resamples ten dates with replacement. All hours, markets and both sides of each predicted/actual pair stay together. The report uses seed 42 and the nearest-rank 2.5th and 97.5th percentiles. Treating dates as independent may understate uncertainty. This measures variation in historical volume ratios. It cannot establish order-level recall or predict future performance.

## P1 • Replay research

The Python CLI accepts `--fixture BTC`, `SOL` or `xyz:GOLD`. Alternatively `--source FILE` accepts JSON with kind node, oxford or archive and the matching constructor keywords. Options map directly to Python function keywords. These tools materialize a window in memory. Split long tapes at verified boundaries.

```sh
python -m hyperghost survival --fixture BTC --options '{"time_ns":1764547207612373282,"limit":90300,"side":"buy","size":"0.002"}'
python -m hyperghost explain-order --fixture BTC --options '{"oid":253900105335}'
python -m hyperghost audit --fixture SOL --options '{"count":1000000,"horizons":[1000],"breakdown_ms":1000}'
python -m hyperghost tables --fixture BTC --options '{"output":"new-study"}'
python -m hyperghost compare --fixture BTC --options '{"side":"buy","size":0.002,"limit":90500,"start":30,"deadline":60}'
python -m hyperghost paired --fixture BTC --options '{"side":"buy","size":0.002,"limit":90500,"windows":[[30,60],[31,61]]}'
```

**04 • Depth.** `research.survival` freezes executable order identities at the cap. Size increases count as new depth. Reductions consume new quantity first. Departures preserve event reasons. Recovery is elapsed time from observation to first return after falling below 50% or 90% at timestamp end. Absent thresholds never broke. Null means unrecovered. Censored observations stop at tape end. Executing 20, canceling 50 and adding 70 against 100 leaves only 30 original.

**05 • Cancel races.** `research.explain_order` traces one exchange ID, phase, sequence, remaining quantity and queue ahead at the end of touched timestamps. Optional cancel_ns must already be on the exchange clock. A send before a print cannot establish arrival. Resolve replacement IDs separately. Ambiguous generations fail.

**06 • Selection.** `selection.audit` uses the native masked holdout. The observer records credited twin fills under the existing terminal cutoffs. Allocate min(actual, predicted) within each order FIFO or use allocation proportional. Actual equals captured plus missed. Predicted equals simulated matched plus excess. Actual cohorts use actual clocks. Simulated fills use their own clocks. Exact-position sensitivity uses model exact and has no simulated clock. Clock after uses the first observed midpoint at or after target, asof uses the last at or before. Both censor beyond tape end. Sparse labels can be far from target.

Positive gross maker dollars are favorable. Negative dollars are adverse. Gross bp divides by marked fill notional. Entry, within-block and subsequent drift use only prints with all three marks. Gross error splits into matched timing, excess and omission when uncensored. Fee bp is a flat assumption on marked volume. Distributions by side, TIF and initial queue use breakdown_ms. Optional include_trace contains private order IDs and raw ticks and lots. Actual tuples end in sequence, predicted tuples in simulator block index. Marks are twice midpoint in ticks. The trace can be large.

### Fixture sensitivity

On the three bundled fixtures the sign of the missed-fill markout changes between the 20,000-order sample and the full set of eligible orders (BTC and SOL). These windows are minutes long, so they say nothing about the direction of any bias. Run `audit` on your own data, over several days, before drawing a conclusion.

**07 • Tables.** `research.tables` returns Polars frames and optionally writes features.parquet and labels.parquet in a new directory. Join on market, block and ts_ns within a run. Features are available at block end on the source clock. Signed taker flow is positive for buys. Imbalance is bid minus ask size divided by their sum. Labels join forward with tolerance. Null means no valid observation. Keep overlapping horizons together when splitting train and test.

**08 • Policies.** `policies.compare` resets the simulator between capped IOC, equal IOC slices, passive then cancel and cross, and passive-only. Use grid-valid slices. The reported size and shortfall use the simulator’s accepted whole lots, including when a decimal input falls within its rounding tolerance. The requested limit remains a strict price cap for buys or floor for sells. Start and deadline are coin-active indices. Latency is at least one block. The fallback waits for cancellation. First-order impact defaults on. It consumes liquidity without modeling other traders reacting. Every arm marks residuals at the same deadline. In the BTC example passive fills zero and incurs 0.029 of opportunity cost. `policies.paired` returns nearest-rank summaries, incomplete shares and worst window indices.

To compare each policy with a single immediate-or-cancel (IOC) order in the same window, pass `contrasts=True` to `policies.paired` or enable it in the CLI options.

```sh
python -m hyperghost paired --fixture BTC --options '{"side":"buy","size":0.003,"limit":90500,"taker_bps":3,"windows":[[30,60],[31,61]],"contrasts":true}'
```

The default report contains `runs` and `summary`. Enabling `contrasts` adds one entry per alternative in row order. Use `arm_index` to look up the original zero-based row in each run, even when two rows share a `policy` and `rate_bps`.

Each value in `deltas_bps` is IOC shortfall minus the alternative's shortfall, in basis points, in input window order. Positive values favor the alternative. For `wins`, `ties` and `losses`, a difference with absolute value at most 1e-9 basis points counts as a tie. The raw differences remain unchanged, including when computing `mean_bps` and nearest-rank `median_bps`. For two windows the median is the smaller difference.

**A policy can win without filling.** In the first window above the passive arm fills nothing and still beats IOC by about 3.61 basis points. Shortfall values unfilled size at the deadline mid, and the passive arm avoids the taker fee. Check `ioc_incomplete` and `alternative_incomplete` for the number of windows where each arm had residual size. Of the alternative's wins, `wins_when_incomplete` counts those where the alternative had residual size. These results describe the windows you selected. The two windows above share events, so their outcomes cannot be treated as independent evidence.

## P2 • Priority, HIP-3 and reproducibility

**09 • Priority.** Supply verified replica rates to rerun passive attempts and an unpaid repost control. GTC and modify replacements now use zero own rate for rank and billing. Fees are charged at placement even without fills. The break-even rate holds the measured fill outcome fixed. Recompute every rate because ranks jump. The following paths assume a checkout.

```sh
python -m hyperghost priority --fixture xyz:GOLD --options '{"side":"buy","size":0.02,"limit":6000,"start":20,"deadline":60,"asset":110003,"priority_bps":[0.1,1],"replica":"tests/fixtures/node_hip3/xyzGOLD_1260580001_1260590000_replica_cmds.jsonl.gz"}'
python -m hyperghost quality --fixture xyz:GOLD --options '{"budget":50000,"samples":5}'
```

**10 • Quality.** `research.quality` reports time-weighted spread, stale and invalid durations and fixed-clock buy walks. Supply ordered reference rows with integer `ts_ns`, `px` and optional `closed`. Give `max_age_ms` in whole nanoseconds (for example, 0.000249 ms is 249 ns). Basis uses the latest eligible past price times multiplier. Closed, stale or missing reference disables basis. Normalize currency before comparison. Check capacity and residuals alongside cost.

**11 • Shadow.** Use a dedicated reader thread for polling and capture. This records unsigned, hypothetical orders with zero priority and no impact. Never supply keys. The local journal uses exclusive creation and mode 0600 on Unix.

<!-- not run: needs a serving hl.Live reader -->
```python
from hyperghost.shadow import Journal, parity

# live is a serving hl.Live reader and replay covers the same node interval
with Journal(live, "probe.jsonl", coin="SOL", side="bid", px=80, sz=1) as journal:
    for update in live.updates(seconds=10):
        journal.capture()
print(parity(replay, "probe.jsonl"))
```

Pass `delta=True` to `Journal` for long sessions. Schema 2 stores only new maker and taker fills per capture, with a sequence number and prior fill counts. Parity checks both counts and rejects skipped or reordered rows. The default schema 1 keeps cumulative fills for older readers.

Run `python -m hyperghost parity --source source.json --options '{"path":"probe.jsonl"}'`. Inspect the first mismatch. Inactive chain arrivals cannot be exactly replayed on a coin-active tape. The report exposes both heights and withholds a match. Compare recorded L2 and cumulative fills only. A non-serving observation invalidates the session. Poll gaps between captures and unobserved queue changes remain limitations.

### 12: Compare matching engines

The [original seven cases](../src/public_data/matching-v1.json) check single bids, including the 400 ms priority cutoff. The [eleven multi-order cases](../src/public_data/matching-v2.json) check how orders interact. All outcomes are hand-calculated examples of the simulator's rules. Agreement cannot establish how the exchange would handle a real order.

From a checkout, build the current CLI and compare the native engine with the independent Python reader. The reader needs only Python 3.9+ and its standard library.

```sh
cargo build --locked
target/debug/hyperghost matching --vectors > cases.json
target/debug/hyperghost matching --json > native.json
python3 python/tests/test_matching_vectors.py > independent.json
target/debug/hyperghost matching --verify independent.json
```

To test another engine, feed it `cases.json` and write its final order states in the same format as `native.json`. Pass that file to `--verify`. The command compares results against the embedded expectations. It never executes a submitted file. A clean comparison reports `matched: 11` with empty `missing`, `extra` and `mismatches` lists. Differences exit 1 and identify the affected cases. Invalid JSON, a wrong schema or invalid usage exits 2. The native run also exits 1 if its results disagree with the expectations.

| Cases | What to check |
|---|---|
| `ioc-independent`, `ioc-depletion` | Two buys of two lots each see a three-lot ask. With impact off each sees three lots. With impact on the second gets only one. |
| `better-price-first` | The later bid at 101 gets two lots before the earlier bid at 100 gets one. |
| `cancel-before-print`, `cancel-after-print` | Moving cancels after takers changes which bid fills first and whether its cancel misses. |
| `system-cancel-clears-queue`, `blocker-remains` | A print behind both bids can fill them only if the historical order ahead is removed within that block. |
| `cancel-before-gtc`, `cancel-after-gtc` | A cancel arriving alongside a GTC misses the pending order under the usual phase order. The ALO is already resting. |
| `fill-ahead-advances-queue` | A partial fill of the historical order ahead, five lots down to two, moves the bid up to two lots ahead without filling it. |
| `print-through-queue-ahead` | A print at 99 fills the bid at 100 although five historical lots still rest ahead of it there. The trade reached a worse price, so the engine skipped those lots. |

Each entry of `cases` identifies a scenario by `id`. Set `impact` and `cancel_timing` from that entry, replay its `blocks` and compare the final order states with `expected`. With `impact` enabled, orders consume shared liquidity in price and time order. With it disabled, each order sees the original historical flow on its own (`flow="per_order"` in `simulate`, not its default).

Each case starts with an empty book, integer ticks and lots, one block of latency and no fees. Blocks are 1 ms apart starting at 1 ms. In each block apply maker adds, due hypothetical ALOs, due cancels for `before`, due IOC/GTC bids, then historical taker events. The `after` timing moves cancels to the end. The block's `after` actions are decisions for the next block, in array order.

- Historical events use `["add", oid, side, price, size]`, `["fill", oid, side, price, before, after]` and `["system_cancel", oid, side, price]`. The last two are taker-phase events.
- Actions use `["submit", tif, price, size]` for a bid or `["cancel", index]` for a zero-based submission index.
- Results have `schema` equal to 2 and a `results` object keyed by case ID. Each value is an array in submission order. Report `status`, cumulative `filled`, unfilled `remaining` (including canceled or expired lots), historical lots `ahead` (null unless resting) and the boolean `cancel_missed`. Use JSON integers for lots, since `2.0` and `2` compare differently. Duplicate case IDs and duplicate order fields are invalid.

#### Ask orders and replacements

Choose `--suite v3` before the operation to run [14 ask cases](../src/public_data/matching-v3.json). The default remains `--suite v2`. Supply the same suite to the producer and verifier. A schema mismatch exits 2.

```sh
target/debug/hyperghost matching --suite v3 --vectors > asks.json
target/debug/hyperghost matching --suite v3 --json > native-asks.json
python3 python/tests/test_matching_vectors.py --suite v3 > independent-asks.json
target/debug/hyperghost matching --suite v3 --verify independent-asks.json
```

The first eleven cases mirror the bids. Each case has a `side` for submitted orders. Swap historical sides, replace every price with 200 minus that price and give lower asks priority. Sizes and final outcomes stay the same.

The action `["modify", index, price, size]` targets an existing order. Append its replacement to the results in action order, even on failure. At the next block's post-only phase, cancel the original and try to place the new order as post-only.

| Case | What to check |
|---|---|
| `modify-reset` | A same-price replacement joins behind three lots that arrived after the original. |
| `modify-cross` | The replacement would sell at the best bid. It is rejected and the original stays canceled. |
| `modify-filled` | The original already filled. Its cancel misses and the replacement ends as `NotModified`. |

The schema 3 report adds `differences`. For example, an engine that keeps the old queue position would produce this entry.

```json
{"case":"modify-reset","order":1,"field":"ahead","expected":3,"actual":0}
```

Order indices start at zero. A missing or extra order uses `"$order"` as its field. Missing fields or rows omit `actual`, extra ones omit `expected`, and an explicit JSON null stays null. Whole missing or extra cases remain in the summary lists. The Python reader models only these embedded scenarios.

#### Locate the first differing block

A final result can hide a temporary priority or timing error. From a checkout, run these commands with the current binary.

```sh
cargo build --locked --features tools
target/debug/hyperghost matching --suite v3 --trace > native.json
python3 -I -S python/tests/test_matching_vectors.py --suite v3 --trace > independent.json
target/debug/hyperghost matching --suite v3 --verify-trace independent.json
```

Each schema 1 trace has a `source` (`v2`, `v3` or `seed-N`) and a `traces` object keyed by case ID. Each case contains one array of order rows per block, in submission order. Take the snapshot after the block's decisions. A new order is pending and its queue position is null until it arrives. A replacement has its own row.

Verification compares the submitted trace with the native engine. It returns the first differing **one-based block per case**, with zero-based order indices and field differences. `$block` marks a missing or extra block. Exit 0 indicates agreement, 1 indicates a difference and 2 indicates invalid input or a different source. An independent reader is essential here. Comparing the native trace with itself checks only the file format.

#### Run a randomized comparison

```sh
python3 scripts/compare_matching.py target/debug/hyperghost --seed 0 --count 10
```

Each unsigned 64-bit seed produces 64 scenarios. The runner stops on the first failing seed. To reproduce one batch, use its seed in both native commands.

```sh
target/debug/hyperghost matching --seed 42 --vectors > batch.json
python3 -I -S python/tests/test_matching_vectors.py --trace --input batch.json > observed.json
target/debug/hyperghost matching --seed 42 --verify-trace observed.json
```

Schema 4 inputs carry the seed, case IDs, sides, blocks, impact and cancel timing. They contain no expected answers. The generator varies both sides, sizes, prices and timing across seven patterns covering competing IOCs, price and time priority with optional cancels, blocked prints, resting and filled replacements, GTC cancellations and multi-level sweeps. The two engines can still share a mistaken assumption. The generator does not model arbitrary exchange traffic.

To check your engine on real orders instead of written cases, use the [fill test](fill-test.md).

#### Check recorded orders

```sh
target/debug/hyperghost holdout tests/fixtures/node_hip3 xyz:GOLD 4
```

For your own recording, supply a node directory with checkpoints, book diffs, fills and order statuses, then the market and its size decimals. Unlike `forecast`, `holdout` reads only the node directory layout, not an archive from `extract`. The command verifies the replay through its last usable checkpoint. A failed verification exits 2. A completed measurement exits 0 even when predictions disagree.

Scores cover heights up to `window.verified_to`. The `window` fields `blocks`, `paid_taker_blocks` and `adds_tif_guessed` count everything read from the files, including any blocks after the last compared checkpoint, which the replay leaves out. If the data run past that checkpoint, these counts describe more than the scored span. On the GOLD fixture all 10,000 blocks read are verified.

For each eligible resting order, the simulator places a hypothetical replacement at the recorded arrival and hides the order's own prints from that replacement. The rest of the historical flow remains visible. Scoring uses the recorded lifetime, including cancellation timing, and stops at the window end for live orders. Timing is in blocks touching this market. This tests fill reconstruction conditional on that history. It cannot predict future submissions or measure network latency.

The [recorded xyz:GOLD window](../tests/fixtures/node_hip3/README.md) covers 10,000 chain blocks. Of 15,265 distinct added orders, 553 ended in the same block and 372 were otherwise ineligible under the [holdout rules](../src/fidelity.rs). Of the 14,340 scored, 47 traded and the simulator predicted fills for five of those. Three first fills landed in the same active block and two came later. Predicted volume was 10,926 lots against 39,066 recorded. The report splits post-only orders from GTC orders because GTC arrival trades remain in the historical book. All 47 recorded positives here were post-only. The 38 GTC orders had no fills. With impact off, each twin sees the original history independently.

The report keeps `by_tif.alo` and `by_tif.gtc` separate. Use the post-only cohort to avoid the GTC arrival effect. The visibility diagnostic counts post-only orders with a fill and another same-side fill in that block at a worse price or on a later arrival at the same price. Seven orders met this condition. This coincidence cannot establish event ordering or the quantity available to the twin. The simulator never receives the diagnostic as input.

These data cover about twelve minutes. The 14,293 orders with no fill on either side can mask the missed fills in an overall agreement rate.

#### Reconstruct historical fills

Use `--reconstruct` to estimate which post-only orders received historical flow. The original `by_tif` holdout stays unchanged. Start with the recorded trades, then optionally add submitted orders from the node's replica commands.

```sh
cargo build --release --locked
dir=tests/fixtures/node_hip3
target/release/hyperghost holdout "$dir" xyz:GOLD 4 --reconstruct
target/release/hyperghost holdout "$dir" xyz:GOLD 4 --reconstruct \
    --replica "$dir/xyzGOLD_1260580001_1260590000_replica_cmds.jsonl.gz" --asset 110003
```

Use the actual exchange asset ID for the market. Reconstruction requires a matching opening status with an explicit time in force for every resting add. The command reader cannot verify the mapping from an asset ID to a symbol. The two estimates are separate and must never be added together.

| Evidence used on the GOLD fixture | Filled orders recovered out of 47 | False positives | Matched lots out of 39,066 | First fill in the right block |
|---|---:|---:|---:|---:|
| Existing hidden-order replay | 5 | 0 | 10,926 | 3 |
| Submitted orders | 16 | 0 | 30,974 | 14 |
| Observed crossed trades | 47 | 0 | 39,066 | 47 |

These are different historical questions. The last row measures allocation given executed prices and sizes. Its agreement on this short recording does not establish predictive accuracy. The first row uses the simulator's existing placement and lifetime rules. Compare all three over the same 14,302 scored post-only orders.

- `reconstruction.crossed_tape` groups the aggressor leg of each trade by block, phase, side and price, dropping maker identity and the split across makers. Each group consumes only its reported price level. The 87 prints include 66 scheduled TWAP slices.
- `reconstruction.submitted` uses limit price, size and direction from signed IOC, GTC and FrontendMarket orders in recorded bundle order. It ignores responses and walks marketable prices best first. It cannot determine acceptance, enforce account constraints, reconstruct modifies or infer scheduled TWAP slices. Of the 10,000 heights, 4,920 have command records. The report counts skipped actions across all assets, including 819 batch modifications here. The file includes five zero-price, zero-size messages counted separately within the request totals. Absent heights supply no demand. The score still includes orders at those heights.
- Each block starts with the historical book rebuilt through the previous block. Scheduled prints consume that opening queue after any cancels marked as leading events. A user cancel can be scheduled without a distinct status. At each scheduled trade price, the reader tries both applying and deferring those cancels. It skips the block when the recipients or quantities differ. The regular phase applies recorded post-only adds and user cancels before matching, preserving priority insertion. This approximates a single batch and can miss interleaved actions. Same-block maker fills and size reductions never choose a recipient. If the passive changes cannot be applied or a taker-phase add, modify, resize or exchange cancellation can affect a regular trade at a reachable level, the entire block is counted in `abstained_blocks` and contributes no credits. The recorded fills of scored orders in that block still count in `alo` (`lots.recorded`, `recorded_only` and the error), so abstentions bias the comparison toward misses. Both GOLD runs abstain on no block.
- `all_queues` includes seed orders and other ineligible orders. Unassigned lots include unmarketable demand. In `alo`, reconstructed lots are capped at each order's original resting size because historical queues reset between blocks. `capped` reports discarded excess. `matched` sums the smaller of recorded and reconstructed lots for each order. Timing uses chain heights.

The normal node replay still needs the original recording, including maker fills, to validate checkpoints, rebuild prior book states and score the results. The separation applies to allocation within a block. This tool cannot recover missing source files.

## Forecast maker fills

At placement block close, what is the chance a newly resting order will trade in the next 20 chain blocks? Run the experimental backtest from a checkout with verified node checkpoints, diffs and fills. Status files are optional.

This command fits on the recording it scores, and a cancel counts as a miss. For models tested on ten unseen days, with cancels as their own outcome, see [order-outcomes.md](order-outcomes.md).

```sh
cargo build --locked --release --bin hyperghost
target/release/hyperghost forecast tests/fixtures/node SOL 2 --outcomes
target/release/hyperghost forecast tests/fixtures/node_hip3 xyz:GOLD 4 --rows
```

A partial fill counts. A cancel without a fill counts as a miss. A placement-block fill does not count, though any surviving quantity enters the cohort. The forecast includes all time-in-force types. This measures the recorded cancellation policy along with market activity. It cannot tell you what would have happened if a cancelled order had stayed open.

Use `--outcomes` to distinguish orders that leave quickly from orders that remain unfilled. You can combine it with `--rows`. The `outcomes` object describes the same complete test orders as the scores. It includes all orders (`all`), those with zero lots ahead at placement close (`front`), and those with positive lots ahead (`behind`). Front refers to an order's own price level, which can be away from the best quote.

Each group's `curve` covers delays of 1 through 20 block heights, including heights with no events. At each delay, `at_risk` counts orders with neither event before that height. The three counts through the end of that height sum to `orders`.

- `filled` counts a first subsequent matched fill, including a partial fill followed by removal.
- `removed` counts a removal before any such fill. A removal alone does not establish the reason. An unmatched resize does not end observation.
- `neither` counts orders with neither event yet.

The first event in replay order wins. The cumulative `fill_rate` and `removal_rate` divide by the original group size and are null for an empty group. They describe recorded outcomes. The model still predicts only the 20-height fill label. To gauge how concentrated the evidence is, compare `outcomes.clusters.positive` (at least one positive order) with `populated` (at least one order) and `eligible` (all 100-height placement intervals starting at the first test height, including a partial final interval). These counts leave the protocol thresholds unchanged.

The [evaluation protocol](fill-forecast-plan.md) fixes the split, controls and evidence threshold. The first 70% of verified heights train the models. The last 20 heights of each period cannot supply complete outcomes within that period, so the report counts their decisions separately as `purged` and `incomplete`. The forecast includes placement-block activity. The trailing volume feature starts at the first recorded block. Both logistic fits clip training-standardized inputs at six standard deviations, penalize slopes by half their squared norm and add a half-positive and half-negative at the training mean. The constant uses the same half counts. The shuffled control permutes training labels only.

Use `--rows` to inspect each test height, queue and full probabilities, and realized outcome in height then order ID order. Identifiers are omitted. Lower log loss and Brier scores are better. Average precision measures ranking, with ties grouped and null for no positives. Positive `queue_minus_full_log_loss` favors the full model. The interval resamples test blocks with both fits held fixed. It omits uncertainty from fitting on a different training window. Interval endpoints are null below ten populated clusters or if any bootstrap draw contains no orders.

| Market | Test fills / orders | Constant log loss | Shuffled | Queue | Full | Paired reduction (95% interval) |
|---|---:|---:|---:|---:|---:|---:|
| SOL | 94 / 37,735 | 0.017757 | 0.017573 | 0.016336 | 0.013747 | 0.002589 (0.001389 to 0.003709) |
| xyz:GOLD | 1 / 3,952 | 0.002599 | 0.002905 | 0.002139 | 0.001706 | 0.000433 (−0.000152 to 0.001495) |

The JSON field `evidence.meets_protocol` requires at least 100 test positives, lower log loss than both controls and a positive lower interval bound against queue alone. Neither window met the 100-positive threshold. On SOL, average precision rose from 0.00770 to 0.04903, but Brier score worsened from 0.002479 to 0.002551. The full model predicted 0.446% fills on average against 0.249% observed. Treat these probabilities as experimental. Check calibration on longer independent recordings before relying on them. The simulator and historical reconstruction are unchanged.

### Check calibration

The same command also accepts a verified archive from `extract` with a nested `checkpoints` directory. It reports two experimental comparisons alongside the unchanged `full` predictions. See the [calibration protocol](fill-calibration-plan.md) for the formulas, split and thresholds.

* `calibrated` uses a fixed correction learned from earlier forecasts within training. `calibration.fit` lists each expanding training window and its subsequent scoring cohort. With fewer than 30 positives or 30 negatives in those cohorts, `fitted` is false and probabilities equal `full` exactly. The fixed map has its own `calibration.meets_protocol` gate.
* `online.score` uses prior test outcomes only once their entire 20-block horizon ended before the current block. It adjusts raw odds as observed and expected fills accumulate. This requires feedback during evaluation. Compare with `online.expanding_rate`, which uses the same delayed outcomes without individual order features. The online result is exploratory and never changes either gate.
* With `--rows`, each decision includes `full`, `calibrated` and `online`. Reliability tables show observed and predicted rates per nonempty bin. Positive `mean_bias` means overprediction. `ece` averages absolute bin gaps weighted by order count. Positive paired reductions favor the correction. The intervals condition on the predictions observed in this recording.

### Calibration results

The public SOL comparison motivated the online method. Its fixed correction **increased** mean overprediction. GOLD had only one test fill and used the fixed fallback. The later window covers 40,000 disjoint heights on the same day as SOL. The local recording is outside this repository. Each market was trained separately. No parameter was selected using the later results.

| Window | Test fills / orders | Method | Mean bias (pp) | Binned error (pp) | Brier | Log loss |
|---|---:|---|---:|---:|---:|---:|
| Bundled SOL | 94 / 37735 | Raw | +0.1965 | 0.2194 | 0.0025511 | 0.0137475 |
| Bundled SOL | 94 / 37735 | Fixed | +0.2884 | 0.2884 | 0.0025353 | 0.0142646 |
| Bundled SOL | 94 / 37735 | Online | +0.0539 | 0.1438 | 0.0024748 | 0.0133292 |
| Bundled xyz:GOLD | 1 / 3952 | Raw | +0.0519 | 0.0519 | 0.0002528 | 0.0017055 |
| Bundled xyz:GOLD | 1 / 3952 | Fixed | +0.0519 | 0.0519 | 0.0002528 | 0.0017055 |
| Bundled xyz:GOLD | 1 / 3952 | Online | +0.0473 | 0.0473 | 0.0002523 | 0.0016750 |
| Later SOL | 170 / 113935 | Raw | +0.0284 | 0.0496 | 0.0014628 | 0.0087673 |
| Later SOL | 170 / 113935 | Fixed | +0.0442 | 0.0446 | 0.0014632 | 0.0087987 |
| Later SOL | 170 / 113935 | Online | +0.0050 | 0.0395 | 0.0014633 | 0.0087758 |
| Later ETH | 651 / 155114 | Raw | -0.1361 | 0.1369 | 0.0039403 | 0.0200720 |
| Later ETH | 651 / 155114 | Fixed | -0.0659 | 0.1064 | 0.0039412 | 0.0198563 |
| Later ETH | 651 / 155114 | Online | -0.0517 | 0.0846 | 0.0039377 | 0.0198762 |
| Later BTC | 2061 / 375995 | Raw | +0.0229 | 0.1729 | 0.0049298 | 0.0252609 |
| Later BTC | 2061 / 375995 | Fixed | +0.1915 | 0.2907 | 0.0049387 | 0.0255567 |
| Later BTC | 2061 / 375995 | Online | -0.0466 | 0.1449 | 0.0049452 | 0.0252963 |

Bias and binned error are in percentage points. The later SOL, ETH and BTC rows were rerun on 2026-12-25 after the node reader's class fix of 2026-12-24 and every figure is unchanged ([corrections](corrections.md)). On the later SOL, ETH and BTC recording, the online method lowered binned error for each market. Only ETH improved on both Brier and log loss. BTC switched from overprediction to a larger average underprediction. No fixed fit cleared the calibration gate, and none of the three later online log-loss intervals excluded zero. Retain the raw results for comparison. These experiments leave cross-day performance unresolved.

## Review and release gates

Run `cargo test --locked`, `cargo test --locked --features tools --lib --test execution_cli`, `cargo clippy --all-targets -- -D warnings`, `cargo clippy --features tools --all-targets -- -D warnings`, `cargo clippy -p hyperghost-py -- -D warnings` and `python -m pytest -q python/tests`. Only the `tools` build compiles and tests `review` and `benchmark`. The tests cover the numerical examples, digest corruption, cohort accounting, sign reversal at equal recall, censorship, paid priority, journal gaps and individual CLI reports.

Remaining release work includes a verified full-hour extract run, richer source metadata and dashboard regeneration, client-ID and modify-chain clips, calibrated cancel intervals, sweep-conditioned recovery distributions, extreme partial allocation bounds, independent validation of actual payers, session-aware cross-market reports and production shadow captures. Exchange conformance would require independent observations of actual matching outcomes.
