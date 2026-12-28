# How correctness is checked

Moved from the README in 0.4.0; numbers as of 0.3.0 unless stated.

- **Reconciliation:** 28 named checks after every block, on the fixture in CI, on the two Dec 1 hours, and on all 681 hours of the study (24.4 M blocks, 1.03 B book events). Every check has a unit test with an input that fails it. What they pin:
  - *Fills:* each is the next trade of the trade file (order, price, size) and takes the first order of the best level.
  - *Adds:* an order rests with its status size minus what it took on arrival, exactly, for every order type but two. A reduce-only order may rest with less, because the exchange clips it to the position, so its size is pinned only by a later cancel or fill. A position TP/SL of size zero is not checked.
  - *Cancels:* each removes exactly the size its status reports.
  - *Queue order:* adds arrive in the order of their ids, so time priority inside a level is the exchange's.
- **Fault injection:** `examples/inject_errors.rs` corrupts one record per trial and counts what gets past the join, the reconciliation and the queue model. Of 23 kinds of error, 20 are caught in every trial. DESIGN.md section 6 has the table and says why the other three can pass (14 of 400, 2 of 312 and 27 of 51 trials).
- **Queue model against history:** a twin of every traded order must match its fills by the end of every block (fixture in CI: 3,246 trades; the two hours: 141,688; the 681 study hours: 6.67 M trades of 4.83 M orders; 0 mismatches everywhere). Orders that were resized or skipped by the matching engine are left out: 1,417 in the two hours, and 680,794 in the 681 study hours (6% of the checked orders for BTC, 22% for ETH, 29% for SOL). The model is therefore not validated on those orders, which are concentrated in ETH and SOL.
- **Node data:** on the node fixture (10,000 SOL blocks, 2026-12-16), the replayed book equals the node's next checkpoint exactly (11,939 orders, queue order in all 9,255 levels), and twins of 781 traded orders reproduce 931 of 931 fills, priority placements included ([DESIGN.md 10.1](../DESIGN.md#101-the-node-route-measured-2026-12-16)).
- **Held-out prediction** (a different test: the twin does not see the order's trades): [fidelity.md](fidelity.md).
- **Fill times:** every fill is dated by its trade. A second record confirms that time for 98% of the fills in the first hour and 95% in the second; the rest are TWAP slices that leave the order resting, and the run reports their count.
- **Second reconstructor:** oxarchive's L4 reconstructor (separate code, `f64`), fed the same Oxford diffs, matches the book's oid sets, order sizes and level totals at all 1,776 fixture blocks. Both read the same input, so this is a second opinion, not ground truth. On the node fixture, where the node's checkpoint is ground truth, both rebuild the same orders; oxarchive 1.20.0 keeps each level as a hash set, so it does not represent queue order (hyperghost matches the node's order in all 1,418 multi-order levels) ([cross-validation.md](cross-validation.md#side-by-side-on-node-data-050)).
- **Executable spec of the simulator:** a plain reference matcher written from the design notes, not from the engine, must agree with it after every block of random block sequences with random hypothetical orders, cancels and modifies (book, orders, fills, queue positions). Thirteen seeded engine bugs, five of them in the opt-in market-impact mode, each fail it, in CI. Its first run found two engine bugs, now fixed. The spec does not model post-only priority fees (the 400 ms window, `insertBefore` adds, known rates, takers after the fee launch): it generates no `insertBefore` and no block time after the launch. Targeted tests cover those rules instead, and eight more seeded bugs, one per rule, each fail them, in CI.
- **Property tests** of the book against a simple reference model, and of every Oxford parser: arbitrary bytes and wrongly typed records give an error, never a panic (proptest).
- **What each source is checked to:** Oxford diffs, statuses and trades against each other, every block (the 28 checks). Hyperliquid's public node fills against Oxford's block times: every BTC, ETH and SOL trade of the two Dec 1 hours joins to exactly one chain block (DESIGN.md S8). oxarchive against hyperghost's book, on the fixture. Oxford has no book snapshots, so Oxford state is not checked against one; node data is, at every checkpoint.
- **Golden digest** of the replay's output after every block, the same on Linux and macOS.
- **Allocation test:** a counting allocator shows the replay allocates nothing.
- **hftbacktest:** the export runs inside the hftbacktest crate in a test. hftbacktest rebuilds the same resting orders from it, and test orders sent to both simulators fill at the same block time except where the two fill rules differ; the test checks each difference against the data. It runs on the Oxford fixture and on the node fixture ([hftbacktest.md](hftbacktest.md)).
- **Mutation testing:** `cargo-mutants` makes 1,208 versions of the library with one change each, and 1,095 of them build. The tests fail on 1,085 of those and never finish on one, where the change makes a loop endless. The other 9 pass, and none of them can change a result (DESIGN.md section 6 lists them). Code added since (the unfilled-IOC arm and the ETH and SOL scales) makes 98 more, and 95 build: the tests fail on 90, never finish on 2, and 3 pass that cannot change a result either. The three fixes that the M9 run prompted make 20 more, and the tests fail on all 20.

## Node data (0.5.0)

Node files are checked at three levels. Any failure stops the load with the check's name; nothing is skipped or repaired.

- **Level 1, the files read as a stream.** Every line parses, block numbers rise by exactly one (a gap or a repeat in a file is an error; `check::WindowReader`, used when a range is given, drops a repeat only when it is byte-identical and errors on a differing copy), the fills have a line for every block of the diffs, and every price and size is a valid decimal at the coin's scale (`.lz4` is refused with a hint).
- **Level 2, the streams against each other, every block** (`report` counts each). Every maker fill must match an `update` diff of the same order in the same block (`fills_unmatched` must be 0, check `fills`); `update` diffs with no fill may be at most 5% of updates (`node::MAX_RESIZE_SHARE`, check `fills`; the fixture has 9 of 940), since a lost fill otherwise reads as a size cut; with order statuses, every remove must be explained by a fill or a cancel status (`removes_unexplained`); every diff must apply to the book (an update or remove of an order that is not resting, an add of one that is, an update whose price or side differs from the resting order's, or an `insertBefore` naming an order not at that level, fails check `book`), and the book must stay well formed after each block (check `structure`).
- **Level 3, the book against the exchange's, at every checkpoint** (checks `seed` and `checkpoint`). The data must start at the block after the seeding checkpoint, and at each later checkpoint inside the window the replayed book must equal it exactly: every oid, side, price and size, and the order of orders inside every level, which depends on `insertBefore`. A window with no checkpoint after the seed is refused rather than called verified. On the public fixture: 11,939 orders and 9,255 levels equal at block 1,260,160,000, in CI. On the 2026-12-16 recording: all 9 checkpoints, BTC, ETH and SOL (DESIGN.md 10.1).

What these cannot catch: a fill missing together with its diff (the book ends the same, and the next checkpoint agrees), and a fee-paying add that jumped nobody, which carries no `insertBefore`. Both are listed under "Still can't do" in the CHANGELOG.

### When each fault is detected

A fault is found when the reader reaches it. What has already been emitted depends on the path:
- **Batch path:** loads, `check`, `extract`, `forecast`, `holdout` and exports.
- **Live path:** `Live`, `serve`, Python `Live` and the terminal's `node-live`.
- **Raw path:** a caller streaming lines from `node::open` itself.

| Fault | Detected | Batch path | Live path | Raw path |
|---|---|---|---|---|
| Damaged `.zst` frame: checksum mismatch, bad block, cut-off frame, declared size that differs from the content, window over 128 MiB, junk after the last frame | At the end of the damaged frame, or where the frame breaks off; a bad first header at open | Nothing. Every file the load reads is read to its end, including past a requested end, before a result is returned. A `NodeDir` load reads only the hours that can hold the window plus one neighbour on each side; damage in hours further away is not seen (run `check`) | Nothing from that hour. A finished compressed hour is decoded to its end before any of its blocks is used | Lines of the damaged frame before the fault |
| Damaged `.gz` member: CRC mismatch, cut-off member | At the member's end, or the cut | Nothing, as above | Nothing from that hour, as above | Lines before the fault |
| File cut exactly between two `.zst` frames or two `.gz` members | Never: it is a clean, shorter file | With no end given, the window ends at the last checkpoint every stream reaches, named in a warning (`extract`'s manifest `short`, `checkpoints_beyond_data`). With an end given, an error | Blocks of the hour stop early; the next hour starts at the next block or leaves a gap | Lines before the cut |
| Frame without a checksum (`zstd --no-check`), or a plain uncompressed file | Never at the byte level. Only the Level 1–3 checks above apply | — | — | — |
| Malformed line | At the line | Nothing, unless it is the unterminated last line of a plain file still being written, which is skipped | Blocks before it | The line, as an error |
| Gap, or a repeated block that differs from the first copy | At the later block | Nothing, wherever it is up to the last checkpoint, with or without an end given | Blocks before it. Serving stops at that height until a checkpoint reseeds | — |
| Repeated or rewound raw `statuses` line | At the repeat | Nothing | — | — |
| Block time earlier than the latest block time read | At that block | Nothing (replay stops with "time went backwards") | Blocks before it. Serving stops before the block reaches the book, and stays stopped until block time reaches the high mark again | — |
| Event wrong between checkpoints, in a file with no byte checksum | Only if it changes the book at the next checkpoint (Level 3) | Possibly a wrong window, labelled verified | The same | — |

A failed `extract` can leave segment files in the output directory without a `manifest.json`; an archive without a manifest is not a result.

The last row is why a byte-level checksum matters. Corrupt content that ends in the same book at the next checkpoint (an add whose order leaves before the checkpoint, for example) passes every replay check. Keep node archives as `zstd` with checksums (the default) or as gzip.

## Statistics across studies

The five studies share the same 681 coin-hours and run about 60 primary tests between them. Holm correction is applied within each study, not across all of them. Most adjusted p-values sit at the bootstrap floor, so the conclusions survive a correction across studies, but each study's p-values are not corrected for the others.
