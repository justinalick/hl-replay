//! Numeric model inputs must remain finite when stored as f32 columns.
use hyperghost::predict::Models;
use serde_json::{Value, json};

#[test]
fn parameters_that_overflow_the_stored_columns_are_refused() {
    let valid: Value = serde_json::from_str(include_str!("../src/predict/july_2026.json")).unwrap();
    for field in ["scale", "mean", "knots"] {
        let mut fit = valid["first"]["SOL"].clone();
        fit["mean"][0] = json!(0.0);
        let parameter = if field == "knots" {
            &mut fit[field]["ahead"][0]
        } else {
            &mut fit[field][0]
        };
        assert!(parameter.is_number());
        *parameter = json!(1e100);
        let file = json!({"first":{"SOL":fit}}).to_string();
        let err = Models::from_json(&file, "SOL").unwrap_err();
        assert!(err.contains("nonfinite"), "{field} gave {err}");
    }
}
