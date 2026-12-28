//! Held-out fill predictions for post-only orders that paid a priority fee
//! (`docs/fidelity-paid.md`, method in `docs/fidelity-paid-plan.md`). One
//! JSON object of sums on stdout: no order ids, addresses or single prices.
//!
//! ```text
//! cargo run --release --example holdout_paid -- \
//!     <node dir> <checkpoints dir> <COIN> <LABEL> <asset id> <replica_cmds files...> \
//!     [--from B] [--to B] [--sz-decimals D] [--placements-only] [--first-in-block]
//!     [--relative-buckets]
//! ```
//!
//! The window is verified against every checkpoint in it first. Then:
//!
//! 1. every real order that paid is put through the simulator's placement
//!    rule at the moment it arrived and compared with where the node put it
//!    ([`priority::check_placements`]; no fills);
//! 2. every eligible order ([`fidelity::candidates_paid`]) is hidden and a
//!    twin that pays what the order paid is submitted in its place;
//! 3. the orders that paid are run twice more, with twins that pay nothing
//!    and twins that pay 100 bp, more than anyone: what the simulator says
//!    without the fee, and a control that must predict too much.
//!
//! `--first-in-block` replaces step 3 with one more pass over every eligible
//! order: the twin pays what the order paid and is placed first in its block
//! ([`hyperghost::sim::Simulator::assume_first_in_block`]), the other bound of
//! in-block placement (`docs/fidelity-node.md`).
//!
//! The sums are kept per five minutes of add time, the clusters the report's
//! bootstrap redraws. A bucket is five minutes of the UTC clock, the same for
//! every coin and every part of a recording. `--relative-buckets` counts them
//! from the window's first event instead: the first published method, whose
//! intervals are too narrow (`docs/corrections.md`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use hyperghost::fidelity::{self, Fate, HeldOut, HoldoutOpts};
use hyperghost::priority::{self, Placements};
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::Tif;
use hyperghost::source::{Loaded, Market, NodeDir, Source, Window};
use hyperghost::{Book, Event, EventKind, RemoveReason, Scale};
use serde_json::json;

/// Clusters of the bootstrap: five minutes of add time.
const BUCKET_NS: u64 = 300_000_000_000;
/// The names `scripts/fidelity_paid.py` and `scripts/fidelity_node.py` know
/// the two ways of counting buckets by.
const UTC_BUCKETS: &str = "utc_epoch_5min_v1";
const RELATIVE_BUCKETS: &str = "window_relative_5min_v1";
/// The control's rate: 100 bp, in 10^-8.
const TOP_RATE: u64 = 1_000_000;

struct Args {
    pos: Vec<String>,
    from: Option<u64>,
    to: Option<u64>,
    sz_decimals: Option<u32>,
    placements_only: bool,
    first_in_block: bool,
    relative_buckets: bool,
}

fn parse() -> Result<Args, String> {
    let mut a = Args {
        pos: Vec::new(),
        from: None,
        to: None,
        sz_decimals: None,
        placements_only: false,
        first_in_block: false,
        relative_buckets: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        let mut val = || it.next().ok_or(format!("{x} needs a value"));
        match x.as_str() {
            "--from" => a.from = Some(val()?.parse().map_err(|e| format!("--from: {e}"))?),
            "--to" => a.to = Some(val()?.parse().map_err(|e| format!("--to: {e}"))?),
            "--sz-decimals" => {
                a.sz_decimals = Some(val()?.parse().map_err(|e| format!("--sz-decimals: {e}"))?);
            }
            "--placements-only" => a.placements_only = true,
            "--first-in-block" => a.first_in_block = true,
            "--relative-buckets" => a.relative_buckets = true,
            _ => a.pos.push(x),
        }
    }
    if a.pos.len() < 6 {
        return Err("expected <node dir> <checkpoints dir> <COIN> <LABEL> <asset id> <replica_cmds files...>".into());
    }
    Ok(a)
}

fn main() -> ExitCode {
    match parse().map_err(Into::into).and_then(|a| run(&a)) {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// What an order paid, and whether the node put it ahead of anyone.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    /// Paid and went ahead of a resting order (`insertBefore`): the orders
    /// the earlier test left out.
    Jumped,
    /// Paid, and went to the back of its level.
    PaidBack,
    /// Post-only, paid nothing.
    Unpaid,
    /// Could take, came to rest. Pays no post-only fee.
    Gtc,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Self::Jumped => "jumped",
            Self::PaidBack => "paid_back",
            Self::Unpaid => "unpaid",
            Self::Gtc => "gtc",
        }
    }
}

