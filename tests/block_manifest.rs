//! The block manifest (docs/block-manifest-plan.md) built a second way: diffs
//! and books come from hyperghost's own node reader and book, not from the
//! Python reference (`scripts/block_manifest.py`). Both must give the same
//! file, byte for byte, on the two bundled node fixtures.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::BufRead;

use hyperghost::Scale;
use hyperghost::book::Book;
use hyperghost::event::{Event, EventKind, Side};
use hyperghost::node::{self, NodeReader};
use hyperghost::num::{Px, Sz};
use hyperghost::snapshot::decimal;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn digest(text: &str) -> u128 {
    let h = Sha256::digest(text.as_bytes());
    u128::from_be_bytes(h[..16].try_into().unwrap())
}

fn side(s: Side) -> &'static str {
    if s == Side::Bid { "B" } else { "A" }
}

/// A decimal string without trailing zeros.
fn canon(v: &Value) -> String {
    let s = v.as_str().unwrap();
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s.to_owned()
    }
}

struct Coin {
    name: &'static str,
    scale: Scale,
}

impl Coin {
    fn px(&self, p: Px) -> String {
        decimal(i128::from(p.0), self.scale.px_decimals)
    }

    fn sz(&self, s: Sz) -> String {
        decimal(i128::from(s.0), self.scale.sz_decimals)
    }

    /// The digest of one level now, 0 if it is gone.
    fn level(&self, book: &Book, sd: Side, px: Px) -> u128 {
        let orders = book.level_orders(sd, px);
        if orders.is_empty() {
            return 0;
        }
        let mut t = format!("hlbm1 level {} {} {}\n", self.name, side(sd), self.px(px));
        for (oid, sz) in orders {
            writeln!(t, "{oid} {}", self.sz(sz)).unwrap();
        }
        digest(&t)
    }

    /// The whole book from scratch: what a reader that keeps no running sum does.
    fn whole(&self, book: &Book) -> u128 {
        [Side::Bid, Side::Ask]
            .into_iter()
            .flat_map(|s| book.levels_best_first(s).map(move |(px, _)| (s, px)))
            .fold(0, |sum: u128, (s, px)| {
                sum.wrapping_add(self.level(book, s, px))
            })
    }

    fn record(book: &Book, sum: u128) -> String {
        let levels = [Side::Bid, Side::Ask]
            .into_iter()
            .map(|s| book.levels_best_first(s).count())
            .sum::<usize>();
        format!(
            r#""orders":{},"levels":{levels},"digest":"{sum:032x}""#,
            book.len()
        )
    }

    fn diff_line(&self, e: &Event) -> String {
        let head = format!("{} {} {}", e.oid, side(e.side), self.px(e.px));
        match e.kind {
            EventKind::Add { sz, insert_before } => format!(
                "new {head} {} {}\n",
                self.sz(sz),
                insert_before.map_or("-".to_owned(), |o| o.to_string())
            ),
            EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
                format!("update {head} {} {}\n", self.sz(before), self.sz(after))
            }
            EventKind::Remove { .. } => format!("remove {head}\n"),
        }
    }

    fn stream(&self, stream: &str, block: u64, lines: &[String]) -> String {
        if lines.is_empty() {
            return format!(r#""{stream}":{{"events":0}}"#);
        }
        let t = format!("hlbm1 {stream} {} {block}\n{}", self.name, lines.concat());
        format!(
            r#""{stream}":{{"events":{},"digest":"{:032x}"}}"#,
            lines.len(),
            digest(&t)
        )
    }
}

fn fill_line(e: &Value) -> String {
    let f = &e[1];
    let role = if f["crossed"].as_bool().unwrap() {
        "taker"
    } else {
        "maker"
    };
    format!(
        "fill {} {} {} {} {role} {}\n",
        f["oid"],
        f["side"].as_str().unwrap(),
        canon(&f["px"]),
        canon(&f["sz"]),
        f["tid"]
    )
}

fn status_line(e: &Value) -> String {
    let o = &e["order"];
    format!(
        "status {} {} {} {} {} {} {}\n",
        o["oid"],
        o["side"].as_str().unwrap(),
        canon(&o["limitPx"]),
        canon(&o["sz"]),
        e["status"].as_str().unwrap(),
        o["tif"].as_str().unwrap_or("-"),
        if o["reduceOnly"] == true {
            "reduce"
        } else {
            "-"
        }
    )
}

/// `(block, time, lines)` of a stream file, read as plain JSON. The
/// fixtures hold one coin and every block once.
fn read(path: &str, line: fn(&Value) -> String) -> Vec<(u64, u64, Vec<String>)> {
    node::open(path)
        .unwrap()
        .lines()
        .map(|l| {
            let v: Value = serde_json::from_str(&l.unwrap()).unwrap();
            (
                v["block_number"].as_u64().unwrap(),
                node::parse_time_ns(v["block_time"].as_str().unwrap()).unwrap(),
                v["events"].as_array().unwrap().iter().map(line).collect(),
            )
        })
        .collect()
}

