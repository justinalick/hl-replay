# When does buying queue priority pay?

```python
from pathlib import Path
import hl_replay as hl
from hl_replay.policies import compare

files = hl.node_fixture_paths("xyz:GOLD")
replica = next(Path(files["diffs"]).parent.glob("*replica*"))
rates = hl.read_replica(replica, 110003)
print(compare(hl.NodeReplay(**files), side="buy", size=0.02, limit=6000,
              start=20, deadline=60, rates=rates, priority_bps=[1])["rows"])
```

The paid arm records placement cost even if nothing fills. Compare benefit per million against the unpaid arm. Changing the rate can change rank, so the reported break-even rate applies only to the observed fills. This probe cannot validate real payers.

For CLI use `python -m hl_replay priority --fixture xyz:GOLD --options JSON` with the same intent parameters plus replica path, asset ID and priority_bps.
