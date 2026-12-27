//! Held-out fill predictions for one Oxford hour, as one JSON object on
//! stdout: the input to the fidelity analysis (`docs/fidelity-plan.md`).
//!
//! ```text
//! cargo run --release --example holdout_sums -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL> [N]
//! ```
//!
//! The hour is reconciled first; a failure is an error and nothing is
//! written. Then `N` (default 3000) orders are drawn from
//! [`fidelity::candidates`] with a seed taken from the label, held out and
//! predicted ([`fidelity::holdout`]). For the invisible-queue measurement
//! the orders added in the second half of the hour are predicted again
//! from the middle of the hour, twice: from the true book there (which must
//! give the same answers as the full run, or the hour fails), and from the
//! book a window starting there would seed ([`fidelity::drop_untouched`]).

use std::path::Path;
use std::process::ExitCode;

use hyperghost::Scale;
use hyperghost::fidelity::{self, Fate, HeldOut};
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{Status, Tif};
use hyperghost::{Side, Sz};
use serde_json::json;

/// Where the later window starts, after the first event: 30 minutes, or
/// `HLR_FIDELITY_HALF_S` seconds (for short windows such as the fixture).
fn split_time(start: u64, seconds: Option<&str>) -> Result<u64, &'static str> {
    seconds
        .unwrap_or("1800")
        .parse::<u64>()
        .ok()
        .and_then(|s| s.checked_mul(1_000_000_000))
        .and_then(|offset| start.checked_add(offset))
        .ok_or("HLR_FIDELITY_HALF_S must be whole seconds with a representable split time")
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (files, n) = match args.as_slice() {
        [files @ .., n] if files.len() == 5 => match n.parse() {
            Ok(n) => (files, n),
            Err(_) => return usage(),
        },
        files if files.len() == 5 => (files, 3000),
        _ => return usage(),
    };
    let [diffs, statuses, trades, coin, label] = files else {
        return usage();
    };
    match run(
        Path::new(diffs),
        Path::new(statuses),
        Path::new(trades),
        coin,
        label,
        n,
    ) {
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

fn usage() -> ExitCode {
    eprintln!(
        "usage: holdout_sums <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL> [N]"
    );
    ExitCode::FAILURE
}

/// FNV-1a of `hl-replay-fidelity:<label>`: the hour's sampling seed.
fn seed(label: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("hl-replay-fidelity:{label}").bytes() {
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

/// One row per held-out order; the column names are in the output.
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

/// Count, traded count and traded size of the orders that lived inside
/// one block, which no hypothetical order can stand in for.
fn one_block_summary(
    start: &hyperghost::Book,
    events: &[hyperghost::Event],
    oids: &[u64],
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let set: std::collections::HashSet<u64> = oids.iter().copied().collect();
    let mut book = start.clone();
    let (mut lots, mut all_lots, mut traded) = (0u64, 0u64, std::collections::HashSet::new());
    for e in events {
        let t = match e.kind {
            hyperghost::EventKind::Fill { before, after } => before.0 - after.0,
            hyperghost::EventKind::Remove {
                reason: hyperghost::RemoveReason::Fill,
            } => book.size_of(e.oid).map_or(0, |s| s.0),
            _ => 0,
        };
        all_lots += t;
        if t > 0 && set.contains(&e.oid) {
            lots += t;
            traded.insert(e.oid);
        }
        book.apply(e)?;
    }
    Ok(json!({
        "orders": oids.len(),
        "traded_orders": traded.len(),
        "traded_lots": lots,
        "all_maker_traded_lots": all_lots,
    }))
}

fn run(
    diffs: &Path,
    statuses: &Path,
    trades: &Path,
    coin: &str,
    label: &str,
    n: usize,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let scale = Scale::for_coin(coin).ok_or_else(|| format!("unknown coin {coin}"))?;
    let statuses = oxford::parse_statuses(&oxford::read_gz(statuses)?)?;
    let trades = oxford::parse_trades(&oxford::read_gz(trades)?, coin, scale)?;
    let joined = oxford::join(
        &parse_diffs(&oxford::read_gz(diffs)?, coin, scale)?,
        &statuses,
        &trades,
        scale,
    );
    let (_, rep) = replay_oxford(&joined, &statuses, scale)?;
    let start = joined.seeded_book()?;
    let events = &joined.events;
    let cands = fidelity::candidates(events);
    let picked = fidelity::sample(&cands.eligible, seed(label), n);
    let full = fidelity::holdout(&start, events, &picked)?;
    let one_block = one_block_summary(&start, events, &cands.within_one_block)?;

    // The middle of the hour: the first block at or after first + 30 min.
    let first_ts = events.first().map_or(0, |e| e.ts_ns);
    let split = split_time(
        first_ts,
        std::env::var("HLR_FIDELITY_HALF_S").ok().as_deref(),
    )?;
    let mut rep_mid = Replay::new(start.clone(), events, ReplayConfig::default());
    while events
        .get(rep_mid.position())
        .is_some_and(|e| e.ts_ns < split)
    {
        rep_mid.step().ok_or("ran out of events")??;
    }
    let p = rep_mid.position();
    let mid_ts = events.get(p).map_or(u64::MAX, |e| e.ts_ns);
    let book_mid = rep_mid.into_book();
    let late: Vec<u64> = full
        .iter()
        .filter(|h| h.add_ts_ns >= mid_ts)
        .map(|h| h.oid)
        .collect();
    let tail = &events[p..];
    let control = fidelity::holdout(&book_mid, tail, &late)?;
    let by_oid = |v: &[HeldOut], oid| v.iter().find(|h| h.oid == oid).cloned();
    for c in &control {
        let f = by_oid(&full, c.oid).expect("in the full run");
        if (
            f.twin_filled,
            f.twin_ahead_end_of_block,
            f.ahead_at_add,
            f.filled,
        ) != (
            c.twin_filled,
            c.twin_ahead_end_of_block,
            c.ahead_at_add,
            c.filled,
        ) {
            return Err(format!(
                "restart check: order {} differs when the run starts mid-hour",
                c.oid
            )
            .into());
        }
    }
    let seeded_late = fidelity::drop_untouched(&book_mid, tail)?;
    let half = fidelity::holdout(&seeded_late, tail, &late)?;
    let half_rows: Vec<_> = half
        .iter()
        .map(|h| {
            json!([
                h.oid,
                h.ahead_at_add.0,
                opt_sz(h.twin_ahead_end_of_block),
                h.twin_filled.0,
                status_code(h.twin_status),
            ])
        })
        .collect();
    Ok(json!({
        "label": label,
        "coin": coin,
        "px_decimals": scale.px_decimals,
        "sz_decimals": scale.sz_decimals,
        "seed": seed(label),
        "window_ns": [first_ts, events.last().map_or(0, |e| e.ts_ns)],
        "mid_ts_ns": mid_ts,
        "reconciled": {
            "events": rep.events,
            "blocks": rep.blocks,
            "fills": rep.fills,
        },
        "candidates": cands.eligible.len(),
        "within_one_block": one_block,
        "sampled": picked.len(),
        "book_mid_orders": book_mid.len(),
        "book_mid_seeded_by_later_window": seeded_late.len(),
        "columns": COLUMNS,
        "rows": full.iter().map(row).collect::<Vec<_>>(),
        "half_columns": ["oid", "ahead_at_add", "twin_ahead_end_of_block", "twin_filled", "twin_status"],
        "half_rows": half_rows,
    }))
}

#[cfg(test)]
mod tests {
    use super::split_time;

    #[test]
    fn half_window_cannot_wrap() {
        assert_eq!(split_time(5, None), Ok(1_800_000_000_005));
        assert_eq!(
            split_time(u64::MAX - 1_000_000_000, Some("1")),
            Ok(u64::MAX)
        );
        assert!(split_time(u64::MAX, Some("1")).is_err());
        assert!(split_time(0, Some("18446744074")).is_err());
        assert!(split_time(0, Some("bad")).is_err());
    }
}
