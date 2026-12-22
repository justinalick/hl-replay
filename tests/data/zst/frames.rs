//! zstd frames built by hand for tests, with no encoder: raw (stored)
//! blocks, an optional XXH64 content checksum, skippable frames. Included
//! by the tests that need them with `#[path = "data/zst/frames.rs"] mod
//! frames;`.

#![allow(dead_code)]

/// The content checksum to write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// No checksum flag (`zstd --no-check`).
    None,
    /// The right checksum.
    Good,
    /// A checksum that does not match the content.
    Bad,
}

/// XXH64 with seed 0, the hash zstd's content checksum keeps the low 32
/// bits of. Written out here so the tests do not trust the decoder's own.
#[must_use]
pub fn xxh64(data: &[u8]) -> u64 {
    const P1: u64 = 0x9E37_79B1_85EB_CA87;
    const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
    const P3: u64 = 0x1656_67B1_9E37_79F9;
    const P4: u64 = 0x85EB_CA77_C2B2_AE63;
    const P5: u64 = 0x27D4_EB2F_1656_67C5;
    let u64_at = |b: &[u8]| u64::from_le_bytes(b[..8].try_into().unwrap());
    let round = |acc: u64, x: u64| {
        acc.wrapping_add(x.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1)
    };
    let merge = |acc: u64, v: u64| (acc ^ round(0, v)).wrapping_mul(P1).wrapping_add(P4);
    let mut rest = data;
    let mut h = if data.len() >= 32 {
        let mut v = [P1.wrapping_add(P2), P2, 0, 0u64.wrapping_sub(P1)];
        while rest.len() >= 32 {
            for (i, x) in v.iter_mut().enumerate() {
                *x = round(*x, u64_at(&rest[i * 8..]));
            }
            rest = &rest[32..];
        }
        let mut h = v[0]
            .rotate_left(1)
            .wrapping_add(v[1].rotate_left(7))
            .wrapping_add(v[2].rotate_left(12))
            .wrapping_add(v[3].rotate_left(18));
        for x in v {
            h = merge(h, x);
        }
        h
    } else {
        P5
    };
    h = h.wrapping_add(data.len() as u64);
    while rest.len() >= 8 {
        h ^= round(0, u64_at(rest));
        h = h.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        rest = &rest[8..];
    }
    if rest.len() >= 4 {
        let k = u64::from(u32::from_le_bytes(rest[..4].try_into().unwrap()));
        h ^= k.wrapping_mul(P1);
        h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        rest = &rest[4..];
    }
    for &b in rest {
        h ^= u64::from(b).wrapping_mul(P5);
        h = h.rotate_left(11).wrapping_mul(P1);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^ (h >> 32)
}

/// The low 32 bits, which zstd keeps as the checksum.
#[must_use]
pub fn low32(h: u64) -> u32 {
    u32::try_from(h & 0xffff_ffff).unwrap()
}

/// One zstd frame holding `content` in raw blocks of at most 128 KiB, with
/// a 1 MiB window.
#[must_use]
pub fn frame(content: &[u8], check: Check) -> Vec<u8> {
    frame_with(content, check, Header::default())
}

/// The frame header fields the tests vary.
#[derive(Clone, Copy, Debug)]
pub struct Header {
    /// The window descriptor byte (exponent - 10 in the top five bits,
    /// mantissa in the low three); `None` writes a single-segment frame,
    /// whose window is its content size.
    pub window: Option<u8>,
    /// The `Frame_Content_Size` to declare, `None` for none. A
    /// single-segment frame always declares one: `content.len()` if this
    /// is `None`.
    pub size: Option<u64>,
}

impl Default for Header {
    fn default() -> Self {
        Self {
            window: Some(0x50),
            size: None,
        }
    }
}

/// [`frame`] with the given header fields.
#[must_use]
pub fn frame_with(content: &[u8], check: Check, h: Header) -> Vec<u8> {
    const BLOCK: usize = 128 * 1024;
    let single = h.window.is_none();
    let size = match (h.size, single) {
        (Some(s), _) => Some(s),
        (None, true) => Some(content.len() as u64),
        (None, false) => None,
    };
    // Frame_Content_Size field: flag and bytes. One byte only in a
    // single-segment frame; two bytes hold the size minus 256.
    let (fcs_flag, fcs): (u8, Vec<u8>) = match size {
        None => (0, vec![]),
        Some(s) if single && s < 256 => (0, vec![u8::try_from(s).unwrap()]),
        Some(s) if (256..256 + 65536).contains(&s) => {
            (1, u16::try_from(s - 256).unwrap().to_le_bytes().to_vec())
        }
        Some(s) => match u32::try_from(s) {
            Ok(s) => (2, s.to_le_bytes().to_vec()),
            Err(_) => (3, s.to_le_bytes().to_vec()),
        },
    };
    let mut descriptor = fcs_flag << 6;
    if single {
        descriptor |= 0x20;
    }
    if check != Check::None {
        descriptor |= 0x04;
    }
    let mut out = vec![0x28, 0xb5, 0x2f, 0xfd, descriptor];
    out.extend(h.window);
    out.extend(fcs);
    let mut chunks: Vec<&[u8]> = content.chunks(BLOCK).collect();
    if chunks.is_empty() {
        chunks.push(&[]);
    }
    let n = chunks.len();
    for (i, c) in chunks.into_iter().enumerate() {
        let last = u32::from(i + 1 == n);
        let header = (u32::try_from(c.len()).unwrap() << 3) | last;
        out.extend_from_slice(&header.to_le_bytes()[..3]);
        out.extend_from_slice(c);
    }
    let sum = low32(xxh64(content));
    match check {
        Check::None => {}
        Check::Good => out.extend_from_slice(&sum.to_le_bytes()),
        Check::Bad => out.extend_from_slice(&(sum ^ 1).to_le_bytes()),
    }
    out
}

/// A skippable frame carrying `payload`.
#[must_use]
pub fn skippable(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0x50, 0x2a, 0x4d, 0x18];
    out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// `lines` as one checksummed frame per group, each line ending in a
/// newline: `groups` gives how many lines go in each frame, in order; the
/// rest go in a last frame.
#[must_use]
pub fn frames_of_lines(lines: &[String], groups: &[usize], check: Check) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = lines;
    for &g in groups {
        let (head, tail) = rest.split_at(g);
        out.extend(frame(joined(head).as_bytes(), check));
        rest = tail;
    }
    if !rest.is_empty() {
        out.extend(frame(joined(rest).as_bytes(), check));
    }
    out
}

fn joined(lines: &[String]) -> String {
    let mut s = String::new();
    for l in lines {
        s.push_str(l);
        s.push('\n');
    }
    s
}
