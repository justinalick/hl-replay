//! M15 sums for one hour (`docs/latency-plan.md`), as one JSON object on
//! stdout: the reaction-delay histograms, and the fixed quoter's results at
//! k = 0 to 5 extra blocks of latency.
//!
//! ```text
//! cargo run --release --example latency_sums -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL>
//! ```
//!
//! The hour is reconciled and the queue model is checked first; either
//! failing is an error, and nothing is written.

use std::num::NonZeroU64;
use std::path::Path;
use std::process::ExitCode;

use hyperghost::Scale;
use hyperghost::latency::{self, Quoter};
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{SimConfig, Simulator, validate_queue_model};
use hyperghost::strategy::{Fees, Runner};
use serde_json::json;

/// The plan's illustrative maker fee, 1.5 bps.
const MAKER_FEE: f64 = 0.000_15;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [diffs, statuses, trades, coin, label] = args.as_slice() else {
        eprintln!(
            "usage: latency_sums <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL>"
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
    let d = latency::reaction_delays(joined.seeded_book()?, &joined.events)?;
    let mut by_k = Vec::new();
    for k in 0..=5u64 {
        let replay = Replay::new(
            joined.seeded_book()?,
            &joined.events,
            ReplayConfig::default(),
        );
        let cfg = SimConfig {
            latency: NonZeroU64::new(1 + k).expect("nonzero"),
            ..SimConfig::default()
        };
        let mut r = Runner::new(Simulator::unverified(replay, cfg), Quoter::new(scale));
        r.run()?;
        let sim = r.sim();
        let gross = r.pnl(Fees::ZERO, scale).ok_or("no mid at the end")?;
        let fees = Fees {
            maker: MAKER_FEE,
            taker: 0.0,
        };
        let net = r.pnl(fees, scale).ok_or("no mid at the end")?;
        let m = latency::markout_sums(
            sim.fills(),
            |id| sim.order(id).side,
            &r.strategy().mids,
            1_000_000_000,
        );
        by_k.push(json!({
            "k": k,
            "size_lots": r.strategy().size(),
            "fills": gross.fills,
            "maker_notional": gross.maker_notional,
            "taker_notional": gross.taker_notional,
            "gross": gross.gross(),
            "net": net.net(),
            "position_lots": gross.position,
            "orders": sim.orders().len(),
            "anomalies": sim.anomalies(),
            // [bid, ask] x (notional, profit) in price units times lots
            "markout_1s": [[m[0].0, m[0].1], [m[1].0, m[1].1]],
        }));
    }
    Ok(json!({
        "label": label,
        "delays": {
            "sweeps": d.sweeps.iter().map(|h| h.to_vec()).collect::<Vec<_>>(),
            "placebo": d.placebo.iter().map(|h| h.to_vec()).collect::<Vec<_>>(),
            "sweep_ms_10ms_bins": d.sweep_ms.iter().map(|h| h.to_vec()).collect::<Vec<_>>(),
        },
        "quoter": by_k,
    }))
}
