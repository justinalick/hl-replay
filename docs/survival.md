# P1.4 Measure retained depth and replenishment separately

Run this with the installed Python package and its recorded fixtures.

```sh
python -m hl_replay survival --fixture BTC --options '{"time_ns":1764547207612373282,"limit":90300,"side":"buy","size":"0.002"}'
```

The initial cap contains 1.72151 BTC. An unfinished window is marked censored.

**04 • Depth.** `survival.survival` freezes executable order identities at the cap. Size increases count as new depth. Reductions consume new quantity first. Departures preserve event reasons. Recovery is elapsed time from observation to first return after falling below 50% or 90% at timestamp end. Absent thresholds never broke. Null means unrecovered. Censored observations stop at tape end. Executing 20, canceling 50 and adding 70 against 100 leaves only 30 original.
