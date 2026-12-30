//! The two public texts of a test, read and written.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{FillTestError, Result};
use crate::book::Book;
use crate::event::Side;
use crate::num::{Px, Scale, Sz};
use crate::snapshot::decimal;

/// Prices and sizes are read in millionths, whatever the coin: a perp has
/// at most six decimals in either, so a test needs no scale of its own.
pub(super) const UNITS: Scale = Scale {
    px_decimals: 6,
    sz_decimals: 6,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Row {
    Add {
        oid: u64,
        side: Side,
        px: Px,
        sz: Sz,
        before: Option<u64>,
    },
    Cancel(u64),
    /// The matching passed over the order and canceled it, just before the
    /// trade in the next row.
    Skip(u64),
    Resize(u64, Sz),
    /// Size traded against resting orders of `side`.
    Take {
        side: Side,
        px: Px,
        sz: Sz,
        scheduled: bool,
    },
}

#[derive(Debug)]
pub(super) struct Block {
    pub(super) time_ns: u64,
    pub(super) rows: Vec<Row>,
}

#[derive(Debug)]
pub(super) struct Market {
    pub(super) start: Book,
    pub(super) blocks: Vec<Block>,
}

/// An order to simulate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ask {
    pub(super) id: u32,
    pub(super) side: Side,
    pub(super) px: Px,
    pub(super) sz: Sz,
    /// Block, and how many of its rows run first.
    pub(super) place: (usize, usize),
    /// Block its cancel arrives in.
    pub(super) cancel: Option<usize>,
}

/// One order's fills, as (block, size).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Fills(pub(super) Vec<(usize, Sz)>);

impl Fills {
    /// Add `sz` in `block`, joined with the last fill if it is the same block.
    pub(super) fn push(&mut self, block: usize, sz: Sz) {
        match self.0.last_mut() {
            Some((b, s)) if *b == block => s.0 += sz.0,
            _ => self.0.push((block, sz)),
        }
    }

    pub(super) fn to_json(&self, scale: Scale) -> Value {
        self.0
            .iter()
            .map(|&(block, sz)| json!([block, sz_text(sz, scale)]))
            .collect()
    }
}

pub(super) fn px_text(px: Px, scale: Scale) -> String {
    decimal(px.0.into(), scale.px_decimals)
}

pub(super) fn sz_text(sz: Sz, scale: Scale) -> String {
    decimal(sz.0.into(), scale.sz_decimals)
}

pub(super) fn side_text(side: Side) -> &'static str {
    match side {
        Side::Bid => "bid",
        Side::Ask => "ask",
    }
}

fn side(text: &str) -> Option<Side> {
    match text {
        "bid" => Some(Side::Bid),
        "ask" => Some(Side::Ask),
        _ => None,
    }
}

impl Row {
    pub(super) fn to_json(self, scale: Scale) -> Value {
        match self {
            Self::Add {
                oid,
                side,
                px,
                sz,
                before,
            } => {
                let mut row = vec![
                    json!("add"),
                    json!(oid),
                    json!(side_text(side)),
                    json!(px_text(px, scale)),
                    json!(sz_text(sz, scale)),
                ];
                row.extend(before.map(|o| json!(o)));
                Value::Array(row)
            }
            Self::Cancel(oid) => json!(["cancel", oid]),
            Self::Skip(oid) => json!(["cancel", oid, "skipped"]),
            Self::Resize(oid, sz) => json!(["resize", oid, sz_text(sz, scale)]),
            Self::Take {
                side,
                px,
                sz,
                scheduled,
            } => {
                let mut row = vec![
                    json!("take"),
                    json!(side_text(side)),
                    json!(px_text(px, scale)),
                    json!(sz_text(sz, scale)),
                ];
                row.extend(scheduled.then(|| json!("scheduled")));
                Value::Array(row)
            }
        }
    }

