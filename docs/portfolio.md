# Several markets in one account

`hyperghost.portfolio.Portfolio` runs one strategy over several recordings in
one pass, with maker and taker orders in every market and one position per
market. Hooks add what an account has around it: margin, funding prices, halts,
a TWAP, stops, liquidation. Everything is simulated on recordings you supply.
Nothing here connects to an exchange or signs or sends an order.

Orders fill by the same engine as [`simulate`](usage.md). On 24 random runs of
BTC and SOL (31,059 fills) the two gave the same fills. The hooks are different:
they follow the exchange's public documentation, are tested on made-up inputs,
and have **not been compared with a real account**.

```python
import hyperghost
from hyperghost.portfolio import Portfolio
from hyperghost.portfolio_margin import Margin
from hyperghost.twap import Twap

sol = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())

def mark(market, ts_ns):
    bids, asks = desk.depth(market)
    return (bids[0][0] + asks[0][0]) // 2

# 5,000 USDC, SOL at up to 20x. Money is in ticks times lots: 10**6 to a dollar here.
margin = Margin({"cross": 5_000_000_000}, {"SOL": "cross"}, {"SOL": ((0, 20),)}, mark)
twap = Twap("SOL", "bid", 6_000, 300)  # 60 SOL over five minutes
desk = Portfolio([sol], latency=2, hooks=(margin, twap))

desk.step()
twap.start(desk)
while desk.step():
    pass
print(desk.positions["SOL"], twap.remaining)  # 6000 0
print(float(margin.health(desk, "cross").equity) / 1e6)
```

## Rules to know first

- **Prices are integer ticks and sizes integer lots.** `desk.decimals("SOL")`
  gives the decimals of both, here `(4, 2)`.
- **A step is one block time.** Every market with a block at that time moves
  first, then you decide. `desk.updated` names the markets that moved. The book
  of any other market is as old as `desk.observed[market][0]`.
- **Latency counts blocks of the order's own market**, as in `simulate`.
- **The recordings must cover the same period.** Nothing checks that. Stop at
  your own cutoff when one ends early.
- **Fees are not in the cash of `Margin`.** Post them, and funding payments,
  with `margin.post(market, amount)`.
- **Hooks run in the order given.** Put `Margin` before a hook that sends
  orders. A hook refuses an order by raising `portfolio.Refused`; the TWAP, the
  stops and the liquidator note the refusal and go on. Any other error stops
  the run, and the instance can't be used again.
- **Send orders from `on_clock`, not `on_block`.** While `on_block` books the
  fills, some hooks still hold cash that those fills spent, so orders are
  refused there. An order sent from inside `before_submit` is refused too. One
  sent from `on_submit` is allowed, but that hook must catch its own `Refused`.

`desk.fork()` copies the whole run between two steps, hooks and queue positions
included, so two choices can be compared from one moment.

## Hooks

| Question | Module |
|---|---|
| Do I have the margin for this order, cross or isolated, with tiers? | `portfolio_margin.Margin` |
| What were the oracle, mark and funding when I decided, by receipt time? | `reference_tape.ReferenceTape` |
| What do my strategies do to each other in one book? | `competition.Competition` |
| Can a spot leg be funded without borrowing? | `spot.SpotReplay`, `spot.CashAccount` |
| How does an exchange-style TWAP fill? | `twap.Twap` |
| What does a scheduled cancel save when I lose the connection? | `deadman.DeadMan` |
| What if the market halts, changes its tick or settles? | `lifecycle.Lifecycle` |
| When do my stops and take-profits trigger, and at what price? | `conditional.Triggers` |
| What happens after a margin breach? | `liquidation.Liquidator` |
| Which fee tier am I in, day by day, and what did priority cost? | `rolling_fees.RollingFees` |
| Why did this order fill, wait or get rejected? | `execution_trace.Trace` |

`portfolio_stress.stress` is a function, not a hook: joint shocks to prices,
funding, collateral and depth at the current step, without changing the run.
Call it from `on_clock`, once the block's fills are booked.

## Where they are simpler than the exchange

- Participants in a `Competition` never trade with each other. One's taker order
  passes the other's quote.
- `Twap` uses fixed 30-second slots from the first midpoint, without the
  exchange's random timing.
- `Margin` gives no offset between markets and does not round as the exchange
  does.
- `Liquidator` sends its orders at the limits you give and reports when the
  backstop would step in. It does not make up a backstop fill.
- An order worth under $10 at its limit is rejected, liquidation orders
  included.

## Tools that stand alone

These take plain records, need no `Portfolio`, and are tested on made-up inputs.

| Question | Module |
|---|---|
| What was a basket, calendar spread or constant-maturity contract worth, with the weights known then? | `synthetic` |
| Which prices, sizes and priority fees are best over my scenarios, within an inventory limit? | `quote_optimizer` |
| Given the queue ahead now, how likely is a fill before a cancel? | `queue_survival` |
| Order flow, imbalance and microprice per block? | `order_flow` |
| Which venue moves first, and was the gap tradable at my delay? | `discovery` |
| Pass the [native block feed](native-feed.md) to several local processes? | `frame_ring` |

`queue_survival` describes orders as their owners managed them. It does not say
what an order that is never canceled would have done.

Each module's [API entry](api.md) has its inputs and units.
