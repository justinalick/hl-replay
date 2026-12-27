//! Property test: the book against a naive reference model.
//!
//! The model keeps every live order in one `Vec` in arrival order; a level's
//! queue is that `Vec` filtered by side and price. Random adds, fills and
//! removes must leave the book's L4 snapshot equal to the model's (the
//! synthetic-snapshot form of reconciliation level 3, DESIGN.md D1).

use hyperghost::book::{Book, Snapshot};
use hyperghost::{Px, Side, Sz};
use proptest::prelude::*;

#[derive(Clone, Debug)]
enum Op {
    Add { side: bool, px: i64, sz: u64 },
    Fill { pick: usize, frac: u64 },
    Remove { pick: usize },
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (any::<bool>(), 95i64..105, 1u64..1000).prop_map(|(side, px, sz)| Op::Add { side, px, sz }),
        1 => (any::<usize>(), 0u64..100).prop_map(|(pick, frac)| Op::Fill { pick, frac }),
        2 => any::<usize>().prop_map(|pick| Op::Remove { pick }),
    ]
}

fn model_snapshot(orders: &[(u64, Side, Px, Sz)]) -> Snapshot {
    let mut snap = Snapshot::default();
    let mut pxs: Vec<(Side, Px)> = orders.iter().map(|o| (o.1, o.2)).collect();
    pxs.sort_by_key(|&(s, p)| (s == Side::Ask, if s == Side::Bid { -p.0 } else { p.0 }));
    pxs.dedup();
    for (side, px) in pxs {
        let q: Vec<(u64, Sz)> = orders
            .iter()
            .filter(|o| o.1 == side && o.2 == px)
            .map(|o| (o.0, o.3))
            .collect();
        match side {
            Side::Bid => snap.bids.push((px, q)),
            Side::Ask => snap.asks.push((px, q)),
        }
    }
    snap
}

proptest! {
    #[test]
    fn book_matches_reference_model(ops in prop::collection::vec(op(), 1..400)) {
        let mut book = Book::default();
        let mut model: Vec<(u64, Side, Px, Sz)> = Vec::new();
        let mut next_oid = 1;
        for op in ops {
            match op {
                Op::Add { side, px, sz } => {
                    let side = if side { Side::Bid } else { Side::Ask };
                    book.add(next_oid, side, Px(px), Sz(sz), None).unwrap();
                    model.push((next_oid, side, Px(px), Sz(sz)));
                    next_oid += 1;
                }
                Op::Fill { pick, frac } if !model.is_empty() => {
                    let i = pick % model.len();
                    let before = model[i].3;
                    let after = Sz(before.0 * frac / 100);
                    book.fill(model[i].0, before, after).unwrap();
                    model[i].3 = after;
                }
                Op::Remove { pick } if !model.is_empty() => {
                    let o = model.remove(pick % model.len());
                    prop_assert_eq!(book.remove(o.0).unwrap(), o.3);
                }
                _ => {}
            }
            prop_assert_eq!(book.check_structure(), Ok(()));
        }
        let expected = model_snapshot(&model);
        let got = book.snapshot();
        prop_assert!(got.diff(&expected).is_none(), "{}", got.diff(&expected).unwrap());
        for o in &model {
            let ahead: u64 = model.iter().take_while(|x| x.0 != o.0).filter(|x| x.1 == o.1 && x.2 == o.2).map(|x| x.3 .0).sum();
            prop_assert_eq!(book.queue_ahead(o.0), Some(Sz(ahead)));
        }
    }
}
