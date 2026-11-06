const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const panelEl = document.getElementById("panel");
const dot = document.getElementById("dot");
const q = document.getElementById("q");
const out = document.getElementById("out");
const outInner = document.getElementById("outInner");
const cap = document.getElementById("capture");

let streaming = false;
let maxH = 560;
let lastSentH = 0;
let clampedAtMax = false;
let resizeTimer = null;

// --- dynamic height -------------------------------------------------------
// The bubble is a single 50px row; the answer area is hidden until it has
// content. Height is measured from the panel itself, which hugs its content.
function desiredHeight() {
  const hasContent = outInner.textContent.trim().length > 0;
  out.classList.toggle("has-content", hasContent);
  const cs = getComputedStyle(panelEl);
  const border =
    (parseFloat(cs.borderTopWidth) || 0) + (parseFloat(cs.borderBottomWidth) || 0);
  return Math.min(border + panelEl.scrollHeight, maxH);
}

function scheduleResize() {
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
  outInner.textContent = "";
  out.scrollTop = 0;
  lastSentH = 0;
  clampedAtMax = false;
  scheduleResize();
}

function setEmpty(text) {
  outInner.textContent = text;
  scheduleResize();
}

listen("hud-token", (e) => {
  streaming = true;
  outInner.textContent += e.payload;
  scheduleResize();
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
    setStatusDot("idle");
    clearOutput();
    q.focus();
  } else {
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

q.addEventListener("keydown", async (e) => {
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
      setStatusDot("idle");
    } catch (err) {
      setEmpty(String(err));
    }
  } else if (e.key === "Escape") {
    invoke("hud_collapse");
  }
});

q.addEventListener("blur", () => {
  if (!streaming) invoke("hud_blurred");
});

q.addEventListener("focus", () => setStatusDot("idle"));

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
