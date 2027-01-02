//! Own the carry between calls. Only the current block borrows the shared tape.
use super::*;
use hyperghost::sim::SimCarry;

#[pyclass]
#[derive(Clone)]
pub(super) struct MarketCursor {
    carry: Option<SimCarry>,
    events: Arc<Vec<Event>>,
    offset: usize,
    scale: Scale,
}

type Fill = (u32, i64, u64, &'static str);
type State = (&'static str, u64, Option<u64>, bool, u64, u64);
type Level = (i64, u64);

impl MarketCursor {
    fn take(&mut self) -> PyResult<SimCarry> {
        self.carry.take().ok_or_else(|| err("cursor stopped"))
    }

    fn edit<R>(&mut self, f: impl FnOnce(&mut Simulator<'_>) -> PyResult<R>) -> PyResult<R> {
        let mut sim = Simulator::resume(self.take()?, &[]);
        let out = f(&mut sim);
        self.carry = sim.suspend();
        out
    }
}

#[pymethods]
impl MarketCursor {
    fn __deepcopy__(&self, _memo: &Bound<'_, PyDict>) -> Self {
        self.clone()
    }

    #[new]
    #[pyo3(signature=(session,latency,impact,alo_rates=None,alo_rate=0,taker_rate=0,hype_px=None))]
    fn new(
        session: &Session,
        latency: u64,
        impact: bool,
        alo_rates: Option<PyRef<'_, AloRates>>,
        alo_rate: u64,
        taker_rate: u64,
        hype_px: Option<f64>,
    ) -> PyResult<Self> {
        let cfg = SimConfig {
            latency: NonZeroU64::new(latency)
                .ok_or_else(|| PyValueError::new_err("positive latency required"))?,
            impact,
            ..SimConfig::default()
        };
        if alo_rate > 100_000_000
            || taker_rate > 100_000_000
            || (alo_rate > 0 && alo_rates.is_none())
            || (taker_rate > 0 && session.paid.is_none())
            || hype_px.is_some_and(|p| !p.is_finite() || p <= 0.0)
        {
            return Err(PyValueError::new_err(
                "invalid rate or missing priority evidence",
            ));
        }
        let replay = Replay::new(session.seed.clone(), &[], session.cfg);
        let mut sim = Simulator::unverified(replay, cfg).with_order_rules(session.scale);
        if session.paid.is_some() {
            sim = sim.with_paid_taker_heights(session.paid_heights.iter().copied());
        }
        if let Some(r) = &alo_rates {
            sim = sim.with_alo_priority(alo_rate, r.inner.rate_map());
        }
        if taker_rate > 0 {
            sim = sim.with_taker_priority(
                taker_rate,
                session.ranked_takers(alo_rates.as_deref(), hype_px),
            );
        }
        Ok(Self {
            carry: sim.suspend(),
            events: Arc::clone(&session.events),
            offset: 0,
            scale: session.scale,
        })
    }

    fn decimals(&self) -> (u32, u32) {
        (self.scale.px_decimals, self.scale.sz_decimals)
    }

    fn peek(&self) -> Option<(u64, Option<u64>)> {
        self.events.get(self.offset).map(|e| (e.ts_ns, e.block))
    }

    fn advance(&mut self) -> PyResult<Vec<Fill>> {
        let b = next_block(&self.events, self.offset, 0).ok_or_else(|| err("end of tape"))?;
        let carry = self.take()?;
        let mut sim = Simulator::resume(carry, &self.events[b.start..b.end]);
        let start = sim.fills().len();
        sim.step()
            .ok_or_else(|| err("missing block"))?
            .map_err(err)?;
        let out = sim.fills()[start..]
            .iter()
            .map(|f| {
                (
                    f.id.0,
                    f.px.0,
                    f.sz.0,
                    match f.liquidity {
                        Liquidity::Maker => "maker",
                        Liquidity::Taker => "taker",
                    },
                )
            })
            .collect();
        self.offset = b.end;
        self.carry = sim.suspend();
        Ok(out)
    }

    fn submit(&mut self, side: &str, px: i64, lots: u64, tif: &str) -> PyResult<u32> {
        let side = match side {
            "bid" => Side::Bid,
            "ask" => Side::Ask,
            _ => return Err(PyValueError::new_err("bad side")),
        };
        let tif = match tif {
            "alo" => Tif::Alo,
            "ioc" => Tif::Ioc,
            "gtc" => Tif::Gtc,
            _ => return Err(PyValueError::new_err("bad tif")),
        };
        self.edit(|s| Ok(s.submit(side, Px(px), Sz(lots), tif).0))
    }

    fn cancel(&mut self, id: u32) -> PyResult<()> {
        self.edit(|s| {
            if id as usize >= s.orders().len() {
                return Err(PyValueError::new_err("unknown order"));
            }
            s.cancel(OrderId(id));
            Ok(())
        })
    }

    fn state(&mut self, id: u32) -> PyResult<State> {
        self.edit(|s| {
            let o = s
                .orders()
                .get(id as usize)
                .ok_or_else(|| PyValueError::new_err("unknown order"))?;
            let (jump, passed) = s.priority_effect(OrderId(id)).unwrap_or((Sz(0), Sz(0)));
            Ok((
                status_name(o.status),
                o.filled.0,
                s.queue_position(OrderId(id)).map(|q| q.ahead.0),
                o.cancel_missed,
                jump.0,
                passed.0,
            ))
        })
    }

    fn withdraw_all(&mut self) -> PyResult<()> {
        self.edit(|sim| {
            sim.withdraw_all();
            Ok(())
        })
    }

    fn priority(&mut self) -> PyResult<(u128, u128)> {
        self.edit(|s| {
            Ok((
                s.try_alo_priority_fees().map_err(err)?,
                s.taker_priority_fees().map_err(err)?,
            ))
        })
    }

    fn depth(&self, n: usize) -> PyResult<(Vec<Level>, Vec<Level>)> {
        let b = self
            .carry
            .as_ref()
            .ok_or_else(|| err("cursor stopped"))?
            .replay()
            .book();
        let side = |s| {
            b.levels_best_first(s)
                .take(n)
                .map(|(p, l)| (p.0, l.total))
                .collect()
        };
        Ok((side(Side::Bid), side(Side::Ask)))
    }
}
