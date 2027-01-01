//! Replays the committed Oxford fixture with full reconciliation (DESIGN.md
//! section 6, levels 1 and 2). Any violation fails with a readable message.

use std::path::Path;

use std::collections::{HashMap, HashSet};

use hyperghost::oxford::{
    self,
    status::{status_id, tif_id},
};
use hyperghost::reconcile::{BookCheck, Report, replay_oxford, replay_oxford_with};
use hyperghost::{Class, EventKind, RemoveReason, Side, Sz};

#[allow(missing_docs, dead_code)]
mod common;

#[test]
fn fixture_counts_match_manifest() {
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(Path::new(common::DIR).join("btc_20251201_00_manifest.json")).unwrap(),
    )
    .unwrap();
    let f = common::load();
    let count = |key: &str, field: &str| manifest[key][field].as_u64().unwrap();
    assert_eq!(f.diffs.len() as u64, count("book_diffs", "records"));
    assert_eq!(f.statuses.len() as u64, count("order_statuses", "records"));
    assert_eq!(f.trades.len() as u64, count("trades", "records"));
    assert_eq!(
        f.trades.iter().filter(|t| t.taker_twap).count() as u64,
        count("trades", "records_with_twap_id")
    );
}

#[test]
fn fixture_reconciles() {
    let f = common::load();
    let joined = f.join();
    let (book, report) = replay_oxford_with(&joined, &f.statuses, f.scale, BookCheck::Touched)
        .unwrap_or_else(|v| panic!("{v}"));
    println!("{report:#?}");
    assert_eq!(report.events, f.diffs.len());
    assert_eq!(
        report.seeds, 1982,
        "seed count documented in ATTRIBUTION.md and DESIGN.md"
    );
    // Every update diff is a trade from the trade file or a reduce-only clip.
    assert_eq!(
        (report.fills, report.resizes, report.resizes_unverified),
        (3253, 9, 0)
    );
    assert_eq!(report.fills, f.trades.len());
    // Every count of the report, so that none of them can drift unseen.
    assert_eq!(
        report,
        Report {
            events: 173_367,
            blocks: 1776,
            blocks_with_several_batches: 6,
            // After the first block, every 64th and the last.
            whole_book_checks: 29,
            modifies: 933,
            seeds: 1982,
            seeds_moved_ahead: 0,
            trades_off_book: 0,
            seeds_size_uncertain: 0,
            seeds_opened_in_first_block: 0,
            adds_partially_filled_on_arrival: 1,
            adds_clipped: 0,
            adds_position_sized: 0,
            adds_triggered_repriced: 0,
            adds_px_unrepresentable: 0,
            removes: (1933, 83_079),
            removes_fill_unverified: 0,
            opens_not_rested: 2,
            fills: 3253,
            fills_time_confirmed: 3193,
            fills_size_confirmed: 2504,
            resizes: 9,
            resizes_unverified: 0,
            resting_at_end: 2063,
        }
    );
    // Every fill not taken by a TWAP slice happens at the first status of
    // its taker. A TWAP slice has no status: 115 of its 175 fills empty the
    // resting order, whose `filled` status dates them, and the trade file
    // alone dates the other 60. 2,504 fills have their size pinned by the
    // taker's statuses (the others were taken by TWAP slices or reduce-only
    // orders).
    let twap = f.trades.iter().filter(|t| t.taker_twap).count();
    assert_eq!((twap, report.fills_time_confirmed), (175, 3253 - 60));
    assert_eq!(report.fills_size_confirmed, 2504);
    assert!(book.best_bid() < book.best_ask());
}

