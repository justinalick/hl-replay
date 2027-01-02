//! A strategy runner on top of the simulator (ROADMAP.md M12), and fees.
//!
//! A [`Strategy`] is called once before the first block and once after every
//! block. It sees the historical book, the block, its own orders and the
//! fills since its last call, and acts through [`Ctx`]: submits, cancels and
//! modifies. Each action takes effect `latency` blocks later
//! ([`SimConfig::latency`](crate::sim::SimConfig)), so a strategy never acts
//! inside the block it reacted to.
//!
//! The runner adds nothing to the simulator: a strategy that does nothing
//! leaves the replay exactly as [`Replay`](crate::replay::Replay) runs it,
//! and every fill is the one [`Simulator`] would give the same calls made
//! by hand (`tests/strategy_fixture.rs` checks both on the fixture).
//!
//! [`Fees`] and [`Pnl`] turn the fills into profit, always reported both
//! gross and net of fees.

use crate::book::Book;
use crate::event::Side;
use crate::market::Market;
use crate::num::{Px, Scale, Sz};
use crate::replay::{Block, ReplayError};
use crate::sim::{Liquidity, OrderId, QueuePosition, SimCarry, SimFill, SimOrder, Simulator, Tif};

/// Fee rates as fractions of notional: `0.00015` is 1.5 basis points.
///
/// A negative maker rate is a rebate. Hyperliquid's rates depend on volume
/// tier, staking and referral, so there is no default schedule here;
/// [`Fees::ZERO`] is the gross case.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Fees {
    /// Rate on fills where the order was resting.
    pub maker: f64,
    /// Rate on fills where the order crossed on arrival.
    pub taker: f64,
}

impl Fees {
    /// No fees: net equals gross.
    pub const ZERO: Self = Self {
        maker: 0.0,
        taker: 0.0,
    };

    /// The rate for one side of a fill.
    pub fn rate(&self, liquidity: Liquidity) -> f64 {
        match liquidity {
            Liquidity::Maker => self.maker,
            Liquidity::Taker => self.taker,
        }
    }
}

/// Profit of a set of fills, in quote currency, gross and net of fees.
///
/// The open position is valued at a mark ([`Pnl::marked`]). Prices and sizes are exact
/// integers until this point; only the conversion to quote currency uses
/// floating point.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Pnl {
    /// Net position in lots: bought minus sold.
    pub position: i64,
    /// Cash from the fills: sells minus buys.
    pub cash: f64,
    /// Value of `position` at the mark.
    pub inventory: f64,
    /// Fees paid; negative when rebates exceed fees. On a HIP-3 market
    /// this includes the deployer's share ([`Self::deployer_fees`]).
    pub fees: f64,
    /// The part of [`Self::fees`] that goes to a HIP-3 market's deployer
    /// ([`Market::fees`]); zero on the main dex and in
    /// [`Self::of_fills`].
    pub deployer_fees: f64,
    /// Notional filled as maker.
    pub maker_notional: f64,
    /// Notional filled as taker.
    pub taker_notional: f64,
    /// Number of fills.
    pub fills: u64,
}

impl Pnl {
    /// Profit before fees: cash plus inventory at the mark.
    pub fn gross(&self) -> f64 {
        self.cash + self.inventory
    }

    /// Profit after fees.
    pub fn net(&self) -> f64 {
        self.gross() - self.fees
    }

