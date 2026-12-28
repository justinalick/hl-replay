"""Descriptive comparisons of policy shortfalls on matched windows."""

from math import isfinite
from statistics import mean

# Ignore floating-point noise in outcome counts only.
_TIE_BPS = 1e-9


def summarize_contrasts(runs):
    """Subtract each alternative's cost from IOC cost within each window."""
    if not runs:
        raise ValueError("no windows")

    def arms(run):
        return [(row["policy"], row["rate_bps"]) for row in run["rows"]]

    labels = arms(runs[0])
    if not labels or labels[0][0] != "ioc" or any(
        policy == "ioc" for policy, _ in labels[1:]
    ):
        raise ValueError("expected a single IOC arm in first position")
    if any(arms(run) != labels for run in runs):
        raise ValueError("policy arms must match across windows")

    # Keep positional identity even when two priority rates are identical.
    ioc_incomplete = sum(run["rows"][0]["residual"] > 0 for run in runs)
    contrasts = []
    for i, (policy, rate) in enumerate(labels[1:], start=1):
        deltas = [
            run["rows"][0]["shortfall_bps"] - run["rows"][i]["shortfall_bps"]
            for run in runs
        ]
        if not all(map(isfinite, deltas)):
            raise ValueError("non-finite shortfall contrast")
        incomplete = [run["rows"][i]["residual"] > 0 for run in runs]
        contrasts.append(
            {
                "arm_index": i,
                "policy": policy,
                "rate_bps": rate,
                "deltas_bps": deltas,
                "mean_bps": mean(deltas),
                "median_bps": sorted(deltas)[(len(deltas) - 1) // 2],
                "wins": sum(d > _TIE_BPS for d in deltas),
                "ties": sum(abs(d) <= _TIE_BPS for d in deltas),
                "losses": sum(d < -_TIE_BPS for d in deltas),
                "ioc_incomplete": ioc_incomplete,
                "alternative_incomplete": sum(incomplete),
                "wins_when_incomplete": sum(
                    d > _TIE_BPS and partial for d, partial in zip(deltas, incomplete)
                ),
            }
        )
    return contrasts
