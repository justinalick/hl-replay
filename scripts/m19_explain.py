#!/usr/bin/env python3
"""M19: explain the blocks that are not one sorted run (DESIGN.md D3) with
the node's ordered actions (Hyperliquid's replica_cmds).

    python3 scripts/m19_explain.py --split BTC_00.jsonl BTC_01.jsonl \
        --asset 0 --out m19.json [--labels] REPLICA.lz4 [REPLICA.lz4 ...]

`--split` files come from examples/split_blocks. The replica_cmds files
are read in height order through `zstd -dc --format=lz4` (lz4 input),
never unpacked to disk. Nothing from them is written out but counts, block
times and action positions: no address, signature, nonce or cloid.

Each event of a split block is matched by oid to the action behind it:
the order, modify or batchModify whose response names the oid, for adds
and taker fills; the cancel naming the oid, the cancelByCloid whose cloid
an earlier response tied to the oid, or the modify that replaced it, for
cancels. Placements and cancels of one oid are kept in separate maps.
Side effects (removals by fills, engine cancels) and events with no match
take the position of the event before them. Each matched action gets its
own category in DESIGN.md S2's sort (1 all post-only, 2 cancel, 3 sends a
GTC, IOC or trigger order; a modify by the orders it places), and lead
events get 0. A block is explained when those categories never go back
within it; every place where they do is listed. Events whose Oxford class
differs from their action's category are counted as misclassified.
"""

import argparse
import json
import re
import subprocess
import sys
from datetime import datetime, timezone

ORDER_OID = re.compile(rb'"(?:resting|filled)":\{(?:"totalSz":"[^"]*","avgPx":"[^"]*",)?"oid":(\d+),"cloid":"(0x[0-9a-fA-F]+)"')
RANK = {"lead": 0, "maker": 1, "cancel": 2, "taker": 3}
NAMES = {v: k for k, v in RANK.items()}


