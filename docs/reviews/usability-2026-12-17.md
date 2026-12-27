# Maintainer instructions after the usability review (2026-12-17)

These are the maintainer's instructions to every contributor, as written (dated 2026-12-17, received 2026-12-16). They take priority over the v0.5 section of `ROADMAP.md` where the two conflict; `ROADMAP.md` carries them. Each finding is an issue labeled [`usability-review`](https://github.com/justinalick/hyperghost/issues?q=label%3Ausability-review) (issues 36 to 45), where each factual claim was checked against its source and corrected where it was wrong.

## 1. What went wrong

An outside review on 2026-12-17 found that hyperghost is rigorous but nobody else can use it. The project shipped four releases in four days (0.1.1 to 0.4.0). That time went into five studies, mutation testing and fault injection, all on one dataset covering one month. Meanwhile:

* It reads only Oxford L4 data: BTC, ETH and SOL for December 2025. It has no reader for node output, no vendor adapter and no live input.
* It models matching as it worked in December 2025: plain FIFO, with no ALO priority and no `insertBefore`. On any 2026 data, queue position, the core output, would be wrong.
* The README answers "is it correct and fast?" for a reviewer. It doesn't answer "how do I use it on my problem?" for a user.

The roadmap recorded the decisions behind this ("the maintainer judged a rented node too expensive", rule 12 "Oxford data only... no vendor data"). Nobody surfaced them to the maintainer as decisions that made the product unusable. Section 4 fixes that.

Direction: hyperghost is a tool for users, not only a correctness showcase. Its rigor stays. It's no longer the goal on its own.

## 2. Findings to fix

Each finding has an ID, a severity and acceptance criteria. File each one as a GitHub issue labeled `usability-review` before you start work on it. A finding is done only when every criterion is met in a merged commit (rule 2 still applies).

### Usability (small, do first)

**U1. The Python quick start fails from `pip install` alone (blocker).** The README and `docs/usage.md` point to `tests/fixtures/oxford/...`. Those files are in the repo, not the wheel, so a user who only ran `pip install hyperghost` gets a file-not-found error on the first line.

* [ ] The fixture ships in the wheel, or `hyperghost.fixture_paths()` downloads it to a cache. The CC BY 4.0 attribution travels with it.
* [ ] A CI job installs the built wheel into a clean virtual environment outside the repo checkout and runs the README quick start and the `Chase` strategy example word for word. Any failure fails CI.

**U2. The PyPI page is stale (major).** `python/README.md`, which PyPI shows, says the simulator is Rust-only. `r.simulate` works in Python.

* [ ] `python/README.md` matches `docs/usage.md`, including `Strategy`, `simulate`, `fills`, `orders` and `pnl`.
* [ ] A CI check fails if a Python name shown in `docs/usage.md` is missing from `python/README.md`.

**U3. The README first screen serves reviewers, not users (major).**

* [ ] Above the results table: a 10-line example that answers the headline question ("would my order have filled, when, and what was ahead of it?"), with its real output pasted in. The output must come from a CI-checked run.
* [ ] Next to the headline question: the invisible-queue caveat. Resting orders that never traded or got cancelled aren't visible, so real queues were longer and simulated fill rates are an upper bound. Fill-rate outputs in the API docs say the same.
* [ ] The first screen states the data scope in one line, and the scope changes as Section 3 ships.
* [ ] The README stays within the five-minute budget (rule 14).

**U4. Rust callers can skip reconciliation (minor).** `Simulator` accepts a `Replay` that `replay_oxford` never checked.

* [ ] Make the unreconciled path unreachable through the public API (for example, a `Reconciled<T>` type only `replay_oxford` can produce), or document in an issue why that can't be done.

### Data and model (the main work)

**D1. No data after December 2025 (blocker).** The candidate source is 0xArchive. On 2026-12-17 its MCP endpoint returned BTC L4 diffs up to 2026-12-15, with `blockNumber`, `seq`, `userAddress`, `oid`, `side`, `price`, `diffType`, `newSize` and `insertBefore`. It also serves L4 snapshots and fills. `xval/` already depends on the `oxarchive` crate.

**D2. The 2026 matching rules aren't modeled (blocker for any 2026 result).** ALO orders that pay for priority can be inserted ahead of orders placed less than 400 ms earlier at the same level, which the data expresses with `insertBefore`. Prioritized IOC orders are sorted within roughly 70 ms buckets (DESIGN.md S6). The book already designs for O(1) `insert_before` (DESIGN.md section 8).

**D3. Reconciliation depends on Oxford's three streams (major).** All 28 checks compare diffs, statuses and trades. 0xArchive offers diffs, fills and snapshots. Whether it also offers order statuses is unverified.

**D4. Volume and cost (major).** The diff endpoint returns at most 1,000 records per call. A BTC hour is about 5M updates, so roughly 5,000 calls per hour of data. Whether a bulk export exists, and at what price, is unverified.

**D5. Vendor terms (constraint).** Vendor data is never committed. CI stays on the Oxford fixture. 2026 tests run only where credentials exist and are skipped, with a visible notice, where they don't.

**D6. Live data (deferred).** Hyperliquid's public websocket doesn't publish L4 data. Live use needs a node or a vendor stream. Don't start this until D1 to D3 ship (see M27).

## 3. New milestone order (v0.5, replaces the current v0.5 section)

Carried into `ROADMAP.md` as M24 (usability, ship 0.4.1), M25 (2026 data feasibility gate, spike only, ends with the maintainer's written choice), M26 (2026 historical ingest, only after a GO), and M27 and later. Studies are frozen until M26 ships.

## 4. Process rules

Carried into `ROADMAP.md` as rules 15 to 18.

## 5. What to do first, in order

1. Open one issue per finding in Section 2, labeled `usability-review`, quoting the finding.
2. Open a PR that rewrites the v0.5 section of `ROADMAP.md` to match Section 3, adds rules 15 to 18, and amends rule 12 to: "Oxford data for studies until M26 ships; vendor data allowed through M25 and M26 under rule 11, never committed." Link this file in the PR description.
3. Start M24.
4. After M24 ships and M25's spike is done, send the maintainer the decision page and stop until he chooses.

## 6. Out of scope (unchanged)

* Live trading or sending orders to Hyperliquid.
* Committing any vendor or node data, or anything that identifies a trader beyond what the Oxford fixture already contains.
* Spending money (vendor pulls, requester-pays buckets, rented nodes) without the maintainer's typed OK, with the size and cost stated first.

## Corrections found while filing the issues (2026-12-16)

- D4: 1,000 rows is the default page size of 0xArchive's diff routes; the cap is 10,000. A bulk Parquet export exists at $4/GB with a $12.50 minimum ([0xArchive L4 docs](https://docs.0xarchive.io/rest-api/order-books-l4), fetched 2026-12-16).
- D1: 0xArchive's Hyperliquid core L4 history starts 2026-03-11 01:03 UTC, and `insert_before` is populated only from 2026-07-21 (same page).
- D2: only IOCs paying at least 8 bps are sorted by fee within each 70 ms bucket; below 8 bps the fee shifts effective arrival time. The ALO 400 ms window is continuous, not bucketed ([Hyperliquid docs, Priority fees](https://hyperliquid.gitbook.io/Hyperliquid-docs/for-developers/api/priority-fees), fetched 2026-12-16).
