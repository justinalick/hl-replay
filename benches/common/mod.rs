// Shared fixture loading for the benches. Every bench first verifies the
// replay passes reconciliation (ROADMAP rule 6: no numbers from an
// unverified replay).

use std::path::Path;

use hl_replay::Scale;
use hl_replay::oxford::{self, Joined, StatusRecord, Trade, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;

pub struct Fixture {
    pub diffs_text: Vec<u8>,
    pub status_bytes: Vec<u8>,
    pub trades_text: Vec<u8>,
    pub statuses: Vec<StatusRecord>,
    pub trades: Vec<Trade>,
    pub joined: Joined,
    pub scale: Scale,
}

pub fn load() -> Fixture {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oxford");
    let scale = Scale::for_coin("BTC").unwrap();
    let diffs_text = oxford::read_gz(&dir.join("btc_20251201_00_book_diffs.jsonl.gz")).unwrap();
    let status_bytes = oxford::read_gz(&dir.join("btc_20251201_00_order_statuses.bin.gz")).unwrap();
    let trades_text = oxford::read_gz(&dir.join("btc_20251201_00_trades.jsonl.gz")).unwrap();
    let statuses = oxford::parse_statuses(&status_bytes).unwrap();
    let trades = oxford::parse_trades(&trades_text, "BTC", scale).unwrap();
    let joined = oxford::join(
        &parse_diffs(&diffs_text, "BTC", scale).unwrap(),
        &statuses,
        &trades,
        scale,
    );
    replay_oxford(&joined, &statuses, scale)
        .unwrap_or_else(|v| panic!("refusing to benchmark: {v}"));
    Fixture {
        diffs_text,
        status_bytes,
        trades_text,
        statuses,
        trades,
        joined,
        scale,
    }
}
