//! A fill test for any simulator (`docs/fill-test.md`).
//!
//! [`make()`] turns a verified recording into three texts: the market with a
//! sample of real orders taken out, the list of those orders, and what each
//! of them really traded. The trades that hit the orders stay in the market,
//! as "takers traded this much at this price", with no word on who was hit.
//! A simulator in any language reads the first two and says what filled;
//! [`score`] compares that with the answers.
//!
//! [`solve`] is the reference: plain price-time priority over the two public
//! texts. [`make()`] refuses to return a test it can't solve. [`simulate`]
//! puts the same question to this crate's own [`crate::sim::Simulator`].

mod make;
mod market;
mod run;
mod score;

use std::fmt;

pub use make::{Options, make};
pub use run::{simulate, solve};
pub use score::{Score, score};

/// The three texts of a test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FillTest {
    /// `market.jsonl`: the opening book, then one line per block.
    pub market: String,
    /// `orders.jsonl`: the orders to simulate, one per line.
    pub orders: String,
    /// `answers.json`: what each order traded, and the group it is in.
    pub answers: String,
}

/// Why a test could not be made, read or scored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FillTestError(String);

impl FillTestError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for FillTestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FillTestError {}

type Result<T> = std::result::Result<T, FillTestError>;
