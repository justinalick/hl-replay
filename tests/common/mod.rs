// Shared fixture loading for the integration tests. Tests that measure or
// snapshot a replay use `reconciled()`, so none runs on unverified data.

use std::path::Path;

use hyperghost::Scale;
use hyperghost::oxford::{self, Joined, RawDiff, StatusRecord, Trade, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;

pub const DIR: &str = "tests/fixtures/oxford";
pub const DIFFS: &str = "btc_20251201_00_book_diffs.jsonl.gz";
pub const STATUSES: &str = "btc_20251201_00_order_statuses.bin.gz";
pub const TRADES: &str = "btc_20251201_00_trades.jsonl.gz";

pub struct Fixture {
    pub scale: Scale,
    pub diffs: Vec<RawDiff>,
    pub statuses: Vec<StatusRecord>,
    pub trades: Vec<Trade>,
}

pub fn load() -> Fixture {
    load_dir(Path::new(DIR))
}

/// The committed fixture, or the BTC extract in the directory named by the
/// `HYPERGHOST_DATA` environment variable (the three files that
/// `scripts/extract_oxford_fixture.py` writes). For the tests that hold on
/// any data, not the ones that pin the fixture's numbers.
pub fn load_env() -> Fixture {
    match std::env::var_os("HYPERGHOST_DATA") {
        Some(dir) => load_dir(Path::new(&dir)),
        None => load(),
    }
}

fn load_dir(dir: &Path) -> Fixture {
    let scale = Scale::for_coin("BTC").unwrap();
    // The one file in `dir` whose name ends like the fixture's.
    let read = |name: &str| {
        let suffix = name.trim_start_matches("btc_20251201_00");
        let mut hits = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|entry| entry.unwrap().path())
            .filter(|p| p.to_str().is_some_and(|p| p.ends_with(suffix)));
        let path = hits.next().unwrap_or_else(|| panic!("no *{suffix}"));
        assert!(hits.next().is_none(), "more than one *{suffix}");
        oxford::read_gz(&path).unwrap()
    };
    Fixture {
        scale,
        diffs: parse_diffs(&read(DIFFS), "BTC", scale).unwrap(),
        statuses: oxford::parse_statuses(&read(STATUSES)).unwrap(),
        trades: oxford::parse_trades(&read(TRADES), "BTC", scale).unwrap(),
    }
}

impl Fixture {
    pub fn join(&self) -> Joined {
        oxford::join(&self.diffs, &self.statuses, &self.trades, self.scale)
    }

    pub fn reconciled(&self) -> Joined {
        let joined = self.join();
        replay_oxford(&joined, &self.statuses, self.scale).unwrap_or_else(|v| panic!("{v}"));
        joined
    }
}
