//! Format-agnostic book events (DESIGN.md section 4).

use crate::num::{Px, Sz};

/// Book side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// Buy side.
    Bid,
    /// Sell side.
    Ask,
}

/// Why an order left the book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoveReason {
    /// Fully filled.
    Fill,
    /// Canceled by the user or by the exchange; carries the source status id.
    Cancel(u8),
    /// No status available (formats without one).
    Unknown,
}

/// What happened to the book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// Order rests on the book. `insert_before` is set only by node data
    /// with ALO priority (DESIGN.md D7); Oxford data never sets it.
    Add {
        /// Resting size.
        sz: Sz,
        /// Oid of the order this one is placed directly in front of.
        insert_before: Option<u64>,
    },
    /// Partial fill of a resting order: a trade.
    Fill {
        /// Size before this fill.
        before: Sz,
        /// Size after this fill.
        after: Sz,
    },
    /// Size cut that is not a trade, such as a reduce-only order clipped to
    /// the position. Applied like a fill but never fills anyone.
    Resize {
        /// Size before.
        before: Sz,
        /// Size after.
        after: Sz,
    },
    /// Order left the book.
    Remove {
        /// Reason, from the joined status.
        reason: RemoveReason,
    },
}

/// Hyperliquid's in-batch category for the action behind an event
/// (DESIGN.md S2): actions that send no GTC or IOC order run first, then
/// cancels, then actions that send a GTC or IOC order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// Category 1: ALO (post-only) placements.
    Maker = 1,
    /// Category 2: user cancels.
    Cancel = 2,
    /// Category 3: GTC and IOC orders and the fills and removals they cause.
    Taker = 3,
}

/// One change to one coin's book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Block time in ns (joined or inherited, DESIGN.md section 5).
    pub ts_ns: u64,
    /// Block height when the format has it.
    pub block: Option<u64>,
    /// Position in the source stream.
    pub seq: u64,
    /// Order id.
    pub oid: u64,
    /// Side.
    pub side: Side,
    /// Price.
    pub px: Px,
    /// Change.
    pub kind: EventKind,
    /// In-batch category of the action behind the event.
    pub class: Class,
}
