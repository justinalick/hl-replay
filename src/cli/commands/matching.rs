//! Portable multi-order checks. Only embedded and locally generated cases are executed.
mod trace;
use std::{collections::BTreeMap, fmt, fs, marker::PhantomData};

use hyperghost::book::Book;
use hyperghost::replay::{Replay, ReplayConfig};
use hyperghost::sim::{CancelTiming, Flow, SimConfig, Simulator, Tif};
use hyperghost::{Class, Event, EventKind, Px, RemoveReason, Side, Sz};
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Value, json};

const VECTORS: &str = include_str!("../../public_data/matching-v2.json");
const V3: &str = include_str!("../../public_data/matching-v3.json");

#[derive(Deserialize)]
struct Suite {
    schema: u32,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    side: Option<String>,
    impact: bool,
    cancel_timing: String,
    blocks: Vec<Block>,
    #[serde(default)]
    expected: Vec<Row>,
}

#[derive(Deserialize)]
struct Block {
    events: Vec<Vec<Value>>,
    after: Vec<Vec<Value>>,
}

fn event(row: &[Value], ts_ns: u64, seq: u64) -> Result<Event, String> {
    let [op, oid, side, px, args @ ..] = row else {
        return Err("invalid event".into());
    };
    let side = match side.as_str() {
        Some("bid") => Side::Bid,
        Some("ask") => Side::Ask,
        _ => return Err("invalid side".into()),
    };
    let (kind, class) = match (op.as_str(), args) {
        (Some("add"), [sz]) => (
            EventKind::Add {
                sz: Sz(sz.as_u64().ok_or("invalid size")?),
                insert_before: None,
            },
            Class::Maker,
        ),
        (Some("fill"), [before, after]) => (
            EventKind::Fill {
                before: Sz(before.as_u64().ok_or("invalid size")?),
                after: Sz(after.as_u64().ok_or("invalid size")?),
            },
            Class::Taker,
        ),
        (Some("system_cancel"), []) => (
            EventKind::Remove {
                reason: RemoveReason::SystemCancel(12),
            },
            Class::Taker,
        ),
        _ => return Err("invalid event".into()),
    };
    Ok(Event {
        ts_ns,
        block: None,
        seq,
        oid: oid.as_u64().ok_or("invalid oid")?,
        side,
        px: Px(px.as_i64().ok_or("invalid price")?),
        kind,
        class,
    })
}

fn simulate(schema: u32, case: &Case) -> Result<Vec<Row>, String> {
    frames(schema, case)?
        .pop()
        .ok_or_else(|| "empty scenario".into())
}

