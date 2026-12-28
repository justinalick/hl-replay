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
    parse_diffs_into(&mut out, text, coin, scale)?;
    Ok(out)
}

/// [`parse_diffs`], with the diffs pushed onto `out`.
fn parse_diffs_into(
    out: &mut Vec<RawDiff>,
    text: &[u8],
    coin: &str,
    scale: Scale,
) -> Result<(), IngestError> {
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
    Ok(())
}

/// A text shorter than this per piece is not worth a thread.
const MIN_PIECE: usize = 1 << 20;

/// No line that parses is shorter than this: the five keys and their
/// punctuation take 47 bytes, and the shortest values 17 more. It only
/// sizes a piece's list before it is filled, so that the list never has to
/// move: a wrong guess costs a reallocation, not a diff.
const SHORTEST_LINE: usize = 64;

/// [`parse_diffs`] of one piece, into a list given its room at the start.
/// Lists that grow as they fill leave their outgrown copies behind in each
/// thread's own heap, which on an hour of BTC was 100 MB of memory.
fn parse_piece(piece: &[u8], coin: &str, scale: Scale) -> Result<Vec<RawDiff>, IngestError> {
    let mut out = Vec::with_capacity(piece.len() / SHORTEST_LINE + 1);
    parse_diffs_into(&mut out, piece, coin, scale)?;
    Ok(out)
}

/// [`parse_diffs`] with the text cut at line ends into up to `threads`
/// pieces, each parsed on a thread of its own. The diffs come back in the
/// order of the text, and an error is the one [`parse_diffs`] returns: the
/// first bad line, under its index in the whole text.
///
/// # Errors
///
/// As [`parse_diffs`].
///
/// # Panics
///
/// If a parser thread panics, which no input should cause.
pub fn parse_diffs_threaded(
    text: &[u8],
    coin: &str,
    scale: Scale,
    threads: usize,
) -> Result<Vec<RawDiff>, IngestError> {
    parse_pieces(text, coin, scale, threads).map(concat)
}

/// The diffs of each piece of `text`, in the order of the text: what
/// [`parse_diffs_threaded`] joins. A caller that owns the text can drop it
/// before [`concat`] copies the diffs into one list, which keeps the two
/// from being in memory together.
pub(super) fn parse_pieces(
    text: &[u8],
    coin: &str,
    scale: Scale,
    threads: usize,
) -> Result<Vec<Vec<RawDiff>>, IngestError> {
    parse_pieces_of(threads.min(text.len() / MIN_PIECE), text, coin, scale)
}

/// One list from the pieces', in order.
pub(super) fn concat(mut pieces: Vec<Vec<RawDiff>>) -> Vec<RawDiff> {
    if pieces.len() == 1 {
        return pieces.remove(0);
    }
    let mut out = Vec::with_capacity(pieces.iter().map(Vec::len).sum());
    for mut diffs in pieces {
        out.append(&mut diffs);
    }
    out
}

