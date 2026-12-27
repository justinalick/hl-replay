//! Side by side on public node data: hyperghost and oxarchive's L4
//! reconstructor rebuild the same 10,000 blocks of SOL from the same seed
//! checkpoint and raw book diffs, and both books are compared with the
//! node's own checkpoint at the last block.
//!
//! oxarchive 1.20.0 (MIT, 0xArchive) is driven through its public offline
//! API, `L4OrderBookReconstructor::load_checkpoint_raw` and `apply_diff`,
//! with the diffs parsed the way a user of that crate would: decimal strings
//! to `f64`. No 0xArchive endpoint is called and no code is copied.
//!
//! Compared: the set of resting oids, each order's price and size, each
//! price level's total, and the order of orders inside each level (queue
//! priority). Also timed: files to final book, median of runs.
//!
//! Usage: `cargo run --release --bin node_vs_oxarchive -- [RUNS]`.

use std::collections::{BTreeMap, HashMap};
use std::io::BufRead;
use std::time::Instant;

use hyperghost::node::{NodeReader, open, read_checkpoint_file, verified_replay};
use hyperghost::replay::ReplayConfig;
use hyperghost::snapshot::{At, book_at};
use hyperghost::{Scale, Side};
use oxarchive::{L4Diff, L4Order, L4OrderBookReconstructor};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn path(name: &str) -> String {
    format!("{DIR}/{name}")
}

fn diffs_path() -> String {
    path(&format!(
        "sol_{}_{END}_node_raw_book_diffs.jsonl.gz",
        SEED + 1
    ))
}

fn num(v: &serde_json::Value) -> f64 {
    v.as_str()
        .expect("decimal string")
        .parse()
        .expect("decimal")
}

/// One order of a checkpoint: (side, oid, px, sz), in the file's order,
/// which is queue order within a level.
type Row = (String, u64, f64, f64);

