//! Export to hftbacktest's L3 (market-by-order) feed format (ROADMAP.md M3).
//!
//! hftbacktest (MIT, <https://github.com/nkaz001/hftbacktest>) reads feed
//! data as a `NumPy` `.npy` structured array of 64-byte events. The layout and
//! flag values here were checked against its source at commit `5f3ec40`
//! (`hftbacktest/src/types.rs` and `backtest/data/npy/mod.rs`).
//!
//! Mapping, per resting order (side flag `BUY_EVENT` for bids, `SELL_EVENT`
//! for asks, plus `EXCH_EVENT | LOCAL_EVENT` on every event):
//!
//! - orders resting at the start: `ADD_ORDER_EVENT` in queue order, stamped
//!   with the first event's time;
//! - `Add`: `ADD_ORDER_EVENT`;
//! - `Fill`: `FILL_EVENT` with the traded size, and `MODIFY_ORDER_EVENT`
//!   with the size left, or `CANCEL_ORDER_EVENT` when nothing is left (the
//!   later `remove` diff is then dropped). hftbacktest's L3 exchange model
//!   does not change its depth on a `FILL_EVENT`, hence the second event.
//!   It uses the `FILL_EVENT` to fill backtest orders: those ahead of the
//!   filled order in its queue, and those at better prices than the fill,
//!   up to the best price its depth shows at that moment. Its source notes
//!   that a fill has to come before the cancel that may move the best
//!   price (`backtest/models/queue.rs`). So a run of fills on one side of
//!   the book inside one block, which is one aggressing order sweeping the
//!   book or several arriving back to back, is written as all its
//!   `FILL_EVENT`s first and then the depth changes they cause, in the
//!   same order. Versions up to 0.1.1 wrote the depth change right after
//!   each fill, so hftbacktest passed over a backtest order at the first
//!   level of a sweep through two levels;
//! - `Resize`: `MODIFY_ORDER_EVENT` (a smaller size keeps queue priority in
//!   hftbacktest, as on Hyperliquid);
//! - `Remove`: `CANCEL_ORDER_EVENT`.
//!
//! `tests/hftbacktest_crate.rs` runs the export inside hftbacktest 0.9.4: it
//! rebuilds the same book, and the test compares its fills of resting
//! orders with [`crate::sim`]'s.
//!
//! Prices and sizes become `f64` here, at the boundary, and nowhere else.

use std::io::{self, Write};

use rustc_hash::FxHashSet;

use crate::book::Book;
use crate::event::{Event, EventKind, Side};
use crate::num::{Px, Scale, Sz};

/// Event flags and codes from hftbacktest's `types.rs`.
pub mod flags {
    /// Exchange-side event.
    pub const EXCH_EVENT: u64 = 1 << 31;
    /// Local-side event.
    pub const LOCAL_EVENT: u64 = 1 << 30;
    /// Buy side.
    pub const BUY_EVENT: u64 = 1 << 29;
    /// Sell side.
    pub const SELL_EVENT: u64 = 1 << 28;
    /// L3: a new order rests.
    pub const ADD_ORDER_EVENT: u64 = 10;
    /// L3: an order is removed.
    pub const CANCEL_ORDER_EVENT: u64 = 11;
    /// L3: an order's price or size changes.
    pub const MODIFY_ORDER_EVENT: u64 = 12;
    /// L3: a resting order trades.
    pub const FILL_EVENT: u64 = 13;
}

/// One hftbacktest feed event (`hftbacktest::types::Event`, 64 bytes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HbtEvent {
    /// Flags and event code.
    pub ev: u64,
    /// Exchange time, ns.
    pub exch_ts: i64,
    /// Local receive time, ns.
    pub local_ts: i64,
    /// Price.
    pub px: f64,
    /// Size.
    pub qty: f64,
    /// Order id.
    pub order_id: u64,
    /// Reserved, written as 0.
    pub ival: i64,
    /// Reserved, written as 0.
    pub fval: f64,
}

/// Size of one record.
pub const RECORD_LEN: usize = 64;

/// `NumPy` `descr` of the record, in hftbacktest's field order.
pub const DESCR: &str = "[('ev', '<u8'), ('exch_ts', '<i8'), ('local_ts', '<i8'), \
('px', '<f8'), ('qty', '<f8'), ('order_id', '<u8'), ('ival', '<i8'), ('fval', '<f8'), ]";

