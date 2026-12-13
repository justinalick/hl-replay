//! Raw book diff JSON lines (DESIGN.md 2.3, Oxford SCHEMA.md section 4).

use serde::Deserialize;

use super::IngestError;
use crate::event::Side;
use crate::num::{Px, Scale, Sz};

/// The change carried by one diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    /// `{"new": {"sz": ..}}`
    New {
        /// Resting size.
        sz: Sz,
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

#[derive(Deserialize)]
#[serde(untagged)]
enum Body<'a> {
    Word(&'a str),
    #[serde(borrow)]
    Obj(Obj<'a>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Obj<'a> {
    New {
        sz: &'a str,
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
        let l: Line = serde_json::from_slice(line).map_err(|e| err(e.to_string()))?;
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
            Body::Obj(Obj::New { sz }) => DiffKind::New {
                sz: scale.parse_sz(sz).map_err(num)?,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_three_kinds_and_filters_coin() {
        let text = br#"{"oid":1,"coin":"BTC","side":"B","px":"90270.0","raw_book_diff":{"new":{"sz":"0.00031"}}}
{"oid":2,"coin":"ETH","side":"A","px":"2964.0","raw_book_diff":"remove"}
{"oid":1,"coin":"BTC","side":"B","px":"90270.0","raw_book_diff":{"update":{"origSz":"0.00031","newSz":"0.0001"}}}
{"oid":1,"coin":"BTC","side":"B","px":"90270.0","raw_book_diff":"remove"}
"#;
        let d = parse_diffs(text, "BTC", Scale::perp(5)).unwrap();
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].kind, DiffKind::New { sz: Sz(31) });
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