const SUMS: [&str; 28] = [
    "orders",
    "traded",
    "twin_traded",
    "real",
    "twin",
    "exact",
    "over",
    "false_fills",
    "false_usd",
    "both_filled",
    "same_first_block",
    "placed",
    "place_same",
    "place_ahead",
    "place_behind",
    "ahead_real",
    "ahead_twin",
    "zero",
    "zero_placed",
    "zero_ahead_twin",
    "zero_ahead_real",
    "top",
    "top_over",
    "top_false_fills",
    "first",
    "first_over",
    "first_false_fills",
    "first_false_usd",
];
type Cell = [f64; SUMS.len()];
type Key = (u64, &'static str, &'static str, &'static str, &'static str);

fn add(c: &mut Cell, name: &str, v: f64) {
    let i = SUMS.iter().position(|s| *s == name).expect("known sum");
    c[i] += v;
}

/// Edges are part of the plan: fixed before any private data was run.
fn rate_bucket(rate: u64) -> &'static str {
    match rate {
        0 => "0",
        1..=10 => "<=0.001bp",
        11..=100 => "0.001-0.01bp",
        101..=500 => "0.01-0.05bp",
        _ => ">0.05bp",
    }
}

fn ahead_bucket(usd: f64) -> &'static str {
    if usd <= 0.0 {
        "0"
    } else if usd <= 1e4 {
        "0-10k"
    } else if usd <= 1e5 {
        "10k-100k"
    } else if usd <= 1e6 {
        "100k-1M"
    } else {
        ">1M"
    }
}

fn fate(f: Fate) -> &'static str {
    match f {
        Fate::Filled => "filled",
        Fate::Canceled => "canceled",
        Fate::Live => "live",
    }
}

#[allow(clippy::cast_precision_loss)] // report figures
fn cells(
    origin_ns: u64,
    scale: Scale,
    rates: &HashMap<u64, (Group, u64)>,
    own: &[HeldOut],
    zero: &[HeldOut],
    top: &[HeldOut],
    first: &[HeldOut],
) -> (BTreeMap<Key, Cell>, u64) {
    let unit = 10f64.powi(
        -(i32::try_from(scale.px_decimals).expect("small")
            + i32::try_from(scale.sz_decimals).expect("small")),
    );
    let by =
        |v: &[HeldOut]| -> HashMap<u64, HeldOut> { v.iter().map(|h| (h.oid, h.clone())).collect() };
    let (zero, top, first) = (by(zero), by(top), by(first));
    let mut out: BTreeMap<Key, Cell> = BTreeMap::new();
    let mut excluded = 0;
    for h in own {
        if h.excluded.is_some() {
            excluded += 1;
            continue;
        }
        let usd = |lots: u64| lots as f64 * h.px.0 as f64 * unit;
        let (group, rate) = rates[&h.oid];
        let key = (
            (h.add_ts_ns - origin_ns) / BUCKET_NS,
            group.label(),
            fate(h.fate),
            ahead_bucket(usd(h.ahead_at_add.0)),
            rate_bucket(rate),
        );
        let c = out.entry(key).or_insert([0.0; SUMS.len()]);
        let (real, twin) = (h.filled.0, h.twin_filled.0);
        add(c, "orders", 1.0);
        add(c, "real", usd(real));
        add(c, "twin", usd(twin));
        add(c, "exact", usd(h.exact_filled.0));
        add(c, "over", usd(twin.saturating_sub(real)));
        if real > 0 {
            add(c, "traded", 1.0);
            if twin > 0 {
                add(c, "twin_traded", 1.0);
                add(c, "both_filled", 1.0);
                let same = h.first_fill_block == h.twin_first_fill_block;
                add(c, "same_first_block", f64::from(u8::from(same)));
            }
        } else if twin > 0 {
            add(c, "false_fills", 1.0);
            add(c, "false_usd", usd(twin));
        }
        if let (Some(a), Some(b)) = (h.ahead_end_of_block, h.twin_ahead_end_of_block) {
            add(c, "placed", 1.0);
            add(
                c,
                match b.0.cmp(&a.0) {
                    std::cmp::Ordering::Equal => "place_same",
                    std::cmp::Ordering::Less => "place_ahead",
                    std::cmp::Ordering::Greater => "place_behind",
                },
                1.0,
            );
            add(c, "ahead_real", usd(a.0));
            add(c, "ahead_twin", usd(b.0));
        }
        if let Some(z) = zero.get(&h.oid) {
            add(c, "zero", usd(z.twin_filled.0));
            if let (Some(a), Some(b)) = (z.ahead_end_of_block, z.twin_ahead_end_of_block) {
                add(c, "zero_placed", 1.0);
                add(c, "zero_ahead_real", usd(a.0));
                add(c, "zero_ahead_twin", usd(b.0));
            }
        }
        if let Some(t) = top.get(&h.oid) {
            add(c, "top", usd(t.twin_filled.0));
            add(c, "top_over", usd(t.twin_filled.0.saturating_sub(real)));
            let false_fill = real == 0 && t.twin_filled.0 > 0;
            add(c, "top_false_fills", f64::from(u8::from(false_fill)));
        }
        if let Some(f) = first.get(&h.oid) {
            let got = f.twin_filled.0;
            add(c, "first", usd(got));
            if real > 0 {
                add(c, "first_over", usd(got.saturating_sub(real)));
            } else if got > 0 {
                add(c, "first_false_fills", 1.0);
                add(c, "first_false_usd", usd(got));
            }
        }
    }
    (out, excluded)
}

