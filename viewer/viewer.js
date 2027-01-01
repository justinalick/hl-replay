// Plays viewer/clip.json, written by `cargo run --example viewer_clip`.
// The clip holds the book's levels at the start and, for every event, its
// side, price, size change and kind (src/clip.rs). This file rebuilds the
// levels from those deltas; tests/viewer_clip.rs checks the same decoding
// against the engine after every block.

const FORMAT = 1;
const KIND = { ADD: 0, FILL: 1, RESIZE: 2, CANCEL: 3, SYSCANCEL: 4, FILLREMOVE: 5, REMOVE: 6 };
const COUNT_DELTA = [1, 0, 0, -1, -1, -1, -1];
const CLASS = { LEAD: 0, MAKER: 1, CANCEL: 2, TAKER: 3 };
const ROWS_PER_SIDE = 16;
const FLASH_MS = 700;
const TAPE_ROWS = 40;

const $ = (id) => document.getElementById(id);
const css = getComputedStyle(document.documentElement);
const color = (name) => css.getPropertyValue(name).trim();
const C = {
  ink: color("--ink"), muted: color("--muted"), rule: color("--rule"), panel: color("--panel"),
  bid: color("--bid"), ask: color("--ask"), fill: color("--fill"), cancel: color("--cancel"),
};
const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;

let clip, book, nextBlock, clock, playing = false, speed = 1, lastFrame = 0;
// Flashes keyed by "side:px": { kind, at } where `at` is wall time.
const flashes = new Map();

// Format integer ticks/lots directly. A spread or a block's total fills
// can exceed the safe Number range even when each input is exact.
function decimal(units, places) {
  const digits = String(units);
  if (!places) return digits;
  const sign = digits.startsWith("-") ? "-" : "";
  const value = digits.slice(sign.length).padStart(places + 1, "0");
  return sign + value.slice(0, -places) + "." + value.slice(-places);
}
function fmtPx(p) { return decimal(p + clip.px_base, clip.px_decimals); }
function fmtSz(s) { return decimal(s, clip.sz_decimals); }
function fmtTime(ms) {
  const d = new Date(Number(BigInt(clip.t0_ns) / 1000000n) + ms);
  return d.toISOString().slice(11, 23);
}

let ladderChanged = true;

function reset() {
  ladderChanged = true;
  book = [new Map(), new Map()];
  for (const [side, rows] of [[0, clip.init.bids], [1, clip.init.asks]]) {
    for (const [px, total, count] of rows) book[side].set(px, [total, count]);
  }
  nextBlock = 0;
  clock = 0;
  flashes.clear();
  $("tape").replaceChildren();
  showPhases([0, 0, 0, 0]);
}

// The counts under the ladder, by class, of the block shown last.
function showPhases(phase) {
  for (const [name, cls] of [["maker", CLASS.MAKER], ["cancel", CLASS.CANCEL], ["taker", CLASS.TAKER]]) {
    $("n-" + name).textContent = phase[cls];
    $("ph-" + name).classList.toggle("on", phase[cls] > 0);
  }
}

