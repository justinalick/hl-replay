//! The order book at any block or time, rebuilt from verified data, and
//! written out: full L4 (every order, queue order kept) in the node's own
//! `compute-l4-snapshots` format, so [`crate::node::read_checkpoint`] reads
//! it back, or L2 (price, size, order count per level) as CSV.
//!
//! ```no_run
//! # use hyperghost::reconcile::Reconciled;
//! # fn f(window: Reconciled<'_>, scale: hyperghost::num::Scale) {
//! use hyperghost::snapshot::{At, book_at, write_l4};
//! let (book, stamp) = book_at(window, At::Block(1_260_155_000)).unwrap();
//! let mut out = std::fs::File::create("sol_1260155000.json").unwrap();
//! write_l4(&mut out, &book, "SOL", scale).unwrap();
//! # }
//! ```
//!
//! Only a [`Reconciled`] window can be rebuilt from, so every snapshot comes
//! from data that matched its checkpoints (node) or its order statuses and
//! trades (Oxford).

use std::fmt;
use std::io::{self, Write};

use crate::book::Book;
use crate::event::{Event, Side};
use crate::num::Scale;
use crate::reconcile::Reconciled;
use crate::replay::ReplayError;

/// Where to stop: the book after this block, or after every block at or
/// before this time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum At {
    /// Block height (node data).
    Block(u64),
    /// Block time, ns since the Unix epoch (any source).
    TimeNs(u64),
}

impl At {
    fn includes(self, e: &Event) -> Result<bool, SnapshotError> {
        Ok(match self {
            Self::Block(h) => e.block.ok_or(SnapshotError::NoHeights)? <= h,
            Self::TimeNs(t) => e.ts_ns <= t,
        })
    }
}

/// The last block a snapshot includes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// Its height, when the source has one.
    pub height: Option<u64>,
    /// Its block time, ns.
    pub ts_ns: u64,
}

