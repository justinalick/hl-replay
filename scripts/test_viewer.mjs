// Exercise the actual viewer functions with only the DOM calls they use.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const labels = [];
const ctx = {
  setTransform() {}, clearRect() {}, fillRect() {}, beginPath() {}, moveTo() {},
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
};
const spread = {};
const elements = { tape, spread, ladder: { getContext: () => ctx, clientWidth: 600, clientHeight: 660 } };
const document = {
  getElementById: id => elements[id] ?? { classList: { toggle() {} } },
  createElement: () => ({ append(...children) { this.children = children; } }),
};
const source = readFileSync(new URL("../viewer/viewer.js", import.meta.url), "utf8");
const viewer = runInNewContext(source + `
  ({ load(data) { clip = data; reset(); }, applyBlock, draw, fmtPx, fmtSz, updateText })
`, {
  document, performance, window: {}, matchMedia: () => ({ matches: true }),
  getComputedStyle: () => ({ getPropertyValue: () => "" }),
  fetch: () => new Promise(() => {}), // Supply synthetic clips directly.
});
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
