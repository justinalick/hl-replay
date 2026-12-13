# What Hyperliquid's cancels-before-takers rule keeps from trading

Hyperliquid sorts the actions of each block: actions that place no GTC or IOC order (post-only orders among them) first, then cancels, then GTC and IOC orders (DESIGN.md S2). A maker's cancel that lands in the same block as a taker therefore runs first. This study measures what that ordering keeps from trading, on the Oxford L4 data (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; data doi:10.5281/zenodo.18184441, CC BY 4.0).

The comparison is **takers before cancels**: every cancel runs after the takers it ran ahead of. That is the opposite extreme, and it is the only counterfactual this data supports. The order in which actions reached the chain is not in the data, so "what would have happened without the rule" cannot be computed from it (DESIGN.md D6). In arrival order some of these cancels would still have run first, so for the takers that printed, the figures below are a ceiling on what the rule kept from trading.

## Headline

Two hours of BTC, 2025-12-01 00:00 to 02:00 UTC, reported separately. Square brackets are 95% intervals (see Method, step 7).

| | 00:00 hour | 01:00 hour |
|---|---:|---:|
| Mid at the start and the end | 90,325.5 to 86,990.0 | 86,958.5 to 87,151.5 |
| Traded size | 9,672 BTC | 3,125 BTC |
| Size that takers before cancels would add | 1,296 BTC | 430 BTC |
| **As a share of traded size** | **13.40% [11.5%, 15.3%]** | **13.75% [9.6%, 17.9%]** |
| Markout of those fills 1 s later, bps | -0.07 [-0.89, +0.74] | -0.51 [-0.95, -0.08] |
| Markout of the fills that happened, 1 s, bps | +1.10 [+0.37, +1.83] | +0.01 [-0.22, +0.24] |
| Difference at 1 s, bps | -1.17 [-2.59, +0.25] | -0.53 [-1.00, -0.05] |

What the two hours support:

- **The volume share replicates.** In both hours, takers before cancels would have added between 13% and 14% to the traded size, all of it against quotes that were being pulled. No single minute moves either figure by more than 0.6 points.
- **Those fills are close to break-even for the maker.** At the end of their block they are slightly ahead of the mid (+0.23 and +0.14 bps). One second later they are at -0.07 and -0.51 bps. At 10 s and 60 s both intervals span zero. In dollars, at 1 s, they lose $843 in the first hour and $2,047 in the second, before fees and rebates.
- **They are worse than the fills makers did get, but two hours do not prove it.** The difference is negative at all four horizons in both hours, and leaving out any one minute does not change its sign. Its interval excludes zero only in the 01:00 hour, at 1 s and 10 s.
- **The first hour's markouts hang on one minute.** The fifth minute of the 00:00 hour carries 43% of that hour's 1 s profit on the fills that happened. See "One minute" below.

Version 0.1.1 of this document led with "about 1.2 bps worse than average, roughly $14 k per hour". That figure priced the prevented fills against an average fill, on one hour, with no interval. It is withdrawn.

## Method

1. **Verified replay only.** Each hour is reconciled first: 28 named checks tie the book diffs, the order statuses and the trade file to each other at every block (DESIGN.md section 6), and the run stops on any violation.
2. **The queue model is checked against what happened.** For every historical order that traded, a virtual twin takes its exact queue position and size, and must fill exactly as much as the order did by the end of every block. 00:00 hour: 75,748 orders, 100,971 trades, 0 mismatches. 01:00 hour: 30,992 orders, 40,717 trades, 0 mismatches (`sim::validate_queue_model`). 1,137 and 280 orders are left out because they were resized or skipped by the matching engine, which a hypothetical order in their place would not be.
3. **Which cancels count.** User cancels of orders with size left: 2,365,859 and 1,893,248. Of those, 1,955,058 (82.6%) and 1,266,189 (66.9%) had a taker event after them in their batch. Not counted: the cancel half of a modify (it runs with the order that replaces it), scheduled cancels (the exchange runs them at the head of the block), and cancels by the matching engine.
4. **The twin.** At each counted cancel a virtual twin takes the order's queue position and size and stays on the book through the taker phase of that batch. It collects what the order would have received: trades on orders behind it once the queue ahead is gone, trades that print through its price, and the size of a taker order that came to rest through its price. A batch is a run of one block in which the sort classes do not go back; 98.9% and 99.5% of blocks are a single batch.
5. **Three arms.**
   - *After all takers*: each cancel runs after every taker in its batch, one cancel at a time, the others left where they were. This is the exposure of one maker.
   - *Random position*: each cancel runs at a uniformly drawn point among its batch's taker events (a fixed hash of the order id, so runs repeat). A proxy for arrival order, also one cancel at a time.
   - *Joint*: every cancel in the batch moves at once and each trade is shared among the twins in price-time priority, so the total cannot exceed what traded. Every headline number is this arm's.
