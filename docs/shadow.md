# How can I check my shadow fills?

**11 • Shadow.** Use a dedicated reader thread for polling and capture. This records unsigned, hypothetical orders with zero priority and no impact. Never supply keys. The local journal uses exclusive creation and mode 0600 on Unix.

```python
from hl_replay.shadow import Journal, parity

# live is a serving hl.Live reader and replay covers the same node interval
with Journal(live, "probe.jsonl", coin="SOL", side="bid", px=80, sz=1) as journal:
    for update in live.updates(seconds=10):
        journal.capture()
print(parity(replay, "probe.jsonl"))
```

Run `python -m hl_replay parity --source source.json --options '{"path":"probe.jsonl"}'`. Inspect the first mismatch. Inactive chain arrivals cannot be exactly replayed on a coin-active tape. The report exposes both heights and withholds a match. Compare recorded L2 and cumulative fills only. A non-serving observation invalidates the session. Poll gaps between captures and unobserved queue changes remain limitations.

Use a source file with kind archive, archive path and coin. Require a private directory on Windows, where Unix mode bits do not control access.
