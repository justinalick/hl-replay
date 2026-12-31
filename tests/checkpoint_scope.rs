//! A checkpoint order cannot override its enclosing market.
use hyperghost::Scale;
use hyperghost::node::read_checkpoint;

#[test]
fn resting_order_cannot_belong_to_another_coin() {
    let row = r#"{"coin":"BTC","side":"B","limitPx":"10","sz":"1","oid":7}"#;
    for order in [row.to_owned(), format!(r#"["0x01",{row}]"#)] {
        let text = format!(r#"[42,[["SOL",[[{order}],[]]]]]"#);
        let read = |s: &str| read_checkpoint(s.as_bytes(), "SOL", Scale::perp(2), None);
        assert_eq!(read(&text.replace("BTC", "SOL")).unwrap().bids.len(), 1);
        assert!(read(&text).is_err());
    }
}
