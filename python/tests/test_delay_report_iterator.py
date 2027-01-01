import hyperghost as hg


def test_report_orders_are_consumed_once_and_normalized_against_earliest():
    samples = [(200, "alo", 2), (100, "cancel", 3), (110, "taker", 4)]

    def orders():
        row = {}
        for sent, action, blocks in samples:
            row.update(sent_ns=sent, action=action, replay_blocks=blocks)
            yield row

    expected = hg.Delays([(t - 100, action, blocks) for t, action, blocks in samples])
    assert hg.Delays.from_report({"orders": orders()}) == expected
    assert hg.Delays.from_report({"orders": [dict(r) for r in orders()]}) == expected