    fn read(row: &[Value]) -> Option<Self> {
        let text = |i: usize| row.get(i).and_then(Value::as_str);
        let oid = |i: usize| row.get(i).and_then(Value::as_u64);
        let px = |i| UNITS.parse_px(text(i)?).ok();
        let sz = |i| UNITS.parse_sz_exact(text(i)?).ok();
        Some(match (text(0)?, row.len()) {
            ("add", 5 | 6) => Self::Add {
                oid: oid(1)?,
                side: side(text(2)?)?,
                px: px(3)?,
                sz: sz(4)?,
                before: if row.len() == 6 { Some(oid(5)?) } else { None },
            },
            ("cancel", 2) => Self::Cancel(oid(1)?),
            ("cancel", 3) if text(2)? == "skipped" => Self::Skip(oid(1)?),
            ("resize", 3) => Self::Resize(oid(1)?, sz(2)?),
            ("take", 4 | 5) => Self::Take {
                side: side(text(1)?)?,
                px: px(2)?,
                sz: sz(3)?,
                scheduled: match row.get(4) {
                    None => false,
                    Some(v) if v == "scheduled" => true,
                    Some(_) => return None,
                },
            },
            _ => return None,
        })
    }
}

/// The first line of `market.jsonl`.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BookLine {
    pub(super) bids: Vec<(u64, String, String)>,
    pub(super) asks: Vec<(u64, String, String)>,
}

/// Any other line of `market.jsonl`.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BlockLine {
    pub(super) i: usize,
    pub(super) height: Option<u64>,
    pub(super) time_ns: u64,
    pub(super) events: Vec<Vec<Value>>,
}

/// A line of `orders.jsonl`.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AskLine {
    pub(super) id: u32,
    pub(super) side: String,
    pub(super) px: String,
    pub(super) sz: String,
    pub(super) place: (usize, usize),
    pub(super) cancel: Option<usize>,
}

fn bad(what: &str, line: usize) -> FillTestError {
    FillTestError::new(format!("{what}: line {} can't be read", line + 1))
}

pub(super) fn read_market(text: &str) -> Result<Market> {
    let what = "market.jsonl";
    let mut lines = text.lines().enumerate();
    let (_, first) = lines
        .next()
        .ok_or_else(|| FillTestError::new("market.jsonl is empty"))?;
    let opening: BookLine = serde_json::from_str(first).map_err(|_| bad(what, 0))?;
    let mut start = Book::default();
    for (side, orders) in [(Side::Bid, opening.bids), (Side::Ask, opening.asks)] {
        for (oid, px, sz) in orders {
            let px = UNITS.parse_px(&px).map_err(|_| bad(what, 0))?;
            let sz = UNITS.parse_sz_exact(&sz).map_err(|_| bad(what, 0))?;
            start
                .add(oid, side, px, sz, None)
                .map_err(|_| bad(what, 0))?;
        }
    }
    let mut blocks = Vec::new();
    for (n, line) in lines {
        let block: BlockLine = serde_json::from_str(line).map_err(|_| bad(what, n))?;
        if block.i != blocks.len() {
            return Err(bad(what, n));
        }
        blocks.push(Block {
            time_ns: block.time_ns,
            rows: block
                .events
                .iter()
                .map(|r| Row::read(r).ok_or_else(|| bad(what, n)))
                .collect::<Result<_>>()?,
        });
    }
    Ok(Market { start, blocks })
}

pub(super) fn read_orders(text: &str) -> Result<Vec<Ask>> {
    let what = "orders.jsonl";
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let a: AskLine = serde_json::from_str(line).map_err(|_| bad(what, n))?;
        if a.id as usize != n + 1 {
            return Err(bad(what, n));
        }
        out.push(Ask {
            id: a.id,
            side: side(&a.side).ok_or_else(|| bad(what, n))?,
            px: UNITS.parse_px(&a.px).map_err(|_| bad(what, n))?,
            sz: UNITS.parse_sz_exact(&a.sz).map_err(|_| bad(what, n))?,
            place: a.place,
            cancel: a.cancel,
        });
    }
    Ok(out)
}
