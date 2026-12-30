//! Several hypothetical orders at one price with post-only priority rates
//! (`Simulator::with_alo_priority`) keep one order among themselves and the
//! historical orders: Hyperliquid sorts only the tail of a level made of
//! orders younger than the 400 ms window, so an order past its window ends
//! that tail for whatever comes later, ours or not.

use std::num::NonZeroU64;

use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{Flow, PRIORITY_FEES_LIVE_NS, SimConfig, Simulator, Status, Tif};
use hyperghost::{Book, Class, Event, EventKind, Px, RemoveReason, Side, Sz};

const T: u64 = PRIORITY_FEES_LIVE_NS;
const MS: u64 = 1_000_000;
const BID: Side = Side::Bid;
const ASK: Side = Side::Ask;

#[derive(Default)]
struct Ev(Vec<Event>);

impl Ev {
    fn push(&mut self, ts: u64, oid: u64, side: Side, px: i64, kind: EventKind, class: Class) {
        let seq = self.0.len() as u64;
        self.0.push(Event {
            ts_ns: ts,
            block: None,
            seq,
            oid,
            side,
            px: Px(px),
            kind,
            class,
        });
    }

    fn add(&mut self, ts: u64, oid: u64, side: Side, px: i64, sz: u64, before: Option<u64>) {
        let k = EventKind::Add {
            sz: Sz(sz),
            insert_before: before,
        };
        self.push(ts, oid, side, px, k, Class::Maker);
    }

    fn fill(&mut self, ts: u64, oid: u64, px: i64, before: u64, after: u64) {
        let k = EventKind::Fill {
            before: Sz(before),
            after: Sz(after),
        };
        self.push(ts, oid, BID, px, k, Class::Taker);
    }

    fn cancel(&mut self, ts: u64, oid: u64, px: i64) {
        let k = EventKind::Remove {
            reason: RemoveReason::Cancel,
        };
        self.push(ts, oid, BID, px, k, Class::Cancel);
    }

    /// A block that touches neither price of interest, for our orders to
    /// rest in.
    fn tick(&mut self, ts: u64, oid: u64) {
        self.add(ts, oid, ASK, 110 + i64::try_from(oid).unwrap(), 1, None);
    }
}

fn simulator<'a>(e: &'a Ev, flow: Flow, impact: bool, rates: &[(u64, u64)]) -> Simulator<'a> {
    let r = Replay::new(Book::default(), &e.0, ReplayConfig::default());
    let cfg = SimConfig {
        latency: NonZeroU64::new(1).unwrap(),
        flow,
        impact,
        ..SimConfig::default()
    };
    let s = Simulator::unverified(r, cfg);
    if rates.is_empty() {
        s
    } else {
        s.with_alo_priority(0, rates.iter().copied().collect())
    }
}

fn finish(s: &mut Simulator<'_>) {
    while let Some(b) = s.step() {
        b.unwrap();
    }
}

#[test]
fn a_known_insert_keeps_its_position_for_later_unpriced_adds() {
    let mut e = Ev::default();
    e.tick(T, 1);
    e.add(T + 10 * MS, 2, BID, 100, 5, None);
    e.add(T + 20 * MS, 3, BID, 100, 5, Some(2));
    e.add(T + 30 * MS, 4, BID, 100, 5, Some(3));
    e.cancel(T + 40 * MS, 4, 100);
    e.fill(T + 50 * MS, 3, 100, 5, 3);
    let mut s = simulator(&e, Flow::Shared, false, &[(3, 3)]);
    s.set_alo_rate(5);
    let x = s.submit(BID, Px(100), Sz(5), Tif::Alo);
    for _ in 0..4 {
        s.step().unwrap().unwrap();
    }
    // Historical order is 4, 3, 2. The unknown payer 4 skipped neither 3 nor 2.
    assert_eq!(s.queue_position(x).unwrap().ahead, Sz(5));
    finish(&mut s);
    assert_eq!(s.order(x).filled, Sz(2));
    assert_eq!(s.anomalies(), 0);
}

