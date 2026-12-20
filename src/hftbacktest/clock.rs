//! Clock preflight for checked hftbacktest exports.
use std::io;

use super::ExportError;
use crate::Event;

fn invalid(message: String) -> ExportError {
    ExportError::Io(io::Error::new(io::ErrorKind::InvalidInput, message))
}

pub(super) fn validate_latency(latency: i64) -> Result<(), ExportError> {
    if !(0..i64::MAX).contains(&latency) {
        return Err(invalid(format!(
            "feed latency {latency} ns must be nonnegative and less than i64::MAX"
        )));
    }
    Ok(())
}

pub(super) fn validate(
    events: &[Event],
    latency: i64,
    mut previous: Option<u64>,
) -> Result<(), ExportError> {
    validate_latency(latency)?;
    // EventSet::next in hftbacktest 0.9.4 treats i64::MAX as end of data.
    // Compare before addition so even a u64::MAX timestamp cannot wrap.
    let limit = (i64::MAX - latency).unsigned_abs();
    for event in events {
        let ts = event.ts_ns;
        let location = || match event.block {
            Some(b) => format!("event {} at block {b}", event.seq),
            None => format!("event {}", event.seq),
        };
        if ts >= limit {
            return Err(invalid(format!(
                "event {}: exchange timestamp {ts} ns plus feed latency {latency} ns must be less than i64::MAX",
                location()
            )));
        }
        if let Some(prev) = previous.filter(|&p| ts < p) {
            return Err(invalid(format!(
                "event {}: exchange timestamp decreased from {prev} to {ts} ns",
                location()
            )));
        }
        previous = Some(ts);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Class, EventKind, Px, Side, Sz};

    fn event(ts_ns: u64) -> Event {
        Event {
            ts_ns,
            seq: 42,
            oid: 1,
            block: None,
            side: Side::Bid,
            px: Px(100),
            kind: EventKind::Add {
                sz: Sz(1),
                insert_before: None,
            },
            class: Class::Maker,
        }
    }

    fn rejected(events: &[Event], latency: i64, previous: Option<u64>, reason: &str) {
        let ExportError::Io(error) = validate(events, latency, previous).unwrap_err() else {
            panic!("expected invalid input");
        };
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains(reason), "{error}");
        if !events.is_empty() {
            assert!(error.to_string().contains("event 42"), "{error}");
        }
    }

    #[test]
    fn rejects_impossible_latency_even_without_events() {
        for latency in [i64::MIN, -1, i64::MAX] {
            rejected(&[], latency, None, "feed latency");
        }
        validate(&[event(0)], i64::MAX - 1, None).unwrap();
    }

    #[test]
    fn neither_clock_may_reach_the_end_of_data_sentinel() {
        let end = i64::MAX.unsigned_abs();
        validate(&[event(end - 1)], 0, None).unwrap();
        validate(&[event(end - 2)], 1, None).unwrap();
        rejected(&[event(end)], 0, None, "i64::MAX");
        rejected(&[event(end - 1)], 1, None, "i64::MAX");
        rejected(&[event(u64::MAX)], 1, None, "i64::MAX");
    }

    #[test]
    fn accepts_ties_but_rejects_reversals_within_and_between_chunks() {
        validate(&[event(1), event(1), event(2)], 10, Some(1)).unwrap();
        rejected(&[event(2), event(1)], 10, None, "decreased from 2 to 1");
        rejected(&[event(1)], 10, Some(2), "decreased from 2 to 1");
    }
}
