//! `hyperghost manifest`: write, compare and show per-block manifests.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use hyperghost::manifest::{self, Inputs};
use hyperghost::source::{NodeDir, Window, height_in_name};

use super::{MarketArg, current_command, help_for, parse_market, resolve_markets, usage};

enum Fail {
    Usage(String),
    Run(String),
}

#[derive(Default)]
struct Args {
    plain: Vec<String>,
    checkpoints: Option<String>,
    checkpoint: Vec<String>,
    diffs: Vec<PathBuf>,
    fills: Vec<PathBuf>,
    statuses: Vec<PathBuf>,
    market: Option<MarketArg>,
    markets: Option<String>,
    from: Option<u64>,
    to: Option<u64>,
    out: Option<PathBuf>,
    whole_book: bool,
}

fn block(name: &str, v: &str) -> Result<u64, String> {
    v.parse()
        .map_err(|_| format!("{name} needs a whole number, not {v:?}"))
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut o = Args::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--checkpoints" => o.checkpoints = Some(val()?.clone()),
            "--checkpoint" => o.checkpoint.push(val()?.clone()),
            "--diffs" => o.diffs.push(val()?.into()),
            "--fills" => o.fills.push(val()?.into()),
            "--statuses" => o.statuses.push(val()?.into()),
            "--market" if o.market.is_some() => {
                return Err("a manifest covers one market: give --market once".into());
            }
            "--market" => o.market = Some(parse_market(val()?)?),
            "--markets" => o.markets = Some(val()?.clone()),
            "--from" => o.from = Some(block(a, val()?)?),
            "--to" => o.to = Some(block(a, val()?)?),
            "--out" => o.out = Some(val()?.into()),
            "--whole-book" => o.whole_book = true,
            s if s.starts_with('-') => return Err(format!("unknown option {s:?}")),
            s => o.plain.push(s.to_owned()),
        }
    }
    Ok(o)
}

pub(super) fn run(args: &[String]) -> ExitCode {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help_for(current_command().as_deref()));
        return ExitCode::SUCCESS;
    }
    match dispatch(args) {
        Ok(code) => code,
        Err(Fail::Usage(m)) => usage(&m),
        Err(Fail::Run(m)) => {
            eprintln!("error: {m}");
            ExitCode::from(2)
        }
    }
}

fn dispatch(args: &[String]) -> Result<ExitCode, Fail> {
    let wrong = |m: &str| Fail::Usage(m.to_owned());
    let Some((what, rest)) = args.split_first() else {
        return Err(wrong("manifest needs write, compare or show"));
    };
    let failed = |e: manifest::ManifestError| Fail::Run(e.to_string());
    match what.as_str() {
        "compare" => {
            let [a, b] = rest else {
                return Err(wrong("manifest compare needs two files"));
            };
            let c = manifest::compare(Path::new(a), Path::new(b)).map_err(failed)?;
            print!("{}", c.text);
            Ok(ExitCode::from(u8::from(c.differs)))
        }
        "write" => {
            let o = parse(rest).map_err(Fail::Usage)?;
            let out = o
                .out
                .clone()
                .ok_or_else(|| wrong("manifest write needs --out"))?;
            if let Some(why) = manifest::refused_name(&out) {
                return Err(Fail::Usage(why));
            }
            if o.whole_book {
                return Err(wrong("--whole-book is an option of manifest show"));
            }
            let inp = inputs(&o, &o.plain, None)?;
            let s = manifest::write(&inp, &out).map_err(failed)?;
            report(&out, &inp, &s);
            Ok(ExitCode::SUCCESS)
        }
        "show" => {
            let o = parse(rest).map_err(Fail::Usage)?;
            let Some((b, plain)) = o.plain.split_first() else {
                return Err(wrong("manifest show needs a block"));
            };
            let b = block("manifest show", b).map_err(Fail::Usage)?;
            if o.out.is_some() || o.from.is_some() || o.to.is_some() {
                return Err(wrong("manifest show takes no --out, --from or --to"));
            }
            let inp = inputs(&o, plain, Some(b))?;
            print!("{}", manifest::show(&inp, b, o.whole_book).map_err(failed)?);
            Ok(ExitCode::SUCCESS)
        }
        other => Err(Fail::Usage(format!(
            "manifest has write, compare and show, not {other:?}"
        ))),
    }
}

