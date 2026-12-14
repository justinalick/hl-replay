//! One index of order statuses by oid, shared by the join and by
//! reconciliation.
//!
//! An hour of BTC has about 5 million statuses over 2.5 million orders. The
//! join and the reconciler each need several views of an order's statuses
//! (its first, its entry, its first terminal one, ...). Keeping each view in
//! its own map meant eight maps over the same records, and two to four
//! lookups per event, each a likely cache miss. One map holds every view
//! here, so an event costs one lookup.

use rustc_hash::FxHashMap;

use super::status::{StatusRecord, status_id};

/// Positions in the status slice; [`NONE`] marks a view the order lacks.
#[derive(Clone, Copy, Debug)]
struct Slots {
    first: u32,
    entry: u32,
    terminal: u32,
    last: u32,
    after_trigger: u32,
}

const NONE: u32 = u32::MAX;

/// The views of one order's statuses.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OrderStatuses<'a> {
    /// The first status of any kind.
    pub first: Option<&'a StatusRecord>,
    /// The `triggered` status of a trigger order (the last one, if there
    /// are several), else the first `open`.
    pub entry: Option<&'a StatusRecord>,
    /// The first terminal status.
    pub terminal: Option<&'a StatusRecord>,
    /// The last status of any kind.
    pub last: Option<&'a StatusRecord>,
    /// The first status of a trigger order after it triggered, which
    /// carries the price it rests at.
    pub after_trigger: Option<&'a StatusRecord>,
}

/// Statuses indexed by oid.
pub(crate) struct StatusIndex<'a> {
    statuses: &'a [StatusRecord],
    map: FxHashMap<u64, Slots>,
}

impl<'a> StatusIndex<'a> {
    /// Index `statuses`, in file order.
    pub fn new(statuses: &'a [StatusRecord]) -> Self {
        assert!(
            u32::try_from(statuses.len()).is_ok_and(|n| n < NONE),
            "more than 4 billion statuses"
        );
        let mut map: FxHashMap<u64, Slots> =
            FxHashMap::with_capacity_and_hasher(statuses.len() / 2, rustc_hash::FxBuildHasher);
        for (i, r) in (0u32..).zip(statuses) {
            let s = map.entry(r.oid).or_insert(Slots {
                first: i,
                entry: NONE,
                terminal: NONE,
                last: i,
                after_trigger: NONE,
            });
            s.last = i;
            match r.status_id {
                status_id::TRIGGERED => s.entry = i,
                status_id::OPEN if s.entry == NONE => s.entry = i,
                _ => {}
            }
            if r.is_terminal() && s.terminal == NONE {
                s.terminal = i;
            }
            if r.triggered && !r.is_trigger && s.after_trigger == NONE {
                s.after_trigger = i;
            }
        }
        Self { statuses, map }
    }

    /// Every view of `oid`'s statuses; all `None` if it has none.
    pub fn get(&self, oid: u64) -> OrderStatuses<'a> {
        let Some(s) = self.map.get(&oid) else {
            return OrderStatuses::default();
        };
        let at = |i: u32| (i != NONE).then(|| &self.statuses[i as usize]);
        OrderStatuses {
            first: at(s.first),
            entry: at(s.entry),
            terminal: at(s.terminal),
            last: at(s.last),
            after_trigger: at(s.after_trigger),
        }
    }

    /// The first status of any kind.
    pub fn first(&self, oid: u64) -> Option<&'a StatusRecord> {
        self.get(oid).first
    }

    /// See [`OrderStatuses::entry`].
    pub fn entry(&self, oid: u64) -> Option<&'a StatusRecord> {
        self.get(oid).entry
    }

    /// The first terminal status.
    pub fn terminal(&self, oid: u64) -> Option<&'a StatusRecord> {
        self.get(oid).terminal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(oid: u64, ts: u64, status_id: u8) -> StatusRecord {
        StatusRecord {
            ts,
            user_id: 0,
            is_builder: false,
            status_id,
            is_ask: false,
            limit_px: 0,
            sz: 0,
            oid,
            timestamp_diff_ms: 0,
            trigger_condition: 0,
            triggered: false,
            is_trigger: false,
            has_children: false,
            is_position_tpsl: false,
            reduce_only: false,
            order_type_id: 0,
            tif_id: 0,
            trigger_px: 0,
            orig_sz: 0,
        }
    }

    #[test]
    fn views_follow_the_rules_of_the_maps_they_replace() {
        let mut after = rec(1, 4, status_id::OPEN);
        after.triggered = true;
        let s = [
            rec(1, 1, status_id::OPEN),
            rec(2, 2, status_id::FILLED),
            rec(1, 3, status_id::TRIGGERED),
            after,
            rec(1, 5, status_id::CANCELED),
            rec(1, 6, status_id::FILLED),
            rec(1, 7, status_id::TRIGGERED),
        ];
        let ix = StatusIndex::new(&s);
        let v = ix.get(1);
        let ts = |r: Option<&StatusRecord>| r.map(|r| r.ts);
        assert_eq!(ts(v.first), Some(1));
        // A triggered status replaces the open; the last one wins.
        assert_eq!(ts(v.entry), Some(7));
        assert_eq!(ts(v.terminal), Some(5));
        assert_eq!(ts(v.last), Some(7));
        assert_eq!(ts(v.after_trigger), Some(4));
        let w = ix.get(2);
        assert_eq!(
            (ts(w.first), ts(w.entry), ts(w.terminal)),
            (Some(2), None, Some(2))
        );
        assert!(ix.get(3).first.is_none());
    }
}
