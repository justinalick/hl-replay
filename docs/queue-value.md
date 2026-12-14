# What a place in Hyperliquid's queue is worth

An order resting at the best price fills when takers reach it, and that depends on how much size is ahead of it. This study measures, on Hyperliquid's book, how an order's chance of a fill and the value of holding it depend on its place in the queue. It uses the Oxford L4 data (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; data doi:10.5281/zenodo.18184441, CC BY 4.0).

The theory is Moallemi and Yuan, "A Model for Queue Position Valuation in a Limit Order Book" (Columbia Business School Research Paper 17-70, 2017, doi:10.2139/ssrn.2996221): an order near the front is worth more than one at the back, because it gets more fills and the fills it gets are less adversely selected. This study measures that here. It makes no claim to be the first to do so; no source on that has been checked.

The analysis was fixed in advance in [queue-value-plan.md](queue-value-plan.md), committed before any hour was run. Where this report departs from that plan, it says so under "Deviations from the plan". Every number below comes from [queue-value-results.md](queue-value-results.md) and [queue-value-results.json](queue-value-results.json), which `scripts/queue_value.py` writes from the committed per-hour sums.

## Headline

The same 681 coin-hours as the cancel-first study (BTC, ETH, SOL; 10 days of December 2025), every one reconciled and its queue model checked. Every 10 s of each hour, a one-lot twin is placed in front of each order resting at the best bid and ask, and one more at the back of the level, the place a new order gets. Twins are held, never canceled, to 1, 10 and 60 s.

**D** is the side-balanced value of the front place minus the back place, in bps of price per place held, against the mid at the horizon, before fees. Square brackets are 95% intervals; p-values are Holm-adjusted over the nine coin-horizon tests.

| | 1 s | 10 s | 60 s |
|---|---:|---:|---:|
| BTC | +0.008 [+0.005, +0.011] | +0.098 [+0.068, +0.128] | +0.249 [+0.215, +0.283] |
| ETH | +0.007 [+0.004, +0.010] | +0.127 [+0.093, +0.161] | +0.277 [+0.247, +0.308] |
| SOL | +0.012 [+0.008, +0.016] | +0.150 [+0.113, +0.187] | +0.326 [+0.303, +0.349] |
| **pooled** | +0.009 [+0.006, +0.012] | **+0.125** [+0.094, +0.156] | +0.284 [+0.262, +0.306] |

All nine tests reject D = 0, with Holm p between 0.0009 and 0.0022. 0.0009 is the smallest p this bootstrap can give (nine tests times 1/10,000). D is positive on every one of the 30 coin-days at 10 s. The sign is the one Moallemi and Yuan predict.

**No place in the queue makes money against the mid, before fees.** The front loses less than the back:

| pooled, 10 s | P(fill) | value, bps per place held | markout given a fill, bps |
|---|---:|---:|---:|
| front [0, 0.2) | 0.568 [0.508, 0.627] | -0.440 [-0.550, -0.330] | -0.776 [-0.894, -0.659] |
| [0.2, 0.4) | 0.348 | -0.416 | -1.193 |
| [0.4, 0.6) | 0.341 | -0.429 | -1.256 |
| [0.6, 0.8) | 0.330 | -0.431 | -1.305 |
| [0.8, 1) | 0.340 | -0.457 | -1.343 |
| back (new order) | 0.409 [0.329, 0.489] | -0.565 [-0.706, -0.425] | -1.384 [-1.469, -1.298] |

Place is the share of the level's size ahead of the twin: 0 is the front. The front fills more often and its fills are less adverse, both as the theory says. Markout given a fill worsens band by band from the front to [0.8, 1) at every horizon and for every coin. The back twin's is worse still at 1 and 10 s; at 60 s it is about level with [0.8, 1) (slightly better for BTC and ETH).

