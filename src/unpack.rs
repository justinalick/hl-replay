//! A limit on how much a compressed file may unpack to, in proportion to
//! its size: checkpoints and Oxford files are held in memory whole, and
//! node files a line at a time, however long the line.

use std::cell::Cell;
use std::io::{self, ErrorKind, Read};
use std::rc::Rc;

/// The most a file may unpack to: `floor + ratio * compressed bytes read`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limit {
    pub floor: u64,
    pub ratio: u64,
}

/// Real node, checkpoint and Oxford files unpack to 5 to 27 times their
/// size (gzip, the committed fixtures). The floor leaves small files alone.
pub(crate) const LIMIT: Limit = Limit {
    floor: 64 << 20,
    ratio: 200,
};

/// Counts the compressed bytes a decoder takes.
pub(crate) struct Counted<R> {
    src: R,
    taken: Rc<Cell<u64>>,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.src.read(buf)?;
        self.taken.set(self.taken.get() + n as u64);
        Ok(n)
    }
}

/// A decoder's output, refused once it is over the [`Limit`].
pub(crate) struct Limited<D> {
    decoder: D,
    taken: Rc<Cell<u64>>,
    given: u64,
    limit: Limit,
}

/// The decoder `decode` makes over `src`, held to `limit`.
///
/// # Errors
///
/// Those of `decode`.
pub(crate) fn limited<R: Read, D: Read, E>(
    src: R,
    limit: Limit,
    decode: impl FnOnce(Counted<R>) -> Result<D, E>,
) -> Result<Limited<D>, E> {
    let taken = Rc::new(Cell::new(0));
    let decoder = decode(Counted {
        src,
        taken: Rc::clone(&taken),
    })?;
    Ok(Limited {
        decoder,
        taken,
        given: 0,
        limit,
    })
}

impl<D: Read> Read for Limited<D> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.decoder.read(buf)?;
        self.given += n as u64;
        let Limit { floor, ratio } = self.limit;
        let most = floor.saturating_add(ratio.saturating_mul(self.taken.get()));
        if self.given > most {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "unpacks to over {ratio} times its size: refused as damaged or not \
                     market data (if it is genuine, decompress it first)"
                ),
            ));
        }
        Ok(n)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write as _;

    /// A limit that the ordinary text of [`packed`] is over.
    pub(crate) const TIGHT: Limit = Limit {
        floor: 1000,
        ratio: 2,
    };

    pub(crate) fn text() -> Vec<u8> {
        (0..5000)
            .flat_map(|i| format!("{{\"block_number\":{i},\"events\":[]}}\n").into_bytes())
            .collect()
    }

    pub(crate) fn packed() -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(&text()).unwrap();
        e.finish().unwrap()
    }

    fn unpack(limit: Limit) -> io::Result<Vec<u8>> {
        let gz = packed();
        let mut r = limited(&gz[..], limit, |c| {
            Ok::<_, io::Error>(flate2::read::GzDecoder::new(c))
        })?;
        let mut out = Vec::new();
        r.read_to_end(&mut out).map(|_| out)
    }

    #[test]
    fn output_is_held_to_its_proportion() {
        assert_eq!(unpack(LIMIT).unwrap(), text());
        let ratio = (text().len() / packed().len()) as u64 + 1;
        assert_eq!(unpack(Limit { floor: 0, ratio }).unwrap(), text());
        let e = unpack(TIGHT).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData, "{e}");
        assert!(e.to_string().contains("times its size"), "{e}");
    }
}
