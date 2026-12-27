//! M30: several markets, HIP-3 included, in one replay. Synthetic node
//! files in which the same oids rest in a main-dex and a HIP-3 book, with
//! rules read from saved metadata (tests/fixtures/markets).

use hyperghost::market::Markets;
use hyperghost::multi::MultiReplay;
use hyperghost::node::{NodeData, NodeReader, read_checkpoint, verified_replay};
use hyperghost::replay::ReplayConfig;
use hyperghost::{Px, Side, Sz};

const MARKETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/markets");

/// Book after block 100: oids 1 and 2 rest in both coins.
const SEED: &str = r#"[
  ["SOL",[[{"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":1,"isTrigger":false,"tif":"Alo"}],
          [{"coin":"SOL","side":"A","limitPx":"11.0","sz":"3.0","oid":2,"isTrigger":false,"tif":"Gtc"}]]],
  ["xyz:TSLA",[[{"coin":"xyz:TSLA","side":"B","limitPx":"250.0","sz":"1.0","oid":1,"isTrigger":false,"tif":"Gtc"}],
               [{"coin":"xyz:TSLA","side":"A","limitPx":"251.0","sz":"2.0","oid":2,"isTrigger":false,"tif":"Alo"}]]]
]"#;

/// Book after block 101.
const AFTER: &str = r#"[
  ["SOL",[[{"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":1,"isTrigger":false},
           {"coin":"SOL","side":"B","limitPx":"10.0","sz":"0.5","oid":5,"isTrigger":false}],
          [{"coin":"SOL","side":"A","limitPx":"11.0","sz":"3.0","oid":2,"isTrigger":false}]]],
  ["xyz:TSLA",[[],
               [{"coin":"xyz:TSLA","side":"A","limitPx":"251.0","sz":"1.5","oid":2,"isTrigger":false},
                {"coin":"xyz:TSLA","side":"A","limitPx":"252.5","sz":"0.25","oid":5,"isTrigger":false}]]]
]"#;

fn line(b: u64, events: &str) -> String {
    format!(
        r#"{{"local_time":"x","block_time":"2026-12-16T00:00:{:02}.5","block_number":{b},"events":[{}]}}"#,
        b % 60,
        events.replace('\n', " ")
    )
}

/// One all-coin file, as the node writes it: both coins in each block.
fn files() -> (String, String) {
    let diffs = [
        line(
            101,
            r#"{"user":"u","oid":5,"coin":"SOL","side":"B","px":"10.0","raw_book_diff":{"new":{"sz":"0.5"}}},
               {"user":"u","oid":1,"coin":"xyz:TSLA","side":"B","px":"250.0","raw_book_diff":"remove"},
               {"user":"u","oid":5,"coin":"xyz:TSLA","side":"A","px":"252.5","raw_book_diff":{"new":{"sz":"0.25"}}},
               {"user":"u","oid":2,"coin":"xyz:TSLA","side":"A","px":"251.0","raw_book_diff":{"update":{"origSz":"2.0","newSz":"1.5"}}}"#,
        ),
        line(102, ""),
    ];
    let fills = [
        line(
            101,
            r#"["u",{"coin":"xyz:TSLA","px":"251.0","sz":"0.5","side":"B","time":1,"oid":9,"crossed":true,"tid":1,"twapId":null,"fee":"0.1","deployerFee":"0.05"}],
           ["v",{"coin":"xyz:TSLA","px":"251.0","sz":"0.5","side":"A","time":1,"oid":2,"crossed":false,"tid":1,"twapId":null,"fee":"0.0","deployerFee":"0.0"}]"#,
        ),
        line(102, ""),
    ];
    (diffs.join("\n"), fills.join("\n"))
}

