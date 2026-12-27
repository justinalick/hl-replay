//! Exploratory follow-up to the held-out fill test on node data
//! (`docs/fidelity-node.md`): for every order the test can hold out, how
//! much of its real fill size left a trace in the rest of the book
//! ([`fidelity::visible_fills`]). The node counterpart of
//! `holdout_visibility`; join its rows with `holdout_node`'s by order id.
//!
//! ```text
//! cargo run --release --example holdout_trace_node -- \
//!     <node dir> <checkpoints dir> <COIN> <LABEL> \
//!     [--from B] [--to B] [--markets DIR] [--sz-decimals D] [--dump FILE.gz]
//! ```
//!
//! `--dump` also writes the window's start book and events as tab-separated
//! text (gzip), for checks outside this crate. It holds order ids: keep it
//! off the repo.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use hyperghost::fidelity;
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeDir, Source, Window};
use hyperghost::{Book, Event, EventKind, RemoveReason, Side};
use serde_json::json;

fn main() -> ExitCode {
    match run() {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!(
                "usage: holdout_trace_node <node dir> <checkpoints dir> <COIN> <LABEL> [--from B] [--to B] [--markets DIR] [--sz-decimals D] [--dump FILE.gz]\nerror: {e}"
            );
            ExitCode::FAILURE
        }
    }
}

fn side(s: Side) -> char {
    if s == Side::Ask { 'A' } else { 'B' }
}

/// Start book (`S` rows, each level front first) and events (`E` rows).
fn dump(path: &str, start: &Book, events: &[Event]) -> std::io::Result<()> {
    let file = std::fs::File::create(path)?;
    let mut w = std::io::BufWriter::new(flate2::write::GzEncoder::new(
        file,
        flate2::Compression::fast(),
    ));
    for s in [Side::Bid, Side::Ask] {
        for (px, _) in start.levels_best_first(s) {
            for (oid, sz) in start.level_orders(s, px) {
                writeln!(w, "S\t{}\t{}\t{oid}\t{}", side(s), px.0, sz.0)?;
            }
        }
    }
    for e in events {
        let (kind, first, second, extra) = match e.kind {
            EventKind::Add { sz, insert_before } => ('A', sz.0, 0, insert_before.unwrap_or(0)),
            EventKind::Fill { before, after } => ('F', before.0, after.0, 0),
            EventKind::Resize { before, after } => ('Z', before.0, after.0, 0),
            EventKind::Remove { reason } => (
                'R',
                0,
                0,
                match reason {
                    RemoveReason::Fill => 1,
                    RemoveReason::Cancel => 2,
                    RemoveReason::SystemCancel(_) => 3,
                    RemoveReason::Unknown => 4,
                },
            ),
        };
        writeln!(
            w,
            "E\t{}\t{}\t{}\t{}\t{}\t{kind}\t{first}\t{second}\t{extra}\t{}",
            e.ts_ns,
            e.block.unwrap_or(0),
            e.oid,
            side(e.side),
            e.px.0,
            e.class as u8
        )?;
    }
    w.flush()
}

fn run() -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let mut pos = Vec::new();
    let (mut from, mut to, mut markets, mut szd, mut out) = (None, None, None, None, None);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--from" => from = Some(val()?.parse()?),
            "--to" => to = Some(val()?.parse()?),
            "--markets" => markets = Some(val()?),
            "--sz-decimals" => szd = Some(val()?.parse()?),
            "--dump" => out = Some(val()?),
            _ => pos.push(a),
        }
    }
    if pos.len() != 4 {
        return Err("expected <node dir> <checkpoints dir> <COIN> <LABEL>".into());
    }
    let (coin, label) = (&pos[2], &pos[3]);
    let market = match (&markets, szd) {
        (Some(dir), _) => hyperghost::Markets::from_info_dir(dir)?.get(coin)?.clone(),
        (None, Some(d)) => Market::perp(coin, d),
        (None, None) => Market::perp(
            coin,
            hyperghost::Scale::for_coin(coin)
                .ok_or("give --markets or --sz-decimals for this coin")?
                .sz_decimals,
        ),
    };
    let w = Window {
        from_block: from,
        to_block: to,
    };
    let files = NodeDir::new(Path::new(&pos[0]), Path::new(&pos[1])).files(w)?;
    let has_statuses = !files.statuses.is_empty();
    let loaded = files.load(&market, w)?;
    let window = loaded
        .verify(ReplayConfig::default())
        .map_err(|v| format!("the window did not verify: {v}"))?;
    let replay = window.into_replay();
    let start = replay.book().clone();
    let events = replay.events();
    if let Some(p) = &out {
        dump(p, &start, events)?;
    }
    let cands = fidelity::candidates_with(events, !has_statuses);
    let seen = fidelity::visible_fills(&start, events, &cands.eligible)?;
    let mut rows: Vec<(u64, u64)> = seen.into_iter().filter(|&(_, v)| v > 0).collect();
    rows.sort_unstable();
    Ok(json!({
        "label": label,
        "coin": coin,
        "px_decimals": market.scale.px_decimals,
        "sz_decimals": market.scale.sz_decimals,
        "candidates": cands.eligible.len(),
        "columns": ["oid", "visible"],
        "rows": rows,
    }))
}
