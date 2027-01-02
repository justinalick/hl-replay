//! Keep the scale and checkpoint coverage with a saved odds report.
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::{fs, io::Read, process::Command};

#[test]
fn odds_identifies_scale_and_verified_window() {
    // The sparse fixture has two valid scales. Give it a synthetic model
    // symbol so both runs can use the same released model.
    let dir = tempfile::tempdir().unwrap();
    for entry in fs::read_dir("tests/fixtures/node_hip3").unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if let Some(raw) = name.strip_suffix(".gz").filter(|s| !s.contains("replica")) {
            let mut contents = String::new();
            GzDecoder::new(fs::File::open(entry.path()).unwrap())
                .read_to_string(&mut contents)
                .unwrap();
            fs::write(
                dir.path().join(raw.replace("xyzGOLD", "sol")),
                contents.replace("xyz:GOLD", "SOL"),
            )
            .unwrap();
        }
    }
    let run = |scale| {
        let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .arg("odds")
            .arg(dir.path())
            .args(["SOL", scale])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let first = run("4");
    fs::copy(
        dir.path().join("sol_1260590000_l4_checkpoint.json"),
        dir.path().join("sol_1260600000_l4_checkpoint.json"),
    )
    .unwrap();
    let second = run("5");
    assert_eq!(first["orders"], second["orders"]);
    assert_eq!(first["filled_first"], second["filled_first"]);
    assert_eq!(first["sz_decimals"], 4);
    assert_eq!(second["sz_decimals"], 5);
    assert_eq!(first["checkpoints_beyond_data"], json!([]));
    assert_eq!(second["checkpoints_beyond_data"], json!([1_260_600_000]));
    for report in [&first, &second] {
        assert_eq!(report["seed_height"], 1_260_580_000);
        assert_eq!(report["verified_to"], 1_260_590_000);
        assert_eq!(report["checkpoints_checked"], 1);
    }
}
