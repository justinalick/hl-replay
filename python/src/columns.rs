//! The event table as raw column bytes.
//!
//! `Session::events` hands Python one object per value: twelve lists of
//! three million objects for an hour of BTC, which Polars then reads back
//! into columns. Here each column is one run of bytes in the machine's own
//! byte order, which the wrapper turns into a column without a Python
//! object per value. The two give the same table; the tests hold them to it.
//!
//! Nothing here knows of Python: [`pack`] writes into buffers it is given.

use hyperghost::{Class, Event, EventKind, RemoveReason, Side, Sz};

/// Names of the `side` column, by code.
const SIDES: [&str; 2] = ["bid", "ask"];
/// Names of the `kind` column, by code.
const KINDS: [&str; 4] = ["add", "fill", "resize", "remove"];
/// Names of the `remove_reason` column, by code.
const REASONS: [&str; 4] = ["fill", "cancel", "system_cancel", "unknown"];
/// Names of the `class` column, by code.
const CLASSES: [&str; 4] = ["lead", "maker", "cancel", "taker"];

/// What stands for "no value" in a column of whole numbers. Every value is
/// an unsigned number that fits a signed one, so no value is negative.
const NO_INT: i64 = -1;

const fn side_code(side: Side) -> u8 {
    match side {
        Side::Bid => 0,
        Side::Ask => 1,
    }
}

const fn kind_code(kind: &EventKind) -> u8 {
    match kind {
        EventKind::Add { .. } => 0,
        EventKind::Fill { .. } => 1,
        EventKind::Resize { .. } => 2,
        EventKind::Remove { .. } => 3,
    }
}

const fn reason_code(reason: RemoveReason) -> u8 {
    match reason {
        RemoveReason::Fill => 0,
        RemoveReason::Cancel => 1,
        RemoveReason::SystemCancel(_) => 2,
        RemoveReason::Unknown => 3,
    }
}

const fn class_code(class: Class) -> u8 {
    match class {
        Class::Lead => 0,
        Class::Maker => 1,
        Class::Cancel => 2,
        Class::Taker => 3,
    }
}

/// The `side` column's word for a side. The lists of `Session::events` take
/// their words from here too, so the two tables cannot come to spell one
/// differently.
pub(crate) fn side_name(side: Side) -> &'static str {
    SIDES[usize::from(side_code(side))]
}

/// The `kind` column's word for a change.
pub(crate) fn kind_name(kind: &EventKind) -> &'static str {
    KINDS[usize::from(kind_code(kind))]
}

/// The `remove_reason` column's word for a reason.
pub(crate) fn reason_name(reason: RemoveReason) -> &'static str {
    REASONS[usize::from(reason_code(reason))]
}

/// The `class` column's word for a class.
pub(crate) fn class_name(class: Class) -> &'static str {
    CLASSES[usize::from(class_code(class))]
}

/// How the bytes of a column read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Signed 64-bit numbers.
    Int,
    /// As `Int`, with [`NO_INT`] in a row without a value.
    IntOrNone,
    /// 64-bit floats.
    Float,
    /// As `Float`, with NaN in a row without a value.
    FloatOrNone,
    /// One byte a row: an index into these words, or their count in a row
    /// without a value.
    Code(&'static [&'static str]),
}

impl Kind {
    /// Bytes per row.
    pub(crate) const fn width(self) -> usize {
        match self {
            Self::Code(_) => 1,
            Self::Int | Self::IntOrNone | Self::Float | Self::FloatOrNone => 8,
        }
    }

    /// What the wrapper is told the kind is.
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::IntOrNone => "int_or_none",
            Self::Float => "float",
            Self::FloatOrNone => "float_or_none",
            Self::Code(_) => "code",
        }
    }

    /// The words of a `Code` column, and none for the others.
    pub(crate) const fn words(self) -> &'static [&'static str] {
        match self {
            Self::Code(words) => words,
            Self::Int | Self::IntOrNone | Self::Float | Self::FloatOrNone => &[],
        }
    }
}

/// The columns of the table, in its order.
pub(crate) const COLUMNS: [(&str, Kind); 12] = [
    ("ts_ns", Kind::Int),
    ("height", Kind::IntOrNone),
    ("seq", Kind::Int),
    ("oid", Kind::Int),
    ("side", Kind::Code(&SIDES)),
    ("px", Kind::Float),
    ("kind", Kind::Code(&KINDS)),
    ("size_before", Kind::FloatOrNone),
    ("size_after", Kind::FloatOrNone),
    ("remove_reason", Kind::Code(&REASONS)),
    ("class", Kind::Code(&CLASSES)),
    ("insert_before", Kind::IntOrNone),
];