#[test]
fn same_oids_in_two_markets_replay_and_reconcile_together() {
    let markets = Markets::from_info_dir(MARKETS).unwrap();
    let chosen = markets.select(&["SOL", "xyz:TSLA"]).unwrap();
    assert_eq!(chosen[1].asset, 110_001);
    let (diffs, fills) = files();

    // Every chosen coin from one pass over the all-coin files, each with its
    // own rules, then reconciled against its own checkpoints.
    let coins: Vec<(&str, _)> = chosen.iter().map(|m| (m.coin.as_str(), m.scale)).collect();
    let data: Vec<NodeData> = NodeReader::many(&coins)
        .read_many(diffs.as_bytes(), fills.as_bytes())
        .unwrap();
    // The same as reading each coin on its own.
    for (m, d) in chosen.iter().zip(&data) {
        let alone = NodeReader::new(&m.coin, m.scale)
            .read(diffs.as_bytes(), fills.as_bytes())
            .unwrap();
        assert_eq!(alone.events, d.events, "{}", m.coin);
    }
    let mut parts = Vec::new();
    for (m, d) in chosen.iter().zip(&data) {
        let seed = read_checkpoint(SEED.as_bytes(), &m.coin, m.scale, Some(100)).unwrap();
        let after = read_checkpoint(AFTER.as_bytes(), &m.coin, m.scale, Some(101)).unwrap();
        let (r, rep) = verified_replay(d, &[seed, after], ReplayConfig::default()).unwrap();
        assert_eq!(rep.checkpoints_checked, 1, "{}", m.coin);
        parts.push((m.clone(), r.into_replay()));
    }
    assert_eq!(data[1].report.fills, 1);

    let mut multi = MultiReplay::new(parts).unwrap();
    let mut seen = Vec::new();
    let n = multi
        .run(|m, _, b| seen.push((m.coin.clone(), b.block.height)))
        .unwrap();
    assert_eq!(n, 2);
    assert_eq!(
        seen,
        [("SOL".into(), Some(101)), ("xyz:TSLA".into(), Some(101))]
    );

    // (coin, oid) finds the right order: oid 5 rests in both books.
    let tsla = markets.get("xyz:TSLA").unwrap().scale;
    let sol = markets.get("SOL").unwrap().scale;
    assert_eq!(
        multi.order("SOL", 5),
        Some((Side::Bid, sol.parse_px("10.0").unwrap(), Sz(50)))
    );
    assert_eq!(
        multi.order("xyz:TSLA", 5),
        Some((Side::Ask, tsla.parse_px("252.5").unwrap(), Sz(250)))
    );
    assert_eq!(multi.order("xyz:TSLA", 1), None);
    assert_eq!(multi.order("SOL", 1).map(|o| o.1), Some(Px(100_000)));
    assert_eq!(multi.book("xyz:TSLA").unwrap().best_bid(), None);
}

#[test]
fn a_mismatch_in_one_market_fails_that_market() {
    let markets = Markets::from_info_dir(MARKETS).unwrap();
    let m = markets.get("xyz:TSLA").unwrap();
    let (diffs, fills) = files();
    let d = NodeReader::new(&m.coin, m.scale)
        .read(diffs.as_bytes(), fills.as_bytes())
        .unwrap();
    let seed = read_checkpoint(SEED.as_bytes(), &m.coin, m.scale, Some(100)).unwrap();
    // TSLA's checkpoint with one size off by a lot: the TSLA replay fails,
    // and the same data still checks against the right checkpoint.
    let wrong = AFTER.replace(r#""sz":"1.5""#, r#""sz":"1.499""#);
    let bad = read_checkpoint(wrong.as_bytes(), &m.coin, m.scale, Some(101)).unwrap();
    let err = verified_replay(&d, &[seed.clone(), bad], ReplayConfig::default()).unwrap_err();
    assert_eq!(err.check, "checkpoint");
    let good = read_checkpoint(AFTER.as_bytes(), &m.coin, m.scale, Some(101)).unwrap();
    assert!(verified_replay(&d, &[seed, good], ReplayConfig::default()).is_ok());
}

#[test]
fn unknown_markets_are_refused_before_reading() {
    let markets = Markets::from_info_dir(MARKETS).unwrap();
    assert!(markets.select(&["SOL", "abc:FOO"]).is_err());
    assert!(markets.get("TSLA").is_err()); // HIP-3 names need their dex
}
