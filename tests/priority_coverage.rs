//! Multiple replica files can contain the same blocks after a restart.
use hyperghost::priority::read_replica;

#[test]
fn a_repeated_block_cannot_shrink_replica_coverage() {
    let line = r#"{"abci_block":{"time":"1970-01-01T00:00:01","signed_action_bundles":[]},"resps":{"Full":[]}}"#;
    let second = line.replace("00:00:01", "00:00:02");
    for data in [
        format!("{line}\n{second}"),
        format!("{line}\n{second}\n{line}"),
        format!("{second}\n{line}\n{second}"),
    ] {
        let rates = read_replica(data.as_bytes(), &[5]).unwrap();
        assert!(rates.covers(1_000_000_000));
        assert!(rates.covers(2_000_000_000));
        assert!(!rates.covers(999_999_999));
        assert!(!rates.covers(2_000_000_001));
        assert_eq!(rates.blocks, u64::try_from(data.lines().count()).unwrap());
    }
}
