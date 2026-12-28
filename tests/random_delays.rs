//! Delays drawn per action, on the public SOL node fixture.

use std::collections::BTreeSet;
use std::num::NonZeroU64;

use hyperghost::delays::{Action, Delays, Sample};
use hyperghost::order_latency::{LatencyConfig, LogRow, measure, scan};
use hyperghost::replay::ReplayConfig;
use hyperghost::sim::{OrderId, SimConfig, SimFill, SimOrder, Simulator, Status, Tif};
use hyperghost::source::{Loaded, Market, NodeFiles, Source, Window};
use hyperghost::strategy::{Ctx, Runner, Strategy};
use hyperghost::{Side, Sz};

const NODE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/node");
const DIFFS: &str = "sol_1260150001_1260160000_node_raw_book_diffs.jsonl.gz";
const FILLS: &str = "sol_1260150001_1260160000_node_fills.jsonl.gz";

fn n(k: u64) -> NonZeroU64 {
    NonZeroU64::new(k).unwrap()
}

fn load() -> Loaded {
    NodeFiles {
        diffs: vec![format!("{NODE}/{DIFFS}").into()],
        fills: vec![format!("{NODE}/{FILLS}").into()],
        statuses: vec![],
        checkpoints: vec![
            format!("{NODE}/sol_1260150000_l4_checkpoint.json.gz").into(),
            format!("{NODE}/sol_1260160000_l4_checkpoint.json.gz").into(),
        ],
        heights: None,
    }
    .load(&Market::perp("SOL", 2), Window::default())
    .unwrap()
}

/// Uses every action: quotes both touches, moves them by cancel or modify,
/// and crosses now and then. Notes when each order was sent and checks that
/// the simulator does not tell it when a pending one lands.
#[derive(Default)]
struct Busy {
    calls: u64,
    /// Blocks done and last block time when each order was sent.
    sent: Vec<(u64, u64)>,
    /// (order, blocks done, last block time) of every cancel.
    cancels: Vec<(OrderId, u64, u64)>,
    /// Block in which an order was first seen canceled.
    gone: Vec<(OrderId, u64)>,
    hides: bool,
}

impl Strategy for Busy {
    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
        let b = *ctx.block().unwrap();
        let (done, ts) = (b.index + 1, b.ts_ns);
        self.calls += 1;
        for id in ctx.open_orders() {
            let o = ctx.order(id);
            if o.status == Status::Pending && self.hides {
                assert_eq!(o.live_block, u64::MAX);
            }
        }
        for &(id, ..) in &self.cancels {
            if ctx.order(id).status == Status::Canceled && !self.gone.iter().any(|g| g.0 == id) {
                self.gone.push((id, b.index));
            }
        }
        if self.calls % 40 != 1 {
            return;
        }
        let (Some(bid), Some(ask)) = (ctx.book().best_bid(), ctx.book().best_ask()) else {
            return;
        };
        let open: Vec<OrderId> = ctx
            .open_orders()
            .filter(|&id| ctx.order(id).status == Status::Resting)
            .collect();
        for (i, id) in open.into_iter().enumerate() {
            if i == 0 {
                let px = if ctx.order(id).side == Side::Bid {
                    bid
                } else {
                    ask
                };
                ctx.modify(id, px, Sz(100));
                self.sent.push((done, ts));
            } else {
                ctx.cancel(id);
                self.cancels.push((id, done, ts));
            }
        }
        ctx.submit(Side::Bid, bid, Sz(100), Tif::Alo);
        ctx.submit(Side::Ask, ask, Sz(100), Tif::Alo);
        self.sent.extend([(done, ts); 2]);
        if self.calls % 200 == 1 {
            ctx.submit(Side::Bid, ask, Sz(30), Tif::Ioc);
            self.sent.push((done, ts));
        }
    }
}

type Outcome = (Vec<SimOrder>, Vec<SimFill>);

fn run(l: &Loaded, latency: u64, delays: Option<(Delays, u64)>) -> (Outcome, Busy) {
    let cfg = SimConfig {
        latency: n(latency),
        ..SimConfig::default()
    };
    let w = l.verify(ReplayConfig::default()).unwrap();
    let mut sim = Simulator::verified(w, cfg);
    let hides = delays.is_some();
    if let Some((d, seed)) = delays {
        sim = sim.with_delays(d, seed);
    }
    let mut r = Runner::new(
        sim,
        Busy {
            hides,
            ..Busy::default()
        },
    );
    r.run().unwrap();
    let (sim, s) = r.into_parts();
    ((sim.orders().to_vec(), sim.fills().to_vec()), s)
}

/// 200 samples of each kind over 100 s: takers far slower, and everything
/// slow in the last fifth.
fn log() -> Vec<Sample> {
    let mut out = Vec::new();
    for i in 0..200u64 {
        let slow = if i >= 160 { 10 } else { 0 };
        for (action, base) in [
            (Action::Cancel, 1),
            (Action::PostOnly, 2),
            (Action::Taker, 7),
        ] {
            out.push(Sample {
                sent_ns: i * 500_000_000 + base,
                action,
                blocks: n(base + slow + i % 3),
            });
        }
    }
    out
}

fn drawn(run_ns: u64) -> Delays {
    Delays::measured(log(), n(run_ns), [None; 3]).unwrap()
}

#[test]
fn equal_constants_are_the_plain_latency() {
    let l = load();
    for k in [1, 4] {
        let ((mut orders, fills), _) = run(&l, 99, Some((Delays::fixed(n(k), n(k), n(k)), 7)));
        let (plain, _) = run(&l, k, None);
        assert!(plain.1.len() > 50, "{}", plain.1.len());
        // Orders the data ends before are the only difference.
        for (o, p) in orders.iter_mut().zip(&plain.0) {
            if o.status == Status::Pending {
                assert_eq!(o.live_block, u64::MAX);
                o.live_block = p.live_block;
            }
        }
        assert_eq!((orders, fills), plain, "latency {k}");
    }
}

