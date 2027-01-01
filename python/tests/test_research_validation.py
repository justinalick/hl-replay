"""Invalid research inputs must not produce plausible observations."""

import polars as pl
import pytest
from hyperghost.research import explain_order, quality, survival, tables


class Tape:
    _coin = "X"

    def top_of_book(self):
        return pl.DataFrame(
            {"ts_ns": [1, 2], "bid_px_0": [1, 1], "ask_px_0": [2, 2]}
        )

    def events(self):
        return pl.DataFrame(
            {"ts_ns": [1, 2], "side": ["ask", "bid"], "px": [2, 2]}
        )

    def book_at(self, *, time_ns):
        return pl.DataFrame({"oid": [1], "sz": [1], "px": [2], "side": ["ask"]})

    def cost(self, *args, **kwargs):
        return {"mid": "1.5"}


@pytest.mark.parametrize("field", ["limit", "time_ns", "horizon_ms", "size"])
@pytest.mark.parametrize("value", [float("nan"), float("inf"), -float("inf")])
def test_survival_nonfinite(field, value):
    options = dict(time_ns=1, side="buy", limit=2)
    options[field] = value
    with pytest.raises(ValueError):
        survival(Tape(), **options)


@pytest.mark.parametrize("size", ["NaN", "inf", "0", -1, "bad"])
def test_censoring_cannot_hide_bad_size(size):
    with pytest.raises(ValueError):
        survival(Tape(), time_ns=1, side="buy", limit=2, size=size)


def test_decimal_size_string_still_accepted():
    result = survival(Tape(), time_ns=1, side="buy", limit=2, size="0.002")
    assert result["censored"] and result["initial"] == 1


@pytest.mark.parametrize(
    "px,multiplier",
    [
        (float("nan"), 1), (float("inf"), 1), (0, 1), (-1, 1), (None, 1),
        (1e308, 2), (1e-300, 1e-300), (1e-310, 1), (10**400, 1),
    ],
)
def test_bad_reference_never_yields_basis(px, multiplier):
    obs = quality(
        Tape(), budget=10, reference=[{"ts_ns": 1, "px": px}],
        multiplier=multiplier, samples=1,
    )["observations"][0]
    assert obs["reference_state"] == "invalid"
    assert obs["basis_bps"] is None


@pytest.mark.parametrize("samples", [True, 1.0, 1.5, 0, -1, None, float("inf")])
def test_invalid_sample_count_rejected_before_replay(samples):
    with pytest.raises(ValueError):
        quality(None, budget=10, samples=samples)


def test_index_compatible_count_and_valid_basis():
    class Count:
        def __index__(self):
            return 2

    obs = quality(
        Tape(), budget=10, samples=Count(), multiplier=2,
        reference=[{"ts_ns": 1, "px": 0.5}, {"ts_ns": 2, "closed": True}],
    )["observations"]
    assert len(obs) == 2
    assert obs[0]["reference_state"] == "valid"
    assert obs[0]["basis_bps"] == 5000


@pytest.mark.parametrize("value", [float("nan"), float("inf")])
def test_nonfinite_clocks_rejected_before_replay(value):
    with pytest.raises(ValueError):
        tables(None, horizon_ms=value)
    with pytest.raises(ValueError):
        tables(None, tolerance_ms=value)
    with pytest.raises(ValueError):
        explain_order(None, 1, cancel_ns=value)
    with pytest.raises(ValueError):
        quality(None, budget=10, reference=[{"ts_ns": value, "px": 1}])


@pytest.mark.parametrize("closed, expected", [(True, "closed"), (False, "stale")])
def test_closed_and_stale_precede_invalid_price(closed, expected):
    obs = quality(
        Tape(), budget=10, samples=1,
        reference=[{"ts_ns": -2_000_000_000, "px": float("inf"), "closed": closed}],
    )["observations"][0]
    assert obs["reference_state"] == expected
    assert obs["basis_bps"] is None


def test_scaled_durations_cannot_overflow():
    with pytest.raises(ValueError):
        survival(None, time_ns=1, side="buy", limit=2, horizon_ms=1e308)
    with pytest.raises(ValueError):
        quality(None, budget=10, max_age_ms=1e308)


class LabelTape(Tape):
    start = 1_750_000_000_000_000_000

    def top_of_book(self):
        return super().top_of_book().with_columns(
            (pl.col("ts_ns") + self.start).alias("ts_ns"),
            block=pl.Series([1, 2]), bid_sz_0=pl.lit(1), ask_sz_0=pl.lit(2),
        )

    def events(self):
        return super().events().with_columns(
            (pl.col("ts_ns") + self.start).alias("ts_ns"),
            oid=pl.lit(1, dtype=pl.Int64), size_before=pl.lit(0), size_after=pl.lit(1),
            kind=pl.lit("add"), remove_reason=pl.lit(None, dtype=pl.String),
            seq=pl.lit(1), height=pl.lit(1),
        )


