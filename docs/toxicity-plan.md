# M17 analysis plan: maker fill toxicity by taker type

Committed before any hour has been run for this study. Anything done differently later is listed in the report under "Deviations from the plan", with the reason. Nothing in this file is edited after the first hour is run; corrections go in a dated addendum at the end.

Data: Albers, Cucuringu, Howison, Shestopaloff, Oxford L4 dataset, doi:10.5281/zenodo.18184441, CC BY 4.0. Sample: the 681 coin-hours of M9 (`docs/m9-hours.tsv`, status `ok`), each reconciled and passing `sim::validate_queue_model` first. Inference: M9's (wild cluster bootstrap-t, Webb weights, null imposed, delete-one-day pseudo-values, days as clusters, 9,999 draws), Holm across the family of primary tests, two-sided. A test that does not reject is reported as "no detectable difference at this sample size", with the interval, never as "no difference".

## Question

Which takers are expensive for makers to trade with? Every maker fill that happened is split by what the data says about the order that took it, and the maker's markout is compared across the splits.

## Unit and fields

A **maker fill** is one trade: a resting order filled by an aggressing order. A **taker execution** is every trade of one taker oid in one block. Only fields the parser already reads are used: the trade's price, size, block time, maker side, taker oid, and whether the taker carries a `twap_id`. No wallet address, user id or label of any kind is read or stored.

Each maker fill gets three tags, all from its taker execution:

- **TWAP**: the taker is a TWAP slice (`twap_id` present) or not.
- **Size**: the taker execution's traded notional in USD (sum of price times size over its trades in the block), in four buckets: under $1,000; $1,000 to $10,000; $10,000 to $100,000; $100,000 and over. Executed size, not order size: it is what the book saw, and the unfilled rest of an IOC order is not a fill.
- **Levels**: the number of distinct prices the taker execution traded at: 1, 2, 3 or more.

TWAP slices are sized by their schedule, not by the trader in the moment, so the size and levels splits use non-TWAP fills only. The TWAP split uses all fills.

## Outcome

Markout of maker fills as in M9: maker profit against the mid after the first block at or past the fill's time plus h, for h = 1, 10 and 60 s; ratio of sums per side (profit over notional), then the mean of the bid and ask sides (side-balanced, in bps). The mid at block end (h = 0) is reported but not tested.

## Primary tests (27, Holm-adjusted together)

Per coin c (BTC, ETH, SOL) and h in {1, 10, 60} s:

1. **D_twap(c, h)** = markout of fills against TWAP slices minus markout of fills against non-TWAP takers.
2. **D_size(c, h)** = markout of non-TWAP fills whose taker execution is $10,000 or more minus those under $1,000. The two top buckets are merged for the test so that each side of each day has fills; all four buckets are reported.
3. **D_levels(c, h)** = markout of non-TWAP fills whose taker execution crossed 2 or more prices minus those that traded at 1 price. All three buckets are reported.

A negative D means makers do worse against the first group (it is more toxic). The intuition that large and multi-level takers are more informed, and TWAP slices less so, is the hypothesis being tested, not an assumption: both signs are reported as found.

## Reported without tests

Per coin and pooled: the share of maker notional in every bucket of every split, and the side-balanced markout of every bucket at h = 0, 1, 10, 60 s, each with an interval.

## Limits stated in the report

- A multi-level taker moves the mid by removing levels, so part of its markout is the taker's own impact. From the maker's side that is the cost; it is not separated from information.
- Executed notional depends on the book's depth at the time: a large order into a thin book is a small execution. The size split is of executions, not of intentions.
- Several taker oids can belong to one trader splitting an order; the data used here cannot join them and the study does not try.
- Markouts are before fees and rebates.

## Report

`docs/toxicity.md`: every number from one script over committed per-hour sums, the Holm-adjusted tests, deviations, limits and reproduction.
