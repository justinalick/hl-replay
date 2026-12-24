//! Backlog B8: measure order latency in blocks from an order log and the
//! node's files, on the public node fixture.
//!
//! No real order log is public, so "the user" is pseudonym 0x...0f of the
//! pseudonymized SOL fixture and the send times are made here from the
//! fixture's own clocks, which fixes the right answer in advance.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::process::Command;

use hl_replay::order_latency::{Basis, LatencyConfig, LogRow, measure, reason, scan};
use hl_replay::own::{self, OwnConfig, Sent};
use hl_replay::replay::ReplayConfig;
use hl_replay::source::{Market, NodeFiles, Source, Window};
use rustc_hash::FxHashSet;

const NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const DIFFS: &str = "sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz";
const FILLS: &str = "sol_1260150001_1260160000_node_fills.jsonl.gz";
const USER: &str = "0x000000000000000000000000000000000000000f";

/// One fixture block, read here with its own code.
struct Block {
    stamp_ns: u64,
    written_ns: u64,
    touches: bool,
    /// The user's adds and removes in it.
    adds: Vec<u64>,
    removes: Vec<u64>,
}

fn blocks() -> Vec<Block> {
    use std::io::BufRead;
    let r = hl_replay::node::open(format!("{NODE}/{DIFFS}")).unwrap();
    r.lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(&l.unwrap()).unwrap();
            let t = |k: &str| hl_replay::node::parse_time_ns(v[k].as_str().unwrap()).unwrap();
            let ev = v["events"].as_array().unwrap();
            let mine = |new: bool| -> Vec<u64> {
                ev.iter()
                    .filter(|e| e["user"] == USER && e["raw_book_diff"].get("new").is_some() == new)
                    .filter(|e| new || e["raw_book_diff"] == "remove")
                    .map(|e| e["oid"].as_u64().unwrap())
                    .collect()
            };
            Block {
                stamp_ns: t("block_time"),
                written_ns: t("local_time"),
                touches: !ev.is_empty(),
                adds: mine(true),
                removes: mine(false),
            }
        })
        .collect()
}

fn scanned(oids: &FxHashSet<u64>, fills: bool) -> hl_replay::order_latency::Scan {
    let d = hl_replay::node::open(format!("{NODE}/{DIFFS}")).unwrap();
    let f = fills.then(|| hl_replay::node::open(format!("{NODE}/{FILLS}")).unwrap());
    scan(d, f, "SOL", oids).unwrap()
}

