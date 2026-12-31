//! Markets and their rules, read from Hyperliquid's own metadata
//! (ROADMAP.md M30).
//!
//! A replay of several coins needs each coin's rules: its size decimals
//! (which fix the tick and lot, DESIGN.md section 3), and on a HIP-3 market
//! the deployer's fee share. They come from two info responses, saved as
//! JSON, never from constants in this crate:
//!
//! - `{"type":"perpDexs"}`: the list of perp dexs. Entry 0 is `null`, the
//!   first (main) dex; every other entry is a HIP-3 dex with its `name`.
//! - `{"type":"meta","dex":NAME}` for each dex (`""` for the main one): the
//!   dex's `universe` of assets with `name`, `szDecimals`, `maxLeverage`,
//!   `isDelisted`, `marginMode`, and on HIP-3 assets `growthMode` and
//!   `deployerFeeScale`.
//!
//! A HIP-3 asset is named `dex:COIN` and its asset id is
//! `100000 + 10000 * dex_index + index_in_meta` ([HL-ASSET]); a main-dex
//! asset's id is its index in the main `meta`.
//!
//! Order ids are not unique across coins, so a replay of several markets
//! holds one [`Book`](crate::Book) per market
//! ([`MultiReplay`](crate::multi::MultiReplay)): an order is found by
//! `(coin, oid)`.
//!
//! [HL-ASSET]: https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/asset-ids

use std::fmt;
use std::path::Path;

use rustc_hash::FxHashMap;
use serde::Deserialize;

use crate::num::{OrderRuleError, Px, Scale, Sz};
use crate::strategy::Fees;

/// Highest `szDecimals` a perp can have: prices have `6 - szDecimals`
/// decimals ([HL-TICK] in DESIGN.md), so 6 leaves whole-number prices.
const MAX_PERP_DECIMALS: u32 = 6;

/// How a market's positions may be margined (`marginMode` in `meta`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MarginMode {
    /// Cross or isolated.
    #[default]
    Normal,
    /// Isolated only (`"noCross"`).
    NoCross,
    /// Isolated only, and margin cannot be removed (`"strictIsolated"`).
    StrictIsolated,
}

/// One market's rules, from `meta` and `perpDexs`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarketRules {
    /// `szDecimals`: size decimals. Prices have `6 - sz_decimals`.
    pub sz_decimals: u32,
    /// `maxLeverage`.
    pub max_leverage: u32,
    /// `marginMode` (or the older `onlyIsolated`).
    pub margin_mode: MarginMode,
    /// `isDelisted`.
    pub delisted: bool,
    /// `growthMode == "enabled"` (HIP-3): the normal fee or rebate is cut
    /// by 90% before the deployer's share is added.
    pub growth_mode: bool,
    /// The HIP-3 deployer's fee scale: the asset's `deployerFeeScale` in
    /// `meta` (older responses put one per dex in `perpDexs`, used when the
    /// asset has none), 0 on the main dex.
    pub deployer_fee_scale: f64,
}

/// One perp market: a coin on the main dex or a HIP-3 dex.
#[derive(Clone, Debug, PartialEq)]
pub struct Market {
    /// The name the node and the API use: `"BTC"` or `"xyz:TSLA"`.
    pub coin: String,
    /// The HIP-3 dex, `None` on the main dex.
    pub dex: Option<String>,
    /// Asset id, as orders and cancels name the market.
    pub asset: u32,
    /// Price and size decimals.
    pub scale: Scale,
    /// Rules.
    pub rules: MarketRules,
}

impl Market {
    /// A main-dex perp with only its size decimals known, for data that
    /// comes without metadata (the Oxford coins). Asset id 0, no deployer
    /// fee, normal margin. Prefer [`Markets`] when `meta` is available.
    ///
    /// # Panics
    ///
    /// Panics if `sz_decimals` is over 6.
    pub fn perp(coin: &str, sz_decimals: u32) -> Self {
        assert!(sz_decimals <= MAX_PERP_DECIMALS, "szDecimals over 6");
        Self {
            coin: coin.to_owned(),
            dex: coin.split_once(':').map(|(d, _)| d.to_owned()),
            asset: 0,
            scale: Scale::perp(sz_decimals),
            rules: MarketRules {
                sz_decimals,
                max_leverage: 0,
                margin_mode: MarginMode::Normal,
                delisted: false,
                growth_mode: false,
                deployer_fee_scale: 0.0,
            },
        }
    }

