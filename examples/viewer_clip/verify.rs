//! Locate the first difference in replay order, using zero-based JSON indices.

use std::fmt::Debug;

use hyperghost::clip::{Clip, Events, Levels};

fn text(field: &str, expected: &str, actual: &str) -> String {
    if expected.len().max(actual.len()) <= 160 {
        return format!("{field}: expected {expected:?}, actual {actual:?}");
    }
    // Avoid echoing arbitrarily long text, even if only the last byte differs.
    let i = expected
        .bytes()
        .zip(actual.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let show = |s: &str| {
        s.as_bytes()
            .get(i)
            .map_or_else(|| "end".to_owned(), |b| format!("0x{b:02x}"))
    };
    format!(
        "{field} byte {i}: expected {}, actual {}",
        show(expected),
        show(actual)
    )
}

fn cell<T: Debug + PartialEq>(expected: &[T], actual: &[T], i: usize) -> Option<String> {
    let (a, b) = (expected.get(i), actual.get(i));
    let show = |v: Option<&T>| v.map_or_else(|| "missing".into(), |x| format!("{x:?}"));
    (a != b).then(|| format!("expected {}, actual {}", show(a), show(b)))
}

fn levels(side: &str, expected: &Levels, actual: &Levels) -> Option<String> {
    for (i, (a, b)) in expected.iter().zip(actual).enumerate() {
        for j in 0..3 {
            if let Some(diff) = cell(a, b, j) {
                return Some(format!("init.{side}[{i}][{j}]: {diff}"));
            }
        }
    }
    let i = expected.len().min(actual.len());
    cell(expected, actual, i).map(|diff| format!("init.{side}[{i}]: {diff}"))
}

fn event_count(ev: &Events) -> usize {
    ev.side
        .len()
        .max(ev.px.len())
        .max(ev.kind.len())
        .max(ev.class.len())
        .max(ev.d.len())
}

fn event(a: &Events, b: &Events, i: usize) -> Option<String> {
    macro_rules! column {
        ($key:ident) => {
            if let Some(diff) = cell(&a.$key, &b.$key, i) {
                return Some(format!("ev.{}[{i}]: {diff}", stringify!($key)));
            }
        };
    }
    column!(side);
    column!(px);
    column!(kind);
    column!(class);
    column!(d);
    None
}

pub(super) fn difference(expected: &Clip, actual: &Clip) -> Option<String> {
    macro_rules! scalar {
        ($key:ident) => {
            if expected.$key != actual.$key {
                return Some(format!(
                    "{}: expected {}, actual {}",
                    stringify!($key),
                    expected.$key,
                    actual.$key
                ));
            }
        };
    }
    scalar!(format);
    if expected.coin != actual.coin {
        return Some(text("coin", &expected.coin, &actual.coin));
    }
    scalar!(px_decimals);
    scalar!(sz_decimals);
    if expected.source != actual.source {
        return Some(text("source", &expected.source, &actual.source));
    }
    scalar!(t0_ns);
    scalar!(px_base);
    if let Some(diff) = levels("bids", &expected.init.bids, &actual.init.bids)
        .or_else(|| levels("asks", &expected.init.asks, &actual.init.asks))
    {
        return Some(diff);
    }

    let (a, b) = (&expected.blocks, &actual.blocks);
    let rows = event_count(&expected.ev).max(event_count(&actual.ev));
    let mut i = 0;
    for block in 0..a
        .t_ms
        .len()
        .max(a.end.len())
        .max(b.t_ms.len())
        .max(b.end.len())
    {
        if let Some(diff) = cell(&a.t_ms, &b.t_ms, block) {
            return Some(format!("blocks.t_ms[{block}]: {diff}"));
        }
        if let Some(diff) = cell(&a.end, &b.end, block) {
            return Some(format!("blocks.end[{block}]: {diff}"));
        }
        // Never use an untrusted block end as a loop bound on its own.
        let end = a.end.get(block).copied().unwrap_or(0) as usize;
        while i < end.min(rows) {
            if let Some(diff) = event(&expected.ev, &actual.ev, i) {
                return Some(format!("block {block}, {diff}"));
            }
            i += 1;
        }
    }
    for row in i..rows {
        if let Some(diff) = event(&expected.ev, &actual.ev, row) {
            return Some(format!("trailing {diff}"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperghost::clip::{Blocks, Init};

    fn fixture() -> Clip {
        Clip {
            format: 1,
            coin: "BTC".into(),
            px_decimals: 1,
            sz_decimals: 5,
            source: "test".into(),
            t0_ns: 99,
            px_base: 10,
            init: Init {
                bids: vec![[-1, 4, 1]],
                asks: vec![[1, 5, 1]],
            },
            blocks: Blocks {
                t_ms: vec![0, 2],
                end: vec![2, 3],
            },
            ev: Events {
                side: vec![0, 0, 1],
                px: vec![-1, -1, 1],
                kind: vec![1, 1, 0],
                class: vec![3, 3, 1],
                d: vec![-1, -2, 1],
            },
        }
    }

    fn check(change: impl FnOnce(&mut Clip), message: &str) {
        let expected = fixture();
        let mut actual = expected.clone();
        change(&mut actual);
        assert_eq!(difference(&expected, &actual).as_deref(), Some(message));
    }

    #[test]
    fn metadata_then_initial_levels() {
        assert_eq!(difference(&fixture(), &fixture()), None);
        check(|c| c.format = 2, "format: expected 1, actual 2");
        check(
            |c| c.coin = "SOL".into(),
            "coin: expected \"BTC\", actual \"SOL\"",
        );
        check(|c| c.px_decimals = 4, "px_decimals: expected 1, actual 4");
        check(|c| c.sz_decimals = 2, "sz_decimals: expected 5, actual 2");
        check(
            |c| c.source.clear(),
            "source: expected \"test\", actual \"\"",
        );
        check(|c| c.t0_ns = 100, "t0_ns: expected 99, actual 100");
        check(|c| c.px_base = 9, "px_base: expected 10, actual 9");
        check(
            |c| c.init.bids[0][0] = -2,
            "init.bids[0][0]: expected -1, actual -2",
        );
        check(
            |c| c.init.asks[0][1] = 6,
            "init.asks[0][1]: expected 5, actual 6",
        );
        check(
            |c| c.init.bids[0][2] = 2,
            "init.bids[0][2]: expected 1, actual 2",
        );
        check(
            |c| c.init.asks.clear(),
            "init.asks[0]: expected [1, 5, 1], actual missing",
        );
        check(
            |c| c.init.bids.push([-2, 1, 1]),
            "init.bids[1]: expected missing, actual [-2, 1, 1]",
        );
    }

    #[test]
    fn long_source_identifies_the_first_changed_byte() {
        let mut expected = fixture();
        expected.source = "x".repeat(1000);
        let mut actual = expected.clone();
        actual.source.push('!');
        assert_eq!(
            difference(&expected, &actual).as_deref(),
            Some("source byte 1000: expected end, actual 0x21")
        );
    }

    #[test]
    fn replay_order_precedes_column_order() {
        check(
            |c| {
                c.ev.d.swap(0, 1);
                c.ev.side[1] = 1;
                c.blocks.t_ms[1] = 0;
            },
            "block 0, ev.d[0]: expected -1, actual -2",
        );
        check(
            |c| {
                c.blocks.end[0] = u32::MAX;
                c.blocks.t_ms[0] = 1;
            },
            "blocks.t_ms[0]: expected 0, actual 1",
        );
        check(
            |c| c.blocks.end[0] = u32::MAX,
            "blocks.end[0]: expected 2, actual 4294967295",
        );
        check(
            |c| c.blocks.t_ms.push(5),
            "blocks.t_ms[2]: expected missing, actual 5",
        );
        check(
            |c| c.blocks.end.truncate(1),
            "blocks.end[1]: expected 3, actual missing",
        );
        let mut malformed = fixture();
        malformed.blocks.end[0] = u32::MAX;
        assert_eq!(difference(&malformed, &malformed), None);
    }

    #[test]
    fn ragged_columns_include_extra_or_missing_cells() {
        macro_rules! cases {
            ($field:ident, $last:literal) => {
                check(
                    |c| c.ev.$field.truncate(2),
                    concat!(
                        "block 1, ev.",
                        stringify!($field),
                        "[2]: expected ",
                        $last,
                        ", actual missing"
                    ),
                );
                check(
                    |c| c.ev.$field.push(7),
                    concat!(
                        "trailing ev.",
                        stringify!($field),
                        "[3]: expected missing, actual 7"
                    ),
                );
            };
        }
        cases!(side, "1");
        cases!(px, "1");
        cases!(kind, "0");
        cases!(class, "1");
        cases!(d, "1");
    }
}
