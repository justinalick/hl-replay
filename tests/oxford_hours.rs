//! Consecutive windows without checkpoints, replayed as one (ROADMAP M46):
//! the bundled Oxford window, cut into pieces that are joined and reconciled
//! one at a time, gives the seed, the events and the book of the whole.

use hyperghost::oxford::diff::parse_diffs;
use hyperghost::oxford::hours::{Carried, Edges, older_orders, reachable_windows};
use hyperghost::oxford::{
    Later, RawDiff, StatusRecord, Trade, join, join_with, parse_statuses, parse_trades, read_gz,
};
use hyperghost::reconcile::replay_oxford;
use hyperghost::{Event, Scale};
use std::path::Path;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/oxford");

struct Window {
    diffs: Vec<RawDiff>,
    statuses: Vec<StatusRecord>,
    trades: Vec<Trade>,
}

fn fixture() -> (Window, Scale) {
    let scale = Scale::for_coin("BTC").unwrap();
    let read =
        |name: &str| read_gz(Path::new(&format!("{DIR}/btc_20251201_00_{name}.gz"))).unwrap();
    let w = Window {
        diffs: parse_diffs(&read("book_diffs.jsonl"), "BTC", scale).unwrap(),
        statuses: parse_statuses(&read("order_statuses.bin")).unwrap(),
        trades: parse_trades(&read("trades.jsonl"), "BTC", scale).unwrap(),
    };
    (w, scale)
}

/// `whole` cut into `n` windows of about equal time, each at a block.
fn cut(whole: &Window, events: &[Event], n: u64) -> Vec<Window> {
    let (first, last) = (events[0].ts_ns, events.last().unwrap().ts_ns);
    let length = (last - first) / n + 1;
    let piece = |ts: u64| usize::try_from((ts.saturating_sub(first) / length).min(n - 1)).unwrap();
    let mut out: Vec<Window> = (0..n)
        .map(|_| Window {
            diffs: Vec::new(),
            statuses: Vec::new(),
            trades: Vec::new(),
        })
        .collect();
    // One event per diff, in the same order: it says when the diff happened.
    assert_eq!(whole.diffs.len(), events.len());
    for (d, e) in whole.diffs.iter().zip(events) {
        out[piece(e.ts_ns)].diffs.push(*d);
    }
    for r in &whole.statuses {
        out[piece(r.ts)].statuses.push(*r);
    }
    for t in &whole.trades {
        out[piece(t.ts_ns)].trades.push(*t);
    }
    out
}

#[test]
fn a_window_cut_in_pieces_replays_like_the_whole() {
    let (w, scale) = fixture();
    let whole = join(&w.diffs, &w.statuses, &w.trades, scale);
    let (book, _) = replay_oxford(&whole, &w.statuses, scale).unwrap();
    for n in [2, 7, 24] {
        let pieces = cut(&w, &whole.events, n);
        let edges: Vec<Edges> = pieces
            .iter()
            .map(|p| Edges::new(&join(&p.diffs, &p.statuses, &p.trades, scale), &p.statuses))
            .collect();
        let (later, reach) = older_orders(&edges.iter().collect::<Vec<_>>());
        for start in 0..=edges.len() {
            let rest: Vec<_> = edges[start..].iter().collect();
            assert_eq!(reachable_windows(&rest), older_orders(&rest).1);
        }
        assert_eq!(reach, pieces.len());
        assert_ne!(later.seeds.len(), 0);

        let mut events: Vec<Event> = Vec::new();
        let mut carried: Option<Carried> = None;
        for p in &pieces {
            let first = Later::default();
            let known = if carried.is_none() { &later } else { &first };
            let mut j = join_with(&p.diffs, &p.statuses, &p.trades, scale, known);
            match &carried {
                Some(c) => j.continue_from(c).unwrap(),
                None => assert_eq!(
                    j.seeded_book().unwrap().snapshot(),
                    whole.seeded_book().unwrap().snapshot(),
                    "{n} pieces: the seed, queue places included"
                ),
            }
            let (end, _) = replay_oxford(&j, &p.statuses, scale).unwrap();
            events.extend(&j.events);
            carried = Some(Carried::new(end, &j));
        }
        let plain = |v: &[Event]| -> Vec<_> {
            v.iter()
                .map(|e| (e.oid, e.ts_ns, e.side, e.px, e.kind, e.class))
                .collect()
        };
        assert!(
            plain(&events) == plain(&whole.events),
            "{n} pieces: the events"
        );
        assert_eq!(carried.unwrap().book.snapshot(), book.snapshot());
    }
}

#[test]
fn a_missing_piece_is_never_carried_over() {
    let (w, scale) = fixture();
    let whole = join(&w.diffs, &w.statuses, &w.trades, scale);
    let mut pieces = cut(&w, &whole.events, 7);
    pieces.remove(3);
    let edges: Vec<Edges> = pieces
        .iter()
        .map(|p| Edges::new(&join(&p.diffs, &p.statuses, &p.trades, scale), &p.statuses))
        .collect();
    let (_, reach) = older_orders(&edges.iter().collect::<Vec<_>>());
    assert_eq!(reachable_windows(&edges.iter().collect::<Vec<_>>()), reach);
    assert_eq!(reach, 3, "orders placed in the missing piece show it");
}
