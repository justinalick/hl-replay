//! Exact fixed-point prices and sizes.
//!
//! Hyperliquid perp prices have at most `6 - szDecimals` decimals and sizes at
//! most `szDecimals` decimals (DESIGN.md section 3, [HL-TICK]). Both are stored
//! as integers in those units, so no float ever touches the book. The one use of
//! a float is to read a size the node printed with float noise
//! ([`Scale::parse_sz`]).

use std::fmt;

/// Price in units of `10^-px_decimals` of the coin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Px(pub i64);

/// Size in lots, units of `10^-sz_decimals` of the coin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Sz(pub u64);

/// Decimal scales for one coin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scale {
    /// Maximum price decimals (`6 - sz_decimals` for perps).
    pub px_decimals: u32,
    /// Size decimals (`szDecimals`).
    pub sz_decimals: u32,
}

impl Scale {
    /// Perp scale from `szDecimals`.
    pub const fn perp(sz_decimals: u32) -> Self {
        Self {
            px_decimals: 6 - sz_decimals,
            sz_decimals,
        }
    }

    /// Scale for a coin symbol, if known.
    ///
    /// The ten coins of the two public datasets. BTC's `szDecimals = 5` is
    /// consistent with every record in the committed fixture. ETH's 4 and
    /// SOL's 2 are consistent with every size and price in the Oxford book
    /// diffs of 2025-12-01 00:00 UTC (at most 4 and 2 size decimals, at most
    /// 1 and 3 price decimals), and the M9 hours reconcile with them. The
    /// other seven are the exchange's own `szDecimals` of 2026-07-01, from
    /// the July 2026 dataset's asset contexts. Other coins return `None`.
    pub fn for_coin(coin: &str) -> Option<Self> {
        match coin {
            "BTC" => Some(Self::perp(5)),
            "ETH" => Some(Self::perp(4)),
            "SOL" | "HYPE" | "ZEC" => Some(Self::perp(2)),
            "NEAR" | "WLD" => Some(Self::perp(1)),
            "LIT" | "PUMP" | "XRP" => Some(Self::perp(0)),
            _ => None,
        }
    }

    /// Check an order against Hyperliquid's perp order rules
    /// ([HL-TICK], DESIGN.md section 3): a positive size, a price with at
    /// most 5 significant figures unless it is a whole number, and an order
    /// value (limit price times size) of at least $10. The decimal limits
    /// are already enforced by the units of [`Px`] and [`Sz`].
    ///
    /// # Errors
    ///
    /// Returns the first rule the order breaks.
    pub fn check_order(self, px: Px, sz: Sz) -> Result<(), OrderRuleError> {
        if px.0 <= 0 || sz.0 == 0 {
            return Err(OrderRuleError::NotPositive);
        }
        // If one whole unit cannot fit, every positive price is fractional.
        let unit = 10_i64.checked_pow(self.px_decimals);
        if unit.is_none_or(|unit| px.0 % unit != 0) {
            let mut m = px.0;
            while m % 10 == 0 {
                m /= 10;
            }
            if m >= 100_000 {
                return Err(OrderRuleError::Tick);
            }
        }
        // px * sz in units of 10^-(px_decimals + sz_decimals) dollars.
        let value = u128::from(px.0.unsigned_abs()) * u128::from(sz.0);
        let decimals = self.px_decimals.saturating_add(self.sz_decimals);
        let min = 10_u128.checked_pow(decimals.saturating_add(1));
        if min.is_none_or(|min| value < min) {
            return Err(OrderRuleError::MinValue);
        }
        Ok(())
    }

    /// Parse a decimal price string exactly.
    ///
    /// # Errors
    ///
    /// Returns [`NumError`] if `s` is not a plain decimal, has more decimals than the
    /// scale allows, or overflows.
    pub fn parse_px(self, s: &str) -> Result<Px, NumError> {
        let v = parse_decimal(s, self.px_decimals)?;
        i64::try_from(v)
            .map(Px)
            .map_err(|_| NumError::Overflow(s.to_owned()))
    }

