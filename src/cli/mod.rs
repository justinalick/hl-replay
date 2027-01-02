//! The `hyperghost` command line, as a library function so that the Python
//! wheel can run it without Rust installed (`pip install hyperghost` gives
//! the `hyperghost` command). One subcommand per job; each lives in its own
//! function. The `hyperghost` binary only calls [`run`].

mod commands;
#[cfg(feature = "tools")]
mod manifest;
mod order_latency;
use std::process::ExitCode;

/// Audit finding N9 and review finding R2b (2026-12-21): a load with no
/// end given leaves out checkpoints the data does not reach and lists
/// them in the report. Say so, as `extract` does: the window is shorter
/// than the checkpoints suggest.
fn warn_beyond_data(loaded: &hyperghost::source::Loaded) {
    if let hyperghost::source::Loaded::Node { data, checkpoints } = loaded {
        let beyond = &data.report.checkpoints_beyond_data;
        if let (false, Some(end)) = (beyond.is_empty(), checkpoints.last()) {
            eprintln!(
                "warning: the data ends before checkpoint(s) {beyond:?}; the window stops at block {}",
                end.height
            );
        }
    }
}

const USAGE: &str = "\
hyperghost: check and replay Hyperliquid node output

Markets: every command names a market as --market COIN=szDecimals
(--market SOL=2, --market xyz:GOLD=4), or --market COIN with
--markets <dir> (saved meta/perpDexs info: scripts/fetch_markets.sh, or
the requests under Install in the usage guide) or for BTC, ETH and
SOL, which are built in. szDecimals comes from the meta info request;
HIP-3 coins take their dex prefix.
Guide: https://justinalick.github.io/hyperghost/usage/

Usage:
  hyperghost check <dir or file> [--checkpoints <dir>] [--clocks] [--json]
      Scan by-block node files (book diffs, fills, order statuses) and
      checkpoints for gaps, rewinds, repeats and cut-off lines; list the
      block windows that are safe to replay. --checkpoints names a
      directory of L4 checkpoints named by height, if they are kept apart. Exit 0 when clean, 1 when
      problems were found, 2 on a usage or I/O error.
      --clocks reports adjacent block times without changing exit status.
  hyperghost own-orders <dir> [--checkpoints <dir>] --market <COIN[=N]> <whose orders> [options]
  hyperghost own-orders --diffs <f>... --fills <f>... --checkpoint <f>... --market <COIN[=N]> ...
      Checkpoints are read from the data directory unless
      --checkpoints names another. Replay your own orders as hypothetical twins, each with the real
      order hidden, and compare the twins' fills with the fills you got,
      at latency k = 1..--max-k blocks. Whose orders (one or more):
        --user <address>      your address (repeatable)
        --users-file <file>   addresses, one per line (keeps them out of
                              shell history)
        --orders <file.json>  a userFills or historicalOrders API export
      Options:
        --sent <file.csv>     your send times: oid,sent_ns[,cancel_sent_ns];
                              makes k a fitted latency, not a delay
        --markets <dir>       saved meta/perpDexs info, for any coin
        (--coin C --sz-decimals N also works)
        --from <block> --to <block>   blocks to replay (inside one
                              checkpoint-bounded window)
        --max-k <n>           largest k (default 6)
        --json                JSON report; --per-order adds one row per
                              order (oids, prices: keep it private)
      Exit 0 on a report, 2 on a usage, I/O or verification error.
  hyperghost order-latency <node data dir> --market <COIN> --sent <log.csv> [options]
  hyperghost order-latency --diffs <f>... [--fills <f>...] --market <COIN> --sent <log.csv> [options]
      Measure your order latency in blocks, for the simulator's latency
      setting: for each order in your log, the blocks from the last one
      your node had written when you sent it to the one it landed in.
      Needs the raw book diffs only (no checkpoint); with the fills it
      also measures orders that only took, and cancels. The log is CSV
      with a header naming oid, sent_ns and optionally ack_ns,
      cancel_sent_ns, cancel_ack_ns (ns since the epoch, your clock); a
      file without a header is read as oid,sent_ns,cancel_sent_ns.
        --clock-offset-ms <x>  your clock minus the node's, if you know it
                               (default 0: assumed equal, not measured)
        --feed-delay-ms <x>    node write to your strategy reading the line
        --basis <b>            node-write (default) or block-time (reads
                               short: blocks are stamped before a node
                               has them)
        --from <block> --to <block>   inclusive range of blocks to read
        --json                 JSON report with sim_latency; --per-order
                               adds one row per order (oids: private)
      Prints the lag distribution in replay and chain blocks, how far it
      moves if your clock is off, and what the data says about the
      clocks. Exit 0 on a report, 2 on an error or when no order could be
      measured.
  hyperghost export hftbacktest <node data dir> [--checkpoints <dir>]
          --market <COIN[=N]>... [--markets <dir>] [--from <block>] [--to <block>]
          [--out <dir>] [--feed-latency-ns <ns>] [--json [--audit]]
  hyperghost export hftbacktest --oxford <diffs> <statuses> <trades>
          --market <COIN[=N]> [--out <dir>] [--feed-latency-ns <ns>] [--json [--audit]]
      --audit adds verified window counts and observed event and feed
      time ranges to JSON. Feed latency must be nonnegative.
      Write one hftbacktest L3 (market-by-order) .npy file per market,
      from data verified against every checkpoint it spans (node) or its
      order statuses and trades (Oxford). Node ranges are read one
      checkpoint interval at a time. Repeat --market for several markets,
      e.g. --market SOL=2 --market xyz:GOLD=4. Prints what the format could not carry: adds placed
      in front of a resting order (insertBefore), which hftbacktest
      appends to the back of their level.
  hyperghost extract <dir or file>... --market <COIN[=N]>... --out <dir>
          [--from <block>] [--to <block>] [--checkpoints <dir>]
          [--markets <dir>] [--no-verify] [--json]
      Keep only the coins and blocks you replay: write a new directory
      archive (gzip, one file per stream per checkpoint interval, the
      checkpoints cut to your coins) that replays to the same events and
      books. It starts after the last checkpoint before --from and ends at
      the last checkpoint at or before --to (or the last one the data
      reaches). Then it replays the archive and checks every checkpoint,
      which needs each coin's szDecimals (see Markets above; --coins A,B,
      --info <dir> and --sz-decimals A=N,B=M also work). --diffs, --fills
      and --statuses name files directly.
      Exit 0 when written and verified, 1 when verification failed, 2 on
      any other error.
  hyperghost manifest write <node data dir> --market <COIN[=N]> --out <file>
          [--checkpoints <dir>] [--markets <dir>] [--from <block>] [--to <block>]
  hyperghost manifest write [--diffs <f>...] [--fills <f>...] [--statuses <f>...]
          [--checkpoint [HEIGHT=]<f>...] --market <COIN[=N]> --out <file> [...]
      One line per block: what each stream held (events and a digest, or
      missing) and a digest of the whole book after it. To find where your
      reader and this one part, write the same file with yours. From a
      directory it covers the first checkpoint to the last. Not anonymous:
      don't share one made from data you keep private.
  hyperghost manifest compare <a> <b>
      The first block that differs, in what, and what was not compared.
      Exit 0 when nothing compared differs, 1 at a difference, 2 when the
      files can't be compared.
  hyperghost manifest show <block> <the inputs of write> [--whole-book]
      The text hashed for one block, to diff against your reader's.
  hyperghost live <node data dir> --checkpoints <dir> --market <COIN[=N]>... [--markets <dir>]
          [--depth <n>] [--every-ms <ms>] [--for <seconds>] [--json]
          [--info-server <host:port>] [--snapshot-every <seconds>]
          [--max-unverified <blocks>] [--no-statuses]
          [--metrics <addr:port>] [--max-age <seconds>]
      Follow a running node's by-block files and keep a verified L4 book
      per market. Starts from the newest checkpoint the files reach (or
      waits for one), prints the top --depth levels (default 5) at most
      every --every-ms (default 1000), and checks the book against every
      checkpoint that appears in --checkpoints. A gap, a block written
      twice with different content, or a checkpoint mismatch stops serving
      until a later checkpoint; it says so and prints no book meanwhile.
      Books after the last matched checkpoint are printed labeled with the
      blocks since it, up to --max-unverified (default 30,000) blocks.
      --info-server asks the node's info server for a checkpoint
      every --snapshot-every seconds (default 600) and deletes each one it
      took once a later one matched (--keep-snapshots keeps them). Stops after --for
      seconds, then prints latency (node write to book) and per-block
      cost. --metrics answers /healthz (200 while a book is served and its
      newest block is under --max-age seconds old, default 120; else 503
      and why) and /metrics (Prometheus). Exit 0, 1 when it failed while
      running (restart it), 2 on a usage error.
  hyperghost serve <node data dir> --checkpoints <dir> --market <COIN[=N]>... [--markets <dir>]
          [--listen <addr:port>] [--max-clients <n>] [--for <seconds>]
          [--info-server <host:port>] [--snapshot-every <seconds>]
          [--max-unverified <blocks>] [--no-statuses]
          [--metrics <addr:port>] [--max-age <seconds>] [--max-buffer-mb <n>]
          [--native-socket <private-path> --native-revision <n> [--native-only]] (Unix, one coin)
          [--native-cpus <writer,reader>] (Linux, keep helpers off both CPUs)
      Live mode behind a websocket server (default --listen 127.0.0.1:8000):
      l2Book and l4Book in the message format of Hyperliquid's
      order_book_server (no user addresses), plus status and orderQueue
      channels. Every book message carries verified (the last checkpoint
      matched) and blocksSinceVerified. A client more than --max-buffer-mb
      (default 64) behind is disconnected. Needs a build with
      --features server. Exit codes and --metrics as for live. Running it
      as a service: docs/running-live.md.
  hyperghost live --demo <node fixture dir> [--speed <x>] [--market <COIN[=N]>]...
      No node? Plays a recorded node fixture (the repository's
      tests/fixtures/node, or the one pip installs, whose path Python's
      hyperghost.node_fixture_dir() gives) into a temporary
      directory as a node writes it, at the recorded block pace times
      --speed (default 1), and follows it as above until the last block,
      checking each checkpoint as it lands. --market defaults to the
      bundled fixtures' coin (SOL=2, xyz:GOLD=4).
  hyperghost priority-fees <node data dir> [--checkpoints <dir>] --market <COIN[=N]>
          --replica <file>... [--asset <id>] [--from <block>] [--to <block>] [--json]
      What other makers paid for post-only (ALO) priority: read the
      rates of the coin's post-only orders from the node's replica_cmds
      files (plain, .gz or .zst; decompress Hyperliquid's .lz4 archive
      first), replay the verified window and report the share that paid
      and the rates (bp of resting notional) and USDC fees, by distance
      from the best price and by hour. The asset id (as orders name the
      market) comes from --asset, --markets, or is built in for BTC (0),
      ETH (1) and SOL (5). Fees are charged at placement whether or not
      the order fills. Exit 0 on a report, 2 on a usage, I/O or
      verification error.
  hyperghost cost (--demo SOL | --book FILE) --side buy|sell (--size BASE | --quote-budget QUOTE)
          [--limit PRICE | --limit-bps BPS] [--fee-bps BPS] [--json]
      Snapshot walk only. Quote budgets are buy-only and exclude fees.
  hyperghost review --fills FILE [--intent FILE] [--json]
      Local JSON or CSV fills. Optional parent instructions enable shortfall.
  hyperghost benchmark --html | --csv | --inputs | --verify DIR | --uncertainty
      Write offline explorer, historical rows, input inventory or coverage to stdout.
      Use --uncertainty for day-clustered fill notional intervals.
  hyperghost forecast DIR COIN SZ_DECIMALS [--rows] [--outcomes]
      Backtest next-20-block maker fill probabilities for newly resting orders.
      Use --rows for individual probabilities and fill labels.
      Use --outcomes for cumulative fill and removal counts by queue position.
  hyperghost odds DIR COIN SZ_DECIMALS [--rows]
      Score the bundled July 2026 outcome models on your node recording.
      Gives the chances that an order is filled or taken off first, and a
      bad-fill score at 1 s. The score ranks fills. It is NOT a probability, though
      it lies between 0 and 1. --rows lists each one next to what happened.
  hyperghost holdout DIR COIN SZ_DECIMALS [--reconstruct [--replica FILE --asset ID]]
      Compare recorded fills with simulated orders on a verified node window.
      Reconstruct historical allocations from crossed prints and optional requests.
  hyperghost fill-test make DIR COIN SZ_DECIMALS OUT [--per-group N] [--seed N]
  hyperghost fill-test run TEST_DIR [--first-in-block]
  hyperghost fill-test score TEST_DIR FILLS.jsonl
      Test any fill simulator on real orders. `make` writes a recorded
      market, a list of orders taken out of it and their real fills;
      `run` answers with hyperghost's own simulator; `score` compares
      anyone's answers with the real fills.
  hyperghost matching [--suite v2|v3] --vectors | --json | --verify FILE
  hyperghost matching [--suite v2|v3 | --seed N] --trace | --verify-trace FILE
  hyperghost matching --seed N --vectors
      Export cases, run the simulator or verify results. Default v2 covers bids.
      Use v3 for asks, modifications and field-level diagnostics.
      Exit 0 for agreement, 1 for differences, 2 for invalid input or usage.
  hyperghost --version
  hyperghost --help

