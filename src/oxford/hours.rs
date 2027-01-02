//! Consecutive windows of a dataset that has no checkpoints, replayed as one
//! recording (ROADMAP M46).
//!
//! A window's own seed holds only the older orders that window touches, so
//! the book it ends with and the seed of the next window are two partial
//! views of one book. To carry a run from one to the next, three things are
//! needed, and all three are checked:
//!
//! 1. **Orders no earlier window saw.** An order placed before the first
//!    window and first touched in the fifth rested through the first four.
//!    [`older_orders`] finds these from the [`Edges`] of every window, and
//!    they are in the book from the start, where they would be had the
//!    windows been loaded as one. A trade in a later window can also be what
//!    shows that an older order had paid to stand ahead of another.
//! 2. **The same book on both sides of a seam.** Every older order the next
//!    window touches must be on the carried book, at the same price and with
//!    the same size ([`Joined::continue_from`]).
//! 3. **The same queues.** The next window is reconciled on the carried
//!    book, not on its own seed. Every fill in it must then take the first
//!    order of the best level ([`crate::reconcile::replay_oxford`]), which
//!    tests the carried queue places wherever something trades.
//!
//! What this cannot see: an order that nothing touches in any window, and
//! blocks lost between two windows. The caller must know that the windows
//! meet, and that none ends inside a block (`hyperghost.data` compares block
//! numbers, and joins the files of two hours that share a block).

use rustc_hash::FxHashSet;

use super::join::{Joined, Later, SeedOrder, is_paid_add, is_post_only};
use super::status::{StatusRecord, status_id};
use crate::book::Book;
use crate::event::{Event, EventKind, Side};
use crate::reconcile::Violation;

/// What one window says about the orders at its two edges.
#[derive(Clone, Debug, Default)]
pub struct Edges {
    /// Older orders the window touches.
    seeds: Vec<SeedOrder>,
    /// Orders the window touched and left resting.
    left: Vec<u64>,
    /// Time of the first and the last event.
    span: Option<(u64, u64)>,
    /// The events of `seeds`, in time order.
    of_seeds: Vec<Event>,
    /// Those of `seeds` that are post-only.
    post_only: FxHashSet<u64>,
    /// Whether some add names an `insertBefore`.
    paid: bool,
    /// The lowest oid placed inside the window. Oids are handed out in
    /// sequence.
    first_placed: Option<u64>,
}

impl Edges {
    /// The edges of a joined window.
    #[must_use]
    pub fn new(joined: &Joined, statuses: &[StatusRecord]) -> Self {
        let older: FxHashSet<u64> = joined.seeds.iter().map(|s| s.oid).collect();
        let mut left = older.clone();
        for e in &joined.events {
            match e.kind {
                EventKind::Add { .. } => {
                    left.insert(e.oid);
                }
                EventKind::Remove { .. } => {
                    left.remove(&e.oid);
                }
                EventKind::Fill { .. } | EventKind::Resize { .. } => {}
            }
        }
        let mut first_status = FxHashSet::default();
        Self {
            of_seeds: joined
                .events
                .iter()
                .filter(|e| older.contains(&e.oid))
                .copied()
                .collect(),
            post_only: statuses
                .iter()
                .filter(|r| older.contains(&r.oid) && first_status.insert(r.oid))
                .filter(|r| is_post_only(r))
                .map(|r| r.oid)
                .collect(),
            paid: joined.events.iter().any(is_paid_add),
            seeds: joined.seeds.clone(),
            left: left.into_iter().collect(),
            span: joined
                .events
                .first()
                .zip(joined.events.last())
                .map(|(a, b)| (a.ts_ns, b.ts_ns)),
            first_placed: statuses
                .iter()
                .filter(|r| r.status_id == status_id::OPEN && !r.is_trigger && !r.triggered)
                .map(|r| r.oid)
                .min(),
        }
    }

