//! Read-only execution costs. All capacity and budget decisions use ticks × lots.
use crate::{Book, Scale, Side, snapshot::decimal};
use serde::Deserialize;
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
            let sz = scale.parse_sz_exact(&q).map_err(|_| "invalid depth size")?;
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

struct Constraints {
    buy: bool,
    lots: Option<i128>,
    budget: Option<i128>,
    limit: Option<i128>,
}

impl Request {
    /// Validate a request independently of book state. A basis-point cap
    /// still needs a two-sided book when the request is priced.
    ///
    /// # Errors
    /// Returns an error on invalid sides, scales, grids, fees or constraints.
    pub fn validate(&self, scale: Scale) -> Result<(), String> {
        constraints(scale, self).map(|_| ())
    }
}

fn constraints(scale: Scale, r: &Request) -> Result<Constraints, String> {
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
                scale.parse_sz_exact(v).map_err(|_| "invalid base size")?.0,
            )),
            None,
        ),
        (None, Some(v)) if buy => (
            None,
            Some(i128::from(
                Scale::perp(6)
                    .parse_sz_exact(v)
                    .map_err(|_| "invalid quote budget")?
                    .0,
            )),
        ),
        _ => return Err("give size or a buy quote budget, exclusively".into()),
    };
    if lots == Some(0) || budget == Some(0) {
        return Err("expected positive amount".into());
    }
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
    if limit == Some(0) {
        return Err("positive limit or two-sided bps reference required".into());
    }
    Ok(Constraints {
        buy,
        lots,
        budget,
        limit,
    })
}

