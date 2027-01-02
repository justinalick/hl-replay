//! Score the bundled order outcome models on a node recording
//! (`docs/order-outcomes.md`).
use hyperghost::Event;
use hyperghost::node::verified_replay;
use hyperghost::predict::{self, First, LONGEST_NS, LOOKBACKS_NS, Models};
use hyperghost::replay::ReplayConfig;
use hyperghost::source::{Loaded, Market, Source, Window};
use serde_json::{Value, json};

/// The chance that a bad fill scores above one that was not, ties counted
/// half: 0.5 is no better than guessing. `None` without both kinds.
#[allow(clippy::cast_precision_loss)]
fn ranking(scored: &mut [(f64, bool)]) -> Option<f64> {
    scored.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut good, mut bad, mut wins) = (0.0, 0.0, 0.0);
    for tied in scored.chunk_by(|a, b| a.0.total_cmp(&b.0).is_eq()) {
        let b = tied.iter().filter(|s| s.1).count() as f64;
        let g = tied.len() as f64 - b;
        wins += b * (good + g / 2.0);
        good += g;
        bad += b;
    }
    (good > 0.0 && bad > 0.0).then_some(wins / (good * bad))
}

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

/// [`predict::rows`] scores an order only with a minute of trades before it
/// and a minute after. A shorter recording has no such order, and a report
/// of zero orders and no scores would not say why.
fn long_enough(events: &[Event]) -> Result<(), String> {
    let span = match (events.first(), events.last()) {
        (Some(first), Some(last)) => last.ts_ns.saturating_sub(first.ts_ns),
        _ => 0,
    };
    if span >= 2 * LONGEST_NS {
        return Ok(());
    }
    Err(format!(
        "the checked part of the recording covers {} s. An order is scored only with a minute of trades before it and a minute after, so odds needs more than two minutes",
        span / 1_000_000_000
    ))
}

#[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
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
    let market = Market::perp(coin, decimals);
    let loaded = super::node_dir(dir)
        .load(&market, Window::default())
        .map_err(|e| e.to_string())?;
    crate::cli::warn_beyond_data(&loaded);
    let Loaded::Node { data, checkpoints } = loaded else {
        return Err("expected node recording".into());
    };
    let (verified, info) = verified_replay(&data, &checkpoints, ReplayConfig::default())
        .map_err(|e| format!("node recording failed checkpoint verification: {e}"))?;
    let replay = verified.into_replay();
    long_enough(replay.events())?;
    let rows = predict::rows(replay.book(), replay.events(), market.scale, 1)
        .map_err(|e| e.to_string())?;

    let horizons = LOOKBACKS_NS.map(|h| (h, u32::try_from(h / 1_000_000_000).unwrap_or(0)));
    let mut report = json!({
        "note": "bad_fill_score ranks fills and is not a probability; ranking is the chance that a bad fill scores above a good one, 0.5 is guessing",
        "coin": coin,
        "sz_decimals": data.scale.sz_decimals,
        "seed_height": checkpoints[0].height,
        "verified_to": info.verified_to,
        "checkpoints_checked": info.checkpoints_checked,
        "checkpoints_beyond_data": info.checkpoints_beyond_data,
        "orders": rows.placed.len(),
        "order_types_guessed": info.adds_tif_guessed,
        "fills": rows.hits.len(),
        "fills_of_orders_added_in_that_block": rows.filled_in_block,
        "bad_fill_score": {}, "filled_first": {}, "removed_first": {},
    });
    let (mut placed, mut hits) = (Vec::new(), Vec::new());
    for (i, (ns, s)) in horizons.into_iter().enumerate() {
        let key = format!("{s}s");
        let mut bad = Score::default();
        let mut scored = Vec::new();
        for (row, h) in rows.hits.iter().enumerate() {
            if let Some(p) = models.bad_fill_score(&h.x, h.age_ns, s) {
                bad.add(p, h.markout_bps[i] < 0.0);
                scored.push((p, h.markout_bps[i] < 0.0));
                if detail {
                    hits.push(json!({"fill": row, "ts_ns": h.ts_ns, "horizon_s": s, "bad_fill_score": p, "markout_bps": h.markout_bps[i]}));
                }
            }
        }
        let (mut fill, mut removed) = (Score::default(), Score::default());
        for (row, o) in rows.placed.iter().enumerate() {
            if let Some(p) = models.first(&o.x, o.gtc, s) {
                let filled = matches!(o.first, First::Fill(t) if t <= ns);
                let gone = matches!(o.first, First::Cancel(t) | First::Other(t) if t <= ns);
                fill.add(p.fill, filled);
                removed.add(p.removed, gone);
                if detail {
                    placed.push(json!({"order": row, "ts_ns": o.ts_ns, "horizon_s": s, "fill": p.fill, "removed": p.removed, "filled_first": filled, "removed_first": gone}));
                }
            }
        }
        // The score's level is off outside July 2026, so nothing here calls it
        // a predicted rate.
        report["bad_fill_score"][&key] = if bad.n == 0 {
            Value::Null
        } else {
            json!({
                "fills": bad.n,
                "bad": bad.observed,
                "bad_rate": bad.observed as f64 / bad.n as f64,
                "mean_score": bad.predicted / bad.n as f64,
                "ranking": ranking(&mut scored),
            })
        };
        report["filled_first"][&key] = fill.report();
        report["removed_first"][&key] = removed.report();
    }
    if detail {
        report["rows"] = json!({"orders": placed, "fills": hits});
    }
    reportln!("{report}");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperghost::{Class, EventKind, Px, Side, Sz};

    fn add_at(secs: u64) -> Event {
        Event {
            ts_ns: secs * 1_000_000_000,
            block: None,
            seq: 0,
            oid: secs,
            side: Side::Bid,
            px: Px(100),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            class: Class::Maker,
        }
    }

    /// The first 1,500 blocks of the SOL fixture cover 108 s. `odds` printed
    /// `"orders":0` with every score null and exit code 0.
    #[test]
    fn a_recording_too_short_to_score_an_order_is_refused() {
        let says = long_enough(&[add_at(0), add_at(50), add_at(108)]).unwrap_err();
        assert!(says.contains("covers 108 s") && says.contains("two minutes"));
        assert!(long_enough(&[]).unwrap_err().contains("covers 0 s"));
        assert!(long_enough(&[add_at(7)]).is_err());
        // Two minutes leave one instant with a minute on both sides.
        assert_eq!(long_enough(&[add_at(10), add_at(130)]), Ok(()));
        assert!(long_enough(&[add_at(10), add_at(129)]).is_err());
    }
}