**Fees can reverse it.** A maker fee r changes a place's value by about -r × P(fill). With an illustrative 1.5 bps maker fee, at 10 s the front is worth -1.29 bps per place held and the back -1.18 pooled: the front is worse, because it fills more often. The value of the front depends on the maker rate, and at a rebate it grows. This is arithmetic on the point estimates; no interval or test was planned for it.

## Method

As planned ([queue-value-plan.md](queue-value-plan.md)); in short:

1. **Sample:** the 681 coin-hours of [m9-hours.tsv](m9-hours.tsv) with status `ok`, each extract checked against the SHA-256 recorded there, reconciled (DESIGN.md section 6) and passing `sim::validate_queue_model` before any twin ran.
2. **Instants:** every 10 s from 0 to 3,520 s of each hour, 353 per hour; the book after the first block at or past the instant.
3. **Twins:** at each instant and side, a one-lot hypothetical order directly in front of every historical order at the best level (`sim::Queue::in_place_of`), and one at the back (`Queue::join_back`). A twin is never canceled or modified, has no market impact and does not see the other twins. It fills only by the queue model of DESIGN.md section 7.
4. **Early cancels:** because the twin is held, the real order's later cancel, which its owner chose on information, does not remove the twin. The study measures the value of **holding** a place, not of a place under any cancel policy.
5. **Bands:** five bands of width 0.2 for historical places, and the back twin as a sixth. Each instant and side weighs 1 in every band it has, shared among that band's twins, so the front and back bands compare the same instants (480,042 instant-sides each, pooled).
6. **Value:** V = F × 1e4 × signed(mid at H − price) / price, zero if unfilled; per band, ratios of weighted sums; side-balanced as the mean of bid and ask.
7. **Inference:** the hour is the unit and days are the clusters (10 per coin). Wild cluster bootstrap-t with Webb's six-point weights, the null imposed, on delete-one-day pseudo-values, 9,999 draws, seed 20261214; the method and code of the cancel-first study (`scripts/m9_pooled.py`).

## Checks

- **Queue anomalies:** 0 over all twins in all 681 hours (a trade behind a twin while size was ahead of it, with no match-time cancel to explain it).
- **Twins without a mid:** 1,351 of about 10.05 million, where a side of the book was empty at a horizon. They are left out of every figure. Their band's weight at that instant is not reassigned, so that instant counts very slightly less; at 0.013% of twins this cannot move a figure at the printed precision.
- **Coverage of the interval method** (plan section 5): simulated 10-day samples built from the per-minute data of BTC 2025-12-01 00:00 and 01:00 UTC (outside the sample), with a day effect explaining 0%, 30% or 60% of the variance between hours, 20,000 replications per design, 999 bootstrap draws per replication as in the cancel-first study ([queue-value-coverage.json](queue-value-coverage.json)). Worst coverage of D at a nominal 95%:

  | 1 s | 10 s | 60 s |
  |---:|---:|---:|
  | 94.38% | 94.82% | 94.62% |

  All are at or above the plan's 94.0% bar, so the intervals are printed without a coverage note.

## Robustness

None of these replaces the headline.

**Depth of the level.** D within terciles of the level's size at the instant (cut points per coin, in lots, in the results JSON). D is positive and its interval excludes zero in every tercile, coin and horizon. At 10 and 60 s it is largest in the shallowest tercile (pooled 10 s: +0.135, +0.110, +0.098 from shallow to deep), so depth explains part of the gap but not all of it.

**Leave one day out.** The range of D over the ten delete-one-day estimates is narrow: pooled 10 s from +0.119 to +0.131, and no coin-horizon range comes near zero.

**Per day, D at 10 s** (bps):

| coin | 12-02 | 12-09 | 12-11 | 12-12 | 12-14 | 12-18 | 12-21 | 12-26 | 12-30 | 12-31 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| BTC | +0.18 | +0.14 | +0.13 | +0.08 | +0.07 | +0.12 | +0.05 | +0.09 | +0.07 | +0.06 |
| ETH | +0.16 | +0.19 | +0.18 | +0.15 | +0.12 | +0.15 | +0.07 | +0.10 | +0.09 | +0.07 |
| SOL | +0.19 | +0.17 | +0.19 | +0.21 | +0.11 | +0.21 | +0.09 | +0.14 | +0.10 | +0.09 |

