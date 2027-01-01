from dataclasses import replace

from hyperghost.market_history import Definition, History

rule = Definition(
    "dex:ES", "a", 1, 10, 100, 1, 1, "USD", 0, 10, 5000, ((0, 10),)
)


def test_same_receipt_still_compares_the_full_definition():
    h = History(":memory:")
    h.record(rule)
    for expected in (
        replace(rule, lifecycle="b"),
        replace(rule, height=9),
        replace(rule, tick=2),
        replace(rule, taker_ppm=11),
        replace(rule, tiers=((0, 10), (500, 5))),
        replace(rule, state="paused"),
    ):
        assert h.fence(expected, 10, 100) == "definition_changed"
    h.close()


def test_same_receipt_validates_only_the_stored_definition(monkeypatch):
    h = History(":memory:")
    h.record(rule)
    validated = []
    validate = Definition.__post_init__

    def count(definition):
        validate(definition)
        validated.append(definition)

    monkeypatch.setattr(Definition, "__post_init__", count)
    assert h.fence(rule, 10, 100) is None
    assert validated == [rule]
    h.close()
