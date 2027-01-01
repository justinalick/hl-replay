#!/usr/bin/env python3
"""Fill, cancel and bad-fill models on public July 2026 data (docs/order-outcomes-plan.md).

    scripts/order_outcomes.py rows <work dir> <predict_rows binary> dev|test [--hours YYYYMMDD_HH,...]
    scripts/order_outcomes.py score <work dir> <scores.json> [--coins A,B] [--jobs N]
    scripts/order_outcomes.py markouts <work dir>
    scripts/order_outcomes.py export <work dir> <results.json> <models.json> <vectors.json>
    scripts/order_outcomes.py report <scores.json[.gz]> [--out results.json] > results.md

Data: Zhai (2026), "Hyperliquid Perpetual Futures Level-4 Limit Order Book
Dataset", doi:10.5281/zenodo.24563234, CC BY 4.0. Hours are cut out and
stripped of trader addresses by `scripts/fidelity_july.py`, then reduced to
one row per order or fill. The hours' extracts stay in <work dir>/tmp, so a
second run downloads nothing. `score` predicts each test day from models fitted
on the days before it and keeps sums per coin and day, which `report` reads.
`export` refits the models that ship on all days, for `src/predict`, with a
few of their predictions to test the Rust code against. `markouts` prints what
fills went on to make, by predicted chance; it was added after the results.
"""

import argparse
import concurrent.futures as cf
import gzip
import hashlib
import json
import os
import subprocess
import sys
import time
from pathlib import Path

os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
import numpy as np  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import fidelity_july as fj  # noqa: E402

DEV_DAYS = ["20260718", "20260719", "20260720", "20260721"]
CLIP = 5.0
MAX_TRAIN = 400_000  # placed orders per fit, thinned at random
SEED = 20260718
BOOT = 9999
HORIZONS = (1, 10, 60)  # seconds
# Ridge and the lookup table's columns and cuts, chosen on DEV_DAYS.
MODELS = {
    "bad_fill": {"rows": "hits", "classes": 2, "ridge": {1: 0.1, 10: 0.3, 60: 0.3},
                 "table": ("better", "ahead", "behind"), "cuts": (2, 3, 5)},
    "first": {"rows": "placed", "classes": 3, "ridge": {1: 1e-4, 10: 1e-4, 60: 1e-4},
              "table": ("better", "ahead", "size"), "cuts": (8, 4, 3)},
}
ONE_IN = {c: 20 if c in fj.PERPS else 5 for c in fj.COINS}


def draw_dev_hours(census):
    """Four hours a day from the days before the test days, by lowest SHA-256.

    2026-07-18 counts from 08:00 UTC, when the data begins to name the places
    orders paid for.
    """
    bad = {x.split("/")[0] for k in ("missing", "truncated") for x in census[k]}
    out = []
    for day in DEV_DAYS:
        ok = [h for h in range(8 if day == "20260718" else 0, 24) if f"{day}_{h:02d}" not in bad]
        ok.sort(key=lambda h: hashlib.sha256(f"order-outcomes-dev:{day}:{h:02d}".encode()).hexdigest())
        out += [f"{day}_{h:02d}" for h in sorted(ok[:4])]
    return out


def hours_of(part, work):
    census = work / "census.json"
    if not census.exists():
        census.write_bytes(fj.get("census.json"))
    census = json.loads(census.read_text())
    return draw_dev_hours(census) if part == "dev" else fj.draw_hours(census)


def fetch(hour, work):
    """Folders of the hour's coins, downloaded once. Raises ValueError for a broken hour."""
    folders = {c: work / "tmp" / hour / c for c in fj.COINS}
    done = work / "tmp" / hour / "done"
    if not done.exists():
        fj.prepare(hour, fj.COINS, work)
        done.touch()
    return folders