fn frames(schema: u32, case: &Case) -> Result<Vec<Vec<Row>>, String> {
    let side = match (schema, case.side.as_deref()) {
        (2, None | Some("bid")) | (4, Some("bid")) => Side::Bid,
        (3 | 4, Some("ask")) => Side::Ask,
        _ => return Err(format!("invalid order side for schema {schema}")),
    };
    let mut events = Vec::new();
    for (i, block) in case.blocks.iter().enumerate() {
        for row in &block.events {
            events.push(event(row, (i as u64 + 1) * 1_000_000, events.len() as u64)?);
        }
    }
    let cfg = SimConfig {
        // The published cases define `"impact": false` as each order on its
        // own, for every engine that reads them.
        flow: Flow::PerOrder,
        impact: case.impact,
        cancel_timing: match case.cancel_timing.as_str() {
            "before" => CancelTiming::BeforeTakers,
            "after" => CancelTiming::AfterTakers,
            _ => return Err("invalid cancel timing".into()),
        },
        ..SimConfig::default()
    };
    let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
    let mut sim = Simulator::unverified(replay, cfg);
    let mut ids = Vec::new();
    let mut history = Vec::new();
    for block in &case.blocks {
        sim.step()
            .ok_or("empty block")?
            .map_err(|e| e.to_string())?;
        for action in &block.after {
            match action.as_slice() {
                [op, tif, px, sz] if op == "submit" => {
                    let tif = match tif.as_str() {
                        Some("Alo") => Tif::Alo,
                        Some("Gtc") => Tif::Gtc,
                        Some("Ioc") => Tif::Ioc,
                        _ => return Err("invalid time in force".into()),
                    };
                    let px = Px(px.as_i64().ok_or("invalid price")?);
                    let sz = Sz(sz.as_u64().ok_or("invalid size")?);
                    ids.push(sim.submit(side, px, sz, tif));
                }
                [op, index, px, sz] if op == "modify" => {
                    let i = index
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .ok_or("invalid modify index")?;
                    let id = *ids.get(i).ok_or("unknown order")?;
                    let px = Px(px.as_i64().ok_or("invalid price")?);
                    let sz = Sz(sz.as_u64().ok_or("invalid size")?);
                    ids.push(sim.modify(id, px, sz));
                }
                [op, index] if op == "cancel" => {
                    let i = index
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .ok_or("invalid cancel index")?;
                    sim.cancel(*ids.get(i).ok_or("unknown order")?);
                }
                _ => return Err("invalid action".into()),
            }
        }
        history.push(
            ids.iter()
                .map(|&id| {
                    let order = sim.order(id);
                    Row(BTreeMap::from([
                        ("status".into(), format!("{:?}", order.status).into()),
                        ("filled".into(), order.filled.0.into()),
                        ("remaining".into(), (order.sz.0 - order.filled.0).into()),
                        (
                            "ahead".into(),
                            sim.queue_position(id).map(|q| q.ahead.0).into(),
                        ),
                        ("cancel_missed".into(), order.cancel_missed.into()),
                    ]))
                })
                .collect(),
        );
    }
    Ok(history)
}

// A normal JSON map would silently keep the last copy of a conflicting
// result. Refuse repeats at both levels, including escaped spellings.
fn unique_map<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    struct Unique<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> de::Visitor<'de> for Unique<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object with unique keys")
        }

        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                if out.contains_key(&key) {
                    return Err(de::Error::custom(format!("duplicate key {key:?}")));
                }
                out.insert(key, map.next_value()?);
            }
            Ok(out)
        }
    }
    input.deserialize_map(Unique(PhantomData))
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(transparent)]
struct Row(#[serde(deserialize_with = "unique_map")] BTreeMap<String, Value>);

type Results = BTreeMap<String, Vec<Row>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    schema: u32,
    #[serde(deserialize_with = "unique_map")]
    results: Results,
}

// Keep absent keys distinct from explicit JSON null (notably for queue position).
fn differences(id: &str, expected: &[Row], actual: &[Row], out: &mut Vec<Value>) {
    for order in 0..expected.len().max(actual.len()) {
        let mut entry = json!({"case":id, "order":order});
        match (expected.get(order), actual.get(order)) {
            (Some(want), Some(got)) => {
                for key in want
                    .0
                    .keys()
                    .chain(got.0.keys().filter(|k| !want.0.contains_key(*k)))
                {
                    let (a, b) = (want.0.get(key), got.0.get(key));
                    if a == b {
                        continue;
                    }
                    let mut diff = entry.clone();
                    diff["field"] = json!(key);
                    if let Some(v) = a {
                        diff["expected"] = v.clone();
                    }
                    if let Some(v) = b {
                        diff["actual"] = v.clone();
                    }
                    out.push(diff);
                }
            }
            (want, got) => {
                entry["field"] = json!("$order");
                if let Some(row) = want {
                    entry["expected"] = json!(row);
                }
                if let Some(row) = got {
                    entry["actual"] = json!(row);
                }
                out.push(entry);
            }
        }
    }
}

