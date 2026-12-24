//! Oxford L4 dataset ingest (doi:10.5281/zenodo.18184441), DESIGN.md section 2.

pub mod diff;
pub(crate) mod index;
pub mod join;
pub mod status;
#[cfg(test)]
pub(crate) mod testkit;
pub mod trade;

pub use diff::{DiffKind, RawDiff};
pub use join::{Joined, join};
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

/// Read and gunzip a whole file into memory.
///
/// # Errors
///
/// Returns [`IngestError`] if the file cannot be read or is not valid gzip.
pub fn read_gz(path: &Path) -> Result<Vec<u8>, IngestError> {
    let mut out = Vec::new();
    let at = |e| crate::node::io_at(path, e);
    flate2::read::GzDecoder::new(std::fs::File::open(path).map_err(at)?)
        .read_to_end(&mut out)
        .map_err(at)?;
    Ok(out)
}
