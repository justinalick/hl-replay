//! Exploratory follow-up to the held-out fill test (not preregistered; see
//! `docs/fidelity.md`): how much of the real fill notional left a trace in
//! the rest of the book ([`fidelity::visible_fills`]), next to what the
//! twin predicted, by order type and fate. Same orders as `holdout_sums`.
//!
//! ```text
//! cargo run --release --example holdout_visibility -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <LABEL> [N]
//! ```

use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

use hyperghost::Scale;
use hyperghost::fidelity::{self, Fate};
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::sim::Tif;
use serde_json::json;

fn seed(label: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("hl-replay-fidelity:{label}").bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn main() -> ExitCode {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if !(5..=6).contains(&a.len()) {
        eprintln!("usage: holdout_visibility <diffs> <statuses> <trades> <COIN> <LABEL> [N]");
        return ExitCode::FAILURE;
    }
    let n = a.get(5).map_or(Ok(3000), |s| s.parse()).unwrap_or(3000);
    match run(&a, n) {
        Ok(v) => {
            println!("{v}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(a: &[String], n: usize) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let (coin, label) = (&a[3], &a[4]);
    let scale = Scale::for_coin(coin).ok_or_else(|| format!("unknown coin {coin}"))?;
    let statuses = oxford::parse_statuses(&oxford::read_gz(Path::new(&a[1]))?)?;
    let trades = oxford::parse_trades(&oxford::read_gz(Path::new(&a[2]))?, coin, scale)?;
    let joined = oxford::join(
        &parse_diffs(&oxford::read_gz(Path::new(&a[0]))?, coin, scale)?,
        &statuses,
        &trades,
        scale,
    );
    replay_oxford(&joined, &statuses, scale)?;
    let start = joined.seeded_book()?;
    let events = &joined.events;
    let cands = fidelity::candidates(events);
    let picked = fidelity::sample(&cands.eligible, seed(label), n);
    let held = fidelity::holdout(&start, events, &picked)?;
    let seen = fidelity::visible_fills(&start, events, &picked)?;
    // USD per lot-tick: price and size are fixed-point.
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_wrap)]
    let usd = |px: i64, lots: u64| {
        px as f64 / 10f64.powi(scale.px_decimals as i32) * lots as f64
            / 10f64.powi(scale.sz_decimals as i32)
    };
    let mut cells: BTreeMap<String, [f64; 5]> = BTreeMap::new();
    for h in held.iter().filter(|h| h.excluded.is_none()) {
        let key = format!(
            "{}/{}",
            if h.tif == Tif::Gtc { "gtc" } else { "alo" },
            match h.fate {
                Fate::Filled => "filled",
                Fate::Canceled => "canceled",
                Fate::Live => "live",
            }
        );
        let c = cells.entry(key).or_default();
        c[0] += 1.0;
        c[1] += usd(h.px.0, h.filled.0);
        c[2] += usd(h.px.0, seen.get(&h.oid).copied().unwrap_or(0));
        c[3] += usd(h.px.0, h.twin_filled.0.min(h.filled.0));
        c[4] += usd(h.px.0, h.exact_filled.0.min(h.filled.0));
    }
    Ok(json!({
        "label": label,
        "coin": coin,
        "fields": ["n", "real_usd", "visible_usd", "twin_usd", "exact_usd"],
        "cells": cells,
    }))
}