Docs: https://justinalick.github.io/hyperghost/check/
      https://justinalick.github.io/hyperghost/own-orders/
      https://justinalick.github.io/hyperghost/hftbacktest/
      https://justinalick.github.io/hyperghost/extract/
      https://justinalick.github.io/hyperghost/manifest/
      https://justinalick.github.io/hyperghost/live/
      https://justinalick.github.io/hyperghost/server/
      https://justinalick.github.io/hyperghost/priority-fees/";

// The command being run, so a usage error shows only its section. Set on
// every run: the Python package can run several commands in one
// process.
thread_local! {
    static COMMAND: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn current_command() -> Option<String> {
    COMMAND.with_borrow(Clone::clone)
}

/// The lines of `USAGE` for one command, and where to read more; all of
/// `USAGE` for no command or an unknown one.
fn help_for(cmd: Option<&str>) -> String {
    let Some(cmd) = cmd else {
        return USAGE.to_owned();
    };
    let head = format!("  hyperghost {cmd}");
    let mut out = Vec::new();
    let mut inside = false;
    for line in USAGE.lines() {
        if line.starts_with("  hyperghost ") {
            inside = line.starts_with(&head);
        } else if line.is_empty() {
            inside = false;
        }
        if inside {
            out.push(line);
        }
    }
    if out.is_empty() {
        return USAGE.to_owned();
    }
    let doc = match cmd {
        "cost" | "review" | "benchmark" | "matching" | "holdout" | "forecast" => "execution-tools",
        "odds" => "order-outcomes",
        "export" => "hftbacktest",
        "serve" => "server",
        c => c,
    };
    let markets = USAGE
        .split_once("Markets:")
        .and_then(|(_, rest)| rest.split_once("\n\n"))
        .map(|(m, _)| format!("\n\nMarkets:{m}"))
        .filter(|_| {
            !matches!(
                cmd,
                "check"
                    | "cost"
                    | "review"
                    | "benchmark"
                    | "matching"
                    | "holdout"
                    | "fill-test"
                    | "forecast"
                    | "odds"
            )
        })
        .unwrap_or_default();
    format!(
        "Usage:\n{}{markets}\n\nDocs: https://justinalick.github.io/hyperghost/{doc}/\n\
         All commands: hyperghost --help",
        out.join("\n")
    )
}

/// Run the command line on `args`, the arguments after the program name,
/// and return its exit status: 0 on success, 1 when `check` found problems,
/// 2 on a usage, I/O or verification error (each command's help says
/// which). Output goes to the process's stdout and stderr.
#[allow(clippy::needless_pass_by_value)] // the binary's argv, owned
pub fn run(args: Vec<String>) -> ExitCode {
    COMMAND.set(None);
    if let Some(c) = args.first() {
        if [
            "cost",
            "review",
            "benchmark",
            "matching",
            "holdout",
            "fill-test",
            "forecast",
            "odds",
            "check",
            "own-orders",
            "order-latency",
            "export",
            "extract",
            "manifest",
            "live",
            "serve",
            "priority-fees",
        ]
        .contains(&c.as_str())
        {
            COMMAND.set(Some(c.clone()));
        }
    }
    match args.first().map(String::as_str) {
        Some(
            cmd @ ("cost" | "review" | "benchmark" | "matching" | "holdout" | "fill-test"
            | "forecast" | "odds"),
        ) => commands::command(cmd, &args[1..]),
        Some("check") => check(&args[1..]),
        Some("own-orders") => own_orders(&args[1..]),
        Some("order-latency") => order_latency::run(&args[1..]),
        Some("export") => export(&args[1..]),
        Some("extract") => extract(&args[1..]),
        #[cfg(feature = "tools")]
        Some("manifest") => manifest::run(&args[1..]),
        #[cfg(not(feature = "tools"))]
        Some("manifest") => {
            eprintln!("error: {}", commands::needs_tools("manifest"));
            ExitCode::from(2)
        }
        Some("live") => live(&args[1..]),
        Some("serve") => serve(&args[1..]),
        Some("priority-fees") => priority_fees(&args[1..]),
        Some("--version" | "-V") => {
            println!("hyperghost {}", env!("CARGO_PKG_VERSION"));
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
    eprintln!("error: {msg}\n\n{}", help_for(current_command().as_deref()));
    ExitCode::from(2)
}

fn check(args: &[String]) -> ExitCode {
    let mut json = false;
    let mut clocks = false;
    let mut path = None;
    let mut checkpoints = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => json = true,
            "--clocks" => clocks = true,
            "--checkpoints" => match it.next() {
                Some(d) => checkpoints = Some(d.clone()),
                None => return usage("--checkpoints needs a directory"),
            },
            "--help" | "-h" => {
                println!("{}", help_for(current_command().as_deref()));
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
    let checkpoints = checkpoints.as_deref().map(std::path::Path::new);
    let result = if clocks {
        hyperghost::check::check_with_clocks(&path, checkpoints)
    } else {
        hyperghost::check::check_with(&path, checkpoints).map(|report| {
            hyperghost::check::ClockCheck {
                report,
                clocks: Vec::new(),
            }
        })
    };
    let checked = match result {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {path}: {e}");
            return ExitCode::from(2);
        }
    };
    let output = if json {
        let output = if clocks {
            serde_json::to_string_pretty(&checked)
        } else {
            serde_json::to_string_pretty(&checked.report)
        };
        match output {
            Ok(s) => commands::write_report(format_args!("{s}\n")),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        use std::fmt::Write as _;
        let mut text = checked.report.to_text();
        if clocks {
            text.push_str("\nBlock clocks (diagnostic only, separate from coverage)\n");
        }
        for audit in checked.clocks {
            writeln!(text, "{audit}").expect("writing to a String cannot fail");
        }
        commands::write_report(format_args!("{text}"))
    };
    if let Err(e) = output {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    if checked.report.problems == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Options of `own-orders`.
#[derive(Default)]
struct OwnArgs {
    dir: Option<String>,
    checkpoints_dir: Option<String>,
    diffs: Vec<String>,
    fills: Vec<String>,
    statuses: Vec<String>,
    checkpoint: Vec<String>,
    coin: Option<String>,
    users: Vec<String>,
    users_file: Option<String>,
    orders: Option<String>,
    sent: Option<String>,
    sz_decimals: Option<u32>,
    markets: Option<String>,
    from: Option<u64>,
    to: Option<u64>,
    max_k: u64,
    json: bool,
    per_order: bool,
}

fn parse_own(args: &[String]) -> Result<OwnArgs, String> {
    let mut o = OwnArgs {
        max_k: 6,
        ..OwnArgs::default()
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        let num = |name: &str, v: String| {
            v.parse::<u64>()
                .map_err(|_| format!("{name} needs a whole number, not {v:?}"))
        };
        match a.as_str() {
            "--checkpoints" => o.checkpoints_dir = Some(val(a)?),
            "--diffs" => o.diffs.push(val(a)?),
            "--fills" => o.fills.push(val(a)?),
            "--statuses" => o.statuses.push(val(a)?),
            "--checkpoint" => o.checkpoint.push(val(a)?),
            "--coin" => {
                let c = val(a)?;
                if o.coin.as_ref().is_some_and(|x| *x != c) {
                    return Err(format!("--coin {c} and --market name different coins"));
                }
                o.coin = Some(c);
            }
            "--user" => o.users.push(val(a)?),
            "--users-file" => o.users_file = Some(val(a)?),
            "--orders" => o.orders = Some(val(a)?),
            "--sent" => o.sent = Some(val(a)?),
            "--markets" => o.markets = Some(val(a)?),
            "--market" => {
                let m = parse_market(&val(a)?)?;
                if o.coin.as_ref().is_some_and(|c| *c != m.coin) {
                    return Err(format!(
                        "--market {} and --coin name different coins",
                        m.coin
                    ));
                }
                o.coin = Some(m.coin);
                if let Some(d) = m.sz_decimals {
                    o.sz_decimals = Some(checked_scale(o.sz_decimals, d)?);
                }
            }
            "--sz-decimals" => {
                let v = val(a)?;
                let d = u32::try_from(num(a, v)?)
                    .ok()
                    .filter(|&d| d <= 6)
                    .ok_or("--sz-decimals is 0 to 6")?;
                o.sz_decimals = Some(checked_scale(o.sz_decimals, d)?);
            }
            "--from" => o.from = Some(num(a, val(a)?)?),
            "--to" => o.to = Some(num(a, val(a)?)?),
            "--max-k" => o.max_k = num(a, val(a)?)?.max(1),
            "--json" => o.json = true,
            "--per-order" => o.per_order = true,
            s if s.starts_with('-') => return Err(format!("unknown option {s:?}")),
            s if o.dir.is_none() => o.dir = Some(s.to_owned()),
            s => return Err(format!("unexpected argument {s:?}")),
        }
    }
    let named = !o.diffs.is_empty()
        || !o.fills.is_empty()
        || !o.statuses.is_empty()
        || !o.checkpoint.is_empty();
    if (o.dir.is_some() && named) || (o.dir.is_none() && o.checkpoints_dir.is_some()) {
        return Err("choose a node data directory or explicit files, with --checkpoints only in directory mode".into());
    }
    Ok(o)
}

/// An `own-orders` error: a usage error prints the usage too.
enum OwnErr {
    Usage(String),
    Fail(String),
}

fn own_orders(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help_for(current_command().as_deref()));
        return ExitCode::SUCCESS;
    }
    match own_orders_run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(OwnErr::Usage(m)) => usage(&m),
        Err(OwnErr::Fail(m)) => {
            eprintln!("error: {m}");
            ExitCode::from(2)
        }
    }
}

fn own_market(o: &OwnArgs, coin: &str) -> Result<hyperghost::Market, OwnErr> {
    if let (Some(d), Some(_)) = (o.sz_decimals, &o.markets) {
        return Ok(hyperghost::Market::perp(coin, d));
    }
    if let Some(dir) = &o.markets {
        return hyperghost::Markets::from_info_dir(dir)
            .and_then(|m| m.get(coin).cloned())
            .map_err(|e| OwnErr::Fail(format!("{dir}: {e}")));
    }
    o.sz_decimals
        .or_else(|| hyperghost::Scale::for_coin(coin).map(|s| s.sz_decimals))
        .map(|d| hyperghost::Market::perp(coin, d))
        .ok_or_else(|| {
            OwnErr::Usage(format!(
                "give --market {coin}=szDecimals or --markets <dir>: szDecimals for {coin:?} is not built in"
            ))
        })
}

/// An extract keeps its checkpoints below the archive root. Plain node
/// recordings still default to the root, and explicit paths always win.
fn recording_dir(dir: &str, checkpoints: Option<&str>) -> hyperghost::source::NodeDir {
    let root = std::path::Path::new(dir);
    let location = checkpoints.map_or_else(
        || {
            if root.join(hyperghost::extract::MANIFEST).is_file()
                || root.join("hl-replay-archive.json").is_file()
            {
                root.join("checkpoints")
            } else {
                root.to_owned()
            }
        },
        std::path::PathBuf::from,
    );
    hyperghost::source::NodeDir::new(root, location)
}

fn own_files(
    o: &OwnArgs,
    w: hyperghost::source::Window,
) -> Result<hyperghost::source::NodeFiles, OwnErr> {
    use hyperghost::source::NodeFiles;
    match (&o.dir, o.diffs.is_empty()) {
        (Some(dir), true) => recording_dir(dir, o.checkpoints_dir.as_deref())
            .files(w)
            .map_err(|e| OwnErr::Fail(format!("{dir}: {e}"))),
        (None, false) => Ok(NodeFiles {
            diffs: o.diffs.iter().map(Into::into).collect(),
            fills: o.fills.iter().map(Into::into).collect(),
            statuses: o.statuses.iter().map(Into::into).collect(),
            checkpoints: o.checkpoint.iter().map(Into::into).collect(),
            heights: None,
        }),
        _ => Err(OwnErr::Usage(
            "give a node data directory, or --diffs, --fills and --checkpoint files".into(),
        )),
    }
}

/// The oids of the orders asked for: by address in the diffs, or from an
/// export.
fn own_oids(
    o: &OwnArgs,
    files: &hyperghost::source::NodeFiles,
    coin: &str,
) -> Result<rustc_hash::FxHashSet<u64>, OwnErr> {
    use hyperghost::own;
    let mut users = o.users.clone();
    if let Some(f) = &o.users_file {
        let t = std::fs::read_to_string(f).map_err(|e| OwnErr::Fail(format!("{f}: {e}")))?;
        users.extend(
            t.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(str::to_owned),
        );
    }
    if users.is_empty() && o.orders.is_none() {
        return Err(OwnErr::Usage(
            "say whose orders: --user, --users-file or --orders".into(),
        ));
    }
    let mut oids = rustc_hash::FxHashSet::default();
    if !users.is_empty() {
        let r = hyperghost::node::open_many(&files.diffs)
            .map_err(|e| OwnErr::Fail(format!("reading diffs: {e}")))?;
        let found = own::oids_of_users(r, coin, &users, o.from, o.to)
            .map_err(|e| OwnErr::Fail(format!("reading diffs: {e}")))?;
        oids.extend(found);
    }
    if let Some(f) = &o.orders {
        let found = std::fs::read_to_string(f)
            .map_err(|e| e.to_string())
            .and_then(|t| own::oids_in_export(&t, coin).map_err(|e| e.to_string()))
            .map_err(|e| OwnErr::Fail(format!("{f}: {e}")))?;
        oids.extend(found);
    }
    if oids.is_empty() {
        // Count, never echo: addresses stay out of every output.
        let malformed = users
            .iter()
            .filter(|u| {
                let hex = u.strip_prefix("0x").or_else(|| u.strip_prefix("0X"));
                !hex.is_some_and(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            })
            .count();
        let hint = if malformed > 0 {
            format!(
                " ({malformed} of the {} given addresses are not 0x followed by 40 hex digits)",
                users.len()
            )
        } else {
            String::new()
        };
        return Err(OwnErr::Fail(format!(
            "no {coin} orders found for the given addresses or export{hint}"
        )));
    }
    Ok(oids)
}

fn own_orders_run(args: &[String]) -> Result<(), OwnErr> {
    use hyperghost::own;
    use hyperghost::source::{Loaded, Source, Window};

    let o = parse_own(args).map_err(OwnErr::Usage)?;
    let coin = o
        .coin
        .clone()
        .ok_or_else(|| OwnErr::Usage("own-orders needs --coin".into()))?;
    let market = own_market(&o, &coin)?;
    let w = Window {
        from_block: o.from,
        to_block: o.to,
    };
    let files = own_files(&o, w)?;
    let oids = own_oids(&o, &files, &coin)?;
    let sent = match &o.sent {
        None => rustc_hash::FxHashMap::default(),
        Some(f) => std::fs::File::open(f)
            .map_err(|e| e.to_string())
            .and_then(|h| own::read_sent(std::io::BufReader::new(h)))
            .map_err(|e| OwnErr::Fail(format!("{f}: {e}")))?,
    };
    let fail = |e: &dyn std::fmt::Display| OwnErr::Fail(e.to_string());
    // Send times are placed among every chain block by the time the node
    // wrote it, which the joined events do not keep: read the diffs again.
    let clock = if sent.is_empty() {
        None
    } else {
        let r = hyperghost::node::open_many(&files.diffs)
            .map_err(|e| OwnErr::Fail(format!("reading diffs: {e}")))?;
        let none = rustc_hash::FxHashSet::default();
        let scan = hyperghost::order_latency::scan(r, None, &coin, &none)
            .map_err(|e| OwnErr::Fail(format!("reading diffs: {e}")))?;
        Some(scan.chain_clock(None))
    };
    let loaded = files.load(&market, w).map_err(|e| fail(&e))?;
    warn_beyond_data(&loaded);
    let paid = match &loaded {
        Loaded::Node { data, .. } => Some(data.paid_taker_blocks.clone()),
        Loaded::Oxford { .. } => None,
    };
    let window = loaded
        .verify(hyperghost::replay::ReplayConfig::default())
        .map_err(|v| {
            OwnErr::Fail(format!(
                "the data did not verify, so nothing is reported: {v}"
            ))
        })?;
    let report = own::own_orders(
        window,
        market.scale,
        &oids,
        &sent,
        clock.as_ref(),
        paid.as_deref(),
        own::OwnConfig { max_k: o.max_k },
    )
    .map_err(|e| fail(&e))?;
    if o.json {
        let mut v = serde_json::to_value(&report).map_err(|e| fail(&e))?;
        if !o.per_order {
            if let Some(m) = v.as_object_mut() {
                m.remove("orders");
            }
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| fail(&e))?
        );
    } else {
        print!("{}", report.to_text());
    }
    Ok(())
}

/// Options of `export hftbacktest`.
#[derive(Default)]
struct ExportArgs {
    dir: Option<String>,
    checkpoints: Option<String>,
    oxford: Option<[String; 3]>,
    markets: Vec<hyperghost::source::Market>,
    from: Option<u64>,
    to: Option<u64>,
    out: String,
    latency: i64,
    json: bool,
    audit: bool,
}

/// A `--market` argument: `COIN=szDecimals`, or `COIN` alone when
/// `--markets <dir>` or the built-in coins (BTC, ETH, SOL) give its
/// szDecimals. The same spelling in every command.
#[derive(Clone, Debug, Default)]
struct MarketArg {
    coin: String,
    sz_decimals: Option<u32>,
}

fn checked_scale(old: Option<u32>, new: u32) -> Result<u32, String> {
    if old.is_some_and(|prior| prior != new) {
        return Err("conflicting szDecimals for the same market".into());
    }
    Ok(new)
}

fn parse_market(s: &str) -> Result<MarketArg, String> {
    let (coin, dec) = match s.rsplit_once('=') {
        Some((c, d)) => {
            let d: u32 = d
                .parse()
                .ok()
                .filter(|d| *d <= 6)
                .ok_or_else(|| format!("--market {s:?}: szDecimals must be 0 to 6"))?;
            (c, Some(d))
        }
        None => (s, None),
    };
    if coin.is_empty() {
        return Err(format!("--market {s:?}: no coin"));
    }
    Ok(MarketArg {
        coin: coin.to_owned(),
        sz_decimals: dec,
    })
}

/// Each `--market`'s szDecimals: as given, else from `--markets <dir>`
/// (saved `meta`/`perpDexs`), else built in.
fn resolve_markets(
    args: &[MarketArg],
    dir: Option<&str>,
) -> Result<Vec<hyperghost::Market>, String> {
    let saved = dir
        .map(|d| hyperghost::Markets::from_info_dir(d).map_err(|e| format!("--markets {d}: {e}")))
        .transpose()?;
    args.iter()
        .map(|a| {
            let d = a
                .sz_decimals
                .or_else(|| {
                    saved
                        .as_ref()
                        .and_then(|m| m.get(&a.coin).ok())
                        .map(|m| m.scale.sz_decimals)
                })
                .or_else(|| hyperghost::Scale::for_coin(&a.coin).map(|s| s.sz_decimals))
                .ok_or_else(|| {
                    format!(
                        "--market {c}: szDecimals not known; give --market {c}=szDecimals \
                         (from the meta info request) or --markets <dir>",
                        c = a.coin
                    )
                })?;
            Ok(hyperghost::Market::perp(&a.coin, d))
        })
        .collect()
}

fn parse_export(args: &[String]) -> Result<ExportArgs, String> {
    let mut a = ExportArgs {
        out: ".".into(),
        ..ExportArgs::default()
    };
    let (mut market_args, mut markets_dir) = (Vec::new(), None);
    let mut it = args.iter();
    let value = |it: &mut std::slice::Iter<'_, String>, flag: &str| {
        it.next()
            .cloned()
            .ok_or_else(|| format!("{flag} needs a value"))
    };
    let num = |v: String, flag: &str| {
        v.parse::<u64>()
            .map_err(|_| format!("{flag}: not a block number: {v:?}"))
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => a.json = true,
            "--audit" => a.audit = true,
            "--checkpoints" => a.checkpoints = Some(value(&mut it, arg)?),
            "--market" => market_args.push(parse_market(&value(&mut it, arg)?)?),
            "--markets" => markets_dir = Some(value(&mut it, arg)?),
            "--from" => a.from = Some(num(value(&mut it, arg)?, arg)?),
            "--to" => a.to = Some(num(value(&mut it, arg)?, arg)?),
            "--out" => a.out = value(&mut it, arg)?,
            "--feed-latency-ns" => {
                let v = value(&mut it, arg)?;
                a.latency = v
                    .parse()
                    .map_err(|_| format!("{arg}: not a whole number of ns: {v:?}"))?;
            }
            "--oxford" => {
                a.oxford = Some([
                    value(&mut it, "--oxford")?,
                    value(&mut it, "--oxford")?,
                    value(&mut it, "--oxford")?,
                ]);
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s:?}")),
            s if a.dir.is_none() => a.dir = Some(s.to_owned()),
            s => return Err(format!("unexpected argument {s:?}")),
        }
    }
    if a.audit && !a.json {
        return Err("--audit requires --json".into());
    }
    if !(0..i64::MAX).contains(&a.latency) {
        return Err("--feed-latency-ns must be nonnegative and less than i64::MAX".into());
    }
    if market_args.is_empty() {
        return Err("export needs at least one --market COIN=szDecimals".into());
    }
    a.markets = resolve_markets(&market_args, markets_dir.as_deref())?;
    match (&a.dir, &a.oxford) {
        (Some(_), Some(_)) => Err("give a node data directory or --oxford, not both".into()),
        (None, None) => Err("export needs a node data directory or --oxford <files>".into()),
        (None, Some(_)) if a.markets.len() != 1 || a.from.is_some() || a.to.is_some() => Err(
            "Oxford files hold one coin and load as a whole hour: one --market, no --from/--to"
                .into(),
        ),
        _ => Ok(a),
    }
}

/// `BTC` -> `BTC.npy`, `xyz:GOLD` -> `xyz_GOLD.npy`.
fn npy_name(coin: &str) -> String {
    let safe: String = coin
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe}.npy")
}

