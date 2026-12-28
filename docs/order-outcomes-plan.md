# Plan: predicting fills, cancels and bad fills

Committed on 2026-12-28, before any row of a test day was made. Nothing above the addendum line is edited after the test days are read. Anything done differently is listed with its reason in the report.

## Questions

1. **Bad fill.** A resting order is about to fill. From its queue place and the book one block earlier, how likely is the fill to have lost money 1, 10 and 60 s later?
2. **Fill or cancel first.** An order has just come to rest. How likely is it to be filled first, taken off first, or neither, within 1, 10 and 60 s? The older `forecast` counts a canceled order as a miss, so it mixes the market with the habits of whoever sent the order. This model gives cancels their own outcome.

A model is released only if it beats a simple lookup table on days it has not seen, by the marks below. A failure is published as one.

**Not attempted:** a fill probability for a simulated order. The only fills to learn it from are the held-out tests, where most of the missing fills come from hiding the real order ([fidelity-node.md](fidelity-node.md)). A model would learn that flaw of the test.

## Data

D. Zhai, *Hyperliquid Perpetual Futures Level-4 Limit Order Book Dataset* (2026), [doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234), CC BY 4.0. Real orders only; nothing is simulated.

- **Design days, 2026-07-18 to 07-21.** Four hours a day by lowest SHA-256 of `order-outcomes-dev:YYYYMMDD:HH`; 07-18 counts from 08:00 UTC. Every choice below was made on these days.
- **Test days, 2026-07-22 to 07-31.** The 40 hours of [fidelity-july-plan.md](fidelity-july-plan.md). Their fill-recall results are published and known. No outcome of this study has been computed on them.
- **Each test day is predicted by models fitted on all earlier days**, design days included. The day itself and later days are never used.
- BTC, ETH and SOL are the primary sample. The other seven coins are reported beside them. Each coin has its own models.
- An hour that fails verification is listed with its error and not replaced.

## Rows

`src/predict.rs`, run by `examples/predict_rows.rs`. The first and last 60 s of each hour are left out.

- **Bad fill:** each resting order that trades in a block, once per block. Its features come from the book as the previous block left it. Orders added and filled in the same block have no earlier book; they are left out and counted. **Bad** means the mid after the first block at or past the horizon is on the losing side of the fill price, before fees.
- **Fill or cancel first:** each order still resting when its placement block closed. Features come from that close. A partial fill counts as a fill. A cancel, a modify and a removal by the exchange all count as removed. Every order filled within 60 s is kept, and of the rest one in 20 by order id (one in 5 for the seven smaller coins), weighted back up.

## Models

- **Baseline: a lookup table** of training rates by the order's place, shrunk toward the overall rate by 50 orders. Bad fill: size at better prices (3 cells) × size ahead (4) × size behind (6). First: size at better prices (9) × size ahead (5) × own size (4).
- **Model: logistic regression** (three outcomes for the second question) on the 21 features of `predict::FEATURES`, plus the order's age (bad fill) or whether it was sent good-til-canceled (first). Hinges at training quantiles and a fixed list of products, in `scripts/order_outcomes.py`. Ridge per unit of weight: 0.1, 0.3 and 0.3 for bad fills at 1, 10 and 60 s; 0.0001 for the other model. At most 400,000 placed orders per fit, thinned at random.

## Pass marks

Primary measure: the relative cut in mean log loss against the table, per coin over the test days, averaged over BTC, ETH and SOL. Intervals: 95%, wild cluster bootstrap-t with days as clusters (`scripts/m9_pooled.py`). The six tests (two models, three horizons) are Holm-adjusted together.

A model passes at a horizon only if **all** of these hold:

1. The cut is above zero with an adjusted p below 0.05.
2. The cut is 1% or more. A gain too small to matter is not a pass.
3. The cut is above zero in BTC, ETH and SOL each.
4. Over the test days, predicted over observed counts lie between 0.8 and 1.25 in each of the three coins, for bad fills, first fills and first removals.
5. Fill or cancel only: the cut in log loss of filled first against not is above zero with its lower bound. Otherwise the gain could come from guessing cancels alone.

Where a model passes, a coin's version is released only if that coin's own cut has a lower bound above zero (on fills alone too) and its counts meet mark 4.

## Seen on the design days

Fitted on earlier design days, scored on 07-20 and 07-21. For bad fills the model beat the table by about 7% at 1 s and 2% at 10 s, and lost to it at 60 s, where even the table did no better than a constant. **I expect 60 s to fail.** For fill or cancel it beat the table by 8% to 11%. It predicted up to 1.5 times too many fills on one quiet day, so mark 4 is a real risk. Boosted trees predicted cancels better and fills about the same; they were dropped because they overfitted bad fills.

## Limits known now

- **These are orders people chose to send, keep and cancel.** The chances describe such orders. They do not say what an order you never cancel would do.
- **A fill's bad chance assumes the fill.** It does not say how likely the fill is.
- At 1 s much of "bad" is mechanical: the fill that empties a level moves the mid.
- **The starting book of each hour holds only orders that something in that hour touches**, so sizes are understated early in the hour, most of all far from the best price. A user's own book from a node has every order. The public SOL node window (December 2026) will be scored as a check on this, without a pass mark.
- Four hours a day, two weeks of one month.

## Addendum
