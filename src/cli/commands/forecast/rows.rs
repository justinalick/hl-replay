//! Freeze each observation at placement-block close. Only the outcome
//! may change as later node events arrive.
use super::{Outcome, Row};
use hyperghost::{Book, Event, EventKind, Side};
use std::collections::{BTreeSet, HashMap, VecDeque};

#[allow(clippy::cast_precision_loss)]
fn features(
    book: &Book,
    queues: &mut hyperghost::book::QueueIndex<'_>,
    oid: u64,
    flow: &[u128; 2],
) -> Option<[f64; 8]> {
    let (side, px, lots) = book.order(oid)?;
    if lots.0 == 0 {
        return None;
    }
    let ahead = queues.ahead(oid)?.0;
    let opposite = match side {
        Side::Bid => Side::Ask,
        Side::Ask => Side::Bid,
    };
    let top = |s| book.levels_best_first(s).find(|(_, l)| l.total > 0);
    let (best, level) = top(side)?;
    let own = level.total as f64;
    // Without an opposite quote, use zero spread and full own-side imbalance.
    let (spread, other) =
        top(opposite).map_or((0, 0.0), |(p, l)| (best.0.abs_diff(p.0), l.total as f64));
    Some([
        (ahead as f64).ln_1p(),
        f64::from(ahead == 0),
        (px.0.abs_diff(best.0) as f64).ln_1p(),
        f64::from(px == best),
        (lots.0 as f64).ln_1p(),
        (own - other) / (own + other),
        (spread as f64).ln_1p(),
        (flow[usize::from(side == Side::Ask)] as f64).ln_1p(),
    ])
}

