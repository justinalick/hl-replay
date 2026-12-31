import pytest
from hyperghost.reference_tape import ReferenceTape, Update


def test_as_of_clock_preserves_intermediate_prices(tmp_path):
    path = tmp_path / "prices"
    path.write_text(
        "received,effective,market,kind,value\n4,1,X,mark,11\n4,3,X,mark,9\n6,5,X,funding,-1\n"
    )
    t = ReferenceTape.from_csv(path)
    assert not t.advance(3)
    assert [r.value for r in t.advance(4)] == [11, 9]
    assert t.at("X", "mark", 1) == 9 and t.at("X", "mark", 0) is None
    assert t.at("X", "funding", 100) is None
    assert t.advance(6)[0].value == -1 and not t.advance(6)
    with pytest.raises(ValueError):
        t.advance(4)


def test_reject_ambiguous_revisions():
    with pytest.raises(ValueError):
        ReferenceTape([Update(1, 1, "X", "mark", 2)] * 2)


def test_csv_cannot_replace_receipt_time_with_an_earlier_column(tmp_path):
    path = tmp_path / "marks.csv"
    path.write_text(
        "received,effective,market,kind,value,received\n"
        "50,10,SOL,mark,123,10\n"
    )
    with pytest.raises(ValueError, match="duplicate"):
        ReferenceTape.from_csv(path)