/// The whole-book check after every block passes the fixture too, and leaves
/// the same book and the same counts as the lighter default: the two differ
/// in how soon a fault in the book code would show, not in what they accept.
#[test]
fn fixture_reconciles_with_the_whole_book_checked_after_every_block() {
    let f = common::load();
    let joined = f.join();
    let run = |check| {
        replay_oxford_with(&joined, &f.statuses, f.scale, check).unwrap_or_else(|v| panic!("{v}"))
    };
    let (light_book, light) = run(BookCheck::Touched);
    let (whole_book, whole) = run(BookCheck::EveryBlock);
    assert_eq!(light_book.snapshot(), whole_book.snapshot());
    assert_eq!(
        (light.whole_book_checks, whole.whole_book_checks),
        (29, 1776)
    );
    assert_eq!(
        Report {
            whole_book_checks: 0,
            ..light
        },
        Report {
            whole_book_checks: 0,
            ..whole
        }
    );
}

/// Audit finding 2: v0.1.1 gave a fill the previous diff's time unless the
/// order had a partial-fill status, so a fill that opened its block was
/// stamped one block early (218 of the 3,253 fills here). Every fill now
/// carries the block time of its trade.
#[test]
fn fills_carry_their_trade_time() {
    let f = common::load();
    let joined = f.reconciled();
    let fills: Vec<_> = joined
        .events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Fill { before, after } => Some((e, Sz(before.0 - after.0))),
            _ => None,
        })
        .collect();
    assert_eq!(fills.len(), f.trades.len());
    assert_eq!(joined.trades, f.trades);
    for ((e, sz), t) in fills.iter().zip(&f.trades) {
        assert_eq!(
            (e.oid, e.side, e.px, *sz, e.ts_ns),
            (t.maker_oid, t.maker_side, t.px, t.sz, t.ts_ns),
            "event {}",
            e.seq
        );
    }
    // A fill to zero is removed in the block that filled it.
    let mut emptied = std::collections::HashMap::new();
    for e in &joined.events {
        match e.kind {
            EventKind::Fill { after: Sz(0), .. } => {
                emptied.insert(e.oid, e.ts_ns);
            }
            EventKind::Remove { .. } => {
                if let Some(ts) = emptied.remove(&e.oid) {
                    assert_eq!(ts, e.ts_ns, "oid {} rests empty across a block", e.oid);
                }
            }
            _ => {}
        }
    }
    assert!(emptied.is_empty());
}

/// Audit finding 2: with fills stamped a block early, v0.1.1 left 146
/// emptied orders resting across a block boundary on this fixture, and the
/// best-price calls returned levels with nothing in them. No empty order
/// outlives its block, and the best prices always have size behind them,
/// inside a block too.
#[test]
fn no_empty_order_rests_and_best_prices_have_size() {
    let f = common::load();
    let joined = f.reconciled();
    let mut book = joined.seeded_book().unwrap();
    let (mut blocks, mut empty_touch) = (0u32, 0u32);
    for (i, e) in joined.events.iter().enumerate() {
        if i > 0 && e.ts_ns != joined.events[i - 1].ts_ns {
            blocks += 1;
            assert_eq!(book.zero_size_orders(), 0, "before event {}", e.seq);
        }
        book.apply(e).unwrap();
        for (side, best) in [(Side::Bid, book.best_bid()), (Side::Ask, book.best_ask())] {
            let px = best.unwrap();
            assert!(book.level(side, px).unwrap().total > 0, "event {}", e.seq);
            let (touch, level) = book.levels_best_first(side).next().unwrap();
            if level.total == 0 {
                // The level a fill just emptied is still listed, but it is
                // not the best price.
                empty_touch += 1;
                assert_ne!(touch, px);
            }
        }
    }
    assert_eq!(book.zero_size_orders(), 0);
    println!("{blocks} block boundaries, {empty_touch} events leave an emptied level at the touch");
    assert!(
        empty_touch > 0,
        "the fixture exercises the emptied-level case"
    );
}

