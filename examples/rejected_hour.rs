//! The rejected-order test of `docs/unsent-order-plan.md`, section 4, on one
//! coin-hour of the July 2026 data. One JSON object of sums on stdout: no
//! order ids, wallet numbers or single prices.
//!
//! ```text
//! cargo run --release --example rejected_hour -- <dir> <COIN> <LABEL>
//! ```
//!
//! `<dir>` holds the hour in the Oxford format (`book_diffs.jsonl.gz`,
//! `order_statuses.bin.gz`, `trades.jsonl.gz`, as `holdout_node --hour`
//! reads it) and two files of whole 70-byte status records, gzipped:
//! `statuses70.bin.gz` (the hour's order statuses, uncut) and
//! `rejected70.bin.gz` (its rejected orders). `scripts/unsent_rejected.py`
//! writes them.
//!
//! A post-only order rejected for its account's margin, position limit or
//! open-order count never reached the book. Each is paired with the nearest
//! accepted post-only order of the same wallet and side within 20 blocks at
//! the same distance from the best price, placed in the simulator in the
//! block that rejected it, and canceled after the paired order's time on
//! the book. The sums compare what the simulator fills of the rejected
//! orders with what the paired orders really filled.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use hyperghost::fidelity::{self, HoldoutOpts};
use hyperghost::oxford::StatusRecord;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{Flow, Liquidity, OrderId, SimConfig, Simulator, Status, Tif};
use hyperghost::source::{Market, OxfordFiles, Source, Window};
use hyperghost::{Event, EventKind, Px, RemoveReason, Scale, Side, Sz};
use serde_json::json;

const RECORD: usize = 70;
/// Rejections for a reason of the account, not of the price.
const REASONS: [(u8, &str); 3] = [
    (3, "perpMarginRejected"),
    (15, "perpMaxPositionRejected"),
    (18, "tooManyOpenOrdersRejected"),
];
const IOC_CANCEL: u8 = 4;
const OPEN: u8 = 1;
const ALO: u8 = 0;
const IOC: u8 = 2;
const LIMIT: u8 = 0;
/// Where a pair was added: before, in or after the block that rejected.
const TIMINGS: [&str; 3] = ["before", "in the block", "after"];
/// How far, in blocks, a paired accepted order may be.
const NEAR_BLOCKS: u64 = 20;

const SUMS: [&str; 22] = [
    "rejected",
    "bad_price",
    "after_last_block",
    "unmatched",
    "matched",
    "crossed",
    "crossed_first",
    "sim_ntl",
    "sim_fill",
    "sim_fill_first",
    "acc_ntl",
    "acc_fill",
    "spread_rejected",
    "spread_accepted",
    "life_s",
    "acc_live_at_end",
    "held",
    "held_real",
    "held_twin",
    "held_exact",
    "sim_filled_orders",
    "acc_filled_orders",
];
type Cell = [f64; SUMS.len()];

fn add(c: &mut Cell, name: &str, v: f64) {
    let i = SUMS.iter().position(|s| *s == name).expect("known sum");
    c[i] += v;
}

/// One 70-byte record: the 54-byte status, the block height, the block time.
fn records(path: &Path) -> Result<Vec<(StatusRecord, u64)>, Box<dyn std::error::Error>> {
    let mut raw = Vec::new();
    flate2::read::MultiGzDecoder::new(std::fs::File::open(path)?).read_to_end(&mut raw)?;
    if raw.len() % RECORD != 0 {
        return Err(format!("{}: not whole 70-byte records", path.display()).into());
    }
    Ok(raw
        .as_chunks::<RECORD>()
        .0
        .iter()
        .map(|r| {
            let head: &[u8; 54] = r[..54].try_into().expect("54 bytes");
            let block = u64::from_le_bytes(r[54..62].try_into().expect("8 bytes"));
            (StatusRecord::decode(head), block)
        })
        .collect())
}

