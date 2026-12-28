"""Draw docs/img/queue.svg, the animation at the top of README.md.

    PYTHON -I scripts/make_hero.py            # write it
    PYTHON -I scripts/make_hero.py --check    # fail if the file is out of date

PYTHON must have hyperghost and polars installed. Nothing in the picture is
drawn by hand: it is the run under "Try it" in README.md, on the bundled SOL
recording. The book, the trades, the orders ahead and the fill come from the
replay and from ``simulate``; the script stops if they disagree with each
other or with the output README.md prints. Only the pace is ours: the first
0.9 seconds play at a quarter of real speed and the rest at four times it,
and the picture says so.
"""

from __future__ import annotations

import sys
from pathlib import Path

import hyperghost
import polars as pl

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "docs/img/queue.svg"

W, H = 840, 470
LEFT, RIGHT = 24, 816
# Playback, in seconds of animation.
HOLD_START, SLOW, FAST, HOLD_END = 2.0, 0.25, 4.0, 4.5
# The heatmap: one row per tick, best bid and ask in the middle.
TICK, PX_LO, PX_HI = 0.001, 53.850, 53.884
MAP_TOP, ROW, MAP_RIGHT = 222, 6, 732
# Size resting at a level, in SOL, that moves it to the next shade.
SHADES = (20, 80, 200, 500)
OPACITY = (0.14, 0.3, 0.5, 0.72, 1.0)
# The queue lane.
LANE_Y, LANE_H, LANE_W, GAP = 118, 52, 640, 5
GHOST_W = 84  # from the start of your place to the next order's

GHOST = (
    "M40 208V116C40 62 78 26 128 26s88 36 88 90v92c0 20-22 24-29.300 6-7.300 18-22 18-29.300 0"
    "-7.300 18-22 18-29.400 0-7.300 18-22 18-29.300 0-7.300 18-22 18-29.400 0-7.300 18-29.300 14-29.300-6z"
)
STYLE = """
text{font-family:ui-sans-serif,-apple-system,"Segoe UI",Helvetica,Arial,sans-serif;fill:#E8EEF7}
.n{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}
.q{fill:#9FB0C6}.b{fill:#2FB489}.a{fill:#FF8A7A}.t{fill:#FFC94D}.g{fill:#CDE4FB}
#still{display:none}
@media (prefers-reduced-motion:reduce){#live{display:none}#still{display:inline}}
"""


def record() -> dict:
    """Run README.md's example and read back everything the picture shows."""
    replay = hyperghost.NodeReplay(**hyperghost.node_fixture_paths())
    trace = []

    class Bid(hyperghost.Strategy):
        def on_start(self, ctx):
            ctx.submit("bid", round(ctx.best_bid - 0.01, 3), 10, "alo")

        def on_block(self, ctx):
            trace.append((ctx.ts_ns, ctx.best_bid, ctx.resting.get(0)))

    fills = replay.simulate(Bid(), latency=2).fills
    events = replay.events()
    heights = events["height"].unique(maintain_order=True).to_list()
    first = next(i for i, t in enumerate(trace) if t[2])
    last = fills["block"][0]
    price, height = fills["px"][0], fills["height"][0]
    assert heights[last] == height and fills["height"].n_unique() == 1

    def level(i):
        book = replay.book_at(block=heights[i])
        return dict(book.filter((pl.col("side") == "bid") & (pl.col("px") == price)).select("oid", "sz").rows())

    ahead = level(first)
    steps = [(0.0, ahead)]
    assert round(sum(ahead.values()), 2) == trace[first][2][3]
    for i in range(first + 1, last):
        if trace[i][2][3] != trace[i - 1][2][3]:
            now = level(i)
            left = {oid: now[oid] for oid in ahead if oid in now}
            assert round(sum(left.values()), 2) == trace[i][2][3]
            steps.append(((trace[i][0] - trace[first][0]) / 1e9, left))
    assert not steps[-1][1]
    # Everyone who joins the level after you: size, when they join and leave.
    behind = {}
    for i in range(first + 1, last + 1):
        now, t = level(i), (trace[i][0] - trace[first][0]) / 1e9
        for oid, sz in now.items():
            if oid not in ahead:
                behind.setdefault(oid, [sz, t, None])
        for oid, seen in behind.items():
            if oid not in now and seen[2] is None:
                seen[2] = t

    t0 = trace[first][0]
    trades = events.filter(
        (pl.col("kind") == "fill") & pl.col("height").is_between(heights[first], heights[last])
    )
    removed = {
        oid: (events.filter((pl.col("oid") == oid) & (pl.col("height") <= height))["kind"].to_list())
        for oid in ahead
    }
    books = [
        ((trace[i][0] - t0) / 1e9, replay.l2_at(depth=60, block=heights[i]).rows(named=True))
        for i in range(first, last + 1)
    ]
    run = {
        "price": price,
        "size": fills["sz"].sum(),
        "height": height,
        "ahead": ahead,
        "steps": steps,
        "behind": behind,
        "end": (trace[last][0] - t0) / 1e9,
        "bid_after": trace[last][1],
        "traded_behind": [oid for oid in behind if not events.filter(
            (pl.col("oid") == oid) & (pl.col("kind") == "fill")).is_empty()],
        "traded": {oid for oid, kinds in removed.items() if "fill" in kinds},
        "trades": [((ns - t0) / 1e9, px, a - b) for ns, px, a, b in
                   trades.select("ts_ns", "px", "size_before", "size_after").rows()],
        "books": books,
    }
    printed = (ROOT / "README.md").read_text(encoding="utf-8")
    for line in (f"{sum(ahead.values()):.2f} SOL ahead at entry",
                 f"filled {run['size']:.2f} SOL at {price} in block {height}"):
        assert line in printed, f"README.md does not print: {line}"
    return run


