//! hl-replay: an execution simulator for Hyperliquid's L4 order book.
//!
//! M1 scope: a format-agnostic event type, the Oxford L4 parsers and stream
//! join, an order-ID keyed book with FIFO levels, and reconciliation checks.
//! See DESIGN.md and ROADMAP.md.

pub mod book;
pub mod event;
pub mod hftbacktest;
pub mod levels;
pub mod num;
pub mod oxford;
pub mod reconcile;
pub mod replay;
pub mod sim;
pub mod study;

pub use book::{Book, BookError, Snapshot};
pub use event::{Class, Event, EventKind, RemoveReason, Side};
pub use num::{Px, Scale, Sz};
