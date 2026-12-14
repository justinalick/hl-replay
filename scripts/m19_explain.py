#!/usr/bin/env python3
"""M19: explain the blocks that are not one sorted run (DESIGN.md D3) with
the node's ordered actions (Hyperliquid's replica_cmds).

    python3 scripts/m19_explain.py --split BTC_00.jsonl BTC_01.jsonl \
        --asset 0 --out m19.json REPLICA.lz4 [REPLICA.lz4 ...]

`--split` files come from examples/split_blocks. The replica_cmds files
are read in height order through `zstd -dc --format=lz4` (lz4 input),
never unpacked to disk. Nothing from them is written out but counts, block
times and action positions: no address, signature, nonce or cloid.

Each event of a split block is matched by oid to the action behind it:
the order (or modify) whose response names the oid for adds and taker
fills, the cancel naming the oid, or the cancelByCloid whose cloid an
earlier response tied to the oid. Side effects (removals by fills, engine
cancels) and events with no match take the position of the event before
them. A class drop is explained when the events on either side of it come
from different bundles of the block, in bundle order: the sort of
DESIGN.md S2 then runs once per bundle. Every other drop is listed.
"""

import argparse
import json
import re
import subprocess
import sys
from datetime import datetime, timezone

ORDER_OID = re.compile(rb'"(?:resting|filled)":\{(?:"totalSz":"[^"]*","avgPx":"[^"]*",)?"oid":(\d+),"cloid":"(0x[0-9a-fA-F]+)"')
RANK = {"lead": 0, "maker": 1, "cancel": 2, "taker": 3}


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


def index_block(block, asset, cloids):
    """oid -> (bundle, action, what) for the block's actions on `asset`."""
    out = {}
    bundles = block["abci_block"]["signed_action_bundles"]
    resps = block["resps"]["Full"]
    for bi, ((h, b), (rh, rs)) in enumerate(zip(bundles, resps)):
        assert h == rh, "bundle hashes out of line"
        for ai, (sa, resp) in enumerate(zip(b["signed_actions"], rs)):
            a = sa["action"]
            t = a.get("type")
            sts = statuses(resp)
            if t == "order":
                for o, st in zip(a.get("orders", []), sts):
                    oid = status_oid(st)
                    if o.get("a") == asset and oid is not None:
                        out.setdefault(oid, (bi, ai, "order/" + str(o.get("t", {}).get("limit", {}).get("tif", "trigger"))))
            elif t == "cancel":
                for c in a.get("cancels", []):
                    if c.get("a") == asset:
                        out.setdefault(c.get("o"), (bi, ai, "cancel"))
            elif t == "cancelByCloid":
                for c in a.get("cancels", []):
                    oid = cloids.get(c.get("cloid"))
                    if c.get("asset") == asset and oid is not None:
                        out.setdefault(oid, (bi, ai, "cancelByCloid"))
            elif t in ("modify", "batchModify"):
                mods = a.get("modifies") if t == "batchModify" else [{"oid": a.get("oid"), "order": a.get("order")}]
                for k, m in enumerate(mods or []):
                    if (m.get("order") or {}).get("a") != asset:
                        continue
                    old = m.get("oid")
                    old = cloids.get(old) if isinstance(old, str) else old
                    if old is not None:
                        out.setdefault(old, (bi, ai, t + "/old"))
                    if k < len(sts):
                        new = status_oid(sts[k])
                        if new is not None:
                            out.setdefault(new, (bi, ai, t + "/new"))
    return out, len(bundles)


def explain(split, idx):
    """Position of each event, and each class drop with its verdict."""
    pos, prev, matched = [], None, 0
    for e in split["events"]:
        key = e["taker_oid"] if e["kind"] == "fill" else e["oid"]
        own = e["kind"] in ("add", "fill", "remove_cancel")
        p = idx.get(key) if own else None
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
    seen = [p for p in pos if p is not None]
    order_ok = all(b[0] >= a[0] for a, b in zip(seen, seen[1:]))
    return {"events": len(ev), "matched": matched, "drops": drops, "bundle_order_kept": order_ok}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--split", nargs="+", required=True)
    ap.add_argument("--asset", type=int, default=0)
    ap.add_argument("--out", required=True)
    ap.add_argument("replica", nargs="+")
    a = ap.parse_args()
    targets, hours = {}, {}
    for f in a.split:
        with open(f) as fh:
            for line in fh:
                d = json.loads(line)
                if "summary" in d:
                    hours[f] = d["summary"]
                else:
                    targets[d["ts_ns"]] = d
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
        "unexplained": {str(t): r for t, r in sorted(found.items())
                        if not (r["drops"] and all(d["verdict"] == "bundle boundary" for d in r["drops"]))},
    }
    with open(a.out, "w") as fh:
        json.dump(out, fh, indent=1, sort_keys=True)
    print(json.dumps({k: v for k, v in out.items() if k != "unexplained"}, indent=1))
    print("unexplained blocks:", len(out["unexplained"]), file=sys.stderr)


if __name__ == "__main__":
    main()
