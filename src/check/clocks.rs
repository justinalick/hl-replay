//! Streaming checks of raw node header timestamps, before deduplication.

use std::fmt;

use serde::Serialize;

use super::Stream;
use crate::node::parse_time_ns;

/// Location of an invalid block time or a backwards step.
#[derive(Clone, Debug, Serialize)]
pub struct ClockIssue {
    /// File containing the offending header.
    pub file: String,
    /// One-based physical line number in that file.
    pub line: usize,
    /// Height of the offending header.
    pub height: u64,
    /// Height compared against for a reversal, absent for an invalid time.
    pub previous_height: Option<u64>,
}

/// Raw block times in file and line order. Repeated spans count again.
/// Comparisons require consecutive valid headers at heights h and h + 1.
#[derive(Clone, Debug, Serialize)]
pub struct ClockReport {
    /// Node stream examined.
    pub stream: Stream,
    /// Headers with a parseable UTC block time.
    pub valid: u64,
    /// Headers whose block time failed the node timestamp parser.
    pub invalid: u64,
    /// Valid timestamps beyond the signed 64-bit nanosecond range.
    pub above_i64: u64,
    /// Pairs compared, including ties and reversals.
    pub comparisons: u64,
    /// Compared pairs with identical block times.
    pub ties: u64,
    /// Compared pairs where time moved backwards.
    pub reversals: u64,
    /// Largest forward step in nanoseconds, zero if none.
    pub max_forward_ns: u64,
    /// Largest backwards step in nanoseconds, zero if none.
    pub max_backward_ns: u64,
    /// Valid successive headers skipped because heights repeated, rewound or jumped.
    pub height_breaks: u64,
    /// First invalid timestamp location.
    pub first_invalid: Option<ClockIssue>,
    /// First backwards step, located at the later header in file order.
    pub first_reversal: Option<ClockIssue>,
}

impl fmt::Display for ClockReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} valid times ({} above i64), {} invalid, {} height breaks, {} comparisons, {} ties, {} reversals, max forward {} ns, max backward {} ns",
            self.stream.name(),
            self.valid,
            self.above_i64,
            self.invalid,
            self.height_breaks,
            self.comparisons,
            self.ties,
            self.reversals,
            self.max_forward_ns,
            self.max_backward_ns
        )?;
        if let Some(issue) = &self.first_invalid {
            write!(
                f,
                "\n  first invalid time at block {} ({}:{})",
                issue.height, issue.file, issue.line
            )?;
        }
        if let Some(issue) = &self.first_reversal {
            write!(f, "\n  first reversal ")?;
            if let Some(previous) = issue.previous_height {
                write!(f, "{previous} -> ")?;
            }
            write!(f, "{} ({}:{})", issue.height, issue.file, issue.line)?;
        }
        Ok(())
    }
}

pub(super) struct Audit {
    report: ClockReport,
    previous: Option<(u64, u64)>,
}

