//! Cross-check hyperghost's book against oxarchive's L4 reconstructor (M8).
//!
//! Both are fed the same Oxford diffs. hyperghost joins them to statuses and
//! trades and replays them block by block. oxarchive's
//! `L4OrderBookReconstructor` (MIT, 0xArchive) is driven through its public
//! offline API with the raw diff lines, parsed the way a user of that crate
//! would parse them: decimal strings to `f64`. After every block the two
//! books are compared: the set of resting oids per side, each common order's
//! price and size, and each price level's order count and total size.
//!
//! The Oxford data has no snapshots, so oxarchive starts from hyperghost's
//! inferred seed orders. Agreement therefore checks book mechanics on the
//! same input, not ground truth. See `docs/cross-validation.md`.
//!
//! Usage: `cargo run --release -- [DIR]`, where `DIR` holds the three files
//! that `scripts/extract_oxford_fixture.py` writes (default: the committed
//! fixture).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::{Px, Scale, Side, Snapshot, Sz};
use oxarchive::{L4Diff, L4Order, L4OrderBookReconstructor};

const COIN: &str = "BTC";

/// One raw diff line, kept as the strings a client would receive.
struct Line {
    oid: u64,
    side: String,
    px: f64,
    kind: &'static str,
    new_size: Option<f64>,
}

fn find(dir: &Path, suffix: &str) -> PathBuf {
    let mut hits: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_str().is_some_and(|s| s.ends_with(suffix)))
        .collect();
    assert_eq!(
        hits.len(),
        1,
        "want exactly one *{suffix} in {}",
        dir.display()
    );
    hits.pop().unwrap()
}

fn num(v: &serde_json::Value) -> f64 {
    v.as_str()
        .expect("decimal string")
        .parse()
        .expect("decimal")
}

fn parse_lines(text: &[u8]) -> Vec<Line> {
    let mut out = Vec::new();
    for raw in text.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
        let v: serde_json::Value = serde_json::from_slice(raw).expect("json line");
        if v["coin"] != COIN {
            continue;
        }
        let body = &v["raw_book_diff"];
        let (kind, new_size) = if body == "remove" {
            ("remove", None)
        } else if let Some(n) = body.get("new") {
            ("new", Some(num(&n["sz"])))
        } else if let Some(u) = body.get("update") {
            ("update", Some(num(&u["newSz"])))
        } else {
            panic!("unknown diff body {body}");
        };
        out.push(Line {
            oid: v["oid"].as_u64().expect("oid"),
            side: v["side"].as_str().expect("side").to_owned(),
            px: num(&v["px"]),
            kind,
            new_size,
        });
    }
    out
}

/// Exact decimal text of a fixed-point value, parsed to `f64`: the same
/// value `str::parse` gives for the source string.
fn to_f64(v: i128, decimals: u32) -> f64 {
    let p = 10i128.pow(decimals);
    let s = format!(
        "{}{}.{:0w$}",
        if v < 0 { "-" } else { "" },
        v.abs() / p,
        v.abs() % p,
        w = decimals as usize
    );
    s.parse().unwrap()
}

/// One side of a book as `price bits -> (oid -> size)`.
type SideMap = BTreeMap<u64, BTreeMap<u64, f64>>;

fn ours(snap: &Snapshot, scale: Scale) -> [SideMap; 2] {
    let side = |levels: &[(Px, Vec<(u64, Sz)>)]| {
        let mut m = SideMap::new();
        for (px, orders) in levels {
            let lv = m
                .entry(to_f64(i128::from(px.0), scale.px_decimals).to_bits())
                .or_default();
            for &(oid, sz) in orders {
                lv.insert(oid, to_f64(i128::from(sz.0), scale.sz_decimals));
            }
        }
        m
    };
    [side(&snap.bids), side(&snap.asks)]
}

fn theirs(ox: &L4OrderBookReconstructor) -> [SideMap; 2] {
    let side = |orders: Vec<&L4Order>| {
        let mut m = SideMap::new();
        for o in orders {
            m.entry(o.price.to_bits())
                .or_default()
                .insert(o.oid, o.size);
        }
        m
    };
    [side(ox.bids()), side(ox.asks())]
}

/// Levels as `price bits -> (order count, total size)`.
type Levels = BTreeMap<u64, (usize, f64)>;

fn our_levels(b: &hyperghost::Book, scale: Scale) -> [Levels; 2] {
    let side = |s| {
        b.levels_best_first(s)
            .map(|(px, l)| {
                (
                    to_f64(i128::from(px.0), scale.px_decimals).to_bits(),
                    (
                        l.count as usize,
                        to_f64(i128::from(l.total), scale.sz_decimals),
                    ),
                )
            })
            .collect()
    };
    [side(Side::Bid), side(Side::Ask)]
}

/// oxarchive's own L2 view (`derive_l2`: an `f64` sum in hash order).
fn their_levels(ox: &L4OrderBookReconstructor) -> [Levels; 2] {
    let (bids, asks) = ox.derive_l2();
    let side = |v: Vec<oxarchive::L2Level>| {
        v.into_iter()
            .map(|l| (l.px.to_bits(), (l.n, l.sz)))
            .collect()
    };
    [side(bids), side(asks)]
}

