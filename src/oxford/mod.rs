//! Oxford L4 dataset ingest (doi:10.5281/zenodo.18184441), DESIGN.md section 2.

pub mod diff;
pub mod hours;
pub(crate) mod index;
pub mod join;
pub mod status;
#[cfg(test)]
pub(crate) mod testkit;
pub mod trade;

pub use diff::{DiffKind, RawDiff};
pub use join::{Joined, Later, join, join_with};
pub use status::{StatusRecord, parse_statuses};
pub use trade::{Trade, parse_trades};

use std::fmt;
use std::io::Read;
use std::path::Path;

use crate::num::Scale;

/// Errors from Oxford ingest.
#[derive(Debug)]
pub enum IngestError {
    /// Filesystem or decompression failure.
    Io(std::io::Error),
    /// A malformed record, with its position in the stream.
    Record {
        /// Zero-based record index.
        index: usize,
        /// What was wrong.
        msg: String,
    },
}

impl fmt::Display for IngestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Record { index, msg } => write!(f, "record {index}: {msg}"),
        }
    }
}

impl std::error::Error for IngestError {}

impl From<std::io::Error> for IngestError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Read and gunzip a whole file into memory, every member of it: gzip files
/// joined with `cat` are one valid gzip file.
///
/// # Errors
///
/// Returns [`IngestError`] if the file cannot be read, is not valid gzip,
/// or is over its size limit: some leading part of it unpacks to more than
/// 64 MiB plus 200 times that part's compressed size. If such a file is
/// genuine, decompress it first and pass its bytes to the parsers. Bytes
/// after the last member that are no member are not valid gzip here, zero
/// padding included.
pub fn read_gz(path: &Path) -> Result<Vec<u8>, IngestError> {
    read_gz_within(path, crate::unpack::LIMIT)
}

fn read_gz_within(path: &Path, limit: crate::unpack::Limit) -> Result<Vec<u8>, IngestError> {
    let mut out = Vec::new();
    let at = |e| crate::node::io_at(path, e);
    let file = std::fs::File::open(path).map_err(at)?;
    crate::unpack::limited(file, limit, |f| Ok(flate2::read::MultiGzDecoder::new(f)))
        .and_then(|mut r| r.read_to_end(&mut out))
        .map_err(at)?;
    Ok(out)
}

/// The parsed files of one window: what [`join()`] takes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    /// The coin's book diffs, in file order.
    pub diffs: Vec<RawDiff>,
    /// Order statuses, in file order.
    pub statuses: Vec<StatusRecord>,
    /// The coin's trades, in file order.
    pub trades: Vec<Trade>,
}

/// Read and parse the three kinds of file of a window side by side: the
/// order statuses and the trades each on a thread of their own, and the
/// book diffs, the largest, on the calling thread, their text then parsed
/// in pieces ([`diff::parse_diffs_threaded`]). A kind may come as several
/// files, which are read end to end as one.
///
/// The result is what reading and parsing the files one after another
/// gives. So is the error: of several bad files, the statuses' is returned
/// before the diffs', and the diffs' before the trades'.
///
/// # Errors
///
/// Returns [`IngestError`] for a file that cannot be read or unpacked
/// ([`read_gz`]) or holds a record that does not parse.
///
/// # Panics
///
/// If a reader thread panics, which no input should cause.
pub fn read_window(
    diffs: &[&Path],
    statuses: &[&Path],
    trades: &[&Path],
    coin: &str,
    scale: Scale,
) -> Result<Parsed, IngestError> {
    std::thread::scope(|s| {
        let status_reader = s.spawn(|| parse_statuses(&read_gz_end_to_end(statuses)?));
        let trade_reader = s.spawn(|| parse_trades(&read_gz_end_to_end(trades)?, coin, scale));
        let text = read_gz_end_to_end(diffs);
        // The results are looked at in the order the files were always read
        // in, which decides whose error is returned. The diffs are parsed
        // once the statuses are, so that the statuses' packed bytes are
        // gone before the diffs' lists fill: memory then peaks no higher
        // than it does reading one file after another.
        let statuses = status_reader.join().expect("the status reader panicked")?;
        let pieces = {
            let text = text?;
            diff::parse_pieces(&text, coin, scale, diff_threads())?
        };
        // The text is gone before the pieces are copied into one list.
        let diffs = diff::concat(pieces);
        let trades = trade_reader.join().expect("the trade reader panicked")?;
        Ok(Parsed {
            diffs,
            statuses,
            trades,
        })
    })
}

/// Threads to parse a window's book diffs on: one per core, and no more
/// than four, the most this was measured with.
fn diff_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(4)
}

