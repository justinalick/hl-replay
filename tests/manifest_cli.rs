//! `hyperghost manifest` on the test vector, the bundled fixtures, and the
//! differences it exists to find (docs/manifest.md).

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sha2::{Digest, Sha256};

const VECTOR: &str = "tests/fixtures/block_manifest";

// The same constants are in tests/block_manifest.rs and
// python/tests/test_block_manifest.py.
const SOL_SHA256: &str = "5abd023ebf78b0f1f55458dce950d535fe2467d4f785caa5d0f6d020cf6f8574";
const GOLD_SHA256: &str = "db39d4e3f6d6139ce5711e72bd14f65980eb36a292d021fb84e4ed555f8f79bd";

fn run<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .arg("manifest")
        .args(args)
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8(b.to_vec()).unwrap()
}

fn sha256(path: &Path) -> String {
    Sha256::digest(std::fs::read(path).unwrap())
        .iter()
        .fold(String::new(), |mut s, b| {
            write!(s, "{b:02x}").unwrap();
            s
        })
}

/// The vector's inputs, with `diffs` in place of its own if given.
fn vector(diffs: Option<&Path>) -> Vec<String> {
    let f = |name: &str| format!("{VECTOR}/{name}");
    let diffs = diffs.map_or(f("diffs.jsonl"), |p| p.display().to_string());
    [
        "--market",
        "TEST=2",
        "--diffs",
        &diffs,
        "--fills",
        &f("fills.jsonl"),
        "--statuses",
        &f("statuses.jsonl"),
        "--checkpoint",
        &format!("100={}", f("checkpoint_100.json")),
        "--checkpoint",
        &format!("106={}", f("checkpoint_106.json")),
    ]
    .map(String::from)
    .to_vec()
}

fn write_to(out: &Path, inputs: Vec<String>) -> Output {
    let mut args = vec!["write".into(), "--out".into(), out.display().to_string()];
    args.extend(inputs);
    run(&args)
}

fn compare(a: &Path, b: &Path) -> (Option<i32>, String) {
    let out = run(&[Path::new("compare"), a, b]);
    (out.status.code(), text(&out.stdout) + &text(&out.stderr))
}

/// The vector's diffs after `edit(lines)`, in a new file.
fn edited(dir: &Path, edit: impl FnOnce(&mut Vec<String>)) -> PathBuf {
    let mut lines: Vec<String> = std::fs::read_to_string(format!("{VECTOR}/diffs.jsonl"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    edit(&mut lines);
    let path = dir.join("diffs.jsonl");
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    path
}

#[test]
fn vector_gives_the_published_file_plain_and_compressed() {
    let tmp = tempfile::tempdir().unwrap();
    let want = Path::new(VECTOR).join("manifest.jsonl");
    let out = tmp.path().join("m.jsonl");
    let o = write_to(&out, vector(None));
    assert!(o.status.success(), "{o:?}");
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(&want).unwrap());
    let gz = tmp.path().join("m.jsonl.gz");
    assert!(write_to(&gz, vector(None)).status.success());
    let (code, said) = compare(&want, &gz);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("not compared: diffs of 1 blocks, missing in both files"));
    assert!(said.contains("not compared: the book after 2 blocks"));
    // Nothing is left behind.
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 2);
}

#[test]
fn fixture_directories_give_the_reference_files() {
    let tmp = tempfile::tempdir().unwrap();
    for (dir, market, sha) in [
        ("tests/fixtures/node", "SOL", SOL_SHA256),
        ("tests/fixtures/node_hip3", "xyz:GOLD=4", GOLD_SHA256),
    ] {
        let out = tmp.path().join("m.jsonl");
        let o = write_to(&out, [dir, "--market", market].map(String::from).to_vec());
        assert!(o.status.success(), "{o:?}");
        assert!(text(&o.stdout).contains("book known after 10000, matched 1 later"));
        assert_eq!(sha256(&out), sha, "{market}");
    }
}

