"use strict";
const el = (id) => document.getElementById(id);
const fmt = (v, n = 2) =>
  Number.isFinite(v)
    ? v.toLocaleString("en-US", { maximumFractionDigits: n })
    : "—";
const clock = (t) => new Date(t).toISOString().slice(11, 23);
const color = (b) => (b ? "#50dfbc" : "#ff897c");
const request = async (url) => {
  const r = await fetch(url);
  if (!r.ok) throw Error("Tape unavailable");
  return r.json();
};
let tape = [],
  alerts = [],
  cursor = 0,
  focusTime = null,
  version = 0,
  replay = null,
  meta;
function cell(parent, tag, text, style = "") {
  const node = document.createElement(tag);
  node.textContent = text;
  node.className = style;
  parent.append(node);
  return node;
}
function line(parent, values, style = "", action = null) {
  const d = cell(parent, action ? "button" : "div", "", style);
  for (const value of values) cell(d, "span", value);
  if (action) d.onclick = action;
}
function canvas(id) {
  const c = el(id),
    w = c.clientWidth,
    h = c.clientHeight,
    s = devicePixelRatio;
  c.width = w * s;
  c.height = h * s;
  const ctx = c.getContext("2d");
  ctx.scale(s, s);
  ctx.font = "11px monospace";
  return { ctx, w: w - 84, h: h - 22 };
}
function validBook(row) {
  if (!row) return false;
  const { bids, asks } = row.data;
  return (
    +bids[0]?.[0] < +asks[0]?.[0] &&
    [bids, asks].every((levels, side) =>
      levels.every(
        ([p, q], i) =>
          +p > 0 &&
          +q > 0 &&
          (!i || (side ? +p > +levels[i - 1][0] : +p < +levels[i - 1][0])),
      ),
    )
  );
}
function draw(rows, end) {
  const start = end - Number(el("window").value) * 1000;
  const visible = rows.filter((r) => r.recv >= start && !r.data.bootstrap);
  const books = visible.filter((e) => e.kind === "book"),
    trades = visible.filter((e) => e.kind === "trade");
  const { ctx, w, h } = canvas("chart"),
    f = canvas("flow").ctx;
  let lo = Infinity,
    hi = -Infinity,
    peak = 1,
    maxTrade = 1;
  function price(p) {
    lo = Math.min(lo, +p);
    hi = Math.max(hi, +p);
  }
  for (const { data: d } of books.filter(validBook))
    for (const [p, q] of [...d.bids, ...d.asks]) {
      price(p);
      peak = Math.max(peak, p * q);
    }
  for (const { data: d } of trades) {
    price(d.px);
    maxTrade = Math.max(maxTrade, d.px * d.sz);
  }
  if (!isFinite(lo)) {
    ctx.fillStyle = "#98afc5";
    ctx.fillText("No observations in window", 20, 34);
    return;
  }
  const pad = (hi - lo) * 0.08 || hi * 0.0001;
  lo -= pad;
  hi += pad;
  const x = (t) => (w * (t - start)) / (end - start),
    y = (p) => ((hi - p) * h) / (hi - lo);
  ctx.fillStyle = "#89a2ba";
  ctx.strokeStyle = "#1c2e3e";
  for (let i = 0; i <= 6; i++) {
    const z = (h * i) / 6;
    ctx.fillText(fmt(hi - ((hi - lo) * i) / 6, 7), w + 6, z + 10);
    ctx.fillRect(0, z, w, 0.35);
  }
  for (let i = 0; i < Math.min(6, Math.floor(w / 65)); i++) {
    const t = start + (i * (end - start)) / Math.min(6, Math.floor(w / 65));
    ctx.fillText(clock(t).slice(0, 8), x(t), h + 16);
  }
  for (let i = 0; i < books.length; i++) {
    const b = books[i],
      right = Math.min(end, b.recv + 5000, books[i + 1]?.recv ?? end);
    if (!validBook(b)) continue;
    for (const side of ["bids", "asks"])
      for (const [p, q] of b.data[side]) {
        ctx.globalAlpha = 0.12 + 0.88 * Math.sqrt((p * q) / peak);
        ctx.fillStyle = color(side === "bids");
        ctx.fillRect(x(b.recv), y(p) - 1, Math.max(1, x(right) - x(b.recv)), 2);
      }
  }
  ctx.globalAlpha = 0.9;
  let cvd = 0,
    scale = 1;
  const points = [];
  for (const e of trades) {
    const d = e.data,
      b = d.side === "B",
      v = d.sz * d.px;
    ctx.fillStyle = color(b);
    ctx.beginPath();
    ctx.arc(
      x(e.recv),
      y(d.px),
      1 + 9 * Math.sqrt(v / maxTrade),
      0,
      2 * Math.PI,
    );
    ctx.fill();
    cvd += b ? v : -v;
    scale = Math.max(scale, Math.abs(cvd));
    points.push([x(e.recv), cvd]);
  }
  f.fillStyle = "#577189";
  f.fillRect(0, 42, w, 1);
  f.fillText(fmt(cvd, 0), w + 4, 42);
  f.strokeStyle = color(cvd >= 0);
  f.beginPath();
  f.moveTo(0, 42);
  for (const [a, v] of points) f.lineTo(a, 42 - (36 * v) / scale);
  f.stroke();
  if (focusTime !== null) {
    ctx.fillStyle = "#fff";
    ctx.fillRect(x(focusTime), 0, 1, h);
  }
}
let chartEnd = 0;
function render() {
  const end = replay ? replay.time : Date.now();
  chartEnd = end;
  const rows = replay ? tape.slice(0, replay.index + 1) : tape;
  const cutoff = focusTime ?? end;
  const current = rows.filter((e) => e.recv <= cutoff);
  let gap = current.length - 1;
  while (gap >= 0 && current[gap].kind !== "gap") gap--;
  const session = current.slice(gap + 1),
    rev = session.slice().reverse();
  const observed = rev.find((e) => e.kind === "book"),
    book = validBook(observed) ? observed : null,
    ctx = rev.find((e) => e.kind === "context");
  trackSnapshot(book);
  provenance(book, current[gap] ?? current.at(-1));
  const source =
    book?.data.source ??
    current[gap]?.data.source ??
    current.at(-1)?.data.source;
  const nodeLive = source === "node-live";
  // Older tapes captured only snapshots. Never report missing flow as zero.
  const noFlow =
    nodeLive &&
    book?.data.executions === undefined &&
    current.at(-1)?.kind !== "trade";

  const age = book ? (cutoff - book.recv) / 1000 : Infinity;
  const valid =
      age <= 5 &&
      (!nodeLive || (book.exchange_ms && cutoff - book.exchange_ms <= 5000)),
    b = book?.data,
    mid =
      b?.asks.length && b?.bids.length
        ? (+b.asks[0][0] + +b.bids[0][0]) / 2
        : NaN;
  const flow = rev.filter(
    (e) =>
      e.kind === "trade" &&
      !e.data.bootstrap &&
      cutoff - e.recv <= Number(el("window").value) * 1000,
  );
  const summary = el("stats");
  summary.replaceChildren();
  const context = ctx && cutoff - ctx.recv < 10000 ? ctx.data : {};
  for (const [k, v] of [
    ["Observed mid", fmt(mid, 7)],
    ["Spread · bp", fmt((10000 * (b?.asks[0]?.[0] - b?.bids[0]?.[0])) / mid)],
    ["Book age", book ? fmt(age, 1) + " s" : "—"],
    ["Open interest", fmt(+(context.openInterest ?? NaN))],
    ["Funding · bp", fmt((context.funding ?? NaN) * 10000, 4)],
    [
      "Flow · USD",
      noFlow
        ? "—"
        : fmt(
            flow.reduce(
              (s, e) =>
                s + e.data.px * e.data.sz * (e.data.side === "B" ? 1 : -1),
              0,
            ),
            0,
          ),
    ],
  ]) {
    const tile = cell(summary, "div", "");
    cell(tile, "small", k);
    cell(
      tile,
      "b",
      v,
      !valid && ["Observed mid", "Book age", "Spread · bp"].includes(k)
        ? "warn"
        : "",
    );
  }
  el("clock").textContent = new Date(cutoff)
    .toISOString()
    .replace("T", " ")
    .slice(0, 23);
  const table = el("book");
  table.replaceChildren();
  if (b)
    for (const side of ["asks", "bids"]) {
      const levels = b[side].slice(0, 10);
      if (side === "asks") levels.reverse();
      for (const [p, q] of levels)
        line(table, [p, q, fmt(p * q, 0)], side === "asks" ? "sell" : "buy");
    }
  const foot = new Map();
  el("trades").replaceChildren();
  el("foot").replaceChildren();
  for (const [i, e] of flow.entries()) {
    const d = e.data,
      v = d.px * d.sz,
      buy = d.side === "B";
    if (i < 60) {
      line(
        el("trades"),
        [clock(e.recv), d.px, fmt(v, 0)],
        buy ? "buy" : "sell",
      );
      if (d.maker_oid)
        el("trades").lastChild.title =
          "Maker " +
          d.maker_oid +
          " · size " +
          d.sz +
          " · block " +
          (d.block ?? d.index) +
          " · " +
          d.ns +
          " ns";
    }
    const p = foot.get(+d.px) || [0, 0];
    p[+buy] += v;
    foot.set(+d.px, p);
  }
  for (const [p, [s, a]] of [...foot].sort((a, b) => b[0] - a[0]).slice(0, 120))
    line(el("foot"), [p, fmt(s, 0), fmt(a, 0)], a > s ? "buy" : "sell");
  el("alerts").replaceChildren();
  for (const a of alerts
    .slice()
    .reverse()
    .filter((a) => a.recv <= cutoff && (!replay || a.seq <= rows.at(-1)?.seq))
    .slice(0, 80)) {
    line(el("alerts"), [clock(a.recv), a.coin, a.rule], "", () => {
      if (replay) replay.seek(a.seq);
      else {
        el("coin").value = a.coin;
        change();
      }
    });
    el("alerts").lastChild.title =
      (a.catchup ? "CATCH-UP · " : "") +
      Object.entries(a.values)
        .map(([k, v]) => k + " = " + fmt(v, 5))
        .join(" · ");
  }
  el("health").textContent =
    (valid ? "Book observed within 5s" : "STALE / NO CURRENT BOOK") +
    " · " +
    session.length +
    " buffered events · " +
    (source && !nodeLive ? "block" : "arrival") +
    " clock · bands expire after 5s" +
    (source ? "" : " · limited public depth") +
    (nodeLive && book?.exchange_ms
      ? " · node lag " + fmt((cutoff - book.exchange_ms) / 1000, 1) + " s"
      : "");
  if (book && !replay) {
    const ageMs = Date.now() - book.recv;
    const lag = book.exchange_ms == null ? null : book.recv - book.exchange_ms;
    el("health").textContent +=
      " · exchange age " +
      (lag === null ? "—" : fmt(ageMs + lag, 0) + " ms") +
      " · ingestion lag " +
      (lag === null ? "—" : fmt(lag, 0) + " ms") +
      " · receipt to display " +
      fmt(ageMs, 0) +
      " ms";
    if (lag > 5000 && book.data.source === "node-live")
      el("health").textContent += " · CATCH-UP";
  }
  for (const [stream, c] of Object.entries(
    b?.integrity ?? current[gap]?.data.integrity ?? {},
  )) {
    el("health").textContent +=
      " · " +
      stream +
      " expected " +
      c.expected +
      " received " +
      c.received +
      " missing " +
      c.missing +
      " duplicates " +
      c.duplicates;
  }
  draw(rows.slice(gapIndex(rows) + 1), end);
  el("flow").hidden = noFlow;
  if (noFlow) {
    el("trades").textContent = "No execution stream";
    el("foot").textContent = "No execution stream";
  }
}
function gapIndex(rows) {
  let i = rows.length - 1;
  while (i >= 0 && rows[i].kind !== "gap") i--;
  return i;
}
function clearMarket() {
  trackSnapshot(null);
  tape = [];
  alerts = [];
  focusTime = null;
  render();
  for (const id of ["stats", "clock", "book", "foot", "trades", "alerts"])
    el(id).replaceChildren();
  for (const id of ["chart", "flow"]) el(id).width = el(id).width;
  el("health").textContent = "Waiting for market data";
}
async function change() {
  trackSnapshot(null);
  dismiss();
  const token = ++version;
  cursor = 0;
  tape = [];
  alerts = [];
  focusTime = null;
  if (replay) return replay.load();
  clearMarket();
  el("mode").textContent = "LOADING";
  // The initial query loads history. After that present each new close
  // separately, even when one HTTP page contains a burst of blocks.
  let streaming = false,
    resume = null;
  async function poll() {
    if (token !== version) return;
    try {
      const data = await request(
        "/data?" +
          new URLSearchParams({ coin: el("coin").value, after: cursor }),
      );
      if (token !== version) return;
      for (const coin of data.coins) {
        if (!meta.coins.includes(coin)) {
          meta.coins.push(coin);
          cell(el("coin"), "option", coin);
        }
      }
      if (resume) {
        tape = resume;
        resume = null;
      }
      streaming ||= data.events.some((e) => e.data.source === "node-live");
      el("mode").textContent = "MONITOR";
      let start = 0;
      function publish(end) {
        tape = tape.concat(data.events.slice(start, end)).slice(-12000);
        start = end;
        cursor = tape.at(-1)?.seq || 0;
        alerts = streaming
          ? data.alerts.filter((a) => a.seq <= cursor)
          : data.alerts;
        render();
      }
      if (streaming && cursor) {
        for (let i = 0; i < data.events.length; i++) {
          if (data.events[i].kind === "trade") continue;
          await new Promise((resolve) => requestAnimationFrame(resolve));
          if (token !== version) return;
          publish(i + 1);
        }
      }
      if (start < data.events.length || !data.events.length)
        publish(data.events.length);
    } catch (e) {
      if (token !== version) return;
      // Clear the display, but resume the stream from the last rendered close.
      if (streaming && cursor) resume ??= tape;
      else cursor = 0;
      clearMarket();
      el("mode").textContent = "DISCONNECTED";
      el("health").textContent = String(e);
    }
    setTimeout(poll, streaming ? 45 : 800);
  }
  poll();
}
el("chart").onmousemove = (e) => {
  const ratio = Math.min(1, e.offsetX / (el("chart").clientWidth - 84));
  focusTime = chartEnd - (1 - ratio) * Number(el("window").value) * 1000;
  render();
};
el("chart").onmouseleave = () => {
  focusTime = null;
  render();
};
el("coin").onchange = change;
el("window").onchange = render;
window.onresize = () => {
  if (tape.length) render();
};
async function init() {
  meta = await request("/meta");
  for (const c of meta.coins) cell(el("coin"), "option", c);
  if (meta.mode === "replay") replay = player(meta);
  await change();
}
window.addEventListener("DOMContentLoaded", () =>
  init().catch((e) => (el("health").textContent = String(e))),
);

