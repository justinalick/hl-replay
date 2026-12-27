//! Hand-built Oxford inputs for unit tests: a diff stream with the statuses
//! and trades that belong to it, written one action at a time.

use std::collections::HashMap;

use super::status::{status_id, tif_id};
use super::{DiffKind, Joined, RawDiff, StatusRecord, Trade, join};
use crate::event::{Class, Side};
use crate::num::{Px, Scale, Sz};

/// BTC: one price decimal, five size decimals.
pub(crate) const SCALE: Scale = Scale::perp(5);
/// Price of an order placed with [`Case::add`].
pub(crate) const PX: i64 = 1000;
/// Size of an order placed with [`Case::add`].
pub(crate) const SZ: u64 = 5;

/// Oxford fixed-point encoding of a price in [`Px`] units.
pub(crate) fn enc_px(px: i64) -> u32 {
    (SCALE.px_decimals << 29) | u32::try_from(px).unwrap()
}

/// Oxford fixed-point encoding of a size in lots.
pub(crate) fn enc_sz(sz: u64) -> u32 {
    (SCALE.sz_decimals << 29) | u32::try_from(sz).unwrap()
}

/// A diff stream with its statuses and trades. The fields are public so a
/// test can corrupt one record.
#[derive(Default)]
pub(crate) struct Case {
    pub diffs: Vec<RawDiff>,
    pub statuses: Vec<StatusRecord>,
    pub trades: Vec<Trade>,
    /// Side, price and size left of every order placed so far.
    orders: HashMap<u64, (Side, i64, u64)>,
}

impl Case {
    /// Append a status of `oid`, with the order's side, price and size left,
    /// and return it for adjustments.
    pub fn status(&mut self, ts: u64, user_id: u32, status_id: u8, oid: u64) -> &mut StatusRecord {
        let (side, px, sz) = self.orders.get(&oid).copied().unwrap_or((Side::Bid, PX, 0));
        self.statuses.push(StatusRecord {
            ts,
            user_id,
            is_builder: false,
            status_id,
            is_ask: side == Side::Ask,
            limit_px: enc_px(px),
            sz: enc_sz(sz),
            oid,
            timestamp_diff_ms: 0,
            trigger_condition: 0,
            triggered: false,
            is_trigger: false,
            has_children: false,
            is_position_tpsl: false,
            reduce_only: false,
            order_type_id: 0,
            tif_id: tif_id::ALO,
            trigger_px: 0,
            orig_sz: enc_sz(sz),
        });
        self.statuses.last_mut().unwrap()
    }

    fn diff(&mut self, oid: u64, kind: DiffKind) {
        let (side, px, _) = self.orders[&oid];
        let px = Px(px);
        self.diffs.push(RawDiff {
            oid,
            side,
            px,
            kind,
        });
    }

    /// Order `oid` rests before the data starts: no `open` status, no `new`
    /// diff.
    pub fn seed(&mut self, oid: u64, side: Side, px: i64, sz: u64) {
        self.orders.insert(oid, (side, px, sz));
    }

    /// `user` places order `oid` at the price and size `(px, sz)`, and all
    /// of it rests.
    pub fn add_at(&mut self, ts: u64, user: u32, oid: u64, side: Side, tif: u8, at: (i64, u64)) {
        let (px, sz) = at;
        self.orders.insert(oid, (side, px, sz));
        self.status(ts, user, status_id::OPEN, oid).tif_id = tif;
        self.diff(
            oid,
            DiffKind::New {
                sz: Sz(sz),
                insert_before: None,
            },
        );
    }

    /// `user` places order `oid` of size [`SZ`] at [`PX`], and it rests.
    pub fn add(&mut self, ts: u64, user: u32, oid: u64, side: Side, tif: u8) {
        self.add_at(ts, user, oid, side, tif, (PX, SZ));
    }