    /// Profit of `fills`, with the open position not yet valued
    /// (`inventory` is zero until [`Self::marked`]). `side_of` gives the side
    /// of each fill's order. This retains floating-point propagation of
    /// nonfinite fees. Use [`Self::try_of_fills`] for checked reporting.
    ///
    /// # Panics
    ///
    /// Panics if the position leaves the `i64` range.
    pub fn of_fills<'f>(
        fills: impl IntoIterator<Item = &'f SimFill>,
        side_of: impl Fn(OrderId) -> Side,
        fees: Fees,
        scale: Scale,
    ) -> Self {
        let divisors = (pow10(scale.px_decimals), pow10(scale.sz_decimals));
        let mut p = Self::default();
        for f in fills {
            p = p
                .with_fill(f, side_of(f.id), fees, None, divisors)
                .expect("fill count and position fit");
        }
        p
    }

    /// Checked version of [`Self::of_fills`], including checks at each
    /// intermediate fill. Placement fees and inventory marks are separate.
    ///
    /// # Errors
    ///
    /// Returns an error for nonfinite rates, scale divisors or accounting
    /// totals, or a position outside the signed lot range.
    pub fn try_of_fills<'f>(
        fills: impl IntoIterator<Item = &'f SimFill>,
        side_of: impl Fn(OrderId) -> Side,
        fees: Fees,
        scale: Scale,
    ) -> Result<Self, &'static str> {
        let divisors = checked_divisors(fees, scale)?;
        let mut p = Self::default();
        for f in fills {
            p = p
                .with_fill(f, side_of(f.id), fees, None, divisors)?
                .checked()?;
        }
        Ok(p)
    }

    /// Append a fill to an unmarked accumulator started with [`Self::default`].
    /// Use the same scale throughout. Mark a copy for each observation.
    ///
    /// # Errors
    ///
    /// As [`Self::try_of_fills`]. Also rejects a nonzero inventory mark or
    /// fill count overflow. On error the accumulator is unchanged.
    pub fn try_add_fill(
        &mut self,
        fill: &SimFill,
        side: Side,
        fees: Fees,
        scale: Scale,
    ) -> Result<(), &'static str> {
        if self.inventory != 0.0 {
            return Err("expected unmarked inventory");
        }
        let divisors = checked_divisors(fees, scale)?;
        *self = self
            .with_fill(fill, side, fees, None, divisors)?
            .checked()?;
        Ok(())
    }

    // Work on a copy so a failure after computing cash or fees is atomic.
    #[allow(clippy::cast_precision_loss)]
    fn with_fill(
        mut self,
        fill: &SimFill,
        side: Side,
        fees: Fees,
        deployer: Option<Fees>,
        (px_div, sz_div): (f64, f64),
    ) -> Result<Self, &'static str> {
        let lots = i128::from(fill.sz.0);
        let notional = fill.px.0 as f64 / px_div * (fill.sz.0 as f64 / sz_div);
        let delta = match side {
            Side::Bid => {
                self.cash -= notional;
                lots
            }
            Side::Ask => {
                self.cash += notional;
                -lots
            }
        };
        self.position = i64::try_from(i128::from(self.position) + delta)
            .map_err(|_| "position exceeds signed lot range")?;
        self.fees += notional * fees.rate(fill.liquidity);
        if let Some(rates) = deployer {
            self.deployer_fees += notional * rates.rate(fill.liquidity);
        }
        match fill.liquidity {
            Liquidity::Maker => self.maker_notional += notional,
            Liquidity::Taker => self.taker_notional += notional,
        }
        self.fills = self.fills.checked_add(1).ok_or("fill count overflow")?;
        Ok(self)
    }

    fn checked(self) -> Result<Self, &'static str> {
        // A nonfinite product necessarily leaves a nonfinite running total.
        if !self.fees.is_finite() || !self.deployer_fees.is_finite() {
            return Err("nonfinite fee total");
        }
        if !self.cash.is_finite()
            || !self.maker_notional.is_finite()
            || !self.taker_notional.is_finite()
            || !self.net().is_finite()
        {
            return Err("nonfinite fill accounting");
        }
        Ok(self)
    }

    /// Profit of `fills` on `market`, for a user whose normal fee rates are
    /// `base`: the market's HIP-3 deployer share is added to the fees and
    /// also reported on its own in [`Self::deployer_fees`]
    /// ([`Market::fees`]). The fill stream is consumed once.
    ///
    /// # Panics
    ///
    /// Panics if the position leaves the `i64` range.
    pub fn of_fills_on<'f>(
        fills: impl IntoIterator<Item = &'f SimFill>,
        side_of: impl Fn(OrderId) -> Side,
        base: Fees,
        market: &Market,
    ) -> Self {
        let split = market.fees(base);
        let divisors = (
            pow10(market.scale.px_decimals),
            pow10(market.scale.sz_decimals),
        );
        let mut p = Self {
            // Retain the identity of the previous floating-point sum.
            deployer_fees: -0.0,
            ..Self::default()
        };
        for fill in fills {
            p = p
                .with_fill(
                    fill,
                    side_of(fill.id),
                    split.total,
                    Some(split.deployer),
                    divisors,
                )
                .expect("fill count and position fit");
        }
        p
    }

    /// The same profit with the open position valued at `mark`.
    #[allow(clippy::cast_precision_loss)]
    #[must_use]
    pub fn marked(mut self, mark: Px, scale: Scale) -> Self {
        let px_div = pow10(scale.px_decimals);
        let sz_div = pow10(scale.sz_decimals);
        self.inventory = self.position as f64 / sz_div * (mark.0 as f64 / px_div);
        self
    }

    /// Value open inventory at the unrounded mid. Flat positions need no mid.
    #[allow(clippy::cast_precision_loss)]
    pub fn marked_at_mid(mut self, book: &Book, scale: Scale) -> Option<Self> {
        self.inventory = if self.position == 0 {
            0.0
        } else {
            self.position as f64 / pow10(scale.sz_decimals) * mid_price(book, scale)?
        };
        Some(self)
    }
}