    /// Parse user-specified lots without the noise tolerance for node diffs.
    pub(crate) fn parse_sz_exact(self, s: &str) -> Result<Sz, NumError> {
        parse_decimal(s, self.sz_decimals).map(Sz)
    }

    /// Parse a decimal size string exactly.
    ///
    /// One slip in the source is undone: node book diffs print a few large
    /// sizes with float noise, such as `1701208.8999999999` for
    /// `1701208.9`. Text that reads as the same `f64` as a whole number of
    /// lots, or as one directly next to it, is that number of lots.
    ///
    /// # Errors
    ///
    /// Returns [`NumError`] if `s` is not a plain decimal, has more decimals than the
    /// scale allows, or overflows.
    pub fn parse_sz(self, s: &str) -> Result<Sz, NumError> {
        match parse_decimal(s, self.sz_decimals) {
            Err(e @ NumError::Precision(_)) => float_noise_to_lots(s, self.sz_decimals).ok_or(e),
            other => other,
        }
        .map(Sz)
    }

    /// Convert an Oxford fixed-point `u32` price (DESIGN.md 2.2) exactly.
    ///
    /// # Errors
    ///
    /// Returns [`NumError`] if the value has more decimals than the scale allows or
    /// overflows.
    pub fn oxford_px(self, enc: u32) -> Result<Px, NumError> {
        let v = oxford_fixed(enc, self.px_decimals)?;
        i64::try_from(v)
            .map(Px)
            .map_err(|_| NumError::Overflow(format!("{enc:#x}")))
    }

    /// Convert an Oxford fixed-point `u32` size exactly.
    ///
    /// # Errors
    ///
    /// Returns [`NumError`] if the value has more decimals than the scale allows or
    /// overflows.
    pub fn oxford_sz(self, enc: u32) -> Result<Sz, NumError> {
        oxford_fixed(enc, self.sz_decimals).map(Sz)
    }
}

/// An order rule of Hyperliquid's that an order breaks
/// ([`Scale::check_order`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderRuleError {
    /// Price or size is zero or negative.
    NotPositive,
    /// A fractional price with more than 5 significant figures.
    Tick,
    /// Order value under $10.
    MinValue,
}

impl fmt::Display for OrderRuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotPositive => "price and size must be positive",
            Self::Tick => "a fractional price may have at most 5 significant figures",
            Self::MinValue => "order value must be at least $10",
        })
    }
}

impl std::error::Error for OrderRuleError {}

/// Errors from exact number conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NumError {
    /// Not a plain non-negative decimal.
    Syntax(String),
    /// More decimals than the coin's scale allows.
    Precision(String),
    /// Value does not fit.
    Overflow(String),
}

impl fmt::Display for NumError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(s) => write!(f, "not a decimal: {s:?}"),
            Self::Precision(s) => write!(f, "too many decimals for scale: {s:?}"),
            Self::Overflow(s) => write!(f, "value overflows: {s:?}"),
        }
    }
}

impl std::error::Error for NumError {}

/// Parse `"123.45"` into an integer in units of `10^-decimals`.
fn parse_decimal(s: &str, decimals: u32) -> Result<u64, NumError> {
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    if int.is_empty()
        || !int.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(NumError::Syntax(s.to_owned()));
    }
    let frac = frac.trim_end_matches('0');
    let frac_len = u32::try_from(frac.len()).map_err(|_| NumError::Precision(s.to_owned()))?;
    if frac_len > decimals {
        return Err(NumError::Precision(s.to_owned()));
    }
    let overflow = || NumError::Overflow(s.to_owned());
    let mut v: u64 = 0;
    for b in int.bytes().chain(frac.bytes()) {
        v = v
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(b - b'0')))
            .ok_or_else(overflow)?;
    }
    scale_up(v, decimals - frac_len).ok_or_else(overflow)
}

/// Zero fits at any scale, even if one whole unit does not.
fn scale_up(value: u64, decimals: u32) -> Option<u64> {
    if value == 0 {
        return Some(0);
    }
    value.checked_mul(10_u64.checked_pow(decimals)?)
}

