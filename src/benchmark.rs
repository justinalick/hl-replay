//! Portable aggregate benchmark and read-only Oxford extract inventory.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::File, io, path::Path};

/// Static browser report. All data are embedded.
pub const HTML: &str = include_str!("public_data/index.html");
/// Historical per-hour measures, not a fresh replay.
pub const HOURS: &str = include_str!("public_data/hourly.csv");
/// Pinned gzip hashes for the canonical 120-hour sample.
pub const INPUTS: &str = include_str!("public_data/inputs.csv");

/// Inventory a flat directory without trusting any paths from the supplied data.
///
/// # Errors
/// I/O errors other than absence and invalid catalog rows fail the operation.
pub fn verify(root: &Path) -> Result<Value, String> {
    if !root.is_dir() {
        return Err("expected an extract directory".into());
    }
    let mut totals = BTreeMap::<String, u32>::new();
    let mut missing = vec![];
    let mut wrong = vec![];
    for record in csv::Reader::from_reader(INPUTS.as_bytes())
        .deserialize::<(String, String, String, String)>()
    {
        let (label, _, name, expected) = record.map_err(|_| "invalid bundled inventory")?;
        match File::open(root.join(&name)) {
            Ok(mut file) => {
                let mut h = Sha256::new();
                io::copy(&mut file, &mut h).map_err(|_| "cannot read extract")?;
                if format!("{:x}", h.finalize()) == expected {
                    *totals.entry(label).or_default() += 1;
                } else {
                    wrong.push(name);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => missing.push(name),
            Err(_) => return Err("cannot open extract".into()),
        }
    }
    let complete: Vec<_> = totals
        .into_iter()
        .filter_map(|(k, n)| (n == 3).then_some(k))
        .collect();
    Ok(
        json!({"schema":1,"complete":complete,"missing":missing,"mismatches":wrong,"expected_hours":120}),
    )
}

const DRAWS: usize = 10_000;
const SEED: u64 = 42;

#[derive(serde::Deserialize)]
struct Hour {
    coin: String,
    date: u32,
    actual: f64,
    predicted: f64,
}

#[derive(Default, Clone, Copy)]
struct Totals {
    hours: usize,
    actual: f64,
    predicted: f64,
}

impl Totals {
    fn add(&mut self, other: Self) {
        self.hours += other.hours;
        self.actual += other.actual;
        self.predicted += other.predicted;
    }

    fn ratio(self) -> Result<f64, String> {
        let ratio = self.predicted / self.actual;
        if self.actual > 0.0 && self.actual.is_finite() && ratio.is_finite() {
            Ok(ratio)
        } else {
            Err("undefined predicted/actual fill ratio".into())
        }
    }
}

type Days = BTreeMap<u32, Totals>;

fn interval(days: &Days) -> Result<Value, String> {
    if days.len() < 2 {
        return Err("need at least two benchmark dates".into());
    }
    let mut total = Totals::default();
    for day in days.values() {
        // A day can be drawn every time. Never silently discard undefined draws.
        day.ratio()?;
        total.add(*day);
    }
    let dates: Vec<_> = days.values().collect();
    // SplitMix64, with the same stream for each series in sorted date order.
    let mut state = SEED;
    let mut ratios = Vec::with_capacity(DRAWS);
    for _ in 0..DRAWS {
        let mut sample = Totals::default();
        for _ in 0..dates.len() {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            let index = (z ^ (z >> 31)) % dates.len() as u64;
            sample.add(*dates[usize::try_from(index).expect("index within dates")]);
        }
        ratios.push(sample.ratio()?);
    }
    // Only two ranks are reported. After selecting the upper endpoint
    // its entire lower partition is available for the second selection.
    let rank = |p: usize| (p * DRAWS).div_ceil(1000) - 1;
    let (lower, hi, _) = ratios.select_nth_unstable_by(rank(975), f64::total_cmp);
    let (_, lo, _) = lower.select_nth_unstable_by(rank(25), f64::total_cmp);
    Ok(json!({
        "hours": total.hours, "days": dates.len(),
        "actual_usd": total.actual, "predicted_usd": total.predicted,
        "ratio": total.ratio()?, "interval_95": [*lo, *hi]
    }))
}

/// Estimate day-clustered sampling uncertainty for the bundled fill notionals.
///
/// Each draw resamples entire dates with replacement. All markets and hours
/// on the same date stay paired, including their realized and simulated USD.
///
/// # Errors
/// Returns an error for malformed rows, insufficient dates or undefined ratios.
pub fn uncertainty() -> Result<Value, String> {
    summarize(HOURS)
}

fn summarize(csv: &str) -> Result<Value, String> {
    let mut overall = Days::new();
    let mut markets = BTreeMap::<String, Days>::new();
    for row in csv::Reader::from_reader(csv.as_bytes()).deserialize::<Hour>() {
        let h = row.map_err(|_| "invalid benchmark row")?;
        if [h.actual, h.predicted]
            .iter()
            .any(|v| !v.is_finite() || *v < 0.0)
        {
            return Err("invalid fill notional".into());
        }
        let pair = Totals {
            hours: 1,
            actual: h.actual,
            predicted: h.predicted,
        };
        overall.entry(h.date).or_default().add(pair);
        markets
            .entry(h.coin)
            .or_default()
            .entry(h.date)
            .or_default()
            .add(pair);
    }
    let mut by_coin = BTreeMap::new();
    for (coin, days) in markets {
        if !days.keys().eq(overall.keys()) {
            return Err(format!("incomplete benchmark dates for {coin}"));
        }
        by_coin.insert(coin, interval(&days)?);
    }
    Ok(json!({
        "schema": 1,
        "metric": "sum(predicted_usd) / sum(actual_usd)",
        "method": "paired date cluster bootstrap with replacement, nearest-rank percentiles",
        "draws": DRAWS, "seed": SEED, "generator": "SplitMix64",
        "dates": overall.keys().collect::<Vec<_>>(),
        "overall": interval(&overall)?, "by_coin": by_coin,
        "limitations": "Few dates. Exploratory historical variation only, not matched recall or a forecast. Dates are treated as independent."
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_hours_and_markets_together_within_each_date() {
        // Daily totals are 2/10 and 8/10. Independently sampling coins
        // would also allow different ratios. Averaging the five hourly ratios gives 0.55.
        let report =
            summarize("coin,date,actual,predicted\nA,1,2,0\nA,1,6,0\nB,1,2,2\nA,2,2,2\nB,2,8,6")
                .unwrap();
        assert_eq!(report["overall"]["ratio"], 0.5);
        assert_eq!(report["overall"]["interval_95"], json!([0.2, 0.8]));
        assert_eq!(report["by_coin"]["A"]["ratio"], 0.2);
        assert_eq!(report["by_coin"]["A"]["interval_95"], json!([0.0, 1.0]));
    }

    #[test]
    fn refuses_invalid_or_undefined_draws() {
        for data in [
            "A,1,0,5\nA,2,1,2",
            "A,1,1,2",
            "A,1,NaN,2\nA,2,1,2",
            "A,1,1,1\nB,2,1,1",
        ] {
            assert!(summarize(&format!("coin,date,actual,predicted\n{data}")).is_err());
        }
    }
}