fn checked_divisors(fees: Fees, scale: Scale) -> Result<(f64, f64), &'static str> {
    if !fees.maker.is_finite() || !fees.taker.is_finite() {
        return Err("fee rates must be finite");
    }
    if i64::from(scale.px_decimals.max(scale.sz_decimals)) > i64::from(f64::MAX_10_EXP) {
        return Err("nonfinite scale divisor");
    }
    Ok((pow10(scale.px_decimals), pow10(scale.sz_decimals)))
}

fn pow10(decimals: u32) -> f64 {
    10f64.powi(i32::try_from(decimals).expect("a scale has few decimals"))
}

/// The mid of the book, rounded down to a price unit. `None` unless both
/// sides have an order.
pub fn mid(book: &Book) -> Option<Px> {
    let (b, a) = (book.best_bid()?, book.best_ask()?);
    let ticks = (i128::from(b.0) + i128::from(a.0)).div_euclid(2);
    Some(Px(
        i64::try_from(ticks).expect("midpoint between i64 prices")
    ))
}

/// Midpoint in quote currency, retaining half price units for valuation.
#[allow(clippy::cast_precision_loss)]
pub fn mid_price(book: &Book, scale: Scale) -> Option<f64> {
    // Cancel opposite signs before conversion so the small remainder
    // survives even when neither operand fits exactly in a float.
    let twice_mid = i128::from(book.best_bid()?.0) + i128::from(book.best_ask()?.0);
    Some(twice_mid as f64 / 2.0 / pow10(scale.px_decimals))
}

/// What a strategy sees and does, once per call.
pub struct Ctx<'s, 'a> {
    sim: &'s mut Simulator<'a>,
    block: Option<Block>,
    new_from: usize,
}

impl Ctx<'_, '_> {
    /// The historical book after the block (before the first block: the
    /// seeded book).
    ///
    /// On Oxford data the seed orders in it were chosen by events later in
    /// the window: see [look-ahead in Oxford
    /// seeds](Strategy#look-ahead-in-oxford-seeds).
    pub fn book(&self) -> &Book {
        self.sim.book()
    }

    /// The block just applied. `None` in [`Strategy::on_start`].
    pub fn block(&self) -> Option<&Block> {
        self.block.as_ref()
    }

    /// Fills since the strategy's last call, in time order.
    pub fn new_fills(&self) -> &[SimFill] {
        &self.sim.fills()[self.new_from..]
    }

    /// Every fill so far.
    pub fn fills(&self) -> &[SimFill] {
        self.sim.fills()
    }

    /// One of the strategy's orders.
    ///
    /// # Panics
    ///
    /// Panics if `id` was not returned by this run.
    pub fn order(&self, id: OrderId) -> &SimOrder {
        self.sim.order(id)
    }

    /// Queue position of a resting order.
    ///
    /// On Oxford data the size ahead counts only orders the data shows,
    /// and seed orders among them are ones later events touch: see
    /// [look-ahead in Oxford seeds](Strategy#look-ahead-in-oxford-seeds).
    pub fn queue_position(&self, id: OrderId) -> Option<QueuePosition> {
        self.sim.queue_position(id)
    }

    /// Block in which an action taken now takes effect.
    pub fn effective_block(&self) -> u64 {
        self.sim.effective_block()
    }

    /// Submit an order ([`Simulator::submit`]).
    pub fn submit(&mut self, side: Side, px: Px, sz: Sz, tif: Tif) -> OrderId {
        self.sim.submit(side, px, sz, tif)
    }

    /// Cancel an order ([`Simulator::cancel`]).
    pub fn cancel(&mut self, id: OrderId) {
        self.sim.cancel(id);
    }

    /// Modify an order ([`Simulator::modify`]); returns the replacement.
    pub fn modify(&mut self, id: OrderId, px: Px, sz: Sz) -> OrderId {
        self.sim.modify(id, px, sz)
    }