/// An accepted post-only order, from the events.
#[derive(Clone, Copy)]
struct Accepted {
    oid: u64,
    px: Px,
    sz: u64,
    height: u64,
    add_ts: u64,
    /// Price less the best price on its side when its block started.
    dist: Option<i64>,
    spread: Option<i64>,
    filled: u64,
    /// Block time of its removal, and whether a fill removed it.
    end: Option<(u64, bool)>,
}

struct Rejected {
    reason: usize,
    user: u32,
    side: Side,
    px: Px,
    sz: u64,
    /// The first block with a book event at or after its own.
    block: u64,
    spread: Option<i64>,
    pair: Accepted,
    first_of_its_kind: bool,
    /// Whether the pair was added before, in or after the rejecting block.
    timing: usize,
}

struct BlockInfo {
    ts: u64,
    bid: Option<Px>,
    ask: Option<Px>,
}

fn best(b: &BlockInfo, side: Side) -> Option<Px> {
    match side {
        Side::Bid => b.bid,
        Side::Ask => b.ask,
    }
}

fn spread(b: &BlockInfo) -> Option<i64> {
    Some(b.ask?.0 - b.bid?.0)
}

/// Run the rejected orders through the simulator; the fill of each, in lots,
/// and whether the simulator rejected it for crossing.
#[allow(clippy::cast_possible_truncation)] // block counts
fn simulate(
    start: &hyperghost::Book,
    events: &[Event],
    cfg: ReplayConfig,
    blocks: &[BlockInfo],
    rej: &[Rejected],
    first_in_block: bool,
) -> Result<Vec<(u64, bool)>, Box<dyn std::error::Error>> {
    let mut submit_at: HashMap<u64, Vec<usize>> = HashMap::new();
    let mut cancel_at: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, r) in rej.iter().enumerate() {
        submit_at.entry(r.block).or_default().push(i);
        if let Some((end_ts, by_fill)) = r.pair.end {
            let until = blocks[r.block as usize].ts + (end_ts - r.pair.add_ts);
            let at = blocks.partition_point(|b| b.ts < until) as u64 + u64::from(by_fill);
            if (at as usize) < blocks.len() {
                cancel_at.entry(at.max(r.block + 1)).or_default().push(i);
            }
        }
    }
    // Each rejected order is its own question: two that rest at once must not
    // compete for a trade.
    let each_alone = SimConfig {
        flow: Flow::PerOrder,
        ..SimConfig::default()
    };
    let mut sim = Simulator::unverified(Replay::new(start.clone(), events, cfg), each_alone);
    if first_in_block {
        sim = sim.assume_first_in_block();
    }
    let mut ids: Vec<Option<OrderId>> = vec![None; rej.len()];
    loop {
        let next = sim.replay().blocks_done();
        if let Some(list) = submit_at.get(&next) {
            for &i in list {
                let r = &rej[i];
                ids[i] = Some(sim.submit(r.side, r.px, Sz(r.sz), Tif::Alo));
            }
        }
        if let Some(list) = cancel_at.get(&next) {
            for &i in list {
                let id = ids[i].expect("submitted in an earlier block");
                if sim.order(id).status == Status::Resting {
                    sim.cancel(id);
                }
            }
        }
        match sim.step() {
            None => break,
            Some(r) => {
                r?;
            }
        }
    }
    let mut got: HashMap<OrderId, u64> = HashMap::new();
    for f in sim.fills() {
        if f.liquidity == Liquidity::Maker {
            *got.entry(f.id).or_default() += f.sz.0;
        }
    }
    Ok(ids
        .iter()
        .map(|id| {
            let id = id.expect("every block is reached");
            (
                got.get(&id).copied().unwrap_or(0),
                sim.order(id).status == Status::Rejected,
            )
        })
        .collect())
}