/// Walk a fixed book without affecting it. Prices, sizes and notionals are decimal strings.
/// Only derived ratios and fee estimates are floating point.
///
/// # Errors
/// Returns an error for ambiguous inputs, invalid grids, crossed depth or overflow.
#[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
pub fn walk(book: &Book, scale: Scale, r: &Request) -> Result<Value, String> {
    let Constraints {
        buy,
        lots,
        budget,
        limit,
    } = constraints(scale, r)?;
    let (bid, ask) = (book.best_bid(), book.best_ask());
    if bid.is_some_and(|p| p.0 <= 0) || ask.is_some_and(|p| p.0 <= 0) {
        return Err("invalid book price".into());
    }
    let mid2 = bid
        .zip(ask)
        .map(|(b, a)| {
            if b >= a {
                Err("crossed or locked book")
            } else {
                Ok(i128::from(b.0) + i128::from(a.0))
            }
        })
        .transpose()?;
    if r.limit_bps.is_some() && mid2.is_none() {
        return Err("positive limit or two-sided bps reference required".into());
    }
    let sign = if buy { 1i128 } else { -1 };
    let inside =
        |p: i128, b: u32| mid2.is_some_and(|m| sign * (2 * p - m) * 10000 <= m * i128::from(b));
    let mut curve = [(1, 0i128, 0i128), (5, 0, 0), (10, 0, 0), (25, 0, 0)];
    let (mut filled, mut gross, mut count, mut last, mut touch) = (0i128, 0i128, 0, None, None);
    let mut stop = "depth";
    for (px, level) in book.levels_best_first(if buy { Side::Ask } else { Side::Bid }) {
        let p = i128::from(px.0);
        if p <= 0 {
            return Err("invalid book price".into());
        }
        if level.total == 0 {
            continue;
        }
        touch.get_or_insert(p);
        let q = i128::from(level.total);
        for (bp, size, value) in &mut curve {
            if inside(p, *bp) {
                *size += q;
                *value = value.checked_add(p * q).ok_or("depth overflow")?;
            }
        }
        if stop != "depth" {
            continue;
        }
        if limit.is_some_and(|v| sign * (p - v) > 0) || r.limit_bps.is_some_and(|b| !inside(p, b)) {
            stop = "limit";
            continue;
        }
        let take = lots
            .map_or_else(|| (budget.unwrap_or_default() - gross) / p, |n| n - filled)
            .min(q);
        if take > 0 {
            gross = gross.checked_add(p * take).ok_or("notional overflow")?;
            filled += take;
            count += 1;
            last = Some(p);
        }
        if lots == Some(filled) || budget == Some(gross) {
            stop = "complete";
        } else if budget.is_some_and(|v| v - gross < p) {
            stop = "lot_rounding";
        }
    }
    let pd = scale.px_decimals;
    let sd = scale.sz_decimals;
    let vwap = (filled > 0).then_some(gross as f64 / filled as f64);
    let cost = |reference2: Option<i128>| {
        // Subtract notionals in half ticks before rounding. Doubled prices
        // and filled lots each fit u64, so their product fits u128. On an
        // uncrossed book buys pay at least either reference and sells at most.
        let base = reference2?.unsigned_abs() * filled.unsigned_abs();
        (base > 0).then(|| {
            let shortfall = (2 * gross.unsigned_abs()).abs_diff(base);
            10_000. * shortfall as f64 / base as f64
        })
    };
    let bands: Vec<_> = curve
        .into_iter()
        .map(|(b, q, v)| json!({"bps":b,"size":decimal(q,sd),"quote":decimal(v,6)}))
        .collect();
    Ok(
        json!({"schema":1,"basis":"displayed_snapshot","side":r.side,"stop":stop,"levels":count,
        "requested_size":r.size,"quote_budget":r.quote_budget,"filled":decimal(filled,sd),
        "remaining_size":lots.map(|v|decimal(v-filled,sd)),"remaining_budget":budget.map(|v|decimal(v-gross,6)),
        "quote":decimal(gross,6),"fee_quote":gross as f64/1e10*r.fee_bps,"fee_bps":r.fee_bps,
        "mid":mid2.map(|m|decimal(5*m,pd+1)),"touch":touch.map(|v|decimal(v,pd)),
        "last":last.map(|v|decimal(v,pd)),"vwap":vwap.map(|v|v/10u64.pow(pd) as f64),
        "cost_mid_bps":cost(mid2),"cost_touch_bps":cost(touch.map(|p|2*p)),
        "capacity_from_mid":mid2.map(|_|bands)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_level_cost_preserves_half_ticks_at_wide_prices() {
        // All four prices fit exactly in f64. The midpoint and both VWAPs
        // fall between adjacent floats. Each walk costs $1 vs touch, $2 vs mid.
        let book = r#"{"market":"X","sz_decimals":6,
            "bids":[["4503599627370498","1"],["4503599627370497","1"]],
            "asks":[["4503599627370499","1"],["4503599627370500","1"]]}"#;
        for side in ["sell", "buy"] {
            let request = serde_json::from_value(json!({"side": side, "size": "2"})).unwrap();
            let report = snapshot(book, &request).unwrap();
            assert_eq!(report["mid"], "4503599627370498.5");
            for (reference, field, expected) in
                [("touch", "cost_touch_bps", 1.), ("mid", "cost_mid_bps", 2.)]
            {
                let px = report[reference].as_str().unwrap().parse::<f64>().unwrap();
                let cost = report[field].as_f64().unwrap() * 2. * px / 10_000.;
                assert!((cost - expected).abs() < 1e-12, "{report}");
            }
        }
    }

    #[test]
    fn doubled_reference_notional_can_exceed_i128() {
        let book = r#"{"market":"X","sz_decimals":6,
            "bids":[["9223372036854775806","1"]],
            "asks":[["9223372036854775807","18446744073709.551615"]]}"#;
        let request = serde_json::from_value(json!({
            "side": "buy", "size": "18446744073709.551615"
        }))
        .unwrap();
        let report = snapshot(book, &request).unwrap();
        assert_eq!(report["cost_touch_bps"], 0.);
        assert!(report["cost_mid_bps"].as_f64().unwrap() > 0.);
    }
}
