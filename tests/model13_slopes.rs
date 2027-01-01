//! Finite slopes must not overflow a clipped model's linear predictor.
use hyperghost::predict::{FEATURES, Models};
use serde_json::{Value, json};

#[test]
fn finite_slopes_cannot_produce_nan_probabilities() {
    let valid: Value = serde_json::from_str(include_str!("../src/predict/july_2026.json")).unwrap();
    let mut fit = valid["first"]["SOL"].clone();
    fit["mean"][0] = json!(-10.0);
    fit["scale"][0] = json!(1.0);
    fit["beta"]["1"][0][1] = json!(1e308);
    let file = json!({"first":{"SOL":fit}}).to_string();
    let result = Models::from_json(&file, "SOL");
    if let Ok(Some(m)) = &result {
        let odds = m.first(&[0.0; FEATURES.len()], false, 1).unwrap();
        assert!(odds.fill.is_finite(), "{odds:?}");
    }
    assert!(result.unwrap_err().contains("overflow"));
    fit["beta"]["1"][0][1] = json!(1e300);
    let file = json!({"first":{"SOL":fit}}).to_string();
    let m = Models::from_json(&file, "SOL").unwrap().unwrap();
    let odds = m.first(&[0.0; FEATURES.len()], false, 1).unwrap();
    assert!((odds.fill - 1.0).abs() < f64::EPSILON);
}
