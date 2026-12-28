//! Every command answers `--help` and `-h` the same way: its usage on
//! stdout, nothing on stderr, exit status 0. That holds when the flag is the
//! only argument and when it follows others, so a half-typed command can
//! always be asked what it takes.

use std::process::Command;

/// Commands and the arguments typed before the help flag.
const COMMANDS: &[&[&str]] = &[
    &["check"],
    &["own-orders"],
    &["order-latency"],
    &["export"],
    &["export", "hftbacktest"],
    &["extract"],
    &["live"],
    &["live", "--demo"],
    &["serve"],
    &["priority-fees"],
    &["cost"],
    &["review"],
    &["benchmark"],
    &["forecast"],
    &["odds"],
    &["holdout"],
    &["matching"],
    &["fill-test"],
    &["fill-test", "make"],
    &["fill-test", "run"],
    &["fill-test", "score"],
    // After other arguments.
    &["check", "DIR"],
    &["own-orders", "DIR", "--market", "SOL"],
    &["extract", "DIR", "--market", "SOL"],
    &["live", "DIR", "--market", "SOL"],
    &["live", "--demo", "DIR"],
    &["serve", "DIR"],
    &["priority-fees", "DIR"],
    &["cost", "--side", "buy"],
    &["review", "--fills", "fills.csv"],
    &["benchmark", "--fills", "fills.csv"],
    &["forecast", "DIR"],
    &["odds", "DIR", "SOL"],
    &["holdout", "DIR", "SOL", "2"],
    &["matching", "--suite", "v3"],
    &["fill-test", "make", "DIR", "SOL"],
    &["fill-test", "run", "DIR"],
    &["fill-test", "score", "DIR"],
];

/// `manifest` is part of the `tools` build; without it the command says how
/// to install it (`tests/cli_no_tools.rs`).
#[cfg(feature = "tools")]
const TOOLS_COMMANDS: &[&[&str]] = &[
    &["manifest"],
    &["manifest", "write"],
    &["manifest", "compare"],
    &["manifest", "show"],
    &["manifest", "write", "DIR", "--market", "SOL"],
];
#[cfg(not(feature = "tools"))]
const TOOLS_COMMANDS: &[&[&str]] = &[];

fn run(args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_hyperghost"))
        .args(args)
        .output()
        .expect("run hyperghost");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn every_command_answers_help() {
    let mut failed = Vec::new();
    for before in COMMANDS.iter().chain(TOOLS_COMMANDS) {
        for flag in ["--help", "-h"] {
            let mut args = before.to_vec();
            args.push(flag);
            let (code, out, err) = run(&args);
            let section = format!("  hyperghost {}", before[0]);
            if code != 0 || !out.starts_with("Usage:") || !out.contains(&section) || !err.is_empty()
            {
                let first = err.lines().next().unwrap_or_default();
                failed.push(format!(
                    "hyperghost {}: exit {code}, {first:?}",
                    args.join(" ")
                ));
            }
        }
    }
    assert!(failed.is_empty(), "no help from:\n{}", failed.join("\n"));
}

/// The help of one command is its own section, not the whole usage.
#[test]
fn help_names_only_the_command_asked_about() {
    for cmd in ["live", "fill-test"] {
        let (code, out, _) = run(&[cmd, "--help"]);
        assert_eq!(code, 0);
        assert!(out.contains(&format!("  hyperghost {cmd}")), "{out}");
        assert!(!out.contains("  hyperghost check"), "{out}");
    }
}
