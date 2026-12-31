"""Read-only overlapping history recovery. Never infer a complete account
cut from fill history alone. The caller supplies a throttled info client."""

from .feed import normalize
from .strategy import integer


def recover_fills(book, instrument, query, anchor, until, *, page_size=2000):
    """Anchor is an already durable raw fill in the dedicated account.
    Refuse missing overlap or a single millisecond that saturates a page."""
    j = book.j
    j.stop("recovering history")
    if instrument.symbol != j.market or not 1 <= integer(page_size) <= 2000:
        raise ValueError("incorrect market or page size")
    cursor = integer(anchor["time"])
    integer(until, cursor)
    seen_anchor = False
    count = 0
    while cursor <= until:
        request = dict(
            type="userFillsByTime",
            user=j.account,
            startTime=cursor,
            endTime=until,
            aggregateByTime=False,
        )
        rows = query(request)
        j.append("backfill", dict(request=request, rows=rows))
        if type(rows) is not list or len(rows) > page_size:
            raise ValueError("malformed history")
        rows = sorted(rows, key=lambda x: integer(x["time"]))
        if any(not cursor <= row["time"] <= until for row in rows):
            raise ValueError("out-of-window evidence")
        if not seen_anchor:
            if anchor not in rows:
                raise ValueError("lost recovery anchor")
            seen_anchor = True
        last = rows[-1]["time"] if rows else cursor
        if len(rows) == page_size and last == cursor:
            raise ValueError("ambiguous page boundary")
        # Refetch the entire final timestamp, since a page can split ties.
        complete = (
            rows if len(rows) < page_size else [x for x in rows if x["time"] < last]
        )
        msg = dict(channel="userFills", data=dict(user=j.account, fills=complete))
        for event in normalize(msg, j.account, instrument):
            if not book.ingest(event):
                raise ValueError("conflicting history")
            count += 1
        if len(rows) < page_size:
            return count
        cursor = last
    raise ValueError("history unavailable")
