// Exercise the actual viewer functions with only the DOM calls they use.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const labels = [];
let paints = 0;
const ctx = {
  setTransform() {}, clearRect() { paints++; }, fillRect() {}, beginPath() {}, moveTo() {},
  lineTo() {}, stroke() {}, measureText() { return { width: 10 }; },
  fillText(text, x, _y, maxWidth) {
    labels.push(text);
    const width = Math.min(text.length * 8, maxWidth ?? Infinity);
    const left = this.textAlign === "right" ? x - width : x;
    assert.ok(left >= 0 && left + width <= elements.ladder.clientWidth, text);
  },
};
const tape = {
  children: [],
  replaceChildren() { this.children = []; },
  prepend(item) { this.children.unshift(item); },
  get lastChild() { return { remove: () => this.children.pop() }; },
};
const spread = {};
const elements = { tape, spread, ladder: { getContext: () => ctx, clientWidth: 600, clientHeight: 660 } };
const document = {
  // One object per id, so a test can read what the page was told to show.
  getElementById: id => (elements[id] ??= {
    setAttribute() {}, classList: { toggle(name, on) { this[name] = on; } },
  }),
  createElement: () => ({ append(...children) { this.children = children; } }),
};
const source = readFileSync(new URL("../viewer/viewer.js", import.meta.url), "utf8");
// A viewer for a reader who asked for reduced motion, or one who did not.
const open = (reduceMotion, performance = globalThis.performance) => runInNewContext(source + `
  ({ load(data) { clip = data; reset(); }, applyBlock, draw, flashes, FLASH_MS, fmtPx, fmtSz, fmtTime, updateText, seek, stepOnce })
`, {
  document, performance, window: {}, matchMedia: () => ({ matches: reduceMotion }),
  getComputedStyle: () => ({ getPropertyValue: () => "" }),
  fetch: () => new Promise(() => {}), // Supply synthetic clips directly.
});
const viewer = open(true);
const max = Number.MAX_SAFE_INTEGER;
const data = {
  px_base: 0, px_decimals: 0, sz_decimals: 0, t0_ns: 0,
  init: { bids: [[-2, 1, 1]], asks: [[max, max, 1]] },
  blocks: { t_ms: [0], end: [3] },
  ev: { side: [1, 1, 1], px: [max, max, max], kind: [5, 0, 5], d: [-max, 2, -2], class: [3, 1, 3] },
};
viewer.load(data);
viewer.draw();
assert.ok(labels.includes("spread 9007199254740993"), labels.join(", "));
elements.ladder.clientWidth = 150;
viewer.draw();
viewer.updateText();
assert.match(spread.textContent, /ask 9007199254740991/);
viewer.applyBlock(0, true);
assert.equal(tape.children[0].children[1].textContent, "9007199254740993");
viewer.updateText();
assert.doesNotMatch(spread.textContent, /9007199254740991/);
viewer.load({ ...data, px_base: 10, px_decimals: 3, sz_decimals: 5 });
assert.equal(viewer.fmtPx(-11), "-0.001");
assert.equal(viewer.fmtSz(1), "0.00001");
assert.equal(viewer.fmtSz(max), "90071992547.40991");

// The counts under the ladder, and which of the three are lit.
const phases = ["maker", "cancel", "taker"];
const shown = () => ({
  counts: phases.map(p => Number(elements["n-" + p].textContent)),
  lit: phases.map(p => Boolean(elements["ph-" + p].classList.on)),
});
// The tape from its oldest row to its newest.
const rows = () => tape.children
  .map(li => `${li.title} ${li.children[0].textContent} x ${li.children[1].textContent}`)
  .reverse();
const KIND = { ADD: 0, FILL: 1, RESIZE: 2, CANCEL: 3, SYSCANCEL: 4, FILLREMOVE: 5, REMOVE: 6 };
const CLASS = { LEAD: 0, MAKER: 1, CANCEL: 2, TAKER: 3 };
// A clip from its opening levels and blocks of [side, price, kind, size change, class] events.
function clipOf(init, blocks) {
  const ev = { side: [], px: [], kind: [], d: [], class: [] };
  const end = [];
  for (const block of blocks) {
    for (const [side, px, kind, d, cls] of block) {
      ev.side.push(side); ev.px.push(px); ev.kind.push(kind); ev.d.push(d); ev.class.push(cls);
    }
    end.push(ev.kind.length);
  }
  return {
    px_base: 100, px_decimals: 0, sz_decimals: 0, t0_ns: 0, init,
    blocks: { t_ms: end.map((_, i) => i * 100), end }, ev,
  };
}
const bundled = JSON.parse(readFileSync(new URL("../viewer/clip.json", import.meta.url), "utf8"));
const blocks = bundled.blocks.end.length;

// A swept row stays visible only during the flash. Even prices beyond
// the displayed rows must expire, including orders removed by a cancel.
let wallTime = 0;
const sweep = open(false, { now: () => wallTime });
sweep.load(clipOf({
  bids: [[-1, 1, 1], [-2, 1, 1]],
  asks: Array.from({ length: 18 }, (_, i) => [i + 1, 1, 1]),
}, [[
  [0, -1, KIND.CANCEL, -1, CLASS.CANCEL],
  [0, -2, KIND.FILLREMOVE, -1, CLASS.TAKER],
  [1, 1, KIND.FILLREMOVE, -1, CLASS.TAKER],
  [1, 18, KIND.FILLREMOVE, -1, CLASS.TAKER],
  [1, 19, KIND.ADD, 1, CLASS.MAKER],
], [
  [1, 18, KIND.ADD, 1, CLASS.MAKER],
]]));
sweep.stepOnce();
wallTime = sweep.FLASH_MS - 1;
labels.length = 0;
sweep.draw();
assert.ok(labels.includes("101") && !labels.includes("117"));
assert.equal(sweep.flashes.size, 5);
wallTime += 2;
labels.length = 0;
sweep.draw();
assert.ok(!labels.includes("101") && labels.includes("117"), "restore row 17 on the first expired frame");
assert.equal(sweep.flashes.size, 0, "expire offscreen and canceled rows");