def rows(a):
    work = Path(a.work).resolve()
    (work / "rows").mkdir(parents=True, exist_ok=True)
    failed_file = work / f"failed_{a.part}.json"
    failed = json.loads(failed_file.read_text()) if failed_file.exists() else {}
    for hour in a.hours.split(",") if a.hours else hours_of(a.part, work):
        t = time.time()
        have = [c for c in fj.COINS if (work / "rows" / f"{c}_{hour}.json").exists() or f"{c}_{hour}" in failed]
        if len(have) == len(fj.COINS):
            continue
        try:
            folders = fetch(hour, work)
        except ValueError as e:  # the hour's own data, not the network
            failed.update({f"{c}_{hour}": f"hour: {e}" for c in fj.COINS})
            failed_file.write_text(json.dumps(failed, indent=1, sort_keys=True))
            print(f"{hour}: FAILED {e}", flush=True)
            continue
        if a.binary == "-":  # download only
            print(f"{hour}: data {time.time() - t:.0f} s", flush=True)
            continue

        def one(coin, folders=folders, hour=hour):
            r = subprocess.run([a.binary, str(folders[coin]), coin, str(work / "rows" / f"{coin}_{hour}"),
                                str(ONE_IN[coin]), "--time-gap-s", "3600"], capture_output=True, text=True)
            return r.stderr.strip()[-600:] or f"exit {r.returncode}" if r.returncode else None

        with cf.ThreadPoolExecutor(a.jobs) as ex:
            errs = dict(zip(fj.COINS, ex.map(one, fj.COINS)))
        bad = {f"{c}_{hour}": e for c, e in errs.items() if e}
        failed.update(bad)
        failed_file.write_text(json.dumps(failed, indent=1, sort_keys=True))
        print(f"{hour}: {time.time() - t:.0f} s" + (f", FAILED {bad}" if bad else ""), flush=True)


# --- models -----------------------------------------------------------------

FLAGS = ("front", "at_best", "gtc")
# Amounts that are often exactly zero, so zero gets its own column. "ahead"
# and "better" already have one: "front" and "at_best".
ZERO = ("behind", "own_traded_1s", "own_traded_10s", "other_traded_1s", "other_traded_10s")
MIXED = ("behind", "ahead", "size", "imbalance_1", "imbalance_5", "spread", "own_traded_1s",
         "own_traded_10s", "toward_1s", "volatility_10s", "other_traded_1s")
PAIRS = (("spread", "behind"), ("behind", "own_traded_10s"), ("ahead", "own_traded_10s"),
         ("better", "volatility_10s"))


def design(x, names, knots=None):
    """Columns of the logistic models: hinges at training quantiles and a few products."""
    fresh, knots = knots is None, {} if knots is None else knots
    col = {n: x[:, i] for i, n in enumerate(names)}
    out = []
    for n in names:
        v = col[n]
        if n in FLAGS:
            out.append(v)
            continue
        zero = v <= 0
        if n in ZERO:
            out.append(zero.astype(np.float32))
        if fresh:
            some = v[~zero] if n in ZERO or n in ("ahead", "better") else v
            knots[n] = np.unique(np.quantile(some, [0.1, 0.3, 0.5, 0.7, 0.9])) if len(some) >= 100 else []
        out.append(v)
        out += [np.maximum(v - np.float32(k), 0) for k in knots[n]]
    alone = (col["behind"] <= 0).astype(np.float32)
    best, front = col["at_best"], col["front"]
    for flag in (best, front, alone):
        out += [flag * col[n] for n in MIXED]
    out += [best * alone, front * alone, best * front, best * front * alone]
    out += [col[a] * col[b] for a, b in PAIRS]
    return np.column_stack(out).astype(np.float32), knots


def standard(z, mean, sd):
    s = np.clip((z - mean) / sd, -CLIP, CLIP)
    return np.column_stack([np.ones(len(s), np.float32), s]).astype(np.float32)


def softmax(z, beta):
    e = np.column_stack([np.zeros(len(z), np.float32), z @ beta.T.astype(np.float32)]).astype(float)
    e -= e.max(1, keepdims=True)
    p = np.exp(e)
    return p / p.sum(1, keepdims=True)


