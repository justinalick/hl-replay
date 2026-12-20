//! Score hypothetical twins against recorded resting orders in a verified window.
use std::collections::HashSet;

use hl_replay::EventKind;
use hl_replay::fidelity::{self, Fate, HeldOut, HoldoutOpts};
use hl_replay::node::verified_replay;
use hl_replay::replay::ReplayConfig;
use hl_replay::source::{Loaded, Market, NodeDir, Source, Window};
use serde_json::{Value, json};

fn score(rows: &[HeldOut]) -> Result<Value, String> {
    let mut recorded = 0_u64;
    let mut predicted = 0_u64;
    let mut absolute_error = 0_u64;
    let (mut both, mut missed, mut false_positive, mut neither) =
        (0_usize, 0_usize, 0_usize, 0_usize);
    let (mut earlier, mut same, mut later) = (0_usize, 0_usize, 0_usize);
    let mut live = 0_usize;
    let mut exact_positive = 0_usize;
    for row in rows.iter().filter(|r| r.excluded.is_none()) {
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
    if scored == 0 {
        return Err("no eligible resting orders to score".into());
    }
    Ok(json!({
        "scored": scored, "excluded_crossing": rows.len() - scored, "live_at_end": live,
        "orders": {"both_filled": both, "recorded_only": missed, "predicted_only": false_positive,
                   "neither": neither, "equal_positive_lots": exact_positive},
        "lots": {"recorded": recorded, "predicted": predicted, "sum_absolute_error": absolute_error},
        "first_fill": {"compared": both, "twin_earlier": earlier, "same_block": same, "twin_later": later}
    }))
}

pub(super) fn run(args: &[String]) -> Result<bool, String> {
    let [dir, coin, decimals] = args else {
        return Err("expected holdout DIR COIN SZ_DECIMALS".into());
    };
    let decimals = decimals
        .parse::<u32>()
        .ok()
        .filter(|&d| d <= 6)
        .ok_or("szDecimals must be 0 through 6")?;
    let market = Market::perp(coin, decimals);
    let w = Window::default();
    let files = NodeDir::new(dir, dir).files(w).map_err(|e| e.to_string())?;
    if files.statuses.is_empty() {
        return Err("holdout needs recorded order statuses".into());
    }
    let Loaded::Node { data, checkpoints } = files.load(&market, w).map_err(|e| e.to_string())?
    else {
        return Err("expected node recording".into());
    };
    let (verified, report) = verified_replay(&data, &checkpoints, ReplayConfig::default())
        .map_err(|_| "node recording failed checkpoint verification")?;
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
        replay: replay.config(),
    };
    let rows = fidelity::holdout_with(replay.book(), events, &candidates.eligible, &options)
        .map_err(|_| "could not replay held-out orders")?;
    if rows.len() != candidates.eligible.len() {
        return Err("incomplete holdout".into());
    }
    let result = json!({
        "schema": 1, "coin": coin, "sz_decimals": decimals,
        "window": {"seed_height": checkpoints[0].height, "verified_to": report.verified_to,
                   "checkpoints_checked": report.checkpoints_checked, "blocks": report.blocks,
                   "paid_taker_blocks": data.paid_taker_blocks.len(), "adds_tif_guessed": report.adds_tif_guessed},
        "coverage": {"distinct_added": added, "eligible": rows.len(),
                     "within_one_block": candidates.within_one_block.len(),
                     "other_ineligible": added - rows.len() - candidates.within_one_block.len()},
        "outcomes": score(&rows)?,
        "scope": "Recorded lifetimes, maker lots and coin-active first-fill blocks. Live orders stop at window end. Results describe this window only."
    });
    println!("{result}");
    Ok(true)
}
