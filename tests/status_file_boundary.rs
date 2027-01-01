//! Chunked status input must obey the same continuity rules as one file.
use hyperghost::Scale;
use hyperghost::node::NodeReader;

fn rows(heights: &[u64]) -> String {
    heights
        .iter()
        .map(|b| {
            format!(r#"{{"block_number":{b},"block_time":"2026-12-16T00:00:00","events":[]}}"#)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn split_status_input_retains_coverage_and_order() {
    let reader = NodeReader::new("SOL", Scale::perp(2)).blocks(Some(5), Some(7));
    let diff = rows(&[5, 6, 7]);
    let load = |a: &[u64], b: &[u64]| {
        reader
            .clone()
            .statuses(rows(a).as_bytes())?
            .statuses(&b"\n"[..])?
            .statuses(rows(b).as_bytes())?
            .read(diff.as_bytes(), diff.as_bytes())
    };
    let full = load(&[5, 6, 7], &[]).unwrap();
    for split in 0..=3 {
        let (a, b) = [5, 6, 7].split_at(split);
        assert_eq!(load(a, b).unwrap().report, full.report);
    }
    for (a, b) in [
        (&[5][..], &[7][..]),
        (&[5, 6], &[6, 7]),
        (&[6, 7], &[5]),
        (&[5, 8], &[6, 7]),
        (&[8], &[5, 6, 7]),
    ] {
        assert!(load(a, b).is_err(), "{a:?} then {b:?}");
    }
}