fn export(args: &[String]) -> ExitCode {
    use hyperghost::hftbacktest::export_files_audited;
    use hyperghost::source::{OxfordFiles, Window};

    match args.first().map(String::as_str) {
        Some("hftbacktest") => {}
        Some("--help" | "-h") => {
            println!("{}", help_for(current_command().as_deref()));
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            return usage(&format!(
                "unknown export format {other:?} (try hftbacktest)"
            ));
        }
        None => return usage("export needs a format: hftbacktest"),
    }
    if args[1..].iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help_for(current_command().as_deref()));
        return ExitCode::SUCCESS;
    }
    let a = match parse_export(&args[1..]) {
        Ok(a) => a,
        Err(e) => return usage(&e),
    };
    let out = std::path::Path::new(&a.out);
    if let Err(e) = std::fs::create_dir_all(out) {
        eprintln!("error: {}: {e}", out.display());
        return ExitCode::from(2);
    }
    let paths: Vec<std::path::PathBuf> = a
        .markets
        .iter()
        .map(|m| out.join(npy_name(&m.coin)))
        .collect();
    let result = if let Some([diffs, statuses, trades]) = &a.oxford {
        let src = OxfordFiles {
            diffs: diffs.into(),
            statuses: statuses.into(),
            trades: trades.into(),
        };
        export_files_audited(&src, &a.markets, &[Window::default()], &paths, a.latency)
    } else {
        let dir = recording_dir(a.dir.as_deref().unwrap_or("."), a.checkpoints.as_deref());
        let w = Window {
            from_block: a.from,
            to_block: a.to,
        };
        match dir.segments(w) {
            Ok(segs) => export_files_audited(&dir, &a.markets, &segs, &paths, a.latency),
            Err(e) => Err(hyperghost::hftbacktest::ExportError::Source(e)),
        }
    };
    let reports = match result {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    print_reports(&a, &paths, &reports)
}

