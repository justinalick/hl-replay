//! The bundled outcome models on the public December 2026 recording, as
//! reported in `docs/order-outcomes.md`.
use serde_json::Value;
use std::process::{Command, Output};

fn odds(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .arg("odds")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn scores_the_public_sol_recording() {
    let o = odds(&["tests/fixtures/node", "SOL", "2", "--rows"]);
    assert!(o.status.success(), "{o:?}");
    let r: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!((&r["orders"], &r["fills"]), (&97_925.into(), &722.into()));
    let near = |v: &Value, want: f64| (v.as_f64().unwrap() - want).abs() < 5e-4;
    // Fills and cancels: better than one rate picked with hindsight.
    for (model, h) in [
        ("filled_first", "1s"),
        ("filled_first", "60s"),
        ("removed_first", "10s"),
    ] {
        let s = &r[model][h];
        assert!(
            s["log_loss"].as_f64() < s["constant_log_loss"].as_f64(),
            "{model} {h}"
        );
    }
    // Bad fills: the published overstatement, and no model at 60 s.
    assert!(near(&r["bad_fill"]["1s"]["observed_rate"], 0.2922));
    assert!(near(&r["bad_fill"]["1s"]["predicted_rate"], 0.4347));
    assert!(near(&r["bad_fill"]["10s"]["predicted_rate"], 0.5387));
    assert!(r["bad_fill"]["60s"].is_null());
    // Rows carry chances and outcomes, and nothing that names an order.
    assert_eq!(r["rows"]["fills"].as_array().unwrap().len(), 2 * 722);
    assert_eq!(r["rows"]["orders"].as_array().unwrap().len(), 3 * 97_925);
    assert!(r["rows"]["orders"][0].get("oid").is_none());
}

#[test]
fn refuses_what_it_has_no_model_for() {
    for (args, says) in [
        (
            &["tests/fixtures/node_hip3", "xyz:GOLD", "4"][..],
            "no released model",
        ),
        (&["tests/fixtures/node", "SOL"], "expected odds DIR"),
        (&["tests/fixtures/node", "SOL", "7"], "szDecimals"),
    ] {
        let o = odds(args);
        assert_eq!(o.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&o.stderr).contains(says), "{o:?}");
    }
}
