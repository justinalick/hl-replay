//! Ridge logistic regression for small, often very imbalanced training windows.
use super::Row;

type Vector = [f64; 9]; // intercept, then up to eight standardized features

pub(super) struct Model {
    mean: [f64; 8],
    scale: [f64; 8],
    beta: Vector,
}

impl Model {
    fn design(&self, x: &[f64; 8]) -> Vector {
        let mut z = [1.; 9];
        for i in 0..8 {
            z[i + 1] = ((x[i] - self.mean[i]) * self.scale[i]).clamp(-6., 6.);
        }
        z
    }

    pub(super) fn predict(&self, x: &[f64; 8]) -> f64 {
        sigmoid(dot(&self.beta, &self.design(x))).clamp(1e-9, 1. - 1e-9)
    }
}

fn dot(a: &Vector, b: &Vector) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn sigmoid(x: f64) -> f64 {
    1. / (1. + (-x).exp())
}

// Gaussian elimination without pivoting: ridge and the intercept pseudo-count
// make the Hessian positive definite, even with redundant or constant columns.
fn solve(mut h: [Vector; 9], mut rhs: Vector) -> Vector {
    for i in 0..9 {
        let pivot = h[i];
        for j in i + 1..9 {
            let factor = h[j][i] / pivot[i];
            for (v, p) in h[j].iter_mut().zip(pivot) {
                *v -= factor * p;
            }
            rhs[j] -= factor * rhs[i];
        }
    }
    for i in (0..9).rev() {
        for j in i + 1..9 {
            rhs[i] -= h[i][j] * rhs[j];
        }
        rhs[i] /= h[i][i];
    }
    rhs
}

// Keep the two design widths constant in the hot loop so the compiler
// can unroll each outer product. The first column is the intercept.
fn accumulate<const WIDTH: usize>(
    data: &[(Vector, f64)],
    beta: &Vector,
    grad: &mut Vector,
    h: &mut [Vector; 9],
) {
    for (x, y) in data {
        let p = sigmoid(dot(x, beta));
        for i in 0..WIDTH {
            grad[i] += (p - y) * x[i];
            let w = p * (1. - p) * x[i];
            for j in 0..WIDTH {
                h[i][j] += w * x[j];
            }
        }
    }
}

fn loss(data: &[(Vector, f64)], beta: &Vector) -> f64 {
    let ridge = beta[1..].iter().map(|b| b * b).sum::<f64>() / 2.;
    data.iter().fold(ridge, |acc, (x, y)| {
        let t = dot(x, beta);
        acc + (t.max(0.) - y * t + (-t.abs()).exp().ln_1p())
    })
}

pub(super) fn fit(train: &[Row], n_features: usize) -> Model {
    fit_inner(train, n_features, false)
}

pub(super) fn fit_shuffled(train: &[Row]) -> Model {
    fit_inner(train, 8, true)
}

// Fixed-seed Fisher-Yates on the design matrix's labels only. Shuffle
// before appending the pseudo-observation so prevalence stays unchanged.
fn shuffle_labels(data: &mut [(Vector, f64)]) {
    let mut seed = 42_u64;
    for i in (1..data.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let j = usize::try_from(seed % (i as u64 + 1)).expect("bounded by i");
        if j < i {
            let (left, right) = data.split_at_mut(i);
            std::mem::swap(&mut left[j].1, &mut right[0].1);
        }
    }
}

