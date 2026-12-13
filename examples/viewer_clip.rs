//! Write the precomputed clip that the browser viewer (`viewer/`) plays.
//!
//! ```text
//! cargo run --release --example viewer_clip -- \
//!     tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz \
//!     tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz \
//!     tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz \
//!     BTC 60 120 viewer/clip.json
//! ```
//!
//! The two numbers are the window in seconds after the first block of the
//! data. The replay is reconciled first; the clip refuses unverified data.

use std::path::Path;
use std::process::ExitCode;

use hl_replay::Scale;
use hl_replay::clip::Clip;
use hl_replay::oxford::{self, diff::parse_diffs};
use hl_replay::reconcile::replay_oxford;
use hl_replay::replay::{Replay, ReplayConfig};

/// Attribution shown by the viewer (CC BY 4.0 requires it).
const SOURCE: &str = include_str!("../viewer/SOURCE.txt");

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [diffs, statuses, trades, coin, from, to, out] = args.as_slice() else {
        eprintln!(
            "usage: viewer_clip <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <from_s> <to_s> <out.json>"
        );
        return ExitCode::FAILURE;
    };
    let files = [diffs, statuses, trades].map(Path::new);
    match run(files, coin, from, to, Path::new(out)) {
        Ok((blocks, events, bytes)) => {
            println!("wrote {blocks} blocks, {events} events, {bytes} bytes to {out}");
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
    from: &str,
    to: &str,
    out: &Path,
) -> Result<(usize, usize, usize), Box<dyn std::error::Error>> {
    let scale = Scale::for_coin(coin).ok_or_else(|| format!("unknown coin {coin}"))?;
    let (from_s, to_s): (u64, u64) = (from.parse()?, to.parse()?);
    if from_s >= to_s {
        return Err("the window is empty".into());
    }
    let statuses = oxford::parse_statuses(&oxford::read_gz(statuses)?)?;
    let trades = oxford::parse_trades(&oxford::read_gz(trades)?, coin, scale)?;
    let joined = oxford::join(
        &parse_diffs(&oxford::read_gz(diffs)?, coin, scale)?,
        &statuses,
        &trades,
        scale,
    );
    replay_oxford(&joined, &statuses, scale)?;
    let t0 = joined.events.first().ok_or("no events")?.ts_ns;
    let mut replay = Replay::new(
        joined.seeded_book()?,
        &joined.events,
        ReplayConfig::default(),
    );
    let clip = Clip::record(
        &mut replay,
        scale,
        coin,
        SOURCE.trim_end(),
        t0 + from_s * 1_000_000_000,
        t0 + to_s * 1_000_000_000,
    )?;
    let json = clip.to_json()?;
    std::fs::write(out, &json)?;
    Ok((clip.blocks.t_ms.len(), clip.len(), json.len()))
}
