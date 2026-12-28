//! In-block labels from Hyperliquid's sort rule (issue 30).
//!
//! The Oxford join gives an event the [`Class`] its own data suggests. Two
//! labels can be wrong, because the data does not name the action behind
//! an event:
//!
//! - the cancel half of a modify looks like a cancel, but the modify is
//!   sorted by the order it places, most often with the post-only orders;
//! - a post-only order sent in one action with a GTC or IOC order looks
//!   like any post-only add, but the whole action is sorted with the
//!   takers.
//!
//! Hyperliquid runs a block's actions in one sorted pass, post-only
//! placements, then cancels, then takers (DESIGN.md S2). Matched to the
//! node's own actions, 592 of the 599 blocks of two hours that did not look
//! sorted were (DESIGN.md S9). So [`one_run`] takes every block as one
//! sorted pass and changes the fewest labels that make it one. It reads
//! nothing but the events, so it needs no node data.
//!
//! What it cannot see: a wrong label in a block that already looks sorted.
//! `docs/sorted-labels.md` has the check against the true labels.

use crate::event::{Class, Event, EventKind};
use crate::replay::next_block;

/// What [`one_run`] changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Relabeled {
    /// Blocks with events.
    pub blocks: u64,
    /// Blocks that were not one sorted run.
    pub split: u64,
    /// Of those, blocks that still are not: an event the exchange ran on
    /// its own ([`Class::Lead`]) sits after a sorted one, and its label is
    /// never changed.
    pub still_split: u64,
    /// Events relabeled from cancel to maker (the first half of a modify).
    pub cancel_to_maker: u64,
    /// Events relabeled from maker to taker (sent with a GTC or IOC order).
    pub maker_to_taker: u64,
    /// Events relabeled from cancel to taker (the first half of a modify to
    /// a GTC order).
    pub cancel_to_taker: u64,
    /// The most events relabeled in one block.
    pub most_in_a_block: u64,
}

/// Relabel the events of every block that is not one sorted run so that it
/// is, with the fewest changes. Only [`Event::class`] changes: order, book
/// and fills stay as they are. A fill, or anything else labeled taker,
/// keeps its label, and a post-only add never becomes a cancel.
///
/// A post-only add can become a taker. That says when it ran, not what it
/// is: it still cannot take, and its label no longer says so. Code that
/// lets taker orders take needs [`one_run_listing`].
pub fn one_run(events: &mut [Event]) -> Relabeled {
    one_run_listing(events, &mut Vec::new())
}

/// [`one_run`], which also lists the post-only adds it relabels to taker:
/// the place of each in `events` is added to `ran_late`, in order.
/// [`crate::study::priority_rules_relabeled`] reads the list.
pub fn one_run_listing(events: &mut [Event], ran_late: &mut Vec<usize>) -> Relabeled {
    let mut out = Relabeled::default();
    let mut start = 0;
    while let Some(b) = next_block(events, start, out.blocks) {
        out.blocks += 1;
        start = b.end;
        if b.batches < 2 {
            continue;
        }
        out.split += 1;
        let block = &mut events[b.start..b.end];
        let (maker_end, cancel_end) = cuts(block);
        let mut changed = 0;
        for (i, e) in block.iter_mut().enumerate() {
            let to = match e.class {
                Class::Lead => continue,
                _ if i < maker_end => Class::Maker,
                _ if i < cancel_end => Class::Cancel,
                _ => Class::Taker,
            };
            match (e.class, to) {
                (Class::Cancel, Class::Maker) => out.cancel_to_maker += 1,
                (Class::Maker, Class::Taker) => {
                    out.maker_to_taker += 1;
                    if matches!(e.kind, EventKind::Add { .. }) {
                        ran_late.push(b.start + i);
                    }
                }
                (Class::Cancel, Class::Taker) => out.cancel_to_taker += 1,
                _ => continue,
            }
            e.class = to;
            changed += 1;
        }
        out.most_in_a_block = out.most_in_a_block.max(changed);
        out.still_split += u64::from(block.windows(2).any(|w| w[1].class < w[0].class));
    }
    out
}