/// The same finding as a failing input: stamp one fill to zero with the
/// time of the block before it, as v0.1.1 did, and reconciliation refuses.
#[test]
fn a_fill_stamped_one_block_early_fails() {
    let f = common::load();
    let mut joined = f.reconciled();
    let i = (1..joined.events.len())
        .find(|&i| {
            let (prev, e) = (&joined.events[i - 1], &joined.events[i]);
            prev.ts_ns != e.ts_ns && matches!(e.kind, EventKind::Fill { after: Sz(0), .. })
        })
        .expect("a fill to zero opens a block");
    let oid = joined.events[i].oid;
    joined.events[i].ts_ns = joined.events[i - 1].ts_ns;
    let err = replay_oxford(&joined, &f.statuses, f.scale).unwrap_err();
    assert_eq!((err.check, err.oid), ("every fill has a trade", Some(oid)));

    // Even if the paired trade carries the same wrong timestamp, the
    // empty resting order still exposes the misplaced block boundary.
    let trade = joined.events[..i]
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Fill { .. }))
        .count();
    joined.trades[trade].ts_ns = joined.events[i].ts_ns;
    let err = replay_oxford(&joined, &f.statuses, f.scale).unwrap_err();
    println!("{err}");
    assert_eq!(
        (err.check, err.oid),
        ("no zero-size order rests at a block boundary", Some(oid))
    );
}

/// Audit finding 1: v0.1.1 gave every user cancel the cancel class. A
/// modify is one action that cancels an order and places its replacement,
/// and Hyperliquid sorts it by the new order, so v0.1.1 saw a cancel
/// followed by a maker and cut the block there. Most of its 2,727 "batches"
/// came from that.
///
/// Counted here from the statuses, not from the join's classes: 896
/// cancels asked for by the order's owner are directly followed in their
/// block by a post-only add, and in 889 of them the add is by the same user
/// on the same side. Those cancels run in the maker phase. The other 7 are
/// not modifies.
#[test]
fn modifies_carry_the_class_of_the_order_they_place() {
    let f = common::load();
    let j = f.reconciled();
    let mut entry = HashMap::new();
    let mut terminal = HashMap::new();
    for r in &f.statuses {
        match r.status_id {
            status_id::TRIGGERED => {
                entry.insert(r.oid, r);
            }
            status_id::OPEN => {
                entry.entry(r.oid).or_insert(r);
            }
            _ => {}
        }
        if r.is_terminal() {
            terminal.entry(r.oid).or_insert(r);
        }
    }
    // The status that removed the order, for a cancel its owner asked for.
    let owner_cancel = |e: &hyperghost::Event| {
        let r = terminal.get(&e.oid)?;
        let by_owner = [status_id::CANCELED, status_id::SCHEDULED_CANCEL].contains(&r.status_id);
        (matches!(e.kind, EventKind::Remove { .. }) && by_owner).then_some(r.status_id)
    };

    let (mut pairs, mut same_user_and_side) = (0, 0);
    for w in j.events.windows(2) {
        let (cancel, add) = (&w[0], &w[1]);
        let post_only = matches!(add.kind, EventKind::Add { .. })
            && entry.get(&add.oid).is_some_and(|r| r.tif_id == tif_id::ALO);
        let Some(status) = owner_cancel(cancel).filter(|_| post_only) else {
            continue;
        };
        if cancel.ts_ns != add.ts_ns {
            continue;
        }
        pairs += 1;
        let same =
            terminal[&cancel.oid].user_id == entry[&add.oid].user_id && cancel.side == add.side;
        same_user_and_side += u32::from(same);
        let want = match (status, same) {
            (status_id::SCHEDULED_CANCEL, _) => Class::Lead,
            (_, true) => Class::Maker,
            (_, false) => Class::Cancel,
        };
        assert_eq!(cancel.class, want, "cancel at event {}", cancel.seq);
        assert_eq!(add.class, Class::Maker, "add at event {}", add.seq);
    }
    assert_eq!((pairs, same_user_and_side), (896, 889));

    // Every user cancel outside the cancel phase is a modify: the 889
    // above, 41 whose new order is a GTC add, and 3 whose new order trades
    // on arrival.
    let mut by_class = [0usize; 4];
    for e in &j.events {
        if owner_cancel(e) == Some(status_id::CANCELED) {
            let reason = RemoveReason::Cancel;
            assert_eq!(e.kind, EventKind::Remove { reason });
            by_class[e.class as usize] += 1;
        }
    }
    println!("user cancels by class (lead, maker, cancel, taker): {by_class:?}");
    assert_eq!(by_class[Class::Lead as usize], 0);
    assert_eq!(by_class[Class::Maker as usize], 889);
    assert_eq!(by_class[Class::Taker as usize], 44);
    assert_eq!(j.modifies, 889 + 44);
}

