//! Score the bundled order outcome models on a node recording
//! (`docs/order-outcomes.md`).
use hyperghost::node::verified_replay;
use hyperghost::predict::{self, First, LOOKBACKS_NS, Models};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Loaded, Market, NodeDir, Source, Window};
use serde_json::{Value, json};

/// Chances and outcomes of one model at one horizon.
#[derive(Default)]
struct Score {
    n: usize,
    predicted: f64,
    observed: usize,
    loss: f64,
}

impl Score {
    fn add(&mut self, p: f64, happened: bool) {
        self.n += 1;
        self.predicted += p;
        self.observed += usize::from(happened);
        let p = p.clamp(1e-6, 1.0 - 1e-6);
        self.loss -= if happened { p.ln() } else { (1.0 - p).ln() };
    }

    /// `constant_log_loss` is that of one rate for every row, picked with
    /// hindsight from this window. A model has to be useful to beat it.
    #[allow(clippy::cast_precision_loss)]
    fn report(&self) -> Value {
        if self.n == 0 {
            return Value::Null;
        }
        let n = self.n as f64;
        let rate = self.observed as f64 / n;
        let part = |p: f64| if p > 0.0 { -p * p.ln() } else { 0.0 };
        json!({
            "orders": self.n,
            "observed": self.observed,
            "observed_rate": rate,
            "predicted_rate": self.predicted / n,
            "log_loss": self.loss / n,
            "constant_log_loss": part(rate) + part(1.0 - rate),
        })
    }
}

pub(super) fn run(args: &[String]) -> Result<bool, String> {
    let (args, detail) = match args {
        [a @ .., flag] if flag == "--rows" => (a, true),
        a => (a, false),
    };
    let [dir, coin, decimals] = args else {
        return Err("expected odds DIR COIN SZ_DECIMALS [--rows]".into());
    };
    let decimals = decimals
        .parse::<u32>()
        .ok()
        .filter(|&d| d <= 6)
        .ok_or("szDecimals must be 0 through 6")?;
    let models = Models::july_2026(coin)
        .ok_or_else(|| format!("no released model for {coin} (docs/order-outcomes.md)"))?;
    let nested = std::path::Path::new(dir).join("checkpoints");
    let checkpoint_dir = if nested.is_dir() { nested } else { dir.into() };
    let market = Market::perp(coin, decimals);
    let loaded = NodeDir::new(dir, checkpoint_dir)
        .load(&market, Window::default())
        .map_err(|e| e.to_string())?;
    crate::cli::warn_beyond_data(&loaded);
    let Loaded::Node { data, checkpoints } = loaded else {
        return Err("expected node recording".into());
    };
    let (verified, info) = verified_replay(&data, &checkpoints, ReplayConfig::default())
        .map_err(|_| "node recording failed checkpoint verification")?;
    let replay = verified.into_replay();
    let rows = predict::rows(replay.book(), replay.events(), market.scale, 1)
        .map_err(|e| e.to_string())?;

    let horizons = LOOKBACKS_NS.map(|h| (h, u32::try_from(h / 1_000_000_000).unwrap_or(0)));
    let mut report = json!({
        "coin": coin,
        "verified_to": info.verified_to,
        "orders": rows.placed.len(),
        "fills": rows.hits.len(),
        "fills_of_orders_added_in_that_block": rows.filled_in_block,
        "bad_fill": {}, "filled_first": {}, "removed_first": {},
    });
    let (mut placed, mut hits) = (Vec::new(), Vec::new());
    for (i, (ns, s)) in horizons.into_iter().enumerate() {
        let key = format!("{s}s");
        let mut bad = Score::default();
        for (row, h) in rows.hits.iter().enumerate() {
            if let Some(p) = models.bad_fill(&h.x, h.age_ns, s) {
                bad.add(p, h.markout_bps[i] < 0.0);
                hits.push(json!({"fill": row, "ts_ns": h.ts_ns, "horizon_s": s, "bad": p, "markout_bps": h.markout_bps[i]}));
            }
        }
        let (mut fill, mut removed) = (Score::default(), Score::default());
        for (row, o) in rows.placed.iter().enumerate() {
            if let Some(p) = models.first(&o.x, o.gtc, s) {
                let filled = matches!(o.first, First::Fill(t) if t <= ns);
                let gone = matches!(o.first, First::Cancel(t) | First::Other(t) if t <= ns);
                fill.add(p.fill, filled);
                removed.add(p.removed, gone);
                placed.push(json!({"order": row, "ts_ns": o.ts_ns, "horizon_s": s, "fill": p.fill, "removed": p.removed, "filled_first": filled, "removed_first": gone}));
            }
        }
        report["bad_fill"][&key] = bad.report();
        report["filled_first"][&key] = fill.report();
        report["removed_first"][&key] = removed.report();
    }
    if detail {
        report["rows"] = json!({"orders": placed, "fills": hits});
    }
    println!("{report}");
    Ok(true)
}