/// Every order sent 1 ms after the node wrote the block `k` before its
/// landing block: the chain lag is `k` by construction, and the replay lag
/// is the count of SOL blocks in between, counted here independently.
#[test]
fn the_lag_of_a_log_built_from_the_fixture_is_the_lag_built_in() {
    const K: usize = 5;
    let b = blocks();
    assert_eq!(b.len(), 10_000);
    let mut log = Vec::new();
    let mut want: BTreeMap<u64, usize> = BTreeMap::new();
    let mut early = 0;
    for (i, blk) in b.iter().enumerate() {
        for &oid in &blk.adds {
            if i < K {
                // Sent before the first block was written.
                early += 1;
                log.push(LogRow {
                    oid,
                    sent_ns: b[0].written_ns - 1,
                    ..LogRow::default()
                });
                continue;
            }
            log.push(LogRow {
                oid,
                sent_ns: b[i - K].written_ns + 1_000_000,
                ..LogRow::default()
            });
            let replay = b[i - K + 1..=i].iter().filter(|x| x.touches).count() as u64;
            *want.entry(replay).or_default() += 1;
        }
    }
    assert_eq!(log.len(), 702);
    let oids: FxHashSet<u64> = log.iter().map(|r| r.oid).collect();
    let rep = measure(&scanned(&oids, false), &log, LatencyConfig::default());
    eprintln!("{}", rep.to_text());
    assert_eq!(rep.basis, Basis::NodeWrite);
    assert_eq!((rep.chain_blocks, rep.replay_blocks), (10_000, 8_259));
    assert_eq!((rep.gaps, rep.repeated_lines), (0, 0));
    assert_eq!(rep.given, 702);
    assert_eq!(rep.place.measured, 702 - early);
    assert_eq!(
        rep.place.chain_blocks,
        BTreeMap::from([(K as u64, 702 - early)])
    );
    assert_eq!(rep.place.replay_blocks, want);
    assert_eq!(
        rep.place
            .excluded
            .get(reason::BEFORE_DATA)
            .copied()
            .unwrap_or(0),
        early
    );
    for o in &rep.orders {
        assert_eq!(o.landed_height - o.seen_height, K as u64);
    }
    // The trap this command exists for: by block time, blocks the node had
    // not written yet count as seen, and the same orders read much shorter.
    let (p50, _, mean) = rep.block_time_basis.unwrap();
    assert!(p50.unwrap() < rep.place.quantile(0.5).unwrap().get());
    assert!(mean.unwrap() + 2.0 < rep.place.mean_replay_blocks.unwrap());
    // On this fixture the node wrote a block about a quarter second after
    // its stamp, three to four blocks' worth.
    let [lag50, _] = rep.write_lag_ms.unwrap();
    assert!((200.0..300.0).contains(&lag50), "{lag50}");
    assert_eq!(rep.floor_replay_blocks, Some([4, 13]));
    // A clock 50 ms ahead moves the answer by about a block: the report
    // says so instead of hiding it.
    let ahead = rep.sensitivity.iter().find(|s| s.shift_ms == 50).unwrap();
    assert!(ahead.mean.unwrap() > rep.place.mean_replay_blocks.unwrap() + 0.5);
    assert_eq!(
        rep.sim_config(0.5).unwrap().latency,
        rep.place.quantile(0.5).unwrap()
    );
}

/// On block time, with the same send times, this module and `own-orders`
/// (which replays the book and counts replay blocks its own way) must give
/// every order the same lag in replay blocks.
#[test]
fn on_block_time_it_agrees_with_own_orders_order_by_order() {
    let b = blocks();
    let mut log = Vec::new();
    for (i, blk) in b.iter().enumerate().skip(40) {
        for &oid in &blk.adds {
            // 3 to 9 chain blocks before the landing block's stamp.
            let back = 3 + usize::try_from(oid % 7).unwrap();
            log.push(LogRow {
                oid,
                sent_ns: b[i - back].stamp_ns + 1,
                ..LogRow::default()
            });
        }
    }
    let oids: FxHashSet<u64> = log.iter().map(|r| r.oid).collect();
    let cfg = LatencyConfig {
        basis: Some(Basis::BlockTime),
        ..LatencyConfig::default()
    };
    let rep = measure(&scanned(&oids, false), &log, cfg);
    assert_eq!(rep.basis, Basis::BlockTime);
    let mine: HashMap<u64, (u64, u64)> = rep
        .orders
        .iter()
        .map(|o| (o.oid, (o.replay_blocks, o.chain_blocks)))
        .collect();

    let files = NodeFiles {
        diffs: vec![format!("{NODE}/{DIFFS}").into()],
        fills: vec![format!("{NODE}/{FILLS}").into()],
        statuses: vec![],
        checkpoints: vec![
            format!("{NODE}/sol_1260150000_l4_checkpoint.json.gz").into(),
            format!("{NODE}/sol_1260160000_l4_checkpoint.json.gz").into(),
        ],
        heights: None,
    };
    let sol = Market::perp("SOL", 2);
    let loaded = files.load(&sol, Window::default()).unwrap();
    let w = loaded.verify(ReplayConfig::default()).unwrap();
    let sent: HashMap<u64, Sent> = log
        .iter()
        .map(|r| {
            (
                r.oid,
                Sent {
                    place_ns: r.sent_ns,
                    cancel_ns: None,
                },
            )
        })
        .collect();
    let own = own::own_orders(w, sol.scale, &oids, &sent, None, OwnConfig { max_k: 1 }).unwrap();
    let (mut compared, mut longer) = (0, 0);
    for o in &own.orders {
        let (replay, chain) = mine[&o.oid];
        assert_eq!(o.lag_blocks, Some(replay), "oid {}", o.oid);
        // In chain blocks `own-orders` counts from the last block that
        // touches the coin, so it reads longer wherever the blocks just
        // before the send did not touch it. This module counts from the
        // last block of any kind.
        let theirs = o.lag_heights.unwrap();
        assert!(theirs >= chain, "oid {}", o.oid);
        longer += usize::from(theirs > chain);
        compared += 1;
    }
    assert!(compared > 600, "{compared}");
    assert!(longer > 0 && longer < compared / 4, "{longer}");
}

