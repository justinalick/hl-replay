//! Exercise both routing paths with identical trades and noncontiguous IDs.
use super::*;

fn reader() -> Live {
    let dir = tempfile::tempdir().unwrap();
    for name in ["raw_book_diffs", "fills"] {
        std::fs::create_dir_all(dir.path().join(format!("node_{name}_by_block/hourly"))).unwrap();
    }
    let mut cfg = LiveConfig::new(
        dir.path(),
        dir.path().join("checkpoints"),
        &[("SOL", Scale::perp(2)), ("XYZ", Scale::perp(2))],
    );
    cfg.watch = false;
    let mut live = Live::open(cfg).unwrap();
    live.health = Health::Serving { verified: 10 };
    live.head = Some(10);
    live
}

#[test]
fn history_is_queryable_but_never_in_the_active_set() {
    let mut l = reader();
    for i in 0..1024 {
        assert_eq!(
            l.place_order("SOL", Side::Bid, Px(40_000_000), Sz(2), Tif::Ioc, 1)
                .unwrap(),
            i
        );
    }
    let later = l.place("SOL", Side::Bid, Px(40_000_000), Sz(2), 3).unwrap();
    let other = l.place("XYZ", Side::Bid, Px(40_000_000), Sz(2), 1).unwrap();
    l.apply(0, 11, false).unwrap();
    assert_eq!(l.active, [vec![later], vec![other]]);
    assert!(l.by_price[0].is_empty());
    assert_eq!(
        l.virtual_order(other).unwrap().state,
        VirtualState::Pending { at: 11 }
    );
    l.apply(1, 11, false).unwrap();
    assert_eq!(l.virtual_order(other).unwrap().state, VirtualState::Resting);
    l.stop("gap".into(), 12, &mut vec![]);
    assert!(l.active.iter().all(Vec::is_empty));
    assert!(
        l.by_price
            .iter()
            .all(crate::price_index::PriceIndex::is_empty)
    );
    for id in [later, other] {
        assert!(matches!(
            l.virtual_order(id).unwrap().state,
            VirtualState::Dropped(_)
        ));
        assert_eq!(l.virtual_order(id).unwrap().remaining(), Sz(2));
    }
    for id in 0..1024 {
        assert_eq!(l.virtual_order(id).unwrap().state, VirtualState::Expired);
    }
}

#[test]
fn shared_flow_keeps_price_time_priority_across_index_and_linear_paths() {
    for extra in [0, LINEAR_ORDERS] {
        let mut l = reader();
        l.cfg.flow = Flow::Shared;
        for px in [40_000_000, 41_000_000, 41_000_000, 41_000_000] {
            l.place("SOL", Side::Bid, Px(px), Sz(2), 1).unwrap();
        }
        for _ in 0..extra {
            l.place("SOL", Side::Bid, Px(30_000_000), Sz(1), 1).unwrap();
        }
        l.apply(0, 11, false).unwrap();
        // Cross all four, first entirely filling one of the same-price
        // orders. Its removal may swap the last ID ahead of the second.
        for (height, sz) in [(12, 2), (13, 3)] {
            l.scratch = vec![Event {
                ts_ns: height,
                block: Some(height),
                seq: 0,
                oid: height,
                side: Side::Ask,
                px: Px(40_000_000),
                kind: EventKind::Add {
                    sz: Sz(sz),
                    insert_before: None,
                },
                class: Class::Taker,
            }];
            l.apply(0, height, false).unwrap();
        }
        assert_eq!(l.virtual_order(0).unwrap().remaining(), Sz(2));
        assert_eq!(l.virtual_order(1).unwrap().fills, [(12, Sz(2))]);
        assert_eq!(l.virtual_order(2).unwrap().fills, [(13, Sz(2))]);
        assert_eq!(l.virtual_order(3).unwrap().fills, [(13, Sz(1))]);
        assert_eq!(&l.active[0][..2], &[0, 3]);
        assert_eq!(l.active[0].len(), 2 + extra);
    }
}