def fit(z, y, w, classes, ridge):
    """Weighted multinomial logistic regression by damped Newton steps.

    The penalty is `ridge` times the total weight times half the squared
    slopes, on standardized columns.
    """
    w = w / w.mean()
    mean = np.average(z, axis=0, weights=w).astype(np.float32)
    sd = np.sqrt(np.average((z - mean) ** 2, axis=0, weights=w)).astype(np.float32)
    sd[sd < 1e-6] = np.inf  # a constant column gets no say
    x = standard(z, mean, sd)
    k, p, lam = classes - 1, x.shape[1], ridge * len(y)
    share = np.array([w[y == c].sum() for c in range(classes)]) + 0.5
    beta = np.zeros((k, p))
    beta[:, 0] = np.log(share[1:] / share[0])
    hot = np.column_stack([y == c for c in range(1, classes)]).astype(float)
    pen = np.full(p, lam)
    pen[0] = 0

    def loss(b, prob):
        return -(w * np.log(np.maximum(prob[np.arange(len(y)), y], 1e-300))).sum() + (pen * b * b).sum() / 2

    prob = softmax(x, beta)
    now = loss(beta, prob)
    for _ in range(60):
        q = prob[:, 1:]
        grad = ((q - hot) * w[:, None]).astype(np.float32).T @ x + pen * beta
        h = np.zeros((k * p, k * p))
        for a in range(k):
            for b in range(a, k):
                s = (w * q[:, a] * ((a == b) - q[:, b])).astype(np.float32)
                block = x.T @ (x * s[:, None])
                h[a * p:(a + 1) * p, b * p:(b + 1) * p] = block
                h[b * p:(b + 1) * p, a * p:(a + 1) * p] = block.T
        h[np.diag_indices(k * p)] += np.tile(pen, k) + 1e-3
        step = np.linalg.solve(h, grad.ravel()).reshape(k, p)
        rate = 1.0
        while rate > 1e-4:
            p2 = softmax(x, beta - rate * step)
            new = loss(beta - rate * step, p2)
            if new <= now:
                break
            rate /= 2
        else:
            break
        beta, prob, gain, now = beta - rate * step, p2, now - new, new
        if gain < 1e-6 * now:
            break
    return mean, sd, beta


def cells(train, test, cuts):
    """Cell of each row in the lookup table: zero apart, the rest by training quantiles."""
    a = b = 0
    for v, u, n in zip(train, test, cuts):
        q = np.unique(np.quantile(v[v > 0], np.linspace(0, 1, n + 1)[1:-1])) if (v > 0).any() else np.array([])
        a = a * (n + 1) + np.where(v > 0, 1 + np.searchsorted(q, v, "right"), 0)
        b = b * (n + 1) + np.where(u > 0, 1 + np.searchsorted(q, u, "right"), 0)
    return a, b


def table(train, y, w, test, cuts, classes):
    """The baseline: training rates by the order's place, shrunk to the overall rate by 50 orders."""
    a, b = cells(train, test, cuts)
    n = int(max(a.max(), b.max())) + 1
    w = w / w.mean()
    count = np.column_stack([np.bincount(a, w * (y == c), n) for c in range(classes)])
    base = count.sum(0) / count.sum()
    return ((count + 50 * base) / (count.sum(1, keepdims=True) + 50))[b], base


# --- scoring ----------------------------------------------------------------

def load(work, coin, days, kind):
    """The rows of a coin on some days, or None, and their column numbers."""
    parts, ix = [], {}
    for meta in sorted((work / "rows").glob(f"{coin}_*.json")):
        if meta.stem.split("_")[1] in days:
            cols = json.loads(meta.read_text())[f"{kind}_columns"]
            ix = {c: i for i, c in enumerate(cols)}
            parts.append(np.fromfile(meta.with_suffix(f".{kind}.f32"), "<f4").reshape(-1, len(cols)))
    parts = [p for p in parts if len(p)]
    return (np.concatenate(parts), ix) if parts else (None, ix)


def inputs(rows, ix, model):
    """The models' raw columns, and their names."""
    names = [c for c in ix if ix[c] >= ix["ahead"]]
    x = rows[:, [ix[c] for c in names]]
    if model == "bad_fill":
        return np.column_stack([x, np.log1p(rows[:, ix["age"]])]), [*names, "age"]
    return np.column_stack([x, rows[:, ix["gtc"]]]), [*names, "gtc"]


def label(rows, ix, model, h):
    """bad_fill: 1 if the fill lost money at the later mid. first: 0 neither, 1 filled, 2 removed."""
    if model == "bad_fill":
        return (rows[:, ix[f"markout_{h}s"]] < 0).astype(int)
    return np.where(rows[:, ix["wait"]] <= h, np.where(rows[:, ix["first"]] == 1, 1, 2), 0)


