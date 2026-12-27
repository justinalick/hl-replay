//! Portable matching data and the external engine comparison contract.
use serde_json::{Value, json};
use std::process::{Command, Output};

fn matching(args: &[&str], code: i32) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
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
    assert_eq!(report["matched"], 11);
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
            "schema": 2, "matched": 9, "missing": ["ioc-independent"],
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

#[test]
fn v3_mirrors_bids_and_checks_replacement_outcomes_without_changing_v2() {
    for flag in ["--vectors", "--json"] {
        assert_eq!(
            matching(&[flag], 0).stdout,
            matching(&["--suite", "v2", flag], 0).stdout
        );
    }
    matching(&["--suite", "v4", "--json"], 2);
    matching(&["--suite"], 2);
    assert_eq!(
        matching(&["--suite", "v3", "--vectors"], 0).stdout,
        include_bytes!("../src/public_data/matching-v3.json")
    );
    let run = |suite| -> Value {
        serde_json::from_slice(&matching(&["--suite", suite, "--json"], 0).stdout).unwrap()
    };
    let bids = run("v2");
    let asks = run("v3");
    assert_eq!(asks["schema"], 3);
    let results = asks["results"].as_object().unwrap();
    assert_eq!(results.len(), 14);
    for (id, rows) in bids["results"].as_object().unwrap() {
        assert_eq!(&results[&format!("ask-{id}")], rows, "{id}");
    }
    for (id, status) in [
        ("modify-reset", "Resting"),
        ("modify-cross", "Rejected"),
        ("modify-filled", "NotModified"),
    ] {
        assert_eq!(results[id][1]["status"], status, "{id}");
    }
    assert_eq!(results["modify-reset"][1]["ahead"], 3);
    assert_eq!(results["modify-cross"][0]["status"], "Canceled");
    assert_eq!(results["modify-filled"][0]["cancel_missed"], true);
}

#[test]
fn v3_verification_distinguishes_null_missing_fields_and_missing_orders() {
    let path = std::env::temp_dir().join(format!("hl-matching-v3-{}.json", std::process::id()));
    let file = path.to_str().unwrap();
    let verify = |submission: &Value, code| -> Value {
        std::fs::write(&path, submission.to_string()).unwrap();
        serde_json::from_slice(&matching(&["--suite", "v3", "--verify", file], code).stdout)
            .unwrap()
    };
    std::fs::write(&path, matching(&["--json"], 0).stdout).unwrap();
    matching(&["--suite", "v3", "--verify", file], 2);
    let mut submission: Value =
        serde_json::from_slice(&matching(&["--suite", "v3", "--json"], 0).stdout).unwrap();
    let report = verify(&submission, 0);
    assert_eq!(report["matched"], 14);
    assert_eq!(report["differences"], json!([]));
    matching(&["--verify", file], 2);

    let id = "ask-ioc-independent";
    let rows = submission["results"][id].as_array_mut().unwrap();
    rows[0]["filled"] = json!(0);
    rows[0].as_object_mut().unwrap().remove("ahead");
    rows[0]["extra"] = Value::Null;
    let removed = rows.pop().unwrap();
    submission["results"]["ask-ioc-depletion"]
        .as_array_mut()
        .unwrap()
        .push(removed.clone());
    let report = verify(&submission, 1);
    assert_eq!(report["matched"], 12);
    assert_eq!(report["mismatches"], json!(["ask-ioc-depletion", id]));
    let diffs = report["differences"].as_array().unwrap();
    assert_eq!(diffs.len(), 5);
    for diff in [
        json!({"case":id,"order":0,"field":"filled","expected":2,"actual":0}),
        json!({"case":id,"order":0,"field":"ahead","expected":null}),
        json!({"case":id,"order":0,"field":"extra","actual":null}),
        json!({"case":id,"order":1,"field":"$order","expected":removed}),
        json!({"case":"ask-ioc-depletion","order":2,"field":"$order","actual":removed}),
    ] {
        assert!(diffs.contains(&diff), "{diff} absent from {report}");
    }
    std::fs::remove_file(path).unwrap();
}