// Apply one block; when `show` is set, record flashes, the tape and phase counts.
function applyBlock(b, show) {
  ladderChanged = true;
  const ev = clip.ev;
  const start = b === 0 ? 0 : clip.blocks.end[b - 1];
  const end = clip.blocks.end[b];
  const phase = [0, 0, 0, 0];
  const now = performance.now();
  for (let i = start; i < end; i++) {
    const side = ev.side[i], px = ev.px[i], kind = ev.kind[i], d = ev.d[i];
    const levels = book[side];
    const level = levels.get(px) || [0, 0];
    level[0] += d;
    level[1] += COUNT_DELTA[kind];
    if (level[1] <= 0) levels.delete(px); else levels.set(px, level);
    if (!show) continue;
    const fill = kind === KIND.FILL || kind === KIND.FILLREMOVE;
    // What the exchange runs at the head of a block has no count of its own:
    // a TWAP slice's fills count as fills, a scheduled cancel as a cancel.
    const cls = ev.class[i];
    phase[cls !== CLASS.LEAD ? cls : fill ? CLASS.TAKER : CLASS.CANCEL]++;
    const key = side + ":" + px;
    if (fill) {
      flashes.set(key, { kind: "fill", at: now });
    } else if (kind === KIND.ADD) {
      const prior = flashes.get(key);
      if (prior?.kind !== "fill" || now - prior.at >= FLASH_MS) flashes.set(key, { kind: "add", at: now });
    } else if (kind !== KIND.RESIZE) {
      if (!flashes.has(key) || now - flashes.get(key).at > 50) flashes.set(key, { kind: "cancel", at: now });
    }
  }
  if (show) {
    showPhases(phase);
    addTrades(tradesOf(b), clip.blocks.t_ms[b], true);
  }
}

// The size traded at each price in a block, as "side:px" -> size, in the
// order the prices first traded.
function tradesOf(b) {
  const ev = clip.ev;
  const trades = new Map();
  for (let i = b === 0 ? 0 : clip.blocks.end[b - 1]; i < clip.blocks.end[b]; i++) {
    const kind = ev.kind[i], d = ev.d[i];
    if ((kind === KIND.FILL || kind === KIND.FILLREMOVE) && d < 0) {
      const key = ev.side[i] + ":" + ev.px[i];
      trades.set(key, (trades.get(key) ?? 0n) - BigInt(d));
    }
  }
  return trades;
}

// Put a block's trades on the tape. Rows marked `fresh` arrive lit.
function addTrades(trades, tMs, fresh) {
  const list = $("tape");
  // A filled ask is a buy by the taker, a filled bid a sell. One row for each
  // price, in the order the prices first traded, so the newest ends on top.
  for (const [key, size] of trades) {
    const [side, price] = key.split(":").map(Number);
    const li = document.createElement("li");
    li.className = (side === 1 ? "buy" : "sell") + (fresh && !reduceMotion ? " new" : "");
    li.title = fmtTime(tMs) + (side === 1 ? " buy" : " sell");
    const px = document.createElement("span"); px.className = "px"; px.textContent = fmtPx(price);
    const sz = document.createElement("span"); sz.className = "sz"; sz.textContent = fmtSz(size);
    li.append(px, sz);
    list.prepend(li);
  }
  while (list.children.length > TAPE_ROWS) list.lastChild.remove();
}

function seek(block) {
  reset();
  const target = Math.max(0, Math.min(block, clip.blocks.end.length));
  for (let b = 0; b < target - 1; b++) applyBlock(b, false);
  // The tape holds the last trades before the position, as it does when the
  // clip has played up to it. Only the last block's rows arrive lit.
  const older = [];
  for (let b = target - 2, rows = 0; b >= 0 && rows < TAPE_ROWS; b--) {
    const trades = tradesOf(b);
    rows += trades.size;
    older.unshift([trades, b]);
  }
  for (const [trades, b] of older) addTrades(trades, clip.blocks.t_ms[b], false);
  if (target > 0) applyBlock(target - 1, true);
  nextBlock = target;
  clock = target > 0 ? clip.blocks.t_ms[target - 1] : 0;
  updateText();
}

function updateText() {
  const n = clip.blocks.end.length;
  $("time").textContent = fmtTime(clock);
  $("block").textContent = `block ${nextBlock} of ${n}`;
  $("scrub").value = String(nextBlock);
  const bb = bestOf(0), ba = bestOf(1);
  if (bb !== undefined && ba !== undefined) {
    $("spread").textContent = `bid ${fmtPx(bb)}  ask ${fmtPx(ba)}`;
  } else {
    $("spread").textContent = "";
  }
}

function bestOf(side) {
  let best;
  for (const px of book[side].keys()) {
    if (best === undefined || (side === 0 ? px > best : px < best)) best = px;
  }
  return best;
}

