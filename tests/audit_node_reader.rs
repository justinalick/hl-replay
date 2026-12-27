//! Audit of the node reader (M26), 2026-12-17. Each test states what a
//! correct reader must do; the ones marked `#[ignore]` fail on main today
//! and are filed as issues. Run them with
//! `cargo test --test audit_node_reader -- --include-ignored`.

use std::io::Read;
use std::num::NonZeroU64;

use hyperghost::node::{
    Checkpoint, NodeData, NodeReader, open, read_checkpoint, read_checkpoint_file, verified_replay,
};
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::{SimConfig, Simulator, Tif};
use hyperghost::{Px, Scale, Side, Sz};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;

fn scale() -> Scale {
    Scale::perp(2)
}

fn checkpoint(h: u64) -> Checkpoint {
    read_checkpoint_file(
        format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
        "SOL",
        scale(),
        Some(h),
    )
    .unwrap()
}

fn base() -> String {
    format!("{DIR}/sol_{}_{END}", SEED + 1)
}

fn diffs() -> Box<dyn std::io::BufRead> {
    open(format!("{}_node_raw_book_diffs.jsonl.gz", base())).unwrap()
}

fn try_read(fills: &[u8]) -> Result<NodeData, hyperghost::node::NodeError> {
    NodeReader::new("SOL", scale()).read(diffs(), fills)
}

fn read_with_fills(fills: &[u8]) -> NodeData {
    try_read(fills).unwrap()
}

/// Reading fails, or the replay is refused.
fn refused(fills: &[u8]) -> bool {
    try_read(fills).map_or(true, |d| {
        verified_replay(
            &d,
            &[checkpoint(SEED), checkpoint(END)],
            ReplayConfig::default(),
        )
        .is_err()
    })
}

fn fixture_fills() -> String {
    let mut s = String::new();
    open(format!("{}_node_fills.jsonl.gz", base()))
        .unwrap()
        .read_to_string(&mut s)
        .unwrap();
    s
}

/// Baseline: the fixture reconciles and every trade is read as a fill.
#[test]
fn baseline_counts() {
    let d = read_with_fills(fixture_fills().as_bytes());
    println!("baseline {:?}", d.report);
    assert_eq!(d.report.fills, 931);
    assert_eq!(d.report.fills_unmatched, 0);
}

/// Finding: the checkpoint check cannot see the fills file. With no fills
/// at all (a wrong hour, an empty file), every trade becomes a resize, the
/// book still matches the checkpoint exactly, and the replay is reported
/// verified. A simulator on it sees no trades.
#[test]
fn a_missing_fills_file_fails_verification() {
    assert!(
        refused(b""),
        "trades read as resizes, yet the replay is verified"
    );
}

/// Finding: one block dropped from the fills (a writer stall, node issue
/// #154) is not detected either: its trades become resizes.
#[test]
fn a_gap_in_the_fills_file_is_an_error() {
    let fills = fixture_fills();
    let mut dropped = false;
    let kept: Vec<&str> = fills
        .lines()
        .filter(|l| {
            if !dropped && l.contains("\"crossed\":false") {
                dropped = true;
                false
            } else {
                true
            }
        })
        .collect();
    assert!(
        refused(kept.join("\n").as_bytes()),
        "a fills block went missing and nothing noticed"
    );
}

/// Finding: "verified" with nothing verified. One checkpoint returns Ok
/// with `checkpoints_checked` 0.
#[test]
fn verified_replay_with_no_later_checkpoint_is_not_verified() {
    let d = read_with_fills(fixture_fills().as_bytes());
    let r = verified_replay(&d, &[checkpoint(SEED)], ReplayConfig::default());
    assert!(r.is_err(), "Ok with checkpoints_checked = 0");
}

/// Finding: diffs that do not reach the seed's block read as an empty
/// window, and verify.
#[test]
fn diffs_that_end_before_the_seed_are_an_error() {
    let d = NodeReader::new("SOL", scale())
        .blocks(Some(END + 5_001), None)
        .read(diffs(), fixture_fills().as_bytes())
        .unwrap();
    assert_eq!(d.blocks, None);
    let mut seed = checkpoint(END);
    seed.height = END + 5_000;
    let r = verified_replay(&d, &[seed, checkpoint(END)], ReplayConfig::default());
    assert!(r.is_err(), "no data read, yet verified");
}

// A synthetic market: bid 10.00, ask 12.00, a filler add every block.
const CK: &str = r#"[["SOL",[[
  {"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":1,"isTrigger":false,"tif":"Alo"}],[
  {"coin":"SOL","side":"A","limitPx":"12.0","sz":"1.0","oid":2,"isTrigger":false,"tif":"Alo"}]]]]"#;

