//! Monotone logistic recalibration, shrunk toward the original probabilities.

pub(super) const PIVOT: f64 = -5.;
const SHIFT_PENALTY: f64 = 10.;
const SLOPE_PENALTY: f64 = 50.;

#[derive(Clone, Copy)]
pub(super) struct Map {
    pub(super) shift: f64,
    pub(super) slope: f64,
}

fn bounded(p: f64) -> f64 {
    p.clamp(1e-9, 1. - 1e-9)
}

fn centered(p: f64) -> f64 {
    let p = bounded(p);
    p.ln() - (-p).ln_1p() - PIVOT
}

fn sigmoid(t: f64) -> f64 {
    1. / (1. + (-t).exp())
}

impl Map {
    fn logit(self, x: f64) -> f64 {
        PIVOT + self.shift + self.slope * x
    }

    pub(super) fn apply(&self, p: f64) -> f64 {
        if self.shift == 0. && self.slope.to_bits() == 1_f64.to_bits() {
            return bounded(p);
        }
        bounded(sigmoid(self.logit(centered(p))))
    }

    fn loss(self, data: &[(f64, f64, f64)]) -> f64 {
        let penalty =
            SHIFT_PENALTY * self.shift.powi(2) + SLOPE_PENALTY * (self.slope - 1.).powi(2);
        data.iter().fold(0.5 * penalty, |sum, &(x, y, w)| {
            let t = self.logit(x);
            sum + w * (t.max(0.) - y * t + (-t.abs()).exp().ln_1p())
        })
    }
}

// Each sample is an out-of-fold probability, realized fill and recency weight.
pub(super) fn fit(samples: &[(f64, bool, f64)]) -> Map {
    let data: Vec<_> = samples
        .iter()
        .map(|&(p, y, w)| (centered(p), f64::from(y), w))
        .collect();
    let mut map = Map {
        shift: 0.,
        slope: 1.,
    };
    let mut loss = map.loss(&data);
    for _ in 0..40 {
        let mut grad_shift = SHIFT_PENALTY * map.shift;
        let mut grad_slope = SLOPE_PENALTY * (map.slope - 1.);
        let (mut h_shift, mut h_cross, mut h_slope) = (SHIFT_PENALTY, 0., SLOPE_PENALTY);
        for &(x, y, w) in &data {
            let p = sigmoid(map.logit(x));
            let error = w * (p - y);
            let curvature = w * p * (1. - p);
            grad_shift += error;
            grad_slope += error * x;
            h_shift += curvature;
            h_cross += curvature * x;
            h_slope += curvature * x * x;
        }
        // Minimize the Newton quadratic over shift first. Its remaining
        // curvature in slope is positive by the two ridge penalties.
        let slope = (map.slope
            - (grad_slope - h_cross * grad_shift / h_shift)
                / (h_slope - h_cross * h_cross / h_shift))
            .clamp(0.5, 1.);
        let ds = slope - map.slope;
        let dt = -(grad_shift + h_cross * ds) / h_shift;
        if -(grad_shift * dt + grad_slope * ds) < 1e-10 {
            break;
        }
        let mut rate = 1.;
        loop {
            let next = Map {
                shift: map.shift + rate * dt,
                slope: map.slope + rate * ds,
            };
            let candidate = next.loss(&data);
            if candidate < loss {
                map = next;
                loss = candidate;
                break;
            }
            rate *= 0.5;
            if rate < 1e-8 {
                return map;
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overconfidence_flattens_but_never_reverses_the_ranking() {
        let samples: Vec<_> = (0..1000)
            .flat_map(|i| [(0.001, i < 10, 1.), (0.9, i < 100, 1.)])
            .collect();
        let map = fit(&samples);
        assert!((0.5..1.).contains(&map.slope));
        let ps = [0., 0.001, 0.9, 1.].map(|p| map.apply(p));
        assert!(ps[0] >= 1e-9 && ps[3] <= 1. - 1e-9);
        assert!(ps.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(ps[1] > 0.001 && ps[2] < 0.9);
    }

    #[test]
    fn weighted_level_shift_and_exact_identity() {
        let p = sigmoid(PIVOT);
        assert_eq!(fit(&[]).apply(p).to_bits(), p.to_bits());
        let mut data = vec![(p, false, 1.); 10_000];
        data.push((p, true, 200.));
        let up = fit(&data);
        assert!(up.apply(p) > p);
        data.last_mut().unwrap().2 = 10.;
        assert!(fit(&data).apply(p) < p);
    }
}