/// SHA-256 of the manifest for a fixture window.
fn manifest(coin: &Coin, stem: &str, first: u64, last: u64, with_statuses: bool) -> String {
    let file = |kind: &str| format!("{stem}_{first}_{last}_node_{kind}.jsonl.gz");
    let checkpoint = |h: u64| {
        let path = format!("{stem}_{h}_l4_checkpoint.json.gz");
        node::read_checkpoint_file(path, coin.name, coin.scale, Some(h)).unwrap()
    };
    let data = NodeReader::new(coin.name, coin.scale)
        .read_files(file("raw_book_diffs"), file("fills"))
        .unwrap();
    let fills = read(&file("fills"), fill_line);
    let statuses = with_statuses.then(|| read(&file("order_statuses"), status_line));
    let seed = checkpoint(first - 1);
    let mut book = seed.book(20_000, 20_000).unwrap();
    let mut sum = coin.whole(&book);

    let mut out = format!(
        concat!(
            r#"{{"format":"hyperghost block manifest","version":1,"coin":"{}","from":{},"to":{},"#,
            r#""streams":["diffs","fills"{}],"start":{{"block":{},{}}},"seeded":[{}],"checked":[{}]}}"#,
            "\n"
        ),
        coin.name,
        first,
        last,
        if with_statuses { r#","statuses""# } else { "" },
        first - 1,
        Coin::record(&book, sum),
        first - 1,
        last
    );
    let mut events = data.events.as_slice();
    for (i, (block, time, fill_lines)) in fills.iter().enumerate() {
        assert_eq!(*block, first + i as u64);
        let n = events.partition_point(|e| e.block.unwrap() <= *block);
        let (now, rest) = events.split_at(n);
        events = rest;
        let touched: BTreeSet<(bool, i64)> =
            now.iter().map(|e| (e.side == Side::Bid, e.px.0)).collect();
        let part = |book: &Book| {
            touched.iter().fold(0_u128, |s, &(bid, px)| {
                let sd = if bid { Side::Bid } else { Side::Ask };
                s.wrapping_add(coin.level(book, sd, Px(px)))
            })
        };
        let before = part(&book);
        for e in now {
            assert_eq!(e.ts_ns, *time);
            book.apply(e).unwrap();
        }
        sum = sum.wrapping_sub(before).wrapping_add(part(&book));
        let lines: Vec<String> = now.iter().map(|e| coin.diff_line(e)).collect();
        write!(
            out,
            r#"{{"block":{block},"time_ns":"{time}",{},{}"#,
            coin.stream("diffs", *block, &lines),
            coin.stream("fills", *block, fill_lines)
        )
        .unwrap();
        if let Some(st) = &statuses {
            assert_eq!((st[i].0, st[i].1), (*block, *time));
            write!(out, ",{}", coin.stream("statuses", *block, &st[i].2)).unwrap();
        }
        writeln!(out, r#","book":{{{}}}}}"#, Coin::record(&book, sum)).unwrap();
    }
    assert_eq!(events, []);
    assert_eq!(fills.last().unwrap().0, last);
    // The running sum is the sum over the whole book, and that is the
    // node's own book at the last block.
    assert_eq!(sum, coin.whole(&book));
    assert_eq!(book.snapshot(), checkpoint(last).snapshot());
    Sha256::digest(out.as_bytes())
        .iter()
        .fold(String::new(), |mut s, b| {
            write!(s, "{b:02x}").unwrap();
            s
        })
}

// The same constants are in python/tests/test_block_manifest.py.

#[test]
fn sol_fixture_gives_the_reference_file() {
    let coin = Coin {
        name: "SOL",
        scale: Scale::perp(2),
    };
    assert_eq!(
        manifest(
            &coin,
            "tests/fixtures/node/sol",
            1_260_150_001,
            1_260_160_000,
            false
        ),
        "9ff7fb56bb26e4b2ba597c5389a1ba37017cb489e081dea117db6ea61158623c"
    );
}

#[test]
fn gold_fixture_gives_the_reference_file() {
    let coin = Coin {
        name: "xyz:GOLD",
        scale: Scale::perp(4),
    };
    assert_eq!(
        manifest(
            &coin,
            "tests/fixtures/node_hip3/xyzGOLD",
            1_260_580_001,
            1_260_590_000,
            true
        ),
        "b2cdd9bb9bcf14fdc997adc04c8d5cb274ef2b40a8159f5e4f3b74ae123533c4"
    );
}