#[test]
fn a_dropped_block_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    let diffs = edited(tmp.path(), |l| drop(l.remove(1)));
    let b = tmp.path().join("b.jsonl");
    assert!(write_to(&b, vector(Some(&diffs))).status.success());
    let (code, said) = compare(&Path::new(VECTOR).join("manifest.jsonl"), &b);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("first difference: block 102\n  diffs: missing in B\n"));
    assert!(said.contains("  coverage: 102\n"));
}

#[test]
fn two_swapped_events_are_named() {
    let tmp = tempfile::tempdir().unwrap();
    let diffs = edited(tmp.path(), |l| {
        let mut v: serde_json::Value = serde_json::from_str(&l[0]).unwrap();
        v["events"].as_array_mut().unwrap().swap(0, 1);
        l[0] = v.to_string();
    });
    let b = tmp.path().join("b.jsonl");
    assert!(write_to(&b, vector(Some(&diffs))).status.success());
    let (code, said) = compare(&Path::new(VECTOR).join("manifest.jsonl"), &b);
    assert_eq!(code, Some(1), "{said}");
    // The two adds are on different sides, so the book is the same.
    assert!(said.contains(
        "first difference: block 101\n  diffs: 2 events in both, contents or order differ\n\
         1 blocks differ"
    ));
}

/// Another reader that puts order 13 at the back of its level instead of in
/// front of order 11: the same diffs and a wrong queue.
#[test]
fn one_order_moved_in_its_queue_is_named() {
    let level = |t: &str| {
        let h = Sha256::digest(t.as_bytes());
        u128::from_be_bytes(h[..16].try_into().unwrap())
    };
    let book = |bids: &str| {
        format!(
            "{:032x}",
            level(bids)
                .wrapping_add(level("hlbm1 level TEST A 100\n12 3\n"))
                .wrapping_add(level("hlbm1 level TEST A 100.5\n14 4\n"))
        )
    };
    let right = book("hlbm1 level TEST B 99.5\n10 2\n13 1\n11 1.5\n");
    let wrong = book("hlbm1 level TEST B 99.5\n10 2\n11 1.5\n13 1\n");
    let a = Path::new(VECTOR).join("manifest.jsonl");
    let file = std::fs::read_to_string(&a).unwrap();
    assert!(file.contains(&right));
    let tmp = tempfile::tempdir().unwrap();
    let b = tmp.path().join("b.jsonl");
    std::fs::write(&b, file.replace(&right, &wrong)).unwrap();
    let (code, said) = compare(&a, &b);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains(
        "first difference: block 101\n  book: 5 orders on 3 levels in A, 5 on 3 in B; \
         sizes, prices or queue order differ\n  same diffs, different book"
    ));
}

