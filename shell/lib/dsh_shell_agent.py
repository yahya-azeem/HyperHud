#!/usr/bin/env python3
"""dsh-shell-agent — an interactive, streamable, steerable DSH turn.

Renders the agent's work live to stderr (tool calls in dim, narration), keeps
the final assistant message on stdout for the fish integration to parse, and
while a turn runs:
  * a typed line + Enter is spliced into the agent's inbox as a "btw"
    (a concurrent session/prompt; DSH applies it on the next turn)
  * Ctrl-C hard-interrupts (kills the harness; this DSH build has no
    session/cancel RPC, so there is no in-place cancel).

Runs under a Python that can import `deepseek_harness`.
"""
from __future__ import annotations

import json
import os
import select
import signal
import sys
import threading

DIM = "\033[2m"
YEL = "\033[33m"
RED = "\033[31m"
RST = "\033[0m"


def err(msg: str = "") -> None:
    sys.stderr.write(msg + "\n")
    sys.stderr.flush()


def load_backend():
    """api_base/model/key, resolved exactly like HyperHud's config.rs."""
    cfg = {}
    path = os.environ.get("HYPERHUD_CONFIG") or os.path.expanduser("~/.config/hyperhud/config.json")
    try:
        with open(path) as fh:
            cfg = json.load(fh)
    except Exception:
        pass

    def ne(x):
        return x if isinstance(x, str) and x.strip() else None

    def opencode_go():
        base = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
        try:
            with open(os.path.join(base, "opencode", "auth.json")) as fh:
                data = json.load(fh)
        except Exception:
            return None
        return ne((data.get("opencode-go") or {}).get("key"))

    key = (ne(os.environ.get("OPENCODE_API_KEY"))
           or ne(cfg.get("api_key"))
           or opencode_go()
           or ne(os.environ.get("OPENROUTER_API_KEY"))
           or ne(cfg.get("openrouter_api_key")))
    base = ne(cfg.get("api_base")) or "https://opencode.ai/zen/go/v1"
    model = ne(cfg.get("model")) or "deepseek-v4.1-flash"
    return base, model, key


INSTRUCTION = """\
You are the agent behind a fish shell. Working directory: {cwd}
The user typed this in place of a shell command:
{phrase}

Reply with exactly one of these two marker lines and nothing before it:

CMD: <one fish shell command>
    Use this when a SINGLE fish command answers the request. Do NOT run it.

DONE: <one-line summary>
    Use this when the request needs multiple steps. Carry it out now with your
    tools, then summarize.

Never perform destructive actions yourself (rm, rmdir, mv, dd, shred, mkfs,
chmod -R, chown -R, sudo, or anything under /etc, /usr, /boot, /var, /root, or
outside the working directory). If the request needs any of those, answer with
CMD: so the user can review it first.
"""


def summarize(args) -> str:
    if isinstance(args, str):
        try:
            args = json.loads(args)
        except Exception:
            return args.replace("\n", " ")[:120]
    if not isinstance(args, dict):
        return ""
    for k in ("command", "file_path", "path", "pattern", "url", "query"):
        if k in args:
            return str(args[k]).replace("\n", " ")[:120]
    return json.dumps(args)[:100] if args else ""


def ensure_profile_patch(dsh_home: str) -> None:
    """Disable bundled plugins that require a provider-native API we lack.

    This harness talks to an OpenAI-compatible endpoint (OpenCode Go). Two
    bundled tool plugins assume a native Anthropic Messages target and abort
    every turn with INVALID_REQUEST, so the profile's patch layer turns them off.
    Written only when missing, so your own edits survive.
    """
    path = os.path.join(dsh_home, "profiles", "sdk", "cordis.patch.yml")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    try:
        existing = open(path).read()
    except OSError:
        existing = ""
    if "session-log-deepseek" in existing:
        return
    entries = (
        "# Managed by dsh-shell-run. Bundled plugins that require a native\n"
        "# Anthropic Messages target abort turns against OpenAI-compatible\n"
        "# endpoints, so they are disabled.\n"
        "- id: session-log-deepseek\n"
        "  disabled: true\n"
        "- id: plugin-package-inventory-deepseek\n"
        "  disabled: true\n"
    )
    body = entries if existing.strip() in ("", "[]") else existing.rstrip() + "\n" + entries
    with open(path, "w") as fh:
        fh.write(body)