def num(x: float) -> str:
    return f"{x:.2f}".rstrip("0").rstrip(".")


class Clock:
    """Turns recorded seconds into animation time, and writes the animations."""

    def __init__(self, run: dict) -> None:
        self.turn = run["steps"][-2][0]  # when the last cancel ahead lands
        self.end = run["end"]
        self.fast_from = HOLD_START + self.turn / SLOW
        self.done = self.fast_from + (self.end - self.turn) / FAST
        self.total = self.done + HOLD_END

    def at(self, t: float) -> float:
        if t <= self.turn:
            return HOLD_START + t / SLOW
        return self.fast_from + (t - self.turn) / FAST

    def pulse(self, attr: str, start: float, rest, high, length: float = 0.5) -> str:
        """Jumps from ``rest`` to ``high`` at ``start``, then settles back."""
        return self.ramp(attr, [(0, rest), (start, rest), (start + 0.01, high), (start + length, rest), (self.total, rest)])

    def steps(self, moves, glide: float):
        """Frames for a value that changes at given times, each change eased."""
        frames = [(0, moves[0][1])]
        for i, (t, v) in enumerate(moves[1:], 1):
            until = moves[i + 1][0] if i + 1 < len(moves) else self.total
            frames += [(t, moves[i - 1][1]), (min(t + glide, t + (until - t) * 0.9), v)]
        return frames + [(self.total, moves[-1][1])]

    def _tag(self, name, attr, frames, extra="") -> str:
        keys = ";".join(f"{min(t / self.total, 1):.4f}".rstrip("0").rstrip(".") for t, _ in frames)
        values = ";".join(str(v) for _, v in frames)
        return (f'<{name} attributeName="{attr}" {extra}dur="{self.total:.2f}s" repeatCount="indefinite" '
                f'keyTimes="{keys}" values="{values}"/>')

    def show(self, start: float, stop: float | None = None) -> str:
        """Visible from ``start`` to ``stop`` (animation time), hidden otherwise."""
        frames = [(0, 1 if start <= 0 else 0)]
        if start > 0:
            frames.append((start, 1))
        if stop is not None:
            frames.append((stop, 0))
        return self._tag("animate", "opacity", frames, 'calcMode="discrete" ')

    def ramp(self, attr: str, frames) -> str:
        return self._tag("animate", attr, frames)

    def slide(self, frames) -> str:
        return self._tag("animateTransform", "transform", frames, 'type="translate" ')


