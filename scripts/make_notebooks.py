"""Write the tutorial notebooks of docs/notebooks, without outputs.

    python3 scripts/make_notebooks.py docs/notebooks
    # then execute each one and commit the outputs (CI compares them):
    jupyter nbconvert --to notebook --execute --inplace docs/notebooks/*.ipynb

Then clear the output of each `# NBVAL_SKIP` install cell, which nbval does
not run. Edit a notebook here, not in Jupyter, so the four stay alike.
"""
import nbformat as nbf, sys
from pathlib import Path
OUT = Path(sys.argv[1])
INSTALL = "# NBVAL_SKIP\n# In Colab or any hosted Jupyter: install the package (no Rust, no node).\n%pip install -q 'hyperghost>=0.15'"
def nb(name, title, cells):
    n = nbf.v4.new_notebook()
    colab = f"https://colab.research.google.com/github/justinalick/hyperghost/blob/main/docs/notebooks/{name}"
    n.cells.append(nbf.v4.new_markdown_cell(f"# {title}\n\n[Open in Colab]({colab}). Runs on data that ships with the package: nothing to download, no node. CI runs this notebook and fails if any output changes."))
    n.cells.append(nbf.v4.new_code_cell(INSTALL))
    for c in cells:
        n.cells.append(nbf.v4.new_markdown_cell(c[3:]) if c.startswith("#md") else nbf.v4.new_code_cell(c))
    n.metadata["kernelspec"] = {"name": "python3", "display_name": "Python 3", "language": "python"}
    nbf.write(n, OUT / name)

nb("01-researcher.ipynb", "Tutorial for researchers: one order, replayed exactly", [
"#md## Load twelve minutes of a 2026 order book\n\nThe bundled SOL data comes from a Hyperliquid node. Loading it replays every order and checks the book against the node's checkpoint: if any order differed, this would raise.",
"""import hyperghost, polars as pl
r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
print(r.report["blocks"], "blocks,", r.report["events"], "events,", r.report["checkpoints_checked"], "checkpoint matched")""",
"#md## Ask a question: would a bid one cent under the touch fill?\n\n`latency=2` means the order rests from the second block after the decision.",
"""class Bid(hyperghost.Strategy):
    ahead = None
    def on_start(self, ctx): ctx.submit("bid", round(ctx.best_bid - 0.01, 3), 10, "alo")
    def on_block(self, ctx):
        if self.ahead is None and 0 in ctx.resting: self.ahead = ctx.resting[0][3]

b = Bid()
sim = r.simulate(b, latency=2)
print(f"{b.ahead} SOL ahead at the first block close while resting")
sim.fills.select("height", "px", "sz", "liquidity")""",
"#md## Report the result with what it rests on\n\n`assumptions` records the data, the checks and the options; `caveats` lists the limits that apply. Publish them with the numbers.",
"""{k: sim.assumptions[k] for k in ("source", "market", "window")}""",
"""[c["code"] for c in sim.caveats]""",
"#md## Cite it\n\nCite the software (see `CITATION.cff` in the repository) with its version, and the data source:",
"""print("hyperghost", hyperghost.__version__)""",
])

nb("02-bot-builder.ipynb", "Tutorial for bot builders: baselines, a PnL split, a held-out sweep", [
"#md## Three baselines on the same twelve minutes\n\nFees are fractions of notional (0.00015 = 1.5 bp).",
"""import hyperghost, polars as pl
from hyperghost import kit
r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
rows = []
for s in (kit.JoinTouch(size=0.5), kit.InventorySkew(size=0.5, skew=0.002, max_position=5),
          kit.PassiveThenCross("buy", 20, 54.5, patience=300)):
    sim = r.simulate(s, latency=2, maker_fee=0.00015, taker_fee=0.00045)
    d = kit.decompose(r, sim)
    rows.append({"baseline": type(s).__name__, "fills": d["fills"],
                 **{k: round(d[k], 4) for k in ("spread", "markout", "inventory", "fees", "net")}})
pl.DataFrame(rows)""",
"#md`spread + markout + inventory - fees = net`. A quoter whose net comes from `inventory` was lucky, not good.\n\n## A sweep that is judged on data it was not chosen on\n\nThe bundled data is one day, so this cuts it in two at a checkpoint written from the replayed book: the first half trains, the second is held out. With recordings of your own, use different days.",
"""import tempfile, pathlib
fx = hyperghost.node_fixture_paths()
mid = 1_260_155_000
tmp = pathlib.Path(tempfile.mkdtemp())
r.save_l4(str(tmp / f"sol_{mid}_l4_checkpoint.json.gz"), "SOL", block=mid)
c0, c1 = fx["checkpoints"]
half = lambda cks, **kw: {"paths": {"diffs": fx["diffs"], "fills": fx["fills"], "checkpoints": cks,
                                   "coin": "SOL", "sz_decimals": 2, **kw}}
config = {
    "strategy": "inventory_skew",
    "grid": {"size": [0.3, 0.6], "skew": [0, 0.002, 0.005]},
    "simulate": {"latency": 2, "maker_fee": 0.00015, "taker_fee": 0.00045},
    "train": [{"label": "first half", **half([c0, str(tmp / f"sol_{mid}_l4_checkpoint.json.gz")], to_block=mid)}],
    "test": [{"label": "second half", **half([str(tmp / f"sol_{mid}_l4_checkpoint.json.gz"), c1])}],
}
result = kit.sweep(config, workers=1)
print("variants tried:", result["variants_tried"], "chosen:", result["chosen"])
pl.DataFrame(result["train"]).select("params", "fills", "net").with_columns(pl.col("net").round(4))""",
"""pl.DataFrame(result["test"]).select("window", "fills", "spread", "markout", "inventory", "fees", "net").with_columns(
    pl.col(pl.Float64).round(4))""",
"#mdThe result holds its config: `kit.sweep(result[\"config\"])` gives the same rows. Report `variants_tried` with any number you publish.",
])

