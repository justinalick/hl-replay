from hyperghost_mcp.core import MAX_DEPTH, Store


def test_shallower_pages_reuse_deep_book_and_preserve_columns(monkeypatch):
    store = Store()
    summary = store.load("fixture")
    name = summary["window"]
    window = store.get(name)
    shallow = window.top(1)
    expected = store.book(name, start_block=11, n_blocks=3)
    wide = window.top(MAX_DEPTH)

    def unexpected(*args, **kwargs):
        raise AssertionError("smaller depth triggered another full replay")

    monkeypatch.setattr(type(window.replay), "top_of_book", unexpected)
    assert window.top(1).equals(shallow)
    assert store.load("fixture") == summary
    assert store.book(name, start_block=11, n_blocks=3) == expected
    medium = store.book(name, start_block=11, n_blocks=3, depth=3)
    assert medium["blocks"][0]["bids"] == [
        [wide[f"bid_px_{i}"][11], wide[f"bid_sz_{i}"][11]] for i in range(3)
    ]
