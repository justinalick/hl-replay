//! `.zst` node files are read like `zstd -d` reads them: every frame to
//! the end of the file, skippable frames skipped, each frame's content
//! checksum compared, and any damage an `InvalidData` error that names the
//! file and the frame (audit findings N1 and N2, 2026-12-21).

#[path = "data/zst/frames.rs"]
mod frames;

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use frames::{Check, Header, frame, frame_with, frames_of_lines, skippable, xxh64};
use hyperghost::check::WindowReader;
use hyperghost::node::{self, NodeError};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, NodeFiles, Source, Window};

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/zst");

/// The committed fixture: 20 node lines compressed by `zstd -19` (with
/// its default content checksum), and the lines themselves. The lines are
/// made up (block numbers, prices, sizes) and their addresses are
/// pseudonyms `0x000...N`, like the node fixtures.
fn fixture() -> (Vec<u8>, Vec<u8>) {
    (
        std::fs::read(format!("{DATA}/lines.jsonl.zst")).unwrap(),
        std::fs::read(format!("{DATA}/lines.jsonl")).unwrap(),
    )
}

struct Tmp(PathBuf);

impl Tmp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("hyperghost-zst-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
enum Outcome {
    Read(Vec<u8>),
    Open(NodeError),
    Failed(io::Error),
}

fn read_path(p: &Path) -> Outcome {
    let mut r = match node::open(p) {
        Ok(r) => r,
        Err(e) => return Outcome::Open(e),
    };
    let mut out = Vec::new();
    match r.read_to_end(&mut out) {
        Ok(_) => Outcome::Read(out),
        Err(e) => Outcome::Failed(e),
    }
}

fn read_bytes(t: &Tmp, bytes: &[u8]) -> Outcome {
    read_path(&t.write("x.zst", bytes))
}

/// The error a damaged file must give: `InvalidData`, naming the file and
/// the frame.
fn assert_damage(e: &io::Error, path: &Path, frame: u64) {
    assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{e}");
    let msg = e.to_string();
    assert!(msg.contains(&*path.to_string_lossy()), "{msg}");
    assert!(msg.contains(&format!("zstd frame {frame}:")), "{msg}");
}

fn decoded(o: Outcome) -> Vec<u8> {
    match o {
        Outcome::Read(v) => v,
        other => panic!("expected the file to read: {other:?}"),
    }
}

fn failed(o: Outcome) -> io::Error {
    match o {
        Outcome::Failed(e) => e,
        other => panic!("expected a read error: {other:?}"),
    }
}

#[test]
fn the_fixture_reads_and_the_test_frames_match_zstd() {
    let (zst, plain) = fixture();
    let t = Tmp::new("fixture");
    assert_eq!(decoded(read_bytes(&t, &zst)), plain);
    // The checksum `zstd` stored is the low half of XXH64, as the frames
    // built here write it.
    let stored = u32::from_le_bytes(zst[zst.len() - 4..].try_into().unwrap());
    assert_eq!(stored, frames::low32(xxh64(&plain)));
    assert_eq!(decoded(read_bytes(&t, &frame(&plain, Check::Good))), plain);
    assert_eq!(decoded(read_bytes(&t, &frame(b"", Check::Good))), b"");
}

/// N1: 29 of 60 single-bit flips used to decode silently to other bytes.
/// Every flip of every bit must now fail, or (where zstd cannot tell, as in
/// an unused header bit) decode to the same bytes.
#[test]
fn every_single_bit_flip_fails_or_decodes_identically() {
    let (zst, plain) = fixture();
    let t = Tmp::new("flips");
    let path = t.0.join("x.zst");
    let (mut failed_open, mut failed_read, mut same) = (0, 0, 0);
    for i in 0..zst.len() {
        for bit in 0..8 {
            let mut d = zst.clone();
            d[i] ^= 1 << bit;
            std::fs::write(&path, &d).unwrap();
            match read_path(&path) {
                Outcome::Read(v) => {
                    assert!(v == plain, "byte {i} bit {bit}: decoded to other bytes");
                    same += 1;
                }
                Outcome::Open(e) => {
                    let NodeError::Io(e) = e else {
                        panic!("byte {i} bit {bit}: {e}")
                    };
                    assert_damage(&e, &path, 1);
                    failed_open += 1;
                }
                Outcome::Failed(e) => {
                    assert_eq!(
                        e.kind(),
                        io::ErrorKind::InvalidData,
                        "byte {i} bit {bit}: {e}"
                    );
                    assert!(e.to_string().contains("zstd frame"), "{e}");
                    failed_read += 1;
                }
            }
        }
    }
    println!("flips: open errors {failed_open}, read errors {failed_read}, identical {same}");
    assert!(failed_read > zst.len() * 6, "{failed_read}");
}

/// N2: `pzstd` and `cat a.zst b.zst` write several frames; all are read.
#[test]
fn every_frame_is_read() {
    let (zst, plain) = fixture();
    let t = Tmp::new("frames");
    let two = [zst.clone(), zst.clone()].concat();
    assert_eq!(decoded(read_bytes(&t, &two)), [&plain[..], &plain].concat());
    let mixed = [
        zst.clone(),
        frame(b"raw\n", Check::Good),
        frame(b"", Check::Good),
        frame(b"unchecked\n", Check::None),
        zst,
    ]
    .concat();
    assert_eq!(
        decoded(read_bytes(&t, &mixed)),
        [&plain[..], b"raw\n", b"unchecked\n", &plain].concat()
    );
}

#[test]
fn skippable_frames_are_skipped_before_between_and_after() {
    let (zst, plain) = fixture();
    let t = Tmp::new("skip");
    let file = [
        skippable(b"lead"),
        skippable(b""),
        zst.clone(),
        skippable(&[0xff; 300]),
        zst,
        skippable(b"tail"),
    ]
    .concat();
    assert_eq!(
        decoded(read_bytes(&t, &file)),
        [&plain[..], &plain].concat()
    );
    // A skippable frame cut short is damage.
    let mut cut = [frame(b"a\n", Check::Good), skippable(b"payload")].concat();
    cut.truncate(cut.len() - 3);
    let path = t.write("cut.zst", &cut);
    assert_damage(&failed(read_path(&path)), &path, 2);
}

#[test]
fn bytes_after_the_last_frame_are_an_error() {
    let (zst, _) = fixture();
    let t = Tmp::new("junk");
    for junk in [&b"junk"[..], b"\n", &[0x28], &[0x28, 0xb5, 0x2f], &[0; 8]] {
        let path = t.write("junk.zst", &[&zst[..], junk].concat());
        assert_damage(&failed(read_path(&path)), &path, 2);
    }
}

/// A file cut anywhere fails, at open or on read, as `InvalidData`; only a
/// cut exactly between two frames leaves a complete (shorter) file.
#[test]
fn every_truncation_is_an_error() {
    let (zst, plain) = fixture();
    let t = Tmp::new("cut");
    let path = t.0.join("x.zst");
    let two = [zst.clone(), zst.clone()].concat();
    for cut in 0..two.len() {
        std::fs::write(&path, &two[..cut]).unwrap();
        match read_path(&path) {
            Outcome::Read(v) => {
                assert_eq!(cut, zst.len(), "cut at {cut} read without error");
                assert_eq!(v, plain);
            }
            Outcome::Open(e) => assert!(cut < zst.len(), "cut at {cut}: {e}"),
            Outcome::Failed(e) => {
                assert_damage(&e, &path, if cut < zst.len() { 1 } else { 2 });
            }
        }
    }
}

/// The checksum is compared when the frame's last byte is returned, so a
/// reader that stops right at the end of a frame (or at a multiple of the
/// buffer size) still sees the damage.
#[test]
fn a_read_that_stops_at_the_end_of_a_frame_still_checks_it() {
    let t = Tmp::new("exact");
    for len in [1, 10, 4096, 1 << 17, 1 << 20, (1 << 20) + 1, 2 << 20] {
        let content: Vec<u8> = (0..len)
            .map(|i| b'a' + u8::try_from(i % 23).unwrap())
            .collect();
        let good = t.write("good.zst", &frame(&content, Check::Good));
        let mut buf = vec![0; len];
        let mut r = node::open(&good).unwrap();
        r.read_exact(&mut buf).unwrap();
        assert_eq!(buf, content);
        assert_eq!(r.read(&mut [0; 16]).unwrap(), 0);

        let bad = t.write("bad.zst", &frame(&content, Check::Bad));
        let e = node::open(&bad).unwrap().read_exact(&mut buf).unwrap_err();
        assert_damage(&e, &bad, 1);
        assert!(e.to_string().contains("checksum"), "{e}");

        // The second of two frames: the first reads, the second fails.
        let both = t.write(
            "both.zst",
            &[frame(&content, Check::Good), frame(&content, Check::Bad)].concat(),
        );
        let mut r = node::open(&both).unwrap();
        r.read_exact(&mut buf).unwrap();
        let e = r.read_exact(&mut buf).unwrap_err();
        assert_damage(&e, &both, 2);
        // And it stays failed.
        assert_eq!(
            r.read(&mut buf).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

/// `zstd --no-check` writes no checksum: such a frame is read, unchecked.
#[test]
fn a_frame_without_a_checksum_is_read_unchecked() {
    let t = Tmp::new("nocheck");
    let content = b"{\"block_number\":1}\n";
    assert_eq!(
        decoded(read_bytes(&t, &frame(content, Check::None))),
        content
    );
}

/// The error from a file that must not read: at open for a bad first
/// frame header, on read otherwise.
fn damage(o: Outcome) -> io::Error {
    match o {
        Outcome::Open(NodeError::Io(e)) | Outcome::Failed(e) => e,
        other => panic!("expected an InvalidData error: {other:?}"),
    }
}

/// R3(c): a first frame header that is missing, cut short or not zstd is
/// an `InvalidData` error naming the file and frame 1, as every later
/// frame's is, not a record error. An empty file is one: `zstd -t` says
/// "unexpected end of file".
#[test]
fn a_bad_first_header_is_invalid_data_naming_frame_1() {
    let t = Tmp::new("notzstd");
    let good = frame(b"a\n", Check::Good);
    // The descriptor's reserved bit set (`zstd -t`: "Unsupported frame
    // parameter"); ruzstd ignores it.
    let mut reserved = good.clone();
    reserved[4] |= 0x08;
    for bytes in [
        &b""[..],
        b"hello",
        &[0x28, 0xb5],
        &good[..4],
        &good[..5],
        &reserved,
    ] {
        let path = t.write("x.zst", bytes);
        match node::open(&path) {
            Err(NodeError::Io(e)) => assert_damage(&e, &path, 1),
            Err(e) => panic!("{bytes:x?}: {e}"),
            Ok(_) => panic!("{bytes:x?}: opened"),
        }
    }
    // Skippable frames alone are a file with no data (`zstd -t` passes it).
    assert_eq!(decoded(read_bytes(&t, &skippable(b"x"))), b"");
}

/// A block may decode to 128 KiB at most. This one, of 350 bytes, says to
/// repeat one byte for 6.5 MB, and one of 128 KB could say several GB
/// (RUSTSEC-2026-0344): refused before that much memory is taken. `zstd -t`
/// refuses it too.
#[test]
fn a_block_that_decodes_to_too_much_is_refused() {
    const SEQUENCES: usize = 100;
    // Raw literals, one for each sequence (12-bit size).
    let mut block = (0b0100 | (SEQUENCES << 4)).to_le_bytes()[..2].to_vec();
    block.extend([b'a'; SEQUENCES]);
    // One code for all sequences (RLE tables): 1 literal, offset 1, and a
    // match of 65,539 bytes plus 16 bits.
    block.extend([u8::try_from(SEQUENCES).unwrap(), 0b0101_0100, 1, 2, 52]);
    // 18 zero bits for each sequence, then the bit that ends them.
    let bits = 18 * SEQUENCES;
    block.extend(vec![0; bits / 8]);
    block.push(1 << (bits % 8));
    let head = (block.len() << 3) | 0b101;
    let mut file = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 0x50];
    file.extend(&head.to_le_bytes()[..3]);
    file.extend(&block);
    let t = Tmp::new("bomb");
    let path = t.write("x.zst", &file);
    assert_damage(&damage(read_path(&path)), &path, 1);
}

/// The committed `printf '{"block_number":1}\n' | zstd --zstd=wlog=27`:
/// one frame with a 128 MiB window.
fn wlog27() -> Vec<u8> {
    std::fs::read(format!("{DATA}/wlog27.zst")).unwrap()
}

/// R3(a): `zstd -d` accepts a window up to 2^27 bytes (128 MiB) without
/// `--long`, in any frame. ruzstd took it as the first frame but refused
/// it (over its 100 MiB) as a later one.
#[test]
fn a_128_mib_window_reads_in_every_frame() {
    let t = Tmp::new("w128");
    let (zst, plain) = fixture();
    let one = wlog27();
    assert_eq!(one[5], 0x88, "window descriptor 2^27");
    let line = b"{\"block_number\":1}\n";
    assert_eq!(decoded(read_bytes(&t, &one)), line);
    let file = [zst.clone(), one.clone(), one.clone(), zst].concat();
    assert_eq!(
        decoded(read_bytes(&t, &file)),
        [&plain[..], line, line, &plain].concat()
    );
    // 104 MiB, and a single-segment frame declaring 2^27 bytes.
    let w104 = frame_with(
        b"b\n",
        Check::Good,
        Header {
            window: Some(0x85),
            size: None,
        },
    );
    let file = [frame(b"a\n", Check::Good), w104].concat();
    assert_eq!(decoded(read_bytes(&t, &file)), b"a\nb\n");
}

/// R3(a): a window over 2^27 bytes fails (`zstd -d`: "Window size larger
/// than maximum"), first frame or later.
#[test]
fn a_window_over_128_mib_fails_in_every_frame() {
    let t = Tmp::new("w144");
    let big = [
        Header {
            window: Some(0x89),
            size: None,
        },
        Header {
            window: None,
            size: Some((1 << 27) + 1),
        },
    ];
    for h in big {
        let f = frame_with(b"a\n", Check::Good, h);
        let path = t.write("first.zst", &f);
        let e = damage(read_path(&path));
        assert_damage(&e, &path, 1);
        assert!(e.to_string().contains("window"), "{e}");
        let path = t.write("second.zst", &[frame(b"a\n", Check::Good), f].concat());
        let e = damage(read_path(&path));
        assert_damage(&e, &path, 2);
        assert!(e.to_string().contains("window"), "{e}");
    }
}

/// R3(b): a frame that declares its content size must decode to exactly
/// that many bytes (`zstd -t`: "Data corruption detected"), even with a
/// right checksum.
#[test]
fn a_declared_content_size_must_match() {
    let t = Tmp::new("fcs");
    let content = b"{\"block_number\":1}\n";
    let len = content.len() as u64;
    let sized = |window, size| Header { window, size };
    for hdr in [
        sized(Some(0x50), Some(len)),
        sized(None, Some(len)),
        sized(None, None),
        sized(Some(0x50), Some(300)),
    ] {
        let body: Vec<u8> = if hdr.size == Some(300) {
            vec![b'x'; 300]
        } else {
            content.to_vec()
        };
        for check in [Check::Good, Check::None] {
            let made = frame_with(&body, check, hdr);
            assert_eq!(decoded(read_bytes(&t, &made)), body, "{hdr:?}");
        }
    }
    for hdr in [
        sized(Some(0x50), Some(len + 1)),
        sized(Some(0x50), Some(len - 1)),
        sized(Some(0x50), Some(1 << 20)),
        sized(None, Some(len + 1)),
        sized(None, Some(len - 1)),
        sized(None, Some(0)),
    ] {
        for check in [Check::Good, Check::None] {
            let made = frame_with(content, check, hdr);
            for (file, at) in [
                (made.clone(), 1),
                ([frame(b"a\n", check), made].concat(), 2),
            ] {
                let path = t.write("x.zst", &file);
                let e = failed(read_path(&path));
                assert_damage(&e, &path, at);
                // ruzstd itself refuses a block larger than a single
                // segment's declared size.
                let e = e.to_string();
                assert!(
                    e.contains("content size") || e.contains("DecompressedSizeTooLarge"),
                    "{hdr:?}: {e}"
                );
            }
        }
    }
    // Too many bytes fail before any byte past the declared size is
    // returned.
    let made = frame_with(content, Check::None, sized(Some(0x50), Some(4)));
    let mut r = node::open(t.write("x.zst", &made)).unwrap();
    let mut got = Vec::new();
    let e = r.read_to_end(&mut got).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
    assert!(got.len() <= 4, "{got:?}");
}

/// Every file above, given to the reference `zstd -t`: it must accept
/// exactly the files this reader accepts. Skipped (with a note) when
/// `zstd` is not installed.
#[test]
fn zstd_t_agrees() {
    let Ok(version) = std::process::Command::new("zstd").arg("--version").output() else {
        println!("zstd not installed: skipped");
        return;
    };
    assert!(version.status.success());
    let t = Tmp::new("ref");
    let (zst, _) = fixture();
    let hdr = |window, size| Header { window, size };
    let line = b"{\"block_number\":1}\n";
    let len = line.len() as u64;
    let first = frame(b"a\n", Check::Good);
    let mut cases: Vec<(&str, Vec<u8>)> = vec![
        ("fixture", zst.clone()),
        ("wlog27", wlog27()),
        ("fixture+wlog27", [zst.clone(), wlog27()].concat()),
        ("wlog27x2", [wlog27(), wlog27()].concat()),
        ("skippable only", skippable(b"x")),
        ("empty", vec![]),
        ("hello", b"hello".to_vec()),
        ("magic", first[..4].to_vec()),
        ("cut header", first[..5].to_vec()),
        ("trailing junk", [&zst[..], b"junk"].concat()),
        ("bad checksum", frame(line, Check::Bad)),
        ("reserved bit", {
            let mut made = frame(line, Check::Good);
            made[4] |= 0x08;
            made
        }),
    ];
    for (name, hd) in [
        ("w104", hdr(Some(0x85), None)),
        ("w128", hdr(Some(0x88), None)),
        ("w144", hdr(Some(0x89), None)),
        ("ss 2^27+1", hdr(None, Some((1 << 27) + 1))),
        ("fcs ok", hdr(Some(0x50), Some(len))),
        ("fcs +1", hdr(Some(0x50), Some(len + 1))),
        ("fcs -1", hdr(Some(0x50), Some(len - 1))),
        ("ss ok", hdr(None, None)),
        ("ss +1", hdr(None, Some(len + 1))),
        ("ss -1", hdr(None, Some(len - 1))),
        ("ss 0", hdr(None, Some(0))),
    ] {
        for check in [Check::Good, Check::None] {
            let made = frame_with(line, check, hd);
            cases.push((name, made.clone()));
            cases.push((name, [first.clone(), made].concat()));
        }
    }
    for (name, bytes) in cases {
        let path = t.write("x.zst", &bytes);
        let reference = std::process::Command::new("zstd")
            .args(["-t", "-q"])
            .arg(&path)
            .output()
            .unwrap()
            .status
            .success();
        let ours = matches!(read_path(&path), Outcome::Read(_));
        assert_eq!(ours, reference, "{name}: {bytes:02x?}");
    }
}

fn block(b: u64, t: u64) -> String {
    format!(
        r#"{{"local_time":"x","block_time":"2026-12-16T00:00:{t:02}.5","block_number":{b},"events":[]}}"#
    )
}

/// Empty-book checkpoints at `heights` in `dir`.
fn checkpoints(t: &Tmp, heights: &[u64]) -> Vec<PathBuf> {
    heights
        .iter()
        .map(|h| t.write(&format!("{h:06}.json"), br#"[["SOL",[[],[]]]]"#))
        .collect()
}

/// A window that ends inside the first frame still reads the file to its
/// end, so a damaged last frame fails the load (review objection).
#[test]
fn a_window_ending_before_a_damaged_last_frame_fails() {
    let t = Tmp::new("tail");
    let lines: Vec<String> = (101..=110).map(|b| block(b, b - 100)).collect();
    let fills = t.write("fills", (lines.join("\n") + "\n").as_bytes());
    let cks = checkpoints(&t, &[100, 103]);
    let sol = Market::perp("SOL", 2);
    let to_103 = Window {
        from_block: None,
        to_block: Some(103),
    };
    for check in [Check::Good, Check::Bad] {
        let bytes = [
            frames_of_lines(&lines[..5], &[], Check::Good),
            frames_of_lines(&lines[5..], &[], check),
        ]
        .concat();
        let diffs = t.write("diffs.zst", &bytes);

        let mut out = Vec::new();
        let read = WindowReader::new([&diffs], 101, 103).read_to_end(&mut out);
        let named = NodeFiles {
            diffs: vec![diffs.clone()],
            fills: vec![fills.clone()],
            checkpoints: cks.clone(),
            ..NodeFiles::default()
        };
        let loads = [
            named.load(&sol, to_103),
            named.load(&sol, Window::default()),
        ];
        if check == Check::Good {
            read.unwrap();
            for l in loads {
                l.unwrap().verify(ReplayConfig::default()).unwrap();
            }
        } else {
            assert_damage(&read.unwrap_err(), &diffs, 2);
            for l in loads {
                let e = l.unwrap_err().to_string();
                assert!(e.contains("checksum"), "{e}");
            }
        }
    }
}