/// Cancels: a removal counts as your cancel only when the fills show no
/// trade of the order in that block.
#[test]
fn cancels_are_measured_only_where_the_fills_rule_out_a_trade() {
    let b = blocks();
    let mut landed: HashMap<u64, usize> = HashMap::new();
    let mut log = Vec::new();
    for (i, blk) in b.iter().enumerate() {
        for &oid in &blk.adds {
            landed.insert(oid, i);
        }
        for &oid in &blk.removes {
            let Some(&a) = landed.get(&oid) else { continue };
            if a < 6 || i < a + 6 {
                continue;
            }
            log.push(LogRow {
                oid,
                sent_ns: b[a - 4].written_ns + 1,
                cancel_sent_ns: Some(b[i - 6].written_ns + 1),
                ..LogRow::default()
            });
        }
    }
    assert!(log.len() > 300, "{}", log.len());
    let oids: FxHashSet<u64> = log.iter().map(|r| r.oid).collect();
    let rep = measure(&scanned(&oids, true), &log, LatencyConfig::default());
    let traded = rep
        .cancel
        .excluded
        .get(reason::CANCEL_TRADED)
        .copied()
        .unwrap_or(0);
    assert!(traded > 0, "some of these orders were removed by a fill");
    assert_eq!(rep.cancel.measured + traded, log.len());
    assert_eq!(
        rep.cancel.chain_blocks,
        BTreeMap::from([(6, rep.cancel.measured)])
    );
    assert_eq!(rep.place.chain_blocks, BTreeMap::from([(4, log.len())]));
    let none = measure(&scanned(&oids, false), &log, LatencyConfig::default());
    assert_eq!(none.cancel.measured, 0);
    assert_eq!(
        none.cancel.excluded,
        BTreeMap::from([(reason::CANCEL_NO_FILLS, log.len())])
    );
}

/// The bundled xyz:GOLD fixture was written by a node catching up, minutes
/// behind the chain: its write times are no clock, and the report must not
/// pretend they are.
#[test]
fn a_node_that_was_catching_up_is_not_used_as_a_clock() {
    use std::io::BufRead;
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/node_hip3/xyzGOLD_1260580001_1260590000_node_raw_book_diffs.jsonl.gz"
    );
    // The first 40 adds of the coin after block 100, each sent 150 ms
    // before its block's stamp.
    let mut log = Vec::new();
    for l in hl_replay::node::open(path).unwrap().lines().skip(100) {
        let v: serde_json::Value = serde_json::from_str(&l.unwrap()).unwrap();
        let stamp = hl_replay::node::parse_time_ns(v["block_time"].as_str().unwrap()).unwrap();
        for e in v["events"].as_array().unwrap() {
            if e["raw_book_diff"].get("new").is_some() && log.len() < 40 {
                log.push(LogRow {
                    oid: e["oid"].as_u64().unwrap(),
                    sent_ns: stamp - 150_000_000,
                    ..LogRow::default()
                });
            }
        }
    }
    let oids: FxHashSet<u64> = log.iter().map(|r| r.oid).collect();
    let s = scan(
        hl_replay::node::open(path).unwrap(),
        None,
        "xyz:GOLD",
        &oids,
    )
    .unwrap();
    let rep = measure(&s, &log, LatencyConfig::default());
    assert_eq!(rep.basis, Basis::BlockTime);
    assert!(rep.write_lag_ms.unwrap()[0] > 60_000.0);
    assert!(
        rep.warnings.iter().any(|w| w.contains("catching up")),
        "{:?}",
        rep.warnings
    );
    assert!(rep.warnings.iter().any(|w| w.contains("read too short")));
    assert_eq!(rep.place.measured, 40);
    // Forced onto the node's write time, every send falls before the
    // first block was written, and nothing is measured.
    let forced = LatencyConfig {
        basis: Some(Basis::NodeWrite),
        ..LatencyConfig::default()
    };
    let rep = measure(&s, &log, forced);
    assert_eq!(rep.basis, Basis::NodeWrite);
    assert_eq!(rep.place.measured, 0);
    assert!(rep.warnings.iter().any(|w| w.contains("catching up")));
}