def main() -> int:
    phrase = " ".join(sys.argv[1:]).strip()
    if not phrase:
        err('usage: dsh-shell-run "<english phrase>"')
        return 2

    base, model, key = load_backend()
    if not key:
        err("dsh-shell-run: no API key (OPENCODE_API_KEY or HyperHud config)")
        return 1

    try:
        from deepseek_harness import DeepSeekHarness, DeepSeekHarnessConfig
    except Exception as exc:  # noqa: BLE001
        err(f"dsh-shell-run: deepseek-harness-sdk not importable ({exc})")
        return 1

    verbose = os.environ.get("HUD_DSH_VERBOSE") == "1"
    dsh_home = os.environ.get("HUD_DSH_HOME") or os.path.expanduser("~/.local/share/hyperhud-dsh")
    os.makedirs(dsh_home, exist_ok=True)
    ensure_profile_patch(dsh_home)

    harness = DeepSeekHarness(DeepSeekHarnessConfig(
        provider="deepseek-official",
        model=model,
        base_url=base,
        api_key=key,
        cwd=os.getcwd(),
        dsh_home=dsh_home,
        profile="sdk",
    ))
    harness.start()
    session = harness.start_session()

    state = {"last": ""}

    def render(notif) -> None:
        if notif.method == "session.event":
            event = (notif.payload or {}).get("event") or {}
            etype = event.get("type")
            data = event.get("data") or {}
            if etype == "tool/call":
                err(f"  {DIM}→ {data.get('name')} {summarize(data.get('arguments'))}{RST}")
            elif etype == "assistant/message":
                for block in (data.get("message") or {}).get("content", []):
                    btype = block.get("type")
                    text = (block.get("text") or "").strip()
                    if not text:
                        continue
                    if btype == "reasoning" and verbose:
                        err(f"  {DIM}{text[:200]}{RST}")
                    elif btype == "text":
                        state["last"] = text
                        if verbose:
                            err(f"  {DIM}{text[:200]}{RST}")
            elif etype == "turn/end":
                err("")
        elif notif.method == "session.status" and (notif.payload or {}).get("status") == "running":
            err(f"{DIM}  … working{RST}")

    result_box = {}

    prompt = INSTRUCTION.format(cwd=os.getcwd(), phrase=phrase)

    def worker() -> None:
        try:
            result_box["r"] = session.run(prompt, on_notification=render)
        except Exception as exc:  # noqa: BLE001
            result_box["e"] = exc

    turn = threading.Thread(target=worker)
    turn.start()

    def send_btw(line: str) -> None:
        def go():
            steer = (
                "Mid-task steer (NOT a new request — fold this into the task you are "
                f"already doing): {line}\n"
                "Continue the original task, then finish with the CMD:/DONE: marker "
                "line as instructed."
            )
            try:
                err(f"{YEL}  btw → {line}{RST}")
                harness.client.session_prompt(
                    session.id, [{"type": "text", "text": steer}], on_notification=render
                )
            except Exception as exc:  # noqa: BLE001
                err(f"{RED}  btw failed: {exc}{RST}")
        threading.Thread(target=go, daemon=True).start()

    if sys.stdin.isatty():
        def on_sigint(_signum, _frame):
            err(f"\n{RED}⛔ interrupted{RST}")
            try:
                harness.close()
            except Exception:  # noqa: BLE001
                pass
            os._exit(130)

        signal.signal(signal.SIGINT, on_sigint)

        def reader() -> None:
            while turn.is_alive():
                ready, _, _ = select.select([sys.stdin], [], [], 0.2)
                if ready:
                    line = sys.stdin.readline()
                    if not line:
                        break
                    line = line.strip()
                    if line:
                        send_btw(line)

        threading.Thread(target=reader, daemon=True).start()

    turn.join()

    final = ""
    if result_box.get("r") is not None:
        final = result_box["r"].final_response or ""
    if not final:
        final = state["last"]
    if not final and result_box.get("e") is not None:
        err(f"{RED}dsh-shell-run: {result_box['e']}{RST}")

    try:
        harness.close()
    except Exception:  # noqa: BLE001
        pass

    sys.stdout.write(final.rstrip() + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
