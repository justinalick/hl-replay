import hyperghost as hg
from hyperghost.policies import compare, paired


def test_paired_reuses_the_book_only_within_one_call(monkeypatch):
    replay = hg.OxfordReplay(*hg.fixture_paths())
    windows = [(30, 60), (31, 61), (30, 60)]
    args = dict(side="buy", size=0.002, limit=90500, taker_bps=3)
    expected = [compare(replay, start=a, deadline=b, **args) for a, b in windows]
    calls = []
    original = replay.top_of_book

    def book():
        calls.append(True)
        return original()

    monkeypatch.setattr(replay, "top_of_book", book)
    for count in (1, 2):
        assert paired(replay, iter(windows), contrasts=True, **args)["runs"] == expected
        assert len(calls) == count