// If the page skipped frames, an expired fill must not suppress a new add.
sweep.seek(1);
wallTime += sweep.FLASH_MS + 1;
sweep.stepOnce();
sweep.draw();
assert.equal(sweep.flashes.get("1:18")?.kind, "add");

// The exchange runs TWAP slices and scheduled cancels at the head of a block
// (Class::Lead in src/event.rs). A slice's fills are fills and a scheduled
// cancel is a cancel, whatever else the block holds.
viewer.load(clipOf({ bids: [[-1, 5, 2], [-2, 5, 1]], asks: [[1, 5, 2]] }, [[
  [1, 1, KIND.FILL, -2, CLASS.LEAD], [1, 1, KIND.FILLREMOVE, 0, CLASS.LEAD],
  [0, -2, KIND.CANCEL, -5, CLASS.LEAD],
  [0, -1, KIND.ADD, 1, CLASS.MAKER],
  [0, -1, KIND.CANCEL, -1, CLASS.CANCEL],
  [1, 1, KIND.FILL, -1, CLASS.TAKER],
], [
  [1, 1, KIND.FILL, -1, CLASS.LEAD],
]]));
viewer.applyBlock(0, true);
assert.deepEqual(shown(), { counts: [1, 2, 3], lit: [true, true, true] });
viewer.applyBlock(1, true);
assert.deepEqual(shown(), { counts: [0, 0, 1], lit: [false, false, true] });
// On the bundled minute: a block with a trade lights "Takers and fills", and
// "Cancels" is lit only where an order left or shrank without trading.
viewer.load(bundled);
for (let b = 0, start = 0; b < blocks; start = bundled.blocks.end[b++]) {
  tape.replaceChildren();
  viewer.applyBlock(b, true);
  const kinds = bundled.ev.kind.slice(start, bundled.blocks.end[b]);
  const { lit } = shown();
  if (tape.children.length) assert.ok(lit[2], `block ${b + 1} trades with no fill counted`);
  if (lit[1]) {
    assert.ok(kinds.some(k => k !== KIND.ADD && k !== KIND.FILL && k !== KIND.FILLREMOVE),
      `block ${b + 1} counts cancels it does not have`);
  }
}

// Back at the start no block has run, so no count of the last one may stay.
viewer.seek(40);
assert.notDeepEqual(shown().counts, [0, 0, 0]);
viewer.seek(0);
assert.deepEqual(shown(), { counts: [0, 0, 0], lit: [false, false, false] });

// The tape keeps the order the prices traded in. In the first block a TWAP
// slice sells into the best bid, a post-only bid comes to rest above it and a
// taker sells into that one: the better price traded last. In the second a
// sell falls between two buys.
viewer.load(clipOf({ bids: [[-5, 5, 1]], asks: [[9, 5, 1]] }, [[
  [0, -5, KIND.FILL, -1, CLASS.LEAD],
  [0, 5, KIND.ADD, 3, CLASS.MAKER],
  [0, 5, KIND.FILL, -1, CLASS.TAKER],
], [
  [1, 9, KIND.FILL, -1, CLASS.TAKER], [0, 5, KIND.FILL, -1, CLASS.TAKER],
  [1, 8, KIND.ADD, 2, CLASS.TAKER], [1, 8, KIND.FILL, -1, CLASS.TAKER],
]]));
viewer.applyBlock(0, true);
assert.deepEqual(rows(), ["00:00:00.000 sell 95 x 1", "00:00:00.000 sell 105 x 1"]);
viewer.applyBlock(1, true);
assert.deepEqual(rows().slice(2), [
  "00:00:00.100 buy 109 x 1", "00:00:00.100 sell 105 x 1", "00:00:00.100 buy 108 x 1",
]);

// The tape is the last trades before the position, whichever way the reader
// came: stepping forward, stepping back or dragging the scrubber.
const forward = [[]];
viewer.load(bundled);
for (let k = 1; k <= blocks; k++) {
  viewer.stepOnce();
  forward.push(rows());
}
assert.equal(forward[blocks].length, 40, "the bundled minute fills the tape");
for (let k = blocks; k >= 0; k--) {
  viewer.seek(k);
  assert.deepEqual(rows(), forward[k], `tape at block ${k}`);
}
// For a reader who sees motion, only the last block's trades arrive lit.
const moving = open(false);
moving.load(bundled);
for (let k = 1; k <= blocks; k++) {
  moving.seek(k);
  const now = moving.fmtTime(bundled.blocks.t_ms[k - 1]);
  for (const li of tape.children) {
    assert.equal(li.className.endsWith(" new"), li.title.startsWith(now), `${li.title} at block ${k}`);
  }
}

// Once the ladder is still, frames should leave the canvas alone. A
// resize, seek, or step (even a resize-only order event) must repaint it.
viewer.load(clipOf({ bids: [[-1, 2, 1]], asks: [] }, [[
  [0, -1, KIND.RESIZE, -1, CLASS.MAKER],
]]));
viewer.draw();
paints = 0;
for (let i = 0; i < 10; i++) viewer.draw();
assert.equal(paints, 0, "no idle repaints");
elements.ladder.clientWidth++;
viewer.draw();
assert.equal(paints, 1);
viewer.stepOnce();
viewer.draw();
assert.equal(paints, 2);
viewer.seek(0);
viewer.draw();
assert.equal(paints, 3);
viewer.draw();
assert.equal(paints, 3);
