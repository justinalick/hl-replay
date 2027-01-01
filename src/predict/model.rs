//! Fitted logistic models over [`super::Features`], read from JSON written by
//! `scripts/order_outcomes.py export`.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::Deserialize;

use super::{FEATURES, Features};

/// Longest age the bad-fill models tell apart, seconds.
const MAX_AGE_S: f32 = 60.0;
/// Standardized columns are cut off here.
const CLIP: f32 = 5.0;
/// Inputs that are 0 or 1 and get one column.
const FLAGS: [&str; 3] = ["front", "at_best", "gtc"];
/// Amounts that are often exactly zero, so zero gets its own column.
const ZERO: [&str; 5] = [
    "behind",
    "own_traded_1s",
    "own_traded_10s",
    "other_traded_1s",
    "other_traded_10s",
];
/// Inputs multiplied by each of "at best", "front" and "nothing behind".
const MIXED: [&str; 11] = [
    "behind",
    "ahead",
    "size",
    "imbalance_1",
    "imbalance_5",
    "spread",
    "own_traded_1s",
    "own_traded_10s",
    "toward_1s",
    "volatility_10s",
    "other_traded_1s",
];
const PAIRS: [(&str, &str); 4] = [
    ("spread", "behind"),
    ("behind", "own_traded_10s"),
    ("ahead", "own_traded_10s"),
    ("better", "volatility_10s"),
];

/// Coefficients of one coin's models of one question.
#[derive(Clone, Debug, Deserialize)]
struct Fit {
    /// Hinge points of each input that has any.
    knots: BTreeMap<String, Vec<f32>>,
    mean: Vec<f32>,
    /// One over the standard deviation; 0 for a constant column.
    scale: Vec<f32>,
    /// By horizon in seconds: for each outcome after the first, its
    /// intercept and slopes.
    beta: BTreeMap<u32, Vec<Vec<f64>>>,
}

impl Fit {
    /// The columns of `design` in `scripts/order_outcomes.py`. `last` names
    /// the input after the features.
    fn columns(&self, x: &Features, last: (&str, f32)) -> Vec<f32> {
        // The interaction terms always use the same feature positions.
        fn index(name: &str) -> usize {
            FEATURES
                .iter()
                .position(|f| *f == name)
                .expect("known feature")
        }
        static MIX: LazyLock<[usize; MIXED.len()]> = LazyLock::new(|| MIXED.map(index));
        static PRODUCTS: LazyLock<[(usize, usize); PAIRS.len()]> =
            LazyLock::new(|| PAIRS.map(|(a, b)| (index(a), index(b))));
        static FLAGS_AT: LazyLock<[usize; 3]> =
            LazyLock::new(|| ["behind", "at_best", "front"].map(index));
        let mut out = Vec::with_capacity(self.mean.len());
        for (name, &v) in FEATURES.into_iter().zip(x).chain([(last.0, &last.1)]) {
            if FLAGS.contains(&name) {
                out.push(v);
                continue;
            }
            if ZERO.contains(&name) {
                out.push(f32::from(u8::from(v <= 0.0)));
            }
            out.push(v);
            for k in self.knots.get(name).into_iter().flatten() {
                out.push((v - k).max(0.0));
            }
        }
        let [behind, best, front] = FLAGS_AT.map(|i| x[i]);
        let alone = f32::from(u8::from(behind <= 0.0));
        for flag in [best, front, alone] {
            out.extend(MIX.iter().map(|&i| flag * x[i]));
        }
        // `alone` is 0 or 1 and goes first: a product too large for an f32
        // times 0 would not be a number.
        out.extend([
            best * alone,
            front * alone,
            best * front,
            alone * best * front,
        ]);
        out.extend(PRODUCTS.iter().map(|&(a, b)| x[a] * x[b]));
        out
    }

    fn odds(&self, x: &Features, last: (&str, f32), horizon_s: u32) -> Option<Vec<f64>> {
        let beta = self.beta.get(&horizon_s)?;
        let z: Vec<f64> = self
            .columns(x, last)
            .iter()
            .zip(&self.mean)
            .zip(&self.scale)
            // A constant column says nothing, also where a product of two
            // inputs was too large for an f32.
            .map(|((v, m), s)| if *s == 0.0 { 0.0 } else { (v - m) * s })
            .map(|z| f64::from(z.clamp(-CLIP, CLIP)))
            .collect();
        let score = |b: &Vec<f64>| b[0] + b[1..].iter().zip(&z).map(|(b, z)| b * z).sum::<f64>();
        let scores: Vec<f64> = std::iter::once(0.0).chain(beta.iter().map(score)).collect();
        let top = scores.iter().copied().fold(f64::MIN, f64::max);
        let e: Vec<f64> = scores.iter().map(|s| (s - top).exp()).collect();
        let sum: f64 = e.iter().sum();
        Some(e.iter().map(|v| v / sum).collect())
    }

