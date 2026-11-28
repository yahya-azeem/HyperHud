#!/usr/bin/env python3
"""Read the active browser tab through AT-SPI, without touching the page.

HyperHud already gets a screenshot, but a frame can cut off the page, miss text
below the fold, or make small type unreadable. This helper asks the desktop's
accessibility bus for the same tree a screen reader uses and returns the active
tab's text, form values, and a role-tagged outline as JSON.

It is read-only: it never focuses, clicks, selects, or copies anything. It only
asks AT-SPI to be enabled (the same switch Orca flips), which is safe and can be
turned off again.

Exit status is 0 with {"ok": false, ...} when there is no browser context, so
HyperHud can simply carry on with the screenshot.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import urllib.request
from pathlib import Path

PLACEHOLDER_RE = re.compile(
    r"^(search with|search or enter|enter address|address and search|type to search|select (your|a|an)\b|choose\b)",
    re.I,
)
GENERIC_PLACEHOLDERS = {
    "search", "full name", "email", "your password", "password", "username",
    "phone", "name", "message",
}
PRIVATE_RE = re.compile(r"[\ue000-\uf8ff\ufffc\u200b\u200e\u200f]")
SPACE_RE = re.compile(r"[ \t\u00a0]+")
URL_RE = re.compile(r"^(https?://)?[a-z0-9][a-z0-9.-]*\.[a-z]{2,}(:\d+)?([/?#].*)?$", re.I)

BROWSERS = ("firefox", "librewolf", "waterfox", "zen", "chromium", "chrome", "brave")
MEETING_APPS = ("zoom", "teams", "webex", "bluejeans")
MEETING_URL_RE = re.compile(
    r"(zoom\.us|teams\.(?:microsoft|live|cloud)\.microsoft|meet\.google\.com|webex\.com)",
    re.I,
)
MEETING_TITLE_RE = re.compile(
    r"\b(zoom meeting|zoom webinar|microsoft teams|google meet|webex)\b", re.I
)


def run(cmd: list[str], timeout: float = 2.0) -> str:
    try:
        out = subprocess.run(
            cmd, capture_output=True, text=True, timeout=timeout, check=False
        )
        return out.stdout
    except Exception:
        return ""


def is_browser(cls: str) -> bool:
    return any(b in cls for b in BROWSERS)


def is_meeting(cls: str, title: str = "", url: str = "") -> bool:
    if any(app in cls for app in MEETING_APPS):
        return True
    if url and MEETING_URL_RE.search(url):
        return True
    if title and MEETING_TITLE_RE.search(title):
        return True
    return False


def is_context_app(cls: str) -> bool:
    return is_browser(cls) or any(app in cls for app in MEETING_APPS)


def active_window() -> tuple[str, str]:
    raw = run(["hyprctl", "activewindow", "-j"])
    try:
        w = json.loads(raw)
    except Exception:
        return "", ""
    cls = (w.get("class") or "").lower()
    title = w.get("title") or ""
    if is_context_app(cls):
        return cls, title

    # Typing in the HUD focuses the HUD, not the browser. In that one case, use
    # the browser that was focused immediately before it, so a query still sees
    # the page the user was reading. Any other app means "no page context".
    if cls != "hyperhud":
        return "", ""

    clients = run(["hyprctl", "clients", "-j"])
    try:
        arr = json.loads(clients)
    except Exception:
        return "", ""
    browsers = [
        c for c in arr
        if is_context_app((c.get("class") or "").lower())
    ]
    if not browsers:
        return "", ""
    browsers.sort(key=lambda c: c.get("focusHistoryID", 9999))
    best = browsers[0]
    return (best.get("class") or "").lower(), best.get("title") or ""


def ensure_accessibility() -> bool:
    """Ask the AT-SPI registry to enable accessibility, like Orca does."""
    try:
        import gi  # noqa: F401
    except Exception:
        return False
    get = [
        "gdbus", "call", "--session", "--dest", "org.a11y.Bus",
        "--object-path", "/org/a11y/bus",
        "--method", "org.freedesktop.DBus.Properties.Get",
        "org.a11y.Status", "IsEnabled",
    ]
    if "(true,)" in run(get):
        return True
    run([
        "gdbus", "call", "--session", "--dest", "org.a11y.Bus",
        "--object-path", "/org/a11y/bus",
        "--method", "org.freedesktop.DBus.Properties.Set",
        "org.a11y.Status", "IsEnabled", "<true>",
    ])
    return True


def normalize(text: str) -> str:
    text = PRIVATE_RE.sub("", text or "")
    text = text.replace("\r", "\n")
    text = SPACE_RE.sub(" ", text)
    return text.strip()


def role(node) -> str:
    try:
        return node.get_role_name() or ""
    except Exception:
        return ""


def name(node) -> str:
    try:
        return node.get_name() or ""
    except Exception:
        return ""


def node_text(node) -> str:
    try:
        if node.get_text_iface():
            return normalize_or_empty(AtspiText.get_text(node, 0, -1))
    except Exception:
        pass
    return ""


def normalize_or_empty(text: str) -> str:
    return SPACE_RE.sub(" ", PRIVATE_RE.sub("", text or "")).strip()


def attributes(node) -> dict[str, str]:
    out: dict[str, str] = {}
    try:
        attrs = node.get_attributes()
        for i in range(attrs.get_length()):
            key = attrs.get_key_name(i)
            val = attrs.get_value(i)
            if key:
                out[key] = val or ""
    except Exception:
        pass
    return out


def is_showing(node) -> bool:
    try:
        return node.get_state_set().contains(AtspiState.SHOWING)
    except Exception:
        return False


def is_selected(node) -> bool:
    try:
        return node.get_state_set().contains(AtspiState.SELECTED)
    except Exception:
        return False


def app_matches_class(app_name: str, cls: str) -> bool:
    """Only consider the browser family of the focused window.

    Firefox and Chromium can both be running; matching the Chromium window
    against a Firefox app would silently read the wrong page.
    """
    app_name = (app_name or "").lower()
    if any(b in cls for b in ("firefox", "librewolf", "waterfox", "zen")):
        return any(b in app_name for b in ("firefox", "librewolf", "waterfox", "zen"))
    if any(b in cls for b in ("chrom", "chrome", "brave")):
        return any(b in app_name for b in ("chrom", "chrome", "brave"))
    if any(a in cls for a in MEETING_APPS):
        return any(a in app_name for a in MEETING_APPS)
    return any(b in app_name for b in BROWSERS)


def frames_of(app):
    out = []
    for i in range(app.get_child_count()):
        try:
            out.append(app.get_child_at_index(i))
        except Exception:
            continue
    return out


def find_app_frame(desktop, cls: str, title: str):
    """Find the app and frame for the focused window, not just any same browser.

    Several Firefox instances can be alive at once (a hidden automation profile
    and the real session, for example). Matching the Hyprland title against
    every browser frame avoids reading the wrong one.
    """
    wanted = re.sub(
        r"\s+[—–-]\s+(Mozilla Firefox|Chromium|Google Chrome|Brave).*$", "", title
    ).strip()
    apps = []
    for i in range(desktop.get_child_count()):
        try:
            candidate = desktop.get_child_at_index(i)
        except Exception:
            continue
        nm = name(candidate)
        if app_matches_class(nm, cls):
            apps.append(candidate)
    if not apps:
        return None, None

    # Exact window title wins.
    if title:
        for app in apps:
            for frame in frames_of(app):
                if name(frame) == title:
                    return app, frame
    # Then the page part of the title.
    if wanted:
        for app in apps:
            for frame in frames_of(app):
                if name(frame).startswith(wanted[:60]) or wanted.startswith(name(frame)[:60]):
                    return app, frame
    # Finally, only accept an unnamed match when there is a single frame for
    # that browser. Several windows can be open, and reading the wrong one is
    # worse than returning no context.
    for app in apps:
        frames = frames_of(app)
        if len(frames) == 1:
            return app, frames[0]
    return apps[0], None


def find_active_document(frame, title: str):
    """Return the document node for the selected tab, not every open tab."""
    wanted = re.sub(r"\s+[—–-]\s+(Mozilla Firefox|Chromium|Google Chrome|Brave).*$", "", title).strip()
    selected_tab = ""
    docs = []

    def collect(node, depth=0):
        nonlocal selected_tab
        if depth > 12:
            return
        r = role(node)
        if r == "page tab" and is_selected(node):
            selected_tab = name(node)
        if r in ("document web", "document frame", "document"):
            docs.append(node)
        for i in range(node.get_child_count()):
            try:
                collect(node.get_child_at_index(i), depth + 1)
            except Exception:
                continue

    collect(frame)
    if not docs:
        return None, selected_tab

    # 1. The window title names the page. This is the most reliable signal for
    #    both Firefox and Chromium (whose tab strip can surface hover cards).
    if wanted:
        for doc in docs:
            if name(doc) == wanted and is_showing(doc):
                return doc, name(doc)
        for doc in docs:
            if name(doc).startswith(wanted[:60]) and is_showing(doc):
                return doc, name(doc)
    # 2. The selected tab identifies the active document.
    for doc in docs:
        if selected_tab and name(doc) == selected_tab and is_showing(doc):
            return doc, selected_tab
    # 3. A showing document is the visible one; unloaded background tabs are not.
    for doc in docs:
        if is_showing(doc):
            return doc, name(doc) or selected_tab
    # 4. Fall back to the title, then to the first document.
    for doc in docs:
        if wanted and (name(doc) == wanted or name(doc).startswith(wanted[:60])):
            return doc, name(doc)
    return docs[0], selected_tab


def page_url(frame) -> str:
    """The address bar exposes the current URL as its value."""
    found = []

    def collect(node, depth=0):
        if depth > 10 or found:
            return
        r = role(node)
        if r in ("entry", "combo box", "text"):
            val = ""
            try:
                if node.get_editable_text_iface():
                    val = AtspiText.get_text(node, 0, -1) or ""
            except Exception:
                val = ""
            val = normalize_or_empty(val or name(node))
            if val and not PLACEHOLDER_RE.match(val) and URL_RE.match(val):
                found.append(val)
                return
        for i in range(node.get_child_count()):
            try:
                collect(node.get_child_at_index(i), depth + 1)
            except Exception:
                continue

    collect(frame)
    return found[0] if found else ""


# Roles whose accessible name is the useful text.
NAME_ROLES = {
    "link", "push button", "toggle button", "heading", "label", "list item",
    "table cell", "column header", "row header", "check box", "radio button",
    "menu item", "tab", "article", "section", "status", "tooltip",
}
TEXT_ROLES = {
    "paragraph", "heading", "label", "link", "list item", "table cell",
    "text", "static", "section", "article", "block quote", "code", "note",
    "caption", "figure", "status", "heading", "form", "document web",
}
SKIP_ROLES = {
    "scroll bar", "separator", "menu", "menu bar", "tool bar", "page tab list",
    "page tab", "frame", "application", "image", "push button",
}


def extract(doc, max_chars: int):
    fields: list[dict[str, str]] = []
    seen_fields: set[tuple[str, str]] = set()
    items: list[tuple[int, str, str, bool]] = []
    last = ""
    total = 0
    stopped = False
    # Safety valve for a pathological page; normal pages are far below this.
    hard_limit = max(max_chars * 6, 120_000)

    def add(role_name: str, value: str, depth: int, is_field: bool = False):
        nonlocal last, total, stopped
        if stopped:
            return
        value = re.sub(r"\n{3,}", "\n\n", value).strip()
        if not value or value == last:
            return
        last = value
        items.append((depth, role_name, value, is_field))
        total += len(value) + 1
        if total > hard_limit:
            stopped = True

    def walk(node, depth=0):
        if stopped or depth > 18:
            return
        r = role(node)
        nm = normalize(name(node))
        tx = node_text(node)
        value = ""
        is_field = False

        if r in ("entry", "password text", "combo box"):
            try:
                if node.get_editable_text_iface():
                    value = normalize(AtspiText.get_text(node, 0, -1) or "")
            except Exception:
                value = ""
            value = value or nm
            if (
                value
                and not PLACEHOLDER_RE.match(value)
                and value.lower().strip(" :…") not in GENERIC_PLACEHOLDERS
            ):
                key = (r, value)
                if key not in seen_fields:
                    seen_fields.add(key)
                    fields.append({"role": r, "value": value[:4000]})
                is_field = True
            else:
                value = ""
        elif r in TEXT_ROLES:
            value = tx or nm
        elif r in NAME_ROLES:
            value = nm or tx

        # Prefer visible text over an accessible name that repeats a label.
        if value:
            if tx and r not in NAME_ROLES:
                value = tx
            add(r, normalize(value), depth, is_field)

        for i in range(node.get_child_count()):
            try:
                child = node.get_child_at_index(i)
            except Exception:
                continue
            walk(child, depth + 1)

    def render(item, tagged: bool) -> str:
        depth, role_name, value, is_field = item
        # A multi-line field is almost always an editor or a textarea: fence it
        # so the model reads it as code, not as prose wrapped through a form.
        if is_field and "\n" in value and len(value) > 20:
            body = "```\n" + value + "\n```"
        else:
            body = value
        pad = "  " * min(depth, 12) if tagged else ""
        if tagged and role_name not in ("paragraph", "text", "static", "document web"):
            return f"{pad}<{role_name}>{body}"
        return f"{pad}{body}"

    def budget(seq: list[str]) -> tuple[str, bool]:
        joined = "\n".join(seq)
        if len(joined) <= max_chars:
            return joined, False
        # Keep the top of the page (statement, first questions) and any form or
        # editor value, wherever it sits. The true bottom is usually a footer or
        # login wall, so it is not worth the budget.
        head_budget = int(max_chars * 0.66)
        head: list[str] = []
        used = 0
        for s in seq:
            if used + len(s) + 1 > head_budget:
                break
            head.append(s)
            used += len(s) + 1

        extra: list[str] = []
        extra_used = 0
        extra_budget = int(max_chars * 0.30)
        for k, item in enumerate(items):
            if not item[3] or k < len(head):
                continue
            s = seq[k]
            if s in head:
                continue
            if extra_used + len(s) + 1 > extra_budget:
                break
            extra.append(s)
            extra_used += len(s) + 1

        if extra:
            marker = "… [rest of the page omitted; form and editor values kept below] …"
            return "\n".join(head + [marker] + extra), True
        return "\n".join(head + ["… [rest of the page omitted] …"]), True

    walk(doc)
    text, t1 = budget([render(i, False) for i in items])
    outline, t2 = budget([render(i, True) for i in items])
    return text, outline, fields, (t1 or t2 or stopped)


# --------------------------------------------------------------------------- DOM
# Accessibility gives a good outline but only a fragment of rich editors such
# as Monaco (HackerRank) and no formula text when MathJax draws to SVG. When
# Firefox is running with Marionette, ask the page itself for its text and for
# the editor model. This is read-only: one script evaluation, no clicks.

DOM_JS = r"""
return (() => {
  const clone = document.body.cloneNode(true);
  clone.querySelectorAll('script,style,noscript,svg').forEach(e => e.remove());
  clone.querySelectorAll('img[alt]').forEach(e => {
    const a = (e.alt || '').trim();
    if (a && a.toLowerCase() !== 'image') e.replaceWith(document.createTextNode(' [' + a + '] '));
  });
  const meeting = /(zoom\.us|teams\.(microsoft|live|cloud)\.microsoft|meet\.google\.com|webex\.com)/i.test(location.host)
    || /\b(zoom meeting|zoom webinar|microsoft teams|google meet|webex)\b/i.test(document.title);
  let meetingText = '';
  if (meeting) {
    const uniq = (a) => [...new Set(a.map(s => (s || '').trim()).filter(Boolean))];
    const pick = (sels) => {
      const out = [];
      for (const sel of sels) {
        for (const el of document.querySelectorAll(sel)) {
          const t = (el.innerText || el.getAttribute('aria-label') || '').trim();
          if (t) out.push(t);
        }
      }
      return uniq(out).slice(0, 40).join('\n');
    };
    const bits = ['Meeting: ' + document.title];
    const people = pick([
      '[data-tid*="participant" i]', '[data-tid*="roster" i]',
      '[aria-label*="participant" i]', '[data-participant-id]',
      '.participants-item', '.participant-item'
    ]);
    if (people) bits.push('Participants:\n' + people);
    const chat = pick([
      '[data-tid*="chat" i]', '[aria-label*="chat" i]', '[role="log"]',
      '.chat-message', '.chat-item', '[class*="chat-message"]', '[class*="chat-item"]'
    ]);
    if (chat) bits.push('Chat:\n' + chat);
    const captions = pick([
      '[data-tid*="caption" i]', '[aria-label*="caption" i]', '[aria-live]',
      '[class*="caption"]', '[class*="subtitle"]', '[class*="transcript"]'
    ]);
    if (captions) bits.push('Captions / transcript:\n' + captions);
    meetingText = bits.join('\n\n').slice(0, 12000);
  }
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
    if (n.tagName === 'BR') { text += '\n'; return; }
    const block = blocks.has(n.tagName);
    if (block && text && !text.endsWith('\n')) text += '\n';
    for (const c of n.childNodes) walk(c);
    if (block && text && !text.endsWith('\n')) text += '\n';
  };
  walk(clone);
  text = text.replace(/\u00a0/g, ' ').replace(/[ \t]+\n/g, '\n')
             .replace(/\n{3,}/g, '\n\n').trim();
  if (meetingText) text = 'MEETING CONTEXT (read-only)\n' + meetingText + '\n\nPAGE TEXT\n' + text;
  return { title: document.title, url: location.href, text, models, meeting, meetingText };
})()
"""


class Marionette:
    """Minimal Marionette client: enough to switch tabs and run one script."""

    def __init__(self, port: int, timeout: float = 2.5):
        self.sock = socket.create_connection(("127.0.0.1", port), timeout=timeout)
        self.sock.settimeout(timeout)
        self.buf = b""
        self.msg_id = 0
        self._recv()  # handshake

    def _recv(self):
        while b":" not in self.buf:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise OSError("marionette closed")
            self.buf += chunk
        n, rest = self.buf.split(b":", 1)
        n = int(n)
        while len(rest) < n:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise OSError("marionette closed")
            rest += chunk
        msg, self.buf = rest[:n], rest[n:]
        return json.loads(msg)

    def cmd(self, name: str, params=None):
        self.msg_id += 1
        payload = json.dumps([0, self.msg_id, name, params or {}]).encode()
        self.sock.sendall(str(len(payload)).encode() + b":" + payload)
        reply = self._recv()
        if reply[2]:
            raise RuntimeError(f"{name}: {reply[2]}")
        return reply[3]

    def close(self):
        try:
            self.cmd("WebDriver:DeleteSession")
        except Exception:
            pass
        try:
            self.sock.close()
        except Exception:
            pass


def page_title(title: str) -> str:
    return re.sub(
        r"\s+[—–-]\s+(Mozilla Firefox|Chromium|Google Chrome|Brave).*$", "", title
    ).strip()


def marionette_ports(cls: str) -> list[int]:
    ports: list[int] = []
    env = os.environ.get("HYPERHUD_MARIONETTE_PORT", "")
    if env.isdigit():
        ports.append(int(env))
    if any(b in cls for b in ("firefox", "librewolf", "waterfox", "zen")):
        ports.extend([2829, 2828])
    out: list[int] = []
    for p in ports:
        if p not in out:
            out.append(p)
    return out


def read_dom_firefox(cls: str, title: str):
    if not any(b in cls for b in ("firefox", "librewolf", "waterfox", "zen")):
        return None
    want = page_title(title)
    for port in marionette_ports(cls):
        m = None
        try:
            m = Marionette(port)
            try:
                m.cmd("WebDriver:NewSession", {"capabilities": {}})
            except Exception:
                # A previous run may have left a session behind.
                m.cmd("WebDriver:DeleteSession")
                m.cmd("WebDriver:NewSession", {"capabilities": {}})

            handles = m.cmd("WebDriver:GetWindowHandles")
            if isinstance(handles, dict):
                handles = handles.get("value", [])
            chosen = None
            for handle in handles:
                try:
                    m.cmd("WebDriver:SwitchToWindow", {"handle": handle})
                    tab_title = m.cmd("WebDriver:GetTitle")
                    tab_title = (
                        tab_title.get("value") if isinstance(tab_title, dict) else tab_title
                    )
                except Exception:
                    continue
                if tab_title == want or (
                    want
                    and (tab_title.startswith(want[:60]) or want.startswith(tab_title[:60]))
                ):
                    chosen = handle
                    break
            if not chosen:
                continue

            m.sock.settimeout(4.0)
            res = m.cmd("WebDriver:ExecuteScript", {"script": DOM_JS, "args": []})
            value = res.get("value") if isinstance(res, dict) else res
            if not isinstance(value, dict):
                continue
            text = value.get("text") or ""
            models = [
                x for x in (value.get("models") or [])
                if isinstance(x, str) and x.strip()
            ]
            if not text and not models:
                continue
            return {
                "title": value.get("title") or want,
                "url": value.get("url") or "",
                "text": text,
                "code": "\n\n".join(models),
                "meeting": bool(value.get("meeting")),
                "meeting_text": value.get("meetingText") or "",
            }
        except (OSError, RuntimeError, socket.timeout, ValueError):
            continue
        finally:
            if m is not None:
                m.close()
    return None


def cdp_ports(cls: str) -> list[int]:
    ports: list[int] = []
    env = os.environ.get("HYPERHUD_CDP_PORT", "")
    if env.isdigit():
        ports.append(int(env))
    if any(b in cls for b in ("chrom", "chrome", "brave")):
        ports.extend([9223, 9222])
    out: list[int] = []
    for p in ports:
        if p not in out:
            out.append(p)
    return out


def read_dom_chromium(cls: str, title: str):
    node = shutil.which("node")
    if not node:
        return None
    script = Path(__file__).resolve().parent / "cdp-context.mjs"
    if not script.is_file():
        return None
    for port in cdp_ports(cls):
        try:
            out = subprocess.run(
                [node, str(script), str(port), title],
                capture_output=True, text=True, timeout=4.5,
            )
        except Exception:
            continue
        if out.returncode != 0 or not out.stdout.strip():
            continue
        try:
            data = json.loads(out.stdout.strip().splitlines()[-1])
        except Exception:
            continue
        if not data.get("ok"):
            continue
        text = data.get("text") or ""
        code = data.get("code") or ""
        if not text.strip() and not code.strip():
            continue
        return {
            "title": data.get("title") or page_title(title),
            "url": data.get("url") or "",
            "text": text,
            "code": code,
            "meeting": bool(data.get("meeting")),
            "meeting_text": data.get("meetingText") or "",
        }
    return None


def read_dom(cls: str, title: str):
    if any(b in cls for b in ("firefox", "librewolf", "waterfox", "zen")):
        return read_dom_firefox(cls, title)
    if any(b in cls for b in ("chrom", "chrome", "brave")):
        return read_dom_chromium(cls, title)
    return None


def hackerrank_statement(url: str) -> str:
    """HackerRank renders formulas to SVG. Its public challenge API still has
    the Markdown with TeX, so use that as the statement when the page is one."""
    m = re.search(r"hackerrank\.com/challenges/([^/?#]+)", url or "", re.I)
    if not m:
        return ""
    slug = m.group(1)
    try:
        req = urllib.request.Request(
            f"https://www.hackerrank.com/rest/contests/master/challenges/{slug}",
            headers={"User-Agent": "Mozilla/5.0", "Accept": "application/json"},
        )
        with urllib.request.urlopen(req, timeout=3.5) as r:
            data = json.load(r)
        model = data.get("model") or {}
        parts = []
        statement = (model.get("problem_statement") or "").strip()
        if statement:
            parts.append(statement)
        constraints = (model.get("constraints") or "").strip()
        if constraints:
            parts.append("Constraints:\n" + constraints)
        return "\n\n".join(parts)
    except Exception:
        return ""


def code_language(code: str) -> str:
    if "#include" in code or "std::" in code:
        return "cpp"
    if re.search(r"^\s*(def |import |from )", code, re.M):
        return "python"
    if "public class" in code or "import java" in code:
        return "java"
    if "function " in code or "const " in code:
        return "javascript"
    return ""


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--max-chars", type=int, default=24000)
    ap.add_argument("--json", action="store_true", default=True)
    ap.add_argument("--text", action="store_true", help="print plain text only")
    # Overrides for testing and for callers that already know the window.
    ap.add_argument("--class", dest="class_override", default="")
    ap.add_argument("--title", dest="title_override", default="")
    args = ap.parse_args()

    if args.class_override or args.title_override:
        cls, title = args.class_override.lower(), args.title_override
    else:
        cls, title = active_window()
    if not is_context_app(cls):
        print(json.dumps({"ok": False, "reason": f"active window is not a browser or meeting app ({cls or 'unknown'})"}))
        return 0

    # Prefer the page's own DOM when Firefox exposes Marionette. It carries the
    # full editor model (Monaco/CodeMirror) that the accessibility tree reduces
    # to one line, and HackerRank's API restores the formulas MathJax draws as
    # SVG. Anything unexpected falls through to AT-SPI below.
    dom = read_dom(cls, title)
    if dom:
        page_text = dom.get("text") or ""
        statement = hackerrank_statement(dom.get("url") or "")
        code = dom.get("code") or ""
        code_block = ""
        if code:
            lang = code_language(code)
            code_block = f"\n\nFull code in the editor:\n```{lang}\n{code}\n```"
        reserve = len(statement) + len(code_block) + 240
        room = max(0, args.max_chars - reserve)
        trimmed = page_text
        if len(trimmed) > room:
            trimmed = trimmed[:room].rsplit("\n", 1)[0] + "\n…"
        sections = [s for s in (statement, trimmed) if s.strip()]
        full = "\n\n".join(sections) + code_block
        if full.strip():
            meeting = bool(dom.get("meeting")) or is_meeting(
                cls, dom.get("title") or "", dom.get("url") or ""
            )
            page = {
                "ok": True,
                "source": "meeting" if meeting else "dom",
                "browser": cls,
                "window": dom.get("title") or page_title(title),
                "title": dom.get("title") or page_title(title),
                "url": dom.get("url") or "",
                "text": full,
                "outline": full,
                "fields": ([{"role": "editor", "value": code}] if code else []),
                "truncated": len(trimmed) < len(page_text),
                "chars": len(full),
            }
            if args.text:
                print(full)
            else:
                print(json.dumps(page, ensure_ascii=False))
            return 0

    if not ensure_accessibility():
        print(json.dumps({"ok": False, "reason": "AT-SPI (python3-gi) unavailable"}))
        return 0

    # Imported after the enable call so the registry is listening.
    global AtspiText, AtspiState
    import gi

    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi

    AtspiText = Atspi.Text
    AtspiState = Atspi.StateType

    desktop = Atspi.get_desktop(0)
    app, frame = find_app_frame(desktop, cls, title)
    if app is None:
        hint = ""
        if any(b in cls for b in ("chrom", "chrome", "brave")):
            hint = (
                "; Chromium accessibility is off. Relaunch with "
                "--force-renderer-accessibility, or tick 'Native accessibility "
                "API support' at chrome://accessibility for this session"
            )
        elif is_meeting(cls, title):
            hint = (
                "; meeting app did not expose an accessibility tree. Enable its "
                "accessibility support, or use the web client with the chat and "
                "captions panels open"
            )
        print(json.dumps({"ok": False, "browser": cls, "reason": "browser did not expose an accessibility tree" + hint}))
        return 0
    if frame is None:
        print(json.dumps({"ok": False, "reason": "browser window not found"}))
        return 0

    meeting = is_meeting(cls, title)
    if meeting and not is_browser(cls):
        # Native Zoom/Teams: there is no page document; read the meeting
        # window's accessible tree (participants, chat, captions if exposed).
        text, outline, fields, truncated = extract(frame, args.max_chars)
        text = f"Meeting: {title}\n\n" + text
        page = {
            "ok": True,
            "source": "meeting",
            "browser": cls,
            "window": title,
            "title": title,
            "url": "",
            "text": text,
            "outline": outline,
            "fields": fields,
            "truncated": truncated,
            "chars": len(text),
        }
        if args.text:
            print(text)
        else:
            print(json.dumps(page, ensure_ascii=False))
        return 0

    doc, selected_tab = find_active_document(frame, title)
    if doc is None:
        print(json.dumps({"ok": False, "reason": "no page document in the accessibility tree"}))
        return 0

    text, outline, fields, truncated = extract(doc, args.max_chars)
    meeting = meeting or is_meeting(cls, selected_tab or "", page_url(frame))
    page = {
        "ok": True,
        "source": "meeting" if meeting else "atspi",
        "browser": cls,
        "window": normalize(name(frame)),
        "title": selected_tab or normalize(name(doc)),
        "url": page_url(frame),
        "text": text,
        "outline": outline,
        "fields": fields,
        "truncated": truncated,
        "chars": len(text),
    }

    if args.text:
        print(text)
    else:
        print(json.dumps(page, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