/// The lots whose `f64` value is the one `s` prints or directly next to it.
#[cold]
fn float_noise_to_lots(s: &str, decimals: u32) -> Option<u64> {
    let printed: f64 = s.parse().ok()?;
    // Every finite f64 is an integer multiple of 2^-1074, so printing
    // any more decimals would only pad the result with zeros.
    let nearest = format!("{printed:.*}", decimals.min(1074) as usize);
    let lots = parse_decimal(&nearest, decimals).ok()?;
    let exact: f64 = nearest.parse().ok()?;
    (exact.to_bits().abs_diff(printed.to_bits()) <= 1).then_some(lots)
}

fn oxford_fixed(enc: u32, decimals: u32) -> Result<u64, NumError> {
    let src_dec = enc >> 29;
    let mantissa = u64::from(enc & 0x1FFF_FFFF);
    if src_dec <= decimals {
        scale_up(mantissa, decimals - src_dec)
            .ok_or_else(|| NumError::Overflow(format!("{enc:#x}")))
    } else {
        let div = 10u64.pow(src_dec - decimals);
        if mantissa % div == 0 {
            Ok(mantissa / div)
        } else {
            Err(NumError::Precision(format!("{enc:#x}")))
        }
    }
}

#[cfg(test)]
#[allow(clippy::decimal_bitwise_operands)]
mod tests {
    use super::*;

    #[test]
    fn wide_scales_do_not_wrap_or_panic() {
        let wide = Scale {
            px_decimals: 20,
            sz_decimals: 20,
        };
        assert_eq!(wide.parse_px("0"), Ok(Px(0)));
        assert_eq!(wide.parse_sz("0.1"), Ok(Sz(10_000_000_000_000_000_000)));
        assert_eq!(wide.parse_sz("1"), Err(NumError::Overflow("1".into())));
        assert_eq!(wide.oxford_px(0), Ok(Px(0)));
        assert_eq!(wide.oxford_sz(1), Err(NumError::Overflow("0x1".into())));
        assert_eq!(
            wide.oxford_sz((1 << 29) | 2),
            Err(NumError::Overflow("0x20000002".into()))
        );
        assert_eq!(
            wide.check_order(Px(123_456), Sz(1)),
            Err(OrderRuleError::Tick)
        );
        assert_eq!(
            wide.check_order(Px(1), Sz(u64::MAX)),
            Err(OrderRuleError::MinValue)
        );
    }

    #[test]
    fn parses_decimals_exactly() {
        let s = Scale::perp(5);
        assert_eq!(s.parse_px("90270.0"), Ok(Px(902_700)));
        assert_eq!(s.parse_px("90270"), Ok(Px(902_700)));
        assert_eq!(s.parse_sz("0.00031"), Ok(Sz(31)));
        assert_eq!(s.parse_sz("0.0"), Ok(Sz(0)));
        assert!(matches!(
            s.parse_px("90270.05"),
            Err(NumError::Precision(_))
        ));
        assert!(matches!(s.parse_sz("-1"), Err(NumError::Syntax(_))));
        assert!(matches!(s.parse_sz(".5"), Err(NumError::Syntax(_))));
    }

    /// The first two texts are in the book diffs of WLD, 2026-07-08 09:00 UTC, in the
    /// July 2026 dataset.
    #[test]
    fn a_size_with_float_noise_is_the_whole_lot_it_stands_for() {
        let wld = Scale::perp(1);
        assert_eq!(wld.parse_sz("1701208.8999999999"), Ok(Sz(17_012_089)));
        assert_eq!(wld.parse_sz("3374709.7999999998"), Ok(Sz(33_747_098)));
        assert_eq!(wld.parse_sz("0.30000000000000004"), Ok(Sz(3)));
        // Four steps off, or a real extra decimal, is still refused, and a
        // price never gets the allowance.
        for text in ["1701208.8999999990", "1701208.89", "0.05", "0.0000001"] {
            assert!(matches!(wld.parse_sz(text), Err(NumError::Precision(_))));
        }
        let off = Scale::perp(5).parse_px("1701208.8999999999");
        assert!(matches!(off, Err(NumError::Precision(_))));
    }