// Best `n` levels of a side. Levels a taker just emptied stay on screen,
// at size zero, until their flash fades, so a sweep shows as a run of rows.
function topLevels(side, n) {
  const keys = new Set(book[side].keys());
  for (const [key, f] of flashes) {
    const [s, px] = key.split(":").map(Number);
    if (s === side && f.kind === "fill") keys.add(px);
  }
  return [...keys]
    .sort((a, b) => (side === 0 ? b - a : a - b))
    .slice(0, n)
    .map((px) => [px, book[side].get(px)?.[0] ?? 0]);
}

const canvas = $("ladder");
const ctx = canvas.getContext("2d");

let lastWidth, lastHeight, lastDpr;

function draw() {
  const dpr = window.devicePixelRatio || 1;
  const w = canvas.clientWidth, h = canvas.clientHeight;
  // Keep checking for resizes, but skip both sorts and the repaint when
  // the ladder is unchanged and there are no flashes left to fade.
  if (!ladderChanged && !flashes.size && w === lastWidth && h === lastHeight && dpr === lastDpr) return;
  ladderChanged = false;
  lastWidth = w;
  lastHeight = h;
  lastDpr = dpr;
  if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);

  // Expire even offscreen flashes before selecting rows. An expired fill
  // must not displace a resting level for one more frame.
  const now = performance.now();
  for (const [key, f] of flashes) {
    if (now - f.at >= FLASH_MS) flashes.delete(key);
  }
  const asks = topLevels(1, ROWS_PER_SIDE), bids = topLevels(0, ROWS_PER_SIDE);
  const rows = ROWS_PER_SIDE * 2 + 1;
  const rowH = h / rows;
  const priceW = Math.min(110, w * 0.26);
  const barMax = w - priceW - 12;
  const maxSz = Math.max(1, ...asks.map((l) => l[1]), ...bids.map((l) => l[1]));
  const scale = (s) => (Math.sqrt(s) / Math.sqrt(maxSz)) * barMax;
  ctx.font = `${Math.max(11, Math.min(14, rowH * 0.62))}px system-ui, sans-serif`;
  ctx.textBaseline = "middle";

  const row = (y, side, px, sz) => {
    const key = side + ":" + px;
    const f = flashes.get(key);
    if (f) {
      const age = now - f.at;
      const fade = reduceMotion ? 1 : 1 - age / FLASH_MS;
      if (f.kind === "fill") {
        // Trades light the whole row: a run of lit rows is a sweep.
        ctx.globalAlpha = 0.6 * fade;
        ctx.fillStyle = C.fill;
        ctx.fillRect(0, y + 1, w, rowH - 2);
      } else {
        // Adds and cancels are constant; mark them in a narrow strip only.
        ctx.globalAlpha = fade;
        ctx.fillStyle = f.kind === "add" ? (side === 0 ? C.bid : C.ask) : C.cancel;
        ctx.fillRect(0, y + 3, 4, rowH - 6);
      }
      ctx.globalAlpha = 1;
    }
    ctx.fillStyle = side === 0 ? C.bid : C.ask;
    ctx.globalAlpha = 0.85;
    if (sz > 0) ctx.fillRect(priceW + 6, y + 2, Math.max(1, scale(sz)), rowH - 4);
    ctx.globalAlpha = 1;
    ctx.fillStyle = C.ink;
    ctx.textAlign = "right";
    ctx.fillText(fmtPx(px), priceW - 8, y + rowH / 2, Math.max(1, priceW - 12));
    if (sz === 0) return; // a level a taker just emptied
    const label = fmtSz(sz);
    const end = priceW + 6 + scale(sz);
    if (end + 6 + ctx.measureText(label).width > w) {
      // No room after the bar: write the size inside its end.
      ctx.fillStyle = C.panel;
      ctx.textAlign = "right";
      ctx.fillText(label, end - 6, y + rowH / 2, Math.max(1, end - priceW - 12));
    } else {
      ctx.fillStyle = C.muted;
      ctx.textAlign = "left";
      ctx.fillText(label, end + 6, y + rowH / 2, Math.max(1, w - end - 6));
    }
  };

  // Asks: best ask just above the middle row, worse prices going up.
  asks.forEach(([px, sz], i) => row((ROWS_PER_SIDE - 1 - i) * rowH, 1, px, sz));
  const mid = ROWS_PER_SIDE * rowH;
  ctx.strokeStyle = C.rule;
  ctx.beginPath();
  ctx.moveTo(0, mid + rowH / 2);
  ctx.lineTo(w, mid + rowH / 2);
  ctx.stroke();
  const bb = bestOf(0), ba = bestOf(1);
  if (bb !== undefined && ba !== undefined) {
    ctx.fillStyle = C.muted;
    ctx.textAlign = "right";
    ctx.fillText(`spread ${decimal(BigInt(ba) - BigInt(bb), clip.px_decimals)}`, w - 8, mid + rowH / 2, Math.max(1, w - 16));
  }
  bids.forEach(([px, sz], i) => row((ROWS_PER_SIDE + 1 + i) * rowH, 0, px, sz));
}

