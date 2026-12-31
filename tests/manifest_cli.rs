//! `hyperghost manifest` on the test vector, the bundled fixtures, and the
//! differences it exists to find (docs/manifest.md).

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sha2::{Digest, Sha256};

const VECTOR: &str = "tests/fixtures/block_manifest";

// The same constants are in tests/block_manifest.rs and
// python/tests/test_block_manifest.py.
const SOL_SHA256: &str = "5abd023ebf78b0f1f55458dce950d535fe2467d4f785caa5d0f6d020cf6f8574";
const GOLD_SHA256: &str = "db39d4e3f6d6139ce5711e72bd14f65980eb36a292d021fb84e4ed555f8f79bd";

/// The largest block number there is.
const MAX: &str = "18446744073709551615";
/// A line the node has not finished writing: no newline after it yet.
const UNFINISHED: &str =
    r#"{"block_time":"2026-01-01T00:00:00.8","block_number":108,"events":[{"oid":16,"coin":"TE"#;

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

/// The vector as a node's data directory and a directory of its checkpoints.
fn node_dir(root: &Path) -> (String, String) {
    let (data, ck) = (root.join("data"), root.join("ck"));
    for (stream, file) in [
        ("raw_book_diffs", "diffs"),
        ("fills", "fills"),
        ("order_statuses", "statuses"),
    ] {
        let day = data.join(format!("node_{stream}_by_block/hourly/20260101"));
        std::fs::create_dir_all(&day).unwrap();
        std::fs::copy(format!("{VECTOR}/{file}.jsonl"), day.join("0")).unwrap();
    }
    std::fs::create_dir(&ck).unwrap();
    for h in [100, 106] {
        let name = ck.join(format!("000{h}.json"));
        std::fs::copy(format!("{VECTOR}/checkpoint_{h}.json"), name).unwrap();
    }
    (data.display().to_string(), ck.display().to_string())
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
fn a_line_the_node_is_still_writing_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("m.jsonl");
    let growing = std::fs::read_to_string(format!("{VECTOR}/diffs.jsonl")).unwrap() + UNFINISHED;
    let diffs = tmp.path().join("diffs.jsonl");
    std::fs::write(&diffs, &growing).unwrap();
    let o = write_to(&out, vector(Some(&diffs)));
    assert!(o.status.success(), "{o:?}");
    assert_eq!(
        std::fs::read(&out).unwrap(),
        std::fs::read(format!("{VECTOR}/manifest.jsonl")).unwrap()
    );
    std::fs::remove_file(&out).unwrap();

    // With its newline the line was written whole, and a compressed file is
    // not one the node is writing: there the same line is damage.
    std::fs::write(&diffs, growing.clone() + "\n").unwrap();
    let gz = tmp.path().join("diffs.jsonl.gz");
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(growing.as_bytes()).unwrap();
    std::fs::write(&gz, e.finish().unwrap()).unwrap();
    for damaged in [&diffs, &gz] {
        let o = write_to(&out, vector(Some(damaged)));
        assert_eq!(o.status.code(), Some(2), "{o:?}");
        assert!(text(&o.stderr).contains("line 7: "), "{o:?}");
        assert!(!out.exists());
    }

    // A file that holds nothing else holds no block yet.
    std::fs::write(&diffs, UNFINISHED).unwrap();
    let inputs = ["--market", "TEST=2", "--diffs"].map(String::from);
    let fills = ["--fills".into(), format!("{VECTOR}/fills.jsonl")];
    let o = write_to(
        &out,
        [&inputs[..], &[diffs.display().to_string()], &fills].concat(),
    );
    assert!(o.status.success(), "{o:?}");
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(written.contains(r#""from":101,"to":107,"streams":["diffs","fills"]"#));
}

#[test]
fn the_largest_block_number_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let at = |name: &str| tmp.path().join(name).display().to_string();
    // A file that holds that block alone, and a checkpoint named by it.
    let (only, last) = (at("only.jsonl"), at("last"));
    let line = r#"{"block_time":"2026-01-01T00:00:00.9","block_number":MAX,"events":[]}"#;
    std::fs::write(&only, line.replace("MAX", MAX) + "\n").unwrap();
    let (data, _) = node_dir(tmp.path());
    std::fs::create_dir(&last).unwrap();
    let ck = format!("{VECTOR}/checkpoint_100.json");
    std::fs::copy(&ck, format!("{last}/{MAX}.json")).unwrap();
    let named = format!("{MAX}={ck}");

    let (out, v) = (at("m.jsonl"), vector(None));
    let v: Vec<&str> = v.iter().map(String::as_str).collect();
    let by_file = ["write", "--out", &out, "--market", "TEST=2", "--diffs"];
    for args in [
        [&["write", "--out", &out, "--to", MAX], &v[..]].concat(),
        [&["show", MAX], &v[..]].concat(),
        [&by_file[..], &[only.as_str()]].concat(),
        [&by_file[..], &[v[3], "--checkpoint", &named]].concat(),
        [&by_file[..5], &[&data, "--checkpoints", &last]].concat(),
    ] {
        let o = run(&args);
        let err = text(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {err}");
        assert!(err.contains("a damaged block number"), "{args:?}: {err}");
    }
    assert!(!Path::new(&out).exists());
}

/// The reference script rounds every number to 15 digits, in the book too.
#[test]
fn book_rows_are_rounded_like_event_lines() {
    let tmp = tempfile::tempdir().unwrap();
    let (ck, diffs) = (tmp.path().join("ck.json"), tmp.path().join("diffs.jsonl"));
    let order = r#"{"coin":"TEST","side":"B","limitPx":"99.5","sz":"12345678901.12345","oid":10,"isTrigger":false}"#;
    std::fs::write(&ck, format!(r#"[["TEST",[[{order}],[]]]]"#)).unwrap();
    let event = r#"{"oid":11,"coin":"TEST","side":"A","px":"100.5","raw_book_diff":{"new":{"sz":"98765432109.54321"}}}"#;
    let line = r#"{"block_time":"2026-01-01T00:00:00.1","block_number":101,"events":[EVENT]}"#;
    std::fs::write(&diffs, line.replace("EVENT", event) + "\n").unwrap();
    let inputs = [
        "--market",
        "TEST=5",
        "--diffs",
        &diffs.display().to_string(),
        "--checkpoint",
        &format!("100={}", ck.display()),
    ]
    .map(String::from);

    let show = ["show", "101", "--whole-book"].map(String::from);
    let o = run(&[&show[..], &inputs].concat());
    assert_eq!(
        text(&o.stdout),
        "# diffs: 1 events\nhlbm1 diffs TEST 101\nnew 11 A 100.5 98765432109.5432 -\n\
         # book: every level\nhlbm1 level TEST B 99.5\n10 12345678901.1235\n\
         hlbm1 level TEST A 100.5\n11 98765432109.5432\n"
    );
    let out = tmp.path().join("m.jsonl");
    assert!(write_to(&out, inputs.to_vec()).status.success());
    let start = Sha256::digest(b"hlbm1 level TEST B 99.5\n10 12345678901.1235\n");
    let start = u128::from_be_bytes(start[..16].try_into().unwrap());
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(written.contains(&format!("{start:032x}")), "{written}");
}

#[test]
fn conflicting_manifest_keys_cannot_compare_equal() {
    let good = Path::new(VECTOR).join("manifest.jsonl");
    let file = std::fs::read_to_string(&good).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let bad = tmp.path().join("bad.jsonl");
    for (key, duplicate) in [
        (r#""coin":"TEST""#, r#""coin":"OTHER","coin":"TEST""#),
        (r#""block":101"#, r#""bl\u006fck":104,"block":101"#),
        (r#""diffs":{"#, r#""diffs":null,"diffs":{"#),
        (r#""events":2"#, r#""events":0,"events":2"#),
        (r#""orders":5"#, r#""orders":1,"orders":5"#),
        (r#""version":1"#, r#""note":1,"note":2,"version":1"#),
    ] {
        let changed = file.replacen(key, duplicate, 1);
        assert_ne!(file, changed);
        std::fs::write(&bad, changed).unwrap();
        let (code, said) = compare(&good, &bad);
        assert_eq!(code, Some(2), "{duplicate}: {said}");
        assert!(said.contains("duplicate"), "{said}");
    }
}

/// A later version may name other fields in its header. The reader still
/// says which version it met.
#[test]
fn a_later_manifest_version_is_named() {
    let good = Path::new(VECTOR).join("manifest.jsonl");
    let tmp = tempfile::tempdir().unwrap();
    let later = tmp.path().join("later.jsonl");
    let format = "l4 block manifest";
    std::fs::write(
        &later,
        format!("{{\"format\":\"{format}\",\"version\":99,\"coins\":[\"TEST\"]}}\n"),
    )
    .unwrap();
    let (code, said) = compare(&good, &later);
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("version 99, not"), "{said}");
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
        (
            file.replace(r#""to":107"#, &format!(r#""to":{MAX}"#)),
            "a damaged block number",
        ),
    ] {
        std::fs::write(&bad, content).unwrap();
        let (code, said) = compare(&good, &bad);
        assert_eq!(code, Some(2), "{why}: {said}");
        assert!(said.contains(why), "{why}: {said}");
    }
}

#[test]
fn a_gz_manifest_cut_short_is_a_read_error() {
    let tmp = tempfile::tempdir().unwrap();
    let gz = tmp.path().join("m.jsonl.gz");
    assert!(write_to(&gz, vector(None)).status.success());
    let whole = std::fs::read(&gz).unwrap();
    std::fs::write(&gz, &whole[..whole.len() - 4]).unwrap();
    let (code, said) = compare(&Path::new(VECTOR).join("manifest.jsonl"), &gz);
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("m.jsonl.gz: "), "{said}");
    assert!(!said.contains("goes on after"), "{said}");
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
    // A block at or before the first checkpoint, as `write --from` has it.
    assert_eq!(
        show("100", &["--whole-book"]),
        "# diffs: missing\n# fills: missing\n# statuses: missing\n# book: every level\n\
         hlbm1 level TEST B 99.5\n10 2\n11 1.5\nhlbm1 level TEST A 100\n12 3\n"
    );
    assert!(show("99", &[]).ends_with("# statuses: missing\n# book: unknown\n"));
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

#[test]
fn write_refuses_a_name_compare_could_not_read() {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["m.jsonl.GZ", "m.jsonl.zst", "m.jsonl.lz4"] {
        let out = tmp.path().join(name);
        let o = write_to(&out, vector(None));
        assert_eq!(o.status.code(), Some(2), "{name}: {o:?}");
        assert!(
            text(&o.stderr).contains("name it .jsonl or .jsonl.gz"),
            "{name}: {o:?}"
        );
        assert!(!out.exists(), "{name}: a file was written");
    }
}

#[test]
fn a_directory_of_checkpoints_goes_with_a_data_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("m.jsonl");
    // The vector's market and diffs, and a directory for its checkpoints.
    let mut inputs = vector(None);
    inputs.truncate(4);
    inputs.extend(["--checkpoints", VECTOR].map(String::from));
    let o = write_to(&out, inputs);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(text(&o.stderr).contains("name each checkpoint with --checkpoint"));
    assert!(!out.exists());
}

#[test]
fn a_manifest_saved_beside_the_checkpoints_is_not_a_checkpoint() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, ck) = node_dir(tmp.path());
    let inputs = [&data, "--checkpoints", &ck, "--market", "TEST=2"].map(String::from);
    for name in ["to_000106.jsonl", "to_000106.jsonl.gz"] {
        let out = Path::new(&ck).join(name);
        // The second run finds the first one's file there.
        for _ in 0..2 {
            let o = write_to(&out, inputs.to_vec());
            assert!(o.status.success(), "{name}: {o:?}");
        }
    }
}

#[test]
fn the_warning_says_what_the_book_needs() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("m.jsonl");
    // The vector without its diffs: the checkpoint before the first block
    // is there.
    let mut inputs = vector(None).split_off(4);
    inputs.extend(["--market", "TEST=2"].map(String::from));
    let o = write_to(&out, inputs.clone());
    let warned = text(&o.stderr);
    assert!(
        warned.contains("before block 106; it needs the diffs of block 101"),
        "{warned}"
    );
    inputs.extend(["--from", "103"].map(String::from));
    let o = write_to(&out, inputs);
    let warned = text(&o.stderr);
    assert!(
        warned.contains("before block 106; it needs a checkpoint of the block before"),
        "{warned}"
    );
}
