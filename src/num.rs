//! Exact fixed-point prices and sizes.
//!
//! Hyperliquid perp prices have at most `6 - szDecimals` decimals and sizes at
//! most `szDecimals` decimals (DESIGN.md section 3, [HL-TICK]). Both are stored
//! as integers in those units, so no float ever touches the book.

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
    /// Only BTC is listed: its `szDecimals = 5` is consistent with every
    /// record in the committed fixture. Other coins are added when a fixture
    /// verifies them.
    pub fn for_coin(coin: &str) -> Option<Self> {
        match coin {
            "BTC" => Some(Self::perp(5)),
            _ => None,
        }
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

    /// Parse a decimal size string exactly.
    ///
    /// # Errors
    ///
    /// Returns [`NumError`] if `s` is not a plain decimal, has more decimals than the
    /// scale allows, or overflows.
    pub fn parse_sz(self, s: &str) -> Result<Sz, NumError> {
        parse_decimal(s, self.sz_decimals).map(Sz)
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
    v.checked_mul(10u64.pow(decimals - frac_len))
        .ok_or_else(overflow)
}

fn oxford_fixed(enc: u32, decimals: u32) -> Result<u64, NumError> {
    let src_dec = enc >> 29;
    let mantissa = u64::from(enc & 0x1FFF_FFFF);
    if src_dec <= decimals {
        Ok(mantissa * 10u64.pow(decimals - src_dec))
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
        assert_eq!(Scale::for_coin("ETH"), None);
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
