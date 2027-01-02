//! Publishing verification results should leave a coherent archive.
use hyperghost::extract::{Archive, Input, MANIFEST, Options, extract};
use std::fs;

#[test]
fn archive_record_commits_only_after_publication() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let books = dir.join("books");
    fs::write(&books, r#"[["SOL",[[],[]]]]"#).unwrap();
    let blocks = dir.join("blocks");
    fs::write(&blocks, r#"{"block_number":1,"local_time":"2026-01-01T00:00:02","block_time":"2026-01-01T00:00:01","events":[]}"#).unwrap();
    let input = Input {
        checkpoints: vec![(0, books.clone()), (1, books)],
        diffs: vec![blocks.clone()],
        fills: vec![blocks],
        statuses: vec![],
    };
    let options = Options {
        coins: vec!["SOL".into()],
        sz_decimals: [("SOL".into(), 2)].into(),
        ..Options::default()
    };
    let out = dir.join("out");
    let original = extract(&input, &options, &out).unwrap();
    let mut archive = Archive::open(&out).unwrap();
    let verified = archive.verify(None).unwrap();
    // An existing directory prevents the final rename on every platform.
    let manifest = out.join(MANIFEST);
    let saved = dir.join("saved");
    fs::rename(&manifest, &saved).unwrap();
    fs::create_dir(&manifest).unwrap();
    assert!(archive.record(verified.clone()).is_err());
    fs::remove_dir(&manifest).unwrap();
    fs::rename(&saved, &manifest).unwrap();
    assert_eq!(archive.manifest.verified, original.verified);
    assert_eq!(Archive::open(&out).unwrap().manifest, original);
    let other = out.join(format!("{MANIFEST}.tmp"));
    assert!(!other.exists());
    fs::write(&other, "other writer").unwrap();
    archive.record(verified.clone()).unwrap();
    assert_eq!(archive.manifest.verified, verified);
    assert_eq!(Archive::open(&out).unwrap().manifest, archive.manifest);
    assert_eq!(fs::read_to_string(other).unwrap(), "other writer");
}
