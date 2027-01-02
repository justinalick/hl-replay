//! Extract statuses from the same event envelopes as the node reader.
use hyperghost::extract::{Archive, Input, Options, extract};
use hyperghost::source::{Market, NodeFiles, Source, Window};
use std::{fs, io::Read};

#[test]
fn archive_filters_wrapped_and_bare_statuses_without_rewriting_them() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let books = dir.join("books");
    fs::write(&books, r#"[["SOL",[[],[]]]]"#).unwrap();
    let line = |events: &str| {
        format!(
            r#"{{"local_time":"2026-01-01T00:00:02","block_time":"2026-01-01T00:00:01","block_number":1,"events":[{events}]}}"#
        ) + "\n"
    };
    let blocks = dir.join("blocks");
    fs::write(&blocks, line("")).unwrap();
    let statuses = dir.join("statuses");
    let keep = [
        r#"["0x1", {"status":"open","order":{"coin":"SOL","oid":1,"tif":"Alo"}}]"#,
        r#"{"status":"canceled","order":{"coin":"SOL","oid":1}}"#,
        r#"["open",{"coin":"SOL","oid":2}]"#,
        r#"["0x3",{"status":"open","order":[null,"SOL",4,null,false]}]"#,
        r#"["0x4",["open",[null,"SOL",5]]]"#,
        r#"["canceled",[null,"SOL",5,null,false]]"#,
    ];
    let drop = r#"["0x2",{"status":"open","order":{"coin":"BTC","oid":3}}]"#;
    fs::write(
        &statuses,
        line(&[keep[0], drop, keep[1], keep[2], keep[3], keep[4], keep[5]].join(",")),
    )
    .unwrap();
    let input = Input {
        checkpoints: vec![(0, books.clone()), (1, books)],
        diffs: vec![blocks.clone()],
        fills: vec![blocks],
        statuses: vec![statuses.clone()],
    };
    let files = NodeFiles {
        diffs: input.diffs.clone(),
        fills: input.fills.clone(),
        statuses: input.statuses.clone(),
        checkpoints: input.checkpoints.iter().map(|(_, p)| p.clone()).collect(),
        heights: Some(vec![0, 1]),
    };
    files
        .load(&Market::perp("SOL", 2), Window::default())
        .unwrap();
    let options = Options {
        coins: vec!["SOL".into()],
        sz_decimals: [("SOL".into(), 2)].into(),
        ..Options::default()
    };
    let out = dir.join("out");
    let m = extract(&input, &options, &out).unwrap();
    let entry = m.segments[0].statuses.as_ref().unwrap();
    assert_eq!(entry.events, 6);
    let mut contents = String::new();
    hyperghost::node::open(out.join(&entry.path))
        .unwrap()
        .read_to_string(&mut contents)
        .unwrap();
    assert_eq!(contents, line(&keep.join(",")));
    Archive::open(out).unwrap().verify(None).unwrap();
    fs::write(
        statuses,
        line(r#"["0x1",{"status":"open","order":{"oid":1}}]"#),
    )
    .unwrap();
    assert!(extract(&input, &options, dir.join("invalid")).is_err());
}
