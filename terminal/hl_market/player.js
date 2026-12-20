"use strict";
function player(meta) {
  const bar = el("controls");
  el("coin").value = meta.initial;
  let frame,
    running = false,
    last = 0,
    limited = false;
  const state = { index: 0, time: 0, load, seek };
  function control(tag, id, label) {
    const n = cell(bar, tag, "");
    n.id = id;
    n.setAttribute("aria-label", label);
    return n;
  }
  function button(id, label, action) {
    const b = control("button", id, label);
    b.textContent = label;
    b.onclick = action;
    return b;
  }
  const play = button("play", "Play", () => {
    if (running) return pause();
    if (!tape.length) return;
    if (state.index === tape.length - 1) show(0);
    running = true;
    last = performance.now();
    play.textContent = "Pause";
    frame = requestAnimationFrame(tick);
  });
  const speed = control("select", "speed", "Playback speed");
  for (const n of [0.25, 1, 2, 5, 10, 50, 100, 1000])
    cell(speed, "option", n + "×").value = n;
  speed.value = 1;
  button("first", "Start", () => jump(0));
  button("prev", "−1", () => jump(state.index - 1));
  button("next", "+1", () => jump(state.index + 1));
  for (const kind of ["trade", "book", "alert"])
    button(kind === "book" ? "next-book" : kind, "Next " + kind, () => {
      pause();
      const nextAlert = alerts.find((a) => a.seq > tape[state.index]?.seq);
      const i =
        kind === "alert"
          ? tape.findIndex((e) => e.seq === nextAlert?.seq)
          : tape.findIndex(
              (e, i) => i > state.index && e.kind === kind && !e.data.bootstrap,
            );
      if (i >= 0) jump(i);
      else position.textContent = "No later " + kind + " in clip";
    });
  const slider = control("input", "scrub", "Event position");
  slider.type = "range";
  slider.min = 0;
  slider.oninput = () => jump(+slider.value);
  const position = cell(bar, "small", "");
  position.id = "position";
  button("save", "Export visible JSON", () => {
    if (!tape.length) return;
    const visible = tape
      .slice(0, state.index + 1)
      .filter((e) => e.recv >= state.time - 1000 * el("window").value);
    const ids = new Set(visible.map((e) => e.seq));
    const body = JSON.stringify({
      clock: ["node", "oxford"].includes(tape[state.index].data.source)
        ? "block_ms"
        : "recv_ms",
      asOf: state.time,
      events: visible,
      alerts: alerts.filter((a) => ids.has(a.seq)),
    });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(
      new Blob([body], { type: "application/json" }),
    );
    a.download = "hl-market-" + tape[state.index].seq + ".json";
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  });
  function pause() {
    cancelAnimationFrame(frame);
    running = false;
    play.textContent = "Play";
  }
  function show(i, t) {
    if (!tape.length) return;
    state.index = Math.max(0, Math.min(tape.length - 1, i));
    const e = tape[state.index];
    state.time = t ?? e.recv;
    slider.value = state.index;
    focusTime = null;
    position.textContent =
      "#" +
      e.seq +
      " · " +
      e.kind +
      " · " +
      (state.index + 1) +
      " / " +
      tape.length +
      (limited ? " · partial clip" : "");
    el("mode").textContent = e.kind === "gap" ? "GAP" : "REPLAY";
    render();
  }
  function jump(i) {
    pause();
    show(i);
  }
  function seek(seq) {
    const i = tape.findIndex((e) => e.seq === seq);
    if (i >= 0) jump(i);
  }
  function tick(now) {
    if (!running) return;
    if (now - last >= 40) {
      const target = state.time + (now - last) * speed.value;
      last = now;
      let i = state.index;
      while (i + 1 < tape.length && tape[i + 1].recv <= target) {
        i++;
        if (tape[i].kind === "gap") {
          pause();
          break;
        }
      }
      if (i === tape.length - 1) pause();
      show(i, running ? target : undefined);
    }
    if (running) frame = requestAnimationFrame(tick);
  }
  async function load() {
    pause();
    const token = version;
    el("mode").textContent = "LOADING";
    position.textContent = "";
    state.index = 0;
    render();
    try {
      const data = await request(
        "/data?" + new URLSearchParams({ coin: el("coin").value }),
      );
      if (token !== version) return;
      tape = data.events;
      alerts = data.alerts;
      limited = data.limited;
      slider.max = tape.length - 1;
      const i = meta.at ? tape.findIndex((e) => e.seq >= meta.at) : 0;
      jump(i < 0 ? tape.length - 1 : i);
    } catch (e) {
      if (token === version) {
        el("health").textContent = String(e);
        el("mode").textContent = "ERROR";
      }
    }
  }
  return state;
}
