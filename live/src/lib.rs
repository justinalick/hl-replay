//! Pure per-order state machine. The journal enforces account-wide identifiers
//! and deduplicates trades before applying a transition.
#![forbid(unsafe_code)]

#[cfg(any(test, feature = "extension"))]
type Step = Result<(&'static str, i64, i64), &'static str>;

#[cfg(any(test, feature = "extension"))]
fn reduce(state: &str, qty: i64, filled: i64, kind: &str, value: i64) -> Step {
    let total = qty.checked_abs().ok_or("size overflow")?;
    let used = filled.checked_abs().ok_or("fill overflow")?;
    let remaining = qty.checked_sub(filled).ok_or("leaves overflow")?;
    if qty == 0 || used > total || (filled != 0 && filled.signum() != qty.signum()) {
        return Err("invalid state");
    }
    let active = match state {
        "reserved" => "reserved",
        "unknown" => "unknown",
        "open" => "open",
        "cancel_pending" => "cancel_pending",
        "filled" if used == total => "filled",
        "canceled" if used < total => "canceled",
        "rejected" if used == 0 => "rejected",
        _ => return Err("invalid lifecycle"),
    };
    if matches!(active, "filled" | "canceled" | "rejected") {
        if kind == active && value == 0 || kind == "cancel_ack" && value == 0 {
            return Ok((active, filled, 0));
        }
        return Err("terminal state conflict");
    }
    if used == total {
        return Err("no working leaves");
    }
    match kind {
        "attempt" if state == "reserved" && value == 0 => Ok(("unknown", filled, remaining)),
        "open" if value == remaining => Ok((
            if active == "cancel_pending" {
                active
            } else {
                "open"
            },
            filled,
            remaining,
        )),
        "cancel" | "cancel_ack" if value == 0 => Ok(("cancel_pending", filled, remaining)),
        "cancel_failed" if state == "cancel_pending" && value == 0 => {
            Ok(("unknown", filled, remaining))
        }
        "canceled" if value == 0 => Ok(("canceled", filled, 0)),
        "rejected" if used == 0 && value == 0 && matches!(state, "unknown" | "reserved") => {
            Ok(("rejected", 0, 0))
        }
        "fill"
            if value.signum() == qty.signum()
                && value.unsigned_abs() <= remaining.unsigned_abs() =>
        {
            let next = filled.checked_add(value).ok_or("overflow")?;
            let stage = if next == qty {
                "filled"
            } else if state == "cancel_pending" {
                active
            } else {
                "open"
            };
            Ok((stage, next, qty - next))
        }
        _ => Err("unexplained leaves, status or fill"),
    }
}

#[cfg(feature = "extension")]
#[pyo3::pymodule]
mod _oms {
    #[pyo3::pyfunction]
    fn transition(
        state: &str,
        qty: i64,
        filled: i64,
        kind: &str,
        value: i64,
    ) -> pyo3::PyResult<(&'static str, i64, i64)> {
        super::reduce(state, qty, filled, kind, value)
            .map_err(pyo3::exceptions::PyValueError::new_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conservation() {
        for sign in [-1, 1] {
            for n in 1..100 {
                for partial in 0..n {
                    let q = n * sign;
                    let f = partial * sign;
                    assert!(reduce("open", q, f, "filled", 0).is_err());
                    assert!(reduce("open", q, f, "fill", -sign).is_err());
                    assert!(reduce("open", q, f, "fill", q - f + sign).is_err());
                    assert!(reduce("open", q, f, "open", q - f - sign).is_err());
                    assert_eq!(
                        reduce("cancel_pending", q, f, "fill", q - f),
                        Ok(("filled", q, 0))
                    );
                }
            }
        }
    }
    #[test]
    fn status_is_not_execution() {
        assert_eq!(reduce("unknown", 10, 0, "fill", 3), Ok(("open", 3, 7)));
        assert_eq!(
            reduce("open", 10, 3, "cancel_ack", 0),
            Ok(("cancel_pending", 3, 7))
        );
        assert_eq!(
            reduce("filled", 10, 10, "cancel_ack", 0),
            Ok(("filled", 10, 0))
        );
        assert!(reduce("rejected", 10, 0, "fill", 1).is_err());
        assert!(reduce("open", i64::MIN, 0, "fill", 1).is_err());
    }
}
