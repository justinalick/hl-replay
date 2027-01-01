# Worst-case in-flight exposure

Use one hyperghost.exposure.ShadowLimits per account and instrument.
Initialize with account, market, absolute position limit and gross
working limit in lots. Feed refresh(report) a new DropCopy reconciliation
on every complete cut. Call invalidate() immediately on an update,
disconnect, stale cut or uncertainty. Unknown exposure raises and blocks
reservations. Enforce these freshness transitions in the supervisor.

Pass disputed reports to `refresh` too. Working identities and executions
seen on those cuts, including any supplied in `disputed_orders` and
`disputed_fills`, must appear in a later reconciled history before new
reservations are allowed. The same applies to a fresh in-scope report that
passes reconciliation but fails the guard’s own checks against past cuts
or reservations. A terminal order can resolve a working identity.
Conflicting venue IDs require rebuilding from verified records. So does an
execution that one source reported with the wrong size: the limits stay
blocked even after every source agrees on the corrected one.

An unbound pending order seen only in a disputed report still bounds the
quantity that can execute after cancellation and late binding. This includes
orders already awaiting cancellation. For bound
pending orders, the guard can apply the same check when the report supplies
that source's cumulative fills. A later estimate cannot raise this bound.
The guard retains disputed sides and limits for the lifetime of each client
ID. Memory use grows with the number of distinct IDs.

Call reserve("unique-client", "maker", 5, cut=42) before accepting a
shadow intent. Pass the integer watermark of the current cut. A float
or boolean raises `ValueError`, even if it compares equal to that integer.
True reserves five buy lots atomically across threads.
Negative lots sell. False means a limit would be breached. A buy is checked
against the maximum and a sell against the minimum, so an account already
past its limit can still reserve the order that reduces it. A reservation
survives missing acknowledgments until a reconciled order including a
terminal rejection takes its place. Persist accepted intents externally
and restore all unresolved leaves before restart. Never reuse client IDs.

exposure() returns confirmed lots, minimum and maximum independent-fill
positions, gross outstanding lots and incremental low/high/gross by
strategy. Pending cancels still count. At +4 with +10 pending cancel
and -6 pending hedge, the interval is [-2, 14]. No cross-contract netting.
This is a shadow check within one Python process, not a distributed gateway.
It sends no orders. The tests use made-up orders.
