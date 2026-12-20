//! Portable matching data and the external engine comparison contract.
use serde_json::{Value, json};
use std::process::{Command, Output};

fn matching(args: &[&str], code: i32) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_hl-replay"))
        .arg("matching")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    out
}

#[test]
fn external_results_are_checked_by_case_and_in_submission_order() {
    let vectors = matching(&["--vectors"], 0);
    assert_eq!(
        vectors.stdout,
        include_bytes!("../src/public_data/matching-v2.json")
    );
    let mut native: Value = serde_json::from_slice(&matching(&["--json"], 0).stdout).unwrap();
    let path = std::env::temp_dir().join(format!("hl-matching-{}.json", std::process::id()));
    let verify = |input: &str, code| {
        std::fs::write(&path, input).unwrap();
        matching(&["--verify", path.to_str().unwrap()], code).stdout
    };
    let report: Value = serde_json::from_slice(&verify(&native.to_string(), 0)).unwrap();
    assert_eq!(report["matched"], 9);
    verify(&json!([2, native["results"]]).to_string(), 2);
    let results = native["results"].as_object_mut().unwrap();
    let removed = results.remove("ioc-independent").unwrap();
    results.insert("unknown".into(), removed);
    results
        .get_mut("better-price-first")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .reverse();
    let report: Value = serde_json::from_slice(&verify(&native.to_string(), 1)).unwrap();
    assert_eq!(
        report,
        json!({
            "schema": 2, "matched": 7, "missing": ["ioc-independent"],
            "extra": ["unknown"], "mismatches": ["better-price-first"]
        })
    );
    verify(r#"{"schema":1,"results":{}}"#, 2);
    verify(r#"{"schema":2,"results":{"x":[],"x":[]}}"#, 2);
    verify("{", 2);
    std::fs::remove_file(path).unwrap();
    matching(&["--verify"], 2);
    matching(&["--json", "--vectors"], 2);
}
