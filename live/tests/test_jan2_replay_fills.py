"""An execution can remove the last historical bid in its own block."""

import json
from types import SimpleNamespace

import pytest

from hg_live.strategy import Frame, Intent, Replay, State, units


@pytest.fixture
def sparse(tmp_path):
    hg = pytest.importorskip("hyperghost")

    def write(name, rows):
        path = tmp_path / name
        path.write_text("".join(json.dumps(row) + "\n" for row in rows))
        return path

    def block(i, events):
        return dict(
            block_number=i, block_time=f"2026-01-01T00:00:0{i}.0",
            local_time="x", events=events,
        )

    def diff(oid, change):
        return dict(
            user="u", coin="X", side="A" if oid == 2 else "B", oid=oid,
            px="12" if oid == 2 else "10", raw_book_diff=change,
        )

    add = {"new": {"sz": "1"}}
    trade = diff(1, {"update": {"origSz": "1", "newSz": "0"}})
    fill = dict(coin="X", side="B", px="10", sz="1", oid=1, tid=1, crossed=False)
    diffs = [
        block(1, [diff(1, add), diff(2, add)]),
        block(2, [trade, diff(1, "remove")]),
        block(3, [diff(3, add)]),
        block(4, [diff(3, "remove"), diff(2, "remove")]),
    ]
    fills = [block(i, [["u", fill]] if i == 2 else []) for i in range(1, 5)]
    snapshots = [write(name, [[["X", [[], []]]]]) for name in ("start", "end")]
    return hg.NodeReplay(
        write("d", diffs), write("f", fills), snapshots, "X", 2, heights=[0, 4]
    )


@pytest.mark.parametrize("handle", [False, True])
def test_fill_on_one_sided_book_reaches_inventory_before_next_decision(sparse, handle):
    import hyperghost as hg

    position = 0
    decisions = []

    def account(ctx):
        nonlocal position
        position += sum(units(size, 2) for _, _, size, _ in ctx.fills)

    def observe(ctx):
        account(ctx)
        frame = Frame("X", 1, ctx.block + 1, ctx.ts_ns, ctx.ts_ns, 1, 100000, 120000, 0)
        return frame, State(position, (), ctx.block)

    def decide(frame, state):
        decisions.append((frame.height, state.position))
        if state.position:
            return ()
        client = f"0x{frame.height:032x}"
        return (Intent(client, 100, 110000, frame.received_ns + 1, "mm"),)

    unquoted = []

    def on_unquoted_fills(ctx):
        assert type(ctx) is hg.Context
        unquoted.append((ctx.block, ctx.best_bid, ctx.best_ask, ctx.fills))
        account(ctx)

    policy = SimpleNamespace(decide=decide)
    if not handle:
        with pytest.raises(ValueError, match="on_unquoted_fills"):
            sparse.simulate(Replay(policy, observe, 2), latency=1)
        assert decisions == [(1, 0)]
        return

    replay = Replay(policy, observe, 2, on_unquoted_fills=on_unquoted_fills)
    result = sparse.simulate(replay, latency=1)
    assert unquoted == [(1, None, 12, [(0, 11, 1, "maker")])]
    assert decisions == [(1, 0), (3, 100)]
    assert result.orders["status"].to_list() == ["filled"]


def test_no_quotes_or_fills_remains_idle():
    replay = Replay(None, None, 2)
    ctx = SimpleNamespace(best_bid=10, best_ask=None)
    replay.on_block(ctx)
    ctx.fills = []
    replay.on_block(ctx)
    assert not replay.trace
