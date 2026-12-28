# Limits of a simulation result

Every `Simulation` from `simulate` carries `assumptions`, a JSON-safe record of what the result rests on, and `caveats`, a short list of `{"code", "text", "doc"}` derived from `assumptions` alone (`hyperghost.caveats.caveats`, a pure function). This page lists every caveat code: what triggers it, which way it biases a result where the evidence says so, and where that evidence is. The keys of `assumptions` are documented on `hyperghost.Simulation`.

```python
import json, hyperghost

r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
sim = r.simulate(hyperghost.Strategy())
record = json.dumps({"assumptions": sim.assumptions, "caveats": sim.caveats}, allow_nan=False)
print([c["code"] for c in sim.caveats])
# ['fills_err_low', 'no_reaction', 'order_types_guessed', 'priority_fees_unpaid']
```

Keep both next to any fills you export: the fills alone do not say what they assume.

What is not used. The `report` counters (`assumptions["verification"]["input_counts"]`) describe the input files as loaded, not the simulated window, and no caveat reads them: `blocks_unchecked` counts blocks left out of the replay because no checkpoint checked them, and `adds_tif_guessed` counts guesses across everything read. No caveat says fills on Oxford data are an upper bound: that was withdrawn ([corrections](corrections.md)).

## `fills_err_low`