/// Convert a replay to hftbacktest events.
///
/// `start` is the book before the first event (the seeded book).
/// `feed_latency_ns` is added to the exchange time to get `local_ts`; pass
/// 0 to model latency inside hftbacktest instead.
pub fn convert(
    start: &Book,
    events: &[Event],
    scale: Scale,
    feed_latency_ns: i64,
) -> Vec<HbtEvent> {
    let px_div = 10f64.powi(i32::try_from(scale.px_decimals).unwrap_or(0));
    let sz_div = 10f64.powi(i32::try_from(scale.sz_decimals).unwrap_or(0));
    #[allow(clippy::cast_precision_loss)]
    let ev = |code: u64, side: Side, ts: u64, px: Px, sz: Sz, oid: u64| {
        let side = match side {
            Side::Bid => flags::BUY_EVENT,
            Side::Ask => flags::SELL_EVENT,
        };
        let exch_ts = i64::try_from(ts).unwrap_or(i64::MAX);
        HbtEvent {
            ev: flags::EXCH_EVENT | flags::LOCAL_EVENT | side | code,
            exch_ts,
            local_ts: exch_ts.saturating_add(feed_latency_ns),
            px: px.0 as f64 / px_div,
            qty: sz.0 as f64 / sz_div,
            order_id: oid,
            ival: 0,
            fval: 0.0,
        }
    };

    let mut out = Vec::with_capacity(start.len() + events.len() * 11 / 10);
    let t0 = events.first().map_or(0, |e| e.ts_ns);
    for side in [Side::Bid, Side::Ask] {
        for (px, _) in start.levels_best_first(side) {
            for (oid, sz) in start.level_orders(side, px) {
                out.push(ev(flags::ADD_ORDER_EVENT, side, t0, px, sz, oid));
            }
        }
    }
    // Orders the feed has already deleted because a fill or a resize left
    // them empty: their `remove` writes nothing.
    let mut deleted: FxHashSet<u64> = FxHashSet::default();
    // The depth changes of the current run of fills, and the run's block
    // and side.
    let mut depth: Vec<HbtEvent> = Vec::new();
    let mut run: Option<(u64, Side)> = None;
    for e in events {
        let mk = |code, sz| ev(code, e.side, e.ts_ns, e.px, sz, e.oid);
        let emptied = matches!(e.kind, EventKind::Remove { .. }) && deleted.contains(&e.oid);
        let continues = matches!(e.kind, EventKind::Fill { .. }) && run == Some((e.ts_ns, e.side));
        // The remove of an order a fill emptied writes nothing, so it does
        // not end a run either.
        if !continues && !emptied {
            out.append(&mut depth);
            run = None;
        }
        match e.kind {
            EventKind::Add { sz, .. } => out.push(mk(flags::ADD_ORDER_EVENT, sz)),
            EventKind::Fill { before, after } => {
                run = Some((e.ts_ns, e.side));
                out.push(mk(flags::FILL_EVENT, Sz(before.0.saturating_sub(after.0))));
                if after.0 == 0 {
                    depth.push(mk(flags::CANCEL_ORDER_EVENT, Sz(0)));
                    deleted.insert(e.oid);
                } else {
                    depth.push(mk(flags::MODIFY_ORDER_EVENT, after));
                }
            }
            EventKind::Resize { after, .. } => {
                if after.0 == 0 {
                    out.push(mk(flags::CANCEL_ORDER_EVENT, Sz(0)));
                    deleted.insert(e.oid);
                } else {
                    out.push(mk(flags::MODIFY_ORDER_EVENT, after));
                }
            }
            EventKind::Remove { .. } => {
                if !deleted.remove(&e.oid) {
                    out.push(mk(flags::CANCEL_ORDER_EVENT, Sz(0)));
                }
            }
        }
    }
    out.append(&mut depth);
    out
}

/// The `.npy` header for `n` records, laid out as hftbacktest writes it:
/// version 1.0, padded so the data starts on a 64-byte boundary (its
/// reader rejects anything else).
///
/// # Panics
///
/// Does not panic in practice: any `usize` shape gives a header under 256 bytes,
/// far below the 64 KiB a version 1.0 header allows.
pub fn npy_header(n: usize) -> Vec<u8> {
    let mut dict = format!("{{'descr': {DESCR}, 'fortran_order': False, 'shape': ({n}, )}}");
    let unpadded = 10 + dict.len() + 1;
    dict.extend(std::iter::repeat_n(
        ' ',
        unpadded.next_multiple_of(64) - unpadded,
    ));
    dict.push('\n');
    let len = u16::try_from(dict.len()).expect("header under 64 KiB");
    let mut h = b"\x93NUMPY\x01\x00".to_vec();
    h.extend_from_slice(&len.to_le_bytes());
    h.extend_from_slice(dict.as_bytes());
    h
}

