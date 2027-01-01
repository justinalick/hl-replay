//! Machine-readable inputs for reproducing a forecast from its saved JSON.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

#[test]
fn report_identifies_market_scale_and_unreachable_checkpoints() {
    let fixture = Path::new("tests/fixtures/node_hip3");
    let run = |path: &Path, decimals| {
        let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .arg("forecast")
            .arg(path)
            .args(["xyz:GOLD", decimals])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    // Both scales parse the same prices and sizes, but log(1 + lots)
    // depends on the number of lots per unit.
    let first = run(fixture, "4");
    assert_eq!(first["sz_decimals"], 4);
    assert_eq!(first["window"]["checkpoints_beyond_data"], json!([]));
    let archive = tempfile::tempdir().unwrap();
    let path = archive.path();
    for file in fs::read_dir(fixture).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), path.join(file.file_name())).unwrap();
    }
    fs::copy(
        path.join("xyzGOLD_1260590000_l4_checkpoint.json.gz"),
        path.join("xyzGOLD_1260600000_l4_checkpoint.json.gz"),
    )
    .unwrap();
    let second = run(path, "5");
    assert_eq!(second["sz_decimals"], 5);
    assert_eq!(
        second["window"]["checkpoints_beyond_data"],
        json!([1_260_600_000])
    );
    assert_eq!(first["test"], second["test"]);
    assert_ne!(first["full"]["log_loss"], second["full"]["log_loss"]);
    for report in [&first, &second] {
        assert_eq!(report["coin"], "xyz:GOLD");
        assert_eq!(report["window"]["verified_to"], 1_260_590_000);
        assert_eq!(report["window"]["checkpoints_checked"], 1);
    }
}
