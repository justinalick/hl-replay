// Shared loading for the benches. Every bench first verifies the replay
// passes reconciliation (ROADMAP rule 6: no numbers from an unverified
// replay).
//
// The input is the committed fixture, or the extract in the directory named
// by the `HYPERGHOST_DATA` environment variable: the three files that
// `scripts/extract_oxford_fixture.py` writes.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hyperghost::Scale;
use hyperghost::oxford::{self, Joined, StatusRecord, Trade, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;

pub struct Fixture {
    /// The directory the data came from.
    pub dir: PathBuf,
    pub diffs_text: Vec<u8>,
    pub status_bytes: Vec<u8>,
    pub trades_text: Vec<u8>,
    pub statuses: Vec<StatusRecord>,
    pub trades: Vec<Trade>,
    pub joined: Joined,
    pub scale: Scale,
    /// Wall time of each step from the compressed files to verified events,
    /// measured once while loading.
    pub ingest: Vec<(&'static str, Duration)>,
    /// Peak resident memory once the events are verified, in bytes. Linux
    /// only.
    pub peak_rss: Option<u64>,
}

/// The one file in `dir` whose name ends with `suffix`.
fn find(dir: &Path, suffix: &str) -> PathBuf {
    let mut hits: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.to_str().is_some_and(|name| name.ends_with(suffix)))
        .collect();
    assert_eq!(hits.len(), 1, "{}: want one *{suffix}", dir.display());
    hits.remove(0)
}

/// The process's peak resident memory, from `/proc/self/status`.
fn peak_rss() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

pub fn load() -> Fixture {
    let dir = std::env::var_os("HYPERGHOST_DATA").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oxford"),
        PathBuf::from,
    );
    let scale = Scale::for_coin("BTC").unwrap();
    let mut ingest = Vec::new();
    let mut t = Instant::now();
    let mut lap = |step| {
        ingest.push((step, t.elapsed()));
        t = Instant::now();
    };

    let diffs_text = oxford::read_gz(&find(&dir, "_book_diffs.jsonl.gz")).unwrap();
    let status_bytes = oxford::read_gz(&find(&dir, "_order_statuses.bin.gz")).unwrap();
    let trades_text = oxford::read_gz(&find(&dir, "_trades.jsonl.gz")).unwrap();
    lap("decompress the three files");
    let statuses = oxford::parse_statuses(&status_bytes).unwrap();
    lap("parse order statuses");
    let trades = oxford::parse_trades(&trades_text, "BTC", scale).unwrap();
    lap("parse trades");
    let diffs = parse_diffs(&diffs_text, "BTC", scale).unwrap();
    lap("parse book diffs");
    let joined = oxford::join(&diffs, &statuses, &trades, scale);
    lap("join the three streams");
    replay_oxford(&joined, &statuses, scale)
        .unwrap_or_else(|v| panic!("refusing to benchmark: {v}"));
    lap("reconcile");

    Fixture {
        dir,
        diffs_text,
        status_bytes,
        trades_text,
        statuses,
        trades,
        joined,
        scale,
        ingest,
        peak_rss: peak_rss(),
    }
}
