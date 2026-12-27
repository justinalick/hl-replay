//! M19: list the blocks of one hour whose events are not one sorted run
//! (DESIGN.md D3), one JSON object per line on stdout, with every event of
//! the block in execution order, so they can be matched by oid to the
//! node's ordered actions (`scripts/m19_explain.py`).
//!
//! ```text
//! cargo run --release --example split_blocks -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> [EVERY]
//! ```
//!
//! With `EVERY`, it lists the other blocks instead: every `EVERY`-th block
//! that is one sorted run, to look for wrong labels the sort cannot show
//! (`docs/sorted-labels.md`).
//!
//! The hour is reconciled first; a failure is an error and nothing is
//! written. The last line is a summary: blocks, split blocks.

use std::path::Path;
use std::process::ExitCode;

use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::replay::next_block;
use hyperghost::{Class, EventKind, RemoveReason, Scale, Side};
use serde_json::json;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (files, every) = args.split_at(args.len().min(4));
    let every = match every {
        [] => Some(None),
        [n] => n.parse().ok().filter(|&n: &u64| n > 0).map(Some),
        _ => None,
    };
    let ([diffs, statuses, trades, coin], Some(every)) = (files, every) else {
        eprintln!(
            "usage: split_blocks <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> [EVERY]"
        );
        return ExitCode::FAILURE;
    };
    match run(
        [Path::new(diffs), Path::new(statuses), Path::new(trades)],
        coin,
        every,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn class(c: Class) -> &'static str {
    match c {
        Class::Lead => "lead",
        Class::Maker => "maker",
        Class::Cancel => "cancel",
        Class::Taker => "taker",
    }
}

fn run(
    [diffs, statuses, trades]: [&Path; 3],
    coin: &str,
    every: Option<u64>,
) -> Result<(), Box<dyn std::error::Error>> {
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
    let ev = &joined.events;
    // Taker oid of every fill event: the k-th fill is joined.trades[k].
    let mut taker = vec![None; ev.len()];
    let mut k = 0;
    for (i, e) in ev.iter().enumerate() {
        if matches!(e.kind, EventKind::Fill { .. }) {
            taker[i] = Some(joined.trades[k].taker_oid);
            k += 1;
        }
    }
    let (mut start, mut index, mut split, mut sorted) = (0, 0u64, 0u64, 0u64);
    while let Some(b) = next_block(ev, start, index) {
        let one_run = b.batches == 1;
        split += u64::from(!one_run);
        sorted += u64::from(one_run);
        if every.map_or(!one_run, |n| one_run && sorted % n == 0) {
            let events: Vec<_> = (b.start..b.end)
                .map(|i| {
                    let e = &ev[i];
                    let kind = match e.kind {
                        EventKind::Add { .. } => "add",
                        EventKind::Fill { .. } => "fill",
                        EventKind::Resize { .. } => "resize",
                        EventKind::Remove { reason } => match reason {
                            RemoveReason::Fill => "remove_fill",
                            RemoveReason::Cancel => "remove_cancel",
                            RemoveReason::SystemCancel(_) => "remove_system",
                            RemoveReason::Unknown => "remove",
                        },
                    };
                    json!({
                        "oid": e.oid,
                        "side": if e.side == Side::Bid { "b" } else { "a" },
                        "px": e.px.0,
                        "kind": kind,
                        "class": class(e.class),
                        "taker_oid": taker[i],
                    })
                })
                .collect();
            println!(
                "{}",
                json!({"ts_ns": b.ts_ns, "block": b.index, "batches": b.batches, "events": events})
            );
        }
        start = b.end;
        index += 1;
    }
    println!("{}", json!({"summary": {"blocks": index, "split": split}}));
    Ok(())
}