/// Errors from rebuilding a book.
#[derive(Debug)]
pub enum SnapshotError {
    /// The source has no block heights (Oxford): ask by time.
    NoHeights,
    /// The replay failed.
    Replay(ReplayError),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHeights => write!(f, "this data has no block heights: ask by time"),
            Self::Replay(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SnapshotError {}

/// The book after every block up to `at`, and the last block it includes
/// (`None` if `at` is before the first block: the seeding book).
///
/// # Errors
///
/// [`SnapshotError::NoHeights`] for [`At::Block`] on data without heights.
pub fn book_at(window: Reconciled<'_>, at: At) -> Result<(Book, Option<Stamp>), SnapshotError> {
    book_at_unverified(window.into_replay(), at)
}

/// [`book_at`] on a replay nothing checked: for bindings that verified the
/// window when they loaded it, and for hand-built events in tests.
///
/// # Errors
///
/// As [`book_at`].
pub fn book_at_unverified(
    mut r: crate::replay::Replay<'_>,
    at: At,
) -> Result<(Book, Option<Stamp>), SnapshotError> {
    let stamp = advance_through_unverified(&mut r, at)?;
    Ok((r.into_book(), stamp))
}

/// Advance through all remaining blocks at or before the target without rewinding.
/// Returns the last block applied by this call, or None if no block was
/// applied. For a series, visit targets in ascending order and retain the
/// previous stamp through quiet intervals. Coverage is the caller's responsibility.
///
/// # Errors
/// As [`book_at_unverified`]. Discard the replay on error.
pub fn advance_through_unverified(
    r: &mut crate::replay::Replay<'_>,
    at: At,
) -> Result<Option<Stamp>, SnapshotError> {
    let mut stamp = None;
    while let Some(e) = r.events().get(r.position()) {
        if !at.includes(e)? {
            break;
        }
        match r.step() {
            Some(Ok(b)) => {
                stamp = Some(Stamp {
                    height: b.height,
                    ts_ns: b.ts_ns,
                });
            }
            Some(Err(e)) => return Err(SnapshotError::Replay(e)),
            None => break,
        }
    }
    Ok(stamp)
}

/// `v` scaled down by `10^decimals`, without trailing zeros, as the node
/// prints prices and sizes.
#[must_use]
pub fn decimal(v: i128, decimals: u32) -> String {
    let neg = v < 0;
    let v = v.unsigned_abs();
    let unit = 10_u128.pow(decimals);
    let (int, frac) = (v / unit, v % unit);
    let mut s = if neg {
        format!("-{int}")
    } else {
        int.to_string()
    };
    if frac > 0 {
        let f = format!("{frac:0width$}", width = decimals as usize);
        s.push('.');
        s.push_str(f.trim_end_matches('0'));
    }
    s
}

/// Write `book` as one coin of an `hl-node compute-l4-snapshots` file:
/// `[[coin, [bids, asks]]]`, best price first, each level in queue order.
/// Only the fields the book keeps are written (no user, time or order
/// type); [`crate::node::read_checkpoint`] reads it back exactly.
///
/// # Errors
///
/// The writer's I/O error.
pub fn write_l4(w: &mut impl Write, book: &Book, coin: &str, scale: Scale) -> io::Result<()> {
    let snap = book.snapshot();
    let coin_json = serde_json::to_string(coin).map_err(io::Error::other)?;
    write!(w, "[[{coin_json},[")?;
    for (i, (side, levels)) in [(Side::Bid, &snap.bids), (Side::Ask, &snap.asks)]
        .into_iter()
        .enumerate()
    {
        if i > 0 {
            write!(w, ",")?;
        }
        write!(w, "[")?;
        let tag = if side == Side::Bid { "B" } else { "A" };
        let mut first = true;
        for (px, orders) in levels {
            let px = decimal(i128::from(px.0), scale.px_decimals);
            for (oid, sz) in orders {
                if !first {
                    write!(w, ",")?;
                }
                first = false;
                write!(
                    w,
                    r#"{{"coin":{coin_json},"side":"{tag}","limitPx":"{px}","sz":"{}","oid":{oid},"isTrigger":false}}"#,
                    decimal(i128::from(sz.0), scale.sz_decimals)
                )?;
            }
        }
        write!(w, "]")?;
    }
    writeln!(w, "]]]")
}

/// One L2 level: price, total size, number of orders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct L2Level {
    /// Side.
    pub side: Side,
    /// Price.
    pub px: crate::num::Px,
    /// Total size.
    pub sz: crate::num::Sz,
    /// Orders at the level.
    pub orders: u32,
}

/// The best `depth` levels per side (bids then asks, best first).
#[must_use]
pub fn l2(book: &Book, depth: usize) -> Vec<L2Level> {
    let mut out = Vec::new();
    for side in [Side::Bid, Side::Ask] {
        out.extend(
            book.levels_best_first(side)
                .take(depth)
                .map(|(px, l)| L2Level {
                    side,
                    px,
                    sz: crate::num::Sz(l.total),
                    orders: l.count,
                }),
        );
    }
    out
}

/// Write [`l2`] as CSV: `side,px,sz,orders`, prices and sizes in coin
/// units.
///
/// # Errors
///
/// The writer's I/O error.
pub fn write_l2_csv(w: &mut impl Write, book: &Book, depth: usize, scale: Scale) -> io::Result<()> {
    writeln!(w, "side,px,sz,orders")?;
    for l in l2(book, depth) {
        writeln!(
            w,
            "{},{},{},{}",
            if l.side == Side::Bid { "bid" } else { "ask" },
            decimal(i128::from(l.px.0), scale.px_decimals),
            decimal(i128::from(l.sz.0), scale.sz_decimals),
            l.orders
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::decimal;

    #[test]
    fn decimals_print_like_the_node() {
        assert_eq!(decimal(538_620, 4), "53.862");
        assert_eq!(decimal(1_000, 2), "10");
        assert_eq!(decimal(5, 2), "0.05");
        assert_eq!(decimal(0, 3), "0");
        assert_eq!(decimal(-150, 2), "-1.5");
    }
}
