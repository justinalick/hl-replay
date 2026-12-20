"""Use nanoseconds internally, including when scheduling against millisecond tapes."""

MS = 1_000_000


def stamp(row, clock):
    value = row[clock]
    if value is None:
        return None
    if clock == "exchange_ms" and row["data"].get("ns") is not None:
        return int(row["data"]["ns"])
    return value * MS