let inspection = 0,
  pinnedSeq = 0;
function dismiss() {
  pinnedSeq = 0;
  inspection++;
  el("inspector").hidden = true;
  el("orders").replaceChildren();
}
el("close").onclick = dismiss;
async function inspect(book) {
  pinnedSeq = book.seq;
  const token = ++inspection,
    live = book.data.source === "node-live";
  const parent = el("orders");
  el("inspector").hidden = false;
  el("pinned").textContent =
    "Pinned · " +
    book.coin +
    " · #" +
    book.seq +
    " · " +
    clock(book.recv) +
    " UTC";
  parent.textContent = "Loading…";
  try {
    const rows = await request("/orders?seq=" + book.seq);
    if (token !== inspection) return;
    parent.replaceChildren();
    line(
      parent,
      live
        ? ["Side", "Price", "Order ID", "Size", "Size ahead", "Place"]
        : [
            "Side",
            "Price",
            "Order ID",
            "Event",
            "Before → after",
            "Reason / class",
          ],
    );
    const places = new Map();
    for (const r of rows) {
      const key = r.side + "-" + r.px;
      places.set(key, (places.get(key) || 0) + 1);
      const detail = live
        ? [r.sz, r.ahead, places.get(key)]
        : [
            r.kind,
            (r.size_before ?? "—") + " → " + (r.size_after ?? "—"),
            r.remove_reason ?? r.class,
          ];
      line(
        parent,
        [r.side, r.px, r.oid, ...detail],
        r.side === "bid" ? "buy" : "sell",
      );
    }
    parent.scrollTop = 0;
  } catch (e) {
    if (token === inspection) parent.textContent = String(e);
  }
}
function provenance(book, boundary) {
  if (book && pinnedSeq > book.seq) dismiss();
  const d = book?.data ?? boundary?.data,
    source = d?.source;
  const live = source === "node-live";
  el("source").textContent =
    "UTC · " + (source ? source.toUpperCase() + " L4" : "PUBLIC L2");
  el("native").hidden = !source;
  el("inspect").hidden = !book;
  if (!book || !source) {
    dismiss();
    el("origin").textContent = d?.reason ?? "Waiting for first block close";
    return;
  }
  el("inspect").textContent = live ? "Inspect queue" : "Inspect changes";
  el("inspect").onclick = () => inspect(book);
  el("origin").textContent = live
    ? "Block " +
      d.block +
      " · verified at " +
      d.verified_at +
      " · " +
      d.orders +
      " visible orders · " +
      (d.executions === undefined
        ? "executions unavailable"
        : d.executions + " executions this block")
    : (source === "oxford"
        ? "Oxford block index " + d.index
        : "Block " + d.block + " · verified through " + d.verified_to) +
      " · " +
      d.resting +
      " resting · " +
      d.changes +
      " changes · block time";
}

