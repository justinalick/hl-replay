# P1.5 Trace an exchange order and cancel timing

Run this with the installed Python package and its recorded fixtures.

```sh
python -m hl_replay explain-order --fixture BTC --options '{"oid":253900105335}'
```

Expect 1.3856 BTC executed. Send times alone cannot identify a preventable fill.

**05 • Cancel races.** `explain_order.explain_order` traces one exchange ID, phase, sequence, remaining quantity and queue ahead at the end of touched timestamps. Optional cancel_ns must already be on the exchange clock. A send before a print cannot establish arrival. Resolve replacement IDs separately. Ambiguous generations fail.
