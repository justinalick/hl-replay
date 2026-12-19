"""P1.7 Export separate feature and forward-label tables"""

from __future__ import annotations

from pathlib import Path

import polars as pl


def tables(replay, *, horizon_ms=1000, tolerance_ms=500, output=None):
    """Separate observable features from forward labels. A late or missing mark is null."""
    if horizon_ms <= 0 or tolerance_ms < 0:
        raise ValueError("bad horizon")
    b = replay.top_of_book()
    ev = replay.events()
    if not len(b) or b["ts_ns"].n_unique() != len(b):
        raise ValueError("need unique block times")
    # Lookup the prior size for a terminal fill, including initial checkpoint orders.
    seed = replay.book_at(time_ns=ev["ts_ns"][0] - 1).select(
        "oid", pl.col("sz").alias("seed")
    )
    ev = ev.with_columns(pl.col("size_after").shift().over("oid").alias("prior")).join(
        seed, on="oid", how="left"
    )
    flow = ev.group_by("ts_ns").agg(
        pl.col("seq").max().alias("last_seq"),
        pl.col("height").max(),
        (
            pl.when(pl.col("side") == "ask").then(1).otherwise(-1)
            * pl.when(pl.col("kind") == "fill")
            .then(pl.col("size_before") - pl.col("size_after"))
            .when(pl.col("remove_reason") == "fill")
            .then(pl.coalesce("prior", "seed"))
            .otherwise(0)
        )
        .sum()
        .alias("signed_taker_size"),
    )
    bid, ask = pl.col("bid_px_0"), pl.col("ask_px_0")
    x, y = pl.col("bid_sz_0"), pl.col("ask_sz_0")
    f = (
        b.join(flow, on="ts_ns")
        .sort("block")
        .with_columns(
            pl.lit(replay._coin).alias("market"),
            pl.when(ask > bid).then((bid + ask) / 2).alias("mid"),
            pl.when(x + y > 0).then((x - y) / (x + y)).alias("imbalance"),
            pl.col("ts_ns").cast(pl.Int64),
        )
    )
    f = f.with_columns(((ask - bid) * 10000 / pl.col("mid")).alias("spread_bps"))
    labels = (
        f.select(
            "market",
            "block",
            "ts_ns",
            "mid",
            (pl.col("ts_ns") + 1_000_000 * horizon_ms).alias("target_ns"),
        )
        .join_asof(
            f.select(
                pl.col("ts_ns").alias("mark_ns"), pl.col("mid").alias("future_mid")
            ),
            left_on="target_ns",
            right_on="mark_ns",
            strategy="forward",
            tolerance=tolerance_ms * 1_000_000,
        )
        .with_columns(
            ((pl.col("future_mid") / pl.col("mid") - 1) * 10000).alias("return_bps")
        )
    )
    if output:
        path = Path(output)
        path.mkdir(parents=True, exist_ok=False)
        f.write_parquet(path / "features.parquet")
        labels.write_parquet(path / "labels.parquet")
    return f, labels
