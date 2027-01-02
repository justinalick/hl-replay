"""Quiet heights share a valuation but retain independent per-height results."""

from test_cost_series import _recording


def test_quiet_series_across_seed_and_active_heights(tmp_path):
    replay = _recording(tmp_path, delay=2)
    heights = [104, 101, 100, 103, 102, 101]
    rows = replay.cost_series("buy", blocks=heights, size="1.2")
    assert rows == [
        dict(
            replay.cost("buy", block=h, size="1.2"),
            requested_block=h,
            seed_height=100,
            verified_to=104,
            seeded=h < 102,
            event_age_blocks=None if h < 102 else h - 102,
        )
        for h in heights
    ]
    rows[0]["capacity_from_mid"][0]["size"] = "edited"
    assert rows[3]["capacity_from_mid"][0]["size"] != "edited"
