//! Local fills accounting. Export-only results make no claims about the book.
use crate::unique_map::unique_map;
use rust_decimal::Decimal as D;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

#[derive(Deserialize)]
#[serde(transparent)]
struct Row(#[serde(deserialize_with = "unique_map")] BTreeMap<String, Value>);

fn rows(input: &str) -> Result<Vec<Value>, String> {
    if input.trim_start().starts_with('[') {
        return serde_json::from_str::<Vec<Row>>(input)
            .map(|rows| {
                rows.into_iter()
                    .map(|Row(row)| Value::Object(row.into_iter().collect()))
                    .collect()
            })
            .map_err(|_| "expected a JSON array of objects with unique fields".into());
    }
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(input.as_bytes());
    let headers = reader.headers().map_err(|_| "invalid CSV headers")?;
    if !headers.iter().any(|x| x == "coin")
        || headers
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != headers.len()
    {
        return Err("expected unique CSV headers including coin".into());
    }
    reader
        .deserialize::<BTreeMap<String, String>>()
        .map(|row| row.map(|v| json!(v)).map_err(|_| "invalid CSV row".into()))
        .collect()
}

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    v[k].as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("missing or invalid {k}"))
}
fn id(v: &Value, k: &str) -> Result<String, String> {
    v[k].as_u64()
        .map(|x| x.to_string())
        .map_or_else(|| field(v, k).map(String::from), Ok)
}
fn amount(v: &Value, k: &str) -> Result<D, String> {
    let raw = field(v, k)?;
    // The decimal parser ignores underscores, even repeated or trailing
    // ones. An export should never silently turn a damaged cell into money.
    if raw.contains('_') {
        return Err(format!("invalid decimal {k}"));
    }
    let x = D::from_str_exact(raw).map_err(|_| format!("invalid decimal {k}"))?;
    if x.scale() > 12 || x.abs() > D::from(1_000_000_000_000u64) || (k != "fee" && x <= D::ZERO) {
        return Err(format!("out of range {k}"));
    }
    Ok(x)
}
fn side(v: &Value) -> Result<bool, String> {
    match field(v, "side")? {
        "B" | "buy" => Ok(true),
        "A" | "sell" => Ok(false),
        _ => Err("invalid side".into()),
    }
}
fn plus(a: D, b: D) -> Result<D, String> {
    a.checked_add(b).ok_or_else(|| "aggregate overflow".into())
}
fn times(a: D, b: D) -> Result<D, String> {
    a.checked_mul(b).ok_or_else(|| "product overflow".into())
}
fn text(x: D) -> String {
    x.normalize().to_string()
}

#[derive(Default)]
struct Group {
    size: D,
    gross: D,
    fees: BTreeMap<String, D>,
    maker: usize,
    taker: usize,
    unknown: usize,
    intent: Option<Value>,
    intent_row: Option<usize>,
    rows: Vec<usize>,
}
type Key = (String, bool, String);
fn key(v: &Value, with_intent: bool) -> Result<Key, String> {
    let parent = if with_intent {
        id(v, "parent")?
    } else {
        String::new()
    };
    Ok((field(v, "coin")?.to_owned(), side(v)?, parent))
}

impl Group {
    fn costs(&self, buy: bool) -> Result<Value, String> {
        let Some(v) = &self.intent else {
            return Ok(Value::Null);
        };
        let target = amount(v, "target")?;
        let start = amount(v, "decision_px")?;
        let quote = field(v, "quote")?;
        let residual = target - self.size;
        if residual < D::ZERO {
            return Err("parent overfilled".into());
        }
        let sign = if buy { D::ONE } else { -D::ONE };
        let executed = sign * (self.gross - times(start, self.size)?);
        let opportunity = if residual.is_zero() {
            Some(D::ZERO)
        } else if v["deadline_px"].is_null() || v["deadline_px"] == "" {
            None
        } else {
            Some(times(residual, amount(v, "deadline_px")? - start)? * sign)
        };
        let fees = self
            .fees
            .iter()
            .all(|(k, n)| k == quote || n.is_zero())
            .then(|| self.fees.get(quote).copied().unwrap_or_default());
        let partial = fees.map(|f| plus(executed, f)).transpose()?;
        let total = partial
            .zip(opportunity)
            .map(|(a, b)| plus(a, b))
            .transpose()?;
        let largest = fees.zip(opportunity).and_then(|(fee, residual)| {
            [
                ("execution", executed),
                ("fees", fee),
                ("opportunity", residual),
            ]
            .into_iter()
            .filter(|(_, x)| *x > D::ZERO)
            .max_by_key(|(_, x)| *x)
            .map(|(name, _)| name)
        });
        let denom = times(start, target)?;
        let bp = total
            .map(|x| {
                x.checked_div(denom)
                    .and_then(|v| v.checked_mul(D::from(10000)))
                    .ok_or("ratio overflow")
            })
            .transpose()?;
        Ok(
            json!({"quote":quote,"target":text(target),"residual":text(residual),"completion":text(self.size/target),
            "execution":text(executed),"execution_with_fees":partial.map(text),"opportunity":opportunity.map(text),
            "largest_cost":largest,"shortfall":total.map(text),"shortfall_bps":bp.map(text),"unconverted_fee":fees.is_none()}),
        )
    }
}

