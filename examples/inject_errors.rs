//! Fault injection: which input errors does the verification catch?
//!
//! Each trial corrupts one record of the input and runs the whole check on
//! the result: join, reconciliation, queue model. A trial is missed when
//! all three pass. The errors come in three groups: in the diff stream
//! alone, in the diff stream and the trade file together (the two then
//! agree, so only the statuses and the book invariants can notice), and in
//! the trade file alone.
//!
//! ```text
//! cargo run --release --example inject_errors -- \
//!     tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz \
//!     tests/fixtures/oxford/btc_20251201_00_order_statuses.bin.gz \
//!     tests/fixtures/oxford/btc_20251201_00_trades.jsonl.gz BTC 400
//! ```
//!
//! Sites are drawn without replacement from a fixed seed, so a run repeats
//! exactly. The fixture's results are in DESIGN.md section 6.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::ExitCode;

use hyperghost::oxford::{self, DiffKind, RawDiff, StatusRecord, Trade, diff::parse_diffs};
use hyperghost::reconcile::replay_oxford;
use hyperghost::sim::validate_queue_model;
use hyperghost::{Class, Event, EventKind, Px, RemoveReason, Scale, Sz};

/// The three input files, parsed.
struct Input {
    diffs: Vec<RawDiff>,
    statuses: Vec<StatusRecord>,
    trades: Vec<Trade>,
    scale: Scale,
}

/// A copy of the two files an error can touch. The statuses never change.
struct Mutant {
    diffs: Vec<RawDiff>,
    trades: Vec<Trade>,
}

/// Where an error goes: a diff and, for the errors that need them, a second
/// diff, the trades behind the two, and the time of the block before.
#[derive(Clone, Copy, Default)]
struct Site {
    at: usize,
    other: usize,
    trade: usize,
    other_trade: usize,
    prev_ts: u64,
}

/// One kind of error and every place it can go.
struct Case {
    name: &'static str,
    sites: Vec<Site>,
    apply: fn(&mut Mutant, &Site),
}

fn drop_diff(m: &mut Mutant, s: &Site) {
    m.diffs.remove(s.at);
}

fn halve_add(m: &mut Mutant, s: &Site) {
    if let DiffKind::New { sz, insert_before } = m.diffs[s.at].kind {
        m.diffs[s.at].kind = DiffKind::New {
            sz: Sz(sz.0 / 2),
            insert_before,
        };
    }
}

fn shift_price(m: &mut Mutant, s: &Site) {
    m.diffs[s.at].px = Px(m.diffs[s.at].px.0 + 1);
}

/// Change the size a fill leaves, which changes the size it trades.
fn leave(m: &mut Mutant, at: usize, more: bool) {
    if let DiffKind::Update { orig, new } = m.diffs[at].kind {
        let new = Sz(if more { new.0 + 1 } else { new.0 - 1 });
        m.diffs[at].kind = DiffKind::Update { orig, new };
    }
}

fn shrink_fill(m: &mut Mutant, s: &Site) {
    leave(m, s.at, true);
}

fn grow_fill(m: &mut Mutant, s: &Site) {
    leave(m, s.at, false);
}

fn swap_diffs(m: &mut Mutant, s: &Site) {
    m.diffs.swap(s.at, s.other);
}

fn drop_both(m: &mut Mutant, s: &Site) {
    m.diffs.remove(s.at);
    m.trades.remove(s.trade);
}

fn shrink_both(m: &mut Mutant, s: &Site) {
    leave(m, s.at, true);
    m.trades[s.trade].sz.0 -= 1;
}

fn grow_both(m: &mut Mutant, s: &Site) {
    leave(m, s.at, false);
    m.trades[s.trade].sz.0 += 1;
}

fn swap_both(m: &mut Mutant, s: &Site) {
    m.diffs.swap(s.at, s.other);
    m.trades.swap(s.trade, s.other_trade);
}

fn drop_trade(m: &mut Mutant, s: &Site) {
    m.trades.remove(s.trade);
}

fn predate_trade(m: &mut Mutant, s: &Site) {
    m.trades[s.trade].ts_ns = s.prev_ts;
}

