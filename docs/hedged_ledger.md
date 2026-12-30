# Consolidated hedged performance

Use hyperghost.hedged_ledger.Ledger for a linear, initially flat portfolio.
Each instrument is a (venue, collateral currency, market) tuple. Convert
contract lots to signed base units with the contract multiplier first.
Cash is the synthetic trading cash leg plus opening collateral and flows.
This is marked equity accounting, not a withdrawable-margin balance.

    from hyperghost.hedged_ledger import Ledger, summary
    ledger = Ledger("USD", {("HL", "USDC"): 1000})
    ledger.snapshot(0, {}, {"USDC": 1})
    key = ("HL", "USDC", "SOL")
    ledger.trade("maker1", 1, key, 2, 100, fee="-0.02", priority="0.01")
    ledger.snapshot(2, {key: 101}, {"USDC": 1})
    assert str(summary(ledger.series)["net"]) == "2.01"

Use unique posting keys across all legs and pass records in economic time
order. Duplicate keys are idempotent only for the exact same posting.
Do not let economic execution times reveal fills to the strategy before
acknowledgment. Post hedge(key, fill, currency, market) once per execution
from depth_hedge. Slippage is embedded in price. A negative fee is a rebate.
Use signed funding, paired internal transfers and explicit paid and received
conversion legs. Keep opening and closing balances in the same portfolio.
Supply fresh marks and reporting units per currency on each snapshot.
Missing rates or marks leave equity unknown. No historical backfill.
A missing interior mark prevents reporting complete drawdown.

summary decomposes net change into opening-balance FX revaluation and
changes to each cash category and inventory at closing FX. Internal
transfers net to zero. Inspect Point.accounts for native balances.
from_simulation(sim, ccys, market, reporting, fx, end_ns=...) imports
outside.simulate terminal results in one common underlying. Use a horizon
at or after both the final block receipt (`sim.assumptions["outside"]["last_seen_ns"]`)
and the latest hedge answer (`sim.hedges["known_ns"].max()` when present).
The adapter rejects earlier timestamps. Total fees already include placement charges.
Terminal snapshots cannot capture intraperiod drawdown.

For aligned scenario series, pass {delay: ledger.series} to break_even
or {strategy: ledger.series} to walk_forward(paths, train, test).
The former stops at the first nonpositive or incomplete result. The latter
uses trailing intervals to select a strategy and the next disjoint intervals
for evaluation. Ties follow insertion order. Use identical starting capital
and independent fixed-policy paths. Switch costs are not inferred.