fn print_reports(
    a: &ExportArgs,
    paths: &[std::path::PathBuf],
    reports: &[hyperghost::hftbacktest::AuditedExport],
) -> ExitCode {
    if a.json {
        let rows: Vec<serde_json::Value> = a
            .markets
            .iter()
            .zip(paths)
            .zip(reports)
            .map(|((m, p), r)| {
                let mut row = serde_json::json!({
                    "coin": m.coin,
                    "file": p.display().to_string(),
                    "report": r.report,
                });
                if a.audit {
                    row["audit"] = serde_json::json!(r.audit);
                }
                row
            })
            .collect();
        match serde_json::to_string_pretty(&rows) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    } else {
        for ((m, p), r) in a.markets.iter().zip(paths).zip(reports) {
            let r = &r.report;
            println!(
                "{}: {} records ({} orders resting at the start, {} events) -> {}",
                m.coin,
                r.records,
                r.seeded_orders,
                r.events,
                p.display()
            );
            if r.insert_before_adds > 0 {
                println!(
                    "  {} adds were placed in front of a resting order (insertBefore); \
                     hftbacktest appends them to the back of their level, behind {} \
                     orders they had jumped. Sizes and levels are exact; a backtest \
                     order resting behind such a jump sees less size ahead of it than \
                     there was.",
                    r.insert_before_adds, r.orders_jumped
                );
            }
        }
    }
    ExitCode::SUCCESS
}

