//! Historical allocation uses opening queues before scoring against observed maker fills.
use std::collections::HashMap;

use hyperghost::fidelity::HeldOut;
use hyperghost::replay::next_block;
use hyperghost::sim::Tif;
use hyperghost::{Book, Class, Event, EventKind, RemoveReason};
use serde_json::{Value, json};

use super::{Flow, Flows, allocate};

#[derive(Default)]
struct Estimate {
    lots: u64,
    first: u64,
}

#[derive(Default)]
struct Ledger {
    by_order: HashMap<u64, Estimate>,
    input: u64,
    assigned: u64,
    skipped_blocks: usize,
    ambiguous_blocks: usize,
}

fn add(total: &mut u64, lots: u64) -> Result<(), String> {
    *total = total
        .checked_add(lots)
        .ok_or("reconstruction volume overflow")?;
    Ok(())
}

fn ambiguous(e: &Event, flows: &[Flow], tape: bool) -> bool {
    let uncertain = match e.kind {
        EventKind::Add { .. }
        | EventKind::Remove {
            reason: RemoveReason::Cancel,
        } => e.class == Class::Taker,
        EventKind::Resize { .. }
        | EventKind::Remove {
            reason: RemoveReason::SystemCancel(_) | RemoveReason::Unknown,
        } => true,
        _ => false,
    };
    if !uncertain {
        return false;
    }
    flows.iter().any(|f| {
        !f.lead
            && f.side != e.side
            && if tape {
                f.px == e.px
            } else if f.side == hyperghost::Side::Bid {
                e.px <= f.px
            } else {
                e.px >= f.px
            }
    })
}

