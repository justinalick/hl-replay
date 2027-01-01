//! A malformed explicit rate cannot be interpreted as an unpaid priority order.
use hyperghost::priority::read_replica;

#[test]
fn validate_explicit_rates_for_selected_assets() {
    let template = r#"{"abci_block":{"time":"1970-01-01T00:00:01","signed_action_bundles":[["h",{"signed_actions":[{"action":{"type":"order","orders":[{"a":5,"b":true,"p":"12","s":"2","t":{"limit":{"tif":"Alo"}}}],"grouping":{"p":13000}}}]}]]},"resps":{"Full":[["h",[{"res":{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":4}}]}}}}]]]}}"#;
    for line in [
        template.to_owned(),
        template.replace("Alo", "Ioc").replace("resting", "filled"),
    ] {
        for bad in ["-1", r#""13000""#, "0.5", "null", "18446744073709551616"] {
            let broken = line.replace("13000", bad);
            assert!(read_replica(broken.as_bytes(), &[5]).is_err(), "{bad}");
            assert!(read_replica(broken.as_bytes(), &[0]).is_ok());
        }
    }
    for unpaid in [r#""na""#, r#"{"p":0}"#] {
        let line = template.replace(r#"{"p":13000}"#, unpaid);
        assert_eq!(
            read_replica(line.as_bytes(), &[5]).unwrap().rate(4),
            Some(0)
        );
    }
}
