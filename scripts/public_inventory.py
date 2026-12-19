"""Offline report inputs, derived from the published Oxford sums. Run from checkout root."""

import csv
import gzip
import json
from pathlib import Path


def require(ok, msg):
    if not ok:
        raise ValueError(msg)


base = Path("study/fidelity/fidelity_sums.json.gz")
with gzip.open(base) as published:
    hours = json.load(published)["hours"]
with open("docs/m9-hours.tsv") as f:
    index = {
        (r["coin"], r["date"], int(r["hour"])): r
        for r in csv.DictReader(f, delimiter="\t")
    }
require(len(hours) == 120, "wrong number of labels")
files = {}
rows = []
manifest = []
for label, cell in sorted(hours.items()):
    coin, date, h = label.split("_")
    n = int(h)
    ref = index[coin, date, n]
    require(ref["status"] == "ok" and cell[coin + "|sampled"] == 20000, label)

    def total(k, tif=None, cell=cell):
        return sum(
            v
            for name, v in cell.items()
            if name.endswith("|" + k)
            and (tif is None or name.split("|")[2] == str(tif))
        )

    row = {
        "label": label,
        "coin": coin,
        "date": date,
        "hour": n,
        "orders": int(total("n")),
        "traded": int(total("n_act")),
        "both": int(total("n_both")),
        "actual": total("act_usd"),
        "predicted": total("pred_usd"),
        "exact": total("exact_usd"),
    }
    for tif, t in enumerate(["alo", "gtc"]):
        for k in ["act_usd", "pred_usd"]:
            row[t + "_" + k] = total(k, tif)
    rows.append(row)
    stem = coin.lower() + "_" + date + "_" + h
    for typ, rel, suffix in [
        ("book_diffs", f"book_diffs/{date}/ex{n}.gz", "book_diffs.jsonl.gz"),
        (
            "order_statuses",
            f"orders/{date}/{coin.lower()}_{h}.data.gz",
            "order_statuses.bin.gz",
        ),
        ("trades", f"trades/{date}/{n}.gz", "trades.jsonl.gz"),
    ]:
        files[rel] = 1
        manifest.append(
            {
                "label": label,
                "member": rel,
                "extract": stem + "_" + suffix,
                "sha256_of_extract": ref[typ + "_sha256"],
            }
        )
require(len(files) == 200 and len(manifest) == 360, "wrong file count")
for name, items in [("hourly.csv", rows), ("inputs.csv", manifest)]:
    with open(Path("python/hl_replay/public_data") / name, "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=items[0], lineterminator="\n")
        w.writeheader()
        w.writerows(items)
