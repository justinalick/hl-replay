"""Portable, script-free event dossiers bounded by market and session."""

import json
from collections import Counter
from fractions import Fraction
from html import escape

from . import l4, store
from .quality import book


def investigate(db, seq, end, radius, source, clock):
    if not 1 <= radius <= 1000:
        raise ValueError("radius must be 1..1000 events per side")
    if type(seq) is not int or not 1 <= seq <= end:
        raise ValueError("unknown event")
    hit = store.read(db, seq - 1, seq)
    if not hit:
        raise ValueError("unknown event")
    coin = hit[0]["coin"]
    before = db.execute(
        "SELECT seq,kind FROM events WHERE coin=? AND seq<? ORDER BY seq DESC LIMIT ?",
        (coin, seq, radius),
    )
    start = seq
    for i, kind in before:
        start = i
        if kind == "gap":
            break
    rows = store.read(db, start - 1, seq, coin)
    rows.extend(store.read(db, seq, end, coin, limit=radius))
    timeline = []
    prior = None
    flow = 0
    available = source != "node-live"
    for row in rows:
        k, d = row["kind"], row["data"]
        event = {"seq": row["seq"], "time_ms": row[clock], "kind": k}
        if k == "trade":
            event = {**d, **event}
            if not d.get("bootstrap"):
                available = True
                # A split print can exactly offset another trade. Round
                # only the final balance in this bounded report window.
                usd = Fraction(str(d["px"])) * Fraction(str(d["sz"]))
                flow += usd if d["side"] == "B" else -usd
        elif k == "book":
            b = book(d)
            event["block"] = d.get("block")
            if b:
                event.update(
                    {key: b[key] for key in ("mid", "spread_bps", "bid_usd", "ask_usd")}
                )
                if prior:
                    event["move_bps"] = 10000 * (b["mid"] / prior["mid"] - 1)
                    for key in ("bid_usd", "ask_usd"):
                        event[key + "_change"] = b[key] - prior[key]
            else:
                event["invalid"] = True
            prior = b
            if source in ("node", "oxford"):
                event["changes"] = dict(
                    Counter(
                        "remove_" + e["remove_reason"]
                        if e["remove_reason"]
                        else e["kind"]
                        for e in l4.unpack(db, row["seq"])
                    )
                )
            elif source == "node-live":
                available |= "executions" in d
                event["visible_orders"] = d.get("orders")
        else:
            event["data"] = d
        timeline.append(event)
        if k == "gap" and row["seq"] >= seq:
            break
    return {
        "coin": coin,
        "at_seq": seq,
        "signed_usd": float(flow) if available else None,
        "timeline": timeline,
    }


def report(result, path):
    title = escape(f"{result['coin']} · event {result['at_seq']}")
    flow = (
        "unavailable"
        if result["signed_usd"] is None
        else f"{result['signed_usd']:+,.2f} USD"
    )
    with open(path, "x", encoding="utf-8") as out:
        out.write(f"""<!doctype html><meta charset=utf-8><meta name="viewport" content="width=device-width">
<title>{title}</title><style>
body{{background:#0c1621;color:#dfebfa;font:15px system-ui;margin:4%}}
table{{border-collapse:collapse;width:100%;font:14px monospace}}
td,th{{text-align:left;padding:10px;border-bottom:1px solid #263d50;vertical-align:top}}
tr.hit{{background:#144e4c}}th,h1{{color:#64dbc4}}td:last-child{{overflow-wrap:anywhere}}
</style><h1>{title}</h1><p>{escape(result["source"])} · {escape(result["clock"])} time ·
Signed trade flow {flow} across this window, excluding bootstrap.
Depth covers visible levels within 10 bp of each mid. Changes do not establish cause.</p>
<table><tr><th>Seq</th><th>Time (ms)</th><th>Event</th><th>Observations</th></tr>""")
        for e in result["timeline"]:
            cls = "hit" if e["seq"] == result["at_seq"] else ""
            fields = " · ".join(
                f"{k} {v:.12g}" if isinstance(v, float) else f"{k} {json.dumps(v)}"
                for k, v in e.items()
                if k not in ("seq", "time_ms", "kind")
            )
            out.write(
                f'<tr class="{cls}"><td>{escape(str(e["seq"]))}</td><td>{escape(str(e["time_ms"]))}</td><td>{escape(e["kind"])}</td><td>{escape(fields)}</td></tr>'
            )
        out.write("</table>")
