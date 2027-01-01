# Fill or cancel first, and a bad-fill score

**Answer.** Five of six models beat a simple lookup table on ten days they had not seen. Four ship. One failed that test, and one passed it but failed on a later month.

- **Will this new order be filled first, or taken off first?** Passed at 1, 10 and 60 s. The model cuts the table's error (log loss) by 11.2%, 7.9% and 8.3% in BTC, ETH and SOL.
- **If this resting order fills now, will the price move against it?** Passed at 1 s (6.0%), and ships. **Passed at 10 s (1.8%) but is not released**, because it did worse than a constant guess in December. **Failed at 60 s** (0.5% [-0.1, 1.0]).

**The bad-fill output is a ranking score, not a probability.** It lies between 0 and 1, and in July it matched the real rate. Five months later it did not: on twelve minutes of SOL in December 2026 it averaged 0.43 and 0.54 at 1 and 10 s, and 29% and 41% of fills turned bad. A higher score means a fill more likely to turn bad; 0.6 does not mean 60%.

**No model gives the fill chance of a simulated order** ([why](#left-out-the-fill-chance-of-a-simulated-order)).

Full tables: [order-outcomes-results.md](order-outcomes-results.md). The questions, days and pass marks were public before any test day was read: [order-outcomes-plan.md](order-outcomes-plan.md).

## Results

Each test day (2026-07-22 to 07-31, four hours a day) is predicted by models fitted only on earlier days. Intervals are 95% with days as clusters. p is adjusted for the six tests.

| Model | Horizon | Cut in log loss against the table | p | Against a constant | Verdict |
|---|---:|---|---:|---:|---|
| Filled or taken off first | 1 s | 11.2% [9.9, 12.5] | 0.0006 | 26.3% | passed |
| | 10 s | 7.9% [6.7, 9.0] | 0.0006 | 25.5% | passed |
| | 60 s | 8.3% [7.5, 9.2] | 0.0006 | 28.4% | passed |
| Bad fill | 1 s | 6.0% [5.0, 7.0] | 0.0006 | 36.7% | passed |
| | 10 s | 1.8% [1.4, 2.3] | 0.0006 | 13.3% | passed, not released |
| | 60 s | 0.5% [-0.1, 1.0] | 0.082 | 2.1% | **failed** |

- **Most of the skill is in the table.** Queue place, size at better prices and size behind explain most of what can be explained. The 10 s bad-fill gain is real but small: it was below zero on BTC on 07-30 and on ETH on 07-31.
- **At 1 s much of "bad" is mechanical.** The strongest input is the size behind the order. A fill that empties the level moves the mid by itself.
- **Seven other coins** (HYPE, ZEC, LIT, WLD, XRP, NEAR, PUMP) have their own models and ship where their own gain is clear of zero. That leaves out WLD for filled or taken off first at 1 and 10 s.

### Where the chances are wrong

Overall counts are close: predicted over real is 0.91 to 1.05 in BTC, ETH and SOL. The extremes are not.

**High fill chances are too high.** Up to about 40% they are close. Above that, read them as "likely", not as a number:

| Predicted, filled first | Real at 1 s | Real at 10 s | Real at 60 s |
|---|---:|---:|---:|
| 30% to 40% | 31% | 35% | 35% |
| 50% to 60% | 40% | 48% | 48% |
| 70% to 80% | 55% | 55% | 57% |
| 80% to 90% | 41% (146 orders) | 53% | 65% |

**Removal chances under about 3% are far too low.** Such predictions are rare (under 1% of orders), but at 10 and 60 s between 4% and 79% of those orders were taken off, by group.

## December 2026: a check on other data

The test days follow the training days directly and come from the same dataset. The public SOL window from our own node (2026-12-16, 12 minutes, full book) is neither. This check was planned, without a pass mark. That window has no order statuses, so the type of 115,221 of its 131,673 orders was guessed as post-only.

**One release decision was changed because of it, after the results were seen:** the 10 s bad-fill model met every mark in the plan and is left out anyway. A model that cannot beat a constant on days it has not seen should not ship.

| | Horizon | Predicted, or mean score | Real | Log loss | Log loss of the real rate |
|---|---:|---:|---:|---:|---:|
| Filled first | 1 s | 0.28% | 0.35% | 0.0169 | 0.0230 |
| | 10 s | 0.45% | 0.54% | 0.0253 | 0.0336 |
| | 60 s | 0.47% | 0.56% | 0.0268 | 0.0349 |
| Taken off first | 1 s | 63.5% | 52.1% | 0.607 | 0.692 |
| | 10 s | 92.0% | 89.0% | 0.288 | 0.346 |
| | 60 s | 98.2% | 98.0% | 0.080 | 0.097 |
| Bad-fill score | 1 s | 0.435 | 29.2% | 0.549 | 0.604 |
| | 10 s | 0.539 | 40.6% | **0.705** | **0.675** |

- **Filled or taken off first carries over**, with fills understated by about a fifth and quick removals overstated.
- **Bad fill at 1 s still ranks fills**, at the wrong level. Fills scored 0.2 to 0.4 were bad 13% of the time, 0.6 to 0.8 were 50%, and over 0.8 were 83%.
- **Bad fill at 10 s does worse than one constant rate**, and barely ranks fills: a bad one scores above a good one 60% of the time, where guessing gives 50%. That rate is picked with hindsight, but a useful model should still beat it.

It is one window with 722 fills, so it cannot say how much is the month, the hour, or the fuller book. It does show that July's level cannot be assumed. Every July test day had predicted over real between 0.91 and 1.10 on SOL; here it is 1.49 and 1.33.

## What fills went on to make

**Not in the plan, added after the results were seen.** Fills on the test days in BTC, ETH and SOL, grouped by the score the model gave them. Average move of the mid after the fill, in basis points, before fees:

| Bad-fill score | After 1 s | After 10 s |
|---|---:|---:|
| 0 to 0.2 | +0.21 | +0.75 |
| 0.2 to 0.4 | -0.04 | +0.32 |
| 0.4 to 0.6 | -0.32 | -0.35 |
| 0.6 to 0.8 | -0.71 | -1.12 |
| 0.8 to 1 | -1.02 | -1.62 |

The bottom three groups lost on ten days of ten. Weighted by USD the pattern is weaker and not in strict order (10 s: -0.05, +0.17, -0.51, -0.83, -0.67). **This is not a strategy.** No group earns more than a 1.5 bps maker fee, and canceling the bad ones takes time the model does not know about.

## Use it

**Order age at prediction.** The published results and the bundled July model used the order's age at fill. That includes the wait until the next block, which is unknown when scoring. New training rows and `odds` measure age at the previous block's close, alongside the other inputs. The bundled coefficients are unchanged. On the December SOL recording this changes 628 of 722 scores at 1 s. The mean moves from 0.434668 to 0.434536 and ranking from 0.786006 to 0.786044.

Score the bundled models on your own node's recording. It needs checkpoints, book diffs and fills. Order statuses are needed to tell GTC orders from post-only ones; without them an order of unknown type counts as post-only, and `order_types_guessed` in the output says how many did. That count is over the whole recording, while `orders` leaves out the first and last minute, so it can be the larger of the two. The recording has to cover more than two minutes: a shorter one is refused.

```sh
hyperghost odds tests/fixtures/node SOL 2
```

For filled and taken off first, the JSON gives the predicted and real rate, the log loss, and the log loss of the real rate itself. If `log_loss` is not below `constant_log_loss`, do not use that model on your data.

`bad_fill_score` gives the mean score, the real share of bad fills, and `ranking`: how often a bad fill scores above one that was not bad. 0.5 is guessing. On the December window it is 0.79. There is only a 1 s score; 10 and 60 s are `null`.

`--rows` adds each order and fill with what happened, without order ids.

In Rust, for your own order: `hyperghost::predict::features` describes it from the book and the recent tape at the close of a block, and `Models::july_2026(coin)` gives the models: `first` for the chances, `bad_fill_score` for the score. The module's API page has a complete example. There is no Python binding.

- **Filled or taken off first** is for an order whose placement block has just closed, not one that has rested for a while.
- **The bad-fill score** assumes the order fills in the next block. It does not say how likely that is. Compare scores only within one coin.
- You need every order from your own node or an L4 feed. A public price-level feed does not show the queue.

## Left out: the fill chance of a simulated order

The only fills such a model could learn from are the held-out tests, and most fills missing there are missing because the test hides the real order ([fidelity-node.md](fidelity-node.md)). A model would learn that flaw. The one independent source, orders the exchange rejected, was [tried separately](unsent-rejected.md) and gave no usable comparison: its two groups of orders were not alike. So a simulated fill still comes without a probability.

## What this does not show

- **What an order you never cancel would do.** These are orders people chose to send, keep and cancel, and nearly all are canceled. The fill chance is the chance of a fill before its owner changes their mind.
- **Other months.** Two weeks of one July, four hours a day, plus twelve minutes of December.
- **Orders filled in the block they arrive in**, and orders gone within their block (4.7% to 15.1% of orders by coin). They have no earlier book to be described from.
- **A complete book in July.** Each hour's starting book holds only orders that something in that hour touches, so sizes far from the price are understated.
- **HIP-3 markets, or any coin outside the ten.** `odds` refuses them.
- **Missing hours.** 157 of 160 market-hours before the test and 388 of 400 in it passed verification. The rest were left out, not replaced. The twelve in the test are the ones [missing from the fill test](fidelity-july.md#what-went-wrong-on-the-way).

## How

Real orders only, from D. Zhai, *Hyperliquid Perpetual Futures Level-4 Limit Order Book Dataset* (2026), [doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234), CC BY 4.0. Changes made: hours cut out, trader addresses dropped, orders reduced to 21 numbers and an outcome, models fitted. The bundled coefficients are derived from it and carry the same credit.

Logistic regression on queue place, book shape, recent trades and recent moves, one model per coin. Boosted trees were tried on the design days and dropped because they overfitted bad fills. Fitting, scoring and pass marks ran as committed in the plan; holding back the 10 s bad-fill model came after. The shipped coefficients are refitted on all fourteen days, so no test covers those exact numbers except December.

## Rebuild

```text
python3 scripts/order_outcomes.py report study/order-outcomes/scores.json.gz --out docs/order-outcomes-results.json > docs/order-outcomes-results.md
```

From the raw data, about two hours and several GB of downloads: `rows` for `dev` and `test`, then `score`, `report` and `export`, all in the same script. It needs `cargo build --release --example predict_rows` and numpy.