function frame(t) {
  if (playing) {
    const dt = lastFrame ? Math.min(250, t - lastFrame) : 0;
    clock += dt * speed;
    const n = clip.blocks.end.length;
    let stepped = false;
    while (nextBlock < n && clip.blocks.t_ms[nextBlock] <= clock) {
      applyBlock(nextBlock, true);
      nextBlock++;
      stepped = true;
    }
    if (nextBlock >= n) setPlaying(false);
    if (stepped) updateText();
  }
  lastFrame = t;
  draw();
  requestAnimationFrame(frame);
}

function setPlaying(on) {
  playing = on;
  if (on && nextBlock >= clip.blocks.end.length) seek(0);
  $("play").textContent = on ? "Pause" : "Play";
  $("play").setAttribute("aria-pressed", String(on));
}

function stepOnce() {
  setPlaying(false);
  if (nextBlock < clip.blocks.end.length) {
    applyBlock(nextBlock, true);
    clock = clip.blocks.t_ms[nextBlock];
    nextBlock++;
    updateText();
  }
}

async function main() {
  try {
    const res = await fetch("clip.json");
    if (!res.ok) throw new Error(`clip.json: HTTP ${res.status}`);
    clip = await res.json();
    if (clip.format !== FORMAT) throw new Error(`clip format ${clip.format}, viewer expects ${FORMAT}`);
  } catch (e) {
    $("status").textContent = `The clip did not load (${e.message}). Reload the page to try again.`;
    return;
  }
  $("source").textContent = "Data: " + clip.source + ".";
  const n = clip.blocks.end.length;
  $("scrub").max = String(n);
  $("status").textContent = `${n} blocks and ${clip.ev.kind.length.toLocaleString("en-US")} book events over ${(clip.blocks.t_ms[n - 1] / 1000).toFixed(0)} seconds. Space plays or pauses; the arrow keys step a block.`;
  reset();
  updateText();

  $("play").addEventListener("click", () => setPlaying(!playing));
  $("step").addEventListener("click", stepOnce);
  $("scrub").addEventListener("input", (e) => seek(Number(e.target.value)));
  $("speed").addEventListener("change", (e) => { speed = Number(e.target.value); });
  document.addEventListener("keydown", (e) => {
    if (e.target.closest("input, select")) return;
    if (e.key === " ") { e.preventDefault(); setPlaying(!playing); }
    else if (e.key === "ArrowRight") { e.preventDefault(); stepOnce(); }
    else if (e.key === "ArrowLeft") { e.preventDefault(); setPlaying(false); seek(nextBlock - 1); }
  });
  requestAnimationFrame(frame);
}

main();
