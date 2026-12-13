# What cancels-before-takers is worth to a resting maker

Hyperliquid sorts the actions in each batch: actions that place no GTC or IOC order (including ALO) first, then cancels, then GTC and IOC orders (DESIGN.md S2). So a maker's cancel that lands in the same batch as a taker runs first. This study asks what that ordering is worth to makers, using the Oxford L4 data (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; data doi:10.5281/zenodo.18184441, CC BY 4.0).

The rule studied is "cancels before takers", not "cancels first": ALO placements run before cancels, and that part is held fixed (DESIGN.md D6).

## Headline

One hour of BTC (2025-12-01 00:00:00 to 00:59:50 UTC, 5.0 M book events, mid 90,325.5 to 86,990.0):

- 1,973,384 user cancels (82.7% of all cancels of live orders) shared a batch with takers.
- If every cancel had instead run after its batch's takers, 7,933 of those orders would have been filled for **1,293 BTC ($114.5 M), 13.4% of the 9,672 BTC traded in the hour**.
- Marked to the mid 1 s later, those avoided fills average **-0.07 bps** (side-balanced), against **+1.16 bps** for the maker fills that did happen. The rule spares makers fills that are about **1.2 bps worse than their average fill** at 1 s, roughly $14 k per hour on this sample.
- At 10 s and 60 s the avoided fills are still worse than average fills (+0.59 vs +1.52 bps, +1.20 vs +2.13 bps) but no longer lose money against the mid. In absolute terms the rule saved makers $837 at the 1 s horizon in this hour. Fees and rebates are excluded.

Read: the rule matters for a small share of cancels (under 1%), and for those it filters out the more toxic fills. It is not a large transfer to makers on this hour. One hour of one coin is a small sample; see caveats.

## Method

1. **Verified replay only.** The run reconciles the hour first (book invariants and cross-stream checks at every `ts` group, DESIGN.md section 6) and refuses to continue on any violation.
2. **The queue model is checked against ground truth.** For every historical order that traded, a virtual twin takes its exact queue position and size; the twin must fill exactly as much as the order did by the end of every `ts` group. On the hour: 75,748 orders, 100,971 trades, 0 mismatches, 0 anomalies (`sim::validate_queue_model`). 1,137 orders are left out because they were resized (reduce-only clips) or skipped by the matching engine (margin, self-trade, reduce-only cancels), which a hypothetical order in their place would not be.
3. **Counterfactual per cancel.** At each user cancel (statuses `canceled` and `scheduledCancel`) of an order with size left, a twin takes the order's queue position and size. In the counterfactual the cancel loses its priority, so the twin stays on the book during the batch's taker phase and collects the fills the order would have received: trades on orders behind it once the queue ahead is gone, and trades that print through its price.
4. **Arrival order is unknown,** so three arms bound it:
   - *cancel after all takers*: each cancel runs after every taker in its batch, one cancel at a time (upper bound for a single maker);
   - *cancel at random taker position*: each cancel runs at a uniformly drawn point among the batch's taker events (a fixed hash of the oid, so runs are reproducible);
   - *joint*: every cancel in the batch runs after the takers at once, and each trade is shared among the twins in price-time priority (better price, then lower oid), so the total cannot exceed what was traded. This is the headline arm.
5. **Markouts.** Each fill is marked to the mid at the end of its batch and 1, 10 and 60 s later. Maker profit is `size * (mid - px)` for a bid and `size * (px - mid)` for an ask. The mid fell 3.7% during the hour, which favors ask fills over bid fills, so the tables also give a side-balanced figure: the average of the bid and ask bps, which removes drift to first order.
6. **Baseline.** The same markouts on every trade that did happen.

## Results, one hour