// A node's ordinary cancellation status does not say whether it was
// scheduled. Test both extremes at a TWAP price. When removing every
// ambiguous order leaves the same FIFO credits, any subset does too.
fn uncertain_lead(prior: &Book, events: &[Event], flows: &[Flow]) -> Result<bool, String> {
    for &f in flows.iter().filter(|f| f.lead) {
        let mut early = Vec::new();
        for e in events
            .iter()
            .filter(|e| e.side != f.side && e.px == f.px && prior.size_of(e.oid).is_some())
        {
            match e.kind {
                EventKind::Remove {
                    reason: RemoveReason::Cancel,
                } if e.class == Class::Cancel => early.push(e.oid),
                EventKind::Resize { .. }
                | EventKind::Remove {
                    reason: RemoveReason::Unknown | RemoveReason::SystemCancel(_),
                } => return Ok(true),
                _ => {}
            }
        }
        if early.is_empty() {
            continue;
        }
        let mut regular = prior.clone();
        for e in events.iter().filter(|e| {
            e.class == Class::Lead
                && matches!(
                    e.kind,
                    EventKind::Remove {
                        reason: RemoveReason::Cancel
                    }
                )
        }) {
            if regular.apply(e).is_err() {
                return Ok(true);
            }
        }
        let mut scheduled = regular.clone();
        for oid in early {
            if scheduled.remove(oid).is_err() {
                return Ok(true);
            }
        }
        if allocate::consume(&mut regular, f, true)? != allocate::consume(&mut scheduled, f, true)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Ledger {
    fn block(
        &mut self,
        prior: &Book,
        events: &[Event],
        height: u64,
        flows: &[Flow],
        tape: bool,
    ) -> Result<(), String> {
        for f in flows {
            add(&mut self.input, f.sz.0)?;
        }
        // A GTC rest, a taker-phase modify, or an exchange cancel can
        // interleave with ordinary trades. Do not guess at their ordering
        // when they can change an aggressor's eligible queue.
        if events.iter().any(|e| ambiguous(e, flows, tape)) || uncertain_lead(prior, events, flows)?
        {
            self.skipped_blocks += 1;
            self.ambiguous_blocks += 1;
            return Ok(());
        }
        let mut book = prior.clone();
        let mut credits = Vec::new();
        for lead in [true, false] {
            if !flows.iter().any(|f| !f.lead) && !lead {
                break;
            }
            for e in events {
                let apply = match e.kind {
                    EventKind::Add { .. } => !lead && e.class == Class::Maker,
                    EventKind::Remove {
                        reason: RemoveReason::Cancel,
                    } => (e.class == Class::Lead) == lead && e.class != Class::Taker,
                    _ => false,
                };
                if apply && book.apply(e).is_err() {
                    self.skipped_blocks += 1;
                    return Ok(());
                }
            }
            for flow in flows.iter().filter(|f| f.lead == lead) {
                credits.extend(allocate::consume(&mut book, *flow, tape)?);
            }
        }
        for (oid, lots) in credits {
            let est = self.by_order.entry(oid).or_insert(Estimate {
                lots: 0,
                first: height,
            });
            add(&mut est.lots, lots)?;
            add(&mut self.assigned, lots)?;
        }
        Ok(())
    }
}

// Advance through *all* flow heights, including submitted orders in blocks
// with no historical book change. Otherwise false positives would vanish.
fn replay(start: &Book, events: &[Event], flows: &Flows, tape: bool) -> Result<Ledger, String> {
    let mut book = start.clone();
    let mut remaining = events;
    let mut ledger = Ledger::default();
    for (&height, orders) in flows {
        let n = remaining.partition_point(|e| e.block < Some(height));
        for e in &remaining[..n] {
            book.apply(e)
                .map_err(|_| "could not advance verified book")?;
        }
        remaining = &remaining[n..];
        let end = remaining.partition_point(|e| e.block == Some(height));
        ledger.block(&book, &remaining[..end], height, orders, tape)?;
    }
    Ok(ledger)
}

/// Height of each replay block, by index. `first_fill_block` counts blocks
/// by the replay's rule, which also starts a block when the timestamp
/// changes, so map it with the same rule rather than by height alone.
fn block_heights(events: &[Event]) -> Vec<Option<u64>> {
    let mut heights = Vec::new();
    let mut at = 0;
    while let Some(b) = next_block(events, at, 0) {
        heights.push(b.height);
        at = b.end;
    }
    heights
}

pub(super) fn report(
    start: &Book,
    events: &[Event],
    rows: &[HeldOut],
    (flows, coverage): (Flows, Value),
    tape: bool,
) -> Result<Value, String> {
    let ledger = replay(start, events, &flows, tape)?;
    let heights = block_heights(events);
    let (mut both, mut missed, mut excess, mut exact, mut same) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut recorded, mut reconstructed, mut absolute, mut matched) = (0, 0, 0, 0);
    let mut scored = 0;
    let mut capped = 0;
    for row in rows
        .iter()
        .filter(|r| r.tif == Tif::Alo && r.excluded.is_none())
    {
        scored += 1;
        let estimate = ledger.by_order.get(&row.oid);
        let raw = estimate.map_or(0, |x| x.lots);
        // Each block starts from the real historical book. Accumulated
        // estimates can never credit more than this order's original size.
        let lots = raw.min(row.sz.0);
        add(&mut capped, raw - lots)?;
        let actual = row.filled.0;
        add(&mut recorded, actual)?;
        add(&mut reconstructed, lots)?;
        add(&mut matched, actual.min(lots))?;
        add(&mut absolute, actual.abs_diff(lots))?;
        match (actual > 0, lots > 0) {
            (true, true) => {
                both += 1;
                exact += usize::from(lots == actual);
                let first = row
                    .first_fill_block
                    .and_then(|i| usize::try_from(i).ok())
                    .and_then(|i| heights.get(i))
                    .copied()
                    .flatten()
                    .ok_or("missing fill height")?;
                same += usize::from(estimate.is_some_and(|x| x.first == first));
            }
            (true, false) => missed += 1,
            (false, true) => excess += 1,
            _ => {}
        }
    }
    Ok(json!({
        "coverage":coverage, "flow_blocks":flows.len(),"abstained_blocks":ledger.skipped_blocks,"ambiguous_blocks":ledger.ambiguous_blocks,
        "all_queues":{"input_lots":ledger.input,"assigned_lots":ledger.assigned,"unassigned_lots":ledger.input-ledger.assigned},
        "alo":{"scored":scored,"both_filled":both,"recorded_only":missed,"reconstructed_only":excess,
        "equal_positive_lots":exact,"first_fill_same_block":same,
        "lots":{"recorded":recorded,"reconstructed":reconstructed,"matched":matched,"sum_absolute_error":absolute,"capped":capped}}
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperghost::{Px, Side, Sz};

    fn buy(lead: bool) -> Flow {
        Flow {
            side: Side::Bid,
            px: Px(100),
            sz: Sz(2),
            lead,
        }
    }

    fn event(oid: u64, kind: EventKind, class: Class) -> Event {
        Event {
            ts_ns: 1,
            block: Some(10),
            seq: 0,
            oid,
            side: Side::Ask,
            px: Px(100),
            kind,
            class,
        }
    }

    #[test]
    fn fill_block_indices_follow_the_replay_block_rule() {
        let add = EventKind::Add {
            sz: Sz(1),
            insert_before: None,
        };
        let mut events = vec![event(1, add, Class::Maker); 4];
        for (e, (ts_ns, height)) in events.iter_mut().zip([(1, 10), (2, 10), (3, 11), (3, 11)]) {
            e.ts_ns = ts_ns;
            e.block = Some(height);
        }
        // Two timestamps at height 10 are two replay blocks.
        assert_eq!(block_heights(&events), [Some(10), Some(10), Some(11)]);
    }

    #[test]
    fn flow_is_blind_to_same_block_maker_label_and_response() {
        let mut book = Book::default();
        book.add(1, Side::Ask, Px(100), Sz(4), None).unwrap();
        book.add(2, Side::Ask, Px(100), Sz(4), None).unwrap();
        // The wrong maker label must not change which queue receives the lots.
        for oid in [1, 2] {
            let label = event(
                oid,
                EventKind::Fill {
                    before: Sz(4),
                    after: Sz(2),
                },
                Class::Taker,
            );
            for tape in [false, true] {
                let ledger = replay(
                    &book,
                    &[label],
                    &Flows::from([(10, vec![buy(false)])]),
                    tape,
                )
                .unwrap();
                assert_eq!(ledger.by_order[&1].lots, 2);
                assert!(!ledger.by_order.contains_key(&2));
            }
        }
        let ledger = replay(&book, &[], &Flows::from([(11, vec![buy(false)])]), false).unwrap();
        assert_eq!(ledger.by_order[&1].first, 11);
    }

    #[test]
    fn uncertain_cancel_at_a_scheduled_print_abstains() {
        let mut book = Book::default();
        book.add(1, Side::Ask, Px(100), Sz(3), None).unwrap();
        let add = event(
            2,
            EventKind::Add {
                sz: Sz(4),
                insert_before: None,
            },
            Class::Maker,
        );
        let cancel = event(
            1,
            EventKind::Remove {
                reason: RemoveReason::Cancel,
            },
            Class::Cancel,
        );
        let ledger = replay(
            &book,
            &[add, cancel],
            &Flows::from([(10, vec![buy(false), buy(true)])]),
            true,
        )
        .unwrap();
        assert_eq!((ledger.ambiguous_blocks, ledger.assigned), (1, 0));
        assert_eq!(book.size_of(1), Some(Sz(3)));
    }

    #[test]
    fn a_missing_priority_anchor_abstains_without_partial_credit() {
        let mut book = Book::default();
        book.add(1, Side::Ask, Px(100), Sz(3), None).unwrap();
        let add = event(
            2,
            EventKind::Add {
                sz: Sz(4),
                insert_before: Some(99),
            },
            Class::Maker,
        );
        let ledger = replay(
            &book,
            &[add],
            &Flows::from([(10, vec![buy(true), buy(false)])]),
            true,
        )
        .unwrap();
        assert_eq!(
            (ledger.input, ledger.assigned, ledger.skipped_blocks),
            (4, 0, 1)
        );
    }

    #[test]
    fn scheduled_cancels_precede_twaps_and_taker_changes_abstain() {
        let mut book = Book::default();
        book.add(1, Side::Ask, Px(100), Sz(3), None).unwrap();
        book.add(2, Side::Ask, Px(100), Sz(3), None).unwrap();
        let remove = EventKind::Remove {
            reason: RemoveReason::Cancel,
        };
        let cancel = event(1, remove, Class::Lead);
        let result = replay(
            &book,
            &[cancel],
            &Flows::from([(10, vec![buy(true)])]),
            true,
        )
        .unwrap();
        assert_eq!(result.by_order[&2].lots, 2);
        for change in [
            event(1, remove, Class::Taker),
            event(
                1,
                EventKind::Resize {
                    before: Sz(3),
                    after: Sz(1),
                },
                Class::Taker,
            ),
            event(
                3,
                EventKind::Add {
                    sz: Sz(4),
                    insert_before: None,
                },
                Class::Taker,
            ),
        ] {
            let result = replay(
                &book,
                &[change],
                &Flows::from([(10, vec![buy(false)])]),
                false,
            )
            .unwrap();
            assert_eq!((result.ambiguous_blocks, result.assigned), (1, 0));
        }
    }
}