def heatmap(run: dict) -> str:
    """The resting size at each price over time, as one path per shade."""
    x = lambda t: LEFT + (MAP_RIGHT - LEFT) * t / run["end"]
    rows = round((PX_HI - PX_LO) / TICK) + 1
    paths = {}
    open_runs = {}

    def close(row, until):
        shade, since = open_runs.pop(row)
        y = MAP_TOP + (rows - 1 - row) * ROW
        paths.setdefault(shade, []).append(f"M{num(x(since))} {y}h{num(x(until) - x(since))}v{ROW - 1}h{num(x(since) - x(until))}z")

    for t, levels in run["books"]:
        now = {}
        for lv in levels:
            row = round((lv["px"] - PX_LO) / TICK)
            if 0 <= row < rows:
                now[row] = (lv["side"], sum(lv["sz"] >= s for s in SHADES))
        for row in range(rows):
            if row in open_runs and open_runs[row][0] != now.get(row):
                close(row, t)
            if row in now and row not in open_runs:
                open_runs[row] = (now[row], t)
    for row in list(open_runs):
        close(row, run["end"])
    out = "".join(
        f'<path class="{side[0]}" opacity="{OPACITY[shade]}" d="{"".join(d)}"/>\n'
        for (side, shade), d in sorted(paths.items())
    )
    for t, px, _ in run["trades"]:
        y = MAP_TOP + (rows - 1 - round((px - PX_LO) / TICK)) * ROW + (ROW - 1) / 2
        out += f'<circle class="t" cx="{num(min(x(t), MAP_RIGHT - 4))}" cy="{num(y)}" r="4" stroke="#101826"/>'
    return out


