//! Every Oxford parser rejects bad input with an error and never panics
//! (ROADMAP M7). Stable-toolchain stand-in for a fuzzer: arbitrary bytes,
//! records that are valid JSON with the right keys but values of the wrong
//! type, and well-typed records with arbitrary strings where numbers and
//! times go.

use hyperghost::Scale;
use hyperghost::oxford::{diff::parse_diffs, parse_statuses, parse_trades, read_gz};
use proptest::prelude::*;
use serde_json::{Value, json};

const RECORD_LEN: usize = 54;

/// Any JSON value, a few levels deep.
fn any_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(Value::from),
        ".{0,12}".prop_map(Value::String),
    ];
    leaf.prop_recursive(3, 16, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::hash_map(".{0,6}", inner, 0..4)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

/// A JSON value that is not an unsigned integer.
fn not_u64() -> impl Strategy<Value = Value> {
    any_json().prop_filter("not a u64", |v| !v.is_u64())
}

fn line(v: &Value) -> Vec<u8> {
    let mut b = serde_json::to_vec(v).unwrap();
    b.push(b'\n');
    b
}

fn good_diff() -> Value {
    json!({"oid": 1, "coin": "BTC", "side": "B", "px": "90270.0",
           "raw_book_diff": {"update": {"origSz": "0.00031", "newSz": "0.0001"}}})
}

fn good_trade() -> Value {
    json!({"coin": "BTC", "side": "B", "time": "2025-12-01T00:00:00.5", "px": "90270.0",
           "sz": "0.001", "side_info": [{"oid": 1, "twap_id": null}, {"oid": 2}]})
}

/// Set `path` (keys, or array indexes as digits) in `v` to `to`.
fn set(v: &mut Value, path: &[&str], to: Value) {
    let mut at = v;
    for k in path {
        at = match k.parse::<usize>() {
            Ok(i) => &mut at[i],
            Err(_) => &mut at[*k],
        };
    }
    *at = to;
}

const BTC: Scale = Scale::perp(5);

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 2_000,
        // The wrong-type tests skip draws that happen to have the right type.
        max_global_rejects: 1_000_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn arbitrary_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..400)) {
        let _ = parse_diffs(&bytes, "BTC", BTC);
        let _ = parse_trades(&bytes, "BTC", BTC);
        let _ = parse_statuses(&bytes);
    }

    #[test]
    fn arbitrary_status_records_never_panic(
        bytes in prop::collection::vec(any::<u8>(), 0..8).prop_flat_map(|n| {
            prop::collection::vec(any::<u8>(), n.len() * RECORD_LEN..=n.len() * RECORD_LEN)
        })
    ) {
        // Whole records with arbitrary content decode; only order or length is an error.
        let _ = parse_statuses(&bytes);
    }

    #[test]
    fn a_partial_status_record_is_an_error(
        bytes in prop::collection::vec(any::<u8>(), 0..300)
            .prop_filter("not whole records", |b| b.len() % RECORD_LEN != 0)
    ) {
        prop_assert!(parse_statuses(&bytes).is_err());
    }

    #[test]
    fn arbitrary_gzip_input_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..400)) {
        let path = std::env::temp_dir().join(format!("hyperghost_prop_{}.gz", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let _ = read_gz(&path);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_diff_field_of_the_wrong_type_is_an_error(
        field in prop::sample::select(vec!["oid", "coin", "side", "px", "raw_book_diff",
                                           "origSz", "newSz", "new.sz"]),
        bad in any_json(),
    ) {
        let mut v = good_diff();
        let (path, wrong): (Vec<&str>, bool) = match field {
            "oid" => (vec!["oid"], !bad.is_u64()),
            "origSz" => (vec!["raw_book_diff", "update", "origSz"], !bad.is_string()),
            "newSz" => (vec!["raw_book_diff", "update", "newSz"], !bad.is_string()),
            "new.sz" => {
                v["raw_book_diff"] = json!({"new": {"sz": "0.1"}});
                (vec!["raw_book_diff", "new", "sz"], !bad.is_string())
            }
            "raw_book_diff" => (vec!["raw_book_diff"], !bad.is_string() && !bad.is_object()),
            f => (vec![f], !bad.is_string()),
        };
        prop_assume!(wrong);
        set(&mut v, &path, bad);
        prop_assert!(parse_diffs(&line(&v), "BTC", BTC).is_err());
    }

    #[test]
    fn a_trade_field_of_the_wrong_type_is_an_error(
        field in prop::sample::select(vec!["coin", "side", "time", "px", "sz", "side_info",
                                           "oid0", "oid1"]),
        bad in any_json(),
    ) {
        let mut v = good_trade();
        let (path, wrong): (Vec<&str>, bool) = match field {
            "oid0" => (vec!["side_info", "0", "oid"], !bad.is_u64()),
            "oid1" => (vec!["side_info", "1", "oid"], !bad.is_u64()),
            "side_info" => (vec!["side_info"], true),
            f => (vec![f], !bad.is_string()),
        };
        prop_assume!(wrong);
        set(&mut v, &path, bad);
        prop_assert!(parse_trades(&line(&v), "BTC", BTC).is_err());
    }

    #[test]
    fn a_wrongly_typed_twap_id_is_an_error(bad in not_u64().prop_filter("not null", |v| !v.is_null())) {
        let mut v = good_trade();
        set(&mut v, &["side_info", "0", "twap_id"], bad);
        prop_assert!(parse_trades(&line(&v), "BTC", BTC).is_err());
    }

    #[test]
    fn arbitrary_strings_in_a_diff_never_panic(
        side in ".{0,4}", px in ".{0,24}", sz in ".{0,24}", word in ".{0,8}",
    ) {
        for body in [json!({"new": {"sz": sz}}), json!({"update": {"origSz": sz, "newSz": px}}), json!(word)] {
            let v = json!({"oid": 7, "coin": "BTC", "side": side, "px": px, "raw_book_diff": body});
            let _ = parse_diffs(&line(&v), "BTC", BTC);
        }
    }

    #[test]
    fn arbitrary_strings_in_a_trade_never_panic(
        side in ".{0,4}", time in ".{0,32}", px in ".{0,24}", sz in ".{0,24}",
    ) {
        let v = json!({"coin": "BTC", "side": side, "time": time, "px": px, "sz": sz,
                       "side_info": [{"oid": 1}, {"oid": 2}]});
        let _ = parse_trades(&line(&v), "BTC", BTC);
    }

    #[test]
    fn digit_strings_in_numbers_and_times_never_panic(
        px in "[0-9]{0,30}(\\.[0-9]{0,30})?",
        sz in "[0-9]{0,30}(\\.[0-9]{0,30})?",
        time in "[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\\.[0-9]{0,12})?",
    ) {
        let v = json!({"coin": "BTC", "side": "A", "time": time, "px": px, "sz": sz,
                       "side_info": [{"oid": 1}, {"oid": 2}]});
        let _ = parse_trades(&line(&v), "BTC", BTC);
        let v = json!({"oid": 1, "coin": "BTC", "side": "A", "px": px,
                       "raw_book_diff": {"new": {"sz": sz}}});
        let _ = parse_diffs(&line(&v), "BTC", BTC);
    }
}

#[test]
fn the_well_formed_records_used_above_parse() {
    assert_eq!(
        parse_diffs(&line(&good_diff()), "BTC", BTC).unwrap().len(),
        1
    );
    assert_eq!(
        parse_trades(&line(&good_trade()), "BTC", BTC)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_counterparty_given_as_a_list_is_an_error() {
    let mut v = good_trade();
    assert!(parse_trades(&line(&v), "BTC", BTC).is_ok());
    set(&mut v, &["side_info"], json!([[1], [2]]));
    assert!(parse_trades(&line(&v), "BTC", BTC).is_err());
}
