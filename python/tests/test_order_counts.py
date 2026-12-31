from hyperghost import metrics
import polars as pl


def test_count_traded_orders_across_id_reuse_including_seed():
    # A seed order trades twice. Its first replacement trades once, the
    # second never trades. All three are independently canceled.
    kinds = ["fill", "fill", "remove", "add", "fill", "remove", "add", "remove"]
    events = pl.DataFrame({
        "oid": [7] * len(kinds),
        "side": ["bid"] * len(kinds),
        "kind": kinds,
        "remove_reason": ["cancel" if k == "remove" else None for k in kinds],
    })
    bid = metrics._ctf(events).row(0, named=True)
    assert (bid["adds"], bid["cancels"], bid["traded"], bid["fills"]) == (2, 3, 2, 3)
    assert bid["cancel_to_fill"] == 1.5
