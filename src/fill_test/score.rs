//! Compare a simulator's fills with the real ones.

use serde::Deserialize;
use serde_json::{Value, json};

use super::market::{UNITS, read_orders, sz_text};
use super::{FillTestError, Result};
use crate::num::Sz;

/// Names of the three groups, in the order they are picked.
pub(super) const GROUPS: [&str; 3] = ["filled", "passed_over", "untouched"];

#[derive(Deserialize)]
struct Answers {
    schema: u32,
    blocks: usize,
    #[serde(rename = "answers")]
    orders: Vec<Answer>,
}

#[derive(Deserialize)]
struct Answer {
    id: u32,
    group: String,
    end: Option<usize>,
    fills: Vec<(usize, String)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    id: u32,
    fills: Vec<(usize, String)>,
}

/// Counts for the orders that traded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filled {
    /// Orders asked.
    pub orders: usize,
    /// Orders the simulator filled at all, in time.
    pub found: usize,
    /// Orders filled with exactly the real size.
    pub exact_size: usize,
    /// Orders whose first fill is in the right block.
    pub right_block: usize,
    /// Size really traded, in millionths.
    pub real: u64,
    /// The smaller of the real and the simulated size, summed.
    pub matched: u64,
    /// Simulated size beyond the real size, summed.
    pub excess: u64,
}

/// Counts for a group of orders that did not trade.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unfilled {
    /// Orders asked.
    pub orders: usize,
    /// Orders the simulator filled anyway.
    pub wrongly_filled: usize,
    /// Size of those fills, in millionths.
    pub size: u64,
}

/// A scored set of fills. Each group stands on its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Score {
    /// Orders that traded.
    pub filled: Filled,
    /// Orders passed over while others traded at their side and price.
    pub passed_over: Unfilled,
    /// Orders at whose side and price nothing traded.
    pub untouched: Unfilled,
    /// Orders with fills after the block the real order ended in.
    pub late: usize,
}

impl Score {
    /// Whether every order got exactly its real size, starting in the right
    /// block, and nothing else filled.
    #[must_use]
    pub fn perfect(&self) -> bool {
        let f = &self.filled;
        f.exact_size == f.orders
            && f.right_block == f.orders
            && self.passed_over.wrongly_filled + self.untouched.wrongly_filled + self.late == 0
    }

    /// The report `hyperghost fill-test score` prints.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let size = |v| sz_text(Sz(v), UNITS);
        let f = &self.filled;
        let not = |u: &Unfilled| json!({"orders": u.orders, "wrongly_filled": u.wrongly_filled, "size": size(u.size)});
        json!({
            "filled": {
                "orders": f.orders, "found": f.found, "exact_size": f.exact_size,
                "right_block": f.right_block,
                "size": {"real": size(f.real), "matched": size(f.matched), "excess": size(f.excess)},
            },
            "passed_over": not(&self.passed_over),
            "untouched": not(&self.untouched),
            "orders_with_late_fills": self.late,
        })
    }
}

fn parse(fills: &[(usize, String)], blocks: usize) -> Option<Vec<(usize, u64)>> {
    let mut out: Vec<(usize, u64)> = Vec::new();
    for (block, sz) in fills {
        let sz = UNITS.parse_sz_exact(sz).ok()?.0;
        if *block >= blocks || sz == 0 || out.last().is_some_and(|&(b, _)| b > *block) {
            return None;
        }
        out.push((*block, sz));
    }
    Some(out)
}

fn total(fills: &[(usize, u64)]) -> Option<u64> {
    fills.iter().try_fold(0_u64, |n, f| n.checked_add(f.1))
}