    /// Hyperliquid's order rules ([HL-TICK], and its error "Order must
    /// have minimum value of $10."), on the outside audit's vectors.
    #[test]
    fn order_rules_follow_hyperliquid() {
        let btc = Scale::for_coin("BTC").unwrap();
        let eth = Scale::for_coin("ETH").unwrap();
        let px = |s: Scale, v: &str| s.parse_px(v).unwrap();
        let sz = |s: Scale, v: &str| s.parse_sz(v).unwrap();
        let check = |s: Scale, p: &str, z: &str| s.check_order(px(s, p), sz(s, z));
        // Six significant figures fit BTC's one decimal but not the rule.
        assert_eq!(check(btc, "90000.1", "0.001"), Err(OrderRuleError::Tick));
        assert_eq!(check(btc, "90325.1", "0.001"), Err(OrderRuleError::Tick));
        assert_eq!(check(btc, "90325", "0.001"), Ok(()));
        // A whole-number price is always allowed.
        assert_eq!(check(btc, "123456", "0.001"), Ok(()));
        // $9 fails, $10 passes.
        assert_eq!(
            check(btc, "100000", "0.00009"),
            Err(OrderRuleError::MinValue)
        );
        assert_eq!(check(btc, "100000", "0.0001"), Ok(()));
        // A trailing fractional zero is not significant.
        assert_eq!(check(eth, "1234.50", "0.1"), Ok(()));
        assert_eq!(check(eth, "1234.56", "0.1"), Err(OrderRuleError::Tick));
        assert_eq!(
            btc.check_order(Px(0), Sz(100)),
            Err(OrderRuleError::NotPositive)
        );
        assert_eq!(
            btc.check_order(Px(900_000), Sz(0)),
            Err(OrderRuleError::NotPositive)
        );
    }

    #[test]
    fn perp_prices_have_six_decimals_less_the_size_decimals() {
        // BTC alone cannot tell 6 - 5 from 6 / 5.
        for (sz_decimals, px_decimals) in [(0, 6), (2, 4), (5, 1), (6, 0)] {
            let expected = Scale {
                px_decimals,
                sz_decimals,
            };
            assert_eq!(Scale::perp(sz_decimals), expected);
        }
        assert_eq!(Scale::for_coin("BTC"), Some(Scale::perp(5)));
        assert_eq!(Scale::for_coin("ETH"), Some(Scale::perp(4)));
        assert_eq!(Scale::for_coin("SOL"), Some(Scale::perp(2)));
        assert_eq!(Scale::for_coin("HYPE"), Some(Scale::perp(2)));
        assert_eq!(Scale::for_coin("NEAR"), Some(Scale::perp(1)));
        assert_eq!(Scale::for_coin("XRP"), Some(Scale::perp(0)));
        assert_eq!(Scale::for_coin("DOGE"), None);
    }

    #[test]
    fn errors_say_what_is_wrong_and_quote_the_input() {
        let s = Scale::perp(5);
        let message = |text: &str| s.parse_sz(text).unwrap_err().to_string();
        assert_eq!(message("-1"), "not a decimal: \"-1\"");
        assert_eq!(
            message("0.000001"),
            "too many decimals for scale: \"0.000001\""
        );
        assert_eq!(
            message("99999999999999999999"),
            "value overflows: \"99999999999999999999\""
        );
    }

    #[test]
    fn oxford_encoding_matches_schema_example() {
        // SCHEMA.md: 96,543.21 encodes as (2 << 29) | 9654321.
        let s = Scale {
            px_decimals: 2,
            sz_decimals: 5,
        };
        assert_eq!(s.oxford_px((2 << 29) | 9_654_321), Ok(Px(9_654_321)));
        let btc = Scale::perp(5);
        assert_eq!(btc.oxford_px((1 << 29) | 902_700), Ok(Px(902_700)));
        assert!(btc.oxford_px((2 << 29) | 9_654_321).is_err());
        assert_eq!(btc.oxford_px((2 << 29) | 9_027_000), Ok(Px(902_700)));
    }
}