/// A comma-separated list.
fn list(v: &str) -> Vec<String> {
    v.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

#[allow(clippy::too_many_lines)] // one flat argument loop
fn extract(args: &[String]) -> ExitCode {
    use hyperghost::extract::{Archive, Input, Options};
    use std::path::PathBuf;

    let mut opts = Options::default();
    let mut inputs: Vec<String> = Vec::new();
    let mut out = None;
    let mut checkpoints = None;
    let mut info = None;
    let mut files: [Vec<PathBuf>; 3] = Default::default();
    let mut verify = true;
    let mut json = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--help" || a == "-h" {
            println!("{}", help_for(current_command().as_deref()));
            return ExitCode::SUCCESS;
        }
        let mut value = |what: &str| -> Result<String, ExitCode> {
            it.next()
                .cloned()
                .ok_or_else(|| usage(&format!("{a} needs {what}")))
        };
        let r: Result<(), ExitCode> = (|| {
            match a.as_str() {
                "--coins" => {
                    for c in list(&value("a list of coins")?) {
                        if !opts.coins.contains(&c) {
                            opts.coins.push(c);
                        }
                    }
                }
                "--out" | "-o" => out = Some(value("a directory")?),
                "--from" | "--to" => {
                    let v = value("a block number")?;
                    let b: u64 = v
                        .parse()
                        .map_err(|_| usage(&format!("{a}: not a block number: {v:?}")))?;
                    if a == "--from" {
                        opts.from_block = Some(b);
                    } else {
                        opts.to_block = Some(b);
                    }
                }
                "--checkpoints" => checkpoints = Some(value("a directory")?),
                "--info" | "--markets" => info = Some(value("a directory")?),
                "--market" => {
                    let m = parse_market(&value("COIN=szDecimals")?).map_err(|e| usage(&e))?;
                    if let Some(d) = m.sz_decimals {
                        checked_scale(opts.sz_decimals.insert(m.coin.clone(), d), d)
                            .map_err(|e| usage(&e))?;
                    }
                    if !opts.coins.contains(&m.coin) {
                        opts.coins.push(m.coin);
                    }
                }
                "--sz-decimals" => {
                    for kv in list(&value("COIN=N pairs")?) {
                        let Some((c, n)) = kv.rsplit_once('=') else {
                            return Err(usage(&format!("--sz-decimals: {kv:?} is not COIN=N")));
                        };
                        let n: u32 = n.parse().ok().filter(|&n| n <= 6).ok_or_else(|| {
                            usage(&format!("--sz-decimals: {kv:?}: N must be 0 to 6"))
                        })?;
                        checked_scale(opts.sz_decimals.insert(c.to_owned(), n), n)
                            .map_err(|e| usage(&e))?;
                    }
                }
                "--diffs" => files[0].extend(list(&value("files")?).into_iter().map(PathBuf::from)),
                "--fills" => files[1].extend(list(&value("files")?).into_iter().map(PathBuf::from)),
                "--statuses" => {
                    files[2].extend(list(&value("files")?).into_iter().map(PathBuf::from));
                }
                "--no-verify" => verify = false,
                "--json" => json = true,
                s if s.starts_with('-') => return Err(usage(&format!("unknown option {s:?}"))),
                s => inputs.push(s.to_owned()),
            }
            Ok(())
        })();
        if let Err(code) = r {
            return code;
        }
    }
    let Some(out) = out else {
        return usage("extract needs --out <dir>");
    };
    if opts.coins.is_empty() {
        return usage("extract needs --coins or --market");
    }
    let fail = |e: &dyn std::fmt::Display| {
        eprintln!("error: {e}");
        ExitCode::from(2)
    };

    // Find the files: directories as `check` reads them, plus named files.
    let mut input = Input::default();
    let ck_dir = checkpoints.as_deref().map(std::path::Path::new);
    if inputs.is_empty() && files[0].is_empty() {
        return usage("extract needs a node data directory or --diffs and --fills");
    }
    for (i, p) in inputs.iter().enumerate() {
        let found = match Input::find(p, if i == 0 { ck_dir } else { None }) {
            Ok(f) => f,
            Err(e) => return fail(&format!("{p}: {e}")),
        };
        input.diffs.extend(found.diffs);
        input.fills.extend(found.fills);
        input.statuses.extend(found.statuses);
        input.checkpoints.extend(found.checkpoints);
    }
    if inputs.is_empty() {
        if let Some(d) = ck_dir {
            // Every file with a height in its name is a checkpoint here, as
            // with `check --checkpoints`, whatever else it is called.
            match Input::find(d, Some(d)) {
                Ok(f) => input.checkpoints.extend(f.checkpoints),
                Err(e) => return fail(&format!("{}: {e}", d.display())),
            }
        }
    }
    let [named_diffs, named_fills, named_statuses] = files;
    input.diffs.extend(named_diffs);
    input.fills.extend(named_fills);
    input.statuses.extend(named_statuses);

    // szDecimals: --sz-decimals, then --info, then the built-in coins.
    let markets = match info.as_deref().map(hyperghost::Markets::from_info_dir) {
        Some(Ok(m)) => Some(m),
        Some(Err(e)) => return fail(&format!("--info: {e}")),
        None => None,
    };
    let mut missing = Vec::new();
    for c in &opts.coins {
        if opts.sz_decimals.contains_key(c) {
            continue;
        }
        let d = markets
            .as_ref()
            .and_then(|m| m.get(c).ok())
            .map(|m| m.scale.sz_decimals)
            .or_else(|| hyperghost::Scale::for_coin(c).map(|s| s.sz_decimals));
        match d {
            Some(d) => {
                opts.sz_decimals.insert(c.clone(), d);
            }
            None => missing.push(c.clone()),
        }
    }
    if verify && !missing.is_empty() {
        return usage(&format!(
            "no szDecimals for {}: give --market COIN=szDecimals or --markets <dir> (or --no-verify)",
            missing.join(", ")
        ));
    }

    let started = std::time::Instant::now();
    let m = match hyperghost::extract::extract(&input, &opts, &out) {
        Ok(m) => m,
        Err(e) => return fail(&e),
    };
    let wrote = started.elapsed();
    let mut verified = Ok(());
    if verify {
        match Archive::open(&out) {
            Ok(mut a) => match a.verify(None) {
                Ok(v) => {
                    if let Err(e) = a.record(v) {
                        return fail(&e);
                    }
                }
                Err(e) => verified = Err(e.to_string()),
            },
            Err(e) => return fail(&e),
        }
    }
    let m = match Archive::open(&out) {
        Ok(a) => a.manifest,
        Err(_) => m,
    };
    // A clean early end of the data moves the range; say so even with --json.
    if let Some(s) = &m.short {
        let ended: Vec<String> = s
            .ended
            .iter()
            .map(|(name, b)| format!("{name} at block {b}"))
            .collect();
        eprintln!(
            "warning: the data ends before checkpoint(s) {:?} ({}); the archive stops at block {}",
            s.unreached,
            ended.join(", "),
            m.to_block
        );
    }
    if json {
        match serde_json::to_string_pretty(&m) {
            Ok(s) => println!("{s}"),
            Err(e) => return fail(&e),
        }
    } else {
        println!(
            "wrote {out}: {} from block {} to {} ({} blocks, {} checkpoint interval(s)) in {:.1} s",
            m.coins.join(","),
            m.from_block,
            m.to_block,
            m.to_block - m.from_block + 1,
            m.segments.len(),
            wrote.as_secs_f64()
        );
        for (name, t) in &m.totals {
            println!(
                "  {name:<9} {:>12} events read, {:>10} kept, {:>14} bytes read, {:>12} bytes written",
                t.events_read, t.events_kept, t.bytes_read, t.bytes_written
            );
        }
        if m.asked.to_block.is_some_and(|t| t != m.to_block)
            || m.asked.from_block.is_some_and(|f| f != m.from_block)
        {
            println!("  note: the range is cut to the checkpoints that bound it");
        }
        for v in &m.verified {
            let last = m.checkpoints.last();
            let orders = last.and_then(|c| c.orders.get(&v.coin));
            match (last, orders) {
                (Some(c), Some(n)) => println!(
                    "  verified {}: {} events, book equal to {} checkpoint(s); {n} orders rest at {}",
                    v.coin, v.events, v.checkpoints_matched, c.height
                ),
                _ => println!(
                    "  verified {}: {} events, book equal to {} checkpoint(s)",
                    v.coin, v.events, v.checkpoints_matched
                ),
            }
        }
        if !verify {
            println!("  not verified (--no-verify)");
        }
    }
    match verified {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: the archive does not replay to its checkpoints: {e}");
            ExitCode::from(1)
        }
    }
}

fn live(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help_for(Some("live")));
        return ExitCode::SUCCESS;
    }
    live_exit(live_run(args))
}

/// Why `live` or `serve` ended.
enum LiveEnd {
    /// The command can't work as given: exit 2, with the help.
    Usage(String),
    /// Something failed while running, which a restart may cure: exit 1.
    Failed(String),
}

impl From<String> for LiveEnd {
    fn from(e: String) -> Self {
        Self::Usage(e)
    }
}

