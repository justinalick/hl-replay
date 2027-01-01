# Reconcile a private account

Use one single-writer DropCopy per account, market and opening checkpoint.
The adapter consumes local normalized records. Keep the private journal
outside the repository. No network credentials are required.
Nothing here opens a connection, writes a file or logs a record. The example
and the tests use made-up accounts and orders. Reconciliation.issues holds
order and trade IDs, so treat it as private too.

```python
from hyperghost.account import DropCopy, Order, Fill, Snapshot

scope = ("test", "SOL")
copy = DropCopy(*scope, opening_position=4)
copy.ingest(*scope, Order("client1", "venue1", "maker", 10))
copy.ingest(*scope, Fill("trade1", "venue1", 3))
cash = (("USDC", 1000000),)
orders = (Order("client1", "venue1", "maker", 7),)
fills = (Fill("trade1", "venue1", 3),)
oms = Snapshot(*scope, 5, 7, cash, orders, fills)
venue = Snapshot(*scope, 5, 7, cash, orders, fills)
result = copy.reconcile(5, cash, oms, venue)
assert result.ready
```

Supply independent records for the three inputs. Use signed integer lots,
integer collateral units, unique client IDs per lifecycle, and string venue
and execution IDs. Map order updates to absolute signed remaining quantities,
including preceding fills. Retain terminal states with zero leaves. Include
all fills and order histories since the opening checkpoint in both snapshots,
including orders working at the checkpoint. Resolve missing client IDs
before resuming. An open-order list alone cannot prove a terminal state.

An identical update to the current order is safe to replay. Once a fill
reduces the remaining quantity, replaying an older acknowledgment with
more lots left records an order conflict. Rebuild from verified history
in causal order. A later matching snapshot cannot clear that conflict.

Stop using old results immediately on any new event, gap or disconnect.
Call disconnect(), backfill missed events in causal order and obtain a
newer complete watermark shared by all three sources. On restart construct
a new copy from the same checkpoint and replay the journal including
backfill. Never compare at a partial cut. Conflicting identities require
rebuilding from verified data. A positive result only attests agreement at
that cut. The supervisor must independently check freshness and liveness.
