//! Historical allocation uses opening queues before scoring against observed maker fills.
use std::collections::HashMap;

use hl_replay::fidelity::HeldOut;
use hl_replay::sim::Tif;
use hl_replay::{Book, Class, Event, EventKind, RemoveReason};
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
}

fn add(total: &mut u64, lots: u64) -> Result<(), String> {
    *total = total
        .checked_add(lots)
        .ok_or("reconstruction volume overflow")?;
    Ok(())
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
        let mut book = prior.clone();
        let mut credits = Vec::new();
        // Scheduled trades run on the opening queue. Regular aggressors
        // arrive after post-only placements and user cancels. Do not read
        // maker executions, resizes, or taker-class changes for this block.
        for lead in [true, false] {
            if !lead {
                for e in events {
                    let passive = matches!(
                        (e.class, e.kind),
                        (Class::Maker, EventKind::Add { .. })
                            | (
                                Class::Maker | Class::Cancel,
                                EventKind::Remove {
                                    reason: RemoveReason::Cancel
                                }
                            )
                    );
                    if passive && book.apply(e).is_err() {
                        // An omitted transition was needed for this queue.
                        // Abstain for the whole block, including earlier credits.
                        self.skipped_blocks += 1;
                        return Ok(());
                    }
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

pub(super) fn report(
    start: &Book,
    events: &[Event],
    rows: &[HeldOut],
    (flows, coverage): (Flows, Value),
    tape: bool,
) -> Result<Value, String> {
    let ledger = replay(start, events, &flows, tape)?;
    let heights: Vec<_> = events
        .chunk_by(|a, b| a.block == b.block)
        .map(|g| g[0].block)
        .collect();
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
        "coverage":coverage, "flow_blocks":flows.len(),"abstained_blocks":ledger.skipped_blocks,
        "all_queues":{"input_lots":ledger.input,"assigned_lots":ledger.assigned,"unassigned_lots":ledger.input-ledger.assigned},
        "alo":{"scored":scored,"both_filled":both,"recorded_only":missed,"reconstructed_only":excess,
        "equal_positive_lots":exact,"first_fill_same_block":same,
        "lots":{"recorded":recorded,"reconstructed":reconstructed,"matched":matched,"sum_absolute_error":absolute,"capped":capped}}
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hl_replay::{Px, Side, Sz};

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
    fn scheduled_flow_precedes_new_orders_and_cancels() {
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
        assert_eq!(ledger.by_order[&1].lots, 2);
        assert_eq!(ledger.by_order[&2].lots, 2);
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
}
