# Plan: held-out orders that paid a priority fee

Written and pushed on 2026-12-27, before this test was run on any data outside the committed xyz:GOLD fixture. Nothing above the addendum line is edited after the first private window is run. What is done differently is listed in the report (`docs/fidelity-paid.md`) as a deviation.

## 1. Question

A post-only order can pay a priority fee to go ahead of orders placed less than 400 ms before it. Orders that did so (`insertBefore` in the node's book diffs) took 23.3% of maker fill notional in the 2026 recording, and the held-out fill test ([fidelity-node.md](fidelity-node.md)) left them all out. When a simulated order pays such a fee, does the simulator put it in the right place, and does it then fill as the real one did?

## 2. Why they were left out, and what makes the test fair

The earlier test hides a real order and submits a twin, a simulated copy, in its place. The twin paid nothing. A twin that pays nothing joins the back of the level, so it cannot stand in for an order that went ahead of others: a miss would say nothing about the simulator. The book diffs say that an order went ahead, not what it paid.

The rates have been readable since hyperghost 0.5.4, from the node's `replica_cmds` ([priority-fees.md](priority-fees.md)), and the simulator can place an order that pays one. What was missing is a rate per simulated order. The test now gives each twin **the rate its own order paid**.

- The rate is something the trader chooses and sends, like price and size. Giving it to the twin gives nothing of the answer away.
- The twin is not told where the node put the real order, or that it went ahead of anyone.
- The other orders' rates are part of the recorded market, like their sizes. A trader sees them only after the fact, so this tests a replay, not a forecast.
- A later order that went directly in front of the hidden order is placed by its own rate, not by that fact.

## 3. Data

The same seven windows as the earlier node test: BTC, ETH and SOL, two windows each, 2026-12-16 19:00 to 21:00 UTC, and xyz:GOLD, 70 minutes of 2026-12-17. Our own node's recording with order statuses, each window verified against every checkpoint in it before anything runs, and Hyperliquid's archived `replica_cmds` for the same blocks. All of it is private: only sums are published. xyz:SP500 is not run.

**Already known about this data:** everything in fidelity-node.md and priority-fees.md, including who paid what and that no order was put in front of one that paid as much or more. Not known: any fill or placement result for a twin that pays.

**Used to develop the code:** the public xyz:GOLD fixture, which is part of the GOLD window. It has 5 traded orders that went ahead, so it says nothing about fills.

## 4. Stage 1: the placement rule alone (no fills)

Every real post-only order that paid is put through the function the simulator uses to place a paying order, at the moment the real one arrived, and compared with where the node put it: how many resting orders it went ahead of (`priority::check_placements`). Reported: the share in exactly the same place, over all that paid and over those that went ahead of someone; how many the rule puts too far ahead or back.

**One choice is left to this stage.** On the fixture, 2 of 999 orders are misplaced, both in one block, because the node treats an order 399.67 ms old as too old. Counting ages between times cut to whole milliseconds gives all 999. If the whole-millisecond count gives more exact placements on BTC, ETH and SOL together, the simulator's window is changed to it before stage 2 runs. No fill is looked at to decide this.

## 5. Stage 2: held-out orders

**Orders.** All that the earlier test held out, plus every `insertBefore` order whose rate was read, by the same conditions otherwise (added once, never resized, not removed by the engine or for an unknown reason, still resting at the end of its add block). Every eligible order is run, not a sample. The other orders are reported by share of maker fill notional: added and removed in one block, rate unknown, not eligible.

**Twins.** Same side, price, size and time in force, in the order's own block, the real order hidden, cut off when the real order ended: unchanged from [fidelity-plan.md](fidelity-plan.md). Post-only twins pay the rate their order paid. The simulator puts them after the post-only orders of their block and then lets them go ahead by rate.

**Primary outcome.** Fill recall by notional (twin's fills over real fills) of the orders that paid and went ahead, on BTC, ETH and SOL together.

**Beside it, always:**

- The same at the order's exact queue place: the most the data can show once the order is hidden. Hiding an order deletes the trades that stopped inside it, so recall is a floor and not the share of a trader's own fills the simulator finds ([why](fidelity.md#why-the-held-out-test-is-a-floor)).
- Twin over exact place: the part that is the simulator's.
- Over-fill (twin's fills beyond the real order's) and false fills (orders that never traded).
- The share of twins with exactly the real order's queue ahead at the end of its first block, and ahead of or behind it.
- The same for orders that paid and had nobody to go ahead of (the earlier test held them out with twins that paid nothing), for orders that paid nothing, for GTC orders, and for all together.
- Per coin, by fate, by queue ahead and by rate. GOLD is reported alone.

**Controls.** The orders that paid are run twice more: with twins that pay nothing (what the simulator says without the fee), and with twins that pay 100 bp, more than anyone. The second must over-fill and give false fills. If it does not, the test cannot see an order placed too far ahead, and the false-fill count for the real rates means nothing.

**Intervals.** 95% percentile bootstrap over five-minute buckets of add time, 2,000 draws, as in the earlier node test. They cover the spread within one evening, not between days.

## 6. How it will be read

There is no pass mark. The comparison fixed now: twin over exact place and the share in the same place, for orders that paid, against the same two numbers for post-only orders that paid nothing. If orders that paid come out worse, the report says so first. If the primary number is low because the exact place is low too, the report says that is the test's limit and not evidence that the simulator is right.

## 7. What this cannot show

- How others would have answered your fee. Priority is an auction: an order that pays may be outbid by someone who would not have bid otherwise.
- Orders rejected on arrival, and orders added and removed inside one block.
- Other days. This is two hours of one evening.
- Where an order arrives inside its block among orders that paid the same rate. The twin is put after them.

---

**Addendum, 2026-12-27, before any private window was run.** The `replica_cmds` recorded for xyz:GOLD cover 10,000 blocks, not the whole 70 minutes, and those are the blocks of the public fixture. So xyz:GOLD is run on the fixture only. With 5 traded orders that went ahead, it checks placement and says nothing about fills. BTC, ETH and SOL are covered in full.

**Stage 1 result, 2026-12-27, recorded before any held-out fill was run.** BTC, ETH and SOL together: 1,226,421 orders that paid, 1,224,637 in the node's place with uncut ages, 1,225,785 with ages in whole milliseconds. The whole-millisecond count is higher in each of the six windows, so by section 4 the simulator's window is changed to it. The change applies to every simulated post-only order, paying or not, so the orders of the earlier test are run again too and compared with its result.