fn line(b: u64, ms: u64, events: &str) -> String {
    format!(
        r#"{{"local_time":"x","block_time":"2026-12-16T00:00:{:02}.{:03}","block_number":{b},"events":[{events}]}}"#,
        ms / 1000,
        ms % 1000
    )
}

fn filler(b: u64) -> String {
    format!(
        r#"{{"user":"u","oid":{},"coin":"SOL","side":"B","px":"9.0","raw_book_diff":{{"new":{{"sz":"1.0"}}}}}}"#,
        1000 + b
    )
}

#[test]
fn duplicate_fills_cannot_turn_a_trade_into_a_resize() {
    let diff = line(
        101,
        1000,
        r#"{"oid":1,"coin":"SOL","side":"B","px":"10.0","raw_book_diff":{"update":{"origSz":"1.0","newSz":"0.5"}}}"#,
    );
    let fill = line(
        101,
        1000,
        r#"["m",{"coin":"SOL","oid":1,"sz":"0.5","crossed":false,"tid":1}]"#,
    );
    let reader = NodeReader::new("SOL", scale());
    let data = reader.read(diff.as_bytes(), fill.as_bytes()).unwrap();
    assert_eq!((data.report.fills, data.report.resizes), (1, 0));

    let duplicate = [fill, line(101, 1000, "")].join("\n");
    let err = reader
        .read(diff.as_bytes(), duplicate.as_bytes())
        .unwrap_err();
    assert!(err.to_string().contains("block 101"), "{err}");
}