/// Compare L2 views: the set of prices and each level's count must be
/// equal; the size may differ only by `f64` rounding of the sum.
fn compare_levels(ours: &[Levels; 2], theirs: &[Levels; 2], t: &mut Tally) -> Option<String> {
    let mut first = None;
    for (name, sa, sb) in [("bid", &ours[0], &theirs[0]), ("ask", &ours[1], &theirs[1])] {
        for (p, &(n, sz)) in sa {
            if let Some(&(m, s2)) = sb.get(p) {
                let dev = (s2 - sz).abs();
                t.level_sz_max_abs = t.level_sz_max_abs.max(dev);
                // Half a lot is far above any rounding of a sum of a few
                // hundred f64 sizes, and far below any real difference.
                if m != n || dev > 0.5e-5 {
                    t.level_count_mismatch += 1;
                    first.get_or_insert_with(|| {
                        format!(
                            "{name} level {}: hyperghost {n} orders {sz}, oxarchive {m} orders {s2}",
                            f64::from_bits(*p)
                        )
                    });
                }
            } else {
                t.level_count_mismatch += 1;
                first.get_or_insert_with(|| {
                    format!("{name} level {} only in hyperghost", f64::from_bits(*p))
                });
            }
        }
        for p in sb.keys().filter(|p| !sa.contains_key(p)) {
            t.level_count_mismatch += 1;
            first.get_or_insert_with(|| {
                format!("{name} level {} only in oxarchive", f64::from_bits(*p))
            });
        }
    }
    first
}

#[derive(Default)]
struct Tally {
    fed: usize,
    blocks: u64,
    blocks_equal: u64,
    first_diff: Option<String>,
    oid_only_ours: u64,
    oid_only_theirs: u64,
    sz_mismatch: u64,
    level_count_mismatch: u64,
    level_sz_max_abs: f64,
    /// `new` diffs after which oxarchive held fewer orders than before plus
    /// one: its crossing rule deleted resting orders.
    cross_deletes: u64,
    cross_deleted_orders: u64,
}

/// Compare one block's end state. Returns a description of the first
/// difference, if any.
fn compare(ours: &[SideMap; 2], theirs: &[SideMap; 2], t: &mut Tally) -> Option<String> {
    let mut first = None;
    for (name, sa, sb) in [("bid", &ours[0], &theirs[0]), ("ask", &ours[1], &theirs[1])] {
        let oa: HashMap<u64, (u64, f64)> = sa
            .iter()
            .flat_map(|(&p, l)| l.iter().map(move |(&o, &s)| (o, (p, s))))
            .collect();
        let ob: HashMap<u64, (u64, f64)> = sb
            .iter()
            .flat_map(|(&p, l)| l.iter().map(move |(&o, &s)| (o, (p, s))))
            .collect();
        for (oid, &(p, s)) in &oa {
            match ob.get(oid) {
                None => {
                    t.oid_only_ours += 1;
                    first.get_or_insert_with(|| {
                        format!("{name} oid {oid} @ {} only in hyperghost", f64::from_bits(p))
                    });
                }
                Some(&(q, r)) if q != p || r.to_bits() != s.to_bits() => {
                    t.sz_mismatch += 1;
                    first.get_or_insert_with(|| {
                        format!(
                            "{name} oid {oid}: hyperghost {s} @ {}, oxarchive {r} @ {}",
                            f64::from_bits(p),
                            f64::from_bits(q)
                        )
                    });
                }
                Some(_) => {}
            }
        }
        for (oid, &(q, _)) in &ob {
            if !oa.contains_key(oid) {
                t.oid_only_theirs += 1;
                first.get_or_insert_with(|| {
                    format!("{name} oid {oid} @ {} only in oxarchive", f64::from_bits(q))
                });
            }
        }
    }
    first
}

/// One run's input: the fixture or an extract, parsed and joined once.
struct Input {
    scale: Scale,
    lines: Vec<Line>,
    joined: oxford::Joined,
    seeds: usize,
}

fn load(dir: &Path) -> Input {
    let scale = Scale::for_coin(COIN).unwrap();
    let diff_bytes = oxford::read_gz(&find(dir, "_book_diffs.jsonl.gz")).unwrap();
    let statuses =
        oxford::parse_statuses(&oxford::read_gz(&find(dir, "_order_statuses.bin.gz")).unwrap())
            .unwrap();
    let trades = oxford::parse_trades(
        &oxford::read_gz(&find(dir, "_trades.jsonl.gz")).unwrap(),
        COIN,
        scale,
    )
    .unwrap();
    let diffs = parse_diffs(&diff_bytes, COIN, scale).unwrap();
    let lines = parse_lines(&diff_bytes);
    assert_eq!(
        diffs.len(),
        lines.len(),
        "diff parsers disagree on line count"
    );
    let joined = oxford::join(&diffs, &statuses, &trades, scale);
    // Never compare against an unverified replay (project rule 6).
    let (_, report) = replay_oxford(&joined, &statuses, scale).expect("replay must reconcile");
    Input {
        scale,
        lines,
        joined,
        seeds: report.seeds,
    }
}