**The back of the historical queue in place of the back twin** (plan section 7). Front minus the [0.8, 1) band is pooled -0.027 [-0.039, -0.015] at 1 s, +0.017 [-0.001, +0.035] at 10 s and +0.229 [+0.185, +0.273] at 60 s. This is not the same contrast as the headline and should not be read as weakening it. The front band and the back twin exist at every instant and side. A historical band exists only where an order holds that place, which means levels with several orders, so the [0.8, 1) band is measured over a different, deeper set of instants. At 1 s the front's extra fills, each slightly adverse, outweigh its better markout against that set. The headline compares like with like; this row does not.

**Size ahead in dollars** (each twin weighs 1, point estimates only; full table in the results). Pooled P(fill) at 10 s falls from 0.62 with less than $10k ahead to 0.24 with $1M or more ahead.

## Deviations from the plan

1. **The coverage check finished after the sample run had started.** The plan (section 5) puts the check before the sample is run. The sample run started at 05:13 UTC on 2026-12-14 and the check finished at 05:37 UTC. The check reads only the two 2025-12-01 hours, which are outside the sample, and no sample result was analysed before it finished. It passed, so nothing in the method changed. The order of the two steps is still not what the plan said.
2. **File names differ from plan section 9.** One hour's output is the twins themselves (`examples/queue_value_twins`, one CSV per coin-hour, kept on the machine that ran it), not per-minute sums. The sums are per coin-hour, written by `scripts/queue_value.py sums` to `study/m14/sums.json`, and the report figures by `scripts/queue_value.py pooled`, not `scripts/queue_value_pooled.py`. Per-hour sums are all the inference needs, since the hour is the unit; the per-minute data was only needed for the coverage simulation, which reads the twin files.
3. **Pooled figures weight each instant and side, not each twin, equally.** Plan section 4 says the pooled secondary figures weight each twin equally. They use the per-coin weights of section 4 instead, so pooling is consistent with the headline. Each coin has the same number of instant-sides (160,014), so the pooled figures weigh the three coins equally. The dollar-band table does weight each twin equally, as planned.

## Limits

- **Association, not cause.** A place at the front usually comes with an older order and a level that has held the touch longer. D is what a place is worth given the book at that instant; it does not separate place from the state that comes with it. The depth terciles show part of that state, not all of it.
- **Holding, not trading.** Twins are never canceled. A maker who cancels on information earns something else. The value of a place under a cancel policy is not measured here.
- **One lot, no impact.** A twin is too small to change what takers do. A real order of size changes the book.
- **No fees in the tests.** The fee arithmetic above is illustrative.
- **Three coins, one month,** the Oxford data's whole coverage. Nothing here says what holds on other assets or after December 2025.

## Reproduce

From the committed sums (seconds):

```
python3 scripts/queue_value.py pooled study/m14/sums.json --coverage docs/queue-value-coverage.json \
    --out docs/queue-value-results.json > docs/queue-value-results.md
```

From the data (about 3 hours at 4 jobs; needs the Oxford mirror written by `scripts/mirror_oxford.py`):

```
scripts/queue_value_run.sh <mirror dir> <twin dir> 4
python3 scripts/queue_value.py sums <twin dir> --hours docs/m9-hours.tsv --out study/m14/sums.json
python3 scripts/queue_value.py coverage <dir>/BTC_20251201_00.csv.gz <dir>/BTC_20251201_01.csv.gz \
    --out docs/queue-value-coverage.json
```

Code: `src/queue_value.rs` (twins), `src/sim.rs` (queue model and its check), `examples/queue_value_twins.rs`, `scripts/queue_value_run.sh`, `scripts/queue_value.py`, `scripts/m9_pooled.py` (bootstrap and Holm).