// The Linux CI job has Python 3. Keep cargo test usable on Rust-only hosts.
#[cfg(target_os = "linux")]
#[test]
fn independent_python_reports_pass_the_cli() {
    let ci = std::env::var_os("GITHUB_ACTIONS").is_some();
    let reader = "python/tests/test_matching_vectors.py";
    // The published Rust crate excludes the Python source tree.
    if !ci && !std::path::Path::new(reader).is_file() {
        return;
    }
    let path = std::env::temp_dir().join(format!("hl-matching-python-{}.json", std::process::id()));
    for suite in ["v2", "v3"] {
        let output = Command::new("python3")
            .args(["-I", "-S", reader, "--suite", suite])
            .output();
        let output = match output {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !ci => {
                eprintln!("python3 unavailable, skipping independent matching comparison");
                return;
            }
            other => other.expect("run Python matching reader"),
        };
        assert!(output.status.success(), "{output:?}");
        std::fs::write(&path, output.stdout).unwrap();
        matching(&["--suite", suite, "--verify", path.to_str().unwrap()], 0);
    }
    let inputs = path.with_extension("vectors.json");
    let file = path.to_str().unwrap();
    for (flag, value) in [
        ("--suite", "v2"),
        ("--suite", "v3"),
        ("--seed", "0"),
        ("--seed", "42"),
        ("--seed", "18446744073709551615"),
    ] {
        let mut python = Command::new("python3");
        python.args(["-I", "-S", reader, "--trace"]);
        if flag == "--seed" {
            std::fs::write(&inputs, matching(&[flag, value, "--vectors"], 0).stdout).unwrap();
            python.arg("--input").arg(&inputs);
        } else {
            python.args([flag, value]);
        }
        let out = python.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        std::fs::write(&path, out.stdout).unwrap();
        matching(&[flag, value, "--verify-trace", file], 0);
    }
    // Invert the cancel phase in one engine only. Final depth and
    // order sizes stay the same, but a same-block GTC now cancels.
    let mut batch: Value = serde_json::from_slice(&std::fs::read(&inputs).unwrap()).unwrap();
    for case in batch["cases"].as_array_mut().unwrap() {
        case["cancel_timing"] = if case["cancel_timing"] == "before" {
            json!("after")
        } else {
            json!("before")
        };
    }
    std::fs::write(&inputs, batch.to_string()).unwrap();
    let mutated = Command::new("python3")
        .args(["-I", "-S", reader, "--trace", "--input"])
        .arg(&inputs)
        .output()
        .unwrap();
    assert!(mutated.status.success());
    std::fs::write(&path, mutated.stdout).unwrap();
    let mismatch = matching(
        &["--seed", "18446744073709551615", "--verify-trace", file],
        1,
    );
    let report: Value = serde_json::from_slice(&mismatch.stdout).unwrap();
    assert!(
        report["mismatches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["case"] == "case-05" && m["block"] == 2)
    );
    let sweep = Command::new("python3")
        .args([
            "-I",
            "-S",
            "scripts/compare_matching.py",
            env!("CARGO_BIN_EXE_hyperghost"),
            "--count",
            "2",
        ])
        .output()
        .unwrap();
    assert!(sweep.status.success(), "{sweep:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&sweep.stdout).unwrap()["matched"],
        128
    );
    std::fs::remove_file(inputs).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn trace_detects_transient_divergence_and_rejects_the_wrong_source() {
    let output = matching(&["--trace"], 0);
    let mut trace: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = "better-price-first";
    let saved = trace["traces"][id][2].clone();
    trace["traces"][id][1][0]["filled"] = json!(1);
    assert_eq!(trace["traces"][id][2], saved);
    let path = std::env::temp_dir().join(format!("hl-blocks-{}.json", std::process::id()));
    std::fs::write(&path, trace.to_string()).unwrap();
    let file = path.to_str().unwrap();
    let result = matching(&["--verify-trace", file], 1);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["matched"], 10);
    assert_eq!(
        report["mismatches"],
        json!([{"case":id,"block":2,"differences":[{"case":id,"order":0,"field":"filled","expected":0,"actual":1}]}])
    );
    matching(&["--seed", "42", "--verify-trace", file], 2);
    matching(&["--suite", "v3", "--verify-trace", file], 2);
    std::fs::write(
        &path,
        r#"{"schema":1,"source":"v2","traces":{"x":[],"x":[]}}"#,
    )
    .unwrap();
    matching(&["--verify-trace", file], 2);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn seeds_generate_reproducible_inputs_without_expected_answers() {
    let generate = |seed| matching(&["--seed", seed, "--vectors"], 0).stdout;
    let vectors = generate("42");
    assert_eq!(vectors, generate("42"));
    assert_ne!(vectors, generate("43"));
    let v: Value = serde_json::from_slice(&vectors).unwrap();
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 64);
    assert!(cases.iter().all(|case| case.get("expected").is_none()));
    matching(&["--seed", "-1", "--trace"], 2);
    matching(&["--seed", "42", "--json"], 2);
}