/// The unpacked bytes of `paths`, one file after another.
fn read_gz_end_to_end(paths: &[&Path]) -> Result<Vec<u8>, IngestError> {
    let mut all = Vec::new();
    for path in paths {
        let part = read_gz(path)?;
        if all.is_empty() {
            all = part;
        } else {
            all.extend_from_slice(&part);
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unpack::{LIMIT, tests as unpack};

    /// The three fixture files, by the end of their names.
    fn fixture(suffix: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/oxford")
            .join(format!("btc_20251201_00_{suffix}"))
    }

    /// `bytes` as a gzip file under `dir`.
    fn write_gz(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        use std::io::Write;
        let path = dir.join(name);
        let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        w.write_all(bytes).unwrap();
        std::fs::write(&path, w.finish().unwrap()).unwrap();
        path
    }

    /// Side by side or one after another, each kind as one file or as two
    /// read end to end: the same records in the same order.
    #[test]
    fn read_window_gives_what_reading_the_files_in_turn_gives() {
        let scale = Scale::for_coin("BTC").unwrap();
        let (d, s, t) = (
            fixture("book_diffs.jsonl.gz"),
            fixture("order_statuses.bin.gz"),
            fixture("trades.jsonl.gz"),
        );
        let in_turn = Parsed {
            statuses: parse_statuses(&read_gz(&s).unwrap()).unwrap(),
            diffs: diff::parse_diffs(&read_gz(&d).unwrap(), "BTC", scale).unwrap(),
            trades: parse_trades(&read_gz(&t).unwrap(), "BTC", scale).unwrap(),
        };
        assert_eq!(in_turn.diffs.len(), 173_367);
        assert_eq!(
            read_window(&[&d], &[&s], &[&t], "BTC", scale).unwrap(),
            in_turn
        );

        // Each file cut in two where a record ends, as an hour comes in
        // parts.
        let dir = tempfile::tempdir().unwrap();
        let halves = |path: &Path, name: &str, cut: &dyn Fn(&[u8]) -> usize| {
            let bytes = read_gz(path).unwrap();
            let at = cut(&bytes);
            assert!(0 < at && at < bytes.len(), "{name} cut at {at}");
            [
                write_gz(dir.path(), &format!("a_{name}"), &bytes[..at]),
                write_gz(dir.path(), &format!("b_{name}"), &bytes[at..]),
            ]
        };
        let after_a_line =
            |b: &[u8]| b.len() / 2 + b[b.len() / 2..].iter().position(|&c| c == b'\n').unwrap() + 1;
        let ds = halves(&d, "diffs.gz", &after_a_line);
        let ss = halves(&s, "statuses.gz", &|b| {
            b.len() / status::RECORD_LEN / 2 * status::RECORD_LEN
        });
        let ts = halves(&t, "trades.gz", &after_a_line);
        assert_eq!(
            read_window(
                &[&ds[0], &ds[1]],
                &[&ss[0], &ss[1]],
                &[&ts[0], &ts[1]],
                "BTC",
                scale
            )
            .unwrap(),
            in_turn
        );
    }

    /// Of several bad files the error is that of the first in the order
    /// they were always read in: statuses, diffs, trades.
    #[test]
    fn read_window_reports_the_error_of_the_first_bad_file() {
        let scale = Scale::for_coin("BTC").unwrap();
        let (d, s, t) = (
            fixture("book_diffs.jsonl.gz"),
            fixture("order_statuses.bin.gz"),
            fixture("trades.jsonl.gz"),
        );
        let dir = tempfile::tempdir().unwrap();
        let gone = |name: &str| dir.path().join(name);
        let (no_d, no_s, no_t) = (
            gone("no_diffs.gz"),
            gone("no_statuses.gz"),
            gone("no_trades.gz"),
        );
        let failed = |d: &Path, s: &Path, t: &Path| {
            read_window(&[d], &[s], &[t], "BTC", scale)
                .unwrap_err()
                .to_string()
        };
        assert!(failed(&no_d, &no_s, &no_t).contains("no_statuses.gz"));
        assert!(failed(&no_d, &s, &no_t).contains("no_diffs.gz"));
        assert!(failed(&d, &s, &no_t).contains("no_trades.gz"));
        // A record that does not parse, in the diffs: the same message as
        // from the parser on one thread.
        let mut text = read_gz(&d).unwrap();
        let at = text.len() / 2;
        text[at..at + 40].fill(b'x');
        let want = diff::parse_diffs(&text, "BTC", scale)
            .unwrap_err()
            .to_string();
        let bad = write_gz(dir.path(), "bad_diffs.gz", &text);
        assert_eq!(failed(&bad, &s, &t), want);
        assert_eq!(failed(&bad, &s, &no_t), want);
    }

    /// Up to 0.14.0 the first member was read, the rest was dropped, and the
    /// replay still reconciled and reported success.
    #[test]
    fn read_gz_reads_files_joined_with_cat_to_the_end() {
        use std::io::Write;
        let part = |text: &[u8]| {
            let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            w.write_all(text).unwrap();
            w.finish().unwrap()
        };
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("trades.gz");
        let mut both = part(b"one\n");
        both.extend(part(b"two\n"));
        std::fs::write(&p, &both).unwrap();
        assert_eq!(read_gz(&p).unwrap(), b"one\ntwo\n");
        // A second file that was cut short is an error, not a short read.
        std::fs::write(&p, &both[..both.len() - 5]).unwrap();
        assert!(read_gz(&p).is_err());
    }

    /// Bytes after the last part that are no gzip part are refused too:
    /// zero padding, say, which `gzip -d` passes over. Until files joined
    /// with `cat` were read to the end, nothing after the first part was
    /// looked at.
    #[test]
    fn read_gz_refuses_bytes_after_the_last_part() {
        use std::io::Write;
        let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        w.write_all(b"one\n").unwrap();
        let mut padded = w.finish().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("trades.gz");
        std::fs::write(&p, &padded).unwrap();
        assert_eq!(read_gz(&p).unwrap(), b"one\n");
        padded.extend([0; 512]);
        std::fs::write(&p, &padded).unwrap();
        let e = read_gz(&p).unwrap_err().to_string();
        assert!(e.contains("trades.gz"), "{e}");
    }

    #[test]
    fn read_gz_refuses_a_file_over_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("trades.gz");
        std::fs::write(&p, unpack::packed()).unwrap();
        assert_eq!(read_gz_within(&p, LIMIT).unwrap(), unpack::text());
        let e = read_gz_within(&p, unpack::TIGHT).unwrap_err().to_string();
        assert!(
            e.contains("trades.gz") && e.contains("times its size"),
            "{e}"
        );
    }
}