def test_forward_label_clock_does_not_wrap():
    tape = LabelTape()
    safe_ms = (2**63 - 1 - tape.start - 2) // 1_000_000
    _, labels = tables(tape, horizon_ms=safe_ms)
    assert labels["target_ns"][-1] == tape.start + 2 + safe_ms * 1_000_000
    assert labels["future_mid"].null_count() == 2
    for horizon in (safe_ms + 1, 9_223_372_036_854, 1e308):
        with pytest.raises(ValueError, match="horizon"):
            tables(tape, horizon_ms=horizon)
    with pytest.raises(ValueError, match="tolerance"):
        tables(tape, tolerance_ms=1e308)


@pytest.mark.parametrize("mid", [float("nan"), "inf", "-1", "0"])
def test_invalid_local_mid_does_not_invalidate_reference(mid):
    class NoMid(Tape):
        def cost(self, *args, **kwargs):
            return {"mid": mid}

    obs = quality(
        NoMid(), budget=10, reference=[{"ts_ns": 1, "px": 2}], samples=1
    )["observations"][0]
    assert obs["reference_state"] == "valid"
    assert obs["basis_bps"] is None

def test_decimal_duration_resolves_to_whole_nanoseconds():
    _, labels = tables(LabelTape(), horizon_ms=0.000123, tolerance_ms=0.0)
    assert labels["target_ns"][0] == LabelTape.start + 1 + 123
    with pytest.raises(ValueError, match="horizon"):
        tables(LabelTape(), horizon_ms=0.0001234)


def test_survival_keeps_one_nanosecond_at_epoch():
    tape = LabelTape()
    result = survival(tape, time_ns=tape.start + 1, side="buy", limit=2, horizon_ms=0.000001)
    assert result["end_ns"] == tape.start + 2 and not result["censored"]


def test_exact_quote_age_counts_as_fresh_for_both_clocks():
    class TwoQuotes(Tape):
        def top_of_book(self):
            return super().top_of_book().with_columns(ts_ns=pl.Series([250, 500]))

    result = quality(
        TwoQuotes(), budget=10, samples=1, max_age_ms=0.000249,
        reference=[{"ts_ns": 1, "px": 1.5}],
    )
    assert result["observations"][0]["reference_state"] == "valid"
    assert result["coverage_ns"] == {"valid": 249, "stale": 1}


def test_quality_can_reuse_reference_times_from_a_single_pass():
    result = quality(
        Tape(), budget=10, samples=2, reference=iter([{"ts_ns": 1, "px": 1.5}])
    )
    assert [r["basis_bps"] for r in result["observations"]] == [0, 0]


def test_quality_refuses_fractional_nanoseconds_and_float_epoch_clocks():
    with pytest.raises(ValueError, match="reference age"):
        quality(Tape(), budget=10, max_age_ms=0.0001234)
    with pytest.raises(ValueError, match="reference times"):
        quality(LabelTape(), budget=10, reference=[{"ts_ns": float(LabelTape.start + 2), "px": 2}])


@pytest.mark.parametrize("replacement_time", [1, 2])
def test_explain_order_rejects_reuse_after_checkpoint_cancel(replacement_time):
    class Reused(Tape):
        def events(self):
            return pl.DataFrame({
                "ts_ns": [1, replacement_time],
                "oid": [1, 1],
                "kind": ["remove", "add"],
                "remove_reason": ["cancel", None],
                "size_after": [None, 3],
            })

        def book_at(self, *, time_ns):
            return pl.DataFrame({
                "oid": [1], "sz": [1 if time_ns == 0 else 3], "size_ahead": [0],
            }) if time_ns == 0 or time_ns >= replacement_time else pl.DataFrame(
                schema={"oid": pl.Int64, "sz": pl.Int64, "size_ahead": pl.Int64}
            )

    with pytest.raises(ValueError, match="ambiguous order generation"):
        explain_order(Reused(), 1)


@pytest.mark.parametrize("replacement, expected", [
    (0.149, {"50": None, "90": None}),
    (0.15, {"50": 2, "90": None}),
    (0.27, {"50": 2, "90": 2}),
])
def test_depth_recovers_at_the_exact_fraction_of_initial_size(replacement, expected):
    class ThinBook(Tape):
        def book_at(self, *, time_ns):
            return pl.DataFrame({"side": ["ask", "ask"], "px": [2, 2],
                                 "oid": [1, 2], "sz": [0.1, 0.2]})

        def events(self):
            return pl.DataFrame({
                "ts_ns": [1, 2, 2, 3],
                "oid": [2, 1, 2, 1],
                "side": ["ask"] * 4,
                "px": [2] * 4,
                "kind": ["add", "remove", "remove", "add"],
                "size_after": [0.2, None, None, replacement],
                "remove_reason": [None, "cancel", "cancel", None],
            })

    row = survival(ThinBook(), time_ns=1, side="buy", limit=2, horizon_ms=0.000002)
    assert row["recovery_ns"] == expected
    # The replacement reuses an ID but does not restore original liquidity.
    assert row["remaining"] == 0 and row["new_depth"] == replacement
