# Ten days of SOL, without a node

Who it is for: someone who wants to see what a multi-day backtest on free data costs, and what it can and can't tell you. It runs two simple quoters over ten days of the [July 2026 dataset](data.md#an-hour-of-july-2026).

**The answer:** resting at the touch lost money at every delay tried, but ten days can't tell that loss from luck. A quoter tuned on the days before each test day lost $834 over seven held-out days, with orders of about $80, and that loss is larger than luck explains.

## Settings

They were written down before the ten days were run ([scripts/july_days.py](https://github.com/justinalick/hyperghost/blob/main/scripts/july_days.py)). 19 July was seen while the code was built.

- **Days:** every UTC day from 19 July on for which the dataset lists at least 20 whole hours: 19 to 27 July and 30 July.
- **Fee:** 1.5 bps for makers. No funding.
- **Question 1, how slow can I be?** `join_touch` rests 1 SOL at the best bid and ask. Delays of 1, 2, 4, 8 and 16 blocks.
- **Question 2, does tuning hold up?** `inventory_skew` with six variants (1 or 10 SOL; skew 0, 0.002 or 0.01), at 4 blocks. Each test day is run with the variant that did best on the three days before it, so seven days are held out.

## Results

`join_touch`, all ten days:

| Delay | About | Fills | Net PnL (USDC) | 95% interval over days | Verdict |
|---|---|---:|---:|---|---|
| 1 block | 102 ms | 113,001 | -641 | [-2,159, 876] | unclear |
| 2 | 205 ms | 109,644 | -602 | [-2,092, 888] | unclear |
| 4 | 409 ms | 95,035 | -490 | [-1,844, 865] | unclear |
| 8 | 818 ms | 75,185 | -490 | [-1,766, 786] | unclear |
| 16 | 1,636 ms | 68,165 | -588 | [-1,713, 537] | unclear |

There is no break-even delay to report. Single days run from -$319 to +$340. The quoter doesn't limit its position: at 4 blocks it ended 25 July short 511 SOL.

Tuned quoter, held-out days only:

| Test day | Chosen (size, skew) | Net PnL there (USDC) |
|---|---|---:|
| 22 July | 1, 0.01 | -77 |
| 23 July | 1, 0.01 | -62 |
| 24 July | 1, 0 | -56 |
| 25 July | 1, 0 | -218 |
| 26 July | 1, 0.01 | -48 |
| 27 July | 1, 0 | -316 |
| 30 July | 1, 0.01 | -57 |
| **Together** | | **-834** |

Over days the interval is [-1,516, -153], over minutes [-1,422, -246]. Every variant lost on every set of training days too, so tuning only picked the smallest loss. $326 of the $834 is fees. Without them the seven days still add up to -$508.

## Is it distinguishable from noise?

- **`join_touch`: no.** At 4 blocks its daily PnL varies by about $189. At that spread an edge of $50 a day needs about 55 days to show. The dataset has 13 days with recorded paid queue places, so it can't settle an edge that small for a quoter that doesn't control its position.
- **The tuned quoter: yes, as a loss.** Both intervals exclude zero. It is seven days of one coin in one month, and says nothing about other months.
- **What no interval covers:** the simulator finds about 64% of real fills ([limits.md](limits.md)), other traders don't react, and funding is left out although positions were held into about 1,000 hourly payments.

## Where the hours didn't join

13 of the 240 hours are missing. Seven files end early, and six hours have lost or repeated blocks from restarts of the dataset's node. Each gap ends the run, and the next hours start flat with a fresh strategy. So 20 July ran as 4 pieces, 21 July as 6, 27 July and 30 July as 3 each. One of the breaks on 30 July (before 20:00) falls between two complete files: 11 blocks in a row, under a second, show no book change in any of the ten coins. They may be lost, so the hours are not joined. The other six days ran in one piece, 24 hours each. The result file names every hour and reason.

## What it cost

| | |
|---|---|
| Download | 11.7 GB for SOL alone, 2.1 GB kept on disk |
| Download time | about 5 minutes a day of data with 7 connections, when Zenodo was fast |
| Break-even: 10 days, 5 delays | 2 min 24 s |
| Walk-forward: 6 variants on 9 days, then the last test | 3 min 39 s |
| Memory | 0.75 GB at most per process, 4 processes |

Run times are from a clean `pip install` on a cloud machine with 4 cores, with the hours already on disk. It has not been tried on a laptop.

## Run it

```sh
pip install ./python        # from a clone, until the next release
python scripts/july_days.py july --out july-days-results.json
```

It fetches what is missing, so it can be stopped and started again. [july-days-results.json](july-days-results.json) holds every run, the SHA-256 of the files read, and the caveats.

Data: D. Zhai, "Hyperliquid Perpetual Futures Level-4 Limit Order Book Dataset", [doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). These results are derived from a modified extract; the author does not endorse them.