    /// True for a HIP-3 market.
    pub fn is_hip3(&self) -> bool {
        self.dex.is_some()
    }

    /// Check an order against the market's tick, lot and minimum value
    /// ([`Scale::check_order`]). The lot and the decimals of the price are
    /// enforced by the units of [`Px`] and [`Sz`]; the 5 significant
    /// figures and the minimum order value of 10 (in the dex's collateral)
    /// are protocol rules, the same for every perp.
    ///
    /// # Errors
    ///
    /// Returns the first rule the order breaks.
    pub fn check_order(&self, px: Px, sz: Sz) -> Result<(), OrderRuleError> {
        self.scale.check_order(px, sz)
    }

    /// The fees a user with normal rates `base` pays on this market, and
    /// the part of them that goes to the HIP-3 deployer.
    ///
    /// Follows Hyperliquid's `setDeployerFees` rule ([HL-HIP3-FEES]) and its
    /// fee formula ([HL-FEES]) with non-aligned collateral (`x = y`; the
    /// docs say no aligned quote asset exists on mainnet). Growth mode first
    /// cuts `x` by 90%, a fee and a rebate alike. Then for a fee `x > 0`:
    /// with scale `s <= 1` the user pays `x + s*x`, of which `s*x` goes to
    /// the deployer, and with `s > 1` the user pays `2*s*x`, half to the
    /// deployer. For a rebate `x < 0` the user receives `x` and the deployer
    /// funds `x*s/(1+s)` of it (`x/2` when `s > 1`). The docs give what a
    /// user receives under growth mode, not who funds it: the split of a
    /// growth-mode rebate is assumed to be the same as without it.
    ///
    /// On the main dex the scale is 0, so `total == base` and the deployer
    /// part is zero.
    ///
    /// [HL-HIP3-FEES]: https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/hip-3-deployer-actions
    /// [HL-FEES]: https://hyperliquid.gitbook.io/hyperliquid-docs/trading/fees
    pub fn fees(&self, base: Fees) -> FeeSplit {
        let (maker, maker_d) = split(base.maker, &self.rules);
        let (taker, taker_d) = split(base.taker, &self.rules);
        FeeSplit {
            total: Fees { maker, taker },
            deployer: Fees {
                maker: maker_d,
                taker: taker_d,
            },
        }
    }
}

/// A market's fee rates: what the user pays in all, and the deployer's
/// part of it ([`Market::fees`]).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct FeeSplit {
    /// Rates the user pays (negative for a rebate).
    pub total: Fees,
    /// The part of `total` that goes to the HIP-3 deployer.
    pub deployer: Fees,
}

/// `(user rate, deployer part)` for one normal rate `x`.
fn split(x: f64, r: &MarketRules) -> (f64, f64) {
    let s = r.deployer_fee_scale;
    let x = if r.growth_mode { x * 0.1 } else { x };
    if x >= 0.0 {
        if s <= 1.0 {
            (x + s * x, s * x)
        } else {
            (2.0 * s * x, s * x)
        }
    } else if s <= 1.0 {
        (x, x * s / (1.0 + s))
    } else {
        (x, x / 2.0)
    }
}

/// A problem with market metadata, or a market that is not in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketError {
    /// The JSON does not have the documented shape.
    Json(String),
    /// A value is out of range or inconsistent.
    Invalid(String),
    /// A file could not be read.
    Io(String),
    /// The coin is not in the metadata: it has no rules, so it is refused.
    Unknown(String),
}

impl fmt::Display for MarketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(m) | Self::Invalid(m) | Self::Io(m) => write!(f, "market metadata: {m}"),
            Self::Unknown(c) => write!(
                f,
                "no rules for market {c:?}: it is not in the saved meta/perpDexs \
                 (HIP-3 names are \"dex:COIN\")"
            ),
        }
    }
}