    fn check(&self, last: &str, outcomes: usize) -> Result<(), String> {
        // A finite JSON number can overflow when narrowed to f32. For
        // example, centering a feature at its mean and then multiplying
        // by an infinite scale makes every probability NaN.
        if self
            .mean
            .iter()
            .chain(&self.scale)
            .chain(self.knots.values().flatten())
            .any(|v| !v.is_finite())
        {
            return Err("a model column contains a nonfinite parameter".into());
        }
        let n = self.columns(&[0.0; FEATURES.len()], (last, 0.0)).len();
        let slopes = self
            .beta
            .values()
            .all(|h| h.len() == outcomes && h.iter().all(|b| b.len() == n + 1));
        if self.mean.len() == n && self.scale.len() == n && slopes {
            // Each standardized feature is clipped. Bound the absolute
            // sum in scoring order, including the intercept added last.
            // Even finite slopes can otherwise yield inf - inf in softmax.
            for b in self.beta.values().flatten() {
                let bound = b[1..]
                    .iter()
                    .zip(&self.scale)
                    .filter(|(_, scale)| **scale != 0.0)
                    .map(|(v, _)| v.abs() * f64::from(CLIP))
                    .sum::<f64>()
                    + b[0].abs();
                if !bound.is_finite() {
                    return Err("model coefficients can overflow a clipped score".into());
                }
            }
            Ok(())
        } else {
            Err(format!("a model does not have {n} columns"))
        }
    }
}

/// The chances of what comes first for an order just placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FirstOdds {
    /// Nothing happens within the horizon.
    pub neither: f64,
    /// A fill comes first, even a partial one.
    pub fill: f64,
    /// A removal comes first: a cancel, a modify, or by the exchange.
    pub removed: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Fits {
    #[serde(default)]
    bad_fill: BTreeMap<String, Fit>,
    #[serde(default)]
    first: BTreeMap<String, Fit>,
}

/// One coin's outcome models.
///
/// They were fitted on real orders of July 2026 and describe orders like
/// those: ones people chose to send, keep and cancel. They do not say what
/// an order you never cancel would do. On a recording five months later the
/// bad-fill scores ran 14 points above the real rate, so they rank
/// fills and are not probabilities (`docs/order-outcomes.md`).
#[derive(Clone, Debug)]
pub struct Models {
    bad_fill: Option<Fit>,
    first: Option<Fit>,
}

impl Models {
    /// The bundled July 2026 models of `coin`. `None` if none of its models
    /// passed the tests in `docs/order-outcomes.md`.
    ///
    /// # Panics
    ///
    /// Never: the bundled file is checked by a test.
    pub fn july_2026(coin: &str) -> Option<Self> {
        Self::from_json(include_str!("july_2026.json"), coin).expect("bundled models are valid")
    }

    /// The models of `coin` in a file written by
    /// `scripts/order_outcomes.py export`. `None` if it has none.
    ///
    /// # Errors
    ///
    /// The file is invalid, a column parameter overflows `f32`, a clipped
    /// score can overflow, or a model does not fit this version's columns.
    pub fn from_json(json: &str, coin: &str) -> Result<Option<Self>, String> {
        let mut fits: Fits = serde_json::from_str(json).map_err(|e| e.to_string())?;
        let out = Self {
            bad_fill: fits.bad_fill.remove(coin),
            first: fits.first.remove(coin),
        };
        if let Some(f) = &out.bad_fill {
            f.check("age", 1)?;
        }
        if let Some(f) = &out.first {
            f.check("gtc", 2)?;
        }
        Ok((out.bad_fill.is_some() || out.first.is_some()).then_some(out))
    }

