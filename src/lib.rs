//! hyperghost: an execution simulator for Hyperliquid's L4 order book.
//!
//! The pipeline, one module per stage:
//!
//! 1. [`oxford`]: parse the Oxford L4 dataset (54-byte order statuses, JSON
//!    book diffs and JSON trades) and join the three streams into
//!    timestamped [`Event`]s, with a seed of the orders resting before the
//!    data starts.
//! 2. [`reconcile`]: replay with book invariants at every block and
//!    cross-stream checks on every event. Everything downstream refuses
//!    unverified data.
//! 3. [`replay`]: deterministic replay, one block at a time. Inside a block
//!    the events follow Hyperliquid's sort: ALO placements, then cancels,
//!    then GTC and IOC orders, with a modify sorted by the order it places.
//!    The hot path ([`Book::apply`]) does not allocate.
//! 4. [`sim`]: hypothetical orders with exact queue position and latency in
//!    blocks, validated against every historical trade.
//! 5. [`study`] and [`hftbacktest`]: the cancels-before-takers study, and
//!    export to hftbacktest's L3 feed format. [`queue_value`]: what a place
//!    in the queue is worth. [`latency`]: how fast makers react, and what
//!    each extra block of latency costs a fixed quoter.
//!    [`order_latency`]: your own latency in blocks, measured from your
//!    order log and node files, for the simulator's setting.
//!
//! ```
//! use std::num::NonZeroU64;
//! use std::path::Path;
//!
//! use hyperghost::oxford::{self, diff::parse_diffs};
//! use hyperghost::reconcile::verified_replay;
//! use hyperghost::replay::ReplayConfig;
//! use hyperghost::sim::{SimConfig, Simulator, Tif};
//! use hyperghost::{Scale, Side, Sz};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let dir = Path::new("tests/fixtures/oxford");
//! let scale = Scale::for_coin("BTC").unwrap();
//! let statuses = oxford::parse_statuses(&oxford::read_gz(
//!     &dir.join("btc_20251201_00_order_statuses.bin.gz"),
//! )?)?;
//! let diffs = parse_diffs(
//!     &oxford::read_gz(&dir.join("btc_20251201_00_book_diffs.jsonl.gz"))?,
//!     "BTC",
//!     scale,
//! )?;
//! let trades = oxford::parse_trades(
//!     &oxford::read_gz(&dir.join("btc_20251201_00_trades.jsonl.gz"))?,
//!     "BTC",
//!     scale,
//! )?;
//! let joined = oxford::join(&diffs, &statuses, &trades, scale);
//! let window = verified_replay(&joined, &statuses, scale, ReplayConfig::default())?; // fails on any inconsistency
//!
//! let cfg = SimConfig { latency: NonZeroU64::new(2).unwrap(), ..SimConfig::default() };
//! let mut sim = Simulator::verified(window, cfg).with_order_rules(scale); // reject what Hyperliquid rejects
//! let bid = sim.book().best_bid().unwrap();
//! let id = sim.submit(Side::Bid, bid, Sz(100), Tif::Alo); // 0.001 BTC at the touch
//! while let Some(block) = sim.step() {
//!     block?;
//!     if sim.order(id).filled.0 > 0 {
//!         break;
//!     }
//! }
//! println!("{:?}, queue: {:?}", sim.order(id), sim.queue_position(id));
//! # Ok(())
//! # }
//! ```
//!
//! Design and decisions: `DESIGN.md`. Milestones: `ROADMAP.md`.

// The command line (`cli`) was the binary and names this crate by name.
extern crate self as hyperghost;

#[cfg(feature = "tools")]
pub mod benchmark;
pub mod book;
pub mod check;
#[cfg(feature = "cli")]
pub mod cli;
pub mod clip;
pub mod delays;
pub mod event;
pub mod execution_cost;
pub mod extract;
pub mod fidelity;
pub mod fill_test;
pub mod hftbacktest;
pub mod latency;
pub mod levels;
pub mod live;
#[cfg(feature = "tools")]
pub mod manifest;
pub mod market;
pub mod monitor;
pub mod multi;
pub mod order_latency;

#[cfg(all(unix, feature = "server"))]
pub mod native;
pub mod node;
pub mod num;
mod oidmap;
pub mod own;
pub mod oxford;
pub mod predict;
mod price_index;
pub mod priority;
pub mod queue_value;
pub mod reconcile;
pub mod relabel;
pub mod replay;
#[cfg(feature = "tools")]
pub mod review;
#[cfg(feature = "server")]
pub mod server;
pub mod sim;
pub mod snapshot;
pub mod source;
pub mod strategy;
pub mod study;
pub mod toxicity;
mod unpack;

pub use book::{Book, BookError, Snapshot};
pub use event::{Class, Event, EventKind, RemoveReason, Side};
pub use market::{Market, Markets};
pub use multi::MultiReplay;

pub use num::{OrderRuleError, Px, Scale, Sz};
