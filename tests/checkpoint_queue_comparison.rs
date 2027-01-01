//! Compare the normal verification result with the full snapshot oracle.
use hyperghost::node::{Checkpoint, NodeReader, read_checkpoint, verified_replay};
use hyperghost::replay::ReplayConfig;
use hyperghost::{Px, Scale, Sz};

#[test]
fn every_queue_mismatch_keeps_the_first_difference_diagnostic() {
    let raw = br#"[["SOL",[[{"oid":1,"side":"B","limitPx":"10","sz":"1"},{"oid":2,"side":"B","limitPx":"10","sz":"2"},{"oid":3,"side":"B","limitPx":"9","sz":"3"}],[{"oid":4,"side":"A","limitPx":"11","sz":"4"}]]]]"#;
    let scale = Scale::perp(2);
    let seed = read_checkpoint(&raw[..], "SOL", scale, Some(100)).unwrap();
    let row = br#"{"block_number":101,"block_time":"2026-12-16T00:00:00","events":[]}"#;
    let data = NodeReader::new("SOL", scale)
        .read(&row[..], &row[..])
        .unwrap();
    let check = |mut c: Checkpoint| {
        c.height = 101;
        let diff = seed.snapshot().diff(&c.snapshot());
        let result = verified_replay(&data, &[seed.clone(), c], ReplayConfig::default());
        match (result, diff) {
            (Ok(_), None) => {}
            (Err(e), Some(expected)) => assert!(e.detail.ends_with(&expected), "{e:?}"),
            _ => panic!("reconciliation differed from the full snapshot"),
        }
    };
    check(seed.clone());
    for i in 0..seed.bids.len() {
        let mut c = seed.clone();
        c.bids[i].px = Px(1);
        check(c);
        let mut c = seed.clone();
        c.bids[i].sz = Sz(0);
        check(c);
        let mut c = seed.clone();
        c.bids.remove(i);
        check(c);
    }
    let mut c = seed.clone();
    c.bids.swap(0, 1);
    check(c);
    let mut c = seed.clone();
    c.asks.clear();
    check(c);
}