/// Maker fill notional by why an order is or is not held out, in USD.
#[allow(clippy::cast_precision_loss)] // report figures
fn coverage(
    start: &Book,
    events: &[Event],
    scale: Scale,
    held: &HashMap<u64, (Group, u64)>,
    one_block: &HashSet<u64>,
    rates: &priority::AloRates,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let unit = 10f64.powi(-(i32::try_from(scale.px_decimals)? + i32::try_from(scale.sz_decimals)?));
    let mut jumped: HashSet<u64> = HashSet::new();
    let mut book = start.clone();
    let mut out: BTreeMap<String, (f64, HashSet<u64>)> = BTreeMap::new();
    let mut all = 0.0;
    for e in events {
        if let EventKind::Add {
            insert_before: Some(_),
            ..
        } = e.kind
        {
            jumped.insert(e.oid);
        }
        let t = match e.kind {
            EventKind::Fill { before, after } => before.0 - after.0,
            EventKind::Remove {
                reason: RemoveReason::Fill,
            } => book.size_of(e.oid).map_or(0, |s| s.0),
            _ => 0,
        };
        if t > 0 {
            let usd = t as f64 * e.px.0 as f64 * unit;
            all += usd;
            let ahead = if jumped.contains(&e.oid) {
                "jumped"
            } else {
                "other"
            };
            let k = if let Some((g, _)) = held.get(&e.oid) {
                format!("held_out_{}", g.label())
            } else if one_block.contains(&e.oid) {
                format!("one_block_{ahead}")
            } else if jumped.contains(&e.oid) && rates.rate(e.oid).is_none() {
                "jumped_rate_unknown".into()
            } else {
                format!("not_eligible_{ahead}")
            };
            let s = out.entry(k).or_default();
            s.0 += usd;
            s.1.insert(e.oid);
        }
        book.apply(e)?;
    }
    Ok(json!({
        "all_usd": all,
        "groups": out.iter().map(|(k, (usd, n))| (k.clone(), json!({"usd": usd, "traded_orders": n.len()}))).collect::<serde_json::Map<_, _>>(),
    }))
}

fn placements(p: &Placements) -> serde_json::Value {
    json!({
        "paid": p.paid,
        "jumped": p.jumped,
        "jumped_exact": p.jumped_exact,
        "exact": p.exact,
        "exact_uncut": p.exact_uncut,
        "too_far_ahead": p.too_far_ahead,
        "too_far_back": p.too_far_back,
        "stopped_by_age": p.stopped_by_age,
        "unpaid_jumped": p.unpaid_jumped,
    })
}