/// Every event's class follows from the documented rules, checked on the
/// whole fixture against the statuses and trades.
#[test]
fn classes_follow_the_documented_rules() {
    let f = common::load();
    let j = f.reconciled();
    let mut entry = HashMap::new();
    for r in &f.statuses {
        match r.status_id {
            status_id::TRIGGERED => {
                entry.insert(r.oid, r);
            }
            status_id::OPEN => {
                entry.entry(r.oid).or_insert(r);
            }
            _ => {}
        }
    }
    let mut fills = 0;
    let mut emptied = HashMap::new();
    let mut counts = [0usize; 4];
    for (i, e) in j.events.iter().enumerate() {
        counts[e.class as usize] += 1;
        let prev = (i > 0 && j.events[i - 1].ts_ns == e.ts_ns).then(|| j.events[i - 1].class);
        match e.kind {
            EventKind::Add { .. } => {
                let r = entry[&e.oid];
                let post_only = r.tif_id == tif_id::ALO && !r.is_trigger;
                let want = if post_only {
                    Class::Maker
                } else {
                    Class::Taker
                };
                assert_eq!(e.class, want, "add at event {}", e.seq);
            }
            EventKind::Fill { after, .. } => {
                let twap = j.trades[fills].taker_twap;
                fills += 1;
                let want = if twap { Class::Lead } else { Class::Taker };
                assert_eq!(e.class, want, "fill at event {}", e.seq);
                if after == Sz(0) {
                    emptied.insert(e.oid, e.class);
                }
            }
            EventKind::Remove {
                reason: RemoveReason::Fill,
            } => {
                assert_eq!(Some(e.class), emptied.remove(&e.oid), "event {}", e.seq);
            }
            EventKind::Remove {
                reason: RemoveReason::Cancel,
            } => {} // user and scheduled cancels: see the modify test
            EventKind::Resize { .. } | EventKind::Remove { .. } => {
                // A side effect runs with its cause.
                assert_eq!(e.class, prev.unwrap_or(Class::Lead), "event {}", e.seq);
            }
        }
    }
    println!("events by class (lead, maker, cancel, taker): {counts:?}");
    assert_eq!(counts.iter().sum::<usize>(), j.events.len());
    assert!(counts.iter().all(|&n| n > 0), "every class occurs");
}

#[test]
fn oids_increase_in_execution_order() {
    // DESIGN.md D5: open oids strictly increase; only triggered orders
    // (which keep their original oid) may add out of order.
    let f = common::load();
    let opens: Vec<u64> = f
        .statuses
        .iter()
        .filter(|r| r.status_id == status_id::OPEN)
        .map(|r| r.oid)
        .collect();
    assert!(opens.windows(2).all(|w| w[0] < w[1]));
    let triggered: std::collections::HashSet<u64> = f
        .statuses
        .iter()
        .filter(|r| r.status_id == status_id::TRIGGERED)
        .map(|r| r.oid)
        .collect();
    let mut last = 0;
    for e in &f.join().events {
        if let EventKind::Add { .. } = e.kind {
            assert!(
                e.oid > last || triggered.contains(&e.oid),
                "oid {} after {last} at event {}",
                e.oid,
                e.seq
            );
            last = last.max(e.oid);
        }
    }
}

#[test]
fn corrupted_fixture_fails_readably() {
    // Drop one remove. The stale order then crosses the book, collides with a
    // later event, or outlives its terminal status. The run must fail.
    let mut f = common::load();
    let i = f
        .diffs
        .iter()
        .position(|d| d.kind == oxford::DiffKind::Remove && d.oid > 253_900_100_000)
        .unwrap();
    let oid = f.diffs.remove(i).oid;
    let err = replay_oxford(&f.join(), &f.statuses, f.scale).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("reconciliation failed"), "{msg}");
    println!("{msg} (dropped oid {oid})");
}