    /// Whether `s` can have rested before this window started.
    fn is_older(&self, s: &SeedOrder) -> bool {
        if s.triggered {
            // Its oid is from when it was placed; it rests since it triggered.
            return match (s.created_ns, self.span) {
                (Some(at), Some((first, _))) => at < first,
                _ => false,
            };
        }
        self.first_placed.is_none_or(|first| s.oid < first)
    }
}

/// What the windows after `windows[0]` say about the orders that rest before
/// it, and how many of the windows, from the first, can be one run: fewer
/// than all when a window touches an older order that the windows before it
/// say was not resting.
#[must_use]
pub fn older_orders(windows: &[&Edges]) -> (Later, usize) {
    let mut later = Later::default();
    let count = scan(windows, Some(&mut later));
    (later, count)
}

/// Number of consecutive windows accepted by [`older_orders`], without
/// collecting seed orders, queue evidence or placement times.
#[must_use]
pub fn reachable_windows(windows: &[&Edges]) -> usize {
    scan(windows, None)
}

fn scan(windows: &[&Edges], mut evidence: Option<&mut Later>) -> usize {
    let Some(first) = windows.first() else {
        return 0;
    };
    // Every order known to rest before the first window.
    let mut older: FxHashSet<u64> = first.seeds.iter().map(|s| s.oid).collect();
    let mut live: FxHashSet<u64> = first.left.iter().copied().collect();
    let mut last = first.span.map(|s| s.1);
    for (i, w) in windows.iter().enumerate().skip(1) {
        let starts_after = match (last, w.span) {
            (Some(end), Some((start, _))) => end < start,
            _ => true,
        };
        let new: Vec<&SeedOrder> = w.seeds.iter().filter(|s| !live.contains(&s.oid)).collect();
        if !starts_after
            || new
                .iter()
                .any(|s| older.contains(&s.oid) || !first.is_older(s))
        {
            return i;
        }
        older.extend(new.iter().map(|s| s.oid));
        if let Some(later) = evidence.as_deref_mut() {
            later.seeds.extend(new.into_iter().copied());
            for s in w.seeds.iter().filter(|s| older.contains(&s.oid)) {
                if let Some(at) = s.created_ns {
                    later.placed.entry(s.oid).or_insert((at, s.triggered));
                }
                if w.post_only.contains(&s.oid) {
                    later.post_only.insert(s.oid);
                }
            }
            let of_older = w.of_seeds.iter().filter(|e| older.contains(&e.oid));
            later.events.extend(of_older);
            later.paid |= w.paid;
        }
        for s in &w.seeds {
            live.remove(&s.oid);
        }
        live.extend(&w.left);
        last = w.span.map(|s| s.1).or(last);
    }
    windows.len()
}

/// The book a window ended with, to carry into the next.
#[derive(Clone, Debug)]
pub struct Carried {
    /// The book after the last event.
    pub book: Book,
    /// Orders whose size is an upper bound ([`SeedOrder::sz_uncertain`]).
    uncertain: FxHashSet<u64>,
}

impl Carried {
    /// `book` is what [`crate::reconcile::replay_oxford`] returned for `joined`.
    #[must_use]
    pub fn new(book: Book, joined: &Joined) -> Self {
        let uncertain = joined
            .seeds
            .iter()
            .filter(|s| s.sz_uncertain && book.contains(s.oid))
            .map(|s| s.oid)
            .collect();
        Self { book, uncertain }
    }
}