impl From<hyperghost::live::LiveError> for LiveEnd {
    fn from(e: hyperghost::live::LiveError) -> Self {
        match e {
            hyperghost::live::LiveError::Config(m) => Self::Usage(m),
            hyperghost::live::LiveError::Io(e) => Self::Failed(e.to_string()),
        }
    }
}

fn live_exit(r: Result<(), LiveEnd>) -> ExitCode {
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(LiveEnd::Usage(e)) => usage(&e),
        Err(LiveEnd::Failed(e)) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

/// Opens the node's directory. Every failure here exits 1, a missing
/// directory included: after a reboot this may start before the node has
/// written anything, and a service manager must try again.
fn open_live(cfg: hyperghost::live::LiveConfig) -> Result<hyperghost::live::Live, LiveEnd> {
    hyperghost::live::Live::open(cfg).map_err(|e| LiveEnd::Failed(e.to_string()))
}

/// The endpoint of `--metrics`, if asked for.
fn start_monitor(out: &LiveOut) -> Result<Option<hyperghost::monitor::Monitor>, LiveEnd> {
    let Some(cfg) = out.monitor.clone() else {
        return Ok(None);
    };
    let listen = cfg.listen.clone();
    let m = hyperghost::monitor::Monitor::bind(cfg)
        .map_err(|e| LiveEnd::Failed(format!("--metrics {listen}: {e}")))?;
    eprintln!(
        "health and metrics on http://{0}/healthz and http://{0}/metrics",
        m.local_addr()
    );
    Ok(Some(m))
}

/// What `hyperghost live` prints and for how long.
struct LiveOut {
    /// The fake node of `--demo`: kept alive for the run.
    demo: Option<hyperghost::live::demo::Demo>,
    depth: usize,
    every: std::time::Duration,
    secs: Option<u64>,
    json: bool,
    monitor: Option<hyperghost::monitor::MonitorConfig>,
}

#[allow(clippy::too_many_lines)] // one arm per option
fn parse_live(args: &[String]) -> Result<(hyperghost::live::LiveConfig, LiveOut), String> {
    use std::time::Duration;
    let (mut root, mut checkpoints, mut market_args) = (None, None, Vec::new());
    let mut markets_dir = None;
    let mut out = LiveOut {
        demo: None,
        depth: 5,
        every: Duration::from_secs(1),
        secs: None,
        json: false,
        monitor: None,
    };
    let (mut metrics, mut max_age) = (None, None);
    let (mut statuses, mut info, mut snap_every, mut max_unverified) = (None, None, 600, None);
    let (mut demo, mut speed) = (None::<String>, 1.0_f64);
    let mut keep_snapshots = false;
    let mut it = args.iter();
    let num = |v: Option<&String>, f: &str| -> Result<u64, String> {
        v.and_then(|s| s.parse().ok())
            .ok_or_else(|| format!("{f} needs a whole number"))
    };
    // Another option in its place means that the value was forgotten.
    let value = |v: Option<&String>, f: &str, what: &str| -> Result<String, String> {
        v.filter(|s| !s.starts_with("--"))
            .cloned()
            .ok_or_else(|| format!("{f} needs {what}"))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--checkpoints" => checkpoints = Some(value(it.next(), a, "a directory")?),
            "--market" => market_args.push(parse_market(
                it.next().ok_or("--market needs COIN=szDecimals")?,
            )?),
            "--markets" => markets_dir = Some(value(it.next(), a, "a directory")?),
            "--depth" => out.depth = usize::try_from(num(it.next(), "--depth")?).unwrap_or(5),
            "--every-ms" => out.every = Duration::from_millis(num(it.next(), "--every-ms")?),
            "--for" => out.secs = Some(num(it.next(), "--for")?),
            "--json" => out.json = true,
            "--no-statuses" => statuses = Some(false),
            "--info-server" => info = Some(value(it.next(), a, "host:port")?),
            "--snapshot-every" => snap_every = num(it.next(), "--snapshot-every")?,
            "--max-unverified" => max_unverified = Some(num(it.next(), "--max-unverified")?),
            "--keep-snapshots" => keep_snapshots = true,
            "--metrics" => metrics = Some(value(it.next(), a, "addr:port")?),
            "--max-age" => max_age = Some(num(it.next(), "--max-age")?),
            "--demo" => {
                demo = Some(
                    it.next()
                        .cloned()
                        .ok_or("--demo needs a node fixture directory")?,
                );
            }
            "--speed" => {
                speed = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|x: &f64| x.is_finite() && *x > 0.0)
                    .ok_or("--speed needs a number above 0")?;
            }
            s if s.starts_with("--") => return Err(format!("live: unknown option {s}")),
            s => {
                if root.replace(s.to_owned()).is_some() {
                    return Err("live: give one node data directory".into());
                }
            }
        }
    }
    match (metrics, max_age) {
        (Some(listen), age) => {
            let mut m = hyperghost::monitor::MonitorConfig {
                listen,
                ..Default::default()
            };
            if let Some(s) = age {
                m.max_age = Duration::from_secs(s);
            }
            out.monitor = Some(m);
        }
        (None, Some(_)) => {
            return Err("live: --max-age sets the health check of --metrics: give both".into());
        }
        (None, None) => {}
    }
    if let Some(dir) = &demo {
        if root.is_some() || checkpoints.is_some() {
            return Err("live: --demo writes its own data directory: give no other".into());
        }
        if market_args.is_empty() {
            market_args.push(demo_market(std::path::Path::new(dir))?);
        }
        let d = hyperghost::live::demo::Demo::start(std::path::Path::new(dir), speed)
            .map_err(|e| format!("live --demo: {e}"))?;
        root = Some(d.root().display().to_string());
        checkpoints = Some(d.checkpoints().display().to_string());
        let (a, b) = d.blocks();
        eprintln!(
            "demo: playing blocks {a} to {b} of {dir} as a node would write them, at {speed}x the \
             recorded pace"
        );
        out.demo = Some(d);
    }
    let root: String = root.ok_or("live: give the node's data directory")?;
    let checkpoints: String = checkpoints.ok_or("live: give --checkpoints <dir>")?;
    if market_args.is_empty() {
        return Err("live: give at least one --market COIN=szDecimals".into());
    }
    let markets = resolve_markets(&market_args, markets_dir.as_deref())?;
    let ms: Vec<(&str, hyperghost::Scale)> =
        markets.iter().map(|m| (m.coin.as_str(), m.scale)).collect();
    let mut cfg = hyperghost::live::LiveConfig::new(&root, &checkpoints, &ms);
    cfg.statuses = statuses;
    cfg.info_server = info;
    cfg.snapshot_every = Duration::from_secs(snap_every);
    cfg.prune_snapshots = !keep_snapshots;
    if let Some(m) = max_unverified {
        cfg.max_unverified = m;
    }
    Ok((cfg, out))
}

/// The coin of a bundled node fixture, from its file names.
fn demo_market(dir: &std::path::Path) -> Result<MarketArg, String> {
    let names: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| format!("live --demo {}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    for (prefix, m) in [("sol_", "SOL=2"), ("xyzGOLD_", "xyz:GOLD=4")] {
        if names.iter().any(|n| n.starts_with(prefix)) {
            return parse_market(m);
        }
    }
    Err("live --demo: give --market COIN=szDecimals for this fixture".into())
}

