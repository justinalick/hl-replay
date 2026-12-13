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
    /// Canceled at its owner's request: a cancel, the cancel half of a
    /// modify, or a scheduled cancel.
    Cancel,
    /// Canceled by the exchange while matching or settling (margin,
    /// self-trade, reduce-only, a filled sibling, liquidation and the
    /// like); carries the source status id.
    SystemCancel(u8),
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

/// Where the action behind an event runs inside its batch (DESIGN.md S2
/// and section 7).
///
/// Hyperliquid sorts the actions of a batch into three categories: actions
/// that send no GTC or IOC order, then cancels, then actions that send a
/// GTC or IOC order. A modify is sorted by the order it places. What the
/// exchange runs on its own is not a user action: in the data, scheduled
/// cancels and TWAP slices come before every sorted action of their block.
/// A side effect of an action (the removal of an order it filled, an order
/// the matching engine cancels or clips while running it) carries the
/// action's class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// Run by the exchange at the head of a block: scheduled cancels and
    /// TWAP slice executions.
    Lead = 0,
    /// Category 1: post-only (ALO) placements, and both halves of a modify
    /// that places one.
    Maker = 1,
    /// Category 2: user cancels.
    Cancel = 2,
    /// Category 3: GTC and IOC orders, both halves of a modify that places
    /// one, and the fills they cause.
    Taker = 3,
}

impl Class {
    /// The four classes in the order they run inside a batch.
    pub const ORDER: [Self; 4] = [Self::Lead, Self::Maker, Self::Cancel, Self::Taker];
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
    /// Where the action behind the event runs inside its batch.
    pub class: Class,
}
