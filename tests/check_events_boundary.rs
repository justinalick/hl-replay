//! Extra metadata after the events array is outside the replay identity.
use hyperghost::check::WindowReader;
use std::{fs, io::Read};

#[test]
fn repeats_ignore_extra_arrays_after_events() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [9, 10].map(|h| dir.path().join(h.to_string()));
    for events in ["[]", r#"[["user",{"oid":1}],["other",{"oid":2}]]"#] {
        let row =
            format!(r#"{{"local_time":"a","block_time":"t","block_number":7,"events":{events}"#);
        fs::write(&paths[0], format!("{row}}}\n")).unwrap();
        for extra in [r#","tags":[1]"#, r#" , "tags": [2], "info": []"#] {
            fs::write(&paths[1], format!("{row}{extra}}}\n")).unwrap();
            let mut out = String::new();
            WindowReader::new(&paths, 7, 7)
                .read_to_string(&mut out)
                .unwrap();
            assert_eq!(out, format!("{row}}}\n"));
        }
        fs::write(
            &paths[1],
            format!("{row},\"tags\": [2]}}\n").replace("\"t\"", "\"u\""),
        )
        .unwrap();
        assert!(
            WindowReader::new(&paths, 7, 7)
                .read_to_end(&mut Vec::new())
                .is_err()
        );
    }
}