| arm | orders filled | fills | size (BTC) | notional ($) | batch end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| cancel after all takers | 18,036 | 62,807 | 3,031.0 | 268,625,500 | +0.38 | -0.20 | +0.94 | +1.52 |
| cancel at random taker position | 11,327 | 36,127 | 1,765.4 | 156,407,723 | +0.20 | -0.19 | +0.52 | +1.59 |
| joint, all cancels after all takers | 7,933 | 22,741 | 1,293.2 | 114,522,525 | +0.24 | -0.07 | +0.59 | +1.20 |
| fills that happened (baseline) | 75,835 | 101,114 | 9,672.3 | 856,685,072 | +0.33 | +1.16 | +1.52 | +2.13 |

Markouts are side-balanced bps. Profit against the mid in dollars, joint arm: +$2,758, -$837, +$6,652, +$12,717 at the four horizons; baseline: +$26,633, +$107,287, +$136,700, +$100,005.

The single-cancel arms sum effects that overlap (two canceled orders at one level both claim the same sweep), so their sizes are not additive across makers; they describe what the rule is worth to one maker holding everyone else fixed. Per exposed cancel in the after-all arm the avoided fill is 0.17 BTC on average.

## Results, committed fixture (180 s, reproducible in CI)

`cargo run --release --example cancel_first -- tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz BTC`

| arm | orders filled | fills | size (BTC) | batch end | 1 s | 10 s | 60 s |
|---|---:|---:|---:|---:|---:|---:|---:|
| cancel after all takers | 386 | 2,227 | 118.34 | +0.32 | +0.10 | +1.47 | +3.09 |
| cancel at random taker position | 220 | 1,136 | 45.53 | +0.07 | -0.25 | +0.96 | +2.15 |
| joint | 184 | 518 | 20.54 | +0.24 | -0.03 | +0.91 | +2.36 |
| baseline | 2,245 | 3,253 | 255.54 | +0.20 | -0.63 | +2.47 | +2.37 |

Three minutes is too short to read anything into the markouts; the fixture run exists to test the code (`tests/study_fixture.rs`).

## Caveats

- **Behavior is held fixed.** Makers on Hyperliquid quote and cancel knowing that cancels run before takers. Without the rule they would quote wider, smaller or less often. The study measures the rule's value to the flow that exists under it, not the equilibrium without it.
- **Small sample.** One hour, one coin, one day, in a falling market. The side-balanced markout removes drift to first order only.
- **The batch is inferred.** Oxford data has no block numbers. Batches are runs of events within one `ts` whose sort categories do not decrease (DESIGN.md D3). If the true sort unit is larger, more cancels race takers than counted here.
- **No market impact.** Twins take fills from historical orders behind them; the takers' sizes and prices do not change.
- **Each single-cancel arm evaluates one cancel at a time.** Other cancels keep their priority. The joint arm relaxes this, with oid order as the queue order between twins at one price.
- **Twins live until the end of their batch.** Size owed to a twin by a matching-engine skip whose cancel arrives in a later batch is dropped, which understates exposure slightly.
- **Resting orders the data never touches are invisible** (DESIGN.md section 5). They can sit ahead of a twin at its price; on a one-hour window the effect is small but not zero.
- **Fees and rebates are excluded.** Markouts are against the mid.

## Reproduce the hour

The hour is not committed (88 MB). Extract it from Zenodo with the fixture script (streams, writes under 2 GB):

```text
python3 -I scripts/extract_oxford_fixture.py --seconds 3590 --out data/oxford_1h
cargo run --release --example cancel_first -- \
    data/oxford_1h/btc_20251201_00_book_diffs.jsonl.gz \
    data/oxford_1h/btc_20251201_00_order_statuses.bin.gz BTC
```

Expected SHA-256 of the extracted files: diffs `84b5ed7c3fa910396b4905ce3eebfe51a2b897c53e044e9ab59d24f9494a2b71`, statuses `ea3d93f875cd09dbe336e4d8296f96580379e53145b43507013fcc08251826fc`. The window is 3,590 s, not 3,600, because the statuses member for hour 00 ends before the first status plus one hour.

Code: `src/study.rs` (study), `src/sim.rs` (queue model and validation), `examples/cancel_first.rs` (this report).