    /// `user` places post-only order `oid` of size [`SZ`] at [`PX`], and a
    /// priority fee puts it directly in front of `anchor`.
    pub fn add_paid(&mut self, ts: u64, user: u32, oid: u64, side: Side, anchor: u64) {
        self.add(ts, user, oid, side, tif_id::ALO);
        if let Some(DiffKind::New { insert_before, .. }) =
            self.diffs.last_mut().map(|d| &mut d.kind)
        {
            *insert_before = Some(anchor);
        }
    }

    /// `user`'s trigger order `oid` activates and rests.
    pub fn activate(&mut self, ts: u64, user: u32, oid: u64, side: Side) {
        self.orders.insert(oid, (side, PX, SZ));
        self.status(ts, user, status_id::TRIGGERED, oid).is_trigger = true;
        self.diff(
            oid,
            DiffKind::New {
                sz: Sz(SZ),
                insert_before: None,
            },
        );
    }

    /// Order `oid` leaves the book with terminal status `status`, which
    /// reports the size left (zero for `filled`).
    pub fn remove(&mut self, ts: u64, user: u32, oid: u64, status: u8) {
        self.status(ts, user, status, oid);
        self.diff(oid, DiffKind::Remove);
        self.orders.remove(&oid);
    }

    /// `user`'s IOC order `oid` of size `sz` arrives and fills whole
    /// without resting: an `open` status with the size, then a `filled`
    /// status with nothing left. Its trades follow with [`Self::fill`].
    pub fn taker(&mut self, ts: u64, user: u32, oid: u64, sz: u64) {
        for (id, left) in [(status_id::OPEN, sz), (status_id::FILLED, 0)] {
            let r = self.status(ts, user, id, oid);
            (r.tif_id, r.sz, r.orig_sz) = (tif_id::IOC, enc_sz(left), enc_sz(sz));
        }
    }

    /// Order `taker_oid` trades `sz` against the resting order `oid`.
    pub fn fill(&mut self, ts: u64, oid: u64, sz: u64, taker_oid: u64) {
        self.trade(ts, oid, sz, taker_oid, false);
    }

    /// A TWAP slice `taker_oid` trades `sz` against the resting order `oid`.
    pub fn twap_fill(&mut self, ts: u64, oid: u64, sz: u64, taker_oid: u64) {
        self.trade(ts, oid, sz, taker_oid, true);
    }

    fn trade(&mut self, ts: u64, oid: u64, sz: u64, taker_oid: u64, taker_twap: bool) {
        let (side, px, left) = self.orders[&oid];
        self.trades.push(Trade {
            ts_ns: ts,
            px: Px(px),
            sz: Sz(sz),
            maker_side: side,
            maker_oid: oid,
            taker_oid,
            taker_twap,
            off_book: false,
        });
        self.cut(oid, left - sz);
    }

    /// A size cut of `oid` to `to` that is not a trade.
    pub fn cut(&mut self, oid: u64, to: u64) {
        let left = self.orders[&oid].2;
        let (orig, new) = (Sz(left), Sz(to));
        self.diff(oid, DiffKind::Update { orig, new });
        self.orders.get_mut(&oid).unwrap().2 = to;
    }

    /// The first status of `oid` with id `status_id`, to corrupt it.
    pub fn status_mut(&mut self, oid: u64, status_id: u8) -> &mut StatusRecord {
        let found = |r: &&mut StatusRecord| r.oid == oid && r.status_id == status_id;
        self.statuses.iter_mut().find(found).unwrap()
    }

    /// Index of the first diff of `oid` for which `pick` is true.
    pub fn diff_at(&self, oid: u64, pick: impl Fn(&DiffKind) -> bool) -> usize {
        let found = |d: &RawDiff| d.oid == oid && pick(&d.kind);
        self.diffs.iter().position(found).unwrap()
    }

    pub fn join(&self) -> Joined {
        join(&self.diffs, &self.statuses, &self.trades, SCALE)
    }

    /// Classes of the events at block time `ts`, from a join without issues.
    pub fn classes(&self, ts: u64) -> Vec<Class> {
        let j = self.join();
        assert!(j.issues.is_empty(), "{:?}", j.issues);
        let block = j.events.iter().filter(|e| e.ts_ns == ts);
        block.map(|e| e.class).collect()
    }
}
