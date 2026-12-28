# Held-out fill test on node data, day by day: results

Built by `scripts/fidelity_node_days.py`. Intervals: 95% percentile bootstrap over window-relative five-minute buckets grouped by part, inside each day (legacy method; not shared UTC clock buckets) (2,000 draws). USD at each order's limit price.

> **Method correction, 2026-12-28.** These are the original published tables, retained for reproduction. The intervals and largest-bucket diagnostics use window-relative clusters rather than the shared UTC clusters specified in the plan. Corrected UTC intervals await reaggregation of the original order rows; point estimates and counts are unaffected. See [corrections](corrections.md).

## Recall

| Orders | Day | Fill recall (USD) | Exact-place recall | Pessimistic window | Order recall | False fills | Traded orders | Real fill (USD) |
|---|---|---|---|---|---|---|---:|---:|
| BTC+ETH+SOL | 20261216 | 60.5% [54.8, 65.2] | 63.7% [58.4, 67.8] | 58.1% [52.0, 62.9] | 71.3% | 0 of 4,510,947 | 32,429 | 277,444,133 |
| BTC+ETH+SOL | 20261224 | 59.7% [53.2, 65.3] | 64.6% [58.7, 70.0] | 56.8% [50.3, 62.8] | 72.5% | 0 of 2,844,565 | 21,090 | 119,550,805 |
| BTC+ETH+SOL | all | 60.3% [55.8, 64.0] | 64.0% [60.0, 67.4] | 57.7% [52.9, 61.6] | 71.8% | 0 of 7,355,512 | 53,519 | 396,994,938 |
| BTC | 20261216 | 60.1% [53.0, 65.3] | 63.2% [56.7, 68.0] | 57.8% [50.5, 63.4] | 75.7% | 0 of 2,507,714 | 23,383 | 238,912,121 |
| BTC | 20261224 | 57.6% [50.7, 64.3] | 63.0% [56.8, 69.0] | 54.6% [47.8, 61.7] | 75.6% | 0 of 1,380,475 | 12,484 | 84,042,389 |
| BTC | all | 59.4% [54.0, 63.8] | 63.1% [58.2, 67.0] | 57.0% [51.3, 61.7] | 75.6% | 0 of 3,888,189 | 35,867 | 322,954,510 |
| ETH | 20261216 | 55.7% [47.7, 62.2] | 60.5% [52.8, 66.8] | 50.4% [42.0, 57.4] | 61.0% | 0 of 1,091,804 | 5,052 | 26,076,373 |
| ETH | 20261224 | 64.4% [46.7, 75.6] | 68.7% [52.9, 79.0] | 61.2% [42.3, 73.2] | 67.5% | 0 of 740,721 | 4,515 | 28,417,241 |
| ETH | all | 60.2% [50.7, 68.3] | 64.8% [56.0, 72.2] | 56.1% [45.7, 64.8] | 64.1% | 0 of 1,832,525 | 9,567 | 54,493,614 |
| SOL | 20261216 | 78.8% [56.2, 85.1] | 79.8% [58.9, 85.5] | 78.2% [54.6, 84.8] | 58.5% | 0 of 911,429 | 3,994 | 12,455,639 |
| SOL | 20261224 | 65.6% [53.8, 73.7] | 67.6% [55.8, 75.7] | 64.3% [52.1, 72.8] | 68.8% | 0 of 723,369 | 4,091 | 7,091,174 |
| SOL | all | 74.0% [59.9, 80.9] | 75.4% [62.0, 81.7] | 73.2% [58.4, 80.4] | 63.7% | 0 of 1,634,798 | 8,085 | 19,546,814 |
| xyz:GOLD | 20261217 | 23.9% [5.5, 43.5] | 26.2% [8.1, 45.0] | 21.3% [3.3, 40.5] | 25.0% | 0 of 80,911 | 224 | 257,383 |
| xyz:GOLD | 20261224 | 77.0% [58.9, 83.0] | 80.0% [61.1, 86.5] | 76.4% [56.6, 82.6] | 52.1% | 0 of 82,875 | 497 | 2,409,981 |
| xyz:GOLD | all | 71.9% [48.0, 79.6] | 74.8% [50.2, 82.9] | 71.1% [46.2, 78.9] | 43.7% | 0 of 163,786 | 721 | 2,667,364 |
| BTC+ETH+SOL post-only | 20261216 | 68.8% [63.0, 74.1] | 72.5% [67.4, 77.4] | 65.9% [59.5, 71.7] | 70.0% | 0 of 4,496,853 | 29,992 | 233,863,246 |
| BTC+ETH+SOL post-only | 20261224 | 63.7% [57.1, 69.5] | 69.2% [63.1, 74.6] | 60.5% [53.8, 66.7] | 70.3% | 0 of 2,834,140 | 18,612 | 107,494,873 |
| BTC+ETH+SOL post-only | all | 67.2% [62.6, 71.6] | 71.5% [67.6, 75.5] | 64.2% [59.4, 69.1] | 70.1% | 0 of 7,330,993 | 48,604 | 341,358,119 |
| BTC+ETH+SOL GTC | 20261216 | 16.1% [10.5, 22.5] | 16.1% [10.5, 22.5] | 16.1% [10.5, 22.5] | 86.5% | 0 of 14,094 | 2,437 | 43,580,887 |
| BTC+ETH+SOL GTC | 20261224 | 23.4% [17.3, 30.4] | 23.4% [17.3, 30.4] | 23.3% [17.2, 30.3] | 89.5% | 0 of 10,425 | 2,478 | 12,055,932 |
| BTC+ETH+SOL GTC | all | 17.7% [12.9, 23.0] | 17.7% [12.9, 23.0] | 17.6% [12.9, 23.0] | 88.0% | 0 of 24,519 | 4,915 | 55,636,819 |