/// Writes the eight bytes of row `row`.
fn put(column: &mut [u8], row: usize, bytes: [u8; 8]) {
    column[row * 8..][..8].copy_from_slice(&bytes);
}

/// A column of whole numbers that many tables leave empty: Oxford files
/// have no block height, and few orders pay to be placed ahead of another.
/// Nothing is written before the first value, so [`pack`] makes no pass
/// over an empty one and can say that it is empty.
struct Sparse<'a> {
    bytes: &'a mut [u8],
    used: bool,
}

impl Sparse<'_> {
    fn put(&mut self, row: usize, value: Option<i64>) {
        let Some(value) = value.or(self.used.then_some(NO_INT)) else {
            return;
        };
        if !self.used {
            self.used = true;
            for earlier in 0..row {
                put(self.bytes, earlier, NO_INT.to_ne_bytes());
            }
        }
        put(self.bytes, row, value.to_ne_bytes());
    }
}

/// Writes the columns of `events` into `out`: a buffer for each of
/// [`COLUMNS`], in that order, of the column's width times the events.
///
/// Returns, per column, whether it holds a value: false for a height or an
/// `insert_before` column that no row fills, whose buffer is then left as
/// it was. `None` when the bytes could not say what the lists say: a time,
/// a height or an id past the largest signed 64-bit number, whose column is
/// not an `Int64` one, or a size that is itself NaN, which would read as no
/// value. The caller then builds the table from the lists, as it always was.
///
/// # Panics
///
/// If `out` is not twelve buffers of those lengths.
pub(crate) fn pack(
    events: &[Event],
    px_div: f64,
    sz_div: f64,
    out: &mut [&mut [u8]],
) -> Option<[bool; 12]> {
    for (buffer, (name, kind)) in out.iter().zip(COLUMNS) {
        assert_eq!(buffer.len(), kind.width() * events.len(), "{name}");
    }
    let [
        ts,
        height,
        seq,
        oid,
        side,
        px,
        kind,
        before,
        after,
        reason,
        class,
        ahead,
    ] = out
    else {
        panic!("a buffer for each of the twelve columns");
    };
    let mut height = Sparse {
        bytes: height,
        used: false,
    };
    let mut ahead = Sparse {
        bytes: ahead,
        used: false,
    };
    let int = |v: u64| i64::try_from(v).ok();
    // `None` if a value does not fit; `Some(None)` if there is no value.
    let or_none = |v: Option<u64>| match v {
        Some(v) => int(v).map(Some),
        None => Some(None),
    };
    let size = |s: Sz| Some(s.0 as f64 / sz_div).filter(|v| !v.is_nan());
    for (row, e) in events.iter().enumerate() {
        put(ts, row, int(e.ts_ns)?.to_ne_bytes());
        height.put(row, or_none(e.block)?);
        put(seq, row, int(e.seq)?.to_ne_bytes());
        put(oid, row, int(e.oid)?.to_ne_bytes());
        put(px, row, (e.px.0 as f64 / px_div).to_ne_bytes());
        let (b, a, placed_ahead_of, why) = match e.kind {
            EventKind::Add { sz, insert_before } => (f64::NAN, size(sz)?, insert_before, None),
            EventKind::Fill { before, after } | EventKind::Resize { before, after } => {
                (size(before)?, size(after)?, None, None)
            }
            EventKind::Remove { reason } => (f64::NAN, f64::NAN, None, Some(reason)),
        };
        put(before, row, b.to_ne_bytes());
        put(after, row, a.to_ne_bytes());
        ahead.put(row, or_none(placed_ahead_of)?);
        side[row] = side_code(e.side);
        kind[row] = kind_code(&e.kind);
        reason[row] = why.map_or(REASONS.len() as u8, reason_code);
        class[row] = class_code(e.class);
    }
    let mut filled = [true; 12];
    for (filled, (name, _)) in filled.iter_mut().zip(COLUMNS) {
        match name {
            "height" => *filled = height.used,
            "insert_before" => *filled = ahead.used,
            _ => {}
        }
    }
    Some(filled)
}

#[cfg(test)]
mod tests {
    use super::{COLUMNS, Kind, class_name, kind_name, pack, reason_name, side_name};
    use hyperghost::{Class, Event, EventKind, Px, RemoveReason, Side, Sz};

    fn event(seq: u64, kind: EventKind) -> Event {
        Event {
            ts_ns: 1_000 + seq,
            block: None,
            seq,
            oid: 70 + seq,
            side: if seq & 1 == 0 { Side::Bid } else { Side::Ask },
            px: Px(1_234_500),
            kind,
            class: Class::Taker,
        }
    }

    fn add(sz: u64, insert_before: Option<u64>) -> EventKind {
        EventKind::Add {
            sz: Sz(sz),
            insert_before,
        }
    }

