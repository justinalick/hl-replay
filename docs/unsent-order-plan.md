# Plan: how accurate is the simulator for an order that was never sent

Written on 2026-12-27, before any of it is run. Nothing here is a result. It holds two designs: a live test that needs real orders from a funded account, which is the maintainer's decision, and a test on public data that needs none.

## 1. Question

The simulator's real use is an order that is not in the recording. How far are its simulated fills from what that order would have got, including how other traders would have reacted to it?

## 2. Why a recording alone cannot answer it

Three designs on recorded data were considered. The first is in use; the other two are rejected here, before any result, with the reason.

- **Hold out a real order** ([fidelity.md](fidelity.md)). The taker size that hit the order is deleted with it, so the test reads low: 60.5% on node data, where 36.3 of the 39.5 missing points are that deleted size ([why](fidelity.md#why-the-held-out-test-is-a-floor)). It is a floor and stays reported as one.
- **Hold out only small orders.** Rejected as a new test. An order's own fills are all of what the test asks for, whatever its size, so hiding it deletes all of them. Small orders are traded through more often, so their recall is higher, but that is a property of small orders, not a better measure. It can be reported as a split of the held-out test by order size and nothing more.
- **Hide the order and give its size back to the taker.** Rejected. With the hidden order's lots handed back to the takers that hit it, a twin at the order's exact place gets them back by the rules of price-time priority, and the score is 100% minus the in-block placement loss. That loss is already measured (3.2 points on node data). The result is fixed by the construction, so it would be the answer dressed as a measurement.

A recording holds one history. Both the real order's fills and the market's reaction to it are in that history, or neither is. No test on recordings can have the order absent from the market and still know what it would have filled.

## 3. The design: send at random

At each moment a quoting rule wants a post-only order (side, price, size, lifetime), a seeded coin decides, before the outcome is known, whether the order is **sent** or **skipped**. The coin and the intended order are logged either way.

- **Sent arm.** The order goes to Hyperliquid. Its fills are read from the node's own record ([own-orders](own-orders.md)).
- **Skipped arm.** Nothing is sent. The simulator places the intended order on the recorded market with the default settings and the measured latency ([order-latency](order-latency.md)). The order is not in the record, so no flow is deleted.

The coin makes the two arms alike in everything but the sending. The real fills of the sent arm then estimate what the skipped orders would have got, reactions included.

**Primary number.** Simulated fill notional per intended notional in the skipped arm, divided by real fill notional per intended notional in the sent arm. 1.0 means no bias. The interval is a block bootstrap over ten-minute blocks of the run.

**Secondary.** The same ratio with the first-in-block bound and with every in-window add assumed paid, which brackets in-block placement; the one-second markout of fills in each arm, which shows whether the simulator's fills are as adversely selected as real ones; and the held-out recall of the sent orders, to tie this run to the held-out numbers.

**Rules fixed now.**

- One order live at a time, and a gap of at least the order's lifetime plus five seconds between decisions, so a sent order does not change the market a skipped one is simulated on.
- Post-only orders without a priority fee, at the best price or one tick behind, at the exchange's minimum size. The result says nothing about larger sizes.
- At least 1,000 decisions per arm. At a fill rate near 10% that gives a standard error of about one point on each arm's fill rate.
- The node records the coin for the whole run, and the window must verify against its checkpoints, or the run is discarded.
- Inventory from fills is closed outside the measured window and is not part of the result.

## 4. A second design that needs no orders of ours: orders the exchange rejected

Added the same day, before any fill on this data was looked at. Only counts of rejected orders by reason were read (below).

Zhai's July 2026 dataset (doi:10.5281/zenodo.24563234, CC BY 4.0; ten perpetuals, 706 hours, same file layout as the Oxford release) keeps what the Oxford release also has but this project never used: the orders the exchange **rejected**. A post-only order rejected for a reason of the account, not of its price, is an order that someone sent, at a known block, side, price and size, and that never entered the book. It is absent from the market's history without anyone hiding it. That is the skipped arm of section 3, already recorded, at no cost.

On NEAR alone (the smallest file), July has 2,142,359 post-only orders rejected for margin (`perpMarginRejected`) from 129 wallets and 24,420 rejected for too many open orders (`tooManyOpenOrdersRejected`) from 10 wallets. `badAloPxRejected` (the order would have crossed) is not used: that reason is the price.

**Arms.**

- **Rejected arm.** Post-only limit orders rejected with `perpMarginRejected`, `perpMaxPositionRejected` or `tooManyOpenOrdersRejected`. The simulator places each in the block that rejected it, with the default placement, and with the first-in-block bound as a second run.
- **Accepted arm.** For each rejected order, the accepted post-only orders of the same wallet, coin and side, added within 20 blocks either way, at the same distance in ticks from the best price on their side. A rejected order with no such match is dropped and counted.
- **Lifetime.** A rejected order has no cancel. The simulated order is canceled after the lifetime of its matched accepted order (the nearest in blocks; ties by lower order id), or at that order's fill.

**Primary number.** Simulated fill notional over order notional in the rejected arm, divided by real fill notional over order notional in the matched accepted arm. 1.0 means no bias. Interval: wild cluster bootstrap-t with days as clusters, as in the held-out test. Reported per rejection reason and pooled, with the held-out recall of the same accepted orders beside it.

**Why it is not the answer handed back.** No fill of any real order is given to the simulator. The rejected orders have no fills at all; the comparison is between two groups of orders.

**What can make it wrong, stated before the result.**

- The two arms are alike only if rejection does not depend on what the market does next. Margin rejections fall on the side that adds to a position, so the match is by side, wallet and time. Rejection for too many open orders depends on the wallet's order count, which is the cleaner case, and is reported separately for that reason.
- These are the orders of wallets that run into account limits, at the sizes they use. It is not a sample of all orders.
- Balance check, reported with the result: order size, distance from best, and the spread at placement, in each arm. If size differs by more than 10% between the arms after matching, the result is reported as failed, not adjusted.

**Also from the rejected files:** IOC orders that found nothing at their limit (`iocCancelRejected`; 1,739,273 on NEAR). Their size at each limit price, with the unfilled remainders of IOC orders that traded in part, bounds the taker size the record cuts off, which is the one mechanical shortfall of a simulated order besides placement ([fidelity.md](fidelity.md#why-the-held-out-test-is-a-floor)). Reported as that size over maker fill notional.

**Addendum, 2026-12-27, before the first run.** The July held-out run has reported ([fidelity-july.md](fidelity-july.md)). What the text above left open is fixed here:

- **Hours.** The 40 sample hours of that test, in the coin-hours that verified there, all ten coins.
- **The accepted arm is the nearest match.** Each rejected order is paired with one accepted order, the nearest in blocks (ties: lower order id), which is also the one that gives its lifetime. An accepted order counts once for every rejected order paired with it. Both arms then have the same number of orders in every wallet, side, minute and distance from best.
- **Distance from best** is the order's price less the best price on its side when its block starts. Block numbers are those of the status records. A rejected order whose block has no book event in its coin is placed in the next block that has one; the book did not change in between.
- **Lifetime** is the matched order's time on the book, in block time. The simulated order is canceled in the first block at or after that time. If the matched order is still resting when the hour ends, so is the simulated one. Real fills are counted to the end of the hour.
- **A simulated order that would cross** when it is placed is rejected by the simulator, as the exchange would have. It stays in the rejected arm with no fill, and is counted.
- **Repeats.** Wallets resend a rejected order many times. All are kept in the primary number, with days as clusters. A second number keeps the first rejected order of each wallet, side, price and matched accepted order.
- **Groups.** All ten coins pooled, BTC with ETH and SOL, the seven others, and each rejection reason. A group with fewer than 1,000 matched rejected orders or under three days is shown without an interval and marked thin.
- **Interval.** The ratio of the two fill rates, wild cluster bootstrap-t over days by jackknife pseudo-values (`wild_t` of `scripts/m9_pooled.py`).
- **Published** are sums by coin-hour and reason. Wallet numbers are read to make the match and are in no output.

**Second addendum, 2026-12-27, after the first run was read.** The run gave a ratio of 0.30 pooled. One way the two arms can differ was not in the list above and is checked by a second run of the same coin-hours: a wallet is rejected for margin *because* an order of its own just filled, and the nearest accepted order is then often that order. The pair would be picked for having filled. The second run splits every sum by whether the pair was added before, in or after the block that rejected. A pair added after the rejection cannot have caused it. This split was not planned before the result and is reported as a check, not as the primary number. The primary number stays the one defined above.

**The Oxford release has rejected files too** (this project's mirror and `fetch_oxford` drop them). The same test can run on December 2025 as a second sample, after the July one, with the same rules.

**Order of work.** The reader for this dataset and a held-out run on it belong to other work in progress, with hours committed in advance. This test runs after those, on the same hours.

## 5. What the live test needs

- A node recording of the run ([record-a-node-window.md](record-a-node-window.md)).
- An account with a small balance, and a sender that reads its key from the environment. No key, address or account detail goes in the repository, the outputs or the docs. Published outputs are sums.
- Code: a sender (small, outside the library) and a report that reads the decision log and the recording. Neither exists yet.

## 6. What neither will show

- Sizes above the minimum, other coins, or other days.
- A strategy's profit. Each measures fill bias for one kind of order.
- Reactions that build over many orders, such as others learning a pattern.

## 7. Until one is run

The rejected-order test of section 4 has been run and does not settle it: the exchange does not reject at random, so its two arms are not alike ([unsent-rejected.md](unsent-rejected.md)). The live test of section 3 has not been run.

The simulator's statement for a never-sent order is: under fixed behavior the error is in-block placement and takers cut off at their limit ([fidelity.md](fidelity.md#why-the-held-out-test-is-a-floor)), bracketed by `Simulator::assume_first_in_block` and the default; how others react is not measured.
