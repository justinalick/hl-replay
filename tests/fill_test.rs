//! The fill test (docs/fill-test.md) on the two public node recordings.

use std::path::Path;
use std::process::{Command, Output};

use hyperghost::fill_test::{FillTest, Options, make, score, simulate, solve};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeDir, OxfordFiles, Source, Window};
use serde_json::Value;

#[test]
fn a_recording_without_the_full_opening_book_is_refused() {
    let part = |name| format!("tests/fixtures/oxford/btc_20251201_00_{name}").into();
    let market = Market::perp("BTC", 5);
    let hour = OxfordFiles {
        diffs: part("book_diffs.jsonl.gz"),
        statuses: part("order_statuses.bin.gz"),
        trades: part("trades.jsonl.gz"),
    };
    let loaded = hour.load(&market, Window::default()).unwrap();
    let verified = loaded.verify(ReplayConfig::default()).unwrap();
    let e = make(verified, market.scale, Options::default()).unwrap_err();
    assert!(e.to_string().contains("not on the book"), "{e}");
}

fn recorded(dir: &str, coin: &str, decimals: u32, opts: Options) -> FillTest {
    let market = Market::perp(coin, decimals);
    let loaded = NodeDir::new(dir, dir)
        .load(&market, Window::default())
        .unwrap();
    let verified = loaded.verify(ReplayConfig::default()).unwrap();
    make(verified, market.scale, opts).unwrap()
}

fn sol() -> FillTest {
    // This recording has no order statuses.
    let opts = Options {
        unknown_is_cancel: true,
        ..Options::default()
    };
    recorded("tests/fixtures/node", "SOL", 2, opts)
}

fn gold() -> FillTest {
    recorded(
        "tests/fixtures/node_hip3",
        "xyz:GOLD",
        4,
        Options::default(),
    )
}

/// The orders as JSON, with the real answers.
fn asked(t: &FillTest) -> Vec<(Value, Value)> {
    let answers: Value = serde_json::from_str(&t.answers).unwrap();
    let answers = answers["answers"].as_array().unwrap().clone();
    t.orders
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .zip(answers)
        .collect()
}

#[test]
fn price_time_priority_gets_every_answer_and_hyperghost_most() {
    for (t, asked, found) in [
        (sol(), [293, 102, 500], [274, 282]),
        (gold(), [36, 13, 500], [22, 35]),
    ] {
        let judge = |reply: &str| score(&t.answers, &t.orders, reply).unwrap();
        let exact = judge(&solve(&t.market, &t.orders).unwrap());
        assert!(exact.perfect());
        let n = [
            exact.filled.orders,
            exact.passed_over.orders,
            exact.untouched.orders,
        ];
        assert_eq!(n, asked);
        // Pinned, so that a change to the simulator shows here.
        for (first_in_block, found) in [(false, found[0]), (true, found[1])] {
            let ours = judge(&simulate(&t.market, &t.orders, first_in_block).unwrap());
            assert_eq!(ours.filled.found, found);
            assert!(!ours.perfect());
        }
    }
}

#[test]
fn the_public_texts_do_not_say_who_was_hit() {
    let t = gold();
    for line in t.market.lines().skip(1) {
        let block: Value = serde_json::from_str(line).unwrap();
        for e in block["events"].as_array().unwrap() {
            let kind = e[0].as_str().unwrap();
            assert!(["add", "cancel", "resize", "take"].contains(&kind));
            // A trade names a side, a price and a size: no order id.
            assert!(kind != "take" || !e.as_array().unwrap().iter().any(Value::is_number));
        }
    }
    // Nor does the order list, beyond the cancel.
    for (order, answer) in asked(&t) {
        let keys: Vec<_> = order.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["cancel", "id", "place", "px", "side", "sz"]);
        assert!(order["cancel"].is_null() || order["cancel"] == answer["end"]);
    }
}

#[test]
fn a_test_is_the_same_every_time_and_the_seed_changes_it() {
    let small = |seed| {
        let opts = Options {
            per_group: 10,
            seed,
            ..Options::default()
        };
        recorded("tests/fixtures/node_hip3", "xyz:GOLD", 4, opts)
    };
    assert_eq!(small(1), small(1));
    assert_ne!(small(1).orders, small(2).orders);
    assert!(small(1).orders.lines().count() <= 30);
}

