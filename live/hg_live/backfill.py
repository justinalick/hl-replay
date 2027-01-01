"""Read-only overlapping history recovery. Never infer a complete account
cut from fill history alone. The caller supplies a throttled info client."""

import json

from .feed import normalize
from .journal import encode
from .strategy import integer


def recover_fills(book, instrument, query, anchor, until, *, page_size=2000):
    """Anchor is an already durable raw fill in the dedicated account.
    Refuse missing overlap or a single millisecond that saturates a page."""
    j = book.j
    with j.tx() as db:
        j.fence(db, "recovering history")
        epoch = db.execute("SELECT epoch FROM control").fetchone()[0]
    if instrument.symbol != j.market or not 1 <= integer(page_size) <= 2000:
        raise ValueError("incorrect market or page size")
    cursor = integer(anchor["time"])
    integer(until, cursor)
    overlap = {encode(anchor)}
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
        rows = query(request.copy())
        with j.tx() as db:
            if not db.execute(
                "SELECT 1 FROM control WHERE stopped=1 AND epoch=?", (epoch,)
            ).fetchone():
                raise PermissionError("backfill superseded")
            seq = j.write(db, "backfill", dict(request=request, rows=rows))
            body = db.execute("SELECT body FROM events WHERE seq=?", (seq,)).fetchone()[0]
        # The client may reuse its dictionaries while we ingest the page.
        # Project the same values we retained, including the overlap check.
        if type(rows) is not list:
            raise ValueError("malformed history")
        rows = json.loads(body)["rows"]
        if len(rows) > page_size:
            raise ValueError("malformed history")
        rows.sort(key=lambda x: integer(x["time"]))
        if any(not cursor <= row["time"] <= until for row in rows):
            raise ValueError("out-of-window evidence")
        # Freeze the raw boundary before the next query. A short page alone
        # cannot prove completeness if previously seen fills have disappeared.
        if not overlap.issubset(encode(row) for row in rows if row["time"] == cursor):
            raise ValueError(
                "lost recovery overlap" if seen_anchor else "lost recovery anchor"
            )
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
            if not book.ingest(event, recovery_epoch=epoch):
                raise ValueError("conflicting history")
            count += 1
        if len(rows) < page_size:
            return count
        overlap = {encode(row) for row in rows if row["time"] == last}
        cursor = last
    raise ValueError("history unavailable")