impl std::error::Error for MarketError {}

#[derive(Deserialize)]
struct PerpDexJson {
    name: String,
    #[serde(rename = "deployerFeeScale", default)]
    deployer_fee_scale: Option<String>,
}

#[derive(Deserialize)]
struct MetaJson {
    universe: Vec<AssetJson>,
}

#[derive(Deserialize)]
struct AssetJson {
    name: String,
    #[serde(rename = "szDecimals")]
    sz_decimals: u32,
    #[serde(rename = "maxLeverage", default)]
    max_leverage: u32,
    #[serde(rename = "onlyIsolated", default)]
    only_isolated: bool,
    #[serde(rename = "marginMode", default)]
    margin_mode: Option<String>,
    #[serde(rename = "isDelisted", default)]
    is_delisted: bool,
    #[serde(rename = "growthMode", default)]
    growth_mode: Option<String>,
    #[serde(rename = "deployerFeeScale", default)]
    deployer_fee_scale: Option<String>,
}

/// Every market of every perp dex, by name.
#[derive(Clone, Debug, Default)]
pub struct Markets {
    list: Vec<Market>,
    by_coin: FxHashMap<String, usize>,
}

impl Markets {
    /// Build from a saved `perpDexs` response and one `meta` response per
    /// dex, in the order of `perpDexs` (index 0: the main dex's `meta`).
    ///
    /// A `meta` may also be a `metaAndAssetCtxs` response (its first
    /// element is used). HIP-3 asset names must carry their dex prefix, as
    /// the API returns them.
    ///
    /// # Errors
    ///
    /// Returns [`MarketError`] if a response does not parse, the number of
    /// `meta` responses differs from the number of dexs, a name is
    /// repeated or lacks its dex prefix, `szDecimals` is over 6, or a fee
    /// scale is not a decimal in `[0, 10)`.
    pub fn from_info(perp_dexs: &str, metas: &[&str]) -> Result<Self, MarketError> {
        let dexs: Vec<Option<PerpDexJson>> = serde_json::from_str(perp_dexs)
            .map_err(|e| MarketError::Json(format!("perpDexs: {e}")))?;
        if dexs.first().is_some_and(Option::is_some) {
            return Err(MarketError::Invalid(
                "perpDexs: entry 0 must be null (the main dex)".into(),
            ));
        }
        // Only index zero uses main-dex names and asset numbering.
        // Apply the same check as the directory loader to direct JSON.
        if dexs.iter().skip(1).any(Option::is_none) {
            return Err(MarketError::Invalid("perpDexs: null after entry 0".into()));
        }
        let n = dexs.len().max(1);
        if metas.len() != n {
            return Err(MarketError::Invalid(format!(
                "{} meta responses for {n} dexs: give one per perpDexs entry, main dex first",
                metas.len()
            )));
        }
        let mut out = Self::default();
        for (i, meta) in metas.iter().enumerate() {
            let dex = dexs.get(i).and_then(Option::as_ref);
            let scale = match dex.and_then(|d| d.deployer_fee_scale.as_deref()) {
                None => 0.0,
                Some(s) => parse_scale(s)?,
            };
            let meta = parse_meta(meta, i)?;
            let i = u32::try_from(i).map_err(|_| MarketError::Invalid("too many dexs".into()))?;
            for (j, a) in meta.universe.into_iter().enumerate() {
                let j = u32::try_from(j)
                    .ok()
                    .filter(|&j| i == 0 || j < 10_000)
                    .ok_or_else(|| MarketError::Invalid("too many assets in one dex".into()))?;
                let asset = if i == 0 { j } else { 100_000 + 10_000 * i + j };
                out.push(a, dex.map(|d| d.name.as_str()), asset, scale)?;
            }
        }
        Ok(out)
    }

