//! `Live` on finished `.zst` hours: a fault anywhere in an hour (a cut
//! file, a bad checksum, a bad later frame) is found before any block of
//! that hour is served, and good hours are served whole.
//!
//! The files are written here as zstd frames of raw blocks, with a
//! content checksum, so no encoder is needed.

use std::fs;
use std::io::BufRead;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use hyperghost::Scale;
use hyperghost::live::{Health, Live, LiveConfig, Note};
use hyperghost::node::open;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const SEED: u64 = 1_260_150_000;
const END: u64 = 1_260_160_000;
/// Last block of the first hour.
const SPLIT: u64 = SEED + 2_000;

fn lines(kind: &str) -> Vec<String> {
    open(format!("{DIR}/sol_{}_{END}_node_{kind}.jsonl.gz", SEED + 1))
        .unwrap()
        .lines()
        .map(Result::unwrap)
        .filter(|l| !l.trim().is_empty())
        .collect()
}

const P1: u64 = 0x9E37_79B1_85EB_CA87;
const P2: u64 = 0xC2B2_AE3D_27D4_EB4F;
const P3: u64 = 0x1656_67B1_9E37_79F9;
const P4: u64 = 0x85EB_CA77_C2B2_AE63;
const P5: u64 = 0x27D4_EB2F_1656_67C5;

fn u64_at(d: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(d[i..i + 8].try_into().unwrap())
}

fn round(acc: u64, input: u64) -> u64 {
    acc.wrapping_add(input.wrapping_mul(P2))
        .rotate_left(31)
        .wrapping_mul(P1)
}

fn merge(acc: u64, v: u64) -> u64 {
    (acc ^ round(0, v)).wrapping_mul(P1).wrapping_add(P4)
}

