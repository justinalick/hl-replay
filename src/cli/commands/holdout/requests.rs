//! Submitted aggressor limits, in recorded bundle order. Responses are never decoded.
use super::{Flow, Flows};
use hyperghost::{Scale, Side, node};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, json, value::RawValue};
use std::{collections::HashSet, io::BufRead};

#[derive(Deserialize)]
struct Line<'a> {
    height: u64,
    #[serde(borrow)]
    abci_block: &'a RawValue,
}

#[derive(Deserialize)]
struct Block {
    signed_action_bundles: Vec<(IgnoredAny, Bundle)>,
}

#[derive(Deserialize)]
struct Bundle {
    signed_actions: Vec<Signed>,
}

#[derive(Deserialize)]
struct Signed {
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Action {
    #[serde(rename = "order")]
    Order { orders: Vec<Request> },
    #[serde(rename = "twapOrder")]
    Twap,
    #[serde(rename = "modify", alias = "batchModify")]
    Modify,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Request {
    a: u32,
    b: bool,
    p: String,
    s: String,
    t: Value,
}

pub(super) fn read(
    path: &str,
    asset: u32,
    scale: Scale,
    from: u64,
    to: u64,
) -> Result<(Flows, Value), String> {
    let file = node::open(path).map_err(|e| e.to_string())?;
    parse(file, asset, scale, from, to)
}

fn parse(
    reader: impl BufRead,
    asset: u32,
    scale: Scale,
    from: u64,
    to: u64,
) -> Result<(Flows, Value), String> {
    let blocks = to
        .checked_sub(from)
        .and_then(|n| n.checked_add(1))
        .ok_or("invalid command range")?;
    let mut heights = HashSet::new();
    let mut flows = Flows::new();
    let (mut modifies, mut twaps, mut other) = (0_u64, 0_u64, 0_u64);
    let mut zero_requests = 0_u64;
    let (mut ioc, mut gtc, mut market, mut skipped) = (0_u64, 0_u64, 0_u64, 0_u64);
    for (i, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let Line { height, abci_block } = serde_json::from_str(&line)
            .map_err(|_| format!("invalid replica command line {}", i + 1))?;
        if !(from..=to).contains(&height) {
            continue;
        }
        if !heights.insert(height) {
            return Err(format!("duplicate replica command height {height}"));
        }
        let block: Block = serde_json::from_str(abci_block.get())
            .map_err(|_| format!("invalid signed actions at height {height}"))?;
        let actions = block
            .signed_action_bundles
            .into_iter()
            .flat_map(|(_, b)| b.signed_actions);
        for signed in actions {
            let orders = match signed.action {
                Action::Order { orders } => orders,
                Action::Twap => {
                    twaps += 1;
                    continue;
                }
                Action::Modify => {
                    modifies += 1;
                    continue;
                }
                Action::Other => {
                    other += 1;
                    continue;
                }
            };
            for order in orders.into_iter().filter(|o| o.a == asset) {
                // Never count a conditional request as immediate demand
                // because a malformed record also carries a limit.
                if order.t.get("limit").is_some() && order.t.get("trigger").is_some() {
                    return Err(format!("ambiguous order type at height {height}"));
                }
                match order.t.pointer("/limit/tif").and_then(Value::as_str) {
                    Some("Ioc") => ioc += 1,
                    Some("Gtc") => gtc += 1,
                    Some("FrontendMarket") => market += 1,
                    Some(_) => {
                        skipped += 1;
                        continue;
                    }
                    None if order.t.get("trigger").is_some() => {
                        skipped += 1;
                        continue;
                    }
                    None => return Err(format!("invalid order type at height {height}")),
                }
                let invalid = || format!("invalid order price or size at height {height}");
                let px = scale.parse_px(&order.p).map_err(|_| invalid())?;
                let sz = scale.parse_sz(&order.s).map_err(|_| invalid())?;
                // The public fixture includes zero-price, zero-size IOC
                // messages. They carry no demand. Count them explicitly.
                if px.0 == 0 && sz.0 == 0 {
                    zero_requests += 1;
                    continue;
                }
                if px.0 <= 0 || sz.0 == 0 {
                    return Err(invalid());
                }
                flows.entry(height).or_default().push(Flow {
                    side: if order.b { Side::Bid } else { Side::Ask },
                    px,
                    sz,
                    lead: false,
                });
            }
        }
    }
    if flows.is_empty() {
        return Err(format!(
            "no supported submitted orders for asset {asset} in the verified window"
        ));
    }
    let summary = json!({
        "skipped_actions_all_assets":{"modify_or_batch":modifies,"twap_order":twaps,"other":other},
        "asset": asset, "zero_requests":zero_requests, "window_blocks": blocks, "command_blocks": heights.len(),
        "missing_command_blocks": blocks - heights.len() as u64, "request_blocks": flows.len(),
        "ioc": ioc, "gtc": gtc, "frontend_market": market, "skipped_asset_orders": skipped,
        "scope": "Submitted limits only, including rejected requests. No responses, modifies or scheduled TWAP slices. Missing command blocks have unknown flow."
    });
    Ok((flows, summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(height: u64) -> Value {
        json!({"height":height, "abci_block":{"signed_action_bundles":[["0",{"signed_actions":[
            {"action":{"type":"order","orders":[
                {"a":2,"b":true,"p":"13.25","s":"0.5","t":{"limit":{"tif":"Ioc"}}},
                {"a":2,"b":false,"p":"12","s":"1","t":{"limit":{"tif":"Gtc"}}},
                {"a":2,"b":false,"p":"10","s":"1","t":{"limit":{"tif":"Alo"}}},
                {"a":3,"b":false,"p":"10","s":"1","t":{"limit":{"tif":"Ioc"}}}
            ]}}, {"action":{"type":"cancel"}}
        ]}]]}})
    }

    #[test]
    fn requests_are_sparse_ordered_and_response_blind() {
        let mut second = line(12);
        second["resps"] = json!({"rejected":true});
        let input = format!("{}\n{}\n{}\n{}", line(9), line(10), second, line(13));
        let (flows, coverage) = parse(input.as_bytes(), 2, Scale::perp(4), 10, 12).unwrap();
        assert_eq!(coverage["missing_command_blocks"], 1);
        assert_eq!(coverage["request_blocks"], 2);
        for height in [10, 12] {
            let group = &flows[&height];
            assert_eq!(group.len(), 2);
            assert_eq!(group[0].side, Side::Bid);
            assert_eq!(group[1].side, Side::Ask);
            assert_eq!((group[0].px.0, group[0].sz.0), (1325, 5000));
            assert!(!group[0].lead);
        }
    }

    #[test]
    fn refuses_repeated_heights_absent_asset_and_invalid_size() {
        let mut row = line(10);
        let run = |data: &str, asset| parse(data.as_bytes(), asset, Scale::perp(4), 10, 12);
        assert!(run(&format!("{row}\n{row}"), 2).is_err());
        assert!(run(&row.to_string(), 4).is_err());
        row["abci_block"]["signed_action_bundles"][0][1]["signed_actions"][0]["action"]["orders"]
            [0]["s"] = json!("0.00001");
        assert!(run(&row.to_string(), 2).is_err());
    }

    #[test]
    fn trigger_with_a_limit_variant_cannot_generate_crossing_demand() {
        let mut row = line(10);
        let order = "/abci_block/signed_action_bundles/0/1/signed_actions/0/action/orders/0";
        let trigger = json!({"isMarket":true,"triggerPx":"11","tpsl":"tp"});
        row.pointer_mut(order).unwrap()["t"]["trigger"] = trigger.clone();
        let run = |row: &Value| parse(row.to_string().as_bytes(), 2, Scale::perp(4), 10, 12);
        assert!(run(&row).is_err());
        // A trigger alone remains a valid skipped order.
        row.pointer_mut(order).unwrap()["t"] = json!({"trigger":trigger});
        let (flows, coverage) = run(&row).unwrap();
        assert_eq!(flows[&10].len(), 1);
        assert_eq!(coverage["skipped_asset_orders"], 2);
        assert_eq!(coverage["ioc"], 0);
        assert_eq!(coverage["gtc"], 1);
    }
}