/// The places each kind of error can go, by the kind of diff.
#[derive(Default)]
struct Sites {
    post_only_adds: Vec<Site>,
    other_adds: Vec<Site>,
    /// Adds of orders that never trade and leave the book in the window.
    other_adds_untraded: Vec<Site>,
    cancels: Vec<Site>,
    fill_removes: Vec<Site>,
    fills: Vec<Site>,
    /// Fills that are not the last of their order.
    earlier_fills: Vec<Site>,
    emptying_fills: Vec<Site>,
    last_partial_fills: Vec<Site>,
    /// Fills of two units or more, and fills that leave size.
    shrinkable: Vec<Site>,
    growable: Vec<Site>,
    /// Fills that are the first event of their block.
    block_openers: Vec<Site>,
    /// Two adds, and two fills of different orders, next to each other in
    /// one queue and one block.
    add_pairs: Vec<Site>,
    fill_pairs: Vec<Site>,
}

impl Sites {
    fn new(events: &[Event]) -> Self {
        let mut last_cut: HashMap<u64, usize> = HashMap::new();
        let mut last_event: HashMap<u64, usize> = HashMap::new();
        for (i, e) in events.iter().enumerate() {
            if matches!(e.kind, EventKind::Fill { .. } | EventKind::Resize { .. }) {
                last_cut.insert(e.oid, i);
            }
            last_event.insert(e.oid, i);
        }
        let mut s = Self::default();
        let mut trade = 0;
        // The last add and the last fill of each queue in each block.
        let mut last_add: HashMap<(bool, i64, u64), usize> = HashMap::new();
        let mut last_fill: HashMap<(bool, i64, u64), (usize, usize)> = HashMap::new();
        for (i, e) in events.iter().enumerate() {
            let queue = (e.side == hyperghost::Side::Bid, e.px.0, e.ts_ns);
            let mut site = Site {
                at: i,
                prev_ts: if i > 0 { events[i - 1].ts_ns } else { 0 },
                ..Site::default()
            };
            match e.kind {
                EventKind::Add { sz, .. } => {
                    if let Some(p) = last_add.insert(queue, i) {
                        s.add_pairs.push(Site { other: p, ..site });
                    }
                    if sz.0 < 2 {
                        continue; // half of it would be no order at all
                    }
                    if e.class == Class::Maker {
                        s.post_only_adds.push(site);
                    } else {
                        s.other_adds.push(site);
                        if !last_cut.contains_key(&e.oid) && last_event[&e.oid] > i {
                            s.other_adds_untraded.push(site);
                        }
                    }
                }
                EventKind::Fill { before, after } => {
                    site.trade = trade;
                    trade += 1;
                    s.fills.push(site);
                    if i > 0 && site.prev_ts != e.ts_ns {
                        s.block_openers.push(site);
                    }
                    if last_cut[&e.oid] != i {
                        s.earlier_fills.push(site);
                    } else if after.0 == 0 {
                        s.emptying_fills.push(site);
                    } else {
                        s.last_partial_fills.push(site);
                    }
                    if after.0 + 1 < before.0 {
                        s.shrinkable.push(site);
                    }
                    if after.0 > 0 {
                        s.growable.push(site);
                    }
                    if let Some((p, p_trade)) = last_fill.insert(queue, (i, site.trade)) {
                        if events[p].oid != e.oid {
                            s.fill_pairs.push(Site {
                                other: p,
                                other_trade: p_trade,
                                ..site
                            });
                        }
                    }
                }
                EventKind::Resize { .. } => {}
                EventKind::Remove { reason } => {
                    if reason == RemoveReason::Fill {
                        s.fill_removes.push(site);
                    } else {
                        s.cancels.push(site);
                    }
                }
            }
        }
        s
    }