#[test]
fn raw_fills_cannot_rewind_within_a_selected_window() {
    let stream = |heights: &[u64]| {
        heights
            .iter()
            .map(|&b| line(b, b, ""))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let reader = NodeReader::new("SOL", scale()).blocks(Some(101), Some(102));
    let diffs = stream(&[100, 101, 102, 103]);
    let fills = stream(&[90, 98, 101, 102, 110]);
    let data = reader.read(diffs.as_bytes(), fills.as_bytes()).unwrap();
    assert_eq!(data.blocks, Some((101, 102)));
    let rewound = stream(&[101, 102, 101]);
    assert!(reader.read(diffs.as_bytes(), rewound.as_bytes()).is_err());
    let late = stream(&[101, 102, 103, 101]);
    assert!(reader.read(diffs.as_bytes(), late.as_bytes()).is_err());
    assert!(reader.read(late.as_bytes(), fills.as_bytes()).is_err());
}

#[test]
fn an_unfinished_tail_is_allowed_only_beyond_a_complete_window() {
    let reader = NodeReader::new("SOL", scale()).blocks(Some(101), Some(102));
    let read = |s: &str| reader.read(s.as_bytes(), s.as_bytes());
    let cut = |s: &str, b: u64| format!("{s}\n{{\"block_number\":{b},");
    assert!(read(&cut(&line(101, 101, ""), 102)).is_err());
    for b in [102, 103] {
        let data = (101..=b)
            .map(|h| line(h, h, ""))
            .collect::<Vec<_>>()
            .join("\n");
        let partial = cut(&data, b + 1);
        assert_eq!(read(&partial).unwrap().blocks, Some((101, 102)));
        assert!(read(&format!("{partial}\n{}", line(b + 2, b + 2, ""))).is_err());
    }
}

#[test]
fn raw_diff_heights_cannot_wrap_around() {
    let fills = line(u64::MAX, 1000, "");
    let diffs = format!("{fills}\n{}", line(0, 1100, ""));
    let reader = NodeReader::new("SOL", scale());
    let err = reader.read(diffs.as_bytes(), fills.as_bytes()).unwrap_err();
    assert!(err.to_string().contains("block 0 follows"), "{err}");
}

#[test]
fn only_checkpoints_in_the_data_window_verify_blocks() {
    let empty = line(101, 1000, "");
    let data = NodeReader::new("SOL", scale())
        .read(empty.as_bytes(), empty.as_bytes())
        .unwrap();
    let at = |h| read_checkpoint(CK.as_bytes(), "SOL", scale(), Some(h)).unwrap();
    let verify =
        |checkpoints: &[Checkpoint]| verified_replay(&data, checkpoints, ReplayConfig::default());
    assert!(verify(&[at(100), at(100)]).is_err());
    assert!(verify(&[at(100), at(99), at(102)]).is_err());
    let (_, report) = verify(&[at(100), at(101), at(99), at(100), at(102)]).unwrap();
    assert_eq!((report.checkpoints_checked, report.verified_to), (1, 101));
}

/// Submit an ALO bid at 11.00 after block 101 (it rests in 102); in block
/// 103 a real post-only ask is placed at 11.00, valid in history (best bid
/// 10.00). Returns how much our bid filled.
fn alo_ask_at_our_price(statuses: Option<&str>) -> Sz {
    let diffs = [
        line(101, 1000, &filler(101)),
        line(102, 1100, &filler(102)),
        line(
            103,
            1200,
            r#"{"user":"m","oid":50,"coin":"SOL","side":"A","px":"11.0","raw_book_diff":{"new":{"sz":"5.0"}}}"#,
        ),
        line(104, 1300, &filler(104)),
    ];
    let mut r = NodeReader::new("SOL", scale());
    if let Some(s) = statuses {
        r = r.statuses(s.as_bytes()).unwrap();
    }
    let fills: Vec<String> = (101..=104)
        .map(|b| line(b, 1000 + (b - 101) * 100, ""))
        .collect();
    let d = r
        .read(diffs.join("\n").as_bytes(), fills.join("\n").as_bytes())
        .unwrap();
    let seed = read_checkpoint(CK.as_bytes(), "SOL", scale(), Some(100)).unwrap();
    // The book after block 104: the fillers and the post-only ask rest.
    let mut end = seed.clone();
    end.height = 104;
    let filler_order = |oid| hyperghost::node::CheckpointOrder {
        oid,
        side: Side::Bid,
        px: Px(90_000),
        sz: Sz(100),
        tif: None,
        ts_ms: None,
    };
    end.bids
        .extend([filler_order(1101), filler_order(1102), filler_order(1104)]);
    end.asks.insert(
        0,
        hyperghost::node::CheckpointOrder {
            oid: 50,
            side: Side::Ask,
            px: Px(110_000),
            sz: Sz(500),
            tif: None,
            ts_ms: None,
        },
    );
    let (w, _) = verified_replay(&d, &[seed, end], ReplayConfig::default()).unwrap();
    let cfg = SimConfig {
        latency: NonZeroU64::new(1).unwrap(),
        ..SimConfig::default()
    };
    let mut s = Simulator::verified(w, cfg);
    s.step().unwrap().unwrap();
    let id = s.submit(Side::Bid, Px(110_000), Sz(100), Tif::Alo);
    while let Some(b) = s.step() {
        b.unwrap();
    }
    println!("{:?}", s.order(id));
    s.order(id).filled
}

/// Control: with order statuses the ask is known to be post-only and
/// fills nothing.
#[test]
fn with_statuses_a_post_only_ask_does_not_fill_us() {
    // The statuses file has a line for every block, also an empty one.
    let st = [
        line(101, 1000, ""),
        line(102, 1100, ""),
        line(
            103,
            1200,
            r#"["m",{"status":"open","order":{"coin":"SOL","oid":50,"tif":"Alo"}}]"#,
        ),
        line(104, 1300, ""),
    ]
    .join("\n");
    assert_eq!(alo_ask_at_our_price(Some(&st)), Sz(0));
}

/// Finding: without statuses (the bundled fixture and the README path)
/// every add the reader cannot place is guessed GTC, so a post-only ask at
/// our price "trades" with our bid. Hyperliquid would have rejected that
/// ask; it never fills us.
#[test]
fn without_statuses_a_post_only_ask_does_not_fill_us() {
    assert_eq!(alo_ask_at_our_price(None), Sz(0));
}

/// Follow-up to #49: every block has a fills line, but some trades are
/// gone from them. Their updates read as size cuts; past
/// `MAX_RESIZE_SHARE` the replay is refused.
#[test]
fn fills_missing_trades_inside_present_lines_are_refused() {
    let fills = fixture_fills();
    let mut cut = 0;
    let kept: Vec<String> = fills
        .lines()
        .map(|l| {
            if cut < 200 && l.contains("\"crossed\":false") {
                cut += 1;
                let v: serde_json::Value = serde_json::from_str(l).unwrap();
                let mut v = v;
                v["events"] = serde_json::Value::Array(Vec::new());
                v.to_string()
            } else {
                l.to_owned()
            }
        })
        .collect();
    assert!(refused(kept.join("\n").as_bytes()));
}

/// Audit finding N4 (2026-12-21): raw statuses, like diffs and fills,
/// reject a selected block that repeats or comes after a higher one, even
/// an identical copy: a node that restarted could rewrite a status with a
/// different time in force. Blocks outside the window may repeat.
#[test]
fn raw_statuses_cannot_repeat_or_rewind_a_selected_block() {
    let st = |b: u64, tif: &str| {
        line(
            b,
            b,
            &format!(
                r#"["m",{{"status":"open","order":{{"coin":"SOL","oid":{b},"tif":"{tif}"}}}}]"#
            ),
        )
    };
    let reader = || NodeReader::new("SOL", scale()).blocks(Some(101), Some(103));
    let read = |lines: &[String]| reader().statuses(lines.join("\n").as_bytes());
    // In order, with repeats and rewinds before the window: fine.
    read(&[
        st(99, "Alo"),
        st(100, "Gtc"),
        st(99, "Gtc"),
        st(101, "Alo"),
        st(102, "Alo"),
        st(103, "Gtc"),
    ])
    .unwrap();
    for bad in [
        vec![st(101, "Alo"), st(102, "Alo"), st(102, "Gtc")],
        vec![st(101, "Alo"), st(102, "Alo"), st(102, "Alo")],
        vec![st(101, "Alo"), st(103, "Alo"), st(102, "Alo")],
        vec![st(101, "Alo"), st(104, "Alo"), st(103, "Alo")],
        vec![st(100, "Alo"), st(102, "Alo"), st(101, "Gtc")],
    ] {
        let e = read(&bad).err().unwrap().to_string();
        // 101, 103, 102 is refused at 103 already: block 102 is missing there.
        assert!(
            e.contains("repeated or rewound statuses") || e.contains("statuses are missing blocks"),
            "{e}"
        );
    }
    // Without a window every block is selected.
    let e = NodeReader::new("SOL", scale())
        .statuses([st(5, "Alo"), st(5, "Gtc")].join("\n").as_bytes())
        .err()
        .unwrap();
    assert!(e.to_string().contains("block 5 after block 5"), "{e}");
}

/// 2026-12-23: a 12-minute ETH window (2026-12-16) was refused for 143 size
/// cuts in 2,057 updates though its fills were complete: 137 were one
/// account's reduce-only quotes, which Hyperliquid shrinks as the position
/// closes. Cuts on orders the statuses mark reduce-only do not count toward
/// `MAX_RESIZE_SHARE`; the same cuts on other orders are still refused.
#[test]
fn reduce_only_cuts_do_not_count_as_missing_fills() {
    let fills = fixture_fills();
    let mut cut = 0;
    let mut oids = Vec::new();
    let kept: Vec<String> = fills
        .lines()
        .map(|l| {
            if cut < 200 && l.contains("\"crossed\":false") {
                cut += 1;
                let mut v: serde_json::Value = serde_json::from_str(l).unwrap();
                for e in v["events"].as_array().unwrap() {
                    if e[1]["crossed"] == serde_json::Value::Bool(false) {
                        oids.push(e[1]["oid"].as_u64().unwrap());
                    }
                }
                v["events"] = serde_json::Value::Array(Vec::new());
                v.to_string()
            } else {
                l.to_owned()
            }
        })
        .collect();
    let kept = kept.join("\n");
    // Half the orders say so when they open, half only in a later status,
    // as an order resting from the seeding checkpoint does.
    let statuses = |reduce_only: bool| {
        let events: Vec<String> = oids
            .iter()
            .enumerate()
            .map(|(i, o)| {
                let status = if i % 2 == 0 { "open" } else { "reduceOnlyCanceled" };
                format!(
                    r#"["m",{{"status":"{status}","order":{{"coin":"SOL","oid":{o},"tif":"Alo","reduceOnly":{reduce_only}}}}}]"#
                )
            })
            .collect();
        // One line per block of the window, as the node writes them.
        let mut lines = vec![line(SEED + 1, 0, &events.join(","))];
        lines.extend((SEED + 2..=END).map(|b| line(b, 0, "")));
        lines.join("\n")
    };
    let load = |reduce_only: bool| {
        let d = NodeReader::new("SOL", scale())
            .statuses(statuses(reduce_only).as_bytes())
            .unwrap()
            .read(diffs(), kept.as_bytes())
            .map_err(|e| e.to_string())?;
        let report = d.report.clone();
        verified_replay(
            &d,
            &[checkpoint(SEED), checkpoint(END)],
            ReplayConfig::default(),
        )
        .map(|_| report)
        .map_err(|e| e.to_string())
    };
    let e = load(false).err().unwrap();
    assert!(e.contains("update diffs have no fill"), "{e}");
    let r = load(true).unwrap();
    assert!(r.resizes_reduce_only > 0);
    assert_eq!(r.resizes_reduce_only, r.resizes - 9, "{r:?}");
}
