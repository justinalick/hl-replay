//! The `hl-replay` command line. One subcommand per job; each lives in its
//! own function so later ones (`extract`, ROADMAP M28) slot in beside it.

use std::process::ExitCode;

const USAGE: &str = "\
hl-replay: check and replay Hyperliquid node output

Usage:
  hl-replay check <dir or file> [--checkpoints <dir>] [--json]
      Scan by-block node files (book diffs, fills, order statuses) and
      checkpoints for gaps, rewinds, repeats and cut-off lines; list the
      block windows that are safe to replay. --checkpoints names a
      directory of L4 checkpoints named by height, if they are kept apart. Exit 0 when clean, 1 when
      problems were found, 2 on a usage or I/O error.
  hl-replay --version
  hl-replay --help

Docs: https://github.com/justinalick/hl-replay/blob/main/docs/check.md";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("--version" | "-V") => {
            println!("hl-replay {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some(other) => usage(&format!("unknown command {other:?}")),
        None => usage("no command given"),
    }
}

fn usage(msg: &str) -> ExitCode {
    eprintln!("error: {msg}\n\n{USAGE}");
    ExitCode::from(2)
}

fn check(args: &[String]) -> ExitCode {
    let mut json = false;
    let mut path = None;
    let mut checkpoints = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--checkpoints" => match it.next() {
                Some(d) => checkpoints = Some(d.clone()),
                None => return usage("--checkpoints needs a directory"),
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            s if s.starts_with('-') => return usage(&format!("unknown option {s:?}")),
            s if path.is_none() => path = Some(s.to_owned()),
            s => return usage(&format!("unexpected argument {s:?}")),
        }
    }
    let Some(path) = path else {
        return usage("check needs a directory or file");
    };
    let report =
        match hl_replay::check::check_with(&path, checkpoints.as_deref().map(std::path::Path::new))
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("error: {path}: {e}");
                return ExitCode::from(2);
            }
        };
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        print!("{}", report.to_text());
    }
    if report.problems == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