fn live_print(l: &hyperghost::live::Live, depth: usize, json: bool) {
    use hyperghost::live::Health;
    use hyperghost::snapshot::{decimal, l2};
    let (head, ts) = l.head().unwrap_or((0, 0));
    let verified = match l.health() {
        Health::Serving { verified } => Some(*verified),
        Health::Resyncing { .. } => None,
    };
    // Blocks applied since the last checkpoint matched: checked by the
    // book's own rules, not yet against the exchange's state.
    let unchecked = verified.map(|v| head.saturating_sub(v));
    for (coin, scale) in l.markets() {
        let levels: Vec<(&str, String, String, u32)> = l
            .book(coin)
            .map(|b| {
                l2(b, depth)
                    .into_iter()
                    .map(|x| {
                        (
                            if x.side == hyperghost::Side::Bid {
                                "bid"
                            } else {
                                "ask"
                            },
                            decimal(i128::from(x.px.0), scale.px_decimals),
                            decimal(i128::from(x.sz.0), scale.sz_decimals),
                            x.orders,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if json {
            let lv: Vec<serde_json::Value> = levels
                .iter()
                .map(|(s, p, z, o)| serde_json::json!({"side": s, "px": p, "sz": z, "orders": o}))
                .collect();
            println!(
                "{}",
                serde_json::json!({
                    "coin": coin, "block": head, "block_time_ns": ts,
                    "serving": verified.is_some(), "verified_at": verified,
                    "blocks_since_verified": unchecked, "levels": lv,
                })
            );
        } else if let (Some(v), Some(u)) = (verified, unchecked) {
            let side = |s: &str| {
                levels
                    .iter()
                    .filter(|x| x.0 == s)
                    .map(|x| format!("{} x {} ({})", x.1, x.2, x.3))
                    .collect::<Vec<_>>()
                    .join("  ")
            };
            println!(
                "{coin} block {head} (checkpoint {v} matched, {u} blocks since)  bids: {}  |  asks: {}",
                side("bid"),
                side("ask")
            );
        } else {
            match l.health() {
                Health::Resyncing { reason, need } if *need > 0 => println!(
                    "{coin} block {head}  not serving: {reason} (needs a checkpoint at or after block {need})"
                ),
                Health::Resyncing { reason, .. } => {
                    println!("{coin} block {head}  not serving: {reason}");
                }
                Health::Serving { .. } => {}
            }
        }
    }
}

#[allow(clippy::cast_precision_loss)] // durations far below 2^52 ns, shown to 2 digits
fn live_summary(s: &hyperghost::live::Stats, json: bool) {
    use hyperghost::live::Stats;
    let q = |v: &[u64], x: f64| Stats::quantile(v, x);
    if json {
        let summary = serde_json::json!({
            "blocks": s.blocks, "events": s.events,
            "latency_samples": s.latency_ns.len(),
            "latency_ns_p50": q(&s.latency_ns, 0.5),
            "latency_ns_p99": q(&s.latency_ns, 0.99),
            "cost_ns_p50": q(&s.cost_ns, 0.5),
            "cost_ns_p99": q(&s.cost_ns, 0.99),
            "poll_count": s.poll_hist.count(),
            "poll_ns_max": s.poll_hist.max_ns(),
            "read_ns_per_block": s.read_ns.checked_div(s.blocks),
        });
        println!("{}", serde_json::json!({ "summary": summary }));
    } else {
        let us =
            |v: Option<u64>| v.map_or("n/a".to_owned(), |n| format!("{:.1} µs", n as f64 / 1e3));
        let ms =
            |v: Option<u64>| v.map_or("n/a".to_owned(), |n| format!("{:.2} ms", n as f64 / 1e6));
        let p50 = q(&s.latency_ns, 0.5);
        // A write time minutes old means the files were not being written
        // as they were read (replayed files): no latency was measured.
        let latency = match p50 {
            Some(n) if n > 60_000_000_000 => format!(
                "node write to book not measured (the lines were written {:.1} h before they were read: \
                 replayed files, not a running node)",
                n as f64 / 3.6e12
            ),
            _ => format!(
                "node write to book p50 {}, p99 {} ({} samples)",
                ms(p50),
                ms(q(&s.latency_ns, 0.99)),
                s.latency_ns.len()
            ),
        };
        eprintln!(
            "{} blocks, {} events; {latency}; decode+apply per block p50 {}, p99 {}; reading {} per block",
            s.blocks,
            s.events,
            us(q(&s.cost_ns, 0.5)),
            us(q(&s.cost_ns, 0.99)),
            us(s.read_ns.checked_div(s.blocks)),
        );
    }
}

fn live_run(args: &[String]) -> Result<(), LiveEnd> {
    use hyperghost::live::Health;
    use std::time::{Duration, Instant};
    let (cfg, out) = parse_live(args)?;
    let monitor = start_monitor(&out)?;
    let mut live = open_live(cfg)?;
    if let Some(e) = live.watch_error() {
        eprintln!("note: can't watch the data directory ({e}); polling every 2 ms instead");
    }
    let until = out.secs.map(|s| Instant::now() + Duration::from_secs(s));
    let mut last_print: Option<Instant> = None;
    // --demo: end once the last block is in and its checkpoint matched
    // (or 10 s after the last block, if none does).
    let mut demo_done: Option<Instant> = None;
    loop {
        let now = Instant::now();
        if until.is_some_and(|u| now >= u) {
            break;
        }
        let p = live.poll()?;
        if let Some(m) = &monitor {
            m.update(&live, |_| {});
        }
        for n in &p.notes {
            if out.json {
                println!("{}", serde_json::json!({ "note": n.to_string() }));
            } else {
                eprintln!("{n}");
            }
        }
        if p.blocks > 0 && last_print.is_none_or(|t| t.elapsed() >= out.every) {
            last_print = Some(Instant::now());
            live_print(&live, out.depth, out.json);
        }
        if let Some(d) = &out.demo {
            let last = d.blocks().1;
            if d.finished() && live.head().is_some_and(|h| h.0 == last) {
                let t = *demo_done.get_or_insert(now);
                let matched =
                    matches!(live.health(), Health::Serving { verified } if *verified == last);
                if matched || t.elapsed() > Duration::from_secs(10) {
                    live_print(&live, out.depth, out.json);
                    break;
                }
            }
        }
        if p.blocks == 0 && p.notes.is_empty() {
            let left = until.map_or(Duration::MAX, |u| u.saturating_duration_since(now));
            live.wait(left);
        }
    }
    if let Some(mut d) = out.demo {
        d.stop()
            .map_err(|e| LiveEnd::Failed(format!("live --demo: the writer failed: {e}")))?;
    }
    live_summary(live.stats(), out.json);
    Ok(())
}

#[cfg(not(feature = "server"))]
fn serve(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help_for(Some("serve")));
        return ExitCode::SUCCESS;
    }
    usage(
        "serve: this build has no server; install with \
         `cargo install --locked hyperghost --features server`",
    )
}

#[cfg(feature = "server")]
fn serve(args: &[String]) -> ExitCode {
    live_exit(serve_run(args))
}

#[cfg(all(feature = "server", unix))]
struct NativeFeed {
    publisher: hyperghost::native::Publisher,
    revision: u64,
    frame: hyperghost::native::Frame,
}

#[cfg(all(feature = "server", unix))]
impl NativeFeed {
    fn bind(
        socket: Option<&str>,
        revision: Option<u64>,
        cfg: &hyperghost::server::ServerConfig,
        markets: usize,
    ) -> Result<Option<Self>, LiveEnd> {
        match (socket, revision) {
            (None, None) => Ok(None),
            (Some(path), Some(revision)) if markets == 1 => Ok(Some(Self {
                publisher: hyperghost::native::Publisher::bind(
                    std::path::Path::new(path),
                    cfg.max_clients,
                    cfg.max_buffer,
                )
                .map_err(|e| format!("native socket {path}: {e}"))?,
                revision,
                frame: hyperghost::native::Frame::default(),
            })),
            _ => Err(
                "serve: native feed requires one coin, --native-socket and --native-revision"
                    .to_owned()
                    .into(),
            ),
        }
    }

    fn poll(
        &mut self,
        live: &mut hyperghost::live::Live,
    ) -> Result<(hyperghost::live::Progress, bool), LiveEnd> {
        use hyperghost::live::{Health, Note};
        let (p, block) = live.poll_block()?;
        if p.notes
            .iter()
            .any(|n| matches!(n, Note::Stopped { .. } | Note::Seeded { .. }))
        {
            self.publisher.reset();
        }
        // Startup catch-up can deliver a block with Progress.blocks == 0.
        let mut busy = block.is_some();
        if let Some(b) = block {
            if let Err(e) = self.publisher.publish(&b, self.revision, &mut self.frame) {
                if e.kind() != std::io::ErrorKind::InvalidData {
                    return Err(LiveEnd::Failed(e.to_string()));
                }
                // Preserve WebSocket delivery. The native peers were closed
                // before any part of the unrepresentable block was sent.
                eprintln!("native gap at block {}: {e}", b.height);
            }
        } else if matches!(live.health(), Health::Serving { .. }) {
            // A listener failure is not a wrong command line: exit 1, as
            // when it fails while a block is sent, so a supervisor restarts.
            busy = self
                .publisher
                .service_idle()
                .map_err(|e| LiveEnd::Failed(e.to_string()))?;
        }
        Ok((p, busy))
    }
}

#[cfg(all(feature = "server", target_os = "linux"))]
fn native_cpus(arg: Option<&String>) -> Result<(usize, usize), String> {
    arg.and_then(|s| s.split_once(','))
        .and_then(|(w, r)| Some((w.parse().ok()?, r.parse().ok()?)))
        .ok_or_else(|| "serve: --native-cpus needs writer,reader".to_owned())
}

#[cfg(all(feature = "server", target_os = "linux"))]
fn start_workers<T>(
    cpus: Option<(usize, usize)>,
    native: bool,
    init: impl FnOnce() -> Result<T, LiveEnd>,
) -> Result<T, LiveEnd> {
    use hyperghost::native::linux::{pin_current_thread, with_background_cpus};
    let Some((writer, reader)) = cpus else {
        return init();
    };
    if !native {
        return Err("serve: --native-cpus requires a native feed"
            .to_owned()
            .into());
    }
    let placement_error = |e| format!("serve: --native-cpus: {e}");
    let workers = with_background_cpus(writer, reader, init).map_err(placement_error)??;
    pin_current_thread(writer).map_err(placement_error)?;
    Ok(workers)
}

#[cfg(feature = "server")]
fn bind_websocket(
    scfg: &hyperghost::server::ServerConfig,
) -> Result<hyperghost::server::Server, LiveEnd> {
    let server = hyperghost::server::Server::bind(scfg.clone())
        .map_err(|e| LiveEnd::Failed(format!("serve: listen on {}: {e}", scfg.listen)))?;
    eprintln!(
        "serving on ws://{}",
        server.local_addr().map_err(|e| e.to_string())?
    );
    Ok(server)
}

#[cfg(feature = "server")]
fn serve_run(args: &[String]) -> Result<(), LiveEnd> {
    use hyperghost::server::ServerConfig;
    let mut scfg = ServerConfig::default();
    #[cfg(unix)]
    let mut native_only = false;
    #[cfg(not(unix))]
    let native_only = false;
    #[cfg(unix)]
    let (mut socket, mut revision) = (None, None);
    #[cfg(target_os = "linux")]
    let mut cpus = None;
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            #[cfg(target_os = "linux")]
            "--native-cpus" => cpus = Some(native_cpus(it.next())?),
            #[cfg(unix)]
            "--native-only" => native_only = true,
            #[cfg(unix)]
            "--native-socket" => {
                socket = Some(
                    it.next()
                        .ok_or_else(|| "missing native socket path".to_owned())?,
                );
            }
            #[cfg(unix)]
            "--native-revision" => {
                revision = Some(
                    it.next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .filter(|n| *n > 0)
                        .ok_or_else(|| "expected positive native revision".to_owned())?,
                );
            }
            "--listen" => scfg.listen.clone_from(
                it.next()
                    .ok_or_else(|| "--listen needs addr:port".to_owned())?,
            ),
            "--max-clients" => {
                scfg.max_clients = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| "--max-clients needs a whole number".to_owned())?;
            }
            "--max-buffer-mb" => {
                scfg.max_buffer = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|&n: &usize| (1..=4096).contains(&n))
                    .ok_or_else(|| "--max-buffer-mb needs a whole number, 1 to 4096".to_owned())?
                    << 20;
            }
            "--help" | "-h" => {
                println!("{}", help_for(Some("serve")));
                return Ok(());
            }
            "--depth" | "--every-ms" | "--json" => {
                return Err(format!("serve: {a} is an option of live, not serve").into());
            }
            _ => rest.push(a.clone()),
        }
    }
    #[cfg(unix)]
    if native_only && (socket.is_none() || revision.is_none()) {
        return Err(
            "serve: --native-only requires --native-socket and --native-revision"
                .to_owned()
                .into(),
        );
    }
    let (cfg, out) = parse_live(&rest).map_err(|e| e.replacen("live:", "serve:", 1))?;
    let idle = cfg.poll_every;
    #[cfg(target_os = "linux")]
    let (monitor, live) = start_workers(cpus, socket.is_some() && revision.is_some(), || {
        Ok((start_monitor(&out)?, open_live(cfg)?))
    })?;
    #[cfg(not(target_os = "linux"))]
    let (monitor, live) = (start_monitor(&out)?, open_live(cfg)?);
    #[cfg(unix)]
    let native = NativeFeed::bind(
        socket.map(String::as_str),
        revision,
        &scfg,
        live.markets().len(),
    )?;
    let server = if native_only {
        None
    } else {
        Some(bind_websocket(&scfg)?)
    };
    serve_loop(
        live,
        server,
        monitor.as_ref(),
        out.secs,
        idle,
        #[cfg(unix)]
        native,
    )
}

