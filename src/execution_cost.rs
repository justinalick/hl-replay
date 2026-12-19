//! Read-only execution costs. All capacity and budget decisions use ticks × lots.
use crate::{Book, Scale, Side, snapshot::decimal};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Snapshot input. The two sides contain decimal (price, base size) strings.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Depth {
    /// Exchange symbol.
    pub market: String,
    /// Perpetual size precision.
    pub sz_decimals: u32,
    /// Observation time on the source clock.
    pub time_ns: Option<String>,
    /// Bid levels.
    pub bids: Vec<(String, String)>,
    /// Ask levels.
    pub asks: Vec<(String, String)>,
}

/// A single constraint on displayed liquidity, before fees.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// buy or sell
    pub side: String,
    /// Base quantity or an alternative quote budget.
    pub size: Option<String>,
    /// Buy only.
    pub quote_budget: Option<String>,
    /// Absolute price protection.
    pub limit: Option<String>,
    /// Alternative distance from midpoint in whole basis points.
    pub limit_bps: Option<u32>,
    /// Taker rate in basis points.
    #[serde(default)]
    pub fee_bps: f64,
}

/// Fixed, synthetic depth for the installed demo.
pub const DEMO: &str = r#"{"market":"SOL","sz_decimals":2,"bids":[["99.99","150"],["99.95","400"],["99.80","500"]],"asks":[["100.01","100"],["100.05","200"],["100.20","300"]]}"#;

/// Decode a local depth file and walk its aggregate levels.
///
/// # Errors
/// Reject malformed inputs, unsupported scales, crossed books and off-grid quantities.
pub fn snapshot(input: &str, request: &Request) -> Result<Value, String> {
    let d: Depth = serde_json::from_str(input).map_err(|_| "invalid depth JSON")?;
    if d.market.trim().is_empty()
        || d.sz_decimals > 6
        || d.time_ns
            .as_ref()
            .is_some_and(|t| t.parse::<u64>().is_err())
    {
        return Err("invalid market, timestamp or size decimals".into());
    }
    let scale = Scale::perp(d.sz_decimals);
    let n = d.bids.len() + d.asks.len();
    let mut book = Book::with_capacity(n.max(1), n.max(1));
    let mut id = 0;
    for (side, levels) in [(Side::Bid, d.bids), (Side::Ask, d.asks)] {
        for (p, q) in levels {
            let px = scale.parse_px(&p).map_err(|_| "invalid depth price")?;
            let sz = scale.parse_sz(&q).map_err(|_| "invalid depth size")?;
            if px.0 <= 0 || sz.0 == 0 || book.level(side, px).is_some() {
                return Err("nonpositive or duplicate depth level".into());
            }
            id += 1;
            book.add(id, side, px, sz, None).map_err(|_| "bad depth")?;
        }
    }
    let mut report = walk(&book, scale, request)?;
    report["market"] = json!(d.market);
    report["time_ns"] = json!(d.time_ns);
    Ok(report)
}

/// Walk a fixed book without affecting it. Prices, sizes and notionals are decimal strings.
/// Only derived ratios and fee estimates are floating point.
///
/// # Errors
/// Returns an error for ambiguous inputs, invalid grids, crossed depth or overflow.
#[allow(clippy::cast_precision_loss)]
pub fn walk(book: &Book, scale: Scale, r: &Request) -> Result<Value, String> {
    let constraints = validate(book, scale, r)?;
    let Constraints {
        buy,
        lots,
        budget,
        mid2,
        ..
    } = constraints;
    let (state, curve) = consume(book, r, &constraints)?;
    let Walk {
        filled,
        gross,
        count,
        last,
        touch,
        stop,
    } = state;
    let sign = if buy { 1.0 } else { -1.0 };
    let pd = scale.px_decimals;
    let sd = scale.sz_decimals;
    let vwap = (filled > 0).then(|| gross as f64 / filled as f64);
    let cost = |reference: Option<f64>| {
        vwap.zip(reference)
            .map(|(v, m)| 10000. * sign * (v - m) / m)
    };

    let report = CostReport {
        schema: 1,
        basis: "displayed_snapshot",
        side: &r.side,
        stop: stop.unwrap_or("depth"),
        levels: count,
        requested_size: r.size.as_deref(),
        quote_budget: r.quote_budget.as_deref(),
        filled: decimal(filled, sd),
        remaining_size: lots.map(|v| decimal(v - filled, sd)),
        remaining_budget: budget.map(|v| decimal(v - gross, 6)),
        quote: decimal(gross, 6),
        fee_quote: gross as f64 / 1e10 * r.fee_bps,
        fee_bps: r.fee_bps,
        mid: mid2.map(|m| decimal(5 * m, pd + 1)),
        touch: touch.map(|v| decimal(v, pd)),
        last: last.map(|v| decimal(v, pd)),
        vwap: vwap.map(|v| v / 10u64.pow(pd) as f64),
        cost_mid_bps: cost(mid2.map(|m| m as f64 / 2.)),
        cost_touch_bps: cost(touch.map(|p| p as f64)),
        capacity_from_mid: mid2.map(|_| bands(curve, sd)),
    };
    serde_json::to_value(report).map_err(|_| "cannot serialize walk".into())
}