def ts_ns(s):
    """abci_block.time, e.g. 2025-12-01T00:04:38.090123456, to ns."""
    head, _, frac = s.partition(".")
    sec = int(datetime.strptime(head, "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc).timestamp())
    return sec * 10**9 + int((frac + "000000000")[:9])


def statuses(resp):
    r = resp.get("res", {})
    if r.get("status") != "ok" or not isinstance(r.get("response"), dict):
        return []
    data = r["response"].get("data")
    return data.get("statuses", []) if isinstance(data, dict) else []


def status_oid(st):
    if isinstance(st, dict):
        for k in ("resting", "filled"):
            if k in st:
                return st[k].get("oid")
    return None


def tif(o):
    return (o or {}).get("t", {}).get("limit", {}).get("tif", "trigger")


def category(a):
    """Rank of an action in DESIGN.md S2's sort: 1 for an action that sends
    no GTC or IOC order (post-only orders), 2 for cancels, 3 for an action
    that sends at least one GTC or IOC order (or a trigger order). A
    modify is sorted by the orders it places. Other actions: None."""
    t = a.get("type")
    if t in ("cancel", "cancelByCloid"):
        return 2
    if t == "order":
        orders = a.get("orders", [])
    elif t == "modify":
        orders = [a.get("order")]
    elif t == "batchModify":
        orders = [m.get("order") for m in a.get("modifies", [])]
    else:
        return None
    return 1 if orders and all(tif(o) == "Alo" for o in orders) else 3


def index_block(block, asset, cloids):
    """Two maps for the block's actions on `asset`, oid -> (bundle, action,
    what, S2 category): the action that placed each oid, and the action
    that canceled it. One oid can be placed and canceled in one block."""
    out = {"place": {}, "cancel": {}}
    bundles = block["abci_block"]["signed_action_bundles"]
    resps = block["resps"]["Full"]
    for bi, ((h, b), (rh, rs)) in enumerate(zip(bundles, resps)):
        assert h == rh, "bundle hashes out of line"
        for ai, (sa, resp) in enumerate(zip(b["signed_actions"], rs)):
            a = sa["action"]
            t = a.get("type")
            cat = category(a)
            sts = statuses(resp)
            if t == "order":
                for o, st in zip(a.get("orders", []), sts):
                    oid = status_oid(st)
                    if o.get("a") == asset and oid is not None:
                        out["place"].setdefault(oid, (bi, ai, "order/" + str(tif(o)), cat))
            elif t == "cancel":
                for c in a.get("cancels", []):
                    if c.get("a") == asset:
                        out["cancel"].setdefault(c.get("o"), (bi, ai, "cancel", cat))
            elif t == "cancelByCloid":
                for c in a.get("cancels", []):
                    oid = cloids.get(c.get("cloid"))
                    if c.get("asset") == asset and oid is not None:
                        out["cancel"].setdefault(oid, (bi, ai, "cancelByCloid", cat))
            elif t in ("modify", "batchModify"):
                mods = a.get("modifies") if t == "batchModify" else [{"oid": a.get("oid"), "order": a.get("order")}]
                for k, m in enumerate(mods or []):
                    if (m.get("order") or {}).get("a") != asset:
                        continue
                    old = m.get("oid")
                    old = cloids.get(old) if isinstance(old, str) else old
                    if old is not None:
                        out["cancel"].setdefault(old, (bi, ai, t + "/old", cat))
                    if k < len(sts):
                        new = status_oid(sts[k])
                        if new is not None:
                            out["place"].setdefault(new, (bi, ai, t + "/new", cat))
    return out, len(bundles)


def explain(split, idx):
    """Position of each event, and each class drop with its verdict."""
    pos, prev, matched = [], None, 0
    for e in split["events"]:
        if e["kind"] == "fill":
            p = idx["place"].get(e["taker_oid"])
        elif e["kind"] == "add":
            p = idx["place"].get(e["oid"])
        elif e["kind"] == "remove_cancel":
            p = idx["cancel"].get(e["oid"])
        else:
            p = None
        if p is not None:
            matched += 1
            prev = p
        pos.append(prev)
    drops = []
    ev = split["events"]
    for i in range(1, len(ev)):
        if RANK[ev[i]["class"]] < RANK[ev[i - 1]["class"]]:
            a, b = pos[i - 1], pos[i]
            if a is None or b is None:
                verdict = "unmatched"
            elif b[0] > a[0]:
                verdict = "bundle boundary"
            elif b[0] == a[0]:
                verdict = "same bundle"
            else:
                verdict = "bundles out of order"
            drops.append({"at": i, "verdict": verdict, "before": a, "after": b,
                          "classes": [ev[i - 1]["class"], ev[i]["class"]]})
    # The sort with each action's own category (the join infers classes
    # from the order book, and can miss what an action was).
    cats = []
    for e, p in zip(ev, pos):
        cats.append(0 if e["class"] == "lead" else (p[3] if p else None))
    known = [c for c in cats if c is not None]
    one_run_by_action = all(b >= a for a, b in zip(known, known[1:]))
    # Where the action categories themselves go back, and what is there.
    breaks = []
    last = None
    for i, (c, p) in enumerate(zip(cats, pos)):
        if c is None:
            continue
        if last is not None and c < last[0]:
            breaks.append({"at": i, "categories": [last[0], c], "before": last[1], "after": p})
        last = (c, p)
    misclassified = sum(1 for e, c in zip(ev, cats) if c is not None and RANK[e["class"]] != c)
    seen = [p for p in pos if p is not None]
    order_ok = all(b[0] >= a[0] for a, b in zip(seen, seen[1:]))
    return {"events": len(ev), "matched": matched, "drops": drops, "bundle_order_kept": order_ok,
            "one_run_by_action": one_run_by_action, "misclassified_events": misclassified,
            "category_breaks": breaks, "classes": [None if c is None else NAMES[c] for c in cats]}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--split", nargs="+", required=True)
    ap.add_argument("--asset", type=int, default=0)
    ap.add_argument("--out", required=True)
    ap.add_argument("--labels", action="store_true",
                    help="also write <split file>.labels.jsonl: each block's event classes by node action "
                         "(examples/relabeled_study, issue 30)")
    ap.add_argument("replica", nargs="+")
    a = ap.parse_args()
    targets, hours, source = {}, {}, {}
    for f in a.split:
        with open(f) as fh:
            for line in fh:
                d = json.loads(line)
                if "summary" in d:
                    hours[f] = d["summary"]
                else:
                    targets[d["ts_ns"]] = d
                    source[d["ts_ns"]] = f
    last = max(targets)
    # Oxford times are in ns; match the replica's block time exactly, or to
    # the millisecond when it carries fewer digits.
    by_ms = {}
    for t in targets:
        by_ms.setdefault(t // 10**6, []).append(t)
    cloids, found, bundles_seen = {}, {}, {}
    blocks = 0
    for path in a.replica:
        p = subprocess.Popen(["zstd", "-dc", "--format=lz4", path], stdout=subprocess.PIPE, bufsize=1 << 24)
        for line in p.stdout:
            blocks += 1
            # Cloid -> oid from every response before the last target.
            for oid, cl in ORDER_OID.findall(line):
                cloids[cl.decode()] = int(oid)
            m = re.search(rb'"time":"([^"]+)"', line[:400])
            t = ts_ns(m.group(1).decode()) if m else None
            if t is not None and t not in targets and len(by_ms.get(t // 10**6, [])) == 1:
                t = by_ms[t // 10**6][0]
            if t in targets:
                idx, nb = index_block(json.loads(line), a.asset, cloids)
                found[t] = explain(targets[t], idx)
                found[t]["bundles"] = nb
            if t is not None and t > last:
                break
        p.kill()
        if t is not None and t > last:
            break
    verdicts = {}
    for r in found.values():
        for d in r["drops"]:
            verdicts[d["verdict"]] = verdicts.get(d["verdict"], 0) + 1
    explained = sum(1 for r in found.values() if r["drops"] and all(d["verdict"] == "bundle boundary" for d in r["drops"]))
    out = {
        "split_files": hours,
        "split_blocks": len(targets),
        "found_in_replica": len(found),
        "not_found": sorted(set(targets) - set(found)),
        "replica_blocks_read": blocks,
        "blocks_fully_explained": explained,
        "drops_by_verdict": verdicts,
        "bundle_order_kept": sum(1 for r in found.values() if r["bundle_order_kept"]),
        "one_run_by_action": sum(1 for r in found.values() if r["one_run_by_action"]),
        "misclassified_events": sum(r["misclassified_events"] for r in found.values()),
        "matched_events": sum(r["matched"] for r in found.values()),
        "events": sum(r["events"] for r in found.values()),
        "category_breaks_at_bundle_boundary": sum(
            1 for r in found.values() for b in r["category_breaks"] if b["after"][0] > b["before"][0]),
        "category_breaks_in_one_bundle": sum(
            1 for r in found.values() for b in r["category_breaks"] if b["after"][0] == b["before"][0]),
        "unexplained": {str(t): {k: v for k, v in r.items() if k != "classes"}
                        for t, r in sorted(found.items()) if not r["one_run_by_action"]},
    }
    with open(a.out, "w") as fh:
        json.dump(out, fh, indent=1, sort_keys=True, allow_nan=False)
    if a.labels:
        for f in a.split:
            with open(f + ".labels.jsonl", "w") as fh:
                for t in sorted(found):
                    if source[t] == f:
                        fh.write(json.dumps({"ts_ns": t, "classes": found[t]["classes"]}) + "\n")
    print(json.dumps({k: v for k, v in out.items() if k != "unexplained"}, indent=1))
    print("unexplained blocks:", len(out["unexplained"]), file=sys.stderr)


if __name__ == "__main__":
    main()
