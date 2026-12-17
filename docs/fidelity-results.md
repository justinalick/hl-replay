# Fidelity results

120 coin-hours on 10 days. Intervals: 95%, wild cluster bootstrap-t, days as clusters.

| | Orders | Filled | P1 fill recall (USD) | Exact-place recall | Order recall | False-fill rate | Disagreement |
|---|---|---|---|---|---|---|---|
| BTC | 799,992 | 6,555 | 61.1% [51.5, 70.7] | 68.5% [59.0, 78.0] | 78.0% [76.2, 79.8] | 0.0% | 0.2% [0.2, 0.2] |
| ETH | 799,984 | 5,210 | 60.2% [51.1, 69.4] | 66.5% [57.9, 75.1] | 56.6% [52.4, 60.7] | 0.0% | 0.3% [0.3, 0.3] |
| SOL | 799,986 | 5,786 | 63.2% [57.3, 69.1] | 67.8% [62.4, 73.1] | 52.6% [49.3, 55.8] | 0.0% | 0.3% [0.3, 0.4] |
| Pooled | 2,399,962 | 17,551 | 61.2% [55.3, 67.1] | 67.6% [61.7, 73.5] | 63.3% [61.7, 64.8] | 0.0% | 0.3% [0.2, 0.3] |

## Reliability by queue ahead at add (pooled)

| Ahead (USD) | Orders | Real fill rate | Predicted fill rate | P1 fill recall (USD) |
|---|---|---|---|---|
| 0 | 65,934 | 2.4% | 0.6% | 35.0% [23.6, 46.4] |
| (0, 10k] | 350,009 | 0.8% | 0.5% | 46.8% [38.0, 55.5] |
| (10k, 50k] | 196,449 | 1.6% | 1.0% | 58.5% [49.8, 67.1] |
| (50k, 250k] | 691,856 | 0.8% | 0.6% | 61.9% [53.8, 70.0] |
| (250k, 1M] | 806,833 | 0.5% | 0.4% | 69.3% [61.1, 77.4] |
| > 1M | 288,881 | 0.2% | 0.1% | 69.8% [51.2, 88.4] |

## By fate (pooled)

| | Orders | Filled | P1 fill recall (USD) | Order recall | False-fill rate |
|---|---|---|---|---|---|
| filled | 13,080 | 13,080 | 71.1% [65.0, 77.2] | 84.9% [83.8, 85.9] | n/a |
| canceled | 2,374,927 | 4,463 | 0.0% [-0.0, 0.0] | 0.0% [-0.0, 0.1] | 0.0% |
| live | 11,955 | 8 | 0.0% | 0.0% | 0.0% |

## By time in force (pooled)

| | Orders | Filled | P1 fill recall (USD) | Order recall | False-fill rate |
|---|---|---|---|---|---|
| alo | 2,354,069 | 16,230 | 64.3% [58.1, 70.5] | 61.7% [60.1, 63.3] | 0.0% |
| gtc | 45,893 | 1,321 | 19.5% [8.5, 30.4] | 82.7% [78.3, 87.0] | 0.0% |

## Placement, timing, invisible queue, one-block orders

| | BTC | ETH | SOL | Pooled |
|---|---|---|---|---|
| Twin placed with the real queue ahead | 42.7% | 47.6% | 56.5% | 48.9% |
| Twin placed behind more | 57.1% | 51.7% | 43.4% | 50.8% |
| Queue seen by a window 30 min later | 99.9% [99.8, 99.9] | 99.8% [99.8, 99.9] | 99.4% [99.1, 99.7] | 99.8% [99.7, 99.9] |
| Orders whose fills change with it | 0 of 388,149 | 0 of 385,065 | 0 of 382,043 | 0 of 1,155,257 |
| Maker fills to one-block orders (USD) | 6.9% [4.5, 9.3] | 6.1% [4.6, 7.7] | 4.1% [2.9, 5.4] | 6.4% [4.6, 8.3] |

First fill, among 11,102 orders both filled: same block 93.9%, twin earlier 0.0%, median delay 0 blocks, 90th percentile 0.