/// Write events as an hftbacktest-readable `.npy` file.
///
/// # Errors
///
/// Returns any error from the writer.
pub fn write_npy<W: Write>(w: &mut W, events: &[HbtEvent]) -> io::Result<()> {
    w.write_all(&npy_header(events.len()))?;
    let mut rec = [0u8; RECORD_LEN];
    for e in events {
        for (i, word) in [
            e.ev.to_le_bytes(),
            e.exch_ts.to_le_bytes(),
            e.local_ts.to_le_bytes(),
            e.px.to_le_bytes(),
            e.qty.to_le_bytes(),
            e.order_id.to_le_bytes(),
            e.ival.to_le_bytes(),
            e.fval.to_le_bytes(),
        ]
        .into_iter()
        .enumerate()
        {
            rec[i * 8..i * 8 + 8].copy_from_slice(&word);
        }
        w.write_all(&rec)?;
    }
    Ok(())
}

/// Read a `.npy` file written by [`write_npy`] (or by hftbacktest with the
/// same record type). Checks the magic, version, `descr`, and alignment.
///
/// # Errors
///
/// Returns a description of the problem if the bytes are not a version 1.0 `.npy` with
/// this record layout, a 64-byte-aligned data start and a whole number of records.
pub fn read_npy(bytes: &[u8]) -> Result<Vec<HbtEvent>, String> {
    if bytes.len() < 10 || &bytes[..8] != b"\x93NUMPY\x01\x00" {
        return Err("not a version 1.0 .npy file".into());
    }
    let hlen = usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    let start = 10 + hlen;
    let header = bytes
        .get(10..start)
        .and_then(|h| std::str::from_utf8(h).ok())
        .ok_or("bad header")?;
    if !header.contains(&format!("'descr': {DESCR}")) {
        return Err(format!("unexpected descr in {header:?}"));
    }
    if start % 64 != 0 {
        return Err(format!("data starts at {start}, not 64-byte aligned"));
    }
    let data = &bytes[start..];
    if data.len() % RECORD_LEN != 0 {
        return Err("data is not a whole number of records".into());
    }
    let word = |r: &[u8], i: usize| -> [u8; 8] { r[i * 8..i * 8 + 8].try_into().unwrap() };
    Ok(data
        .chunks_exact(RECORD_LEN)
        .map(|r| HbtEvent {
            ev: u64::from_le_bytes(word(r, 0)),
            exch_ts: i64::from_le_bytes(word(r, 1)),
            local_ts: i64::from_le_bytes(word(r, 2)),
            px: f64::from_le_bytes(word(r, 3)),
            qty: f64::from_le_bytes(word(r, 4)),
            order_id: u64::from_le_bytes(word(r, 5)),
            ival: i64::from_le_bytes(word(r, 6)),
            fval: f64::from_le_bytes(word(r, 7)),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Class, RemoveReason};

    const BID: Side = Side::Bid;
    const ASK: Side = Side::Ask;

    fn ev(ts: u64, oid: u64, side: Side, px: i64, kind: EventKind) -> Event {
        Event {
            ts_ns: ts,
            block: None,
            seq: 0,
            oid,
            side,
            px: Px(px),
            kind,
            class: Class::Taker,
        }
    }

    fn add(oid: u64, side: Side, px: i64) -> Event {
        let kind = EventKind::Add {
            sz: Sz(100_000),
            insert_before: None,
        };
        ev(0, oid, side, px, kind)
    }

    fn fill(ts: u64, oid: u64, side: Side, px: i64, before: u64, after: u64) -> Event {
        let kind = EventKind::Fill {
            before: Sz(before),
            after: Sz(after),
        };
        ev(ts, oid, side, px, kind)
    }

    fn filled(ts: u64, oid: u64, side: Side, px: i64) -> Event {
        let kind = EventKind::Remove {
            reason: RemoveReason::Fill,
        };
        ev(ts, oid, side, px, kind)
    }

    /// Event code, order id and size of every converted event. Sizes have
    /// five decimals, so `Sz(100_000)` is 1.0.
    fn converted(events: &[Event]) -> Vec<(u64, u64, f64)> {
        convert(&Book::default(), events, Scale::perp(5), 0)
            .iter()
            .map(|e| (e.ev & 0xff, e.order_id, e.qty))
            .collect()
    }

    /// Audit finding 5: v0.1.1 wrote each depth change right after its
    /// fill. The first order's delete then moved hftbacktest's best bid to
    /// 99.9 before the fill there, so hftbacktest never saw that the sell
    /// had traded through 100.0.
    #[test]
    fn a_sweep_writes_its_fills_before_the_depth_changes() {
        // One sell takes all of the bid at 100.0 and 0.6 of the bid at 99.9.
        let events = [
            add(1, BID, 1000),
            add(2, BID, 999),
            fill(10, 1, BID, 1000, 100_000, 0),
            fill(10, 2, BID, 999, 100_000, 40_000),
            filled(10, 1, BID, 1000),
        ];
        let want = [
            (flags::ADD_ORDER_EVENT, 1, 1.0),
            (flags::ADD_ORDER_EVENT, 2, 1.0),
            (flags::FILL_EVENT, 1, 1.0),
            (flags::FILL_EVENT, 2, 0.6),
            // The emptied order is deleted once, here; its remove adds nothing.
            (flags::CANCEL_ORDER_EVENT, 1, 0.0),
            (flags::MODIFY_ORDER_EVENT, 2, 0.4),
        ];
        assert_eq!(converted(&events), want);
    }

    /// Fills are held back only inside one run: a change of side, another
    /// event or the end of the block writes the depth changes out first.
    #[test]
    fn a_run_of_fills_ends_with_its_side_its_block_or_another_event() {
        let events = [
            add(1, BID, 1000),
            add(2, BID, 999),
            add(3, ASK, 1010),
            add(4, ASK, 1011),
            // Block at t=10: a sell, then a buy.
            fill(10, 1, BID, 1000, 100_000, 0),
            fill(10, 3, ASK, 1010, 100_000, 50_000),
            // Block at t=20: a buy.
            fill(20, 3, ASK, 1010, 50_000, 0),
            // Block at t=30: a buy, an order placed, another buy.
            fill(30, 4, ASK, 1011, 100_000, 70_000),
            ev(30, 5, BID, 998, add(5, BID, 998).kind),
            fill(30, 4, ASK, 1011, 70_000, 0),
        ];
        let want = [
            (flags::ADD_ORDER_EVENT, 1, 1.0),
            (flags::ADD_ORDER_EVENT, 2, 1.0),
            (flags::ADD_ORDER_EVENT, 3, 1.0),
            (flags::ADD_ORDER_EVENT, 4, 1.0),
            (flags::FILL_EVENT, 1, 1.0),
            (flags::CANCEL_ORDER_EVENT, 1, 0.0),
            (flags::FILL_EVENT, 3, 0.5),
            (flags::MODIFY_ORDER_EVENT, 3, 0.5),
            (flags::FILL_EVENT, 3, 0.5),
            (flags::CANCEL_ORDER_EVENT, 3, 0.0),
            (flags::FILL_EVENT, 4, 0.3),
            (flags::MODIFY_ORDER_EVENT, 4, 0.7),
            (flags::ADD_ORDER_EVENT, 5, 1.0),
            (flags::FILL_EVENT, 4, 0.7),
            (flags::CANCEL_ORDER_EVENT, 4, 0.0),
        ];
        assert_eq!(converted(&events), want);
    }
    #[test]
    fn read_npy_says_why_it_rejects_a_file() {
        let event = HbtEvent {
            ev: flags::EXCH_EVENT | flags::BUY_EVENT | flags::ADD_ORDER_EVENT,
            exch_ts: 2,
            local_ts: 3,
            px: 4.5,
            qty: 0.25,
            order_id: 6,
            ival: 0,
            fval: 0.0,
        };
        let mut good = Vec::new();
        write_npy(&mut good, &[event]).unwrap();
        assert_eq!(read_npy(&good), Ok(vec![event]));
        let start = good.len() - RECORD_LEN;

        // Shorter than the fixed ten bytes, with or without the magic.
        for short in [&good[..0], &good[..7], &good[..9]] {
            assert_eq!(read_npy(short).unwrap_err(), "not a version 1.0 .npy file");
        }
        let mut version_2 = good.clone();
        version_2[6] = 2;
        assert_eq!(
            read_npy(&version_2).unwrap_err(),
            "not a version 1.0 .npy file"
        );
        // The header is cut off, at its start and one byte before its end.
        for cut in [10, start - 1] {
            assert_eq!(read_npy(&good[..cut]).unwrap_err(), "bad header");
        }
        // Another record type: the first field is no longer called `ev`.
        let mut other = good.clone();
        let at = other.windows(4).position(|w| w == b"'ev'").unwrap();
        other[at + 1] = b'x';
        assert!(
            read_npy(&other)
                .unwrap_err()
                .starts_with("unexpected descr")
        );
        // One byte of padding less, so the data starts at an odd offset.
        let mut shifted = good.clone();
        shifted.remove(start - 2);
        let header_len = u16::try_from(start - 11).unwrap();
        shifted[8..10].copy_from_slice(&header_len.to_le_bytes());
        assert_eq!(
            read_npy(&shifted).unwrap_err(),
            format!("data starts at {}, not 64-byte aligned", start - 1)
        );
        // A header alone is an empty file, and a cut record is an error.
        assert_eq!(read_npy(&good[..start]), Ok(Vec::new()));
        assert_eq!(
            read_npy(&good[..good.len() - 1]).unwrap_err(),
            "data is not a whole number of records"
        );
    }
}
