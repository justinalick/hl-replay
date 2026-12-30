//! The fill test (docs/fill-test.md) on the two public node recordings.

use std::path::Path;
use std::process::{Command, Output};

use hyperghost::event::{Class, Event, EventKind, RemoveReason, Side};
use hyperghost::fill_test::{FillTest, Options, make, score, simulate, solve};
use hyperghost::node::{Checkpoint, CheckpointOrder, NodeData, NodeReport};
use hyperghost::num::{Px, Scale, Sz};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Loaded, Market, NodeDir, OxfordFiles, Source, Window};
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
    assert!(
        e.to_string().contains("does not start from the whole book"),
        "{e}"
    );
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

/// The orders `reply` fills in a block where no trade reaches them: an ask
/// fills only when takers buy at its price or higher, a bid only when they
/// sell at its price or lower.
fn filled_without_a_trade(t: &FillTest, reply: &str) -> Vec<Value> {
    let blocks: Vec<Value> = t
        .market
        .lines()
        .skip(1)
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let num = |v: &Value| v.as_str().unwrap().parse::<f64>().unwrap();
    let mut out = Vec::new();
    for (line, (order, _)) in reply.lines().zip(asked(t)) {
        let fills: Value = serde_json::from_str(line).unwrap();
        for fill in fills["fills"].as_array().unwrap() {
            let block = usize::try_from(fill[0].as_u64().unwrap()).unwrap();
            let reached = blocks[block]["events"].as_array().unwrap().iter().any(|e| {
                if e[0] != "take" || e[1] != order["side"] {
                    return false;
                }
                if order["side"] == "ask" {
                    num(&e[2]) >= num(&order["px"])
                } else {
                    num(&e[2]) <= num(&order["px"])
                }
            });
            if !reached {
                out.push(order.clone());
            }
        }
    }
    out
}

