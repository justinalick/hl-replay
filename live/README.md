# hyperghost-live

Optional Hyperghost tools for read-only Hyperliquid account capture and offline execution rehearsals. **Exchange writes are disabled.** Anyone can run the simulator without credentials or [bring their own testnet signer](SIGNING.md). Signing is isolated from the base Hyperghost package.

## Build and verify

Use Linux, Python 3.11+, stable Rust with Clippy and edition 2024 support, and a clean virtual environment. Run the following from the repository root.

```sh
python -m pip install ./python './live[test]'
cd live
make test
python benchmark.py
python -m hg_live --help
```

The SOL fixture integration test exercises the core from this checkout. It skips when Hyperghost is absent. The wheel uses PyO3 abi3. The Makefile builds the Linux extension in place. Tests generate disposable local keys and synthetic events. They never require exchange access.

## Boundaries

Use a dedicated account or subaccount and a single perpetual settled in USDC. All strategies share one journal and one account owner. The caller supplies trusted instrument definitions, an independently observed reference, funding and margin inputs, and complete account comparisons. Use a unique database per network, account, market and definition revision. Work in a private 0700 directory outside the checkout. Journal data includes account identifiers and all raw messages. SQLite is local, unencrypted storage. The event chain detects accidental corruption and has no external trust anchor. Back up the database through SQLite's backup API, including committed WAL state.

| Layer | Contract |
|---|---|
| Strategy | `Policy.decide(Frame, State)` returns immutable intents. Inject timestamps and account state. Replay uses the same policy via `Replay`. Read captured rows from `Live.poll_block` with `from_poll`. Reset or disconnect must stop the current generation. |
| Gateway | Fixed-point post-only batches, cancel-by-ID, cancel-by-client-ID, and batch replacements. Parse each reply independently. Unknown replies retain exposure. Replacements are encoded only. The rehearsal runner accepts new orders or cancels in separate batches. |
| Native OMS | Rust enforces signed quantity conservation, terminal states and pending cancels. The Python ledger binds order identities and deduplicates trades. An order status cannot manufacture an execution. Every disposition Hyperliquid documents is mapped by name, and a cancel or reject must report either zero or exactly the size its fills leave. `triggered` and unknown names stop the account. |
| Account | Capture raw private messages before normalization. Apply only events after a trusted opening checkpoint. Funding, fees, realized P&L, deposits and subaccount transfers are in 1e-8 USDC. Unknown ledger semantics and unsupported dispositions block reconciliation. |
| Risk | One SQLite write transaction checks and reserves the whole batch. Budget values other than the mark and margin rate are expressed in micro-USDC where monetary. Include outstanding and unknown leaves, both sides' adverse prices and fees. Do not assume a hedge will trade. |
| Supervisor | A separate watchdog process revokes the writer epoch on heartbeat or protection failure. The watchdog journals requested cancels. The emergency rehearsal can exercise the cancellation budget and signer even with a stale book. No real cancel occurs. A clear account can still hold inventory. |
| Market data | A new generation begins at a checkpoint or the immediately following block. Check exchange age, clock error, silence, sequence, definition, independent quote divergence and verification distance at decision and dispatch. |
| Recovery | Restart inhibited. Verify the chain and reconstruct SQLite state from a checkpoint plus the tail. Query unresolved orders by venue or client ID. Backfill with overlap using a supplied, throttled read-only info client. A missing anchor or saturated timestamp is ambiguous. Never infer completeness from an empty response. |
| Signing | The worker accepts only locally reconstructed order and cancel-by-client-ID requests for the bound instrument. No arbitrary payload signing. Per-key nonces are durable before IPC. Rotation retires the old test key. Use an ephemeral key, an operator-supplied testnet agent or a signer factory. No mainnet signing. |
| Capacity | Use one Throttle database per egress IP, shared by all strategies. Load a trusted cumulative address allowance before use. Weight, in-flight capacity and address credits are separate. An unknown completion continues to consume a slot. |

## Run a recorder

```sh
umask 077
python -m hg_live record "$JOURNAL" --account "$ACCOUNT" --market SOL --asset 2 --decimals 2 --revision 1
python -m hg_live verify "$JOURNAL" --account "$ACCOUNT" --market SOL
python -m hg_live status "$JOURNAL" --account "$ACCOUNT" --market SOL
```

The example values are illustrative. Confirm the instrument for the selected network. The default is testnet. Only the recorder accepts `--network mainnet`, for read-only subscriptions and ping. The recorder never auto-promotes raw history to reconciled trading state. A disconnect ends the process inhibited. Create an independent journal for a rehearsal. The verifier checks the event chain. Recovery also checks the materialized order and balance tables.

## Inspect an incident

Both `verify` and `status` open a single read-only SQLite snapshot including committed WAL records. Neither command starts recovery or changes the writer epoch. Run them against an existing owner-only journal. The JSON status report omits account, client and signer IDs, raw messages and stop text. Treat positions and counts as private.

`local_range_lots` bounds the recorded position if every remaining sell or every remaining buy fills, including uncertain and cancel-pending orders. Disputes, unbound fills or private events held outside the projection suppress position and range. The report verifies the event chain and checks projection replay when undisputed. It can take time on long histories. `last_cut` includes failed comparisons. No field proves venue freshness, successful withdrawal or readiness to trade.

## Exercise recovery and shutdown

Use `tests/test_runtime.py` as a complete offline example. Create a Ledger and Recovery, reconcile matching external views, model an accepted schedule and explicitly arm the shadow epoch. Run `Shadow.run` with an injected clock and policy. Each attempt remains unknown until independently evidenced. The synthetic snapshots in tests are fixtures only. Production adapters must establish a common complete cut and retain all order and fill evidence. Each snapshot now requires an `executions` field, even for an empty history. For each independent source, compute `hg_live.ledger.execution_summary(fills)` from its own complete normalized fills since the trusted opening through the cut. Deduplicate identical retrieval overlaps and investigate conflicting IDs before calling the helper. Never copy a summary from one source into another. Older snapshots with no summary fail closed.

The comparison checks position, realized cash, working orders, and an order-independent count and digest of all normalized execution fields, keyed by order and trade ID. The local scan is linear in history and runs before acquiring the SQLite writer lock. Concurrent projection changes require a new cut. The comparison cannot establish the provenance or completeness of supplied data or validate margin and liquidation rules. Clock and reference callbacks must be nonblocking read-only operations because dispatch samples them under the writer lock.

Recovery checks post-only executions in stored checkpoints and later events. An older journal with a taker fill applied to a reservation now stops recovery. Preserve the journal and reconcile the order and execution against independent records before rebuilding. Legacy fills without a maker or taker flag retain their original interpretation.

For an independent process on a prepared rehearsal database, run `python -m hg_live.watchdog "$JOURNAL" "$ACCOUNT" SOL`. Supply monotonic heartbeats from the owner. Failure to establish a current schedule, expired data, contradictory execution evidence, or an old epoch must inhibit opening risk. Investigate disputed history and rebuild from independently verified records. Never edit the tables to clear a stop. Never use a rehearsal as evidence that real orders were withdrawn.

## Release limits

This is a local rehearsal package. No funded account, live account feed, venue acceptance, secret manager, failover cluster, production-grade margin oracle or network latency has been tested. The account model deliberately fails closed on unsupported activity. The Python event loop and synchronous journal require profiling on the intended host. Full live execution would require separate authorization and additional implementation. See the [exchange](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint), [stream](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/websocket/subscriptions), [nonce](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/nonces-and-api-wallets) and [rate limit](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/rate-limits-and-user-limits) references.