/// XXH64 with seed 0, as zstd's content checksum uses it.
fn xxh64(d: &[u8]) -> u64 {
    let mut i = 0;
    let mut h = if d.len() >= 32 {
        let mut v = [P1.wrapping_add(P2), P2, 0, 0u64.wrapping_sub(P1)];
        while i + 32 <= d.len() {
            for (k, acc) in v.iter_mut().enumerate() {
                *acc = round(*acc, u64_at(d, i + 8 * k));
            }
            i += 32;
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
    h = h.wrapping_add(d.len() as u64);
    while i + 8 <= d.len() {
        h ^= round(0, u64_at(d, i));
        h = h.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        i += 8;
    }
    if i + 4 <= d.len() {
        let k = u64::from(u32::from_le_bytes(d[i..i + 4].try_into().unwrap()));
        h ^= k.wrapping_mul(P1);
        h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        i += 4;
    }
    for &b in &d[i..] {
        h ^= u64::from(b).wrapping_mul(P5);
        h = h.rotate_left(11).wrapping_mul(P1);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^ (h >> 32)
}

const BLOCK: usize = 1 << 17;

/// One zstd frame of raw blocks with a 128 KiB window and a content
/// checksum.
fn frame(content: &[u8]) -> Vec<u8> {
    let mut out = vec![0x28, 0xb5, 0x2f, 0xfd, 0x04, 0x38];
    let mut chunks: Vec<&[u8]> = content.chunks(BLOCK).collect();
    if chunks.is_empty() {
        chunks.push(&[]);
    }
    let n = chunks.len();
    for (i, c) in chunks.into_iter().enumerate() {
        let head = (u32::try_from(c.len()).unwrap() << 3) | u32::from(i + 1 == n);
        out.extend_from_slice(&head.to_le_bytes()[..3]);
        out.extend_from_slice(c);
    }
    // The low 32 bits of the hash.
    out.extend_from_slice(&xxh64(content).to_le_bytes()[..4]);
    out
}

/// `content` as `frames` frames, split at line ends.
fn zst(content: &[u8], frames: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = content;
    for k in (1..=frames).rev() {
        let mut at = rest.len() / k;
        while at < rest.len() && rest[at - 1] != b'\n' {
            at += 1;
        }
        out.extend(frame(&rest[..at]));
        rest = &rest[at..];
    }
    out
}

/// A node directory of finished hours 16 and 17. `fills17` makes the
/// file for hour 17 of fills from its decompressed bytes.
struct Node {
    root: PathBuf,
}

impl Node {
    fn new(name: &str, fills17: impl FnOnce(&[u8]) -> Vec<u8>) -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("hyperghost-live-zst-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        // Removed again on drop, even when a step below fails.
        let node = Self { root: root.clone() };
        fs::create_dir_all(root.join("checkpoints")).unwrap();
        fs::copy(
            format!("{DIR}/sol_{SEED}_l4_checkpoint.json.gz"),
            root.join(format!("checkpoints/sol_{SEED}_l4_checkpoint.json.gz")),
        )
        .unwrap();
        let mut fills17 = Some(fills17);
        for stream in ["raw_book_diffs", "fills"] {
            let dir = root.join(format!("node_{stream}_by_block/hourly/20260206"));
            fs::create_dir_all(&dir).unwrap();
            let all = lines(stream);
            let split = usize::try_from(SPLIT - SEED).unwrap();
            for (hour, part) in [(16, &all[..split]), (17, &all[split..])] {
                let mut text = String::new();
                for l in part {
                    text.push_str(l);
                    if stream == "fills" {
                        // Padding, so the fills of hour 17 are larger than
                        // one read of the tail: a fault late in the file
                        // then comes after lines of it were read.
                        text.truncate(text.len() - 1);
                        text.push_str(",\"pad\":\"");
                        text.push_str(&"x".repeat(700));
                        text.push_str("\"}");
                    }
                    text.push('\n');
                }
                let bytes = if stream == "fills" && hour == 17 {
                    (fills17.take().unwrap())(text.as_bytes())
                } else {
                    zst(text.as_bytes(), 1)
                };
                fs::write(dir.join(format!("{hour}.zst")), bytes).unwrap();
            }
        }
        node
    }

    fn fills17(&self) -> PathBuf {
        // One component at a time, so the path matches the one live reports
        // on Windows too.
        ["node_fills_by_block", "hourly", "20260206", "17.zst"]
            .iter()
            .fold(self.root.clone(), |p, c| p.join(c))
    }

    fn live(&self) -> Live {
        let mut c = LiveConfig::new(
            &self.root,
            self.root.join("checkpoints"),
            &[("SOL", Scale::perp(2))],
        );
        c.watch = false;
        c.stall = Duration::from_secs(60);
        Live::open(c).unwrap()
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Drive `poll_block` until it keeps failing with the head standing
/// still: the errors seen and the highest head reached.
fn run_to_error(live: &mut Live) -> (Vec<String>, u64) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut errors = Vec::new();
    let mut top = 0;
    let mut quiet = 0;
    while Instant::now() < deadline && quiet < 20 {
        let before = top;
        let failed = match live.poll_block() {
            Ok((p, frame)) => {
                if p.blocks == 0 && frame.is_none() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                false
            }
            Err(e) => {
                errors.push(e.to_string());
                true
            }
        };
        top = top.max(live.head().map_or(0, |h| h.0));
        if top != before {
            quiet = 0;
        } else if failed {
            quiet += 1;
        }
    }
    (errors, top)
}

/// Hour 16 is served whole; nothing of the faulty hour 17 is.
fn assert_hour_refused(node: &Node) {
    let mut live = node.live();
    let (errors, top) = run_to_error(&mut live);
    assert!(!errors.is_empty(), "no error; head reached {top}");
    let shown = node.fills17().display().to_string();
    assert!(errors.iter().all(|e| e.contains(&shown)), "{errors:?}");
    assert_eq!(
        top,
        SPLIT,
        "head {top}: {} blocks of the faulty hour were applied: {errors:?}",
        top.saturating_sub(SPLIT)
    );
}

/// A cut `.zst` hour (the decoder finds this today at the cut): no block
/// of it reaches the book, though its first part decodes.
#[test]
fn a_cut_hour_is_refused_before_any_block_of_it() {
    let node = Node::new("cut", |text| {
        let mut z = zst(text, 1);
        z.truncate(z.len() * 4 / 5);
        z
    });
    assert_hour_refused(&node);
}

/// A bad content checksum (found only at the end of the frame, after all
/// its lines were decoded): no block of the hour is served.
#[test]
fn a_bad_checksum_is_refused_before_any_block_of_the_hour() {
    let node = Node::new("checksum", |text| {
        let mut z = zst(text, 1);
        let n = z.len();
        z[n - 1] ^= 0xff;
        z
    });
    assert_hour_refused(&node);
}

/// A later frame that is cut, after a whole first frame: no block of the
/// hour is served, not even from its first frame.
#[test]
fn a_bad_later_frame_is_refused_before_any_block_of_the_hour() {
    let node = Node::new("frame", |text| {
        let mut z = zst(text, 2);
        z.truncate(z.len() - 1000);
        z
    });
    assert_hour_refused(&node);
}

/// Good hours, one frame or several, are served whole, and the book
/// matches the checkpoint after the last block.
#[test]
fn good_hours_are_served_whole() {
    // Hour 16 and the diffs are one frame each; the fills of hour 17 three.
    for frames in [3] {
        let node = Node::new(&format!("good{frames}"), |text| zst(text, frames));
        let mut live = node.live();
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut notes = Vec::new();
        while live.head().is_none_or(|h| h.0 < END) {
            assert!(
                Instant::now() < deadline,
                "head {:?}, notes {notes:?}",
                live.head()
            );
            notes.extend(live.poll().unwrap().notes);
        }
        fs::copy(
            format!("{DIR}/sol_{END}_l4_checkpoint.json.gz"),
            node.root
                .join(format!("checkpoints/sol_{END}_l4_checkpoint.json.gz")),
        )
        .unwrap();
        while !notes
            .iter()
            .any(|n| matches!(n, Note::Verified { height } if *height == END))
        {
            assert!(Instant::now() < deadline, "notes {notes:?}");
            notes.extend(live.poll().unwrap().notes);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(live.health(), &Health::Serving { verified: END });
        assert!(
            !notes.iter().any(|n| matches!(n, Note::Stopped { .. })),
            "{notes:?}"
        );
    }
}

/// The same holds for a finished `.gz` hour: a cut-off gzip member is
/// found before any block of that hour is applied.
#[test]
fn a_cut_gz_hour_is_refused_before_any_block_of_it() {
    use std::io::Write;
    let node = Node::new("cut-gz", |text| zst(text, 1));
    let zst_path = node.fills17();
    let text = open(&zst_path).map(|mut r| {
        let mut s = Vec::new();
        std::io::Read::read_to_end(&mut r, &mut s).unwrap();
        s
    });
    let text = text.unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&text).unwrap();
    let mut gz = gz.finish().unwrap();
    gz.truncate(gz.len() * 4 / 5);
    fs::remove_file(&zst_path).unwrap();
    let gz_path = zst_path.with_extension("gz");
    fs::write(&gz_path, gz).unwrap();
    let mut live = node.live();
    let (errors, top) = run_to_error(&mut live);
    assert!(!errors.is_empty(), "no error; head reached {top}");
    let shown = gz_path.display().to_string();
    assert!(errors.iter().all(|e| e.contains(&shown)), "{errors:?}");
    assert_eq!(
        top,
        SPLIT,
        "{} blocks of the cut hour were applied",
        top.saturating_sub(SPLIT)
    );
}

/// A terminal or future checkpoint must not hide an archived suffix.
/// Include an interior seed and a second hour to exercise both seek paths.
#[test]
fn archived_start_uses_the_newest_reachable_seed() {
    use std::io::Write as _;
    for (ext, seed, latest) in [
        ("", 123_458, 123_460),
        ("gz", 123_458, 123_490),
        ("zst", 123_456, 123_460),
        ("zst", 123_458, 123_459),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let ck = root.join("ck");
        fs::create_dir(&ck).unwrap();
        for h in [123_456, seed, latest] {
            fs::write(ck.join(format!("{h}.json")), r#"[["SOL",[[],[]]]]"#).unwrap();
        }
        for stream in ["fills", "raw_book_diffs"] {
            let dir = root.join(format!("node_{stream}_by_block/hourly/20261201"));
            fs::create_dir_all(&dir).unwrap();
            for (hour, first) in [("1", 123_457), ("2", 123_459)] {
                let mut data = Vec::new();
                for b in first..=first + 1 {
                    writeln!(
                        data,
                        r#"{{"block_number":{b},"block_time":"2026-12-01T00:00:00","events":[]}}"#
                    )
                    .unwrap();
                }
                let bytes = match ext {
                    "gz" => {
                        data.extend_from_slice(b" \r\n\n");
                        let mut gz =
                            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                        gz.write_all(&data).unwrap();
                        gz.finish().unwrap()
                    }
                    "zst" => {
                        data.pop();
                        zst(&data, 2)
                    }
                    _ => data,
                };
                fs::write(dir.join(hour).with_extension(ext), bytes).unwrap();
            }
        }
        let mut cfg = LiveConfig::new(root, ck, &[("SOL", Scale::perp(2))]);
        cfg.watch = false;
        cfg.max_read_ahead = 1;
        let mut live = Live::open(cfg).unwrap();
        let start = Instant::now();
        let mut heights = vec![];
        while heights.last() != Some(&123_460) {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "{ext} {latest}: {heights:?}"
            );
            if let Some(block) = live.poll_block().unwrap().1 {
                heights.push(block.height);
            }
            std::thread::yield_now();
        }
        let from = if latest < 123_460 { latest } else { seed };
        assert_eq!(heights, (from + 1..=123_460).collect::<Vec<_>>());
        for (_, counts) in live.stream_counts() {
            assert_eq!(counts.received, 123_460 - from);
            assert_eq!((counts.missing, counts.duplicates), (0, 0));
        }
    }
}