    /// The event prefix applied so far, including the current block.
    /// The full replay is accessible outside callbacks via [`Runner::sim`].
    /// After [`Runner::resume`] it is the prefix of the current window's
    /// events only (earlier windows are no longer in memory), so a
    /// strategy that must act the same in one run and in segments should
    /// not count or index into it.
    ///
    /// Inside a callback, the prefix is reachable:
    ///
    /// ```
    /// use hyperghost::strategy::Ctx;
    /// fn peek(ctx: &Ctx<'_, '_>) {
    ///     let _ = ctx.events();
    /// }
    /// ```
    ///
    /// but the simulator, and with it the rest of the replay, is not
    /// (`Ctx` has no method `sim`). The example above compiles with the
    /// same import and signature, so this one fails only on the missing
    /// method (stable rustdoc does not check the error code):
    ///
    /// ```compile_fail,E0599
    /// use hyperghost::strategy::Ctx;
    /// fn peek(ctx: &Ctx<'_, '_>) {
    ///     let _ = ctx.sim().replay().events();
    /// }
    /// ```
    pub fn events(&self) -> &[crate::event::Event] {
        let replay = self.sim.replay();
        &replay.events()[..replay.position()]
    }

    /// All hypothetical orders submitted so far.
    pub fn orders(&self) -> &[SimOrder] {
        self.sim.orders()
    }

    /// Resting and pending orders, as in [`Simulator::open_orders`].
    pub fn open_orders(&self) -> impl Iterator<Item = OrderId> + '_ {
        self.sim.open_orders()
    }
}

/// A trading strategy driven by the replay.
///
/// # Look-ahead in Oxford seeds
///
/// On Oxford data the seed book holds only the orders resting before the
/// window that some event inside the window later touches: a fill, a
/// cancel or a resize ([`mod@crate::oxford::join`]). The book, the best prices
/// and sizes and the queue ahead that a strategy sees are therefore
/// conditioned on future events. A seed order still showing its seed size
/// at a block is certain to be touched (filled, resized or cancelled)
/// later in the window, and an order that rested before the window and is
/// not shown stayed untouched to its end. A strategy can exploit this
/// without meaning to, for example by preferring levels made of untouched
/// seed orders, which are certain to trade, shrink or move.
///
/// Node data has no such selection: its seed is a checkpoint that lists
/// every resting order. Use node data for strategy research. On
/// Oxford data the missing orders do not make resting orders fill too often
/// (docs/fidelity.md, "Invisible queue"), but a strategy that reads the
/// book can still pick up this selection.
pub trait Strategy {
    /// Called once before the first block, on the seeded book.
    fn on_start(&mut self, _ctx: &mut Ctx<'_, '_>) {}

    /// Called after every block.
    fn on_block(&mut self, ctx: &mut Ctx<'_, '_>);
}

/// A strategy that never acts.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoOp;

impl Strategy for NoOp {
    fn on_block(&mut self, _ctx: &mut Ctx<'_, '_>) {}
}

/// Runs a [`Strategy`] over a [`Simulator`].
#[derive(Debug)]
pub struct Runner<'a, S> {
    sim: Simulator<'a>,
    strategy: S,
    started: bool,
    seen: usize,
}

impl<'a, S: Strategy> Runner<'a, S> {
    /// Wrap a simulator that has not stepped yet.
    pub fn new(sim: Simulator<'a>, strategy: S) -> Self {
        Self {
            sim,
            strategy,
            started: false,
            seen: 0,
        }
    }

    fn call(&mut self, block: Option<Block>) {
        let mut ctx = Ctx {
            sim: &mut self.sim,
            block,
            new_from: self.seen,
        };
        match block {
            None => self.strategy.on_start(&mut ctx),
            Some(_) => self.strategy.on_block(&mut ctx),
        }
        self.seen = self.sim.fills().len();
    }

    /// Apply the next block, then call the strategy. The first call also
    /// calls [`Strategy::on_start`] before the block. `None` at the end of
    /// input and after the first error.
    pub fn step(&mut self) -> Option<Result<Block, ReplayError>> {
        if !self.started {
            self.started = true;
            self.call(None);
        }
        let block = self.sim.step()?;
        if let Ok(b) = block {
            self.call(Some(b));
        }
        Some(block)
    }

    /// Run to the end. Returns the number of blocks applied.
    ///
    /// # Errors
    ///
    /// Returns the first [`ReplayError`], including an earlier failed step.
    pub fn run(&mut self) -> Result<u64, ReplayError> {
        self.sim.replay().check_failure()?;
        while let Some(b) = self.step() {
            b?;
        }
        Ok(self.sim.replay().blocks_done())
    }

