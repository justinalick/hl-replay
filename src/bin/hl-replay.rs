//! The `hl-replay` command line: see [`hl_replay::cli`].

fn main() -> std::process::ExitCode {
    hl_replay::cli::run(std::env::args().skip(1).collect())
}
