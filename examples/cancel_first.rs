//! Cancels-before-takers study on Oxford L4 data (see `docs/cancel-first.md`).
//!
//! ```text
//! cargo run --release --example cancel_first -- \
//!     tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz \
//!     tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz \
//!     tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz BTC
//! ```
//!
//! The replay is reconciled first; the study refuses unverified data.

use std::path::Path;
use std::process::ExitCode;

use hl_replay::Scale;
use hl_replay::oxford::{self, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::sim::validate_queue_model;
use hl_replay::study::{self, Arm, DEFAULT_HORIZONS_NS, Report};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [diffs, statuses, trades, coin] = args.as_slice() else {
        eprintln!(
            "usage: cancel_first <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN>"
        );
        return ExitCode::FAILURE;
    };
    match run(
        Path::new(diffs),
        Path::new(statuses),
        Path::new(trades),
        coin,
    ) {
        Ok(r) => {
            print(&r);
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
) -> Result<Report, Box<dyn std::error::Error>> {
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
    println!(
        "reconciled: {} events, {} seeds, {} blocks ({} with several batches), {} fills matched to trades, {} resizes, {} modifies",
        rep.events,
        rep.seeds,
        rep.blocks,
        rep.blocks_with_several_batches,
        rep.fills,
        rep.resizes,
        rep.modifies
    );
    println!(
        "  fills: {} with the time confirmed by a second record ({} by the trade file alone: TWAP slices that leave the order resting), {} with the size confirmed by the taker's statuses",
        rep.fills_time_confirmed,
        rep.fills - rep.fills_time_confirmed,
        rep.fills_size_confirmed
    );
    println!(
        "  adds: {} traded on arrival, {} reduce-only clipped, {} position-sized; removes: {} filled ({} of seeds with unknown size), {} canceled; {} GTC orders traded on arrival and never rested",
        rep.adds_partially_filled_on_arrival,
        rep.adds_clipped,
        rep.adds_position_sized,
        rep.removes.0,
        rep.removes_fill_unverified,
        rep.removes.1,
        rep.opens_not_rested
    );
    let v = validate_queue_model(&joined.seeded_book()?, &joined.events)?;
    println!(
        "queue model vs history: {} orders, {} trades, {} blocks, {} excluded, {} mismatches, {} anomalies",
        v.orders, v.trades, v.blocks, v.excluded, v.mismatch_count, v.anomalies
    );
    for m in &v.mismatches {
        println!("  {m}");
    }
    Ok(study::cancels_before_takers(
        joined.seeded_book()?,
        &joined.events,
        scale,
        &DEFAULT_HORIZONS_NS,
    )?)
}

#[allow(clippy::cast_precision_loss)]
fn print(r: &Report) {
    let secs = (r.window_ns.1 - r.window_ns.0) as f64 / 1e9;
    println!(
        "window {secs:.0} s, {} blocks, {} batches, mid {:.1} -> {:.1}",
        r.blocks, r.batches, r.mid_first_last.0, r.mid_first_last.1
    );
    println!(
        "user cancels of live orders: {}, in batches with takers: {} ({:.1}%)",
        r.cancels,
        r.cancels_with_takers,
        100.0 * r.cancels_with_takers as f64 / r.cancels.max(1) as f64
    );
    println!("queue-model anomalies: {}", r.anomalies);
    println!();
    let hz: Vec<String> = r
        .horizons_ns
        .iter()
        .map(|&h| {
            if h == 0 {
                "block end".into()
            } else {
                format!("{} s", h / 1_000_000_000)
            }
        })
        .collect();
    println!(
        "| arm | orders filled | fills | size | notional | {} |",
        hz.iter()
            .map(|h| format!("PnL {h} (bps / side-balanced bps)"))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    println!("|---|---:|---:|---:|---:|{}", "---:|".repeat(hz.len()));
    let row = |name: &str, a: &Arm| {
        let m: Vec<String> = a
            .markouts
            .iter()
            .enumerate()
            .map(|(h, m)| {
                let bps = |x: Option<f64>| x.map_or("n/a".to_string(), |x| format!("{x:+.2}"));
                format!(
                    "{:.0} ({} / {})",
                    m.pnl,
                    bps(m.bps()),
                    bps(a.side_balanced_bps(h))
                )
            })
            .collect();
        println!(
            "| {name} | {} | {} | {:.4} | {:.0} | {} |",
            a.orders,
            a.fills,
            a.size,
            a.notional,
            m.join(" | ")
        );
    };
    row("cancel after all takers", &r.after_all);
    row("cancel at random taker position", &r.random);
    row("all cancels after all takers, joint", &r.after_all_joint);
    row("fills that happened (baseline)", &r.baseline);
}
