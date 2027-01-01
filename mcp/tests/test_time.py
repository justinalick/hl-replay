from hyperghost_mcp.core import _iso


def test_iso_truncates_nanoseconds_without_advancing_the_event():
    t = 1_700_000_000_000_000_000
    assert _iso(t + 999_999) == "2023-11-14T22:13:20.000Z"
    assert _iso(t + 1_000_000) == "2023-11-14T22:13:20.001Z"
    assert _iso(t + 999_999_999) == "2023-11-14T22:13:20.999Z"
    assert _iso(t + 1_000_000_000) == "2023-11-14T22:13:21.000Z"
    assert _iso(None) is None


def test_book_uses_the_millisecond_containing_the_block():
    from hyperghost_mcp.core import Store

    store = Store()
    name = store.load("fixture")["window"]
    # The fixture timestamp is 1764547333331999594 ns.
    page = store.book(name, start_block=1291, n_blocks=1)
    assert page["blocks"][0]["time"] == "2025-12-01T00:02:13.331Z"
