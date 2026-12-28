# hyperghost roadmap

This file is the plan of record. Contributors, human or agent, work from it.

## Rules for picking work

1. Work only on the current milestone. The current milestone is the lowest-numbered one whose acceptance criteria are not all met.
2. A milestone is done only when every acceptance criterion is checked off in a merged commit. Partial credit does not move the milestone.
3. Backlog items are locked until v0.1 is tagged (end of M4) and the maintainer approves the specific item in an issue. Do not start, scaffold or "prepare for" a backlog item early.
4. If a milestone task reveals work not listed here, open an issue tagged `found-work`. Do not do it unless it blocks an acceptance criterion.
5. Kill rule: if M2 is not done by the end of week 2, cut scope from M3 and M4. Never add scope to recover time.
6. Correctness before speed. No benchmark number is published from a replay that has not passed reconciliation.

## Public good (maintainer mission, 2026-12-23)

Status: set by the maintainer on 2026-12-23. **It overrides rule 3's backlog lock and the v0.6 rejection of a documentation site (B13) below.** Goal: free, open infrastructure that a student, researcher or independent trader can use without a node, a paid vendor or help from the author. Every feature must unblock at least one of: **A**, a researcher with Python and a laptop and no node, who wants a reproducible, citable result; **B**, a bot builder testing a quoting strategy with realistic queue position and fees; **C**, a node operator who wants answers from many hours of their own recordings. Anything that adds upkeep and helps none of them is deleted or deprecated.

Order, one release each, after 0.7.0 ships the unreleased work (reviewed and fixed first):

1. **The command line in the wheel.** `pip install hyperghost` gives a working `hyperghost` command, no Rust. Done when a clean-venv CI job runs `check`, `extract` and `export` on Linux, macOS and Windows.
2. **An open 2026 dataset.** Dropped: no 2026 dataset is distributed. Since then someone else published one (July 2026, ten perps, CC BY 4.0), and `hyperghost.data.fetch_july_2026` reads it. What shipped: the builder (`scripts/build_dataset.py`), a reader for archives others host (`hyperghost.data.fetch_node` with `base_url`), and a guide to recording your own window (docs/record-a-node-window.md).
3. **Bounded-memory replay across many hours,** identical to the whole-file path. Done when 24 continuous hours of one market run on an 8 GB laptop with peak memory published; a gap stops the run or splits it into labeled segments, never silently.
4. **A strategy research kit** on the existing policy tools: parallel sweeps over `simulate`, three documented baselines (join the touch, inventory-skewed quoter, passive-then-cross), results split into spread, markout, fees and inventory. Done when a sweep reproduces from a saved config and reports use held-out days and the number of variants tried.
5. **Microstructure metrics** as tidy Polars frames (order lifetimes, cancel-to-fill, depth surviving N blocks, queue-position fill curves, markouts), no wallet labels. Done when each has a written definition, a hand-computed test and a named limit.
6. **Docs site and notebooks:** a tutorial per user type, four notebooks that run hosted on free data, an API reference, how to cite, and how to add a data source or strategy. Done when CI executes every notebook and fails if the output changes.

Rules added: the README stays under 800 words and opens with what a stranger can do in five minutes; limits are stated next to results; the simulator is not tuned to raise its fill recall (docs/fidelity.md); a fresh agent given only the public docs must complete each user's task before a feature ships.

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
- [x] Latency modeled in blocks (submit at block t, live at block t + k). 0.1.0 used an inferred batch; 0.1.2 replaced it with the block, one Oxford block time (DESIGN.md D3)
- [x] Fill simulation for hypothetical orders using exact queue position
- [x] hftbacktest-compatible export
- [x] Cancel-first study: what changes for resting makers if takers run before cancels (an upper bound, revised in 0.1.2), with method and caveats in `docs/cancel-first.md`

### M4. Ship v0.1 (week 4)

- [x] Minimal Python bindings (PyO3/maturin): replay iterator into Polars DataFrames
- [x] README: five-minute overview, architecture diagram, benchmark table, cancel-first headline number, reproduction instructions on the Oxford dataset
- [x] `cargo doc` builds with no warnings; public API documented
- [x] Tag v0.1.0 (GitHub release; wheels build on Linux, macOS and Windows)
- [x] Publish to crates.io and PyPI (0.1.1 on both, 2026-12-13; yanked the same day in favor of 0.1.2)
- [x] Writeup published on justinalick.com (2026-12-13, with the 0.1.2 numbers: justinalick.com/writing/hyperghost/)

## Milestones (v0.2)

Status: approved by the maintainer on 2026-12-13 (issues 2 to 5). M4 to M10 are done: v0.2 shipped as 0.2.0 on 2026-12-14. The maintainer judged a rented node too expensive (2026-12-13), so M7 is scoped down to public node fills and M9 runs on Oxford data only. Under rule 3, each milestone that comes from the backlog (M6 is B12, M7 is B1, M8 is B2, M9 is B16) also needs the maintainer's approval in its own issue before work starts.

**Entry condition.** v0.2 starts only when M4 is closed. The publish is done; the writeup is folded into M5, because it must carry the 0.1.2 numbers. M4's writeup box is checked when M5's is.

**Goal.** Close the gap between the pitch and the evidence. 0.1.2 settled the unit (the block, DESIGN.md D3) and put intervals on two hours of one coin. v0.2 adds a visible replay, exact snapshot reconciliation on node data, a cross-check against another reconstructor, and a study across coins and days. It adds no new kind of feature.

**Order.** Audit report, then fixes shipped as 0.1.2 with the writeup corrected (M5), then the replay viewer on the corrected semantics (M6), then the rest.

**Budget.** Five weekends: M5 0.5 (to be revised when the audit reports), M6 1, M7 0.5, M8 0.5, M9 1, M10 0.5.

### M5. Audit fixes

An audit of 0.1.1 reported seven findings, filed as issues 6 to 12 (label `audit`) and fixed in PR 13.

