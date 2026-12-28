//! Isolated allocator regression for a warmed block encoder and decoder.
#![cfg(all(unix, feature = "server"))]

use hyperghost::native::{Frame, Reader};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[test]
fn warmed_codec_reuses_its_buffers() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let mut f = Frame {
        revision: 1,
        coin: "SOL".into(),
        bids: (1..=20).rev().map(|p| (p, 15, 1)).collect(),
        asks: (21..=40).map(|p| (p, 12, 2)).collect(),
        fills: vec![(1, true, 21, 10)],
        ..Frame::default()
    };
    let mut buf = vec![];
    let mut stream = vec![];
    for h in 1..=101 {
        f.height = h;
        f.encode(&mut buf).unwrap();
        stream.extend(&buf);
    }
    let mut r = Reader::new(stream.as_slice());
    r.read().unwrap();
    let mut inline = hyperghost::native::InlineReader::default();
    f.height = 1;
    f.encode(&mut buf).unwrap();
    inline.read(&buf).unwrap();
    let count = || dhat::HeapStats::get().total_blocks;
    let before = count();
    for h in 2..=101 {
        f.height = h;
        f.encode(std::hint::black_box(&mut buf)).unwrap();
        assert_eq!(inline.read(&buf).unwrap(), &f);
        assert_eq!(r.read().unwrap(), &f);
    }
    assert_eq!(count(), before);
    let mut buffered = Reader::buffered(stream.as_slice());
    buffered.read().unwrap();
    let before = count();
    for h in 2..=101 {
        f.height = h;
        assert_eq!(buffered.read().unwrap(), &f);
    }
    assert_eq!(count(), before);
    let before = count();
    for _ in 0..100 {
        let text = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<Frame>(&text).unwrap(), f);
    }
    eprintln!(
        "100 JSON codec round trips: {} allocations",
        count() - before
    );
}