fn compare(suite: &Suite, results: &Results) -> (bool, Value) {
    let expected: BTreeMap<_, _> = suite.cases.iter().map(|c| (&c.id, &c.expected)).collect();
    let mut details = Vec::new();
    let mut missing = Vec::new();
    let mut mismatches = Vec::new();
    for (&id, &rows) in &expected {
        match results.get(id) {
            None => missing.push(id),
            Some(actual) if actual != rows => {
                mismatches.push(id);
                if suite.schema == 3 {
                    differences(id, rows, actual, &mut details);
                }
            }
            _ => {}
        }
    }
    let extra: Vec<_> = results
        .keys()
        .filter(|id| !expected.contains_key(id))
        .collect();
    let matched = expected.len() - missing.len() - mismatches.len();
    let ok = matched == expected.len() && extra.is_empty();
    let mut report = json!({
        "schema": suite.schema, "matched": matched,
        "missing": missing, "extra": extra, "mismatches": mismatches,
    });
    if suite.schema == 3 {
        report["differences"] = Value::Array(details);
    }
    (ok, report)
}

pub(super) fn run(args: &[String]) -> Result<bool, String> {
    if let [flag, seed, rest @ ..] = args {
        if flag == "--seed" {
            return trace::seeded(seed.parse().map_err(|_| "expected unsigned seed")?, rest);
        }
    }
    let (vectors, args) = match args {
        [flag, version, rest @ ..] if flag == "--suite" => match version.as_str() {
            "v2" => (VECTORS, rest),
            "v3" => (V3, rest),
            _ => return Err("choose --suite v2 or --suite v3".into()),
        },
        _ => (VECTORS, args),
    };
    let suite: Suite = serde_json::from_str(vectors).map_err(|e| e.to_string())?;
    match args {
        [s] if s == "--vectors" => {
            print!("{vectors}");
            Ok(true)
        }
        [s] if s == "--json" => {
            let mut results = Results::new();
            for case in &suite.cases {
                let rows = simulate(suite.schema, case).map_err(|e| format!("{}: {e}", case.id))?;
                if results.insert(case.id.clone(), rows).is_some() {
                    return Err(format!("duplicate case {}", case.id));
                }
            }
            let (ok, report) = compare(&suite, &results);
            println!("{}", json!({"schema": suite.schema, "results": results}));
            if !ok {
                eprintln!("{report}");
            }
            Ok(ok)
        }
        [s, path] if s == "--verify" => {
            let data = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
            // Serde also accepts struct fields in positional arrays.
            if !data.trim_ascii_start().starts_with(b"{") {
                return Err(format!(
                    "{path}: expected a JSON object with schema and results"
                ));
            }
            let submission: Submission =
                serde_json::from_slice(&data).map_err(|e| format!("{path}: {e}"))?;
            if submission.schema != suite.schema {
                return Err(format!("expected matching results schema {}", suite.schema));
            }
            let (ok, report) = compare(&suite, &submission.results);
            println!("{report}");
            Ok(ok)
        }
        _ => trace::run(&suite, &format!("v{}", suite.schema), args),
    }
}

#[test]
fn corrupt_expectation_fails() {
    let mut suite: Suite = serde_json::from_str(VECTORS).unwrap();
    let results = suite
        .cases
        .iter()
        .map(|c| (c.id.clone(), simulate(suite.schema, c).unwrap()))
        .collect();
    assert!(compare(&suite, &results).0);
    suite.cases[0].expected[0]
        .0
        .insert("filled".into(), json!(-1));
    let (ok, report) = compare(&suite, &results);
    assert!(!ok);
    assert_eq!(report["mismatches"], json!([suite.cases[0].id]));
}

#[test]
fn ask_cases_require_an_explicit_side() {
    let mut suite: Suite = serde_json::from_str(V3).unwrap();
    suite.cases[0].side = None;
    assert!(simulate(suite.schema, &suite.cases[0]).is_err());
}

#[test]
fn rejects_duplicate_case_and_order_keys() {
    for input in [
        r#"{"schema":2,"results":{"a":[],"a":[]}}"#,
        r#"{"schema":2,"results":{"a":[{"filled":5,"filled":1}]}}"#,
    ] {
        assert!(serde_json::from_str::<Submission>(input).is_err());
    }
}