    /// Read `perpDexs.json` and `meta.json` (main dex) plus `meta_<dex>.json`
    /// for every HIP-3 dex from `dir`, as `scripts/fetch_markets.sh` saves
    /// them.
    ///
    /// # Errors
    ///
    /// Returns [`MarketError::Io`] for a missing file, and the errors of
    /// [`from_info`](Self::from_info).
    pub fn from_info_dir(dir: impl AsRef<Path>) -> Result<Self, MarketError> {
        let dir = dir.as_ref();
        let read = |name: &str| {
            std::fs::read_to_string(dir.join(name))
                .map_err(|e| MarketError::Io(format!("{}: {e}", dir.join(name).display())))
        };
        let dexs_text = read("perpDexs.json")?;
        let dexs: Vec<Option<PerpDexJson>> = serde_json::from_str(&dexs_text)
            .map_err(|e| MarketError::Json(format!("perpDexs: {e}")))?;
        let mut metas = vec![read("meta.json")?];
        for d in dexs.iter().skip(1) {
            let d = d
                .as_ref()
                .ok_or_else(|| MarketError::Invalid("perpDexs: null after entry 0".into()))?;
            metas.push(read(&format!("meta_{}.json", d.name))?);
        }
        let refs: Vec<&str> = metas.iter().map(String::as_str).collect();
        Self::from_info(&dexs_text, &refs)
    }

    fn push(
        &mut self,
        a: AssetJson,
        dex: Option<&str>,
        asset: u32,
        deployer_fee_scale: f64,
    ) -> Result<(), MarketError> {
        if let Some(d) = dex {
            if a.name.split_once(':').map(|(p, _)| p) != Some(d) {
                return Err(MarketError::Invalid(format!(
                    "asset {:?} of dex {d:?} lacks the \"{d}:\" prefix",
                    a.name
                )));
            }
        } else if a.name.contains(':') {
            return Err(MarketError::Invalid(format!(
                "main-dex asset {:?} has a dex prefix",
                a.name
            )));
        }
        if a.sz_decimals > MAX_PERP_DECIMALS {
            return Err(MarketError::Invalid(format!(
                "{}: szDecimals {} is over 6",
                a.name, a.sz_decimals
            )));
        }
        let margin_mode = match a.margin_mode.as_deref() {
            Some("strictIsolated") => MarginMode::StrictIsolated,
            Some("noCross") => MarginMode::NoCross,
            None if a.only_isolated => MarginMode::NoCross,
            Some("normal") | None => MarginMode::Normal,
            Some(m) => {
                return Err(MarketError::Invalid(format!(
                    "{}: unknown marginMode {m:?}",
                    a.name
                )));
            }
        };
        let deployer_fee_scale = match a.deployer_fee_scale.as_deref() {
            Some(s) if dex.is_some() => parse_scale(s)?,
            Some(_) => {
                return Err(MarketError::Invalid(format!(
                    "main-dex asset {:?} has a deployerFeeScale",
                    a.name
                )));
            }
            None => deployer_fee_scale,
        };
        if self.by_coin.contains_key(&a.name) {
            return Err(MarketError::Invalid(format!("{} listed twice", a.name)));
        }
        let m = Market {
            dex: dex.map(str::to_owned),
            asset,
            scale: Scale::perp(a.sz_decimals),
            rules: MarketRules {
                sz_decimals: a.sz_decimals,
                max_leverage: a.max_leverage,
                margin_mode,
                delisted: a.is_delisted,
                growth_mode: a.growth_mode.as_deref() == Some("enabled"),
                deployer_fee_scale,
            },
            coin: a.name,
        };
        self.by_coin.insert(m.coin.clone(), self.list.len());
        self.list.push(m);
        Ok(())
    }

    /// The market named `coin` (`"BTC"`, `"xyz:TSLA"`).
    ///
    /// # Errors
    ///
    /// Returns [`MarketError::Unknown`] if it is not in the metadata: a
    /// market without rules is refused, never guessed.
    pub fn get(&self, coin: &str) -> Result<&Market, MarketError> {
        self.by_coin
            .get(coin)
            .map(|&i| &self.list[i])
            .ok_or_else(|| MarketError::Unknown(coin.to_owned()))
    }