nb("03-node-operator.ipynb", "Tutorial for node operators: check, extract, and many hours in bounded memory", [
"#md## Which windows of your data are safe to replay\n\nThe same `hyperghost` command a node operator runs on `~/hl/data`, here on the bundled node directory.",
"""import subprocess, json, sys, hyperghost
fix = hyperghost.node_fixture_dir()
hyperghost_cmd = [sys.executable, "-m", "hyperghost.cli"]  # the `hyperghost` command, wherever this kernel runs
rep = json.loads(subprocess.run([*hyperghost_cmd, "check", fix, "--json"], capture_output=True, text=True, check=True).stdout)
print("problems:", rep["problems"], "| safe windows:", [(w["from"], w["to"]) for w in rep["windows"]])""",
"#md## Keep only what you replay\n\n`extract` writes a small archive that replays to exactly the same book, and checks that before it reports success.",
"""import tempfile, pathlib
out = pathlib.Path(tempfile.mkdtemp()) / "sol"
m = hyperghost.extract(fix, str(out), ["SOL"])
print(m["verified"][0]["coin"], m["verified"][0]["events"], "events verified;", m["checkpoints"][-1]["orders"]["SOL"], "orders rest at the end")""",
"#md## One strategy across many intervals, with the memory of one\n\n`simulate_segments` loads one checkpoint interval (10,000 blocks) at a time and carries the book, the strategy and its orders across. The result equals one `simulate` over everything; a gap raises instead of being skipped.",
"""from hyperghost import kit
windows = hyperghost.NodeReplay.segments_from_archive(str(out), "SOL")
sim = hyperghost.simulate_segments(windows, kit.JoinTouch(size=0.5), latency=2)
whole = hyperghost.NodeReplay.from_archive(str(out), "SOL").simulate(kit.JoinTouch(size=0.5), latency=2)
print(sim.fills.height, "fills; identical to the whole run:", sim.fills.equals(whole.fills))
sim.assumptions["segments"]""",
])

nb("04-metrics.ipynb", "Microstructure metrics on a HIP-3 market", [
"#md## Five metrics as tidy frames\n\nThe bundled xyz:GOLD data has order statuses. Every metric has a definition and a named limit in `docs/metrics.md`; none carries an address.",
"""import hyperghost, polars as pl
from hyperghost import metrics
r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))
metrics.order_lifetimes(r).group_by("end").agg(pl.len().alias("orders"), pl.col("lifetime_ms").median().round(1)).sort("end")""",
"""metrics.cancel_to_fill(r).with_columns(pl.col("cancel_to_fill").round(1))""",
"""metrics.depth_survival(r, blocks=20, every=100).group_by("side").agg(pl.col("share").mean().round(3)).sort("side")""",
"""metrics.queue_fill_curve(r, horizon_ms=5000, bins=4).with_columns(pl.col(pl.Float64).round(4))""",
"""metrics.markouts(r, horizons_ms=[1000, 10000]).group_by("horizon_ms").agg(
    pl.len().alias("fills"), pl.col("markout_bps").mean().round(3)).sort("horizon_ms")""",
"#mdTwelve minutes of one thin market show how to use the metrics; they are not estimates.",
])
