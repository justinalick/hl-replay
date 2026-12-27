# What a place in Hyperliquid's queue is worth

An order resting at the best price fills when takers reach it, and that depends on how much size is ahead of it. This study measures, on Hyperliquid's book, how an order's chance of a fill and the value of holding it depend on its place in the queue. It uses the Oxford L4 data (Albers, Cucuringu, Howison, Shestopaloff, SSRN 6465720; data doi:10.5281/zenodo.18184441, CC BY 4.0).

The theory is Moallemi and Yuan, "A Model for Queue Position Valuation in a Limit Order Book" (Columbia Business School Research Paper 17-70, 2017, doi:10.2139/ssrn.2996221): an order near the front is worth more than one at the back, because it gets more fills and the fills it gets are less adversely selected. This study measures that here. It makes no claim to be the first to do so; no source on that has been checked.

The analysis was fixed in advance in [queue-value-plan.md](queue-value-plan.md), committed before any hour was run. Where this report departs from that plan, it says so under "Deviations from the plan". Every number below comes from [queue-value-results.md](queue-value-results.md) and [queue-value-results.json](queue-value-results.json), which `scripts/queue_value.py` writes from the committed per-hour sums.

## Sampling timing and reproducibility

The original implementation could place the first twins on a block before the configured hour. Current replay uses those blocks to reconstruct the book and waits for the first block at or after the start to sample it. On the bundled 180-second BTC fixture with samples at 0 through 110 seconds every 10 seconds, the correction changes the first sample from 189 twins to 26. The other 11 samples are unchanged. All 681 coin-hours were rerun with the correction on 2026-12-21 (commit f70c615, the same pinned extracts, 0 failed hours, 0 queue anomalies). Every headline value agrees with the published table to the third decimal and every Holm p-value is unchanged:

| D, bps | 1 s | 10 s | 60 s |
|---|---:|---:|---:|
| BTC | +0.008 [+0.005, +0.011] | +0.098 [+0.068, +0.128] | +0.250 [+0.215, +0.284] |
| ETH | +0.007 [+0.004, +0.010] | +0.127 [+0.094, +0.161] | +0.278 [+0.248, +0.308] |
| SOL | +0.012 [+0.008, +0.015] | +0.150 [+0.114, +0.187] | +0.326 [+0.303, +0.350] |
| **pooled** | +0.009 [+0.006, +0.012] | **+0.125** [+0.094, +0.156] | +0.285 [+0.263, +0.307] |

Worst-case interval coverage on the two December 1 BTC hours, rebuilt at the same commit, is 94.38%, 94.79% and 94.615% at 1, 10 and 60 s, above the 94% bar. Band tables move by a few instant-sides (BTC band 0.2 to 0.4: 106,517 against 106,523), as expected when a few hours pick a different book at the first instant. The committed results files below remain those of the original sampling code, so they stay a byte-for-byte reproduction target for the pinned revision. SHA-256 of the corrected outputs: `results.json` 258f1fd837dbd6f6e9cdf287d5becdf1fee7625a1cca08342811937f5d6fd98c, `results.md` d01f656a2be3713809cf8234fb2969af83c7259d8c8675702759a43d91258316, `coverage.json` e4d9c20fbc449f1aeb5286e760bc48575a82afe34fbc1106ec50697b5c3382cd, `sums.json` d9f8779525cbc597ad60f49160245c8ce0535a9848c6109a7f9dca0fce20ff83.

Rust callers can use `queue_value::run_with_schedule(book, events, &cfg)` to obtain both the twins and a list of placements. Each placement records the scheduled `instant_ns` and actual `placed_ns` as offsets from `cfg.start_ns`. Subtract the two to measure the delay. A gap can cause several instants to use one book. Horizons still run from each scheduled instant, so a short horizon can close on the placement block itself. The list includes reached instants with an empty book and omits instants beyond the recording.

### Audit the sample clock

Run the same reconciliation and queue checks with `--timing` to export one row per scheduled instant and horizon. Choose a new output path. Timing mode refuses to overwrite an existing file. It has a different schema from the twin CSV.

```sh
p=python/hyperghost/fixture/btc_20251201_00
cargo run --release --example queue_value_twins -- --timing \
  "${p}_book_diffs.jsonl.gz" "${p}_order_statuses.bin.gz" "${p}_trades.jsonl.gz" \
  BTC 20251201 00 timing.csv.gz
```

The example checks the UTC calendar date and hour and requires the last reconciled event to fall within that hour. This allows an earlier seed event while rejecting a request for the seed’s hour when the recording continues into the next hour. It cannot establish that a recording covers the entire hour. The timing file includes all 353 scheduled instants at each of three horizons, even on a short recording. Read the metadata comment for the absolute hour start. All other times are nanosecond offsets or durations.

