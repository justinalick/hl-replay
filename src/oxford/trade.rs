//! Trades as JSON lines (DESIGN.md 2.4, Oxford SCHEMA.md section 3).
//!
//! The trade file is the only stream that dates every fill: book diffs
//! carry no time, and a resting order has no order status for a fill that
//! leaves it size. Each trade names the resting order it filled, so the
//! join gives every fill its trade's block time and reconciliation fails
//! when fills and trades disagree.

use std::borrow::Cow;

use serde::Deserialize;

use super::IngestError;
use crate::event::Side;
use crate::node::is_book_dir;
use crate::num::{Px, Scale, Sz};

/// One trade: a resting order (the maker) filled by an aggressing order
/// (the taker). Trader addresses, positions and client order ids in the
/// source are ignored, never stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trade {
    /// Block time in ns.
    pub ts_ns: u64,
    /// Execution price, which is the resting order's price.
    pub px: Px,
    /// Size.
    pub sz: Sz,
    /// Book side of the resting order.
    pub maker_side: Side,
    /// Oid of the resting order.
    pub maker_oid: u64,
    /// Oid of the aggressing order.
    pub taker_oid: u64,
    /// The aggressing order is a TWAP slice.
    pub taker_twap: bool,
    /// Either side's `dir` is one no order book trade has, such as "Net Child
    /// Vaults". Always false when the file has no `dir`.
    pub off_book: bool,
}

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(borrow)]
    coin: Cow<'a, str>,
    #[serde(borrow)]
    side: Cow<'a, str>,
    #[serde(borrow)]
    time: Cow<'a, str>,
    #[serde(borrow)]
    px: Cow<'a, str>,
    #[serde(borrow)]
    sz: Cow<'a, str>,
    #[serde(borrow)]
    side_info: [Party<'a>; 2],
}

/// One counterparty. `side_info` lists the buyer first, then the seller.
#[derive(Deserialize)]
#[serde(remote = "Self")]
struct Party<'a> {
    oid: u64,
    #[serde(default)]
    twap_id: Option<u64>,
    #[serde(default, borrow)]
    dir: Option<Cow<'a, str>>,
}

/// Objects only. A derived struct also reads a list of its fields in order,
/// so `[7]` would pass for an order ID.
impl<'de: 'a, 'a> Deserialize<'de> for Party<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> serde::de::Visitor<'de> for Object {
            type Value = Party<'de>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object with an order ID")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, m: A) -> Result<Party<'de>, A::Error> {
                Party::deserialize(serde::de::value::MapAccessDeserializer::new(m))
            }
        }
        d.deserialize_map(Object)
    }
}

/// Parse JSON lines, keeping only `coin`. Lines for other coins are skipped.
///
/// # Errors
///
/// Returns [`IngestError`] on a line that is not valid JSON in the Oxford schema, a
/// time, price or size that does not parse exactly, or a time that goes backwards.
pub fn parse_trades(text: &[u8], coin: &str, scale: Scale) -> Result<Vec<Trade>, IngestError> {
    let mut out = Vec::new();
    let mut prev = 0;
    for (index, line) in text.split(|&b| b == b'\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        let err = |msg: String| IngestError::Record { index, msg };
        let l: Line = serde_json::from_slice(line).map_err(|e| err(e.to_string()))?;
        if l.coin != coin {
            continue;
        }
        let ts_ns = parse_time_ns(&l.time).ok_or_else(|| err(format!("bad time {:?}", l.time)))?;
        if ts_ns < prev {
            return Err(err(format!("time {ts_ns} is before previous {prev}")));
        }
        prev = ts_ns;
        let [buyer, seller] = l.side_info;
        let off_book = [&buyer, &seller]
            .iter()
            .any(|p| p.dir.as_deref().is_some_and(|d| !is_book_dir(d)));
        // `side` is the aggressor: a buy aggressor lifts a resting ask.
        let (maker_side, maker, taker) = match l.side.as_ref() {
            "B" => (Side::Ask, seller, buyer),
            "A" => (Side::Bid, buyer, seller),
            s => return Err(err(format!("unknown side {s:?}"))),
        };
        let num = |e: crate::num::NumError| err(e.to_string());
        out.push(Trade {
            ts_ns,
            px: scale.parse_px(&l.px).map_err(num)?,
            sz: scale.parse_sz(&l.sz).map_err(num)?,
            maker_side,
            maker_oid: maker.oid,
            taker_oid: taker.oid,
            taker_twap: taker.twap_id.is_some(),
            off_book,
        });
    }
    Ok(out)
}

/// Nanoseconds since the Unix epoch of `2025-12-01T00:00:00.123456789`: UTC,
/// no zone suffix, zero to nine fractional digits.
pub(crate) fn parse_time_ns(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    let layout = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if b.len() < 19 || layout.iter().any(|&(i, c)| b[i] != c) {
        return None;
    }
    let num = |lo: usize, hi: usize| -> Option<u64> {
        b[lo..hi].iter().try_fold(0u64, |acc, &c| {
            c.is_ascii_digit().then(|| acc * 10 + u64::from(c - b'0'))
        })
    };
    let (year, month, day) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hour, minute, second) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => 28 + u64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    let in_range = (1..=days).contains(&day);
    // POSIX time has no distinct leap second. Accepting :60 would
    // silently assign it the timestamp of the next minute.
    if year < 1970 || !in_range || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let frac = match b.len() {
        19 => 0,
        21..=29 if b[19] == b'.' => {
            let digits = u32::try_from(b.len() - 20).ok()?;
            num(20, b.len())? * 10u64.pow(9 - digits)
        }
        _ => return None,
    };
    let secs = days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second;
    secs.checked_mul(1_000_000_000)?.checked_add(frac)
}

