from hyperghost.feed_veto import FeedVeto, Quote


def test_stalled_book_before_deadline():
    veto = FeedVeto(
        ttl_ns=100,
        max_skew_ns=90,
        hold_ns=5,
        tolerance_ticks=1,
        drift_ticks_per_sec=0,
        basis_ticks=3,
    )
    book = Quote(99, 101, 0)

    def feed(t, quote):
        return veto.check(t, book, quote, deadline_ns=80)

    assert feed(0, Quote(102, 104, 0)).reason is None
    assert feed(10, Quote(108, 110, 10)).warning_ns == 10
    stop = feed(15, Quote(108, 110, 15))
    assert (stop.reason, stop.lead_ns) == ("divergent", 65)
    assert feed(16, None).reason == "reference_unavailable"
    assert feed(17, Quote(108, 110, 17)).reason is None
    assert feed(22, Quote(90, 92, 22)).reason is None
    assert feed(80, Quote(90, 92, 80)).reason == "deadline"


def test_stale_reference_and_uncertainty():
    v = FeedVeto(
        ttl_ns=100,
        max_skew_ns=40,
        hold_ns=0,
        tolerance_ticks=0,
        drift_ticks_per_sec=10**9,
    )
    q = Quote(99, 101, 100)
    assert (
        v.check(100, q, Quote(102, 104, 0), deadline_ns=200).reason
        == "reference_unavailable"
    )
    assert v.check(100, q, Quote(104, 106, 50), deadline_ns=200).reason == "unaligned"
    assert v.check(100, q, Quote(104, 106, 100, 3), deadline_ns=200).reason is None