    /// The simulator.
    pub fn sim(&self) -> &Simulator<'a> {
        &self.sim
    }

    /// The strategy.
    pub fn strategy(&self) -> &S {
        &self.strategy
    }

    /// Profit of every fill so far, marked at [`mid_price`].
    /// `None` when the book has no mid and the position is open. `fees`
    /// includes the priority fees the simulator's orders paid, as Python's
    /// `simulate` reports them: post-only orders at placement, filled or not
    /// ([`Simulator::alo_priority_fees`]), and IOC orders on what they
    /// filled ([`Simulator::taker_priority_fees`]).
    ///
    /// # Panics
    ///
    /// If a position leaves the signed lot range or raw priority fees
    /// overflow. For checked accounting, use [`Pnl::try_of_fills`],
    /// [`Simulator::try_alo_priority_fees`] and
    /// [`Simulator::taker_priority_fees`].
    #[allow(clippy::cast_precision_loss)]
    pub fn pnl(&self, fees: Fees, scale: Scale) -> Option<Pnl> {
        let mut p = Pnl::of_fills(self.sim.fills(), |id| self.sim.order(id).side, fees, scale);
        let div = pow10(scale.px_decimals)
            * pow10(scale.sz_decimals)
            * crate::priority::RATE_DENOM as f64;
        let taker = self
            .sim
            .taker_priority_fees()
            .expect("taker priority fee overflow");
        p.fees += self.sim.alo_priority_fees() as f64 / div + taker as f64 / div;
        p.marked_at_mid(self.sim.book(), scale)
    }

    /// Take the simulator and the strategy back.
    pub fn into_parts(self) -> (Simulator<'a>, S) {
        (self.sim, self.strategy)
    }

    /// Hand a finished run on to the next window's events
    /// ([`Simulator::suspend`]); the strategy keeps its state and is not
    /// started again. Gives the runner back while events are left or after
    /// an error.
    ///
    /// # Errors
    ///
    /// The runner itself, unchanged and boxed, when it cannot be suspended.
    pub fn suspend(self) -> Result<RunnerCarry<S>, Box<Self>> {
        let Self {
            sim,
            strategy,
            started,
            seen,
        } = self;
        let done = !sim.replay().failed_or_left();
        if !done {
            return Err(Box::new(Self {
                sim,
                strategy,
                started,
                seen,
            }));
        }
        Ok(RunnerCarry {
            sim: sim.suspend().expect("a finished replay suspends"),
            strategy,
            started,
            seen,
        })
    }

    /// Continue a suspended run over the events that follow it, which must
    /// start at a new block ([`crate::replay::Replay::resume`]). The
    /// strategy sees the same blocks and books as in one run;
    /// [`Ctx::events`] and [`crate::replay::Block`]'s event range restart
    /// at this window.
    pub fn resume(carry: RunnerCarry<S>, events: &'a [crate::event::Event]) -> Self {
        Self {
            sim: Simulator::resume(carry.sim, events),
            strategy: carry.strategy,
            started: carry.started,
            seen: carry.seen,
        }
    }
}

/// A [`Runner`] between two windows of events ([`Runner::suspend`]).
#[derive(Debug)]
pub struct RunnerCarry<S> {
    sim: SimCarry,
    strategy: S,
    started: bool,
    seen: usize,
}

impl<S> RunnerCarry<S> {
    /// The simulator part.
    pub fn sim(&self) -> &SimCarry {
        &self.sim
    }

    /// The simulator part, to add the next window's paid takers.
    pub fn sim_mut(&mut self) -> &mut SimCarry {
        &mut self.sim
    }

    /// The strategy.
    pub fn strategy(&self) -> &S {
        &self.strategy
    }

    /// The simulator part, dropping the strategy.
    pub fn into_sim(self) -> SimCarry {
        self.sim
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Class, Event, EventKind};
    use crate::replay::{Replay, ReplayConfig};
    use crate::sim::SimConfig;

    fn fill(id: u32, px: i64, sz: u64, liquidity: Liquidity) -> SimFill {
        SimFill {
            id: OrderId(id),
            block: 0,
            ts_ns: 0,
            px: Px(px),
            sz: Sz(sz),
            liquidity,
        }
    }