/// Replay `input` in both reconstructors and compare after every block.
/// `skip` withholds one raw line from oxarchive, to show that the
/// comparison catches a difference.
fn run(input: &Input, skip: Option<usize>) -> Tally {
    let (scale, joined, lines) = (input.scale, &input.joined, &input.lines);
    // oxarchive starts from the same seed orders: Oxford has no checkpoint.
    let mut ox = L4OrderBookReconstructor::new();
    let seed = |want: Side| -> Vec<L4Order> {
        joined
            .seeds
            .iter()
            .filter(|s| s.side == want)
            .map(|s| L4Order {
                oid: s.oid,
                user_address: String::new(),
                side: if want == Side::Bid { "B" } else { "A" }.to_owned(),
                price: to_f64(i128::from(s.px.0), scale.px_decimals),
                size: to_f64(i128::from(s.sz.0), scale.sz_decimals),
            })
            .collect()
    };
    ox.load_checkpoint_raw(&seed(Side::Bid), &seed(Side::Ask));

    let book = joined.seeded_book().unwrap();
    let mut replay = Replay::new(book, &joined.events, ReplayConfig::default());
    let mut fed = 0usize; // raw lines handed to oxarchive so far
    let mut t = Tally::default();
    let events = &joined.events;
    let mut on_block = |b: &hyperghost::Book, blk: &hyperghost::replay::Block| {
        // Every raw line up to this block's last event, in stream order.
        let upto = usize::try_from(events[blk.end - 1].seq).unwrap() + 1;
        for (i, l) in lines.iter().enumerate().take(upto).skip(fed) {
            if skip == Some(i) {
                continue;
            }
            let before = ox.bid_count() + ox.ask_count();
            ox.apply_diff(
                &L4Diff {
                    diff_type: l.kind.to_owned(),
                    oid: l.oid,
                    side: l.side.clone(),
                    price: l.px,
                    new_size: l.new_size,
                    user_address: String::new(),
                    block_number: 0,
                },
                None,
            );
            if l.kind == "new" {
                let after = ox.bid_count() + ox.ask_count();
                if after < before + 1 {
                    t.cross_deletes += 1;
                    t.cross_deleted_orders += (before + 1 - after) as u64;
                }
            }
        }
        fed = upto;
        t.blocks += 1;
        let orders = compare(&ours(&b.snapshot(), scale), &theirs(&ox), &mut t);
        let levels = compare_levels(&our_levels(b, scale), &their_levels(&ox), &mut t);
        match orders.or(levels) {
            None => t.blocks_equal += 1,
            Some(d) => {
                t.first_diff.get_or_insert_with(|| {
                    format!("block {} (ts {} ns): {d}", blk.index, blk.ts_ns)
                });
            }
        }
    };
    replay.run(&mut on_block).expect("replay");
    t.fed = fed;
    t
}

fn print(input: &Input, t: &Tally) {
    println!(
        "diff lines       {} (fed to oxarchive: {})",
        input.lines.len(),
        t.fed
    );
    println!("seed orders      {}", input.seeds);
    println!("blocks           {}", t.blocks);
    println!("blocks equal     {}", t.blocks_equal);
    println!("oid only ours    {} (order-blocks)", t.oid_only_ours);
    println!("oid only theirs  {} (order-blocks)", t.oid_only_theirs);
    println!("px/sz mismatch   {} (order-blocks)", t.sz_mismatch);
    println!("level mismatch   {} (level-blocks)", t.level_count_mismatch);
    println!("level sz max |d| {:e}", t.level_sz_max_abs);
    println!(
        "oxarchive cross-deletes {} (orders deleted: {})",
        t.cross_deletes, t.cross_deleted_orders
    );
    println!(
        "first difference {}",
        t.first_diff.as_deref().unwrap_or("none")
    );
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut inject = false;
    let mut dir = None;
    for a in args.by_ref() {
        if a == "--inject" {
            inject = true;
        } else {
            dir = Some(PathBuf::from(a));
        }
    }
    let dir = dir
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/oxford"));
    let input = load(&dir);
    println!("input            {}", dir.display());
    let t = run(&input, None);
    print(&input, &t);
    let clean = t.blocks_equal == t.blocks;
    if !inject {
        std::process::exit(i32::from(!clean));
    }
    // Withhold the first line of each kind from oxarchive. Each must make
    // at least one block differ, or the comparison proves nothing.
    let mut caught = true;
    for kind in ["new", "update", "remove"] {
        let at = input.lines.iter().position(|l| l.kind == kind).unwrap();
        let t = run(&input, Some(at));
        let hit = t.blocks_equal < t.blocks;
        caught &= hit;
        println!(
            "inject: withhold first {kind:6} (line {at}): {} of {} blocks differ{}",
            t.blocks - t.blocks_equal,
            t.blocks,
            if hit { "" } else { "  NOT CAUGHT" }
        );
    }
    std::process::exit(i32::from(!(clean && caught)));
}