    /// A column's name and kind, and its bytes if it holds a value.
    type Column = (&'static str, Kind, Option<Vec<u8>>);

    /// The columns after a pack into buffers of 0xAA; `None` when the
    /// events cannot be packed.
    fn packed(events: &[Event], px_div: f64, sz_div: f64) -> Option<Vec<Column>> {
        let mut buffers: Vec<Vec<u8>> = COLUMNS
            .iter()
            .map(|(_, kind)| vec![0xAA; kind.width() * events.len()])
            .collect();
        let mut out: Vec<&mut [u8]> = buffers.iter_mut().map(Vec::as_mut_slice).collect();
        let filled = pack(events, px_div, sz_div, &mut out)?;
        let columns = COLUMNS.iter().zip(buffers).zip(filled);
        Some(
            columns
                .map(|((&(name, kind), bytes), filled)| (name, kind, filled.then_some(bytes)))
                .collect(),
        )
    }

    fn eights(bytes: &[u8]) -> impl Iterator<Item = [u8; 8]> + '_ {
        assert_eq!(bytes.len() % 8, 0);
        bytes.chunks_exact(8).map(|b| b.try_into().unwrap())
    }

    fn ints(bytes: &[u8]) -> Vec<i64> {
        eights(bytes).map(i64::from_ne_bytes).collect()
    }

    /// Floats, with `None` where the bytes hold NaN, which stands for no value.
    fn floats(bytes: &[u8]) -> Vec<Option<f64>> {
        let value = |b| Some(f64::from_ne_bytes(b)).filter(|v| !v.is_nan());
        eights(bytes).map(value).collect()
    }

    #[test]
    fn every_word_of_the_table() {
        assert_eq!([Side::Bid, Side::Ask].map(side_name), ["bid", "ask"]);
        let kinds = [
            add(1, None),
            EventKind::Fill {
                before: Sz(2),
                after: Sz(1),
            },
            EventKind::Resize {
                before: Sz(2),
                after: Sz(1),
            },
            EventKind::Remove {
                reason: RemoveReason::Cancel,
            },
        ];
        assert_eq!(
            kinds.each_ref().map(kind_name),
            ["add", "fill", "resize", "remove"]
        );
        let reasons = [
            RemoveReason::Fill,
            RemoveReason::Cancel,
            RemoveReason::SystemCancel(9),
            RemoveReason::Unknown,
        ];
        assert_eq!(
            reasons.map(reason_name),
            ["fill", "cancel", "system_cancel", "unknown"]
        );
        let classes = [Class::Lead, Class::Maker, Class::Cancel, Class::Taker];
        assert_eq!(
            classes.map(class_name),
            ["lead", "maker", "cancel", "taker"]
        );
    }

    #[test]
    fn each_kind_of_row() {
        let mut events = vec![
            event(0, add(250, None)),
            event(
                1,
                EventKind::Fill {
                    before: Sz(250),
                    after: Sz(100),
                },
            ),
            event(
                2,
                EventKind::Resize {
                    before: Sz(100),
                    after: Sz(50),
                },
            ),
            event(
                3,
                EventKind::Remove {
                    reason: RemoveReason::SystemCancel(4),
                },
            ),
            event(4, add(10, Some(70))),
        ];
        events[1].block = Some(9);
        events[1].class = Class::Lead;
        events[2].px = Px(-5);
        let columns = packed(&events, 100.0, 1000.0).unwrap();
        let names: Vec<_> = columns.iter().map(|(name, ..)| *name).collect();
        assert_eq!(
            names,
            [
                "ts_ns",
                "height",
                "seq",
                "oid",
                "side",
                "px",
                "kind",
                "size_before",
                "size_after",
                "remove_reason",
                "class",
                "insert_before"
            ]
        );
        for (name, kind, bytes) in &columns {
            let b = bytes
                .as_deref()
                .unwrap_or_else(|| panic!("{name} is filled"));
            match (*name, *kind) {
                ("ts_ns", Kind::Int) => assert_eq!(ints(b), [1000, 1001, 1002, 1003, 1004]),
                // Rows before the first value are filled in when it arrives.
                ("height", Kind::IntOrNone) => assert_eq!(ints(b), [-1, 9, -1, -1, -1]),
                ("seq", Kind::Int) => assert_eq!(ints(b), [0, 1, 2, 3, 4]),
                ("oid", Kind::Int) => assert_eq!(ints(b), [70, 71, 72, 73, 74]),
                ("side", Kind::Code(words)) => {
                    assert_eq!((words, b), (&["bid", "ask"][..], &[0, 1, 0, 1, 0][..]));
                }
                ("px", Kind::Float) => {
                    let px = [12345.0, 12345.0, -0.05, 12345.0, 12345.0].map(Some);
                    assert_eq!(floats(b), px);
                }
                ("kind", Kind::Code(words)) => {
                    assert_eq!(words, ["add", "fill", "resize", "remove"]);
                    assert_eq!(b, [0, 1, 2, 3, 0]);
                }
                ("size_before", Kind::FloatOrNone) => {
                    assert_eq!(floats(b), [None, Some(0.25), Some(0.1), None, None]);
                }
                ("size_after", Kind::FloatOrNone) => {
                    assert_eq!(
                        floats(b),
                        [Some(0.25), Some(0.1), Some(0.05), None, Some(0.01)]
                    );
                }
                ("remove_reason", Kind::Code(words)) => {
                    assert_eq!(words, ["fill", "cancel", "system_cancel", "unknown"]);
                    assert_eq!(b, [4, 4, 4, 2, 4], "4 words, so 4 is no value");
                }
                ("class", Kind::Code(words)) => {
                    assert_eq!(words, ["lead", "maker", "cancel", "taker"]);
                    assert_eq!(b, [3, 0, 3, 3, 3]);
                }
                ("insert_before", Kind::IntOrNone) => {
                    assert_eq!(ints(b), [-1, -1, -1, -1, 70]);
                }
                other => panic!("unexpected column {other:?}"),
            }
        }
    }