    #[allow(clippy::too_many_lines)] // one table
    fn cases(self) -> Vec<Case> {
        let case = |name, sites: &Vec<Site>, apply| Case {
            name,
            sites: sites.clone(),
            apply,
        };
        vec![
            case(
                "diffs: drop the add of a post-only order",
                &self.post_only_adds,
                drop_diff,
            ),
            case(
                "diffs: drop the add of an order that is not post-only",
                &self.other_adds,
                drop_diff,
            ),
            case(
                "diffs: halve the add of a post-only order",
                &self.post_only_adds,
                halve_add,
            ),
            case(
                "diffs: halve the add of an order that is not post-only",
                &self.other_adds,
                halve_add,
            ),
            case(
                "diffs: halve the add of such an order that never trades",
                &self.other_adds_untraded,
                halve_add,
            ),
            case(
                "diffs: move the add of a post-only order by one price unit",
                &self.post_only_adds,
                shift_price,
            ),
            case(
                "diffs: drop the remove of a cancel",
                &self.cancels,
                drop_diff,
            ),
            case(
                "diffs: drop the remove of a filled order",
                &self.fill_removes,
                drop_diff,
            ),
            case(
                "diffs: drop a fill that is not its order's last",
                &self.earlier_fills,
                drop_diff,
            ),
            case(
                "diffs: drop the fill that empties an order",
                &self.emptying_fills,
                drop_diff,
            ),
            case(
                "diffs: drop an order's last partial fill",
                &self.last_partial_fills,
                drop_diff,
            ),
            case(
                "diffs: make a fill one unit smaller",
                &self.shrinkable,
                shrink_fill,
            ),
            case(
                "diffs: make a fill one unit bigger",
                &self.growable,
                grow_fill,
            ),
            case(
                "diffs: swap two adds of one queue and block",
                &self.add_pairs,
                swap_diffs,
            ),
            case(
                "diffs: swap two fills of one queue and block",
                &self.fill_pairs,
                swap_diffs,
            ),
            case(
                "diffs and trades: drop a fill that is not its order's last",
                &self.earlier_fills,
                drop_both,
            ),
            case(
                "diffs and trades: drop the fill that empties an order",
                &self.emptying_fills,
                drop_both,
            ),
            case(
                "diffs and trades: drop an order's last partial fill",
                &self.last_partial_fills,
                drop_both,
            ),
            case(
                "diffs and trades: make a fill one unit smaller",
                &self.shrinkable,
                shrink_both,
            ),
            case(
                "diffs and trades: make a fill one unit bigger",
                &self.growable,
                grow_both,
            ),
            case(
                "diffs and trades: swap two fills of one queue and block",
                &self.fill_pairs,
                swap_both,
            ),
            case("trades: drop a trade", &self.fills, drop_trade),
            case(
                "trades: date the first trade of a block one block early",
                &self.block_openers,
                predate_trade,
            ),
        ]
    }
}

/// The check that fails on these inputs, or `None` when all of them pass.
fn caught_by(input: &Input, m: &Mutant) -> Option<String> {
    let joined = oxford::join(&m.diffs, &input.statuses, &m.trades, input.scale);
    if let Err(v) = replay_oxford(&joined, &input.statuses, input.scale) {
        return Some(v.check.to_owned());
    }
    let queue_model = joined
        .seeded_book()
        .and_then(|book| validate_queue_model(&book, &joined.events));
    match queue_model {
        Ok(v) if v.mismatch_count == 0 && v.anomalies == 0 => None,
        _ => Some("queue model".to_owned()),
    }
}

/// xorshift64*: enough to draw sites, and the same on every platform.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let x = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D);
        usize::try_from(x % n as u64).expect("less than n")
    }

    /// Up to `n` of the sites, without replacement.
    fn draw(&mut self, sites: &[Site], n: usize) -> Vec<Site> {
        let mut pool = sites.to_vec();
        (0..n.min(sites.len()))
            .map(|_| {
                let k = self.below(pool.len());
                pool.swap_remove(k)
            })
            .collect()
    }
}

/// What is known about the orders, to say what a missed error sat on.
struct Orders<'a> {
    input: &'a Input,
    events: &'a [Event],
    /// The first status of each order.
    status: HashMap<u64, &'a StatusRecord>,
    /// The first and the last event of each order.
    span: HashMap<u64, (usize, usize)>,
}

impl<'a> Orders<'a> {
    fn new(input: &'a Input, events: &'a [Event]) -> Self {
        let mut status = HashMap::new();
        for r in &input.statuses {
            status.entry(r.oid).or_insert(r);
        }
        let mut span = HashMap::new();
        for (i, e) in events.iter().enumerate() {
            span.entry(e.oid).or_insert((i, i)).1 = i;
        }
        Self {
            input,
            events,
            status,
            span,
        }
    }

    /// The record at a site, in words. No ids.
    fn describe(&self, s: &Site) -> String {
        let e = &self.events[s.at];
        let (first, last) = self.span[&e.oid];
        let kind = match e.kind {
            EventKind::Add { .. } => "add",
            EventKind::Fill { after, .. } if after.0 == 0 => "fill that empties the order",
            EventKind::Fill { .. } => "fill that leaves the order resting",
            EventKind::Resize { .. } => "resize",
            EventKind::Remove { .. } => "remove",
        };
        let mut what = match self.status.get(&e.oid) {
            None => "no status".to_owned(),
            Some(r) => {
                let tif = match r.tif_id {
                    0 => "post-only",
                    1 => "GTC",
                    2 => "IOC",
                    _ => "other",
                };
                let reduce = if r.reduce_only { ", reduce-only" } else { "" };
                format!("{tif}{reduce}")
            }
        };
        if !matches!(self.events[first].kind, EventKind::Add { .. }) {
            what += ", placed before the data";
        }
        what += match (s.at == first, s.at == last) {
            (true, true) => ", the order's only event",
            (true, false) => ", the order's first event",
            (false, true) => ", the order's last event",
            (false, false) => "",
        };
        if matches!(e.kind, EventKind::Fill { .. }) {
            let t = &self.input.trades[s.trade];
            what += if t.taker_twap {
                ", taken by a TWAP slice"
            } else if self.status.get(&t.taker_oid).is_some_and(|r| r.reduce_only) {
                ", taken by a reduce-only order"
            } else {
                ", taken by an order"
            };
        }
        format!("{kind} ({what})")
    }
}