- `unreached` means the recording never reached placement. `twins=0` instead means placement was observed and the book supplied no twins.
- `unclosed` means placement occurred but no block reached the deadline. A `closed` row with `has_mid=0` reached the deadline without a two-sided quote.
- `placed_block` and `marked_block` are zero-based replay ordinals for blocks affecting the coin. `shared_instants` counts scheduled instants using the same placement block, including this one. These samples share a book.
- `placement_lag_ns` measures the delay from the instant to the first eligible post-block book. `nominal_exposure_ns` is the horizon minus this lag, floored at zero. `mark_lateness_ns` measures the delay from the scheduled deadline to the closing block. `elapsed_ns` spans placement to that close.
- The printed 95th percentiles use nearest rank over reached placements and, separately, over closed marks for each horizon. Empty samples print `n/a`. Zero exposure counts include all reached placements, including empty books.

The audit leaves the fill rule unchanged. A twin cannot fill from events on its placement block. On a source with multiple distinct blocks at the same timestamp, a later block can still fill a twin tracked for a longer horizon. A timestamp alone cannot establish event order. Lag distributions describe sampling and do not adjust the published study.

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
- **Twins without a mid:** 1,351 of about 10.05 million in the published run. The CSV does not distinguish an empty side from a deadline the recording never reached. Missing any of the three marks excludes the twin at all horizons. The original band denominator stays fixed, so an entire instant and side can drop out. The small fraction of missing twins alone does not bound the effect on a weighted estimate.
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

## Reduce a sample with an input audit

For a new analysis of existing M14 twin files, run the two-pass reducer
from the repository root with Python 3.11+ and NumPy. Use a fresh output
directory under an existing parent.

```sh
python scripts/queue_value_stream.py study/m14 --hours docs/m9-hours.tsv --out study/m14-reduced
```

The reducer selects `ok` hours and checks the compressed CSV for each
selected key against its filename, metadata, market scale and scheduled
grid. Use two-digit hours in filenames, for example `BTC_20251202_00.csv.gz`.
A header-only hour is rejected because there is no evidence to distinguish
an empty book from absent observations. It also rejects duplicate keys,
missing files, malformed data and changed
compressed bytes between reads. The TSV hashes refer to raw extracts.
They cannot authenticate the derived twin files. Keep the input directory
stable while running. The reducer checks individual rows, and cannot
prove that a well-formed file contains all intended observations.

Give the reducer exclusive use of the output path. It stages a private
directory beside that path and renames it after both files close. An
interrupted process can leave a `.queue-value-*` directory. Keep scripts
unchanged during the run. The audit records script files on disk and
cannot identify the original twin producer binary.

The new directory contains two files.

- `sums.json` uses the same layout as `queue_value.py sums` and works with
  its `pooled` command. The two passes retain one decoded hour and, during
  the first pass, eight bytes per twin for depth plus array overhead.
  Positive prices and depths must fit signed 64-bit integers.
- `audit.json` records SHA-256 digests for the compressed inputs, TSV,
  scripts and sums, runtime versions and per-hour counts of twins, missing
  follow-up and anomalies. These identify the inputs used by this run.

The per-coin depth cuts describe the **whole sample**. They include twins
without complete marks. Do not use these cuts as training-only thresholds
on a held-out period. Ties can leave a depth group empty. Band weights
use the original counts before dropping incomplete twins. Dollar buckets
count individual twins. For compatibility, band and dollar boundaries use
the original floating-point calculations.

## Reproduce

### Published result

The report and its original sampling code were committed at `88ed5ca211d6be5c981789b9e77537f2110395d8`. For the historical study, run the following in a separate checkout of that revision with NumPy installed. Start from the committed sums and coverage to reproduce the report without downloading data.

```sh
out=$(mktemp -d)
python3 scripts/queue_value.py pooled study/m14/sums.json --coverage docs/queue-value-coverage.json \
    --out "$out/results.json" > "$out/results.md"
cmp "$out/results.json" docs/queue-value-results.json
cmp "$out/results.md" docs/queue-value-results.md
```

### Replay from the data

For the historical sampling rule use the same pinned revision. For a study with the corrected start boundary use the current code in a clean checkout. Keep the two runs in separate directories. The current code can select a different book at the first instant, so the published results are not a regression target for a corrected run.

Set `MIRROR` to the Oxford mirror created by `scripts/mirror_oxford.py` and `COVERAGE` to a directory containing the two December 1 BTC twin files generated by the **same revision** of `queue_value_twins` for hours 00 and 01. The bundled short recording cannot replace those full coverage hours.

```sh
out=$(mktemp -d)
scripts/queue_value_run.sh "$MIRROR" "$out/twins" 4
python3 scripts/queue_value.py sums "$out/twins" --hours docs/m9-hours.tsv --out "$out/sums.json"
python3 scripts/queue_value.py coverage "$COVERAGE/BTC_20251201_00.csv.gz" "$COVERAGE/BTC_20251201_01.csv.gz" \
    --out "$out/coverage.json"
python3 scripts/queue_value.py pooled "$out/sums.json" --coverage "$out/coverage.json" \
    --out "$out/results.json" > "$out/results.md"
```

Code: `src/queue_value.rs` (twins), `src/sim.rs` (queue model and its check), `examples/queue_value_twins.rs`, `scripts/queue_value_run.sh`, `scripts/queue_value.py`, `scripts/m9_pooled.py` (bootstrap and Holm).
