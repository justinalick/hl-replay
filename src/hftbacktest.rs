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
//! - `Fill`: `FILL_EVENT` with the traded size, then `MODIFY_ORDER_EVENT`
//!   with the size left, or `CANCEL_ORDER_EVENT` when nothing is left (the
//!   later `remove` diff is then dropped). hftbacktest's L3 exchange model
//!   uses `FILL_EVENT` to fill backtest orders queued behind the filled
//!   order but does not change depth on it, hence the second event;
//! - `Resize`: `MODIFY_ORDER_EVENT` (a smaller size keeps queue priority in
//!   hftbacktest, as on Hyperliquid);
//! - `Remove`: `CANCEL_ORDER_EVENT`.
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
    let mut deleted: FxHashSet<u64> = FxHashSet::default();
    for e in events {
        let mk = |code, sz| ev(code, e.side, e.ts_ns, e.px, sz, e.oid);
        match e.kind {
            EventKind::Add { sz, .. } => out.push(mk(flags::ADD_ORDER_EVENT, sz)),
            EventKind::Fill { before, after } => {
                out.push(mk(flags::FILL_EVENT, Sz(before.0.saturating_sub(after.0))));
                if after.0 == 0 {
                    out.push(mk(flags::CANCEL_ORDER_EVENT, Sz(0)));
                    deleted.insert(e.oid);
                } else {
                    out.push(mk(flags::MODIFY_ORDER_EVENT, after));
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
