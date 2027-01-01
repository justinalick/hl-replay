"""Draw the animation at the top of README.md and the one in the docs.

    PYTHON -I scripts/make_hero.py                    # write docs/img/queue.svg
    PYTHON -I scripts/make_hero.py --check            # fail if it is out of date
    PYTHON -I scripts/make_hero.py --private RUN.json # write docs/img/queue-sp500.svg

PYTHON must have hyperghost and polars installed. Nothing in either picture is
drawn by hand: the book, the trades, the orders ahead and the fill come from
the replay and from ``simulate``, and the script stops if they disagree with
each other. Only the pace is ours, and the picture says what it is.

``queue.svg`` is the run under "Try it" in README.md, on the bundled SOL
recording, so anyone can draw it again and CI does. ``queue-sp500.svg`` is the
same drawing of a run on a private recording of xyz:SP500, so only its owner
can: RUN.json is what ``record`` returns there, saved as JSON. It holds what
the picture shows and nothing else.
"""

from __future__ import annotations

import json
import sys
from dataclasses import dataclass
from pathlib import Path

import hyperghost
import polars as pl

ROOT = Path(__file__).resolve().parent.parent

W, H = 840, 470
LEFT, RIGHT = 24, 816
# Seconds of animation before the clock starts and after the fill.
HOLD_START, HOLD_END = 2.0, 5.0
# The heatmap: one row per tick, best bid and ask in the middle.
MAP_TOP, MAP_RIGHT = 222, 732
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


@dataclass(frozen=True)
class Clip:
    """What differs between the two pictures."""

    out: str
    unit: str
    side: str
    tick: float
    px_lo: float  # the prices the heatmap covers
    px_hi: float
    row: int  # height of a price on it
    shades: tuple  # size resting at a level that moves it to the next shade
    pace: tuple  # (until this recorded second, at this speed, as printed)
    footer: str


SOL = Clip(
    "docs/img/queue.svg", "SOL", "bid", 0.001, 53.850, 53.884, 6, (20, 80, 200, 500),
    ((0.9, 0.25, "¼ speed"), (None, 4.0, "4× speed")),
    "Real SOL orders, recorded from a Hyperliquid node. Run it yourself under Try it.",
)
SP500 = Clip(
    "docs/img/queue-sp500.svg", "SP500", "ask", 0.1, 7006.0, 7008.2, 9, (0.5, 2, 8, 20),
    ((5.9, 2.0, "2× speed"), (6.5, 0.25, "¼ speed"), (23.6, 3.0, "3× speed"), (None, 0.25, "¼ speed")),
    "Real SP500 perp orders from a private Hyperliquid recording. Try it runs the same on SOL.",
)