#[test]
fn the_cli_reports_without_oids_unless_asked() {
    let b = blocks();
    let dir = std::env::temp_dir().join(format!("hlr-order-latency-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let csv = dir.join("sent.csv");
    let mut text = String::from("oid,sent_ns,ack_ns\n");
    let mut first = None;
    for (i, blk) in b.iter().enumerate().skip(10) {
        for &oid in &blk.adds {
            first.get_or_insert(oid);
            // Sent 30 ms before the landing block's stamp, answered 40 ms
            // after it.
            let _ = writeln!(
                text,
                "{oid},{},{}",
                b[i].stamp_ns - 30_000_000,
                b[i].stamp_ns + 40_000_000
            );
        }
    }
    std::fs::write(&csv, text).unwrap();
    let run = |extra: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_hl-replay"))
            .args(["order-latency", NODE, "--market", "SOL", "--sent"])
            .arg(&csv)
            .args(extra)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let oid = first.unwrap().to_string();
    let (code, text, _) = run(&[]);
    assert_eq!(code, Some(0));
    assert!(text.contains("simulator latency:"), "{text}");
    assert!(
        text.contains("your clock minus block time lies in [-30, 40] ms"),
        "{text}"
    );
    assert!(!text.contains(&oid) && !text.contains("0x"));
    let (code, json, _) = run(&["--json"]);
    assert_eq!(code, Some(0));
    assert!(!json.contains(&oid) && !json.contains("0x"));
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["basis"], "node_write");
    assert!(v.get("orders").is_none());
    let p50 = v["sim_latency"]["p50"].as_u64().unwrap();
    // Sent 30 ms before a stamp that the node writes ~245 ms later, blocks
    // ~67 ms apart: the last block written at the send is some 4 back.
    assert!((3..=6).contains(&p50), "{p50}");
    assert_eq!(v["clock"]["acked"], v["place"]["measured"]);
    let (_, json, _) = run(&["--json", "--per-order"]);
    assert!(json.contains(&oid));
    // The files named one by one give the same report as the directory.
    let by_file = Command::new(env!("CARGO_BIN_EXE_hl-replay"))
        .args(["order-latency", "--diffs"])
        .arg(format!("{NODE}/{DIFFS}"))
        .args(["--market", "SOL", "--json", "--sent"])
        .arg(&csv)
        .output()
        .unwrap();
    let w: serde_json::Value = serde_json::from_slice(&by_file.stdout).unwrap();
    assert_eq!(w["place"], v["place"]);
    // A clock far behind: every order "landed before it was sent".
    let (code, text, err) = run(&["--clock-offset-ms", "-5000"]);
    assert_eq!(code, Some(2));
    assert!(text.contains(reason::NOT_AFTER_SEND), "{text}");
    assert!(
        text.contains("WARNING: 701 of 701 orders landed in a block already seen"),
        "{text}"
    );
    assert!(err.contains("no order could be measured"), "{err}");
    let (code, _, err) = run(&["--basis", "wall"]);
    assert_eq!(code, Some(2));
    assert!(err.contains("--basis is node-write or block-time"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}
