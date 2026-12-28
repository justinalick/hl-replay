//! Queue-value twins for one hour (ROADMAP.md M14,
//! `docs/queue-value-plan.md`), as gzipped CSV: one row per twin.
//!
//! ```text
//! cargo run --release --example queue_value_twins -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> \
//!     <COIN> <YYYYMMDD> <HH> <out.csv.gz>
//! ```
//!
//! Prefix the arguments with `--timing` for one row per scheduled instant
//! and horizon instead of the per-twin file (see docs/queue-value.md).
//!
//! The hour is reconciled and the queue model is checked first; either
//! failing is an error, and nothing is written. Prices are in units of
//! `10^-px_decimals`, sizes in lots of `10^-sz_decimals`; the first line
//! (a `#` comment) gives both. Times are ns from the start of the hour.

#[path = "queue_value_twins/timing.rs"]
mod timing;

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use flate2::Compression;
use flate2::write::GzEncoder;
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::queue_value::{self, Config};
use hyperghost::reconcile::replay_oxford;
use hyperghost::sim::validate_queue_model;
use hyperghost::{Scale, Side};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let timing = args.first().is_some_and(|s| s == "--timing");
    let [diffs, statuses, trades, coin, date, hour, out] = &args[usize::from(timing)..] else {
        eprintln!(
            "usage: queue_value_twins [--timing] <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <YYYYMMDD> <HH> <out.csv.gz>"
        );
        return ExitCode::FAILURE;
    };
    match run(
        [Path::new(diffs), Path::new(statuses), Path::new(trades)],
        coin,
        date,
        hour,
        Path::new(out),
        timing,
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

const HOUR_NS: u64 = 3_600_000_000_000;

fn hour_start_ns(date: &str, hour: &str) -> Result<u64, String> {
    if date.len() != 8
        || !date.bytes().all(|b| b.is_ascii_digit())
        || !(1..=2).contains(&hour.len())
        || !hour.bytes().all(|b| b.is_ascii_digit())
    {
        return Err("expected YYYYMMDD and hour 0 through 23".into());
    }
    let start = hyperghost::node::parse_time_ns(&format!(
        "{}-{}-{}T{hour:0>2}:00:00",
        &date[..4],
        &date[4..6],
        &date[6..]
    ))?;
    start
        .checked_add(HOUR_NS)
        .ok_or("hour exceeds nanosecond range")?;
    Ok(start)
}

fn run(
    [diffs, statuses, trades]: [&Path; 3],
    coin: &str,
    date: &str,
    hour: &str,
    out: &Path,
    timing: bool,
) -> Result<String, Box<dyn std::error::Error>> {
    let cfg = Config::plan(hour_start_ns(date, hour)?);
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
    if !recording_ends_in_hour(cfg.start_ns, joined.events.iter().map(|e| e.ts_ns)) {
        return Err(format!("recording must end within UTC hour {date} {hour}").into());
    }
    let v = validate_queue_model(&joined.seeded_book()?, &joined.events)?;
    if v.mismatch_count > 0 {
        return Err(format!("queue model: {} mismatches", v.mismatch_count).into());
    }
    if timing {
        let (_, placements) =
            queue_value::run_with_schedule(joined.seeded_book()?, &joined.events, &cfg)?;
        let mut w = timing::create(out)?;
        writeln!(
            w,
            "# coin={coin} date={date} hour={hour} start_ns={}",
            cfg.start_ns
        )?;
        let summary = timing::write(&mut w, &cfg, &placements)?;
        w.finish()?;
        return Ok(format!("{coin} {date} {hour}: {summary}"));
    }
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

// A seed just before midnight can otherwise satisfy a request for the
// previous hour and collapse every instant onto that one event.
fn recording_ends_in_hour(start: u64, mut times: impl DoubleEndedIterator<Item = u64>) -> bool {
    times
        .next_back()
        .is_some_and(|last| (start..start + HOUR_NS).contains(&last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_output_refuses_to_replace_an_existing_file() {
        let path = std::env::temp_dir().join(format!("hyperghost-timing-{}", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        file.write_all(b"existing").unwrap();
        drop(file);
        let result = timing::create(&path);
        let contents = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(matches!(result, Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists));
        assert_eq!(contents, b"existing");
    }

    #[test]
    fn seed_before_midnight_does_not_select_the_previous_hour() {
        let midnight = hour_start_ns("20251201", "00").unwrap();
        let events = [midnight - 133_000_000, midnight];
        assert!(!recording_ends_in_hour(
            midnight - HOUR_NS,
            events.into_iter()
        ));
        assert!(recording_ends_in_hour(midnight, events.into_iter()));
        assert!(!recording_ends_in_hour(midnight, std::iter::empty()));
    }

    #[test]
    fn calendar_and_hour_boundaries() {
        assert_eq!(hour_start_ns("19700101", "0").unwrap(), 0);
        assert_eq!(
            hour_start_ns("20251201", "00").unwrap(),
            1_764_547_200_000_000_000
        );
        assert!(hour_start_ns("20000229", "23").is_ok());
        for date in ["20250230", "21000229", "202é123", "99991231", "+0251201"] {
            assert!(hour_start_ns(date, "00").is_err());
        }
        for hour in ["24", "-1", "+1", "000", ""] {
            assert!(hour_start_ns("20251201", hour).is_err());
        }
    }
}