#[test]
fn repeats_are_one_block_and_contradictions_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("m.jsonl");
    let repeat = edited(tmp.path(), |l| {
        let again = l[0].replace("2026-01-01T00:00:01", "2026-01-01T00:00:09");
        l.insert(2, again);
    });
    assert!(write_to(&out, vector(Some(&repeat))).status.success());
    assert_eq!(
        std::fs::read(&out).unwrap(),
        std::fs::read(format!("{VECTOR}/manifest.jsonl")).unwrap()
    );
    std::fs::remove_file(&out).unwrap();

    let time_104 = r#""block_time":"2026-01-01T00:00:00.4","block_number":104"#;
    for (edit, why) in [
        (
            Box::new(|l: &mut Vec<String>| l.insert(2, l[0].replace("99.5", "99.4")))
                as Box<dyn FnOnce(&mut Vec<String>)>,
            "line 3: two different copies of block 101",
        ),
        (
            Box::new(|l| l.swap(0, 1)),
            "line 2: block 101 comes after block 102",
        ),
        (
            Box::new(|l| l[1] = l[1].replace("3.0", "2.5")),
            "line 2: block 102: ",
        ),
        (
            Box::new(|l| l[0] = l[0].replace("00:00.1", "00:00.15")),
            "block 101: the streams give different block times",
        ),
        (
            // Block 104 is there after all, without the cancel of order 11
            // that the next checkpoint shows.
            Box::new(|l| {
                l.insert(3, format!(r#"{{{time_104},"events":[]}}"#));
                l[4] = l[4].replace(r#""remove""#, r#"{"update":{"origSz":"1.5","newSz":"1"}}"#);
            }),
            "the book after block 106 differs from its checkpoint",
        ),
        (
            Box::new(|l| {
                l[5] = l[5].replace(r#""block_number":107"#, r#""block_number":99000107"#);
            }),
            "a wrong range or a damaged block number",
        ),
        (Box::new(|l| l[5].truncate(120)), "line 6: "),
    ] {
        let diffs = edited(tmp.path(), edit);
        let o = write_to(&out, vector(Some(&diffs)));
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{why}: {err}");
        assert!(err.contains(why), "{why}: {err}");
        assert!(!out.exists(), "{why}: a file was written");
    }
}

#[test]
fn damaged_manifests_are_not_compared() {
    let good = Path::new(VECTOR).join("manifest.jsonl");
    let file = std::fs::read_to_string(&good).unwrap();
    let lines: Vec<&str> = file.split_inclusive('\n').collect();
    let tmp = tempfile::tempdir().unwrap();
    let bad = tmp.path().join("bad.jsonl");
    for (content, why) in [
        (lines[..7].concat(), "ends before block 107"),
        (lines[..3].concat(), "ends before block 103"),
        (lines[1..].concat(), "not a block manifest"),
        (String::new(), "not a block manifest"),
        (file.clone() + lines[7], "goes on after block 107"),
        (file.replacen(lines[2], "", 1), "it is block 103"),
        (
            file.replace(r#""version":1"#, r#""version":2"#),
            "version 2, not 1",
        ),
        (file.replace("TEST", "OTHER"), "A is TEST, B is OTHER"),
        (file.replace(r#""events":2,"#, ""), "missing field `events`"),
    ] {
        std::fs::write(&bad, content).unwrap();
        let (code, said) = compare(&good, &bad);
        assert_eq!(code, Some(2), "{why}: {said}");
        assert!(said.contains(why), "{why}: {said}");
    }
}

#[test]
fn show_prints_the_hashed_text() {
    let show = |block: &str, more: &[&str]| {
        let mut args = vec!["show".to_owned(), block.into()];
        args.extend(vector(None));
        args.extend(more.iter().map(|s| (*s).to_owned()));
        let o = run(&args);
        assert!(o.status.success(), "{o:?}");
        text(&o.stdout)
    };
    assert_eq!(
        show("102", &[]),
        "# diffs: 1 events\nhlbm1 diffs TEST 102\nupdate 12 A 100 3 2.25\n\
         # fills: 2 events\nhlbm1 fills TEST 102\n\
         fill 15 B 100 0.75 taker 9001\nfill 12 A 100 0.75 maker 9001\n\
         # statuses: 0 events\nhlbm1 statuses TEST 102\n\
         # book: levels this block changed\nhlbm1 level TEST A 100\n12 2.25\n"
    );
    assert!(show("104", &[]).starts_with("# diffs: missing\n# fills: 0 events\n"));
    assert!(show("104", &[]).ends_with("# book: unknown\n"));
    // Best price first, bids first.
    let whole = show("101", &["--whole-book"]);
    let levels: Vec<&str> = whole
        .lines()
        .filter(|l| l.contains("level"))
        .skip(1)
        .collect();
    assert_eq!(
        levels,
        [
            "hlbm1 level TEST B 99.5",
            "hlbm1 level TEST A 100",
            "hlbm1 level TEST A 100.5"
        ]
    );
}

#[test]
fn usage_errors_exit_2() {
    let v = vector(None);
    let codes: BTreeSet<_> = [
        vec![],
        vec!["read"],
        vec!["compare", "one"],
        vec!["write", "tests/fixtures/node", "--market", "SOL"],
        vec!["write", "tests/fixtures/node", "--out", "x"],
        vec!["show", "--market", "SOL"],
        [
            &["write", "tests/fixtures/node", "--out", "x"],
            &v.iter().map(String::as_str).collect::<Vec<_>>()[..],
        ]
        .concat(),
    ]
    .iter()
    .map(|a| run(a).status.code())
    .collect();
    assert_eq!(codes, BTreeSet::from([Some(2)]));
    assert!(text(&run(&["--help"]).stdout).contains("hyperghost manifest compare"));
}