    #[test]
    fn a_column_no_row_fills_is_left_alone() {
        let events = [event(0, add(1, None)), event(1, add(1, None))];
        let columns = packed(&events, 1.0, 1.0).unwrap();
        for (name, kind, bytes) in &columns {
            assert_eq!(bytes.is_none(), *kind == Kind::IntOrNone, "{name}");
        }
        // Not even its buffer is written.
        let mut buffers: Vec<Vec<u8>> = COLUMNS
            .iter()
            .map(|(_, kind)| vec![0xAA; kind.width() * events.len()])
            .collect();
        let mut out: Vec<&mut [u8]> = buffers.iter_mut().map(Vec::as_mut_slice).collect();
        pack(&events, 1.0, 1.0, &mut out).unwrap();
        for ((name, kind), bytes) in COLUMNS.iter().zip(&buffers) {
            let untouched = bytes.iter().all(|b| *b == 0xAA);
            assert_eq!(untouched, *kind == Kind::IntOrNone, "{name}");
        }
        // No rows: twelve empty columns, the two sparse ones without a value.
        let columns = packed(&[], 1.0, 1.0).unwrap();
        assert_eq!(columns.len(), 12);
        for (name, kind, bytes) in &columns {
            assert_eq!(
                bytes.as_deref(),
                (*kind != Kind::IntOrNone).then_some(&[][..]),
                "{name}"
            );
        }
    }

    #[test]
    fn the_largest_signed_number_is_the_last_one_packed() {
        let top = i64::MAX.unsigned_abs();
        let mut fits = event(0, add(1, Some(top)));
        (fits.ts_ns, fits.seq, fits.oid, fits.block) = (top, top, top, Some(top));
        let columns = packed(&[fits], 1.0, 1.0).unwrap();
        for (name, kind, bytes) in &columns {
            if matches!(kind, Kind::Int | Kind::IntOrNone) {
                assert_eq!(ints(bytes.as_deref().unwrap()), [i64::MAX], "{name}");
            }
        }
        let past = top + 1;
        let cases: [fn(&mut Event, u64); 5] = [
            |e, v| e.ts_ns = v,
            |e, v| e.seq = v,
            |e, v| e.oid = v,
            |e, v| e.block = Some(v),
            |e, v| e.kind = add(1, Some(v)),
        ];
        for set in cases {
            let mut e = event(0, add(1, None));
            set(&mut e, past);
            assert!(packed(&[event(1, add(1, None)), e], 1.0, 1.0).is_none());
        }
    }

    #[test]
    fn a_size_that_is_nan_is_not_packed() {
        // Zero over zero. No coin has such a scale; the lists would show
        // NaN, and the bytes could only show no value.
        assert!(packed(&[event(0, add(0, None))], 1.0, 0.0).is_none());
        let fill = EventKind::Fill {
            before: Sz(1),
            after: Sz(0),
        };
        assert!(packed(&[event(0, fill)], 1.0, 0.0).is_none());
        assert!(packed(&[event(0, add(1, None))], 1.0, 0.0).is_some());
    }

    #[test]
    #[should_panic(expected = "ts_ns")]
    fn buffers_of_another_length_are_refused() {
        let mut short = [0u8; 8];
        let mut out: Vec<&mut [u8]> = vec![&mut short];
        pack(
            &[event(0, add(1, None)), event(1, add(1, None))],
            1.0,
            1.0,
            &mut out,
        );
    }
}
