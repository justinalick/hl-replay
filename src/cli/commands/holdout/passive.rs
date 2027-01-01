//! Confirm the decoder's placement classes using open statuses alone.
use hyperghost::{Class, Event, EventKind};
use serde::{
    Deserialize, Deserializer,
    de::{
        IgnoredAny, MapAccess, SeqAccess, Visitor,
        value::{MapAccessDeserializer, SeqAccessDeserializer},
    },
};
use std::{collections::HashMap, io::BufRead};

#[derive(Deserialize)]
struct Block {
    block_number: u64,
    events: Vec<Entry>,
}
// Decode ordinary status objects directly, without buffering the
// nested order metadata that reconstruction ignores.
struct Entry(Status);

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct Shape;
        impl<'de> Visitor<'de> for Shape {
            type Value = Entry;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a status or [user, status]")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Entry, M::Error> {
                Status::deserialize(MapAccessDeserializer::new(map)).map(Entry)
            }

            fn visit_seq<S: SeqAccess<'de>>(self, seq: S) -> Result<Entry, S::Error> {
                // Preserve both positional statuses and [user, status].
                #[derive(Deserialize)]
                #[serde(untagged)]
                enum Sequence {
                    Plain(Status),
                    Pair(IgnoredAny, Status),
                }
                let (Sequence::Plain(status) | Sequence::Pair(_, status)) =
                    Sequence::deserialize(SeqAccessDeserializer::new(seq))?;
                Ok(Entry(status))
            }
        }
        decoder.deserialize_any(Shape)
    }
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
        for Entry(st) in block.events {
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
        let status = serde_json::json!({
            "status": "open",
            "order": {"coin": "X", "oid": 1, "tif": "Gtc", "children": [{"extra": [1, 2]}]}
        });
        let paired = serde_json::json!(["user", status]);
        let parse = |entries| {
            let block = serde_json::json!({"block_number":3, "events": entries});
            check(block.to_string().as_bytes(), "X", &[e])
        };
        assert!(parse(serde_json::json!([paired])).is_ok());
        assert!(parse(serde_json::json!([["open", status["order"]]])).is_ok());
        assert!(parse(serde_json::json!([paired, status])).is_err());
        assert!(parse(serde_json::json!([["user"]])).is_err());
        assert!(parse(serde_json::json!([["user", status, null]])).is_err());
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
