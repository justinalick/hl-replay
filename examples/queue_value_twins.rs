//! Queue-value twins for one hour (ROADMAP.md M14,
//! `docs/queue-value-plan.md`), as gzipped CSV: one row per twin.
//!
//! ```text
//! cargo run --release --example queue_value_twins -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> \
//!     <COIN> <YYYYMMDD> <HH> <out.csv.gz>
//! ```
//!
//! The hour is reconciled and the queue model is checked first; either
//! failing is an error, and nothing is written. Prices are in units of
//! `10^-px_decimals`, sizes in lots of `10^-sz_decimals`; the first line
//! (a `#` comment) gives both. Times are ns from the start of the hour.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use flate2::Compression;
use flate2::write::GzEncoder;
use hl_replay::oxford::{self, diff::parse_diffs};
use hl_replay::queue_value::{self, Config};
use hl_replay::reconcile::replay_oxford;
use hl_replay::sim::validate_queue_model;
use hl_replay::{Scale, Side};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [diffs, statuses, trades, coin, date, hour, out] = args.as_slice() else {
        eprintln!(
            "usage: queue_value_twins <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <YYYYMMDD> <HH> <out.csv.gz>"
        );
        return ExitCode::FAILURE;
    };
    match run(
        [Path::new(diffs), Path::new(statuses), Path::new(trades)],
        coin,
        date,
        hour,
        Path::new(out),
    ) {
        Ok(summary) => {
            println!("{summary}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Days from 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn hour_start_ns(date: &str, hour: &str) -> Result<u64, Box<dyn std::error::Error>> {
    if date.len() != 8 {
        return Err(format!("date {date}: want YYYYMMDD").into());
    }
    let (y, m, d) = (date[..4].parse()?, date[4..6].parse()?, date[6..].parse()?);
    let h: i64 = hour.parse()?;
    let secs = days_from_civil(y, m, d) * 86_400 + h * 3_600;
    Ok(u64::try_from(secs)? * 1_000_000_000)
}

fn run(
    [diffs, statuses, trades]: [&Path; 3],
    coin: &str,
    date: &str,
    hour: &str,
    out: &Path,
) -> Result<String, Box<dyn std::error::Error>> {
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
    let cfg = Config::plan(hour_start_ns(date, hour)?);
    let twins = queue_value::run(joined.seeded_book()?, &joined.events, &cfg)?;
    let complete = twins
        .iter()
        .filter(|t| t.mids.iter().all(Option::is_some))
        .count();
    let anomalies: u64 = twins.iter().map(|t| t.anomalies).sum();

    let mut w = GzEncoder::new(std::fs::File::create(out)?, Compression::default());
    writeln!(
        w,
        "# coin={coin} date={date} hour={hour} px_decimals={} sz_decimals={}",
        scale.px_decimals, scale.sz_decimals
    )?;
    writeln!(
        w,
        "instant_ns,side,px,ahead,total,back,fill_ns,mid_1s,mid_10s,mid_60s,anomalies"
    )?;
    let opt = |x: Option<f64>| x.map_or(String::new(), |m| m.to_string());
    for t in &twins {
        let side = match t.side {
            Side::Bid => 'b',
            Side::Ask => 'a',
        };
        writeln!(
            w,
            "{},{side},{},{},{},{},{},{},{},{},{}",
            t.instant_ns,
            t.px.0,
            t.ahead.0,
            t.total.0,
            u8::from(t.back),
            t.fill_ns.map_or(String::new(), |f| f.to_string()),
            opt(t.mids[0]),
            opt(t.mids[1]),
            opt(t.mids[2]),
            t.anomalies,
        )?;
    }
    w.finish()?;
    Ok(format!(
        "{coin} {date} {hour}: {} twins, {complete} with every mid, {anomalies} anomalies",
        twins.len()
    ))
}