fn report(out: &Path, inp: &Inputs, s: &manifest::Summary) {
    println!(
        "{}: {} blocks ({} to {}), book known after {}, matched {} later checkpoints. \
         Not anonymous: don't share it if the data is private.",
        out.display(),
        s.to - s.from + 1,
        s.from,
        s.to,
        s.book_known,
        s.checked.len()
    );
    if s.events == 0 {
        eprintln!(
            "warning: no event for {} in any file: is the name right?",
            inp.coin
        );
    }
    match s.book_from {
        None => eprintln!("warning: the book is never known: that takes a checkpoint and diffs"),
        Some(b) if b > s.from => {
            // With the checkpoint before the first block, only missing diffs
            // leave the book unknown there.
            let before = s.from.checked_sub(1);
            let needs = if before.is_some_and(|h| inp.checkpoints.contains_key(&h)) {
                format!("the diffs of block {}", s.from)
            } else {
                "a checkpoint of the block before the first".to_owned()
            };
            eprintln!("warning: the book is unknown before block {b}; it needs {needs}");
        }
        Some(_) => {}
    }
}

/// The files to read: named one by one, or found in a node directory.
/// `show` is the one block wanted, if there is one.
fn inputs(o: &Args, plain: &[String], show: Option<u64>) -> Result<Inputs, Fail> {
    let market = o
        .market
        .clone()
        .ok_or_else(|| Fail::Usage("manifest needs --market".into()))?;
    let market = resolve_markets(&[market], o.markets.as_deref())
        .map_err(Fail::Usage)?
        .remove(0);
    let mut inp = Inputs {
        coin: market.coin,
        scale: market.scale,
        diffs: o.diffs.clone(),
        fills: o.fills.clone(),
        statuses: o.statuses.clone(),
        checkpoints: std::collections::BTreeMap::new(),
        from: o.from,
        to: show.or(o.to),
    };
    for c in &o.checkpoint {
        let (height, path) = match c.split_once('=') {
            Some((h, p)) if h.parse::<u64>().is_ok() => (h.parse().ok(), Path::new(p)),
            _ => (height_in_name(Path::new(c)), Path::new(c)),
        };
        let height = height.ok_or_else(|| {
            Fail::Usage(format!(
                "--checkpoint {c}: no block height in the name, give HEIGHT={c}"
            ))
        })?;
        if inp.checkpoints.insert(height, path.to_owned()).is_some() {
            return Err(Fail::Usage(format!("two checkpoints for block {height}")));
        }
    }
    let by_file = [&o.diffs, &o.fills, &o.statuses]
        .iter()
        .any(|v| !v.is_empty());
    match (plain, by_file) {
        ([], true) if o.checkpoints.is_some() => {
            return Err(Fail::Usage(
                "--checkpoints goes with a node data directory: with --diffs, --fills and \
                 --statuses files, name each checkpoint with --checkpoint"
                    .into(),
            ));
        }
        ([], true) => {}
        ([dir], false) if o.checkpoint.is_empty() => from_dir(o, dir, show, &mut inp)?,
        _ => {
            return Err(Fail::Usage(
                "give a node data directory, or --diffs, --fills and --statuses files \
                 with --checkpoint"
                    .into(),
            ));
        }
    }
    Ok(inp)
}

fn from_dir(o: &Args, dir: &str, show: Option<u64>, inp: &mut Inputs) -> Result<(), Fail> {
    let found = NodeDir::new(dir, o.checkpoints.as_deref().unwrap_or(dir))
        .files(Window {
            from_block: show.or(inp.from),
            to_block: inp.to,
        })
        .map_err(|e| Fail::Run(format!("{dir}: {e}")))?;
    for path in found.checkpoints {
        // JSON Lines beside the checkpoints is a manifest saved there, whose
        // name may hold its range: not a checkpoint.
        let name = path.to_string_lossy();
        if name.ends_with(".jsonl") || name.ends_with(".jsonl.gz") {
            continue;
        }
        let Some(height) = height_in_name(&path) else {
            continue;
        };
        if let Some(old) = inp.checkpoints.insert(height, path.clone()) {
            return Err(Fail::Run(format!(
                "two checkpoints for block {height}: {} and {}",
                old.display(),
                path.display()
            )));
        }
    }
    if inp.to.is_none() {
        // Hours after the last checkpoint are not all read, so the
        // files' own end would be an accident.
        let (first, last) = (inp.checkpoints.keys().next(), inp.checkpoints.keys().last());
        let from = inp.from.or(first.and_then(|h| h.checked_add(1)));
        match last {
            Some(&l) if from.is_none_or(|f| f <= l) => inp.to = Some(l),
            _ => {
                return Err(Fail::Usage(format!(
                    "{dir}: no checkpoint after the first block to stop at, give --to"
                )));
            }
        }
    }
    (inp.diffs, inp.fills, inp.statuses) = (found.diffs, found.fills, found.statuses);
    Ok(())
}
