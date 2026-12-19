# How much displayed size can I cross?

Use an installed Python wheel containing this feature. For the Rust CLI, enable the analytics feature when installing with Cargo.

```python
import hl_replay as hl
r = hl.OxfordReplay(*hl.fixture_paths())
print(r.cost("buy", time_ns=1764547207612373282, size="0.002")["vwap"])
```

The recorded BTC fixture returns 90295. This is the visible book at the source timestamp. It cannot guarantee an execution after network delay.

## Try a synthetic budget limit

```sh
hl-replay cost --demo SOL --side buy --quote-budget 50000 --limit-bps 20 --fee-bps 3 --json
```

The synthetic SOL example fills 499.49, spends 49,999.898 before fees, leaves 0.102 and stops at lot rounding. The estimated fee is 14.9999694 in quote units. If fees must fit inside the cash balance, reserve them separately. Check stop and residual before interpreting VWAP.

```python
import hl_replay as hl

book = {"market":"X","sz_decimals":0,"bids":[["99","2"]],
        "asks":[["101","2"],["102","3"]]}
print(hl.cost("buy", book=book, size=4, fee_bps=3))
r = hl.OxfordReplay(*hl.fixture_paths())
print(r.cost("buy", time_ns=1764547207612373282, size="0.002"))
```

Pass the same JSON object to `--book FILE`. Optional `time_ns` is an unsigned decimal string. Each price level occurs once per side. The replay method takes exactly one source timestamp or node block height. A request after the tape can return the last available snapshot. Check the returned timestamp. Oxford has incomplete initial visibility.

- Supply exactly one of `--size` and buy-only `--quote-budget`. An absolute `--limit` or integer `--limit-bps` from mid protects price. The request uses exact decimal strings on the perpetual price and size grids. Quote budgets have six decimals. Invalid grids fail. This calculation does not validate submission rules such as minimum order value.
- The Rust walk reads levels in price order, using widened tick-lot products, doubled mid and integer division for affordable lots. It never changes the book. Capacity bands measure all displayed liquidity within 1, 5, 10 and 25 bp of mid independently of the requested order.
- Cost in bp is 10,000 times signed VWAP deviation divided by reference. Buy sign is +1 and sell sign is −1. Fee estimates and ratios use floating point. One-sided books lack mid metrics. Empty walks lack VWAP. Hidden liquidity, arrival delay and reactions are outside the snapshot.

**Acceptance.** In the example book, four units cost 406 at 101.5, or 150 bp over mid. Fees are 0.1218. Limit 101 leaves two units. Budget 250 leaves 48. The tests mirror sells and reject ambiguous, zero and fractional whole-lot requests.
