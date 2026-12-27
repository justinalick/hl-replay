//! Confirm the decoder's placement classes using open statuses alone.
use hyperghost::{Class, Event, EventKind};
use serde::{Deserialize, de::IgnoredAny};
use std::{collections::HashMap, io::BufRead};

#[derive(Deserialize)]
struct Block {
    block_number: u64,
    events: Vec<Entry>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Plain(Status),
    Pair(IgnoredAny, Status),
}
#[derive(Deserialize)]
struct Status {
    status: String,
    order: Order,
}
#[derive(Deserialize)]
struct Order {
    oid: u64,
    coin: String,
    tif: Option<String>,
}

// In normal replay a taker fill can resolve an unknown time in force.
// Reconstruction requires the passive/taker split to survive masking it.
pub(super) fn check(reader: impl BufRead, coin: &str, events: &[Event]) -> Result<(), String> {
    let mut adds = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Add { .. }))
        .peekable();
    for line in reader.lines() {
        let block: Block = serde_json::from_str(&line.map_err(|e| e.to_string())?)
            .map_err(|_| "invalid status block")?;
        let mut opens = HashMap::new();
        for entry in block.events {
            let (Entry::Plain(st) | Entry::Pair(_, st)) = entry;
            if st.order.coin != coin || st.status != "open" {
                continue;
            }
            if opens.insert(st.order.oid, st.order.tif).is_some() {
                return Err("duplicate opening status".into());
            }
        }
        while adds
            .peek()
            .is_some_and(|e| e.block == Some(block.block_number))
        {
            let e = adds.next().expect("peeked");
            let tif = opens.get(&e.oid).and_then(Option::as_deref);
            if !matches!(
                (tif, e.class),
                (Some("Alo"), Class::Maker) | (Some("Gtc"), Class::Taker)
            ) {
                return Err(format!(
                    "reconstruction needs an unambiguous opening time in force at block {}",
                    block.block_number
                ));
            }
        }
    }
    if adds.next().is_some() {
        return Err("incomplete opening status coverage".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperghost::{Px, Side, Sz};

    #[test]
    fn missing_and_contradictory_statuses_do_not_fall_back_to_fill_identity() {
        let e = Event {
            ts_ns: 1,
            block: Some(3),
            seq: 0,
            oid: 1,
            side: Side::Bid,
            px: Px(1),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            class: Class::Taker,
        };
        let open=br#"{"block_number":3,"events":[{"status":"open","order":{"coin":"X","oid":1,"tif":"Gtc"}}]}"#;
        assert!(check(&open[..], "X", &[e]).is_ok());
        assert!(
            check(
                &open[..],
                "X",
                &[Event {
                    class: Class::Maker,
                    ..e
                }]
            )
            .is_err()
        );
        assert!(check(&br#"{"block_number":3,"events":[]}"#[..], "X", &[e]).is_err());
    }
}