/// Score `reply`, one line of JSON per order (`docs/fill-test.md`), against
/// a test's answers.
///
/// # Errors
///
/// If a text can't be read, the key contradicts the order's lifetime,
/// size or fill group, or `reply` leaves an order out, repeats one,
/// names one that was not asked, fills more than an order's size, or names
/// a block before placement or outside the test.
pub fn score(answers: &str, orders: &str, reply: &str) -> Result<Score> {
    let key: Answers = serde_json::from_str(answers)
        .map_err(|_| FillTestError::new("answers.json can't be read"))?;
    let orders = read_orders(orders)?;
    if key.schema != 1
        || key.orders.len() != orders.len()
        || !key.orders.iter().zip(&orders).all(|(a, o)| a.id == o.id)
    {
        return Err(FillTestError::new(
            "answers.json and orders.jsonl are not from the same test",
        ));
    }
    let mut replies: Vec<Option<Vec<(usize, u64)>>> = vec![None; orders.len()];
    for (n, line) in reply.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let bad = |why: &str| FillTestError::new(format!("line {}: {why}", n + 1));
        let r: Reply = serde_json::from_str(line)
            .map_err(|_| bad("expected {\"id\":1,\"fills\":[[block,\"size\"],...]}"))?;
        let at = (r.id as usize)
            .checked_sub(1)
            .filter(|&at| at < orders.len())
            .ok_or_else(|| bad("no such order"))?;
        if replies[at].is_some() {
            return Err(bad("this order was already answered"));
        }
        let fills = parse(&r.fills, key.blocks).ok_or_else(|| {
            bad("fills must be in block order, in blocks of the test, with positive sizes")
        })?;
        // parse checks chronological order. An order may fill in its
        // placement block, but never in a preceding block.
        if fills.first().is_some_and(|f| f.0 < orders[at].place.0) {
            return Err(bad("fill before placement"));
        }
        if total(&fills).is_none_or(|sz| sz > orders[at].sz.0) {
            return Err(bad("filled more than the order's size"));
        }
        replies[at] = Some(fills);
    }
    let mut out = Score::default();
    for ((a, order), reply) in key.orders.iter().zip(&orders).zip(replies) {
        let reply =
            reply.ok_or_else(|| FillTestError::new(format!("order {} has no answer", a.id)))?;
        let broken = || FillTestError::new("answers.json can't be read");
        let real = parse(&a.fills, key.blocks).ok_or_else(broken)?;
        // The generator records the cancel as the end, and assigns the
        // filled group exactly when this order traded. A damaged key
        // must not turn a real fill into a correct no-fill answer.
        let want = total(&real).ok_or_else(broken)?;
        let end = a.end.unwrap_or(usize::MAX);
        let start = order.place.0;
        if start >= key.blocks
            || a.end.is_some_and(|b| b < start || b >= key.blocks)
            || order.cancel.is_some_and(|c| c <= start || Some(c) != a.end)
            || real.first().is_some_and(|f| f.0 < start)
            || real.last().is_some_and(|f| f.0 > end)
            || want > order.sz.0
            || (a.group == GROUPS[0]) != (want > 0)
        {
            return Err(FillTestError::new(format!(
                "answers.json contradicts order {}",
                a.id
            )));
        }
        let in_time = reply.partition_point(|f| f.0 <= end);
        out.late += usize::from(in_time < reply.len());
        let got = total(&reply[..in_time]).ok_or_else(broken)?;
        match GROUPS.iter().position(|g| *g == a.group) {
            Some(0) => {
                let f = &mut out.filled;
                f.orders += 1;
                f.found += usize::from(got > 0);
                f.exact_size += usize::from(got == want);
                f.right_block +=
                    usize::from(got > 0 && reply.first().map(|x| x.0) == real.first().map(|x| x.0));
                f.real += want;
                f.matched += want.min(got);
                f.excess += got.saturating_sub(want);
            }
            Some(g) => {
                let u = if g == 1 {
                    &mut out.passed_over
                } else {
                    &mut out.untouched
                };
                u.orders += 1;
                u.wrongly_filled += usize::from(got > 0);
                u.size += got;
            }
            None => return Err(broken()),
        }
    }
    Ok(out)
}
