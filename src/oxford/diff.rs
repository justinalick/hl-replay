//! Raw book diff JSON lines (DESIGN.md 2.3, Oxford SCHEMA.md section 4).

use serde::Deserialize;

use super::IngestError;
use crate::event::Side;
use crate::num::{Px, Scale, Sz};

/// The change carried by one diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    /// `{"new": {"sz": .., "insertBefore": ..}}`
    New {
        /// Resting size.
        sz: Sz,
        /// The resting order this one goes directly in front of, when an ALO
        /// priority fee bought the place. `None` joins the back of the level.
        /// December 2025 data never has it; node data has it from July 2026.
        insert_before: Option<u64>,
    },
    /// `{"update": {"origSz": .., "newSz": ..}}`; `orig` is the size before this fill.
    Update {
        /// Size before the fill.
        orig: Sz,
        /// Size after the fill.
        new: Sz,
    },
    /// `"remove"`
    Remove,
}

/// One parsed diff. `user` is ignored, never stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawDiff {
    /// Order id.
    pub oid: u64,
    /// Side.
    pub side: Side,
    /// Price.
    pub px: Px,
    /// Change.
    pub kind: DiffKind,
}

#[derive(Deserialize)]
struct Line<'a> {
    oid: u64,
    coin: &'a str,
    side: &'a str,
    px: &'a str,
    #[serde(borrow)]
    raw_book_diff: Body<'a>,
}

enum Body<'a> {
    Word(&'a str),
    Obj(Obj<'a>),
}

impl<'de: 'a, 'a> Deserialize<'de> for Body<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V<'a>(std::marker::PhantomData<&'a ()>);
        impl<'de: 'a, 'a> serde::de::Visitor<'de> for V<'a> {
            type Value = Body<'a>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("diff body")
            }
            fn visit_borrowed_str<E: serde::de::Error>(
                self,
                v: &'de str,
            ) -> Result<Self::Value, E> {
                Ok(Body::Word(v))
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                m: M,
            ) -> Result<Self::Value, M::Error> {
                Obj::deserialize(serde::de::value::MapAccessDeserializer::new(m)).map(Body::Obj)
            }
        }
        d.deserialize_any(V(std::marker::PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Obj<'a> {
    New {
        sz: &'a str,
        #[serde(rename = "insertBefore", default)]
        insert_before: Option<u64>,
    },
    Update {
        #[serde(rename = "origSz")]
        orig_sz: &'a str,
        #[serde(rename = "newSz")]
        new_sz: &'a str,
    },
}

/// Parse JSON lines, keeping only `coin`. Lines for other coins are skipped.
///
/// # Errors
///
/// Returns [`IngestError`] on a line that is not valid JSON in the Oxford schema, or a
/// price or size that does not fit `scale`.
pub fn parse_diffs(text: &[u8], coin: &str, scale: Scale) -> Result<Vec<RawDiff>, IngestError> {
    let mut out = Vec::new();
    for (index, line) in text.split(|&b| b == b'\n').enumerate() {
        if line.is_empty() {
            continue;
        }
        let err = |msg: String| IngestError::Record { index, msg };
        let l = match fast_line(line) {
            Some(l) => l,
            None => serde_json::from_slice(line).map_err(|e| err(e.to_string()))?,
        };
        if l.coin != coin {
            continue;
        }
        let side = match l.side {
            "B" => Side::Bid,
            "A" => Side::Ask,
            s => return Err(err(format!("unknown side {s:?}"))),
        };
        let num = |e: crate::num::NumError| err(e.to_string());
        let kind = match l.raw_book_diff {
            Body::Word("remove") => DiffKind::Remove,
            Body::Word(w) => return Err(err(format!("unknown raw_book_diff {w:?}"))),
            Body::Obj(Obj::New { sz, insert_before }) => DiffKind::New {
                sz: scale.parse_sz(sz).map_err(num)?,
                insert_before,
            },
            Body::Obj(Obj::Update { orig_sz, new_sz }) => DiffKind::Update {
                orig: scale.parse_sz(orig_sz).map_err(num)?,
                new: scale.parse_sz(new_sz).map_err(num)?,
            },
        };
        out.push(RawDiff {
            oid: l.oid,
            side,
            px: scale.parse_px(l.px).map_err(num)?,
            kind,
        });
    }
    Ok(out)
}

/// Read a line in the exact layout Oxford writes (with or without a node's
/// `insertBefore`), keys in its order and no whitespace, much faster than serde. Returns `None` on anything else,
/// including any string with an escape or a byte outside printable ASCII,
/// and the caller then parses the line with serde: what a line means never
/// depends on which of the two read it.
fn fast_line(line: &[u8]) -> Option<Line<'_>> {
    let mut r = Cursor { b: line, at: 0 };
    r.tag(b"{\"oid\":")?;
    let oid = r.uint()?;
    r.tag(b",\"coin\":\"")?;
    let coin = r.str()?;
    r.tag(b",\"side\":\"")?;
    let side = r.str()?;
    r.tag(b",\"px\":\"")?;
    let px = r.str()?;
    r.tag(b",\"raw_book_diff\":")?;
    let raw_book_diff = if r.tag(b"\"remove\"").is_some() {
        Body::Word("remove")
    } else if r.tag(b"{\"new\":{\"sz\":\"").is_some() {
        let sz = r.str()?;
        let insert_before = match r.tag(b",\"insertBefore\":") {
            Some(()) => Some(r.uint()?),
            None => None,
        };
        r.tag(b"}}")?;
        Body::Obj(Obj::New { sz, insert_before })
    } else {
        r.tag(b"{\"update\":{\"origSz\":\"")?;
        let orig_sz = r.str()?;
        r.tag(b",\"newSz\":\"")?;
        let new_sz = r.str()?;
        r.tag(b"}}")?;
        Body::Obj(Obj::Update { orig_sz, new_sz })
    };
    r.tag(b"}")?;
    (r.at == line.len()).then_some(Line {
        oid,
        coin,
        side,
        px,
        raw_book_diff,
    })
}

struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    /// Step over `t` if the input continues with it.
    fn tag(&mut self, t: &[u8]) -> Option<()> {
        self.b[self.at..].starts_with(t).then(|| self.at += t.len())
    }

    /// A JSON unsigned integer that fits a `u64`, with no leading zero.
    fn uint(&mut self) -> Option<u64> {
        let digits = self.b[self.at..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        let d = &self.b[self.at..self.at + digits];
        if d.is_empty() || (d.len() > 1 && d[0] == b'0') {
            return None;
        }
        let mut v: u64 = 0;
        for &c in d {
            v = v.checked_mul(10)?.checked_add(u64::from(c - b'0'))?;
        }
        self.at += digits;
        Some(v)
    }

    /// The rest of a string whose opening quote is already read, and its
    /// closing quote. Only printable ASCII other than a backslash.
    fn str(&mut self) -> Option<&'a str> {
        let rest = &self.b[self.at..];
        let len = rest.iter().position(|&c| c == b'"')?;
        let s = &rest[..len];
        if !s.iter().all(|&c| (0x20..0x7f).contains(&c) && c != b'\\') {
            return None;
        }
        self.at += len + 1;
        std::str::from_utf8(s).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What serde reads from `line`, in the fast path's terms.
    fn by_serde(line: &[u8]) -> Option<(u64, String, String, String, String)> {
        serde_json::from_slice::<Line>(line).ok().map(|l| key(&l))
    }

    fn key(l: &Line) -> (u64, String, String, String, String) {
        let body = match &l.raw_book_diff {
            Body::Word(w) => format!("word {w}"),
            Body::Obj(Obj::New { sz, insert_before }) => format!("new {sz} {insert_before:?}"),
            Body::Obj(Obj::Update { orig_sz, new_sz }) => format!("update {orig_sz} {new_sz}"),
        };
        (l.oid, l.coin.into(), l.side.into(), l.px.into(), body)
    }

    #[test]
    fn fast_path_reads_what_serde_reads_or_declines() {
        let lines: [&[u8]; 17] = [
            br#"{"oid":1,"coin":"BTC","side":"B","px":"90270.0","raw_book_diff":{"new":{"sz":"0.00031"}}}"#,
            br#"{"oid":2,"coin":"ETH","side":"A","px":"2964.0","raw_book_diff":"remove"}"#,
            br#"{"oid":18446744073709551615,"coin":"BTC","side":"B","px":"1","raw_book_diff":{"update":{"origSz":"0.00031","newSz":"0.0001"}}}"#,
            br#"{"oid":4,"coin":"BTC","side":"B","px":"1","raw_book_diff":{"new":{"sz":"1","insertBefore":3}}}"#,
            // Declined, and serde decides.
            br#"{"oid":18446744073709551616,"coin":"BTC","side":"B","px":"1","raw_book_diff":"remove"}"#,
            br#"{"oid":01,"coin":"BTC","side":"B","px":"1","raw_book_diff":"remove"}"#,
            br#"{"oid":1, "coin":"BTC","side":"B","px":"1","raw_book_diff":"remove"}"#,
            br#"{"coin":"BTC","oid":1,"side":"B","px":"1","raw_book_diff":"remove"}"#,
            br#"{"oid":1,"coin":"B\u0054C","side":"B","px":"1","raw_book_diff":"remove"}"#,
            br#"{"oid":1,"coin":"BTC","side":"B","px":"1","raw_book_diff":"gone"}"#,
            br#"{"oid":1,"coin":"BTC","side":"B","px":"1","raw_book_diff":"remove"} "#,
            br#"{"oid":1,"coin":"BTC","side":"B","px":"1","raw_book_diff":"remove"}}"#,
            br#"{"oid":1,"coin":"BTC","side":"B","px":"1","raw_book_diff":{"new":{"sz":"1","x":1}}}"#,
            br#"{"oid":4,"coin":"BTC","side":"B","px":"1","raw_book_diff":{"new":{"sz":"1","insertBefore":null}}}"#,
            br#"{"oid":4,"coin":"BTC","side":"B","px":"1","raw_book_diff":{"new":{"insertBefore":3,"sz":"1"}}}"#,
            br#"{"oid":1,"coin":"BTC","side":"B","px":"1","raw_book_diff":{"new":{"sz":"1"}}"#,
            br#"{"oid":1,"coin":"BTC","side":"B","px":"1","raw_book_diff":{"new":{"sz":"1"}},"x":2}"#,
        ];
        for (i, line) in lines.iter().enumerate() {
            let fast = fast_line(line).map(|l| key(&l));
            assert_eq!(fast.is_some(), i < 4, "line {i}");
            if let Some(f) = fast {
                assert_eq!(Some(f), by_serde(line), "line {i}");
            }
        }
    }

    #[test]
    fn fast_path_takes_every_fixture_line_and_agrees_with_serde() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz"
        );
        let Ok(text) = super::super::read_gz(std::path::Path::new(path)) else {
            // The fixture is not in the published crate.
            return;
        };
        let mut n = 0;
        for line in text.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
            let fast = fast_line(line).expect("canonical layout");
            assert_eq!(Some(key(&fast)), by_serde(line));
            n += 1;
        }
        assert!(n > 100_000, "{n} lines");
    }

    #[test]
    fn parses_all_three_kinds_and_filters_coin() {
        let text = br#"{"oid":1,"coin":"BTC","side":"B","px":"90270.0","raw_book_diff":{"new":{"sz":"0.00031"}}}
{"oid":2,"coin":"ETH","side":"A","px":"2964.0","raw_book_diff":"remove"}
{"oid":1,"coin":"BTC","side":"B","px":"90270.0","raw_book_diff":{"update":{"origSz":"0.00031","newSz":"0.0001"}}}
{"oid":1,"coin":"BTC","side":"B","px":"90270.0","raw_book_diff":"remove"}
"#;
        let d = parse_diffs(text, "BTC", Scale::perp(5)).unwrap();
        assert_eq!(d.len(), 3);
        assert_eq!(
            d[0].kind,
            DiffKind::New {
                sz: Sz(31),
                insert_before: None
            }
        );
        assert_eq!(
            d[1].kind,
            DiffKind::Update {
                orig: Sz(31),
                new: Sz(10)
            }
        );
        assert_eq!(d[2].kind, DiffKind::Remove);
        assert_eq!(d[0].px, Px(902_700));
    }

    #[test]
    fn rejects_unknown_side_and_kind() {
        let s = Scale::perp(5);
        assert!(
            parse_diffs(
                br#"{"oid":1,"coin":"BTC","side":"X","px":"1.0","raw_book_diff":"remove"}"#,
                "BTC",
                s
            )
            .is_err()
        );
        assert!(
            parse_diffs(
                br#"{"oid":1,"coin":"BTC","side":"A","px":"1.0","raw_book_diff":"gone"}"#,
                "BTC",
                s
            )
            .is_err()
        );
    }
}
