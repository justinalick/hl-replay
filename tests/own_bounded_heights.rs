//! A requested height range cannot be checked on an unnumbered row.
use hyperghost::own::oids_of_users;

#[test]
fn missing_heights_cannot_bypass_own_order_filters() {
    let users = ["0xab".to_owned()];
    let select = |line: &str, from, to| oids_of_users(line.as_bytes(), "SOL", &users, from, to);
    let numbered = r#"{"block_number":12,"events":[{"user":"0xAB","oid":7,"coin":"SOL"}]}"#;
    for missing in [
        numbered.replace(r#""block_number":12,"#, ""),
        numbered.replace("12", "null"),
    ] {
        assert!(select(&missing, None, None).unwrap().contains(&7));
        for (from, to) in [(Some(15), None), (None, Some(11)), (Some(11), Some(15))] {
            assert!(select(&missing, from, to).is_err());
        }
    }
    let later = numbered.replace("12", "16").replace('7', "9");
    let rows = format!("{later}\n{numbered}\n");
    let orders = select(&rows, Some(12), Some(12)).unwrap();
    assert_eq!(orders, [7].into_iter().collect());
}