def record(clip: Clip, replay, submit_after: int = 0) -> dict:
    """Simulate the order and read back everything the picture shows.

    Orders are numbered from the front of the queue and times are seconds since
    yours joined it: no order ids, blocks or dates.
    """
    trace = []

    class Quote(hyperghost.Strategy):
        def on_start(self, ctx):
            if not submit_after:  # README.md's example
                ctx.submit("bid", round(ctx.best_bid - 0.01, 3), 10, "alo")

        def on_block(self, ctx):
            trace.append((ctx.ts_ns, ctx.resting.get(0)))
            if submit_after and len(trace) == submit_after:
                ctx.submit(clip.side, ctx.best_ask, 1, "alo")

    fills = replay.simulate(Quote(), latency=2).fills
    events = replay.events()
    heights = events["height"].unique(maintain_order=True).to_list()
    first = next(i for i, t in enumerate(trace) if t[1])
    last, price = fills["block"][0], fills["px"][0]
    assert heights[last] == fills["height"][0] and fills["height"].n_unique() == 1
    clock = lambda ns: round((ns - trace[first][0]) / 1e9, 3)

    ahead, steps, behind, runs, shown = None, [], {}, [], {}
    rows = round((clip.px_hi - clip.px_lo) / clip.tick) + 1
    for i in range(first, last + 1):
        t, book = clock(trace[i][0]), replay.book_at(block=heights[i])
        level = dict(book.filter((pl.col("side") == clip.side) & (pl.col("px") == price)).select("oid", "sz").rows())
        ahead = ahead or level
        # The orders ahead: the replay's queue must be the simulator's.
        left = [n for n, oid in enumerate(ahead) if oid in level]
        total = round(sum(level[oid] for oid in ahead if oid in level), 3)
        assert i == last or total == round(trace[i][1][3], 3)
        if not steps or steps[-1][1:] != [left, total]:
            steps.append([t, left, total])
        # Everyone who joins the level after you: size, when they join and leave.
        for oid, sz in level.items():
            if oid not in ahead:
                behind.setdefault(oid, [sz, t, None])
        for oid, seen in behind.items():
            if oid not in level and seen[2] is None:
                seen[2] = t
        # The book around it: how long each price keeps its shade.
        now = {}
        for lv in replay.l2_at(depth=60, block=heights[i]).rows(named=True):
            row = round((lv["px"] - clip.px_lo) / clip.tick)
            if 0 <= row < rows:
                now[row] = (lv["side"], sum(lv["sz"] >= s for s in clip.shades))
        for row in [row for row in shown if now.get(row) != shown[row][0]]:
            (side, shade), since = shown.pop(row)
            runs.append([row, side, shade, since, t])
        for row in now.keys() - shown.keys():
            shown[row] = (now[row], t)
    end = clock(trace[last][0])
    runs += [[row, side, shade, since, end] for row, ((side, shade), since) in shown.items()]
    assert not steps[-1][1]

    trades = events.filter((pl.col("kind") == "fill") & pl.col("height").is_between(heights[first], heights[last]))
    trades = trades.with_columns(sz=pl.col("size_before") - pl.col("size_after"))
    traded = dict(trades.group_by("oid").agg(pl.col("sz").sum()).rows())
    at = trades.group_by("ts_ns", "px", maintain_order=True).agg(pl.col("sz").sum())
    return {
        "price": price,
        "size": round(fills["sz"].sum(), 3),
        "end": end,
        "ahead": list(ahead.values()),
        "steps": steps,
        "hit": round(sum(traded.get(oid, 0) for oid in ahead), 3),  # traded ahead of you
        "traded": [n for n, (oid, sz) in enumerate(ahead.items()) if traded.get(oid, 0) > sz - 1e-9],
        "behind": list(behind.values()),
        "behind_traded": any(oid in traded for oid in behind),
        "trades": [[clock(ns), px, round(sz, 3)] for ns, px, sz in at.rows()],
        "map": sorted(runs),
    }


def matches_readme(run: dict) -> None:
    printed = (ROOT / "README.md").read_text(encoding="utf-8")
    for line in (f"{sum(run['ahead']):.2f} SOL ahead at the first block close while resting",
                 f"filled {run['size']:.2f} SOL at {run['price']} in block"):
        assert line in printed, f"README.md does not print: {line}"


def num(x: float) -> str:
    return f"{x:.2f}".rstrip("0").rstrip(".")


class Clock:
    """Turns recorded seconds into animation time, and writes the animations."""

    def __init__(self, run: dict, clip: Clip) -> None:
        self.end = run["end"]
        self.legs = []  # (recorded from, to, animation from, to, label)
        since, now = 0.0, HOLD_START
        for until, speed, label in clip.pace:
            until = self.end if until is None else until
            self.legs.append((since, until, now, now + (until - since) / speed, label))
            since, now = until, self.legs[-1][3]
        self.done = now
        self.total = now + HOLD_END

    def at(self, t: float) -> float:
        since, until, a, b, _ = next(leg for leg in self.legs if t <= leg[1] or leg is self.legs[-1])
        return a + (t - since) * (b - a) / (until - since)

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
        times = [t for t, _ in frames]
        assert times == sorted(times) and times[-1] <= self.total, "a browser ignores keyTimes out of order"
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


def heatmap(run: dict, clip: Clip) -> str:
    """The resting size at each price over time, as one path per shade."""
    x = lambda t: LEFT + (MAP_RIGHT - LEFT) * t / run["end"]
    rows, ROW = round((clip.px_hi - clip.px_lo) / clip.tick) + 1, clip.row
    paths = {}
    for row, side, shade, since, until in run["map"]:
        y, w = MAP_TOP + (rows - 1 - row) * ROW, num(x(until) - x(since))
        paths.setdefault((side, shade), []).append(f"M{num(x(since))} {y}h{w}v{ROW - 1}h-{w}z")
    out = "".join(
        f'<path class="{side[0]}" opacity="{OPACITY[shade]}" d="{"".join(d)}"/>\n'
        for (side, shade), d in sorted(paths.items())
    )
    for t, px, sz in run["trades"]:
        y = MAP_TOP + (rows - 1 - round((px - clip.px_lo) / clip.tick)) * ROW + (ROW - 1) / 2
        out += f'<circle class="t" cx="{num(min(x(t), MAP_RIGHT - 4))}" cy="{num(y)}" r="{4 if sz >= 1 else 2.5}" stroke="#101826"/>'
    return out