/// The reconciled fixture with the indexes the injection tests need. Audit
/// finding 3: each of those tests makes one input error that passed every
/// check of v0.1.1 and names the check that now catches it.
struct Sites {
    f: common::Fixture,
    ev: Vec<hyperghost::Event>,
    trades: Vec<oxford::Trade>,
    /// The trade behind each fill event, by event index.
    trade_of: HashMap<usize, usize>,
    /// Each order's events, by event index.
    events_of: HashMap<u64, Vec<usize>>,
    /// Orders resting before the data starts.
    seeds: HashSet<u64>,
}

impl Sites {
    fn new() -> Self {
        let f = common::load();
        let j = f.reconciled();
        let mut trade_of = HashMap::new();
        let mut events_of: HashMap<u64, Vec<usize>> = HashMap::new();
        for (i, e) in j.events.iter().enumerate() {
            if matches!(e.kind, EventKind::Fill { .. }) {
                trade_of.insert(i, trade_of.len());
            }
            events_of.entry(e.oid).or_default().push(i);
        }
        Self {
            seeds: j.seeds.iter().map(|s| s.oid).collect(),
            ev: j.events,
            trades: j.trades,
            trade_of,
            events_of,
            f,
        }
    }

    /// The failed check and its oid for these diffs and trades.
    fn check(&self, diffs: &[oxford::RawDiff], trades: &[oxford::Trade]) -> (&str, Option<u64>) {
        let joined = oxford::join(diffs, &self.f.statuses, trades, self.f.scale);
        let err = replay_oxford(&joined, &self.f.statuses, self.f.scale).unwrap_err();
        println!("{err}");
        (err.check, err.oid)
    }

    fn is_fill(&self, i: usize) -> bool {
        matches!(self.ev[i].kind, EventKind::Fill { .. })
    }
}

/// Two post-only orders placed at one price in one block, swapped: the
/// later order would get the earlier order's place in the queue.
#[test]
fn swapped_adds_fail() {
    let s = Sites::new();
    let is_add = |e: &hyperghost::Event| matches!(e.kind, EventKind::Add { .. });
    let i = (1..s.ev.len())
        .find(|&i| {
            let (a, b) = (&s.ev[i - 1], &s.ev[i]);
            is_add(a)
                && is_add(b)
                && (a.ts_ns, a.side, a.px) == (b.ts_ns, b.side, b.px)
                && [a, b].iter().all(|e| e.class == Class::Maker)
        })
        .unwrap();
    let mut diffs = s.f.diffs.clone();
    diffs.swap(i - 1, i);
    assert_eq!(
        s.check(&diffs, &s.f.trades),
        ("adds arrive in oid order", Some(s.ev[i - 1].oid))
    );
}

/// A trade that opens its block, dated with the block before it: the error
/// of finding 2, made in the trade file. The resting order has no `filled`
/// status to contradict it. The taker's status does.
#[test]
fn a_trade_dated_one_block_early_fails() {
    let s = Sites::new();
    let filled: HashSet<u64> =
        s.f.statuses
            .iter()
            .filter(|r| r.status_id == status_id::FILLED)
            .map(|r| r.oid)
            .collect();
    let i = (1..s.ev.len())
        .find(|&i| {
            s.is_fill(i)
                && s.ev[i - 1].ts_ns != s.ev[i].ts_ns
                && !filled.contains(&s.ev[i].oid)
                && !s.trades[s.trade_of[&i]].taker_twap
        })
        .unwrap();
    let mut trades = s.f.trades.clone();
    trades[s.trade_of[&i]].ts_ns = s.ev[i - 1].ts_ns;
    assert_eq!(
        s.check(&s.f.diffs, &trades),
        (
            "a trade happens when its taker order arrives",
            Some(s.ev[i].oid)
        )
    );
}