#[test]
fn price_time_priority_gets_every_answer_and_hyperghost_most() {
    // Found, exact size, right block, wrongly filled among the passed over
    // and among the untouched, and the traded size matched: the rows of
    // docs/fill-test.md, last in the block and first.
    let sol_rows = [
        ([273, 269, 272, 0, 0], 6_339_060_000),
        ([282, 281, 281, 4, 0], 6_520_730_000),
    ];
    let gold_rows = [
        ([21, 21, 21, 0, 0], 891_900),
        ([34, 34, 33, 0, 0], 2_622_700),
    ];
    for (t, asked, rows) in [
        (sol(), [293, 102, 500], sol_rows),
        (gold(), [36, 13, 500], gold_rows),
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
        for (first_in_block, (row, matched)) in [false, true].into_iter().zip(rows) {
            let reply = simulate(&t.market, &t.orders, first_in_block).unwrap();
            let ours = judge(&reply);
            let got = [
                ours.filled.found,
                ours.filled.exact_size,
                ours.filled.right_block,
                ours.passed_over.wrongly_filled,
                ours.untouched.wrongly_filled,
            ];
            assert_eq!((got, ours.filled.matched), (row, matched));
            assert!(!ours.perfect());
            assert_eq!(filled_without_a_trade(&t, &reply), Vec::<Value>::new());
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
fn an_empty_block_cannot_add_liquidity_at_the_smallest_price() {
    // Only the listed order arrives in block 0. At one millionth, even
    // a bid of one tick would reject the ask or stand ahead of the bid.
    let market = r#"{"bids":[],"asks":[]}
{"i":0,"height":null,"time_ns":1,"events":[]}
{"i":1,"height":null,"time_ns":2,"events":[]}
{"i":2,"height":null,"time_ns":3,"events":[["take","ask","0.000001","2"]]}
"#;
    let order = r#"{"id":1,"side":"ask","px":"0.000001","sz":"2","place":[0,0],"cancel":null}"#;
    for side in ["ask", "bid"] {
        let market = market.replace("\"ask\"", &format!("\"{side}\""));
        let order = order.replace("ask", side);
        let expected = solve(&market, &order).unwrap();
        assert_eq!(expected, "{\"fills\":[[2,\"2\"]],\"id\":1}\n");
        for first in [false, true] {
            assert_eq!(simulate(&market, &order, first).unwrap(), expected);
        }
    }
}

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
fn the_scorer_cannot_round_an_overfill_into_a_perfect_answer() {
    let right = "{\"id\":1,\"fills\":[[2,\"4.0000000\"]]}\n{\"id\":2,\"fills\":[]}";
    assert!(score(ANSWERS, ORDERS, right).unwrap().perfect());
    let over = right.replace("4.0000000", "4.000000000000001");
    assert!(score(ANSWERS, ORDERS, &over).is_err());
    let key = ANSWERS.replace("\"3\"", "\"3.0000000000000004\"");
    assert!(score(&key, ORDERS, right).is_err());
    let orders = ORDERS.replace("\"4\"", "\"4.000000000000001\"");
    assert!(score(ANSWERS, &orders, right).is_err());
    for bad in [
        MARKET.replace("\"5\"", "\"5.000000000000001\""),
        MARKET.replace("\"4\"", "\"4.000000000000001\""),
    ] {
        assert!(solve(&bad, ORDERS).is_err());
        assert!(simulate(&bad, ORDERS, false).is_err());
    }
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
fn contradictory_real_fills_cannot_earn_a_perfect_score() {
    let reply = "{\"id\":1,\"fills\":[[2,\"4\"]]}\n{\"id\":2,\"fills\":[]}";
    assert!(score(ANSWERS, ORDERS, reply).unwrap().perfect());
    for key in [
        ANSWERS.replace("\"fills\":[]", "\"fills\":[[4,\"1\"]]"),
        ANSWERS.replace("passed_over", "filled"),
        ANSWERS.replace("[3,\"3\"]", "[3,\"4\"]"),
        ANSWERS.replace("[3,\"3\"]", "[4,\"3\"]"),
        ANSWERS.replace("\"end\":3", "\"end\":6"),
        ANSWERS.replace("\"end\":5", "\"end\":4"),
    ] {
        assert!(score(&key, ORDERS, reply).is_err(), "{key}");
    }
    let later = ORDERS.replace("[0,1]", "[3,0]");
    let on_time = reply.replace("[2,", "[3,");
    assert!(score(ANSWERS, &later, &on_time).is_err());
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

/// The plain Python reference's answer to a test given as two texts.
fn python_queue(market: &str, orders: &str) -> Output {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("market.jsonl"), market).unwrap();
    std::fs::write(temp.path().join("orders.jsonl"), orders).unwrap();
    Command::new("python3")
        .args(["-I", "scripts/fill_test_reference.py", "queue"])
        .arg(temp.path())
        .output()
        .expect("python3 is installed")
}

fn replies(text: &[u8]) -> Vec<Value> {
    let lines = text.split(|b| *b == b'\n').filter(|l| !l.is_empty());
    lines.map(|l| serde_json::from_slice(l).unwrap()).collect()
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
    assert_eq!(ours["filled"]["found"], 273);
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

/// A buyer lifts order 1, an ask at 10, in block 1. Order 2, a bid at 11,
/// arrives in that block after the trade. Nobody ever sells.
const BUY: &str = r#"{"bids":[[1,"9","5"]],"asks":[[2,"12","5"]]}
{"i":0,"height":null,"time_ns":1,"events":[]}
{"i":1,"height":null,"time_ns":2,"events":[["take","ask","10","1"]]}
{"i":2,"height":null,"time_ns":3,"events":[]}
"#;
const BUY_ORDERS: &str = r#"{"id":1,"side":"ask","px":"10","sz":"1","place":[0,0],"cancel":null}
{"id":2,"side":"bid","px":"11","sz":"1","place":[1,1],"cancel":2}
"#;

/// With order 1 out of the market the buy finds nobody at 10. The order
/// made up for it there is a resting ask, not a seller: it fills no bid.
#[test]
fn a_buy_fills_no_bid() {
    let real = "{\"fills\":[[1,\"1\"]],\"id\":1}\n{\"fills\":[],\"id\":2}\n";
    assert_eq!(solve(BUY, BUY_ORDERS).unwrap(), real);
    for first_in_block in [false, true] {
        assert_eq!(simulate(BUY, BUY_ORDERS, first_in_block).unwrap(), real);
    }
}

/// Block 0: a buy lifts the ask at 12, order 3 joins the bids at 10, and the
/// listed bid arrives behind it. Block 1: a sell of 2 at 10 goes to order 3.
const LATE: &str = r#"{"bids":[[1,"9","5"]],"asks":[[2,"12","5"]]}
{"i":0,"height":null,"time_ns":1,"events":[["take","ask","12","1"],["add",3,"bid","10","5"]]}
{"i":1,"height":null,"time_ns":2,"events":[["take","bid","10","2"]]}
"#;
const LATE_ORDER: &str = r#"{"id":1,"side":"bid","px":"10","sz":"4","place":[0,2],"cancel":null}
"#;

/// An order added after a trade starts a new batch, and the default joins
/// the block's last batch behind what that batch adds.
#[test]
fn the_default_is_behind_an_order_added_after_its_blocks_trade() {
    let real = "{\"fills\":[],\"id\":1}\n";
    assert_eq!(solve(LATE, LATE_ORDER).unwrap(), real);
    assert_eq!(simulate(LATE, LATE_ORDER, false).unwrap(), real);
    let first = "{\"fills\":[[1,\"2\"]],\"id\":1}\n";
    assert_eq!(simulate(LATE, LATE_ORDER, true).unwrap(), first);
}

/// Block 0: a sell takes out the only bid at 10, then the listed ask at 10
/// arrives. Block 1: a buy lifts it.
const ALONE: &str = r#"{"bids":[[1,"10","1"],[3,"9","5"]],"asks":[[2,"12","5"]]}
{"i":0,"height":null,"time_ns":1,"events":[["take","bid","10","1"]]}
{"i":1,"height":null,"time_ns":2,"events":[["take","ask","10","1"]]}
"#;
const ALONE_ORDER: &str = r#"{"id":1,"side":"ask","px":"10","sz":"1","place":[0,1],"cancel":null}
"#;

/// A limit, written down in docs/fill-test.md: the order was its batch's
/// only event, so the market without it has no batch after the trade. The
/// simulator runs it with the batch that is there, ahead of the sell, where
/// it crosses the bid and is rejected.
#[test]
fn an_order_alone_in_a_batch_after_a_trade_is_run_ahead_of_the_trade() {
    assert_eq!(
        solve(ALONE, ALONE_ORDER).unwrap(),
        "{\"fills\":[[1,\"1\"]],\"id\":1}\n"
    );
    for first_in_block in [false, true] {
        let ours = simulate(ALONE, ALONE_ORDER, first_in_block).unwrap();
        assert_eq!(ours, "{\"fills\":[],\"id\":1}\n");
    }
}

/// A node writes a block for a coin only when something happens in it: on
/// a quiet market they are far apart.
#[test]
fn blocks_can_be_far_apart() {
    let quiet = MARKET.replace("\"time_ns\":4,", "\"time_ns\":11000000004,");
    let quiet = quiet
        .replace("\"time_ns\":5,", "\"time_ns\":11000000005,")
        .replace("\"time_ns\":6,", "\"time_ns\":11000000006,");
    assert_ne!(quiet, MARKET);
    for first_in_block in [false, true] {
        assert_eq!(
            simulate(&quiet, ORDERS, first_in_block).unwrap(),
            simulate(MARKET, ORDERS, first_in_block).unwrap()
        );
    }
}

/// Block 1: a sell takes the resting bid 7, order 10 joins at 10, and a
/// second sell hits whoever is first at 10 then.
const TWO: &str = r#"{"bids":[[7,"10","1"]],"asks":[[8,"12","1"]]}
{"i":0,"height":null,"time_ns":1,"events":[["add",9,"bid","9","1"]]}
{"i":1,"height":null,"time_ns":2,"events":[["take","bid","10","1"],["add",10,"bid","10","1"],["take","bid","10","1"]]}
{"i":2,"height":null,"time_ns":3,"events":[]}
"#;
/// The bid arrives after the first trade and before order 10: the second
/// trade is its. The ask arrives after everything.
const TWO_BID: &str = r#""side":"bid","px":"10","sz":"2","place":[1,1],"cancel":null}"#;
const TWO_ASK: &str = r#""side":"ask","px":"12","sz":"1","place":[1,3],"cancel":null}"#;

#[test]
fn the_reference_goes_by_each_orders_place_not_by_the_order_of_the_list() {
    let in_order = format!("{{\"id\":1,{TWO_BID}\n{{\"id\":2,{TWO_ASK}\n");
    let reversed = format!("{{\"id\":1,{TWO_ASK}\n{{\"id\":2,{TWO_BID}\n");
    assert_eq!(
        solve(TWO, &in_order).unwrap(),
        "{\"fills\":[[1,\"1\"]],\"id\":1}\n{\"fills\":[],\"id\":2}\n"
    );
    assert_eq!(
        solve(TWO, &reversed).unwrap(),
        "{\"fills\":[],\"id\":1}\n{\"fills\":[[1,\"1\"]],\"id\":2}\n"
    );
    // (Windows may have no python3 by that name.)
    if cfg!(windows) {
        return;
    }
    for orders in [&in_order, &reversed] {
        let out = python_queue(TWO, orders);
        assert!(out.status.success(), "{out:?}");
        let rust = solve(TWO, orders).unwrap();
        assert_eq!(replies(&out.stdout), replies(rust.as_bytes()));
    }
}

#[test]
fn a_place_past_the_end_of_its_block_is_refused() {
    // Block 1 has three events: nothing arrives after a fourth.
    let past = format!("{{\"id\":1,{}\n", TWO_ASK.replace("[1,3]", "[1,4]"));
    for reply in [solve(TWO, &past), simulate(TWO, &past, false)] {
        let e = reply.unwrap_err().to_string();
        assert!(
            e.contains("order 1 arrives after 4 events of block 1"),
            "{e}"
        );
    }
    if cfg!(windows) {
        return;
    }
    let out = python_queue(TWO, &past);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(
        said.contains("order 1: the market has no place [1, 4]"),
        "{said}"
    );
}

/// Listed order 1 (bid 10) arrives alone; order 9 joins behind it. Takers
/// sell 5, all of order 1. Listed order 2 then arrives behind order 9, and
/// the next 5 sold are order 9's: order 2 is passed over.
const SHARED: &str = r#"{"bids":[[7,"9","5"]],"asks":[[8,"12","5"]]}
{"i":0,"height":null,"time_ns":1,"events":[]}
{"i":1,"height":null,"time_ns":2,"events":[["add",9,"bid","10","5"]]}
{"i":2,"height":null,"time_ns":3,"events":[["take","bid","10","5"]]}
{"i":3,"height":null,"time_ns":4,"events":[]}
{"i":4,"height":null,"time_ns":5,"events":[["take","bid","10","5"]]}
{"i":5,"height":null,"time_ns":6,"events":[]}
"#;
const SHARED_ORDERS: &str = r#"{"id":1,"side":"bid","px":"10","sz":"5","place":[0,0],"cancel":null}
{"id":2,"side":"bid","px":"10","sz":"5","place":[3,0],"cancel":5}
"#;

/// Listed order 1 (bid 10) is sold into in block 1, and listed order 2 (ask
/// 10) arrives after that trade: at the start of the block it would cross
/// order 1.
const CROSSED: &str = r#"{"bids":[[1,"9","5"]],"asks":[[2,"12","5"]]}
{"i":0,"height":null,"time_ns":1,"events":[]}
{"i":1,"height":null,"time_ns":2,"events":[["take","bid","10","1"]]}
{"i":2,"height":null,"time_ns":3,"events":[["take","ask","10","1"]]}
"#;
const CROSSED_ORDERS: &str = r#"{"id":1,"side":"bid","px":"10","sz":"1","place":[0,0],"cancel":null}
{"id":2,"side":"ask","px":"10","sz":"1","place":[1,1],"cancel":null}
"#;

/// Each listed order is simulated in the market with the others in it, as
/// the orders they were: taking order 1 out too would leave order 2 an
/// empty queue in one market, and no bid to cross in the other. (There the
/// simulator runs order 2 ahead of the sell, the limit pinned above, and it
/// is rejected for crossing order 1.)
#[test]
fn what_an_order_gets_does_not_depend_on_the_other_listed_orders() {
    for (market, orders, real) in [
        (SHARED, SHARED_ORDERS, [r#"[[2,"5"]]"#, "[]"]),
        (CROSSED, CROSSED_ORDERS, [r#"[[1,"1"]]"#, r#"[[2,"1"]]"#]),
    ] {
        let line = |n: usize, fills: &str| format!("{{\"fills\":{fills},\"id\":{n}}}\n");
        assert_eq!(
            solve(market, orders).unwrap(),
            line(1, real[0]) + &line(2, real[1])
        );
        // Order 1 as an order of the recording, and order 2 alone.
        let first = orders.lines().next().unwrap();
        let alone = orders
            .lines()
            .nth(1)
            .unwrap()
            .replace("\"id\":2", "\"id\":1");
        let o: Value = serde_json::from_str(first).unwrap();
        let add = format!(r#"["add",6,{},{},{}]"#, o["side"], o["px"], o["sz"]);
        let with_first = market.replacen("\"events\":[]", &format!("\"events\":[{add}]"), 1);
        for first_in_block in [false, true] {
            let together = simulate(market, orders, first_in_block).unwrap();
            let alone = simulate(&with_first, &format!("{alone}\n"), first_in_block).unwrap();
            assert_eq!(together.lines().nth(1).unwrap(), line(2, "[]").trim());
            assert_eq!(alone, line(1, "[]"));
        }
    }
}

const TOY: Scale = Scale {
    px_decimals: 1,
    sz_decimals: 2,
};

fn resting(oid: u64, side: Side, px: i64, sz: u64) -> CheckpointOrder {
    CheckpointOrder {
        oid,
        side,
        px: Px(px),
        sz: Sz(sz),
        tif: None,
        ts_ms: None,
    }
}

/// A made-up node recording of blocks 100 to 102: the book before block
/// 100, the events as (block, order, side, price, what, class), and the
/// book after block 102, each book as (bids, asks).
fn toy(
    start: [Vec<CheckpointOrder>; 2],
    events: &[(u64, u64, Side, i64, EventKind, Class)],
    end: [Vec<CheckpointOrder>; 2],
) -> Loaded {
    let events = (0_u64..)
        .zip(events)
        .map(|(seq, &(height, oid, side, px, kind, class))| Event {
            ts_ns: 1_700_000_000_000_000_000 + (height - 100) * 500_000_000,
            block: Some(height),
            seq,
            oid,
            side,
            px: Px(px),
            kind,
            class,
        })
        .collect();
    let book = |height, [bids, asks]: [Vec<CheckpointOrder>; 2]| Checkpoint { height, bids, asks };
    Loaded::Node {
        data: NodeData {
            coin: "TOY".into(),
            scale: TOY,
            blocks: Some((100, 102)),
            events,
            paid_taker_blocks: Vec::new(),
            paid_takers: Vec::new(),
            report: NodeReport::default(),
        },
        checkpoints: vec![book(99, start), book(102, end)],
    }
}

fn add(sz: u64) -> EventKind {
    EventKind::Add {
        sz: Sz(sz),
        insert_before: None,
    }
}

fn fill(before: u64, after: u64) -> EventKind {
    EventKind::Fill {
        before: Sz(before),
        after: Sz(after),
    }
}

fn block_events(t: &FillTest, block: usize) -> String {
    let line: Value = serde_json::from_str(t.market.lines().nth(block + 1).unwrap()).unwrap();
    line["events"].to_string()
}

/// Orders 1 and 2 rest at 99.9, order 1 in front. A taker sells 0.05. The
/// matching skips order 1 (it is the taker's own, say) and cancels it, and
/// order 2 trades. The node writes the cancel after the trade. The orders
/// that can be asked rest far away.
#[test]
fn a_trade_past_an_order_the_matching_skipped_makes_a_test() {
    use Side::{Ask, Bid};
    let skipped = EventKind::Remove {
        reason: RemoveReason::SystemCancel(12),
    };
    let filled = EventKind::Remove {
        reason: RemoveReason::Fill,
    };
    let loaded = toy(
        [
            vec![resting(1, Bid, 999, 5), resting(2, Bid, 999, 5)],
            vec![resting(3, Ask, 1001, 5)],
        ],
        &[
            (100, 10, Bid, 990, add(3), Class::Maker),
            (101, 2, Bid, 999, fill(5, 0), Class::Taker),
            (101, 2, Bid, 999, filled, Class::Taker),
            (101, 1, Bid, 999, skipped, Class::Taker),
            (102, 11, Ask, 1010, add(1), Class::Maker),
        ],
        [
            vec![resting(10, Bid, 990, 3)],
            vec![resting(3, Ask, 1001, 5), resting(11, Ask, 1010, 1)],
        ],
    );
    let verified = loaded.verify(ReplayConfig::default()).unwrap();
    let t = make(verified, TOY, Options::default()).unwrap();
    // The cancel is written where it ran: before the trade.
    assert_eq!(
        block_events(&t, 1),
        r#"[["cancel",1,"skipped"],["take","bid","99.9","0.05"]]"#
    );
    for first in [false, true] {
        let reply = simulate(&t.market, &t.orders, first).unwrap();
        assert!(!reply.contains("[["), "{reply}");
    }
}

/// The listed order rests behind order 1 at 99.9. A taker sells 0.03, the
/// matching skips order 1 and cancels it, and the listed order trades.
#[test]
fn a_listed_order_behind_a_skipped_one_gets_the_trade() {
    use Side::{Ask, Bid};
    let skipped = EventKind::Remove {
        reason: RemoveReason::SystemCancel(12),
    };
    let loaded = toy(
        [
            vec![resting(1, Bid, 999, 5)],
            vec![resting(3, Ask, 1001, 5)],
        ],
        &[
            (100, 20, Bid, 999, add(5), Class::Maker),
            (101, 20, Bid, 999, fill(5, 2), Class::Taker),
            (101, 1, Bid, 999, skipped, Class::Taker),
            (102, 11, Ask, 1010, add(1), Class::Maker),
        ],
        [
            vec![resting(20, Bid, 999, 2)],
            vec![resting(3, Ask, 1001, 5), resting(11, Ask, 1010, 1)],
        ],
    );
    let verified = loaded.verify(ReplayConfig::default()).unwrap();
    let t = make(verified, TOY, Options::default()).unwrap();
    assert_eq!(
        block_events(&t, 1),
        r#"[["cancel",1,"skipped"],["take","bid","99.9","0.03"]]"#
    );
    let answers: Value = serde_json::from_str(&t.answers).unwrap();
    assert_eq!(
        answers["answers"][0]["fills"].to_string(),
        r#"[[1,"0.03"]]"#
    );
    let fills = r#"{"fills":[[1,"0.03"]],"id":1}"#;
    assert_eq!(
        solve(&t.market, &t.orders).unwrap().lines().next(),
        Some(fills)
    );
    for first in [false, true] {
        let reply = simulate(&t.market, &t.orders, first).unwrap();
        assert_eq!(reply.lines().next(), Some(fills), "first in block: {first}");
    }
    let python = python_queue(&t.market, &t.orders);
    assert!(python.status.success(), "{python:?}");
    assert_eq!(
        replies(&python.stdout)[0]["fills"].to_string(),
        r#"[[1,"0.03"]]"#
    );
}

/// A recording without order statuses. Post-only order 20 rests in front of
/// order 21 at 99.9. A scheduled trade (a TWAP slice) fills order 21: the
/// matching skipped order 20 and canceled it. Asked about, order 20 would
/// still rest when the slice runs, ahead of every cancel of its block, and
/// nothing in the texts could say it was skipped. It is left out.
#[test]
fn an_order_the_matching_skipped_is_not_asked_about() {
    use Side::{Ask, Bid};
    let unknown = EventKind::Remove {
        reason: RemoveReason::Unknown,
    };
    let loaded = toy(
        [
            vec![resting(5, Bid, 980, 1)],
            vec![resting(3, Ask, 1001, 5)],
        ],
        &[
            (100, 20, Bid, 999, add(5), Class::Maker),
            (100, 30, Bid, 990, add(3), Class::Maker),
            (100, 21, Bid, 999, add(5), Class::Taker),
            (101, 21, Bid, 999, fill(5, 2), Class::Lead),
            (101, 20, Bid, 999, unknown, Class::Cancel),
            (102, 11, Ask, 1010, add(1), Class::Maker),
        ],
        [
            vec![
                resting(21, Bid, 999, 2),
                resting(30, Bid, 990, 3),
                resting(5, Bid, 980, 1),
            ],
            vec![resting(3, Ask, 1001, 5), resting(11, Ask, 1010, 1)],
        ],
    );
    let opts = Options {
        unknown_is_cancel: true,
        ..Options::default()
    };
    let verified = loaded.verify(ReplayConfig::default()).unwrap();
    let t = make(verified, TOY, opts).unwrap();
    let answers: Value = serde_json::from_str(&t.answers).unwrap();
    assert_eq!(answers["left_out_canceled_after_trade"], 1);
    assert_eq!(answers["answers"].as_array().unwrap().len(), 2);
    assert_eq!(
        block_events(&t, 1),
        r#"[["cancel",20,"skipped"],["take","bid","99.9","0.03","scheduled"]]"#
    );
}

/// Post-only order 20 rests in front of order 21 at 99.9. Its scheduled
/// cancel runs at the head of a block, and then a TWAP slice fills order
/// 21. The texts have every scheduled trade run ahead of the cancels of
/// its block, so asked about, order 20 would take the slice. It is left
/// out.
#[test]
fn an_order_canceled_ahead_of_a_scheduled_trade_is_not_asked_about() {
    use Side::{Ask, Bid};
    let scheduled_cancel = EventKind::Remove {
        reason: RemoveReason::Cancel,
    };
    let loaded = toy(
        [
            vec![resting(5, Bid, 980, 1)],
            vec![resting(3, Ask, 1001, 5)],
        ],
        &[
            (100, 20, Bid, 999, add(5), Class::Maker),
            (100, 30, Bid, 990, add(3), Class::Maker),
            (100, 21, Bid, 999, add(5), Class::Taker),
            (101, 20, Bid, 999, scheduled_cancel, Class::Lead),
            (101, 21, Bid, 999, fill(5, 2), Class::Lead),
            (102, 11, Ask, 1010, add(1), Class::Maker),
        ],
        [
            vec![
                resting(21, Bid, 999, 2),
                resting(30, Bid, 990, 3),
                resting(5, Bid, 980, 1),
            ],
            vec![resting(3, Ask, 1001, 5), resting(11, Ask, 1010, 1)],
        ],
    );
    let verified = loaded.verify(ReplayConfig::default()).unwrap();
    let t = make(verified, TOY, Options::default()).unwrap();
    let answers: Value = serde_json::from_str(&t.answers).unwrap();
    assert_eq!(answers["left_out_canceled_after_trade"], 1);
    assert_eq!(answers["answers"].as_array().unwrap().len(), 2);
    assert_eq!(
        block_events(&t, 1),
        r#"[["cancel",20],["take","bid","99.9","0.03","scheduled"]]"#
    );
    for first in [false, true] {
        let reply = simulate(&t.market, &t.orders, first).unwrap();
        assert!(!reply.contains("[["), "{reply}");
    }
}