fn validate(book: &Book, scale: Scale, r: &Request) -> Result<Constraints, String> {
    if scale.sz_decimals > 6 || scale.px_decimals != 6 - scale.sz_decimals {
        return Err("expected a perp scale".into());
    }
    let buy = match r.side.as_str() {
        "buy" => true,
        "sell" => false,
        _ => return Err("expected buy or sell".into()),
    };
    if !r.fee_bps.is_finite()
        || r.fee_bps.abs() > 10000.
        || r.limit_bps.is_some_and(|b| b > 10000)
        || (r.limit.is_some() && r.limit_bps.is_some())
    {
        return Err("invalid fee or limit".into());
    }
    let (lots, budget) = match (&r.size, &r.quote_budget) {
        (Some(v), None) => (
            Some(i128::from(
                scale.parse_sz(v).map_err(|_| "invalid base size")?.0,
            )),
            None,
        ),
        (None, Some(v)) if buy => (
            None,
            Some(i128::from(
                Scale::perp(6)
                    .parse_sz(v)
                    .map_err(|_| "invalid quote budget")?
                    .0,
            )),
        ),
        _ => return Err("give size or a buy quote budget, exclusively".into()),
    };
    if lots == Some(0) || budget == Some(0) {
        return Err("expected positive amount".into());
    }
    let mid2 = book
        .best_bid()
        .zip(book.best_ask())
        .map(|(b, a)| {
            if b >= a {
                Err("crossed or locked book")
            } else {
                Ok(i128::from(b.0) + i128::from(a.0))
            }
        })
        .transpose()?;
    let limit = r
        .limit
        .as_ref()
        .map(|x| {
            scale
                .parse_px(x)
                .map(|p| i128::from(p.0))
                .map_err(|_| "invalid limit")
        })
        .transpose()?;
    if limit == Some(0) || (r.limit_bps.is_some() && mid2.is_none()) {
        return Err("positive limit or two-sided bps reference required".into());
    }
    let constraints = Constraints {
        buy,
        lots,
        budget,
        mid2,
        limit,
    };
    Ok(constraints)
}

#[derive(Serialize)]
struct CostReport<'a> {
    schema: u8,
    basis: &'static str,
    side: &'a str,
    stop: &'static str,
    levels: usize,
    requested_size: Option<&'a str>,
    quote_budget: Option<&'a str>,
    filled: String,
    remaining_size: Option<String>,
    remaining_budget: Option<String>,
    quote: String,
    fee_quote: f64,
    fee_bps: f64,
    mid: Option<String>,
    touch: Option<String>,
    last: Option<String>,
    vwap: Option<f64>,
    cost_mid_bps: Option<f64>,
    cost_touch_bps: Option<f64>,
    capacity_from_mid: Option<Vec<Band>>,
}

#[derive(Serialize)]
struct Band {
    bps: u32,
    size: String,
    quote: String,
}
type Curve = [(u32, i128, i128); 4];
fn bands(curve: Curve, sd: u32) -> Vec<Band> {
    curve
        .into_iter()
        .map(|(bps, q, v)| Band {
            bps,
            size: decimal(q, sd),
            quote: decimal(v, 6),
        })
        .collect()
}
#[derive(Default)]
struct Walk {
    filled: i128,
    gross: i128,
    count: usize,
    last: Option<i128>,
    touch: Option<i128>,
    stop: Option<&'static str>,
}
struct Constraints {
    buy: bool,
    lots: Option<i128>,
    budget: Option<i128>,
    mid2: Option<i128>,
    limit: Option<i128>,
}

fn consume(book: &Book, r: &Request, constraints: &Constraints) -> Result<(Walk, Curve), String> {
    let Constraints {
        buy,
        lots,
        budget,
        mid2,
        limit,
    } = *constraints;
    let sign = if buy { 1i128 } else { -1 };
    let inside =
        |p: i128, b: u32| mid2.is_some_and(|m| sign * (2 * p - m) * 10000 <= m * i128::from(b));
    let mut curve = [(1, 0i128, 0i128), (5, 0, 0), (10, 0, 0), (25, 0, 0)];
    let mut state = Walk::default();

    for (px, level) in book.levels_best_first(if buy { Side::Ask } else { Side::Bid }) {
        let p = i128::from(px.0);
        if p <= 0 {
            return Err("invalid book price".into());
        }
        if level.total == 0 {
            continue;
        }
        state.touch.get_or_insert(p);
        let q = i128::from(level.total);
        for (bp, size, value) in &mut curve {
            if inside(p, *bp) {
                *size += q;
                *value = value.checked_add(p * q).ok_or("depth overflow")?;
            }
        }
        if state.stop.is_some() {
            continue;
        }
        if limit.is_some_and(|v| sign * (p - v) > 0) || r.limit_bps.is_some_and(|b| !inside(p, b)) {
            state.stop = Some("limit");
            continue;
        }
        let take = lots
            .map_or_else(
                || (budget.unwrap_or_default() - state.gross) / p,
                |n| n - state.filled,
            )
            .min(q);
        if take > 0 {
            state.gross = state
                .gross
                .checked_add(p * take)
                .ok_or("notional overflow")?;
            state.filled += take;
            state.count += 1;
            state.last = Some(p);
        }
        if lots == Some(state.filled) || budget == Some(state.gross) {
            state.stop = Some("complete");
        } else if budget.is_some_and(|v| v - state.gross < p) {
            state.stop = Some("lot_rounding");
        }
    }
    Ok((state, curve))
}