/// Our unpaid bid X (2 lots) rests alone at 100. A historical bid H (5
/// lots, paid 3) arrives 300 ms later, inside X's window, and goes ahead of
/// it. Our paying bid N (2 lots, rate 5) rests `n_ms` after X, then 3 lots
/// trade on H. Returns the size ahead of (X, N) once N rests and what
/// (X, N) fill.
fn behind_an_older_own_order(n_ms: u64, flow: Flow) -> ((u64, u64), (u64, u64)) {
    let mut e = Ev::default();
    e.add(T, 1, BID, 90, 9, None);
    let t1 = T + 1_000 * MS;
    e.tick(t1, 2);
    e.add(t1 + 300 * MS, 10, BID, 100, 5, None);
    e.tick(t1 + n_ms * MS, 3);
    e.fill(t1 + (n_ms + 10) * MS, 10, 100, 5, 2);
    let mut s = simulator(&e, flow, false, &[(10, 3)]);
    s.step().unwrap().unwrap();
    s.set_alo_rate(0);
    let x = s.submit(BID, Px(100), Sz(2), Tif::Alo);
    s.step().unwrap().unwrap();
    s.step().unwrap().unwrap();
    assert_eq!(s.queue_position(x).unwrap().ahead, Sz(5), "H passed X");
    s.set_alo_rate(5);
    let n = s.submit(BID, Px(100), Sz(2), Tif::Alo);
    s.step().unwrap().unwrap();
    let ahead = |id| s.queue_position(id).unwrap().ahead.0;
    let ahead = (ahead(x), ahead(n));
    finish(&mut s);
    (ahead, (s.order(x).filled.0, s.order(n).filled.0))
}

#[test]
fn a_payer_does_not_jump_what_stands_ahead_of_an_own_order_it_cannot_pass() {
    // Inside X's window N passes X and H, and takes 2 of the 3 lots.
    assert_eq!(
        behind_an_older_own_order(350, Flow::Shared),
        ((5, 0), (0, 2))
    );
    // Past it, X ends the tail: N joins behind X, so behind H too, and the
    // lots that trade on H reach neither.
    assert_eq!(
        behind_an_older_own_order(450, Flow::Shared),
        ((5, 5), (0, 0))
    );
    // Each order on its own has no X to stop at.
    assert_eq!(
        behind_an_older_own_order(450, Flow::PerOrder),
        ((5, 0), (0, 2))
    );
}

/// Our unpaid bid X rests at 100, our paying bid Y (rate 5) 100 ms later,
/// ahead of X. A historical bid H paying 7 arrives `h_ms` after X, then 3
/// lots trade on it. `cancel_x` takes X away before H comes. Returns the
/// size ahead of (X, Y) after H's add and what (X, Y) fill.
fn ahead_of_an_older_own_order(h_ms: u64, cancel_x: bool) -> ((u64, u64), (u64, u64)) {
    let mut e = Ev::default();
    e.add(T, 1, BID, 90, 9, None);
    let t1 = T + 1_000 * MS;
    e.tick(t1, 2);
    e.tick(t1 + 100 * MS, 3);
    e.tick(t1 + 200 * MS, 4);
    e.add(t1 + h_ms * MS, 10, BID, 100, 5, None);
    e.fill(t1 + (h_ms + 10) * MS, 10, 100, 5, 2);
    let mut s = simulator(&e, Flow::Shared, false, &[(10, 7)]);
    s.step().unwrap().unwrap();
    s.set_alo_rate(0);
    let x = s.submit(BID, Px(100), Sz(2), Tif::Alo);
    s.step().unwrap().unwrap();
    s.set_alo_rate(5);
    let y = s.submit(BID, Px(100), Sz(2), Tif::Alo);
    s.step().unwrap().unwrap();
    if cancel_x {
        s.cancel(x);
    }
    s.step().unwrap().unwrap();
    s.step().unwrap().unwrap();
    let ahead = |id| s.queue_position(id).map_or(0, |q| q.ahead.0);
    let ahead = (ahead(x), ahead(y));
    finish(&mut s);
    (ahead, (s.order(x).filled.0, s.order(y).filled.0))
}

#[test]
fn an_own_order_we_outbid_locks_our_place_once_its_window_is_over() {
    // Inside both windows H outbids Y and X: the lots on H fill neither.
    assert_eq!(ahead_of_an_older_own_order(300, false), ((5, 5), (0, 0)));
    // X has been there 420 ms and Y stands before it: H joins behind X, so
    // behind Y, and the 3 lots on H go to Y, then X.
    assert_eq!(ahead_of_an_older_own_order(420, false), ((0, 0), (1, 2)));
    // With X gone nothing behind Y ends the tail: H passes Y.
    assert_eq!(ahead_of_an_older_own_order(420, true), ((0, 5), (0, 0)));
}

