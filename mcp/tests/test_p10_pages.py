"""Level keys must follow the requested depth, including sparse and partial pages."""

from hyperghost_mcp.core import MAX_DEPTH, Store


def test_project_cached_pages():
    store = Store()
    summary = store.load("fixture")
    window = summary["window"]
    full = store.get(window).top(MAX_DEPTH)
    for depth in (MAX_DEPTH, 1, 3):
        for start in (0, 201, summary["blocks"] - 3):
            rows = full.slice(start, 20).to_dicts()
            page = store.book(window, start, 20, depth)["blocks"]
            assert len(rows) == len(page)
            for row, actual in zip(rows, page, strict=True):
                assert actual["block"] == row["block"]
                for side in ("bid", "ask"):
                    assert actual[side + "s"] == [
                        [row[f"{side}_px_{i}"], row[f"{side}_sz_{i}"]]
                        for i in range(depth)
                        if row[f"{side}_px_{i}"] is not None
                    ]