/// A trade missing from the diffs and the trade file alike. The resting
/// order was on the book before the data starts and the trade is its first
/// event, so nothing on the book side can tell. The taker's statuses say
/// how much it took.
#[test]
fn a_trade_missing_from_both_files_fails() {
    let s = Sites::new();
    let pinned: HashSet<u64> =
        s.f.statuses
            .iter()
            .filter(|r| r.status_id == status_id::OPEN && !r.reduce_only)
            .map(|r| r.oid)
            .collect();
    let i = (0..s.ev.len())
        .find(|&i| {
            let of = &s.events_of[&s.ev[i].oid];
            s.is_fill(i)
                && s.seeds.contains(&s.ev[i].oid)
                && of[0] == i
                && of.len() > 1
                && pinned.contains(&s.trades[s.trade_of[&i]].taker_oid)
        })
        .unwrap();
    let (mut diffs, mut trades) = (s.f.diffs.clone(), s.f.trades.clone());
    diffs.remove(i);
    let taker = trades.remove(s.trade_of[&i]).taker_oid;
    assert_eq!(
        s.check(&diffs, &trades),
        (
            "a taker's trades add up to the size its statuses report",
            Some(taker)
        )
    );
}

/// The cancel of an order from before the data, when that cancel is the
/// only diff that touches the order: without it the order is never on the
/// book, and only its status says it existed.
#[test]
fn a_missing_cancel_of_an_order_from_before_the_data_fails() {
    let s = Sites::new();
    let i = (0..s.ev.len())
        .find(|&i| {
            let reason = RemoveReason::Cancel;
            s.ev[i].kind == EventKind::Remove { reason }
                && s.seeds.contains(&s.ev[i].oid)
                && s.events_of[&s.ev[i].oid].len() == 1
        })
        .unwrap();
    let mut diffs = s.f.diffs.clone();
    diffs.remove(i);
    assert_eq!(
        s.check(&diffs, &s.f.trades),
        (
            "an order that ends in the window was on the book",
            Some(s.ev[i].oid)
        )
    );
}

/// The trade file is ground truth for fills: a trade missing from it, a
/// trade with another size, or a fill missing from the diffs fails the run.
#[test]
fn a_dropped_or_resized_trade_fails() {
    let f = common::load();
    let reduce_only: std::collections::HashSet<u64> = f
        .statuses
        .iter()
        .filter(|r| r.reduce_only)
        .map(|r| r.oid)
        .collect();
    // An order that is not reduce-only and trades exactly once, so no later
    // fill of the same order can stand in for the one that is removed.
    let trades_of = |oid| f.trades.iter().filter(|t| t.maker_oid == oid).count();
    let i = (1000..f.trades.len())
        .find(|&i| {
            let oid = f.trades[i].maker_oid;
            !reduce_only.contains(&oid) && trades_of(oid) == 1
        })
        .unwrap();
    let oid = f.trades[i].maker_oid;
    let check = |diffs: &[oxford::RawDiff], trades: &[oxford::Trade]| {
        let joined = oxford::join(diffs, &f.statuses, trades, f.scale);
        let err = replay_oxford(&joined, &f.statuses, f.scale).unwrap_err();
        println!("{err}");
        (err.check, err.oid)
    };

    let mut dropped = f.trades.clone();
    dropped.remove(i);
    assert_eq!(
        check(&f.diffs, &dropped),
        (
            "size cut without a trade is on a reduce-only order",
            Some(oid)
        )
    );

    let mut resized = f.trades.clone();
    resized[i].sz.0 += 1;
    assert_eq!(
        check(&f.diffs, &resized),
        ("every trade has a fill", Some(oid))
    );

    let mut diffs = f.diffs.clone();
    let update = diffs
        .iter()
        .position(|d| matches!(d.kind, oxford::DiffKind::Update { .. }) && d.oid == oid)
        .unwrap();
    diffs.remove(update);
    assert_eq!(
        check(&diffs, &f.trades),
        ("every trade has a fill", Some(oid))
    );
}