#[allow(clippy::cast_precision_loss)]
fn fit_inner(train: &[Row], n_features: usize, shuffle: bool) -> Model {
    let mut model = Model {
        mean: [0.; 8],
        scale: [0.; 8],
        beta: [0.; 9],
    };
    let n = train.len() as f64;
    for i in 0..n_features {
        // Accumulate deviations so rounding in a sum of nearly identical
        // log sizes cannot lift their deviation above the scale cutoff.
        let origin = train.first().map_or(0., |r| r.x[i]);
        let mean = origin + train.iter().map(|r| r.x[i] - origin).sum::<f64>() / n.max(1.);
        let sd = (train.iter().map(|r| (r.x[i] - mean).powi(2)).sum::<f64>() / n.max(1.)).sqrt();
        model.mean[i] = mean;
        if sd > 1e-10 {
            model.scale[i] = sd.recip();
        }
    }
    // Half a positive and half a negative at the mean keep one-class fits finite.
    let mut data = Vec::with_capacity(train.len() + 1);
    data.extend(
        train
            .iter()
            .map(|r| (model.design(&r.x), f64::from(r.filled))),
    );
    if shuffle {
        shuffle_labels(&mut data);
    }
    data.push((model.design(&model.mean), 0.5));
    let positives = train.iter().filter(|r| r.filled).count() as f64;
    let beta = &mut model.beta;
    beta[0] = ((positives + 0.5) / (n - positives + 0.5)).ln();

    // Damped Newton steps on total log loss + half the squared slope norm.
    // The accepted line-search candidate is the next iteration's starting
    // point. Reuse its loss instead of scanning every training row again.
    let mut accepted_loss = None;
    for _ in 0..30 {
        let mut grad = *beta;
        grad[0] = 0.;
        let mut h = [[0.; 9]; 9];
        for (i, row) in h.iter_mut().enumerate().skip(1) {
            row[i] = 1.;
        }
        match n_features {
            2 => accumulate::<3>(&data, beta, &mut grad, &mut h),
            _ => accumulate::<9>(&data, beta, &mut grad, &mut h),
        }
        let step = solve(h, grad);
        if dot(&grad, &step) < 1e-9 {
            break;
        }
        let current = accepted_loss.unwrap_or_else(|| loss(&data, beta));
        let mut rate = 1.;
        loop {
            let next = std::array::from_fn(|i| beta[i] - rate * step[i]);
            let candidate = loss(&data, &next);
            if candidate <= current {
                accepted_loss = Some(candidate);
                *beta = next;
                break;
            }
            rate *= 0.5;
            if rate < 1e-8 {
                return model;
            }
        }
    }
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffled_fit_matches_the_original_label_permutation() {
        let rows: Vec<_> = (0..8_u32)
            .map(|i| Row {
                outcome: super::super::Outcome::Neither,
                height: u64::from(i),
                x: [f64::from(i); 8],
                filled: matches!(i, 0 | 3 | 6),
            })
            .collect();
        let mut expected = rows.clone();
        for (row, source) in expected.iter_mut().zip([6, 4, 5, 7, 1, 0, 3, 2]) {
            row.filled = rows[source].filled;
        }
        let control = fit(&expected, 8);
        let shuffled = fit_shuffled(&rows);
        for row in &rows {
            assert_eq!(
                shuffled.predict(&row.x).to_bits(),
                control.predict(&row.x).to_bits()
            );
        }
    }

    #[test]
    fn one_class_constant_features_use_smoothed_rate() {
        for filled in [true, false] {
            let rows = vec![
                Row {
                    outcome: super::super::Outcome::Neither,
                    height: 1,
                    x: [0.1; 8],
                    filled
                };
                1000
            ];
            let expected = if filled { 1000.5 } else { 0.5 } / 1001.;
            assert!((fit(&rows, 8).predict(&[10.; 8]) - expected).abs() < 1e-10);
        }
    }

    #[test]
    fn nearly_constant_lot_sizes_cannot_predict_a_change_in_fill_rate() {
        // A naive sum moves the mean enough to cross the scale cutoff.
        let mut x = [0.; 8];
        x[4] = 10_000_000_000_f64.ln_1p();
        let mut rows: Vec<_> = (0..200_000)
            .map(|height| Row {
                outcome: super::super::Outcome::Neither,
                height,
                x,
                filled: height % 1000 == 0,
            })
            .collect();
        // The adjacent lot sizes differ by about 1e-10 in log space.
        // An even split has standard deviation 5e-11, below the cutoff.
        for size in [10_000_000_000_f64, 10_000_000_001.] {
            for row in rows.iter_mut().step_by(2) {
                row.x[4] = size.ln_1p();
            }
            let model = fit(&rows, 8);
            let expected = 200.5 / 200_001.;
            for change in [0.001, -0.001, 0.] {
                let mut held = x;
                held[4] += change;
                let p = model.predict(&held);
                assert!((p - expected).abs() < 1e-12, "{p} vs {expected}");
            }
        }
    }

    #[test]
    fn extra_columns_only_affect_full_model() {
        let rows: Vec<_> = (0..100)
            .map(|height| {
                let filled = height == 99;
                let mut x = [1.; 8];
                x[2] = f64::from(filled);
                x[3] = x[2];
                Row {
                    height,
                    x,
                    filled,
                    outcome: super::super::Outcome::Neither,
                }
            })
            .collect();
        let a = &rows[0].x;
        let b = &rows[99].x;
        let queue = fit(&rows, 2);
        let full = fit(&rows, 8);
        assert!((queue.predict(a) - queue.predict(b)).abs() < 1e-12);
        assert!(full.predict(a) < queue.predict(a));
        assert!(full.predict(b) > 0.5);
    }
}
