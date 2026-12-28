# Rejected-order test: results

Built by `scripts/unsent_rejected.py report` from `rejected_sums.json.gz`. 387 coin-hours, 10 days. Ratio: simulated fill rate of the rejected orders over the real fill rate of their paired accepted orders, by notional; 1.0 is no bias. Intervals: 95%, wild cluster bootstrap-t with days as clusters.

## By group, all three reasons

| | Rejected | Paired | Days | Simulated fill rate | Real fill rate of the pairs | Ratio | First in block | First rejected order of each kind | Size, rejected / paired |
|---|---:|---:|---:|---:|---:|---|---|---|---:|
| All ten coins | 19,222,406 | 6,437,470 | 10 | 0.34% | 1.13% | 0.30 [0.26, 0.35] | 0.37 [0.31, 0.42] | 0.31 [0.27, 0.36] (2,181,533) | 1.080 |
| BTC+ETH+SOL | 15,711,572 | 5,450,768 | 10 | 0.32% | 1.08% | 0.29 [0.24, 0.34] | 0.35 [0.28, 0.41] | 0.30 [0.24, 0.35] (1,699,493) | 1.084 |
| Seven other perps | 3,510,834 | 986,702 | 10 | 0.82% | 1.87% | 0.44 [0.36, 0.51] | 0.57 [0.50, 0.65] | 0.46 [0.39, 0.53] (482,040) | 1.004 |
| BTC | 7,069,920 | 3,390,791 | 10 | 0.28% | 1.05% | 0.27 [0.20, 0.33] | 0.31 [0.23, 0.39] | 0.29 [0.21, 0.37] (950,342) | 1.016 |
| ETH | 5,564,569 | 1,268,291 | 10 | 0.46% | 1.48% | 0.31 [0.24, 0.38] FAILED balance | 0.35 [0.28, 0.43] FAILED balance | 0.30 [0.25, 0.34] FAILED balance (445,247) | 1.394 |
| SOL | 3,077,083 | 791,686 | 10 | 0.21% | 0.64% | 0.34 [0.29, 0.39] | 0.49 [0.43, 0.56] | 0.32 [0.27, 0.37] (303,904) | 1.002 |
| HYPE | 2,765,993 | 709,770 | 10 | 0.91% | 2.13% | 0.43 [0.36, 0.50] | 0.56 [0.49, 0.64] | 0.45 [0.38, 0.52] (315,622) | 1.004 |
| ZEC | 402,550 | 170,407 | 10 | 0.40% | 0.25% | 1.61 [0.95, 2.27] | 1.95 [1.22, 2.68] | 1.40 [1.01, 1.79] (115,129) | 1.002 |
| LIT | 93,222 | 9,474 | 10 | 0.15% | 0.13% | 1.13 | 1.36 | 0.95 (7,602) | 1.009 |
| WLD | 33,235 | 14,300 | 10 | 0.32% | 0.23% | 1.41 | 1.58 | 1.39 (12,137) | 0.999 |
| XRP | 189,169 | 77,869 | 10 | 0.26% | 0.77% | 0.34 [0.25, 0.43] | 0.44 [0.36, 0.52] | 0.37 [0.29, 0.45] (27,677) | 1.000 |
| NEAR | 21,118 | 4,125 | 10 | 0.41% | 0.33% | 1.27 | 1.29 | 1.15 (3,249) | 1.000 |
| PUMP | 5,547 | 757 | 9 | 1.50% | 3.09% | 0.49 (thin) | 0.54 (thin) | 0.47 (thin) (624) | 1.011 |

## By rejection reason, all ten coins

| | Rejected | Paired | Days | Simulated fill rate | Real fill rate of the pairs | Ratio | First in block | First rejected order of each kind | Size, rejected / paired |
|---|---:|---:|---:|---:|---:|---|---|---|---:|
| perpMarginRejected | 18,661,879 | 6,071,428 | 10 | 0.34% | 1.15% | 0.30 [0.26, 0.34] | 0.36 [0.31, 0.41] | 0.31 [0.27, 0.36] (2,051,173) | 1.082 |
| perpMaxPositionRejected | 0 | 0 | 0 | - | - | - | - | - | - |
| tooManyOpenOrdersRejected | 560,527 | 366,042 | 10 | 0.28% | 0.44% | 0.65 [0.27, 1.04] | 0.75 [0.39, 1.10] | 0.64 [0.31, 0.97] (130,360) | 1.001 |