impl Joined {
    /// Make the window start from the book the one before it ended with,
    /// instead of from its own seed.
    ///
    /// # Errors
    ///
    /// Returns a [`Violation`] when an older order this window touches is
    /// not on that book, or rests at another price or with another size.
    pub fn continue_from(&mut self, carried: &Carried) -> Result<(), Violation> {
        for s in &self.seeds {
            let same = carried.book.order(s.oid).is_some_and(|(side, px, sz)| {
                side == s.side && px == s.px && (sz == s.sz || s.sz_uncertain && sz < s.sz)
            });
            if !same {
                return Err(Violation {
                    check: "the book carried from the window before holds the order",
                    seq: None,
                    oid: Some(s.oid),
                    detail: format!(
                        "expected {:?} px {} size {}, carried {:?}",
                        s.side,
                        s.px.0,
                        s.sz.0,
                        carried.book.order(s.oid)
                    ),
                    context: String::new(),
                });
            }
        }
        self.seeds_moved_ahead = 0;
        self.seeds.clear();
        for side in [Side::Bid, Side::Ask] {
            for (px, _) in carried.book.levels_best_first(side) {
                for (oid, sz) in carried.book.level_orders(side, px) {
                    self.seeds.push(SeedOrder {
                        oid,
                        side,
                        px,
                        sz,
                        sz_uncertain: carried.uncertain.contains(&oid),
                        created_ns: None,
                        triggered: false,
                    });
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::join::{join, join_with};
    use super::super::status::tif_id;
    use super::super::testkit::{Case, PX, SCALE, SZ, enc_px};
    use super::*;
    use crate::num::{Px, Sz};
    use crate::reconcile::replay_oxford;

    const BID: Side = Side::Bid;
    const ASK: Side = Side::Ask;
    const MS: u64 = 1_000_000;

    fn edges(cases: &[Case]) -> Vec<Edges> {
        cases
            .iter()
            .map(|c| Edges::new(&c.join(), &c.statuses))
            .collect()
    }

    fn reach(cases: &[Case]) -> (Later, usize) {
        let e = edges(cases);
        older_orders(&e.iter().collect::<Vec<_>>())
    }

    /// Replay the windows one at a time, or say what stops the run.
    fn run(cases: &[Case]) -> Result<Book, Violation> {
        let (later, n) = reach(cases);
        assert_eq!(n, cases.len());
        let first = &cases[0];
        let j = join_with(&first.diffs, &first.statuses, &first.trades, SCALE, &later);
        let mut carried = Carried::new(replay_oxford(&j, &first.statuses, SCALE)?.0, &j);
        for c in &cases[1..] {
            let mut j = join(&c.diffs, &c.statuses, &c.trades, SCALE);
            j.continue_from(&carried)?;
            carried = Carried::new(replay_oxford(&j, &c.statuses, SCALE)?.0, &j);
        }
        Ok(carried.book)
    }

    /// Three windows: order 1 rests before the first and is touched in the
    /// third only, order 10 is placed behind it in the first.
    fn untouched_until_the_third() -> [Case; 3] {
        let mut a = Case::default();
        a.add(1_000 * MS, 1, 10, BID, tif_id::ALO);
        let mut b = Case::default();
        b.add(2_000 * MS, 1, 20, BID, tif_id::ALO);
        let mut c = Case::default();
        c.seed(1, BID, PX, 2 * SZ);
        c.add(2_900 * MS, 1, 29, BID, tif_id::ALO);
        c.remove(3_000 * MS, 1, 1, status_id::CANCELED);
        [a, b, c]
    }

    #[test]
    fn an_order_first_touched_later_rests_from_the_start() {
        let cases = untouched_until_the_third();
        let (later, n) = reach(&cases);
        assert_eq!(n, 3);
        assert_eq!(later.seeds.len(), 1);
        let j = join_with(&cases[0].diffs, &cases[0].statuses, &[], SCALE, &later);
        let (book, _) = replay_oxford(&j, &cases[0].statuses, SCALE).unwrap();
        // Ahead of the order the window itself places.
        assert_eq!(
            book.level_orders(BID, Px(PX)),
            [(1, Sz(2 * SZ)), (10, Sz(SZ))]
        );
        let end = run(&cases).unwrap();
        assert_eq!(
            end.level_orders(BID, Px(PX))
                .iter()
                .map(|o| o.0)
                .collect::<Vec<_>>(),
            [10, 20, 29]
        );
    }

    #[test]
    fn an_order_that_should_not_rest_ends_the_run() {
        // Placed while the first window ran (its oid says so), never seen there.
        let mut cases = untouched_until_the_third();
        cases[2].seed(15, BID, PX, SZ);
        cases[2].remove(3_001 * MS, 1, 15, status_id::CANCELED);
        assert_eq!(reach(&cases).1, 2);

        // Canceled in the first window, resting again in the second.
        let mut a = Case::default();
        a.add(1_000 * MS, 1, 10, BID, tif_id::ALO);
        a.remove(1_001 * MS, 1, 10, status_id::CANCELED);
        let mut b = Case::default();
        b.seed(10, BID, PX, SZ);
        b.remove(2_000 * MS, 1, 10, status_id::CANCELED);
        assert_eq!(reach(&[a, b]).1, 1);
    }

    #[test]
    fn windows_out_of_time_order_are_not_one_run() {
        let [a, b, _] = untouched_until_the_third();
        assert_eq!(reach(&[b, a]).1, 1);
        assert_eq!(older_orders(&[]).1, 0);
    }

    #[test]
    fn a_carried_order_must_have_the_price_and_size_the_next_window_gives() {
        let next = |px, sz| {
            let mut a = Case::default();
            a.add(1_000 * MS, 1, 10, BID, tif_id::ALO);
            let mut b = Case::default();
            b.seed(10, BID, px, sz);
            b.remove(2_000 * MS, 1, 10, status_id::CANCELED);
            run(&[a, b])
        };
        assert!(next(PX, SZ).is_ok());
        for (px, sz) in [(PX + 1, SZ), (PX, SZ + 1)] {
            let e = next(px, sz).unwrap_err();
            assert_eq!(
                e.check,
                "the book carried from the window before holds the order"
            );
            assert_eq!(e.oid, Some(10));
        }
    }

    #[test]
    fn a_trade_that_contradicts_the_carried_queue_ends_the_run() {
        let mut a = Case::default();
        a.add(1_000 * MS, 1, 10, BID, tif_id::ALO);
        a.add(1_001 * MS, 1, 11, BID, tif_id::ALO);
        let mut b = Case::default();
        b.seed(11, BID, PX, SZ);
        b.taker(2_000 * MS, 9, 50, 2);
        b.fill(2_000 * MS, 11, 2, 50);
        // Alone, the window cannot know that order 10 stands ahead of 11.
        assert!(replay_oxford(&b.join(), &b.statuses, SCALE).is_ok());
        assert!(run(&[a, b]).is_err());
    }

    /// Orders 1 and 2 rest before the data, 2 placed 100 ms after 1. The
    /// second window trades 2 first, which only a priority fee explains.
    #[test]
    fn a_later_trade_settles_who_stood_ahead_at_the_start() {
        let mut a = Case::default();
        a.add(10_000 * MS, 3, 40, ASK, tif_id::ALO);
        a.add_paid(10_001 * MS, 3, 41, ASK, 40);
        a.diffs.iter_mut().for_each(|d| d.px = Px(PX + 5));
        a.statuses
            .iter_mut()
            .for_each(|r| r.limit_px = enc_px(PX + 5));
        let mut b = Case::default();
        b.seed(1, BID, PX, SZ);
        b.seed(2, BID, PX, SZ);
        b.taker(20_000 * MS, 9, 50, 2);
        b.fill(20_000 * MS, 2, 2, 50);
        for (oid, age) in [(1, 15_001), (2, 14_902)] {
            b.remove((20_000 + oid) * MS, 1, oid, status_id::CANCELED);
            b.status_mut(oid, status_id::CANCELED).timestamp_diff_ms = age;
        }
        let cases = [a, b];
        let (later, _) = reach(&cases);
        let j = join_with(&cases[0].diffs, &cases[0].statuses, &[], SCALE, &later);
        assert_eq!(j.seeds.iter().map(|s| s.oid).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(j.seeds_moved_ahead, 1);
        assert!(!run(&cases).unwrap().contains(1));
    }
}