def sol_words(run: dict, clock: Clock) -> list:
    """The captions of the SOL picture, checked against what happened."""
    leaves = [clock.at(t) for t, *_ in run["steps"][1:]]
    # From when nobody is behind you any more: they all canceled, none traded.
    alone = clock.at(max(b for _, _, b in run["behind"]))
    settled = leaves[-2] + 0.6
    assert settled < alone < leaves[-1] and not run["behind_traded"] and len(run["traded"]) == 1
    return [
        (0, f"You bid for {run['size']:g} SOL. {len(run['ahead'])} orders are ahead."),
        (leaves[0], "The orders ahead start to cancel."),
        (settled, "One small order left. Others line up."),
        (alone, "The others behind you give up."),
        (leaves[-1], "It trades. You are first in line."),
        (clock.done, f"Filled after {run['end']:.1f} s, as the price fell."),
    ]


def sp500_words(run: dict, clock: Clock) -> list:
    """The captions of the SP500 picture, checked against what happened."""
    steps, ahead = run["steps"], run["ahead"]
    big = ahead.index(max(ahead))
    big_gone = next(t for t, left, _ in steps if big not in left)
    mine = round((run["price"] - SP500.px_lo) / SP500.tick)
    drop = min(since for row, side, _, since, _ in run["map"] if side == "ask" and row < mine)
    alone = next(t for t, left, _ in steps if len(left) == 1)
    assert steps[1][0] < big_gone < drop < alone < steps[-1][0]
    assert not run["traded"]
    return [
        (0, f"You offer {run['size']:g} SP500. {len(ahead)} orders are ahead."),
        (clock.at(steps[1][0]), "The orders ahead start to cancel."),
        (clock.at(big_gone), "The biggest one cancels too."),
        (clock.at(drop), "The price drops. You keep your place."),
        (clock.at(alone), "One small order left ahead of you."),
        (clock.at(steps[-1][0]), "It cancels. You are first in line."),
        (clock.done, f"Filled after {run['end']:.1f} s, as the price rose."),
        (clock.done + 2.2, f"Of {sum(ahead):.2f} ahead, only {run['hit']:.3f} traded."),
    ]