    #[test]
    fn pnl_is_gross_and_net_and_a_rebate_adds() {
        // BTC scale: price in units of 0.1, size in lots of 0.00001.
        let scale = Scale::perp(5);
        // Order 0 bought 1 BTC at 100 as maker, order 1 sold 0.4 at 110 as
        // taker. Position 0.6 BTC marked at 105.
        let fills = [
            fill(0, 1000, 100_000, Liquidity::Maker),
            fill(1, 1100, 40_000, Liquidity::Taker),
        ];
        let side = |id: OrderId| if id.0 == 0 { Side::Bid } else { Side::Ask };
        let fees = Fees {
            maker: -0.0001,
            taker: 0.0005,
        };
        let p = Pnl::of_fills(&fills, side, fees, scale).marked(Px(1050), scale);
        assert_eq!((p.position, p.fills), (60_000, 2));
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(close(p.cash, -100.0 + 44.0));
        assert!(close(p.inventory, 63.0));
        assert!(close(p.gross(), 7.0));
        // Rebate 0.01 on 100 of maker notional, fee 0.022 on 44 of taker.
        assert!(close(p.fees, -0.01 + 0.022));
        assert!(close(p.net(), 7.0 - 0.012));
        assert!(close(p.maker_notional, 100.0) && close(p.taker_notional, 44.0));
        let gross = Pnl::of_fills(&fills, side, Fees::ZERO, scale);
        assert!(close(gross.inventory, 0.0) && close(gross.gross(), -56.0));
        assert!(close(gross.net(), gross.gross()));
    }

