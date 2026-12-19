# Should I cross, post or split?

Run this with the installed Python package and its recorded fixtures.

```sh
python -m hl_replay compare --fixture BTC --options '{"side":"buy","size":0.002,"limit":90500,"start":30,"deadline":60}'
python -m hl_replay paired --fixture BTC --options '{"side":"buy","size":0.002,"limit":90500,"windows":[[30,60],[31,61]]}'
```

The passive-only arm misses the order and incurs 0.029 of opportunity cost.

**08 • Policies.** `policies.compare` resets the simulator between capped IOC, equal IOC slices, passive then cancel and cross, and passive-only. Use grid-valid slices. Start and deadline are coin-active indices. Latency is at least one block. The fallback waits for cancellation. First-order impact defaults on. It consumes liquidity without modeling other traders reacting. Every arm marks residuals at the same deadline. In the BTC example passive fills zero and incurs 0.029 of opportunity cost. `policies.paired` returns nearest-rank summaries, incomplete shares and worst window indices.