/// Six blocks by hand. Order 1 rests behind order 7 (size 5), which shrinks to
/// 3; takers then trade 4 and 3. Order 2 is canceled in the block of a trade
/// that would have reached it.
const MARKET: &str = r#"{"bids":[[7,"10","5"]],"asks":[[8,"11","1"]]}
{"i":0,"height":null,"time_ns":1,"events":[["add",9,"bid","9","1"]]}
{"i":1,"height":null,"time_ns":2,"events":[["resize",7,"3"]]}
{"i":2,"height":null,"time_ns":3,"events":[["take","bid","10","4"]]}
{"i":3,"height":null,"time_ns":4,"events":[["take","bid","10","3"]]}
{"i":4,"height":null,"time_ns":5,"events":[["add",10,"bid","10","6"]]}
{"i":5,"height":null,"time_ns":6,"events":[["take","bid","10","2","scheduled"],["take","bid","10","4"]]}
"#;
const ORDERS: &str = r#"{"id":1,"side":"bid","px":"10","sz":"4","place":[0,1],"cancel":null}
{"id":2,"side":"bid","px":"10","sz":"5","place":[4,0],"cancel":5}
"#;

#[test]
fn a_small_market_worked_out_by_hand() {
    let want = "{\"fills\":[[2,\"1\"],[3,\"3\"]],\"id\":1}\n{\"fills\":[[5,\"2\"]],\"id\":2}\n";
    assert_eq!(solve(MARKET, ORDERS).unwrap(), want);
    // hyperghost puts order 2 behind the order that came with it unless told
    // to go first, so the scheduled trade reaches it only then.
    assert_eq!(simulate(MARKET, ORDERS, true).unwrap(), want);
    let behind = "{\"fills\":[[2,\"1\"],[3,\"3\"]],\"id\":1}\n{\"fills\":[],\"id\":2}\n";
    assert_eq!(simulate(MARKET, ORDERS, false).unwrap(), behind);
}

const ANSWERS: &str = r#"{"schema":1,"blocks":6,"answers":[
{"id":1,"group":"filled","end":3,"fills":[[2,"1"],[3,"3"]]},
{"id":2,"group":"passed_over","end":5,"fills":[]}]}"#;

#[test]
fn scores_by_the_written_rules() {
    let s = |reply: &str| score(ANSWERS, ORDERS, reply).unwrap();
    let right =
        s("{\"id\":2,\"fills\":[]}\n{\"id\":1,\"fills\":[[2,\"1.0\"],[3,\"1\"],[3,\"2\"]]}\n");
    assert!(right.perfect());
    // Too little, too early.
    let part = s("{\"id\":1,\"fills\":[[1,\"2.5\"]]}\n{\"id\":2,\"fills\":[[4,\"5\"]]}");
    assert_eq!(
        (
            part.filled.found,
            part.filled.exact_size,
            part.filled.right_block
        ),
        (1, 0, 0)
    );
    assert_eq!(
        (part.filled.real, part.filled.matched),
        (4_000_000, 2_500_000)
    );
    assert_eq!(
        (part.passed_over.wrongly_filled, part.passed_over.size),
        (1, 5_000_000)
    );
    // After the real order was done: late, not filled.
    let late = s("{\"id\":1,\"fills\":[[4,\"4\"]]}\n{\"id\":2,\"fills\":[]}");
    assert_eq!(
        (late.filled.found, late.filled.matched, late.late),
        (0, 0, 1)
    );
    assert!(!late.perfect());
}

#[test]
fn no_credit_for_fills_before_placement() {
    // Move order 1 from block zero to block two, its first real fill.
    let orders = ORDERS.replace("[0,1]", "[2,0]");
    let early = "{\"id\":1,\"fills\":[[1,\"1\"],[2,\"3\"]]}\n{\"id\":2,\"fills\":[]}";
    let err = score(ANSWERS, &orders, early).unwrap_err();
    assert!(err.to_string().contains("before placement"));
    let on_time = early.replace("[1,", "[2,");
    assert!(score(ANSWERS, &orders, &on_time).unwrap().perfect());
}

#[test]
fn incomplete_or_impossible_answers_are_errors() {
    let rest = "{\"id\":2,\"fills\":[]}\n";
    for (line, why) in [
        ("", "order 1 has no answer"),
        ("{\"id\":2,\"fills\":[]}\n", "already answered"),
        ("{\"id\":3,\"fills\":[]}\n", "no such order"),
        ("{\"id\":0,\"fills\":[]}\n", "no such order"),
        (
            "{\"id\":1,\"fills\":[[2,\"4.1\"]]}\n",
            "more than the order's size",
        ),
        ("{\"id\":1,\"fills\":[[6,\"1\"]]}\n", "blocks of the test"),
        (
            "{\"id\":1,\"fills\":[[3,\"1\"],[2,\"1\"]]}\n",
            "block order",
        ),
        ("{\"id\":1,\"fills\":[[2,\"0\"]]}\n", "positive"),
        ("{\"id\":1,\"fills\":[[2,\"-1\"]]}\n", "positive"),
        ("{\"id\":1}\n", "line 1: expected"),
        ("{\"id\":1,\"fills\":[],\"note\":1}\n", "line 1: expected"),
    ] {
        let e = score(ANSWERS, ORDERS, &format!("{line}{rest}")).unwrap_err();
        assert!(e.to_string().contains(why), "{line}: {e}");
    }
    let other = ORDERS.lines().next().unwrap();
    assert!(score(ANSWERS, other, rest).is_err());
}

