//! Make a fill test from a verified recording, answer one, score answers.
use std::fs;
use std::io::Write as _;
use std::path::Path;

use hyperghost::fill_test::{self, Options};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Market, Source, Window};

const FILES: [&str; 3] = ["market.jsonl", "orders.jsonl", "answers.json"];

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("{flag} needs a whole number"))
}

fn make(args: &[String]) -> Result<(), String> {
    let [dir, coin, decimals, out, flags @ ..] = args else {
        return Err("expected fill-test make DIR COIN SZ_DECIMALS OUT".into());
    };
    let decimals = decimals
        .parse::<u32>()
        .ok()
        .filter(|&d| d <= 6)
        .ok_or("szDecimals must be 0 through 6")?;
    let mut opts = Options::default();
    for pair in flags.chunks(2) {
        match pair {
            [flag, n] if flag == "--per-group" => opts.per_group = number(flag, n)?,
            [flag, n] if flag == "--seed" => opts.seed = number(flag, n)?,
            _ => return Err("expected [--per-group N] [--seed N]".into()),
        }
    }
    let out = Path::new(out);
    if let Some(f) = FILES.iter().find(|f| out.join(f).exists()) {
        return Err(format!("{} already exists", out.join(f).display()));
    }
    let market = Market::perp(coin, decimals);
    let window = Window::default();
    let files = super::node_dir(dir)
        .files(window)
        .map_err(|e| e.to_string())?;
    opts.unknown_is_cancel = files.statuses.is_empty();
    let loaded = files.load(&market, window).map_err(|e| e.to_string())?;
    crate::cli::warn_beyond_data(&loaded);
    let verified = loaded
        .verify(ReplayConfig::default())
        .map_err(|e| format!("the recording failed its check: {e}"))?;
    let test = fill_test::make(verified, market.scale, opts).map_err(|e| e.to_string())?;
    fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    for (name, text) in FILES.iter().zip([test.market, test.orders, test.answers]) {
        let path = out.join(name);
        fs::File::create_new(&path)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    // A failed listing must not interrupt generation halfway through.
    for name in FILES {
        reportln!("{}", out.join(name).display());
    }
    Ok(())
}

pub(super) fn run(args: &[String]) -> Result<bool, String> {
    match args {
        [op, rest @ ..] if op == "make" => make(rest)?,
        [op, dir, rest @ ..] if op == "run" => {
            let first = match rest {
                [] => false,
                [flag] if flag == "--first-in-block" => true,
                _ => return Err("expected fill-test run TEST_DIR [--first-in-block]".into()),
            };
            let dir = Path::new(dir);
            let (market, orders) = (read(&dir.join(FILES[0]))?, read(&dir.join(FILES[1]))?);
            report!(
                "{}",
                fill_test::simulate(&market, &orders, first).map_err(|e| e.to_string())?
            );
        }
        [op, dir, fills] if op == "score" => {
            let dir = Path::new(dir);
            let (orders, answers) = (read(&dir.join(FILES[1]))?, read(&dir.join(FILES[2]))?);
            let score = fill_test::score(&answers, &orders, &read(Path::new(fills))?)
                .map_err(|e| format!("{fills}: {e}"))?;
            reportln!("{:#}", score.to_json());
        }
        _ => return Err("choose fill-test make, run or score".into()),
    }
    Ok(true)
}
