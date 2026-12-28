//! Audit of main after 0.10.1: the node reader, the checkpoint check and
//! `hyperghost check`. Each test failed before the fix in the same commit,
//! except `checked_and_correct`, which pins behaviour the audit found
//! right, and one ignored test of `WindowReader` that is still open.

use std::path::PathBuf;

use hyperghost::check::{Stream, WindowReader, check};
use hyperghost::node::{NodeReader, verified_replay};
use hyperghost::replay::ReplayConfig;
use hyperghost::{Class, EventKind, RemoveReason, Scale};

fn line(b: u64, events: &str) -> String {
    format!(
        r#"{{"local_time":"2026-12-16T00:10:00.5","block_time":"2026-12-16T00:{:02}:{:02}.5","block_number":{b},"events":[{}]}}"#,
        (b / 60) % 60,
        b % 60,
        events.replace('\n', " ")
    )
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p =
            std::env::temp_dir().join(format!("hyperghost-audit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn hour(&self, kind: &str, hour: u32, lines: &[String]) -> PathBuf {
        let d = self.0.join(format!("node_{kind}_by_block/hourly/20261216"));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(hour.to_string());
        let mut body = lines.join("\n");
        body.push('\n');
        std::fs::write(&p, body).unwrap();
        p
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `scheduledCancel` is the node's status for an order removed by a
/// scheduled cancel (DESIGN.md 2.2, status id 10). DESIGN.md section 5:
/// "`canceled` and `scheduledCancel` are cancels the owner asked for";
/// `Class::Lead` is "scheduled cancels and TWAP slice executions". With
/// statuses read, its remove must not come out as unexplained.
#[test]
fn a_scheduled_cancel_status_explains_its_remove() {
    let statuses = line(
        101,
        r#"{"time":"2026-12-16T00:01:41.5","user":"0xa","status":"scheduledCancel","order":{"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":1,"timestamp":1,"reduceOnly":false,"orderType":"Limit","origSz":"1.0","tif":"Alo"}}"#,
    );
    let diffs = line(
        101,
        r#"{"user":"0xa","oid":1,"coin":"SOL","side":"B","px":"10.0","raw_book_diff":"remove"}"#,
    );
    let fills = line(101, "");
    let d = NodeReader::new("SOL", Scale::perp(2))
        .statuses(statuses.as_bytes())
        .unwrap()
        .read(diffs.as_bytes(), fills.as_bytes())
        .unwrap();
    let e = d.events[0];
    println!("{:?} class {:?}, report {:?}", e.kind, e.class, d.report);
    assert_eq!(
        (e.kind, d.report.removes_unexplained),
        (
            EventKind::Remove {
                reason: RemoveReason::Cancel
            },
            0
        ),
        "a remove with a scheduledCancel status is a cancel the statuses explain"
    );
    assert_eq!(e.class, Class::Lead, "the exchange runs scheduled cancels");
}

/// A checkpoint file can carry any height (`{"height": .., "books": ..}`).
/// One at `u64::MAX` cannot seed anything: `verified_replay` must refuse
/// it with a `seed` violation, as `source::pick` does, not overflow.
#[test]
fn a_seed_at_the_highest_height_is_refused_without_a_panic() {
    let ck = hyperghost::node::read_checkpoint(
        &br#"{"height":18446744073709551615,"books":[["SOL",[[],[]]]]}"#[..],
        "SOL",
        Scale::perp(2),
        None,
    )
    .unwrap();
    let data = NodeReader::new("SOL", Scale::perp(2))
        .read(line(0, "").as_bytes(), line(0, "").as_bytes())
        .unwrap();
    // Panicked here before the fix (`seed.height + 1`).
    let v = verified_replay(&data, &[ck], ReplayConfig::default())
        .map(|_| ())
        .expect_err("a replay seeded at u64::MAX was verified");
    assert_eq!(v.check, "seed");
}

fn check_dir(name: &str, blocks: &[u64]) -> (Dir, hyperghost::check::CheckReport) {
    let dir = Dir::new(name);
    let lines: Vec<String> = blocks.iter().map(|&b| line(b, "")).collect();
    dir.hour("raw_book_diffs", 0, &lines);
    dir.hour("fills", 0, &lines);
    let r = check(&dir.0).unwrap();
    (dir, r)
}

/// A node that restarts twice from the same saved state (a crash loop,
/// node issue 160) rewinds twice: 1..=10, then 5 and 6 again, then 5..=12.
/// Both rewinds are "a block number lower than or equal to one already
/// read" and both must be counted and listed.
#[test]
fn a_second_rewind_before_catching_up_is_counted() {
    let blocks: Vec<u64> = (1..=10).chain(5..=6).chain(5..=12).collect();
    let (_dir, r) = check_dir("double-rewind", &blocks);
    let s = r
        .streams
        .iter()
        .find(|s| s.stream == Stream::Diffs)
        .unwrap();
    println!("{}", r.to_text());
    assert_eq!(s.repeats, 8);
    assert_eq!(
        (s.rewind_count, s.files[0].rewinds),
        (2, 2),
        "two restarts, two rewinds: {:?}",
        s.rewinds
    );
}

/// Blocks 3 and 4 written late (after 5) repeat nothing: no block appears
/// twice. `StreamReport::repeats` is "lines repeating a block already
/// read", so it is 0, and no note may say that repeated blocks "matched
/// their earlier copy" when no copy was compared.
#[test]
fn blocks_written_late_are_not_repeats() {
    let (_dir, r) = check_dir("late-blocks", &[1, 2, 5, 3, 4, 6]);
    let s = r
        .streams
        .iter()
        .find(|s| s.stream == Stream::Diffs)
        .unwrap();
    println!("{}", r.to_text());
    assert_eq!(s.blocks, 6);
    assert!(
        !r.notes
            .iter()
            .any(|n| n.contains("matched its earlier copy")),
        "no block has two copies, yet: {:?}",
        r.notes
    );
    assert_eq!(s.repeats, 0, "no block was read twice");
}

/// `WindowReader::ran_out` is "the first block of the window the files do
/// not hold". Here the files hold block 7 (before block 6): the window
/// 5..=7 is complete, or at worst an out-of-order error, never "ran out".
#[test]
fn window_reader_does_not_report_a_held_block_as_ran_out() {
    let dir = Dir::new("late-window");
    let lines: Vec<String> = [5, 7, 6].iter().map(|&b| line(b, "")).collect();
    let p = dir.hour("raw_book_diffs", 0, &lines);
    let mut r = WindowReader::new([&p], 5, 7).into_buf_read();
    let mut s = String::new();
    let res = std::io::Read::read_to_string(&mut r, &mut s);
    println!("{res:?} ran_out {:?}", r.get_ref().ran_out());
    assert_eq!(r.get_ref().ran_out(), None, "block 7 is in the file");
    // It is an error that names the block and the order, after the blocks
    // in order were passed; the reader does not reorder.
    let err = res.unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    let err = err.to_string();
    assert!(
        err.contains("block 7 is in the files only before block 6"),
        "{err}"
    );
    assert_eq!(s, format!("{}\n{}\n", lines[0], lines[2]));

    // Files that do end early still say so, and a missing block with a
    // later one held is still a gap.
    let lines: Vec<String> = [5, 6].iter().map(|&b| line(b, "")).collect();
    let p = dir.hour("raw_book_diffs", 0, &lines);
    let mut r = WindowReader::new([&p], 5, 7).into_buf_read();
    assert!(std::io::Read::read_to_string(&mut r, &mut String::new()).is_err());
    assert_eq!(r.get_ref().ran_out(), Some(7));
    let lines: Vec<String> = [5, 8, 6].iter().map(|&b| line(b, "")).collect();
    let p = dir.hour("raw_book_diffs", 0, &lines);
    let mut r = WindowReader::new([&p], 5, 8).into_buf_read();
    let err = std::io::Read::read_to_string(&mut r, &mut String::new())
        .unwrap_err()
        .to_string();
    assert!(err.contains("block 7 is missing"), "{err}");
    assert_eq!(r.get_ref().ran_out(), None);
}

/// `hyperghost check` and the loader must read the same height from a
/// checkpoint's name. Both document "the last run of at least six digits"
/// (`check::height_in_name`, `source::height_in_name`); for a name with a
/// date before the height the loader reads 1000000, so `check` must too.
#[test]
fn check_reads_the_height_the_loader_reads_from_a_checkpoint_name() {
    let dir = Dir::new("ck-name");
    let lines: Vec<String> = (1_000_001..=1_000_004).map(|b| line(b, "")).collect();
    dir.hour("raw_book_diffs", 0, &lines);
    dir.hour("fills", 0, &lines);
    let names = [
        "20261216_1000000_l4_checkpoint.json",
        "20261216_1000004_l4_checkpoint.json",
    ];
    for n in names {
        std::fs::write(dir.0.join(n), r#"[["SOL",[[],[]]]]"#).unwrap();
    }
    let loader: Vec<Option<u64>> = names
        .iter()
        .map(|n| hyperghost::source::height_in_name(std::path::Path::new(n)))
        .collect();
    assert_eq!(loader, [Some(1_000_000), Some(1_000_004)]);
    let r = check(&dir.0).unwrap();
    println!("{}", r.to_text());
    let seen: Vec<Option<u64>> = r.checkpoints.iter().map(|c| c.height).collect();
    assert_eq!(seen, loader, "check and the loader disagree on the heights");
    assert_eq!(r.windows.len(), 1);
}

/// `NodeReader::statuses`: "a selected block (inside `blocks`) must come
/// once". The statuses file has a line for every block, as the fills file
/// does, so a block with no line means lost statuses (a stalled writer,
/// node issue 154). Here block 102 held the `open` of GTC order 7: without
/// it the reader must refuse, as it does for a missing fills line, not
/// read order 7 as post-only.
#[test]
fn a_gap_in_the_statuses_is_an_error() {
    let st = |b: u64, ev: &str| line(b, ev);
    let open7 = r#"{"time":"t","user":"0xa","status":"open","order":{"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":7,"tif":"Gtc"}}"#;
    let add7 = r#"{"user":"0xa","oid":7,"coin":"SOL","side":"B","px":"10.0","raw_book_diff":{"new":{"sz":"1.0"}}}"#;
    let diffs = [line(101, ""), line(102, add7), line(103, "")].join("\n");
    let fills = [line(101, ""), line(102, ""), line(103, "")].join("\n");
    let read = |statuses: &[String]| {
        NodeReader::new("SOL", Scale::perp(2))
            .blocks(Some(101), Some(103))
            .statuses(statuses.join("\n").as_bytes())
            .and_then(|r| r.read(diffs.as_bytes(), fills.as_bytes()))
    };
    // Complete statuses: order 7 is GTC, a taker-class add.
    let whole = read(&[st(101, ""), st(102, open7), st(103, "")]).unwrap();
    assert_eq!(whole.events[0].class, Class::Taker);
    assert_eq!(whole.report.adds_tif_guessed, 0);
    // Block 102 lost from the statuses.
    match read(&[st(101, ""), st(103, "")]) {
        Err(e) => println!("refused: {e}"),
        Ok(d) => panic!(
            "statuses without block 102 were accepted: order 7 read as {:?}, {} tif guessed",
            d.events[0].class, d.report.adds_tif_guessed
        ),
    }
}

/// Things checked and found correct (these pass).
#[test]
fn checked_and_correct() {
    let read = |diffs: &str, fills: &str| {
        NodeReader::new("xyz:GOLD", Scale::perp(2))
            .read(line(101, diffs).as_bytes(), line(101, fills).as_bytes())
    };
    let add = |sz: &str, px: &str| {
        format!(
            r#"{{"user":"u","oid":5,"coin":"xyz:GOLD","side":"B","px":"{px}","raw_book_diff":{{"new":{{"sz":"{sz}"}}}}}}"#
        )
    };
    // Numbers: negative, exponent, too many decimals, overflow are errors.
    for (sz, px) in [
        ("-1", "10"),
        ("1e2", "10"),
        ("1.001", "10"),
        ("1", "10.00001"),
        ("1", "-10"),
        ("99999999999999999999", "10"),
        ("1", "99999999999999999999"),
        ("184467440737095516.16", "10"),
        ("", "10"),
        ("1", "+10"),
        (" 1", "10"),
    ] {
        assert!(read(&add(sz, px), "").is_err(), "{sz} {px}");
    }
    assert!(read(&add("1.00000", "10.000000000"), "").is_ok());
    // A partial fill, a second fill of the same size, then a cancel of the
    // same oid in one block; the same oid in another coin is not mixed in.
    let up = |coin: &str, a: &str, b: &str| {
        format!(
            r#"{{"user":"m","oid":4,"coin":"{coin}","side":"A","px":"11.0","raw_book_diff":{{"update":{{"origSz":"{a}","newSz":"{b}"}}}}}}"#
        )
    };
    let diffs = [
        up("xyz:GOLD", "3.0", "2.0"),
        up("SOL", "3.0", "2.0"),
        up("xyz:GOLD", "2.0", "1.0"),
        r#"{"user":"m","oid":4,"coin":"xyz:GOLD","side":"A","px":"11.0","raw_book_diff":"remove"}"#
            .to_owned(),
    ]
    .join(",");
    let fill = |coin: &str, oid: u64, crossed: bool, tid: u64, twap: &str| {
        let side = if crossed { "B" } else { "A" };
        format!(
            r#"["u",{{"coin":"{coin}","px":"11.0","sz":"1.0","side":"{side}","time":1,"oid":{oid},"crossed":{crossed},"tid":{tid},"twapId":{twap}}}]"#
        )
    };
    let fills = [
        fill("xyz:GOLD", 8, true, 1, "null"),
        fill("xyz:GOLD", 4, false, 1, "null"),
        fill("xyz:GOLD", 9, true, 2, "77"),
        fill("xyz:GOLD", 4, false, 2, "null"),
        fill("SOL", 9, true, 3, "null"),
        fill("SOL", 4, false, 3, "null"),
    ]
    .join(",");
    let d = read(&diffs, &fills).unwrap();
    let got: Vec<(EventKind, Class)> = d.events.iter().map(|e| (e.kind, e.class)).collect();
    println!("{got:?}");
    assert_eq!(d.events.len(), 3);
    assert!(matches!(got[0], (EventKind::Fill { .. }, Class::Taker)));
    assert!(matches!(got[1], (EventKind::Fill { .. }, Class::Lead)));
    assert!(matches!(
        got[2],
        (
            EventKind::Remove {
                reason: RemoveReason::Unknown
            },
            Class::Cancel
        )
    ));
    assert_eq!((d.report.fills, d.report.fills_unmatched), (2, 0));
}

/// event.rs, `Class`: "A side effect of an action (... an order the
/// matching engine cancels or clips while running it) carries the action's
/// class"; DESIGN.md section 7: such an order "takes the class of the
/// event before it in the block". A TWAP slice (lead) that passes a
/// resting order of its own user cancels it (`selfTradeCanceled`): that
/// remove is a lead event, and the post-only add after it keeps the block
/// one sorted batch.
#[test]
fn a_system_cancel_takes_the_class_of_the_action_that_caused_it() {
    let statuses = line(
        101,
        r#"{"time":"t","user":"0xa","status":"selfTradeCanceled","order":{"coin":"SOL","side":"A","limitPx":"11.0","sz":"1.0","oid":2,"tif":"Alo"}},
           {"time":"t","user":"0xb","status":"open","order":{"coin":"SOL","side":"B","limitPx":"10.0","sz":"1.0","oid":9,"tif":"Alo"}}"#,
    );
    let diffs = line(
        101,
        r#"{"user":"0xm","oid":4,"coin":"SOL","side":"A","px":"11.0","raw_book_diff":{"update":{"origSz":"3.0","newSz":"2.0"}}},
           {"user":"0xa","oid":2,"coin":"SOL","side":"A","px":"11.0","raw_book_diff":"remove"},
           {"user":"0xb","oid":9,"coin":"SOL","side":"B","px":"10.0","raw_book_diff":{"new":{"sz":"1.0"}}}"#,
    );
    let fills = line(
        101,
        r#"["0xa",{"coin":"SOL","px":"11.0","sz":"1.0","side":"B","time":1,"oid":8,"crossed":true,"tid":1,"twapId":5}],
           ["0xm",{"coin":"SOL","px":"11.0","sz":"1.0","side":"A","time":1,"oid":4,"crossed":false,"tid":1,"twapId":null}]"#,
    );
    let d = NodeReader::new("SOL", Scale::perp(2))
        .statuses(statuses.as_bytes())
        .unwrap()
        .read(diffs.as_bytes(), fills.as_bytes())
        .unwrap();
    let classes: Vec<Class> = d.events.iter().map(|e| e.class).collect();
    assert!(matches!(
        d.events[1].kind,
        EventKind::Remove {
            reason: RemoveReason::SystemCancel(_)
        }
    ));
    let block = hyperghost::replay::next_block(&d.events, 0, 0).unwrap();
    assert_eq!(
        (classes, block.batches),
        (vec![Class::Lead, Class::Lead, Class::Maker], 1)
    );
}

/// The gap check inside `statuses` sees only a hole between two lines.
/// Statuses that start after the diffs, stop before them, or have lines
/// but none in the window lose the same times in force and cancel
/// reasons, so the read must refuse them too. Statuses with no line at
/// all keep their old meaning: none given, order types guessed.
#[test]
fn statuses_missing_at_the_edges_of_the_window_are_an_error() {
    let l = |b: u64| {
        format!(
            r#"{{"local_time":"x","block_time":"2026-12-16T00:00:00.{:03}","block_number":{b},"events":[]}}"#,
            b % 1000
        )
    };
    let blocks = |r: std::ops::RangeInclusive<u64>| r.map(l).collect::<Vec<_>>().join("\n");
    let read = |statuses: &str| {
        let data = blocks(101..=104);
        NodeReader::new("SOL", Scale::perp(2))
            .statuses(statuses.as_bytes())
            .unwrap()
            .read(data.as_bytes(), data.as_bytes())
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    read(&blocks(101..=104)).expect("statuses for every block");
    read(&blocks(100..=105)).expect("statuses wider than the diffs");
    read("").expect("no statuses lines at all count as none given");
    for (name, st) in [
        ("late start", blocks(102..=104)),
        ("early end", blocks(101..=103)),
        ("another hour", blocks(200..=203)),
    ] {
        let e = read(&st).expect_err(name);
        assert!(e.contains("statuses are missing blocks"), "{name}: {e}");
    }
}