def tally(p, y, w):
    """Sums of one set of probabilities on one day: log loss, squared error, and per class counts and bins."""
    q = np.clip(p, 1e-6, 1)
    out = {"log_loss": float(-(w * np.log(q[np.arange(len(y)), y])).sum()),
           "brier": float((w[:, None] * (p - (y[:, None] == np.arange(p.shape[1]))) ** 2).sum())}
    one = np.clip(p[:, 1], 1e-6, 1 - 1e-6)
    out["log_loss_1"] = float(-(w * np.where(y == 1, np.log(one), np.log(1 - one))).sum())
    out["expected"] = [float((w * p[:, k]).sum()) for k in range(p.shape[1])]
    edges = BINS[1:-1]
    out["bins"] = []
    for k in range(1, p.shape[1]):
        b = np.searchsorted(edges, p[:, k], "right")
        out["bins"].append([np.bincount(b, v, len(edges) + 1).tolist()
                            for v in (w, w * p[:, k], w * (y == k))])
    return out


BINS = [0, 0.001, 0.003, 0.01, 0.03, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1]


def train_rows(work, coin, days, model, rng):
    rows, ix = load(work, coin, days, MODELS[model]["rows"])
    if rows is not None and model == "first" and len(rows) > MAX_TRAIN:
        rows = rows[np.sort(rng.choice(len(rows), MAX_TRAIN, replace=False))]
    return rows, ix


def score_one(job):
    """Fit one coin's models on the days before `day` and score that day."""
    work, coin, model, day = job
    m = MODELS[model]
    rng = np.random.default_rng(SEED)
    train, ix = train_rows(work, coin, [d for d in DEV_DAYS + fj.DAYS if d < day], model, rng)
    test, _ = load(work, coin, [day], m["rows"])
    if train is None or test is None:
        return []
    weigh = (lambda r: r[:, ix["weight"]].astype(float)) if model == "first" else (lambda r: np.ones(len(r)))
    w, wt = weigh(train), weigh(test)
    x, names = inputs(train, ix, model)
    z, knots = design(x, names)
    zt, _ = design(inputs(test, ix, model)[0], names, knots)
    out = []
    for h in HORIZONS:
        y, yt = label(train, ix, model, h), label(test, ix, model, h)
        base, flat = table([train[:, ix[c]] for c in m["table"]], y, w,
                           [test[:, ix[c]] for c in m["table"]], m["cuts"], m["classes"])
        mean, sd, beta = fit(z, y, w, m["classes"], m["ridge"][h])
        out.append({
            "coin": coin, "day": day, "model": model, "horizon": h,
            "train_rows": len(y), "test_rows": len(yt), "weight": float(wt.sum()),
            "observed": [float(wt[yt == k].sum()) for k in range(m["classes"])],
            "constant": tally(np.tile(flat, (len(yt), 1)), yt, wt),
            "table": tally(base, yt, wt),
            "full": tally(softmax(standard(zt, mean, sd), beta), yt, wt),
        })
    print(f"{coin} {day} {model}", file=sys.stderr, flush=True)
    return out


def score(a):
    work = Path(a.work).resolve()
    coins = a.coins.split(",") if a.coins else fj.COINS
    days = a.days.split(",") if a.days else fj.DAYS
    jobs = [(work, c, m, d) for m in MODELS for c in coins for d in reversed(days)]
    with cf.ProcessPoolExecutor(a.jobs) as ex:
        res = [r for rs in ex.map(score_one, jobs) for r in rs]
    left_out = {}
    for meta in sorted((work / "rows").glob("*.json")):
        d = json.loads(meta.read_text())
        s = left_out.setdefault(d["coin"], {})
        for k in ("adds", "gone_in_block", "block_fills", "filled_in_block", "no_quote"):
            s[k] = s.get(k, 0) + d[k]
    failed = {p: json.loads(f.read_text()) for p in ("dev", "test")
              if (f := work / f"failed_{p}.json").exists()}
    Path(a.scores).write_text(json.dumps({"scores": res, "left_out": left_out, "failed": failed}, indent=1))


