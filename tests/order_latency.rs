//! Backlog B8: measure order latency in blocks from an order log and the
//! node's files, on the public node fixture.
//!
//! No real order log is public, so "the user" is pseudonym 0x...0f of the
//! pseudonymized SOL fixture and the send times are made here from the
//! fixture's own clocks, which fixes the right answer in advance.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::process::Command;

use hyperghost::order_latency::{Basis, LatencyConfig, LogRow, measure, reason, scan};
use hyperghost::own::{self, OwnConfig, Sent};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeFiles, Source, Window};
use rustc_hash::FxHashSet;

const NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const DIFFS: &str = "sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz";
const FILLS: &str = "sol_1260150001_1260160000_node_fills.jsonl.gz";
const USER: &str = "0x000000000000000000000000000000000000000f";

#[test]
fn unrelated_fill_clock_cannot_supply_a_taker_landing() {
    let diffs = concat!(
        r#"{"block_number":1,"block_time":"1970-01-01T00:00:01","events":[]}"#,
        "\n",
        r#"{"block_number":2,"block_time":"1970-01-01T00:00:02","events":[{"coin":"SOL","oid":1,"raw_book_diff":"remove"}]}"#,
        "\n"
    );
    let oids = [7].into_iter().collect::<FxHashSet<_>>();
    let join = |ts: &str| {
        let line = r#"{"block_number":2,"block_time":"STAMP","events":[["0x01",{"coin":"SOL","oid":7,"crossed":true}]]}"#.replace("STAMP", ts);
        scan(
            diffs.as_bytes(),
            Some(Box::new(std::io::Cursor::new(line))),
            "SOL",
            &oids,
        )
    };
    let log = [LogRow {
        oid: 7,
        sent_ns: 1_500_000_000,
        ..LogRow::default()
    }];
    let joined = join("1970-01-01T00:00:02.000Z").unwrap();
    assert_eq!(
        measure(&joined, &log, LatencyConfig::default())
            .place
            .measured,
        1
    );
    let invalid = join("1970-01-01T00:00:05");
    if let Ok(s) = invalid {
        panic!(
            "wrong-time fill yielded {} measured orders",
            measure(&s, &log, LatencyConfig::default()).place.measured
        );
    }
}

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
    let r = hyperghost::node::open(format!("{NODE}/{DIFFS}")).unwrap();
    r.lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(&l.unwrap()).unwrap();
            let t = |k: &str| hyperghost::node::parse_time_ns(v[k].as_str().unwrap()).unwrap();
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