fn checkpoint_rows(h: u64) -> Vec<Row> {
    let mut s = String::new();
    std::io::Read::read_to_string(
        &mut open(path(&format!("sol_{h}_l4_checkpoint.json.gz"))).unwrap(),
        &mut s,
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    let sides = &v[0][1];
    let mut out = Vec::new();
    for (i, side) in ["B", "A"].iter().enumerate() {
        for o in sides[i].as_array().unwrap() {
            out.push((
                (*side).to_string(),
                o["oid"].as_u64().unwrap(),
                num(&o["limitPx"]),
                num(&o["sz"]),
            ));
        }
    }
    out
}

/// The diffs as oxarchive's `L4Diff`, parsed from the file.
fn parse_for_oxarchive() -> Vec<L4Diff> {
    let mut out = Vec::new();
    for line in open(diffs_path()).unwrap().lines() {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        let block = v["block_number"].as_u64().unwrap();
        for e in v["events"].as_array().unwrap() {
            let raw = &e["raw_book_diff"];
            let (kind, size) = if raw.as_str() == Some("remove") {
                ("remove", None)
            } else if let Some(n) = raw.get("new") {
                ("new", Some(num(&n["sz"])))
            } else if let Some(u) = raw.get("update") {
                ("update", Some(num(&u["newSz"])))
            } else {
                panic!("unknown diff {raw}");
            };
            out.push(L4Diff {
                diff_type: kind.to_string(),
                oid: e["oid"].as_u64().unwrap(),
                side: e["side"].as_str().unwrap().to_string(),
                price: num(&e["px"]),
                new_size: size,
                user_address: String::new(),
                block_number: block,
            });
        }
    }
    out
}

/// oxarchive: seed, then every diff in order; returns its book as rows,
/// bids then asks, in the order its accessors return them.
fn run_oxarchive(seed: &[Row], diffs: &[L4Diff]) -> Vec<Row> {
    let order = |r: &Row| L4Order {
        oid: r.1,
        user_address: String::new(),
        side: r.0.clone(),
        price: r.2,
        size: r.3,
    };
    let bids: Vec<L4Order> = seed.iter().filter(|r| r.0 == "B").map(order).collect();
    let asks: Vec<L4Order> = seed.iter().filter(|r| r.0 == "A").map(order).collect();
    let mut book = L4OrderBookReconstructor::new();
    book.load_checkpoint_raw(&bids, &asks);
    for d in diffs {
        book.apply_diff(d, None);
    }
    book.bids()
        .into_iter()
        .chain(book.asks())
        .map(|o| (o.side.clone(), o.oid, o.price, o.size))
        .collect()
}

/// Arrival order without `insertBefore`: each level a FIFO queue, new
/// orders at the back. Shows how much of the queue gap is the
/// hash set and how much is the missing field.
fn run_fifo(seed: &[Row], diffs: &[L4Diff]) -> Vec<Row> {
    let mut orders: HashMap<u64, (String, f64, f64)> = HashMap::new();
    let mut levels: BTreeMap<(String, u64), Vec<u64>> = BTreeMap::new();
    for r in seed {
        orders.insert(r.1, (r.0.clone(), r.2, r.3));
        levels
            .entry((r.0.clone(), r.2.to_bits()))
            .or_default()
            .push(r.1);
    }
    for d in diffs {
        match d.diff_type.as_str() {
            "new" => {
                orders.insert(d.oid, (d.side.clone(), d.price, d.new_size.unwrap()));
                levels
                    .entry((d.side.clone(), d.price.to_bits()))
                    .or_default()
                    .push(d.oid);
            }
            "update" => {
                if let Some(o) = orders.get_mut(&d.oid) {
                    o.2 = d.new_size.unwrap();
                }
            }
            _ => {
                if let Some((side, px, _)) = orders.remove(&d.oid) {
                    let q = levels.get_mut(&(side, px.to_bits())).unwrap();
                    q.retain(|&o| o != d.oid);
                }
            }
        }
    }
    let mut out = Vec::new();
    for ((side, px), q) in &levels {
        for oid in q {
            out.push((side.clone(), *oid, f64::from_bits(*px), orders[oid].2));
        }
    }
    out
}

/// hyperghost: read, verify against both checkpoints, rebuild at `END`.
fn read_hyperghost() -> (hyperghost::node::NodeData, [hyperghost::node::Checkpoint; 2]) {
    let scale = Scale::perp(2);
    let ck = |h: u64| {
        read_checkpoint_file(
            path(&format!("sol_{h}_l4_checkpoint.json.gz")),
            "SOL",
            scale,
            Some(h),
        )
        .unwrap()
    };
    let cks = [ck(SEED), ck(END)];
    let data = NodeReader::new("SOL", scale)
        .read(
            open(diffs_path()).unwrap(),
            open(path(&format!("sol_{}_{END}_node_fills.jsonl.gz", SEED + 1))).unwrap(),
        )
        .unwrap();
    (data, cks)
}

/// Verify the window against both checkpoints and rebuild at `END`.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_wrap)] // prices and sizes far below 2^52
fn rebuild_hyperghost(
    data: &hyperghost::node::NodeData,
    cks: &[hyperghost::node::Checkpoint],
) -> Vec<Row> {
    let scale = Scale::perp(2);
    let (window, _) = verified_replay(data, cks, ReplayConfig::default()).unwrap();
    let (book, _) = book_at(window, At::Block(END)).unwrap();
    let snap = book.snapshot();
    let mut out = Vec::new();
    for (side, levels) in [(Side::Bid, &snap.bids), (Side::Ask, &snap.asks)] {
        let s = if side == Side::Bid { "B" } else { "A" };
        for (px, orders) in levels {
            for (oid, sz) in orders {
                out.push((
                    s.to_string(),
                    *oid,
                    px.0 as f64 / 10f64.powi(scale.px_decimals as i32),
                    sz.0 as f64 / 10f64.powi(scale.sz_decimals as i32),
                ));
            }
        }
    }
    out
}

/// hyperghost from files: read, verify against both checkpoints, rebuild.
fn run_hyperghost() -> Vec<Row> {
    let (data, cks) = read_hyperghost();
    rebuild_hyperghost(&data, &cks)
}

#[derive(Debug, Default)]
#[allow(dead_code)] // printed with Debug
struct Cmp {
    orders: usize,
    missing: usize,
    extra: usize,
    wrong_px_or_sz: usize,
    levels: usize,
    wrong_level_total: usize,
    multi_order_levels: usize,
    wrong_queue_order: usize,
}

fn compare(got: &[Row], want: &[Row]) -> Cmp {
    let key = |r: &Row| (r.0.clone(), r.2.to_bits());
    let by_oid = |rows: &[Row]| -> HashMap<u64, (String, f64, f64)> {
        rows.iter()
            .map(|r| (r.1, (r.0.clone(), r.2, r.3)))
            .collect()
    };
    let levels = |rows: &[Row]| -> BTreeMap<(String, u64), Vec<(u64, f64)>> {
        let mut m: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for r in rows {
            m.entry(key(r)).or_default().push((r.1, r.3));
        }
        m
    };
    let (g, w) = (by_oid(got), by_oid(want));
    let mut c = Cmp {
        orders: want.len(),
        ..Cmp::default()
    };
    for (oid, o) in &w {
        match g.get(oid) {
            None => c.missing += 1,
            Some(x) if x != o => c.wrong_px_or_sz += 1,
            Some(_) => {}
        }
    }
    c.extra = g.keys().filter(|k| !w.contains_key(k)).count();
    let (gl, wl) = (levels(got), levels(want));
    c.levels = wl.len();
    for (k, wq) in &wl {
        let gq = gl.get(k).map(Vec::as_slice).unwrap_or_default();
        let total = |q: &[(u64, f64)]| q.iter().map(|x| x.1).sum::<f64>();
        if (total(gq) - total(wq)).abs() > 1e-9 {
            c.wrong_level_total += 1;
        }
        if wq.len() > 1 {
            c.multi_order_levels += 1;
            let ids = |q: &[(u64, f64)]| q.iter().map(|x| x.0).collect::<Vec<_>>();
            if ids(gq) != ids(wq) {
                c.wrong_queue_order += 1;
            }
        }
    }
    c
}

fn median_ms(runs: usize, mut f: impl FnMut()) -> f64 {
    let mut t: Vec<f64> = (0..runs)
        .map(|_| {
            let s = Instant::now();
            f();
            s.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    t.sort_by(f64::total_cmp);
    t[t.len() / 2]
}

fn main() {
    let runs: usize = std::env::args()
        .nth(1)
        .map_or(5, |a| a.parse().expect("RUNS"));
    let seed = checkpoint_rows(SEED);
    let want = checkpoint_rows(END);
    let diffs = parse_for_oxarchive();
    println!(
        "node checkpoint at {END}: {} orders, {} diffs",
        want.len(),
        diffs.len()
    );
    // oxarchive keeps each level as a HashSet, so its order inside a level
    // changes from run to run: show three runs.
    for _ in 0..3 {
        println!(
            "oxarchive 1.20.0: {:?}",
            compare(&run_oxarchive(&seed, &diffs), &want)
        );
    }
    println!(
        "arrival order, no insertBefore: {:?}",
        compare(&run_fifo(&seed, &diffs), &want)
    );
    println!("hyperghost:        {:?}", compare(&run_hyperghost(), &want));
    let t_parse = median_ms(runs, || {
        std::hint::black_box(parse_for_oxarchive());
    });
    let t_apply = median_ms(runs, || {
        std::hint::black_box(run_oxarchive(&seed, &diffs));
    });
    let t_hl = median_ms(runs, || {
        std::hint::black_box(run_hyperghost());
    });
    let (data, cks) = read_hyperghost();
    let t_hl_apply = median_ms(runs, || {
        std::hint::black_box(rebuild_hyperghost(&data, &cks));
    });
    println!("median of {runs} runs to the book at {END}:");
    println!(
        "  files to book: oxarchive {:.0} ms (parse diffs {t_parse:.0} + apply {t_apply:.0}); hyperghost {t_hl:.0} ms (read diffs and fills, join, apply, check both checkpoints)",
        t_parse + t_apply
    );
    println!(
        "  apply only, input already in memory: oxarchive {t_apply:.0} ms; hyperghost {t_hl_apply:.0} ms (apply + checkpoint check)"
    );
}