**Trigger:** every result. It is about one order at a time; with `flow="per_order"`, several open at once can err high together ([`no_reaction`](#no_reaction)). The text differs with the market: BTC, ETH and SOL get the measured figures below; any other market is told the model was measured on those three and on seven other perps, where it recovered less, and too thinly on a HIP-3 market.

**Bias:** predicted fills of resting orders are too few, not too many. On real BTC, ETH and SOL orders held out of the replay, the simulator recovered **64.1%** [60.1, 68.1] of real maker fill notional on ten days of July 2026 (single days 55.3% to 70.7%), 61.2% [55.3, 67.1] on Oxford data (December 2025) and 60.3% [54.0, 66.4] on two days of node data (December 2026). On seven other perps in July 2026 it recovered **56.8%** [53.3, 60.4], from 49.0% (NEAR) to 59.7% (LIT). The miss is largest at the front of a new level and for GTC orders that rest; partial fills before a cancel get none. On the thin HIP-3 market xyz:GOLD it was 23.9% on one day and 77.0% on another, 71.9% [52.2, 79.0] together (721 traded orders): too thin to rely on, so on other markets it may err further low. 17 of 82 million held-out orders that never traded got a predicted fill, all GTC orders run ahead of something that came first in their own block ([why](fidelity-july.md#the-17-false-fills)). That is a consistency check, not a measure of invented fills.

**Evidence:** [fidelity.md](fidelity.md#what-this-means-for-a-user), [fidelity-july.md](fidelity-july.md), [fidelity-node.md](fidelity-node.md#results), [README](../README.md#evidence).

## `no_reaction`

**Trigger:** every result. The text differs with `flow` and `impact`.

Simulated orders never change the historical book, and nobody reacts to them.

**Several orders at once share what traded.** Each traded lot fills at most one resting order of a run: the best price first, then the earliest, except that a post-only order that paid to go ahead of a younger, cheaper one of yours is ahead of it. One order per side fills exactly as if it were alone. If you run several strategies in one simulation, they share too; run them apart to compare them.

**With `flow="per_order"`** (Rust `Flow::PerOrder`; the only behavior up to 0.13.0, unless `impact=True`) each order reads all the recorded trades on its own, for many unrelated what-ifs in one run. Don't add their fills up: several open at once on one side can fill on the same traded size, so the total is too **high**. On the bundled SOL window, bids of 50 SOL on neighboring ticks, requoted every 50 blocks at latency 2, fill 1.45 times (3 bids), 1.82 times (5) and 2.75 times (10) what they fill when they share (`tests/shared_flow.rs`).

**Orders that take liquidity share nothing by default:** each sees the whole recorded book, so two of them can take the same resting size, in one block or in later ones. For a strategy that takes more than once from the same quotes, the total is too **high**. With `impact=True` simulated takers use up the historical orders they hit for everything that comes later. That is first order only: no trader reacts, and the book the strategy reads is unchanged. The held-out tests hold behavior fixed too, so how others would react is untested; no direction of bias is established.

**Evidence:** [results.md](results.md#what-the-evidence-does-not-show), [fidelity-node.md](fidelity-node.md#what-this-does-not-show), DESIGN.md section 7.

## `latency_in_blocks`

**Trigger:** `latency` above 1.

`latency` counts blocks that touch the coin, the replay's time unit, not milliseconds: an action submitted after block `t` takes effect in block `t + latency`. That is at least `latency` chain blocks, and longer in wall-clock time when the coin is quiet (offline, about 86 ms per SOL block). `assumptions["options"]["latency_unit"]` is always `"blocks"`.

**Evidence:** [latency.md](latency.md#limits), [README](../README.md#hyperghost).

## `delays_drawn`

**Trigger:** `latency` is a `Delays` with measured samples. (A `Delays` of constants only gets `latency_in_blocks`.)

Each order drew its delay, so the result is one possible run and changes with `seed`. Run many seeds with `kit.delay_range`. Their range shows delay luck on this one window: it is not a confidence interval for profit. The draws do not know when the window was busy, which is when real delays are worst, so for a strategy hurt in busy moments the range is too kind.

**Evidence:** [random-delays.md](random-delays.md#what-it-cant-tell-you).

## `cancel_timing_counterfactual`

**Trigger:** `cancel_timing="after_takers"`.

Simulated cancels run after the block's takers: the opposite extreme of Hyperliquid's cancels-first rule, for putting a ceiling on what that rule keeps from trading, not a model of the exchange.

**Evidence:** [cancel-first.md](cancel-first.md).

## `queue_ahead_incomplete`

**Trigger:** `assumptions["verification"]["full_seed_book"]` is False: a window of Oxford or July 2026 data, which starts with only the resting orders some event in it touches. In a run over many July hours that means some event in any of them, so the longer the run, the fewer orders are missing. Node data starts from a checkpoint that lists every resting order and never triggers it.

**Bias:** the size ahead the simulator reports is a lower bound. It does not bias resting-order fills: an untouched order cannot make a resting order fill, and restarting windows 30 minutes later changed the predicted fills of **0 of 1,155,257** orders, with 99.8% of the true queue ahead seen. The missing orders can matter for hypothetical takers and for post-only rejection on the other side of the book.

**Evidence:** [fidelity.md](fidelity.md#results) ("Invisible queue"), [corrections.md](corrections.md).

## `order_types_guessed`

**Trigger:** node data loaded without order statuses (`assumptions["verification"]["order_statuses"]` is False), as on the bundled SOL fixture. An empty list, a directory without files, or files that are empty once decompressed count as no statuses: the loader reports no count of status records, so this is judged from the inputs.

Historical adds of unknown type are taken as post-only. A post-only add never trades with a hypothetical order, so the guess never invents a fill, but it sets where the event runs inside its block, and so which historical events a simulated action lands before or after. No direction of bias is established. Load with `statuses` for exact order types (the bundled xyz:GOLD fixture has them).

**Evidence:** `NodeReport::adds_tif_guessed` in `src/node.rs`, [fidelity-node.md](fidelity-node.md#what-was-run) (the held-out node test ran with order statuses).

## `priority_fees_unpaid`

**Trigger:** some of the simulated window's block times are on or after the priority-fee launch (2026-04-13 00:00 UTC, `PRIORITY_FEES_LIVE_NS` in `src/sim.rs`; `assumptions["priority"]["window_vs_cutover"]` is `"after"` or `"straddles"`), and no `alo_rates` were supplied. Windows before the launch, such as the December 2025 Oxford data, never trigger this one; they get `priority_outside_fee_era` only if `alo_rates` were supplied.

Simulated orders pay no priority fee. GTC and IOC orders trade after the real takers of blocks where one paid a fee (known from node fills; in every block when the data does not say), and for 400 ms after a post-only order rests, only adds the data shows paying (`insertBefore`) go ahead of it: a lower bound on what goes ahead. In the node test, post-only orders that paid to go ahead took 23.3% of maker fill notional; a simulated order that pays nothing recovers 41% of the fills of one that paid, against 68% when it pays the same rate ([fidelity-paid.md](fidelity-paid.md)).

With `taker_rate_bps` above zero (`assumptions["priority"]["own_taker_rate_bps"]`), simulated IOC orders do pay, and each of the three `priority_` texts for windows after the launch says so: they arrive sooner by Hyperliquid's documented average, about 45 ms per bp, and rank among their block's real takers by rate, as if sent when those were ([priority-fees.md](priority-fees.md#taker-priority-ioc-orders)).

**Evidence:** [priority-fees.md](priority-fees.md#how-the-simulator-uses-the-rates), [fidelity-node.md](fidelity-node.md#what-this-does-not-show).

## `priority_rates_partial`

**Trigger:** as `priority_fees_unpaid`, but `alo_rates` were supplied and their block times are not known to span the simulated window: `assumptions["priority"]["alo_rates"]["covers_window"]` is False, or None (the rates are empty, so they have no block times), or the rates hold no post-only orders (`alo_rates["orders"]` is 0) even though their block times span the window.

Outside the rates' blocks, every real post-only order counts as unpaid, so fee-paying adds that the data does not show jumping stay behind a simulated order. Read `replica_cmds` for every replayed block.

**Evidence:** [priority-fees.md](priority-fees.md#how-the-simulator-uses-the-rates).

## `priority_rates_supplied`

**Trigger:** as `priority_fees_unpaid`, but `alo_rates` were supplied and their block times span the window (`covers_window` is True) and they hold at least one post-only order (`alo_rates["orders"]` above 0). In a window that straddles the launch, the rates and your own rate apply to the whole window, before the launch too.

Spanning the window is checked by block time only. An oid missing from the rates counts as unpaid (except an add the data shows jumping, which is placed by the lower bound), so the rates must cover the replayed blocks; modifies carry no rate and count as unpaid. With `alo_rate_bps` above zero the simulated post-only orders pay that rate, and fills of such orders have been checked against real ones on two hours of one evening only ([fidelity-paid.md](fidelity-paid.md)): 68.2% of real fill notional recovered, 70.2% at the exact place.

**Evidence:** [priority-fees.md](priority-fees.md#how-the-simulator-uses-the-rates), [priority-fees.md](priority-fees.md#limits), [README](../README.md#evidence).

## `priority_outside_fee_era`

**Trigger:** the whole simulated window is before the priority-fee launch (`window_vs_cutover` is `"before"`, as on the December 2025 Oxford data), yet `alo_rates` were supplied.

The simulator applies post-only priority wherever rates are given, whatever the block time. With `alo_rate_bps` above zero, each simulated post-only order that rests is charged the placement fee (`alo_priority_fees`, included in `pnl["fees"]` and `pnl["net"]`) and placed ahead of the orders at its level that rested less than 400 ms earlier and paid less, which in old data is nearly all such orders (on the Oxford fixture, one 0.001 BTC bid every 100 blocks at 1 bp went ahead of about 41 BTC). Hyperliquid had no priority fees then, so neither the fee nor the queue jump happened: read such a run as the 2026 rule applied to old data.

**Evidence:** `Simulator::with_alo_priority` in `src/sim.rs` (not gated by block time), [priority-fees.md](priority-fees.md#how-the-simulator-uses-the-rates).

## `outside_prices`

**Trigger:** a result of `hyperghost.outside.simulate` with at least one feed.

Outside prices reach the strategy by the receive times in the feed. Nothing in the data can confirm those: if the clock that stamped them ran behind the node's, the strategy sees prices too early and its result is too good. Record both on one machine. The text gives the longest time the strategy went on one message (`assumptions["outside"]["feeds"][name]["longest_silence_ms"]`): seconds on a busy market mean a hole in the recording. It also says how many messages were received before the venue stamped them and were moved to its time (`moved_rows`, `moved_max_ms`): more than a few mean the two clocks disagree. The same goes for blocks the node wrote before their own stamp (`blocks_moved`), which count as seen at the stamp.

When it names a number of blocks (`blocks_capped`), an order sent on those blocks would have landed before the node had written them. Prices there stop at the landing block, so nothing trades on a later one, but the Hyperliquid book the strategy reacts to is still too fresh: raise `latency` ([order-latency.md](order-latency.md)).

**Evidence:** [outside-prices.md](outside-prices.md#time), `python/tests/test_outside.py`.

## `hedge_at_the_touch`

**Trigger:** a result of `hyperghost.outside.simulate` with at least one `Hedge`.

**Bias:** mostly too kind. A hedge fills at the best quote when it arrives, up to the size shown, after a constant delay. Real delays grow when prices move, which is when you hedge. The size you took is offered again as soon as the feed has a new message. Deeper levels are not modeled, so a hedge larger than the touch is left partly unfilled instead of paying more. Both legs are added as one currency (USDC and USDT count the same), and funding, margin and moving money between venues are left out. Hedge fills have not been checked against real ones.

**Evidence:** none measured; the rules are in [outside-prices.md](outside-prices.md#hedges).
