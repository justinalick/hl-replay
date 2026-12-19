# Local fills review

Use a Python wheel with review support or install the Rust CLI with `--features analytics`. Example rows below are synthetic.

## P0 • 02 • What did execution actually cost?

```sh
printf '%s\n' '[{"coin":"X","side":"B","parent":"a","oid":1,"tid":2,"px":"101","sz":"6","fee":"0.60","feeToken":"USDC","crossed":true}]' > fills.json
printf '%s\n' 'coin,side,parent,target,decision_px,deadline_px,quote' 'X,buy,a,10,100,103,USDC' > intent.csv
hl-replay review --fills fills.json --intent intent.csv --json
```

After `import hl_replay as hl`, use `hl.review("fills.json", intent="intent.csv")` or lists of dictionaries. Each file accepts a JSON array or headered CSV. Monetary inputs are decimal strings. Use one account per invocation. Side is B/buy or A/sell. A negative fee is a rebate. Optional crossed is true for takers and false for makers. Absent liquidity flags are counted as unknown.

Identity is (coin, tid, oid). Exact duplicate rows are counted once. A changed duplicate, invalid row, ambiguous intent, unmatched parent or overfill aborts the report. Fix the source and rerun. Fill-only input groups by coin and side. Parent analysis requires the same explicit parent on both files. Never infer parent intent from adjacent executions. An intent without fills is retained. One-based row references replace raw IDs. The report omits addresses and orders but includes market, execution amounts and fee assets. Inspect stdout before sharing.

Signed execution cost is signed gross less signed decision value of executed quantity. Residual cost is signed unfilled quantity times deadline minus decision price. Shortfall includes both plus quote fees. Divide by intended decision notional for bp. Nonzero fees in other assets disable quote totals. Missing deadline on an incomplete order disables total shortfall. Largest positive cost component is reported when all components are known. No opening inventory or realized PnL is inferred.

**Acceptance.** Execution costs 6, residual costs 12, fees cost 0.60, and the total is 18.60 or 186 bp. Remove the deadline to get partial cost 6.60 and null total. A full fill needs no deadline.

For time-aligned diagnostics, use `hl.review(fills, replay=your_replay, horizon_ms=1000, tolerance_ms=500)` on a single matching coin with exchange `time` in milliseconds. The pre-fill mid strictly precedes the recorded millisecond. The forward mid is the first at or after the target. Stale or unavailable marks are null. Effective spread is twice signed fill deviation from the pre-fill mid, in bp. Markout uses signed future-mid change relative to fill price. Neither identifies exact arrival.

```sh
# Use an archive made by hl-replay extract, with fills for its market
printf '%s\n' '{"kind":"archive","archive":"local-archive","coin":"SOL"}' > source.json
python -m hl_replay review --source source.json --options '{"fills":"sol.json"}'
```