## Check made after the first result: by when the pair was added

A wallet can be rejected for margin because an order of its own just filled. A pair added after the rejection cannot have caused it.

| | Paired | Simulated fill rate | Real fill rate of the pairs | Ratio | First in block | Held-out recall of the pairs | Size, rejected / paired |
|---|---:|---:|---:|---|---|---:|---:|
| Pair added before the rejection, all ten coins | 3,010,907 | 0.41% | 0.80% | 0.51 [0.41, 0.61] | 0.59 [0.47, 0.70] | 43.42% | 1.075 |
| Pair added in the same block, all ten coins | 1,499,484 | 0.37% | 1.20% | 0.30 [0.27, 0.34] | 0.41 [0.36, 0.46] | 32.88% | 1.037 |
| Pair added after the rejection, all ten coins | 1,927,079 | 0.24% | 1.54% | 0.15 [0.10, 0.21] FAILED balance | 0.18 [0.13, 0.24] FAILED balance | 44.89% | 1.120 |
| Pair added before the rejection, BTC+ETH+SOL | 2,529,015 | 0.37% | 0.76% | 0.49 [0.37, 0.61] | 0.56 [0.43, 0.69] | 44.27% | 1.080 |
| Pair added in the same block, BTC+ETH+SOL | 1,336,615 | 0.35% | 1.17% | 0.30 [0.26, 0.34] | 0.39 [0.34, 0.43] | 32.71% | 1.038 |
| Pair added after the rejection, BTC+ETH+SOL | 1,585,138 | 0.21% | 1.47% | 0.14 [0.08, 0.21] FAILED balance | 0.17 [0.10, 0.24] FAILED balance | 49.27% | 1.128 |
| Pair added before the rejection, seven other perps | 481,892 | 0.98% | 1.36% | 0.72 [0.58, 0.87] | 0.85 [0.69, 1.01] | 40.66% | 1.002 |
| Pair added in the same block, seven other perps | 162,869 | 0.71% | 2.06% | 0.35 [0.27, 0.43] | 0.73 [0.67, 0.78] | 34.57% | 1.001 |
| Pair added after the rejection, seven other perps | 341,941 | 0.66% | 2.44% | 0.27 [0.23, 0.31] | 0.31 [0.27, 0.36] | 34.87% | 1.008 |
| Pair added before the rejection, too many open orders, all ten coins | 174,666 | 0.47% | 0.50% | 0.95 [0.42, 1.49] | 1.03 [0.54, 1.52] | 52.27% | 0.999 |
| Pair added in the same block, too many open orders, all ten coins | 79,529 | 0.16% | 0.47% | 0.35 [0.13, 0.57] | 0.49 [0.32, 0.65] | 27.83% | 1.000 |
| Pair added after the rejection, too many open orders, all ten coins | 111,847 | 0.10% | 0.31% | 0.33 [0.14, 0.51] | 0.42 [0.13, 0.71] | 78.43% | 1.004 |

## What happened to the rejected orders, and the balance of the two arms

- Rejected post-only orders read: 19,222,406. Price not on the coin's grid: 0. After the hour's last block: 8. No accepted order to pair with: 12,784,928. Paired: 6,437,470.
- Simulated orders that would have crossed when placed: 14,151 (0.22%); first in block: 958.
- Orders with any fill: simulated 51,920 (0.81%), paired 192,712 (2.99%).
- Mean order size: rejected 15,195 USD, paired 14,073 USD.
- Mean spread when placed: rejected 0.513 bp, paired 0.447 bp. Distance from the best price is equal by the pairing.
- Paired orders still resting when the hour ended: 1,494. Mean time on the book of the others: 1.1 s.
- Held-out recall of the paired orders the held-out test admits (2,402,136 of 6,437,470): 38.14%, at the exact place 55.06%.

## IOC orders cut off at their limit, all ten coins

- Maker fill notional of these coin-hours: 4,523,936,002 USD.
- IOC orders in the rejected files (`iocCancelRejected`): 6,264,667, with 12,060,841,899 USD left unfilled at their limit price (266.60% of maker fills) of 12,060,841,899 USD sent.
- IOC orders with that status in the accepted files: 0, 0 USD left (0.00%) of 0 USD sent.