/// Every order and cancel lands exactly the drawn number of blocks after it
/// was sent, whatever its kind.
#[test]
fn actions_land_when_the_draw_says() {
    let l = load();
    let d = drawn(20_000_000_000);
    let ((orders, _), s) = run(&l, 1, Some((d.clone(), 3)));
    assert_eq!(orders.len(), s.sent.len());
    let mut seen = [BTreeSet::new(), BTreeSet::new()];
    for (o, &(done, ts)) in orders.iter().zip(&s.sent) {
        let a = if o.tif == Tif::Alo {
            Action::PostOnly
        } else {
            Action::Taker
        };
        let drawn = d.draw(3, ts, a).get();
        if o.status == Status::Pending {
            continue;
        }
        assert_eq!(o.live_block, done + drawn - 1);
        seen[usize::from(a == Action::Taker)].insert(drawn);
    }
    assert!(seen.iter().all(|s| s.len() > 3), "{seen:?}");
    let mut checked = 0;
    for (id, at) in &s.gone {
        let mine: Vec<_> = s.cancels.iter().filter(|c| c.0 == *id).collect();
        let due = mine
            .iter()
            .map(|c| c.1 + d.draw(3, c.2, Action::Cancel).get() - 1)
            .min()
            .unwrap();
        // A modify may have canceled it first.
        if orders.iter().any(|o| o.replaces == Some(*id)) {
            continue;
        }
        assert_eq!(*at, due, "cancel of {id:?}");
        checked += 1;
    }
    assert!(checked > 20, "{checked}");
}

#[test]
fn a_seed_repeats_and_seeds_differ() {
    let l = load();
    let go = |seed| run(&l, 1, Some((drawn(20_000_000_000), seed))).0;
    let one = go(1);
    assert_eq!(one, go(1));
    assert_ne!(one.1, go(2).1);
}

/// A cancel that overtakes its order finds nothing, and the order rests.
#[test]
fn a_cancel_can_overtake_its_order() {
    let l = load();
    let w = l.verify(ReplayConfig::default()).unwrap();
    let mut sim = Simulator::verified(w, SimConfig::default())
        .with_delays(Delays::fixed(n(1), n(5), n(9)), 0);
    let bid = sim.book().best_bid().unwrap();
    let px = hyperghost::Px(bid.0 - 1000);
    let id = sim.submit(Side::Bid, px, Sz(100), Tif::Alo);
    sim.cancel(id);
    assert_eq!(sim.effective_block(), 0, "the earliest any action can land");
    for _ in 0..4 {
        sim.step().unwrap().unwrap();
        assert_eq!(sim.order(id).status, Status::Pending);
        assert!(sim.order(id).cancel_missed);
    }
    sim.step().unwrap().unwrap();
    assert_eq!(sim.order(id).status, Status::Resting);
    assert_eq!(sim.order(id).live_block, 4);
}

/// From an order log to delays: kinds told apart by the fills or the `tif`
/// column, each delay the one built into the log.
#[test]
fn a_measured_log_becomes_delays() {
    use std::io::BufRead;
    let mut written = Vec::new();
    let mut adds: Vec<(u64, usize)> = Vec::new();
    for (i, line) in hyperghost::node::open(format!("{NODE}/{DIFFS}"))
        .unwrap()
        .lines()
        .enumerate()
    {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        written.push(hyperghost::node::parse_time_ns(v["local_time"].as_str().unwrap()).unwrap());
        for e in v["events"].as_array().unwrap() {
            if i >= 10 && i % 50 == 0 && e["raw_book_diff"].get("new").is_some() {
                adds.push((e["oid"].as_u64().unwrap(), i));
            }
        }
    }
    let row = |&(oid, i): &(u64, usize), tif| LogRow {
        oid,
        sent_ns: written[i - 3] + 1,
        tif,
        ..LogRow::default()
    };
    let report = |tif: &dyn Fn(usize) -> Option<Tif>| {
        let log: Vec<LogRow> = adds
            .iter()
            .enumerate()
            .map(|(j, a)| row(a, tif(j)))
            .collect();
        let oids: std::collections::HashSet<u64> = log.iter().map(|r| r.oid).collect();
        let open = |f: &str| hyperghost::node::open(format!("{NODE}/{f}")).unwrap();
        let s = scan(open(DIFFS), Some(open(FILLS)), "SOL", &oids).unwrap();
        measure(&s, &log, LatencyConfig::default())
    };
    let r = report(&|_| None);
    let (alo, taker) = (r.by_action["alo"], r.by_action.get("taker"));
    assert_eq!(alo.measured, r.tif_assumed);
    assert_eq!(
        alo.measured + taker.map_or(0, |t| t.measured),
        r.place.measured
    );
    let e = r.delays(n(1), [None; 3]).unwrap_err();
    assert!(e.contains("cancel"), "{e}");

    let r = report(&|j| Some([Tif::Alo, Tif::Gtc, Tif::Ioc][j % 3]));
    assert_eq!(r.tif_assumed, 0);
    assert!(r.by_action["taker"].measured > r.by_action["alo"].measured);
    let d = r
        .delays(Delays::DEFAULT_RUN_NS, [Some(n(2)), None, None])
        .unwrap();
    assert_eq!(
        d.quantile(Action::PostOnly, 0.5).get(),
        r.by_action["alo"].p50
    );
    assert_eq!(
        d.quantile(Action::Taker, 0.9).get(),
        r.by_action["taker"].p90
    );
    assert!(r.to_text().contains("by action"));
}
