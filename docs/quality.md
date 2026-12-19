# P2.10 Measure HIP-3 spread, coverage and executable depth

Run this with the installed Python package and its recorded fixtures.

```sh
python -m hl_replay quality --fixture xyz:GOLD --options '{"budget":50000,"samples":5}'
```

Expect five buy walks and time-weighted spread. The default reference state is absent.

**10 • Quality.** `quality.quality` reports time-weighted spread, stale and invalid durations and fixed-clock buy walks. Supply an ordered reference list with ts_ns, px and optional closed. Basis uses the latest eligible past price times multiplier. Closed, stale or missing reference disables basis. Normalize currency before comparison. Check capacity and residuals alongside cost.