def markouts(a):
    """Mean markout of fills by predicted chance of a bad one, BTC, ETH and SOL. Not in the plan."""
    work, m = Path(a.work).resolve(), MODELS["bad_fill"]
    print("| Horizon | Predicted chance | Fills | Share of USD | Mean, bps | Mean by USD, bps | Days with a loss |")
    print("|---|---|---:|---:|---:|---:|---:|")
    for h in (1, 10):
        got = []
        for coin in fj.PERPS:
            for i, day in enumerate(fj.DAYS):
                train, ix = load(work, coin, [d for d in DEV_DAYS + fj.DAYS if d < day], "hits")
                test, _ = load(work, coin, [day], "hits")
                x, names = inputs(train, ix, "bad_fill")
                z, knots = design(x, names)
                mean, sd, beta = fit(z, label(train, ix, "bad_fill", h), np.ones(len(z)), 2, m["ridge"][h])
                zt, _ = design(inputs(test, ix, "bad_fill")[0], names, knots)
                got.append(np.column_stack([softmax(standard(zt, mean, sd), beta)[:, 1], test[:, ix[f"markout_{h}s"]],
                                            test[:, ix["usd"]], np.full(len(test), i)]))
        p, mark, usd, day = np.concatenate(got).T
        for lo in (0, 0.2, 0.4, 0.6, 0.8):
            s = (p >= lo) & ((p < lo + 0.2) | (lo == 0.8))
            losing = sum(mark[s & (day == d)].mean() < 0 for d in range(len(fj.DAYS)))
            print(f"| {h} s | {100 * lo:.0f}% to {100 * lo + 20:.0f}% | {s.sum():,} | {100 * usd[s].sum() / usd.sum():.0f}% | "
                  f"{mark[s].mean():+.2f} | {np.average(mark[s], weights=usd[s]):+.2f} | {losing} of 10 |")


ABOUT = ("Fitted by scripts/order_outcomes.py on 2026-07-18 to 07-31 of D. Zhai, Hyperliquid Perpetual "
         "Futures Level-4 Limit Order Book Dataset (2026), doi:10.5281/zenodo.24563234, CC BY 4.0. "
         "See docs/order-outcomes.md.")


