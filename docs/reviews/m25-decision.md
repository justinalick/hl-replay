# M25 decision: 2026 data (2026-12-16)

**Chosen 2026-12-17 by the maintainer: "Node format, public fixture".** ROADMAP.md M26 is rewritten to match.

For the maintainer. Evidence: [DESIGN.md section 10](../../DESIGN.md#10-2026-data-through-0xarchive-m25-desk-answers). Instructions: [usability-2026-12-17.md](usability-2026-12-17.md).

## What M25 found

1. **The node's own files rebuild the 2026 book exactly.** Two hours of BTC, ETH and SOL (102,113 consecutive blocks, 13.7 M events) were seeded once from a node checkpoint and replayed. The book matched all nine later checkpoints exactly: the same orders and sizes, and the right queue order in every price level. Checkpoints come from the exchange's own state, so this check is independent. `insertBefore` is present, and without it about 0.03% to 0.1% of price levels end up in the wrong queue order.
2. **Node checkpoints remove the invisible-queue caveat.** They list every resting order, so fill rates on node data stop being an upper bound.
3. **0xArchive was answered from its documentation and not tested.**
   - Its core L4 data starts 2026-03-11, and `insert_before` only from 2026-07-21.
   - One hour needs a $49 plan month.
   - Its mid-hour snapshots are its own rebuild from the diffs, so checking against them proves nothing independent.
   - Anything public built from its records needs written permission.
4. **Recording our own data works but is fragile.** One recording session cost about $2.60. Getting the node to sync took 50 minutes, because peers were full, and other operators report nodes stuck for days ([node#179](https://github.com/hyperliquid-dex/node/issues/179)).

## Options

- **REDESIGN, recommended.** M26 reads the node's file format (backlog B1) instead of 0xArchive. Budget: 2 weekends.
  - Parse diffs, statuses and fills into `Event`, with `block` and `insert_before` filled in.
  - Seed from a `compute-l4-snapshots` checkpoint.
  - Require exact L4 equality at every checkpoint (every 10,000 blocks), with a mismatch fatal.
  - Users bring node files, from their own node or from a vendor or bucket that serves the node format.
  - CI stays on the Oxford fixture.
  - A 0xArchive adapter can follow later, if anyone asks for it.
  - If it overruns, cut in this order: the benchmark rerun, then the Python class, then priority-fee modeling (refuse such hypothetical orders instead). Ingest, checkpoint reconciliation and the fixture are never cut.
- **GO as written.** M26 ingests through 0xArchive. This needs the $49 month, gives no `insert_before` before July 2026, has no independent mid-hour check, and can't put any 2026 example in public without the vendor's permission.
- **NO-GO.** Stay on Oxford December 2025 data only, and say so on the first screen.

## Your decision needed with REDESIGN

A public 2026 example would be a few minutes of one coin, cut from our recording with addresses replaced by numeric ids, as the Oxford fixture already does. The review's rules exclude committing node data, so this happens only if you say so in writing. Without it, the 2026 path is tested only on private files, and CI can't see it.

## Still can't do (after M25)

- No 2026 replay in the library yet. M25 merged no code.
- No history from before the moment a user's own node starts recording, unless they buy it or pay requester-pays reads.
- No exact fill model for hypothetical orders that pay priority fees. Recorded orders are in the right place; a simulated priority order is not.
- No independent check of 0xArchive data.
- The egress cost line of the recording isn't known yet. AWS billing lags by about a day.
