const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const panelEl = document.getElementById("panel");
const dot = document.getElementById("dot");
const q = document.getElementById("q");
const out = document.getElementById("out");
const outInner = document.getElementById("outInner");
const cap = document.getElementById("capture");
const dragbar = document.getElementById("dragbar");
const grip = document.getElementById("grip");


// Drag by following Hyprland's global cursor through its IPC socket. No per-
// frame process spawns, so the pointer keeps its speed.
let drag = null;

function startDrag(e, el) {
  if (e.button !== 0) return;
  if (e.target.closest("#q, .out, #capture")) return;
  e.preventDefault();
  window.__TAURI__.window.getCurrentWindow().setFocus().catch(() => {});
  drag = { moved: 0, raf: 0 };
  window.addEventListener("mousemove", onDragTrack);
  window.addEventListener("mouseup", onDragEnd, { once: true });
  invoke("hud_drag_begin").catch(() => {});
}

function onDragTrack(e) {
  if (!drag) return;
  drag.moved += Math.abs(e.movementX || 0) + Math.abs(e.movementY || 0);
  if (drag.raf) return;
  drag.raf = requestAnimationFrame(() => {
    if (!drag) return;
    drag.raf = 0;
    invoke("hud_drag_update").catch(() => {});
  });
}

panelEl.addEventListener("mousedown", (e) => startDrag(e, panelEl));

function onDragEnd() {
  if (!drag) return;
  window.removeEventListener("mousemove", onDragTrack);
  const moved = drag.moved;
  drag = null;
  invoke("hud_drag_end").catch(() => {});
  void moved;
}
let streaming = false;
let answerRaw = "";
let renderTimer = null;
let collapsed = true;
document.body.classList.add("hud-collapsed");
let maxH = 560;
let lastSentH = 0;
let clampedAtMax = false;
let resizeTimer = null;

// --- dynamic height -------------------------------------------------------
// The bubble is a single 50px row; the answer area is hidden until it has
// content. Height is measured from the panel itself, which hugs its content.
function desiredHeight() {
  const hasContent =
    outInner.childNodes.length > 0 || outInner.textContent.trim().length > 0;
  out.classList.toggle("has-content", hasContent);
  const cs = getComputedStyle(panelEl);
  const border =
    (parseFloat(cs.borderTopWidth) || 0) + (parseFloat(cs.borderBottomWidth) || 0);
  return Math.min(border + panelEl.scrollHeight, maxH);
}

function scheduleResize() {
  if (collapsed) return;
  if (resizeTimer) return;
  resizeTimer = setTimeout(() => {
    resizeTimer = null;
    const h = desiredHeight();
    if (clampedAtMax && h >= lastSentH) return; // already as tall as allowed
    if (Math.abs(h - lastSentH) < 6) return;
    lastSentH = h;
    invoke("hud_resize", { height: h })
      .then((applied) => {
        clampedAtMax = applied + 1 < h;
      })
      .catch(() => {});
  }, 90);
}

function clearOutput() {
  if (renderTimer) {
    clearTimeout(renderTimer);
    renderTimer = null;
  }
  answerRaw = "";
  streaming = false;
  out.classList.remove("rendered");
  outInner.textContent = "";
  out.scrollTop = 0;
  lastSentH = 0;
  clampedAtMax = false;
  scheduleResize();
}

function setEmpty(text) {
  answerRaw = "";
  out.classList.remove("rendered");
  outInner.textContent = text;
  scheduleResize();
}

