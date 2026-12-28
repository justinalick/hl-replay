//! Per-minute sums of the cancel-first study for one hour, as one JSON
//! object on stdout: the input to the M9 pooled analysis
//! (`docs/m9-analysis-plan.md`). Sums add across minutes, hours and days,
//! so every pooled statistic and every interval is computed from them.
//!
//! ```text
//! cargo run --release --example study_sums -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL> [--one-run]
//! ```
//!
//! `--one-run` first relabels the events so that every block is one sorted
//! run ([`hyperghost::relabel::one_run`], `docs/sorted-labels.md`), after the
//! checks below, and adds what it changed as `relabeled`.
//!
//! The hour is reconciled and the queue model is checked first; either
//! failing is an error, and no sums are written.

use std::path::Path;
use std::process::ExitCode;

use hyperghost::Scale;
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::sim::validate_queue_model;
use hyperghost::study::{self, DEFAULT_HORIZONS_NS};
use serde_json::json;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let one_run = args.last().is_some_and(|a| a == "--one-run");
    if one_run {
        args.pop();
    }
    let [diffs, statuses, trades, coin, label] = args.as_slice() else {
        eprintln!(
            "usage: study_sums <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL> [--one-run]"
        );
        return ExitCode::FAILURE;
    };
    match run(
        Path::new(diffs),
        Path::new(statuses),
        Path::new(trades),
        coin,
        label,
        one_run,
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

fn run(
    diffs: &Path,
    statuses: &Path,
    trades: &Path,
    coin: &str,
    label: &str,
    one_run: bool,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let scale = Scale::for_coin(coin).ok_or_else(|| format!("unknown coin {coin}"))?;
    let statuses = oxford::parse_statuses(&oxford::read_gz(statuses)?)?;
    let trades = oxford::parse_trades(&oxford::read_gz(trades)?, coin, scale)?;
    let mut joined = oxford::join(
        &parse_diffs(&oxford::read_gz(diffs)?, coin, scale)?,
        &statuses,
        &trades,
        scale,
    );
    let (_, rep) = replay_oxford(&joined, &statuses, scale)?;
    let v = validate_queue_model(&joined.seeded_book()?, &joined.events)?;
    if v.mismatch_count > 0 {
        return Err(format!("queue model: {} mismatches", v.mismatch_count).into());
    }
    // The post-only adds that `one_run` labels taker: they take nothing.
    let mut ran_late = Vec::new();
    let relabeled =
        one_run.then(|| hyperghost::relabel::one_run_listing(&mut joined.events, &mut ran_late));
    let iocs = study::unfilled_iocs(&statuses, scale)?;
    let r = study::priority_rules_relabeled(
        joined.seeded_book()?,
        &joined.events,
        scale,
        &DEFAULT_HORIZONS_NS,
        &iocs,
        1,
        &ran_late,
    )?;
    let mut out = json!({
        "label": label,
        "coin": coin,
        "horizons_ns": r.horizons_ns,
        "window_ns": [r.window_ns.0, r.window_ns.1],
        "reconciled": {
            "events": rep.events,
            "blocks": rep.blocks,
            "blocks_with_several_batches": rep.blocks_with_several_batches,
            "fills": rep.fills,
        },
        "queue_model": {
            "orders": v.orders,
            "trades": v.trades,
            "excluded": v.excluded,
            "mismatches": v.mismatch_count,
            "anomalies": v.anomalies,
        },
        "study": {
            "blocks": r.blocks,
            "batches": r.batches,
            "cancels": r.cancels,
            "cancels_with_takers": r.cancels_with_takers,
            "unfilled_iocs": r.unfilled_iocs,
            "ambiguous_iocs": r.ambiguous_iocs,
            "unfilled_iocs_with_twins": r.unfilled_iocs_with_twins,
            "anomalies": r.anomalies,
            "mid_first_last": [r.mid_first_last.0, r.mid_first_last.1],
        },
        "minutes": r.minutes,
    });
    if let Some(r) = relabeled {
        out["relabeled"] = json!({
            "blocks": r.blocks,
            "split": r.split,
            "still_split": r.still_split,
            "cancel_to_maker": r.cancel_to_maker,
            "maker_to_taker": r.maker_to_taker,
            "cancel_to_taker": r.cancel_to_taker,
            "most_in_a_block": r.most_in_a_block,
        });
    }
    Ok(out)
}
