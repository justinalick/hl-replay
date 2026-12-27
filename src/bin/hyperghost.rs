//! The `hyperghost` command line: see [`hyperghost::cli`].

fn main() -> std::process::ExitCode {
    hyperghost::cli::run(std::env::args().skip(1).collect())
}
