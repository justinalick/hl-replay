//! Anonymous historical volume. Only the aggressor leg contributes to a level.
use super::{Flow, Flows};
use hyperghost::{Scale, Side, Sz, check::WindowReader};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, json, value::RawValue};
use std::{
    collections::{BTreeMap, HashSet},
    io::BufRead,
    path::PathBuf,
};

#[derive(Deserialize)]
struct Block<'a> {
    block_number: u64,
    #[serde(borrow)]
    events: Vec<(IgnoredAny, &'a RawValue)>,
}

#[derive(Deserialize)]
struct Leg<'a> {
    coin: &'a str,
    crossed: bool,
    tid: u64,
    #[serde(default, borrow)]
    dir: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Print<'a> {
    side: &'a str,
    px: &'a str,
    sz: &'a str,
    #[serde(rename = "twapId")]
    twap_id: Option<u64>,
}

pub(super) fn read(
    files: &[PathBuf],
    coin: &str,
    scale: Scale,
    from: u64,
    to: u64,
) -> Result<(Flows, Value), String> {
    collect(
        WindowReader::new(files, from, to).into_buf_read(),
        coin,
        scale,
    )
}

fn collect(reader: impl BufRead, coin: &str, scale: Scale) -> Result<(Flows, Value), String> {
    let mut flows = Flows::new();
    let mut seen = HashSet::new();
    let mut twap = 0_usize;
    let mut off_book = 0_usize;
    let mut groups = 0_usize;
    for line in reader.lines() {
        let line = line.map_err(|e| e.to_string())?;
        let block: Block<'_> = serde_json::from_str(&line).map_err(|_| "invalid fills block")?;
        let height = block.block_number;
        let mut levels = BTreeMap::new();
        // The transfer label can occur on just one leg and the crossed
        // leg can come first. Match by trade id within this block only.
        // No maker order id, price or quantity enters the allocation.
        let mut transfers = HashSet::new();
        let mut crossed = Vec::new();
        for (_, raw) in block.events {
            let leg: Leg<'_> = serde_json::from_str(raw.get())
                .map_err(|_| format!("invalid fill leg at block {height}"))?;
            if leg.coin != coin {
                continue;
            }
            if leg.crossed {
                crossed.push((leg, raw));
            } else if hyperghost::node::known_transfer(leg.dir) {
                transfers.insert(leg.tid);
            }
        }
        for (leg, raw) in crossed {
            if !seen.insert(leg.tid) {
                return Err(format!("duplicate crossed trade id at block {height}"));
            }
            let invalid = || format!("invalid crossed fill at block {height}");
            let f: Print<'_> = serde_json::from_str(raw.get()).map_err(|_| invalid())?;
            let ask = match f.side {
                "A" | "Ask" => true,
                "B" | "Bid" => false,
                _ => return Err(invalid()),
            };
            let px = scale.parse_px(f.px).map_err(|_| invalid())?;
            let sz = scale.parse_sz(f.sz).map_err(|_| invalid())?;
            if px.0 <= 0 || sz.0 == 0 {
                return Err(invalid());
            }
            if transfers.contains(&leg.tid) || hyperghost::node::off_book(leg.dir) {
                off_book += 1;
                continue;
            }
            // TWAP comes first. Grouping discards the split between makers
            // and makes print ordering within each phase irrelevant.
            twap += usize::from(f.twap_id.is_some());
            let lots = levels
                .entry((f.twap_id.is_none(), ask, px))
                .or_insert(0_u64);
            *lots = lots.checked_add(sz.0).ok_or("crossed volume overflow")?;
        }
        groups += levels.len();
        for ((ordinary, ask, px), lots) in levels {
            flows.entry(height).or_default().push(Flow {
                side: if ask { Side::Ask } else { Side::Bid },
                px,
                sz: Sz(lots),
                lead: !ordinary,
            });
        }
    }
    let metadata = json!({
        "crossed_prints":seen.len()-off_book, "twap_prints":twap,
        "ordinary_prints":seen.len()-off_book-twap, "off_book_prints":off_book,
        "active_blocks":flows.len(), "price_groups":groups
    });
    Ok((flows, metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(height: u64, events: &Value) -> String {
        json!({"block_number": height, "events":events}).to_string()
    }

    #[test]
    fn crossed_volume_survives_maker_masking_and_groups_by_phase() {
        let buy = json!({"coin":"X","crossed":true,"side":"B","px":"12","sz":"1.5","tid":1});
        let mut second = buy.clone();
        second["tid"] = json!(2);
        let mut early = buy.clone();
        early["tid"] = json!(3);
        early["twapId"] = json!(99);
        let mut events = json!([[null, buy], [null, second], [null, early]]);
        for _ in 0..2 {
            let input = block(7, &events);
            let (flows, stats) = collect(input.as_bytes(), "X", Scale::perp(2)).unwrap();
            let rows = &flows[&7];
            assert_eq!(rows.len(), 2);
            assert!(rows[0].lead && !rows[1].lead);
            assert_eq!(rows[1].side, Side::Bid);
            assert_eq!((rows[0].sz, rows[1].sz), (Sz(150), Sz(300)));
            assert_eq!(stats["crossed_prints"], 3);
            assert_eq!(stats["twap_prints"], 1);
            events
                .as_array_mut()
                .unwrap()
                .push(json!([null,{"coin":"X","crossed":false,"tid":1,"px":"masked"}]));
        }
    }

    #[test]
    fn volume_away_from_the_book_is_counted_apart() {
        let sell = json!({"coin":"X","crossed":true,"side":"A","px":"12","sz":"1","tid":1,"dir":"Close Long"});
        let mut taken_over = sell.clone();
        taken_over["tid"] = json!(2);
        taken_over["px"] = json!("9");
        taken_over["dir"] = json!("Liquidated Cross Long");
        let input = block(7, &json!([[null, sell], [null, taken_over]]));
        let (flows, stats) = collect(input.as_bytes(), "X", Scale::perp(2)).unwrap();
        assert_eq!(flows[&7].len(), 1);
        assert_eq!(flows[&7][0].sz, Sz(100));
        assert_eq!(stats["crossed_prints"], 1);
        assert_eq!(stats["ordinary_prints"], 1);
        assert_eq!(stats["off_book_prints"], 1);
    }

    #[test]
    fn invalid_or_repeated_crossed_prints_fail() {
        let sell = json!({"coin":"X","crossed":true,"side":"A","px":"12","sz":"1","tid":1});
        let events = json!([[null, sell]]);
        let repeated = format!("{}\n{}", block(7, &events), block(8, &events));
        assert!(
            collect(repeated.as_bytes(), "X", Scale::perp(2))
                .is_err_and(|e| e.contains("duplicate"))
        );
        for (key, value) in [
            ("sz", json!("0")),
            ("px", json!("NaN")),
            ("side", json!("?")),
            ("twapId", json!(false)),
        ] {
            let mut bad = sell.clone();
            bad[key] = value;
            let transfer =
                json!({"coin":"X","crossed":false,"tid":1,"dir":"Liquidated Cross Long"});
            assert!(
                collect(
                    block(7, &json!([[null, bad], [null, transfer]])).as_bytes(),
                    "X",
                    Scale::perp(2)
                )
                .is_err()
            );
            assert!(
                collect(
                    block(7, &json!([[null, bad]])).as_bytes(),
                    "X",
                    Scale::perp(2)
                )
                .is_err()
            );
        }
    }
}