def draw(run: dict) -> str:
    clock = Clock(run)
    rows = round((PX_HI - PX_LO) / TICK) + 1
    bottom = MAP_TOP + rows * ROW
    mine = MAP_TOP + (rows - 1 - round((run["price"] - PX_LO) / TICK)) * ROW + (ROW - 1) / 2
    total = sum(run["ahead"].values())
    room = LANE_W - GAP * len(run["ahead"])
    width = {oid: max(8.0, room * sz / total) for oid, sz in run["ahead"].items()}
    steps = run["steps"]
    when = [clock.at(t) for t, _ in steps]
    gone_last, filled = when[-1], clock.done

    def lane_x(left):
        """Where each order still ahead starts, and where yours does."""
        pos, at = {}, float(LEFT)
        for oid in left:
            pos[oid] = at
            at += width[oid] + GAP
        return pos, at

    def block(oid, x, extra="", cls="b"):
        sz = run["ahead"][oid]
        label = (f'<text class="n" x="{num(x + width[oid] / 2)}" y="{LANE_Y + 33}" font-size="{19 if width[oid] > 70 else 15}" '
                 f'text-anchor="middle" style="fill:#0B1F1A" font-weight="600">{sz:.2f}</text>') if width[oid] > 50 else ""
        return (f'<g>{extra}<rect class="{cls}" x="{num(x)}" y="{LANE_Y}" width="{num(width[oid])}" '
                f'height="{LANE_H}" rx="4"/>{label}</g>')

    def ghost(extra="", inner="", place=f"translate(0 {LANE_Y - 12}) scale(.32)"):
        return (f'<g>{extra}<g>{inner}<g transform="{place}">'
                f'<path fill="#CDE4FB" d="{GHOST}"/><g fill="#1D2433"><ellipse cx="103" cy="92" rx="13" ry="19"/>'
                f'<ellipse cx="153" cy="92" rx="13" ry="19"/></g>'
                f'<path fill="none" stroke="#1D2433" stroke-width="7" stroke-linecap="round" d="M119 126q9 8 18 0"/></g></g></g>')

    def caption(text, extra=""):
        return f'<text x="{LEFT}" y="56" font-size="28" font-weight="700">{extra}{text}</text>'

    def counter(value, extra=""):
        return f'<text class="n" x="{RIGHT}" y="56" font-size="34" font-weight="700" text-anchor="end">{extra}{value:.2f}</text>'

    start_pos, start_end = lane_x(run["ahead"])
    fade_s, glide = 0.2, 0.35  # an order leaves, then the rest close the gap

    # The queue: each order ahead slides forward as others leave, then leaves.
    live = []
    for oid in run["ahead"]:
        frames, leaves = [(0, "0 0")], None
        here = start_pos[oid]
        for (_, left), t in zip(steps[1:], when[1:]):
            if oid not in left:
                leaves = t
                break
            to = lane_x(left)[0][oid]
            if to != here:
                frames += [(t + fade_s, f"{num(here - start_pos[oid])} 0"),
                           (t + fade_s + glide, f"{num(to - start_pos[oid])} 0")]
                here = to
        move = clock.slide(frames + [(clock.total, frames[-1][1])]) if len(frames) > 1 else ""
        fade = clock.ramp("opacity", [(0, 1), (leaves, 1), (leaves + fade_s, 0), (clock.total, 0)])
        traded = f'<g opacity="0">{clock.show(leaves - 0.25, leaves + fade_s)}{block(oid, start_pos[oid], cls="t")}</g>' \
            if oid in run["traded"] else ""
        live.append(f"<g>{fade}{block(oid, start_pos[oid], move)}{traded}</g>")
    frames, here = [(0, f"{num(start_end)} 0")], start_end
    for (_, left), t in zip(steps[1:], when[1:]):
        to = lane_x(left)[1]
        frames += [(t + fade_s, f"{num(here)} 0"), (t + fade_s + glide, f"{num(to)} 0")]
        here = to
    # Yours drifts while it waits and jumps when it fills.
    drift = [(filled * k / 14, "0 0" if k % 2 == 0 else "0 -5") for k in range(15)]
    jump = [(filled + 0.18, "0 -16"), (filled + 0.36, "0 0"), (filled + 0.5, "0 -7"), (filled + 0.64, "0 0"), (clock.total, "0 0")]
    # The orders behind yours: where each starts depends on everyone in front.
    marks = sorted({t for sz, a, b in run["behind"].values() for t in (a, b) if t is not None} | {t for t, _ in steps})
    pack = {}
    for t in marks:
        x = lane_x(next(left for since, left in reversed(steps) if since <= t))[1] + GHOST_W
        for oid, (sz, a, b) in run["behind"].items():
            if a <= t and (b is None or t < b):
                pack.setdefault(oid, []).append((clock.at(t), x))
                x += max(5.0, room * sz / total) + GAP
    for oid, moves in pack.items():
        sz, a, b = run["behind"][oid]
        w, moves = max(5.0, room * sz / total), [m for i, m in enumerate(moves) if i == 0 or m[1] != moves[i - 1][1]]
        slide = clock.slide([(t, f"{num(x)} 0") for t, x in clock.steps(moves, 0.12)]) if len(moves) > 1 else ""
        at = f' transform="translate({num(moves[0][1])} 0)"'
        live.append(f'<g opacity="0">{clock.show(clock.at(a), clock.at(b) if b is not None else None)}<g{at}>{slide}'
                    f'<rect class="b" opacity=".38" y="{LANE_Y + 6}" width="{num(w)}" height="{LANE_H - 12}" rx="4"/></g></g>')
    live.append(ghost(clock.slide(frames + [(clock.total, f"{num(here)} 0")]), clock.slide(drift + jump)))
    live.append(f'<g opacity="0">{clock.show(filled)}<rect x="110" y="{LANE_Y + 3}" width="338" height="46" rx="23" class="t"/>'
                f'<text x="279" y="{LANE_Y + 34}" font-size="22" font-weight="700" text-anchor="middle" style="fill:#231A00">'
                f'Filled {run["size"]:g} SOL at {run["price"]}</text></g>')

    # Captions and the counter.
    canceled = [t for (_, left), t in zip(steps[1:], when[1:-1])]
    # From when nobody is behind you any more: they all canceled, none traded.
    alone = clock.at(max(b for _, _, b in run["behind"].values()))
    assert canceled[-1] + 0.6 < alone < gone_last and not run["traded_behind"]
    words = [
        (0, canceled[0], f"You bid for {run['size']:g} SOL. {len(run['ahead'])} orders are ahead."),
        (canceled[0], canceled[-1] + 0.6, "The orders ahead start to cancel."),
        (canceled[-1] + 0.6, alone, "One small order left. Others line up."),
        (alone, gone_last, "The others behind you give up."),
        (gone_last, filled, "It trades. You are first in line."),
        (filled, None, f"Filled after {run['end']:.1f} s, as the price fell."),
    ]
    live += [caption(text, clock.show(a, b)) for a, b, text in words]
    for i, (_, left) in enumerate(steps):
        live.append(counter(sum(left.values()), clock.show(when[i] if i else 0, when[i + 1] if i + 1 < len(steps) else None)))
    # Pace, stated on the picture.
    pace = lambda text, a, b: (f'<text class="q" x="{MAP_RIGHT}" y="{MAP_TOP - 12}" font-size="17" text-anchor="end" opacity="0">'
                               f"{clock.show(a, b)}{text}</text>")
    live.append(pace("¼ speed", HOLD_START, clock.fast_from) + pace("4× speed", clock.fast_from, filled))
    # Reveal of the map.
    span = MAP_RIGHT - LEFT
    turn_w = span * clock.turn / clock.end
    sweep = [(0, 0), (HOLD_START, 0), (clock.fast_from, num(turn_w)), (filled, span), (clock.total, span)]
    head = [(t, num(LEFT + float(w))) for t, w in sweep]
    reveal = (f'<clipPath id="r"><rect x="{LEFT}" y="{MAP_TOP - 6}" height="{rows * ROW + 12}" width="{span}">'
              f'{clock.ramp("width", sweep)}</rect></clipPath>')
    line = (f'<path stroke="#CDE4FB" stroke-width="3" d="M{LEFT} {num(mine)}H{MAP_RIGHT}"/>')
    live.append('<use href="#m" opacity=".22"/>')  # the recording still to play
    live.append(f'<g clip-path="url(#r)"><use href="#m"/>{line}</g>')
    live.append(f'<rect y="{MAP_TOP - 4}" width="2" height="{rows * ROW + 8}" x="{MAP_RIGHT}" fill="#E8EEF7">{clock.ramp("x", head)}</rect>')

    x = lambda t: LEFT + span * t / clock.end
    for t, px, _ in run["trades"]:
        y = MAP_TOP + (rows - 1 - round((px - PX_LO) / TICK)) * ROW + (ROW - 1) / 2
        live.append(f'<circle cx="{num(min(x(t), MAP_RIGHT - 4))}" cy="{num(y)}" r="4" fill="none" stroke="#FFC94D" stroke-width="3" opacity="0">'
                    f'{clock.pulse("opacity", clock.at(t), 0, 1, 0.6)}'
                    f'{clock.ramp("r", [(0, 4), (clock.at(t), 4), (clock.at(t) + 0.6, 20), (clock.total, 20)])}</circle>')
    ride = [(t, f"{num(LEFT + float(w))} {num(mine)}") for t, w in sweep]
    live.append(ghost(clock.slide(ride), "", "translate(-17 -20) scale(.13)"))

    # Shown instead when the reader asks for less motion.
    still = [block(oid, start_pos[oid]) for oid in run["ahead"]]
    still.append(ghost().replace("<g>", f'<g transform="translate({num(start_end)} 0)">', 1))
    still += [caption(f"{run['size']:g} SOL bid at {run['price']}: filled after {run['end']:.1f} s"),
              counter(total), f'<use href="#m"/>{line}']

    frame = [
        f'<rect width="{W}" height="{H}" rx="14" fill="#101826"/>',
        f'<text class="q" x="{LEFT}" y="{LANE_Y - 28}" font-size="17">Front of the queue at {run["price"]}</text>',
        f'<text class="q" x="{RIGHT}" y="{LANE_Y - 38}" font-size="17" text-anchor="end">SOL ahead of you</text>',
        f'<text class="q" x="{LEFT}" y="{MAP_TOP - 12}" font-size="17">The book around it: '
        f'<tspan class="b">bids</tspan> and <tspan class="a">asks</tspan>, <tspan class="t">trades</tspan></text>',
        f'<text class="g n" x="{MAP_RIGHT + 20}" y="{num(mine + 6)}" font-size="17" font-weight="700">{run["price"]}</text>',
        f'<text class="q" x="{LEFT}" y="{bottom + 24}" font-size="16">Real SOL orders, recorded from a Hyperliquid node. '
        f'Run it yourself under Try it.</text>',
    ]
    title = (f"A simulated bid for {run['size']:g} SOL at {run['price']} joins a recorded Hyperliquid queue behind "
             f"{total:.2f} SOL and fills {run['end']:.1f} seconds later")
    nl = "\n"
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" role="img" aria-label="{title}">\n'
            f"<!-- Written by scripts/make_hero.py. Do not edit. -->\n<style>{STYLE}</style>\n"
            f'<defs>{reveal}<g id="m">{heatmap(run)}</g></defs>\n{nl.join(frame)}\n'
            f'<g id="live">\n{nl.join(live)}\n</g>\n<g id="still">\n{nl.join(still)}\n</g>\n</svg>\n')


def main() -> int:
    svg = draw(record())
    if "--check" in sys.argv[1:]:
        if OUT.read_text(encoding="utf-8") != svg:
            print("docs/img/queue.svg is out of date: run scripts/make_hero.py")
            return 1
        print("docs/img/queue.svg matches the replay")
        return 0
    OUT.write_text(svg, encoding="utf-8", newline="\n")
    print(f"wrote {OUT.relative_to(ROOT)}, {len(svg) // 1024} KB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
