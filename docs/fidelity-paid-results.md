# Held-out orders that paid a priority fee: results

Built by `scripts/fidelity_paid.py report` from `paid_sums_utc.json.gz`. Intervals: 95% percentile bootstrap over five-minute UTC clock buckets of add time, shared by all coins and parts (2,000 draws). USD at each order's limit price. The perps are BTC, ETH and SOL.

## Placement rule against the node's own placements (no fills)

| | Orders that paid | Went ahead of someone | Rule gives the same place | of those that went ahead | Same, ages not cut to whole ms |
|---|---:|---:|---:|---:|---:|
| BTC | 681,729 | 502,690 | 681,374 (99.948%) | 502,361 (99.935%) | 680,756 |
| ETH | 276,479 | 214,358 | 276,291 (99.932%) | 214,191 (99.922%) | 275,967 |
| SOL | 268,213 | 146,484 | 268,120 (99.965%) | 146,401 (99.943%) | 267,914 |
| perps | 1,226,421 | 863,532 | 1,225,785 (99.948%) | 862,953 (99.933%) | 1,224,637 |

## Held-out fills, perps, by what the order paid

| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Twin / exact | Over-fill | False fills | Same queue place |
|---|---:|---:|---:|---|---|---|---:|---:|---:|
| Paid and went ahead (`insertBefore`) | 780,042 | 15,464 | 93,396,115 | 68.2% [64.2, 71.5] | 70.2% [66.5, 73.4] | 97.0% [96.1, 97.8] | 0.1% | 21 of 764,578 | 69.4% |
| Paid, nothing to go ahead of | 332,830 | 4,716 | 42,266,236 | 60.1% [54.7, 64.8] | 63.2% [57.9, 67.9] | 95.2% [91.3, 97.7] | 0.0% | 1 of 328,114 | 67.6% |
| Post-only, paid nothing | 4,194,015 | 25,276 | 191,597,011 | 73.7% [66.2, 81.5] | 74.6% [67.4, 82.1] | 98.8% [98.1, 99.2] | 0.0% | 0 of 4,168,739 | 69.0% |
| GTC that came to rest | 16,531 | 2,437 | 43,580,887 | 16.1% [10.3, 22.9] | 16.1% [10.3, 22.9] | 100.0% [100.0, 100.0] | 0.0% | 0 of 14,094 | 96.6% |
| **All held-out orders** | 5,323,418 | 47,893 | 370,840,248 | 64.0% [57.6, 70.0] | 65.3% [59.2, 71.2] | 97.9% [97.1, 98.5] | 0.0% | 22 of 5,275,525 | 69.1% |

## Paid and went ahead (`insertBefore`), by coin

| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Twin / exact | Over-fill | False fills | Same queue place |
|---|---:|---:|---:|---|---|---|---:|---:|---:|
| BTC | 452,048 | 10,259 | 79,288,154 | 68.3% [63.6, 72.2] | 70.3% [65.8, 73.9] | 97.2% [96.2, 98.0] | 0.0% | 17 of 441,789 | 63.2% |
| ETH | 199,171 | 4,084 | 12,573,691 | 69.2% [62.4, 75.2] | 71.9% [65.7, 77.6] | 96.2% [93.6, 97.8] | 0.1% | 2 of 195,087 | 76.9% |
| SOL | 128,823 | 1,121 | 1,534,270 | 54.5% [47.9, 59.8] | 55.1% [48.9, 60.3] | 98.9% [96.8, 100.6] | 0.3% | 2 of 127,702 | 80.0% |

## Controls: the same orders with another fee, perps

| Twin pays | Fill recall, went ahead | Fill recall, all that paid | Over-fill, all that paid | False fills | Queue ahead, twin / real |
|---|---|---|---:|---:|---:|
| nothing | 41.3% [33.8, 48.5] | 42.6% [35.9, 49.2] | - | - | 2.04 |
| what the order paid | 68.2% [64.2, 71.5] | 65.7% [61.8, 69.3] | 0.0% | 22 | 1.06 |
| 100 bp | 294.2% [263.5, 333.1] | 277.7% [248.5, 319.6] | 198.5% | 99,891 | - |

## Paid and went ahead, perps, by how the order ended

| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Same queue place |
|---|---:|---:|---:|---:|---:|---:|
| filled | 8,986 | 8,986 | 75,454,534 | 84.3% | 86.9% | 86.0% |
| canceled | 770,841 | 6,474 | 17,938,099 | 0.3% | 0.0% | 69.2% |

## Paid and went ahead, perps, by queue ahead at add (USD)

| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Same queue place |
|---|---:|---:|---:|---:|---:|---:|
| 0 | 57,791 | 6,091 | 10,154,955 | 51.8% | 52.3% | 89.3% |
| 0-10k | 106,223 | 4,370 | 17,015,071 | 59.7% | 60.7% | 84.9% |
| 10k-100k | 231,594 | 3,149 | 33,434,796 | 67.6% | 71.0% | 73.8% |
| 100k-1M | 354,474 | 1,814 | 32,267,808 | 78.6% | 80.3% | 59.5% |
| >1M | 29,960 | 40 | 523,485 | 50.3% | 53.4% | 60.3% |

## Paid and went ahead, perps, by rate paid

| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Same queue place |
|---|---:|---:|---:|---:|---:|---:|
| <=0.001bp | 505,237 | 2,597 | 45,482,785 | 71.1% | 72.5% | 62.1% |
| 0.001-0.01bp | 168,491 | 2,833 | 21,414,496 | 69.7% | 73.1% | 78.8% |
| 0.01-0.05bp | 85,311 | 5,894 | 19,846,624 | 63.6% | 66.1% | 88.3% |
| >0.05bp | 21,003 | 4,140 | 6,652,211 | 57.2% | 57.7% | 95.8% |

## Share of all maker fill notional, perps

| Orders | Share |
|---|---:|
| held out gtc | 11.4% |
| held out jumped | 21.0% |
| held out paid back | 9.5% |
| held out unpaid | 43.1% |
| not eligible other | 8.5% |
| one block jumped | 2.3% |
| one block other | 4.3% |