    /// A paid IOC's priority fee is a cost of the run, as in Python's `pnl`.
    #[test]
    fn runner_pnl_charges_what_a_paid_ioc_owes() {
        struct Buy;
        impl Strategy for Buy {
            fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
                if ctx.orders().is_empty() {
                    ctx.submit(Side::Bid, Px(1000), Sz(100_000), crate::sim::Tif::Ioc);
                }
            }
        }
        let scale = Scale::perp(5);
        let event = |ts_ns, oid, side, px| Event {
            ts_ns,
            block: None,
            seq: oid,
            oid,
            side,
            px: Px(px),
            kind: EventKind::Add {
                sz: Sz(200_000),
                insert_before: None,
            },
            class: Class::Maker,
        };
        let t = crate::sim::PRIORITY_FEES_LIVE_NS;
        let events = [
            event(t, 1, Side::Ask, 1000),
            event(t + 1, 2, Side::Bid, 990),
        ];
        let replay = Replay::new(
            crate::book::Book::default(),
            &events,
            ReplayConfig::default(),
        );
        // 1 bp of the 100 USDC it fills.
        let sim =
            Simulator::unverified(replay, SimConfig::default()).with_taker_priority(10_000, []);
        let mut run = Runner::new(sim, Buy);
        run.run().unwrap();
        assert_eq!(run.sim().fills().len(), 1);
        let p = run.pnl(Fees::ZERO, scale).unwrap();
        assert!((p.fees - 0.01).abs() < 1e-12, "{}", p.fees);
        assert!((p.gross() - p.net() - 0.01).abs() < 1e-9);
    }

    #[test]
    fn checked_prefixes_match_terminal_accounting_with_rebates() {
        let fills = [
            fill(0, 1234, 49_999, Liquidity::Maker),
            fill(1, 1235, 78_901, Liquidity::Taker),
            fill(0, 1234, 28_902, Liquidity::Maker),
        ];
        let side = |id: OrderId| if id.0 == 0 { Side::Bid } else { Side::Ask };
        let fees = Fees {
            maker: -0.0001,
            taker: 0.0005,
        };
        let scale = Scale::perp(5);
        let mut running = Pnl::default();
        for (i, f) in fills.iter().enumerate() {
            running.try_add_fill(f, side(f.id), fees, scale).unwrap();
            let expected = Pnl::of_fills(&fills[..=i], side, fees, scale);
            assert_eq!(running, expected);
            assert_eq!(
                Pnl::try_of_fills(&fills[..=i], side, fees, scale),
                Ok(expected)
            );
        }
        assert_eq!(running.position, 0);
    }

    #[test]
    fn checked_fees_reject_nonfinite_products_and_sums_atomically() {
        let scale = Scale::perp(5);
        let f = fill(0, 1000, 100_000, Liquidity::Maker); // 100 quote
        let side = |_| Side::Bid;
        for rate in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let fees = Fees {
                maker: 0.,
                taker: rate,
            };
            assert!(Pnl::try_of_fills([], side, fees, scale).is_err());
        }
        for sign in [-1., 1.] {
            let fees = Fees {
                maker: sign * 1e308,
                taker: 0.,
            };
            assert!(Pnl::of_fills([&f], side, fees, scale).fees.is_infinite());
            assert!(Pnl::try_of_fills([&f], side, fees, scale).is_err());
            let fees = Fees {
                maker: sign * 1e306,
                taker: 0.,
            };
            let first = Pnl::try_of_fills([&f], side, fees, scale).unwrap();
            let mut running = first;
            assert!(running.try_add_fill(&f, Side::Ask, fees, scale).is_err());
            assert_eq!(running, first);
            assert!(Pnl::try_of_fills([&f, &f], side, fees, scale).is_err());
        }
    }

    #[test]
    fn checked_position_bounds_apply_to_the_result_not_the_fill() {
        let scale = Scale::perp(0);
        let mut p = Pnl::default();
        let add = |p: &mut Pnl, lots, side| {
            p.try_add_fill(&fill(0, 1, lots, Liquidity::Maker), side, Fees::ZERO, scale)
        };
        add(&mut p, 1 << 63, Side::Ask).unwrap();
        assert_eq!(p.position, i64::MIN);
        let low = p;
        assert!(add(&mut p, 1, Side::Ask).is_err());
        assert_eq!(p, low);
        add(&mut p, u64::MAX, Side::Bid).unwrap();
        assert_eq!(p.position, i64::MAX);
        let high = p;
        assert!(add(&mut p, 1, Side::Bid).is_err());
        assert_eq!(p, high);
    }

    #[test]
    fn checked_accounting_rejects_invalid_state_and_scale() {
        let f = fill(0, 1000, 1, Liquidity::Taker);
        let scale = Scale::perp(5);
        for mut p in [
            Pnl {
                fills: u64::MAX,
                ..Pnl::default()
            },
            Pnl {
                inventory: 1.,
                ..Pnl::default()
            },
            Pnl {
                cash: f64::MAX,
                fees: -f64::MAX,
                ..Pnl::default()
            },
        ] {
            let before = p;
            assert!(p.try_add_fill(&f, Side::Bid, Fees::ZERO, scale).is_err());
            assert_eq!(p, before);
        }
        let invalid = Scale {
            px_decimals: u32::MAX,
            ..scale
        };
        assert!(Pnl::try_of_fills([&f], |_| Side::Bid, Fees::ZERO, invalid).is_err());
    }

    #[test]
    fn valuation_preserves_a_half_tick_across_signed_extremes() {
        let mut book = Book::default();
        book.add(1, Side::Bid, Px(i64::MIN), Sz(1), None).unwrap();
        book.add(2, Side::Ask, Px(i64::MAX), Sz(1), None).unwrap();
        assert_eq!(mid_price(&book, Scale::perp(6)), Some(-0.5));
    }

    #[test]
    fn mid_floors_without_overflow_even_when_crossed() {
        for (bid, ask, expected) in [
            (i64::MIN, i64::MAX, -1),
            (i64::MAX, i64::MIN, -1),
            (2, 1, 1),
            (-3, -2, -3),
            (i64::MAX, i64::MAX, i64::MAX),
        ] {
            let mut book = Book::default();
            book.add(1, Side::Bid, Px(bid), Sz(1), None).unwrap();
            book.add(2, Side::Ask, Px(ask), Sz(1), None).unwrap();
            assert_eq!(mid(&book), Some(Px(expected)));
        }
    }

    #[test]
    fn hip3_pnl_reports_the_deployer_share_on_its_own_line() {
        let fills = [
            fill(0, 1000, 100_000, Liquidity::Maker),
            fill(1, 1100, 40_000, Liquidity::Taker),
        ];
        let side = |id: OrderId| if id.0 == 0 { Side::Bid } else { Side::Ask };
        let base = Fees {
            maker: 0.00015,
            taker: 0.00045,
        };
        let close = |a: f64, b: f64| (a - b).abs() < 1e-12;
        // Main dex: the same as of_fills, nothing to a deployer.
        let main = Market::perp("BTC", 5);
        let p = Pnl::of_fills_on(&fills, side, base, &main);
        assert_eq!(p, Pnl::of_fills(&fills, side, base, main.scale));
        assert!(close(p.deployer_fees, 0.0));
        // HIP-3 at scale 1: the user pays twice the normal fee, half to the
        // deployer. Notional 100 maker and 44 taker.
        let mut hip3 = Market::perp("xyz:BTC", 5);
        hip3.rules.deployer_fee_scale = 1.0;
        let p = Pnl::of_fills_on(&fills, side, base, &hip3);
        let normal = 100.0 * 0.00015 + 44.0 * 0.00045;
        assert!(close(p.fees, 2.0 * normal), "{p:?}");
        assert!(close(p.deployer_fees, normal), "{p:?}");
    }

    /// The runner's profit and loss counts post-only priority fees, charged at
    /// placement whether or not the order fills (issue 82).
    #[test]
    fn runner_pnl_counts_post_only_priority_fees() {
        struct Rest;
        impl Strategy for Rest {
            fn on_start(&mut self, ctx: &mut Ctx<'_, '_>) {
                ctx.submit(Side::Bid, Px(1000), Sz(100_000), Tif::Alo);
            }
            fn on_block(&mut self, _ctx: &mut Ctx<'_, '_>) {}
        }
        let add = |ts, oid, side, px| Event {
            ts_ns: ts,
            block: None,
            seq: oid,
            oid,
            side,
            px: Px(px),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            class: Class::Maker,
        };
        let ev = [add(10, 1, Side::Ask, 1100), add(20, 2, Side::Bid, 900)];
        let scale = Scale::perp(5);
        let sim = Simulator::unverified(
            Replay::new(Book::default(), &ev, ReplayConfig::default()),
            SimConfig::default(),
        )
        .with_alo_priority(1_000_000, rustc_hash::FxHashMap::default()); // 1% of resting notional
        let mut r = Runner::new(sim, Rest);
        r.run().unwrap();
        let p = r.pnl(Fees::ZERO, scale).unwrap();
        assert_eq!(p.fills, 0);
        // 1 BTC resting at 100: 1% is 1.
        assert!((p.fees - 1.0).abs() < 1e-12, "{p:?}");
    }

    #[test]
    fn mid_rounds_down_and_needs_both_sides() {
        let add = |oid, side, px| Event {
            ts_ns: 0,
            block: None,
            seq: oid,
            oid,
            side,
            px: Px(px),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            class: Class::Maker,
        };
        let mut book = Book::default();
        book.apply(&add(1, Side::Bid, 100)).unwrap();
        assert_eq!(mid(&book), None);
        book.apply(&add(2, Side::Ask, 103)).unwrap();
        assert_eq!(mid(&book), Some(Px(101)));
        let scale = Scale::perp(5);
        for (position, value) in [(100_000, 10.15), (-100_000, -10.15)] {
            let pnl = Pnl {
                position,
                ..Pnl::default()
            };
            let marked = pnl.marked_at_mid(&book, scale).unwrap();
            assert!((marked.inventory - value).abs() < 1e-12);
        }
    }

    /// Records every call, and quotes once.
    #[derive(Default)]
    struct Probe {
        calls: Vec<(Option<u64>, usize)>,
        id: Option<OrderId>,
    }

    impl Strategy for Probe {
        fn on_start(&mut self, ctx: &mut Ctx<'_, '_>) {
            assert_eq!(ctx.events(), &[]);
            assert_eq!(ctx.orders(), &[]);
            self.calls.push((None, ctx.new_fills().len()));
            self.id = Some(ctx.submit(Side::Bid, Px(100), Sz(3), Tif::Alo));
        }
        fn on_block(&mut self, ctx: &mut Ctx<'_, '_>) {
            let block = ctx.block().unwrap();
            let b = block.index;
            assert_eq!(ctx.events().len(), block.end);
            assert_eq!(ctx.events().last().unwrap().ts_ns, block.ts_ns);
            assert_eq!(ctx.orders().len(), 1);
            self.calls.push((Some(b), ctx.new_fills().len()));
            assert_eq!(ctx.effective_block(), b + 1);
        }
    }

    #[test]
    fn the_strategy_sees_each_block_once_and_each_fill_once() {
        let ev = |seq, ts, side, px, kind, class| Event {
            ts_ns: ts,
            block: None,
            seq,
            oid: seq,
            side,
            px: Px(px),
            kind,
            class,
        };
        let add = EventKind::Add {
            sz: Sz(5),
            insert_before: None,
        };
        let events = [
            ev(1, 10, Side::Ask, 101, add, Class::Maker), // block 0: our bid lands
            ev(2, 20, Side::Ask, 101, add, Class::Maker), // block 1
            // block 2: an ask that could take rests at 99, through our bid
            // at 100, so it would have traded 3 with us first.
            ev(3, 30, Side::Ask, 99, add, Class::Taker),
            ev(4, 40, Side::Ask, 101, add, Class::Maker), // block 3
        ];
        let replay = Replay::new(Book::default(), &events, ReplayConfig::default());
        let sim = Simulator::unverified(replay, SimConfig::default());
        let mut r = Runner::new(sim, Probe::default());
        assert_eq!(r.run(), Ok(4));
        assert_eq!(
            r.strategy().calls,
            [
                (None, 0),
                (Some(0), 0),
                (Some(1), 0),
                (Some(2), 1),
                (Some(3), 0)
            ]
        );
        let id = r.strategy().id.unwrap();
        assert_eq!(r.sim().order(id).filled, Sz(3));
        // Long 3 lots, and the book has no bid: no mid to mark at.
        assert_eq!(r.pnl(Fees::ZERO, Scale::perp(5)), None);
        assert!(r.step().is_none(), "the end stays the end");
    }
}