#[allow(
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation
)]
fn run(
    dir: &Path,
    coin: &str,
    label: &str,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let scale = Scale::for_coin(coin).ok_or("unknown coin")?;
    let market = Market::perp(coin, scale.sz_decimals);
    let files = OxfordFiles {
        diffs: dir.join("book_diffs.jsonl.gz"),
        statuses: dir.join("order_statuses.bin.gz"),
        trades: dir.join("trades.jsonl.gz"),
    };
    let w = Window {
        from_block: None,
        to_block: None,
    };
    let cfg = ReplayConfig {
        max_time_gap_ns: 3600 * 1_000_000_000,
        ..ReplayConfig::default()
    };
    let loaded = files.load(&market, w)?;
    let replay = loaded
        .verify(cfg)
        .map_err(|v| format!("the window did not verify: {v}"))?
        .into_replay();
    let (start, events, cfg) = (replay.book().clone(), replay.events(), replay.config());
    let unit = 10f64.powi(-(scale.px_decimals + scale.sz_decimals).cast_signed());
    let usd = |px: Px, lots: u64| px.0 as f64 * lots as f64 * unit;

    // The blocks, with the best prices when each starts.
    let mut blocks: Vec<BlockInfo> = Vec::new();
    let mut block_of = vec![0u64; events.len()];
    {
        let mut sim = Simulator::unverified(
            Replay::new(start.clone(), events, cfg),
            SimConfig::default(),
        );
        loop {
            let (bid, ask) = (sim.book().best_bid(), sim.book().best_ask());
            match sim.step() {
                None => break,
                Some(b) => {
                    let b = b?;
                    block_of[b.start..b.end].fill(b.index);
                    blocks.push(BlockInfo {
                        ts: b.ts_ns,
                        bid,
                        ask,
                    });
                }
            }
        }
    }

    // Who sent each accepted post-only order, and in which block.
    let mut sender: HashMap<u64, (u32, u64)> = HashMap::new();
    let mut ioc_in_statuses = [0f64; 3];
    for (s, height) in records(&dir.join("statuses70.bin.gz"))? {
        if s.status_id == OPEN && s.tif_id == ALO && !s.is_trigger && s.order_type_id == LIMIT {
            sender.entry(s.oid).or_insert((s.user_id, height));
        } else if s.status_id == IOC_CANCEL && s.tif_id == IOC {
            if let (Ok(px), Ok(sz), Ok(orig)) = (
                scale.oxford_px(s.limit_px),
                scale.oxford_sz(s.sz),
                scale.oxford_sz(s.orig_sz),
            ) {
                ioc_in_statuses[0] += 1.0;
                ioc_in_statuses[1] += usd(px, sz.0);
                ioc_in_statuses[2] += usd(px, orig.0);
            }
        }
    }

    // The accepted orders, by wallet and side, and all maker fills.
    let mut resting: HashMap<u64, u64> = HashMap::new();
    let mut accepted: HashMap<u64, Accepted> = HashMap::new();
    let mut maker_usd = 0.0;
    for (i, e) in events.iter().enumerate() {
        let b = &blocks[block_of[i] as usize];
        let traded = match e.kind {
            EventKind::Add { sz, .. } => {
                resting.insert(e.oid, sz.0);
                if let Some(&(_, height)) = sender.get(&e.oid) {
                    accepted.entry(e.oid).or_insert(Accepted {
                        oid: e.oid,
                        px: e.px,
                        sz: sz.0,
                        height,
                        add_ts: e.ts_ns,
                        dist: best(b, e.side).map(|p| e.px.0 - p.0),
                        spread: spread(b),
                        filled: 0,
                        end: None,
                    });
                }
                0
            }
            EventKind::Fill { before, after } => {
                resting.insert(e.oid, after.0);
                before.0.saturating_sub(after.0)
            }
            EventKind::Resize { after, .. } => {
                resting.insert(e.oid, after.0);
                0
            }
            EventKind::Remove { reason } => {
                let left = resting.remove(&e.oid).unwrap_or(0);
                let by_fill = reason == RemoveReason::Fill;
                if let Some(a) = accepted.get_mut(&e.oid) {
                    a.end.get_or_insert((e.ts_ns, by_fill));
                }
                if by_fill { left } else { 0 }
            }
        };
        maker_usd += usd(e.px, traded);
        if let Some(a) = accepted.get_mut(&e.oid) {
            a.filled += traded;
        }
    }
    let mut by_sender: HashMap<(u32, bool), Vec<Accepted>> = HashMap::new();
    let side_of: HashMap<u64, Side> = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Add { .. }))
        .map(|e| (e.oid, e.side))
        .collect();
    for a in accepted.values() {
        let user = sender[&a.oid].0;
        by_sender
            .entry((user, side_of[&a.oid] == Side::Ask))
            .or_default()
            .push(*a);
    }

    // The rejected orders, each with its pair.
    let mut cells = [[0.0; SUMS.len()]; REASONS.len()];
    let mut first_cells = [[0.0; SUMS.len()]; REASONS.len()];
    let mut timed = [[[0.0; SUMS.len()]; REASONS.len()]; TIMINGS.len()];
    let mut ioc_rejected = [0f64; 3];
    let mut rej: Vec<Rejected> = Vec::new();
    let mut seen: HashSet<(u32, bool, i64, u64)> = HashSet::new();
    for (s, height) in records(&dir.join("rejected70.bin.gz"))? {
        if s.status_id == IOC_CANCEL && s.tif_id == IOC {
            if let (Ok(px), Ok(sz), Ok(orig)) = (
                scale.oxford_px(s.limit_px),
                scale.oxford_sz(s.sz),
                scale.oxford_sz(s.orig_sz),
            ) {
                ioc_rejected[0] += 1.0;
                ioc_rejected[1] += usd(px, sz.0);
                ioc_rejected[2] += usd(px, orig.0);
            }
            continue;
        }
        let Some(reason) = REASONS.iter().position(|r| r.0 == s.status_id) else {
            continue;
        };
        if s.tif_id != ALO || s.is_trigger || s.order_type_id != LIMIT {
            continue;
        }
        let c = &mut cells[reason];
        add(c, "rejected", 1.0);
        let (Ok(px), Ok(sz)) = (scale.oxford_px(s.limit_px), scale.oxford_sz(s.sz)) else {
            add(c, "bad_price", 1.0);
            continue;
        };
        let block = blocks.partition_point(|b| b.ts < s.ts);
        if block == blocks.len() || sz.0 == 0 {
            add(c, "after_last_block", 1.0);
            continue;
        }
        let at = &blocks[block];
        let side = if s.is_ask { Side::Ask } else { Side::Bid };
        let dist = best(at, side).map(|p| px.0 - p.0);
        let pair = by_sender
            .get(&(s.user_id, s.is_ask))
            .into_iter()
            .flatten()
            .filter(|a| {
                a.height.abs_diff(height) <= NEAR_BLOCKS && dist.is_some() && a.dist == dist
            })
            .min_by_key(|a| (a.height.abs_diff(height), a.oid));
        let Some(&pair) = pair else {
            add(c, "unmatched", 1.0);
            continue;
        };
        let first_of_its_kind = seen.insert((s.user_id, s.is_ask, px.0, pair.oid));
        let timing = match pair.height.cmp(&height) {
            std::cmp::Ordering::Less => 0,
            std::cmp::Ordering::Equal => 1,
            std::cmp::Ordering::Greater => 2,
        };
        rej.push(Rejected {
            reason,
            user: s.user_id,
            side,
            px,
            sz: sz.0,
            block: block as u64,
            spread: spread(at),
            pair,
            first_of_its_kind,
            timing,
        });
    }
    eprintln!(
        "{label}: {} events, {} accepted post-only orders, {} rejected orders paired",
        events.len(),
        accepted.len(),
        rej.len()
    );

    let last = simulate(&start, events, cfg, &blocks, &rej, false)?;
    let first = simulate(&start, events, cfg, &blocks, &rej, true)?;

    // Held-out recall of the paired accepted orders the held-out test admits.
    let eligible: HashSet<u64> = fidelity::candidates_with(events, false)
        .eligible
        .into_iter()
        .collect();
    let mut pairs: Vec<u64> = rej
        .iter()
        .map(|r| r.pair.oid)
        .filter(|o| eligible.contains(o))
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    let held: HashMap<u64, fidelity::HeldOut> = fidelity::holdout_with(
        &start,
        events,
        &pairs,
        &HoldoutOpts {
            replay: cfg,
            ..HoldoutOpts::default()
        },
    )?
    .into_iter()
    .filter(|h| h.excluded.is_none())
    .map(|h| (h.oid, h))
    .collect();

    let mid = |b: &BlockInfo| Some((b.ask?.0 + b.bid?.0) as f64 / 2.0);
    let wallets: HashSet<u32> = rej.iter().map(|r| r.user).collect();
    for (i, r) in rej.iter().enumerate() {
        let at = &blocks[r.block as usize];
        let rel = |s: Option<i64>| match (s, mid(at)) {
            (Some(s), Some(m)) if m > 0.0 => s as f64 / m * 1e4,
            _ => 0.0,
        };
        let targets: [Option<&mut Cell>; 3] = {
            let (a, b) = (&mut cells[r.reason], &mut first_cells[r.reason]);
            let t = &mut timed[r.timing][r.reason];
            [Some(a), r.first_of_its_kind.then_some(b), Some(t)]
        };
        for c in targets.into_iter().flatten() {
            add(c, "matched", 1.0);
            add(c, "crossed", f64::from(u8::from(last[i].1)));
            add(c, "crossed_first", f64::from(u8::from(first[i].1)));
            add(c, "sim_ntl", usd(r.px, r.sz));
            add(c, "sim_fill", usd(r.px, last[i].0));
            add(c, "sim_fill_first", usd(r.px, first[i].0));
            add(c, "sim_filled_orders", f64::from(u8::from(last[i].0 > 0)));
            add(c, "acc_ntl", usd(r.pair.px, r.pair.sz));
            add(c, "acc_fill", usd(r.pair.px, r.pair.filled));
            add(
                c,
                "acc_filled_orders",
                f64::from(u8::from(r.pair.filled > 0)),
            );
            add(c, "spread_rejected", rel(r.spread));
            add(c, "spread_accepted", rel(r.pair.spread));
            match r.pair.end {
                Some((end, _)) => add(c, "life_s", (end - r.pair.add_ts) as f64 / 1e9),
                None => add(c, "acc_live_at_end", 1.0),
            }
            if let Some(h) = held.get(&r.pair.oid) {
                add(c, "held", 1.0);
                add(c, "held_real", usd(h.px, h.filled.0));
                add(c, "held_twin", usd(h.px, h.twin_filled.0.min(h.filled.0)));
                add(c, "held_exact", usd(h.px, h.exact_filled.0.min(h.filled.0)));
            }
        }
    }
    let rows = |cells: &[Cell]| -> Vec<serde_json::Value> {
        REASONS
            .iter()
            .zip(cells)
            .map(|((_, name), c)| {
                let mut row = vec![json!(name)];
                row.extend(c.iter().map(|x| json!((x * 100.0).round() / 100.0)));
                serde_json::Value::Array(row)
            })
            .collect()
    };
    let round = |v: [f64; 3]| v.map(|x| (x * 100.0).round() / 100.0);
    Ok(json!({
        "label": label,
        "coin": coin,
        "events": events.len(),
        "blocks": blocks.len(),
        "accepted_post_only_orders": accepted.len(),
        "wallets_with_a_paired_rejection": wallets.len(),
        "maker_fill_usd": (maker_usd * 100.0).round() / 100.0,
        "ioc_columns": ["orders", "left_usd_at_limit", "sent_usd_at_limit"],
        "ioc_rejected": round(ioc_rejected),
        "ioc_canceled_in_statuses": round(ioc_in_statuses),
        "columns": std::iter::once("reason").chain(SUMS).collect::<Vec<_>>(),
        "all": rows(&cells),
        "first_of_each": rows(&first_cells),
        "pair_added_before": rows(&timed[0]),
        "pair_added_in_the_block": rows(&timed[1]),
        "pair_added_after": rows(&timed[2]),
    }))
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() != 3 {
        eprintln!("usage: rejected_hour <dir> <COIN> <LABEL>");
        return ExitCode::from(2);
    }
    match run(Path::new(&a[0]), &a[1], &a[2]) {
        Ok(v) => {
            println!("{v}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
