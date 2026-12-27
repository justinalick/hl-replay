# Plan: how accurate is the simulator for an order that was never sent

Written on 2026-12-27, before any of it is run. Nothing here is a result. It is a design for review: the test needs real orders from a funded account, which is the maintainer's decision.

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

## 4. What it needs

- A node recording of the run ([record-a-node-window.md](record-a-node-window.md)).
- An account with a small balance, and a sender that reads its key from the environment. No key, address or account detail goes in the repository, the outputs or the docs. Published outputs are sums.
- Code: a sender (small, outside the library) and a report that reads the decision log and the recording. Neither exists yet.

## 5. What it will not show

- Sizes above the minimum, other coins, or other days.
- A strategy's profit. It measures fill bias for one kind of order.
- Reactions that build over many orders, such as others learning a pattern.

## 6. Until it is run

The simulator's statement for a never-sent order is: under fixed behavior the error is in-block placement and takers cut off at their limit ([fidelity.md](fidelity.md#why-the-held-out-test-is-a-floor)), bracketed by `Simulator::assume_first_in_block` and the default; how others react is not measured.
