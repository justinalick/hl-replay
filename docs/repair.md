# Repair derived history after a checkpoint failure

Create hyperghost.repair.RepairLog(path) per market and append each
Derived(kind, key, first, last, value) with its immutable source generation
string. Record the full transitive dependency interval, including lookbacks
and future markouts. Store confirmed fills separately with execution(id, body).

    log.invalidate("run-1", 100, 104, 104, 110)
    log.replay("run-1", 110, seed, verified_blocks, step, derive)

The first call commits a durable invalidation before running user code.
Use nonnegative integer block heights throughout. If an older store has
a fractional pending height, replay fails and leaves the incident open.
Rebuild the affected records from verified source data before retrying.
Use the entire suspect range after the last verified checkpoint if the
precise corruption is unknown. Pass seed(checkpoint), contiguous verified
(height, payload) pairs through the last affected horizon, step(state,
height, payload) returning updated state and derive(state, kind, key,
first, last) returning JSON. Seed must include any required earlier history.
Do not submit orders or mutate external state inside callbacks.

view(generation) returns the original row, invalidated flag, pending flag
and publishable value. Suppress pending rows. Corrected decisions are
counterfactuals. A second bad range found before the first is repaired is
fenced at once. One replay then repairs both, so seed receives the earliest
open checkpoint and the blocks must run from there through the last affected
or detected height. A failed replay rolls back every replacement. Retry the
same incident after restart. Use a fresh generation for new source data.
The caller supplies verified blocks and invokes invalidation on mismatch.
The store is a local SQLite file. Keep one that holds real fills outside the
repository. The tests use made-up records.
