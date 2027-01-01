//! Score hypothetical twins against recorded resting orders in a verified window.
mod allocate;
mod passive;
mod reconstruct;
mod requests;
mod tape;

use hyperghost::{Px, Side, Sz};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Copy)]
struct Flow {
    side: Side,
    px: Px,
    sz: Sz,
    lead: bool,
}
type Flows = BTreeMap<u64, Vec<Flow>>;

use hyperghost::EventKind;
use hyperghost::fidelity::{self, Fate, HeldOut, HoldoutOpts};
use hyperghost::node::verified_replay;
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::Tif;
use hyperghost::source::{Loaded, Market, Source, Window};
use serde_json::{Value, json};

fn score(rows: &[HeldOut], tif: Tif) -> Result<Value, String> {
    let mut recorded = 0_u64;
    let mut predicted = 0_u64;
    let mut absolute_error = 0_u64;
    let (mut both, mut missed, mut false_positive, mut neither) =
        (0_usize, 0_usize, 0_usize, 0_usize);
    let (mut earlier, mut same, mut later) = (0_usize, 0_usize, 0_usize);
    let mut live = 0_usize;
    let mut exact_positive = 0_usize;
    let mut excluded = 0;
    for row in rows.iter().filter(|r| r.tif == tif) {
        if row.excluded.is_some() {
            excluded += 1;
            continue;
        }
        let (a, p) = (row.filled.0, row.twin_filled.0);
        recorded = recorded.checked_add(a).ok_or("recorded lots overflow")?;
        predicted = predicted.checked_add(p).ok_or("predicted lots overflow")?;
        absolute_error = absolute_error
            .checked_add(a.abs_diff(p))
            .ok_or("lot error overflow")?;
        live += usize::from(row.fate == Fate::Live);
        match (a > 0, p > 0) {
            (true, true) => {
                both += 1;
                exact_positive += usize::from(a == p);
                let (Some(actual), Some(twin)) = (row.first_fill_block, row.twin_first_fill_block)
                else {
                    return Err("missing first fill block".into());
                };
                match twin.cmp(&actual) {
                    std::cmp::Ordering::Less => earlier += 1,
                    std::cmp::Ordering::Equal => same += 1,
                    std::cmp::Ordering::Greater => later += 1,
                }
            }
            (true, false) => missed += 1,
            (false, true) => false_positive += 1,
            (false, false) => neither += 1,
        }
    }
    let scored = both + missed + false_positive + neither;
    Ok(json!({
        "scored": scored, "excluded_crossing": excluded, "live_at_end": live,
        "orders": {"both_filled": both, "recorded_only": missed, "predicted_only": false_positive,
                   "neither": neither, "equal_positive_lots": exact_positive},
        "lots": {"recorded": recorded, "predicted": predicted, "sum_absolute_error": absolute_error},
        "first_fill": {"compared": both, "twin_earlier": earlier, "same_block": same, "twin_later": later}
    }))
}

fn parse_replica(rest: &[String]) -> Result<Option<(&str, u32)>, String> {
    match rest {
        [] => Ok(None),
        [flag] if flag == "--reconstruct" => Ok(None),
        [flag, arg, path, key, asset]
            if flag == "--reconstruct" && arg == "--replica" && key == "--asset" =>
        {
            Ok(Some((
                path,
                asset.parse().map_err(|_| "expected numeric asset id")?,
            )))
        }
        _ => Err("expected --reconstruct [--replica FILE --asset ID]".into()),
    }
}