pub(super) fn extract(start: &Book, events: &[Event], horizon: u64) -> Result<Vec<Row>, String> {
    let horizon = u8::try_from(horizon).map_err(|_| "forecast horizon exceeds 255 heights")?;
    let mut book = start.clone();
    let mut rows: Vec<Row> = Vec::new();
    let mut pending = HashMap::<u64, usize>::new();
    let mut recent = VecDeque::<(u64, [u128; 2])>::new();
    let mut flow = [0; 2];
    for block in events.chunk_by(|a, b| a.block == b.block) {
        let height = block[0].block.ok_or("missing forecast block height")?;
        if recent.back().is_some_and(|(h, _)| *h > height) {
            return Err("forecast blocks out of order".into());
        }
        while recent.front().is_some_and(|(h, _)| height - h >= 20) {
            let (_, expired) = recent.pop_front().expect("nonempty flow window");
            flow[0] -= expired[0];
            flow[1] -= expired[1];
        }
        let mut volume = [0; 2];
        let mut added = BTreeSet::new();
        for e in block {
            book.apply(e).map_err(|err| err.to_string())?;
            let filled = match e.kind {
                EventKind::Add { .. } => {
                    added.insert(e.oid);
                    continue;
                }
                EventKind::Remove { .. } => {
                    added.remove(&e.oid);
                    false
                }
                // Node fills, including terminal fills, have a matched size update.
                EventKind::Fill { before, after } if before > after => {
                    volume[usize::from(e.side == Side::Ask)] += u128::from(before.0 - after.0);
                    true
                }
                _ => continue,
            };
            // Only orders resting at an earlier block close are pending.
            // The first fill or removal settles the row, even within a block.
            if let Some(i) = pending.remove(&e.oid) {
                let row = &mut rows[i];
                let Ok(delay) = u8::try_from(height - row.height) else {
                    continue; // Beyond any supported horizon.
                };
                if delay <= horizon {
                    row.filled = filled;
                    row.outcome = if filled {
                        Outcome::Fill(delay)
                    } else {
                        Outcome::Removed(delay)
                    };
                }
            }
        }
        recent.push_back((height, volume));
        flow[0] += volume[0];
        flow[1] += volume[1];
        let mut queues = book.queue_index();
        for oid in added {
            if let Some(x) = features(&book, &mut queues, oid, &flow) {
                pending.insert(oid, rows.len());
                rows.push(Row {
                    height,
                    x,
                    filled: false,
                    outcome: Outcome::Neither,
                });
            }
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperghost::{Class, Px, RemoveReason, Sz};

    fn event(h: u64, oid: u64, kind: EventKind) -> Event {
        Event {
            block: Some(h),
            oid,
            kind,
            side: Side::Bid,
            px: Px(10),
            class: Class::Maker,
            ts_ns: h,
            seq: 0,
        }
    }

    const ADD: EventKind = EventKind::Add {
        sz: Sz(5),
        insert_before: None,
    };
    const HIT: EventKind = EventKind::Fill {
        before: Sz(5),
        after: Sz(3),
    };
    const CANCEL: EventKind = EventKind::Remove {
        reason: RemoveReason::Cancel,
    };

    #[test]
    fn deep_queue_features_follow_each_blocks_final_order() {
        let events: Vec<_> = (1..=128)
            .map(|id| event(1, id, ADD))
            .chain((129..=256).map(|id| event(2, id, ADD)))
            .collect();
        let rows = extract(&Book::default(), &events, 1).unwrap();
        assert_eq!(rows.len(), 256);
        for (row, ahead) in rows.iter().zip(0..256) {
            assert_eq!(row.x[0].to_bits(), f64::from(ahead * 5).ln_1p().to_bits());
        }
    }

    #[test]
    fn future_changes_labels_only_and_horizon_counts_empty_heights() {
        let book = Book::with_capacity(4, 2);
        let mut events = [
            event(1, 1, ADD),
            event(1, 2, ADD),
            event(21, 1, HIT),
            event(22, 2, HIT),
        ];
        let mut expected = extract(&book, &events[..2], 20).unwrap();
        assert!(expected[0].x.iter().all(|x| x.is_finite()));
        assert_eq!(expected[1].x[..2], [5_f64.ln_1p(), 0.0]);
        expected[0].filled = true;
        expected[0].outcome = Outcome::Fill(20);
        assert_eq!(extract(&book, &events, 20).unwrap(), expected);
        events[2].kind = EventKind::Resize {
            before: Sz(5),
            after: Sz(3),
        };
        expected[0].filled = false;
        expected[0].outcome = Outcome::Neither;
        assert_eq!(extract(&book, &events, 20).unwrap(), expected);
    }

    #[test]
    #[allow(clippy::float_cmp)] // Exact fixture parity is the assertion here.
    fn placement_flow_expires_and_cancel_ends_identity() {
        let events = [
            event(1, 1, ADD),
            event(1, 1, HIT),
            event(1, 2, ADD),
            event(1, 2, CANCEL),
            event(2, 1, CANCEL),
            event(20, 1, ADD),
            event(21, 3, ADD),
            event(22, 1, HIT),
        ];
        let rows = extract(&Book::with_capacity(4, 2), &events, 20).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.filled).collect::<Vec<_>>(),
            [false, true, false]
        );
        assert_eq!(
            rows.iter().map(|r| r.outcome).collect::<Vec<_>>(),
            [Outcome::Removed(1), Outcome::Fill(2), Outcome::Neither]
        );
        assert_eq!(
            [rows[0].x[4], rows[0].x[7], rows[1].x[7], rows[2].x[7]],
            [3_f64.ln_1p(), 2_f64.ln_1p(), 2_f64.ln_1p(), 0.0]
        );
    }

    #[test]
    fn first_event_wins_and_reused_ids_start_at_block_close() {
        let events = [
            event(1, 1, ADD),
            event(1, 2, ADD),
            event(2, 1, HIT),
            event(2, 1, CANCEL),
            event(2, 2, CANCEL),
            event(2, 2, ADD),
            event(2, 2, HIT),
            event(
                4,
                2,
                EventKind::Fill {
                    before: Sz(3),
                    after: Sz(1),
                },
            ),
        ];
        let rows = extract(&Book::with_capacity(4, 2), &events, 20).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| (r.outcome, r.filled))
                .collect::<Vec<_>>(),
            [
                (Outcome::Fill(1), true),
                (Outcome::Removed(1), false),
                (Outcome::Fill(2), true),
            ]
        );
    }

    #[test]
    fn resize_keeps_order_pending_and_late_events_never_wrap() {
        let events = [
            event(1, 1, ADD),
            event(1, 2, ADD),
            event(1, 3, ADD),
            event(1, 4, ADD),
            event(
                2,
                1,
                EventKind::Resize {
                    before: Sz(5),
                    after: Sz(3),
                },
            ),
            event(
                21,
                1,
                EventKind::Fill {
                    before: Sz(3),
                    after: Sz(0),
                },
            ),
            event(
                21,
                1,
                EventKind::Remove {
                    reason: RemoveReason::Fill,
                },
            ),
            event(21, 2, CANCEL),
            event(22, 3, CANCEL),
            event(258, 4, HIT),
        ];
        let book = Book::with_capacity(4, 2);
        let rows = extract(&book, &events, 20).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| (r.outcome, r.filled))
                .collect::<Vec<_>>(),
            [
                (Outcome::Fill(20), true),
                (Outcome::Removed(20), false),
                (Outcome::Neither, false),
                (Outcome::Neither, false),
            ]
        );
        assert!(extract(&book, &events, 256).is_err());
    }

    #[test]
    fn ask_uses_closing_touch_and_own_side_flow() {
        let ask = |oid, px| Event {
            side: Side::Ask,
            px: Px(px),
            ..event(1, oid, ADD)
        };
        let events = [ask(1, 15), ask(2, 12), event(1, 3, ADD), event(1, 3, HIT)];
        let rows = extract(&Book::with_capacity(4, 3), &events, 20).unwrap();
        assert_eq!(
            &rows[0].x[2..],
            &[3_f64.ln_1p(), 0.0, 5_f64.ln_1p(), 0.25, 2_f64.ln_1p(), 0.0]
        );
    }
}