#[allow(clippy::too_many_lines)] // one report, built in order
fn run(a: &Args) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let (coin, label) = (&a.pos[2], &a.pos[3]);
    let asset: u32 = a.pos[4].parse().map_err(|e| format!("asset id: {e}"))?;
    let szd = a
        .sz_decimals
        .or_else(|| Scale::for_coin(coin).map(|s| s.sz_decimals))
        .ok_or("give --sz-decimals for this coin")?;
    let market = Market::perp(coin, szd);
    let w = Window {
        from_block: a.from,
        to_block: a.to,
    };
    let files = NodeDir::new(Path::new(&a.pos[0]), Path::new(&a.pos[1])).files(w)?;
    if files.statuses.is_empty() {
        return Err("needs order statuses: they say which orders are post-only".into());
    }
    let loaded = files.load(&market, w)?;
    let paid_takers = match &loaded {
        Loaded::Node { data, .. } => data.paid_taker_blocks.clone(),
        Loaded::Oxford { .. } => return Err("not node data".into()),
    };
    let replay = loaded
        .verify(ReplayConfig::default())
        .map_err(|v| format!("the window did not verify: {v}"))?
        .into_replay();
    let (start, events, cfg) = (replay.book().clone(), replay.events(), replay.config());
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Err("no events".into());
    };
    eprintln!("verified: {} events", events.len());

    let rates = priority::read_replica(hyperghost::node::open_many(&a.pos[5..])?, &[asset])?;
    if !(rates.covers(first.ts_ns) && rates.covers(last.ts_ns)) {
        return Err("the replica_cmds files do not cover the window".into());
    }
    let place = priority::check_placements(Replay::new(start.clone(), events, cfg), &rates)?;
    eprintln!("placements: {place:?}");
    let head = json!({
        "label": label,
        "coin": coin,
        "window_ns": [first.ts_ns, last.ts_ns],
        "events": events.len(),
        "placements": placements(&place),
        "post_only_orders_read": rates.orders.len(),
        "single_modifies_unread": rates.modifies_unread,
    });
    if a.placements_only {
        return Ok(head);
    }

    let map = Arc::new(rates.rate_map());
    let cands = fidelity::candidates_paid(events, false, &rates);
    let opts = |twin_rate, first_in_block| HoldoutOpts {
        first_in_block,
        paid_takers: Some(paid_takers.clone()),
        assume_window_adds_paid: false,
        alo_rates: Some(Arc::clone(&map)),
        twin_rate,
        replay: cfg,
    };
    let own = fidelity::holdout_with(&start, events, &cands.eligible, &opts(None, false))?;
    eprintln!("own rate: {} orders", own.len());

    let jumped: HashSet<u64> = events
        .iter()
        .filter(|e| {
            matches!(
                e.kind,
                EventKind::Add {
                    insert_before: Some(_),
                    ..
                }
            )
        })
        .map(|e| e.oid)
        .collect();
    let groups: HashMap<u64, (Group, u64)> = own
        .iter()
        .map(|h| {
            let rate = map.get(&h.oid).copied().unwrap_or(0);
            let g = if h.tif != Tif::Alo {
                Group::Gtc
            } else if jumped.contains(&h.oid) {
                Group::Jumped
            } else if rate > 0 {
                Group::PaidBack
            } else {
                Group::Unpaid
            };
            (h.oid, (g, rate))
        })
        .collect();
    let payers: Vec<u64> = cands
        .eligible
        .iter()
        .copied()
        .filter(|o| {
            groups
                .get(o)
                .is_some_and(|(g, _)| matches!(g, Group::Jumped | Group::PaidBack))
        })
        .collect();
    let (zero, top, firsts) = if a.first_in_block {
        let f = fidelity::holdout_with(&start, events, &cands.eligible, &opts(None, true))?;
        eprintln!("first in block: {} orders", f.len());
        (Vec::new(), Vec::new(), f)
    } else {
        (
            fidelity::holdout_with(&start, events, &payers, &opts(Some(0), false))?,
            fidelity::holdout_with(&start, events, &payers, &opts(Some(TOP_RATE), false))?,
            Vec::new(),
        )
    };
    let one_block: HashSet<u64> = cands.within_one_block.iter().copied().collect();
    // A bucket's number is its place on the UTC clock, so the same five
    // minutes have one number in every coin and every part of a recording.
    let origin_ns = if a.relative_buckets { first.ts_ns } else { 0 };
    let (cells, excluded) = cells(origin_ns, market.scale, &groups, &own, &zero, &top, &firsts);
    let mut out = head;
    out["first_in_block"] = a.first_in_block.into();
    out["bucket_basis"] = if a.relative_buckets {
        RELATIVE_BUCKETS
    } else {
        UTC_BUCKETS
    }
    .into();
    out["coverage"] = coverage(&start, events, market.scale, &groups, &one_block, &rates)?;
    out["excluded_crossed"] = excluded.into();
    out["cell_columns"] = json!(
        ["bucket", "group", "fate", "ahead_usd", "rate"]
            .iter()
            .chain(&SUMS)
            .collect::<Vec<_>>()
    );
    out["cells"] = cells
        .iter()
        .map(|((b, g, f, q, r), c)| {
            let mut row = vec![json!(b), json!(g), json!(f), json!(q), json!(r)];
            row.extend(c.iter().map(|x| json!((x * 100.0).round() / 100.0)));
            serde_json::Value::Array(row)
        })
        .collect();
    Ok(out)
}
