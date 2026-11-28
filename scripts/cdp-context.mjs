#!/usr/bin/env node
// Read the active Chromium page through the DevTools protocol.
//
// Chrome cannot expose the full Monaco/CodeMirror model through accessibility,
// but its own page context has it. This is read-only: one Runtime.evaluate.
// Started by browser-context only when the Chromium debug port is reachable.

const port = process.argv[2] || "9223";
const want = (process.argv[3] || "").replace(/\s+[-—–]\s+(Chromium|Google Chrome|Brave).*$/, "").trim();

const EXPR = `(() => {
  const clone = document.body.cloneNode(true);
  clone.querySelectorAll('script,style,noscript,svg').forEach(e => e.remove());
  clone.querySelectorAll('img[alt]').forEach(e => {
    const a = (e.alt || '').trim();
    if (a && a.toLowerCase() !== 'image') e.replaceWith(document.createTextNode(' [' + a + '] '));
  });
  const models = [];
  try {
    if (window.monaco && monaco.editor) {
      models.push(...monaco.editor.getModels().map(m => m.getValue()).filter(Boolean));
    }
  } catch (e) {}
  try {
    const cm = document.querySelector('.CodeMirror');
    if (cm && cm.CodeMirror) models.push(cm.CodeMirror.getValue());
  } catch (e) {}
  const blocks = new Set(['ADDRESS','ARTICLE','ASIDE','BLOCKQUOTE','DIV','DL','DT','DD','FIELDSET','FIGCAPTION','FIGURE','FOOTER','FORM','H1','H2','H3','H4','H5','H6','HEADER','HR','LI','MAIN','NAV','OL','P','PRE','SECTION','TABLE','TR','UL']);
  let text = '';
  const walk = (n) => {
    if (n.nodeType === 3) { text += n.nodeValue; return; }
    if (n.nodeType !== 1) return;
    if (n.tagName === 'BR') { text += '\\n'; return; }
    const block = blocks.has(n.tagName);
    if (block && text && !text.endsWith('\\n')) text += '\\n';
    for (const c of n.childNodes) walk(c);
    if (block && text && !text.endsWith('\\n')) text += '\\n';
  };
  walk(clone);
  text = text.replace(/\\u00a0/g, ' ').replace(/[ \\t]+\\n/g, '\\n')
             .replace(/\\n{3,}/g, '\\n\\n').trim();
  return { title: document.title, url: location.href, text, models };
})()`;

function fail(reason) {
  console.log(JSON.stringify({ ok: false, reason }));
  process.exit(0);
}

const timer = setTimeout(() => fail("timeout"), 4500);

let list;
try {
  const res = await fetch(`http://127.0.0.1:${port}/json/list`);
  list = await res.json();
} catch (e) {
  clearTimeout(timer);
  fail("debug port unreachable");
}

const pages = (list || []).filter((t) => t.type === "page" && t.webSocketDebuggerUrl);
const target =
  pages.find((t) => t.title === want) ||
  pages.find(
    (t) =>
      want &&
      (t.title.startsWith(want.slice(0, 60)) || want.startsWith(t.title.slice(0, 60)))
  ) || null;

if (!target) {
  clearTimeout(timer);
  fail("no matching page");
}

const ws = new WebSocket(target.webSocketDebuggerUrl);
let id = 0;
const pending = new Map();

function cmd(method, params = {}) {
  return new Promise((resolve, reject) => {
    const my = ++id;
    pending.set(my, { resolve, reject });
    ws.send(JSON.stringify({ id: my, method, params }));
  });
}

ws.onmessage = (ev) => {
  let msg;
  try {
    msg = JSON.parse(ev.data);
  } catch {
    return;
  }
  if (msg.id && pending.has(msg.id)) {
    const { resolve, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    if (msg.error) reject(new Error(msg.error.message || "cdp error"));
    else resolve(msg.result);
  }
};

ws.onerror = () => fail("websocket error");

ws.onopen = async () => {
  try {
    const res = await cmd("Runtime.evaluate", {
      expression: EXPR,
      returnByValue: true,
      awaitPromise: true,
    });
    const value = res.result && res.result.value;
    if (!value) return fail("empty result");
    console.log(
      JSON.stringify({
        ok: true,
        title: value.title,
        url: value.url,
        text: value.text || "",
        code: (value.models || []).filter(Boolean).join("\n\n"),
      })
    );
  } catch (e) {
    fail(String(e.message || e));
  } finally {
    clearTimeout(timer);
    try {
      ws.close();
    } catch {}
    process.exit(0);
  }
};
