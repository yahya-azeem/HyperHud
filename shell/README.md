# HyperHud Shell Agent

Plain English (or a typo) at the fish prompt becomes a shell command — or a
multi-step task — executed by the **DeepSeek Harness (`dsh`)**. It shares
HyperHud's backend config, streams its work live, and lets you steer it.

```
❯ what is my ip
🤖 dsh…
  … working
🐟 curl -s https://ipinfo.io/ip

❯ make a directory called Notes          # Alt+Enter (make is a real command)
🤖 dsh…
  … working
🐟 mkdir -p Notes

❯ use rizin to change the rodata in hello to bye bye world
🤖 dsh…
  → bash rizin -q -c 'izz~hello world' hello
  → bash rizin -w -q -c 's 0x7520' -c 'wx ...' hello
  → read hello
✔ Patched hello at .rodata 0x7520 and fixed the length immediate; prints "bye bye world!".
```

## Watching and steering it (while it works)

- **Live progress** — every tool call streams to the terminal as it happens
  (`→ bash …`, `→ write …`, `→ read …`), not just at the end.
- **btw / clarifications** — type a line and press Enter while it runs; it is
  spliced into the agent's inbox as a mid-task steer and applied on the next
  step. The original task still finishes and reports.
- **Ctrl-C** — interrupts immediately.

`HUD_DSH_VERBOSE=1` also streams the agent's reasoning.

## How it decides

One DSH session per request. It answers with a marker:

- `CMD: <command>` — a single fish command. The shell runs it. Destructive
  verbs and sensitive paths are **pre-filled for review** instead.
- `DONE: <summary>` — the request needed multiple steps, so DSH carried it
  out with its own tools (in your working directory) and summarized.

No subcommands. `ai`/`aido` are gone.

## Triggers

| Trigger | Scope |
|---|---|
| Unknown command, 2+ words | automatic |
| **Alt+Enter** | any line, including one starting with a real command |
| `hud-shell-term` / "DSH Shell" desktop entry | opens a terminal with the agent (HUD/rofi -> shell) |

## HyperHud integration

- **Shared backend** — the runner reads `~/.config/hyperhud/config.json`
  (`api_base`, `model`) and resolves the key exactly like HyperHud's `config.rs`:
  `OPENCODE_API_KEY` → config `api_key` → `opencode/auth.json` `opencode-go.key`
  → `OPENROUTER_API_KEY` → config `openrouter_api_key`. One backend, one key.
- **shell → HUD** — the fish `hud` function toggles the overlay.
- **HUD → shell** — `bin/hud-shell-term` opens a terminal running fish; the
  installer adds a "DSH Shell" desktop entry.

## The DSH instance

Deliberately small: its own `DSH_HOME` (`~/.local/share/hyperhud-dsh`), the
SDK `sdk` profile, no MCP, no web UI. It **reuses** the ~270 MB runtime already
installed by `deepseek-harness-sdk` instead of duplicating it. Provider wiring
is env-only (`DEEPSEEK_API_KEY`, `DEEPSEEK_BASE_URL`, `DEEPSEEK_DEFAULT_MODEL`).

The interactive front-end (`lib/dsh_shell_agent.py`) runs under any Python that
can `import deepseek_harness`; `bin/dsh-shell-run` finds one automatically (or
set `HUD_DSH_PYTHON`).

### Known limits of this DSH build

- **No graceful cancel** — `session/cancel` is not an RPC in this build, so
  Ctrl-C hard-kills the turn. There is no in-place cancel.
- **No resume across runs** — reattaching to a saved session errors
  (`session already exists`), so each request is a fresh session.
- btw takes effect on the agent's **next step**, not mid-tool-call.

## Install

```sh
shell/install.sh
# then open a new fish shell
```

## Files

```
bin/dsh-shell-run        entry point: finds Python, runs the front-end
bin/hud-shell-term       launch a shell-agent terminal
lib/dsh_shell_agent.py   interactive SDK front-end (stream / btw / interrupt)
fish/conf.d/             knobs + Alt+Enter bindings
fish/functions/          handler, marker glue, risk check, `hud` toggle
install.sh               symlinks everything into ~/.config/fish and PATH
```

## Tuning

```fish
set -g __fish_ai_enabled 0        # disable the automatic handler
set -g __fish_ai_confirm_all 1    # confirm every generated command
set -g __fish_ai_min_words 3      # require longer phrases
```

Edit the danger lists in `fish/conf.d/50-ai-shell.fish` for your own
sensitive paths and verbs.