#[test]
fn damaged_texts_are_errors() {
    let short = MARKET.replace("\"10\",\"3\"]", "\"10\",\"30\"]");
    let gap = MARKET.replace("\"i\":3", "\"i\":4");
    let stray = MARKET.replace("\"resize\",7", "\"resize\",70");
    for (market, why) in [
        (short.as_str(), "larger than the queue"),
        (&gap, "line 5 can't be read"),
        (&stray, "does not rest"),
        ("", "empty"),
    ] {
        let e = solve(market, ORDERS).unwrap_err().to_string();
        assert!(e.contains(why), "{e}");
    }
    let outside = ORDERS.replace("[4,0]", "[40,0]");
    assert!(solve(MARKET, &outside).is_err());
    assert!(simulate(MARKET, &outside, false).is_err());
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .arg("fill-test")
        .args(args)
        .output()
        .unwrap()
}

fn python(rule: &str, dir: &Path) -> Vec<u8> {
    let out = Command::new("python3")
        .args(["-I", "scripts/fill_test_reference.py", rule])
        .arg(dir)
        .output()
        .expect("python3 is installed");
    assert!(out.status.success(), "{out:?}");
    out.stdout
}

#[test]
fn the_commands_and_the_plain_python_reference() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("sol");
    let at = dir.to_str().unwrap();
    let make = ["make", "tests/fixtures/node", "SOL", "2", at];
    assert!(cli(&make).status.success());
    let t = sol();
    for (name, text) in [
        ("market.jsonl", &t.market),
        ("orders.jsonl", &t.orders),
        ("answers.json", &t.answers),
    ] {
        assert_eq!(&std::fs::read_to_string(dir.join(name)).unwrap(), text);
    }
    // An archive from `extract` keeps its checkpoints in a directory of
    // their own.
    let archive = temp.path().join("archive");
    std::fs::create_dir_all(archive.join("checkpoints")).unwrap();
    for f in std::fs::read_dir("tests/fixtures/node").unwrap() {
        let f = f.unwrap();
        let name = f.file_name().into_string().unwrap();
        let to = if name.contains("checkpoint") {
            archive.join("checkpoints").join(name)
        } else {
            archive.join(name)
        };
        std::fs::copy(f.path(), to).unwrap();
    }
    let from_archive = temp.path().join("from_archive");
    let (a, to) = (archive.to_str().unwrap(), from_archive.to_str().unwrap());
    let out = cli(&["make", a, "SOL", "2", to]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        std::fs::read_to_string(from_archive.join("answers.json")).unwrap(),
        t.answers
    );
    // It does not write over a test.
    let again = cli(&make);
    assert_eq!(again.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&again.stderr).contains("already exists"));

    let fills = dir.join("fills.jsonl");
    let judge = |reply: &[u8]| -> Value {
        std::fs::write(&fills, reply).unwrap();
        let out = cli(&["score", at, fills.to_str().unwrap()]);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let ours = judge(&cli(&["run", at]).stdout);
    assert_eq!(ours["filled"]["found"], 274);
    let first = judge(&cli(&["run", at, "--first-in-block"]).stdout);
    assert_eq!(first["filled"]["found"], 282);
    // Written without this crate, and it reaches every answer too.
    // (Windows may have no python3 by that name.)
    if cfg!(windows) {
        return;
    }
    let queue = judge(&python("queue", &dir));
    assert_eq!(queue["filled"]["exact_size"], 293);
    assert_eq!(queue["filled"]["right_block"], 293);
    assert_eq!(queue["passed_over"]["wrongly_filled"], 0);
    // The control: ignoring the queue finds nearly every fill and invents more.
    let touch = judge(&python("touch", &dir));
    assert_eq!(touch["filled"]["found"], 290);
    assert_eq!(touch["passed_over"]["wrongly_filled"], 100);

    std::fs::write(&fills, "{}").unwrap();
    let bad = cli(&["score", at, fills.to_str().unwrap()]);
    assert_eq!(bad.status.code(), Some(2));
    assert_eq!(bad.stdout, b"");
}

#[test]
fn fills_follow_input_ids_even_when_placement_order_is_reversed() {
    let orders = r#"{"id":1,"side":"bid","px":"10","sz":"5","place":[4,0],"cancel":5}
{"id":2,"side":"bid","px":"10","sz":"4","place":[0,1],"cancel":null}
"#;
    let expected = r#"{"fills":[[5,"2"]],"id":1}
{"fills":[[2,"1"],[3,"3"]],"id":2}
"#;
    assert_eq!(simulate(MARKET, orders, true).unwrap(), expected);
}