let selectedBook,
  analysisToken = 0,
  analyzed = 0;
function trackSnapshot(book) {
  const switched = selectedBook?.coin !== book?.coin;
  selectedBook = book;
  if (switched || !book || book.seq < analyzed) {
    analysisToken++;
    analyzed = 0;
    el("analysis").replaceChildren();
  }
}
el("sweep").onsubmit = async (event) => {
  event.preventDefault();
  const panel = el("analysis"),
    token = ++analysisToken;
  panel.replaceChildren();
  if (!selectedBook) {
    panel.textContent = "No displayed book.";
    return;
  }
  analyzed = selectedBook.seq;
  const query = new URLSearchParams({
    seq: analyzed,
    side: el("direction").value,
    quantity: el("quantity").value,
  });
  panel.textContent = "Reading tape…";
  try {
    const data = await request("/analysis?" + query);
    if (token !== analysisToken) return;
    const s = data.sweep;
    panel.replaceChildren();
    cell(panel, "strong", s.coin + " · #" + data.seq);
    cell(
      panel,
      "div",
      new Date(s.decision_ms).toISOString() +
        " · " +
        data.clock +
        " · pinned book · visible levels only · before fees and impact",
    );
    cell(
      panel,
      "div",
      s.side +
        " " +
        fmt(s.quantity, 8) +
        " · filled " +
        fmt(s.filled, 8) +
        " · unfilled " +
        fmt(s.unfilled, 8) +
        " · VWAP " +
        fmt(s.vwap, 8) +
        " · cost " +
        fmt(s.cost_bps) +
        " bp",
    );
    for (const [i, r] of data.toxicity.entries()) {
      const l = data.liquidity[i];
      cell(
        panel,
        "div",
        r.horizon_ms / 1000 +
          "s · as-of maker " +
          fmt(r.weighted_net_bps) +
          " bp (" +
          r.matured +
          " prints, " +
          r.pending +
          " pending, " +
          r.expired +
          " expired · " +
          fmt(100 * (r.count_coverage ?? NaN), 1) +
          "% prints / " +
          fmt(100 * (r.notional_coverage ?? NaN), 1) +
          "% USD" +
          (r.eligible ? "" : " · unranked") +
          ") · spread / movement " +
          fmt(r.spread_capture_bps) +
          " / " +
          fmt(r.price_movement_bps) +
          " bp (" +
          r.paired_prints +
          " paired) · bid / ask overlap " +
          fmt((l.bids_overlap ?? NaN) * 100) +
          "% / " +
          fmt((l.asks_overlap ?? NaN) * 100) +
          "%",
      );
    }
    cell(
      panel,
      "small",
      "From #" +
        data.first +
        " · up to 2,000 events · USD-weighted · 10 bp depth · 500 ms tolerance · same-price overlap can include replacement orders.",
    );
  } catch {
    if (token === analysisToken)
      panel.textContent =
        "Analysis unavailable. Check quantity and book validity.";
  }
};