impl Audit {
    pub(super) fn new(stream: Stream) -> Self {
        Self {
            report: ClockReport {
                stream,
                valid: 0,
                invalid: 0,
                above_i64: 0,
                comparisons: 0,
                ties: 0,
                reversals: 0,
                max_forward_ns: 0,
                max_backward_ns: 0,
                height_breaks: 0,
                first_invalid: None,
                first_reversal: None,
            },
            previous: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.previous = None;
    }

    pub(super) fn observe(&mut self, b: u64, text: &str, path: &str, line: usize) {
        let issue = |previous_height| ClockIssue {
            file: path.to_owned(),
            line,
            height: b,
            previous_height,
        };
        let Ok(now) = parse_time_ns(text) else {
            self.reset();
            self.report.invalid += 1;
            self.report.first_invalid.get_or_insert_with(|| issue(None));
            return;
        };
        let r = &mut self.report;
        r.valid += 1;
        r.above_i64 += u64::from(i64::try_from(now).is_err());
        // Even after a height break the new header starts a fresh chain.
        let Some((prev, then)) = self.previous.replace((b, now)) else {
            return;
        };
        if prev.checked_add(1) != Some(b) {
            r.height_breaks += 1;
            return;
        }
        r.comparisons += 1;
        match now.cmp(&then) {
            std::cmp::Ordering::Equal => r.ties += 1,
            std::cmp::Ordering::Greater => r.max_forward_ns = r.max_forward_ns.max(now - then),
            std::cmp::Ordering::Less => {
                r.reversals += 1;
                r.max_backward_ns = r.max_backward_ns.max(then - now);
                r.first_reversal.get_or_insert_with(|| issue(Some(prev)));
            }
        }
    }

    pub(super) fn finish(self) -> ClockReport {
        self.report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPOCH: &str = "1970-01-01T00:00:00";
    const MAX: &str = "2554-07-21T23:34:33.709551615Z";

    #[test]
    fn clock_validity_tracks_node_fractional_suffix_rules() {
        let mut audit = Audit::new(Stream::Statuses);
        audit.observe(1, "1970-01-01T00:00:00Z", "hour", 1);
        audit.observe(2, "1970-01-01T00:00:00.0Z", "hour", 2);
        let r = audit.finish();
        assert_eq!((r.invalid, r.valid, r.comparisons), (1, 1, 0));
    }

    #[test]
    fn unsigned_times_and_file_joins() {
        let mut audit = Audit::new(Stream::Diffs);
        audit.observe(1, EPOCH, "a", 1);
        audit.observe(2, MAX, "a", 2);
        audit.observe(3, EPOCH, "b", 1);
        audit.observe(4, EPOCH, "b", 2);
        audit.observe(5, "2262-04-11T23:47:16.854775807", "c", 1);
        audit.observe(6, "2262-04-11T23:47:16.854775808", "c", 2);
        let r = audit.finish();
        assert_eq!((r.valid, r.invalid, r.above_i64), (6, 0, 2));
        assert_eq!((r.comparisons, r.ties, r.reversals), (5, 1, 1));
        assert_eq!((r.max_forward_ns, r.max_backward_ns), (u64::MAX, u64::MAX));
        let issue = r.first_reversal.as_ref().unwrap();
        assert_eq!((issue.previous_height, issue.height), (Some(2), 3));
        assert_eq!((issue.file.as_str(), issue.line), ("b", 1));
        assert!(r.to_string().contains("2 -> 3 (b:1)"));
    }

    #[test]
    fn invalid_dates_and_line_errors_break_the_chain() {
        let mut audit = Audit::new(Stream::Fills);
        audit.observe(10, MAX, "a", 1);
        audit.observe(11, "2025-02-29T01:00:00", "a", 2);
        audit.observe(11, EPOCH, "a", 3);
        audit.reset();
        audit.observe(12, MAX, "b", 1);
        audit.observe(13, "2554-07-21T23:34:33.709551616", "b", 2);
        audit.observe(13, EPOCH, "b", 3);
        let r = audit.finish();
        assert_eq!(
            (r.valid, r.invalid, r.height_breaks, r.comparisons),
            (4, 2, 0, 0)
        );
        assert!(r.first_reversal.is_none());
        let issue = r.first_invalid.unwrap();
        assert_eq!(
            (issue.file.as_str(), issue.line, issue.height),
            ("a", 2, 11)
        );
        assert_eq!(issue.previous_height, None);
    }

    #[test]
    fn repeat_gap_and_rewind_restart_at_current_height_without_wraparound() {
        let mut audit = Audit::new(Stream::Statuses);
        for height in [u64::MAX, 0, 1, 1, 2, 7, 8, 4, 5] {
            audit.observe(height, EPOCH, "a", 1);
        }
        let r = audit.finish();
        assert_eq!((r.height_breaks, r.comparisons, r.ties), (4, 4, 4));
        assert_eq!((r.max_forward_ns, r.max_backward_ns), (0, 0));
    }
}
