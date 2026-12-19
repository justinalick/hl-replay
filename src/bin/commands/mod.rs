//! Shared report entry points. All input is local.
use hl_replay::execution_cost::{self, Request};
use serde_json::Value;
use std::{collections::BTreeMap, fs, process::ExitCode};
type Flags<'a> = BTreeMap<&'a str, &'a str>;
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

pub(super) const HELP: &str = "hl-replay cost (--book FILE | --demo SOL) --side buy|sell (--size BASE | --quote-budget QUOTE) [--limit PRICE | --limit-bps BPS] [--fee-bps BPS] [--json]\nhl-replay review --fills FILE [--intent FILE] [--json]";
fn run(cmd: &str, args: &[String]) -> Result<(), String> {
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
        let fills = take_file(&mut flags, "--fills")?.ok_or("missing --fills")?;
        let intents = take_file(&mut flags, "--intent")?;
        hl_replay::review::review(&fills, intents.as_deref())?
    };

    if !flags.is_empty() {
        return Err("unknown option".into());
    }
    if compact {
        println!("{report}");
    } else {
        println!("{report:#}");
    }
    Ok(())
}

pub(super) fn command(cmd: &str, args: &[String]) -> ExitCode {
    if matches!(args,[x] if x=="--help"||x=="-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match run(cmd, args) {
        Ok(()) => ExitCode::SUCCESS,

        Err(e) => {
            eprintln!("{e}\n{HELP}");
            ExitCode::from(2)
        }
    }
}
