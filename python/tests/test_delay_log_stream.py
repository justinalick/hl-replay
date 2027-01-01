import polars as pl

import hyperghost as hg


def test_reused_sample_row_and_frame_match_seeded_draws():
    samples = [(i * 1000, ("cancel", "alo", "taker")[i % 3], i % 7 + 1) for i in range(200)]

    def rows():
        row = {}
        for t, action, blocks in samples:
            row.update(sent_ns=t, action=action, blocks=blocks, unused="extra")
            yield row

    frame = pl.DataFrame(dict(r) for r in rows())
    expected = hg.Delays(samples)
    for data in (rows(), frame):
        actual = hg.Delays(data)
        assert actual.to_dict() == expected.to_dict()
        assert actual.describe() == expected.describe()
        for seed in range(50):
            for kind in ("cancel", "alo", "taker"):
                assert actual.draw(seed, 4000, kind) == expected.draw(seed, 4000, kind)
    assert hg.Delays(pl.DataFrame(), cancel=1, alo=2, taker=3).quantile("alo", 0.5) == 2


def test_missing_measurement_field_keeps_the_original_key_error():
    import pytest

    with pytest.raises(KeyError, match="blocks"):
        hg.Delays(pl.DataFrame({"sent_ns": [1], "action": ["alo"]}))
