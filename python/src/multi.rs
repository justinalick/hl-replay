//! Market rules for several coins, HIP-3 included (ROADMAP.md M30).

use hyperghost::market::{self, MarginMode, Market};
use hyperghost::strategy::Fees;
use pyo3::exceptions::{PyKeyError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::err;

/// Every perp market, from saved `perpDexs` and `meta` responses.
///
/// ``Markets(dir)`` reads ``perpDexs.json``, ``meta.json`` and
/// ``meta_<dex>.json`` as ``scripts/fetch_markets.sh`` saves them. A coin
/// that is not in them is refused.
#[pyclass(frozen)]
pub struct Markets(market::Markets);

fn margin_name(m: MarginMode) -> &'static str {
    match m {
        MarginMode::Normal => "normal",
        MarginMode::NoCross => "noCross",
        MarginMode::StrictIsolated => "strictIsolated",
    }
}

impl Markets {
    fn market(&self, coin: &str) -> PyResult<&Market> {
        self.0
            .get(coin)
            .map_err(|e| PyKeyError::new_err(e.to_string()))
    }
}

#[pymethods]
impl Markets {
    #[new]
    fn new(dir: std::path::PathBuf) -> PyResult<Self> {
        market::Markets::from_info_dir(dir).map(Self).map_err(err)
    }

    /// Build from the JSON text of a `perpDexs` response and one `meta`
    /// response per dex, main dex first.
    #[staticmethod]
    fn from_json(perp_dexs: &str, metas: Vec<String>) -> PyResult<Self> {
        let refs: Vec<&str> = metas.iter().map(String::as_str).collect();
        market::Markets::from_info(perp_dexs, &refs)
            .map(Self)
            .map_err(err)
    }

    /// Every market name, main dex first.
    fn coins(&self) -> Vec<String> {
        self.0.iter().map(|m| m.coin.clone()).collect()
    }

    /// One market's rules as a dict. Raises ``KeyError`` for an unknown coin.
    fn get<'py>(&self, py: Python<'py>, coin: &str) -> PyResult<Bound<'py, PyDict>> {
        let m = self.market(coin)?;
        let d = PyDict::new(py);
        d.set_item("coin", &m.coin)?;
        d.set_item("dex", m.dex.as_deref())?;
        d.set_item("asset", m.asset)?;
        d.set_item("sz_decimals", m.rules.sz_decimals)?;
        d.set_item("px_decimals", m.scale.px_decimals)?;
        d.set_item("max_leverage", m.rules.max_leverage)?;
        d.set_item("margin_mode", margin_name(m.rules.margin_mode))?;
        d.set_item("delisted", m.rules.delisted)?;
        d.set_item("growth_mode", m.rules.growth_mode)?;
        d.set_item("deployer_fee_scale", m.rules.deployer_fee_scale)?;
        Ok(d)
    }

    /// The fee rates you pay on ``coin`` given your normal rates, and the
    /// HIP-3 deployer's part of them. Pass ``maker`` and ``taker`` to
    /// ``simulate(maker_fee=..., taker_fee=...)``; the deployer's share of
    /// a run is ``maker_notional * deployer_maker + taker_notional *
    /// deployer_taker``. Raises ``ValueError`` for nonfinite rates or splits.
    fn fees<'py>(
        &self,
        py: Python<'py>,
        coin: &str,
        maker: f64,
        taker: f64,
    ) -> PyResult<Bound<'py, PyDict>> {
        let f = self.market(coin)?.fees(Fees { maker, taker });
        if !f.total.maker.is_finite()
            || !f.total.taker.is_finite()
            || !f.deployer.maker.is_finite()
            || !f.deployer.taker.is_finite()
        {
            return Err(PyValueError::new_err("fee rates must be finite"));
        }
        let d = PyDict::new(py);
        d.set_item("maker", f.total.maker)?;
        d.set_item("taker", f.total.taker)?;
        d.set_item("deployer_maker", f.deployer.maker)?;
        d.set_item("deployer_taker", f.deployer.taker)?;
        Ok(d)
    }

    fn __len__(&self) -> usize {
        self.0.len()
    }

    fn __contains__(&self, coin: &str) -> bool {
        self.0.get(coin).is_ok()
    }
}
