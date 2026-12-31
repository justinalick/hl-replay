"""Hooks together: an order one hook refuses must not stop the run."""

import hyperghost as hg
import pytest
from hyperghost.conditional import Trigger, Triggers
from hyperghost.frame_ring import Ring
from hyperghost.lifecycle import Change, Lifecycle
from hyperghost.liquidation import Liquidator
from hyperghost.portfolio import Portfolio
from hyperghost.portfolio_margin import Margin
from hyperghost.reference_tape import ReferenceTape, Update
from hyperghost.twap import Twap

SEC = 10**9
TIERS = {"BTC": ((0, 10),)}


def desk(*hooks):
    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=hooks)
    assert p.step()
    return p


def finish(p):
    while p.step():
        pass
    assert not p.stopped


def test_twap_goes_on_when_margin_runs_out():
    m = Margin({"c": 60_000_000}, {"BTC": "c"}, TIERS, {"BTC": 903_000})
    t = Twap("BTC", "bid", 3000, 300)
    p = desk(m, t)
    t.start(p)
    finish(p)
    assert 0 < t.filled < 3000
    assert {r[2] for r in t.refused} == {"insufficient free margin"}


def test_twap_skips_a_halt_and_catches_up():
    start = desk().ts_ns
    halt = Lifecycle(
        [Change(start + 40 * SEC, "BTC", "halt"), Change(start + 80 * SEC, "BTC", "open")]
    )
    t = Twap("BTC", "bid", 3000, 300)
    p = desk(halt, t)
    t.start(p)
    finish(p)
    assert t.refused and t.children[-1] in p.states
    sizes = [p.orders[k].lots for k in t.children]
    assert max(sizes) > sizes[0]  # the slice missed in the halt is made up


@pytest.mark.parametrize("side", ["bid", "ask"])
def test_every_slice_of_a_small_twap_is_worth_ten_dollars(side):
    t = Twap("BTC", side, 115, 300)
    p = desk(t)
    t.start(p)
    finish(p)
    assert len(t.children) > 3
    assert "rejected" not in {p.states[k].status for k in t.children}


def test_stop_in_a_halted_market_is_refused_with_a_reason():
    first = desk()
    start, bid = first.ts_ns, first.depth("BTC")[0][0][0]
    tape = ReferenceTape([Update(start + 5 * SEC, start + 5 * SEC, "BTC", "mark", bid - 1000)])
    s = Triggers(tape, 10 * SEC)
    p = desk(tape, Lifecycle([Change(start + 2 * SEC, "BTC", "halt")]), s)
    i = s.arm(p, Trigger("BTC", "ask", "stop", bid - 500, 100, group="g"))
    j = s.arm(p, Trigger("BTC", "ask", "take", bid + 5000, 100, group="g"))
    finish(p)
    assert s.results[i].startswith("refused: closed market")
    assert s.results[j] == "canceled"


def test_liquidation_waits_for_a_halted_market_to_reopen():
    first = desk()
    start, ask = first.ts_ns, first.depth("BTC")[1][0][0]
    crash, reopen = start + 4 * SEC, start + 20 * SEC
    halt = Lifecycle([Change(start + 3 * SEC, "BTC", "halt"), Change(reopen, "BTC", "open")])
    m = Margin(
        {"c": 12_000_000},
        {"BTC": "c"},
        TIERS,
        lambda _, t: ask if t < crash else ask * 85 // 100,
    )
    liq = Liquidator(m, {"BTC": (ask * 7 // 100 * 10, 2 * ask)})
    p = desk(halt, m, liq)
    p.submit("BTC", "bid", (ask + 1000) // 10 * 10, 100, "ioc")
    finish(p)
    assert liq.attempts and liq.attempts[0][0] >= reopen
    assert p.positions["BTC"] == 0


def test_a_ring_without_its_header_yet_is_a_clear_error(tmp_path):
    pytest.importorskip("fcntl")
    path = tmp_path / "ring"
    path.touch()
    with pytest.raises(ValueError, match="not ready"):
        Ring.attach(path)


def test_a_refusal_inside_on_submit_is_not_taken_for_the_placed_order():
    class Hedge:
        def on_submit(self, d, key):
            if d.orders[key].owner == "twap":
                d.submit("BTC", "ask", 800_000, 5000, owner="hedge")

    m = Margin({"c": 60_000_000}, {"BTC": "c"}, TIERS, {"BTC": 903_000})
    t = Twap("BTC", "bid", 300, 300)
    p = desk(m, t, Hedge())
    # The slice is already on its way, so the TWAP must not note it as refused.
    with pytest.raises(RuntimeError, match="on_submit"):
        t.start(p)
    assert p.stopped and not t.refused


@pytest.mark.parametrize("callback", ["on_submit", "on_cancel"])
def test_all_order_hooks_see_the_same_market_cut(callback):
    observed = []

    class Advance:
        def try_advance(self, d, key):
            try:
                d.step()
            except RuntimeError:
                pass

    class Record:
        def record(self, d, key):
            observed.append(d.ts_ns)

    setattr(Advance, callback, Advance.try_advance)
    setattr(Record, callback, Record.record)
    p = desk(Advance(), Record())
    cut = p.ts_ns
    key = p.submit("BTC", "bid", 800_000, 100)
    if callback == "on_cancel":
        p.cancel(key)
    assert observed == [cut]
    assert p.step() and p.ts_ns > cut


def test_nested_submission_preserves_outer_hook_boundary():
    class Nested:
        def on_submit(self, d, key):
            if d.orders[key].owner == "parent":
                d.submit("BTC", "bid", 810_000, 100, owner="child")
                with pytest.raises(RuntimeError, match="recursive"):
                    d.step()

    p = desk(Nested())
    p.submit("BTC", "bid", 800_000, 100, owner="parent")
    assert len(p.open) == 2 and p.step()
