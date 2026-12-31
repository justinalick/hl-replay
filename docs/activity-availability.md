# Activity-weighted feed availability

Run `python -m hyperghost.availability --ms 500` on the bundled SOL
recording. The later node write (diffs or fills) is at least 500 ms
behind the block in 1,880 of 10,000 blocks carrying 273711.46413 of
969736.67623 maker-side notional. This is a recording diagnostic.
Node writes exclude processing time. A delayed trade is not a lost fill.

Use --market, --diffs and --fills with local raw node streams, or add
--trace decisions.jsonl --reader rust to score decision age and eligibility
from the first generation of a decision trace. Provide --first and --last
for the exact inclusive scheduled heights with any external input.
Supply UTC node timestamps such as `2026-12-16T19:16:30` or
`2026-12-16T19:16:30.12Z`. Fractions take one to nine digits and may
end in `Z`. Block times must agree to the nanosecond across streams.
When a trace supplies `recorded_chain`, it must match the node block time
at that height. The replay clock `chain` is synthetic. Older traces without
`recorded_chain` can only be matched by height.
Trace rejection and crossed books count as ineligible. Missing decisions
remain in the denominator. Reasons overlap. Unavailable counts their union.
The longest episode is measured in consecutive heights, earliest on ties.

For outages use hyperghost.availability.score(first, last, limit_ns,
ages, tape, rejected=heights, desk=executions) with an independent tape.
Supply integer nanosecond ages by height and map each tape height to a
list of (stable execution ID, price, positive size) tuples. Use decimal
strings, one market, one maker record per public print and an account
and order scoped ID for private executions. Keep private inputs local.
A known empty list means zero activity. Omit a height for unknown coverage.
Counts and values are observed subtotals. Shares return null for incomplete
coverage or a zero denominator. Desk coverage is independent of tape coverage.
Use bounded reporting windows since the scorer indexes unique executions.
