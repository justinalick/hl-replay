import pytest

from hyperghost.reference_tape import ReferenceTape, Update


HEADER = "received,effective,market,kind,value\n"


@pytest.mark.parametrize(
    "text",
    [
        HEADER + "10,8,SOL,mark,1,999\n",  # A stray comma published a one-tick mark.
        HEADER + '10,8,SOL,mark,"19',  # Truncated final field.
        HEADER + "10,8,SOL,mark\n",
        "effective,market,kind,value\n",
    ],
)
def test_reject_malformed_reference_tape(tmp_path, text):
    path = tmp_path / "marks.csv"
    path.write_text(text)
    with pytest.raises(ValueError):
        ReferenceTape.from_csv(path)


def test_reordered_fields_with_metadata_and_receipt_ties(tmp_path):
    path = tmp_path / "marks.csv"
    path.write_text(
        "market,comment,kind,effective,value,received\n"
        'SOL,"a,b",mark,8,1999,10\n\n'
        'SOL,"two\nlines",funding,9,-1,10\n',
        encoding="utf-8-sig",
    )
    tape = ReferenceTape.from_csv(path)
    assert tape.advance(9) == ()
    assert tape.advance(10) == (
        Update(10, 8, "SOL", "mark", 1999),
        Update(10, 9, "SOL", "funding", -1),
    )
    path.write_text(HEADER)
    assert ReferenceTape.from_csv(path).rows == ()