def draw(run: dict, clip: Clip) -> str:
    clock = Clock(run, clip)
    rows, ROW = round((clip.px_hi - clip.px_lo) / clip.tick) + 1, clip.row
    colour = clip.side[0]
    bottom = MAP_TOP + rows * ROW
    mine = MAP_TOP + (rows - 1 - round((run["price"] - clip.px_lo) / clip.tick)) * ROW + (ROW - 1) / 2
    ahead, total = run["ahead"], sum(run["ahead"])
    room = LANE_W - GAP * len(ahead)
    width = [max(8.0, room * sz / total) for sz in ahead]
    steps = run["steps"]
    when = [clock.at(t) for t, *_ in steps]
    filled = clock.done

    def lane_x(left):
        """Where each order still ahead starts, and where yours does."""
        pos, at = {}, float(LEFT)
        for n in left:
            pos[n] = at
            at += width[n] + GAP
        return pos, at

    def block(n, x, extra="", cls=colour):
        sz = ahead[n]
        label = (f'<text class="n" x="{num(x + width[n] / 2)}" y="{LANE_Y + 33}" font-size="{19 if width[n] > 70 else 15}" '
                 f'text-anchor="middle" style="fill:#0B1F1A" font-weight="600">{sz:.2f}</text>') if width[n] > 50 else ""
        return (f'<g>{extra}<rect class="{cls}" x="{num(x)}" y="{LANE_Y}" width="{num(width[n])}" '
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

    start_pos, start_end = lane_x(range(len(ahead)))
    # An order leaves, then the rest close the gap, before the next one leaves.
    fade_s = 0.2
    gaps = [b - a for a, b in zip(when[1:], when[2:] + [clock.total])]
    closing = [(t + min(fade_s, gap * 0.3), t + min(fade_s + 0.35, gap * 0.9)) for t, gap in zip(when[1:], gaps)]

    # The queue: each order ahead slides forward as others leave, then leaves.
    live = []
    for n in range(len(ahead)):
        frames, leaves = [(0, "0 0")], None
        here = start_pos[n]
        for (_, left, _), t, (go, there) in zip(steps[1:], when[1:], closing):
            if n not in left:
                leaves = t
                break
            to = lane_x(left)[0][n]
            if to != here:
                frames += [(go, f"{num(here - start_pos[n])} 0"),
                           (there, f"{num(to - start_pos[n])} 0")]
                here = to
        move = clock.slide(frames + [(clock.total, frames[-1][1])]) if len(frames) > 1 else ""
        fade = clock.ramp("opacity", [(0, 1), (leaves, 1), (leaves + fade_s, 0), (clock.total, 0)])
        traded = f'<g opacity="0">{clock.show(leaves - 0.25, leaves + fade_s)}{block(n, start_pos[n], cls="t")}</g>' \
            if n in run["traded"] else ""
        live.append(f"<g>{fade}{block(n, start_pos[n], move)}{traded}</g>")
    frames, here = [(0, f"{num(start_end)} 0")], start_end
    for (_, left, _), (go, there) in zip(steps[1:], closing):
        to = lane_x(left)[1]
        frames += [(go, f"{num(here)} 0"), (there, f"{num(to)} 0")]
        here = to
    # Yours drifts while it waits and jumps when it fills.
    drift = [(filled * k / 14, "0 0" if k % 2 == 0 else "0 -5") for k in range(15)]
    jump = [(filled + 0.18, "0 -16"), (filled + 0.36, "0 0"), (filled + 0.5, "0 -7"), (filled + 0.64, "0 0"), (clock.total, "0 0")]
    # The orders behind yours: where each starts depends on everyone in front.
    marks = sorted({t for sz, a, b in run["behind"] for t in (a, b) if t is not None} | {t for t, *_ in steps})
    pack = {}
    for t in marks:
        x = lane_x(next(left for since, left, _ in reversed(steps) if since <= t))[1] + GHOST_W
        for n, (sz, a, b) in enumerate(run["behind"]):
            if a <= t and (b is None or t < b):
                pack.setdefault(n, []).append((clock.at(t), x))
                x += max(5.0, room * sz / total) + GAP
    for n, moves in pack.items():
        sz, a, b = run["behind"][n]
        w, moves = max(5.0, room * sz / total), [m for i, m in enumerate(moves) if i == 0 or m[1] != moves[i - 1][1]]
        slide = clock.slide([(t, f"{num(x)} 0") for t, x in clock.steps(moves, 0.12)]) if len(moves) > 1 else ""
        at = f' transform="translate({num(moves[0][1])} 0)"'
        live.append(f'<g opacity="0">{clock.show(clock.at(a), clock.at(b) if b is not None else None)}<g{at}>{slide}'
                    f'<rect class="{colour}" opacity=".38" y="{LANE_Y + 6}" width="{num(w)}" height="{LANE_H - 12}" rx="4"/></g></g>')
    live.append(ghost(clock.slide(frames + [(clock.total, f"{num(here)} 0")]), clock.slide(drift + jump)))
    live.append(f'<g opacity="0">{clock.show(filled)}<rect x="110" y="{LANE_Y + 3}" width="338" height="46" rx="23" class="t"/>'
                f'<text x="279" y="{LANE_Y + 34}" font-size="22" font-weight="700" text-anchor="middle" style="fill:#231A00">'
                f'Filled {run["size"]:g} {clip.unit} at {run["price"]}</text></g>')

    # Captions and the counter.
    words = (sp500_words if clip is SP500 else sol_words)(run, clock)
    until = [t for t, _ in words[1:]] + [None]
    live += [caption(text, clock.show(a, b)) for (a, text), b in zip(words, until)]
    for i, (_, _, waiting) in enumerate(steps):
        live.append(counter(waiting, clock.show(when[i] if i else 0, when[i + 1] if i + 1 < len(steps) else None)))
    # Pace, stated on the picture.
    pace = lambda text, a, b: (f'<text class="q" x="{MAP_RIGHT}" y="{MAP_TOP - 12}" font-size="17" text-anchor="end" opacity="0">'
                               f"{clock.show(a, b)}{text}</text>")
    live += [pace(label, a, b) for _, _, a, b, label in clock.legs]
    # Reveal of the map.
    span = MAP_RIGHT - LEFT
    sweep = [(0, 0), (HOLD_START, 0), *((b, num(span * t / clock.end)) for _, t, _, b, _ in clock.legs), (clock.total, span)]
    head = [(t, num(LEFT + float(w))) for t, w in sweep]
    reveal = (f'<clipPath id="r"><rect x="{LEFT}" y="{MAP_TOP - 6}" height="{rows * ROW + 12}" width="{span}">'
              f'{clock.ramp("width", sweep)}</rect></clipPath>')
    line = (f'<path stroke="#CDE4FB" stroke-width="3" d="M{LEFT} {num(mine)}H{MAP_RIGHT}"/>')
    live.append('<use href="#m" opacity=".22"/>')  # the recording still to play
    live.append(f'<g clip-path="url(#r)"><use href="#m"/>{line}</g>')
    live.append(f'<rect y="{MAP_TOP - 4}" width="2" height="{rows * ROW + 8}" x="{MAP_RIGHT}" fill="#E8EEF7">{clock.ramp("x", head)}</rect>')

    x = lambda t: LEFT + span * t / clock.end
    for t, px, sz in run["trades"]:
        if sz < 1:
            continue
        y = MAP_TOP + (rows - 1 - round((px - clip.px_lo) / clip.tick)) * ROW + (ROW - 1) / 2
        live.append(f'<circle cx="{num(min(x(t), MAP_RIGHT - 4))}" cy="{num(y)}" r="4" fill="none" stroke="#FFC94D" stroke-width="3" opacity="0">'
                    f'{clock.pulse("opacity", clock.at(t), 0, 1, 0.6)}'
                    f'{clock.ramp("r", [(0, 4), (clock.at(t), 4), (clock.at(t) + 0.6, 20), (clock.total, 20)])}</circle>')
    ride = [(t, f"{num(LEFT + float(w))} {num(mine)}") for t, w in sweep]
    live.append(ghost(clock.slide(ride), "", "translate(-17 -20) scale(.13)"))

    # Shown instead when the reader asks for less motion.
    still = [block(n, start_pos[n]) for n in range(len(ahead))]
    still.append(ghost().replace("<g>", f'<g transform="translate({num(start_end)} 0)">', 1))
    still += [caption(f"{run['size']:g} {clip.unit} {'bid' if clip.side == 'bid' else 'offered'} at {run['price']}: filled after {run['end']:.1f} s"),
              counter(total), f'<use href="#m"/>{line}']

    frame = [
        f'<rect width="{W}" height="{H}" rx="14" fill="#101826"/>',
        f'<text class="q" x="{LEFT}" y="{LANE_Y - 28}" font-size="17">Front of the queue at {run["price"]}</text>',
        f'<text class="q" x="{RIGHT}" y="{LANE_Y - 38}" font-size="17" text-anchor="end">{clip.unit} ahead of you</text>',
        f'<text class="q" x="{LEFT}" y="{MAP_TOP - 12}" font-size="17">The book around it: '
        f'<tspan class="b">bids</tspan> and <tspan class="a">asks</tspan>, <tspan class="t">trades</tspan></text>',
        f'<text class="g n" x="{MAP_RIGHT + 20}" y="{num(mine + 6)}" font-size="17" font-weight="700">{run["price"]}</text>',
        f'<text class="q" x="{LEFT}" y="{bottom + 24}" font-size="16">{clip.footer}</text>',
    ]
    title = (f"A simulated {'bid' if clip.side == 'bid' else 'offer'} for {run['size']:g} {clip.unit} at {run['price']} joins a recorded Hyperliquid queue behind "
             f"{total:.2f} {clip.unit} and fills {run['end']:.1f} seconds later")
    nl = "\n"
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" role="img" aria-label="{title}">\n'
            f"<!-- Written by scripts/make_hero.py. Do not edit. -->\n<style>{STYLE}</style>\n"
            f'<defs>{reveal}<g id="m">{heatmap(run, clip)}</g></defs>\n{nl.join(frame)}\n'
            f'<g id="live">\n{nl.join(live)}\n</g>\n<g id="still">\n{nl.join(still)}\n</g>\n</svg>\n')


def main() -> int:
    if sys.argv[1:2] == ["--private"]:
        clip, run = SP500, json.loads(Path(sys.argv[2]).read_text(encoding="utf-8"))
    else:
        clip = SOL
        run = record(clip, hyperghost.NodeReplay(**hyperghost.node_fixture_paths()))
        matches_readme(run)
    svg, out = draw(run, clip), ROOT / clip.out
    if "--check" in sys.argv[1:]:
        if out.read_text(encoding="utf-8") != svg:
            print(f"{clip.out} is out of date: run scripts/make_hero.py")
            return 1
        print(f"{clip.out} matches the replay")
        return 0
    out.write_text(svg, encoding="utf-8", newline="\n")
    print(f"wrote {clip.out}, {len(svg) // 1024} KB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