## Last day minus first day

| Orders | Difference in fill recall (points) |
|---|---|
| BTC+ETH+SOL | -0.8 [-8.7, +7.1] |
| BTC | -2.5 [-11.0, +7.2] |
| ETH | +8.7 [-10.3, +23.0] |
| SOL | -13.2 [-26.9, +10.4] |
| xyz:GOLD | +53.1 [+26.9, +73.1] |
| BTC+ETH+SOL post-only | -5.1 [-13.3, +3.4] |
| BTC+ETH+SOL GTC | +7.4 [-1.8, +15.7] |

## How much one five-minute bucket carries

| Orders | Day | Buckets | Largest bucket's share of real fills | Fill recall without it |
|---|---|---:|---:|---:|
| BTC+ETH+SOL | 20261216 | 22 | 10.8% | 58.8% |
| BTC+ETH+SOL | 20261224 | 22 | 9.2% | 58.0% |
| BTC+ETH+SOL | all | 44 | 7.6% | 59.1% |
| BTC | 20261216 | 22 | 11.3% | 58.1% |
| BTC | 20261224 | 22 | 10.1% | 57.6% |
| BTC | all | 44 | 8.4% | 57.9% |
| ETH | 20261216 | 22 | 9.3% | 55.4% |
| ETH | 20261224 | 22 | 21.1% | 57.0% |
| ETH | all | 44 | 11.0% | 56.3% |
| SOL | 20261216 | 22 | 45.6% | 70.6% |
| SOL | 20261224 | 22 | 23.9% | 60.8% |
| SOL | all | 44 | 29.1% | 68.0% |
| xyz:GOLD | 20261217 | 15 | 25.3% | 31.5% |
| xyz:GOLD | 20261224 | 22 | 39.4% | 72.1% |
| xyz:GOLD | all | 37 | 35.6% | 64.8% |
| BTC+ETH+SOL post-only | 20261216 | 22 | 10.7% | 66.3% |
| BTC+ETH+SOL post-only | 20261224 | 22 | 9.8% | 62.2% |
| BTC+ETH+SOL post-only | all | 44 | 7.3% | 65.4% |
| BTC+ETH+SOL GTC | 20261216 | 22 | 13.3% | 17.0% |
| BTC+ETH+SOL GTC | 20261224 | 22 | 16.4% | 24.3% |
| BTC+ETH+SOL GTC | all | 44 | 10.4% | 18.6% |

## Share of all maker fill notional

| Coins | Day | Held-out eligible | Paid a priority fee | Added and removed in one block | Maker traded (USD) |
|---|---|---:|---:|---:|---:|
| BTC+ETH+SOL | 20261216 | 63.9% | 23.3% | 4.3% | 444,721,760 |
| BTC+ETH+SOL | 20261224 | 57.1% | 29.1% | 2.6% | 227,987,214 |
| xyz:GOLD | 20261217 | 98.1% | 1.6% | 0.0% | 262,496 |
| xyz:GOLD | 20261224 | 85.5% | 9.5% | 0.0% | 2,839,268 |
