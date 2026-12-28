//! M16 sums for one hour (`docs/priority-rules-plan.md`), as one JSON
//! object on stdout: for windows of 1, 2, 4 and 8 blocks, the size and the
//! markout sums by side of the cancel arm (joint, with unfilled IOCs), the
//! post-only arm and the fills that happened.
//!
//! ```text
//! cargo run --release --example priority_sums -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL> [--one-run]
//! ```
//!
//! `--one-run` first relabels the events so that every block is one sorted
//! run ([`hyperghost::relabel::one_run`], `docs/sorted-labels.md`), after the
//! checks below, and adds what it changed as `relabeled`.
//!
//! The hour is reconciled and the queue model is checked first; either
//! failing is an error, and nothing is written.

use std::path::Path;
use std::process::ExitCode;

use hyperghost::Scale;
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::sim::validate_queue_model;
use hyperghost::study::{self, Arm, DEFAULT_HORIZONS_NS};
use serde_json::json;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let one_run = args.last().is_some_and(|a| a == "--one-run");
    if one_run {
        args.pop();
    }
    let [diffs, statuses, trades, coin, label] = args.as_slice() else {
        eprintln!(
            "usage: priority_sums <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL> [--one-run]"
        );
        return ExitCode::FAILURE;
    };
    match run(
        [Path::new(diffs), Path::new(statuses), Path::new(trades)],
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

fn arm(a: &Arm) -> serde_json::Value {
    json!({
        "orders": a.orders,
        "fills": a.fills,
        "size": a.size,
        // [bid, ask][horizon] = [notional, pnl]
        "by_side": a.by_side.iter().map(|hs| hs.iter().map(|m| [m.notional, m.pnl]).collect::<Vec<_>>()).collect::<Vec<_>>(),
    })
}

fn run(
    [diffs, statuses, trades]: [&Path; 3],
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
    replay_oxford(&joined, &statuses, scale)?;
    let v = validate_queue_model(&joined.seeded_book()?, &joined.events)?;
    if v.mismatch_count > 0 {
        return Err(format!("queue model: {} mismatches", v.mismatch_count).into());
    }
    // The post-only adds that `one_run` labels taker: they take nothing.
    let mut ran_late = Vec::new();
    let relabeled =
        one_run.then(|| hyperghost::relabel::one_run_listing(&mut joined.events, &mut ran_late));
    let iocs = study::unfilled_iocs(&statuses, scale)?;
    let mut windows = Vec::new();
    for n in [1u64, 2, 4, 8] {
        let r = study::priority_rules_relabeled(
            joined.seeded_book()?,
            &joined.events,
            scale,
            &DEFAULT_HORIZONS_NS,
            &iocs,
            n,
            &ran_late,
        )?;
        windows.push(json!({
            "blocks": n,
            "ambiguous_iocs": r.ambiguous_iocs,
            "anomalies": r.anomalies,
            "cancel": arm(&r.joint_ioc),
            "post_only": arm(&r.post_only),
            "baseline": arm(&r.baseline),
        }));
    }
    let mut out = json!({
        "label": label,
        "coin": coin,
        "horizons_ns": DEFAULT_HORIZONS_NS,
        "windows": windows,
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
