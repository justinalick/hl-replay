# P1.7 Export separate feature and forward-label tables

Run this with the installed Python package and its recorded fixtures.

```sh
python -m hl_replay tables --fixture BTC --options '{"output":"new-study"}'
```

Expect 1,776 rows in each file with a null final forward mark.

**07 • Tables.** `tables.tables` returns Polars frames and optionally writes features.parquet and labels.parquet in a new directory. Join on market, block and ts_ns within a run. Features are available at block end on the source clock. Signed taker flow is positive for buys. Imbalance is bid minus ask size divided by their sum. Labels join forward with tolerance. Null means no valid observation. Keep overlapping horizons together when splitting train and test.
