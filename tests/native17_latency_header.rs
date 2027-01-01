//! Duplicate order-log columns can change the latency fitted to the same file.
use hyperghost::order_latency::read_log;

#[test]
fn recognized_columns_must_be_unique_even_with_mixed_case() {
    for name in [
        "oid",
        "sent_ns",
        "ack_ns",
        "cancel_sent_ns",
        "cancel_ack_ns",
        "tif",
    ] {
        let log = format!(
            "# export\noid,sent_ns,ack_ns,cancel_sent_ns,cancel_ack_ns,tif, {} \n1,20,30,40,50,alo,{}\n",
            name.to_uppercase(),
            if name == "tif" { "ioc" } else { "99" }
        );
        let message = read_log(log.as_bytes()).unwrap_err();
        assert!(
            message.contains("line 2") && message.contains(name),
            "{message}"
        );
    }
}

#[test]
fn repeated_unrelated_headers_do_not_shift_send_times() {
    let rows = read_log(b"tag,Sent_NS,tag,oid\na,20,b,1\n".as_slice()).unwrap();
    assert_eq!((rows[0].oid, rows[0].sent_ns), (1, 20));
}
