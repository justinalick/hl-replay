//! Installed-style public entry points, without a node or a working tree.
use std::process::Command;

#[test]
fn cli_depth_and_benchmark() {
    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_hl-replay"))
            .args(args)
            .output()
            .unwrap()
    };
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
        hl_replay::benchmark::HOURS.as_bytes()
    );
}

#[test]
fn review_csv() {
    let r = hl_replay::review::review(
        "coin,side,oid,tid,px,sz,fee,feeToken,crossed,parent\nX,B,1,3,101,6,0.60,USDC,true,a\n",
        Some("coin,side,parent,target,decision_px,deadline_px,quote\nX,buy,a,10,100,103,USDC\n"),
    )
    .unwrap();
    assert_eq!(r["groups"][0]["costs"]["shortfall_bps"], "186");
}
