# Margin scenario checks

Use the market_history example to construct the rule and history, then
evaluate before closing the history.

    from hyperghost.admission import RiskCut, check
    cut = RiskCut(r.key, "USD", "cross", 0, 100, 10, 100, None, 0, 0)
    result = check(h, r, 10, 100, cut, 9, 100)
    assert result.allowed and result.free == 10

Pass signed integer lots, prices in quote atoms per lot and marked collateral
in the same atoms. Select exactly one pool. Other margin includes all other
committed requirements in that pool. Exclude the candidate. Supply its fee
cost conservatively. Track reducing_reserved in lots across strategies.
An order without reduce_only is checked as if those reductions fill first,
so whatever they leave it to open needs margin and open interest.
Repeat check with phase="fill" and a fresh cut for each partial execution,
using actual execution price and excluding this order from reservations.
Use result.lots only when allowed. A fenced or unknown result blocks admission.

The scenario applies the tier leverage cap to total resulting notional
and integrates half the reciprocal maximum leverage through each tier.
See [margin tiers](https://hyperliquid.gitbook.io/hyperliquid-docs/trading/margin-tiers).
OI assumes every opening lot adds gross exposure at mark. Pure reductions
can proceed under a deficit. This conservative model omits portfolio margin,
venue rounding, liquidation and counterparty-specific changes to OI.
The caller owns snapshot freshness and concurrency.