/// Days from 1970-01-01 to a proleptic Gregorian date in 1970 or later
/// (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    // Years start in March, so a leap day is the last day of its year.
    let y = if month <= 2 { year - 1 } else { year };
    let (era, era_year) = (y / 400, y % 400);
    let since_march = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let era_day = era_year * 365 + era_year / 4 - era_year / 100 + since_march;
    era * 146_097 + era_day - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dir_no_book_trade_has_marks_the_trade() {
        let off_book = |dirs: [&str; 2]| {
            let [a, b] = dirs;
            let text = format!(
                r#"{{"coin":"BTC","side":"B","time":"2026-07-22T20:04:20","px":"1.0","sz":"1.0","side_info":[{{"oid":1{a}}},{{"oid":2{b}}}]}}"#
            );
            parse_trades(text.as_bytes(), "BTC", Scale::perp(5)).unwrap()[0].off_book
        };
        let (open, net) = (r#","dir":"Open Long""#, r#","dir":"Net Child Vaults""#);
        assert!(!off_book(["", ""]));
        assert!(!off_book([open, open]));
        assert!(off_book([net, net]));
        assert!(off_book([open, net]));
    }

    #[test]
    fn times_parse_to_epoch_ns() {
        for (s, want) in [
            ("1970-01-01T00:00:00", 0),
            ("2000-03-01T00:00:00", 951_868_800_000_000_000),
            ("2024-02-29T12:00:00.5", 1_709_208_000_500_000_000),
            // First block of the fixture: equals the first order-status ts.
            ("2025-11-30T23:59:59.867476878", 1_764_547_199_867_476_878),
            ("2025-12-31T23:59:59.833555", 1_767_225_599_833_555_000),
        ] {
            assert_eq!(parse_time_ns(s), Some(want), "{s}");
        }
        for bad in [
            "",
            "2025-12-01",
            "2025-12-01 00:00:00",
            "2025-13-01T00:00:00",
            "2025-00-01T00:00:00",
            "2025-12-00T00:00:00",
            "2025-12-32T00:00:00",
            "2025-04-31T00:00:00",
            "2025-02-29T00:00:00",
            "2100-02-29T00:00:00",
            "2025-12-01T24:00:00",
            "2025-12-01T00:60:00",
            "2025-12-01T00:00:60",
            "2025-12-01T00:00:00.",
            "2025-12-01T00:00:00,5",
            "2025-12-01T00:00:00 5",
            "2025-12-01T00:00:00.1234567890",
            "2025-12-01T00:00:00Z",
            "2025-12-01T00:00:00.1Z",
            "2025-12-01T00:00:+1",
            "1969-12-31T23:59:59",
        ] {
            assert_eq!(parse_time_ns(bad), None, "{bad}");
        }
    }

    #[test]
    fn maker_is_the_side_the_aggressor_hits() {
        // The same two counterparties, once with each aggressor. Trader
        // fields of the source schema are present and ignored.
        let text = br#"{"coin":"BTC","side":"B","time":"2025-12-01T00:00:00.000000001","px":"90326.0","sz":"0.00022","hash":"h","trade_dir_override":"Na","side_info":[{"user":"u1","start_pos":"0.1","oid":11,"twap_id":null,"cloid":null},{"user":"u2","start_pos":"-0.2","oid":22,"twap_id":null,"cloid":"c"}]}
{"coin":"ETH","side":"A","time":"2025-12-01T00:00:00.000000002","px":"2964.0","sz":"1.0","side_info":[{"oid":1,"twap_id":null},{"oid":2,"twap_id":null}]}
{"coin":"BTC","side":"A","time":"2025-12-01T00:00:00.000000003","px":"90325.0","sz":"0.00031","side_info":[{"oid":11},{"oid":22,"twap_id":1418260}]}
"#;
        let t = parse_trades(text, "BTC", Scale::perp(5)).unwrap();
        assert_eq!(t.len(), 2);
        let ns = 1_764_547_200_000_000_000;
        assert_eq!(
            t[0],
            Trade {
                ts_ns: ns + 1,
                px: Px(903_260),
                sz: Sz(22),
                maker_side: Side::Ask,
                maker_oid: 22,
                taker_oid: 11,
                taker_twap: false,
                off_book: false,
            }
        );
        assert_eq!(
            t[1],
            Trade {
                ts_ns: ns + 3,
                px: Px(903_250),
                sz: Sz(31),
                maker_side: Side::Bid,
                maker_oid: 11,
                taker_oid: 22,
                taker_twap: true,
                off_book: false,
            }
        );
    }

    #[test]
    fn rejects_bad_side_time_and_order() {
        let s = Scale::perp(5);
        let line = |side: &str, time: &str| {
            format!(
                r#"{{"coin":"BTC","side":"{side}","time":"{time}","px":"1.0","sz":"1.0","side_info":[{{"oid":1}},{{"oid":2}}]}}"#
            )
        };
        let ok = line("A", "2025-12-01T00:00:01");
        assert_eq!(parse_trades(ok.as_bytes(), "BTC", s).unwrap().len(), 1);
        assert!(parse_trades(line("X", "2025-12-01T00:00:01").as_bytes(), "BTC", s).is_err());
        assert!(parse_trades(line("A", "yesterday").as_bytes(), "BTC", s).is_err());
        let back = format!("{ok}\n{}", line("A", "2025-12-01T00:00:00"));
        let msg = parse_trades(back.as_bytes(), "BTC", s)
            .unwrap_err()
            .to_string();
        assert!(msg.contains("is before previous"), "{msg}");
    }
}
