from hl_market import l4


def test_reuse_exact_queues_across_frames_without_changing_tape(tmp_path, monkeypatch):
    monkeypatch.setattr(l4, "KEYFRAME", 3)
    cached, reference = l4.Queues(), l4.Queues()
    bid = [("bid", 10, 2**60, 0.1), ("bid", 10, 5, 0.2)]
    ask = [("ask", 11, 6, 1.0)]
    previous = None
    with l4.destination(tmp_path / "db", "node-live") as db:
        for n, orders in enumerate(
            [
                bid,
                bid,
                bid[::-1],
                bid[::-1],
                [],
                bid,
                [("bid", 10, 7, 0.2), ("bid", 10, 5, 0.1)],
                bid,
            ]
        ):
            if n == 7:
                cached.reset()
                reference.previous.clear()
            for coin in ("X", "Y"):
                current = orders if coin == "X" else bid[::-1]
                frame = {
                    "l2": [("bid", 10, 0.3, 2), ("ask", 11, 1.0, 1)],
                    "l4": [*current, ("bid", 9, 4, 25.0), *ask],
                }
                book, levels = cached.prepare(coin, frame)
                expected_book, expected_rows = l4.snapshot(frame)
                assert book == expected_book
                if coin == "X":
                    if n == 1:
                        assert levels["bid", 10] is previous["bid", 10]
                    if n == 2:
                        assert levels["bid", 10][1]["ahead"] == "0.2"
                    if n == 7:
                        assert levels["ask", 11] is not previous["ask", 11]
                    previous = levels
                l4.write(db, coin, "book", n, n, book, queues=cached, levels=levels)
                seq, payload = db.execute(
                    "SELECT seq, payload FROM orders ORDER BY seq DESC LIMIT 1"
                ).fetchone()
                assert payload == reference.pack(coin, seq, expected_rows)
                assert l4.unpack(db, seq) == expected_rows
