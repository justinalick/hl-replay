//! An extract stores the stream files and their verifying checkpoints separately.
use std::process::Command;

#[test]
fn extracted_directory_is_a_replay_input() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("archive");
    let dir = archive.to_str().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .args(args)
            .output()
            .unwrap()
    };
    let gold = "xyz:GOLD=4";
    let extract = run(&[
        "extract",
        "tests/fixtures/node_hip3",
        "--market",
        gold,
        "--out",
        dir,
    ]);
    assert!(extract.status.success(), "{extract:?}");
    let out = tmp.path().to_str().unwrap();
    let export = [
        "export",
        "hftbacktest",
        dir,
        "--market",
        gold,
        "--out",
        out,
        "--json",
    ];
    let implicit = run(&export);
    assert!(implicit.status.success(), "{implicit:?}");
    let ck = archive.join("checkpoints");
    let explicit = run(&[&export[..], &["--checkpoints", ck.to_str().unwrap()]].concat());
    assert!(explicit.status.success(), "{explicit:?}");
    assert_eq!(implicit.stdout, explicit.stdout);
    assert!(
        !run(&[&export[..], &["--checkpoints", dir]].concat())
            .status
            .success()
    );
    let own = run(&[
        "own-orders",
        dir,
        "--market",
        gold,
        "--user",
        "0x0000000000000000000000000000000000000001",
        "--json",
    ]);
    assert!(own.status.success(), "{own:?}");
    let priority = run(&[
        "priority-fees",
        dir,
        "--market",
        gold,
        "--asset",
        "110003",
        "--replica",
        "tests/fixtures/node_hip3/xyzGOLD_1260580001_1260590000_replica_cmds.jsonl.gz",
        "--json",
    ]);
    assert!(priority.status.success(), "{priority:?}");
    #[cfg(feature = "tools")]
    {
        let path = tmp.path().join("blocks.jsonl");
        let manifest = run(&[
            "manifest",
            "write",
            dir,
            "--market",
            gold,
            "--out",
            path.to_str().unwrap(),
        ]);
        assert!(manifest.status.success(), "{manifest:?}");
    }
}
