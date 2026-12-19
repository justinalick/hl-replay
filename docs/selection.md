# Does replay capture the profitable fills?

Use an installed wheel with the selection report.

```sh
python -m hl_replay audit --fixture BTC --options '{"horizons":[1000],"breakdown_ms":1000}'
```

Read the marked quote amount and missing coverage first. At each horizon compare the share of positive maker dollars missed with the share of negative maker dollars missed. A short tape or a single seed cannot establish a systematic direction. Use independent days for inference. Keep each day's markets together.

## Check the accounting

- Each order contributes at most the smaller of its real and simulated lots to the matched cohort. Actual lots equal captured plus missed. Predicted lots equal simulated matched plus excess.
- Use `from hl_replay.selection import audit`, then `audit(replay, allocation="proportional", clock="asof")` to vary allocation and mark timing. Defaults are FIFO and the first observed midpoint at or after the horizon. The last-known alternative can be stale. Neither extrapolates past tape end.
- Actual and simulated fills have separate clocks. Gross error splits into matched timing, excess and omission when marks are complete. Estimated trading fees apply to marked volume. The exact-position sensitivity has no simulated execution times.
- Treat `include_trace=True` as private. Each print contains order ID, timestamp in ns, price ticks, size lots and source sequence or simulation block. For a midpoint, divide the saved bid-plus-ask tick sum by two. Missing mids are null.
- SOL lacks statuses. Unknown removals count as cancellations for candidate selection. The Oxford initial queue is incomplete. Neither source identifies the causal effect of paying priority.

## Verify one historical hour

```sh
python -m hl_replay.selection extracts BTC_20251202_06
```

The three compressed files must match the [inventory](benchmark.md). The scorer uses the original label seed to compare actual and predicted volumes within 0.00001 quote units. Exit 1 indicates a baseline difference and 2 indicates bad input. A single successful hour does not verify the full study. The bundled BTC excerpt is outside the inventory.