    /// The markets named in `coins`, in that order.
    ///
    /// # Errors
    ///
    /// Returns [`MarketError::Unknown`] for the first coin not in the
    /// metadata.
    pub fn select<S: AsRef<str>>(&self, coins: &[S]) -> Result<Vec<Market>, MarketError> {
        coins
            .iter()
            .map(|c| self.get(c.as_ref()).cloned())
            .collect()
    }

    /// Every market whose name starts with `dex:` (a whole HIP-3 dex).
    pub fn dex(&self, dex: &str) -> Vec<Market> {
        self.list
            .iter()
            .filter(|m| m.dex.as_deref() == Some(dex))
            .cloned()
            .collect()
    }

    /// The market with asset id `asset`.
    pub fn by_asset(&self, asset: u32) -> Option<&Market> {
        self.list.iter().find(|m| m.asset == asset)
    }

    /// All markets, main dex first, then each HIP-3 dex in `perpDexs` order.
    pub fn iter(&self) -> impl Iterator<Item = &Market> {
        self.list.iter()
    }

    /// Number of markets.
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// True when there are none.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

fn parse_meta(text: &str, i: usize) -> Result<MetaJson, MarketError> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| MarketError::Json(format!("meta {i}: {e}")))?;
    // metaAndAssetCtxs is `[meta, ctxs]`.
    let v = match v {
        serde_json::Value::Array(mut a) if !a.is_empty() => a.swap_remove(0),
        v => v,
    };
    serde_json::from_value(v).map_err(|e| MarketError::Json(format!("meta {i}: {e}")))
}

