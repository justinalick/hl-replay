from copy import deepcopy

import hyperghost as hg
from hyperghost.conditional import Triggers
from hyperghost.portfolio import Portfolio
from hyperghost.reference_tape import ReferenceTape, Update


def test_fork_shares_frozen_updates_and_keeps_its_own_publication_state():
    replay = hg.OxfordReplay(*hg.fixture_paths())
    first, second = next(replay.blocks())["ts_ns"].unique().sort()[:2]
    tape = ReferenceTape(
        [
            Update(first, first, "BTC", "mark", 10),
            Update(second, second, "BTC", "mark", 11),
        ]
    )
    desk = Portfolio([replay], hooks=[tape, Triggers(tape, 1)])
    assert desk.step()
    branch = desk.fork()
    other, triggers = branch.hooks
    assert triggers.tape is other and other is not tape
    assert other.latest is not tape.latest
    assert other.rows[0] is tape.rows[0]
    assert other.rows[1] is tape.rows[1]
    assert other.rows[0] is other.batch[0] is other.latest["BTC", "mark"]
    assert branch.step()
    assert other.at("BTC", "mark", 0) == 11
    assert tape.at("BTC", "mark", 0) == 10
    assert tape.cursor == 1 and tape.batch == tape.rows[:1]


def test_deepcopy_keeps_custom_update_state_private():
    class Label(str):
        pass

    class CustomUpdate(Update):
        __slots__ = ("extra",)

    market = Label("BTC")
    market.notes = []
    row = CustomUpdate(2, 2, "BTC", "mark", 12)
    object.__setattr__(row, "extra", [])
    tape = ReferenceTape([Update(1, 1, market, "mark", 10), row])
    tape.advance(2)
    branch = deepcopy(tape)
    branch.rows[0].market.notes.append(1)
    branch.rows[1].extra.append(2)
    assert not market.notes and not row.extra
    assert branch.rows[1] is branch.batch[1] is branch.latest["BTC", "mark"]


def test_extra_update_state_is_copied():
    annotated = Update(0, 0, "BTC", "mark", 9)
    vars(annotated)["notes"] = []
    deepcopy(annotated).notes.append(0)
    assert not annotated.notes
