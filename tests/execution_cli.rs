//! Installed-style public entry points, without a node or a working tree.
use std::process::Command;

#[test]
fn cli_depth_and_benchmark() {
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_hyperghost"))
            .args(args)
            .output()
            .unwrap()
    };
    let summary = cli(&["benchmark", "--uncertainty"]);
    assert!(summary.status.success());
    let report: serde_json::Value = serde_json::from_slice(&summary.stdout).unwrap();
    assert_eq!(report["overall"]["days"], 10);
    assert_eq!(report["overall"]["hours"], 120);
    let result = cli(&[
        "cost", "--demo", "SOL", "--side", "buy", "--size", "100", "--json",
    ]);
    assert!(result.status.success());
    let v: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(v["vwap"], 100.01);
    assert_eq!(v["synthetic"], true);
    assert_eq!(
        cli(&[
            "cost",
            "--demo",
            "SOL",
            "--side",
            "sell",
            "--quote-budget",
            "1"
        ])
        .status
        .code(),
        Some(2)
    );
    assert_eq!(
        cli(&["benchmark", "--csv"]).stdout,
        hyperghost::benchmark::HOURS.as_bytes()
    );
}

#[test]
fn review_csv() {
    let r = hyperghost::review::review(
        "coin,side,oid,tid,px,sz,fee,feeToken,crossed,parent\nX,B,1,3,101,6,0.60,USDC,true,a\n",
        Some("coin,side,parent,target,decision_px,deadline_px,quote\nX,buy,a,10,100,103,USDC\n"),
    )
    .unwrap();
    assert_eq!(r["groups"][0]["costs"]["shortfall_bps"], "186");
}

/// A blank `crossed` cell is an unknown flag, as an absent JSON field is;
/// spreadsheet capitals read as the flag; anything else is refused.
#[test]
fn review_csv_crossed_cells() {
    let r = hyperghost::review::review(
        "coin,side,oid,tid,px,sz,fee,feeToken,crossed\n\
         X,B,1,1,101,1,0,USDC,\nX,B,1,2,101,1,0,USDC,TRUE\nX,B,2,3,100,1,0,USDC,False\n",
        None,
    )
    .unwrap();
    let g = &r["groups"][0];
    assert_eq!(
        (&g["unknown"], &g["taker"], &g["maker"]),
        (&1.into(), &1.into(), &1.into())
    );
    let bad = "coin,side,oid,tid,px,sz,fee,feeToken,crossed\nX,B,1,1,101,1,0,USDC,yes\n";
    assert!(hyperghost::review::review(bad, None).is_err());
}

#[test]
fn review_rejects_repeated_fields_in_fills_and_intents() {
    use hyperghost::review::review;
    let fills = r#"[{"coin":"BTC","side":"B","oid":1,"tid":2,"px":"100","sz":"5","sz":"1","fee":"0","feeToken":"USDC"}]"#;
    let intent = r#"[{"coin":"BTC","side":"B","parent":"a","target":"5","target":"1","decision_px":"100","quote":"USDC"}]"#;
    assert!(review(fills, None).is_err());
    assert!(review("[]", Some(intent)).is_err());
}

#[test]
fn review_rejects_separators_in_money_fields() {
    use hyperghost::review::{review, review_with_marks};
    let valid = serde_json::json!({
        "coin":"X","side":"B","tid":1,"oid":2,
        "px":"10.00","sz":"2","fee":"-0.05","feeToken":"USDC"
    });
    let text = |row| serde_json::json!([row]).to_string();
    let ok = text(valid.clone());
    assert_eq!(review(&ok, None).unwrap()["groups"][0]["quote"], "20");
    assert_eq!(review_with_marks(&ok, None).unwrap()[1][0]["px"], "10.00");
    for (key, bad) in [("px", "10__0"), ("sz", "2_"), ("fee", "-0._05")] {
        let mut row = valid.clone();
        row[key] = bad.into();
        let input = text(row);
        assert!(review(&input, None).is_err(), "{key} accepted {bad}");
        assert!(review_with_marks(&input, None).is_err());
    }
}