fn parse_scale(s: &str) -> Result<f64, MarketError> {
    let ok = !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && s.bytes().filter(|&b| b == b'.').count() <= 1;
    let v: f64 = if ok {
        s.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    };
    if (0.0..10.0).contains(&v) {
        Ok(v)
    } else {
        Err(MarketError::Invalid(format!(
            "deployerFeeScale {s:?} is not a decimal in [0, 10)"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shapes from Hyperliquid's info-endpoint docs (perpDexs, meta and the
    /// HIP-3 `metaAndAssetCtxs` example), trimmed.
    const DEXS: &str = r#"[null,{"name":"xyz","fullName":"XYZ","deployer":"0x0000000000000000000000000000000000000001",
        "oracleUpdater":null,"feeRecipient":null,"assetToStreamingOiCap":[],"deployerFeeScale":"1.0",
        "lastDeployerFeeScaleChangeTime":"1970-01-01T00:00:00","assetToFundingMultiplier":[]}]"#;
    const MAIN: &str = r#"{"universe":[{"name":"BTC","szDecimals":5,"maxLeverage":50},
        {"name":"ETH","szDecimals":4,"maxLeverage":50},
        {"name":"HPOS","szDecimals":0,"maxLeverage":3,"onlyIsolated":true},
        {"name":"LOOM","szDecimals":1,"maxLeverage":3,"isDelisted":true,"marginMode":"strictIsolated","onlyIsolated":true}],
        "marginTables":[]}"#;
    const XYZ: &str = r#"[{"universe":[{"szDecimals":4,"name":"xyz:XYZ100","maxLeverage":20,"marginTableId":20,
        "onlyIsolated":true,"marginMode":"strictIsolated","growthMode":"enabled"},
        {"szDecimals":3,"name":"xyz:TSLA","maxLeverage":10,"onlyIsolated":true,"marginMode":"strictIsolated"},
        {"szDecimals":2,"name":"xyz:GOLD","maxLeverage":10,"deployerFeeScale":"0.5","lastFeeScaleChangeTime":"1970-01-01T00:00:00"}],
        "marginTables":[],"collateralToken":0},[{},{}]]"#;

    fn markets() -> Markets {
        Markets::from_info(DEXS, &[MAIN, XYZ]).unwrap()
    }

    #[test]
    fn reads_main_and_hip3_markets_with_asset_ids() {
        let m = markets();
        assert_eq!(m.len(), 7);
        // A per-asset scale in meta wins over the dex's.
        assert!((m.get("xyz:GOLD").unwrap().rules.deployer_fee_scale - 0.5).abs() < 1e-12);
        let btc = m.get("BTC").unwrap();
        assert_eq!(
            (btc.asset, btc.scale, btc.dex.as_deref()),
            (0, Scale::perp(5), None)
        );
        assert_eq!(
            m.get("HPOS").unwrap().rules.margin_mode,
            MarginMode::NoCross
        );
        let loom = m.get("LOOM").unwrap();
        assert!(loom.rules.delisted);
        assert_eq!(loom.rules.margin_mode, MarginMode::StrictIsolated);
        let tsla = m.get("xyz:TSLA").unwrap();
        assert_eq!(tsla.asset, 110_001);
        assert_eq!(tsla.dex.as_deref(), Some("xyz"));
        assert_eq!(tsla.scale, Scale::perp(3));
        assert!((tsla.rules.deployer_fee_scale - 1.0).abs() < 1e-12);
        assert!(!tsla.rules.growth_mode);
        assert!(m.get("xyz:XYZ100").unwrap().rules.growth_mode);
        assert_eq!(m.by_asset(110_000).unwrap().coin, "xyz:XYZ100");
        assert_eq!(m.dex("xyz").len(), 3);
    }

    #[test]
    fn unknown_markets_are_refused() {
        let m = markets();
        assert_eq!(m.get("TSLA"), Err(MarketError::Unknown("TSLA".into())));
        assert!(m.select(&["BTC", "abc:FOO"]).is_err());
        assert_eq!(m.select(&["xyz:TSLA", "BTC"]).unwrap()[1].coin, "BTC");
    }

    #[test]
    fn bad_metadata_is_refused() {
        // One meta per dex.
        assert!(Markets::from_info(DEXS, &[MAIN]).is_err());
        // HIP-3 names carry their prefix.
        let bare = XYZ.replace("xyz:TSLA", "TSLA");
        assert!(Markets::from_info(DEXS, &[MAIN, &bare]).is_err());
        // Fee scale in range.
        let big = DEXS.replace("\"1.0\"", "\"12\"");
        assert!(Markets::from_info(&big, &[MAIN, XYZ]).is_err());
        let neg = DEXS.replace("\"1.0\"", "\"-1\"");
        assert!(Markets::from_info(&neg, &[MAIN, XYZ]).is_err());
        // szDecimals at most 6.
        let wide = MAIN.replace("\"szDecimals\":5", "\"szDecimals\":7");
        assert!(Markets::from_info(DEXS, &[&wide, XYZ]).is_err());
        // Repeated names.
        let dup = MAIN.replace("\"ETH\"", "\"BTC\"");
        assert!(Markets::from_info(DEXS, &[&dup, XYZ]).is_err());
        // A fee scale on a main-dex asset.
        let main_fee = MAIN
            .replace(
                r#""maxLeverage":40}"#,
                r#""maxLeverage":40,"deployerFeeScale":"1.0"}"#,
            )
            .replace(
                r#"{"name":"BTC","szDecimals":5,"maxLeverage":50}"#,
                r#"{"name":"BTC","szDecimals":5,"maxLeverage":50,"deployerFeeScale":"1.0"}"#,
            );
        assert!(Markets::from_info(DEXS, &[&main_fee, XYZ]).is_err());
        // Main dex only.
        assert_eq!(Markets::from_info("[null]", &[MAIN]).unwrap().len(), 4);
    }

    fn with(scale: f64, growth: bool) -> Market {
        let mut m = Market::perp("xyz:T", 3);
        m.rules.deployer_fee_scale = scale;
        m.rules.growth_mode = growth;
        m
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-15
    }

    /// Hyperliquid's table for a normal fee of 1 unit, as `(growth, scale,
    /// to protocol, to deployer)`.
    #[test]
    fn deployer_fees_match_the_documented_table() {
        let table = [
            (false, 0.0, 1.0, 0.0),
            (false, 0.5, 1.0, 0.5),
            (false, 1.0, 1.0, 1.0),
            (false, 3.0, 3.0, 3.0),
            (true, 0.0, 0.1, 0.0),
            (true, 0.5, 0.1, 0.05),
            (true, 1.0, 0.1, 0.1),
            (true, 3.01, 0.301, 0.301),
            (true, 9.99, 0.999, 0.999),
        ];
        for (growth, scale, protocol, deployer) in table {
            let f = with(scale, growth).fees(Fees {
                maker: 0.0,
                taker: 1.0,
            });
            assert!(
                close(f.total.taker, protocol + deployer),
                "{growth} {scale}: {f:?}"
            );
            assert!(close(f.deployer.taker, deployer), "{growth} {scale}: {f:?}");
        }
    }

    #[test]
    fn rebates_are_split_not_increased() {
        let base = Fees {
            maker: -0.00002,
            taker: 0.00045,
        };
        let f = with(0.5, false).fees(base);
        assert!(close(f.total.maker, -0.00002));
        assert!(close(f.deployer.maker, -0.00002 * 0.5 / 1.5));
        let f = with(2.0, false).fees(base);
        assert!(close(f.deployer.maker, -0.00001));
        // Main dex: unchanged, nothing to a deployer.
        let f = Market::perp("BTC", 5).fees(base);
        assert_eq!(f.total, base);
        assert_eq!(f.deployer, Fees::ZERO);
    }

    /// Hyperliquid's fee page: with growth mode on, "protocol fees, rebates,
    /// volume contributions, and L1 user rate limit contributions are
    /// reduced by 90%". The rebate is a tenth before it is split.
    #[test]
    fn growth_mode_cuts_rebates_too() {
        let base = Fees {
            maker: -0.00003,
            taker: 0.00045,
        };
        let f = with(0.5, true).fees(base);
        assert!(close(f.total.maker, -0.000_003), "{f:?}");
        assert!(close(f.deployer.maker, -0.000_003 * 0.5 / 1.5), "{f:?}");
        let f = with(2.0, true).fees(base);
        assert!(close(f.total.maker, -0.000_003), "{f:?}");
        assert!(close(f.deployer.maker, -0.000_001_5), "{f:?}");
        // Without growth mode the rebate is whole.
        let f = with(0.5, false).fees(base);
        assert!(close(f.total.maker, -0.00003), "{f:?}");
    }

    /// What a user pays by Hyperliquid's "Fee formula for developers"
    /// ([HL-FEES]), for a perp with non-aligned collateral and no referral
    /// discount.
    ///
    /// [HL-FEES]: https://hyperliquid.gitbook.io/hyperliquid-docs/trading/fees
    fn documented(rate: f64, scale: f64, growth: bool) -> f64 {
        let hip3 = if scale < 1.0 {
            scale + 1.0
        } else {
            scale * 2.0
        };
        let rate = rate * if growth { 0.1 } else { 1.0 };
        if rate > 0.0 { rate * hip3 } else { rate }
    }

    #[test]
    fn user_rates_match_the_documented_formula() {
        for growth in [false, true] {
            for scale in [0.0, 0.25, 0.5, 1.0, 2.0, 3.0, 9.99] {
                for maker in [0.00015, 0.0, -0.00001, -0.00003] {
                    let base = Fees {
                        maker,
                        taker: 0.00045,
                    };
                    let f = with(scale, growth).fees(base);
                    assert!(
                        close(f.total.maker, documented(maker, scale, growth)),
                        "maker {maker} scale {scale} growth {growth}: {f:?}"
                    );
                    assert!(
                        close(f.total.taker, documented(base.taker, scale, growth)),
                        "taker scale {scale} growth {growth}: {f:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn perp_constructor_and_order_rules() {
        let m = Market::perp("xyz:T", 2);
        assert!(m.is_hip3());
        assert!(!Market::perp("SOL", 2).is_hip3());
        // 0.01 at 1.0000 is $0.01, under the minimum; 10 at 1.0000 is $10.
        assert_eq!(
            m.check_order(Px(10_000), Sz(1)),
            Err(OrderRuleError::MinValue)
        );
        assert_eq!(m.check_order(Px(10_000), Sz(1_000)), Ok(()));
    }
}