fn scanned(oids: &FxHashSet<u64>, fills: bool) -> hyperghost::order_latency::Scan {
    let d = hyperghost::node::open(format!("{NODE}/{DIFFS}")).unwrap();
    let f = fills.then(|| hyperghost::node::open(format!("{NODE}/{FILLS}")).unwrap());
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
    let own = own::own_orders(
        w,
        sol.scale,
        &oids,
        &sent,
        None,
        None,
        OwnConfig { max_k: 1 },
    )
    .unwrap();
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
    for l in hyperghost::node::open(path).unwrap().lines().skip(100) {
        let v: serde_json::Value = serde_json::from_str(&l.unwrap()).unwrap();
        let stamp = hyperghost::node::parse_time_ns(v["block_time"].as_str().unwrap()).unwrap();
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
        hyperghost::node::open(path).unwrap(),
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
fn cli_window_limits_clocks_repeats_and_order_landings() {
    let dir = tempfile::tempdir().unwrap();
    let diffs = dir.path().join("node_raw_book_diffs.jsonl");
    let fills = dir.path().join("node_fills.jsonl");
    let sent = dir.path().join("sent.csv");
    // Only 11 and 12 have local times. A restart repeats 11 after 13.
    std::fs::write(
        &diffs,
        r#"{"block_number":10,"block_time":"2026-12-16T19:16:30","events":[]}
{"block_number":11,"block_time":"2026-12-16T19:16:31","local_time":"2026-12-16T19:16:31","events":[]}
{"block_number":12,"block_time":"2026-12-16T19:16:32","local_time":"2026-12-16T19:16:32","events":[{"oid":5,"coin":"SOL","raw_book_diff":{"new":{"sz":"1"}}}]}
{"block_number":13,"block_time":"2026-12-16T19:16:33","events":[]}
{"block_number":11,"block_time":"2026-12-16T19:16:31","local_time":"2026-12-16T19:16:31","events":[]}
"#,
    )
    .unwrap();
    std::fs::write(
        &fills,
        r#"{"block_number":13,"events":[["user",{"coin":"SOL","oid":6,"crossed":true}]]}"#,
    )
    .unwrap();
    std::fs::write(
        &sent,
        "oid,sent_ns\n5,1797448591500000000\n6,1797448592500000000\n",
    )
    .unwrap();
    let run = |directory: bool, bounds: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_hyperghost"));
        cmd.arg("order-latency");
        if directory {
            cmd.arg(dir.path());
        } else {
            cmd.arg("--diffs").arg(&diffs).arg("--fills").arg(&fills);
        }
        let out = cmd
            .args(["--market", "SOL", "--json", "--sent"])
            .arg(&sent)
            .args(bounds)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let bounds = ["--from", "11", "--to", "12"];
    let r = run(true, &bounds);
    assert_eq!(r["first_height"], 11);
    assert_eq!(r["last_height"], 12);
    assert_eq!(r["chain_blocks"], 2);
    assert_eq!(r["repeated_lines"], 1);
    assert_eq!(r["basis"], "node_write");
    assert_eq!(r["place"]["measured"], 1);
    assert_eq!(r["place"]["excluded"][reason::NOT_IN_DATA], 1);
    assert_eq!(run(false, &bounds), r);
    assert_eq!(run(true, &["--from", "11"])["place"]["measured"], 2);
    assert_eq!(run(true, &["--to", "12"])["chain_blocks"], 3);
}

#[test]
fn the_cli_reports_without_oids_unless_asked() {
    let b = blocks();
    let dir = std::env::temp_dir().join(format!("hyperghost-order-latency-{}", std::process::id()));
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
        let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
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
    // The example numbers of docs/order-latency.md.
    assert!(
        text.contains(
            "replay blocks p50 4 p90 15 p99 23 mean 6.49; chain blocks p50 5 p90 17 p99 26"
        ),
        "{text}"
    );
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
    let by_file = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .args(["order-latency", "--diffs"])
        .arg(format!("{NODE}/{DIFFS}"))
        .args(["--market", "SOL", "--json", "--sent"])
        .arg(&csv)
        .output()
        .unwrap();
    let w: serde_json::Value = serde_json::from_slice(&by_file.stdout).unwrap();
    assert_eq!(w["place"], v["place"]);
    // A directory with only the raw diffs supports the same placement
    // measurements as naming those diffs directly.
    let only = tempfile::tempdir().unwrap();
    std::fs::copy(format!("{NODE}/{DIFFS}"), only.path().join(DIFFS)).unwrap();
    let by_dir = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .arg("order-latency")
        .arg(only.path())
        .args(["--market", "SOL", "--json", "--sent"])
        .arg(&csv)
        .output()
        .unwrap();
    assert!(by_dir.status.success(), "{by_dir:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&by_dir.stdout).unwrap(),
        w
    );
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

fn sol_files() -> NodeFiles {
    NodeFiles {
        diffs: vec![format!("{NODE}/{DIFFS}").into()],
        fills: vec![format!("{NODE}/{FILLS}").into()],
        statuses: vec![],
        checkpoints: vec![
            format!("{NODE}/sol_1260150000_l4_checkpoint.json.gz").into(),
            format!("{NODE}/sol_1260160000_l4_checkpoint.json.gz").into(),
        ],
        heights: None,
    }
}

/// A send log with every order sent 1 ms after the node wrote the block
/// `K` chain blocks before its landing block, moved by `shift_ns`.
fn log_k_blocks_back(b: &[Block], k: usize, shift_ns: i64) -> HashMap<u64, Sent> {
    let mut sent = HashMap::new();
    for (i, blk) in b.iter().enumerate().skip(40) {
        for &oid in &blk.adds {
            let ns = b[i - k].written_ns + 1_000_000;
            sent.insert(
                oid,
                Sent {
                    place_ns: ns.checked_add_signed(shift_ns).unwrap(),
                    cancel_ns: None,
                },
            );
        }
    }
    sent
}

/// `own-orders --sent` with the chain clock counts what `order-latency`
/// counts, order by order, in replay blocks and in chain blocks: from the
/// last chain block the node had written when the order was sent. Without
/// the clock (0.10.1 and before) the same log reads short and the report
/// now says so.
#[test]
fn own_orders_with_the_chain_clock_counts_the_lag_order_latency_counts() {
    const K: usize = 5;
    let b = blocks();
    let sent = log_k_blocks_back(&b, K, 0);
    let oids: FxHashSet<u64> = sent.keys().copied().collect();
    let log: Vec<LogRow> = sent
        .iter()
        .map(|(&oid, s)| LogRow {
            oid,
            sent_ns: s.place_ns,
            ..LogRow::default()
        })
        .collect();
    let scan = scanned(&oids, false);
    let rep = measure(&scan, &log, LatencyConfig::default());
    assert_eq!(rep.basis, Basis::NodeWrite);
    let mine: HashMap<u64, (u64, u64)> = rep
        .orders
        .iter()
        .map(|o| (o.oid, (o.replay_blocks, o.chain_blocks)))
        .collect();

    let sol = Market::perp("SOL", 2);
    let loaded = sol_files().load(&sol, Window::default()).unwrap();
    let clock = scan.chain_clock(None);
    assert_eq!(clock.basis(), Basis::NodeWrite);
    assert!(!clock.fell_back());
    let run = |clock| {
        let w = loaded.verify(ReplayConfig::default()).unwrap();
        own::own_orders(
            w,
            sol.scale,
            &oids,
            &sent,
            clock,
            None,
            OwnConfig { max_k: 1 },
        )
        .unwrap()
    };
    let own = run(Some(&clock));
    assert_eq!(own.lag_basis, Some(own::lag_basis::NODE_WRITE));
    assert!(own.warnings.is_empty(), "{:?}", own.warnings);
    assert_eq!((own.sent_rows, own.sent_unmatched), (sent.len(), 0));
    assert!(own.compared > 600, "{}", own.compared);
    for o in &own.orders {
        let (replay, chain) = mine[&o.oid];
        assert_eq!(o.lag_blocks, Some(replay), "oid {}", o.oid);
        assert_eq!(o.lag_heights, Some(chain), "oid {}", o.oid);
        assert_eq!(chain, K as u64);
        // The twin at k lands k replay blocks after the block seen.
        assert_eq!(o.twins[0].live_block + replay, o.add_block + 1);
    }
    assert_eq!(
        own.lag_heights.keys().copied().collect::<Vec<_>>(),
        vec![K as u64]
    );

    // The old counting on the same log: block stamps, the coin's blocks.
    let old = run(None);
    assert_eq!(old.lag_basis, Some(own::lag_basis::COIN_BLOCKS));
    assert!(
        old.warnings.iter().any(|w| w.contains("read short")),
        "{:?}",
        old.warnings
    );
    // (orders, sum of their replay lags)
    let total = |r: &own::OwnReport| {
        r.lag_blocks.iter().fold((0u64, 0u64), |(n, s), (&l, &c)| {
            (n + c as u64, s + l * c as u64)
        })
    };
    let ((n_old, sum_old), (n_new, sum_new)) = (total(&old), total(&own));
    // The old mean is more than 2 replay blocks short of the true one.
    assert!(
        (sum_old + 2 * n_old) * n_new < sum_new * n_old,
        "{sum_old}/{n_old} against {sum_new}/{n_new}"
    );
    assert!(
        old.to_text()
            .contains("warning: send times were placed by the stamps")
    );
    assert!(
        own.to_text()
            .contains("send times placed by: node write time")
    );
}

/// A clock a quarter second fast sets most orders apart as "send time does
/// not fit" and shortens the lag of the rest. Until 0.11.0 nothing said
/// so; now a warning does. Rows of the log that match no order given
/// (rejected orders, say) are counted.
#[test]
fn own_orders_flags_a_fast_clock_and_counts_log_rows_without_an_order() {
    let b = blocks();
    let mut sent = log_k_blocks_back(&b, 5, 250_000_000);
    let oids: FxHashSet<u64> = sent.keys().copied().collect();
    // 15 orders the exchange refused: in the log, never in the book.
    for i in 0..15u64 {
        sent.insert(
            u64::MAX - 100 - i,
            Sent {
                place_ns: b[500].written_ns,
                cancel_ns: None,
            },
        );
    }
    let clock = scanned(&oids, false).chain_clock(None);
    let sol = Market::perp("SOL", 2);
    let loaded = sol_files().load(&sol, Window::default()).unwrap();
    let w = loaded.verify(ReplayConfig::default()).unwrap();
    let rep = own::own_orders(
        w,
        sol.scale,
        &oids,
        &sent,
        Some(&clock),
        None,
        OwnConfig { max_k: 1 },
    )
    .unwrap();
    assert_eq!(rep.sent_rows, oids.len() + 15);
    assert_eq!(rep.sent_unmatched, 15);
    let misfit = rep.excluded[own::reason::BAD_SEND_TIME];
    // Sent "after" the block that holds them: a clock ahead is the only
    // way. The rest read 250 ms (three to four blocks) short of 5.
    assert!(misfit >= 10, "{misfit} of {}", oids.len());
    assert!(
        rep.lag_heights.keys().all(|&l| l < 5),
        "{:?}",
        rep.lag_heights
    );
    assert!(
        rep.warnings
            .iter()
            .any(|w| w.contains("your clock is ahead")),
        "{:?}",
        rep.warnings
    );
    let text = rep.to_text();
    assert!(text.contains("with none of the given orders: 15"), "{text}");
    assert!(text.contains("warning: "), "{text}");
}

/// The xyz:GOLD fixture was written by a node catching up: its write times
/// are no clock, the chain clock falls back to block stamps, and
/// `own-orders` says the lag reads short.
#[test]
fn own_orders_says_so_when_the_node_was_catching_up() {
    let diffs = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/node_hip3/xyzGOLD_1260580001_1260590000_node_raw_book_diffs.jsonl.gz"
    );
    let none = FxHashSet::default();
    let scan = scan(
        hyperghost::node::open(diffs).unwrap(),
        None,
        "xyz:GOLD",
        &none,
    )
    .unwrap();
    let clock = scan.chain_clock(None);
    assert_eq!(clock.basis(), Basis::BlockTime);
    assert!(clock.fell_back());
    assert!(!scan.chain_clock(Some(Basis::BlockTime)).fell_back());
}

/// The command line: `own-orders --sent` places send times by the node's
/// write times over every chain block, counts log rows with no order, and
/// refuses a log that names an oid twice (the last row used to win).
#[test]
fn the_own_orders_cli_counts_from_node_write_time_and_refuses_duplicate_rows() {
    let b = blocks();
    let dir = std::env::temp_dir().join(format!("hyperghost-own-sent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut text = String::from("oid,sent_ns\n");
    let mut last = String::new();
    for (oid, s) in log_k_blocks_back(&b, 5, 0) {
        last = format!("{oid},{}", s.place_ns);
        let _ = writeln!(text, "{last}");
    }
    // Three orders that never reached the book.
    for i in 0..3u64 {
        let _ = writeln!(text, "{},{}", u64::MAX - 100 - i, b[500].written_ns);
    }
    let run = |name: &str, body: &str| {
        let csv = dir.join(name);
        std::fs::write(&csv, body).unwrap();
        let f = sol_files();
        let mut c = Command::new(env!("CARGO_BIN_EXE_hyperghost"));
        c.args(["own-orders", "--market", "SOL", "--max-k", "1", "--json"]);
        c.args(["--user", USER, "--sent"]).arg(&csv);
        c.arg("--diffs").arg(&f.diffs[0]);
        c.arg("--fills").arg(&f.fills[0]);
        for ck in &f.checkpoints {
            c.arg("--checkpoint").arg(ck);
        }
        let out = c.output().unwrap();
        (
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    let (code, out, err) = run("sent.csv", &text);
    assert_eq!(code, Some(0), "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["lag_basis"], "node write time");
    assert_eq!(v["sent_unmatched"], 3);
    assert_eq!(v["warnings"].as_array().unwrap().len(), 0, "{out}");
    let heights = v["lag_heights"].as_object().unwrap();
    assert_eq!(heights.keys().collect::<Vec<_>>(), vec!["5"], "{out}");

    let (code, _, err) = run("twice.csv", &format!("{text}{last}\n"));
    assert_eq!(code, Some(2));
    assert!(err.contains("this oid is on an earlier line too"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A send time before the first block read is "sent before the data
/// starts", with and without the chain clock, and is no sign of a fast
/// clock: no warning about one.
#[test]
fn own_orders_does_not_blame_the_clock_for_sends_before_the_data() {
    let b = blocks();
    let mut sent = log_k_blocks_back(&b, 5, 0);
    let oids: FxHashSet<u64> = sent.keys().copied().collect();
    let mut early = 0;
    for s in sent.values_mut().take(12) {
        s.place_ns = b[0].stamp_ns - 1_000_000_000;
        early += 1;
    }
    let clock = scanned(&oids, false).chain_clock(None);
    let sol = Market::perp("SOL", 2);
    let loaded = sol_files().load(&sol, Window::default()).unwrap();
    for clock in [Some(&clock), None] {
        let w = loaded.verify(ReplayConfig::default()).unwrap();
        let cfg = OwnConfig { max_k: 1 };
        let rep = own::own_orders(w, sol.scale, &oids, &sent, clock, None, cfg).unwrap();
        assert_eq!(rep.excluded.get(own::reason::BEFORE_DATA), Some(&early));
        // (Without the clock this log, built from write times, is placed
        // by stamps and misfits for that reason: only the clocked run can
        // show that the early rows do not raise the warning.)
        if clock.is_some() {
            assert!(rep.warnings.is_empty(), "{:?}", rep.warnings);
        }
    }
}

/// A send log in milliseconds is not converted: every order falls before
/// the data, and the report says which unit it saw instead of leaving
/// "compared 0" unexplained.
#[test]
fn own_orders_names_the_unit_of_a_send_log_that_is_not_in_ns() {
    let b = blocks();
    let mut sent = log_k_blocks_back(&b, 5, 0);
    for s in sent.values_mut() {
        s.place_ns /= 1_000_000;
    }
    let oids: FxHashSet<u64> = sent.keys().copied().collect();
    let clock = scanned(&oids, false).chain_clock(None);
    let sol = Market::perp("SOL", 2);
    let loaded = sol_files().load(&sol, Window::default()).unwrap();
    for clock in [Some(&clock), None] {
        let w = loaded.verify(ReplayConfig::default()).unwrap();
        let cfg = OwnConfig { max_k: 1 };
        let rep = own::own_orders(w, sol.scale, &oids, &sent, clock, None, cfg).unwrap();
        assert_eq!(rep.compared, 0);
        assert!(rep.excluded[own::reason::BEFORE_DATA] > 600);
        assert!(
            rep.warnings
                .iter()
                .any(|w| w.contains("look like milliseconds")),
            "{:?}",
            rep.warnings
        );
        assert!(rep.to_text().contains("warning: the send times look like"));
    }
}

/// A node's own directory while the node runs: plain hourly files whose
/// last line is cut off mid-write. The replay loads it, so `order-latency`
/// and `own-orders --sent` must read it too (0.11.0 audit: both stopped
/// with "EOF while parsing a string").
#[test]
fn a_running_nodes_cut_off_last_line_does_not_stop_either_command() {
    use std::io::{Read, Write};
    let b = blocks();
    let dir = std::env::temp_dir().join(format!("hyperghost-cut-tail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cut = br#"{"local_time":"2026-12-16T19:28:19.5","block_num"#;
    for (name, src) in [
        ("node_raw_book_diffs_by_block", DIFFS),
        ("node_fills_by_block", FILLS),
    ] {
        let hour = dir.join(name).join("hourly/20261216");
        std::fs::create_dir_all(&hour).unwrap();
        let mut text = Vec::new();
        hyperghost::node::open(format!("{NODE}/{src}"))
            .unwrap()
            .read_to_end(&mut text)
            .unwrap();
        let mut f = std::fs::File::create(hour.join("19")).unwrap();
        f.write_all(&text).unwrap();
        f.write_all(cut).unwrap();
    }
    let csv = dir.join("sent.csv");
    let mut text = String::from("oid,sent_ns\n");
    for (oid, s) in log_k_blocks_back(&b, 5, 0) {
        let _ = writeln!(text, "{oid},{}", s.place_ns);
    }
    std::fs::write(&csv, text).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .arg(args[0])
            .arg(&dir)
            .args(&args[1..])
            .args(["--market", "SOL", "--json", "--sent"])
            .arg(&csv)
            .output()
            .unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {err}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let lat = run(&["order-latency"]);
    assert_eq!(lat["chain_blocks"], 10_000);
    assert_eq!(lat["place"]["chain_blocks"]["5"], lat["place"]["measured"]);
    let own = run(&[
        "own-orders",
        "--checkpoints",
        NODE,
        "--user",
        USER,
        "--max-k",
        "1",
    ]);
    assert_eq!(own["lag_basis"], "node write time");
    assert_eq!(own["lag_heights"].as_object().unwrap().len(), 1);
    assert!(own["compared"].as_u64().unwrap() > 600);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_chain_clock_cannot_see_past_a_future_block() {
    let line = |height: u64, seconds: u64| {
        format!(
            r#"{{"block_number":{height},"block_time":"1970-01-01T00:00:{seconds:02}","events":[]}}
"#
        )
    };
    let diffs = line(1, 1) + &line(2, 4) + &line(3, 2) + &line(4, 3);
    let oids = FxHashSet::default();
    if let Ok(s) = scan(diffs.as_bytes(), None, "SOL", &oids) {
        let clock = s.chain_clock(Some(Basis::BlockTime));
        panic!(
            "accepted decreasing stamps: at 3s the clock reports {:?} before height 2 at 4s",
            clock.seen_height(3_000_000_000)
        );
    }
    let equal = line(1, 1) + &line(2, 1);
    let s = scan(equal.as_bytes(), None, "SOL", &oids).unwrap();
    assert_eq!(
        s.chain_clock(Some(Basis::BlockTime))
            .seen_height(1_000_000_000),
        Some(2)
    );
}
