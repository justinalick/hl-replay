//! M17 sums for one hour (`docs/toxicity-plan.md`), as one JSON object on
//! stdout: maker fill markout sums by side for every bucket of the TWAP,
//! size and levels splits.
//!
//! ```text
//! cargo run --release --example toxicity_sums -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL>
//! ```
//!
//! The hour is reconciled and the queue model is checked first; either
//! failing is an error, and nothing is written.

use std::path::Path;
use std::process::ExitCode;

use hyperghost::Scale;
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::sim::validate_queue_model;
use hyperghost::study::DEFAULT_HORIZONS_NS;
use hyperghost::toxicity::{self, Cell};
use serde_json::json;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [diffs, statuses, trades, coin, label] = args.as_slice() else {
        eprintln!(
            "usage: toxicity_sums <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL>"
        );
        return ExitCode::FAILURE;
    };
    match run(
        [Path::new(diffs), Path::new(statuses), Path::new(trades)],
        coin,
        label,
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

fn cell(c: &Cell) -> serde_json::Value {
    json!({
        "fills": c.fills,
        "notional": c.notional,
        // [bid, ask][horizon] = [notional, pnl]
        "by_side": c.by_side.iter().map(|hs| hs.iter().map(|m| [m.notional, m.pnl]).collect::<Vec<_>>()).collect::<Vec<_>>(),
    })
}

fn run(
    [diffs, statuses, trades]: [&Path; 3],
    coin: &str,
    label: &str,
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
    replay_oxford(&joined, &statuses, scale)?;
    let v = validate_queue_model(&joined.seeded_book()?, &joined.events)?;
    if v.mismatch_count > 0 {
        return Err(format!("queue model: {} mismatches", v.mismatch_count).into());
    }
    let r = toxicity::run(
        joined.seeded_book()?,
        &joined.events,
        &joined.trades,
        scale,
        &DEFAULT_HORIZONS_NS,
    )?;
    Ok(json!({
        "label": label,
        "coin": coin,
        "horizons_ns": DEFAULT_HORIZONS_NS,
        "all": cell(&r.all),
        "twap": r.twap.iter().map(cell).collect::<Vec<_>>(),
        "size": r.size.iter().map(cell).collect::<Vec<_>>(),
        "levels": r.levels.iter().map(cell).collect::<Vec<_>>(),
    }))
}
