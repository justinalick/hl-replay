"""Cash holds during repeated admissions between two matches."""

import json

import pytest

from hyperghost.portfolio import Portfolio, Refused
from hyperghost.spot import CashAccount, SpotReplay


def _desk(tmp_path, base, quote, hooks=()):
    def write(name, rows):
        path = tmp_path / name
        path.write_text("".join(json.dumps(r) + "\n" for r in rows))
        return path

    def block(i, events):
        return dict(
            local_time="x",
            block_time=f"2026-12-16T00:00:0{i}.5",
            block_number=i,
            events=events,
        )

    order = dict(user="u", oid=1, coin="@1", side="A", px="12")
    add = dict(order, raw_book_diff={"new": {"sz": "1"}})
    second = dict(add, oid=2, px="16")

    def ask(i, price):
        return dict(
            coin="@1", oid=i, side="A", limitPx=price, sz="1",
            tif="Alo", isTrigger=False,
        )

    recording = SpotReplay(
        write("diffs", [block(1, [add]), block(2, [second])]),
        write("fills", [block(i, []) for i in (1, 2)]),
        [
            write("start", [[["@1", [[], []]]]]),
            write("end", [[["@1", [[], [ask(1, "12"), ask(2, "16")]]]]]),
        ],
        coin="@1",
        sz_decimals=0,
        heights=[0, 2],
    )
    desk = Portfolio([recording], hooks=(*hooks, CashAccount("@1", base, quote)))
    assert desk.step()
    return desk


def test_same_cut_reservations_do_not_rescan_every_live_order(tmp_path):
    class Counted(dict):
        visited = 0

        def items(self):
            for item in super().items():
                self.visited += 1
                yield item

        def __reversed__(self):
            for key in super().__reversed__():
                self.visited += 1
                yield key

    desk = _desk(tmp_path, 64, 64 * 10**9)
    desk.open = Counted()
    for _ in range(64):
        desk.submit("@1", "bid", 10**9, 1)
        desk.submit("@1", "ask", 2 * 10**9, 1)
    for side in ("ask", "bid"):
        with pytest.raises(Refused, match="balance"):
            desk.submit("@1", side, 10**9, 1)
    assert desk.open.visited <= len(desk.open)


def test_withdrawals_and_cancels_have_distinct_reservation_timing(tmp_path):
    desk = _desk(tmp_path, 0, 3 * 10**9)
    desk.submit("@1", "bid", 10**9, 1)
    desk.submit("@1", "bid", 10**9, 1)
    fork = desk.fork()
    fork.withdraw_all("@1")
    key = fork.submit("@1", "bid", 10**9, 3)
    fork.cancel(key)
    for branch, lots in ((desk, 2), (fork, 1)):
        with pytest.raises(Refused, match="balance"):
            branch.submit("@1", "bid", 10**9, lots)
    assert fork.step() and not fork.open
    fork.submit("@1", "bid", 10**9, 3)


def test_rejected_orders_and_nested_submits(tmp_path):
    class SubmitAgain:
        def on_submit(self, desk, key):
            if key.id == 1:
                with pytest.raises(Refused, match="balance"):
                    desk.submit("@1", "bid", 10**9, 2)
                desk.submit("@1", "bid", 10**9, 1)

    desk = _desk(tmp_path, 0, 2 * 10**9, [SubmitAgain()])
    rejected = desk.submit("@1", "bid", 1, 1)
    assert desk.states[rejected].status == "rejected"
    desk.submit("@1", "bid", 10**9, 1)
    assert len(desk.open) == 2
    with pytest.raises(Refused, match="balance"):
        desk.submit("@1", "bid", 10**9, 1)


