# Held-out fill test on node data: results

Built by `scripts/fidelity_node.py report` from `node_sums_utc.json.gz`. Intervals: 95% percentile bootstrap over five-minute UTC clock buckets of add time, shared by all coins and parts (2,000 draws). USD at each order's limit price.

## Windows

| Window | Coin | Statuses | Adds | Eligible | Crossed | Paid-priority adds | One-block | Maker traded (USD) |
|---|---|---|---:|---:|---:|---:|---:|---:|
| BTC_20261216_a | BTC | yes | 1,923,174 | 1,438,358 | 10 | 272,858 | 210,849 | 204,618,164 |
| BTC_20261216_b | BTC | yes | 1,485,045 | 1,092,755 | 6 | 229,917 | 162,018 | 179,437,494 |
| ETH_20261216_a | ETH | yes | 828,199 | 637,574 | 1 | 122,720 | 66,821 | 23,152,777 |
| ETH_20261216_b | ETH | yes | 601,777 | 459,283 | 0 | 91,677 | 50,597 | 19,620,879 |
| GOLD_20261217 | xyz:GOLD | yes | 86,331 | 81,135 | 0 | 1,743 | 3,453 | 262,496 |
| SOL_20261216_a | SOL | yes | 662,256 | 529,090 | 2 | 88,692 | 44,295 | 13,018,627 |
| SOL_20261216_b | SOL | yes | 479,566 | 386,336 | 1 | 57,797 | 35,309 | 4,873,819 |

## Recall

| | Fill recall (USD) | Exact-place recall | Pessimistic window | Order recall | False fills | Traded orders | Real fill (USD) |
|---|---|---|---|---|---|---:|---:|
| BTC | 60.1% [49.3, 69.2] | 63.2% [53.2, 71.6] | 57.8% [46.9, 67.5] | 75.7% | 0 of 2,507,714 | 23,383 | 238,912,121 |
| ETH | 55.7% [47.5, 62.9] | 60.5% [52.1, 67.4] | 50.4% [41.4, 58.3] | 61.0% | 0 of 1,091,804 | 5,052 | 26,076,373 |
| SOL | 78.8% [57.3, 84.6] | 79.8% [60.1, 85.0] | 78.2% [55.5, 84.2] | 58.5% | 0 of 911,429 | 3,994 | 12,455,639 |
| xyz:GOLD | 23.9% [5.4, 40.8] | 26.2% [8.2, 41.9] | 21.3% [3.1, 38.0] | 25.0% | 0 of 80,911 | 224 | 257,383 |
| **BTC+ETH+SOL** | 60.5% [52.1, 68.8] | 63.7% [55.8, 71.2] | 58.1% [49.4, 66.7] | 71.3% | 0 of 4,510,947 | 32,429 | 277,444,133 |

## By time in force (BTC+ETH+SOL)

| | Fill recall | Exact-place | Order recall | Real fill (USD) | Orders |
|---|---|---|---|---:|---:|
| alo | 68.8% [61.3, 76.7] | 72.5% | 70.0% | 233,863,246 | 4,526,845 |
| gtc | 16.1% [10.2, 22.8] | 16.1% | 86.5% | 43,580,887 | 16,531 |

## By fate (BTC+ETH+SOL)

| | Fill recall | Exact-place | Order recall | Real fill (USD) | Orders |
|---|---|---|---|---:|---:|
| filled | 68.4% [59.9, 75.5] | 72.0% | 87.6% | 245,352,547 | 26,385 |
| canceled | 0.0% [0.0, 0.0] | 0.0% | 0.0% | 31,233,240 | 4,502,743 |
| live | 0.0% [0.0, 0.0] | 0.0% | 0.0% | 858,346 | 14,248 |

## By queue ahead at add (USD) (BTC+ETH+SOL)

| | Fill recall | Exact-place | Order recall | Real fill (USD) | Orders |
|---|---|---|---|---:|---:|
| 0 | 38.0% [28.1, 48.4] | 44.5% | 42.1% | 20,146,082 | 199,570 |
| 0-10000 | 48.5% [43.7, 53.9] | 52.0% | 62.6% | 37,561,262 | 749,650 |
| 10000-100000 | 64.3% [57.3, 70.8] | 69.3% | 74.5% | 69,064,832 | 1,110,209 |
| 100000-1000000 | 67.1% [55.1, 76.5] | 69.2% | 80.7% | 131,487,277 | 2,073,244 |
| >1000000 | 48.6% [21.8, 75.5] | 48.7% | 82.8% | 19,184,681 | 410,703 |

## Timing and out of reach (BTC+ETH+SOL)

- Orders both the real order and its twin filled: 23,108; first fill in the same block: 93.5%; twin earlier: 3.
- Twins placed ahead of the real order's place at the end of the add block: 379; false fills among them: 0.
- Share of all maker fill notional: held-out-eligible orders 63.9%, post-only adds that paid a priority fee (`insertBefore`, not held out) 23.3%, orders added and removed in one block 4.3%.

