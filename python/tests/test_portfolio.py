import pytest
import hyperghost as hg
from hyperghost.portfolio import Portfolio, Refused


@pytest.mark.parametrize("action", ["submit", "cancel"])
def test_before_match_cannot_send_an_order_or_cancel_into_the_current_block(action):
    class Early:
        def before_match(self, desk):
            if "BTC" not in desk.observed:
                return
            assert desk.observed["BTC"][0] < desk.ts_ns
            with pytest.raises(Refused, match="before_match"):
                if action == "submit":
                    desk.submit("BTC", "bid", price, 100, "ioc")
                else:
                    desk.cancel(maker)

    p = Portfolio([hg.OxfordReplay(*hg.fixture_paths())], hooks=[Early()])
    assert p.step()
    price = (p.depth("BTC")[1][0][0] // 10 + 100) * 10
    maker = p.submit("BTC", "bid", 800_000, 100)
    assert p.step() and not p.fills and p.states[maker].status == "resting"
    p.cancel(maker)
    p.submit("BTC", "bid", price, 100, "ioc")
    assert p.step() and p.states[maker].status == "canceled" and p.positions["BTC"] == 100


def test_market_clock_no_future_and_native_fill_parity():
    btc = hg.OxfordReplay(*hg.fixture_paths())
    sol = hg.NodeReplay(**hg.node_fixture_paths())
    p = Portfolio([sol, btc])
    assert p.step() and p.updated == ("BTC",)
    with pytest.raises(RuntimeError):
        p.depth("SOL")
    ask = p.depth("BTC")[1][0][0]
    px = ((ask // 10) + 100) * 10
    k = p.submit("BTC", "bid", px, 100, "ioc")
    p.step()

    class Take(hg.Strategy):
        sent = False

        def on_block(self, ctx):
            if not self.sent:
                ctx.submit("bid", px / 10, 0.001, "ioc")
                self.sent = True

    fills = btc.simulate(Take(), impact=True).fills
    assert p.positions["BTC"] == 100
    assert [(f.price, f.lots) for f in p.fills] == [
        (round(x * 10), round(q * 100000))
        for x, q in fills.select("px", "sz").iter_rows()
    ]
    assert p.states[k].status == "filled"
    while "SOL" not in p.observed:
        assert p.step()
    k2 = p.submit("SOL", "bid", 500000, 100)
    assert k2.id == k.id and k != k2
    assert p.step() and p.states[k2].status == "resting"
    p.cancel(k2)
    assert p.step() and p.states[k2].status == "canceled"


def test_refuse_duplicates_and_fail_closed_on_hook_error():
    r = hg.OxfordReplay(*hg.fixture_paths())
    with pytest.raises(ValueError):
        Portfolio([r, r])

    class Broken:
        def on_block(self, p):
            p.step()

    p = Portfolio([r], hooks=[Broken()])
    with pytest.raises(RuntimeError):
        p.step()
    assert p.stopped


def test_simultaneous_markets_share_a_cut_and_keep_independent_queues(tmp_path):
    import json

    def window(coin):
        def write(name, data):
            path = tmp_path / (coin + name)
            path.write_text("".join(json.dumps(x) + "\n" for x in data))
            return path

        def row(i, side, px):
            return dict(
                coin=coin,
                side=side,
                limitPx=str(px),
                sz="5",
                oid=i,
                timestamp=1,
                isTrigger=False,
                tif="Alo",
            )

        def block(i, events):
            return dict(
                local_time="x",
                block_time=f"2026-01-01T00:00:0{i}.1",
                block_number=i,
                events=events,
            )

        opening = [[coin, [[], [row(7, "A", 101)]]]]
        closing = [[coin, [[row(1, "B", 90), row(2, "B", 89)], [row(7, "A", 101)]]]]
        diffs = [
            block(
                i,
                [
                    dict(
                        user="u",
                        coin=coin,
                        oid=i,
                        side="B",
                        px=str(91 - i),
                        raw_book_diff={"new": {"sz": "5"}},
                    )
                ],
            )
            for i in (1, 2)
        ]
        return hg.NodeReplay(
            diffs=write("d", diffs),
            fills=write("f", [block(i, []) for i in (1, 2)]),
            checkpoints=[write("a", [opening]), write("b", [closing])],
            coin=coin,
            sz_decimals=2,
            heights=[0, 2],
        )

    p = Portfolio([window("Alpha"), window("Beta")])
    assert p.step() and p.updated == ("Alpha", "Beta")
    maker = p.submit("Alpha", "bid", 900000, 100)
    taker = p.submit("Beta", "bid", 1010000, 300, "ioc")
    assert p.step()
    assert p.states[maker].ahead == 500 and p.states[taker].filled == 300
    assert p.positions == {"Alpha": 0, "Beta": 300}
    assert not p.step()