/// Review a single account export (JSON array or CSV) and optional parent intents.
/// Raw wallet and order identifiers are excluded from the report. Row numbers start at 1.
///
/// # Errors
/// Fails closed on malformed rows, conflicting identities and invalid accounting.
pub fn review(fills: &str, intents: Option<&str>) -> Result<Value, String> {
    aggregate(rows(fills)?, intents)
}

/// Return the report and its one-based row inputs for optional tape marks.
/// Only prices and exchange timestamps are retained alongside the report.
///
/// # Errors
/// Same validation as [`review`].
pub fn review_with_marks(fills: &str, intents: Option<&str>) -> Result<Value, String> {
    let records = rows(fills)?;
    let marks: Vec<_> = records
        .iter()
        .map(|v| json!({"px": v["px"], "time": v["time"]}))
        .collect();
    let report = aggregate(records, intents)?;
    Ok(json!([report, marks]))
}

fn aggregate(records: Vec<Value>, intents: Option<&str>) -> Result<Value, String> {
    let mut groups = BTreeMap::<Key, Group>::new();
    if let Some(s) = intents {
        for (idx, v) in rows(s)?.into_iter().enumerate() {
            let key = key(&v, true)?;
            let group = groups.entry(key).or_default();
            group.intent_row = Some(idx + 1);
            if group.intent.replace(v).is_some() {
                return Err(format!("duplicate intent row {}", idx + 1));
            }
        }
        if groups.is_empty() {
            return Err("empty intent file".into());
        }
    }
    let mut seen = HashMap::new();
    let mut duplicates = vec![];
    for (idx, v) in records.into_iter().enumerate() {
        let line = idx + 1;
        let identity = (
            field(&v, "coin")?.to_string(),
            id(&v, "tid")?,
            id(&v, "oid")?,
        );
        // Keep the original row for exact duplicate checks without cloning
        // its entire JSON object on every fill.
        let slot = seen.entry(identity);
        if let std::collections::hash_map::Entry::Occupied(old) = &slot {
            if old.get() != &v {
                return Err(format!("conflicting duplicate at row {line}"));
            }
            duplicates.push(line);
            continue;
        }
        let k = key(&v, intents.is_some())?;
        let group = groups.entry(k).or_default();
        if intents.is_some() && group.intent.is_none() {
            return Err(format!("unmatched parent at row {line}"));
        }
        let qty = amount(&v, "sz")?;
        group.gross = plus(group.gross, times(qty, amount(&v, "px")?)?)?;
        group.size = plus(group.size, qty)?;
        let f = group
            .fees
            .entry(field(&v, "feeToken")?.to_string())
            .or_default();
        *f = plus(*f, amount(&v, "fee")?)?;
        // A CSV export has a cell even where the flag is unknown: blank
        // counts as absent, and a spreadsheet's TRUE/FALSE as the flag.
        let crossed = match &v["crossed"] {
            Value::String(s) => Some(s.trim().to_ascii_lowercase()),
            Value::Bool(b) => Some(b.to_string()),
            Value::Null => None,
            _ => Some("invalid".to_owned()),
        };
        match crossed.as_deref() {
            None | Some("") => group.unknown += 1,
            Some("true") => group.taker += 1,
            Some("false") => group.maker += 1,
            _ => return Err(format!("invalid crossed flag at row {line}")),
        }
        group.rows.push(line);
        slot.or_insert(v);
    }
    let mut output = vec![];
    for ((coin, buy, _), g) in groups {
        let fees: BTreeMap<_, _> = g.fees.iter().map(|(k, v)| (k, text(*v))).collect();
        let costs = g.costs(buy)?;
        output.push(json!({"market":coin,"side":if buy{"buy"}else{"sell"},"intent_row":g.intent_row,"rows":g.rows,
            "maker":g.maker,"taker":g.taker,"unknown":g.unknown,"size":text(g.size),"quote":text(g.gross),
            "vwap":g.gross.checked_div(g.size).map(text),"fees":fees,"costs":costs}));
    }
    Ok(
        json!({"schema":1,"basis":"local_export","accepted":seen.len(),"duplicate_rows":duplicates,"groups":output}),
    )
}