6. **Markouts.** Each fill is marked to the mid after its block, and to the mid after the first block at or past 1, 10 and 60 s later. Maker profit is `size * (mid - px)` for a bid and `size * (px - mid)` for an ask. The mid fell 3.7% during the first hour, which favors ask fills over bid fills, so every bps figure here is side-balanced: the average of the bid figure and the ask figure, which removes drift to first order. The same markouts on every trade that happened are the comparison.
7. **Intervals.** Fills close in time share a price path, so they are not independent. Each hour is cut into 12 spans of 5 minutes. Every statistic is computed 12 more times with one span left out, the spread of those values gives a standard error (a delete-one jackknife), and the interval is the estimate plus and minus 2.201 standard errors (Student's t, 11 degrees of freedom). `Report::jackknife` in `src/study.rs` does this, and `Report::minutes` holds the sums by minute for anyone who wants another method.

Twelve spans is few. The interval is rough, it assumes the spans are alike, and it cannot account for an event the hour did not contain. The tables below show how it moves with the span length and how far one minute moves each number.

## Results, 00:00 hour

5,008,093 book events in 37,577 blocks, 2025-12-01 00:00:00 to 00:59:50 UTC.

| arm | orders filled | fills | size (BTC) | notional ($) | block end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| cancel after all takers | 17,719 | 61,971 | 3,027.85 | 268,349,282 | +0.35 | -0.23 | +0.85 | +1.34 |
| cancel at random taker position | 11,291 | 36,320 | 1,793.52 | 158,909,754 | +0.18 | -0.23 | +0.52 | +1.43 |
| joint | 7,778 | 22,320 | 1,296.47 | 114,818,507 | +0.23 | -0.07 | +0.54 | +1.08 |
| fills that happened | 75,835 | 101,114 | 9,672.26 | 856,685,072 | +0.33 | +1.10 | +1.52 | +2.14 |

Markouts are side-balanced bps. Profit against the mid in dollars at the four horizons, joint arm: +$2,630, -$843, +$5,920, +$9,388. Fills that happened: +$26,091, +$101,597, +$136,422, +$100,898.

| side-balanced markout, bps | joint arm | fills that happened | joint minus happened |
|---|---:|---:|---:|
| block end | +0.23 [+0.09, +0.36] | +0.33 [-0.14, +0.80] | -0.10 [-0.50, +0.30] |
| 1 s | -0.07 [-0.89, +0.74] | +1.10 [+0.37, +1.83] | -1.17 [-2.59, +0.25] |
| 10 s | +0.54 [-0.74, +1.82] | +1.52 [-1.66, +4.70] | -0.98 [-3.31, +1.34] |
| 60 s | +1.08 [-1.82, +3.98] | +2.14 [+0.39, +3.89] | -1.06 [-3.27, +1.14] |

The same intervals with other span lengths:

| spans | share | joint minus happened, block end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|---:|
| 60 of 1 min | 13.40% [11.72%, 15.09%] | -0.10 [-0.45, +0.25] | -1.17 [-2.56, +0.21] | -0.98 [-2.94, +0.97] | -1.06 [-3.32, +1.19] |
| 12 of 5 min | 13.40% [11.48%, 15.33%] | -0.10 [-0.50, +0.30] | -1.17 [-2.59, +0.25] | -0.98 [-3.31, +1.34] | -1.06 [-3.27, +1.14] |
| 6 of 10 min | 13.40% [10.76%, 16.05%] | -0.10 [-0.39, +0.19] | -1.17 [-2.73, +0.39] | -0.98 [-3.32, +1.36] | -1.06 [-4.33, +2.20] |

The lowest and the highest value of each number with one minute left out. The share runs from 13.10% to 13.80%.

| one minute left out, bps | joint arm | fills that happened | joint minus happened |
|---|---:|---:|---:|
| block end | +0.20 to +0.24 | +0.27 to +0.49 | -0.26 to -0.04 |
| 1 s | -0.23 to +0.22 | +0.73 to +1.14 | -1.32 to -0.50 |
| 10 s | +0.10 to +0.72 | +0.16 to +1.69 | -1.17 to -0.07 |
| 60 s | +0.50 to +1.55 | +1.10 to +3.14 | -1.58 to -0.61 |

Ten minutes at a time. The four figures in the last two columns are the side-balanced bps at the end of the block and 1, 10 and 60 s later.

| minutes | traded (BTC) | joint arm (BTC) | share | joint arm | fills that happened |
|---|---:|---:|---:|---:|---:|
| 0 to 10 | 2,892.29 | 339.42 | 11.74% | +0.29 / -0.50 / +2.36 / +0.94 | +0.30 / +1.89 / +4.39 / +1.55 |
| 10 to 20 | 1,802.12 | 303.26 | 16.83% | +0.27 / +0.33 / +0.90 / +5.01 | +0.51 / +0.73 / +0.07 / +3.49 |
| 20 to 30 | 1,220.12 | 154.73 | 12.68% | +0.05 / -0.21 / -0.49 / +0.47 | +0.13 / +0.34 / -0.57 / +0.54 |
| 30 to 40 | 1,732.02 | 210.41 | 12.15% | +0.19 / -0.24 / +0.36 / -0.94 | +0.57 / +0.86 / +1.00 / +4.51 |
| 40 to 50 | 1,192.27 | 154.80 | 12.98% | +0.25 / +0.33 / -1.74 / -1.92 | +0.35 / +0.52 / -1.41 / +1.03 |
| 50 to 60 | 833.44 | 133.86 | 16.06% | +0.08 / +0.13 / -0.14 / +5.74 | +0.17 / +0.63 / +0.90 / +5.65 |

### One minute

The fifth minute of this hour (four to five minutes after the first event) traded 891 BTC, 9% of the hour. Its bid fills earned $43,032 against the mid 1 s later and its ask fills $222, which is 43% of the $101,597 that all fills of the hour earned at that horizon. Without that minute the fills that happened mark at +0.73 bps at 1 s (+1.10 with it) and at +0.16 bps at 10 s (+1.52 with it), and the joint arm at +0.22 bps at 1 s (-0.07 with it). The gap between the two stays negative, at -0.50 bps at 1 s.

The intervals above do not capture this. An interval describes how much the estimate would move between hours like this one, and an hour's worth of 5-minute spans says little about how often a minute like that comes along. Read the first hour's markouts as one draw, and the share as the result.

## Results, 01:00 hour

3,915,424 book events in 37,942 blocks, 2025-12-01 01:00:00 to 01:59:50 UTC.

| arm | orders filled | fills | size (BTC) | notional ($) | block end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| cancel after all takers | 5,960 | 17,068 | 819.17 | 71,539,660 | +0.19 | -0.59 | -0.10 | +0.06 |
| cancel at random taker position | 3,843 | 11,163 | 525.97 | 45,936,367 | +0.06 | -0.75 | -0.23 | -0.36 |
| joint | 2,780 | 7,322 | 429.83 | 37,538,092 | +0.14 | -0.51 | -0.54 | -0.57 |
| fills that happened | 31,012 | 40,820 | 3,125.03 | 272,971,353 | +0.36 | +0.01 | +0.90 | +1.30 |

Profit against the mid in dollars, joint arm: +$471, -$2,047, -$2,421, -$4,704. Fills that happened: +$10,321, +$257, +$23,285, +$30,298.

| side-balanced markout, bps | joint arm | fills that happened | joint minus happened |
|---|---:|---:|---:|
| block end | +0.14 [-0.02, +0.29] | +0.36 [+0.12, +0.61] | -0.23 [-0.47, +0.02] |
| 1 s | -0.51 [-0.95, -0.08] | +0.01 [-0.22, +0.24] | -0.53 [-1.00, -0.05] |
| 10 s | -0.54 [-1.45, +0.38] | +0.90 [-0.30, +2.11] | -1.44 [-2.32, -0.56] |
| 60 s | -0.57 [-3.53, +2.39] | +1.30 [-0.45, +3.05] | -1.87 [-4.20, +0.45] |

| spans | share | joint minus happened, block end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|---:|
| 60 of 1 min | 13.75% [11.16%, 16.35%] | -0.23 [-0.48, +0.03] | -0.53 [-0.89, -0.16] | -1.44 [-2.44, -0.44] | -1.87 [-3.73, -0.02] |
| 12 of 5 min | 13.75% [9.63%, 17.87%] | -0.23 [-0.47, +0.02] | -0.53 [-1.00, -0.05] | -1.44 [-2.32, -0.56] | -1.87 [-4.20, +0.45] |
| 6 of 10 min | 13.75% [7.44%, 20.07%] | -0.23 [-0.64, +0.18] | -0.53 [-1.29, +0.23] | -1.44 [-2.53, -0.35] | -1.87 [-5.42, +1.68] |

With one minute left out the share runs from 13.30% to 14.27%.

| one minute left out, bps | joint arm | fills that happened | joint minus happened |
|---|---:|---:|---:|
| block end | +0.09 to +0.19 | +0.30 to +0.37 | -0.26 to -0.14 |
| 1 s | -0.56 to -0.40 | -0.02 to +0.09 | -0.60 to -0.40 |
| 10 s | -0.72 to -0.21 | +0.60 to +1.25 | -1.61 to -1.15 |
| 60 s | -1.21 to +0.60 | +0.91 to +2.04 | -2.24 to -1.25 |

| minutes | traded (BTC) | joint arm (BTC) | share | joint arm | fills that happened |
|---|---:|---:|---:|---:|---:|
| 0 to 10 | 1,320.88 | 227.66 | 17.24% | +0.09 / -0.79 / -0.89 / -1.46 | +0.53 / +0.04 / +0.80 / +1.25 |
| 10 to 20 | 697.41 | 99.35 | 14.25% | +0.16 / -0.04 / -0.17 / +1.75 | +0.27 / +0.24 / +0.42 / -0.87 |
| 20 to 30 | 268.26 | 27.40 | 10.22% | -0.07 / -0.26 / -0.57 / -0.44 | +0.06 / +0.01 / +0.53 / +2.79 |
| 30 to 40 | 409.41 | 41.36 | 10.10% | +0.37 / -0.35 / +0.14 / +2.73 | +0.25 / +0.22 / +0.26 / +4.78 |
| 40 to 50 | 158.12 | 14.82 | 9.37% | +0.20 / -0.52 / -0.60 / -3.98 | +0.15 / -0.08 / +0.19 / +1.72 |
| 50 to 60 | 270.95 | 19.23 | 7.10% | +0.33 / -0.43 / +0.29 / +1.08 | +0.20 / -0.51 / +2.57 / +1.58 |

The share falls through this hour, from 17% to 7%, as trading thins. That drift is why its interval is wider than the first hour's.

## Reading the arms

The two single-cancel arms count effects that overlap: two canceled orders at one level both claim the same sweep. Their sizes do not add up across makers. They describe what the rule is worth to one maker with everyone else held fixed. Fewer than 1 in 100 of the cancels that shared a batch with takers would have been filled at all (17,719 and 5,960 orders).

## Results, committed fixture (180 s, runs in CI)

```text
cargo run --release --example cancel_first -- \
    tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz \
    tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz \
    tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz BTC
```

| arm | orders filled | fills | size (BTC) | block end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|---:|---:|---:|
| cancel after all takers | 388 | 2,151 | 117.86 | +0.31 | +0.09 | +1.47 | +3.10 |
| cancel at random taker position | 221 | 1,129 | 45.46 | +0.07 | -0.26 | +0.97 | +2.15 |
| joint | 181 | 503 | 20.40 | +0.24 | -0.04 | +0.90 | +2.37 |
| fills that happened | 2,245 | 3,253 | 255.54 | +0.19 | -0.56 | +2.46 | +2.37 |

Three minutes say nothing about markouts: the joint arm's share of the traded size is 25.5%, 8.0% and 1.7% in the three. The fixture run exists to test the code, and `tests/study_fixture.rs` pins every number of this table.

## Caveats

- **Takers that found nothing are missing.** Taker flow is fixed to the trades that printed, plus taker orders that came to rest. An IOC order that found nothing to trade with left no trade, and some of those missed because the quote had just been canceled. Against a twin they would have filled. A rough estimate from the audit of 0.1.1 puts that at about 220 BTC in the 00:00 hour, a sixth on top of the joint arm, marking near -2.7 bps at 1 s (issue 9). It is not modeled, so on this count the study understates both the share and how bad the added fills are.
- **Behavior is held fixed.** Makers on Hyperliquid quote and cancel knowing that cancels run first. Without the rule they would quote wider, smaller or less often. The study measures the flow that exists under the rule, not the market without it.
- **Small sample.** Two hours, one coin, one day. The intervals cover sampling noise inside an hour like these two and nothing else.
- **No market impact.** Twins take fills in front of historical orders. The takers' sizes and prices do not change, and nothing reacts to the changed fills.
- **Twins live to the end of their batch.** In the 1.1% and 0.5% of blocks with more than one batch, a taker in a later batch of the same block does not reach them. This understates exposure slightly.
- **Each single-cancel arm moves one cancel at a time.** The joint arm relaxes this, with order id as the queue order between twins at one price.
- **Resting orders the data never touches are invisible** (DESIGN.md section 5). They can sit ahead of a twin at its price.
- **Fees and rebates are excluded.** Markouts are against the mid.

## Reproduce the two hours

The hours are not committed (89 MB and 68 MB). The fixture script extracts them from Zenodo (it streams the archive members and writes under 2 GB):

```text
python3 -I scripts/extract_oxford_fixture.py --seconds 3590 --out data/oxford_h0
python3 -I scripts/extract_oxford_fixture.py --hour 1 --seconds 3590 --out data/oxford_h1
cargo run --release --example cancel_first -- \
    data/oxford_h0/btc_20251201_00_book_diffs.jsonl.gz \
    data/oxford_h0/btc_20251201_00_order_statuses.bin.gz \
    data/oxford_h0/btc_20251201_00_trades.jsonl.gz BTC
```

The window is 3,590 s, not 3,600, because the statuses member of an hour ends before its first status plus one hour.

SHA-256 of the extracted files:

| file | SHA-256 |
|---|---|
| `btc_20251201_00_book_diffs.jsonl.gz` | `84b5ed7c3fa910396b4905ce3eebfe51a2b897c53e044e9ab59d24f9494a2b71` |
| `btc_20251201_00_order_statuses.bin.gz` | `ea3d93f875cd09dbe336e4d8296f96580379e53145b43507013fcc08251826fc` |
| `btc_20251201_00_trades.jsonl.gz` | `5041276b160f985eb5e380ca828f9e9dadb2035c50762969355e8590d89c0555` |
| `btc_20251201_01_book_diffs.jsonl.gz` | `39d24b744d33e99db23021e157b27c27bd12b39d32604759f4fa5ac289176d61` |
| `btc_20251201_01_order_statuses.bin.gz` | `1a3e69c0e2eff9cd2a548f6e0f6b5ee40fd66800e827d8e374639f22926bae75` |
| `btc_20251201_01_trades.jsonl.gz` | `6cf20485d5802e0bbf3e0bf4aa00fc2311816c3349a9f45583f2bc14925081a4` |

Code: `src/study.rs` (study and intervals), `src/sim.rs` (queue model and its check), `examples/cancel_first.rs` (prints every table above).
