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
  hl-replay own-orders <dir> --checkpoints <dir> --coin <COIN> <whose orders> [options]
  hl-replay own-orders --diffs <f>... --fills <f>... --checkpoint <f>... --coin <COIN> ...
      Replay your own orders as hypothetical twins, each with the real
      order hidden, and compare the twins' fills with the fills you got,
      at latency k = 1..--max-k blocks. Whose orders (one or more):
        --user <address>      your address (repeatable)
        --users-file <file>   addresses, one per line (keeps them out of
                              shell history)
        --orders <file.json>  a userFills or historicalOrders API export
      Options:
        --sent <file.csv>     your send times: oid,sent_ns[,cancel_sent_ns];
                              makes k a fitted latency, not a delay
        --sz-decimals <n>     the coin's szDecimals (known: BTC, ETH, SOL)
        --markets <dir>       saved meta/perpDexs info, for any coin
        --from <block> --to <block>   blocks to replay (inside one
                              checkpoint-bounded window)
        --max-k <n>           largest k (default 6)
        --json                JSON report; --per-order adds one row per
                              order (oids, prices: keep it private)
      Exit 0 on a report, 2 on a usage, I/O or verification error.
  hl-replay --version
  hl-replay --help

Docs: https://github.com/justinalick/hl-replay/blob/main/docs/check.md
      https://github.com/justinalick/hl-replay/blob/main/docs/own-orders.md";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check(&args[1..]),
        Some("own-orders") => own_orders(&args[1..]),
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
            "--coin" => o.coin = Some(val(a)?),
            "--user" => o.users.push(val(a)?),
            "--users-file" => o.users_file = Some(val(a)?),
            "--orders" => o.orders = Some(val(a)?),
            "--sent" => o.sent = Some(val(a)?),
            "--markets" => o.markets = Some(val(a)?),
            "--sz-decimals" => {
                let v = val(a)?;
                o.sz_decimals = Some(
                    u32::try_from(num(a, v)?)
                        .ok()
                        .filter(|&d| d <= 6)
                        .ok_or("--sz-decimals is 0 to 6")?,
                );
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
    Ok(o)
}

/// An `own-orders` error: a usage error prints the usage too.
enum OwnErr {
    Usage(String),
    Fail(String),
}

fn own_orders(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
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

fn own_market(o: &OwnArgs, coin: &str) -> Result<hl_replay::Market, OwnErr> {
    if let Some(dir) = &o.markets {
        return hl_replay::Markets::from_info_dir(dir)
            .and_then(|m| m.get(coin).cloned())
            .map_err(|e| OwnErr::Fail(format!("{dir}: {e}")));
    }
    o.sz_decimals
        .or_else(|| hl_replay::Scale::for_coin(coin).map(|s| s.sz_decimals))
        .map(|d| hl_replay::Market::perp(coin, d))
        .ok_or_else(|| {
            OwnErr::Usage(format!(
                "give --sz-decimals or --markets for {coin:?}: its size decimals are not built in"
            ))
        })
}

fn own_files(
    o: &OwnArgs,
    w: hl_replay::source::Window,
) -> Result<hl_replay::source::NodeFiles, OwnErr> {
    use hl_replay::source::{NodeDir, NodeFiles};
    match (&o.dir, o.diffs.is_empty()) {
        (Some(dir), true) => {
            let cks = o.checkpoints_dir.as_ref().ok_or_else(|| {
                OwnErr::Usage("a node data directory needs --checkpoints <dir>".into())
            })?;
            NodeDir::new(dir, cks)
                .files(w)
                .map_err(|e| OwnErr::Fail(format!("{dir}: {e}")))
        }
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
    files: &hl_replay::source::NodeFiles,
    coin: &str,
) -> Result<rustc_hash::FxHashSet<u64>, OwnErr> {
    use hl_replay::own;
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
        let r = hl_replay::node::open_many(&files.diffs)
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
        return Err(OwnErr::Fail(format!(
            "no {coin} orders found for the given addresses or export"
        )));
    }
    Ok(oids)
}

fn own_orders_run(args: &[String]) -> Result<(), OwnErr> {
    use hl_replay::own;
    use hl_replay::source::{Loaded, Source, Window};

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
    let loaded = files.load(&market, w).map_err(|e| fail(&e))?;
    let paid = match &loaded {
        Loaded::Node { data, .. } => Some(data.paid_taker_blocks.clone()),
        Loaded::Oxford { .. } => None,
    };
    let window = loaded
        .verify(hl_replay::replay::ReplayConfig::default())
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
