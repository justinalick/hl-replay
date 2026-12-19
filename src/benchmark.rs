//! Portable aggregate benchmark and read-only Oxford extract inventory.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::File, io, path::Path};

/// Static browser report. All data are embedded.
pub const HTML: &str = include_str!("public_data/index.html");
/// Historical per-hour measures, not a fresh replay.
pub const HOURS: &str = include_str!("public_data/hourly.csv");
/// Pinned gzip hashes for the canonical 120-hour sample.
pub const INPUTS: &str = include_str!("public_data/inputs.csv");

/// Inventory a flat directory without trusting any paths from the supplied data.
///
/// # Errors
/// I/O errors other than absence and invalid catalog rows fail the operation.
pub fn verify(root: &Path) -> Result<Value, String> {
    if !root.is_dir() {
        return Err("expected an extract directory".into());
    }
    let mut totals = BTreeMap::<String, u32>::new();
    let mut missing = vec![];
    let mut wrong = vec![];
    for record in csv::Reader::from_reader(INPUTS.as_bytes())
        .deserialize::<(String, String, String, String)>()
    {
        let (label, _, name, expected) = record.map_err(|_| "invalid bundled inventory")?;
        match File::open(root.join(&name)) {
            Ok(mut file) => {
                let mut h = Sha256::new();
                io::copy(&mut file, &mut h).map_err(|_| "cannot read extract")?;
                if format!("{:x}", h.finalize()) == expected {
                    *totals.entry(label).or_default() += 1;
                } else {
                    wrong.push(name);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => missing.push(name),
            Err(_) => return Err("cannot open extract".into()),
        }
    }
    let complete: Vec<_> = totals
        .into_iter()
        .filter_map(|(k, n)| (n == 3).then_some(k))
        .collect();
    Ok(
        json!({"schema":1,"complete":complete,"missing":missing,"mismatches":wrong,"expected_hours":120}),
    )
}