fn run(input: &Input, trials: usize) -> Result<(), String> {
    let clean = Mutant {
        diffs: input.diffs.clone(),
        trades: input.trades.clone(),
    };
    if let Some(check) = caught_by(input, &clean) {
        return Err(format!("the unmodified input fails: {check}"));
    }
    let joined = oxford::join(&input.diffs, &input.statuses, &input.trades, input.scale);
    let events = &joined.events;
    let orders = Orders::new(input, events);
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut never_missed = 0;
    let cases = Sites::new(events).cases();
    for case in &cases {
        let picked = rng.draw(&case.sites, trials);
        let per_thread = picked.len().div_ceil(threads).max(1);
        let verdicts: Vec<Option<String>> = std::thread::scope(|scope| {
            let workers: Vec<_> = picked
                .chunks(per_thread)
                .map(|chunk| {
                    scope.spawn(move || {
                        let one = |s: &Site| {
                            let mut m = Mutant {
                                diffs: input.diffs.clone(),
                                trades: input.trades.clone(),
                            };
                            (case.apply)(&mut m, s);
                            caught_by(input, &m)
                        };
                        chunk.iter().map(one).collect::<Vec<_>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|w| w.join().expect("a trial panicked"))
                .collect()
        });
        let mut caught: BTreeMap<&str, usize> = BTreeMap::new();
        let mut missed: BTreeMap<String, usize> = BTreeMap::new();
        for (verdict, site) in verdicts.iter().zip(&picked) {
            if let Some(check) = verdict {
                *caught.entry(check).or_default() += 1;
            } else {
                *missed.entry(orders.describe(site)).or_default() += 1;
            }
        }
        let n_missed: usize = missed.values().sum();
        never_missed += usize::from(n_missed == 0);
        // Tenths of a percent, rounded to nearest.
        let tenths = (n_missed * 2000 + picked.len()) / (2 * picked.len().max(1));
        println!(
            "\n{}\n  {} sites, {} trials, {} missed ({}.{}%)",
            case.name,
            case.sites.len(),
            picked.len(),
            n_missed,
            tenths / 10,
            tenths % 10
        );
        for (what, n) in &missed {
            println!("  {n:>6}  MISSED: {what}");
        }
        for (check, n) in &caught {
            println!("  {n:>6}  {check}");
        }
    }
    println!(
        "\n{never_missed} of {} kinds of error were caught in every trial",
        cases.len()
    );
    Ok(())
}

fn load(
    diffs: &Path,
    statuses: &Path,
    trades: &Path,
    coin: &str,
) -> Result<Input, Box<dyn std::error::Error>> {
    let scale = Scale::for_coin(coin).ok_or_else(|| format!("unknown coin {coin}"))?;
    Ok(Input {
        diffs: parse_diffs(&oxford::read_gz(diffs)?, coin, scale)?,
        statuses: oxford::parse_statuses(&oxford::read_gz(statuses)?)?,
        trades: oxford::parse_trades(&oxford::read_gz(trades)?, coin, scale)?,
        scale,
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (files, trials) = match args.as_slice() {
        [d, s, t, coin] => ([d, s, t, coin], Ok(100)),
        [d, s, t, coin, n] => ([d, s, t, coin], n.parse::<usize>()),
        _ => {
            eprintln!(
                "usage: inject_errors <book_diffs.jsonl.gz> <order_statuses.bin.gz> <trades.jsonl.gz> <COIN> [trials per kind of error, default 100]"
            );
            return ExitCode::FAILURE;
        }
    };
    let [diffs, statuses, trades, coin] = files;
    let Ok(trials) = trials else {
        eprintln!("error: the number of trials is not a number");
        return ExitCode::FAILURE;
    };
    let input = match load(
        Path::new(diffs),
        Path::new(statuses),
        Path::new(trades),
        coin,
    ) {
        Ok(input) => input,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    match run(&input, trials) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