def export(a):
    """Refit what ships on every day and write it for `src/predict/model.rs`."""
    work = Path(a.work).resolve()
    ships = {}
    for t in json.loads(Path(a.results).read_text())["tests"]:
        for c, r in t["coins"].items():
            if r["ships"]:
                ships.setdefault((t["model"], c), []).append(t["horizon_s"])
    short = lambda v: [float(f"{x:.6g}") for x in v]  # noqa: E731
    models, vectors = {"about": ABOUT, **{m: {} for m in MODELS}}, []
    for (model, coin), horizons in sorted(ships.items()):
        m = MODELS[model]
        rows, ix = train_rows(work, coin, DEV_DAYS + fj.DAYS, model, np.random.default_rng(SEED))
        w = rows[:, ix["weight"]].astype(float) if model == "first" else np.ones(len(rows))
        x, names = inputs(rows, ix, model)
        z, knots = design(x, names)
        beta = {}
        for h in horizons:
            mean, sd, b = fit(z, label(rows, ix, model, h), w, m["classes"], m["ridge"][h])
            beta[str(h)] = [short(r) for r in b]
        kept = {"knots": {k: short(v) for k, v in knots.items() if len(v)}, "mean": short(mean),
                "scale": short(1 / sd), "beta": beta}
        models[model][coin] = kept
        # Predict from the rounded numbers, as Rust does.
        some = x[:: max(len(x) // 5, 1)][:5]
        zs, _ = design(some, names, {n: kept["knots"].get(n, []) for n in names})
        s = np.clip((zs - np.float32(kept["mean"])) * np.float32(kept["scale"]), -CLIP, CLIP)
        for h in horizons:
            e = np.column_stack([np.zeros(len(s))] + [b[0] + s @ np.array(b[1:]) for b in beta[str(h)]])
            p = np.exp(e - e.max(1, keepdims=True))
            p /= p.sum(1, keepdims=True)
            vectors += [{"model": model, "coin": coin, "horizon": h, "x": [float(v) for v in r[:-1]],
                         "last": float(r[-1]), "p": q.tolist()} for r, q in zip(some, p)]
        print(f"{model} {coin} {horizons}", file=sys.stderr, flush=True)
    Path(a.models).write_text(json.dumps(models, separators=(",", ":")) + "\n")
    Path(a.vectors).write_text(json.dumps(vectors, separators=(",", ":")) + "\n")


# --- report -----------------------------------------------------------------

MIN_GAIN = 0.01  # of the table's log loss
# Passed the plan's marks but not released. Added after the results: on the
# December 2026 recording it did worse than a constant (docs/order-outcomes.md).
HELD_BACK = {("bad_fill", 10)}
CALIBRATED = (0.8, 1.25)  # predicted over observed


def held(t):
    return ", but held back after the December check" if (t["model"], t["horizon_s"]) in HELD_BACK else ""


def report(a):
    from m9_pooled import holm, wild_t
    raw = Path(a.scores).read_bytes()
    src = json.loads(gzip.decompress(raw) if a.scores.endswith(".gz") else raw)
    by = {}
    for r in src["scores"]:
        key = (r["model"], r["horizon"], r["coin"], r["day"])
        if key in by:
            sys.exit(f"duplicate score for {key}")
        by[key] = r
    days = sorted({r["day"] for r in src["scores"]})

    def gain(model, h, coins, key, versus="table"):
        """Relative cut in log loss, averaged over coins, with days as clusters."""
        rows = [[(by[model, h, c, d][versus][key], by[model, h, c, d]["full"][key])
                 if (model, h, c, d) in by else (0.0, 0.0) for c in coins] for d in days]
        t = wild_t(np.array(rows, float), lambda x: np.mean(1 - x[..., 1] / x[..., 0], axis=-1),
                   np.random.default_rng(SEED), BOOT)
        return {k: t[k] for k in ("value", "lo", "hi", "p")}

    def ratios(model, h, coin):
        rs = [by[model, h, coin, d] for d in days if (model, h, coin, d) in by]
        n = MODELS[model]["classes"]
        return [sum(r["full"]["expected"][k] for r in rs) / max(sum(r["observed"][k] for r in rs), 1e-9)
                for k in range(1, n)]

    def judge(model, h, coins):
        g = {c: gain(model, h, [c], "log_loss") for c in coins}
        one = {c: gain(model, h, [c], "log_loss_1") for c in coins}
        return g, one, {c: ratios(model, h, c) for c in coins}

    in_range = lambda rs: all(CALIBRATED[0] <= r <= CALIBRATED[1] for r in rs)  # noqa: E731
    keys = [(m, h) for m in MODELS for h in HORIZONS]
    main = {k: gain(*k, fj.PERPS, "log_loss") for k in keys}
    fills = {k: gain(*k, fj.PERPS, "log_loss_1") for k in keys}
    adj = dict(zip(keys, holm([main[k]["p"] for k in keys])))
    res = {"days": days, "tests": []}
    for k in keys:
        g, one, cal = judge(*k, [c for c in fj.COINS if any((*k, c, d) in by for d in days)])
        marks = {
            "beats the table": main[k]["value"] > 0 and adj[k] < 0.05,
            "by 1% or more": main[k]["value"] >= MIN_GAIN,
            "in BTC, ETH and SOL each": all(g[c]["value"] > 0 for c in fj.PERPS),
            "calibrated in each": all(in_range(cal[c]) for c in fj.PERPS),
        }
        if k[0] == "first":
            marks["beats it on fills alone"] = (fills[k]["lo"] or 0) > 0
        coin_ok = {c: bool((g[c]["lo"] or 0) > 0 and in_range(cal[c]) and
                           (k[0] != "first" or (one[c]["lo"] or 0) > 0)) for c in g}
        res["tests"].append({
            "model": k[0], "horizon_s": k[1], "main": main[k], "p_holm": float(adj[k]), "fills_only": fills[k],
            "versus_constant": gain(*k, fj.PERPS, "log_loss", "constant"),
            "marks": {n: bool(v) for n, v in marks.items()}, "passed": bool(all(marks.values())),
            "coins": {c: {"gain": g[c], "fills_only": one[c], "predicted_over_observed": cal[c],
                          "ships": bool(all(marks.values()) and coin_ok[c] and k not in HELD_BACK)} for c in g}})

    pct = lambda g: f"{100 * g['value']:.1f}% [{100 * g['lo']:.1f}, {100 * g['hi']:.1f}]"  # noqa: E731
    title = {"bad_fill": "Bad fill", "first": "Fill or cancel first"}
    out = ["# Order outcome models: results", "",
           f"Built by `scripts/order_outcomes.py report`. {len(days)} test days, each predicted by models fitted "
           "on earlier days. Gains are cuts in log loss against the lookup table. Intervals: 95%, wild cluster "
           "bootstrap-t with days as clusters; p is Holm-adjusted over the six tests.", "",
           "| Model | Horizon | Gain over the table, BTC+ETH+SOL | p | On fills alone | Gain over a constant | Verdict |",
           "|---|---:|---|---:|---|---|---|"]
    for t in res["tests"]:
        miss = [n for n, v in t["marks"].items() if not v]
        out.append(f"| {title[t['model']]} | {t['horizon_s']} s | {pct(t['main'])} | {t['p_holm']:.4f} | "
                   f"{pct(t['fills_only']) if t['model'] == 'first' else ''} | {pct(t['versus_constant'])} | "
                   f"{('**passed**' + held(t)) if t['passed'] else 'failed: not ' + ', not '.join(miss)} |")
    for t in res["tests"]:
        cols = ["predicted / real"] if t["model"] == "bad_fill" else ["on fills alone", "fills, predicted / real",
                                                                      "removals, predicted / real"]
        out += ["", f"## {title[t['model']]}, {t['horizon_s']} s, by coin", "",
                "| Coin | Gain over the table | " + " | ".join(cols) + " | Ships |", "|---|---|" + "---|" * (len(cols) + 1)]
        for c, r in t["coins"].items():
            mid = [f"{x:.2f}" for x in r["predicted_over_observed"]]
            if t["model"] == "first":
                mid = [pct(r["fills_only"]), *mid]
            out.append(f"| {c} | {pct(r['gain'])} | " + " | ".join(mid) + f" | {'yes' if r['ships'] else 'no'} |")
        out += ["", "| Day | " + " | ".join(f"{d[4:6]}-{d[6:]}" for d in days) + " |", "|---|" + "---:|" * len(days)]
        for c in fj.PERPS:
            cell = [f"{100 * (1 - r['full']['log_loss'] / r['table']['log_loss']):.1f}%" if r else "n/a"
                    for r in (by.get((t["model"], t["horizon_s"], c, d)) for d in days)]
            out.append(f"| {c} gain | " + " | ".join(cell) + " |")
        out += ["", "Predicted against real, BTC, ETH and SOL together:", ""]
        for k, what in enumerate(["bad"] if t["model"] == "bad_fill" else ["filled first", "removed first"]):
            b = np.sum([r["full"]["bins"][k] for r in src["scores"]
                        if (r["model"], r["horizon"]) == (t["model"], t["horizon_s"]) and r["coin"] in fj.PERPS], axis=0)
            out += [f"| Chance of {what} | predicted | real | orders |", "|---|---:|---:|---:|"]
            out += [f"| {100 * lo:g}% to {100 * hi:g}% | {100 * e / n:.2f}% | {100 * o / n:.2f}% | {n:,.0f} |"
                    for lo, hi, n, e, o in zip(BINS, BINS[1:], *b) if n >= 100]
            out.append("")
        out.pop()
    lost = src["left_out"]
    out += ["", "## Left out", "",
            "| Coin | Orders added | gone within their block | Block fills | of orders added in that block |",
            "|---|---:|---:|---:|---:|"]
    out += [f"| {c} | {r['adds']:,} | {100 * r['gone_in_block'] / r['adds']:.1f}% | {r['block_fills']:,} | "
            f"{100 * r['filled_in_block'] / r['block_fills']:.1f}% |" for c, r in lost.items()]
    if a.out:
        Path(a.out).write_text(json.dumps(res, indent=1) + "\n")
    print("\n".join(out))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(required=True)
    r = sub.add_parser("rows")
    r.add_argument("work")
    r.add_argument("binary", help="target/release/examples/predict_rows, or - to only download")
    r.add_argument("part", choices=["dev", "test"])
    r.add_argument("--hours")
    r.add_argument("--jobs", type=int, default=3)
    r.set_defaults(f=rows)
    r = sub.add_parser("score")
    r.add_argument("work")
    r.add_argument("scores")
    r.add_argument("--coins")
    r.add_argument("--days", help="only for trying the script on the development days")
    r.add_argument("--jobs", type=int, default=4)
    r.set_defaults(f=score)
    r = sub.add_parser("markouts")
    r.add_argument("work")
    r.set_defaults(f=markouts)
    r = sub.add_parser("export")
    r.add_argument("work")
    r.add_argument("results", help="results.json from report")
    r.add_argument("models")
    r.add_argument("vectors")
    r.set_defaults(f=export)
    r = sub.add_parser("report")
    r.add_argument("scores")
    r.add_argument("--out")
    r.set_defaults(f=report)
    a = p.parse_args()
    a.f(a)


if __name__ == "__main__":
    main()
