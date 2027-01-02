//! Status coverage must agree for interval and whole-archive replay.
use hyperghost::extract::{Archive, Input, MANIFEST, Options, extract};
use hyperghost::source::{Source, Window};
use std::fs;

#[test]
fn archive_cannot_silently_drop_status_intervals() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let books = dir.join("books");
    fs::write(&books, r#"[["SOL",[[],[]]]]"#).unwrap();
    let blocks = dir.join("blocks");
    fs::write(&blocks, concat!(
        r#"{"block_number":1,"local_time":"2026-01-01T00:00:02","block_time":"2026-01-01T00:00:01","events":[]}"#, "\n",
        r#"{"block_number":2,"local_time":"2026-01-01T00:00:03","block_time":"2026-01-01T00:00:02","events":[]}"#, "\n"
    )).unwrap();
    let mut input = Input {
        checkpoints: (0..=2).map(|h| (h, books.clone())).collect(),
        diffs: vec![blocks.clone()],
        fills: vec![blocks.clone()],
        statuses: vec![],
    };
    let options = Options {
        coins: vec!["SOL".into()],
        sz_decimals: [("SOL".into(), 2)].into(),
        ..Options::default()
    };
    for include in [false, true] {
        let out = dir.join(include.to_string());
        if include {
            input.statuses.push(blocks.clone());
        }
        let m = extract(&input, &options, &out).unwrap();
        let archive = Archive::open(&out).unwrap();
        assert_eq!(archive.verify(None).unwrap()[0].checkpoints_matched, 2);
        let market = archive.market("SOL").unwrap();
        archive.load(&market, Window::default()).unwrap();
        if !include {
            continue;
        }
        for omit in [1, 2, 3] {
            let mut broken = m.clone();
            for (i, s) in broken.segments.iter_mut().enumerate() {
                if omit & (1 << i) != 0 {
                    s.statuses = None;
                }
            }
            fs::write(out.join(MANIFEST), serde_json::to_vec(&broken).unwrap()).unwrap();
            if let Ok(a) = Archive::open(&out) {
                panic!(
                    "omission {omit} accepted, verify {:?}, whole load succeeded {}",
                    a.verify(None),
                    a.load(&market, Window::default()).is_ok()
                );
            }
        }
    }
}
