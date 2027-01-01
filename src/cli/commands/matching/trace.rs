//! Per-block observations and reproducible, bounded differential cases.
use super::{Row, Suite, differences, frames, unique_map};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Trace {
    schema: u32,
    source: String,
    #[serde(deserialize_with = "unique_map")]
    traces: BTreeMap<String, Vec<Vec<Row>>>,
}

// Generate internally consistent historical fills by construction. Each
// case has a single simulated side, integer lots and a one-block delay.
fn generate(seed: u64) -> Value {
    let mut state = seed;
    let mut draw = |n: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 32) % n
    };
    let mut cases = Vec::new();
    for i in 0..64 {
        let (side, other, step) = if draw(2) == 0 {
            ("bid", "ask", 1)
        } else {
            ("ask", "bid", -1)
        };
        let px = 100 + i32::try_from(draw(100)).unwrap();
        let depth = 1 + draw(10);
        let qty = 1 + draw(depth);
        let (a, b) = (1 + draw(6), 1 + draw(6));
        let blocks = match i % 7 {
            0 => json!([
                {"events":[["add",1,other,px,depth]],"after":[["submit","Ioc",px,a],["submit","Ioc",px,b],["submit","Ioc",px,1+draw(5)]]},
                {"events":[["add",2,side,px-step,1]],"after":[]}
            ]),
            1 => {
                let mut after = vec![];
                if draw(2) == 1 {
                    after.push(json!(["cancel", draw(2)]));
                }
                let better = if draw(2) == 0 { 0 } else { step };
                json!([
                    {"events":[["add",1,side,px,depth]],"after":[["submit","Alo",px+step,a],["submit","Alo",px+step+better,b]]},
                    {"events":[["add",2,other,px+4*step,1]],"after":after},
                    {"events":[["fill",1,side,px,depth,depth-qty]],"after":[]}
                ])
            }
            2 => {
                let mut flow = vec![json!(["fill", 3, side, px, depth, depth - qty])];
                if draw(2) == 0 {
                    flow.push(json!(["system_cancel", 1, side, px]));
                }
                json!([
                    {"events":[["add",1,side,px,1+draw(4)]],"after":[["submit","Alo",px,a],["submit","Alo",px,b]]},
                    {"events":[["add",2,other,px+step,1]],"after":[]},
                    {"events":[["add",3,side,px,depth]],"after":[]},
                    {"events":flow,"after":[]}
                ])
            }
            3 => {
                let replacement = if draw(2) == 0 { px } else { px + step };
                json!([
                    {"events":[["add",1,other,px+step,depth]],"after":[["submit","Alo",px,a]]},
                    {"events":[["add",2,side,px,1+draw(5)]],"after":[]},
                    {"events":[["add",3,side,px,1+draw(5)]],"after":[["modify",0,replacement,b]]},
                    {"events":[["add",4,side,px-step,1]],"after":[]}
                ])
            }
            4 => json!([
                {"events":[["add",1,side,px,a+depth]],"after":[["submit","Alo",px+step,a]]},
                {"events":[["add",2,other,px+3*step,1]],"after":[]},
                {"events":[["fill",1,side,px,a+depth,depth]],"after":[["modify",0,px+step,b]]},
                {"events":[["add",3,other,px+4*step,1]],"after":[]}
            ]),
            5 => json!([
                {"events":[["add",1,side,px,depth]],"after":[["submit","Alo",px,a],["submit","Gtc",px,b],["cancel",0],["cancel",1]]},
                {"events":[["add",2,other,px+step,1]],"after":[]}
            ]),
            _ => json!([
                {"events":[["add",1,other,px,depth],["add",2,other,px+step,b]],"after":[["submit","Ioc",px+step,depth+a],["submit","Ioc",px+step,b]]},
                {"events":[["add",3,side,px-step,1]],"after":[]}
            ]),
        };
        let timing = if draw(2) == 0 { "before" } else { "after" };
        cases.push(json!({"id":format!("case-{i:02}"),"side":side,"impact":draw(2)==1,"cancel_timing":timing,"blocks":blocks}));
    }
    json!({"schema":4,"seed":seed,"cases":cases})
}

pub(super) fn seeded(seed: u64, args: &[String]) -> Result<bool, String> {
    let inputs = generate(seed);
    if matches!(args, [s] if s=="--vectors") {
        reportln!("{inputs}");
        return Ok(true);
    }
    let suite = serde_json::from_value(inputs).map_err(|e| e.to_string())?;
    run(&suite, &format!("seed-{seed}"), args)
}

fn compare(reference: &Trace, other: &Trace) -> (bool, Value) {
    let mut missing = Vec::new();
    let mut mismatches = Vec::new();
    for (id, expected) in &reference.traces {
        let Some(actual) = other.traces.get(id) else {
            missing.push(id);
            continue;
        };
        for i in 0..expected.len().max(actual.len()) {
            let (want, got) = (expected.get(i), actual.get(i));
            if want == got {
                continue;
            }
            let mut details = Vec::new();
            if let (Some(a), Some(b)) = (want, got) {
                differences(id, a, b, &mut details);
            } else {
                details.push(json!({"field":"$block","expected":want,"actual":got}));
            }
            mismatches.push(json!({"case":id,"block":i+1,"differences":details}));
            break;
        }
    }
    let extra: Vec<_> = other
        .traces
        .keys()
        .filter(|id| !reference.traces.contains_key(*id))
        .collect();
    let matched = reference.traces.len() - missing.len() - mismatches.len();
    (
        matched == reference.traces.len() && extra.is_empty(),
        json!({
            "schema":1,"source":reference.source,"matched":matched,"missing":missing,
            "extra":extra,"mismatches":mismatches
        }),
    )
}

pub(super) fn run(suite: &Suite, source: &str, args: &[String]) -> Result<bool, String> {
    let input = match args {
        [flag] if flag == "--trace" => None,
        [flag, path] if flag == "--verify-trace" => Some(path),
        _ => {
            return Err(
                "choose --vectors, --json, --verify FILE, --trace or --verify-trace FILE (with --seed: --vectors, --trace or --verify-trace FILE)".into(),
            );
        }
    };
    let mut traces = BTreeMap::new();
    for case in &suite.cases {
        let rows = frames(suite.schema, case).map_err(|e| format!("{}: {e}", case.id))?;
        if traces.insert(case.id.clone(), rows).is_some() {
            return Err("duplicate case".into());
        }
    }
    let reference = Trace {
        schema: 1,
        source: source.to_owned(),
        traces,
    };
    let Some(path) = input else {
        reportln!("{}", json!(reference));
        return Ok(true);
    };
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a trace object".into());
    }
    let other: Trace = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if other.schema != 1 || other.source != source {
        return Err(format!("expected schema 1 trace for {source}"));
    }
    let (ok, report) = compare(&reference, &other);
    reportln!("{report}");
    Ok(ok)
}
