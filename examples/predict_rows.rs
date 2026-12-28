//! Rows for the order outcome models (`docs/order-outcomes-plan.md`) from one
//! hour in the Oxford format.
//!
//! ```text
//! cargo run --release --example predict_rows -- <hour dir> <COIN> <out prefix> <ONE_IN> [--time-gap-s S | --node]
//! ```
//!
//! With `--node`, `<hour dir>` holds a node's own files and checkpoints instead.
//!
//! The hour is verified first; a failure is an error and nothing is written.
//! Writes `<out prefix>.placed.f32` and `<out prefix>.hits.f32`, both
//! little-endian `f32` tables, and `<out prefix>.json` with their columns and
//! the counts of what was left out. No order ids or addresses are written.

use std::error::Error;
use std::path::Path;
use std::process::ExitCode;

use hyperghost::predict::{self, FEATURES, First};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeDir, OxfordFiles, Source, Window};
use hyperghost::{Scale, Side};
use serde_json::json;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let (args, gap, node) = match args {
        [a @ .., flag, s] if flag == "--time-gap-s" => (a, Some(s.parse::<u64>()?), false),
        [a @ .., flag] if flag == "--node" => (a, None, true),
        a => (a, None, false),
    };
    let [dir, coin, prefix, one_in] = args else {
        return Err(
            "usage: predict_rows <hour dir> <COIN> <out prefix> <ONE_IN> [--time-gap-s S | --node]"
                .into(),
        );
    };
    let one_in: u32 = one_in.parse()?;
    if one_in == 0 {
        return Err("ONE_IN must be at least 1".into());
    }
    let scale = Scale::for_coin(coin).ok_or_else(|| format!("unknown coin {coin}"))?;
    let dir = Path::new(dir);
    let market = Market::perp(coin, scale.sz_decimals);
    let loaded = if node {
        NodeDir::new(dir, dir).load(&market, Window::default())?
    } else {
        OxfordFiles {
            diffs: dir.join("book_diffs.jsonl.gz"),
            statuses: dir.join("order_statuses.bin.gz"),
            trades: dir.join("trades.jsonl.gz"),
        }
        .load(&market, Window::default())?
    };
    let mut cfg = ReplayConfig::default();
    if let Some(s) = gap {
        cfg.max_time_gap_ns = s
            .checked_mul(1_000_000_000)
            .ok_or("--time-gap-s is too large")?;
    }
    let replay = loaded
        .verify(cfg)
        .map_err(|v| format!("the hour did not verify: {v}"))?
        .into_replay();
    let events = replay.events();
    let start = events.first().map_or(0, |e| e.ts_ns);
    let rows = predict::rows(replay.book(), events, scale, one_in)?;

    let secs = |ns: u64| (ns as f64 / 1e9) as f32;
    let mut placed: Vec<f32> = Vec::new();
    for r in &rows.placed {
        let (kind, dt) = match r.first {
            First::Neither => (0.0, f32::INFINITY),
            First::Fill(t) => (1.0, secs(t)),
            First::Cancel(t) => (2.0, secs(t)),
            First::Other(t) => (3.0, secs(t)),
        };
        placed.extend([
            secs(r.ts_ns - start),
            f32::from(u8::from(r.side == Side::Ask)),
            r.weight as f32,
            kind,
            dt,
            f32::from(u8::from(r.gtc)),
        ]);
        placed.extend(r.x);
    }
    let mut hits: Vec<f32> = Vec::new();
    for r in &rows.hits {
        hits.extend([
            secs(r.ts_ns - start),
            f32::from(u8::from(r.side == Side::Ask)),
            r.usd as f32,
            r.markout_bps[0] as f32,
            r.markout_bps[1] as f32,
            r.markout_bps[2] as f32,
            secs(r.age_ns),
        ]);
        hits.extend(r.x);
    }
    let bytes = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    std::fs::write(format!("{prefix}.placed.f32"), bytes(&placed))?;
    std::fs::write(format!("{prefix}.hits.f32"), bytes(&hits))?;
    let columns = |own: &[&'static str]| own.iter().chain(&FEATURES).copied().collect::<Vec<_>>();
    std::fs::write(
        format!("{prefix}.json"),
        serde_json::to_vec_pretty(&json!({
            "coin": coin,
            "one_in": one_in,
            "start_ns": start,
            "placed_columns": columns(&["t", "ask", "weight", "first", "wait", "gtc"]),
            "hits_columns": columns(&["t", "ask", "usd", "markout_1s", "markout_10s", "markout_60s", "age"]),
            "placed": rows.placed.len(),
            "hits": rows.hits.len(),
            "adds": rows.adds,
            "gone_in_block": rows.gone_in_block,
            "block_fills": rows.block_fills,
            "filled_in_block": rows.filled_in_block,
            "no_quote": rows.no_quote,
        }))?,
    )?;
    Ok(())
}