pub(super) fn run(args: &[String]) -> Result<bool, String> {
    let [dir, coin, decimals, rest @ ..] = args else {
        return Err("expected holdout DIR COIN SZ_DECIMALS".into());
    };
    let replica = parse_replica(rest)?;
    let decimals = decimals
        .parse::<u32>()
        .ok()
        .filter(|&d| d <= 6)
        .ok_or("szDecimals must be 0 through 6")?;
    let market = Market::perp(coin, decimals);
    let w = Window::default();
    let files = super::node_dir(dir).files(w).map_err(|e| e.to_string())?;
    if files.statuses.is_empty() {
        return Err("holdout needs recorded order statuses".into());
    }
    let loaded = files.load(&market, w).map_err(|e| e.to_string())?;
    crate::cli::warn_beyond_data(&loaded);
    let Loaded::Node { data, checkpoints } = loaded else {
        return Err("expected node recording".into());
    };
    let (verified, report) = verified_replay(&data, &checkpoints, ReplayConfig::default())
        .map_err(|e| format!("node recording failed checkpoint verification: {e}"))?;
    let replay = verified.into_replay();
    let events = replay.events();
    let added = events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::Add { .. }))
        .map(|e| e.oid)
        .collect::<HashSet<_>>()
        .len();
    let candidates = fidelity::candidates(events);
    let options = HoldoutOpts {
        paid_takers: Some(data.paid_taker_blocks.clone()),
        assume_window_adds_paid: false,
        first_in_block: false,
        alo_rates: None,
        twin_rate: None,
        replay: replay.config(),
    };
    let rows = fidelity::holdout_with(replay.book(), events, &candidates.eligible, &options)
        .map_err(|_| "could not replay held-out orders")?;
    if rows.len() != candidates.eligible.len() {
        return Err("incomplete holdout".into());
    }
    let other = added
        .checked_sub(rows.len())
        .and_then(|n| n.checked_sub(candidates.within_one_block.len()))
        .ok_or("inconsistent holdout cohorts")?;
    // Post-hoc only. Never supply this information to the simulator.
    let visible = fidelity::visible_fills(replay.book(), events, &candidates.eligible)
        .map_err(|_| "could not measure fill visibility")?;
    if rows.iter().all(|row| row.excluded.is_some()) {
        return Err("no eligible resting orders to score".into());
    }
    let trace_orders = rows
        .iter()
        .filter(|row| row.tif == Tif::Alo && row.excluded.is_none() && visible[&row.oid] > 0)
        .count();
    let mut result = json!({
        "schema": 1, "coin": coin, "sz_decimals": decimals,
        "window": {"seed_height": checkpoints[0].height, "verified_to": report.verified_to,
                   "checkpoints_checked": report.checkpoints_checked, "blocks": report.blocks,
                   "paid_taker_blocks": data.paid_taker_blocks.len(), "adds_tif_guessed": report.adds_tif_guessed},
        "coverage": {"distinct_added": added, "eligible": rows.len(),
                     "within_one_block": candidates.within_one_block.len(),
                     "other_ineligible": other},
        "by_tif": {"alo": score(&rows, Tif::Alo)?, "gtc": score(&rows, Tif::Gtc)?},
        "visibility": {"alo_orders_with_same_block_flow":trace_orders},
        "scope": "Recorded lifetimes, maker lots and coin-active first-fill blocks. Live orders stop at window end. GTC arrival trades remain in history. Visibility is a post-hoc diagnostic. Results describe this window only."
    });
    if !rest.is_empty() {
        let from = checkpoints[0]
            .height
            .checked_add(1)
            .ok_or("invalid seed height")?;
        let to = report.verified_to;
        passive::check(
            hyperghost::check::WindowReader::new(&files.statuses, from, to).into_buf_read(),
            coin,
            events,
        )?;
        let tape = tape::read(&files.fills, coin, data.scale, from, to)?;
        let mut detail = json!({
            "scope":"Historical FIFO allocation only. Each block starts from its recorded opening book. Crossed tape uses observed execution prices and sizes. Submitted orders may be rejected or missing. Neither measure is a forecast.",
            "crossed_tape":reconstruct::report(replay.book(),events,&rows,tape,true)?
        });
        if let Some((path, asset)) = replica {
            let requests = requests::read(path, asset, data.scale, from, to)?;
            detail["submitted"] =
                reconstruct::report(replay.book(), events, &rows, requests, false)?;
        }
        result["reconstruction"] = detail;
    }
    reportln!("{result}");
    Ok(true)
}
