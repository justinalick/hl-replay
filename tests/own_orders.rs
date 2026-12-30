//! M29: replay one trader's own orders from the public node fixture.
//!
//! "The user" is pseudonym 0x...0f of the pseudonymized SOL fixture
//! (tests/fixtures/node/README.md): 702 adds, none with a priority fee.
//! The real fills come from the fixture itself.

use hyperghost::own::{self, OwnConfig, Sent, reason};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeFiles, Source, Window};
use rustc_hash::FxHashMap;

const NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const USER: &str = "0x000000000000000000000000000000000000000f";

fn files() -> NodeFiles {
    NodeFiles {
        diffs: vec![
            format!("{NODE}/sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz").into(),
        ],
        fills: vec![format!("{NODE}/sol_1260150001_1260160000_node_fills.jsonl.gz").into()],
        statuses: vec![],
        checkpoints: vec![
            format!("{NODE}/sol_1260150000_l4_checkpoint.json.gz").into(),
            format!("{NODE}/sol_1260160000_l4_checkpoint.json.gz").into(),
        ],
        heights: None,
    }
}

fn user_oids() -> rustc_hash::FxHashSet<u64> {
    let r = hyperghost::node::open(&files().diffs[0]).unwrap();
    own::oids_of_users(
        r,
        "SOL",
        &[USER.to_uppercase().replace("0X", "0x")],
        None,
        None,
    )
    .unwrap()
}

#[test]
fn a_traders_own_orders_replay_and_k1_is_the_real_timing() {
    let sol = Market::perp("SOL", 2);
    let loaded = files().load(&sol, Window::default()).unwrap();
    let oids = user_oids();
    // 702 adds, and 2 orders already resting at the seed that the user canceled.
    assert_eq!(oids.len(), 704);
    let w = loaded.verify(ReplayConfig::default()).unwrap();
    let rep = own::own_orders(
        w,
        sol.scale,
        &oids,
        &FxHashMap::default(),
        None,
        None,
        OwnConfig::default(),
    )
    .unwrap();
    eprintln!("{}", rep.to_text());
    assert_eq!(rep.given, 704);
    assert_eq!(rep.excluded.get(reason::RESTING_AT_START), Some(&2));
    let excluded: usize = rep.excluded.values().sum();
    assert_eq!(
        rep.compared + excluded,
        rep.given,
        "every order is compared or has a reason"
    );
    assert!(
        rep.compared > 100,
        "most of the user's orders are comparable"
    );
    assert_eq!(rep.by_k.len(), 6);
    assert!(rep.by_k.iter().all(|s| s.orders == rep.compared));
    // Real fills come from the data: the user traded as a maker here.
    assert!(rep.by_k[0].real_filled > 0.0);
    // Without send times, k = 1 is the real timing; every twin lands k - 1
    // blocks after its order.
    for o in &rep.orders {
        for t in &o.twins {
            assert_eq!(t.live_block, o.add_block + t.k - 1);
        }
        assert!(o.lag_blocks.is_none());
    }
    assert!(rep.best_k.is_some());
    // The text summary carries no oid or address.
    let text = rep.to_text();
    assert!(!text.contains("0x"));
    assert!(
        rep.orders
            .iter()
            .take(50)
            .all(|o| !text.contains(&o.oid.to_string()))
    );
}

#[test]
#[allow(clippy::float_cmp)] // Exact fixture parity is the assertion here.
fn send_times_measure_the_lag_and_fit_k() {
    let sol = Market::perp("SOL", 2);
    let loaded = files().load(&sol, Window::default()).unwrap();
    let oids = user_oids();
    // First pass for the add blocks and times.
    let w = loaded.verify(ReplayConfig::default()).unwrap();
    let base = own::own_orders(
        w,
        sol.scale,
        &oids,
        &FxHashMap::default(),
        None,
        None,
        OwnConfig { max_k: 1 },
    )
    .unwrap();
    // Synthetic send times: each order "sent" just after the block two
    // replay blocks before its add, so its lag is exactly 2.
    let events = loaded.events();
    let mut block_ts = Vec::new();
    let (mut at, mut idx) = (0, 0);
    while let Some(b) = hyperghost::replay::next_block(events, at, idx) {
        block_ts.push(events[b.start].ts_ns);
        at = b.end;
        idx += 1;
    }
    let mut sent = FxHashMap::default();
    for o in &base.orders {
        if o.add_block >= 2 {
            let sb = usize::try_from(o.add_block - 2).unwrap();
            sent.insert(
                o.oid,
                Sent {
                    place_ns: block_ts[sb] + 1,
                    cancel_ns: None,
                },
            );
        }
    }
    let w = loaded.verify(ReplayConfig::default()).unwrap();
    let rep =
        own::own_orders(w, sol.scale, &oids, &sent, None, None, OwnConfig::default()).unwrap();
    eprintln!("{}", rep.to_text());
    assert!(rep.send_times);
    assert_eq!(rep.lag_blocks.keys().copied().collect::<Vec<_>>(), vec![2]);
    // At k = 2 every twin lands in its order's own block: the same twins
    // as k = 1 without send times.
    let k2 = &rep.by_k[1];
    let base1 = &base.by_k[0];
    for o in &rep.orders {
        assert_eq!(o.twins[1].live_block, o.add_block);
    }
    assert_eq!(k2.orders + 1, base1.orders);
    // The order added in the first two blocks has no send time.
    assert_eq!(rep.excluded.get(reason::NO_SEND_TIME), Some(&1));
    assert_eq!(rep.excluded.get(reason::BAD_SEND_TIME), None);
    // No chain clock was passed: the report says what the lag was counted
    // by and that it reads short.
    assert_eq!(rep.lag_basis, Some(own::lag_basis::COIN_BLOCKS));
    assert_eq!(rep.warnings.len(), 1, "{:?}", rep.warnings);
    // The fit finds the real latency, possibly tied with k = 1: one block
    // earlier changes nothing for these orders.
    assert!(rep.tied_k.contains(&2), "{:?}", rep.tied_k);
    assert_eq!(rep.by_k[1].twin_filled, base1.twin_filled);
}

#[test]
fn the_cli_reports_without_oids_or_addresses_unless_asked() {
    let dir = std::env::temp_dir().join(format!("hyperghost-own-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let users = dir.join("me.txt");
    std::fs::write(&users, format!("# mine\n{USER}\n")).unwrap();
    let f = files();
    let run = |extra: &[&str]| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_hyperghost"));
        c.arg("own-orders").args(["--coin", "SOL", "--max-k", "2"]);
        c.arg("--users-file").arg(&users);
        c.arg("--diffs")
            .arg(&f.diffs[0])
            .arg("--fills")
            .arg(&f.fills[0]);
        for ck in &f.checkpoints {
            c.arg("--checkpoint").arg(ck);
        }
        c.args(extra);
        let out = c.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let text = run(&[]);
    assert!(text.contains("compared: 702"), "{text}");
    assert!(!text.contains("0x"));
    let v: serde_json::Value = serde_json::from_str(&run(&["--json"])).unwrap();
    assert_eq!(v["compared"], 702);
    assert_eq!(v["by_k"].as_array().unwrap().len(), 2);
    assert!(
        v.get("orders").is_none(),
        "per-order rows only with --per-order"
    );
    let v: serde_json::Value = serde_json::from_str(&run(&["--json", "--per-order"])).unwrap();
    assert_eq!(v["orders"].as_array().unwrap().len(), 702);
    let _ = std::fs::remove_dir_all(&dir);
}
