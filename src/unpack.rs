//! A limit on how much a compressed file may unpack to, in proportion to
//! what has been read of it: checkpoints and Oxford files are held in
//! memory whole, and node files a line at a time, however long the line.

use std::cell::Cell;
use std::io::{self, ErrorKind, Read};
use std::rc::Rc;

/// The most a file may have unpacked to at any point of reading it:
/// `floor + ratio * compressed bytes read so far`. Every leading part of a
/// file is held to it, not the file as a whole (an hour file is read while
/// it is written): a file that starts with a long run of one byte is
/// refused, whatever follows.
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

/// A decoder's output, refused once it is over the [`Limit`]: that read
/// fails and so does every later one, so no later part of the file is read.
pub(crate) struct Limited<D> {
    decoder: D,
    taken: Rc<Cell<u64>>,
    given: u64,
    limit: Limit,
    refused: bool,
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
        refused: false,
    })
}

/// What a refused read says, `taken` compressed bytes into the file. It is
/// true of that part of the file, whatever the rest would have unpacked to.
fn refusal(limit: Limit, taken: u64) -> io::Error {
    let Limit { floor, ratio } = limit;
    let floor = match floor >> 20 {
        mib if mib > 0 && mib << 20 == floor => format!("{mib} MiB"),
        _ => format!("{floor} bytes"),
    };
    io::Error::new(
        ErrorKind::InvalidData,
        format!(
            "the part read so far ({taken} compressed bytes) unpacks to over {floor} plus \
             {ratio} times its size: refused as damaged or not market data (if the file is \
             genuine, decompress it first)"
        ),
    )
}

impl<D: Read> Read for Limited<D> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.refused {
            let n = self.decoder.read(buf)?;
            self.given += n as u64;
            let Limit { floor, ratio } = self.limit;
            let most = floor.saturating_add(ratio.saturating_mul(self.taken.get()));
            if self.given <= most {
                return Ok(n);
            }
            self.refused = true;
        }
        Err(refusal(self.limit, self.taken.get()))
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

    /// 6000 zeros and then 6000 bytes that do not compress, packed: all of
    /// it is within [`TIGHT`], its start alone is not.
    fn zeros_then_noise() -> Vec<u8> {
        let mut x = 1_u32;
        let noise = (0..1500).flat_map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x.to_le_bytes()
        });
        let all: Vec<u8> = [0; 6000].into_iter().chain(noise).collect();
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(&all).unwrap();
        let gz = e.finish().unwrap();
        assert!(all.len() as u64 <= TIGHT.floor + TIGHT.ratio * gz.len() as u64);
        gz
    }

    /// `gz` under [`TIGHT`], its first 600 bytes read before the rest, as
    /// the start of a large file is.
    fn start_first(gz: &[u8]) -> impl Read {
        let (start, rest) = gz.split_at(600);
        limited(start.chain(rest), TIGHT, |c| {
            Ok::<_, io::Error>(flate2::read::GzDecoder::new(c))
        })
        .unwrap()
    }

    #[test]
    fn a_refusal_is_of_the_part_read_so_far() {
        // The file as a whole unpacks to under 1000 bytes plus twice its
        // size: the message must not say otherwise.
        let e = start_first(&zeros_then_noise())
            .read_to_end(&mut Vec::new())
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData);
        assert_eq!(
            e.to_string(),
            "the part read so far (600 compressed bytes) unpacks to over 1000 bytes plus 2 \
             times its size: refused as damaged or not market data (if the file is genuine, \
             decompress it first)"
        );
        let real = refusal(LIMIT, 0).to_string();
        assert!(
            real.contains("over 64 MiB plus 200 times its size"),
            "{real}"
        );
    }

    #[test]
    fn a_refusal_is_final() {
        let gz = zeros_then_noise();
        let mut r = start_first(&gz);
        let first = r.read_to_end(&mut Vec::new()).unwrap_err().to_string();
        // Reading on reaches no later part of the file, which is within
        // the limit again once the noise is read.
        for _ in 0..10 {
            let e = r.read(&mut [0; 4096]).unwrap_err();
            assert_eq!(
                (e.kind(), e.to_string()),
                (ErrorKind::InvalidData, first.clone())
            );
        }
    }
}
