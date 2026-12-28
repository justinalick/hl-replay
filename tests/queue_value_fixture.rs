//! M14 queue-value twins on the committed fixture.

use hyperghost::queue_value::{self, Config, Twin};

#[allow(missing_docs, dead_code)]
mod common;

const HOUR: u64 = 3_600_000_000_000;

/// The fixture's 180 s with the plan's spacing, and instants stopping 60 s
/// before its end so every horizon is reached.
fn twins() -> (Config, Vec<Twin>) {
    let j = common::load().reconciled();
    // The fixture opens with a block just before 00:00 UTC.
    let start = j.events[0].ts_ns.div_ceil(HOUR) * HOUR;
    let mut cfg = Config::plan(start);
    cfg.last_ns = 110_000_000_000;
    let twins = queue_value::run(j.seeded_book().unwrap(), &j.events, &cfg).unwrap();
    (cfg, twins)
}

#[test]
fn every_instant_has_twins_on_both_sides_and_every_mid() {
    let (cfg, twins) = twins();
    let instants: std::collections::BTreeSet<u64> = twins.iter().map(|t| t.instant_ns).collect();
    assert_eq!(instants.len(), 12, "0 to 110 s every 10 s");
    for t in &twins {
        assert_eq!(t.mids.len(), cfg.horizons_ns.len());
        assert!(t.mids.iter().all(Option::is_some), "{t:?}");
        assert!(t.ahead <= t.total);
        if t.back {
            assert_eq!(t.ahead, t.total);
        }
    }
    let backs = twins.iter().filter(|t| t.back).count();
    assert_eq!(backs, 24, "one back twin per side and instant");
    assert_eq!(twins.iter().map(|t| t.anomalies).sum::<u64>(), 0);
    println!(
        "{} twins, {} filled by 60 s",
        twins.len(),
        twins.iter().filter(|t| t.filled_by(&cfg, 2)).count()
    );
}

/// Under FIFO a twin fills no later than any twin behind it in the same
/// queue: trades reach the front first, and a print through the price or a
/// crossing taker fills them all at once.
#[test]
fn a_place_further_forward_never_fills_later() {
    let (_, twins) = twins();
    let key = |t: &Twin| (t.instant_ns, t.side == hyperghost::Side::Bid);
    let mut checked = 0;
    for a in &twins {
        for b in &twins {
            if key(a) == key(b) && a.ahead < b.ahead {
                let (fa, fb) = (a.fill_ns.unwrap_or(u64::MAX), b.fill_ns.unwrap_or(u64::MAX));
                assert!(fa <= fb, "{a:?} fills after {b:?}");
                checked += 1;
            }
        }
    }
    assert!(checked > 1000, "{checked}");
}

/// Pin the exhaustive dispatch results for overlapping samples, including
/// expiration while the same price can still have younger twins.
#[test]
fn dense_schedule_matches_exhaustive_dispatch() {
    let j = common::load().reconciled();
    let mut cfg = Config::plan(j.events[0].ts_ns.div_ceil(HOUR) * HOUR);
    cfg.every_ns = 1_000_000_000;
    cfg.last_ns = 110_000_000_000;
    let (twins, placements) =
        queue_value::run_with_schedule(j.seeded_book().unwrap(), &j.events, &cfg).unwrap();
    assert_eq!(placements.len(), 111);
    assert_eq!(twins.len(), 3300);
    let fills = twins.iter().filter_map(|t| t.fill_ns);
    assert_eq!(fills.clone().count(), 2816);
    assert_eq!(fills.sum::<u64>(), 190_303_542_225_227);
    assert!(
        twins
            .iter()
            .all(|t| t.anomalies == 0 && t.mids.iter().all(Option::is_some))
    );
}
