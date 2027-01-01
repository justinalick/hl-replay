//! A successful priority status needs an order ID to join to the book.
use hyperghost::priority::read_replica;

#[test]
fn malformed_success_is_not_a_rejected_order() {
    let template = r#"{"abci_block":{"time":"1970-01-01T00:00:01","signed_action_bundles":[["h",{"signed_actions":[{"action":{"type":"order","orders":[{"a":5,"b":true,"p":"12","s":"2","t":{"limit":{"tif":"Alo"}}}],"grouping":{"p":13000}}}]}]]},"resps":{"Full":[["h",[{"res":{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":4}}]}}}}]]]}}"#;
    for line in [
        template.to_owned(),
        template.replace("Alo", "Ioc").replace("resting", "filled"),
    ] {
        let valid = read_replica(line.as_bytes(), &[5]).unwrap();
        assert_eq!(
            valid.rate(4).or_else(|| valid.ioc.get(&4).copied()),
            Some(13000)
        );
        let mixed = line
            .replace(
                r#""orders":["#,
                r#""orders":[{"a":6,"b":true,"p":"12","s":"2","t":{"limit":{"tif":"Alo"}}},"#,
            )
            .replace(r#""statuses":["#, r#""statuses":[{"resting":{}},"#);
        let mixed = if line.contains("Ioc") {
            mixed.replace("Alo", "Ioc").replace("resting", "filled")
        } else {
            mixed
        };
        let selected = read_replica(mixed.as_bytes(), &[5]).unwrap();
        assert_eq!(
            selected.rate(4).or_else(|| selected.ioc.get(&4).copied()),
            Some(13000)
        );
        assert!(read_replica(mixed.as_bytes(), &[6]).is_err());
        for bad in [r"{}", r#"{"oid":"4"}"#, r#"{"oid":-1}"#, r#"{"oid":null}"#] {
            let broken = line.replace(r#"{"oid":4}"#, bad);
            assert!(read_replica(broken.as_bytes(), &[5]).is_err(), "{bad}");
        }
    }
    let rejection = template.replace(r#"{"resting":{"oid":4}}"#, r#"{"error":"post only"}"#);
    assert_eq!(
        read_replica(rejection.as_bytes(), &[5]).unwrap().not_rested,
        1
    );
}
