# How correctness is checked

Moved from the README in 0.4.0; numbers as of 0.3.0 unless stated.

- **Reconciliation:** 28 named checks after every block, on the fixture in CI, on the two Dec 1 hours, and on all 681 hours of the study (24.4 M blocks, 1.03 B book events). Every check has a unit test with an input that fails it. What they pin:
  - *Fills:* each is the next trade of the trade file (order, price, size) and takes the first order of the best level.
  - *Adds:* an order rests with its status size minus what it took on arrival, exactly, for every order type but two. A reduce-only order may rest with less, because the exchange clips it to the position, so its size is pinned only by a later cancel or fill. A position TP/SL of size zero is not checked.
  - *Cancels:* each removes exactly the size its status reports.
  - *Queue order:* adds arrive in the order of their ids, so time priority inside a level is the exchange's.
- **Fault injection:** `examples/inject_errors.rs` corrupts one record per trial and counts what gets past the join, the reconciliation and the queue model. Of 23 kinds of error, 20 are caught in every trial. DESIGN.md section 6 has the table and says why the other three can pass (14 of 400, 2 of 312 and 27 of 51 trials).
- **Queue model against history:** a twin of every traded order must match its fills by the end of every block (fixture in CI: 3,246 trades; the two hours: 141,688; the 681 study hours: 6.67 M trades of 4.83 M orders; 0 mismatches everywhere). Orders that were resized or skipped by the matching engine are left out: 1,417 in the two hours, and 680,794 in the 681 study hours (6% of the checked orders for BTC, 22% for ETH, 29% for SOL). The model is therefore not validated on those orders, which are concentrated in ETH and SOL.
- **Fill times:** every fill is dated by its trade. A second record confirms that time for 98% of the fills in the first hour and 95% in the second; the rest are TWAP slices that leave the order resting, and the run reports their count.
- **Second reconstructor:** oxarchive's L4 reconstructor (separate code, `f64`), fed the same Oxford diffs, matches the book's oid sets, order sizes and level totals at all 1,776 fixture blocks. Both read the same input, so this is a second opinion, not ground truth ([cross-validation.md](cross-validation.md)).
- **Executable spec of the simulator:** a plain reference matcher written from the design notes, not from the engine, must agree with it after every block of random block sequences with random hypothetical orders, cancels and modifies (book, orders, fills, queue positions). Thirteen seeded engine bugs, five of them in the opt-in market-impact mode, each fail it, in CI. Its first run found two engine bugs, now fixed.
- **Property tests** of the book against a simple reference model, and of every Oxford parser: arbitrary bytes and wrongly typed records give an error, never a panic (proptest).
- **What each source is checked to:** Oxford diffs, statuses and trades against each other, every block (the 28 checks). Hyperliquid's public node fills against Oxford's block times: every BTC, ETH and SOL trade of the two Dec 1 hours joins to exactly one chain block (DESIGN.md S8). oxarchive against hl-replay's book, on the fixture. No source with book snapshots is public, so no state is checked against a snapshot.
- **Golden digest** of the replay's output after every block, the same on Linux and macOS.
- **Allocation test:** a counting allocator shows the replay allocates nothing.
- **hftbacktest:** the export runs inside the hftbacktest crate in a test. hftbacktest rebuilds the same resting orders from it, and test orders sent to both simulators fill at the same block time except where the two fill rules differ; the test checks each difference against the data.
- **Mutation testing:** `cargo-mutants` makes 1,208 versions of the library with one change each, and 1,095 of them build. The tests fail on 1,085 of those and never finish on one, where the change makes a loop endless. The other 9 pass, and none of them can change a result (DESIGN.md section 6 lists them). Code added since (the unfilled-IOC arm and the ETH and SOL scales) makes 98 more, and 95 build: the tests fail on 90, never finish on 2, and 3 pass that cannot change a result either. The three fixes that the M9 run prompted make 20 more, and the tests fail on all 20.

## Statistics across studies

The five studies share the same 681 coin-hours and run about 60 primary tests between them. Holm correction is applied within each study, not across all of them. Most adjusted p-values sit at the bootstrap floor, so the conclusions survive a correction across studies, but each study's p-values are not corrected for the others.