/// [`parse_diffs`] over `pieces` runs of whole lines, about equal in bytes.
fn parse_pieces_of(
    pieces: usize,
    text: &[u8],
    coin: &str,
    scale: Scale,
) -> Result<Vec<Vec<RawDiff>>, IngestError> {
    if pieces < 2 {
        return parse_diffs(text, coin, scale).map(|diffs| vec![diffs]);
    }
    // Piece i is text[starts[i]..starts[i + 1]], and starts after a newline.
    let mut starts = Vec::with_capacity(pieces + 1);
    let mut start = 0;
    starts.push(start);
    for i in 1..pieces {
        // A line longer than a share pushes the next cut past it.
        let from = (text.len() / pieces * i).max(start);
        let Some(end_of_line) = text[from..].iter().position(|&b| b == b'\n') else {
            break;
        };
        start = from + end_of_line + 1;
        starts.push(start);
    }
    starts.push(text.len());
    let parsed: Vec<Result<Vec<RawDiff>, IngestError>> = std::thread::scope(|s| {
        let rest: Vec<_> = starts
            .windows(2)
            .skip(1)
            .map(|w| {
                let piece = &text[w[0]..w[1]];
                s.spawn(move || parse_piece(piece, coin, scale))
            })
            .collect();
        let first = parse_piece(&text[..starts[1]], coin, scale);
        std::iter::once(first)
            .chain(
                rest.into_iter()
                    .map(|h| h.join().expect("a diff parser thread panicked")),
            )
            .collect()
    });
    let mut whole = Vec::with_capacity(parsed.len());
    for (piece, &start) in parsed.into_iter().zip(&starts) {
        match piece {
            Ok(diffs) => whole.push(diffs),
            // The first piece with a bad line holds the first bad line of
            // the text. It counted lines from its own start, which is the
            // start of the text or just past the end of a line.
            Err(IngestError::Record { index, msg }) => {
                let lines_before = text[..start].split(|&b| b == b'\n').count() - 1;
                return Err(IngestError::Record {
                    index: index + lines_before,
                    msg,
                });
            }
            Err(e) => return Err(e),
        }
    }
    Ok(whole)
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

    /// Lines of two coins, some blank, in every shape the parser reads.
    fn lines(n: u64) -> Vec<String> {
        (0..n)
            .map(|i| {
                let coin = if i % 3 == 0 { "ETH" } else { "BTC" };
                let body = match i % 4 {
                    0 => format!(r#"{{"new":{{"sz":"0.{:05}"}}}}"#, i % 9 + 1),
                    1 => format!(r#"{{"new":{{"sz":"0.5","insertBefore":{}}}}}"#, i + 7),
                    2 => r#"{"update":{"origSz":"0.5","newSz":"0.25"}}"#.to_string(),
                    _ => r#""remove""#.to_string(),
                };
                let side = if i % 2 == 0 { "B" } else { "A" };
                let line = format!(
                    r#"{{"oid":{i},"coin":"{coin}","side":"{side}","px":"{}.0","raw_book_diff":{body}}}"#,
                    90_000 + i
                );
                if i % 11 == 0 { format!("{line}\n") } else { line }
            })
            .collect()
    }

    /// However the text is cut, the pieces give the diffs of the whole, in
    /// order: with and without a last newline, with blank lines, with more
    /// pieces than lines, and with one line longer than a piece.
    #[test]
    fn pieces_parse_to_the_same_diffs_as_the_whole() {
        let s = Scale::perp(5);
        let mut texts = vec![Vec::new(), b"\n".to_vec(), b"\n\n\n".to_vec()];
        for n in [1, 2, 7, 40, 400] {
            let joined = lines(n).join("\n");
            texts.push(joined.clone().into_bytes());
            texts.push(format!("{joined}\n").into_bytes());
            texts.push(format!("\n\n{joined}\n\n").into_bytes());
        }
        // One line far longer than its share: serde reads its padding.
        let long = format!(
            r#"{{"oid":5,"coin":"BTC","side":"B","px":"1.0","raw_book_diff":{}"remove"}}"#,
            " ".repeat(5_000)
        );
        texts
            .push(format!("{}\n{long}\n{}", lines(9).join("\n"), lines(9).join("\n")).into_bytes());
        for text in &texts {
            let want = parse_diffs(text, "BTC", s).unwrap();
            for pieces in 0..=9 {
                assert_eq!(
                    parse_pieces_of(pieces, text, "BTC", s).map(concat).unwrap(),
                    want,
                    "{pieces} pieces of {} bytes",
                    text.len()
                );
            }
        }
        // Short texts stay on the calling thread, whatever is asked for.
        let text = lines(40).join("\n").into_bytes();
        assert_eq!(
            parse_diffs_threaded(&text, "BTC", s, 8).unwrap(),
            parse_diffs(&text, "BTC", s).unwrap()
        );
    }

    /// A bad line is reported as the whole text reports it, wherever the
    /// cuts fall: the first bad line, counted from the start of the text.
    #[test]
    fn pieces_report_the_first_bad_line_under_its_index_in_the_text() {
        let s = Scale::perp(5);
        let good = lines(120);
        for bad_at in [
            vec![0],
            vec![59],
            vec![119],
            vec![30, 31],
            vec![5, 110],
            vec![118, 119],
        ] {
            let mut l = good.clone();
            for &i in &bad_at {
                l[i] = r#"{"oid":1,"coin":"BTC","side":"X","px":"1.0","raw_book_diff":"remove"}"#
                    .into();
            }
            let text = l.join("\n").into_bytes();
            let want = parse_diffs(&text, "BTC", s).unwrap_err().to_string();
            assert!(want.starts_with("record "), "{want}");
            for pieces in 1..=9 {
                assert_eq!(
                    parse_pieces_of(pieces, &text, "BTC", s)
                        .unwrap_err()
                        .to_string(),
                    want,
                    "{pieces} pieces, bad lines {bad_at:?}"
                );
            }
        }
    }

    /// The pieces of the committed fixture give its diffs.
    #[test]
    fn pieces_of_the_fixture_parse_to_its_diffs() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/oxford/btc_20251201_00_book_diffs.jsonl.gz"
        );
        let text = super::super::read_gz(std::path::Path::new(path)).unwrap();
        let s = Scale::for_coin("BTC").unwrap();
        let want = parse_diffs(&text, "BTC", s).unwrap();
        assert!(want.len() > 100_000);
        for threads in [2, 3, 4, 7] {
            assert_eq!(
                parse_diffs_threaded(&text, "BTC", s, threads).unwrap(),
                want
            );
        }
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