/// Impact mode. A (2 lots) is ahead of our bid X; B (4) and C (6) join
/// behind it. Our own IOC sell of `take` lots takes A, then from B. Inside
/// X's window P pays to stand in front of C: it skipped B, so both go ahead
/// of X. Then A, B and P are canceled and 3 lots trade on C. Returns the
/// size ahead of X after the cancels, what X fills and the anomalies.
fn taker_took_from_an_order_behind(take: u64) -> (u64, u64, u64) {
    let mut e = Ev::default();
    e.add(T, 1, BID, 100, 2, None);
    let t1 = T + 1_000 * MS;
    e.tick(t1, 2);
    e.add(t1 + 50 * MS, 4, BID, 100, 4, None);
    e.add(t1 + 50 * MS, 5, BID, 100, 6, None);
    e.tick(t1 + 100 * MS, 3);
    e.add(t1 + 150 * MS, 7, BID, 100, 1, Some(5));
    for oid in [1, 4, 7] {
        e.cancel(t1 + 600 * MS, oid, 100);
    }
    e.fill(t1 + 700 * MS, 5, 100, 6, 3);
    let mut s = simulator(&e, Flow::Shared, true, &[]);
    s.step().unwrap().unwrap();
    let x = s.submit(BID, Px(100), Sz(3), Tif::Alo);
    s.step().unwrap().unwrap();
    s.step().unwrap().unwrap();
    let ioc = s.submit(ASK, Px(100), Sz(take), Tif::Ioc);
    s.step().unwrap().unwrap();
    assert_eq!(s.order(ioc).filled, Sz(take));
    s.step().unwrap().unwrap();
    s.step().unwrap().unwrap();
    assert_eq!(s.order(x).status, Status::Resting);
    let ahead = s.queue_position(x).unwrap().ahead.0;
    finish(&mut s);
    (ahead, s.order(x).filled.0, s.anomalies())
}

#[test]
fn an_order_our_taker_cut_goes_ahead_with_what_it_has_left() {
    // The taker took A only: B is whole.
    assert_eq!(taker_took_from_an_order_behind(2), (0, 3, 0));
    // It took A and 3 of B's 4 lots: B passes X with the 1 it has left, so
    // B's cancel leaves nothing ahead.
    assert_eq!(taker_took_from_an_order_behind(5), (0, 3, 0));
}

/// A's 400 ms window closes while our higher-rate X is still young.
/// An IOC that takes the last lot of A, before or after X rests, leaves
/// nothing to lock X's priority against the late, even higher-rate P.
#[test]
fn only_an_outbid_order_with_size_left_locks_priority_in_impact_mode() {
    for ioc_first in [true, false] {
        for (taken, resize, ahead, filled) in [(4, false, 0, 2), (5, false, 5, 0), (4, true, 5, 0)]
        {
            let mut e = Ev::default();
            e.add(T, 1, BID, 100, 5, None); // A
            e.tick(T + 100 * MS, 2);
            e.tick(T + 200 * MS, 3);
            if resize {
                e.push(
                    T + 300 * MS,
                    1,
                    BID,
                    100,
                    EventKind::Resize {
                        before: Sz(5),
                        after: Sz(4),
                    },
                    Class::Maker,
                );
            }
            e.add(T + 420 * MS, 4, BID, 100, 5, None); // P
            e.cancel(T + 430 * MS, 1, 100);
            e.fill(T + 440 * MS, 4, 100, 5, 2);
            let mut s = simulator(&e, Flow::Shared, true, &[(4, 7)]);
            s.step().unwrap().unwrap();
            s.set_alo_rate(5);
            let place = |s: &mut Simulator<'_>, ioc| {
                if ioc {
                    s.submit(ASK, Px(100), Sz(taken), Tif::Ioc)
                } else {
                    s.submit(BID, Px(100), Sz(2), Tif::Alo)
                }
            };
            let first = place(&mut s, ioc_first);
            s.step().unwrap().unwrap();
            let second = place(&mut s, !ioc_first);
            let (x, ioc) = if ioc_first {
                (second, first)
            } else {
                (first, second)
            };
            s.step().unwrap().unwrap();
            assert_eq!(s.order(ioc).filled, Sz(taken));
            if resize {
                s.step().unwrap().unwrap();
            }
            s.step().unwrap().unwrap();
            assert_eq!(s.queue_position(x).unwrap().ahead, Sz(ahead));
            finish(&mut s);
            assert_eq!(s.order(x).filled, Sz(filled));
            assert_eq!(s.anomalies(), 0);
        }
    }
}

#[test]
fn missing_rate_cannot_bypass_a_partly_filled_lock() {
    let mut e = Ev::default();
    e.add(T, 1, BID, 100, 5, None);
    e.fill(T + 100 * MS, 1, 100, 5, 4);
    e.add(T + 300 * MS, 2, BID, 100, 5, None);
    e.add(T + 420 * MS, 3, BID, 100, 5, Some(2));
    e.fill(T + 450 * MS, 1, 100, 4, 2);
    let mut s = simulator(&e, Flow::Shared, false, &[(1, 0)]);
    s.step().unwrap().unwrap();
    s.set_alo_rate(5);
    let x = s.submit(BID, Px(100), Sz(5), Tif::Alo);
    for _ in 0..3 {
        s.step().unwrap().unwrap();
    }
    // X passed order 1 at 100 ms. At 420 ms only the tail after 1 can reorder.
    assert_eq!(s.queue_position(x).unwrap().ahead, Sz(0));
    assert_eq!(s.priority_effect(x), Some((Sz(5), Sz(0))));
    finish(&mut s);
    assert_eq!(s.order(x).filled, Sz(3));
}