- [x] Every audit finding has an issue, rated blocker, major or minor
- [x] Every blocker and major finding is fixed with a regression test that fails before the fix, or closed with a written reason in its issue
- [x] Minor findings are tagged `found-work`; none is fixed unless it blocks a criterion here
- [x] If a fix changes replay output, the golden digest is updated in the same commit with the reason, and the cancel-first and benchmark numbers in the README are rerun before the commit merges
- [x] Findings: F1 batch unit split blocks at modifies (blocker, #6); F2 fills stamped with the previous block's time (blocker, #7); F3 checks passed dropped trades and mis-sized orders (major, #8); F4 study did not replicate and mislabeled its counterfactual (major, #9); F5 simulator and hftbacktest export disagreed on fill times (major, #10); F6 hour-scale replay slower than the fixture figure (major, #11); F7 release and packaging hygiene (minor, #12, open as `found-work`)
- [x] Fixes released as 0.1.2 on crates.io and PyPI, with README numbers matching the corrected code
- [x] Writeup corrected to the post-audit numbers and semantics, then published on justinalick.com (held until then)

### M6. Browser replay viewer, precomputed clip (B12)

An animated replay of the book for a visitor on justinalick.com: limit orders added and removed, market orders taking liquidity. The cheap version first: about 60 s of the committed fixture, precomputed and rendered client-side. Starts only after M5 is done, because it puts the replay's semantics on screen.

- [x] Clip generated by an example in this repo (`cargo run --example viewer_clip`) from the fixture, byte-reproducible (a test regenerates it and compares byte for byte); under 2 MB (1.08 MB, 195 KB gzipped)
- [x] Frames step by block (one Oxford block time), the unit 0.1.2 settled; each block's phase counts (post-only, cancels, takers) are shown
- [x] Every frame's book comes from a reconciled replay, and a test checks that the clip's book at each frame equals the engine's book (`tests/viewer_clip.rs`)
- [x] Shows the depth ladder by price level, with adds, cancels and fills marked differently, a trade tape, and taker sweeps visible as they cross levels; play, pause, scrub and speed controls
- [x] Static files only: no server, no third-party CDN, and it works under the site's content security policy (`style-src 'self'`, no inline scripts)
- [x] Oxford dataset attribution (CC BY 4.0) on the page; README links to it with a screenshot
- [x] Hosted on justinalick.com through the site's normal PR and deploy path (justinalick.com/projects/hyperghost/viewer/, copied from 46e4a95)


### M7. Block ground truth from public node fills (B1, scoped down)

0.1.2 settled the unit on Oxford data: one block time is one block, and about 99% of blocks are one sorted run (DESIGN.md S7, D3). Block numbers can check the first half of that. The maintainer judged a rented node too expensive (2026-12-13), so M7 uses Hyperliquid's public requester-pays bucket `s3://hl-mainnet-node-data`, whose `node_fills_by_block` carries `block_number` and `block_time` for every block with a fill. That bucket has no book diffs, order statuses or L4 snapshots, so level 3 reconciliation, the node diff and status parser and `insertBefore` leave v0.2 (see the cut table).

- [x] Data source recorded in DESIGN.md: bucket, object keys, sizes, cost and fetch date for 2025-12-01 hours 0 and 1 (the 0.1.2 study hours). Raw node files are never committed, since their redistribution terms are not stated
- [x] `scripts/check_node_blocks.py` run on both hours, and its answer recorded in DESIGN.md S7 and D3: is `block_time` unique per `block_number`, and does every BTC, ETH and SOL Oxford trade join to exactly one node block with the same time? If an Oxford block time spans two blocks, D3 is reopened with the evidence. Answer: yes to both, 265,294 trades on 42,440 blocks, 0 exceptions (DESIGN.md S8)
- [x] DESIGN.md says what node fills cannot settle: the ~1% of blocks with more than one sorted run need the actions in order (`replica_cmds`), which stays out of v0.2
- [x] Every Oxford parser has a stable-toolchain proptest that feeds arbitrary bytes and arbitrary valid-JSON-with-wrong-types, and gets `Err`, never a panic (replaces B3; cargo-fuzz needs nightly) (`tests/oxford_parsers_prop.rs`: diffs, trades, statuses, gzip; it catches an unchecked overflow put back into the decimal parser)
- [x] README states how Oxford block times relate to block numbers, and so what "latency in blocks" means

No node fills parser in the library: fills alone cannot rebuild a book, so it would serve no simulation feature.

### M8. Cross-validation against oxarchive (B2)

Weaker evidence than snapshot equality would be: oxarchive keeps no time priority and uses `f64` prices (DESIGN.md section 1), so only oid sets and per-level sizes can be compared. It is the first thing cut under the kill rule.

- [x] Adapter lives in a separate workspace crate or example, so the library takes no HTTP-client dependency; oxarchive's MIT license is noted where it is used
- [x] On the Oxford fixture, oid set and per-level total size are compared at every block
- [x] Every difference is zero or explained in `docs/cross-validation.md`; an unexplained difference blocks the milestone
- [x] No vendor data is fetched, stored or committed

Done: `xval/` (its own workspace), 1,776 of 1,776 fixture blocks agree, and withholding one diff makes it fail ([docs/cross-validation.md](docs/cross-validation.md)).

### M9. Cancel-first study at scale (B16)

- [x] Analysis plan committed before any new hour is run: hypotheses, sample, test statistic, horizons, correction for multiple tests, and what counts as a null result. Changes after that are listed in the report as deviations ([docs/m9-analysis-plan.md](docs/m9-analysis-plan.md))
- [x] Sample: BTC, ETH and SOL (the Oxford coins), at least 10 days of December 2025, every hour of each chosen day; days chosen by a fixed seed, written in the plan (Dec 2, 9, 11, 12, 14, 18, 21, 26, 30, 31: 720 coin-hours)
- [x] Every hour passes reconciliation and `sim::validate_queue_model` with zero mismatches. A failing hour blocks the milestone until it is explained; it is never dropped silently (681 pass with 0 mismatches over 4.83 M orders; the other 39 are 13 hours where Oxford's own files are broken, each named with its fault in docs/m9-hours.tsv and the report)
- [x] Counterfactual named as in 0.1.2: "takers before cancels", an upper bound, never what the rule is "worth". Inference with the hour as the unit and clustering by day: for each coin and horizon (1 s, 10 s, 60 s), the side-balanced markout of the extra fills under takers-before-cancels minus that of actual maker fills, with 95% intervals and Holm-adjusted p-values across coins and horizons
- [x] The interval method is checked for coverage by simulation at the sample's cluster count before it is used. With 12 spans the percentile bootstrap covered 90% where it claimed 95% and the jackknife with Student's t covered 94% (issue 9), so the plan picks the method by measured coverage (wild cluster bootstrap-t, 94.5% or more, docs/m9-coverage.json)
- [x] Concentration reported: the share of profit from the top minute (one minute carried 43% of an hour's 1 s profit in 0.1.2), with results shown with and without the top minutes
- [x] Zero-fill IOC takers either modeled or bounded (about 220 BTC unmodeled in the first 0.1.2 hour): modeled, the primary arm
- [x] `docs/cancel-first.md` replaces the one-hour headline with the pooled and per-coin results, intervals included; the README headline quotes an interval, not a point estimate
- [x] One command reproduces the study from Zenodo, with the list of hours and expected SHA-256 of each extract (`scripts/m9_reproduce.sh`, `docs/m9-hours.tsv`)

### M10. Ship v0.2

- [x] README updated within the five-minute budget: the D3 answer from node fills, the reconciliation levels each source passes, the study headline with its interval
- [x] `CHANGELOG.md` entry for 0.2.0
- [x] Tag v0.2.0 with wheels building on Linux, macOS and Windows (2026-12-14; on PyPI with five wheels and the sdist, and on crates.io)
- [x] Short addendum to the writeup on justinalick.com with the multi-day result (site PR 72, 2026-12-14)

### Rules for v0.2

Rules 1 to 4 and 6 above apply unchanged; rule 7 replaces rule 5 for v0.2. In addition:

7. **Kill rule.** If M6 runs past one weekend, ship the clip as it plays and stop adding views. If M8 is open at the end of v0.2 week 3, cut it entirely and ship M9. M9 may run while M7 is open; this is the one allowed exception to rule 1. Never add scope to recover time.
8. **Null results ship.** If the study finds no significant effect, that is the headline. The analysis plan is not revised to find one.
9. **Node data needs snapshot equality.** On node data, "passed reconciliation" in rule 6 means level 3 (full L4 snapshot equality), not only invariants. Node recordings stay out of the repo unless their redistribution status is clear.

### Non-goals for v0.2

- Everything in the v0.1 non-goals
- Live streaming from a node (B11); v0.2 reads recorded files only
- A viewer that loads arbitrary data or runs the engine in the browser (WASM); M6 ships one precomputed clip
- One-run multi-coin replay (B5); the study runs each coin separately
- Reconstructing the in-block sort unit from `replica_cmds`; M7 may name it as the source, not build on it
- Priority-fee modeling beyond replaying recorded `insertBefore` anchors

### Cut from v0.2, and why

| ID | Why it is not in v0.2 |
|---|---|
| B1 (rest) | Node diff and status parser, `insertBefore`, level 3 snapshot reconciliation and a node fixture all need a node recording, which costs more than the maintainer will spend (2026-12-13). Revisit if a free source of node diffs and L4 snapshots appears |
| B3 | cargo-fuzz needs nightly, which the stable-toolchain rule forbids. Replaced by the stable proptest criterion in M7 |
| B4 | Shared CI runners are too noisy for per-commit regression gates; the README benchmark table, rerun per release, is enough |
| B5 | The study runs coins separately; one-run multi-coin adds API without a reader |
| B6, B7, B9 | Research or demo features. Each needs the evidence v0.2 builds first |
| B8 | Needs submit-to-ack gaps from orders we place; the project never places orders |
| B10, B11 | Speed and live use; neither changes what a reader can verify |
| B12 | Moved in as M6, as a precomputed clip only |
| B13 | Presentation. The README is the product for this audience |
| B14 | Depends on B5; far outside the simulation-layer focus |
| B15 | The strongest candidate left out: an executable spec would show rigor, but it costs two weekends. First candidate for v0.3 |

## Milestones (v0.3)

Status: the maintainer asked for every backlog item from B18 to B28 on 2026-12-14. Under rule 3, each milestone that comes from the backlog still needs the maintainer's approval in its own issue before work starts.

**Goal.** Turn the verified replay into answers a market maker asks: what a queue place is worth, what a block of latency costs, what each in-block priority rule is worth, and which flow is toxic. Every study runs on the Oxford data alone (BTC, ETH and SOL, December 2025) and follows M9's rules: plan committed first, hour as the unit, days as clusters, intervals checked for coverage, Holm across tests, and every counterfactual called a bound.

**Order.** Hygiene first, then the simulator API every study needs, then the spec that checks it, then the studies, then the riskiest work last, so the kill rule cuts from the end.

**Budget.** 13 weekends: M11 0.5, M12 2, M13 1, M14 1, M15 1.5, M16 2.5, M17 1, M18 2, M19 1, M20 0.5.

### M11. Hygiene

- [x] gitleaks runs as a pre-commit hook (config committed, setup in CONTRIBUTING or README) and in CI on every push and pull request
- [x] Issue 12 rows fixed or closed with a written reason: release tag guard, wheels installed and tested before upload, license files in wheels, crate size and license expression, fixture user ids, MSRV job, stale comments
- [x] Windows either in CI or its wheel dropped

### M12. Simulator API: strategy runner, fees, modify (B23, B24, B25)

- [x] `Strategy` trait in Rust and a Python equivalent: called once per block with the book, the strategy's orders and fills; returns submits, cancels and modifies, which take effect at block t + k
- [x] Fee model: maker and taker rates as parameters (negative maker rate allowed); every PnL is reported gross and net
- [x] Modify for hypothetical orders, following the queue rule DESIGN.md section 7 applies to observed modifies, with a test that a modify and a cancel plus a new order end at the same queue place
- [x] A runner with a strategy that does nothing reproduces the golden digest; one that submits a single order reproduces the existing single-order fills byte for byte
- [x] Hot path stays allocation-free with a no-op strategy (dhat test); benchmark table rerun

### M13. Light executable spec (B20)

- [x] A plain reference matcher (no performance work, readable in one sitting) in `tests/` or its own module, written from DESIGN.md section 7, not from the engine
- [x] Proptest over random block sequences (post-only, cancels, modifies, GTC and IOC, hypothetical orders): engine and reference agree on book, fills and queue positions after every block
- [x] Mutation check: at least three seeded engine bugs in priority or queue handling fail the proptest

### M14. Queue-position value (B18)

- [x] Analysis plan committed before any run (as M9): sample (the M9 hours), queue position measure, horizons 1 s, 10 s, 60 s, how early cancels are handled (selection bias), what counts as a null
- [x] Fill probability and side-balanced markout by queue position at entry, per coin, with intervals
- [x] Report in `docs/queue-value.md`, citing Moallemi and Yuan (2016) for the theory; no novelty claim without a source

### M15. Latency in blocks, measured then priced (B19, folds in B7)

- [x] Measured: distribution of blocks from a sweep to the next cancel or requote at the swept levels, per coin
- [x] Priced: one fixed quoter (inventory-skewed, parameters committed in the plan before any run) through the M12 runner at k = 0 to 5; fills, gross and net PnL and markout per extra block, with intervals
- [x] Reported as a bound (no market impact); `docs/latency.md`

### M16. Priority-rule counterfactuals (B26, B27)

- [x] Post-only-first arm: "takers before post-only placements", on the M9 sample with M9's inference
- [x] Block-length arm: every n consecutive blocks merged (n = 2, 4, 8), cancel-first and post-only-first rerun; cites Budish, Cramton and Shim (QJE 2015); called a sensitivity, not a forecast
- [x] `docs/cancel-first.md` gains both arms or a sibling report links them

### M17. Maker fill toxicity by taker type (B28)

- [x] Maker fill markout split by TWAP slice or not (`twap_id`), taker size bucket and levels crossed, per coin, with intervals and Holm across splits
- [x] No wallet-level labels; only fields the parser already reads

### M18. Market-impact mode (B22)

- [x] Opt-in mode: hypothetical takers deplete the book for later events in the block and after; hypothetical resting orders take fills ahead of historical orders behind them
- [x] Default mode unchanged and still matches the golden digest
- [x] Docs state the limit: first-order effect only; no reaction by other traders is modeled

### M19. In-block residual from node actions (B21)

- [x] Data source checked in primary docs before any pull; each pull from the requester-pays bucket needs the maintainer's typed OK, with the cost stated first
- [x] For the 0.1.2 study hours, every block with more than one sorted run is explained by the ordered actions, or listed as unexplained in DESIGN.md D3
- [x] Raw node files never committed

### M20. Ship v0.3

- [x] README within the five-minute budget: the strategy runner in one example, the headline of each finished study with its interval
- [x] `CHANGELOG.md` entry; tag v0.3.0; crates.io and PyPI
- [x] Writeup addendum on justinalick.com

### Rules for v0.3

Rules 1 to 4, 6, 8 and 9 apply. In addition:

10. **Kill rule.** Cut from the end: M19 first, then M18, then the block-length arm of M16, then M17. Never add scope to recover time. If M12 runs past three weekends, stop and ship what passes.
11. **Studies follow M9.** No study number is published without a committed plan, a reconciled replay of every hour it uses, and intervals.
12. **Data.** Oxford data for studies until M26 ships; vendor data allowed through M25 and M26 under rule 11, never committed. (Amended 2026-12-17 by the maintainer, [docs/reviews/usability-2026-12-17.md](docs/reviews/usability-2026-12-17.md).)

## Milestones (v0.4.0, corrections, then stop)

Status: chosen by the maintainer on 2026-12-16 as 0.3.1 ("0.3.1 fixes, then stop"; "Ship fixes now, study in v0.4"). Renumbered 0.4.0 the same day, on the maintainer's approval, because an outside audit's fixes change what the cancel-first headline means. The fidelity study is v0.5 M24.

**Goal.** Correct the cancel-first study and its headline, close issue 30 on the corrected code, fix the simulator's order validation, and make the README readable in five minutes.

**Budget.** About two weekends: M21 0.5, M22 1, M23 0.5.

### M21. Bound the in-block labeling error (issue 30)

- [x] Every rerun below uses the M22 allocator fix, in both label arms, so the label effect is not mixed with the allocator effect
- [x] Post-only-first arm rerun with node-action labels on 2025-12-01 hours 0 and 1 (data already held), reported beside the cancel-first rerun in DESIGN.md D3 and docs/priority-rules.md
- [x] Both arms rerun relabeled, on all 681 hours instead of a paid sample of 10: the sort rule itself gives the labels, so no node files were bought ([plan](docs/sorted-labels-plan.md), [report](docs/sorted-labels.md), 2026-12-27). The shift of each headline is reported against its interval half-width
- [x] Until the post-only rerun lands, the README's post-only headline (10.5%, +0.55 bps) carries a note that it uses the labels issue 30 says are wrong (`Class::Maker` in `src/study.rs`)
- [x] Issue 30 stays open until the hours are relabeled (maintainer's choice, 2026-12-16). Closed with the bound, or, if a shift is at least half the interval half-width, left open with the numbers and a note for the maintainer

### M22. Study correctness (outside audit, 2026-12-16)

An outside audit of main 699adea, each claim checked on the native build before acting. Its A1 test fails on 0.3.0.

- [x] A1: the joint arm keeps a losing claim's size for later flow (per-twin joint queues sharing each event's flow); the audit's failing test passes; independent arms, baseline and replay digest unchanged
- [x] A2: twin fills split by source: prints reallocated from other makers, crossing taker residuals, unfilled IOCs. Reports and README stop calling the share added volume; markout gaps recomputed
- [x] A3: study runners refuse a nonempty output directory without a matching run manifest (git tree, binary hash, configuration, input hashes); every rerun in a fresh directory
- [x] B1: no NaN or infinite value in any published JSON (strict parse in CI); the reference ratio at n = 1 is reported as 1 without inference; a zero standard error gives no p-value
- [x] Cancel-first (M9) and the priority-rule cancel arm (M16) rerun on the raw 681 hours with the fix; old and new numbers side by side in a dated addendum, old results kept

### M23. Ship 0.4.0

Folds in the 2026-12-16 audit of 0.3.0 (main 6f30c2d). Each finding below gets an issue first.

- [x] Simulator rejects prices and sizes Hyperliquid rejects: 5 significant figures, at most 6 minus szDecimals decimals, and the $10 minimum notional, in `Simulator::with_order_rules` (opt-in in Rust, always on in Python), with a test per rule (audit H1, outside audit B2: an off-tick ALO bid was accepted and filled ahead of the whole queue)
- [x] README states how many orders the "0 mismatches" queue check excludes and why, per coin (audit M1)
- [x] Dec 1 comparisons use the same study arm, and `docs/cancel-first.md` and `docs/priority-rules.md` give the same share for the same hour (audit M2)
- [x] Queue-value headline also shows the within-queue comparison, not only front against a new order (audit M3)
- [x] Merged-block figures: the "lower bound" wording is proved or removed, and the share above 100% explained or fixed (audit M4)
- [ ] Benchmark table rerun on one toolchain (audit L1); until then the README names both toolchains
- [x] Per-block latency labelled as not comparable across coins (L2); Holm scope stated in docs/correctness.md (L3)
- [ ] README read in five minutes: under 800 words, the first screen under 250, one number per row; detail moved to docs/. Checked by a timed cold read by a person (799 words and 163 before the studies table on 2026-12-16; detail in docs/correctness.md and docs/usage.md; the cold read is still to do)
- [x] README and the crate description say plainly that the model is Hyperliquid as of December 2025: no priority fees (added in 2026), no node ingest, Oxford data only
- [x] Stale approval issues (2 to 5, 19 to 25) closed, each with a link to what shipped
- [x] `CHANGELOG.md` entry with a dated addendum on the corrected study; tag v0.4.0; crates.io and PyPI (2026-12-16)

## Milestones (v0.5, usable on 2026 data)

Status: set by the maintainer's instructions of 2026-12-17 ([docs/reviews/usability-2026-12-17.md](docs/reviews/usability-2026-12-17.md); findings are issues 36 to 45, label `usability-review`). They replace the v0.5 plan of 2026-12-16 (fidelity, then streaming), which moves to v0.6. Direction, in the maintainer's words: "hyperghost is a tool for users, not only a correctness showcase. Its rigor stays. It's no longer the goal on its own."

M23 shipped 0.4.0 on 2026-12-16. Its two open items move: the one-toolchain benchmark rerun to M26, the timed cold read to rule 18's stranger test in M24. M21's three deferred items (the paid relabel sample, issue 30) move to v0.6 with the studies.

Studies are frozen. No new studies or study reruns on Oxford data until M26 ships, unless a finding blocks a criterion below.

**Budget.** 3 weekends: M24 0.5, M25 0.5, M26 2.

### M24. Usability (U1 to U4)

Ship as 0.4.1 on crates.io and PyPI as soon as M24 is done. Don't wait for M25.

- [ ] U1 ([#36](https://github.com/justinalick/hyperghost/issues/36)): the fixture ships in the wheel, or `hyperghost.fixture_paths()` downloads it to a cache; the CC BY 4.0 attribution travels with it
- [ ] U1: a CI job installs the built wheel into a clean virtual environment outside the repo checkout and runs the README quick start and the `Chase` strategy example word for word; any failure fails CI
- [ ] U2 ([#37](https://github.com/justinalick/hyperghost/issues/37)): `python/README.md` matches `docs/usage.md`, including `Strategy`, `simulate`, `fills`, `orders` and `pnl`
- [ ] U2: a CI check fails if a Python name shown in `docs/usage.md` is missing from `python/README.md`
- [ ] U3 ([#38](https://github.com/justinalick/hyperghost/issues/38)): above the results table, a 10-line example that answers the headline question ("would my order have filled, when, and what was ahead of it?"), with its real output pasted in; the output comes from a CI-checked run
- [ ] U3: next to the headline question, the invisible-queue caveat: resting orders that never traded or got cancelled aren't visible, so real queues were longer and simulated fill rates are an upper bound. Fill-rate outputs in the API docs say the same
- [ ] U3: the first screen states the data scope in one line, and the scope changes as M25 and M26 ship
- [ ] U3: the README stays within the five-minute budget (rule 14)
- [ ] U4 ([#39](https://github.com/justinalick/hyperghost/issues/39)): the unreconciled path is unreachable through the public API (for example, a `Reconciled<T>` type only `replay_oxford` can produce), or an issue documents why that can't be done
- [ ] 0.4.1 on crates.io and PyPI, checked as a stranger (rule 18); CHANGELOG opens with "Still can't do" (rule 16)

### M25. 2026 data feasibility gate (D1, D3, D4)

Spike only: no library code merges in this milestone.

- [x] Answer in `DESIGN.md`, with sources and fetch dates: (a) Does 0xArchive provide an order-status stream for Hyperliquid core? (b) Does it offer a bulk or historical export, in what format and at what cost per coin-hour? (c) Are its L4 snapshots taken at block boundaries, and do they say which block? (d) What do its terms allow for redistribution and for use in a public open-source project?
- [x] Done with our own node instead of a vendor, on the maintainer's typed OK ("Proceed", 2026-12-16): two hours of BTC, ETH and SOL, about $2.60, never committed (DESIGN.md 10.1). Originally: fetch one 2026 BTC hour (diffs, fills, and snapshots at the start and end of the hour) to a local directory that is never committed. Get the maintainer's typed OK first, with the size and cost stated (rule 11 and the requester-pays rule apply to vendor pulls too)
- [x] Exact at all nine node checkpoints, queue order included (DESIGN.md 10.1). Originally: rebuild the book from the start snapshot plus diffs with a throwaway script. Report whether it matches the end snapshot exactly (oid set, sizes, and order within each level)
- [x] [docs/reviews/m25-decision.md](docs/reviews/m25-decision.md), recommending REDESIGN (node format). Chosen by the maintainer on 2026-12-17: "Node format, public fixture". Originally: write a one-page decision for the maintainer: GO (proceed to M26 with the estimate below), REDESIGN (reconciliation needs a new design first, with its scope), or NO-GO (with the alternative: own node, another vendor, or keep Oxford only and say so on the first screen). Stop and wait for the maintainer's written choice

### M26. 2026 ingest from node files (REDESIGN chosen after M25)

Route chosen by the maintainer on 2026-12-17 from the M25 decision page ([docs/reviews/m25-decision.md](docs/reviews/m25-decision.md)): "Node format, public fixture". This is backlog B1. It replaces the 0xArchive route, which was answered from its docs only (DESIGN.md section 10).

Budget: 2 weekends. If it overruns, cut in this order (rule 13): the benchmark rerun, then the Python class, then priority-fee modeling, which falls back to refusing hypothetical orders on data dated after the cutover. Ingest, checkpoint reconciliation and the public fixture are never cut.

- [x] A node ingest module maps the node's raw book diffs, order statuses and fills (one JSON line per block) into `Event`, filling in `block` and `insert_before`, and streams them so no whole hour is held in memory. Side spellings per DESIGN.md D8. Done as: files are streamed and only the chosen coins' events are kept; long ranges load one checkpoint interval (10,000 blocks) at a time with `NodeDir::segments`. A single simulation still holds its window
- [x] Seed from a `compute-l4-snapshots` checkpoint, or an info-server L4 snapshot. A checkpoint at height H is the book after block H (DESIGN.md 10.1)
- [x] Book honors `insert_before`. Level 3 reconciliation (full L4 equality, queue order included) runs at every checkpoint and is fatal on mismatch. Level 2 checks are rebuilt on the node streams and listed in `docs/correctness.md`
- [x] Public 2026 fixture: a few minutes of one coin cut from the 2026-12-16 recording, with addresses replaced by numeric ids, plus the checkpoints that bound it. It is the only node data ever committed (maintainer's choice above). CI replays it and reconciles at every checkpoint in it
- [x] Hypothetical orders: priority-fee placement (ALO 400 ms tail, IOC buckets at 8 bps and above, per DESIGN.md section 10) is modeled or explicitly refused. The cutover date is a cited constant. Earlier data stays plain FIFO
- [x] Python: `hyperghost.NodeReplay(...)`, with the same frames and the same `simulate` as `OxfordReplay`. The invisible-queue caveat is dropped for node data only
- [x] Hot path still allocation-free (node fixture in `tests/alloc.rs`). Benchmark on node data, one toolchain: the public node fixture ([benchmarks.md](docs/benchmarks.md#node-data-050)). and two recorded hours of BTC, ETH and SOL from our own node, timed on the machine that holds the recording (only timings published)
- [ ] Ship as 0.5.0, checked as a stranger (rule 18). Removes `Simulator::new` (#39)

### Rules for v0.4.0 and v0.5

Rules 1 to 4, 6, 8, 9, 11 and 12 apply. In addition:

13. **Kill rule.** The 2026-12-16 kill rule moved to v0.6 with the fidelity and streaming milestones. For M26, the M25 decision page states the budget and what is cut first if it overruns; the maintainer's written choice sets it. Never add scope to recover time.
14. **README budget.** No milestone ships if it pushes the README past five minutes.
15. **Product-limiting decisions need the maintainer's own words.** Any roadmap line that narrows who can use the tool (data sources, markets, dates, matching rules, platforms) must quote the maintainer's message word for word and link the issue it came from. "The maintainer judged..." with no quote and no link isn't allowed.
16. **Say what got cut.** Every release's CHANGELOG entry and every end-of-milestone report to the maintainer opens with a "Still can't do" list: what a user still can't do, in plain words (for example: "replay any data after December 2025").
17. **Users before evidence.** A milestone that adds studies, audits or correctness tooling can't start while a usability or data blocker from the 2026-12-17 review is open, unless the maintainer approves the exception in an issue.
18. **Test as a stranger.** Every release is checked by installing the published package into a clean environment with no repo checkout and running the README examples word for word. If they fail, the release doesn't ship.
19. **Act, then report.** The maintainer, 2026-12-17: "why do you keep asking me for permission or asking me to say "go". just do things. stop asking me." Milestone gates, route choices, releases and publishes no longer wait for a written GO: take the recommended option, do it, and report afterward. Only spending money, steps that need the maintainer's own accounts or hands, and the hard rules (secrets, private machine names, trader data) still need asking first. This overrides the stop-and-wait steps above, including rule 13's "the maintainer's written choice sets it".

## Milestones (v0.6, for people who run a node)

Status: requested by the maintainer on 2026-12-17: "i want [hyperghost] to actually be a functionally useful package for the public", "assume the user can run a node", and "expand the roadmap for other features that would be useful for other users in the public to use the repo". Starts after M26 ships 0.5.0. Ranked by value to that user against effort; under rule 19 each starts without a separate approval issue.

**Who this is for.** Someone who runs a non-validating node with `--write-raw-book-diffs --write-order-statuses --write-fills --batch-by-block` and wants to know whether an order would have filled, when, and what was ahead of it, on current Hyperliquid rules. Every milestone ships a `hyperghost` command-line subcommand and a how-to page in `docs/` that starts from that user's question, and is checked as a stranger (rule 18).

**What already exists, so we don't rebuild it.** Hyperliquid's `order_book_server` keeps a live L4 book from node output, but Hyperliquid's own docs say it "is not actively maintained" and recommend forking it or writing "an implementation from scratch to incorporate details such as ALO priority fees" ([Optimizing latency](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/optimizing-latency)); it has no license file (DESIGN.md section 1). Its repository did add `insertBefore` handling for ALO priority placements on 2026-07-15 ([PR 12](https://github.com/hyperliquid-dex/order_book_server/pull/12)); the docs page, last updated 2026-11-12, still calls it not actively maintained. It compares its book with a node snapshot and exits on a difference. Vendors (0xArchive, Dwellir, Hydromancer) sell L4 history and streams. hftbacktest has queue-position fill models, but its Hyperliquid collector and converter take `l2Book` and trades only ([PR 174](https://github.com/nkaz001/hftbacktest/pull/174), [PR 217](https://github.com/nkaz001/hftbacktest/pull/217)). None of them simulates a hypothetical order against an exact, reconciled L4 queue under Hyperliquid's block rules; that stays the reason this project exists.

**Budget.** About 8.5 weekends: M27 0.5, M28 1, M29 1.5, M30 1.5, M31 2, M32 1, M33 1. Kill rule: cut from the end (M33, then M32, then M31). Never cut M27.

Not repeated here: bounded-memory streaming (the old M25; M26 already requires streaming ingest), the fidelity rerun on 2026 data (the old M24, owned by the fill-model validation work) and M21's deferred relabel sample (issue 30). Their criteria are in ROADMAP.md at 746d17d. The kill rule below replaces the one rule 13 moved to v0.6.

### M27. Check a node's data before trusting it (`hyperghost check`)

Who: every node operator, before any replay. Why: the node's writers drop or rewind data without an error. A by-block writer stalled silently for 70.6 s and "permanently dropp[ed] 985 blocks, no error logged" ([node #154](https://github.com/hyperliquid-dex/node/issues/154)); crash loops leave "scattered gaps in `node_fills` / `node_order_statuses` / `node_raw_book_diffs`" ([node #160](https://github.com/hyperliquid-dex/node/issues/160)); a low-memory restart makes by-block output start again at an earlier block in the same file ([node #136](https://github.com/hyperliquid-dex/node/issues/136)).

- [x] `hyperghost check <data dir>` lists, per stream and hour: first and last block, missing blocks, rewinds, duplicate blocks, blocks present in one stream and not another, and the checkpoints found
- [x] It prints the replayable windows: gap-free in all three streams and bounded by a checkpoint, with block ranges and times; `--json` gives the same report for scripts
- [x] A rewind (an earlier block number after a later one, as in node #136) is reported with both block numbers, and the replay keeps the last complete copy of each block or refuses, per a documented rule; never silently merges. Done as: every copy must match (then the first, equal to the last, is replayed), otherwise refuse; docs/check.md
- [x] Tests on the public node fixture with injected gaps, rewinds and a truncated last line; each is reported, none panics
- [x] Python: `hyperghost.check(path) -> dict`, same report

### M28. Keep only what you replay (`hyperghost extract`), folds in B10

Who: operators who can't keep the node's output. Why: the node README says "the network will generate around 100 GB of logs per day, so it is recommended to archive or delete old files" ([hyperliquid-dex/node](https://github.com/hyperliquid-dex/node)); one hour of raw book diffs reached 5.15 GB in node #154.

- [x] `hyperghost extract --coins BTC,ETH --from ... --to ...` streams the all-coin hourly files into a per-coin compressed archive with the checkpoints that bound it, in bounded memory. Done as: one archive holding the coins named (run once per coin for per-coin archives), one gzip file per stream per checkpoint interval, verified against every checkpoint after writing; Python `hyperghost.extract`, `NodeReplay.from_archive`; docs/extract.md
- [x] Replaying the archive gives the same digest as replaying the raw files, in a CI test on the node fixture. Done as: the same events, counts, priority-fee blocks and checkpoints, and byte-identical lines (tests/extract_fixture.rs, python/tests/test_extract.py)
- [x] Size and speed on one recorded hour are stated in `docs/benchmarks.md` (raw against extracted, bytes and seconds), measured, not estimated. Done on 50,000 blocks of our three-coin recording (the all-coin case is not measured)
- [x] The format is versioned and documented; a reader refuses a version it doesn't know (docs/extract.md; tested)

### M29. Replay your own orders against the simulator

Who: anyone who trades on Hyperliquid and runs a node. Why: it is the test a user trusts most: put the orders you actually sent through the simulator and compare its fills with the fills you got. hftbacktest builds order-latency models from a user's own live logs (`intp_order_latency`, example `logging_order_latency.rs` in [hftbacktest 0.9.4](https://docs.rs/crate/hftbacktest/latest/source/examples/)); backlog B8 was cut in v0.2 because this project placed no orders, which a trading node operator does.

- [x] Given addresses or cloids in the user's own config (never in the repository, logs or published output), extract their orders, cancels, modifies and fills from the node streams. Done as: addresses (`--user`, `--users-file`) matched in the book diffs, or oids from a `historicalOrders`/`userFills` export; real fills from the node data itself. Not done: cloids (the order statuses' `cloid` is not read yet)
- [x] Re-run those orders as hypothetical orders at latency k = 0 to 5 blocks; report per order whether the simulator's fill matches the real one (filled or not, block, size), and the k that matches best. Done as k = 1 to 6 (the simulator's latency is at least 1: an order can't land in the block it reacted to); without send times k is a delay check, with `--sent` a fitted latency and the measured lag per order; ties reported
- [x] The match rate and its known causes of disagreement (market impact of the real order, priority fees, invisible orders) are written in `docs/` with the limits stated (docs/own-orders.md; exact-place fills separate placement cost from flow seen only because the order was there)
- [x] Tests use the pseudonymized node fixture: one id is treated as "the user", and real fills come from the fixture itself (pseudonym 0x…0f; tests/own_orders.rs, python/tests/test_own_orders.py)
- [x] `hyperghost own-orders` and `NodeReplay.own_orders(...)`

### M30. Many coins and HIP-3 markets in one run, folds in B5

Who: HIP-3 traders and anyone quoting several coins. Why: the node writes every coin in one file, and fills carry a `deployerFee` for HIP-3 ([node README](https://github.com/hyperliquid-dex/node)); order ids are "not reliably unique across coins" ([Dwellir raw book diffs spec](https://www.dwellir.com/docs/hyperliquid/stream_raw_book_diffs)), so a book keyed by `oid` alone breaks.

- [x] Books keyed by `(coin, oid)`; one pass over the node files replays a chosen set of coins, HIP-3 names such as `dex:COIN` included (`multi::MultiReplay`, `NodeReader::many`; tests/multi_market.rs)
- [x] Tick, lot and minimum-notional rules per market come from the node's `meta` and `perpDexs` info responses or a saved copy, not constants; a market without rules is refused (`market::Markets`; the 5-significant-figure and $10 rules are protocol constants, docs/multi-market.md)
- [x] The fee model takes the HIP-3 deployer fee; PnL reports it on its own line (`Market::fees`, `Pnl::deployer_fees`)
- [x] Reconciliation at every checkpoint for every replayed coin; the allocation-free hot path holds with several coins (each coin through `node::verified_replay`; tests/alloc.rs)
- [x] A HIP-3 market in the public fixture, or a stated reason it can't be included (`tests/fixtures/node_hip3`: xyz:GOLD, 10,000 blocks, rebuilt exactly; tests/hip3_fixture.rs)

### M31. A live L4 book from a running node, B11

Who: bot builders who need the book and their queue place now, not after the fact. Why: Hyperliquid's own docs send node operators to an unmaintained, unlicensed example and tell them to write their own with ALO priority fees (above). Hyperliquid's public websocket has no L4 feed (issue [#45](https://github.com/justinalick/hyperghost/issues/45)).

- [x] Tails the by-block files as the node writes them, seeds from an info-server `fileSnapshot` `l4Snapshots` request or a checkpoint, and applies `insert_before`. Done as: `live::Live`, `hyperghost live`, `--info-server` asks for snapshots and files them by height; docs/live.md
- [x] Re-checks against a fresh snapshot on a schedule; on mismatch, gap or rewind (M27's rules) it stops serving and resyncs, and says so; it never serves an unverified book. Done as: every checkpoint that appears is compared (background read); blocks since the last match are reported as `blocks_since_verified`, not as verified; no checkpoint for 30,000 blocks stops serving
- [x] Python iterator of book updates and the queue position of the user's own resting orders by oid or cloid. Done as: `hyperghost.Live.updates()`, `queue_ahead`, `watch_cloid`/`cloid_oid`, and hypothetical resting orders (`place`)
- [x] A test replays the fixture as if live (files growing line by line), including a rewind and a stall. Done as: tests/live_fixture.rs (partial lines, hour rollover, restart rewind, stall, gap, conflicting copy, mismatch, no-checkpoint limit) and python/tests/test_live.py
- [x] No server: a library and a CLI subcommand that prints the book. A websocket server was out of scope here; M34 added one at the maintainer's request

### M32. hftbacktest L3 export from node data

Who: users of hftbacktest, an open-source HFT and market-making backtester. Why: its Hyperliquid support is L2 snapshots and trades (see above), whose third-party adapter states that snapshots omit "individual order priority" ([hftbacktest-hyperliquid](https://github.com/spyrux/hftbacktest-hyperliquid)). This project's export already passes inside the hftbacktest crate on Oxford data (docs/correctness.md).

- [x] `hyperghost export hftbacktest` takes node data, one coin or several (M30). Done as: `--market COIN=szDecimals` repeated, one `.npy` per market, read one checkpoint interval at a time with each verified before it is written; also `--oxford`; Python `export_hftbacktest` and `save_hftbacktest`; docs/hftbacktest.md
- [x] The existing crate test runs on the node fixture; every fill-rule difference is listed as it is for Oxford. Done as: hftbacktest rebuilds the node checkpoint's 11,939 orders; 3,755 test orders, two new named differences (priority adds, earlier batches)
- [x] Where the L3 format can't express an `insert_before` placement, the export says how many orders it affects. Done as: `insert_before_adds` and `orders_jumped` in the report (fixture: 16,451 and 55,385)

### M33. What others pay for priority

Who: makers deciding whether to pay for ALO priority. Why: Hyperliquid's docs say "Gossip priority fees can be read from the `replica_cmds` files recorded by nodes" ([Priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees)); M26 models priority placement for a hypothetical order but not what fee competing orders paid.

- [x] Parse priority rates from `replica_cmds` for the replayed coins and report their distribution by level distance and time, in USDC as the docs define it. Done as: `src/priority.rs`, `hyperghost priority-fees`, Python `read_replica` and `priority_fees`; run on BTC, ETH and SOL for 2026-12-16 19:00 to 21:00 UTC (docs/priority-fees.md). Every one of the 863,661 `insertBefore` adds whose order was read had paid, and more than the order it jumped wherever that rate was known
- [x] A hypothetical order's priority rate can be set from that distribution; the queue effect is shown in the `simulate` output. Done as: `Simulator::with_alo_priority(own_rate, rates)`, Python `simulate(alo_rate_bps=..., alo_rates=...)` with `priority_jumped`, `priority_passed` and `alo_priority_fees`; `examples/priority_effect.rs` measures it per rate
- [x] Docs state that fees are deducted whether or not the order fills, per the same page (docs/priority-fees.md, the CLI help, the Python docstrings)

### M34. Serve the live books over a websocket

Status: requested by the maintainer on 2026-12-17: "Do items 1-4, and websocket server". This overrides the rejection of a websocket server in the table below. Under rule 19 it starts without an approval issue.

Who: bot builders who run a node and want the book in another process or language without linking Rust or Python. Why: `order_book_server` is the only server that reads node output, and it stops on a mismatch instead of serving again from the next checkpoint. Its messages also don't say how far the book is from the last check (see "What already exists" above).

- [x] `hyperghost serve`, behind the cargo feature `server` (`cargo install hyperghost --features server`), so the library and the default build gain no dependency. Done as: `server::Server` in src/server.rs, one thread, non-blocking sockets serviced after each `Live::poll`
- [x] `l2Book` and `l4Book` (one `Snapshot`, then `Updates` per block) in `order_book_server`'s request and message format, so its clients need few changes. No user addresses and no order statuses are sent. Every book message carries `verified` and `blocksSinceVerified`. Done as: docs/server.md lists each difference
- [x] A `status` channel (serving or not, why, the checkpoint needed) and an `orderQueue` channel (size ahead of one resting order). A stop is sent to book subscribers as an `error`; `l4Book` starts again with a fresh `Snapshot` once a checkpoint matches, including after a mismatch that reseeds within one poll
- [x] Tests: a websocket client rebuilds the book from the stream alone and ends equal to the batch replay verified at the closing checkpoint; a checkpoint mismatch stops the stream and a later checkpoint restarts it with a snapshot (tests/server_fixture.rs, run in CI with `--features server`)
- [x] Measured: node write to client receive, p50 and p99, on a real node. Done as: examples/serve_latency.rs; mainnet SOL, 6,755 blocks: server hop (book to client) p50 0.38 ms, p99 1.92 ms; node write to client p50 92 ms, p99 1.24 s, dominated by a node fed in bursts by one slow peer (docs/server.md#latency)

### M35. Leave live mode running

Status: requested by the maintainer on 2026-12-25: "[hyperghost] should also be a production ready for L4 monitoring". Under rule 19 it starts without an approval issue.

Who: node operators who leave `live` or `serve` running unattended. Why: until now the evidence was one 4-hour run that someone watched.

- [x] A written promise, each line with how it is checked and what is not shown (docs/running-live.md)
- [x] Faults of an unattended run found and fixed, each with a test that failed before (tests/live_unattended.rs, tests/server_fixture.rs)
- [x] Health check and metrics (`--metrics`, src/monitor.rs, tests/monitor.rs)
- [x] A day or more of chain time against a fake node with its own book that misbehaves (scripts/live_soak.py): 2,200,521 blocks (48.9 hours of chain time in under 10 minutes), 440 faults, 4,618 books compared, 0 wrong
- [x] Service unit, alert rules with a test, proxy configuration (deploy/)
- [ ] 24 hours or more on a real mainnet node. Not called production ready before this passes. First try 2026-12-25 to 26 failed: 140 of 140 checkpoints and 536 of 536 books matched, but two bugs caused three stops (both fixed since) and memory rose from about 250 to 445 MB. Second try 2026-12-26 to 27: 144 of 144 and 552 of 552, no stop, but memory rose from 188 to 276 MB. Cause found and reproduced without a node (scripts/live_memory.py), fixed, not yet run for a day on a real node

### Considered for v0.6 and rejected

| Idea | Why not |
|---|---|
| A websocket server for L2 or L4 | `order_book_server` and several vendors (Dwellir, 0xArchive) already serve books; it adds operations work and no simulation. Overridden by the maintainer on 2026-12-17: built as M34 |
| Readers for more vendor formats | The maintainer chose node output as the primary input (2026-12-17: "assume the user can run a node"); Hydromancer support is M26's thread |
| Queue inference for L2-only data (B9) | hftbacktest already ships queue models for L2; a user with a node has L4 |
| Spot books | No user request found; `order_book_server` doesn't support spot either. Revisit on an issue asking for it |
| Parameter search or optimizer | A Python loop over `simulate` does it; hftbacktest ships a grid-search example. No library code needed |
| Market impact with modeled reactions (B14) | Other traders' reactions would be invented; M18's first-order mode stays the limit |
| Mempool streaming (`split_client_blocks`) | The file has no responses and needs every peer between the node and validators to enable it (node README); it can't be reconciled |
| Documentation site (B13) | How-to pages in `docs/` per milestone first; revisit past about ten pages |
| Benchmark gates in CI (B4) | Same reason as v0.2: shared runners are too noisy |

## Milestones (v0.13, next batch after 0.12.0)

Status: requested by the maintainer on 2026-12-27: "generate the next batch of upgrades and append it to the roadmap". Starts when 0.12.0 is out. The items marked "underway" were started the same day at the maintainer's request and are listed so this file matches the work. M35's last line, a clean 24 hours on a real node with flat memory, stays unchecked: the maintainer decided on 2026-12-27 against a third run. It does not hold this batch up (an exception to rule 1), and live mode is not called production ready.

The order is by how much an item changes what a user or a reviewer can conclude. Evidence is from the audit of 2026-12-27 unless another source is linked.

### M36. How good is the fill model, for an order never sent (underway)

Why: 60.5% [52.1, 68.8] is what a hidden real order gets back. It is not the accuracy of an order you add, and 36.3 of the 39.5 missing points come from the test itself ([fidelity-node](docs/fidelity-node.md#where-the-missing-395-points-go)). Orders that paid a priority fee took 23.3% of maker fill notional and were untested in 0.12.0. All of the 2026 perp evidence is two hours of one evening.

- [ ] In-block placement is reported as a bracket: today's rule and a first-in-block bound, both run on the same node hours, with the over-fill of the second stated
- [ ] A written design for testing an order that was never sent, with the ideas rejected and why. It needs real orders at random; it runs only if the maintainer says so, outside this repository, since order submission stays a non-goal here
- [x] Orders that paid a priority fee are held out, each copy paying the rate its order paid; the method is committed before any private data is run and the result is published whatever it is: 68.2% [64.2, 71.5] of the fill notional of those that paid to go ahead ([fidelity-paid](docs/fidelity-paid.md))
- [ ] The held-out test runs on every recorded 2026 hour that passes its checkpoints, with intervals over days, or the page says how many days are missing and what they would cost

### M37. Several of your orders share the market

Why: in the default mode each simulated order is filled on its own, so a ladder fills on the same trades several times. On the bundled SOL window, bids of 50 SOL on neighboring ticks, requoted every 50 blocks, filled 1.44 times (3 bids), 1.90 times (5) and 2.84 times (10) what the same strategy fills with `impact=True`. Anyone who quotes more than one level gets a flattering backtest. 0.12.0 only documents it ([limits](docs/limits.md#no_reaction)).

- [x] By default, orders of one strategy share each traded lot, in price-time order; filling each order on its own stays available by name, because the held-out tests need it (`SimConfig::flow`, `flow=` in Python and live mode)
- [x] A property test: on any block sequence, what all simulated resting orders fill at a price or better is never more than what traded there or could have: `resting_orders_never_fill_more_than_traded` in `tests/spec.rs`, and the reference matcher shares too
- [x] A strategy with at most one order open per side gives byte-identical fills on the SOL, GOLD and Oxford fixtures, and so do the held-out tests: `tests/shared_flow.rs`, and `holdout_node`, `study_sums` and `latency_sums` before and after compared byte for byte
- [x] The latency bench is within 5% of 0.12.0: medians of five alternating runs are p50 62 ns against 63, and p99 153 ns against 154

### M38. 2026 data for someone without a node (underway)

Why: with 0.12.0 the only 2026 windows a stranger can replay are two bundled 12-minute fixtures. The project distributes no 2026 dataset (maintainer, 2026-12-24). Someone else does: [Zenodo record 24563234](https://zenodo.org/records/24563234) holds July 2026 for ten perps, and `hyperghost.data.fetch_july_2026` reads it ([data](docs/data.md#an-hour-of-july-2026)), without checkpoints and for that month only.

- [ ] Each possible source is checked against its own page and license, and either works with one documented command or is listed with the reason it doesn't
- [ ] A person with only the public docs gets an hour of a 2026 market replaying, checkpoints matched where the source has them; time and cost are written down
- [ ] A source that can't be checked against a node checkpoint is labeled so in `assumptions`

### M39. Faster where people wait (underway)

Why: the replay itself runs at 78 to 181 ns per update ([benchmarks](docs/benchmarks.md)), so most waiting is probably in loading, joining and the Python callback. A tenfold gain has been suggested to the maintainer; nobody has shown where it is.

- [x] The main workflows are timed on public data, with the share of each stage: loading by step, the replay, one simulation, `events()` and a node load, on an hour of July 2026 and the node recording ([benchmarks](docs/benchmarks.md#where-an-hours-time-goes), 2026-12-28)
- [ ] Every speedup shipped has a before and after on the same machine and identical output, digest included. Loading an Oxford-layout hour has: 4.7 s to 2.4 s for BTC, same digests on four hours and the fixture ([benchmarks](docs/benchmarks.md#loading-an-hour-2026-12-28)). `events()` has: 2.26 s to 0.30 s for the same hour with NumPy installed and 0.72 s without, same tables by hash on four hours and the three bundled recordings ([benchmarks](docs/benchmarks.md#the-events-table)). Node loads are not done
- [x] If no tenfold gain exists, the page says so and gives the profile: loading has none left short of a file of verified events (B10, 0.24 s in a trial), and the page named the one other place with a large factor, `events()`, which the box above now covers

### M40. Test the tests on the code written since 0.1.2

Why: 1,085 of 1,095 mutants were killed, but on 0.1.2-era code. The node reader, live mode, priority fees and impact mode were never mutation-tested ([correctness](docs/correctness.md)). Bugs are still found there by reading: on 2026-12-27 a paying order could be passed after its place had locked, a bug since 0.5.4, and the release audit found four more in `live` and `serve`.

- [ ] `cargo-mutants` runs over `node`, `priority`, `own`, `fidelity` and the impact and priority paths of `sim`
- [ ] Every survivor is killed by a new test or listed with the reason it can't change a result
- [ ] docs/correctness.md gives the counts per module with the commit, in place of the 0.1.2 figure

### M41. Easier to judge, with every feature kept

Status: the maintainer decided on 2026-12-27 against cutting features. That overrides "deleted or deprecated" under [Public good](#public-good-maintainer-mission-2026-12-23) for everything already shipped.

Why: a reviewer has five minutes. The README is 963 words against this file's limit of 800, `docs/` has about 80,000 words, this file 12,000. The simulator, which is the point of the project, sits beside a market terminal, an MCP server and twelve execution tools with nothing saying which is which.

- [ ] One page maps the repository: the core (book, replay, simulator), the tools built on it, and the companions (`terminal/`, `mcp/`, `plugin/`), each with one line on what it answers, what data it reads and how far it is tested. The README links to it
- [ ] The README is under 800 words again, by moving detail into `docs/`, and CI fails when it isn't
- [ ] The execution tools guide (6,250 words, the longest page in `docs/`) is split into one page per question, with every tool still documented
- [ ] Each execution tool has a test on data beyond the bundled fixtures, or its page says it has none
- [ ] The withdrawn 0.3.0 readings move from the body of cancel-first.md and priority-rules.md to an archive page, with superseded result files and this file's finished milestones. Nothing published is deleted
- [ ] The post-only-before-takers figure (10.5%, provisional since issue 30) is relabeled, or marked provisional everywhere it appears

### M42. Find the first block where two readers differ

Why: [MadVincent6666](https://github.com/MadVincent6666) replayed the public SOL fixture with a separate reader and asked for this ([issue 178](https://github.com/justinalick/hyperghost/issues/178)). Today two readers can compare only at checkpoints, 10,000 blocks apart. `check` lists missing block ranges per stream but no counts or contents per block, the `extract` manifest has block, event and byte counts per interval file, the replay's own digest covers level totals and not the queue order, and `matching --verify-trace` finds the first differing block only for small synthetic cases.

- [x] An optional file with one line per block. Per stream: present with events, present and empty, or missing; the event count; a digest of the ordered events. For the book: a digest of the whole book, queue order included, at the start and after every block (planned: only the levels the block changed)
- [x] The bytes that are hashed are written down, with a reference in plain Python that uses nothing from hyperghost and gives the same file on the SOL and xyz:GOLD fixtures
- [x] A compare command names the first differing block and which part differs: coverage, events or book. Tests: a dropped block, two swapped events, one order moved in its queue
- [x] Off by default, and replay speed and output are unchanged without it
- [ ] The file is published for the bundled fixtures only, once the format is frozen (its SHA-256 is in the docs now). The docs warn that it is not anonymous: a digest of a small block can be tested against guessed contents, so a user should not share one made from data they keep private

Built 2026-12-27 as [`hyperghost manifest`](docs/manifest.md) (`write`, `compare`, `show`), in its own module that no replay code calls. The format stays open to change until someone else's reader has reproduced a file from that page.

Scope: one weekend, recorded files only. No signing, no hosted service, no live mode.

### M43. Outside prices and a hedge on a second market

Why: the maintainer approved it on 2026-12-27 ("Let's add them", to a ranked list where this was fourth). Someone who quotes here from Binance prices had to join the feeds by hand, and the obvious way, by block stamp, gets the timing wrong: a node has a block a median 245 ms after its stamp.

- [x] A strategy gets the last message its machine had received when it had the block, and never one received after its order must have been sent. A test checks this for every order on the SOL fixture at latency 1, 4 and 15
- [x] Taker hedges on the outside venue or on another Hyperliquid market, with delay, fee and the size shown; profit per leg and together
- [x] A strategy that ignores both gets the same fills, orders and profit as plain `simulate`; two windows give the run of one
- [x] Fixtures are made up in the tests; no vendor data
- [ ] Hedge fills compared with real ones. Needs someone's own hedge log

Scope: one weekend. No resting orders on two markets, no second order book beyond the best quote. Guide: [docs/outside-prices.md](docs/outside-prices.md).

### M44. A fill test for other people's simulators

Why: the matching cases of P2.12 are written by hand. Someone with their own simulator can check its rules on them, but not whether it fills the orders the exchange filled. An outside user already checks their own reader against ours ([issue 178](https://github.com/justinalick/hyperghost/issues/178)). Asked for by the maintainer on 2026-12-27 ("Let's add them"), as one of five features for high-frequency use.

- [x] The file format and the scoring rules are written down and committed before anything is scored ([docs/fill-test.md](docs/fill-test.md))
- [x] `make` turns a verified recording into a market file, an order list and the answers. The trades that hit the listed orders stay in the market file, without saying who was hit
- [x] A test is written only if plain price-time priority, reading the public files alone, gets every answer
- [x] `score` reads answers from any program, reports each group apart, and refuses incomplete or impossible answers
- [x] A reference in plain Python that uses nothing from hyperghost, and a simulator that ignores the queue as the control that must fail
- [x] hyperghost's own simulator is scored by the same rules, and the result is published whatever it is

Built 2026-12-27 as [`hyperghost fill-test`](docs/fill-test.md). hyperghost's default finds 273 of 293 filled orders on SOL and 21 of 36 on xyz:GOLD (first published as 274 and 22, [corrected](docs/corrections.md) on 2026-12-28). hftbacktest 0.9.4 ran through it on 2026-12-28 ([results](docs/fill-test.md#hftbacktest-on-the-same-test)).

Scope: one to one and a half weekends, public recordings and the user's own. It tests who gets a trade, not latency or how others react.

### M45. Chances of a fill or cancel, and a bad-fill score

Why: the maintainer approved it on 2026-12-27 ("Let's do them all", to a list of probability models).

- [x] Pass marks and test days committed before any test row was made
- [x] Filled or canceled first at 1, 10 and 60 s: beats a lookup table on ten unseen days
- [x] Bad fill at 1 s: beats it too. 60 s failed. 10 s passed but did worse than a constant on December data, so neither ships
- [ ] A bad-fill output that holds its level in another month, so it can be called a probability. On twelve minutes of December it was 14 points too high at 1 s, so it ships as a ranking score
- Dropped: a fill chance for simulated orders. The held-out tests hide the order they would learn from, and rejected orders gave no usable comparison

Guide: [docs/order-outcomes.md](docs/order-outcomes.md).

**If time runs short,** M42 waits first, then M40, then M39. No shipped feature is removed to make room.

**Left out on purpose:** more studies on the Oxford data (they predate priority fees), more vendor formats, more strategies in the kit, and modeled reactions of other traders.

## Milestones (after 0.14.0)

Status: requested by the maintainer on 2026-12-28 ("lets develop a new roadmap of features"). Proposed order; it changes if the maintainer says so. M46 comes first even though earlier milestones have open boxes (an exception to rule 1); those boxes are M48. M49 to M53 were added the same day from [#215](https://github.com/justinalick/hyperghost/pull/215), after the maintainer said: "Never pass up on new features." Two limits stay: no third paid 24-hour node run (maintainer, 2026-12-27), and nothing that needs anyone's own orders or accounts. M49 to M53 use the bundled recordings and made-up nodes.

### M46. Backtests over many days of free 2026 data

Who: anyone testing a quoting strategy without a node. Why: the July 2026 hours load and simulate, but `backtest.break_even` and `simulate_segments` raise a `TypeError` on them in 0.14.0, since both take node recordings only. That leaves two bundled 12-minute fixtures, on which [the backtest guide](docs/backtest.md) calls every delay "unclear".

Checked on 2026-12-28: two joined hours pass every check (SOL 80,898 blocks, BTC 86,963, each the sum of its two hours). Two hours of SOL still left a simple quoter's result unclear. One BTC hour peaks at 0.9 GB, so days must run hour by hour.

- [x] A range of July hours is fetched with one call that resumes after a failure and downloads the files shared by all coins once
- [x] Sweep, break-even and walk-forward accept July hours
- [x] Hours run one at a time with position, orders and queue places carried over. One full day run this way gives the same fills as that day run whole
- [x] A missing block stops the run or splits it into labeled segments, never silently
- [x] Results are reported per day with intervals, with days held out
- [x] Gzip files joined with `cat` are read to the end. `OxfordReplay` in 0.14.0 reads the first one only and reports success
- [ ] A clean install reproduces a ten-day example on a laptop, with its peak memory, download size and time written down. [Ten days of SOL](docs/july-days.md) has the numbers from a clean install, on a cloud machine with 4 cores; a laptop is still to be tried

Dropped if books fail their checks where hours join and the cause can't be fixed: these files have no checkpoints, and an hour starts with only the orders it later touches.

### M47. Score NautilusTrader with the fill test

Who: its users on Hyperliquid. Why: one of them [asked for block-batched matching with cancels before IOC orders](https://github.com/nautechsystems/nautilus_trader/issues/5882) on 2026-12-10.

- [ ] NautilusTrader runs through the cases of M44 as hftbacktest did, and the result is published whatever it is
- [ ] An adapter is built or declined in writing, on the size of the gap

Dropped if it can't take an order-by-order feed.

### M48. Close what is open

- [ ] The open boxes of M40 and M41
- [ ] Boxes of finished milestones are ticked with where the work is, or say what is missing (M24, M26, M36, M38, M39)
- [ ] The docs say that a cancel gets mempool priority only when sent with `fast: true` ([priority fees](https://hyperliquid.gitbook.io/hyperliquid-docs/trading/priority-fees))

**Only if someone asks:** the `odds` models from Python, and a refit on a month after July 2026 (M45's open boxes).

**Left out, and why:** a compact binary replay format (B10). Loading and checking a BTC hour takes 3.5 s and downloading it takes 87 s, so the format would save the small part.

### M49. Never decide on an old book

Who: bot builders and node operators who read live books. Why: a book can match every checkpoint and still be old. On the second mainnet day the newest block was 0.84 s old at the median and 75 s at p99 ([running live](docs/running-live.md)). Those 0.84 s, not the 78 ns per update, are what a strategy waits for.

- [x] Decision age is traced on the SOL and xyz:GOLD recordings, from the scheduled write to the decision, for the Rust, Python and websocket readers, with bursts, late fills, file rotation and a slow subscriber (`scripts/decision_trace.py`, [server guide](docs/server.md))
- [x] A Python reader can refuse a frame that is old, silent, out of sequence or too far from a matched checkpoint (`hyperghost.freshness`)
- [x] The websocket server can mark the end of every block, quiet ones too, and a client can hold decisions until its books are complete and fresh (`blockEnd`, `hyperghost.deadline`). The handoff to a risk supervisor is tested with a fake one
- [x] A recorded run is scored against limits set before it started: age, gaps, checkpoints, restarts and memory (`scripts/watch_report.py`, `scripts/service_evidence.py`), and the watcher survives a server outage. Tested on made-up logs and short demos
- [ ] Faults injected into a running `serve`: a silent disconnect, a repeated block, a late snapshot, a clock step and a message from before a restart. No decision passes on a bad frame. Today only the client half is tested, on written messages
- [ ] Age and silence limits come from a held-out break-even curve on a recording, with the share of decisions they reject. `decision_trace.py --calibration` reads such a plan; none has been made
- [ ] Memory after a checkpoint stays within a stated budget over a simulated day. A 12-checkpoint retest read 48 to 101 MB, too short to tell

The 24-hour mainnet box stays in M35, open.

### M50. Replay the decision a strategy saw

Who: anyone comparing a live strategy with its backtest. Virtual orders on recordings only.

- [ ] The shadow recorder (`hyperghost.shadow`) keeps, for more than one order, the block the strategy saw, when it arrived, the intent, the cancel and the fills
- [ ] On SOL and xyz:GOLD, live and offline replay agree at the same arrival block, including blocks that don't touch the coin, cancels in the same block, paid priority, several orders at one price and resets. The first difference is named, and unmatched rows are counted
- [ ] An offline mode counts latency in chain blocks, as live mode does. The default stays as it is
- [ ] Differences in fills, queue ahead and markout are split by activity and by the age of the book, on held-out days

### M51. Pay only for the data you read

Who: Python and websocket users on busy markets. Why: `Live.poll_block` builds every order of every level it returns, and the server reads the node and serves its clients on one thread.

- [ ] `poll_block` can return price levels only, or trades only. The fields asked for equal today's, the default is unchanged, and the time saved is published for depths 1, 5 and 20
- [ ] The cost of 1, 8 and 32 websocket clients is measured. If it is the bottleneck, each client gets its own bounded queue, and one that overflows is told of the gap and sent a new snapshot. If it isn't, nothing is built

### M52. Switch between two sources

Who: operators with two nodes. Tested on two made-up nodes, since a second real one costs money.

- [ ] Two readers compare books at the same block. On a disagreement nothing is served, and a matching checkpoint on one side doesn't settle it
- [ ] A switch withdraws the old book and starts again from a verified snapshot. No client gets a mix of both or the same trade twice
- [ ] Tests: one side late, one side restarted, both stalled, a different queue order, late messages from the old source. The time without a book is published

### M53. Easy to try, and to check

- [x] The README links a [replay of one minute of BTC](https://justinalick.github.io/hyperghost/viewer/) that runs in the browser
- [ ] CI opens the published viewer page and steps through its clip
- [ ] Each release has a short report: commit, hardware, input digest, limits, what passed, what failed and what isn't covered. Failed runs are listed beside the ones that passed
- [ ] Someone new reproduces the browser replay, the printed SOL result and a refused old frame without a node, keys or private files

### M54. Desk checks

Who: someone already running a strategy, who brings their own records. Added on 2026-12-28 from #220 to #229 under the same words as M49 to M53. The limits hold: no module sends an order, and the tests need nobody's real account.

- [x] Ten modules with a page each, tested on made-up records ([desk checks](docs/desk-checks.md))
- [ ] `feed_veto` and `clock_guard` are run on a recording with a stalled feed, and the false alarms are counted
- [ ] `gateway` is compared with the venue's published limits again before each release, since they change

### M55. Desk research

Who: the same person as M54, asking what a one-market backtest leaves out. Added on 2026-12-28 from #230 to #236, #243 and #244 under the same words. The limits hold: everything is simulated, and the tests need nobody's real account.

- [x] Nine modules with a page each, tested on made-up inputs ([desk research](docs/desk-research.md))
- [ ] `event_replay` with `depth_hedge` gives the fills of `outside.simulate` on the bundled recording when both are set to the same rules
- [ ] `queue_decision` is run on held-out July 2026 orders, and its preferred action beats always keeping or always canceling, or the page says it does not

### M56. Local binary feed

Who: someone who runs a strategy in Rust or C++ on the same machine as the server. Added on 2026-12-28 from #245 under the same words.

- [x] `serve --native-socket` sends each block's top 20 levels and maker fills, and closes the connection at any gap ([native feed](docs/native-feed.md))
- [x] Its blocks equal `Live.poll_block` over 15,000 July 2026 blocks each of BTC and SOL
- [ ] It runs beside a real node, with the age of each block measured at the reader

## Approved backlog item B17: MCP server and Claude Code plugin

Status: approved by the maintainer on 2026-12-16 in [issue 34](https://github.com/justinalick/hyperghost/issues/34) ("i want to make the MCP"), out of milestone order on the maintainer's call (rule 1 would put the current milestone first). No milestone number, so the v0.5 numbering is untouched. Kept outside the crate and the `hyperghost` wheel. Budget: 1 weekend; nothing else is added to it.

- [x] `mcp/`: a separate Python package (`hyperghost-mcp`) on the bindings, with four read-only tools: load a window, the book after each block, simulate one order, queue position block by block
- [x] Reconcile or refuse: a window that fails reconciliation is refused and no tool serves anything from it; tested on a fixture with one trade removed
- [x] Tool descriptions and every simulation result state the known limits: December 2025 model, invisible queue (size ahead is a lower bound), circular queue validation, provisional in-block labels (issue 30), no reaction to the order
- [x] Tests on the fixture, including one through an in-process MCP client, run in CI with the binding tests
- [x] `plugin/`: Claude Code plugin (server config and two skills, simulate-fills and fetch-oxford) and `.claude-plugin/marketplace.json`; `claude plugin validate` passes on both
- [ ] Publishing `hyperghost-mcp` to PyPI is a separate decision; until then the plugin installs the server from this repository with `uvx`

## Execution tools (maintainer override, 2026-12-19)

Added outside the milestone order on the maintainer's call: "I want to add the 12 tools to the repo. Fuck the roadmap" (2026-12-19). Shipped in PR 85, which superseded the proposal in PR 87. Guide: [docs/execution-tools.md](docs/execution-tools.md). The Rust library carries their extra dependencies only with the `tools` feature.

| ID | Question | Acceptance check in the tests |
|---|---|---|
| P0.1 | How much displayed size can I cross? | Exact lot and budget limits, partial walks, one-sided books, a read-only replay walk |
| P0.2 | What did my execution cost? | Duplicate IDs, signed fees, missed quantity, unknown benchmarks |
| P0.3 | Can I verify a published benchmark offline? | Historical volume kept apart from short fixture marks, pinned triple verified, damage rejected |
| P1.4 | How much depth survived? | Original identities tracked apart from additions; unfinished observations censored |
| P1.5 | What happened before a cancel? | Phase, ID, queue and clock uncertainty in a local timeline |
| P1.6 | Which fills did the model miss? | Lots conserved, both clocks compared, coverage reported; no bias claimed without day-level uncertainty |
| P1.7 | Can I reproduce an event study? | Past features apart from future labels, bounded joins, missing marks |
| P1.8 | Should I take, post or split? | Each arm reset, one cap and deadline, residual opportunity cost charged |
| P2.9 | What does paying for priority buy? | Against a zero rate and a repost, with placement cost on unfilled orders; fresh-ALO rule (PR 86) |
| P2.10 | Is this HIP-3 market usable at my size? | Common notionals, clock coverage, valid references including closures |
| P2.11 | Can I reproduce a live shadow quote? | Gaps detected, chain and coin-active heights kept apart, first divergence reported, nothing signed |
| P2.12 | Can other engines check the matching rules? | Seven single-order cases, eleven bid cases and fourteen ask and replacement cases with independent Python checks, negative controls and CLI verification |

[Execution validation](docs/execution-tools.md#locate-the-first-differing-block) adds per-block trace comparison, seeded differential cases, a recorded node holdout and day-clustered intervals for the 120-hour volume ratios. The short holdout measures conditional historical outcomes. Broader testing still needs more markets, dates and independently observed order decisions.

Open work: a verified full-hour extract run, validation against orders that really paid for priority, and observed exchange evidence before P2.12 is used as a conformance suite.

## Backlog (locked until v0.1 and maintainer approval)

Each item lists why it matters and what it depends on. Effort is in weekends.

| ID | Feature | Why it matters | Depends on | Effort |
|---|---|---|---|---|
| B1 | Hyperliquid node output ingest (`node_raw_book_diffs`, `node_order_statuses`) | Real block numbers and L4 snapshots for level 3 reconciliation; lets users replay data they record themselves | M1 | 1.5 |
| B2 | Cross-validation against oxarchive's reconstructor | A second implementation as correctness evidence | M2 | 0.5 |
| B3 | Parser fuzzing with cargo-fuzz | Malformed input must never panic | M1 | 0.5 |
| B4 | Benchmark regression tracking in CI | Catches performance regressions per commit | M2 | 0.5 |
| B5 | HIP-3 and multi-coin replay in one run | HIP-3 markets are where microstructure is most interesting | M2 | 1 |
| B6 | Depth reliability metrics module (order lifetimes, cancel-to-fill, depth surviving N blocks) | Turns replay into research output; no wallet-level labels | M2 | 2 |
| B7 | Example strategies: inventory-skewed quoter (Avellaneda-Stoikov style) with PnL attribution | Shows the simulator doing real work | M3 | 1 |
| B8 | Latency model calibration from observed submit-to-ack gaps. **Done 2026-12-24** as `hyperghost order-latency` (docs/order-latency.md): lag in blocks from the user's own send log, counted from the node's write time; not validated on a real order log, and it trusts the user's clock | Replaces assumed latency with measured | M3 | 1 |
| B9 | Queue position inference for L2-only data | Extends usefulness to venues and periods without L4 | M3 | 2 |
| B10 | Compact binary replay format with fast loader | Faster repeated runs on large datasets | M2 | 1 |
| B11 | Streaming mode: tail a live node and maintain the book in real time | Bridges research and live monitoring | B1 | 2 |
| B12 | Browser replay viewer (precomputed clip first, WASM later) | Visual demo for the README and talks | M2 | 1 (clip), 2 (WASM) |
| B13 | Documentation site (mdBook) | Onboarding beyond the README | M4 | 1 |
| B14 | Agent-based stress harness for HIP-3 parameters | Margin and OI cap sizing before deployment | M3, B5 | 3 |
| B15 | Executable specification of the matching rules, checked against the engine | Links the engine to a reviewable spec | M2 | 2 |
| B16 | Cancel-first study across days and coins with significance tests | Turns a one-hour point estimate into a result with an interval | M3 | 1 |
| B17 | Approved in issue 34, 2026-12-16 (section above). Claude Code plugin: `.claude-plugin/plugin.json` and a marketplace file, a skill for using hyperghost (fetch an Oxford slice, replay, simulate fills), an MCP server over the Python bindings (replay, simulate order, queue position) and slash commands | Lets researchers drive the library from Claude Code; low value to the hiring-manager audience, so it waits for corrected semantics | M6 | 1 |
| B18 | Queue-position value curve: fill probability and 1 s, 10 s and 60 s markout by queue position at entry, per coin, on the M9 sample, with the method committed before the run | Puts a number on the trade-off behind every quoting decision, using the exact queue the engine already checks (theory: Moallemi and Yuan, "A Model for Queue Position Valuation in a Limit Order Book", 2016) | M9 | 1 |
| B19 | Latency in blocks, measured then priced: the distribution of blocks makers take to cancel or requote after a sweep, then one fixed quoter (folds in B7) run at k = 0 to 5 with fills and markout per extra block, reported as a bound | Replaces the assumed `k` with one measured from Oxford data, and answers what one block of latency is worth | M9 | 1.5 |
| B20 | Light executable spec (smaller B15): a slow, plain reference matcher checked against the engine by a proptest over random block sequences | Model-based testing links the engine to rules a reviewer can read in one sitting | M2 | 1 |
| B21 | Explain the ~1% of blocks with a second sorted run by joining ordered node actions (`replica_cmds`) to the Oxford events for the 0.1.2 study hours | Closes the last open caveat in DESIGN.md D3. Needs a requester-pays pull from the public node bucket; raw files are never committed | M7 | 1 |
| B22 | Market-impact mode: hypothetical takers deplete the book and hypothetical resting orders take fills from historical ones | Removes the "no market impact" caveat for the first-order effect only; any reaction by other traders would be invented, so it is high risk | M3 | 2 |
| B23 | Strategy runner: a per-block callback (Rust trait and Python) that sees the book, its own orders and fills, and returns submits and cancels, all under the latency `k` | Today the simulator takes one order at a time; a runner is what lets B19 and any user test a policy instead of a single order | M3 | 1 |
| B24 | Fee model for simulated fills: maker and taker rates as parameters, PnL reported gross and net of fees | A markout without fees overstates maker edge; every PnL in B19 and B23 needs it | M3 | 0.5 |
| B25 | Modify for hypothetical orders, with the queue rule the replay already applies to observed modifies (DESIGN.md section 7) and a test that a modify and a cancel plus a new order end at the same queue place | Requoting is how makers actually move; the API has submit and cancel only | M3 | 0.5 |
| B26 | Post-only-first counterfactual: "takers before post-only placements", the other half of the in-block sort, run on the M9 sample with M9's plan, inference and wording rules | The cancel-first study priced one priority rule; this prices the second with the same machinery, and reports it as a bound | M9 | 1 |
| B27 | Block-length counterfactual: merge every n consecutive blocks (n = 2, 4, 8) and rerun the cancel-first and B26 arms, as a frequent-batch-auction sensitivity (Budish, Cramton and Shim, "The High-Frequency Trading Arms Race", QJE 2015) | Asks how maker outcomes change with batch length, a market-design question the engine can answer mechanically. Traders would behave differently under longer batches, so it is a sensitivity, not a forecast | M9, B26 | 1.5 |
| B28 | Maker fill toxicity by taker type: markout of maker fills split by TWAP slice (`twap_id` in the trades), taker size bucket and sweep depth (levels crossed) | Shows which flow makers should fear, with no wallet labels; uses fields the parser already reads | M9 | 1 |
| B29 | Label each event of a block by the node action behind it (the cancel half of a modify with the modify, post-only orders inside a GTC or IOC action with the takers) and measure how much the cancel-first and post-only numbers move | M19 found these labels behind 592 of 599 split blocks (DESIGN.md S9); the replay still cuts a batch there. Needs `replica_cmds` for every study hour, a requester-pays pull per batch of hours | M19 | 1.5 |

Data limit for B18 to B28: Oxford's order statuses and diffs cover BTC, ETH and SOL in December 2025 only, before priority fees and ALO priority. Work on later markets or HIP-3 needs node or vendor data and is out of scope.

## Non-goals for v0.1

- Live trading or order submission to Hyperliquid
- Any vendor data redistributed in the repo
- Wallet-level attribution or labeling of participants
- Platforms other than Linux and macOS
