//! Shared report entry points. All input is local.
// Make short writes and flush failures visible to the caller. A single
// lock keeps concurrent library calls from interleaving a formatted row.
pub(super) fn write_report(args: std::fmt::Arguments<'_>) -> Result<(), String> {
    use std::io::Write as _;
    let mut out = std::io::stdout().lock();
    out.write_fmt(args)
        .and_then(|()| out.flush())
        .map_err(|err| format!("writing stdout: {err}"))
}

macro_rules! report {
    ($($arg:tt)*) => {
        $crate::cli::commands::write_report(format_args!($($arg)*))?
    };
}

macro_rules! reportln {
    ($($arg:tt)*) => {
        report!("{}\n", format_args!($($arg)*))
    };
}

mod fill_test;
mod forecast;
mod holdout;
mod matching;
mod odds;

use hyperghost::execution_cost::{self, Request};
use hyperghost::source::NodeDir;
#[cfg(feature = "tools")]
use hyperghost::{benchmark, review};
use serde_json::Value;
use std::{collections::BTreeMap, fs, process::ExitCode};
type Flags<'a> = BTreeMap<&'a str, &'a str>;

/// The recording in `dir`. Archives from `extract` keep their checkpoints in
/// `dir/checkpoints`.
fn node_dir(dir: &str) -> NodeDir {
    let nested = std::path::Path::new(dir).join("checkpoints");
    NodeDir::new(dir, if nested.is_dir() { nested } else { dir.into() })
}

fn take_file(flags: &mut Flags, key: &str) -> Result<Option<String>, String> {
    flags
        .remove(key)
        .map(|p| fs::read_to_string(p).map_err(|_| format!("cannot read {key}")))
        .transpose()
}

fn cost(f: &mut Flags) -> Result<Value, String> {
    let demo = f.remove("--demo");
    let input = take_file(f, "--book")?;
    let depth = match (demo, input.as_deref()) {
        (Some("SOL"), None) => execution_cost::DEMO,
        (None, Some(s)) => s,
        _ => return Err("choose --demo SOL or --book FILE".into()),
    };
    let req = Request {
        side: f.remove("--side").ok_or("missing --side")?.into(),
        size: f.remove("--size").map(String::from),
        quote_budget: f.remove("--quote-budget").map(String::from),
        limit: f.remove("--limit").map(String::from),
        limit_bps: f
            .remove("--limit-bps")
            .map(str::parse)
            .transpose()
            .map_err(|_| "invalid limit bps")?,
        fee_bps: f
            .remove("--fee-bps")
            .unwrap_or("0")
            .parse()
            .map_err(|_| "invalid fee bps")?,
    };
    let mut report = execution_cost::snapshot(depth, &req)?;
    report["synthetic"] = Value::Bool(demo.is_some());
    Ok(report)
}

/// `review` and `benchmark` need the optional dependencies of feature "tools".
#[cfg(not(feature = "tools"))]
pub(super) fn needs_tools(cmd: &str) -> String {
    format!(
        "`{cmd}` needs the tools feature: cargo install --locked hyperghost --features tools \
         (the Python wheel includes it)"
    )
}

#[cfg(feature = "tools")]
fn benchmark(args: &[String]) -> Result<bool, String> {
    match args {
        [s] if s == "--uncertainty" => reportln!("{}", benchmark::uncertainty()?),
        [s] if s == "--html" => report!("{}", benchmark::HTML),
        [s] if s == "--csv" => report!("{}", benchmark::HOURS),
        [s] if s == "--inputs" => report!("{}", benchmark::INPUTS),
        [s, p] if s == "--verify" => {
            let v = benchmark::verify(std::path::Path::new(p))?;
            reportln!("{v}");
            return Ok(
                v["mismatches"] == serde_json::json!([]) && v["missing"] == serde_json::json!([])
            );
        }
        _ => return Err("choose --html, --csv, --inputs, --uncertainty or --verify DIR".into()),
    }
    Ok(true)
}

#[cfg(not(feature = "tools"))]
fn benchmark(_: &[String]) -> Result<bool, String> {
    Err(needs_tools("benchmark"))
}

#[cfg(feature = "tools")]
fn review(flags: &mut Flags) -> Result<Value, String> {
    let fills = take_file(flags, "--fills")?.ok_or("missing --fills")?;
    let intents = take_file(flags, "--intent")?;
    review::review(&fills, intents.as_deref())
}

#[cfg(not(feature = "tools"))]
fn review(_: &mut Flags) -> Result<Value, String> {
    Err(needs_tools("review"))
}

fn run(cmd: &str, args: &[String]) -> Result<bool, String> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        reportln!("{}", super::help_for(Some(cmd)));
        return Ok(true);
    }
    if cmd == "forecast" {
        return forecast::run(args);
    }
    if cmd == "odds" {
        return odds::run(args);
    }
    if cmd == "fill-test" {
        return fill_test::run(args);
    }
    if cmd == "holdout" {
        return holdout::run(args);
    }
    if cmd == "matching" {
        return matching::run(args);
    }
    if cmd == "benchmark" {
        return benchmark(args);
    }
    let mut flags = Flags::new();
    let mut compact = false;
    let mut it = args.iter().map(String::as_str);
    while let Some(k) = it.next() {
        if k == "--json" {
            compact = true;
            continue;
        }
        let v = it
            .next()
            .filter(|x| !x.starts_with("--"))
            .ok_or("missing flag value")?;
        if flags.insert(k, v).is_some() {
            return Err("duplicate flag".into());
        }
    }
    let report = if cmd == "cost" {
        cost(&mut flags)?
    } else {
        review(&mut flags)?
    };
    if !flags.is_empty() {
        return Err("unknown option".into());
    }
    if compact {
        reportln!("{report}");
    } else {
        reportln!("{report:#}");
    }
    Ok(true)
}

pub(super) fn command(cmd: &str, args: &[String]) -> ExitCode {
    match run(cmd, args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => super::usage(&e),
    }
}
