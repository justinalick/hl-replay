//! Preserve fill identity during review.
#![cfg(feature = "tools")]

#[test]
fn repeated_fills_keep_the_original_line_and_matching_marks() {
    let csv = "coin,tid,oid,side,sz,px,feeToken,fee,time,extra\nX,1,2,B,3,10,A,1,100,x\nX,2,3,B,2,11,A,2,101,y\nX,1,2,B,3,10,A,1,100,x\n";
    let r = hyperghost::review::review_with_marks(csv, None).unwrap();
    assert_eq!(r[0]["groups"][0]["rows"], serde_json::json!([1, 2]));
    assert_eq!(r[0]["duplicate_rows"], serde_json::json!([3]));
    assert_eq!(r[1][2], r[1][0]);
    assert_eq!(r[0]["groups"][0]["quote"], "52");
    let changed = format!("{}z\n", csv.trim_end());
    assert!(hyperghost::review::review(&changed, None).is_err());
}
