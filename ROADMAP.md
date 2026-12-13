# hl-replay roadmap

This file is the plan of record. Contributors, human or agent, work from it.

## Rules for picking work

1. Work only on the current milestone. The current milestone is the lowest-numbered one whose acceptance criteria are not all met.
2. A milestone is done only when every acceptance criterion is checked off in a merged commit. Partial credit does not move the milestone.
3. Backlog items are locked until v0.1 is tagged (end of M4) and the maintainer approves the specific item in an issue. Do not start, scaffold or "prepare for" a backlog item early.
4. If a milestone task reveals work not listed here, open an issue tagged `found-work`. Do not do it unless it blocks an acceptance criterion.
5. Kill rule: if M2 is not done by the end of week 2, cut scope from M3 and M4. Never add scope to recover time.
6. Correctness before speed. No benchmark number is published from a replay that has not passed reconciliation.

## Milestones (v0.1, four weeks)

### M0. Design and fixtures (week 1, first half)

- [x] Prior art review of oxarchive recorded in DESIGN.md, with a reuse decision consistent with its license
- [x] Oxford L4 formats (order statuses, raw book diffs) documented field by field in DESIGN.md
- [x] Fixture slice under `tests/fixtures/oxford/`, under 5 MB, with ATTRIBUTION.md and a reproducible extraction script in `scripts/`
- [x] DESIGN.md covers data model, ingest, reconciliation, matching semantics (each claim cited or marked open), hot path plan and non-goals
- [x] Maintainer approves DESIGN.md

### M1. Ingest and book (week 1, second half)

- [x] Format-agnostic event type; Oxford parser maps into it
- [x] Order-ID keyed book with FIFO time priority per price level
- [x] Book seeded by the two-pass seed from the order streams (Oxford has no snapshots; DESIGN.md section 5, D1), then advanced by diffs
- [x] Property tests: rebuilt book passes the book invariants and cross-stream checks (DESIGN.md section 6, levels 1 and 2) on every event in the fixture, plus snapshot equality on synthetic snapshots; any mismatch fails the test with a readable diff
- [x] `cargo clippy -- -D warnings` and `cargo test` pass in CI (GitHub Actions)

### M2. Deterministic replay and matching (week 2)

- [x] Replay driver: same input produces byte-identical output across runs
- [x] Per-block batch processing with cancel and post-only priority, implemented as documented in DESIGN.md
- [x] Gap detection: missing blocks or out-of-order events are reported, never silently skipped
- [x] criterion benchmarks: p50 and p99 time per update, updates per second, on the fixture
- [x] Hot path allocation-free in steady state (verified, not assumed)

### M3. Simulation (week 3)

- [x] Hypothetical order API: submit, cancel, query queue position
- [x] Latency modeled in blocks (submit at block t, live at block t + k); Oxford has no block numbers, so the unit is the batch (DESIGN.md D3)
- [x] Fill simulation for hypothetical orders using exact queue position
- [x] hftbacktest-compatible export
- [x] Cancel-first impact study: what HL's cancel priority is worth to a resting maker, with method and caveats in `docs/cancel-first.md`

### M4. Ship v0.1 (week 4)

- [x] Minimal Python bindings (PyO3/maturin): replay iterator into Polars DataFrames
- [x] README: five-minute overview, architecture diagram, benchmark table, cancel-first headline number, reproduction instructions on the Oxford dataset
- [x] `cargo doc` builds with no warnings; public API documented
- [x] Tag v0.1.0 (GitHub release; wheels build on Linux, macOS and Windows)
- [ ] Publish to crates.io and PyPI (needs maintainer accounts; see RELEASING.md)
- [ ] Writeup published on justinalick.com

## Backlog (locked until v0.1 and maintainer approval)

Each item lists why it matters and what it depends on. Effort is in weekends.

| ID | Feature | Why it matters | Depends on | Effort |
|---|---|---|---|---|
| B1 | Hyperliquid node output ingest (`node_raw_book_diffs`, `node_order_statuses`) | Lets users replay data they record themselves | M1 | 1 |
| B2 | Cross-validation against oxarchive's reconstructor | Independent correctness evidence | M2 | 0.5 |
| B3 | Parser fuzzing with cargo-fuzz | Malformed input must never panic | M1 | 0.5 |
| B4 | Benchmark regression tracking in CI | Catches performance regressions per commit | M2 | 0.5 |
| B5 | HIP-3 and multi-coin replay in one run | HIP-3 markets are where microstructure is most interesting | M2 | 1 |
| B6 | Depth reliability metrics module (order lifetimes, cancel-to-fill, depth surviving N blocks) | Turns replay into research output; no wallet-level labels | M2 | 2 |
| B7 | Example strategies: inventory-skewed quoter (Avellaneda-Stoikov style) with PnL attribution | Shows the simulator doing real work | M3 | 1 |
| B8 | Latency model calibration from observed submit-to-ack gaps | Replaces assumed latency with measured | M3 | 1 |
| B9 | Queue position inference for L2-only data | Extends usefulness to venues and periods without L4 | M3 | 2 |
| B10 | Compact binary replay format with fast loader | Faster repeated runs on large datasets | M2 | 1 |
| B11 | Streaming mode: tail a live node and maintain the book in real time | Bridges research and live monitoring | B1 | 2 |
| B12 | Browser replay viewer (WASM) | Visual demo for the README and talks | M2 | 2 |
| B13 | Documentation site (mdBook) | Onboarding beyond the README | M4 | 1 |
| B14 | Agent-based stress harness for HIP-3 parameters | Margin and OI cap sizing before deployment | M3, B5 | 3 |
| B15 | Executable specification of the matching rules, checked against the engine | Links the engine to a reviewable spec | M2 | 2 |

## Non-goals for v0.1

- Live trading or order submission to Hyperliquid
- Any vendor data redistributed in the repo
- Wallet-level attribution or labeling of participants
- Platforms other than Linux and macOS