    /// **A ranking score, not a probability**, though it lies between 0 and
    /// 1: higher means that if this order fills in the next block, the mid
    /// `horizon_s` seconds later is more likely to be on the losing side of
    /// its price, before fees. On a recording from another month its level
    /// was 14 points too high (`docs/order-outcomes.md`). Compare
    /// scores of one coin with each other only. Only 1 s is released. `x` describes the order now and `age_ns` is the time since it
    /// was placed as of that same close. `None` for a horizon without a released model.
    ///
    /// The bundled July fit and its published evaluation used age at fill,
    /// which includes the gap to the next block. New rows use only the age
    /// already known at scoring time, so their scores may differ.
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    pub fn bad_fill_score(&self, x: &Features, age_ns: u64, horizon_s: u32) -> Option<f64> {
        let age = ((age_ns as f64 / 1e9) as f32).min(MAX_AGE_S).ln_1p();
        let p = self.bad_fill.as_ref()?.odds(x, ("age", age), horizon_s)?;
        Some(p[1])
    }

    /// What comes first for an order placed in the block that just closed,
    /// within `horizon_s` seconds. `gtc` is true if it was sent
    /// good-til-canceled, false if post-only. `None` for a horizon without a
    /// released model.
    pub fn first(&self, x: &Features, gtc: bool, horizon_s: u32) -> Option<FirstOdds> {
        let last = ("gtc", f32::from(u8::from(gtc)));
        let p = self.first.as_ref()?.odds(x, last, horizon_s)?;
        Some(FirstOdds {
            neither: p[0],
            fill: p[1],
            removed: p[2],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Vector {
        model: String,
        coin: String,
        horizon: u32,
        x: Features,
        last: f32,
        p: Vec<f64>,
    }

    /// `scripts/order_outcomes.py export` wrote both files. Its predictions
    /// and these must agree, for every released model.
    #[test]
    fn bundled_models_predict_what_the_script_that_fitted_them_does() {
        let vectors: Vec<Vector> =
            serde_json::from_str(include_str!("july_2026_vectors.json")).unwrap();
        let fits: Fits = serde_json::from_str(include_str!("july_2026.json")).unwrap();
        let count = |m: &BTreeMap<String, Fit>| m.values().map(|f| f.beta.len()).sum::<usize>();
        assert_eq!(
            vectors.len(),
            5 * (count(&fits.bad_fill) + count(&fits.first))
        );
        assert!(!vectors.is_empty());
        for v in &vectors {
            let models = Models::july_2026(&v.coin).unwrap();
            let (fit, name) = match v.model.as_str() {
                "bad_fill" => (models.bad_fill.as_ref(), "age"),
                _ => (models.first.as_ref(), "gtc"),
            };
            let p = fit.unwrap().odds(&v.x, (name, v.last), v.horizon).unwrap();
            assert_eq!(p.len(), v.p.len());
            for (a, b) in p.iter().zip(&v.p) {
                assert!((a - b).abs() < 1e-5, "{} {}: {a} {b}", v.coin, v.model);
            }
        }
    }

    /// Inputs come from the caller. Large ones made a product too big for
    /// an f32, and that times a zero (a constant column's scale, or the
    /// "nothing behind" flag) is not a number: every chance came back NaN.
    #[test]
    fn every_finite_input_gives_chances() {
        let fits: Fits = serde_json::from_str(include_str!("july_2026.json")).unwrap();
        let mut seen = 0;
        for v in [0.0, 1.0, -1.0, 50.0, 1e6, 1e19, 1e20, f32::MAX, f32::MIN] {
            // All inputs alike, and the two flags as flags with the rest at `v`.
            let mut flagged = [v; FEATURES.len()];
            for name in ["front", "at_best"] {
                flagged[FEATURES.iter().position(|f| *f == name).unwrap()] = 1.0;
            }
            for x in [[v; FEATURES.len()], flagged] {
                for (fit, last) in fits
                    .bad_fill
                    .values()
                    .map(|f| (f, "age"))
                    .chain(fits.first.values().map(|f| (f, "gtc")))
                {
                    for &h in fit.beta.keys() {
                        let p = fit.odds(&x, (last, 1.0), h).unwrap();
                        let sum: f64 = p.iter().sum();
                        assert!(
                            p.iter().all(|c| (0.0..=1.0).contains(c)) && (sum - 1.0).abs() < 1e-9,
                            "{last} {h} s, inputs {v:e}: {p:?}"
                        );
                        seen += 1;
                    }
                }
            }
        }
        assert!(seen > 0);
    }

    #[test]
    fn a_file_with_the_wrong_columns_is_refused() {
        let json = r#"{"first":{"BTC":{"knots":{},"mean":[0],"scale":[1],"beta":{"1":[[0,0]]}}}}"#;
        assert!(Models::from_json(json, "BTC").is_err());
        assert!(Models::from_json(json, "ETH").unwrap().is_none());
    }
}
