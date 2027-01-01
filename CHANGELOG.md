# Changelog

## Unreleased

- **Rerun: the two in-block studies with corrected labels, with the fix of 0.15.0. No headline figure moved.** 0.15.0 fixed the studies so that a post-only order relabeled to taker no longer fills a canceled quote, and gave a bound in place of new figures. All 681 hours are now run again. The fix takes 12 fills worth $2,757 from canceled quotes in the cancel-first study, of $43.2 bn of maker notional, and the share stays 11.30% [10.10, 12.49], 0.000004 points lower. The cancel-first tables are the same in every digit they print. One row of the priority-rule tables changes in its last digit: SOL with windows of eight blocks, +73.717% [+65.104, +82.330] to +73.716% [+65.104, +82.329]. The post-only figures are the same in every hour. Not run again: the page's two rows with the node's own labels, on two hours outside the 681. `study/m9/m9_sums_sorted.tar.gz` and `study/m16/m16_sums_sorted.tar.gz` now hold the second run; the first run's files for the 9 and 50 hours that changed are kept in `m9_sums_sorted_before_fix.tar.gz` and `m16_sums_sorted_before_fix.tar.gz`, and a test holds the page's figures to both ([sorted-labels](docs/sorted-labels.md#a-fix-after-the-run), [corrections](docs/corrections.md)).

- **Fixed: with several orders of yours open on one side, a sweep could lose lots.** When size traded behind your order while an order the exchange was about to cancel still stood ahead, those lots were held for it. If the same sweep then traded through its price before the cancel, the order filled from the new lots as well, and lots held beyond its size went to nobody. Your next order in the queue now gets them. This is `Flow::Shared`, the default; one order per side fills as before.

- **Fixed: the browser viewer counted a TWAP slice's fills as cancels.** The counts under the [one-minute BTC replay](https://justinalick.github.io/hyperghost/viewer/) added everything the exchange runs at the head of a block to "Cancels". In the bundled minute that is 134 fills from TWAP slices, in 16 of the 611 blocks: eight of those blocks read "Takers and fills 0" beside new rows on the tape, and block 423, which holds 35 such fills and nothing else, read "Cancels 35". A fill at the head of a block now counts with "Takers and fills" and a scheduled cancel with "Cancels". Three smaller faults of the page go with it:
  - Back at the start of the clip, the counts of the block shown last stayed lit under "block 0". They are now zero.
  - The tape listed a block's trades best price first, which is the wrong order when a better price trades after a worse one, as in the minute's second block, and no order at all when both sides trade. It now lists them in the order they happened.
  - A step back or a move of the scrubber emptied the tape and showed the last block's trades alone. The tape now holds the last 40 rows before the position, as it does when the clip plays.

  The page shows a recording; no replay result, clip or library function changes.

- **Fixed: Rust's `strategy::Runner::pnl` left out the priority fee of IOC orders** (since 0.13.0, when `Simulator::with_taker_priority` was added). `Pnl::fees` held the trading fees and the post-only priority fees alone, so a Rust strategy whose IOC orders paid for priority read a net profit too high by the whole of that fee, up to 8 bp of what those orders filled at the rates worth paying. Python's `simulate` and `simulate_segments` always charged it, so nothing changes there. No command and no published figure uses the Rust sum with a paid IOC.

- `odds`, `forecast` and `holdout` say what failed when a recording does not pass its checkpoint: the check, the block and the first difference. They said only "node recording failed checkpoint verification". `matching` with an unknown option names all five it takes, not two.

- **Fixed: four checks that could pass, or lose data, when they should not.**
  - `withdrawal.InhibitAudit` could call an account clear after an order or a fill showed up on a disputed account cut and was gone from the next clean one. Anything a disputed cut shows must now be accounted for before the audit clears.
  - `account.DropCopy` did not notice an execution on the wrong side when it arrived before the order's acknowledgment. The same events in the other order were caught. Both now give `side conflict`.
  - `metrics.markouts` skipped blocks where the book had one side and used an older mid. Such a horizon now gives a null mid and markout. The bundled recordings give the same table as before.
  - `serve --native-socket` at its client limit refused a new reader while the place of one that had gone away was still held, until the next block was written. It now checks for closed readers first.

- **Fixed: horizons in float milliseconds lost nanoseconds.** Added to a time of today, a float is good to 256 ns, so `selection` scores, `review(replay=...)` and `research.survival` could mark at the block next to the right one. They now count in whole nanoseconds. **Now refused:** a horizon or `tolerance_ms` that is not a whole number of nanoseconds, such as 1/3, and an infinite `tolerance_ms` in `review`. `survival` needs an integer `time_ns` and gives an integer `end_ns`.

- **Fixed: `review(replay=...)` read a CSV a second time with other rules**, and failed on a header with spaces after a name or on a row with no time. Both parts now use the same rows. Rust has `review::review_with_marks`.

- **Your results can change in these places.** The replay itself gives the same books as before, and no published figure uses any of them except the size split of the toxicity study, which stays the same.
  - **Impact mode with paid post-only orders.** An order that your own taker had used up could still lock your maker's place in the queue after 400 ms. A later order that paid more now passes your maker once the older order has nothing left. One with size left still locks the place.
  - **Impact mode when a recorded taker crosses your resting order.** Your order filled, but the taker's whole size still went on the book, so the same lots stood ahead of your next order and could trade again. Only what your order left of it rests now.
  - **IOC orders with priority fees over several windows.** In a resumed window where the data gave the takers' ranks but no summary of which blocks had paid takers, your unpaid IOC could go before one of yours that paid.
  - **`MultiReplay` over recordings with and without block heights** (Rust). Every block with a height ran before the first one without, so a strategy could see prices from the future. Now, from the first block without a height, all markets go by block time. Recordings that all have heights keep their order.
  - **Millisecond horizons in `metrics.markouts` and `queue_fill_curve`** could come out one nanosecond short: 0.000249 ms counted as 248 ns. The mid at the next block, or a fill exactly at the horizon, was then missed.
  - **`Simulator::submit_replacing` on the other side** (Rust). A replacement could be rejected against the very order it stands in for, or trade with it. It now sees only the rest of that level, in impact mode too. A replacement on the same side, which the fill tests and `own-orders` use, gives the same result as before.
  - **`own-orders --sent` and `own_orders(sent=...)`** took the third column of a CSV as the cancel time whatever its name, so a log with `ack_ns` there canceled each order at its acknowledgment. Columns now go by name when the file has a header. Python also skipped the first order of a file with a byte-order mark and no header.
  - **The size split of `toxicity`** summed dollars, so an execution of exactly $1,000, $10,000 or $100,000 could land one bucket too low. It now sums in whole units. The [published size split](docs/toxicity.md) does not change: all 681 hours, run again before and after the fix, give the same sums byte for byte. The TWAP and level splits do not use this sum.
  - **`outside.Feed.from_replay` over several windows** could show the first block of a window before the last block of the window ahead of it, if the node wrote that one late.
  - **`gateway.simulate`**: replies due in the same millisecond take effect in the order they were sent. They went by the order of your input rows.
  - **Post-only priority when an order that jumped the queue has no recorded rate.** Your order's place could be wrong in three ways, each needing at least one such order. One that jumped after your place was locked still went ahead of you. An order with a known rate that jumped others behind you was put at the back of them, so a later jump counted the wrong ones as ahead of you. And an order you had outbid went on locking your place after it had gone back ahead of you.
  - **`predict::rows`** (Rust) dropped a fill of a resting order when its ID was used again later in the same block. The bundled node recordings have no such ID.
  - **Terminal volume alerts** start at the first moment 20 full 30-second buckets have been seen: up to 30 seconds sooner, and never on a first bucket seen in part.
  - **Terminal depth within a band** left out a level exactly on the edge, such as 2.997 and 3.003 around 3, in alerts and in the liquidity report. Both now compare decimal prices, and `spread_bps` moves in its last digits.
  - **`fill-test run`** with an order at 0.000001, the lowest price: a stand-in for an empty block could reject the order or stand ahead of it.
  - **Terminal alerts on node tapes** keep nanoseconds in their windows, cooldowns and `--forward` marks. A book one nanosecond early could set the mark. Alerts carry `time_ns`, a string, beside `time_ms`, and `interval_ms` can have a fraction.

- **Now refused**, each because it could give a wrong answer without a word:
  - `kit.sweep`: two windows of one market that share blocks, within `train` or within `test`. The shared blocks counted twice, which could change the variant chosen or make the held-out sample look larger. Windows may still meet at a checkpoint.
  - `outside.Feed.from_replay`: windows of more than one market. A hedge on one coin could be priced from another coin's book.
  - `cost` and `cost_series`: a size, a budget or a local book's size that is off the grid by float noise. A budget of 10000.999999999999 bought a lot that costs 10001. Pass decimal strings: `0.1 + 0.2` as a float is refused. Node files are read as before.
  - `ServerConfig::max_buffer` of zero (Rust), when the server binds.
  - `own-orders --sent`: a CSV header without `oid` and `sent_ns`. Any first line that was not a number used to be skipped.
  - `outside.Feed.from_replay`: node windows that do not meet at a checkpoint, or that go back in time.
  - `ctx.hedge` with outside prices, once `on_block` has returned or from another thread. After the last block it gave an id for a hedge that was in no result.
  - `hedged_ledger.from_simulation`: an `end_ns` before the last block was seen or the last hedge answered. `sim.assumptions["outside"]["last_seen_ns"]` gives the first of the two.
  - `research.quality`: reference times that are not integers, and a `max_age_ms` that is not a whole number of nanoseconds. A quote exactly at the age limit now counts as fresh.
  - `repair.RepairLog`: block heights that are not integers. A row at a fractional height was never rebuilt, and its incident closed all the same. A replay that leaves any row pending now fails and keeps the incident open.
  - `availability.node_activity`: times with an offset or more than nine decimals, and a `Z` after a time without a fraction, as in the node reader. Two spellings of the same block time now match.
  - `fill-test`: sizes finer than 0.000001, which the scorer rounded, and an answer key that contradicts its orders. Either could give a wrong answer full marks.
  - `withdrawal.InhibitAudit.cancel`: a client ID that is not a nonblank string.
  - `MultiReplay::new` (Rust): a replay that already failed. Its market looked finished and the rest ran on without it. The error is a new variant, `MultiError::Failed`.
  - `toxicity::run` (Rust): trades whose side or size is not that of their fill event. The Oxford reader already checks both, so no published figure is touched.

- **Fixed: safety checks for a live desk that could open when they should stay shut.**
  - `deadline.DecisionGate` could tell the supervisor to recover in the same call in which the supervisor had failed to confirm a stop. It also took an update no newer than the opening snapshot as current. When its recorder raised, the stop could fail to reach the supervisor, or the watchdog could die: the gate now stays shut with the reason `record_failed` and tells the supervisor directly, once at the failure and once on closing.
  - `withdrawal.InhibitAudit` and `exposure.ShadowLimits` forgot an order or a fill that only the venue or the order system had shown on a disputed cut. Both now wait until a later clean cut accounts for it. `account.Reconciliation` carries the evidence in two new fields, `disputed_orders` and `disputed_fills`.
  - `account.Snapshot` read iterators once to check them and then found them empty, so a difference could go unseen. It now keeps its own copy.
  - `account.Reconciliation` now keeps its own copy too. Clearing the list of issues it was given made a disputed report read as ready.
  - `InhibitAudit` remembers every version of an order that the disputed cuts showed. A working copy could hide a later cancel or a second venue ID. An event it refuses no longer moves its clock or leaves a record.
  - `ShadowLimits` never accepts a client ID twice, even when its finished order has dropped out of the history or was only on a disputed cut. It keeps every ID for its lifetime. A clean cut that it refuses because it contradicts an earlier one now counts as evidence: what it showed must be accounted for before the limits open again.

- **Fixed: `hedged_ledger.Ledger` could post half a trade or transfer** when a later part of it failed, and post the first half again on a retry. A failed posting now changes nothing.

- **Fixed: inputs that a tool read twice or did not copy.** `policies.paired` given its rates as an iterator dropped every paid variant from the summary. `capacity` replayed an empty day after the first run of a generator. `depth_hedge.Depth` and `basis.Book` kept your lists, so refilling a buffer changed an earlier quote.

- **Fixed: the warnings on July 2026 backtests** about missing hours and separate stretches showed one window only when several shared a label or had none.

- **Fixed: `live` and `serve`.** A server at its client limit refused a reconnect in the same turn in which a place came free. A reader that polls and never waits kept one wake-up in memory for every file change.

- **Faster, with the same output.** Live mode looks for the next hourly file in the current and later days only: with 90 days of old files a poll takes 0.26 ms, was 3.8 ms (`examples/live_retention`). It no longer checks checkpoints it has already seen on disk again, and finds the next file of priority fees without sorting them all. While it waits for a checkpoint it no longer moves its whole log at every block. The terminal records a node feed in about 30% less time, and an execution simulation in slices reads recorded queues 10 to 40 times faster; on 2,500 blocks each of SOL and xyz:GOLD the recorded queues are the same byte for byte.

- **Fixed: `delay_ms` in `backtest.break_even`** divided by the number of blocks, not by the gaps between them. On the 12-minute SOL recording a delay of one block reads 85.790 ms, was 85.780. It is now given for fixed delays in a list that also has drawn ones. The saved [ten days of SOL](docs/july-days.md) keep the old count, which moves them by less than one part in 100,000. No PnL changes.

- **Fixed: a strategy `Context` that Python freed on another thread** printed an error, and using one there could panic. A saved one can now be read and freed on any thread. Actions from another thread raise `ValueError`.

- **Fixed, for Rust users:** the websocket server panicked at the first client when `max_buffer` was at most 128 KiB; a bad size in a recording could panic in impact mode instead of giving the replay error; a bid at the lowest possible `i64` price panicked or sorted first. With `Flow::Independent`, more than `u64::MAX` lots traded at one price in one block panicked or wrapped to zero.

- **New: `shadow.Journal(delta=True)`** writes only the new fills with each capture, so a long session's file no longer grows with every fill it has seen. `parity` reads both formats and refuses a file with a row missing or out of order. The default does not change. `Live.virtual_order` takes `maker_start` and `taker_start` to skip fills already read ([shadow](docs/execution-tools.md)).

- **New: several markets in one account** ([guide](docs/portfolio.md)). `portfolio.Portfolio` runs one strategy over several recordings in one pass, with the engine of `simulate`: 24 random runs of BTC and SOL gave the same 31,059 fills. Hooks add margin with cross and isolated pools, oracle, mark and funding prices by receipt time, competing strategies, funded spot legs, an exchange-style TWAP, the scheduled cancel, halts and settlement, stops, liquidation, fee tiers by day and a trace of each order. `fork` copies a run between two blocks, and `portfolio_stress` shocks it. An order a hook refuses is reported, and the run goes on. The hooks follow the exchange's documentation and are tested on made-up inputs, not against a real account.

- **New: six modules that stand alone.** `synthetic` (baskets, spreads, constant maturity), `quote_optimizer`, `queue_survival`, `order_flow`, `discovery` (lead-lag and tradable gaps) and `frame_ring`, which passes the native block feed to several local processes. Tested on made-up inputs; `order_flow` and `frame_ring` also ran on the bundled recordings.

- **New: `serve --native-only`** writes the [native feed](docs/native-feed.md) without opening a WebSocket port. For Rust users, `Live::poll_with` hands each block to a callback without a copy, and `Book::queue_index` answers many queue-position questions about one level: asking for every order of a level with 4,096 orders takes 5.6 ms, was 1.07 s (`examples/queue_index`). At 32 orders it makes no difference.

- **Live mode does less work per block**, with fewer allocations, no second copy of the verification log and larger records parsed in parallel. On the small SOL recording that makes no measurable difference: write to book is 0.39 ms at the median, was 0.41, within the spread between runs. The check of a finished compressed hour now runs on its own thread, so `poll` returns without new blocks while it runs. A damaged hour is still never used in part, and a repaired one is picked up.

- **Fixed: `OxfordReplay` read a trade whose counterparties were lists instead of objects**, as in `"side_info": [[1], [2]]`. That is not the dataset's format and is now an error.

- **New, not in any package: an offline rehearsal of sending orders** ([`live/`](https://github.com/justinalick/hyperghost/tree/main/live)). It records an account's private streams, reserves risk before an order, signs with a throwaway or testnet key, keeps a journal, compares the account with the venue and recovers after a crash. It cannot send an order: the send function always raises. Every status Hyperliquid documents for the end of an order is handled, and 3,051 recorded post-only orders of the public xyz:GOLD window went through its ledger with no dispute. **Still can't do:** trade, sign for mainnet, or clear by itself an order that was reserved and never signed. It has not met a real account.

- **Fixed: more ways the account checks of 0.15.0 could open, or accept a contradiction.**
  - `withdrawal.InhibitAudit` starts its count of clean cuts again when anything traded or changed in between, keeps what a revised cut at the same height showed, and does not clear on an execution on the wrong side.
  - `exposure.ShadowLimits` stays shut after an execution on the wrong side, a revised cut, or an acknowledgment or fill beyond the size reserved. Evidence from a refresh that failed is kept.
  - `account.DropCopy` refuses a fill on a rejected order in whichever order the two arrive, a `filled` status that its fills do not add up to, and more fills than the order's size even when a cancel hides them. It remembers an order's side after it ends, and a finished order can still learn its venue ID once.
  - `deadline.DecisionGate` looks at the age of its data again just before it tells the supervisor to recover.
  - `freshness` keeps the greatest age a frame reached at any timer check, so a system clock set back cannot make it fresh again.

- **Fixed: `metrics` when an order ID comes back after it was removed.** `order_lifetimes`, `cancel_to_fill`, `queue_fill_curve` and `depth_survival` mixed the two orders. The bundled SOL and BTC recordings hold no such ID, and their tables are the same as before.

- **Fixed: live mode after trouble.** A verification load that came back late could count for blocks it did not cover. If the first copy of a checkpoint was damaged, a good second copy was not tried. A record that contradicted an earlier one was forgotten when the next read failed. A block time that fell back to 1970 did not stop delivery. With `poll_block`, a poll no longer reads a whole backlog ahead of the block it returns.

- **Fixed: live mode on Windows could hang when a reader was closed.** The library that watches the node's files (`notify` 8.2.1) can deadlock as a watch ends ([its report](https://github.com/notify-rs/notify/issues/1051)). It is now 8.2.2. That version needs Rust 1.88, so **building from source now needs Rust 1.88, was 1.87**. The Python wheels need no Rust.

- **Fixed: a cloned simulator shared queue state with its source** in the priority-fee model, so a cancel in one copy could move your place in the other. A queue that is passed by more than `u64::MAX` lots no longer panics or wraps.

- **Fixed:** `spot` recordings say which checkpoints they were checked against. `unwind` cost quantiles could come from the next rank because of float rounding. The terminal could reuse a queue it had cached from a database transaction that was then rolled back.

- **Fixed: three results that sat one step off at an exact edge.**
  - `metrics.markouts` rounded a horizon given as a `Decimal` or `Fraction` to a float first, so one just below 1 ms could use the mid at 1 ms. A horizon that ends a fraction of a nanosecond after the last quote is now censored.
  - Latency quantiles could take the next rank through float rounding: with 243 of 300 orders at one block, the 81% quantile read nine blocks. The same rule now serves measured delays, histograms and the millisecond summary. The 50%, 90%, 95% and 99% ranks were never affected.
  - `explain_order` missed a second order under the same ID when the first came from the opening checkpoint. It is now refused as ambiguous, like any other reused ID. **Now refused too:** a `cancel_ns` that is not an integer, because a float is good to 256 ns and could put a cancel before a print that it followed.

- **Fixed: priority fees read from `replica_cmds`.**
  - **Now refused:** a response that belongs to another request, a batch whose statuses do not match its orders one to one, a resting order with a price or size that is not a positive number, and two records that disagree about one order ID. Each could give an order a rate or a fee that was not its own. The bundled xyz:GOLD window has none of them.
  - A rate quantile that falls exactly on a rank could come from the next one: with 55 of 100 orders at 1 bp, the 55% quantile read 9.
  - Live mode took a block the feed skipped, between two it had read, as one where nobody paid. A paying order of yours could jump orders there and report no missing rate. Such orders now count as unknown.

- **Fixed: checkpoints and archives that could pass when incomplete.**
  - A checkpoint with two books for one market used whichever came first. It is now refused, and so is a resting order labeled with another coin than its book's.
  - An archive from `extract` that had lost a whole checkpoint interval still opened and verified the rest. The intervals must now cover the range the manifest declares.
  - `extract` asked for SOL, BTC, SOL wrote SOL twice.
  - `manifest compare`, `review` and the Python manifest script kept the last value of a field given twice in JSON, so two values that disagree could compare or add up as one. They now refuse the file.

- **Fixed: several markets in one account.**
  - **Orders are refused while `on_block` books the fills**, and from inside `before_submit`. Either could spend the same cash twice. Send them from `on_clock`.
  - Another hook could get an order into a pool under liquidation by sending it while the liquidator was sending its own.
  - A copied `Competition` could see and cancel an unrelated order of a portfolio it was not copied with, if the IDs were the same.
  - A refusal that an `on_submit` hook lets out now stops the run with its own message. The TWAP and the liquidator took it for a refusal of the order they had just placed.

- **Fixed: outside prices.** A hedge that lands between two blocks is limited by the quotes on both sides, but only the later one was charged, so two hedges could take the same size from the earlier one. Results with several hedges at nearly the same time on a Hyperliquid market can fill less than before. `depth_hedge` fees stay exact at any decimal precision, and `hedged_ledger` refuses an instrument or account that is not a tuple: the string `"BTC"` moved cash and left no position.

- **Fixed: clocks and horizons.** `deadline.DecisionGate` stops when block time runs backward, and `clock_guard.ClockGuard` when the machine's own clock does. `metrics.queue_fill_curve` counts an order only if the data covers the whole horizon, down to a fraction of a nanosecond. `review` refuses a fill time that is not whole milliseconds.

- **Fixed: a stand-in for a front-of-queue order** kept a link to the original after that order left. If the same ID came back, a later order that jumped the new one also passed the stand-in. The held-out fill test leaves out an order whose ID was used by an order in the opening book. The bundled SOL and BTC recordings hold no reused ID.

- Live mode reads the node's compact book-diff lines with a parser of its own and falls back to the general one for anything else. On 10 million damaged lines the two never disagreed. Any gain in speed is within the noise of our runs.

- **Fixed: Oxford downloads.** An archive entry made of several gzip parts was read only to the end of the first. A last trade or diff without a line break was dropped. A trade or diff that spells its coin another way in JSON, such as with a space after the colon, could be skipped. The bundled recordings are not affected.

- **Fixed: checks that took a contradiction as good data.**
  - `NodeDir`, `NodeFiles` and `extract` used one of two different checkpoint files for the same block without a word. Two copies that disagree are now refused. `extract` compares the text of the books, so a copy with other spacing is refused too.
  - `order-latency` refuses block times that go backward and a fill whose block time is not that of its block.
  - Live mode stops using priority rates when two `replica_cmds` lines disagree about one order. An order recorded as paying nothing now counts as known, as in the offline simulator.
  - `account`, `exposure` and `withdrawal` catch fills beyond an order's size before its acknowledgment, a reservation filled on the wrong side after a cancel, and a second venue ID for a finished order.
  - `availability` checks the block times of a decision trace against the node's. `ReferenceTape.from_csv` refuses a column given twice. `Markets.from_json` refuses a second main dex. `frame_ring` and the native feed refuse price levels that are not best first.
  - `shadow.parity` reports a dropped order as invalid even when its arrival cannot be replayed.

- **Fixed: clocks that could make old data look fresh.** `freshness.FrameGuard` forgot the time that had passed when a new block came with the system clock set back. It now keeps it for one `max_age_ns`, so a clock that was corrected blocks no longer than that. `clock_guard.ClockGuard` remembers the highest machine time it saw while blocked. `RollingFees` takes whole nanoseconds only.

- **Fixed: small amounts lost next to large ones.** `capacity` and `queue_decision` rounded cash flows before taking differences, which could hide a small cost. `discovery.windows` no longer counts a trade that only breaks even as a gap.

- **Fixed: smaller faults.** The live estimate of an IOC order's paid lead no longer counts a gap in the data as one block. `check_placements` could treat a new order as old when its ID had been used before. `RollingFees` changes nothing when it refuses a block. In a portfolio, a hook can no longer step the market from inside an order notification, and `portfolio_stress.stress` must be called from `on_clock`.

### Breaking

- Maker markouts and order lifetimes keep partial fills on the displayed size grid. Proportional holdout reports count matched and unmatched lots once per order.
- Quality reports reject backward book timestamps. Equal timestamps remain valid. Negative, infinite and Boolean quotes no longer count as valid coverage. Wide floating quotes preserve their spread without overflowing during time weighting.
- Oxford fixture windows include conditional orders only when they enter the book and check coverage against the final entry time. The direct extractor accepts concatenated XZ streams. Node archive downloads require an integer perpetual size scale from zero through six before replacing cached files.

- Policy comparisons reject Boolean sizes and limits. Priority reports use the rate charged by the simulator for half- and single-precision inputs. Exact decimal rates no longer depend on the caller’s decimal context. Paired windows share one book read per call.
- A payment posted while marking another pool now counts toward the first pool’s margin history and liquidation check in the same step. Multi-account ledger snapshots group positions before valuation when prices and exchange rates come from plain dictionaries.
- Order latency excludes reused identifiers and paired transfers. Intervals and replay floors require continuous chain heights. Fill records outside a selected height range follow the same rules as book changes. Repeated recognized order-log headers are rejected.
- Order traces keep partial fills on the displayed size grid and omit cancel timing for empty cleanup removals. Holdout scores sum whole fills in tick-lots before currency conversion. Order flow widens narrow array values before arithmetic. Research and holdout inputs reject Boolean array scalars wherever Python booleans are invalid.

- Policy and baseline scheduling require integer block counts. Custom quality adapters need integer nanosecond timestamps. Boolean array scalars cannot stand in for fees, prices of HYPE or priority rates. The live journal rejects incomplete schemas before setup. Inspect an interrupted legacy initialization before reusing its file. Alert rule numbers outside the supported range now raise errors.

- Python order logs reject fractional and boolean IDs and timestamps. Measured reports validate send times before subtracting their origin. Action delays reject boolean flags. Order flow raises ValueError when a stream ends before its partner.

- Queue fill curves require a positive integer bin count and a numeric horizon. Markouts reject text in place of numeric durations. Hourly study reports check the recorded hour and, for markouts, the coin and horizon grid. The order outcome report rejects duplicate scores for a model, horizon, coin and day.

- Markout horizons require whole blocks. Research reports require a boolean to include private order traces. Holdout samples, fee inputs, delay seeds and policy clocks reject ambiguous values. Archive sweeps and walk-forward backtests reject windows that disagree with the replayed checkpoints. For first-block fills, segmented PnL attribution needs the opening midpoint when no replay is supplied.

- Python strategy callbacks reject boolean order identifiers, prices and quantities. Simulation rejects boolean fees, priority rates, reference prices, latencies and seeds, and caps post-only priority rates at 100%. Measured delays require whole sample timestamps and block counts. Rolling fee cuts must be chronological even within one day. Backtest reports check replay bounds and funding timestamps.

- CLI reports reject mixed directory and explicit file inputs and conflicting market selections or size precision. Research source and option JSON must contain objects with unique fields and finite numbers. MCP tools now reject extra arguments and values outside their published schemas. Refreshing a changed MCP window successfully expires its previous ID.
- The terminal recorder refuses to initialize a nonempty database without a recognized tape schema. An explicit empty market filter now matches no markets. Execution requires a buy or sell side and a valid integer sequence when supplied. Invalid feed collections break continuity. Inexact numeric context amounts are recorded as decimal strings.
- The offline OMS requires persistent journal and throttle files, integer writer epochs and integer lot counts. Use Ledger.step for local actions and ingest venue outcomes as evidence. Malformed transfer addresses and lot counts in the replay tail now block restart. A verified checkpoint remains the baseline for earlier events. Every restart begins inhibited.
- Segmented simulations require consistent price and size decimals and at least one strategy. Scalar book queries reject boolean heights. Depth survival requires integer counts. Empty time batches validate the same cost options as nonempty batches.
- Python live readers reject nonfinite or unrepresentable durations and perpetual size decimals above six. Market fee quotes reject nonfinite rates and splits. Portfolio replacements outside native integer ranges fail before admission hooks run.
- Parquet checkpoints require valid sides for selected orders, unsigned integral heights and agreement with any explicit height list. Extraction rejects conflicting selected books at the same height.
- Bounded own-order searches require a block height on each row. Priority reports reject malformed explicit rates and invalid order IDs in successful statuses for selected orders.
- Native depth levels require at least one order. The C++ reader also checks strict best-first prices on both sides. A resting order may still have zero lots.
- Live health checks require a validated strategy frame. Private order, fill, funding and ledger updates require JSON arrays. Recovery refuses a journal without exactly one opening balance.
- Node archives need aligned diff and fill intervals, matching checkpoints and complete status coverage if supplied. The Oxford mirror requires eight-digit days and one expected filename per hour. It refuses unknown or empty `--only` entries. Archive readers reject ambiguous range metadata, invalid tar checksums and truncated gzip trailers when the final member bytes have arrived.
- Direct margin calculations now require the same ordered leverage tiers as a margin account. A later fee or funding debit can invalidate an order before placement, even if an earlier hook approved it.
- Reference CSV files must include the update columns and each row must match its header width. Malformed quoting and unquoted thousands separators can no longer silently change a price.
- With paid priority enabled, every episode needs a finite, nonnegative queue measurement, including episodes that end before the repost.
- Competition stops dispatch if a strategy advances or stops the shared portfolio while collecting quotes. Use a separate fork to run a scenario inside a callback.
- Fill and intent exports must use monetary values without underscores. `basis.Book.proceeds` requires nonnegative whole contract counts and a positive FX rate. Its proceeds and fees now stay rational for decimal, string and float rates.
- The July importer rejects a reversal of block numbers or event times within a chunk. It previously missed some restarts and could include rows outside the requested time window.
- `Delays` settings are read-only so saved parameters always match the native model. To adjust them, edit the result of `to_dict()` and pass it to `Delays.from_dict()`.
- Live request IDs must be nonempty strings. Use the same string to charge and complete a request. This prevents SQLite from treating a boolean or integer as another request’s ID.
- Event replay counts every callback output toward `max_events`, including requests and replies beyond the cutoff. In portfolio and unwind stress tests, a string in `offline` now refers to one market or venue. Pass a list for multiple outages.
- Gateway client collections reject bare strings and bytes. Pass a one-element list or tuple for a single client.
- The offline strategy adapter checks client IDs and native price and size conversions before dispatch. A reused ID, unknown cancellation or unrepresentable order leaves the entire batch unstaged.
- `Portfolio` refuses ordinary submits and cancels from `before_match`. Place orders from `on_clock`. Venue interventions can still call `withdraw_all`.
- Oxford reconciliation rejects manually assembled `Joined` values with mismatched or extra trades. The file join already checked these pairs.
- `ShadowLimits.reserve` requires an integer cut. A boolean or a rounded float can compare equal to another watermark.
- In a segmented simulation, `verification.order_statuses` is true only when every node window has status data. The priority rate coverage check spans the whole run.
- `order-latency` applies both block bounds inclusively to directories and explicit files, and refuses a reversed range. A directory of raw diffs alone can now measure placements.
- The `relabeled_study` example refuses repeated block timestamps and class entries other than a known string or JSON null. The Oxford fixture extractor refuses gzip members cut short at end of input.
- `DropCopy` reports a conflict if an acknowledgment increases the absolute quantity left on the same client order. Withdrawal checks retain disputed sides and use each source's own prior fills to bound the quantity still pending.

### Fixed

- A second run after a replay error reports the original failure. Priority reports and empty clips cannot use a partially applied block. Missing toxicity horizons return no estimate. The live ledger checks for a revised account report even if a credit arrives during reconciliation. Terminal commands preserve JSON rule thresholds and cooldowns. July progress rows use LF while readers retain existing complete CRLF rows.

- Delay samples and order logs keep each observation even when a source reuses one dictionary. Delay reports accept one-pass order iterators. Malformed market tiers raise ValueError consistently.

- Forecast fitting keeps near-constant features below the scaling threshold. Backtests distinguish flat trading from no fills and name the bucket duration used for inference. Metric tables preserve order identifiers and timestamps across the full unsigned range.
- Study reports count filled order lifetimes separately when an identifier is reused. They leave a boundary midpoint at zero if its own block lacks a two-sided quote. An absent side-balanced horizon returns no estimate. Sparse recall and secondary study tables keep available point estimates when intervals cannot be computed.

- Research runs isolate nested strategy settings, order archive intervals by block and check replay windows before attributing PnL. Holdout reports identify observation boundaries and preserve small unmatched quantities. Policy reports record their slice counts and fee settings. Archive reports retain the fingerprint of the selected paths. Forecast models reject coefficients that overflow their working precision or the bound on clipped scores.

- Simulation records the fees, block delays and seeds it used and applies priority leads before saturating arrival blocks. Backtests preserve small fees when inventory offsets cash. Execution traces identify late cancel misses on rejected and expired orders. Shadow comparisons use accepted maker ticks, check reported liquidity roles and validate snapshot flags and depth.

- CLI commands find the checkpoints of extracted archives. Execution reports signal failed stdout writes and concurrent calls keep their own help context. Forecast JSON identifies the scale and checkpoint coverage. Holdout excludes off-book pairs identified by either leg and refuses conflicting order variants. MCP loads refresh changed files, resolve a full stream name once and retain the requested simulation settings in results.
- Terminal alerts now respect decimal thresholds and fractional cooldowns. Market reports use a consistent snapshot across pages and distinguish exact prices. A native close with no usable time occupies its block slot without supplying a price. A scheduled exchange-clock sweep stops at an untimed book. Event reports sum offsetting trades before rounding. Failed exports release their read snapshots.
- An old rehearsal could affect a newer writer during history retrieval, cancellation or policy evaluation. Each operation now checks ownership before changing the account. A failed checkpoint revokes clearance. Repeated account cuts compare the original reports, and the ledger applies the recorded values even if the caller reuses a message. Feed capture refuses amounts that lose precision in decoding.
- Segmented simulations propagate strategy errors on the final block and in quiet windows. Verification reports retain the last checkpoint height and final resting order count. A strategy hook is resolved once per invocation.
- Event chunks retain all rows when a caller extends a delivered frame. IDs, priority references and timestamps use unsigned columns throughout a recording when they exceed the signed range. The first event chunk scans IDs to determine these types.
- Scalar snapshots use the exact height checked against the verified range. Cost requests accept small on-grid floats that Python prints in scientific notation. Node clocks reuse the diff paths resolved on load and ignore missing receipt times after the verified end.
- Queue validation checks each lifetime of a reused order ID and returns book errors for inconsistent fills. The validator and cancellation study count the last lots on a removal marked filled without double-counting a prior fill.
- Joint cancellation studies follow actual queue order, including priority jumps and the lowest signed bid price. Merged studies keep delayed fills through the last batch of the block and report unpaid lots in the final partial window. A reused order ID starts without its earlier maker label.
- Placement checks warm up from the first event and keep their full observation interval across repeated input files. Depth comparisons skip depleted levels. The 400 ms window still works at the greatest representable block time. Own-order reports exclude ambiguous orders already present in the starting book.
- Book integrity checks report broken queue links and overflowing totals in damaged internal state.
- Live replay can start past empty hours and can use an earlier checkpoint when the newest one is ahead of the last complete plain diff block. Startup handles large heights without overflowing. A checkpoint that disappears during loading can be retried when it returns.
- A replacement checkpoint can recover from the failing block during seed replay. Repeated blocks after a gap are checked against their own heights. Policy replay checks height order even when two frames have the same time.
- Hourly node files keep separate final and initial records even if a newline is missing. Splitting status input across reads or shortening a replay window no longer hides missing or out-of-order blocks.
- Oxford and July downloads handle concatenated XZ streams and close incomplete responses. Range reads can finish at an exact byte budget. Node replay files follow checkpoint order even after a mirror reorders its manifest.
- Rerunning the Oxford mirror checks dates and sizes and stages each file privately. The July index builder resumes at the last complete row, verifies incoming headers and replaces its index after a successful write.
- Empty order status inputs now count as absent for both spot and perpetual recordings. A real status block with no events still counts as coverage.
- Margin and stress calculations include actual payments received with the current marks. Stress exits skip levels with no remaining lots.
- Market quality preserves streamed reference prices and closures, and computes basis in the supplied units before rounding.
- Competition delivers intervening fills even after skipped portfolio updates. Forks taken during a callback cannot inherit ownership of orders submitted later.
- Empty order books keep the populated schema. Queue curves with more bins than observations retain distinct depth ranks.
- Markouts, forward returns and signed taker volume use displayed decimal prices and sizes before converting differences to floats. This keeps balanced flow and flat returns at zero while preserving small changes.
- A failed order callback stops the portfolio even if another hook catches the error. A replacement can no longer slip through after a failed cancellation stops the desk.
- Execution traces record a match before a cancellation requested by an accounting hook at the same time. A later withdrawal on that cut keeps the execution count unchanged.
- After a replay error interrupts a batch, `Simulator::open_orders` includes immediate-or-cancel orders still waiting for their turn behind paid takers.

- Execution review keeps the forward mark for fills in the opening millisecond of a replay. It calculates signed differences before rounding so an execution at the decimal midpoint has zero effective spread.
- July batch downloads preserve good markets when another requested market has no book diffs. Remove incorrect older missing-hour notes to retry those markets. Overlapping fetches now stage their notes separately.
- The Oxford reader and fixture extractor use the trade’s own time when another timestamp appears in nested metadata. A nested future time could cut the stream short.
- Decimal fills at an inventory limit could leave the strategy quoting on the capped side. Trigger callbacks can now cancel or rearm exits without losing the new exit or raising a missing-key error. A callback error that stops the desk leaves the group retired, even if the trigger has no recorded result.
- Segmented simulations reject a missing window even after a valid one. Quiet windows return a typed empty top of book, and sparse chunks keep numeric columns when a level is absent throughout the chunk.
- Delay constants supplied as integer scalars now round-trip through JSON. Policy comparisons use the same priority rates for iterators, Series and lists.
- Repair log views reflect committed invalidations and corrections at each row’s read. The extra lookup per row can make bulk scans slower.
- Overlapping node downloads use private temporary files, and a failed manifest write preserves the previous copy. MCP reads sibling streams beside the requested filename when a stream is a symbolic link.
- Expiring a large trade no longer leaves a rounding error that can trigger a false signed-flow alert.
- Queue validation and depth survival now distinguish adjacent block heights with the same timestamp. A cancellation in a later block could hide a queue anomaly, and a depth measurement could skip the earlier block.
- Outside feeds reject inferred receipt times beyond the supported range. Decimal hedge orders exhaust displayed size without phantom fills. A small open hedge with no fresh mark leaves net PnL unknown. Rounding no longer creates cash gains on same-price decimal round trips.
- Backtest funding and PnL buckets use decimal fill quantities to avoid carrying a position after a round trip. Execution cost preserves half ticks when a wide price grid would round away the difference between the execution price and the reference.
- The terminal refuses a second Parquet writer targeting the same export directory. Retry cleanup preserves completed exports and unrelated directories. Older unmarked staging directories are left in place.
- MCP timestamps stay in the millisecond containing the event. A timestamp just before a boundary could display one millisecond late.
- A failed order-flow update leaves the previous ladder and time intact. Ring recovery checks source identity, block progress and clocks against the reader's last accepted frame.
- The replay viewer expires flashes outside the visible ladder before selecting rows to display.
- After an unbound cancellation, `ShadowLimits` keeps the disputed pending side and quantity to check late executions. Exposure and withdrawal checks include orders awaiting cancellation.
- At a liquidation cut every breached pool blocks discretionary orders before the first liquidation callback. The liquidator rechecks health between legs and pools even when an order was refused. Dead-man expiry also withdraws pending cancellations after a fill.
- `FrameGuard` keeps wall-clock observations made during silence across a rollback. A portfolio fork carries the trace of its own active orders and their submission times.
- Rolling fee history accepts its own exact fractional volumes. Exit costs preserve fees at low decimal precision. Holdout markouts retain half ticks on wide price grids.
- Multi-window quote feeds allow quiet checkpoints between active windows. A trace keeps order state separate across portfolios and records submission before cancellation even when an earlier hook cancels immediately.
- Ownership-aware sweeps and activity totals preserve quantities and fees under reduced decimal precision. Portfolio stress scenarios retain their inputs when the caller reuses a dictionary.
- After a host clock rollback, `DecisionGate` carries elapsed marker age forward across checks and blocks, including watchdog checks after silence expiry. A corrected clock can delay recovery by up to one age budget.
- A terminal simulation using the next quote waits for the decision sequence even when a prior quote has the same timestamp. Expired price moves no longer affect classification at the five-basis-point volatility threshold.
- Own-order latency fits compare absolute errors in lots, preserving ties when the two misses differ only in direction. Hedged ledger walk-forward tests score the holdout when the winning policy key is `None`.
- Repeated markets in a node batch keep their own scales and checkpoints. A single read with no requested market returns an error.
- Wide custom scales detect overflow. A priority insertion that overflows a price level returns the book error even with a simulated order waiting there.
- Simulation reports keep the delay settings used at submission. A parameter sweep resolves equal scores in grid order even when Python considers distinct JSON settings equal.
- `order-latency` checks repeated blocks against block time and events regardless of where the node wrote its local time. The Oxford extractor keeps escaped coin names, concatenated gzip members and a final record without a newline.
- Live readers bound duplicate markers during a stall and respect timeouts across cloned waiters. The terminal recorder gives pending subscriptions a shared 20-second acknowledgment deadline.
- MCP reports `ahead_at_first_close` and `first_close_block` for the first block close where the order still rests. The old `ahead_at_entry` key remains an alias for that first observation.

### Changed results

- Simulations attached to a warmed replay recover recent arrivals and intervals from the current window. Use Simulator::resume for continuity across windows. Detailed paid taker ranks now respect event ranges when heights share a timestamp. Fixed-width numbers no longer wrap in priority fees, policy schedules or research arithmetic. Archived trade quantities and L4 queue sizes are independent of the caller’s decimal precision.

- Order flow combines changes in displayed decimal sizes before rounding. Tiny residuals can disappear or reappear. Backtests preserve small gains between offsetting markets in a shared time bucket, which can change the selected strategy.

- Walk-forward comparisons count tied bootstrap draws correctly. Constant delete-one estimates no longer gain spurious variance from rounding. An undefined bootstrap cutoff no longer yields a numeric significance claim. Node recall totals labeled BTC, ETH and SOL exclude other markets. Historical queue bands now use exact lot counts.

- Bad-fill features now use the age at the previous block close. The old calculation included the wait for the fill block. On the SOL fixture, 628 of 722 scores changed and the mean fell from 0.434668 to 0.434536. The [July coefficients and published results](docs/order-outcomes.md) still reflect the original age convention. The first-block spread calculation now uses the opening book, which can move value between spread and markout without changing net PnL.

- The latency study counts a sweep when fills remove every order present at the start of the block. A new order added or canceled during that block no longer masks the sweep. Fixed-notional quotes round half-lot ties up at the initial midpoint even for wide decimal scales. Sizing waits for a positive bid and ask. The historical study has not been rerun.
- Equal queue depths share a fill-curve bin. Cohort recovery includes exact 50% and 90% ties. Lead-lag correlation is undefined when either return series is constant.
- Measured delays wrap consistently even when the recording ends at the largest representable timestamp.

### Faster

- Python replay moves the verified seed, releases discarded event storage and computes marks without building full tables. Quality reports and order flow read fewer columns. Delay lookups, queue joins and simulator forks copy less data. Extending both histories while a parent is alive can cost more. Bootstrap grouping uses fewer temporary integers and skips redundant work for constant and single-change paths.

- Study jackknives combine prefixes and suffixes in linear time. Reordered sums can change the last digits. Benchmarks select the two bootstrap endpoints directly. Node reports reuse intervals, forecasts score constant probabilities from counts, and sparse walk-forward resampling skips zero contributions.

- Prediction rows reuse queue positions within a book snapshot. Scoring resolves feature positions once, and holdout breakdowns reuse verified totals and midpoint columns. Order histories avoid repeated book reconstruction, receipt grids skip stale periods and backtest intervals avoid repeating a correlation calculation.

- The simulator compacts batched replacements once per phase, reuses repeated priority rankings, skips idle maker work and collects fill heights during replay. Repeated seed sweeps reuse measured delay summaries. Fee accounting groups volume by scale, and execution traces copy fill fields once. Small batches and mixed-rate workloads can see less benefit or run slightly slower.

- Forecast fitting reuses accepted losses and shuffles labels without copying full rows. Holdout sweeps traverse marketable levels once and decode opening status objects directly. Fill review preserves original records without cloning them. Short MCP queue histories retain only the requested prefix.
- Historical replay skips warmup for markets with no applicable rules. Scheduled execution reuses live queue changes within one read transaction. Terminal reports reuse endpoint price maps and print amounts. Tape pages are decoded while reading rows to reduce peak memory.
- The offline OMS looks up unapplied fills through a partial index, reads outstanding cancellations in one query and reuses repeated amounts within a fill frame. Restart compares ordered rows without copying both projections into Python lists. Recovery lookups can read committed orders during a write.
- Cost samples reuse encoded results through quiet intervals and at repeated heights. Distinct heights can cost slightly more. Block clocks read event boundaries without rebuilding the book.
- Extraction shares one Parquet read across markets. Event iteration stops after a short final batch without constructing an empty frame.
- Snapshots reuse level counts and queue heads. Rank queries at either end of a level avoid a prefix scan. An improving quote can skip a search of the price ladder.
- Queue validation and paid placements use the price index. Paid orders in one phase share a lookup of recent arrivals. A post-only add skips the opposing queues. Placement checks walk backwards from the tail.
- Joint studies reuse the order of quotes during IOC bursts. Own-order reports validate the replay once when every sample is excluded.
- Node and live replay read a checkpoint once across markets and compare matching queues without building two snapshots. Native publishing skips encoding when no reader is attached. The Python ring decodes levels and fills a record at a time.
- Ledger recovery still verifies the entire journal. It skips decoding unrelated events and avoids writing a second copy of the event history during reconstruction.
- July archive lookups format each requested date once. Oxford status extraction batches accepted records for compression. The mirror limits decompressed reads and skips remote metadata for complete reruns.
- Fixed-clock quality samples share a forward replay. Forked portfolios share immutable reference updates. Spot orders reuse reservations across bursts. Cross-margin checks group working orders for standard dictionary marks.
- Queue placement retains less snapshot data. Survival estimates skip sorts beyond the horizon. Competition groups live orders once per round.
- First-outcome labels use an order index for same-block removals. Cancellation statistics and signed flow track histories for traded IDs only.
- Venue withdrawals check pending instructions when they are fewer than historical orders. Mixed gateway batches check client flags with a single index per reply.
- Admission reuses the expected market definition at equal receipt times. Clock checks reuse the time bounds calculated for a new frame and still check again at decision time.

- Hedge replay now tracks depletion only at consumed prices. A partial snapshot no longer copies every untouched price seen earlier in the tape.
- Replay window metadata now reads the first and last retained events directly from the native session. This avoids exporting event columns repeatedly to locate the last row.
- Funding keeps one upcoming fill and skips fill reconstruction when no payment falls in the replay.
- Order lifetimes and cancel-to-fill statistics skip the opening order book. Both use only the recorded events.
- Market history checks only the last transition when appending within a lifecycle. Backfills and new lifecycles still check the full history.
- MCP keeps the deepest requested book per window and reuses it for shallower pages. The viewer skips sorting and repainting an unchanged ladder after flashes fade.
- The quote optimizer compares integer scores using a common denominator and converts only winning candidates to exact fractions. When the common denominator exceeds 128 bits, it uses fractional arithmetic to bound memory growth.
- Cohort recovery updates depth per event. The native queue reader uses the level total for orders joining at the tail. The frame fallback caches decimal totals for repeated tail additions. Priority insertions still need a scan.
- The portfolio TWAP hook checks only its latest child for new fills on each clock tick.
- Impact sweeps visit queues at the affected price. Paid post-only orders skip historical priority calculations at empty levels. Forecasts reuse queue positions within each block.
- Summary-only `odds` runs skip detail rows. Node window readers reserve space for full batches, latency reports sort write lags once, idle server turns reuse queue observations and the terminal scanner creates market state once per session.

## 0.15.0 (2026-12-28)

**An hour of Oxford-layout data loads in about half the time**, and `events()` builds its table 3 to 8 times faster. By default a load now reads the book's own bookkeeping across the whole book on every 64th block, not on every one; `HYPERGHOST_FULL_BOOK_CHECK=1` brings the old check back.

**Published numbers are corrected.** The node fill tests' intervals were too narrow, and the fill test's rows for hyperghost and hftbacktest were slightly off. Read these first if you quote either.

**Some of your results can change:** paying post-only orders that share a queue with your own, runs with drawn delays that are cut into windows, hedges on a second Hyperliquid market, a strategy that acts on a `Context` it kept, and the verdict of a backtest over several days. See [Changed results](#changed-results).

New: backtests over many days of free July 2026 data, nineteen modules for desk checks and desk research, and a local binary feed for Rust and C++ readers.

- **Corrected: the two-day node fill test's intervals were too narrow.** BTC+ETH+SOL recall on both days is 60.3% [54.0, 66.4], published as [55.8, 64.0]. Its five-minute buckets now follow the UTC clock. Recall does not change ([corrections](docs/corrections.md)). `scripts/fidelity_node.py sums` writes UTC buckets by default; `--relative-buckets` gives the old ones.

- **Corrected: the single-day node fill test's intervals were too narrow as well.** BTC+ETH+SOL recall on 2026-12-16 is 60.5% [52.1, 68.8], published as [54.6, 65.6] since 0.5.4. The exact place is 63.7% [55.8, 71.2], was [58.2, 68.3], and the pessimistic window 58.1% [49.4, 66.7], was [51.7, 63.5]. The cause is the one above: buckets counted from each window's first block. The page had put its narrower interval down to drawing each coin's buckets separately, which is worth half a point. `scripts/fidelity_node.py report` now draws five-minute UTC buckets with every coin and part in them, as the two-day report does, so the two give the day one interval. `docs/fidelity-node-results.md` is built from `node_sums_utc.json.gz`, and a test holds it to that file and to the two-day report. Recall and counts do not change. The fee test counted its buckets the same way and is corrected in the next entry ([corrections](docs/corrections.md)).

- **Corrected: the fee test's intervals, from a rerun of its six windows** ([fidelity-paid](docs/fidelity-paid.md)). Its five-minute buckets were counted from each window's first block too. All held-out orders together are 64.0% [57.6, 70.0], published as [59.5, 67.8] since 0.13.0, and post-only orders that paid nothing 73.7% [66.2, 81.5], published as [67.1, 79.9]. The headline barely moves: orders that paid to go ahead are 68.2% [64.2, 71.5], published as [64.7, 71.2], which is no further than another set of random draws moves it. Those orders have 6.1% of their fills in the five minutes the old buckets cut in two, and post-only orders that paid nothing have 19.3%. The bracket with real fee rates ([fidelity-node](docs/fidelity-node.md#the-bracket-with-real-fee-rates)) is redrawn the same way: 64.0% [57.6, 70.0] last in block, 65.3% [59.2, 71.2] at the exact place, 66.3% [60.3, 72.0] first in block, and on the node test's orders the exact place has the node test's own [55.8, 71.2]. The order-level outputs are not in the repository, so both passes were run again on the node recording on 2026-12-28. The rerun holds the same orders as the first run: every count is equal in every window, and no rate changes. `examples/holdout_paid` counts buckets on the UTC clock, and `--relative-buckets` gives the old ones. `scripts/fidelity_paid.py` draws UTC buckets with every coin and part in them, keeps the first method for sums without a marker, and refuses to add up outputs that count buckets differently. The new sums are `study/fidelity-paid/paid_sums_utc.json.gz` and `bracket_sums_utc.json.gz`; the first ones are kept. Tests hold the pages to the new sums and the new sums to the first ([corrections](docs/corrections.md)).

- **Corrected wording in the fill-test pages**, with no number recomputed. The share of maker fills each test runs on is 62.4% on the node day, 83.4% with the orders that paid, and 78.5% in July 2026. The pages gave 63.9%, 84.9% and 80.7%, the share that could be held out before the GTC orders whose copy takes liquidity on arrival are left out. The July study has 39 hours, not 40: one of the 40 drawn failed its checks for every coin. And two pages said the tests before July found no false fill; the fee test on node data found 22 in 5.3 million.

- **Corrected: the fill test's rows for hyperghost, and for hftbacktest "before the block"** ([results](docs/fill-test.md#results-on-the-two-public-recordings), [corrections](docs/corrections.md)). `fill-test run` and the hftbacktest example set the market up wrongly; neither simulator was at fault. Both took every listed order out of the market at once, so an order could miss a listed order that really stood in its way. `run` also let the order it makes up for unmatched trade size fill a listed order on the other side, and handed the simulator each block as one batch. Listed orders are now asked in rounds, with the others put back as the ordinary orders they were.
  - hyperghost finds 273 of 293 filled SOL orders by default (published: 274) and fills no other order (published: one passed-over and one untouched). First in its block it finds 282, and wrongly fills 4 passed-over orders and no untouched one (published: one untouched). On xyz:GOLD it finds 21 and 34 of 36 (published: 22 and 35).
  - hftbacktest before the block wrongly fills no untouched SOL order (published: 2) and finds 35 of 36 on xyz:GOLD (published: 36). Its exact-place rows do not change.
  - Each order run alone, in a market with all the others in it, gives the same answer: 895 SOL and 549 xyz:GOLD orders with hyperghost, and the 395 and 49 that filled or were passed over with hftbacktest.
  - `fill-test make` no longer refuses a recording where the matching passed over an order and canceled it. The cancel is written before the trade, as `["cancel",oid,"skipped"]`, and an order a trade went past is not asked about. Nor is one whose scheduled cancel ran ahead of a TWAP slice at its price. Neither bundled test changes by a byte.
  - `make` refuses a recording that does not start from the whole book, and says so. An Oxford-format sample was refused before only because it held a skipped order.
  - `run` took a market with more than 10 s between two blocks as broken. `solve` and `scripts/fill_test_reference.py` went by the order of the list where two orders arrive in one block.

  **Still can't do (fill test):** use Oxford-format hours (they lack the full opening book), ask about an order that a trade went past, or answer rightly with `run` for an order that arrived alone after its block's last trade, which no listed order of either recording does.

- **New: backtests over many days of free data** ([docs/data.md](docs/data.md#many-hours-of-july-2026)). `kit.sweep`, `backtest.break_even`, `backtest.walk_forward` and `simulate_segments` now take hours of the July 2026 dataset. Before, they took node recordings only, so without a node there were two windows of 12 minutes.
  - `data.fetch_july_2026_hours` fetches a range for one or several coins, downloads the files the coins share once, and carries on after a failure. `data.july_2026_days` lists a window per day, `data.july_2026_stretches` gives the hours to a run of your own.
  - Position, open orders and queue places carry from one hour to the next with one hour in memory. Hours are joined only where block numbers, orders, sizes and queues agree. Anything else ends the run, and the result says where and why. A full day of SOL gives the same fills, orders and PnL as that day loaded at once.
  - `backtest` results list the net PnL per UTC day and, from five days up, an interval over days.
  - [Ten days of SOL](docs/july-days.md) is a worked example, with days held out.
  - Rust: `oxford::hours`, `oxford::join_with`.

  **Still can't do (July days):** check a book against a snapshot (the dataset has none), see an order that nothing touches in a whole run, join hours across lost blocks, charge funding without rates you supply, or do the same for the December 2025 data.

### Breaking

- Sweep and backtest windows require exactly one of `fixture`, `paths` and `archive`. Earlier versions could check the bounds of one recording and run another (#202).
- `fill-test score` rejects fills before the placement block. Fills in that block remain valid (#200).
- Rust: `reconcile::Report` has a new public field, `whole_book_checks`, so code that builds a `Report` by hand must set it. By default a load also reads the book's own bookkeeping across the whole book less often than 0.14.0 did; `HYPERGHOST_FULL_BOOK_CHECK=1` restores every block (see [Faster](#faster)).
- Rust: `live::Stats` has four new public fields, `verification_hist`, `poll_hist`, `delivery_hist` and `write_to_delivery_hist`. Code that builds one by hand must set them or end with `..Stats::default()`.
- **Refused now, accepted before,** each described below:
  - an Oxford-format gzip file with bytes after its last part, zero padding included;
  - node data where a fill disagrees with the book on price or side, or where a `replica_cmds` line has a block time no clock can show;
  - `submit`, `cancel` or `modify` on a strategy's `Context` after the call it belongs to has returned;
  - a `kit.sweep` config that holds `inf` or NaN, when `out` is given;
  - `manifest write` to a name ending in `.zst` or `.lz4`, `fill-test make` on a recording without its whole opening book, `odds` on under two minutes of data, and `live` or `serve` with an option whose value is missing.

### Changed results

- **Fixed: `OxfordReplay` read only the first part of gzip files joined with `cat`, and reported success.** It now reads them to the end. Files written by the fetchers have one part and were not affected. A file with bytes after its last part that are no gzip part is now refused (`invalid gzip header`), zero padding included, which `gzip -d` passes over without a word. 0.14.0 never read that far. `gzip -dc old.gz | gzip > new.gz` writes such a file again without the padding.
- A backtest over five days or more is called `profit` or `loss` only if the interval over days excludes zero too. Before, the interval over minutes decided alone. Net PnL and that interval don't change.
- Node replay and live mode match a fill to the book by price and side too, not only by order and size. A fill that disagrees with the book is refused. Liquidations taken over by the backstop, auto-deleveraging and nettings between vaults never count as trades. No bundled recording changes (#245).
- Outside feeds move a message received before its exchange timestamp to that timestamp. Earlier versions let a strategy see it early. `Feed.moved_rows` and `Feed.moved_max_ms` say how many moved and by how much at most, and the result's assumptions and `outside_prices` caveat repeat both. A feed whose median message is early is still refused (#201).
- Rerun sweeps and backtests if the recording changed at a reused path. Serial runs now reload it for each batch (#202).
- Sweeps and walk-forward tests count repeated JSON grid values once. A duplicate could previously multiply a variant's training score and change the winner (#203).
- Walk-forward reports leave the three luck estimates null when training buckets remain correlated at the longest usable duration (#199).
- **Fixed: a maker rebate on a HIP-3 market in growth mode was ten times too large.** `Market::fees`, `Pnl::of_fills_on` and Python's `Markets.fees` cut a fee by 90% under growth mode and left a rebate whole. Hyperliquid's [fee formula](https://hyperliquid.gitbook.io/hyperliquid-docs/trading/fees) cuts both. Fees, markets without growth mode and the main dex don't change.
- **Fixed: live mode could place a paying post-only order by rates it had not read** (`Live(replica_cmds=...)`, `LiveConfig::priority`). The reader went to the newest `replica_cmds` file each time it looked. A file that came and was followed by another between two looks was never read, and its blocks counted as read with nobody paying: `rates_missing` stayed at zero and the hypothetical order went ahead of orders that had paid more. The files are now read in turn. Also, after one block whose rates came late no later block waited for them, so on a node that writes a block's `replica_cmds` line a moment after its other lines every later block ended in `rates_missing`. Blocks wait again once the feed is within one wait of them. Both are tested on files the tests write; the fee feed has still not run against a real node.
- **Fixed: with corrected labels, the two in-block studies let a post-only order fill a canceled quote.** `relabel::one_run` labels a post-only add that ran with the takers a taker, and the study then read it as a taker's order that rests: a canceled quote it crossed traded with it. Hyperliquid would have rejected that order. `relabel::one_run_listing` lists those adds, `study::priority_rules_relabeled` keeps them from taking, and `study_sums --one-run` and `priority_sums --one-run` use both. The published corrected-label figures were computed before this and have not been rerun; [sorted-labels](docs/sorted-labels.md#a-fix-after-the-run) says how much they can be off.
- `backtest` gives a share of the priority fees to fresh post-only orders only when it spreads fees over minutes and days. The order a `modify` places pays no fee and got a share, so a strategy that follows the book with `modify` showed a cost in every minute it modified. Net PnL does not change; the PnL of a minute or a day, and so the interval and the verdict, can.
- **Fixed: a hedge on a Hyperliquid market could be answered before the node had written the block it landed in** ([outside prices](docs/outside-prices.md)). With `Feed.from_replay` the answer came `delay_ms` after the block's stamp, and the node wrote that block a median 245 ms later on the bundled recording, so a strategy could act on a price it did not have yet. The answer now waits for the node's write time, so a run that hedges on such a venue changes.
  - A block the node wrote before its own stamp counts as seen at the stamp (`assumptions["outside"]["blocks_moved"]`), and a node whose median block is early is refused, as a feed with such a clock already was.
  - A `Context` kept from an earlier call can no longer hedge: its order left at that call's time. A NumPy integer `latency` was read as 1, and NumPy delays were refused.
- **Fixed: with priority rates, your own orders and the recorded ones did not always stand in one queue** (`alo_rates`, shared fills). Each order on its own (`flow="per_order"`), which the held-out tests use, is unchanged. Live mode follows.
  - A paying order that could no longer pass an older order of yours still jumped the recorded orders ahead of that one, and filled before it.
  - A paying order that went ahead of a cheaper one of yours was not locked in when that order's 400 ms ended, so a later recorded payer passed it but not the order behind it.
  - With `impact=True`, a recorded order behind yours that your own taker had partly taken later went ahead of you at its old size.
  - `tests/shared_priority_model.rs` checks the simulator against a model that keeps each level as one list, on 24,000 random cases.
- **Fixed: with drawn delays, a run cut into windows could differ from one run over the same events.** An order sent before the first block draws its delay at that block's time. When the first window held no event of the market there was no such time, and `simulate_segments` could land the order in another block (21 of 40 seeds in the test).
- **Fixed: a few minutes before UTC midnight counted as a whole day in a backtest.** The bundled three-minute recording, whose first block is stamped 0.13 s before midnight, was said to cover 2 days (since 0.14.0). Four days and such a moment got the interval over days that needs five, and a verdict "larger than the differences between the 5 days explain". A day now counts when it has more than half as many stretches of data as the day with the most, so short sessions of one length still count. The PnL of a day that does not count goes with the nearest day that does; `days` and `by_day` leave it out, and the new `short_days` counts it. The walk-forward luck figures redraw the same days. Found by the audit of the data readers.
- **The walk-forward luck figures redraw whole days from five days of training up.** They redrew the stretches inside the days as if those were independent, though the verdict's second interval is over days. On made-up days that differ a little and have no edge, `luck_p` was 0.05 or less in 17% to 83% of trials; it is now under 1% to 11% (`scripts/backtest_coverage.py`). With one variant `best_by_luck` is zero, not a small number of either sign.

  **Still can't do (walk-forward luck):** give a `luck_p` to take at face value on five to ten days (read one near 0.05 as unclear), or redraw days when training has fewer than five.
- **Fixed: outcome chances could come back NaN, and `predict::features` could panic.** A size ahead near the largest `u64` overflowed (a panic in a debug build, the whole level behind the order in a release build), and inputs past 1.8e19 gave NaN for every chance. Inputs that gave numbers before give the same numbers.

### Fixed

- Every command answers `--help` and `-h` with its usage and exit status 0, alone or after other arguments. `live` called the flag an unknown option, or read `-h` as the data directory. `fill-test make`, `run` and `score` and the research commands answered only when the flag was the one argument: `fill-test run --help` looked for `--help/market.jsonl`.
- `live` and `serve` refuse `--info-server`, `--markets`, `--checkpoints` or `--metrics` with its value missing. With `--info-server` as the last argument they ran without an info server and said nothing, so they never asked for a checkpoint. With another option behind it, that option was taken for the address.
- `hl-market status`, `export`, `scan`, `live` and `replay` end with one error line and exit status 2 on a tape that is missing or not a tape, as `liquidity` and `toxicity` did. Before, they printed a Python traceback.
- **From a checkout:** `cargo run --release` in `xval/`, the command in [docs/cross-validation.md](docs/cross-validation.md), works again. It stopped when the crate got a second program. `xval/Cargo.lock` named 0.13.0, so `cargo build --locked` failed there; `scripts/check_version.sh` now checks it and `CITATION.cff` before a release.
- **From a checkout:** `pip install ./terminal` left `build/` and `*.egg-info/` untracked, and `cargo package` stopped on them. Both are ignored now.
- `serve --native-socket` ends with exit status 1 when its listener fails between two blocks, as it already did when the listener failed while a block was sent. Before, it ended with status 2 and the usage text, the status of a command line that can't work, which `deploy/hyperghost-serve.service` never restarts. A server out of file descriptors got there (#245).
- `serve --native-cpus` keeps the threads that read a checkpoint, compare the book with it and ask the info server off the publisher's and the reader's CPUs, as [docs/native-feed.md](docs/native-feed.md#concurrent-workloads) says. They start while the server runs and inherited the publisher's one CPU, so each checkpoint was read and compared on the CPU set aside for the feed. In Rust, a `Live` opened inside `native::linux::with_background_cpus` keeps its later helper threads on those CPUs too (#237, #245).
- **`live` and `serve` kept the statuses of every order that never came to rest**, when the node writes order statuses: an IOC or market order, a trigger order, a rejected reduce-only order. Each stayed for the life of the process (57 bytes for a reduce-only IOC order) and no memory figure counted it. They are forgotten at the end of their block. `hyperghost_memory_bytes{part="order_statuses"}` is new and counts what is kept for the orders in the books ([running-live](docs/running-live.md)).
- `data.fetch_july_2026_rejected` returns the file it fetched before when called again with the same folder. It raised `FetchError` ("cannot stand in for this request"), because the check for an earlier fetch looked for the three files of a market window.
- `hyperghost manifest`, each with a new test:
  - `write` skips a last line the node is still writing (no newline, does not parse) in an uncompressed file, as `check` does. It failed the run.
  - `write` refuses an output name that ends in `.zst` or `.lz4`, or in `.gz` in another letter case: `compare` picks its decoder by the name and could not read the file back.
  - `write` with `--checkpoints <dir>` no longer takes a manifest saved in that directory for a checkpoint, and with stream files named one by one it says to name each checkpoint with `--checkpoint`.
  - `show` prints a block at or before the first checkpoint, as `write --from` covers it.
  - Block number 18446744073709551615 is refused as damaged, in a file, a checkpoint's name, `--to` or a manifest's header. The block after it cannot be counted.
  - `compare` reports a `.gz` manifest that is cut short as a read error. It said the other manifest went on after it.
  - A book row with more than 15 significant digits is rounded as an event line is. No published hash changes.
  - `scripts/block_manifest.py` takes `--diffs`, `--fills` and `--statuses` once for each file of a stream, skips the same unfinished last line, refuses two checkpoints for one block and a range over 20,000,000 blocks, and ends with one `error:` line and exit status 2 on damaged input.
- `hyperghost check` counts the resting orders of the checkpoint it lists. With `--checkpoints` relative to the working directory it could open another file, one with the same relative path under the data directory. With several L4 files at the closing height (one per coin) it counts the first and names the others in a note. It writes "1 order rests".
- `hyperghost extract` takes a snapshot written as `[height, books]`, the layout a node's info server writes with `includeHeightInOutput` and the second way [docs/usage.md](docs/usage.md#making-checkpoints) gives to make a checkpoint. `check` and every replay read such a file, and `extract` stopped at it with `invalid type: integer`. It now reads a checkpoint with the replay's own parser, so it takes every layout a replay takes, and it writes the cut file in the layout the file came in.
- `hyperghost extract` counts only the orders that rest. An untriggered stop or take-profit order in a snapshot was counted in the manifest's `orders` and in the line `N orders rest at H`; the replay leaves such orders out, and `check` gave a lower count for the same file. No bundled recording has one.
- Rust: `priority::parse_time`, which reads the block time of every `replica_cmds` line for `priority-fees` and for live mode's fee reader, refuses a time no clock can show. It read `2026-13-45T99:99:99` as 18 February 2027 and 30 February as 2 March, and a year such as 9999 came out as 2399, or as a panic in a debug build. A block time is now read as the times in the other node files are (`node::parse_time_ns`): fields that are not zero-padded are refused too, and a `Z` after fractional seconds is taken.
- **A strategy that kept a `Context` and acted on it in a later call lost the action without a word.** Every call gets a Context of its own, and what is done on it runs when the call returns. `submit` on one kept from an earlier call returned an id, the same id a real order got, and placed nothing. `cancel` and `modify` returned and did nothing, so an order the strategy took for canceled could go on to fill. All three now raise `ValueError` on a Context whose call has returned. Reading one is unchanged: it shows what its call saw.
- `order-latency` and `own-orders --sent` pass over a byte-order mark at the start of the order log, which spreadsheets write when they save as "CSV UTF-8". `order-latency` refused such a file (`the header needs the columns oid and sent_ns`), and `own-orders --sent` took the first line of one without a header for a header and left that order's send time out.
- Rust: `node::verified_replay` counts the blocks it verified from the events it keeps. It took them from `NodeData::report`, so on data put together by hand with a report that was never filled in (every field of `NodeData` is public) the count underflowed: a panic in a debug build, a number near 2^64 in `Report::blocks` in a release build. The fills check had the same fault for a report with more reduce-only resizes than resizes. Data from the node readers was never affected: their counts agree with their events.
- The refusal of a compressed file that unpacks to too much says what was measured: "the part read so far (N compressed bytes) unpacks to over 64 MiB plus 200 times its size". The limit holds every leading part of a file, so a file that starts with a long run of one byte is refused whatever follows, and the old message said the file unpacked to over 200 times its size when it did not. After a refusal nothing more of the file is read.
- `backtest`: a run that ends with a position and no mid to value it at stops with that message instead of a `TypeError`. A config whose `windows`, `grid`, `latencies`, `steps`, `params`, `simulate` or `funding` has the wrong JSON shape is refused by name. `break_even` says that the fastest delay loses by more than chance explains when it does, calls a result it cannot tell from luck a profit or a loss by its sign, and says so when nothing traded; it said the profit could not be told from luck in every case. The docs say to call `break_even` and `walk_forward` under `if __name__ == "__main__":` in a script, or with `workers=1`.
- `scripts/live_memory.py` took the kernel's kB for 1,000 bytes. The resident-memory figures in [running-live](docs/running-live.md) are 2.4% low for it.
- `hyperghost odds` refuses a recording under two minutes, with the reason and exit status 2. It printed `"orders":0` and every score null with status 0, because an order is scored only with a minute of trades before it and a minute after.
- `backtest.break_even` names drawn delays by `Delays.describe()` in its rows, `break_even`, `clear_to` and `profitable_again`. It copied the whole delays dict, samples included, into each: about 1 MB of text for one log. Delays that draw nothing got the "one draw" caveat.
- `backtest.break_even` and `backtest.walk_forward` refuse a config that holds `inf` or NaN before any run when `out` is given. They made every run and then failed to save, with Python's "Out of range float values are not JSON compliant".
- `kit.sweep` refuses such a config too when `out` is given. It saved the result with `Infinity` or `NaN` in it, which is not JSON: Python reads that file back, and jq, JavaScript and every strict parser refuse all of it. A grid such as `"max_position": [1, float("inf")]`, the plain way to try a strategy with and without a position limit, was enough. Kept in memory, without `out`, such a sweep runs as before.
- Docs: [order-outcomes](docs/order-outcomes.md) now says why `order_types_guessed` can exceed `orders`, and its rebuild no longer asks for scipy. [outside-prices](docs/outside-prices.md) said a feed that ended before the replay is refused, which it is not.
- `event_chunks()` gives every batch the same column types. `insert_before` had no type (`Null`) in a batch where no order had paid to be placed ahead of another: 474 of the 2,643 batches of 100 rows of the bundled SOL recording, and every batch of a recording without such orders, as the Oxford data of 2025 is. It is `Int64` in every batch now, as its values were. No value changes, and `events()` does not change.

### Faster

- **Loading an hour of Oxford-layout data takes about half the time**, with the same events, trades, report and final book, and the same peak memory. An hour of July 2026 loads and reconciles in 2.4 s instead of 4.7 for BTC, 2.0 instead of 3.8 for ETH and 0.8 instead of 1.5 for SOL, and the December 2025 hour of the benchmarks page in 4.3 s instead of 8.3 ([benchmarks](docs/benchmarks.md#loading-an-hour-2026-12-28), #260). `OxfordReplay`, the commands that read these files and `source::OxfordFiles` gain; node data does not.
  - The three files are read and parsed on threads, order ids are hashed so that neighbouring ids share memory, and installed builds unpack gzip with zlib-rs, as the benches and tests already did. Pinned to one core, where the threads gain nothing, the BTC hour still takes 3.2 s instead of 5.0.
  - **The default checks less in one place.** The book's own bookkeeping (level totals and counts, queue links, the index of orders) was read across the whole book after every block. It is now read after every block at the price levels the block changed, and across the whole book after the first block, after every 64th and after the last. A fault of the book's own code at a level no event names is therefore found up to 64 blocks after it happened, or at the end of the window, and no longer in its own block; one that was undone again before then is not found. Bad input cannot hide there: of 8,675 injected input errors the same 43 get through as before, and this check never caught any of the others. Every other check runs as before ([DESIGN.md section 6](DESIGN.md#6-reconciliation)).
  - **To keep the old check,** set `HYPERGHOST_FULL_BOOK_CHECK=1` in the environment: Python, the command line and Rust read it. The July BTC hour then loads in 3.5 s. `report["whole_book_checks"]` says how often the whole book was read.
  - **Gzip files that `extract`, `manifest` and a `.gz` book export write hold the same lines in other bytes** than 0.14.0's installed builds wrote, because the compressor changed with the reader: 3% larger on the SOL recording's diffs. One version still gives the same bytes for the same input.
  - **Rust:** `oxford::read_window`, `oxford::diff::parse_diffs_threaded`, `reconcile::BookCheck` and `reconcile::replay_oxford_with`. **Breaking:** `reconcile::Report` has a new public field, `whole_book_checks`.
  - **From a checkout:** `cargo bench --bench latency` loads the way the library does and prints reading and parsing as one step. `HYPERGHOST_COIN` names the coin of `HYPERGHOST_DATA`.

  **Still can't do (loading):** load an hour in a tenth of the time (only a file of already verified events would, backlog B10, not built), or load node data any faster.

- **`events()` builds its table 5 to 8 times faster on an hour of data where NumPy is installed, and about 3 times faster where it is not**, with the same values and column types. The 3.1 million rows of the July 2026 BTC hour take 0.30 s instead of 2.26, and add 484 MB to the process at the peak instead of 1,583 ([benchmarks](docs/benchmarks.md#the-events-table)).
  - The extension hands each column to Polars as one run of bytes. Before, it filled twelve Python lists with one entry per value, 36 million entries for that hour.
  - **NumPy stays optional.** hyperghost uses it when your program has imported it, and imports it itself for 500,000 rows or more. Where NumPy is not installed, the same hour takes 0.72 s and adds 649 MB.
  - `event_chunks()` gains too: one pass over that hour in its default batches takes 0.38 s instead of 1.04, or 0.81 s without NumPy.
  - The tables were compared with those of the code before, by hash: 27 tables and sets of batches over 12.1 million rows, on Polars 2.2.0 and 1.0.0, with NumPy and without.

  **Still can't do (events table):** build a table or a batch under 8,192 rows any faster (those are built as before), come near the NumPy times without NumPy, or build `blocks()`, `book_at()` and the simulator's `fills` and `orders` this way: they still make a Python object for every value.

- The queue-value study offers each event only to the simulated orders it can reach. On the BTC fixture it runs 10 times faster with an instant every 10 s and 50 times with one every second, with the same results (#207).

- Live mode, with the same books, fills and orders as before on the bundled recordings and on an hour of BTC, ETH and SOL from July 2026:
  - Finished and expired hypothetical orders no longer slow each block. With thousands placed during the hour, the median block takes about 0.1 ms instead of 0.9 (#239).
  - A checkpoint is compared on a separate thread. The call that reports a match took 8 ms instead of 101 (#237). Blocks served meanwhile still count as unverified, and a mismatch still stops the book.
  - Building the 11,891-order SOL book from a checkpoint takes 0.3 ms instead of 13 (#240).
- `simulate` handles many orders or cancels landing in one block faster: a run that cancels 1,000 orders at a time took a third less time in all. Ordinary runs don't change (#241).
- `shadow.parity` reads the recording once instead of once per row: about 10 times faster on 12 rows, more on longer journals (#242).
- `metrics.depth_survival`, `queue_fill_curve` and `markouts` run in Rust, with the same tables to the last digit. On July 2026 hours of BTC, ETH and SOL they are 15 to 20, 11 to 15 and 6 to 10 times faster (#250, #251, #252).
- `kit.sweep` with `workers=1` loads each recording once instead of twice. Four variants on the bundled recordings take 0.6 s instead of 1.2 (#253).
- `ShadowLimits.reserve` keeps running totals: 1.3 µs instead of 116 with 1,000 working orders (#249).
- Live mode sees a new checkpoint file when it appears instead of at the next scan. From file to first block took 27 ms instead of 540 (median, SOL recording). The scan each second stays as a fallback (#254).

### New

- **Refuse to decide on an old book.** `hyperghost.freshness.FrameGuard` checks each frame of `Live.poll_block` for age, silence, skipped blocks and distance from the last matched checkpoint (#213). For the websocket server, clients can subscribe to `blockEnd`, one message after each block's updates, and `hyperghost.deadline.DecisionGate` allows a decision only while the books are complete and fresh (#216). While such a client is connected the server reads one block at a time, about half as fast when catching up.
- **[Desk checks](docs/desk-checks.md)**: ten Python modules that check records you supply. None connects to an exchange or sends an order, and all are tested on made-up accounts only.
  - Account: compare your fills, orders and balances with two other sources (`account`, #220), bound the position any mix of open orders could reach (`exposure`, #221), and show when quotes were gone after a stop (`withdrawal`, #222).
  - Feeds: count the trading done while a feed was late (`availability`, #223), add clock error to a book's age (`clock_guard`, #226), and compare a book with a second feed (`feed_veto`, #227).
  - Rules: HIP-3 market definitions as known at a block (`market_history`, #224), margin and open interest at entry and fill (`admission`, #225), and Hyperliquid's request limits (`gateway`, #229).
  - Records: mark results from a bad stretch and redo them (`repair`, #228).
- **[Desk research](docs/desk-research.md)**: nine Python modules that simulate what a one-market backtest leaves out. None connects to an exchange or sends an order.
  - Hedging: replay two venues on their own clocks (`event_replay`, #232), send hedges into moving depth (`depth_hedge`, #233), get flat with a venue down (`unwind`, #235), and draw latencies and rejections together (`congestion`, #231).
  - Orders: match a taker order around your own resting ones (`own_book`, #230) and value a place in the queue against canceling (`queue_decision`, #236).
  - Results: a HIP-3 perp against its futures basket (`basis`, #244), one PnL across venues and currencies (`hedged_ledger`, #234), and how much size a set of strategies can take (`capacity`, #243).
- **[Local binary feed](docs/native-feed.md)** for a Rust or C++ program on the same Linux or macOS machine: `hyperghost serve --native-socket` writes the best 20 levels and every maker fill of each block to a Unix socket. It has no authentication, so keep the socket in a private directory (#245).
- `Live.poll_block(include_l4=False)` leaves out the per-order rows: about half the time per block at 50 levels, little at 5 (#255).
- `Live.stats()` and the metrics page time each poll and each delivered block, idle calls and construction of the Python frame included (#238).
- **Rust:** `Live::last_apply_span` and `Server::poll` (#216, #217).
- **From a checkout:** `scripts/decision_trace.py` measures how old the book is when a reader decides (#217). `scripts/watch_report.py` and `scripts/service_evidence.py` score a recorded live run against limits set before it (#212, #218). `scripts/live_watch.py` keeps recording while the server is down (#211).
- The docs site has the [one-minute BTC replay](https://justinalick.github.io/hyperghost/viewer/) that runs in the browser (#210).

**Still can't do (live):** show a full mainnet day within these limits, or cancel orders for you. The checks say when not to trust a book; your own system must act on it.

## 0.14.0 (2026-12-28)

**If your strategy rests more than one order per side, its simulated fills will drop.** Your open orders now share the market instead of each filling on all of it. With one order per side nothing changes. `flow="per_order"` gives the old results.

New tools ask how far to trust a backtest: random order delays, intervals on PnL, the slowest delay at which it still pays, and a test of any fill simulator on real orders. Strategies can also use outside prices and hedge on a second market.

- **Breaking (results):** the default above. Compare runs from 0.13.0 and 0.14.0 only with `flow="per_order"`.
- **Breaking (Rust):** `sim::SimConfig`, `live::LiveConfig`, `order_latency::LogRow`, `OrderLag` and `LatencyReport` have new public fields. Build the configs with `..SimConfig::default()` and `LiveConfig::new`.

Each change is described below.

- **New: the chance that an order is filled or canceled first, and a score that ranks fills by how likely they are to turn bad** ([docs/order-outcomes.md](docs/order-outcomes.md)). `hyperghost odds DIR COIN SZ_DECIMALS` scores the bundled models on your node recording; in Rust, `predict::features` and `predict::Models` give them for your own order. Fitted on real orders of July 2026 for ten coins. The pass marks were public first, and each of ten test days was predicted from earlier days only.
  - Filled or canceled first beats a lookup table by 11.2%, 7.9% and 8.3% in log loss at 1, 10 and 60 s. Bad fills pass at 1 s (6.0%) and 10 s (1.8%).
  - **Only the 1 s bad-fill score is included.** 60 s failed. 10 s passed in July but did worse than a constant on December 2026 data.
  - **The bad-fill score is not a probability.** On December 2026 data it runs 14 points above the real rate. `odds` shows how well it ranks fills on your recording.

  **Still can't do (chances):** give the fill chance of a simulated order, say what an order you never cancel would do, cover HIP-3 markets, or be called from Python. Fill chances above about 40% are overstated.
- **New: `hyperghost fill-test` checks any fill simulator against real orders** ([docs/fill-test.md](docs/fill-test.md)). `make` turns a node recording into a market file, a list of real orders taken out of it, and what each one traded. Your simulator, in any language, says what filled; `score` compares. The trades that hit the listed orders stay in the market, without saying who was hit, so the test doesn't have the held-out test's flaw. No test is written unless plain price-time priority gets every answer from the public files alone. `scripts/fill_test_reference.py` does that without hyperghost, and also has the control: filling on any trade at the price wrongly fills 100 of 102 SOL orders that the queue passed over.
  - hyperghost's own simulator finds 274 of 293 filled SOL orders and 22 of 36 on xyz:GOLD, or 282 and 35 when it assumes orders land first in their block. Every miss is an order whose place in the queue it can't know.
  - hftbacktest 0.9.4 on the same test ([results](docs/fill-test.md#hftbacktest-on-the-same-test), `examples/fill_test_hftbacktest.rs`): it finds all 293 filled SOL orders when told where each one arrives. On order-by-order data it has no partial fills, so it reports twice the real size there, and it wrongly fills 15 of 102 passed-over orders because its feed can't carry paid queue places.
  - Rust: `fill_test::{make, solve, simulate, score}`.

  **Still can't do (fill test):** use Oxford-format hours (they lack the full opening book), ask about orders that take, or test latency.
- **New: outside prices and a hedge on a second market** ([docs/outside-prices.md](docs/outside-prices.md)). `hyperghost.outside.simulate` gives a strategy prices from Binance, another Hyperliquid market or your own signal, each from when your machine received it, and lets it hedge there with taker orders. A strategy has a block when your node had written it, not at the block's stamp (245 ms earlier at the median in the bundled SOL recording), and never sees a price, or a hedge's fill, received after its order must have been sent. `sim.hedges`, `sim.hedge_pnl` and `sim.total` report the second leg and both together. Works across hours, with `simulate_segments` windows. The Hyperliquid leg is simulated as before.

  **Still can't do (outside prices):** rest orders on two markets at once, walk past the best quote on the hedge venue, draw random hedge delays, count funding or a USDC/USDT gap, or run inside `kit.sweep`. No outside recording is included, and hedge fills are not checked against real ones.
- **New: random order delays** ([docs/random-delays.md](docs/random-delays.md)). `simulate(latency=Delays.from_report(report), seed=7)` draws each simulated order's delay from the ones `hyperghost order-latency` measured, separately for cancels, post-only orders and takers, and `kit.delay_range` runs many seeds to give a range of PnL. Draws replay stretches of the log, so slow spells stay together. On the bundled SOL window, with made-up delays, the one run at the median delay beat about 95% of the runs with drawn delays. Rust: `Delays`, `Simulator::with_delays`. A constant `latency` gives the same results as before.
  - `order-latency` reports lags by kind of action, and reads an optional `tif` column in the order log.
  - `kit.PassiveThenCross` sends its cancel again while the order still rests, since a cancel can now land before its order and be lost.
  - `kit.sweep`, `backtest.break_even` and `backtest.walk_forward` take drawn delays too. They use one seed for every run and say in `caveats` that each number is one draw.

  **Still can't do (random delays):** turn the range into a confidence interval for profit (every run sees the same market), make delays longer when the replayed window is busy, or measure orders that were rejected. No real order log has been through it.
- **Changed default: your simulated orders share the market.** Each traded lot now fills at most one resting order of a run, in price then time priority. Before, each order was filled on its own, so a ladder filled on the same trades several times: on the bundled SOL window, 50 SOL bids on neighboring ticks filled 1.45 times (3 bids), 1.82 times (5) and 2.75 times (10) what they fill now. (0.12.0 said 1.44, 1.90 and 2.84; the script behind those was not kept, and the new figures come from `tests/shared_flow.rs`.) If you rest more than one order per side, your backtest's fills will drop; with one per side, nothing changes ([limits](docs/limits.md#no_reaction)).
  - `flow="per_order"` in `simulate`, `simulate_segments` and `Live` (Rust `Flow::PerOrder`) is the old way, for many unrelated what-ifs in one run. The held-out tests, `own-orders` and `hyperghost matching` with `"impact": false` use it, so no published number moves. With `impact=True` it is refused in Python and has no effect in Rust.
  - A post-only order that pays for priority goes ahead of a cheaper one of yours at the same price while that one is under 400 ms old. This also applies with `impact=True`, which used time alone.
  - `assumptions["options"]["flow"]` records the choice, and the `no_reaction` caveat follows it. A result saved by an earlier version keeps the old caveat.
  - Live mode shares each market's trades between its hypothetical orders the same way.

  **Still can't do (shared fills):** share between orders that take. Two simulated takers can take the same resting size unless `impact=True`.

- **New: `hyperghost.backtest` asks whether a backtest's profit is real** ([docs/backtest.md](docs/backtest.md)). Python only; no simulation result changes.
  - `break_even` runs one strategy at a range of delays and gives the slowest at which it still makes money, and the slowest at which that profit can be told apart from luck.
  - `interval` puts a 95% interval on a net PnL from its PnL per stretch of time, and says "unclear" or "too short" when the data cannot tell profit from luck. On the bundled 12 minutes of SOL no delay from 1 to 16 blocks can.
  - `walk_forward` tunes on one stretch, tests on the next and repeats. It marks the training winner down by what the best of that many variants earns by luck (White's reality check, which allows for variants that trade alike).
  - `funding` charges the hourly funding payments that `Simulation.pnl` leaves out, from the public `fundingHistory` rates. Without rates, the other three count the payments they left out.

  **Still can't do (backtest):** put delay luck into its intervals (`kit.delay_range` shows it apart), show funding to a strategy while it runs, use the oracle price for funding (it uses the mid), or say how days outside the data differ.

- **New: `hyperghost manifest` finds the first block where two readers of the same node files differ** ([docs/manifest.md](docs/manifest.md)). `write` gives one line per block: for each stream the event count and a digest, or that the block is missing, and a digest of the whole book after it, queue order included. `compare` names the first block that differs and in what, and lists everything it could not compare. `show` prints the text hashed for one block. Until now two readers could compare books only at checkpoints, 10,000 blocks apart in the fixtures. The bytes hashed are written down with a test vector and a second writer in plain Python (`scripts/block_manifest.py`). Off by default, behind feature `tools`, which the wheel has on.
  - Proposed by [MadVincent6666](https://github.com/MadVincent6666) in [issue 178](https://github.com/justinalick/hyperghost/issues/178). They report replaying the public SOL fixture with their own Python reader and reaching our closing book exactly: 11,939 orders, every queue in order. Their counts of events, trades and size cuts match what we get from the same files with separate code; we have not run their program.

  **Still can't do (manifest):** keep private data private (a digest of a small block can be guessed), show which of two readers is right, or cover live or Oxford data. The format can still change.

- **The placement bracket with real fee rates.** With each twin paying its own order's priority fee (`examples/holdout_paid --first-in-block`, `scripts/fidelity_paid.py bracket`), the two settings sit on either side of the real place: 64.0% last in block, 65.3% at the exact place, 66.3% first in block, on 5.3 M held-out orders. First in block also fills orders that never traded, for 5.3% of real fill notional, so it stays a bound and the default stays the default ([docs](docs/fidelity-node.md#the-bracket-with-real-fee-rates)).

- **The rejected-order test was run and does not measure what it was meant to** ([docs/unsent-rejected.md](docs/unsent-rejected.md)). On 387 coin-hours of July 2026 the simulator fills post-only orders the exchange rejected at 0.30 [0.26, 0.35] of the rate their paired accepted orders really filled. A split made after that result shows the two groups are not alike (0.51 when the pair came before the rejection, 0.15 when it came after), so the number is reported as a failed comparison, not as the simulator's bias. `examples/rejected_hour`, `scripts/unsent_rejected.py`, sums in `study/fidelity-july/rejected_sums.json.gz`.

- **Fixed: `hyperghost holdout` did not find the checkpoints of an archive made by `extract`** and stopped with "no checkpoint".

## 0.13.0 (2026-12-27)

**The project is now called hyperghost.** The rename changes no result; what else is new follows it.

- **Python:** `pip install hyperghost`, then `import hyperghost`.
- **Command line:** `hyperghost check`, `hyperghost live` and so on, with the same options.
- **Rust:** `hyperghost = "0.13"`, `use hyperghost::...`.
- **If you run `live` or `serve` as a service:** every metric now starts with `hyperghost_`, so replace your alert rules with the new `deploy/prometheus-alerts.yml`. The unit is `hyperghost-serve.service`.
- **Files:** `extract` writes `hyperghost-archive.json`. Archives, fetched data and snapshot lists from 0.12.0 and earlier are still read; those versions can't read new archives.
- **Results:** the version that made a result, in `Simulation.assumptions` and in `hyperghost.kit` sweeps, is now under `hyperghost_version`.
- **Environment variables** now start with `HYPERGHOST_`. If you set the data folder for the MCP server yourself, set `HYPERGHOST_DATA`: the old variable is ignored without a warning, and relative paths then start from the working directory. The Claude Code plugin sets it for you.

Also in this release:

- **The two in-block studies are rerun with corrected labels** (issue 30, [docs/sorted-labels.md](docs/sorted-labels.md)). Some events carried the wrong place in a block's sort. Hyperliquid runs a block as one sorted pass, so the labels follow from the order itself: `relabel::one_run` changes the fewest that make a block sorted. On two hours checked against the node's own actions, 828 wrong labels become 63 and both study shares come out as with the true labels. Over all 681 hours the cancel-first share is 11.30% [10.10, 12.49] (was 11.26%) and the post-only share 10.61% [9.39, 11.84] (was 10.54%), which is no longer provisional. One finding is withdrawn: the BTC cancel-first gap at 60 s is no longer significant (Holm-adjusted p 0.063, was 0.042). `study_sums` and `priority_sums` take `--one-run`; `scripts/m9_reproduce.sh sorted` rebuilds both tables.
  - The replay and the simulator still use the labels as the Oxford files suggest them.
- **New: `Simulator::assume_first_in_block`**, the optimistic bound of where a post-only order lands inside its block: the first batch, ahead of the recorded post-only adds (the last batch if it would cross at the start of the block). The default, last in the last batch, is unchanged, and so is every published number. The held-out test's 3.2 placement points on node data are twins placed behind the real order: 1.89 points from same-price adds later in the batch, 1.20 from an earlier batch. Part of that is twins of fee-paying orders paying no fee (measured separately), the rest is in-block arrival, which no recording shows for an order never sent. With the bound, recall goes from 60.5% to 62.4% and the twin fills 3,328 of 4,510,947 orders that never traded (0.074%, 5.1% of real fill notional), where the default fills none ([docs/fidelity-node.md](docs/fidelity-node.md#the-placement-bracket)). The same page splits the test by order size: 79.5% under $1k, 50.6% at $100k and up.
  - **Breaking (Rust):** `fidelity::HoldoutOpts` has a new public field, `first_in_block`. `examples/holdout_node` runs a third pass and writes `first_in_block_rows`.
  - [docs/unsent-order-plan.md](docs/unsent-order-plan.md): why no recording can score an order that was never sent, two designs rejected before any result, and two that can answer it (live orders sent at random; the orders the exchange rejected in the public July 2026 dataset). Not run.
- **New: 2026 data without a node.** `hyperghost.data.fetch_july_2026("SOL", "2026-07-25T07:00Z", dest="july")` downloads one hour of ten perps in July 2026, priority fees included, for `OxfordReplay`. The data is D. Zhai's open dataset ([doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234), CC BY 4.0); no account or key. Use hours from July 18, 08:00 UTC on: in a random sample, 129 of 130 market-hours load with every check passing, against 55 of 70 before it, where the data does not say who paid for a queue place. What it lacks: [docs/data.md](docs/data.md#an-hour-of-july-2026). `fetch_july_2026_rejected` gets the rejected orders of an hour.
  - **Fixed: `OxfordReplay` ignored paid queue places.** Book diffs in July 2026 name the order a paid post-only order goes in front of (`insertBefore`); the field was dropped, so queue places could be wrong and a load could fail its time-priority check. The December 2025 data has no such field and reads as before.
  - An order that paid for its place just before the window is moved ahead when a trade shows it, within the 400 ms the exchange allows; `report["seeds_moved_ahead"]` counts them.
  - Of two orders that triggered in the same millisecond, the one a trade takes first is put first. Their order is not in the data, and the load could fail its time-priority check.
  - Transfers between vaults, which the trade files list with order ids that no order has, are left out and counted in `report["trades_off_book"]`. They stopped the load.
  - Sizes printed with float noise (`1701208.8999999999`) are read as the size they stand for. They stopped the load.
  - `Scale::for_coin` knows HYPE, ZEC, NEAR, WLD, LIT, PUMP and XRP.
  - **Breaking (Rust):** `oxford::diff::DiffKind::New` has a new field, `insert_before`; `oxford::trade::Trade` has `off_book`; `reconcile::Report` and `oxford::join::Joined` have `seeds_moved_ahead` and `trades_off_book`.

  **Still can't do (July 2026):** compare the book with the exchange's (the dataset has no checkpoints), see the rate a paid order paid, or cover any other month, HIP-3 markets, or the hours whose files are missing, end early, or lack blocks.
- **The held-out fill test now covers ten days and ten coins of 2026** ([docs/fidelity-july.md](docs/fidelity-july.md)). On 40 hours of D. Zhai's open July 2026 data the simulator recovers **64.1% [60.1, 68.1]** of real maker fill notional in BTC, ETH and SOL, with days as clusters (single days 55.3% to 70.7%), and **56.8% [53.3, 60.4]** in seven other perps. Days, hours and rules were public before the run. This replaces the 60.5% from two hours of one evening as the main 2026 number.
  - **"0 false fills" no longer holds.** 17 of 82,454,303 orders that never traded got a predicted fill. All are GTC orders that the simulator ran ahead of a taker or another GTC order that came first in the same block. The data does not hold that order.
  - A second day of node data (2026-12-24) gives 59.7% [53.2, 65.3], both days 60.3% [55.8, 64.0] ([docs/fidelity-node.md](docs/fidelity-node.md#a-second-day-2026-12-24)). xyz:GOLD went from 23.9% to 77.0%: still too thin to call.
  - The `fills_err_low` caveat gives the new figures. New: `holdout_node --hour`, `scripts/fidelity_july.py`, `scripts/fidelity_node_days.py`.

  **Still can't do (fill test):** hold out orders that paid a priority fee on the July data, which has no fee rates, or measure a HIP-3 market on enough orders.
- **Fills of orders that pay a priority fee are tested** ([docs/fidelity-paid.md](docs/fidelity-paid.md)). They took 23.3% of maker fill notional and the node test left them out. On BTC, ETH and SOL, 2026-12-16 19:00 to 21:00 UTC, the simulator recovers 68.2% [64.7, 71.2] of the fill notional of held-out orders that paid to go ahead; at their exact place the data gives 70.2%. That is 97.0% of the ceiling, against 98.8% for post-only orders that paid nothing. 21 false fills in 764,578. All held-out orders together: 64.0% [59.5, 67.8], covering 84.9% of maker fill notional (was 63.9%).
- **Orders that paid a priority fee can be held out.** `fidelity::candidates_paid` admits orders the node placed by priority (`insertBefore`) when their rate was read, and `HoldoutOpts::alo_rates` gives each twin the rate its own order paid (`twin_rate` sets one rate for all, for controls). `Simulator::set_alo_rate` sets the rate of the orders submitted next, so one run can hold orders that pay different fees. `priority::check_placements` puts every real paying order through the simulator's placement rule and compares with where the node put it: all 999 on the public xyz:GOLD fixture, 1,225,785 of 1,226,421 (99.95%) on two hours of BTC, ETH and SOL (2026-12-16). The method was fixed in [docs/fidelity-paid-plan.md](docs/fidelity-paid-plan.md) before any private data was run.
  - **Breaking (Rust):** `fidelity::HoldoutOpts` has two new public fields. Build it with `..HoldoutOpts::default()`.
- **Simulated IOC orders can pay for priority, and live orders can pay too** (issue 41, [docs](docs/priority-fees.md#taker-priority-ioc-orders)). `simulate(taker_rate_bps=..., hype_px=...)` and `simulate_segments` (Rust `Simulator::with_taker_priority`, `set_taker_rate`, `taker_priority_fees`): the order arrives about 45 ms sooner per 1 bp, up to 8 bp, in whole blocks, and in its block runs right after the last real taker that paid at least as much. The fee is on what fills and is in the P&L. A rate of 0, the default, changes nothing.
  - Live mode: `Live.place(..., rate_bps=)` (Rust `Live::place_order_paying`) for post-only and IOC orders. Post-only orders need the node's `replica_cmds` (`Live(replica_cmds=..., asset_ids=...)`, Rust `LiveConfig::priority`), read as the node writes them; IOC orders need those or `hype_px`.
  - `read_replica` also reads what filled IOC orders paid (`AloRates::ioc`, `info()["ioc_paid"]`). `node::NodeData::paid_takers` lists the takers that paid, with their fee and place.
  - **Breaking (Rust):** `priority::AloRates`, `node::NodeData`, `live::LiveConfig` and `live::VirtualOrder` have new public fields.
  - **Still can't do:** say when a real taker was sent, so the rank inside a block is a model; sort orders of 8 bp and more in 70 ms buckets across blocks; test fills of paying IOC orders against real ones; show that the live rates keep up on a mainnet node.
- The paid rows of "What a rate buys" in [docs/priority-fees.md](docs/priority-fees.md) are rerun after 0.12.0's fix to locked places and the change below: what outbids a paying order later falls from 0.93 to 0.62 BTC at the median rate.
- **The 400 ms post-only window is counted between block times cut to whole milliseconds**, which matches where the node puts real orders. Counted uncut, 1,784 of 1,226,421 real paying orders are misplaced, all too far ahead; cut, 636. It applies to every simulated post-only order on data that names queue jumps, so an unpaid order can also be passed for up to 1 ms less than before.
- **The simulator is many times faster when it follows many orders; results are identical.** It offered every book event to every resting hypothetical order, and went through every order it had ever placed at the end of every block. Resting orders are now indexed by price, so an event reaches only those it can change. On the public SOL node fixture (10,000 blocks) the held-out fill test over all 106,361 orders is about 10 times faster (about 30 s to 3 s), a Rust strategy that requotes five levels a side every block about 20 times, the same from Python about 8 times. On two recorded windows of our own node it is 4 to 7 times faster. A strategy with few orders gains little ([benchmarks](docs/benchmarks.md#simulated-orders)). The cancel-first study uses the same index.
- `hyperghost check` ends each replayable window with the number of orders resting at its last checkpoint, as in `; 11939 orders rest at 1260160000` (`closing` in `--json` and Python). It loads that checkpoint to count, so one that can't be read is now noted ([#140](https://github.com/justinalick/hyperghost/issues/140)).
  - **Breaking (Rust):** `check::Window` has a new public field, `closing`.
- **Refused now, accepted before:** a `.gz` or `.zst` input that unpacks to more than 64 MiB plus 200 times its size (the committed node, checkpoint and Oxford files unpack to under 30 times); an `extract` archive whose manifest names a file outside its directory; an info-server answer over 1 MiB (the snapshot itself goes to a file and has no such limit).

## 0.12.0 (2026-12-27)

`live` and `serve` made fit to be left running, and what two 24-hour runs on a real mainnet node found. Neither run was a clean pass: every checkpoint matched, but the first had three stops and memory rose in both. The causes are fixed, tested without a node, and not yet proven over a day on one.

- **Breaking (Rust):** `node::NodeReport`, `live::LiveConfig`, `live::Stats` and `server::ServerConfig` have new public fields. Build the configs with `LiveConfig::new` and `..ServerConfig::default()`.
- **Breaking (command line):** `live` and `serve` exit 1, not 2, when something fails that a restart may cure.
- **Breaking (Python):** `hyperghost.data.coverage()` has five entries, not six, and `NODE_ARCHIVES` is empty.
- **Rust 1.87 or later** (was 1.85), for `cargo install` and the library: the fixed zstd decoder needs it. The Python wheels need no Rust.
- **Accepted now, refused before:** a window with a fill that never touched the book, such as a backstop liquidation.

Each is described below. An audit of the release on 2026-12-27 found four more bugs in `live` and `serve`, listed below as "Found by the release audit and fixed", and a review of the source found two security problems, listed as "Security".

- **Fixed: a simulated post-only order that paid a priority fee could be passed after its place was locked** (`Simulator::with_alo_priority`, `simulate(alo_rate_bps=...)`, since 0.5.4). When such an order goes ahead of an older one, the older order's 400 ms end first, and from then on nothing goes ahead of either: Hyperliquid's docs work through that case and end with the order "B > A > C" ([ALO priority](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees)). The simulator looked only at the order's own 400 ms and gave C, B, A, so it could understate the fills of an order that pays. Orders that pay nothing are not affected, and neither are the held-out fill tests (60.5% and 61.2%), whose simulated orders pay nothing. The paid rows of "What a rate buys" in [docs/priority-fees.md](docs/priority-fees.md) were computed before the fix and are awaiting a rerun.
  - **Still can't do:** when a recorded post-only add went in front of an order that is ahead of yours (`insertBefore`), it goes ahead of yours too, also when your order, had it been there, would have locked that place already. This counts too much ahead, never too little.
- **`live` and `serve` can be left running** ([docs/running-live.md](docs/running-live.md): what is promised, what has been tested, a systemd unit, alert rules, an nginx configuration). `scripts/live_soak.py` runs `serve` against a fake node that keeps its own book and breaks things in ten ways: 2,200,521 blocks (48.9 hours of chain time in under 10 minutes), 440 faults, 4,618 books compared, 0 wrong. Two 24-hour runs on a real mainnet node are described there too; neither was a clean pass. Bugs fixed, each with a test that failed before:
  - Compressing a finished hour while it is followed (`16.gz` appearing beside `16`) ended the process.
  - With one stream stalled, the others were read ahead without limit, and memory with them. Now at most 64 MB of lines per stream (`LiveConfig::max_read_ahead`).
  - After a stop, the next snapshot was asked for only when due, up to `--snapshot-every` later, and a failed request was retried after 120 s. Now at once, and after a failure in 10 s, then 20, 40, 80 and 120.
  - A checkpoint read while it was still being written was refused for good. It is read again when it changes.
  - A restart hours after the last checkpoint caught up from that checkpoint, serving old books meanwhile. With `--info-server` it starts from a new snapshot if the last is over 10,000 blocks behind. A restart soon after one no longer takes another (about 330 MB on mainnet).
  - With the checkpoint directory behind a symlink (or on Windows), a snapshot the info server cut short was not deleted, and the next one was asked for only after 2 minutes.
  - An info server or proxy that answered and kept the connection open held up the start for two minutes, and its snapshot was thrown away. The answer now ends at its `Content-Length`.
  - Snapshots left by a killed run stayed on disk for ever. The next run deletes them.
  - `Stats::latency_ns` and `cost_ns` kept the first million blocks, not the last ones as documented.
  - `serve`: one connection that never finished its handshake kept a CPU core busy and held a client's place for ever. A client whose machine is gone is now dropped after 60 s.
- **Fixed: a liquidation taken over by the backstop, or a netting between vaults, stopped `live` and `serve` and made a recorded replay refuse the window.** The node writes both as fills with a maker side, but no order rested and no diff follows, so they read as "maker fills have no update diff". It stopped a real mainnet run twice in 11 seconds of a sell-off on 2026-12-26 (each over in about 5 seconds, from a new checkpoint); no book was wrong. A fill with no diff is now let through when its `dir` is one no book trade has, and counted in `fills_off_book` (`NodeReport`, Python `report`). A book trade with no diff is refused as before, and the message names the order.
  - `holdout`'s crossed tape counted such a fill as volume at its price, which could fill a hypothetical order. It is left out now and counted as `off_book_prints`.
  - **Breaking (Rust):** `node::NodeReport` has a new public field.
  - Not checked: how auto-deleveraging is written. It passes if either side's `dir` is not a book trade's.
- **Fixed: a node catching up after a long outage caused one more stop.** `live` and `serve` asked the info server for a checkpoint only every `--snapshot-every` seconds, while `--max-unverified` counts blocks. On the mainnet run of 2026-12-26 the node wrote over 30,000 blocks between two checkpoints and serving stopped for 6 seconds. A checkpoint is now also asked for when the book is half of `--max-unverified` past the last one.
- `live` and `serve` give back the memory used while a node catches up. The buffer of events since the last checkpoint kept its largest size for ever: 200 MB or more on mainnet.
- **Security, `serve`:** a client that never stopped sending kept the server from everything else, so other clients got nothing and the books stood still until it left. Each client now gets a bounded share of every turn, by bytes and by requests, and so do new connections. Update if anyone but you can connect to your server. Versions 0.5.3 to 0.11.0 are affected.
- **Security, `.zst` files:** a crafted file under 128 KB could make the decoder take gigabytes of memory ([RUSTSEC-2026-0344](https://rustsec.org/advisories/RUSTSEC-2026-0344.html)). `ruzstd` goes from 0.7 to 0.9.1, which refuses such a block, as `zstd` does. This matters if you read node files from someone else.
- **Found by the release audit and fixed**, each with a test that failed before:
  - A snapshot that could never be used, for a market the node does not have, was asked for again every 10 seconds for ever, a file of hundreds of MB each time on mainnet. The wait now doubles after each failure, from 10 seconds to 2 minutes.
  - When the blocks after a new checkpoint did not fit it, the next one was asked for after 2 minutes, not at once.
  - A stream held back at the read-ahead limit was reported as stalled once the stream it had waited for came back.
  - `serve` dropped every client after a pause of its own of over 60 seconds, before they could answer a ping.
- **Fixed: `live` and `serve` grew for as long as they ran**, 188 to 276 MB in a day on mainnet. glibc's allocator kept part of what each checkpoint freed. The systemd unit now sets `MALLOC_MMAP_THRESHOLD_=131072`; set it yourself if you don't use the unit. `Stats::latency_ns` and `cost_ns` keep the last 100,000 blocks, not a million, and the event buffer shrinks sooner. `scripts/live_memory.py` reproduces the growth with a mainnet-sized synthetic book ([memory](docs/running-live.md#memory)).
- New: `hyperghost_memory_bytes{part}` (Rust `Live::memory`), what hyperghost's own memory holds.
- **New: `--metrics <addr:port>`** for `live` and `serve` (Rust `hyperghost::monitor`): `/healthz` is 200 only while a book is served, the read loop runs and the newest block is younger than `--max-age` seconds (default 120); `/metrics` is Prometheus text.
- `serve`: `--max-buffer-mb`; `status` is repeated every 10 seconds and carries `headAgeMs` and `sinceLastBlockMs`.
- `live` and `serve` exit 1 when something fails that a restart may cure, a node directory not written yet included, and 2 only for a command line that can't work. Every failure was 2.
- **Breaking (Rust):** `live::LiveConfig`, `live::Stats` and `server::ServerConfig` have new public fields. Build them with `LiveConfig::new` and `..ServerConfig::default()`.

  **Still can't do (running live):** show a day on a real node with flat memory (two 24-hour runs matched all 284 checkpoints; the second had no stop, but memory rose in both, and the fix above has not run for a day on a node, [docs/running-live.md](docs/running-live.md#the-two-days-on-mainnet)), serve through a stop, switch between two nodes, or report metrics from Python's `Live`.
- **Where the held-out test's missing 39.5 points go, and a wrong sentence withdrawn** (2026-12-25). On the node data, 36.3 points are taker size the test deletes by hiding the real order (25.1 left no trace, 11.3 a trace in part) and 3.2 are in-block placement; the simulator's twin gets 60.5 of the 63.7 points that traded past the order ([fidelity-node.md](docs/fidelity-node.md#where-the-missing-395-points-go)). An independent plain-Python replay (`scripts/fidelity_node_trace.py check`) agrees with the exact-place fill on all 32,429 orders that traded. No simulator defect was found and no held-out number changes.
  - docs/fidelity.md said a hypothetical order "meets the same limit" as a hidden one. It does not: an order you add deletes no flow. The new `tests/conserved_flow.rs` runs a small matching engine with and without an order and checks that a hypothetical order on the run without it fills what the real one filled (98.7% of the lots on 512 seeded cases, short only where an IOC was cut off at its limit) while the held-out twin gets only the size that traded past (54.9%). The docs now call 61.2% and 60.5% floors. See [corrections](docs/corrections.md).
  - **Fixed: `fidelity::visible_fills`** (the exploratory trace measure, not the simulator) read "queued behind" from the order of adds. It now reads the queue, so orders of the starting book and priority adds are placed right, counts a taker-class order that rests through the order's price, and ignores trades from before the order was added in its block. Four tests failed before the fix. The Oxford trace share moves from 77.8% to 77.9%.
  - New: `examples/holdout_trace_node` (the trace measure on a node window, with an event dump for the independent check).
- **The node numbers marked "awaiting a rerun" are rerun and none moved** (2026-12-25, at 6c7e6a2, after 0.11.0's node reader class fix). Held-out fill test: 60.5% [54.6, 65.6], 58.1% pessimistic, 0 false fills, every rate and interval as before; 8 orders that `scheduledCancel` removed are now held out as canceled (4,510,947 untraded orders, was 4,510,939), and `study/fidelity-node/node_sums.json.gz` and the results table are regenerated. "What a rate buys" (docs/priority-fees.md), the later SOL, ETH and BTC forecast rows (docs/execution-tools.md) and the segmented-run fill counts (docs/benchmarks.md) are identical. The marks are removed and docs/corrections.md records the outcome.
- **No 2026 node dataset is distributed.** The docs, ROADMAP, `coverage()` and `fetch_node`'s messages no longer say one is coming. `hyperghost.data.coverage()` drops its "hyperghost node dataset" entry (five entries now, not six) and `hyperghost.data.NODE_ARCHIVES` is empty. `fetch_node` is unchanged for archives someone else hosts or built: it needs `base_url`, as before. docs/dataset.md says what to use instead and keeps the privacy note.
- The README and docs say what the held-out 60.5% is not: the share of your own fills the simulator finds. Of the 63.7% of real fill notional still there to find once the order is hidden, the copy gets 95% (91% on Oxford data). No number changed. The `fills_err_low` caveat says so too.
- **Withdrawn: "no public dataset has L4 data with order statuses" from 2026.** One does: July 2026, ten perps, CC BY 4.0 ([doi:10.5281/zenodo.24563234](https://doi.org/10.5281/zenodo.24563234)). hyperghost does not read it yet; the docs, `coverage()` and `fetch_oxford`'s error now say that ([corrections](docs/corrections.md)).
- docs/record-a-node-window.md is corrected from a real two-hour recording on 2026-12-24: the peer file that worked, starting the visor from a script, the steady lag behind the tip, spot servers being reclaimed, peer upload as the main cost, and repeated blocks after a restart.
- **Withdrawn: "fills lean low, never high".** It holds for one simulated order at a time. In the default mode several orders open at once on one side can fill on the same traded size: on the bundled SOL window a ladder of 3 bids filled 1.44 times, and one of 10 bids 2.84 times, what it fills with `impact=True`, which shares each lot between them. The README, the docs and the `no_reaction` caveat now say so ([corrections](docs/corrections.md)). No simulated number changes.
- **Fixed: the MCP server ran on an old hyperghost.** `hyperghost-mcp` asked for a version below 0.11, so the plugin installed 0.10.1, and CI replaced the build under test with 0.10.1 before running the server's tests. The cap is gone and a test checks the version. Its caveats no longer say that fills can come too early (withdrawn in 0.5.0) next to one saying they run low.

## 0.11.0 (2026-12-24)

Your own order latency measured instead of assumed, and the fixes from three audits (Rust, Python research tools, a second cold-start test). The version is 0.11.0 because results and interfaces change:

- **Breaking (Python):** on node data, `cost`, `book_at`, `l2_at` and `save_l4` raise `ValueError` for a `block` outside the verified range. An oid given twice in `own_orders(sent=...)` raises.
- **Breaking (Rust):** `own::own_orders` and `own_orders_unverified` take a chain clock, `OwnReport` has four more fields, and `own::read_sent` refuses a repeated oid.
- **Refused now, accepted before:** order statuses that skip a block or miss the start or end of the window; a resume cut inside a block; `Live::place_order` while no book is served; a block written before the one that precedes it.
- **Numbers that move:** `own-orders --sent` lags and fitted `k` (they read short before), `kit.PassiveThenCross` at latency 2 or more, `kit.InventorySkew` with a nonzero skew, `metrics.queue_fill_curve` bin edges, and on node data the class of orders the matching engine cancels or clips.

Each is described below.

- **New: `hyperghost order-latency`** (Python `hyperghost.order_latency`, Rust `hyperghost::order_latency`; roadmap backlog B8) measures the simulator's `latency` from your own orders instead of assuming it. Give it your node's raw book diffs and a log of when you sent each order; it reports, per order, the blocks from the last one your node had written at the send to the one the order landed in, in replay blocks (the simulator's unit) and chain blocks, with the median and 90th percentile to run a backtest at. No checkpoint is needed. With the fills it also measures orders that only took, and cancels. Details and limits: docs/order-latency.md.
  - It counts from the node's write time (`local_time`), not the block stamp. On the SOL fixture the node wrote a block a median 245 ms after its stamp, about three blocks, so counting from stamps reads far too short (median 1 against 4 on the same made-up orders). The report prints both, and a floor that needs no order log: the blocks already stamped when your node writes one.
  - It trusts your clock and can't check it. The report shows how far the lag moves if the clock is off by 20, 50 and 100 ms (20 ms moves the median a block), what the data rules out, and warnings: an order that landed before it was sent, an answer that arrived before its block's stamp, a block written twice with different content, send times not in ns, a node that was catching up (then it falls back to block stamps and says the result reads short).
  - Not validated on a real order log: none is public. Tests use send times built from the fixture's clocks, and check the replay-block lag order by order against `own-orders`.
- `order-latency` and `own-orders` (`--user`, `--sent`; CLI and Python) read a node directory whose plain hour file ends in a line cut off mid-write, as a running node leaves it and as the replay's loader already did. They stopped with "diffs line N: EOF while parsing a string"; for `own-orders --sent` that was new since 0.10.1. Only a last line with no newline after it is skipped; a malformed line anywhere else, or one that ends in a newline, is still an error. Found by the 0.11.0 audit.
- **`own-orders --sent` measured the lag short; fixed.** It placed a send time by block stamps over the blocks that touch the coin. A block is stamped before any node has it (a median 245 ms, about three blocks, on the SOL fixture), so the measured lag and the fitted `k` read short, and `lag_heights`, counted from the last block that touched the coin, read long on a quiet coin. On the SOL fixture with every order sent 5 chain blocks before it landed, the old counting gave a mean replay lag more than 2 blocks short. Now the command reads the raw diffs once more and counts from the last chain block the node had written at the send, over every chain block, as `order-latency` does; the two agree order by order in a test. Numbers from `own-orders --sent` on 0.10.1 or earlier are too short: rerun them.
  - The report names the clock it used (`lag_basis`) and carries `warnings`: when the node was catching up or the lines have no write time (block stamps stand in, still short), when no chain clock was given, and when 1% or more of the send times are not before their order's block (a clock ahead of the node's; before, those orders were set apart and the rest reported with nothing said).
  - Rows of the send log that match none of your orders are counted (`sent_rows`, `sent_unmatched`). A rejected order never reaches the book, so it used to vanish from every count.
  - An oid on two lines of the send log is an error (`read_sent`, and `ValueError` in Python). The later line used to win silently.
  - An order with no row in the log is set apart as `no send time in your log`, not `send time does not fit`, and one sent before the first block of the window as `sent before the data starts`; neither counts toward the clock warning.
  - A send log in seconds, milliseconds or microseconds raises a warning that names the unit, as `order-latency` does. Nothing is converted: every order then falls before the data.
  - **Breaking (Rust):** `own::own_orders` and `own_orders_unverified` take `clock: Option<&order_latency::ChainClock>` after `sent` (build it with `Scan::chain_clock`; `None` keeps the old counting, flagged). `OwnReport` gains `lag_basis`, `sent_rows`, `sent_unmatched` and `warnings`. Python: `OwnOrders` gains the same four attributes.
  - Still can't do: apply a clock offset, or detect a clock that runs behind (`order-latency` bounds the offset from answer times); count rejected orders by reason (order statuses are not read here).

**Still can't do (order latency):** confirm your clock agrees with the node's; measure rejected orders or IOCs that did not trade (they leave no diff or fill; order statuses are not read); draw a latency per order in the simulator (it takes one constant); split the lag into network, exchange and node delay.

Fixes from an audit of the Python research tools (kit, metrics, execution tools, data loaders, bindings). Each has a test in `python/tests/test_audit_python_tools.py` that failed before it.

- **Breaking: block lookups outside the verified range raise.** On node data, `cost`, `book_at`, `l2_at` and `save_l4` with a `block` before the seed checkpoint or after the last checkpoint compared now raise `ValueError`, as `cost_series` always did. Before, `cost` answered with the seed or the last book and only a `UserWarning`, and `book_at`, `l2_at` and `save_l4` did the same with no warning at all: `book_at(block=h)` for a height past the data returned the last book as if it were block `h`'s. Lookups by `time_ns` are unchanged.
- **`kit.PassiveThenCross` crosses at any latency.** It cancelled at block `patience` and sent its IOC only one block later and only if nothing was open; with `latency` 2 or more the cancel had not landed yet, so the IOC was never sent and the baseline was passive-only under a "then cross" name. With `patience=1` it never cancelled or crossed at any latency. It now sends the IOC once the cancel has landed. Results at `latency=1` with `patience` 2 or more are unchanged; results at higher latency change wherever the passive order had not filled.
- **`kit.InventorySkew` moves both quotes**, as documented. The quote that reduces the position stayed at the touch whatever the spread; only the quote that adds to it moved. It now steps inside the spread, never closer than one `tick` to the other side. Results change for any nonzero `skew` (the tutorial notebook's row and sweep are regenerated); `skew=0` is unchanged.
- **`metrics.queue_fill_curve` keeps tied orders in one bin.** Bins were cut by row position, so orders with the same size ahead (many join an empty level) were split across neighbouring bins by row order, and the fill rates of those bins depended on it. Tied orders now share a bin; bins can differ in count and be fewer than `bins`. On the xyz:GOLD fixture with 4 bins the counts move from 3,814 each to 3,815 / 3,813 / 3,815 / 3,813 and no fill changes bin.
- `kit.decompose` gains `horizon_truncated`: the number of fills fewer than `horizon_blocks` blocks before the end, whose markout is measured to the last block instead. They were included without a count.
- **`kit.sweep` rows carry `horizon_truncated`.** The count was in `decompose` only, and a short held-out window is where it matters most. It is not a field `select` can maximize.
- `kit.sweep` checks its config before running anything: an empty `train` list raised `KeyError`, and an unknown or non-numeric `select` raised only after every training run had finished.
- `data.fetch_node` removes its temporary `.part` file when a download fails; a file missing from the mirror left an empty one in the destination.
- docs/kit.md says `InventorySkew`'s `tick` must be the market's price step (the default 0.001 suits SOL).
- **Loading a short window from an hourly node directory is 1.4 to 1.7 times faster**, with the same checks. A window's own hour and one hour each side are still read to their end for a restart's rewritten copy of a window block. They are now read at the same time, one thread a file and at most three files a stream at once (`check::WindowReader`), and a line outside the window is read for its block number without hashing its events. Lines, errors and output are the same as reading the files in turn. On a synthetic three-hour, three-coin directory built from the SOL fixture (`scripts/bench_window_load.py`; 1.7 GB of plain files, 4-core cloud VM, warm cache, median of 7), `export hftbacktest` of one 10,000-block checkpoint interval:

  | Files | 0.6.0 | 0.10.1 | now |
  |---|---|---|---|
  | plain | 1.53 s | 1.15 s | 0.83 s |
  | `.gz` | 1.68 s | 2.27 s | 1.34 s |
  | `.zst` | 2.17 s | 3.38 s | 1.98 s |

  The output file is byte-for-byte the same in all nine runs. On one core the time is unchanged. Not measured: real recordings, a cold disk cache (where reading the bytes, not decoding them, sets the time), or more than three hours. A file that is still being written is opened up to two files earlier than before.

Fixes from an audit of the Rust side after 0.10.1. Each has a test that failed before it (`tests/audit_0_10_1_*.rs`).

- **Live: `poll_block` could publish a wrong book after a reseed.** When serving stopped and a checkpoint below blocks already published seeded it again, catch-up skipped the events between that checkpoint and the first block still waiting, so the book handed out for a block was not the book after that block, and the next call failed. `Live::book` was right throughout. Catch-up now applies every event since the checkpoint.
- **Live: a checkpoint mismatch drops hypothetical orders**, like every other stop. Before, they stayed resting with a queue counted on the refuted book.
- **Live: `place_order` is refused while no book is served** (`LiveError::Config`). Before, the order survived the reseed and arrived in whatever block came first afterwards, not `latency` blocks after the head.
- **Node reader: `scheduledCancel` is a cancel run at the head of the block** (`RemoveReason::Cancel`, `Class::Lead`), as DESIGN.md section 5 says and the Oxford join already did. Before, its remove was `Unknown`, classed as a user cancel and counted in `removes_unexplained`.
- **Node reader: an order the matching engine cancels or clips takes the class of the event before it in its block** (DESIGN.md section 7, as the Oxford join). Before, it was always `Class::Taker`, which could split one batch into two and move where a hypothetical order lands in that block. On the bundled SOL fixture 7 of 264,238 events change class and no pinned result moves; on xyz:GOLD none change. Simulated numbers from the private node recordings (the 60.5% node fill test, "what a rate buys", the later forecast rows, the segmented-run fill counts) were computed before this fix and are marked as awaiting a rerun where they appear ([docs/corrections.md](docs/corrections.md)).
- **Node reader: order statuses that skip a block are an error.** Before, a lost statuses line was accepted and its orders' adds were silently classed by guess. This also holds at the edges: statuses that start after the first block read, stop before the last, or have lines but none in the window fail the read (`NodeReader::read`, `read_many`). Statuses files must cover the same blocks as the diffs. A statuses file with no line at all still counts as no statuses.
- **A resume cut inside a block is reported as a gap** (`Gap::BlockReversal` with equal heights, or `Gap::TimeReversal` with equal times on data without heights). Before, `Replay::resume` and `Simulator::resume` replayed the block as two, shifting every later block index and running hypothetical actions in the wrong batch. The shipped callers (`simulate_segments`, `NodeDir::segments`) cut at checkpoint heights and were not affected.
- `hyperghost check` reads a checkpoint's height from its file name as the loader does (the last run of six or more digits; it took the first), counts a second rewind that starts before the first has caught up, and no longer counts blocks written late into a gap as repeats.
- A block height or checkpoint height of `u64::MAX` in the input no longer overflows (`Live`, `verified_replay`).
- Docs: `Ctx::events` and a block's event range restart at each window after `Runner::resume`.

- New guide, [docs/record-a-node-window.md](docs/record-a-node-window.md): what to rent, what to run, roughly what it costs and how to check the result, for recording a short window from your own node. The hyperghost steps run in CI on the fixtures; the node steps are from the node's README and were not rerun for the guide.
- New guide, [docs/build-an-archive.md](docs/build-an-archive.md): how to turn your own node's files into a pseudonymized archive with `scripts/build_dataset.py` and read it back with `fetch_node(base_url=...)`. Checked by building one from the bundled SOL fixture.
- `NodeReplay.from_node_dir`, `from_archive`, their `segments_` forms, `check`, `extract` and `export_hftbacktest` expand a leading `~` in a path. Before, `from_node_dir("~/hl/data", ...)`, as the guides write it, failed with "No such file or directory".
- **Fixes from a second cold-start test** (0.10.1 from PyPI and crates.io in clean environments, following only the README and the docs site; every tutorial and documented command ran as written).
  - README links are absolute, so they work on docs.rs and PyPI as well as GitHub (on docs.rs every relative link was dead). It gains PyPI, crates.io and docs.rs badges and a short "How it works" that names the four source files to read first.
  - The docs site's menu lists the node guides (check, extract, live, websocket server, own orders, priority fees, multi-market, hftbacktest export) and the evidence pages (results, correctness, fidelity, benchmarks, execution tools, corrections). Before, they were built but reachable only through links inside other pages. The home page says what to read after a tutorial and that the 2026 dataset is not yet published.
  - The PyPI page links the docs site, the tutorials, the research kit and the metrics.
  - `hyperghost --help` and each command's help link the docs site, not GitHub's source view.
  - A file or directory that cannot be opened is named in the error (`from_node_dir` on a wrong path said only "io: No such file or directory").
  - `OxfordReplay` on files of another coin says so, instead of failing reconciliation on a taker's trades.
  - `own-orders` says when a given address is not 0x and 40 hex digits (it counts them and never prints one).
  - docs/usage.md gives the requests that save market metadata without a clone (`scripts/fetch_markets.sh` is not in the wheel). docs/data.md no longer says node data is never fetched. The link to "Compare matching engines" in docs/results.md lands on its section on the site and on GitHub.
- **The docs site is hosted** at https://justinalick.github.io/hyperghost/. A new workflow, `docs.yml`, builds it from main with `mkdocs build --strict` and publishes it to GitHub Pages on every push to main. Before, 0.10.0 only built the site in CI and published it nowhere.
- **A block written before the one that precedes it is an error, not the end of the data.** For a file holding blocks 5, 7, 6 and a window ending at 7, `check::WindowReader` passed 5 and 6, then reported that the files ran out at block 7, though they hold it. A load with no end takes "ran out" as leave to stop at an earlier checkpoint, so out-of-order data could shorten a window without a word. It now fails with the block number, and `ran_out` stays `None`. A block present but out of order, which in some layouts used to fail with "block N is missing, but the files hold block M after it", now fails with "block N is in the files only before block N-1, out of order": the same error kind, truer text. The reader still does not reorder. Found by the 0.10.1 audit.

**Still can't do:** check `order-latency` or the new `own-orders --sent` counting against a real order log (none is public); rerun the node-recording numbers marked "awaiting a rerun" in [docs/corrections.md](docs/corrections.md) (the recordings are private); download an open node dataset (none is distributed; build an archive from your own node, [docs/build-an-archive.md](docs/build-an-archive.md)); vouch for the node steps of [docs/record-a-node-window.md](docs/record-a-node-window.md), which were not run end to end; refuse an out-of-range `block` in the Rust API (`snapshot::book_at` hands back the last book with its stamp; the check is in the Python methods); sign a dataset manifest; measure a 24-hour segmented run.

## 0.10.1 (2026-12-24)

Fixes from a review and an independent audit of 0.7.0 to 0.10.0, and the first crate since 0.6.0.

- **On crates.io again.** 0.7.0, 0.8.0, 0.9.0 and 0.10.0 were published to PyPI only; the newest crate was 0.6.0. 0.10.1 is published to both, so `cargo install --locked hyperghost` gives the same command as the wheel.
- **Breaking for `scripts/build_dataset.py`:** it now also needs `HL_DATASET_EXCLUDE_ADDRESSES` set (an empty string if there are none), and `kit.sweep` refuses configs whose test windows do not come after every training window (below).
- `kit.sweep` now requires every test window to start at or after the end of every training window, in any market (block heights are one chain-wide clock). Before, only a test window overlapping a training window of the same market was refused, so a test day before the training day, or another market's window in the same hours, passed.
- `kit.sweep` results gain `windows`: each window's market, seed checkpoint and last block and, for an archive, `files_sha256` over the manifest SHA-256s of the files it read. Before, an archive window used whatever intervals were on disk, so two runs of one config could read different blocks with nothing in the result to show it.
- A new test pins `kit.decompose`'s mids to the mids a strategy sees in `on_block`. Its `check` field cannot catch misaligned mids: the four parts add up to net whatever mids go in.
- `fetch_node` accepts only bare file names in a manifest (a Windows drive-relative name such as `C:x` could write outside `dest`) and refuses plain `http://` mirrors other than localhost. The manifest is not signed; it is as trustworthy as its mirror.
- `scripts/build_dataset.py`: market exclusions match ignoring case, and a name without a dex prefix matches the market in every dex. A second private list, `HL_DATASET_EXCLUDE_ADDRESSES` (required, empty if none), fails the build on any event of a listed address in any market. docs/dataset.md no longer says pseudonyms stop linking across archives.
- The zstd test fixture's made-up node lines use pseudonym addresses (`0x000...N`), like the node fixtures, instead of random 40-hex strings.

**Still can't do:** download the open node dataset (`fetch_node` has no default address until it is published; build archives from your own node with `scripts/build_dataset.py`); browse the docs site online (`mkdocs build` runs in CI, but the site is not hosted yet; hosted since, see 0.11.0); sign a dataset manifest; measure a 24-hour segmented run.

## 0.10.0 (2026-12-23)

Four features in one release: many hours in bounded memory, a strategy research kit, microstructure metrics, and a docs site with notebooks.

### A docs site and notebooks

- Four tutorials as notebooks in `docs/notebooks`, one each for the researcher, the bot builder and the node operator, plus one on the metrics. They run on bundled data, with an "Open in Colab" link and stored outputs. A new CI job, `notebooks and docs site`, executes every notebook on the built wheel with `nbval` and fails if any output changes.
- `mkdocs.yml` builds a site with:
  - the tutorials and the existing guides
  - an API reference generated from the docstrings (`docs/api.md`)
  - a "how to cite" page with BibTeX and reproducibility steps (`docs/cite.md`)
  - a guide to adding a data source or strategy (`docs/extending.md`)
- `kit.sweep` archive windows use only the intervals on disk, so a `fetch_node(..., blocks=...)` fetch no longer reads as the whole day and trips the overlap check. They also take `"blocks": [from, to]`, which lets one day give a training window and a test window. A missing archive now raises an error that names `fetch_node`. `docs/kit.md` lists the fields of a result row. `docs/dataset.md` gives the mirror layout and says which nonzero `report` counts are normal. These fixes come from a fresh agent's run of the four user tasks on the docs alone.
- `python -m hyperghost.cli` runs the `hyperghost` command, for kernels whose script directory is not on PATH. `scripts/make_notebooks.py` writes the notebooks.
- `mkdocs build --strict` runs in CI. Links that leave `docs/` are pointed at GitHub by `scripts/mkdocs_hooks.py`, so a link broken inside the docs still fails the build.

### Microstructure metrics

- `hyperghost.metrics`: `order_lifetimes`, `cancel_to_fill`, `depth_survival`, `queue_fill_curve` and `markouts`, each a tidy Polars frame with a written definition, a hand-computed test and a named limit ([docs/metrics.md](docs/metrics.md)). No wallet-level labels. The metrics' own rebuilt book is tested equal to the replay's, queue order included.
- `events()` gains an `insert_before` column: for an add that paid for post-only priority (node data), the oid it was placed in front of. Without it the queue order of such adds could not be rebuilt from the events.

### A strategy research kit

- `hyperghost.kit`: three documented baselines (`JoinTouch`, `InventorySkew`, `PassiveThenCross`, the last being `policies.compare`'s fallback arm as a Strategy), `decompose(replay, sim)` splitting net PnL into spread, markout, inventory and fees (they add up to `sim.pnl["net"]` exactly; a hand-computed one-fill test), and `sweep(config)`: every variant of a grid on the training windows in parallel processes, the best one chosen on them and reported only on held-out test windows, with `variants_tried`, the config and its SHA-256. A saved config reproduces the same rows. A sweep without test windows, or with one that overlaps a training window, is refused. [docs/kit.md](docs/kit.md).

### Many hours with the memory of one

- `hyperghost.simulate_segments(windows, strategy, ...)` runs one strategy across consecutive verified checkpoint intervals (`segments_from_node_dir`, `segments_from_archive`, `data.node_segments`), carrying the book, the strategy and every hypothetical order, queue position and pending action, so only one interval's events are in memory. The result equals one `simulate` over all the intervals: the same fills (heights included), orders, PnL and risk (tested on the fixture cut in two, and measured on the dataset archives: [benchmarks.md](docs/benchmarks.md#memory-across-hours)). A gap is never crossed: an interval that does not start at the checkpoint the last one ended at, or whose seed differs from the carried book, raises and names the missing blocks. `assumptions["segments"]` lists every interval.
- Rust: `Replay::suspend`/`resume`, `Simulator::suspend`/`resume` and `Runner::suspend`/`resume` hand a finished run on to the next window's events (`ReplayCarry`, `SimCarry`, `RunnerCarry`).

## 0.9.0 (2026-12-23)

### Fixed

- A node window whose size cuts with no fill came mostly from reduce-only orders was refused as "fills are missing". Hyperliquid shrinks a reduce-only order as the position closes. In a 12-minute ETH window (2026-12-16), one account's reduce-only quotes made 137 of 143 such cuts, and the fills were complete. When statuses mark an order reduce-only, its cuts no longer count toward the 5% limit. Cuts on other orders still do. New counter: `resizes_reduce_only` in the node `report`, and in Rust a new public field on `NodeReport`, which breaks struct literals.

### An open 2026 dataset (built, not yet published)

- `hyperghost.data.fetch_node(market, day, dest)` downloads one archive of the hyperghost node dataset and returns the arguments of `NodeReplay`; every file is checked against the SHA-256 and size in the archive's manifest, a good file already on disk is kept (an interrupted fetch resumes), and `blocks=` fetches only the 10,000-block intervals you need. `base_url=` reads a mirror URL or a local directory. Until the dataset is published there is no default address and the error says so. `data.node_segments(paths)` yields the archive one interval at a time.
- `scripts/build_dataset.py` builds the archives from a private recording: one market per archive, addresses replaced by per-archive pseudonyms, `hash`, `cloid`, `builder` and the fills' position fields removed, a leak scan that refuses any address or 64-hex string left, markets on a private exclusion list (`HL_DATASET_EXCLUDE`) refused, and a replay of every interval against its checkpoints before the manifest is written. Byte-identical on rebuild.
- `docs/dataset.md`: what is in it, a datasheet, the privacy note (pseudonyms can be reversed by matching public trades) and what the maintainer must decide before publication. `coverage()` lists the dataset with `published: false`.

## 0.8.0 (2026-12-23)

### The command line in the wheel

- `pip install hyperghost` now installs the `hyperghost` command: `check`, `extract`, `export hftbacktest`, `own-orders`, `live`, `priority-fees` and the execution tools, the same code as `cargo install hyperghost --features tools`, with no Rust needed, on Linux, macOS and Windows. A new CI job builds the wheel, installs it into a clean environment outside the checkout and runs `check`, `extract` and `export` there on each of the three systems (`scripts/check_wheel_cli.py`). `serve` still needs a cargo build with `--features server` and says so.
- Python: `hyperghost.cli.main(argv)` and `hyperghost.cli.run(args)` run the command line in-process and return its exit status. `python -m hyperghost` is unchanged (the Python research commands).
- Rust: the command line moved from the binary into the library as `hyperghost::cli::run`, behind a new default feature `cli` (no extra dependencies). The `hyperghost` binary requires it. Builds with `default-features = false` drop it.
- `hyperghost extract` ends each verified line with the resting order count at the closing checkpoint (`; 11939 orders rest at 1260160000`), which before was only in the manifest.
- Docs, from a fresh agent's run on the wheel alone: one way to find the bundled fixture (`hyperghost.node_fixture_dir()`), `--market` everywhere in place of the old `--coins`, what `latency` counts, and that `export hftbacktest` needs no `--checkpoints` when they sit in the data directory.
- The README now keeps to what a stranger can do in five minutes (under 800 words); the studies, the execution tools and how it works moved to [docs/results.md](docs/results.md).

## 0.7.0 (2026-12-23)

### Breaking

- Rust: `extract::Manifest` gains the public field `short` and `NodeReport` gains `checkpoints_beyond_data`; struct literals must set them (details under Audit fixes).
- Python: node loads given raw statuses files from a restarted node now fail on the repeated blocks; load the directory (`NodeReplay.from_node_dir`) or an extract instead.
- Every live reader stops at a gap, conflicting repeat or malformed line when the stream reaches that height, not when it is first read ahead (Live block stream, below).
- The terminal's `l4` extra is removed.

### Release review (2026-12-23)

- **Fix: node directory loads are about as fast as in 0.6.0 again.** 0.7.0's integrity scan reads the hours after a window to their end, looking for a restart's rewritten copy of a window block, and parsed every line it read: a 1,000-block SOL window from a two-hour, three-coin directory took 25 to 35 s against 0.6.0's 14 s on a loaded 8-core machine (export and extract alike). Lines outside the window are now read for their block number and content hash only, from the node's fixed line prefix (`check::WindowReader`; any other layout is still parsed in full, as is each file's last line). The same window now takes 13 to 15 s, with identical output; the remaining cost is decoding the extra hours, which the scan needs. `check` still validates every line, and every line a window returns is parsed in full by its consumer. One consequence: a malformed interior line outside the window no longer fails a narrow replay.
- **Fix: a cut-off first line in the newest hour no longer fails every directory load.** Choosing hours reads each hour's first block number; just after an hour rolls over the node may have written only part of that line. A plain file's cut-off first line now counts as holding no block.
- **Fix: `fetch_oxford` no longer refuses a good hour whose last new order in the window was a triggered order** (status 9): the check that the book diffs reach the window's end looked up only plain opens.
- Docs: `NodeDir`, `NodeReplay.from_node_dir` and docs/check.md said directory loads scan every hour; since 0.7.0's hour bounding they scan the hours near the window and one on each side. [extract.md](docs/extract.md#limits) states that extract decodes every hour it is given. `from_node_dir` with no `to_block` still needs the data to reach the last checkpoint (Rust's `NodeDir` stops at the last one the data reaches).
- The MCP package accepts the 0.7.x bindings.


### Data without a node

- Added `hyperghost.data`: `coverage()` lists the public data and bundled fixtures, and `fetch_oxford(coin, start, minutes=, dest=)` range-reads a window of the Oxford L4 dataset from Zenodo into the three files `OxfordReplay` takes, published atomically into a per-window directory with a manifest (schema 1) of sources, attribution, changes made and SHA-256s. A repeat fetch of the same window reuses the verified set. Requests outside BTC, ETH and SOL in December 2025, and the 13 hours known to be faulty in the dataset, are refused before any download; `max_bytes` caps a download. `hyperghost.data` loads lazily, so `import hyperghost` does not need `lzma`. See [data](docs/data.md).

### Results carry their evidence

- `Simulation.assumptions` (JSON-safe: source, verification, simulated window, effective options, priority-fee inputs) and `Simulation.caveats` (`{code, text, doc}`, derived by the pure function `hyperghost.caveats.caveats`). Codes are listed in [limits](docs/limits.md). `Simulation` takes an optional `assumptions` argument; simulation outputs are unchanged.
- New caveat `priority_outside_fee_era`: supplying `alo_rates` on data from before priority fees launched (2026-04-13) applies the 2026 fee and queue-jump rule to that data; the caveat says so.
- Corrected the `Simulation` docstring and the PyPI README, which still said Oxford fill rates are an upper bound. The fidelity study withdrew that for resting orders ([corrections](docs/corrections.md)): the unseen queue makes size ahead a lower bound.

### Project files

- Added `SECURITY.md`, `CITATION.cff` and issue templates. `CONTRIBUTING.md` now lists the approved node fixtures and asks for breaking changes under a **Breaking** heading here.

### Audit fixes (PRs 83 to 124)

An independent audit of the PRs merged from 2026-12-18 to 2026-12-21 found the issues below. See [correctness](docs/correctness.md#when-each-fault-is-detected) for when each integrity fault is detected and what may already have been emitted.

- **Fix: `.zst` node files are now read the way `zstd -d` reads them.** Every frame is read: pzstd output and concatenated files used to stop silently after the first frame. Each frame's content checksum is also checked, where previously corrupted `.zst` input could decode silently and still pass checkpoint verification. A checksum mismatch, a damaged or cut-off frame, or bytes after the last frame is an error that names the file and frame. A declared content size that differs from the decoded bytes, a window over zstd's 128 MiB default limit, and an empty or cut first header are errors too, so the reader accepts exactly what `zstd -t` accepts; an error in the first frame now fails at open as an I/O error of kind `InvalidData`, where it used to be a "not zstd" record error. Skippable frames are skipped. Frames written with `zstd --no-check` carry no checksum and are read unchecked. A file cut exactly between two frames (or two gzip members) cannot be told from a clean end. These faults predate this window (M26) but undercut the integrity checks added in PRs 110 and 116.
- **Fix: `extract` without `--to` no longer treats a damaged hour as the end of the data.** A cut-off middle `.gz`, for example, used to drop every later hour while the command still succeeded. Only files that end cleanly can end the archive early, and a block missing while later blocks exist is a gap error, not an end. The shortfall is recorded in the manifest's new `short` field and printed as a warning on stderr. A truncated final compressed hour is now an error, and so is a malformed last line, except an unterminated last line of a plain file that is still being written (in `check` and in every window read).
- **Change: with no end given, node loads (`NodeFiles`, `NodeDir`, `forecast`, `holdout`) ignore checkpoints past the end of the files.** They list those checkpoints in `NodeReport::checkpoints_beyond_data` instead of failing, and `forecast`, `holdout`, `own-orders` and `priority-fees` print them as a warning on stderr. Only files that end cleanly allow this: a gap, a damaged file, or a conflicting copy of a block anywhere up to the last checkpoint is still an error. An explicit end past the data is still an error.
- **Fix: raw `NodeReader::statuses` rejects repeated or rewound blocks in the window**, as diffs and fills already did. This includes identical repeats, so Python node loads given raw statuses files from a restarted node now fail; identical copies are still accepted through the checked directory and window readers.
- **Live:**
  - A finished compressed hour (`.gz` or `.zst`) is decoded to its end, every gzip member and CRC or every zstd frame and checksum, before any of its blocks is used. A damaged hour is an error that names the file, with none of its blocks applied. The check and the read use the same open file. Catch-up therefore decodes each compressed hour twice, and the check blocks `poll`, `run`, `poll_block` and Python `updates(seconds=...)` while it runs (about 150 MB/s decoded on a loaded 8-core machine), so one call can overrun `seconds`. A check failure is `LiveError::Io`.
  - A block whose time is earlier than the latest block time read now stops serving before it reaches the book, as a gap does. Equal times are allowed. Live never serves a block earlier than one it served: after a reseed, blocks stay refused until block time reaches the high mark again and a checkpoint at or after the last refused block reseeds.
  - `place`/`place_order` with a latency that would pass the largest block height returns an error (Python `ValueError`) instead of panicking or wrapping.
- **Rust API changes.** `extract::Manifest` has a new public field `short` (with the new type `extract::Shortfall`), and `NodeReport` has a new field `checkpoints_beyond_data`: code building either as a struct literal must set them (`NodeReport` callers using `..Default::default()` are unaffected). `WindowReader` gains `ran_out()` and `scan_to()`.
- **HftBacktest export:** staged files are synced before they replace their destinations, and the parent directories are synced afterwards.
- **Terminal:**
  - `hl-market export` stages into a hidden sibling directory (`.NAME.partial-*`) and renames it into place after writing `manifest.json`. A failed or interrupted export used to leave readable partial Parquet and block a retry. Now it leaves nothing at the destination and can be retried; the next export of the same name removes stale staging directories. Read exports as `NAME/**/*.parquet`, not by globbing the parent directory. Do not run two exports to the same name at once.
  - A malformed websocket frame, such as `data: null`, a list where an object belongs, or a null `ctx`, now ends the session with a disconnect gap and reconnects. Before, it stopped the recorder with a misleading configuration error or a traceback. Subscription rejections still stop it.
  - `node-live` no longer writes a block stamped earlier than the last published block. It records a gap naming both, and clears the mark when the node reseeds or stops. A block with no block time is written untimed. Execution refuses a decision whose book or row is stamped earlier, to the nanosecond, than any earlier book of that market on the tape, gaps included, so older tapes are covered.
  - The `l4` extra is removed, because no published wheel up to 0.6.0 has `poll_block`. Install `./python` from the same checkout.
- **Matching vectors:** two new bid cases and their ask mirrors. In one, a partial fill of the order ahead moves our queue position. In the other, a print through our price fills us while historical lots still rest ahead. Engines that never advance the queue on fills ahead, or that block prints through the price, used to pass all 21 cases and now fail.
- `holdout --reconstruct` maps first-fill blocks to heights with the replay's own block rule. Output is unchanged on the fixtures.
- **Docs:**
  - Strategy docs (Rust `Strategy`/`Ctx`, Python `simulate`, usage guide) now state the Oxford seed look-ahead. The seed book holds only pre-window orders that later events in the window touch, so the book and queue a strategy sees reflect the future. Use node data for strategy research.
  - python/README states that priority fees are charged only with `alo_rates` and a positive rate.
  - docs/execution-tools.md: release gates now include `--features tools`, and the holdout counting caveats and layout scope are documented.
- **Tests and CI:**
  - CI now runs the example tests (`cargo test --examples`), the bindings crate's Rust tests, and the NumPy-gated HftBacktest assertions (NumPy is installed before pytest).
  - It also checks `tools` rustdoc, checks that the inventory CSVs regenerate byte for byte, tests the terminal on Python 3.10, and runs the Python examples in docs/execution-tools.md.
  - New tests: `review`/`benchmark` without the `tools` feature, an empty-cluster bootstrap compared with a naive resample, and the `compile_fail` doctest's compiling twin.
  - docs.rs builds with `tools`.

### Fill forecasts (PRs 114, 115)

- `hyperghost forecast` backtests next-20-block maker fill probabilities on checkpoint-verified node recordings against queue-only and shuffled controls, with day-clustered intervals ([guide](docs/execution-tools.md#forecast-maker-fills), [protocol](docs/fill-forecast-plan.md)). It reads node directories and `extract` archives with nested checkpoints.
- `forecast` compares a fixed recalibration learned within training and a delayed online adjustment with the raw forecast ([calibration protocol](docs/fill-calibration-plan.md)).

### Strategy risk

- Python `simulate(..., risk=True)` reports peak absolute inventory, block-end drawdown and mark coverage. Default results keep their existing fields.
- Added checked Rust fill accounting and `Simulator::try_alo_priority_fees`. The legacy fee accessor panics on overflow. Python rejects unrepresentable fees or valuations.
- Fixed `strategy::mid` for extreme signed prices and crossed books, following its documented floor rule.

### Viewer clips and order book

- Added read-only `viewer_clip --verify` with first-difference diagnostics. See [usage](docs/usage.md#verify-a-browser-replay-clip).
- Viewer prices and sizes now show every tick and lot. Tape totals and spreads use exact integer arithmetic. Example usage and generation errors now exit 2. Exit 1 indicates a verification mismatch.
- Clip recording now rejects unsafe browser integers and unrepresentable times. Exhaustive matches on `ReplayError` must handle the new `ClipLimit` variant.
- The book rejects aggregate quantity overflow before mutation and orders asks correctly across the full signed price range.

### Queue research

- Added `scripts/queue_value_stream.py` to aggregate M14 twin files one hour at a time and record sample, script and input digests alongside the sums.

### Hftbacktest exports

- File exports now stage all feeds before replacing existing outputs, reject colliding destinations and validate exchange and local times. Negative feed delays and the consumer’s end-of-data timestamp are rejected.
- Staging requires space for the new feeds and a writable parent. Symlinks, directories and read-only targets are refused. New Unix feeds follow the process umask. Replacement preserves ordinary Unix mode bits but can change ownership, group and ACLs. Other hard links retain old contents.
- `export hftbacktest --json --audit` adds observed event and output time ranges, feed latency and verified window counts.

### Research clocks

- `check --clocks` and Python `check(..., clocks=True)` report invalid block times, ties, reversals and maximum steps for adjacent heights in each raw stream.
- Latency, toxicity and study markouts now treat a horizon beyond the nanosecond range as missing follow-up. Previously it could select a past price or panic.
- The holdout example now rejects malformed or overflowing `HLR_FIDELITY_HALF_S` values instead of silently using a default or a wrapped split time.

### Historical fill reconstruction

- `holdout --reconstruct` allocates anonymous aggressor volume to price-time queues and can separately replay submitted limits from replica commands. It reports coverage, first-fill timing and lot errors alongside the unchanged hidden-order holdout.

### Execution validation

- Python `NodeReplay.cost_series` prices batches within verified checkpoint bounds in a single replay. A single `cost` call before the seed height now warns that its liquidity comes from the future.
- `forecast --outcomes` reports first fills and removals over 20 heights for all test orders and by queue position, with counts of placement intervals containing fills.
- Python research diagnostics reject nonfinite inputs and invalid sample counts. Market quality marks invalid reference prices unusable and omits their basis.
- Python `policies.paired(..., contrasts=True)` and the paired CLI report each alternative’s shortfall savings against IOC within each selected window, with descriptive matched summaries.
- Policy accounting now uses the simulator’s accepted size. Near-grid requests could report a false overfill or leave a tiny residual after a complete fill. Equal slices must divide the accepted lot count. Rebuild the Python extension when updating a source checkout.
- Compare order state after each block with `matching --trace` and `--verify-trace`. Use `--seed` for repeatable batches and the Python comparison script to check several seeds.
- Score held-out resting orders against checkpoint-verified recordings with `hyperghost holdout`.
- Report paired day-cluster bootstrap intervals for historical fill volume ratios with `benchmark --uncertainty` and Python `benchmark("uncertainty")`.

### Portable matching checks

- `hyperghost matching` exports eleven bid scenarios by default and fourteen ask and replacement scenarios with `--suite v3`, runs the simulator and checks another engine's JSON results. Schema 3 reports differences by order and field. The [guide](docs/execution-tools.md#12-compare-matching-engines) includes an independent Python comparison. Existing matching behavior and the seven single-order cases are unchanged.

### Replay integrity

- `queue_value_twins --timing` reports actual placement and mark times, shared placements and incomplete horizons. The example rejects invalid dates and recordings ending outside the requested hour.
- Node timestamps now use checked Gregorian calendar conversion. Invalid dates, second 60, malformed separators and nanosecond overflow are rejected.
- Node directory loads check the hours that can hold the requested window plus one hour on each side for conflicting copies, including copies in files that start outside the window. A restart that rewrites a window block more than one hour later is not seen; list every file in `NodeFiles` to check them all. (An earlier unreleased change scanned every hour, which made a narrow load cost grow with retention: 2.8 times slower than 0.6.0 on a two-hour directory.) Directory discovery reports unreadable entries and rejects two populated layouts for one stream. The checker excludes the full observed height span of damaged files and retains the last complete block before a read error.
- Queue-value sampling now waits for the first block at or after the configured start. Rust callers can inspect scheduled and actual sample times with `queue_value::run_with_schedule`. Earlier runs with pre-start blocks may differ at instant zero. Rerunning all 681 study coin-hours with the correction reproduces the published headline (+0.125 bps at 10 s, same interval and p-values); see [queue-value.md](docs/queue-value.md#sampling-timing-and-reproducibility).

- Raw node ingest rejects repeated or rewound fills in the selected blocks. A second line could replace the maker fills and turn a trade into a resize. A repeated seed or older checkpoint no longer counts as verification.
- Window reads and extracts check for conflicting copies through the end of every supplied file, including files that start outside the requested range. Raw readers also check for late repeats. Narrow reads from long streams can take longer.
- Live readers can advance to the next hour when retention unlinks the open file.
- MCP keeps distinct windows accessible even when a filename already uses a generated ID. The server accepts the 0.6.x bindings, so installing it alongside the checkout no longer downgrades them.

### Live block stream (PRs 106, 107)

- Rust: `Live::poll_block()` returns each applied chain block once (`LiveBlock`: height, timestamp, books and that block's events, `executions()`), empty blocks and checkpoint catch-up included. `Live::stream_counts()` gives per-stream received, missing and duplicate heights.
- Python: `Live.poll_block(depth)`, `Live.block_updates(depth, seconds)` (each block's L2, L4 and maker executions, a `reset` flag, `integrity` counts), `stats()["integrity"]`, and `NodeReplay`/`OxfordReplay` `event_chunks(size)` for bounded reads of the joined events.
- **Behavior change for every live reader:** a gap, conflicting repeat or malformed line found while reading ahead now stops the book when the stream reaches that height. Before, it stopped at once, so valid blocks before the fault were never served. `poll`, `run`, `updates` and `serve` all see the new order.

### Market terminal (PRs 101 to 108, experimental)

A separate Python package in `terminal/` (`hl-market`, install from the repository with `pip install ./python ./terminal`): a public WebSocket recorder with Parquet export, a rule scanner with forward returns, a loopback-only browser view (heatmap, footprint, playback), native L4 import from node archives, Oxford hours or a live node, and an observatory for displayed depth, maker markouts and simulated taker sweeps. Guide: [terminal/README.md](terminal/README.md). Its CI job runs on Linux only.

**Still can't do:** certify or repair gaps in the public WebSocket feed; give queue position from public data; model feedback, lot rounding or passive execution in the sweep simulator; rank a market with sparse quotes (a public BTC recording made during development had no usable 100 ms quotes; none is bundled). Native L4 import needs the Python package built from the same checkout until the next release.

## 0.6.0 (2026-12-20)

Twelve experimental execution tools, replay and study safeguards, the fixes from the independent review of 0.5.4, and paid queue priority limited to fresh post-only orders, as on Hyperliquid.

**Breaks the Rust API:** strategy callbacks lose `ctx.sim()` (use `ctx.events()`, `ctx.orders()`, `ctx.open_orders()`), `ReplayError` gains `InvalidSchedule`, and `study::Report` gains `ambiguous_iocs`. The Python API mostly adds, with these behavior changes: `simulate()["mark"]` is now the unrounded midpoint (which moves inventory valuation and gross/net on odd spreads), `Live.place` raises `ValueError` instead of `RuntimeError` and rejects off-grid prices and sizes it used to round, and a modify of a GTC order places a post-only order.

Release audit (2026-12-20): all Rust and Python tests pass. The packaged crate installs on Rust 1.85 with and without `--locked`, in all four feature combinations. Issues 77 to 82 were re-verified as fixed, the 21 seeded bugs are all caught, and every documented tool example reproduces. Two fixes came out of it:

- **Fix: `review` refused a blank `crossed` cell in a CSV export.** A blank cell now counts as an unknown flag, as an absent JSON field does. `TRUE` and `False` are read as the flag.
- **Fix: `policies.compare` reported a priority break-even of about -3e-17 where paying changed no fill.** The break-even is now computed from the shortfall before the placement fee (new field `shortfall_before_placement`), so it is exactly 0 in that case.

### Execution tools (PR 85)

Twelve offline tools for traders, market makers and researchers, documented in [docs/execution-tools.md](docs/execution-tools.md). Added on the maintainer's call outside the milestone order (ROADMAP.md, "Execution tools").

- Command line: `hyperghost cost` (depth walk on a book file or the synthetic `--demo SOL`), `hyperghost review` (execution cost and shortfall from your fills) and `hyperghost benchmark` (offline explorer and inventory check of the published fill-test hours). `review` and `benchmark` need the new cargo feature `tools`, off by default, which carries `csv`, `rust_decimal` and `sha2`; the Python wheel turns it on.
- Python: `hyperghost.cost`, `review`, `benchmark`, and the `research`, `selection`, `policies` and `shadow` modules (depth survival, order timelines, missed-fill audit, feature and label tables, take/post/split comparison, priority and market-quality reports, a virtual-order journal for live mode), plus `python -m hyperghost <tool>`.
- `src/public_data/matching-v1.json`: seven hand-calculated matching cases, checked by the Rust simulator and by an independent Python reader.

**Still can't do:** reproduce a full Oxford hour without the three pinned files; validate the orders that really paid for priority; replay an order that arrived in a block the coin did not touch (live shadow parity withholds a result); trace an order without its exchange ID. The missed-fill markouts on the bundled fixtures change sign with sample size, so no direction of bias is claimed.

- **Fix paid queue priority.** A resting GTC and a modify replacement now use zero own ALO priority for both queue rank and fees. Previously a GTC could jump for free and a replacement could jump and pay. A strategy that pays for priority and reprices with `modify` now loses its paid place and pays nothing for the replacement, as on Hyperliquid; to keep paying, cancel and submit a new post-only order. The published M33 probe submits fresh ALO orders only (`examples/priority_effect.rs`). Its queue results and the historical placement counts are unaffected.

### Replay and study safeguards

- **Rust API migration.** Strategy callbacks now use `ctx.events()` (the applied prefix), `ctx.orders()` and `ctx.open_orders()` in place of `ctx.sim()`. Use `Runner::sim()` outside the callback for the complete replay. A strategy can still read data provided separately by its caller. Oxford seeds remain window-dependent.
- Rust and Python value inventory at the unrounded historical midpoint. The integer helper `strategy::mid` still rounds down. Use `strategy::mid_price` for the mark in quote currency. Python rejects nonfinite fee rates. Previously archived latency results retain their original valuation convention.
- `latency::Quoter::with_inventory_limit(lots)` caps exposure for a quoter starting flat. It clips new orders, skips invalid residuals and waits for cancellation before repricing. This changes the time spent quoting. The original M15 strategy still uses its 3Q threshold by default.
- `study::Report` gains `ambiguous_iocs`, also emitted in new study summaries. Use `priority_rules_with_ioc_policy` to compare `SplitIoc::First` (default), `Last` and `Exclude` on blocks with multiple batches. Add the new field to explicit report literals.
- `ReplayError::InvalidSchedule` reports invalid queue-value sampling settings. Update exhaustive error matches. Replay also rejects impossible Oxford trade dates and avoids overflow in height checks and order scheduling. Impact replay reuses its price-time ordering buffer.

Fixes from the independent review of 0.5.4 (issues 77, 78, 79, 81, 82; README fixes for 80 are on main).

**Still can't do:**
- Everything 0.5.4 lists, still.
- Check the post-only priority rules with the generated spec: it still makes no `insertBefore` add and no block after the fee launch. Targeted tests and eight seeded bugs cover those rules instead.
- Say what Hyperliquid does when a modify's replacement would cross: its docs say the new order is post-only by default, which this follows, but whether the original is canceled or kept is not documented; the simulator cancels it.

- **Fix: `cargo install hyperghost` failed on Rust 1.85** (issue 77). Without `--locked`, cargo picks `notify` 8.2.2 and `notify-types` 2.3.1, which need Rust 1.88 and 1.91. The docs now say `cargo install --locked hyperghost`, and the Rust 1.85 CI job checks the command and every feature (`--lib --bins --all-features --locked`), not only the library.
- **Fix: live mode took orders Hyperliquid rejects** (issue 78). `Live::place_order` now rejects what `Simulator::with_order_rules` rejects: a price or size that is not positive, a non-integer price with more than five significant figures, and an order under $10. Python `Live.place` raises `ValueError` on those and on a price or size with more decimals than the market allows, instead of rounding it.
- **Change: a modify places a post-only order** (issue 82). Hyperliquid's modify, with its default `always_place` off, only places an order that would rest (exchange endpoint docs); the simulator kept the original order's time in force, so a modified GTC could take liquidity. A replacement that would cross is now rejected and the original stays canceled.
- **Fix: Rust `Runner::pnl` left out post-only priority fees** (issue 82), as Python `simulate` did before 0.5.4. Live mode's `arrival_points` flag is renamed for what it does, and an underflow in impact mode's size bookkeeping now saturates.
- **Tests** (issue 79): eight seeded bugs in the post-only priority rules (the 400 ms window, `insertBefore` adds, known rates, takers after the fee launch) run in CI with the spec's thirteen, and each fails a targeted test; two new tests catch the two that passed before (an equal rate jumping a young order, and an add in front of an order ahead of ours).

## 0.5.4 (2026-12-17)

What makers pay for post-only priority, read from the node's `replica_cmds`, and a simulated post-only order that can pay a rate of its own; the held-out fill test rerun on node data; a 4-hour mainnet soak of live mode; and fixes from the release audit.

**Still can't do:**
- Everything 0.5.3 lists, except the multi-hour soak (done, below) and `serve` latency on a real node (measured, below).
- Say how priority rates vary across days: the rates and the 19.5-23.7% paid share are two hours of one evening (2026-12-16 19:00 to 21:00 UTC), three coins.
- Price post-only orders that were rejected, or join the orders a single `modify` places: neither names an oid. Model IOC priority from its rate (only from fills' `priorityGas`, by block).
- Pay a priority fee in live mode, or test fills of orders that pay one (23.3% of maker fill notional in the node test hours).
- Give a clean node-write-to-book latency on mainnet: the node measured ran 74 s behind the tip and fed blocks in bursts.

- **Fix (audit): an `insertBefore` add whose rate was not read counted as unpaid.** With `with_alo_priority`, such an add (blocks the rates don't cover, or an action the reader skips) was put behind a zero-rate hypothetical order, a queue place better than the lower bound without rates. It is now placed as without rates. `priority-fees` reports how many `insertBefore` adds had no order read (`insert_before_unjoined`; the 863,661 figure below counts read ones only).
- **Fix (audit): Python `simulate` left post-only priority fees out of PnL.** `pnl["fees"]` and `pnl["net"]` now include `alo_priority_fees` (also given as `pnl["alo_priority_fees"]`).
- **Fix (audit): live mode could delete a checkpoint file it did not write.** An info-server snapshot replaced any file already named `<height>.l4_snapshot.json` and was then claimed as live's own, so pruning could delete it. A file already there is now kept and never pruned, and the temporary file is per process.
- `priority-fees --help` prints its own section; docs/server.md, README and DESIGN.md D7 wording.
- **What makers pay for post-only priority (`hyperghost priority-fees`, ROADMAP M33).** Reads every post-only order's rate (`{"p": N}`, N/10^8 of resting notional) and oid from the node's `replica_cmds`, joins it to the book diffs and reports the share that paid, rate quantiles and USDC fees by distance from the best price and by hour (`src/priority.rs`, Python `read_replica` and `NodeReplay.priority_fees`). `Simulator::with_alo_priority(own_rate, rates)` (Python `simulate(alo_rate_bps=..., alo_rates=...)`) sorts the 400 ms tail by the rates real orders paid and lets a hypothetical post-only order pay its own; orders gain `priority_jumped` and `priority_passed`, and `alo_priority_fees` is charged whether or not the order fills. On BTC, ETH and SOL for 2026-12-16 19:00 to 21:00 UTC: 19.5-23.7% of resting post-only orders paid, 56-68% at the best price; the BTC p99 rate was 0.077 bp; every one of the 863,661 `insertBefore` placements whose order was read had paid, and more than the order it jumped wherever that was known (how many went unread was not counted in that run; the report now counts it, 0 on the GOLD fixture). A one-lot BTC bid paying p99 had a third less size ahead and was almost never passed (docs/priority-fees.md). `tests/fixtures/node_hip3` gains the xyz:GOLD blocks' `replica_cmds` (order and batch-modify actions on GOLD only). Still can't do: price post-only orders that were rejected (no oid in their response), join single `modify` placements (no oid either), or model IOC priority from its rate (only from fills' `priorityGas`, by block).
- **Held-out fill test on node data** (docs/fidelity-node.md). The Oxford test rerun on two hours of our own node output (BTC, ETH, SOL, 2026-12-16, with order statuses, every window verified against every checkpoint), with paid takers and the 400 ms post-only window on: the simulator recovers 60.5% [54.6, 65.6] of held-out maker fill notional (Oxford: 61.2%), 58.1% with every in-window add taken as paid, and 0 of 4,510,939 untraded orders got a fill (379 twins sat ahead of the real order; none filled). `fidelity::holdout_with` (paid takers, window bound, replay settings), `fidelity::candidates_with` (node data without statuses), `examples/holdout_node.rs`, `scripts/fidelity_node.py`; sums in `study/fidelity-node/`. Still can't do: test orders that pay a priority fee (23.3% of maker fill notional on those hours), or say anything about day-to-day variation (one evening); xyz:GOLD (70 minutes, 224 traded orders) is too thin to judge.

## 0.5.3 (2026-12-17)

Live mode runs against a real node, a websocket server serves its books, and fixes from a cold-start test (a clean install that follows only the docs).

**Still can't do:**
- Everything 0.5.2 lists, still.
- Show that live mode and `serve` hold up for hours: no multi-hour soak test has run yet.
- Say what latency a `serve` client sees: client-side latency is not measured.
- Serve over TLS or with authentication: `serve` is plain websocket, for a trusted network or behind your own proxy.

- **Live mode: hypothetical takers.** `Live::place_order` (Python `place(..., tif=)`) takes post-only, GTC and IOC orders. Each arrives in its block where the offline simulator sorts it (the last batch; post-only after its post-only adds, GTC and IOC after its cancels, or after its takers when one paid a priority fee). GTC and IOC take what crosses from the live book, level by level (`taker_fills`, no impact), a GTC remainder rests and an IOC remainder expires (new `VirtualState::Expired`). Post-only orders now arrive inside their block, after its post-only adds, instead of ahead of the whole block: one more case where live agreed with the simulator only loosely. `VirtualOrder::ahead` is `None` once an order no longer rests. `tests/live_fixture.rs` checks that seven orders of every kind end live exactly as `Simulator` ends them. Still can't do: hypothetical orders that pay a priority fee, or impact mode, live.
- **Websocket server (`hyperghost serve`, feature `server`; ROADMAP M34).** Serves live mode's books to other programs: `l2Book` and `l4Book` (one `Snapshot`, then `Updates` per block, `insertBefore` included) in the request and message format of Hyperliquid's `order_book_server`, without user addresses or order statuses, plus `status` and `orderQueue` channels. Every book message carries `verified` (the last checkpoint matched) and `blocksSinceVerified`. A stop is sent as an `error`, and `l4Book` restarts with a fresh `Snapshot` once a checkpoint matches. A test client rebuilds the fixture's book from the stream alone and ends equal to the verified batch replay. `cargo install hyperghost --features server`; the default build gains no dependency. New library method `Live::events_after`, the events applied since a block. docs/server.md. Still can't do: trades, `nSigFigs` aggregation, hypothetical orders over the socket, TLS, authentication or compression; node-write-to-client latency is not measured on a real node yet.
- **Live mode wakes on the node's writes.** `Live` watches the stream and checkpoint directories (inotify on Linux, via the `notify` crate) instead of sleeping 2 ms between reads; `Live::wait` (Python `wait`) blocks until the node writes, and `run` and `updates` use it. With no notification for 100 ms (`LiveConfig::rescan_every`) it reads anyway; if the watch can't be set up it says so (`watch_error`) and polls every 2 ms as before (`LiveConfig::watch = false` forces that). On a fake node at the recorded pace, node write to book drops from p50 1.14 ms to 0.47 ms (p99 2.32 to 1.77 ms) (`examples/live_latency.rs`). New dependency: `notify` 8.2 (CC0-1.0, MSRV 1.77).
- **`hyperghost live --demo` (issue 67).** Live mode can be tried without a node: `--demo <fixture dir>` (Python `LiveDemo`, Rust `live::demo::Demo`) plays a recorded node fixture into a temporary directory as a node writes it, at the recorded block pace times `--speed`, with `local_time` stamped at write time and the closing checkpoint dropped in when its block lands, and follows it until that checkpoint matches. `hyperghost.node_fixture_dir()` gives the bundled fixture's path. Tests play both node fixtures (SOL, and xyz:GOLD with order statuses) to their closing checkpoints. Still can't do: play anything but a recorded fixture; the demo is not a node.
- **Live mode starts at the tip.** With no usable checkpoint on disk and `--info-server` given, live mode asks the info server for a snapshot before it starts and begins right after its height, and every stream jumps into its hour file by bisection on block numbers instead of reading the hour from its top (the mainnet run spent 210 s catching up 47,587 blocks without it). A file in `--checkpoints` with no height in its name is now reported (`Note::BadCheckpoint`) instead of skipped silently, as node directories already refuse it.
- **Live mode deletes its own info-server snapshots once a later one matched** (about 330 MB each on mainnet, 1.9 GB an hour at the default interval in the 4-hour soak). `--keep-snapshots` / `keep_snapshots=True` / `LiveConfig::prune_snapshots = false` keeps them; files it did not write are never touched.
- **4-hour mainnet soak** (docs/live.md): started from an empty checkpoint directory, seeded 1 s after start, matched all 23 later snapshots across 4 hour rollovers, 0 stops, flat memory (237 MB). Still can't do: give a clean write-to-book latency on mainnet (that node ran 74 s behind the tip and fed blocks in bursts: p50 57.6 ms, p99 2.97 s).

- **Fix: `hyperghost live --info-server` could never seed.** With `includeHeightInOutput` a mainnet node writes its snapshot as `[height, [[coin, [bids, asks]], ...]]`, multi-line, not `{"height", "books"}`; both live mode and `node::read_checkpoint` now read that shape, with orders bare or as `[user, order]` (found on a real node). With no usable checkpoint, live mode now starts at the newest hour file instead of the oldest. A snapshot whose height can't be read is deleted, not left behind, and while waiting for a seed live mode asks at most every 2 minutes (it was every 30 s, about 330 MB a time on a mainnet node).

- **A real HIP-3 market in the tests (M30 done).** `tests/fixtures/node_hip3`: 10,000 blocks of `xyz:GOLD` from our own mainnet node (2026-12-17), with order statuses and the two bounding checkpoints, users pseudonymized. `tests/hip3_fixture.rs` rebuilds the end checkpoint exactly, replays GOLD together with the SOL node fixture with each market's digest equal to its digest alone, and charges a hypothetical order the HIP-3 deployer fee. The whole 70-minute recording (xyz:GOLD and xyz:SP500) matched all six later checkpoints for both coins. Still can't do: replay spot markets, simulate several markets in one `Simulator`, or model margin shared across markets.

- **One spelling for a market in every command** (issue 69). `--market COIN=szDecimals` (repeatable), or `--market COIN` with `--markets <dir>` (saved `meta`/`perpDexs`) or for the built-in BTC, ETH and SOL, now works in `extract`, `own-orders`, `export hftbacktest` and `live`. The older spellings still work: `extract --coins A,B --sz-decimals A=N --info <dir>`, `own-orders --coin C --sz-decimals N`.
- **A checkpoint file with no height in its name is an error** (issue 66). A node directory's checkpoint folder used to skip it without a word, so a snapshot saved as `latest.json` made the replay fail later with a misleading message. Live mode still skips such files.
- **The xyz:GOLD HIP-3 fixture ships in the wheel** (issue 68): `hyperghost.node_fixture_paths("xyz:GOLD")`, with order statuses. The wheel grows by 1.6 MB.
- **Fixes from a cold-start test** (a clean pip and cargo install, following only the docs; issues 65 to 73). `own-orders` and `export hftbacktest` read checkpoints from the data directory when `--checkpoints` is not given, as `check` and `extract` do. A usage error, and `hyperghost <command> --help`, print that command's usage, not all five. A coin without its HIP-3 dex prefix (`GOLD`) names the one meant (`xyz:GOLD`); a size with more decimals than the scale asks whether `szDecimals` is right. `live` prints why it is not serving in words, and says node-write-to-book latency was not measured when the files were written long before they were read (replayed files) instead of printing hours in nanoseconds; times are in ms and µs. `own-orders` text explains its columns and says when no order traded. docs/usage.md gains Install and Making checkpoints. The crate and wheel descriptions and the MCP server's caveats match the current scope (the MCP server still loads Oxford data only). Still can't do: a live demo without a node (issue 67).

## 0.5.2 (2026-12-17)

Fixes the findings of an independent audit of 0.5.1 (issues 57 to 61), including 0.5.1's own queue fix, which made simulated queues more optimistic. Also ships live mode.

**Still can't do:**
- Everything 0.5.1 lists, still.
- Test fill fidelity on node data: the 61% recall is from Oxford data (December 2025, before priority fees). Priority fees, guessed order types and modify pairing are untested by it.
- Count false fills where they could happen: only twins placed ahead of the real order (0.3%) can fill where it did not, and that group was not reported separately.
- See a priority-fee payer that never jumped anything and was never skipped: queue places on 2026 data are a lower bound on the queue ahead (`assume_window_adds_paid` gives the upper one).
- Hypothetical takers or fee-paying orders in live mode, tail compressed files, or serve a live book between a stop and the next checkpoint.
- Trim `source::Loaded::events()` to the verified range: it still returns every event read, including blocks after the last checkpoint (only `extract`'s counts use it; the replay from `verify` ends at the checkpoint).

- **Fix: 0.5.1's priority-window fix made simulated queues more optimistic, not more correct** (issue 57). While a simulated post-only order is in its 400 ms window, every order behind it is younger, so in the window too, and the level's tail is sorted by fee rate. A fee-paying add that skips an order behind the simulated one does so because that order paid at least as much. 0.5.1 kept such adds behind the simulated order; 0.5.0 moved the add ahead but left what it skipped behind. Now the add and every order it skipped go ahead. On the node fixture's 3,755 one-lot test orders this leaves 0 anomalies, fills 1 order fewer than 0.5.1, and adds 0.5% to their total wait to fill.
- **Fix: blocks after the last checkpoint came back as verified** (issue 58). `node::verified_replay`, and everything built on it (`load_node` and `NodeReplay` without `to_block`, `NodeFiles` with a window past the last checkpoint, `book_at`, `simulate`, `own_orders`, `save_l4`, `l2_at`), checked the book up to the last checkpoint in the data and then replayed the rest unchecked. The replay now ends at the last checkpoint compared. `NodeReport` gains `verified_to` and `blocks_unchecked` (also in Python's `report`).
- **Fix: the node reader labeled the remove half of a modify as a cancel** (issue 60). A cancel or unexplained remove followed directly by an add from the same user on the same side is now taken as the first half of a modify and takes the add's class, as the exchange runs a modify as one action sorted by its new order. On the public fixture that relabels 31,323 removes (`NodeReport::modify_halves`) and cuts blocks split into several batches from 5,298 to 2,138 of 8,259; a hypothetical action still joins the last batch. The `node` module doc no longer says an add with no status is taken as GTC: it is taken as post-only, as since 0.5.0.
- **Claims fixed** (issue 59). docs/fidelity.md: the 61% recall is from Oxford data (December 2025, before priority fees); there is no held-out test on node data yet; "0 of 2.38 M false fills" is a consistency check, since a twin at or behind the real order's place can fill only through a simulator bug, and only the 0.3% of twins placed ahead could test invented fills (not reported separately; needs a rerun). docs/own-orders.md says the same of its `k = 1` false fills.
- **Doc and CLI drift** (issue 61). `own-orders` and `export hftbacktest` accept a flat directory (the bundled fixture, a vendor's copy) as `check` and `extract` do; own-orders.md shows the command behind its fixture numbers, which match again after the issue 57 fix. Python's `fills` gains `height`, the chain height (`block` counts only blocks that touch the coin). cross-validation.md: oxarchive's level order is its order map's iteration order, not a hash set's.
- `Simulator::assume_window_adds_paid` and `Queue::assume_window_adds_paid`: the pessimistic bound, where every add in the window goes ahead. A payer that found nothing to jump in the real queue shows no `insertBefore` until a later add skips it, so the default is a lower bound on what goes ahead. On the same test orders the bound fills 4 fewer orders (3,509 of 3,755) and adds 1.3% more to total wait; the audit counted at least 2,960 such unseen payers among the fixture's adds, next to 16,451 visible ones.
- **Live mode (`hyperghost live`, `hyperghost.Live`, `live::Live`; ROADMAP M31).** Follows a running node's by-block files as they are written (partial lines, hour rollover, restart rewinds) and keeps a verified L4 book per market: seeded from a checkpoint, compared with every checkpoint that appears (or that it asks the info server for with `--info-server`), and not served after a gap, a conflicting rewrite, a book error, a mismatch or 30,000 blocks with no checkpoint, until a later checkpoint seeds it again. Blocks since the last matched checkpoint are reported as such, not as verified. L2/L4 reads, queue place of your own orders by oid or cloid, and hypothetical resting orders tracked with the simulator's queue model. Prints node-write-to-book latency and per-block cost. docs/live.md. Still can't do: hypothetical takers or fee-paying orders live, tail compressed files, or serve a book between a stop and the next checkpoint.
- **`extract` and `check` follow symlinked files**, and `extract --checkpoints` with files named on the command line takes every file whose name carries a height as a checkpoint (both found on a real recording). docs/benchmarks.md gains extract's size and speed on 50,000 recorded blocks.

## 0.5.1 (2026-12-17)

Fixes a queue-position bug in 0.5.0 and adds three command-line tools for node operators.

**Still can't do:**
- Everything 0.5.0 lists, still.
- Replay your own taker orders or orders that paid a priority fee against your fills, fit latency without your send times, or match send times by `cloid` (`own-orders`).
- Tell hftbacktest where a priority add goes in its queue: its L3 feed appends every add to the back, so a backtest order resting behind a jumped order fills slightly early (docs/hftbacktest.md).
- Extract across a gap in the node's files: a missing block inside the range stops `extract`.

- **Fix: priority adds jumped simulated orders they could not have jumped.** In 0.5.0, for 400 ms after a simulated post-only order rested, every fee-paying add at its price went ahead of it. An add that went in behind an older order resting behind the simulated one did not jump that order, so that order was outside the 400 ms window, and so was the simulated one. Such adds now stay behind it. On the node fixture this removes all 10 blocks where size traded behind a simulated order that still had size ahead (`anomalies`), and 5 of 3,755 test orders now fill at the same time as in hftbacktest (docs/hftbacktest.md).
- **`hyperghost extract` (ROADMAP M28): keep only what you replay** (`hyperghost.extract` in Python). Reads node output once and writes the coins and blocks you name, between two checkpoints, into a versioned directory archive: the node's own lines with other coins' events removed (kept events byte for byte, empty blocks kept), gzip, one file per stream per checkpoint interval, checkpoints cut to your coins, and a manifest written last. Gaps and conflicting repeated blocks inside the range stop it. It then replays every coin through every checkpoint and records the result. `extract::Archive` is a `Source`; `NodeReplay.from_archive` and `segments_from_archive` open it; `hyperghost check` reads it. A reader refuses a format version it does not know. On the fixture the archive's lines are identical to the input and load to the same events, counts and checkpoints (tests/extract_fixture.rs). Docs: docs/extract.md.
- **Replay your own orders (`hyperghost own-orders`, `NodeReplay.own_orders`, `own` module; ROADMAP M29).** Pick your orders by address from the book diffs, by a `historicalOrders` or `userFills` export, or by oid. Each order that rested is replayed as a twin with the real order hidden (`Simulator::submit_replacing`) at latency k = 1 to 6 blocks, and its fills are compared with the real ones: recall, false fills, size error, first-fill block, best k, and what the order would have filled at its exact queue place. With your send times (`--sent`, `oid,sent_ns[,cancel_sent_ns]`), your real lag is measured per order and k is a fit; without them, k = 1 is the real timing and the sweep checks for bias. The text and default JSON carry no oid or address. On the public fixture, one pseudonymized trader's 702 orders: recall 46% with 0 false fills at k = 1, and the twins match the exact-place fills (196.75 of 291.89 traded), so the gap is flow history shows only because the order was there. docs/own-orders.md. `Replay::config` is new. Still can't do: compare taker orders or orders that paid a priority fee, fit latency without send times, match send times by `cloid`, or span more than one window.
- **`hyperghost export hftbacktest` (ROADMAP M32).** Writes hftbacktest's L3 (market-by-order) `.npy` feed from a node data directory, one file per market (`--market SOL=2 --market xyz:GOLD=4`), or from an Oxford hour (`--oxford`). Node ranges are read one checkpoint interval at a time, each verified against the node's checkpoint before it is written; nothing unverified is exported. Python: `hyperghost.export_hftbacktest(...)` and `save_hftbacktest(path)` on any replay. Library: `hftbacktest::export`, `Converter` (piecewise), `NpyWriter` (streaming), `export_files`. The report counts what the format cannot carry: adds placed in front of resting orders (`insertBefore`), which hftbacktest appends to the back of their level (fixture: 16,451 adds that jumped 55,385 orders). In the hftbacktest crate, the node fixture rebuilds the checkpoint's 11,939 orders exactly, and every fill difference against hyperghost's simulator has a named, checked reason (docs/hftbacktest.md). Still can't do: express `insertBefore` in the feed, export order types, or write hftbacktest snapshot files.

## 0.5.0 (2026-12-17)

Reads your own node's output (ROADMAP M26). **Breaking:** `Simulator::new` is removed (use `Simulator::verified`, or `Simulator::unverified` on purpose; #39); `replay::ReplayConfig` gains `check_heights`, so code that builds one with a struct literal needs it or `..ReplayConfig::default()`. On Oxford data every result is unchanged.

**Still can't do:**
- Follow a live node: files are read after they are written.
- Replay spot markets: perps only, main dex and HIP-3.
- Simulate over a range longer than one window in bounded memory: a simulation holds its window's events for one coin. Rebuilding and checking a long range can go one checkpoint interval at a time (`segments_from_node_dir`).
- Order a hypothetical taker among the takers of a block where one paid a priority fee: it goes after all of them (a bound); in other blocks it goes ahead of them, as before the fees, since arrival order is not in the data. A fee-paying add that jumped nobody carries no `insertBefore`, so it is not seen to pass a hypothetical order: queue places on 2026 data are slightly optimistic.
- Know an order's type without the order-status files: such adds are taken as post-only (`adds_tif_guessed`), right for most resting orders; a GTC order taken as post-only that rests across a simulated order's price is not counted as filling it.
- Count latency in milliseconds or chain blocks: it counts the blocks that touch the coin.
- Read `.lz4` files.
- Check checkpoint files' contents in `hyperghost check`: their heights come from file names. `WindowReader` is Rust-only.
- On Oxford data, count resting orders the data never touches: fill rates there stay an upper bound.

- **`hyperghost check` (ROADMAP M27), the first command-line tool** (`cargo install hyperghost`; `hyperghost.check(path)` in Python). Scans by-block node files and checkpoints for missing blocks, rewinds, repeated and conflicting blocks, cut-off and malformed lines, and blocks one stream has and another lacks; lists the replayable windows (in every stream, no conflict, from right after one checkpoint to a later one, so the replay is verified) with block ranges and times. `--json` for scripts; exit 0 clean, 1 problems, 2 errors. A repeated block is usable only if every copy has the same `block_time` and `events`; differing copies are never merged. `check::WindowReader` feeds a listed window to `NodeReader` from files with rewinds or gaps outside it. Docs: docs/check.md.
- **Node files (`node` module, `hyperghost.NodeReplay`).** Reads `--batch-by-block` raw book diffs, fills and optionally order statuses (plain, `.gz` or `.zst`, one file or a list of hourly files), seeded from an `hl-node compute-l4-snapshots` checkpoint, an info-server `l4Snapshots` file or a flat `.parquet` snapshot table. Every later checkpoint inside the window must equal the replayed book exactly, queue order included, or loading fails. `insertBefore` places priority adds in the queue.
- **Public 2026 fixture.** 10,000 blocks of SOL from our own node (2026-12-16), addresses replaced by pseudonyms (pseudonymized, not anonymized: matching fills to the public trade feed can link them back), with the two checkpoints that bound it; shipped in the wheel (`hyperghost.node_fixture_paths()`). CI reconciles it, checks the queue model on it (0 mismatches) and runs the README example on it.
- **Priority fees for hypothetical orders**, which pay none (DESIGN.md D7). From 2026-04-13, GTC and IOC orders run after the historical takers of a block where a taker paid a fee (`priorityGas` in the fills; `Simulator::with_paid_takers`); for 400 ms after a hypothetical order rests, any add at its level carrying `insertBefore` goes ahead of it.
- **Verified means verified (issues 49 to 52, from an audit).** The fills must have a line for every block of the diffs, so lost fills fail loudly instead of reading as resizes; `node::verified_replay` refuses a window in which no checkpoint after the seed was compared, or no block was read; adds of unknown type default to post-only, which was right for 93% of guessed adds still resting at the fixture's end, and never invents a fill.
- **Vendor archives of node output.** Hydromancer's `node_*_by_block` files are node output and read as they are; its `l4_snapshots` parquet files are accepted as checkpoints. No vendor data is in the repository.
- **One way to load data (`source` module).** `NodeDir` finds a node's hourly `node_*_by_block` files and checkpoints for a block range by itself; `NodeFiles` takes paths; `OxfordFiles` wraps the Oxford reader. `NodeReader::many` reads several coins in one pass over the files. Loading refuses fills that miss trades or show resizes on more than 5% of updates (`node::MAX_RESIZE_SHARE`), since those mean lost fills.
- **Long ranges one checkpoint interval at a time** (`NodeDir::segments`, `NodeReplay.segments_from_node_dir`): memory stays at 10,000 blocks whatever the range, and node directories with blocks a restarted node wrote twice load (`check::WindowReader`).
- **The book at any block or time (`snapshot` module; `book_at`, `l2_at`, `save_l4` in Python).** Every resting order with its queue place and size ahead, an L2 view, or an L4 file in the node's own checkpoint layout that seeds a later replay. Inside a verified window the rebuilt book is the one the checkpoints vouched for; the tests check it equals the node's checkpoint at its block.
- **Side by side with oxarchive 1.20.0 on node data** (`xval`, docs/cross-validation.md). On the public node fixture both rebuild the node's checkpoint order for order and level for level. oxarchive's reconstructor keeps each level as a hash set, so it does not represent queue order inside a level (a scope difference, not a bug: a FIFO on the same input matches all but 2 of 1,418 levels, `insertBefore` the rest); hyperghost matches all 1,418 and checks itself against the checkpoints. Apply only: 63 ms against 929-1,221 ms.
- **Docs start from "I run a node":** README, docs/usage.md and the PyPI page; Oxford moves to its own section.

- **Several markets and HIP-3 in one replay (M30, part).** `market::Markets` reads saved `perpDexs` and `meta` responses (`scripts/fetch_markets.sh`): size decimals, HIP-3 `dex:COIN` names and asset ids, growth mode, deployer fee scale. A coin not in them is refused. `multi::MultiReplay` steps one verified replay per market in block order, so the same oid in two coins never collides; allocation-free. `Market::fees` applies Hyperliquid's documented HIP-3 deployer-fee rule; `Pnl::of_fills_on` reports the deployer's share in the new field `Pnl::deployer_fees` (**breaking** for code that builds `Pnl` with a struct literal). docs/multi-market.md. Still can't do: simulate several markets in one `Simulator`, model shared margin or liquidations, or test on a real HIP-3 recording.
- **MCP server and Claude Code plugin (B17, issue 34).** `mcp/` is a separate Python package, `hyperghost-mcp`, with four read-only tools on the bindings: `load_window` (reconciles or refuses), `book`, `simulate_order` and `queue_position`. Tool descriptions and results state the model's limits. `plugin/` and `.claude-plugin/marketplace.json` install it in Claude Code with two skills. The crate and the `hyperghost` wheel are unchanged. Still can't do: install the server from PyPI (it installs from this repository with `uvx`), or use it on any data but Oxford L4 (BTC, ETH, SOL, December 2025).

## 0.4.1 (2026-12-17)

Usability fixes from the 2026-12-17 review (issues 36 to 39; ROADMAP M24). No result changes.

**Still can't do:**
- Replay any data after December 2025, or any market other than Oxford's BTC, ETH and SOL.
- Model Hyperliquid's 2026 priority fees: ALO orders inserted ahead (`insertBefore`) and fee-sorted IOCs. Queue positions on 2026 data would be wrong.
- Read node output, vendor data or a live feed.
- Load less than a whole file: a BTC hour still needs about 2 GB.
- Count resting orders the data never touches: queues are longer than shown, so fill rates are an upper bound.

- **`pip install hyperghost` alone runs the quick start.** The wheel ships the three-minute BTC fixture with its CC BY 4.0 attribution; `hyperghost.fixture_paths()` returns its three paths (#36).
- **PyPI page.** It said the simulator was Rust-only; it now documents `Strategy`, `Context`, `simulate`, `fills`, `orders` and `pnl` and states the fill-rate caveat. CI fails if a Python name used in docs/usage.md is missing from it (#37).
- **README first screen.** The headline question now has a runnable answer with its real output, the invisible-queue caveat and the data scope beside it. A CI job builds the wheel, installs it in a clean environment outside the checkout and runs the README, usage and PyPI examples word for word; the README output must match exactly (#38).
- **Simulator on reconciled data only, by default (Rust).** `Simulator::verified` takes a `reconcile::Reconciled`, which only `reconcile::verified_replay` can make. `Simulator::unverified` names the unchecked path for hand-built events. `Simulator::new` still works but is deprecated and will be removed in 0.5.0 (#39). Not breaking.

## 0.4.0 (2026-12-16)

Corrections from an outside audit and from the audit of 0.3.0. The cancel-first headline changes: see the dated addenda in docs/cancel-first.md and docs/priority-rules.md. **Breaking:** `study::Arm` and `study::SpanArm` have a new public field, `by_source`, so code that builds them with struct literals must add it; `study_sums` output gains `by_source` per arm and minute.

- **Cancel-first study: joint arm fixed.** A canceled quote that lost a claim to a better-priced one had its size used up anyway and missed later trades. Each twin now keeps its own queue per joint arm, and each event's flow is shared among them in price then queue order. Fixture: joint arm 20.40 -> 21.75 BTC, with unfilled IOCs 26.72 -> 27.39 BTC. Found by an outside audit. Rerun on all 681 coin-hours from the raw data (dated addendum in docs/cancel-first.md): the share rises from 9.35% to 11.26% of maker notional, of which 10.34% is displaced from other makers and at most 0.92% added; the 1 s markout gap widens from -0.38 to -0.49 bps. New sums `study/m9/m9_sums_040.tar.gz`, results `docs/m9-results-0.4.0.json`; `m9_reproduce.sh sums` now checks these, `sums-0.3.0` the old ones. The M16 cancel arm, rerun the same way, matches at n = 1; at n = 4 and 8 it falls (n = 8: 101.5% -> 56.3%), because 0.3.0 also paid owed size outside the shared flow and so double-counted lots in merged windows (docs/priority-rules.md addendum). The post-only arm is unchanged.
- **Order rules.** `Simulator::with_order_rules(scale)` rejects a fractional price with more than 5 significant figures, a zero size and an order worth under $10, as Hyperliquid does (`Scale::check_order`). Always on in the Python bindings.
- **Study fills by source.** `Arm::by_source` and `SpanArm::by_source` split every hypothetical fill into prints moved from other makers (no added volume), takers that rested in the data, and unfilled IOCs (`study::Source`); `study_sums` writes the split per minute, `m9_pooled.py` reports displaced and added shares with intervals, and `cancel_first` prints it. Fixture: 21.75 BTC displaced, 5.64 BTC added at most, of 27.39. Found by an outside audit.
- **No p-value where none is defined.** The pooled scripts gave an arm with no variation a NaN estimate and p = 1/(B+1); they now report the value with null interval and p and a `status` reason, Holm refuses a missing p, and every results JSON is written strict (`allow_nan=False`, checked in CI by `scripts/check_strict_json.py`). Found by an outside audit.
- **README cut to 800 words.** Correctness detail moved to docs/correctness.md and usage to docs/usage.md. Doc fixes from the 0.3.0 audit: the queue check's exclusions per coin, Dec 1 shares compared within one arm, queue value as front versus joining at the back, merged-block figures called mechanical rather than lower bounds, per-block latency not compared across coins, Holm's scope stated.
- **Issue 30, two-hour bound.** Node-action labels on the two Dec 1 BTC hours move the post-only share by at most 0.49 points (18.87% -> 19.36%) and leave its 1 s markout in place; the paid 10-hour sample is deferred and the README's post-only row stays provisional (DESIGN.md D3).
- **Study reruns can't mix code versions.** The five `scripts/*_run.sh` runners skipped hours already in the output directory whatever code wrote them. They now write `run_manifest.txt` (git commit and tree, binary and mirror SHA-256) and refuse to resume a directory that lacks it or differs, and refuse a dirty work tree unless `HLR_ALLOW_DIRTY=1`. Found by an outside audit.

## 0.3.0 (2026-12-15)

Breaking: `sim::SimConfig` gains `impact` (code that builds one with a struct literal needs it, or `..SimConfig::default()`); `sim::SimOrder` gains `replaces` and `sim::Status` gains `NotModified`, so code that builds a `SimOrder` or matches every `Status` needs the new field or arm. `study::Report` gains `post_only` and `study::Span` gains `post_only`, so code that builds either with a struct literal needs the new field.

- **Strategy runner.** `strategy::Strategy` (called before the first block and after every block, acting through `Ctx`: submit, cancel, modify) and `strategy::Runner`. A strategy that never acts reproduces the golden digest; a strategy's fills equal the same calls made by hand; the hot path stays allocation-free with a no-op strategy.
- **Fees and PnL.** `strategy::Fees` (maker and taker rates as fractions of notional, negative maker rate for a rebate) and `strategy::Pnl` (cash, inventory at the mid, fees, gross and net). `study::Markout` gains `net_pnl` and `net_bps`.
- **Modify for hypothetical orders.** `Simulator::modify` cancels an order and places a replacement as one action, sorted by the replacement (DESIGN.md S2) and queued at the back of its level, as an observed modify is. `Simulator::orders` and `Simulator::open_orders` list the orders.
- **Python strategies.** `OxfordReplay.simulate(strategy, latency, cancel_timing, maker_fee, taker_fee)` runs a `hyperghost.Strategy` subclass through the same runner and returns fills and orders as Polars frames and the PnL gross and net.
- **Queue-value twins (M14).** `queue_value::run` places a one-lot twin in front of every order at the best bid and ask at fixed instants, plus one at the back, holds them through the queue model and records fill times and mids; `examples/queue_value_twins` and `scripts/queue_value.py` run the plan in `docs/queue-value-plan.md`.
- **In-block residual explained (M19).** `examples/split_blocks` writes the blocks that are not one sorted run; `scripts/m19_explain.py` matches their events to Hyperliquid's ordered node actions. On BTC 2025-12-01 00:00 and 01:00 UTC, 592 of 599 such blocks are one run once each action is sorted by what it was: the second runs come from the class the join gives modifies' cancels and post-only orders sent with takers. 7 blocks stay listed as unexplained (DESIGN.md S9, D3). Counts in `docs/m19-split-blocks.json`; no node file is committed.
- **Toxicity result (M17).** `docs/toxicity.md`: maker fills against TWAP slices mark better than against other takers at every coin and horizon (pooled +0.44 vs -0.53 bps at 10 s), significant after Holm in 5 of 9 tests; taker execution size and the number of prices crossed show no detectable difference after Holm. Sums in `study/m17/m17_sums.tar.gz`.
- **Priority-rule result (M16).** `docs/priority-rules.md`: post-only first hands orders placed post-only earlier in the same batch 10.54% [9.33, 11.76] of traded size (pooled), at a markout +0.55 bps [+0.39, +0.71] better than all maker fills at 1 s, significant for every coin at 1 s after Holm. Merging blocks n at a time grows the cancel arm faster than the window (10.9 times at n = 8) and the post-only arm slower (2.8 times). At n = 1 it reproduces the cancel-first numbers exactly. `scripts/priority_rules.py` now pools shares by notional, as M9 does. Sums in `study/m16/m16_sums.tar.gz`.
- **Latency result (M15).** `docs/latency.md`: each extra block of latency worsens a fixed post-only quoter's 1 s fill markout, pooled -0.077 bps [-0.087, -0.068] at one block and -0.300 [-0.332, -0.268] at five, significant for every coin and k after Holm; the quoter loses money at every latency. After a sweep, a maker action at the swept prices comes in the next block in 18% of cases against 46% at an ordinary touch, median 3 blocks. Sums in `study/m15/m15_sums.tar.gz`.
- **Queue-value result (M14).** `docs/queue-value.md`: over the 681 coin-hours of the cancel-first study, holding the front place at the best price is worth +0.125 bps [+0.094, +0.156] more than joining the back at 10 s, pooled (+0.009 at 1 s, +0.284 at 60 s), significant for every coin and horizon after Holm. Every place loses to the mid before fees; the front loses less. Sums in `study/m14/sums.json`.
- **Latency in blocks (M15).** `latency::reaction_delays` measures the blocks from each sweep to the first owner action at the swept prices, against a placebo; `latency::Quoter` is a fixed inventory-limited quoter for the runner. `examples/latency_sums` and `scripts/latency.py` run the plan in `docs/latency-plan.md`.
- **Priority-rule arms (M16).** `study::priority_rules` adds the post-only arm (`Report::post_only`: fills of orders placed post-only in the same batch, which takers before post-only placements would not give them) and a window of n blocks treated as one batch. A window of 1 is the cancel-first study unchanged. `examples/priority_sums` and `scripts/priority_rules.py` run the plan in `docs/priority-rules-plan.md`.
- **Market-impact mode (M18).** `SimConfig::impact` (Python: `simulate(..., impact=True)`), off by default, where nothing changes. With it on, hypothetical takers take size from the orders they hit for every later event, historical fills trade only what is left, and each lot of historical flow fills at most one hypothetical order, in price-time priority. First order only (DESIGN.md section 7). The executable spec and its reference matcher cover both modes.
- **Maker fill toxicity by taker type (M17).** `toxicity::run` tags every maker fill by the execution that took it (all trades of one taker oid in one block): TWAP slice or not, traded notional in USD buckets, and distinct prices crossed, from trade fields only, and sums its markouts by side per bucket. `examples/toxicity_sums` and `scripts/toxicity.py` run the plan in `docs/toxicity-plan.md`.
- **Executable spec (M13).** `tests/spec/reference.rs` is a plain reference matcher written from DESIGN.md section 7, not from the engine. `tests/spec.rs` runs random block sequences with random hypothetical orders, cancels and modifies through both and requires them to agree on the book, every order, every fill, every queue position and the anomaly count after every block. `scripts/spec_mutants.sh` (a CI job) seeds thirteen bugs into `src/sim.rs`, five of them in impact mode, and checks that the spec fails on each.
- **Fixed: a second cancel of the same order was dropped.** When a cancel ran, an equal cancel still waiting for a later block was removed with it, so a strategy that canceled again after a missed cancel left its order resting. Found by the spec.
- **Fixed: `Simulator::queue_position` of an order that left.** It returned the queue as it was when the order was filled or canceled; it now returns `None` for any order that is not resting. Found by the spec.
- **Fixed: a failed replay now ends.** After `Replay::step` or `Simulator::step` returns an error, every later call returns `None`. Before, each call returned an error again, so a loop that ignored errors never ended (issue 12).
- **Faster ingest.** From compressed files to verified events, an hour of BTC takes 7.0 s instead of 13.4 s, and the fixture 0.15 s instead of 0.25 s (docs/benchmarks.md). The join and reconciliation share one index of order statuses by oid instead of eight separate maps, with one lookup per event, and use FxHash; the join gives each event its class as it dates it; book diff lines in Oxford's own layout are read without serde, and any other line still goes through serde. Every output is bit-identical to before on the fixture and on the hour. The replay itself is unchanged.
- **CI.** Windows joins Ubuntu and macOS in the Rust job, which covers the Windows wheel's code on every push. A new job checks that both libraries build on Rust 1.85, the declared `rust-version`. CONTRIBUTING.md documents the gitleaks pre-commit hook.

## 0.2.0 (2026-12-14)

Breaking: `study::Span`, `reconcile::Report` and `oxford::join::SeedOrder` gain fields, so code that builds one with a struct literal needs the new fields. Nothing is removed or renamed.

- **Replay viewer.** `clip::Clip` and `examples/viewer_clip` record a replay as a compact clip for the browser viewer in `viewer/`; `Replay::position` gives the index of the next event. A test checks every level of the clip against the engine after every block.
- **ETH and SOL.** `Scale::for_coin` knows ETH (4 size decimals) and SOL (2), checked on 227 hours of each.
- **Block unit checked against node data.** Every BTC, ETH and SOL trade of the two 2025-12-01 hours joins to exactly one block of Hyperliquid's public node fills, with the same time (`scripts/check_node_blocks.py`, DESIGN.md S8). No node data is shipped.
- **Cross-check against oxarchive.** `xval/`, a separate crate, replays the fixture through oxarchive's reconstructor and compares the books after every block: 1,776 of 1,776 agree (`docs/cross-validation.md`).
- **Cancel-first study: unfilled IOC takers.** `study::cancels_before_takers_with_iocs` and `study::unfilled_iocs` add an arm, `Report::joint_ioc`: the joint arm plus the fills that IOC orders which traded nothing would have had against the twins. `Span` gains `joint_ioc`, `share_ioc` and `gap_ioc_bps` (a breaking change for code that builds a `Span` by hand). Every other arm is unchanged. On the 2025-12-01 00:00 hour the arm adds 206 BTC to the joint arm's 1,296.
- **Fixed: queue order of seeded orders.** Orders resting before the data are queued by oid, which is the order they were placed in. 0.1.2 sorted them by `ts - timestampDiff` in nanoseconds, which is only good to the millisecond, and counted a seed with no status in the data as created at time 0, putting it at the front of its level. Either way the time-priority check could fail. The fixture's results and those of the 2025-12-01 00:00 and 01:00 hours are unchanged.
- **Reconciliation: triggered orders.** A trigger order's add is checked against the price of its first status after the trigger, which is where it rests; without one, a stop or take-profit market order may rest up to 10% through its trigger price, Hyperliquid's slippage tolerance for them. A status price of all ones (too large for the record) is not compared. `Report` gains `adds_triggered_repriced` and `adds_px_unrepresentable`. A seed that had triggered before the data queues by the time it triggered.
- **Reconciliation: first block.** A seed may have its `open` status in the window's first block, where Oxford's status and diff files can split one block between two orders (`Report::seeds_opened_in_first_block`).
- **Extractor: window edge.** `scripts/extract_oxford_fixture.py` ended the diffs at the first `new` past the window and could keep a `remove` or fill from just after it. It now stops at the first `new` or `remove` with no status inside the window, and moves the cut back to an `update` that matches no resting trade in the window, but one just after it, when nothing dated inside the window follows. It refuses an extract that stops more than 10 s before the cutoff and records why it stopped in the manifest. Existing extracts are byte-identical. It also keeps an hour's trades from before its first status, where an hour opens with a block that has a TWAP fill and no status (SOL, 2025-12-11 01:00).
- **Parser robustness tests.** `tests/oxford_parsers_prop.rs` feeds every Oxford parser (book diffs, trades, order statuses, gzip) arbitrary bytes, records with fields of the wrong JSON type, and arbitrary strings where numbers and times go: each returns an error, never a panic. No parser change was needed.
- **Cancel-first study at scale (M9).** `docs/cancel-first.md` now reports BTC, ETH and SOL over every hour of 10 hash-drawn days of December 2025, analysed as pre-registered in `docs/m9-analysis-plan.md`: 681 coin-hours, 0 queue-model mismatches. Takers before cancels would add 9.35% [8.42, 10.29] to traded notional, and those fills mark 0.38 bps [0.31, 0.46] below the maker fills that happened at 1 s. This replaces the two-hour headline (13.40%, 13.75%), which is kept as seen data. 39 coin-hours are excluded for faults in Oxford's files, each named in `docs/m9-hours.tsv`. The per-hour sums are committed (`study/m9/m9_sums.tar.gz`, `docs/m9-results.json`), and `scripts/m9_reproduce.sh` rebuilds the numbers from them or from Zenodo.
- **M9 tooling.** `examples/study_sums` writes an hour's per-minute sums as JSON; `scripts/mirror_oxford.py` copies the chosen days' Oxford members over many connections; `scripts/m9_coverage_sim.py` checks interval coverage (`docs/m9-coverage.json`).
- **Licensing of the Oxford data.** The crates.io package and the PyPI sdist no longer ship `tests/fixtures/oxford/` (0.1.1 and 0.1.2 carried it, with its CC BY 4.0 notice, under a package license of MIT OR Apache-2.0). The README now says the data is CC BY 4.0, not MIT or Apache, and that the fixture's numeric user ids are not anonymous. The viewer links the license and lists the changes made to the data.

## 0.1.2 (2026-12-13)

This release answers an audit of 0.1.1 that found seven problems (issues #6 to #12): two blockers and four majors are fixed, and the minor one is fixed in part, with the rest left open on its issue.

**It breaks the 0.1.1 API, in a patch release, on purpose.** 0.1.1 stamped part of the fills with the previous block's time and stepped by a unit that does not exist on the exchange. Keeping its signatures would have kept those errors, so the trade file is now a required input and the replay steps by block. Do not use 0.1.1.

### Withdrawn from 0.1.1

- **The study headline** ("the rule screens out fills about 1.2 bps worse than average", "roughly $14 k per hour"). It came from one hour, had no interval, and called takers before cancels "without the rule". On two hours, with intervals, what holds is the volume share: 13.40% [11.5%, 15.3%] and 13.75% [9.6%, 17.9%] of the traded size. The markout gap is negative in both hours but its interval excludes zero only in the second (#9, `docs/cancel-first.md`).
- **The benchmark numbers**, which were measured on the three-minute fixture only. On a full hour the audit measured 0.1.1 at 7.6 M updates/s, against 20.9 M on the fixture (#11).
- **"Latency in batches".** The batch of 0.1.1 split blocks wherever a post-only order followed a cancel. Those pairs are modifies, which the exchange sorts as one action (#6).

### Fixed

- **Replay unit (#6, blocker).** The unit of time and of latency is the block: every event with one block time. A modify (a cancel directly followed by the same user's new order) takes the class of the order it places. Events the exchange runs itself (scheduled cancels, TWAP slices) form a `Lead` class at the head of the block. 99% of blocks are then one run in Hyperliquid's sort order; the rest are cut into batches.
- **Fill times (#7, blocker).** Every fill is dated by its trade in Oxford's trade file. 0.1.1 gave a fill that had no status of its own the time of the event before it, which stamped 5% and 7% of the fills of two hours with the previous block's time. `best_bid` and `best_ask` no longer return a level that fills have emptied.
- **Reconciliation (#8, major).** 28 named checks (`reconcile::CHECKS`) tie the three streams to each other, each with a unit test that feeds it a failing input. Fault injection (`examples/inject_errors.rs`) catches 20 of 23 kinds of error in every trial; 0.1.1 caught 4 of the 15 kinds it could be given. Size owed by a matching-engine skip settles inside its block.
- **Cancel-first study (#9, major).** Rerun on two hours with the corrected replay. Each figure has a 95% interval from a jackknife over five-minute spans, and its range with any one minute left out. The counterfactual is called takers before cancels. The caveats state that taker orders that found nothing to trade with are not modeled.
- **hftbacktest export (#10, major).** A sweep's fills are written before the depth changes they cause, which is the order hftbacktest needs. A test runs the export inside hftbacktest 0.9.4. The simulator also fills a resting hypothetical order when a taker order comes to rest through its price.
- **Benchmarks (#11, major).** The seeded book is sized for the most orders that rest at once, where 0.1.1 sized it for every order the input adds, and a copy of a book keeps its reserved room. The benches and the allocation test run on any extract (`HYPERGHOST_DATA`), and `docs/benchmarks.md` reports a full hour next to the fixture.
- **Release safety (#12, minor).** The release workflow checks that the tag and every version string agree, builds on five platforms, and installs and tests each wheel and the sdist before anything is uploaded. Wheels carry both license files.

### Changed (breaking)

Rust:

- `oxford::join(diffs, statuses, trades, scale)` takes the trades (`oxford::parse_trades`, `oxford::Trade`).
- `Replay::step` and `Simulator::step` return a `replay::Block`; `Replay::run` calls back once per block. `batches_done` is `blocks_done`, `effective_batch` is `effective_block`, `Digest::write_batch` is `Digest::write_block`. `replay::Batch` is now a sorted run inside a block (`Block::iter_batches`, `next_batch`, `next_block`).
- `SimConfig::latency` counts blocks.
- `Class` gains `Lead`. `RemoveReason::Cancel(u8)` is split into `Cancel` (by the user) and `SystemCancel(u8)` (by the exchange, with its status id).
- `study::Markout::bps` and `study::Arm::side_balanced_bps` return `Option<f64>`: `None` where a side has no fills.
- `sim::OWED_WINDOW_NS` is gone.
- `reconcile::Report` counts blocks (`blocks`, `blocks_with_several_batches`) and has new counts (`modifies`, `fills`, `fills_time_confirmed`, `fills_size_confirmed`, `resizes` and others); `ts_groups` is gone.
- The golden digest of the fixture replay changed from `0xd272e83b306c16c3` to `0x88c799c25215d96f`, because the events and their order changed.

Python:

- `OxfordReplay(diffs, statuses, trades, coin="BTC")` takes the trade file.
- `blocks(depth, chunk_blocks)` replaces `batches(depth, chunk_batches)`. Its frames have one row per block, with `block`, `batches` and the counts `n_lead`, `n_maker`, `n_cancel`, `n_taker`. `top_of_book` has one row per block.
- In `events()`, `class` can be `lead` and `remove_reason` can be `system_cancel`.

### Added

- `study::Report::minutes`, `Report::spans` and `Report::jackknife`, with the types `Span`, `SpanArm`, `Estimate`, `MarkoutEstimates` and `Jackknife`.
- `reconcile::CHECKS`, the names of the 28 checks.
- `examples/inject_errors.rs`.
- `scripts/check_version.sh`.
- The fixture's trade file, `btc_20251201_00_trades.jsonl.gz`, with every field that identifies a trader removed.

## 0.1.1 (2026-12-13)

First release on crates.io and PyPI. Superseded by 0.1.2 the same day and yanked from both registries; see above.

## 0.1.0 (2026-12-13)

Tagged on GitHub, never published to a registry.
