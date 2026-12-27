//! Held-out fill predictions on node data: the test of `docs/fidelity.md`,
//! run on a node's own output under the 2026 rules (priority fees, the
//! 400 ms post-only window, paid takers). One JSON object on stdout.
//!
//! ```text
//! cargo run --release --example holdout_node -- \
//!     <node dir> <checkpoints dir> <COIN> <LABEL> [N] \
//!     [--from B] [--to B] [--markets DIR] [--sz-decimals D]
//! cargo run --release --example holdout_node -- --hour <dir> <COIN> <LABEL> [N] [--time-gap-s S] [--takers-first]
//! ```
//!
//! `--hour` reads one hour in the Oxford format (`book_diffs.jsonl.gz`,
//! `order_statuses.bin.gz` and `trades.jsonl.gz` in `<dir>`) instead of node
//! output, checked against its statuses and trades. That format does not
//! say which takers paid a priority fee, so no block counts as a paid-taker
//! block. A time jump of over 10 s in it fails the hour as a hole in the data;
//! `--time-gap-s` raises that limit for an hour whose block numbers show that
//! the chain itself stood still. `--takers-first` is the cautious reading of
//! what the format does not say: a GTC twin runs after the historical takers
//! of every block.
//!
//! The window is verified against every checkpoint in it first; a failure
//! is an error and nothing is written. `N` (default 20000) orders are drawn
//! from [`fidelity::candidates_with`] with a seed taken from the label, held
//! out and predicted three times: with the data's paid-taker blocks and the
//! default (proven-paid) priority window, with every in-window add
//! assumed paid (the pessimistic bound), and with post-only twins first in
//! their block (the optimistic bound of placement). Without order statuses a removal
//! that is not a fill counts as a cancel, and order types are the reader's
//! guess (post-only); the output says which.
//!
//! Orders the test cannot hold out are summarised by traded size: adds
//! that paid a priority fee (`insertBefore`), and orders added and removed
//! inside one block.

use std::collections::HashSet;
use std::path::Path;
use std::process::ExitCode;

use hyperghost::fidelity::{self, Fate, HeldOut, HoldoutOpts};
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::{Status, Tif};
use hyperghost::source::{Loaded, Market, NodeDir, OxfordFiles, Source, Window};
use hyperghost::{Book, Event, EventKind, RemoveReason, Side, Sz};
use serde_json::json;

/// Where the events come from.
enum Input {
    Node { dir: String, checkpoints: String },
    Hour(String),
}

struct Args {
    input: Input,
    coin: String,
    label: String,
    n: usize,
    from: Option<u64>,
    to: Option<u64>,
    markets: Option<String>,
    sz_decimals: Option<u32>,
    time_gap_s: Option<u64>,
    takers_first: bool,
}

fn parse() -> Result<Args, String> {
    let mut pos = Vec::new();
    let (mut from, mut to, mut markets, mut szd) = (None, None, None, None);
    let (mut hour, mut gap, mut takers_first) = (None, None, false);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--hour" => hour = Some(val()?),
            "--time-gap-s" => {
                gap = Some(val()?.parse().map_err(|e| format!("--time-gap-s: {e}"))?);
            }
            "--takers-first" => takers_first = true,
            "--from" => from = Some(val()?.parse().map_err(|e| format!("--from: {e}"))?),
            "--to" => to = Some(val()?.parse().map_err(|e| format!("--to: {e}"))?),
            "--markets" => markets = Some(val()?),
            "--sz-decimals" => {
                szd = Some(val()?.parse().map_err(|e| format!("--sz-decimals: {e}"))?);
            }
            _ => pos.push(a),
        }
    }
    let input = if let Some(dir) = hour {
        if from.is_some() || to.is_some() {
            return Err("--hour reads the whole hour: leave out --from and --to".into());
        }
        Input::Hour(dir)
    } else if pos.len() >= 2 {
        let checkpoints = pos.remove(1);
        Input::Node {
            dir: pos.remove(0),
            checkpoints,
        }
    } else {
        return Err("expected <node dir> <checkpoints dir> <COIN> <LABEL> [N]".into());
    };
    if !(2..=3).contains(&pos.len()) {
        return Err("expected <COIN> <LABEL> [N] after the input".into());
    }
    let n = match pos.get(2) {
        Some(n) => n.parse().map_err(|e| format!("N: {e}"))?,
        None => 20_000,
    };
    Ok(Args {
        input,
        coin: pos[0].clone(),
        label: pos[1].clone(),
        n,
        from,
        to,
        markets,
        sz_decimals: szd,
        time_gap_s: gap,
        takers_first,
    })
}

