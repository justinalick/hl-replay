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

use hyperghost::Scale;
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::sim::validate_queue_model;
use hyperghost::study::{self, Arm, DEFAULT_HORIZONS_NS, Estimate, Report};

/// Span length behind the intervals, in minutes. One hour gives 12 spans.
const SPAN_MINUTES: usize = 5;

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
        "  adds: {} traded on arrival, {} reduce-only clipped, {} position-sized, {} triggered orders repriced, {} with a price too large to record; removes: {} filled ({} of seeds with unknown size), {} canceled; {} GTC orders traded on arrival and never rested",
        rep.adds_partially_filled_on_arrival,
        rep.adds_clipped,
        rep.adds_position_sized,
        rep.adds_triggered_repriced,
        rep.adds_px_unrepresentable,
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
    let iocs = study::unfilled_iocs(&statuses, scale)?;
    Ok(study::cancels_before_takers_with_iocs(
        joined.seeded_book()?,
        &joined.events,
        scale,
        &DEFAULT_HORIZONS_NS,
        &iocs,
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
    println!(
        "unfilled IOC takers: {}, in batches with twins: {}",
        r.unfilled_iocs, r.unfilled_iocs_with_twins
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
    row("joint plus unfilled IOC takers", &r.joint_ioc);
    row("fills that happened (baseline)", &r.baseline);
    print_sources(r);
    print_intervals(r, &hz);
    print_span_lengths(r, &hz);
    print_one_minute_left_out(r, &hz);
    print_by_ten_minutes(r, &hz);
}

/// Where the joint IOC arm's size came from. Prints moved from other
/// makers and add nothing to the volume; only unfilled IOCs and resting
/// takers can add volume.
fn print_sources(r: &Report) {
    let a = &r.joint_ioc;
    let [print, residual, ioc] = a.by_source;
    let of_baseline = |x: f64| {
        if r.baseline.size > 0.0 {
            pct(x / r.baseline.size)
        } else {
            "n/a".to_string()
        }
    };
    println!();
    println!(
        "joint plus unfilled IOC takers, by source: {:.4} displaced from other makers ({} of the size that traded); \
         {:.4} added, at most ({:.4} from unfilled IOCs, {:.4} from takers that rested; {} of the size that traded)",
        print.size,
        of_baseline(print.size),
        residual.size + ioc.size,
        ioc.size,
        residual.size,
        of_baseline(residual.size + ioc.size),
    );
}

fn bps(x: Option<f64>) -> String {
    x.map_or("n/a".to_string(), |x| format!("{x:+.2}"))
}

fn pct(x: f64) -> String {
    format!("{:.2}%", 100.0 * x)
}

/// `value [low, high]`, or the value alone where there is no interval.
fn with_interval(e: Option<Estimate>, value: Option<f64>) -> String {
    match e {
        Some(e) => format!("{:+.2} [{:+.2}, {:+.2}]", e.value, e.lo, e.hi),
        None => format!("{} [no interval]", bps(value)),
    }
}

fn share(e: Option<Estimate>, value: Option<f64>) -> String {
    match e {
        Some(e) => format!("{} [{}, {}]", pct(e.value), pct(e.lo), pct(e.hi)),
        None => format!("{} [no interval]", value.map_or("n/a".to_string(), pct)),
    }
}

/// Size of the joint arm over the size that traded.
fn joint_share(r: &Report) -> Option<f64> {
    (r.baseline.size > 0.0).then_some(r.after_all_joint.size / r.baseline.size)
}

/// Side-balanced markout of the joint arm minus that of the fills that
/// happened.
fn gap(r: &Report, k: usize) -> Option<f64> {
    Some(r.after_all_joint.side_balanced_bps(k)? - r.baseline.side_balanced_bps(k)?)
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// The joint arm against the fills that happened, with 95% intervals.
fn print_intervals(r: &Report, hz: &[String]) {
    let j = r.jackknife(SPAN_MINUTES);
    println!();
    println!(
        "95% intervals: delete-one jackknife over {} span{} of {SPAN_MINUTES} minutes, Student's t",
        j.spans,
        plural(j.spans)
    );
    println!(
        "joint arm as a share of the size that traded: {}",
        share(j.share, joint_share(r))
    );
    println!();
    println!(
        "| side-balanced markout, bps | joint arm | fills that happened | joint minus happened |"
    );
    println!("|---|---:|---:|---:|");
    for (k, h) in hz.iter().enumerate() {
        let m = j.markouts[k];
        println!(
            "| {h} | {} | {} | {} |",
            with_interval(m.map(|m| m.joint), r.after_all_joint.side_balanced_bps(k)),
            with_interval(m.map(|m| m.baseline), r.baseline.side_balanced_bps(k)),
            with_interval(m.map(|m| m.gap), gap(r, k))
        );
    }
}

/// The same intervals with shorter and longer spans.
fn print_span_lengths(r: &Report, hz: &[String]) {
    println!();
    println!(
        "| spans | share | {} |",
        hz.iter()
            .map(|h| format!("joint minus happened, {h}"))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    println!("|---|---:|{}", "---:|".repeat(hz.len()));
    for minutes in [1, SPAN_MINUTES, 10] {
        let j = r.jackknife(minutes);
        let gaps: Vec<String> = (0..hz.len())
            .map(|k| with_interval(j.markouts[k].map(|m| m.gap), gap(r, k)))
            .collect();
        println!(
            "| {} of {minutes} min | {} | {} |",
            j.spans,
            share(j.share, joint_share(r)),
            gaps.join(" | ")
        );
    }
}

/// How far one minute moves each number: the lowest and the highest value
/// with a single minute left out.
fn print_one_minute_left_out(r: &Report, hz: &[String]) {
    let j = r.jackknife(1);
    let range = |e: Option<Estimate>, f: &dyn Fn(f64) -> String| {
        e.map_or("n/a".to_string(), |e| {
            format!("{} to {}", f(e.leave_one_out.0), f(e.leave_one_out.1))
        })
    };
    println!();
    println!(
        "one minute left out, lowest to highest: share {}",
        range(j.share, &pct)
    );
    println!();
    println!(
        "| one minute left out, bps | joint arm | fills that happened | joint minus happened |"
    );
    println!("|---|---:|---:|---:|");
    let signed = |x: f64| format!("{x:+.2}");
    for (k, h) in hz.iter().enumerate() {
        let m = j.markouts[k];
        println!(
            "| {h} | {} | {} | {} |",
            range(m.map(|m| m.joint), &signed),
            range(m.map(|m| m.baseline), &signed),
            range(m.map(|m| m.gap), &signed)
        );
    }
}

/// How steady the result is inside the window: ten minutes at a time.
fn print_by_ten_minutes(r: &Report, hz: &[String]) {
    println!();
    let all = hz.join(", ");
    println!(
        "| minutes | traded | joint arm | share | joint arm, bps at {all} | fills that happened, bps at {all} |"
    );
    println!("|---|---:|---:|---:|---:|---:|");
    for (i, s) in r.spans(10).iter().enumerate() {
        let side_balanced = |f: &dyn Fn(usize) -> Option<f64>| {
            (0..hz.len())
                .map(|k| bps(f(k)))
                .collect::<Vec<_>>()
                .join(" / ")
        };
        println!(
            "| {} to {} | {:.4} | {:.4} | {} | {} | {} |",
            10 * i,
            (10 * (i + 1)).min(r.minutes.len()),
            s.baseline.size,
            s.joint.size,
            s.share().map_or("n/a".to_string(), pct),
            side_balanced(&|k| s.joint.side_balanced_bps(k)),
            side_balanced(&|k| s.baseline.side_balanced_bps(k))
        );
    }
}