// Render the finished answer. Markdown first, then math, so \frac, \(…\)
// and $$…$$ become real notation instead of literal TeX in the HUD.
function renderAnswer() {
  if (renderTimer) {
    clearTimeout(renderTimer);
    renderTimer = null;
  }
  const raw = answerRaw.trim();
  if (!raw) return;
  try {
    // Markdown eats the backslash in \( and \), and \[ \]. Hide those
    // delimiters behind private-use characters while Markdown runs, then put
    // them back before KaTeX sees the text.
    const tokens = [
      ["\\(", "\uE000"],
      ["\\)", "\uE001"],
      ["\\[", "\uE002"],
      ["\\]", "\uE003"],
    ];
    let protectedRaw = raw;
    for (const [delim, token] of tokens) {
      protectedRaw = protectedRaw.split(delim).join(token);
    }
    const html = marked.parse(protectedRaw, { gfm: true, breaks: true });
    let clean = DOMPurify.sanitize(html);
    for (const [delim, token] of tokens) {
      clean = clean.split(token).join(delim);
    }
    outInner.innerHTML = clean;
    renderMathInElement(outInner, {
      delimiters: [
        { left: "$$", right: "$$", display: true },
        { left: "\\[", right: "\\]", display: true },
        { left: "\\(", right: "\\)", display: false },
        { left: "$", right: "$", display: false },
      ],
      throwOnError: false,
      strict: false,
      trust: false,
    });
    out.classList.add("rendered");
    streaming = false;
    scheduleResize();
  } catch (err) {
    console.warn("render:", err);
  }
}

listen("hud-token", (e) => {
  streaming = true;
  answerRaw += e.payload;
  out.classList.remove("rendered");
  outInner.textContent = answerRaw;
  scheduleResize();
  if (renderTimer) clearTimeout(renderTimer);
  renderTimer = setTimeout(renderAnswer, 500);
});

// a new read (proactive or typed) starts from a clean slate
listen("hud-clear", () => clearOutput());

// what the microphone just heard — a visible cue that voice input is working,
// and a hint about what was mis-heard when it isn't
listen("hud-heard", (e) => {
  cap.textContent = e.payload;
});

listen("hud-status", (e) => {
  dot.className = "dot " + e.payload;
});

listen("hud-visibility", (e) => {
  if (e.payload === true) {
    collapsed = false;
    document.body.classList.remove("hud-collapsed");
    setStatusDot("idle");
    clearOutput();
    q.focus();
    scheduleResize();
  } else {
    collapsed = true;
    document.body.classList.add("hud-collapsed");
    q.blur();
  }
});

async function setStatusDot(kind) {
  try {
    const s = await invoke("get_status");
    dot.className = "dot " + s;
  } catch {
    dot.className = "dot " + kind;
  }
}

q.addEventListener("input", () => {
  q.style.height = "auto";
  q.style.height = Math.min(q.scrollHeight, 120) + "px";
});

q.addEventListener("keydown", async (e) => {
  if (e.key === "Enter" && e.shiftKey) return;
  if (e.key === "Enter") {
    const text = q.value.trim();
    if (!text) return;
    q.value = "";
    clearOutput();
    streaming = false;
    try {
      const info = await invoke("capture_now");
      cap.textContent = info;
    } catch (err) {
      cap.textContent = "capture failed";
      console.warn("capture:", err);
    }
    try {
      await invoke("ask_llm", { query: text });
      renderAnswer();
      setStatusDot("idle");
    } catch (err) {
      setEmpty(String(err));
    }
  } else if (e.key === "Escape") {
    invoke("hud_collapse");
  }
});

// Do not collapse on blur. Right-click paste, focus changes and clicking
// another window used to hide the HUD mid-paste. Collapse explicitly with
// Escape/toggle, or let the cursor-outside delay handle it.
q.addEventListener("blur", () => {});

q.addEventListener("focus", () => setStatusDot("idle"));

// Never let Ctrl+Q / Cmd+Q close the overlay while it has focus.
window.addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "q") {
    e.preventDefault();
    e.stopPropagation();
  }
}, true);

invoke("hud_max_height")
  .then((h) => {
    maxH = h;
    scheduleResize();
  })
  .catch(() => {});

clearOutput();
setStatusDot("idle");
invoke("get_transcript").then((t) => {
  if (t && t.trim()) cap.textContent = "transcript ready";
});