fn main() -> ExitCode {
    let args = match parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!(
                "usage: holdout_node <node dir> <checkpoints dir> <COIN> <LABEL> [N] [--from B] [--to B] [--markets DIR] [--sz-decimals D]\n       holdout_node --hour <dir> <COIN> <LABEL> [N] [--time-gap-s S] [--takers-first]\n{e}"
            );
            return ExitCode::FAILURE;
        }
    };
    match run(&args) {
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

/// FNV-1a of `hl-replay-fidelity-node:<label>`: the window's sampling seed.
fn seed(label: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("hl-replay-fidelity-node:{label}").bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn opt(v: Option<u64>) -> i64 {
    v.map_or(-1, |x| i64::try_from(x).expect("fits"))
}

fn opt_sz(v: Option<Sz>) -> i64 {
    opt(v.map(|s| s.0))
}

fn status_code(s: Status) -> u8 {
    match s {
        Status::Pending => 0,
        Status::Resting => 1,
        Status::Filled => 2,
        Status::Canceled => 3,
        Status::Expired => 4,
        Status::Rejected => 5,
        Status::NotModified => 6,
    }
}

/// One row per held-out order: the columns of `examples/holdout_sums.rs`.
fn row(h: &HeldOut) -> serde_json::Value {
    json!([
        h.oid,
        u8::from(h.side == Side::Ask),
        h.px.0,
        h.sz.0,
        u8::from(h.tif == Tif::Gtc),
        h.add_block,
        h.add_ts_ns,
        opt(h.end_block),
        match h.fate {
            Fate::Filled => 0,
            Fate::Canceled => 1,
            Fate::Live => 2,
        },
        h.ahead_at_add.0,
        opt_sz(h.ahead_end_of_block),
        h.filled.0,
        opt(h.first_fill_block),
        status_code(h.twin_status),
        opt_sz(h.twin_ahead_end_of_block),
        h.twin_filled.0,
        opt(h.twin_first_fill_block),
        u8::from(h.excluded.is_some()),
        h.exact_filled.0,
    ])
}

const COLUMNS: [&str; 19] = [
    "oid",
    "ask",
    "px",
    "sz",
    "gtc",
    "add_block",
    "add_ts_ns",
    "end_block",
    "fate",
    "ahead_at_add",
    "ahead_end_of_block",
    "filled",
    "first_fill_block",
    "twin_status",
    "twin_ahead_end_of_block",
    "twin_filled",
    "twin_first_fill_block",
    "excluded",
    "exact_filled",
];

/// Lots traded as maker, and traded notional (lots x ticks, summed as
/// f64), by the orders in `set`, and by all orders.
fn traded(
    start: &Book,
    events: &[Event],
    set: &HashSet<u64>,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let mut book = start.clone();
    let (mut lots, mut all, mut n_set, mut n_all) = (0u64, 0u64, 0f64, 0f64);
    let mut orders = HashSet::new();
    for e in events {
        let t = match e.kind {
            EventKind::Fill { before, after } => before.0 - after.0,
            EventKind::Remove {
                reason: RemoveReason::Fill,
            } => book.size_of(e.oid).map_or(0, |s| s.0),
            _ => 0,
        };
        #[allow(clippy::cast_precision_loss)]
        let notional = t as f64 * e.px.0 as f64;
        all += t;
        n_all += notional;
        if t > 0 && set.contains(&e.oid) {
            lots += t;
            n_set += notional;
            orders.insert(e.oid);
        }
        book.apply(e)?;
    }
    Ok(json!({
        "orders": set.len(),
        "traded_orders": orders.len(),
        "traded_lots": lots,
        "traded_px_lots": n_set,
        "all_maker_traded_lots": all,
        "all_maker_traded_px_lots": n_all,
    }))
}

#[allow(clippy::too_many_lines)] // one report, built in order
fn run(a: &Args) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let market = match (&a.markets, a.sz_decimals) {
        (Some(dir), _) => hyperghost::Markets::from_info_dir(dir)?
            .get(&a.coin)?
            .clone(),
        (None, Some(d)) => Market::perp(&a.coin, d),
        (None, None) => Market::perp(
            &a.coin,
            hyperghost::Scale::for_coin(&a.coin)
                .ok_or("give --markets or --sz-decimals for this coin")?
                .sz_decimals,
        ),
    };
    let w = Window {
        from_block: a.from,
        to_block: a.to,
    };
    let (loaded, has_statuses) = match &a.input {
        Input::Node { dir, checkpoints } => {
            let files = NodeDir::new(Path::new(dir), Path::new(checkpoints)).files(w)?;
            (files.load(&market, w)?, !files.statuses.is_empty())
        }
        Input::Hour(dir) => {
            let dir = Path::new(dir);
            let files = OxfordFiles {
                diffs: dir.join("book_diffs.jsonl.gz"),
                statuses: dir.join("order_statuses.bin.gz"),
                trades: dir.join("trades.jsonl.gz"),
            };
            (files.load(&market, w)?, true)
        }
    };
    let (paid, report) = match &loaded {
        Loaded::Node { data, .. } => (data.paid_taker_blocks.clone(), data.report.clone()),
        Loaded::Oxford { .. } => <_>::default(),
    };
    let mut cfg = ReplayConfig::default();
    if let Some(s) = a.time_gap_s {
        cfg.max_time_gap_ns = s
            .checked_mul(1_000_000_000)
            .ok_or("--time-gap-s is too large")?;
    }
    let window = loaded
        .verify(cfg)
        .map_err(|v| format!("the window did not verify: {v}"))?;
    let replay = window.into_replay();
    let start = replay.book().clone();
    let events = replay.events();

    let cands = fidelity::candidates_with(events, !has_statuses);
    let picked = fidelity::sample(&cands.eligible, seed(&a.label), a.n);
    let opts = HoldoutOpts {
        paid_takers: (!a.takers_first).then(|| paid.clone()),
        assume_window_adds_paid: false,
        first_in_block: false,
        alo_rates: None,
        twin_rate: None,
        replay: replay.config(),
    };
    let base = fidelity::holdout_with(&start, events, &picked, &opts)?;
    let pess = fidelity::holdout_with(
        &start,
        events,
        &picked,
        &HoldoutOpts {
            assume_window_adds_paid: true,
            ..opts.clone()
        },
    )?;
    let first = fidelity::holdout_with(
        &start,
        events,
        &picked,
        &HoldoutOpts {
            first_in_block: true,
            ..opts
        },
    )?;
    let bound_row = |h: &fidelity::HeldOut| {
        json!([
            h.oid,
            opt_sz(h.twin_ahead_end_of_block),
            h.twin_filled.0,
            status_code(h.twin_status)
        ])
    };
    let first_rows: Vec<_> = first.iter().map(bound_row).collect();
    let pess_rows: Vec<_> = pess
        .iter()
        .map(|h| {
            json!([
                h.oid,
                opt_sz(h.twin_ahead_end_of_block),
                h.twin_filled.0,
                status_code(h.twin_status)
            ])
        })
        .collect();

    // Orders out of reach: paid-priority adds, and one-block orders.
    let paid_adds: HashSet<u64> = events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Add {
                insert_before: Some(_),
                ..
            } => Some(e.oid),
            _ => None,
        })
        .collect();
    let one_block: HashSet<u64> = cands.within_one_block.iter().copied().collect();
    let eligible: HashSet<u64> = cands.eligible.iter().copied().collect();
    let adds = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Add { .. }))
        .count();

    Ok(json!({
        "label": a.label,
        "coin": a.coin,
        "px_decimals": market.scale.px_decimals,
        "sz_decimals": market.scale.sz_decimals,
        "seed": seed(&a.label),
        "statuses": has_statuses,
        "window_ns": [events.first().map_or(0, |e| e.ts_ns), events.last().map_or(0, |e| e.ts_ns)],
        "node_report": {
            "blocks": report.blocks,
            "events": report.events,
            "insert_before": report.insert_before,
            "fills": report.fills,
            "resizes": report.resizes,
            "fills_unmatched": report.fills_unmatched,
            "fills_off_book": report.fills_off_book,
            "adds_tif_guessed": report.adds_tif_guessed,
            "priority_fills": report.priority_fills,
            "removes_unexplained": report.removes_unexplained,
            "modify_halves": report.modify_halves,
            "seeds": report.seeds,
        },
        "adds": adds,
        "paid_taker_blocks": paid.len(),
        "candidates": cands.eligible.len(),
        "sampled": picked.len(),
        "eligible_traded": traded(&start, events, &eligible)?,
        "paid_priority_adds": traded(&start, events, &paid_adds)?,
        "within_one_block": traded(&start, events, &one_block)?,
        "columns": COLUMNS,
        "rows": base.iter().map(row).collect::<Vec<_>>(),
        "pessimistic_columns": ["oid", "twin_ahead_end_of_block", "twin_filled", "twin_status"],
        "pessimistic_rows": pess_rows,
        "first_in_block_columns": ["oid", "twin_ahead_end_of_block", "twin_filled", "twin_status"],
        "first_in_block_rows": first_rows,
    }))
}
