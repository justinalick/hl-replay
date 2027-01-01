"""Keep per-fill heights across a checkpoint, including skipped chain blocks."""
import hyperghost as hg


class Sweep(hg.Strategy):
    def __init__(self):
        self.i = 0

    def on_block(self, ctx):
        if self.i % 251 == 0:
            ctx.submit("bid", 9999, 2, "ioc")
            ctx.submit("ask", 1, 2, "ioc")
        self.i += 1


def test_chain_heights_follow_the_steps_that_filled_orders(tmp_path):
    fx = hg.node_fixture_paths()
    whole = hg.NodeReplay(**fx)
    mid = 1_260_155_000
    checkpoint = str(tmp_path / f"sol_{mid}_l4_checkpoint.json.gz")
    whole.save_l4(checkpoint, "SOL", block=mid)
    lo, hi = fx["checkpoints"]
    first = hg.NodeReplay(fx["diffs"], fx["fills"], [lo, checkpoint], "SOL", 2, to_block=mid)
    last = hg.NodeReplay(fx["diffs"], fx["fills"], [checkpoint, hi], "SOL", 2)
    fills = whole.simulate(Sweep()).fills
    assert fills.equals(hg.simulate_segments([first, last], Sweep()).fills)
    assert fills["height"].min() <= mid < fills["height"].max()
    assert fills["height"].null_count() == 0
    assert fills["height"].n_unique() == fills["block"].n_unique() < len(fills)
    assert fills["height"].is_sorted()