/// Where the maker and the cancel run of a block end so that the fewest
/// labels change: the first such pair, by cancel end then maker end.
fn cuts(block: &[Event]) -> (usize, usize) {
    // Events before the first taker one can be in any run; from it on, all
    // are takers. Let `m(i)` and `c(i)` count the maker and cancel labels
    // before `i`. Ending the maker run at `a` and the cancel run at `b`
    // changes c(a) labels, plus all maker and cancel labels from `b` on,
    // and needs m(a) = m(b): no maker label inside the cancel run.
    let (mut m, mut c) = (0usize, 0usize);
    // The first `a` allowed with this `b`, and the cancels before it.
    let (mut a, mut c_a) = (0, 0);
    let total = block
        .iter()
        .filter(|e| matches!(e.class, Class::Maker | Class::Cancel))
        .count();
    let mut best = (total, 0, 0);
    for (i, e) in block.iter().enumerate() {
        match e.class {
            Class::Lead => {}
            Class::Maker => {
                m += 1;
                (a, c_a) = (i + 1, c);
            }
            Class::Cancel => c += 1,
            Class::Taker => break,
        }
        let cost = c_a + total - m - c;
        if cost < best.0 {
            best = (cost, a, i + 1);
        }
    }
    (best.1, best.2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{EventKind, RemoveReason, Side};
    use crate::num::{Px, Sz};
    use proptest::prelude::*;

    fn events(blocks: &[&str]) -> Vec<Event> {
        let mut out = Vec::new();
        for (n, b) in blocks.iter().enumerate() {
            for ch in b.chars() {
                out.push(Event {
                    ts_ns: n as u64 + 1,
                    block: None,
                    seq: out.len() as u64,
                    oid: out.len() as u64,
                    side: Side::Bid,
                    px: Px(1),
                    kind: EventKind::Add {
                        sz: Sz(1),
                        insert_before: None,
                    },
                    class: match ch {
                        'l' => Class::Lead,
                        'm' => Class::Maker,
                        'c' => Class::Cancel,
                        _ => Class::Taker,
                    },
                });
            }
        }
        out
    }

    fn text(ev: &[Event]) -> String {
        ev.iter()
            .map(|e| match e.class {
                Class::Lead => 'l',
                Class::Maker => 'm',
                Class::Cancel => 'c',
                Class::Taker => 't',
            })
            .collect()
    }

    fn run(block: &str) -> (String, Relabeled) {
        let mut ev = events(&[block]);
        let r = one_run(&mut ev);
        (text(&ev), r)
    }

    #[test]
    fn the_two_known_wrong_labels_are_put_right() {
        // A modify's cancel among the post-only adds.
        let (t, r) = run("mmcmmmccctt");
        assert_eq!(t, "mmmmmmccctt");
        assert_eq!((r.cancel_to_maker, r.maker_to_taker, r.split), (1, 0, 1));
        // Post-only adds in an action with an IOC.
        let (t, r) = run("mmcccttmmt");
        assert_eq!(t, "mmcccttttt");
        assert_eq!((r.cancel_to_maker, r.maker_to_taker), (0, 2));
        // The same, with no taker event before them.
        assert_eq!(run("mmmccccm").0, "mmmcccct");
        // A modify that places a GTC order.
        let (t, r) = run("mcctct");
        assert_eq!(t, "mccttt");
        assert_eq!((r.cancel_to_taker, r.still_split), (1, 0));
    }

    #[test]
    fn the_post_only_adds_made_takers_are_listed_by_place() {
        let mut ev = events(&["mct", "mmcccttmmt"]);
        // The second of the two that run late is no add: the cancel half
        // of a modify that places a post-only order.
        ev[11].kind = EventKind::Remove {
            reason: RemoveReason::Cancel,
        };
        let mut plain = ev.clone();
        let mut ran_late = Vec::new();
        let r = one_run_listing(&mut ev, &mut ran_late);
        assert_eq!(text(&ev), "mctmmcccttttt");
        assert_eq!((r.maker_to_taker, ran_late), (2, vec![10]));
        assert_eq!((one_run(&mut plain), plain), (r, ev));
    }

    #[test]
    fn a_sorted_block_and_the_other_blocks_stay() {
        let mut ev = events(&["lmmcct", "mcm", "ctt"]);
        let r = one_run(&mut ev);
        assert_eq!(&text(&ev)[..6], "lmmcct");
        assert_eq!(&text(&ev)[9..], "ctt");
        assert_eq!((r.blocks, r.split), (3, 1));
    }

    #[test]
    fn an_exchange_event_in_the_middle_is_not_relabeled() {
        let (t, r) = run("mclct");
        assert_eq!(t, "mclct");
        assert_eq!((r.split, r.still_split), (1, 1));
    }

    /// Fewest changes over every pair of cuts, by brute force.
    fn fewest(b: &[u8]) -> usize {
        let n = b.len();
        (0..=n)
            .flat_map(|x| (x..=n).map(move |y| (x, y)))
            .filter_map(|(x, y)| {
                let mut cost = 0;
                for (i, ch) in b.iter().enumerate() {
                    let run = if i < x {
                        b'm'
                    } else if i < y {
                        b'c'
                    } else {
                        b't'
                    };
                    match (ch, run) {
                        (b'l', _) => {}
                        (a, r) if *a == r => {}
                        (b'c', _) | (b'm', b't') => cost += 1,
                        _ => return None,
                    }
                }
                Some(cost)
            })
            .min()
            .expect("all takers is always allowed")
    }

    proptest! {
        #[test]
        fn a_block_becomes_one_run_with_the_fewest_changes(b in "[mct]{1,14}|l{0,2}[mct]{1,12}") {
            let (t, r) = run(&b);
            let rank = |c: char| "lmct".find(c).unwrap();
            let ranks: Vec<_> = t.chars().map(rank).collect();
            prop_assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "{b} -> {t}");
            let changed = b.chars().zip(t.chars()).filter(|(x, y)| x != y).count();
            prop_assert_eq!(changed, fewest(b.as_bytes()), "{} -> {}", b, t);
            prop_assert_eq!(
                changed as u64,
                r.cancel_to_maker + r.maker_to_taker + r.cancel_to_taker
            );
        }
    }
}
