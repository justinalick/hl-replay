//! `hyperghost order-latency`: measure your order latency in blocks.

use std::io::BufRead;
use std::process::ExitCode;

use hyperghost::node;
use hyperghost::order_latency::{Basis, LatencyConfig, measure, read_log, scan_window};
use hyperghost::source::{NodeDir, Window};

use super::{current_command, help_for, parse_market, usage};

#[derive(Default)]
struct Args {
    dir: Option<String>,
    checkpoints: Option<String>,
    diffs: Vec<String>,
    fills: Vec<String>,
    coin: Option<String>,
    sent: Option<String>,
    from: Option<u64>,
    to: Option<u64>,
    cfg: LatencyConfig,
    json: bool,
    per_order: bool,
}

/// Milliseconds, fractions allowed, as whole ns.
fn ms_to_ns(name: &str, v: &str) -> Result<i64, String> {
    let ms: f64 = v
        .parse()
        .ok()
        .filter(|x: &f64| x.is_finite() && x.abs() < 1e9)
        .ok_or_else(|| format!("{name} needs a number of milliseconds, not {v:?}"))?;
    #[allow(clippy::cast_possible_truncation)] // under 1e15 ns, checked above
    Ok((ms * 1e6).round() as i64)
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut o = Args::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        let num = |name: &str, v: String| {
            v.parse::<u64>()
                .map_err(|_| format!("{name} needs a whole number, not {v:?}"))
        };
        match a.as_str() {
            "--checkpoints" => o.checkpoints = Some(val(a)?),
            "--diffs" => o.diffs.push(val(a)?),
            "--fills" => o.fills.push(val(a)?),
            "--coin" | "--market" => {
                let coin = if a == "--coin" {
                    val(a)?
                } else {
                    parse_market(&val(a)?)?.coin
                };
                if o.coin.as_ref().is_some_and(|old| *old != coin) {
                    return Err("order-latency accepts one market".into());
                }
                o.coin = Some(coin);
            }
            "--sent" => o.sent = Some(val(a)?),
            "--from" => o.from = Some(num(a, val(a)?)?),
            "--to" => o.to = Some(num(a, val(a)?)?),
            "--clock-offset-ms" => o.cfg.clock_offset_ns = ms_to_ns(a, &val(a)?)?,
            "--feed-delay-ms" => {
                o.cfg.feed_delay_ns = u64::try_from(ms_to_ns(a, &val(a)?)?)
                    .map_err(|_| "--feed-delay-ms can't be negative".to_owned())?;
            }
            "--basis" => {
                o.cfg.basis = Some(match val(a)?.as_str() {
                    "node-write" => Basis::NodeWrite,
                    "block-time" => Basis::BlockTime,
                    v => return Err(format!("--basis is node-write or block-time, not {v:?}")),
                });
            }
            "--json" => o.json = true,
            "--per-order" => o.per_order = true,
            s if s.starts_with('-') => return Err(format!("unknown option {s:?}")),
            s if o.dir.is_none() => o.dir = Some(s.to_owned()),
            s => return Err(format!("unexpected argument {s:?}")),
        }
    }
    if (o.dir.is_some() && (!o.fills.is_empty() || !o.diffs.is_empty()))
        || (o.dir.is_none() && o.checkpoints.is_some())
    {
        return Err("choose a node data directory or explicit files, with --checkpoints only in directory mode".into());
    }
    Ok(o)
}

enum Fail {
    Usage(String),
    Run(String),
}

pub(super) fn run(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help_for(current_command().as_deref()));
        return ExitCode::SUCCESS;
    }
    match report(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail::Usage(m)) => usage(&m),
        Err(Fail::Run(m)) => {
            eprintln!("error: {m}");
            ExitCode::from(2)
        }
    }
}

fn report(args: &[String]) -> Result<(), Fail> {
    let o = parse(args).map_err(Fail::Usage)?;
    let coin = o
        .coin
        .clone()
        .ok_or_else(|| Fail::Usage("order-latency needs --market".into()))?;
    let sent = o
        .sent
        .as_ref()
        .ok_or_else(|| Fail::Usage("order-latency needs --sent, your order log".into()))?;
    let heights = o.from.unwrap_or(0)..=o.to.unwrap_or(u64::MAX);
    if heights.is_empty() {
        return Err(Fail::Usage("--from cannot be greater than --to".into()));
    }
    let (diffs, fills): (Vec<std::path::PathBuf>, Vec<std::path::PathBuf>) =
        match (&o.dir, o.diffs.is_empty()) {
            (Some(dir), true) => {
                let cks = o.checkpoints.as_deref().unwrap_or(dir);
                let f = NodeDir::new(dir, cks)
                    .latency_files(Window {
                        from_block: o.from,
                        to_block: o.to,
                    })
                    .map_err(|e| Fail::Run(format!("{dir}: {e}")))?;
                (f.diffs, f.fills)
            }
            (None, false) => (
                o.diffs.iter().map(Into::into).collect(),
                o.fills.iter().map(Into::into).collect(),
            ),
            _ => {
                return Err(Fail::Usage(
                    "give a node data directory, or --diffs files (and --fills)".into(),
                ));
            }
        };
    let log = std::fs::File::open(sent)
        .map_err(|e| e.to_string())
        .and_then(|h| read_log(std::io::BufReader::new(h)))
        .map_err(|e| Fail::Run(format!("{sent}: {e}")))?;
    if log.is_empty() {
        return Err(Fail::Run(format!("{sent}: no orders in the log")));
    }
    let oids: rustc_hash::FxHashSet<u64> = log.iter().map(|r| r.oid).collect();
    let open = |paths: &[std::path::PathBuf], what: &str| -> Result<Box<dyn BufRead>, Fail> {
        node::open_many(paths).map_err(|e| Fail::Run(format!("reading {what}: {e}")))
    };
    let fills = if fills.is_empty() {
        None
    } else {
        Some(open(&fills, "fills")?)
    };
    let scanned = scan_window(open(&diffs, "diffs")?, fills, &coin, &oids, &heights)
        .map_err(|e| Fail::Run(format!("reading node files: {e}")))?;
    let rep = measure(&scanned, &log, o.cfg);
    if o.json {
        let mut v = serde_json::to_value(&rep).map_err(|e| Fail::Run(e.to_string()))?;
        if let Some(m) = v.as_object_mut() {
            if !o.per_order {
                m.remove("orders");
            }
            let q = |p| rep.place.quantile(p).map(std::num::NonZeroU64::get);
            m.insert(
                "sim_latency".into(),
                serde_json::json!({"p50": q(0.5), "p90": q(0.9), "p99": q(0.99)}),
            );
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| Fail::Run(e.to_string()))?
        );
    } else {
        print!("{}", rep.to_text());
    }
    if rep.place.measured == 0 {
        return Err(Fail::Run(
            "no order could be measured (reasons above)".into(),
        ));
    }
    Ok(())
}
