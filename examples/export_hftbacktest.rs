//! Convert Oxford L4 data to an hftbacktest L3 feed (`.npy`).
//!
//! ```text
//! cargo run --release --example export_hftbacktest -- \
//!     tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz \
//!     tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz \
//!     tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz \
//!     BTC btc_l3.npy
//! ```
//!
//! The replay is reconciled first; the export refuses unverified data.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::process::ExitCode;

use hyperghost::Scale;
use hyperghost::hftbacktest;
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [diffs, statuses, trades, coin, out] = args.as_slice() else {
        eprintln!(
            "usage: export_hftbacktest <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <out.npy>"
        );
        return ExitCode::FAILURE;
    };
    let files = [diffs, statuses, trades].map(Path::new);
    match run(files, coin, Path::new(out)) {
        Ok(n) => {
            println!("wrote {n} events to {out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(
    [diffs, statuses, trades]: [&Path; 3],
    coin: &str,
    out: &Path,
) -> Result<usize, Box<dyn std::error::Error>> {
    let scale = Scale::for_coin(coin).ok_or_else(|| format!("unknown coin {coin}"))?;
    let statuses = oxford::parse_statuses(&oxford::read_gz(statuses)?)?;
    let trades = oxford::parse_trades(&oxford::read_gz(trades)?, coin, scale)?;
    let joined = oxford::join(
        &parse_diffs(&oxford::read_gz(diffs)?, coin, scale)?,
        &statuses,
        &trades,
        scale,
    );
    replay_oxford(&joined, &statuses, scale)?;
    let events = hftbacktest::convert(&joined.seeded_book()?, &joined.events, scale, 0);
    hftbacktest::write_npy(&mut BufWriter::new(File::create(out)?), &events)?;
    Ok(events.len())
}
