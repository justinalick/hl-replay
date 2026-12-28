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
/// or unpacks to more than 64 MiB plus 200 times its size.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unpack::{LIMIT, tests as unpack};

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
