# Held-out orders that paid a priority fee: results

Built by `scripts/fidelity_paid.py report` from `paid_sums.json.gz`. Intervals: 95% percentile bootstrap over five-minute buckets of add time (2,000 draws). USD at each order's limit price. The perps are BTC, ETH and SOL.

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
| Paid and went ahead (`insertBefore`) | 780,042 | 15,464 | 93,396,115 | 68.2% [64.7, 71.2] | 70.2% [66.8, 73.1] | 97.0% [96.2, 97.8] | 0.1% | 21 of 764,578 | 69.4% |
| Paid, nothing to go ahead of | 332,830 | 4,716 | 42,266,235 | 60.1% [55.0, 64.5] | 63.2% [58.1, 67.3] | 95.2% [91.4, 97.6] | 0.0% | 1 of 328,114 | 67.6% |
| Post-only, paid nothing | 4,194,015 | 25,276 | 191,597,011 | 73.7% [67.1, 79.9] | 74.6% [68.3, 80.6] | 98.8% [98.1, 99.3] | 0.0% | 0 of 4,168,739 | 69.0% |
| GTC that came to rest | 16,531 | 2,437 | 43,580,887 | 16.1% [10.8, 22.4] | 16.1% [10.8, 22.4] | 100.0% [100.0, 100.0] | 0.0% | 0 of 14,094 | 96.6% |
| **All held-out orders** | 5,323,418 | 47,893 | 370,840,248 | 64.0% [59.5, 67.8] | 65.3% [60.9, 68.9] | 97.9% [97.2, 98.5] | 0.0% | 22 of 5,275,525 | 69.1% |

## Paid and went ahead (`insertBefore`), by coin

| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Twin / exact | Over-fill | False fills | Same queue place |
|---|---:|---:|---:|---|---|---|---:|---:|---:|
| BTC | 452,048 | 10,259 | 79,288,154 | 68.3% [64.0, 71.9] | 70.3% [66.1, 73.8] | 97.2% [96.3, 98.0] | 0.0% | 17 of 441,789 | 63.2% |
| ETH | 199,171 | 4,084 | 12,573,692 | 69.2% [63.5, 74.2] | 71.9% [67.0, 76.4] | 96.2% [93.3, 98.0] | 0.1% | 2 of 195,087 | 76.9% |
| SOL | 128,823 | 1,121 | 1,534,270 | 54.5% [48.0, 59.6] | 55.1% [48.5, 60.4] | 98.9% [96.8, 100.5] | 0.3% | 2 of 127,702 | 80.0% |

## Controls: the same orders with another fee, perps

| Twin pays | Fill recall, went ahead | Fill recall, all that paid | Over-fill, all that paid | False fills | Queue ahead, twin / real |
|---|---|---|---:|---:|---:|
| nothing | 41.3% [34.6, 47.4] | 42.6% [36.0, 48.4] | - | - | 2.04 |
| what the order paid | 68.2% [64.7, 71.2] | 65.7% [62.0, 68.8] | 0.0% | 22 | 1.06 |
| 100 bp | 294.2% [266.9, 330.1] | 277.7% [249.9, 315.8] | 198.5% | 99,891 | - |

## Paid and went ahead, perps, by how the order ended

| | Orders | Traded | Real fills (USD) | Fill recall | Exact place | Same queue place |
|---|---:|---:|---:|---:|---:|---:|
| filled | 8,986 | 8,986 | 75,454,534 | 84.3% | 86.9% | 86.0% |
| canceled | 770,841 | 6,474 | 17,938,100 | 0.3% | 0.0% | 69.2% |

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