def test_partial_fill_releases_only_its_hold_and_books_price_improvement(tmp_path):
    tick = 10**8
    desk = _desk(tmp_path, 0, 35 * tick)
    key = desk.submit("@1", "bid", 13 * tick, 2, "gtc")
    with pytest.raises(Refused):
        desk.submit("@1", "bid", 10 * tick, 1)
    assert desk.step() and key in desk.open and desk.states[key].filled == 1
    # One lot cost 12. Its sibling still holds 13, leaving 10 available.
    assert (desk.hooks[-1].base, desk.hooks[-1].quote) == (1, 23 * tick)
    with pytest.raises(Refused):
        desk.submit("@1", "bid", 10 * tick + 1, 1)
    desk.submit("@1", "bid", 10 * tick, 1)
    desk.submit("@1", "ask", 12 * tick, 1)
    with pytest.raises(Refused):
        desk.submit("@1", "ask", 12 * tick, 1)


def test_same_size_fork_cannot_reuse_another_desks_holds(tmp_path):
    desk = _desk(tmp_path, 0, 2 * 10**9)
    fork = desk.fork()
    desk.submit("@1", "bid", 10**9, 1)
    fork.submit("@1", "bid", 2 * 10**9, 1)
    account = desk.hooks[-1]
    request = next(iter(desk.open.values()))
    account.before_submit(desk, request)
    with pytest.raises(Refused):
        account.before_submit(fork, request)


def test_standalone_hook_needs_only_open_orders_and_states():
    from types import SimpleNamespace
    from hyperghost.portfolio import Request

    account = CashAccount("@1", 0, 2 * 10**9)
    desk = SimpleNamespace(
        open={}, states={}, decimals=lambda m: (8, 0)
    )
    request = Request("@1", "bid", 10**9, 2, "alo", "test")
    account.before_submit(desk, request)
    desk.open[1] = request
    desk.states[1] = SimpleNamespace(filled=1)
    with pytest.raises(Refused):
        account.before_submit(desk, request)


def test_pickled_account_does_not_retain_its_portfolio(tmp_path):
    import pickle
    import weakref

    desk = _desk(tmp_path, 0, 2 * 10**9)
    account = desk.hooks[-1]
    desk.submit("@1", "bid", 10**9, 1)
    copy = pickle.loads(pickle.dumps(account))
    assert (copy.base, copy.quote) == (0, 2 * 10**9)
    owner = weakref.ref(desk)
    del desk
    assert owner() is None


def test_standalone_check_after_partial_fill(tmp_path):
    tick = 10**8
    desk = _desk(tmp_path, 0, 35 * tick)
    key = desk.submit("@1", "bid", 13 * tick, 2, "gtc")
    request = desk.orders[key]._replace(price=10 * tick, lots=1)
    other = CashAccount("@1", 0, 35 * tick)
    with pytest.raises(Refused):
        other.before_submit(desk, request)
    assert desk.step() and desk.states[key].filled == 1
    other.quote = 23 * tick
    other.before_submit(desk, request)


def test_switching_pairs_invalidates_previous_holds(tmp_path):
    desk = _desk(tmp_path, 0, 10**9)
    account = desk.hooks[-1]
    key = desk.submit("@1", "bid", 10**9, 1)
    with pytest.raises(Refused):
        account.before_submit(desk, desk.orders[key])
    account.pair = "@2"
    desk.decimals = lambda market: (8, 0)
    account.before_submit(desk, desk.orders[key]._replace(market="@2"))


def test_fork_preserves_account_subclass_slots(tmp_path):
    class Annotated(CashAccount):
        __slots__ = ("notes",)

    account = Annotated("@1", 0, 2 * 10**9)
    account.notes = ["opening"]
    desk = _desk(tmp_path, 0, 2 * 10**9, hooks=(account,))
    desk.submit("@1", "bid", 10**9, 1)
    copy = desk.fork().hooks[0]
    copy.notes.append("branch")
    assert account.notes == ["opening"]
    assert copy.notes == ["opening", "branch"]


def test_account_restored_without_a_reservation_cache(tmp_path):
    desk = _desk(tmp_path, 0, 10**9)
    account = desk.hooks[-1]
    # Older accounts persisted only their pair and balances.
    vars(account).pop("_reservations", None)
    desk.submit("@1", "bid", 10**9, 1)
    with pytest.raises(Refused):
        desk.submit("@1", "bid", 10**9, 1)
