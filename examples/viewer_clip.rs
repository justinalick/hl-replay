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

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

#[path = "viewer_clip/verify.rs"]
mod verify;

use hyperghost::Scale;
use hyperghost::clip::Clip;
use hyperghost::oxford::{self, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::replay::{Replay, ReplayConfig};

/// Attribution shown by the viewer (CC BY 4.0 requires it).
const SOURCE: &str = include_str!("../viewer/SOURCE.txt");

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verify = args.first().is_some_and(|arg| arg == "--verify");
    let [diffs, statuses, trades, coin, from, to, out] = &args[usize::from(verify)..] else {
        eprintln!(
            "usage: viewer_clip [--verify] <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> <from_s> <to_s> <clip.json>"
        );
        return ExitCode::from(2);
    };
    let files = [diffs, statuses, trades].map(Path::new);
    match run(files, coin, from, to, Path::new(out), verify) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

const NS: u64 = 1_000_000_000;

fn bound(origin: u64, seconds: u64) -> Result<u64, String> {
    seconds
        .checked_mul(NS)
        .and_then(|offset| origin.checked_add(offset))
        .ok_or_else(|| {
            format!(
                "offset {seconds}s exceeds maximum {}s from {origin} ns",
                (u64::MAX - origin) / NS
            )
        })
}

fn run(
    [diffs, statuses, trades]: [&Path; 3],
    coin: &str,
    from: &str,
    to: &str,
    out: &Path,
    verify: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let scale = Scale::for_coin(coin).ok_or_else(|| format!("unknown coin {coin}"))?;
    let (from_s, to_s): (u64, u64) = (from.parse()?, to.parse()?);
    if from_s >= to_s {
        return Err("the window is empty".into());
    }
    if to_s > u64::MAX / NS {
        return Err(format!("offset {to_s}s cannot fit in u64 nanoseconds").into());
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
    let start = bound(t0, from_s)?;
    let end = bound(t0, to_s)?;
    let mut replay = Replay::new(
        joined.seeded_book()?,
        &joined.events,
        ReplayConfig::default(),
    );
    let clip = Clip::record(&mut replay, scale, coin, SOURCE.trim_end(), start, end)?;
    if clip.is_empty() {
        return Err("no events in the requested window".into());
    }
    let last = joined.events[replay.position() - 1].ts_ns;
    let json = clip.to_json()?;
    if verify {
        if let Some(reason) = compare(&clip, json.as_bytes(), std::fs::File::open(out)?)? {
            eprintln!("clip mismatch: {reason}");
            return Ok(ExitCode::FAILURE);
        }
    } else {
        std::fs::write(out, &json)?;
    }
    println!(
        "{} {} blocks, {} events, {} bytes at {}. Requested [{start}, {end}) ns, first {} ns, last {last} ns",
        if verify { "verified" } else { "wrote" },
        clip.blocks.t_ms.len(),
        clip.len(),
        json.len(),
        out.display(),
        clip.t0_ns
    );
    Ok(ExitCode::SUCCESS)
}

fn compare(
    expected: &Clip,
    canonical: &[u8],
    reader: impl Read,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    // Bound diagnostic work relative to the known artifact. Even a device
    // that never reaches EOF must not cause an unbounded allocation.
    let limit = canonical.len().saturating_mul(2).saturating_add(1 << 20);
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes == canonical {
        return Ok(None);
    }
    if bytes.len() > limit {
        return Ok(Some(format!(
            "file exceeds diagnostic limit of {limit} bytes"
        )));
    }
    let actual: Clip = serde_json::from_slice(&bytes)?;
    Ok(Some(verify::difference(expected, &actual).unwrap_or_else(
        || "same clip values, different JSON encoding".into(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_limits() {
        let origin = 1_764_547_200_000_000_000;
        let max = (u64::MAX - origin) / NS;
        assert_eq!(bound(origin, max), Ok(origin + max * NS));
        assert!(bound(origin, max + 1).is_err());
        assert!(bound(0, u64::MAX / NS + 1).is_err());
    }

    #[test]
    fn verification_requires_canonical_bytes() {
        let json = std::fs::read_to_string("viewer/clip.json").unwrap();
        let expected: Clip = serde_json::from_str(&json).unwrap();
        let bytes = json.as_bytes();
        assert_eq!(compare(&expected, bytes, bytes).unwrap(), None);
        let pretty = format!(" {json}");
        assert!(
            compare(&expected, bytes, pretty.as_bytes())
                .unwrap()
                .unwrap()
                .contains("encoding")
        );
        for extra in [r#""format":1,"#, r#""unknown":0,"#] {
            let invalid = format!("{{{extra}{}", &json[1..]);
            assert!(compare(&expected, bytes, invalid.as_bytes()).is_err());
        }
        assert!(
            compare(&expected, bytes, std::io::repeat(0))
                .unwrap()
                .unwrap()
                .contains("limit")
        );
    }
}
