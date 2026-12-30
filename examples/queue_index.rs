//! Compare repeated queue queries on one immutable level.
use hyperghost::{Book, Px, Side, Sz};
use std::{hint::black_box, time::Instant};
fn main() {
    for depth in [32u64, 512, 4096] {
        let mut b = Book::default();
        for oid in 1..=depth {
            b.add(oid, Side::Bid, Px(5), Sz(1), None).unwrap();
        }
        for indexed in [false, true] {
            let start = Instant::now();
            let mut sum = 0;
            for _ in 0..50 {
                let mut index = b.queue_index();
                for oid in 1..=depth {
                    let id = black_box(oid);
                    sum += if indexed {
                        index.ahead(id)
                    } else {
                        b.queue_ahead(id)
                    }
                    .unwrap()
                    .0;
                }
            }
            assert_eq!(sum, 25 * depth * (depth - 1));
            println!(
                "depth={depth} indexed={indexed} elapsed={:?}",
                start.elapsed()
            );
        }
    }
}
