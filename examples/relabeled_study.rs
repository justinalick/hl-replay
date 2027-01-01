//! Issue 30 sensitivity: the cancel-first study on one hour, first with
//! Oxford's event classes, then with the classes of the node actions
//! behind each event in the blocks that are not one sorted run (DESIGN.md
//! S9). The new classes come from `scripts/m19_explain.py --labels`: one
//! JSON line per block, `{"ts_ns": .., "classes": [..]}`, a class per
//! event of the block in execution order, or `null` to keep Oxford's.
//!
//! ```text
//! cargo run --release --example relabeled_study -- \
//!     <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <labels.jsonl>
//! ```
//!
//! The hour is reconciled first. Labels must cover blocks of the hour with
//! the same number of events, or the run fails. Only the class changes:
//! every event keeps its place, so the book after each block is the same.

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;

use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::replay::next_block;
use hyperghost::study::{self, Arm, DEFAULT_HORIZONS_NS, Report};
use hyperghost::{Class, Event, EventKind, Scale};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [diffs, statuses, trades, coin, labels] = args.as_slice() else {
        eprintln!(
            "usage: relabeled_study <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <labels.jsonl>"
        );
        return ExitCode::FAILURE;
    };
    match run(
        [Path::new(diffs), Path::new(statuses), Path::new(trades)],
        coin,
        Path::new(labels),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn class(s: &str) -> Result<Class, String> {
    match s {
        "lead" => Ok(Class::Lead),
        "maker" => Ok(Class::Maker),
        "cancel" => Ok(Class::Cancel),
        "taker" => Ok(Class::Taker),
        _ => Err(format!("unknown class {s}")),
    }
}

/// Block time -> new class per event (None keeps Oxford's).
type Labels = HashMap<u64, Vec<Option<Class>>>;

fn read_labels(path: &Path) -> Result<Labels, Box<dyn std::error::Error>> {
    let mut out = HashMap::new();
    for line in std::fs::read_to_string(path)?.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(line)?;
        let ts = v["ts_ns"].as_u64().ok_or("label line without ts_ns")?;
        let classes = v["classes"]
            .as_array()
            .ok_or("label line without classes")?
            .iter()
            .map(|c| match c {
                serde_json::Value::Null => Ok(None),
                serde_json::Value::String(s) => class(s).map(Some),
                _ => Err(format!("block {ts}: expected a class string or null")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        if out.insert(ts, classes).is_some() {
            return Err(format!("duplicate label block {ts}").into());
        }
    }
    Ok(out)
}

/// Apply the labels; returns (blocks relabeled, events whose class changed)
/// and adds to `ran_late` the places of the post-only adds labeled taker.
fn relabel(
    events: &mut [Event],
    labels: &Labels,
    ran_late: &mut Vec<usize>,
) -> Result<(usize, usize), String> {
    let mut spans = Vec::new();
    let (mut start, mut index) = (0, 0u64);
    while let Some(b) = next_block(events, start, index) {
        if let Some(l) = labels.get(&b.ts_ns) {
            if l.len() != b.end - b.start {
                return Err(format!(
                    "block {}: {} labels for {} events",
                    b.ts_ns,
                    l.len(),
                    b.end - b.start
                ));
            }
            spans.push((b.start, b.ts_ns));
        }
        start = b.end;
        index += 1;
    }
    if spans.len() != labels.len() {
        return Err(format!(
            "{} labeled blocks, {} found in the hour",
            labels.len(),
            spans.len()
        ));
    }
    let mut changed = 0;
    for (s, ts) in &spans {
        for (i, (e, c)) in events[*s..].iter_mut().zip(&labels[ts]).enumerate() {
            if let Some(c) = *c {
                changed += usize::from(e.class != c);
                if (e.class, c) == (Class::Maker, Class::Taker)
                    && matches!(e.kind, EventKind::Add { .. })
                {
                    ran_late.push(s + i);
                }
                e.class = c;
            }
        }
    }
    Ok((spans.len(), changed))
}

fn run(
    [diffs, statuses, trades]: [&Path; 3],
    coin: &str,
    labels: &Path,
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
    let iocs = study::unfilled_iocs(&statuses, scale)?;
    // A post-only add labeled taker ran with the takers and takes nothing.
    let study = |events: &[Event], ran_late: &[usize]| {
        study::priority_rules_relabeled(
            joined.seeded_book()?,
            events,
            scale,
            &DEFAULT_HORIZONS_NS,
            &iocs,
            1,
            ran_late,
        )
        .map_err(Box::<dyn std::error::Error>::from)
    };
    let before = study(&joined.events, &[])?;
    let mut events = joined.events.clone();
    let mut ran_late = Vec::new();
    let (blocks, changed) = relabel(&mut events, &read_labels(labels)?, &mut ran_late)?;
    let after = study(&events, &ran_late)?;
    println!("relabeled blocks: {blocks}, events whose class changed: {changed}");
    println!("| | Oxford classes | node-action classes |");
    println!("|---|---:|---:|");
    line("batches", &before, &after, |r| r.batches.to_string());
    line("user cancels of live orders", &before, &after, |r| {
        r.cancels.to_string()
    });
    line("of them in batches with takers", &before, &after, |r| {
        r.cancels_with_takers.to_string()
    });
    line(
        "share of traded size to canceled quotes, joint plus unfilled IOCs",
        &before,
        &after,
        |r| pct(r.joint_ioc.size / r.baseline.size),
    );
    line("same, joint (0.1.2 arm)", &before, &after, |r| {
        pct(r.after_all_joint.size / r.baseline.size)
    });
    line(
        "of the first: displaced from other makers",
        &before,
        &after,
        |r| pct(r.joint_ioc.by_source[0].size / r.baseline.size),
    );
    line(
        "of the first: added at most (resting takers, unfilled IOCs)",
        &before,
        &after,
        |r| pct((r.joint_ioc.by_source[1].size + r.joint_ioc.by_source[2].size) / r.baseline.size),
    );
    line(
        "post-only arm: share of traded size (priority-rules.md)",
        &before,
        &after,
        |r| pct(r.post_only.size / r.baseline.size),
    );
    for (h, hz) in DEFAULT_HORIZONS_NS.iter().enumerate() {
        let name = if *hz == 0 {
            "block end".to_string()
        } else {
            format!("{} s", hz / 1_000_000_000)
        };
        line(
            &format!("gap at {name}, joint plus IOCs minus baseline (sb bps)"),
            &before,
            &after,
            |r| gap(&r.joint_ioc, &r.baseline, h),
        );
        line(
            &format!("gap at {name}, post-only arm minus baseline (sb bps)"),
            &before,
            &after,
            |r| gap(&r.post_only, &r.baseline, h),
        );
    }
    Ok(())
}

fn line(name: &str, a: &Report, b: &Report, f: impl Fn(&Report) -> String) {
    println!("| {name} | {} | {} |", f(a), f(b));
}

fn pct(x: f64) -> String {
    format!("{:.2}%", 100.0 * x)
}

fn gap(arm: &Arm, base: &Arm, h: usize) -> String {
    match (arm.side_balanced_bps(h), base.side_balanced_bps(h)) {
        (Some(a), Some(b)) => format!("{:+.2}", a - b),
        _ => "n/a".into(),
    }
}

#[test]
fn labels_require_explicit_classes_and_unique_blocks() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path();
    let line = r#"{"ts_ns":1,"classes":[null,"maker"]}"#;
    std::fs::write(path, line).unwrap();
    assert_eq!(read_labels(path).unwrap()[&1], [None, Some(Class::Maker)]);
    std::fs::write(path, line.replace("null", "false")).unwrap();
    assert!(read_labels(path).is_err());
    std::fs::write(path, format!("{line}\n{line}")).unwrap();
    assert!(read_labels(path).is_err());
}
