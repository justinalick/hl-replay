//! hftbacktest export on the committed fixture: the `.npy` round-trips and
//! replaying it as an L3 feed rebuilds the same book.

use hyperghost::EventKind;
use hyperghost::hftbacktest::{self, flags};
use rustc_hash::FxHashMap;

#[allow(missing_docs, dead_code)]
mod common;

#[test]
fn npy_round_trips_and_rebuilds_the_book() {
    let f = common::load();
    let (scale, j) = (f.scale, f.reconciled());
    let start = j.seeded_book().unwrap();
    let events = hftbacktest::convert(&start, &j.events, scale, 0);

    let mut bytes = Vec::new();
    hftbacktest::write_npy(&mut bytes, &events).unwrap();
    let header_end = 10 + usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    assert_eq!(header_end % 64, 0, "hftbacktest requires 64-byte alignment");
    assert_eq!(bytes.len(), header_end + 64 * events.len());
    let back = hftbacktest::read_npy(&bytes).unwrap();
    assert_eq!(back, events);

    // Replay the feed as an L3 consumer would.
    let mut book: FxHashMap<u64, (u64, f64, f64)> = FxHashMap::default();
    let (mut traded, mut last_ts) = (0f64, i64::MIN);
    for (i, e) in back.iter().enumerate() {
        assert_eq!(
            e.ev & (flags::EXCH_EVENT | flags::LOCAL_EVENT),
            flags::EXCH_EVENT | flags::LOCAL_EVENT
        );
        let side = e.ev & (flags::BUY_EVENT | flags::SELL_EVENT);
        assert!(side == flags::BUY_EVENT || side == flags::SELL_EVENT);
        assert!(e.exch_ts >= last_ts, "event {i}: time went back");
        last_ts = e.exch_ts;
        match e.ev & 0xff {
            flags::ADD_ORDER_EVENT => {
                assert!(
                    book.insert(e.order_id, (side, e.px, e.qty)).is_none(),
                    "event {i}: duplicate add"
                );
            }
            flags::MODIFY_ORDER_EVENT => {
                let o = book
                    .get_mut(&e.order_id)
                    .expect("modify of a resting order");
                assert_eq!((o.0, o.1), (side, e.px));
                assert!(e.qty < o.2, "event {i}: modify must shrink");
                o.2 = e.qty;
            }
            flags::CANCEL_ORDER_EVENT => {
                assert!(
                    book.remove(&e.order_id).is_some(),
                    "event {i}: cancel of unknown order"
                );
            }
            flags::FILL_EVENT => {
                let o = book[&e.order_id];
                assert!(
                    e.qty > 0.0 && e.qty <= o.2 + 1e-12,
                    "event {i}: fill exceeds order"
                );
                traded += e.qty;
            }
            c => panic!("event {i}: unexpected code {c}"),
        }
    }

    // Same resting orders as the replay's final book.
    let mut end = start;
    for e in &j.events {
        end.apply(e).unwrap();
    }
    let snap = end.snapshot();
    let mut want: FxHashMap<u64, (u64, f64, f64)> = FxHashMap::default();
    for (side, levels) in [
        (flags::BUY_EVENT, &snap.bids),
        (flags::SELL_EVENT, &snap.asks),
    ] {
        for (px, orders) in levels {
            for &(oid, sz) in orders {
                #[allow(clippy::cast_precision_loss)]
                want.insert(oid, (side, px.0 as f64 / 10.0, sz.0 as f64 / 1e5));
            }
        }
    }
    // Orders left at size 0 by a fill were deleted in the feed.
    want.retain(|_, o| o.2 > 0.0);
    assert_eq!(book.len(), want.len());
    for (oid, o) in &want {
        assert_eq!(book.get(oid), Some(o), "oid {oid}");
    }

    let lots: u64 = j
        .events
        .iter()
        .map(|e| match e.kind {
            EventKind::Fill { before, after } => before.0 - after.0,
            _ => 0,
        })
        .sum();
    #[allow(clippy::cast_precision_loss)]
    let want_traded = lots as f64 / 1e5;
    assert!(
        (traded - want_traded).abs() < 1e-6,
        "{traded} vs {want_traded}"
    );
    println!(
        "{} hftbacktest events, {} bytes, {want_traded} BTC traded",
        back.len(),
        bytes.len()
    );
}

/// Node data: the export is made from a verified replay, and it counts the
/// adds placed in front of a resting order (`insertBefore`) that the L3
/// feed can only append.
#[test]
fn node_export_counts_insert_before_placements() {
    use hyperghost::Scale;
    use hyperghost::node::{self, NodeReader};
    use hyperghost::replay::ReplayConfig;

    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
    let scale = Scale::perp(2);
    let ck = |h: u64| {
        node::read_checkpoint_file(
            format!("{DIR}/sol_{h}_l4_checkpoint.json.gz"),
            "SOL",
            scale,
            Some(h),
        )
        .unwrap()
    };
    let base = format!("{DIR}/sol_1260150001_1260160000");
    let data = NodeReader::new("SOL", scale)
        .read_files(
            format!("{base}_node_raw_book_diffs.jsonl.gz"),
            format!("{base}_node_fills.jsonl.gz"),
        )
        .unwrap();
    let cks = [ck(1_260_150_000), ck(1_260_160_000)];
    let (verified, _) = node::verified_replay(&data, &cks, ReplayConfig::default()).unwrap();
    let (events, report) = hftbacktest::export(verified, scale, 0).unwrap();
    println!("{report:?}");
    assert_eq!(report.records, events.len());
    assert_eq!(report.seeded_orders, 11_891);
    assert_eq!(report.events, 264_238);
    assert_eq!(report.insert_before_adds, data.report.insert_before);
    assert_eq!(report.insert_before_adds, 16_451);
    assert_eq!(report.orders_jumped, 55_385);
}
