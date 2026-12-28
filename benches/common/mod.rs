// Shared loading for the benches. Every bench first verifies the replay
// passes reconciliation (ROADMAP rule 6: no numbers from an unverified
// replay).
//
// The input is the committed fixture, or the extract in the directory named
// by the `HYPERGHOST_DATA` environment variable: the three files that
// `scripts/extract_oxford_fixture.py` or a fetcher of `hyperghost.data`
// writes. `HYPERGHOST_COIN` names its coin when that is not BTC.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hyperghost::Scale;
use hyperghost::oxford::{self, Joined, StatusRecord, Trade};
use hyperghost::reconcile::replay_oxford;

pub struct Fixture {
    /// The directory the data came from.
    pub dir: PathBuf,
    /// The coin of the files: BTC, or `HYPERGHOST_COIN`.
    pub coin: String,
    pub statuses: Vec<StatusRecord>,
    pub trades: Vec<Trade>,
    pub joined: Joined,
    pub scale: Scale,
    /// Wall time of each step from the compressed files to verified events,
    /// measured once while loading, the way the library loads a window:
    /// the three files read and parsed side by side.
    pub ingest: Vec<(&'static str, Duration)>,
    /// Blocks reconciled, and after how many of them the structure of the
    /// whole book was checked (`HYPERGHOST_FULL_BOOK_CHECK` decides).
    pub blocks: usize,
    pub whole_book_checks: usize,
    /// Peak resident memory once the events are verified, in bytes. Linux
    /// only.
    pub peak_rss: Option<u64>,
}

/// The unpacked bytes of the three files, for timing one parser at a time.
pub struct Texts {
    pub diffs: Vec<u8>,
    pub statuses: Vec<u8>,
    pub trades: Vec<u8>,
}

impl Fixture {
    /// The three files unpacked, read again.
    pub fn texts(&self) -> Texts {
        Texts {
            diffs: oxford::read_gz(&find(&self.dir, "_book_diffs.jsonl.gz")).unwrap(),
            statuses: oxford::read_gz(&find(&self.dir, "_order_statuses.bin.gz")).unwrap(),
            trades: oxford::read_gz(&find(&self.dir, "_trades.jsonl.gz")).unwrap(),
        }
    }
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
    let coin = std::env::var("HYPERGHOST_COIN").unwrap_or_else(|_| "BTC".to_owned());
    let scale = Scale::for_coin(&coin)
        .unwrap_or_else(|| panic!("HYPERGHOST_COIN={coin}: no decimals known for it"));
    let mut ingest = Vec::new();
    let mut t = Instant::now();
    let mut lap = |step| {
        ingest.push((step, t.elapsed()));
        t = Instant::now();
    };

    let oxford::Parsed {
        diffs,
        statuses,
        trades,
    } = oxford::read_window(
        &[&find(&dir, "_book_diffs.jsonl.gz")],
        &[&find(&dir, "_order_statuses.bin.gz")],
        &[&find(&dir, "_trades.jsonl.gz")],
        &coin,
        scale,
    )
    .unwrap();
    lap("read and parse the three files");
    let joined = oxford::join(&diffs, &statuses, &trades, scale);
    drop(diffs);
    lap("join the three streams");
    let (_, report) = replay_oxford(&joined, &statuses, scale)
        .unwrap_or_else(|v| panic!("refusing to benchmark: {v}"));
    lap("reconcile");

    Fixture {
        dir,
        coin,
        statuses,
        trades,
        joined,
        scale,
        ingest,
        blocks: report.blocks,
        whole_book_checks: report.whole_book_checks,
        peak_rss: peak_rss(),
    }
}