#[cfg(feature = "server")]
fn serve_loop(
    mut live: hyperghost::live::Live,
    mut server: Option<hyperghost::server::Server>,
    monitor: Option<&hyperghost::monitor::Monitor>,
    seconds: Option<u64>,
    idle: std::time::Duration,
    #[cfg(unix)] mut native: Option<NativeFeed>,
) -> Result<(), LiveEnd> {
    use std::time::{Duration, Instant};
    let until = seconds.map(|s| Instant::now() + Duration::from_secs(s));
    while until.is_none_or(|u| Instant::now() < u) {
        #[cfg(unix)]
        let (p, native_busy) = if let Some(feed) = &mut native {
            feed.poll(&mut live)?
        } else {
            (
                server.as_ref().expect("WebSocket mode").poll(&mut live)?,
                false,
            )
        };
        #[cfg(not(unix))]
        let (p, native_busy) = (
            server.as_ref().expect("WebSocket mode").poll(&mut live)?,
            false,
        );
        for n in &p.notes {
            eprintln!("{n}");
        }
        let busy = server.as_mut().is_some_and(|s| s.service(&live, &p.notes)) || native_busy;
        if let Some(m) = monitor {
            m.update(&live, |out| {
                if let Some(s) = &server {
                    s.metrics(out);
                }
            });
        }
        if p.blocks == 0 && p.notes.is_empty() && !busy {
            // Wakes at once on a node write; at most `idle` so new clients
            // and requests are still answered.
            live.wait(idle);
        }
    }
    live_summary(live.stats(), false);
    Ok(())
}

/// Asset ids of the coins whose size decimals are built in too.
fn builtin_asset(coin: &str) -> Option<u32> {
    match coin {
        "BTC" => Some(0),
        "ETH" => Some(1),
        "SOL" => Some(5),
        _ => None,
    }
}

/// Options of `priority-fees`.
#[derive(Default)]
struct PrioArgs {
    dir: Option<String>,
    cks: Option<String>,
    market: Option<MarketArg>,
    replica: Vec<String>,
    asset: Option<u32>,
    markets: Option<String>,
    window: hyperghost::source::Window,
    json: bool,
}

/// `Ok(None)` for `--help`.
fn parse_prio(args: &[String]) -> Result<Option<PrioArgs>, String> {
    let mut o = PrioArgs::default();
    let mut it = args.iter().peekable();
    while let Some(a) = it.next() {
        let mut val = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs a value"))
        };
        let num = |v: String| {
            v.parse::<u64>()
                .map_err(|_| format!("{a}: not a number: {v:?}"))
        };
        match a.as_str() {
            "--help" | "-h" => return Ok(None),
            "--json" => o.json = true,
            "--checkpoints" => o.cks = Some(val()?),
            "--market" if o.market.is_some() => {
                return Err("priority-fees accepts one market".into());
            }
            "--market" => o.market = Some(parse_market(&val()?)?),
            "--markets" => o.markets = Some(val()?),
            "--asset" => {
                o.asset = Some(u32::try_from(num(val()?)?).map_err(|e| e.to_string())?);
            }
            "--from" => o.window.from_block = Some(num(val()?)?),
            "--to" => o.window.to_block = Some(num(val()?)?),
            "--replica" => {
                o.replica.push(val()?);
                while let Some(n) = it.next_if(|n| !n.starts_with("--")) {
                    o.replica.push(n.clone());
                }
            }
            s if s.starts_with('-') => return Err(format!("unknown option {s:?}")),
            s if o.dir.is_none() => o.dir = Some(s.to_owned()),
            s => return Err(format!("unexpected argument {s:?}")),
        }
    }
    if o.dir.is_none() || o.market.is_none() {
        return Err("priority-fees needs a node data directory and --market".into());
    }
    if o.replica.is_empty() {
        return Err("priority-fees needs --replica <replica_cmds file>...".into());
    }
    Ok(Some(o))
}

fn priority_fees(args: &[String]) -> ExitCode {
    match parse_prio(args) {
        Ok(None) => {
            println!("{}", help_for(Some("priority-fees")));
            ExitCode::SUCCESS
        }
        Err(m) => usage(&m),
        Ok(Some(o)) => match priority_fees_run(&o) {
            Ok(()) => ExitCode::SUCCESS,
            Err(OwnErr::Usage(m)) => usage(&m),
            Err(OwnErr::Fail(m)) => {
                eprintln!("error: {m}");
                ExitCode::from(2)
            }
        },
    }
}

fn prio_market(o: &PrioArgs, m: &MarketArg) -> Result<hyperghost::Market, OwnErr> {
    let mut market = resolve_markets(std::slice::from_ref(m), o.markets.as_deref())
        .map_err(OwnErr::Usage)?
        .remove(0);
    let saved = o
        .markets
        .as_deref()
        .and_then(|d| hyperghost::Markets::from_info_dir(d).ok())
        .and_then(|ms| ms.get(&m.coin).ok().map(|x| x.asset));
    market.asset = o
        .asset
        .or(saved)
        .or_else(|| builtin_asset(&m.coin))
        .ok_or_else(|| {
            OwnErr::Usage(format!(
                "--market {}: give --asset (as orders name the market) or --markets <dir>",
                m.coin
            ))
        })?;
    Ok(market)
}

fn priority_fees_run(o: &PrioArgs) -> Result<(), OwnErr> {
    use hyperghost::source::Source;

    let fail = |m: String| OwnErr::Fail(m);
    let dir = o.dir.as_deref().unwrap_or_default();
    let arg = o
        .market
        .as_ref()
        .ok_or_else(|| OwnErr::Usage("--market".into()))?;
    let market = prio_market(o, arg)?;
    let coin = market.coin.clone();
    let rates = hyperghost::node::open_many(&o.replica)
        .map_err(|e| e.to_string())
        .and_then(|r| {
            hyperghost::priority::read_replica(r, &[market.asset]).map_err(|e| e.to_string())
        })
        .map_err(|e| fail(format!("reading replica_cmds: {e}")))?;
    let files = recording_dir(dir, o.cks.as_deref())
        .files(o.window)
        .map_err(|e| fail(format!("{dir}: {e}")))?;
    let loaded = files
        .load(&market, o.window)
        .map_err(|e| fail(e.to_string()))?;
    warn_beyond_data(&loaded);
    let window = loaded
        .verify(hyperghost::replay::ReplayConfig::default())
        .map_err(|v| {
            fail(format!(
                "the data did not verify, so nothing is reported: {v}"
            ))
        })?;
    let d = hyperghost::priority::distribution(window.into_replay(), &rates)
        .map_err(|e| fail(e.to_string()))?;
    if o.json {
        let mut v = d.to_json();
        v["coin"] = coin.into();
        v["asset"] = market.asset.into();
        v["replica_blocks"] = rates.blocks.into();
        v["replica_orders"] = rates.orders.len().into();
        v["replica_not_rested"] = rates.not_rested.into();
        v["replica_non_alo_priced"] = rates.non_alo_priced.into();
        v["replica_modifies_unread"] = rates.modifies_unread.into();
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| fail(e.to_string()))?
        );
    } else {
        println!(
            "{coin} (asset {}): {} post-only orders read from {} replica_cmds blocks",
            market.asset,
            rates.orders.len(),
            rates.blocks
        );
        print!("{}", d.to_text());
    }
    Ok(())
}

#[cfg(test)]
mod command_context {
    use super::*;

    #[test]
    fn another_thread_cannot_change_usage_context() {
        let _ = run(vec!["check".into(), "--help".into()]);
        let _ = std::thread::spawn(|| run(vec!["export".into(), "--help".into()]))
            .join()
            .unwrap();
        assert_eq!(current_command().as_deref(), Some("check"));
    }
}
