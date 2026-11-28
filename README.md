# HyperHud — stealth cognitive HUD for Hyprland

A multi-modal context synthesizer built around **display isolation**: your
meeting app runs inside a headless virtual X display (`Xvfb :99`) that is
streamed to your real monitor over loopback VNC. Everything you keep on the
host desktop — reference docs, IDE, terminals, and the hyperhud overlay
itself — sits *outside* what the meeting app can ever capture.

```
+-------------------------------------------------------------+
| HOST SYSTEM (your physical monitor, Hyprland)               |
|                                                             |
|  [ reference windows / IDE / terminal ]  <-- over anything   |
|  [ hyperhud HUD overlay                 ]  <-- no_screen_share
|  [ VNC viewer window                    ]  <-- shows :99     |
|            ^                                                |
+------------|------------------------------------------------+
             | loopback VNC (127.0.0.1:5901, localhost only)
+------------v------------------------------------------------+

| HEADLESS DISPLAY (Xvfb :99, lives in RAM)                   |
|                                                             |
|  [ meeting app: zoom / firefox / teams ] <-- isolated layer |
|  [ webcam / microphone                 ] <-- shared natively|
|                                                             |
+-------------------------------------------------------------+
```

## Why this beats capture-masking

- A screen share started **inside** the sandbox is structurally limited to
  display `:99`. It cannot see your host desktop at all — not as a black
  rectangle, not at all.
- Reference material layered over the viewer window never enters the share,
  so you can read notes directly "on top of" the call.
- The HUD's vision capture reads the `:99` root window — exactly the frames
  participants receive, with none of your host-side clutter.

The old mode (HUD floating on eDP-1 behind `no_screen_share`, sharing the
whole desktop) still works: `bash bootstrap.sh` without flags.

## Setup

1. Dependencies:
   - `xorg-server-xvfb` + `tigervnc` or `x11vnc` (nix works too —
     `~/.nix-profile/bin/{Xvfb,x11vnc}` is auto-detected)
   - a VNC viewer: `gvncviewer` (gtk-vnc) or TigerVNC's `vncviewer`
   - `ffmpeg`, ImageMagick `import`, `grim`, `parec` (pipewire-pulse)
2. Copy `config.example.json` to `~/.config/hyperhud/config.json`. The default
   backend is **OpenCode Go** (`api_base` + `model: deepseek-v4.1-flash`, a
   reasoning model with vision). The key comes from `OPENCODE_API_KEY` or, if
   unset, from the OpenCode CLI's stored `opencode-go` credential; keep
   `"headless_output": ":99"` (sandbox capture).
3. Build: `bash scripts/build.sh` → installs `~/.local/bin/hyperhud`.

## Run

```bash
bash bootstrap.sh --sandbox        # sandbox + audio matrix + HUD
scripts/sandbox.sh app zoom        # launch the meeting app INSIDE :99
scripts/sandbox.sh view            # viewer window on your desktop
```

Place whatever you want over the viewer — it can't leak. In the meeting app,
share "Screen 1": that is the virtual display, seen only by participants.

Other commands:

```bash
scripts/sandbox.sh status          # what's up (xvfb / vnc / apps)
scripts/sandbox.sh stop            # tear the sandbox down
bash teardown.sh                   # reverse bootstrap entirely
```

Notes:

- The default display is `:99` — deliberately **not** `:1`, which is your
  running XWayland server. Override with `HYPERHUD_SANDBOX_DISPLAY`,
  `HYPERHUD_SANDBOX_PORT`, `HYPERHUD_SANDBOX_SIZE`.
- Apps are launched with Wayland env handles scrubbed
  (`WAYLAND_DISPLAY` unset, `XDG_SESSION_TYPE=x11`), so browsers/Electron apps
  use their X11 capture path instead of asking your host compositor for a
  portal screencast.
- The sandbox runs its own tiny desktop: **i3 + i3status** (from an isolated
  nix profile at `~/.local/share/hyperhud-profile`), so windows tile, resize
  and behave normally inside the viewer. `$mod` is **Alt**, not Super — Super
  would fire your host Hyprland binds while the viewer has focus. `Alt+Enter`
  terminal (kitty/alacritty), `Alt+d` rofi, `Alt+hjkl` focus/tiling,
  `Alt+1..5` workspaces. Skip it with `HYPERHUD_SANDBOX_NODESKTOP=1`.

## Peripherals

- **Webcam & mic**: the app reads `/dev/video*` and the host PipeWire/Pulse
  session directly (same user), no device forwarding needed.
- **Audio mixing**: bootstrap creates the `meeting_matrix` null sink +
  `rust_capture_node` virtual source for STT; link the meeting app's monitor
  into it with `pw-link`.
- **Latency**: x11vnc on loopback streams raw updates; measured ~6 MB/frame
  at sub-10 ms per frame for a 1600x1000 buffer — imperceptible locally.

## HUD overlay

- The HUD is a **floating, translucent overlay** shown **top-centre, just
  below the top edge** (`hud_anchor`, default `top-center`; also `top-right`,
  `center-right`, `bottom-center`). It sits above tiled windows and is not part
  of the tiling layout, and it is fully transparent while collapsed so it can't
  flash on screen during workspace switches. It never takes keyboard focus on
  its own, so your active window keeps focus — click the panel if you want to
  type a follow-up.
- It is **proactive on summon**: it grabs a fresh frame and says what's going on
  plus the most useful next step, with no typed query needed. Re-analysing on
  every new speech chunk is **off by default** (`proactive_on_speech`) to avoid a
  model call every few seconds. Set `"proactive": false` (or
  `HYPERHUD_PROACTIVE=0`) to make it query-only.
- Re-read the captured window on demand with **`SUPER + R`** (`reread_key`,
  default `SUPER + R`; set to `none` to skip) or `hyperhud --reread`. The bind
  is registered in Hyprland at startup and brings the overlay up if hidden.
- Move the cursor to the **top-right corner** (or bind
  `hyperhud --toggle`) to show it. It stays up while a read is running and for
  `hud_hide_delay_secs` (default 8) after the cursor leaves, so answers don't
  vanish mid-stream.
- Queries grab a JPEG frame of the configured source. `headless_output`
  starting with `:` uses ImageMagick against that X display (whole sandbox
  screen); otherwise grim captures the **focused Hyprland window** by default,
  skipping the HUD's own overlay, and falls back to the named output when no
  suitable window is found. Set `"capture_focused_window": false` (or
  `HYPERHUD_CAPTURE_FOCUSED_WINDOW=0`) to capture the full output instead.
- The HUD window keeps its `no_screen_share` rule as defense-in-depth even
  though host content is already out of the share path in sandbox mode.
- Answers use an "output the code, not the instructions" system prompt
  (`system_prompt` in config). When the screen shows code, a bug, or an error,
  it writes the complete, pasteable code instead of step-by-step guidance;
  otherwise it stays terse.
- Speed: `fast_mode` (default true) sends `thinking: disabled` and
  `reasoning_effort: low` to the provider, hides the model's deliberation, and
  caps the answer at `max_output_tokens` (default 1600). On a code prompt this
  measured 3.2 s -> 1.3 s and removed 1,414 characters of hidden reasoning.
- **Meetings:** Zoom, Microsoft Teams, Google Meet and Webex are read-only
  context sources too. For web meetings the helper reads the DOM (Firefox
  Marionette) or the accessibility tree and pulls out the meeting title,
  participants, chat and live captions/transcript. Native Zoom/Teams windows
  use AT-SPI; open the chat and caption panels so their text is exposed. No
  audio or video is recorded — it only reads what is already on screen, and
  only when you explicitly ask. Meeting content is sent to your model provider
  like any other context; turn `browser_context` off if that is not acceptable.
- If the active window is a browser, HyperHud also attaches the active tab's
  accessible text from AT-SPI (the tree a screen reader uses): page text below
  the fold, small type, form values, and a role-tagged outline (`<link>`,
  `<button>`, `<entry>`). It is read-only — no focusing, clicking, selection, or
  clipboard use — and gives the model context the JPEG frame may crop. When the
  HUD itself has focus it falls back to the browser that was focused just
  before, so typing in the HUD still sees the page behind it. Disable with
  `"browser_context": false`, or tune `browser_context_max_chars` (default
  24000) and `browser_context_timeout_ms` (default 2500). The helper lives at
  `scripts/browser-context.py` (installed as `~/.local/bin/browser-context`).
  When the page can be reached directly, that beats the accessibility tree.
  Firefox: `~/.local/bin/firefox` adds `--marionette`, and the main profile's
  `user.js` pins it to port 2829, so the helper can read the page DOM and the
  full Monaco/CodeMirror model (HackerRank's editor is Monaco; accessibility
  exposes one line, the model has all 88). It also lets HackerRank's public
  challenge API supply the statement as Markdown with TeX, restoring formulas
  that MathJax draws as SVG. Restart Firefox once for the flag to take effect.
  Chromium: `~/.local/bin/chromium` adds `--force-renderer-accessibility` (the
  browser must be fully quit and reopened once), which is enough for the
  accessibility path. Full editor models in Chromium need a DevTools port:
  the helper uses one if `HYPERHUD_CDP_PORT` is set (or 9223/9222 responds),
  which is opt-in because a local debugging port is a larger security surface.
  For an already-running Chromium, tick **Native accessibility API support** at
  `chrome://accessibility`. Google Chrome and Brave work the same way.

## Computer use (Jev port)

HyperHud ports the portable core of
[savka777/jev-use](https://github.com/savka777/jev-use) — its command parser, the
"Hey Jev" wake phrase, and the command→steps planner. Phase 1 turns a typed
command into an ordered plan and shows it in the HUD:

```bash
hyperhud --plan "Open wikipedia.org, search solar eclipse and click the first result"
```

Planning uses your configured provider/model (OpenCode Go by default; `--plan`
talks to the running HUD over its control socket).

Phase 2 adds execution of the deterministic steps:

```bash
hyperhud --run "Type hyperhud run test and press return"
```

`--run` plans, then performs the steps that need no on-screen grounding —
`open_app`, `open_url`, `open_folder`, `quit_app`, `press_key`, `type_text`,
`scroll`, `skip` — using `wtype` (typing/keys), `ydotool` (clicks/scroll) and
Hyprland (window focus, exact pointer placement). Requires `wtype` and, for
clicks/scroll, `ydotool` with the **`ydotoold` daemon running** (it needs
`/dev/uinput` access; a udev rule or the `input` group is typical).

On-screen steps (`click`, `focus_input`, `menu`, targeted `type_text`) are
grounded: HyperHud reads the app's **AT-SPI2** tree (an embedded Python helper
using `pygobject`) and picks the target with a **Jev-compatible decision
endpoint** — either TypeSafe `systemone` or a local **Laya**.

### Laya (default, local and free)

[Laya](https://github.com/NandaKishorM/laya) (Convai Innovations) is a
non-autoregressive decision model that answers typed `choice`/`score`/`noul`
questions in one forward pass. `laya-serve` speaks the **same `POST
/v1/systemone` protocol** as TypeSafe Jev, so HyperHud just points at it:

```bash
uv venv --python 3.12 ~/.local/share/hyperhud/laya-venv
uv pip install --python ~/.local/share/hyperhud/laya-venv/bin/python "laya[serve]"
# CPU-only torch (avoids ~3GB of unusable NVIDIA CUDA libs on non-NVIDIA hosts):
uv pip install --python ~/.local/share/hyperhud/laya-venv/bin/python --reinstall-package torch --torch-backend=cpu "torch"
```

Run it as a `systemd --user` service so it survives reboots
(`~/.config/systemd/user/laya-serve.service`, English-only, loopback):

```ini
[Service]
Environment=USE_TF=0
Environment=LAYA_DEVICE=cpu
Environment=LAYA_PRELOAD=1
Environment=LAYA_MODELS=english
Environment=LAYA_MAX_LOADED=1
Environment=LAYA_THREADS=4
Environment=LAYA_HOST=127.0.0.1
Environment=LAYA_PORT=8000
ExecStart=%h/.local/share/hyperhud/laya-venv/bin/laya-serve
Restart=on-failure

[Install]
WantedBy=default.target
```

```bash
systemctl --user enable --now laya-serve.service
systemctl --user status laya-serve.service
curl -s 127.0.0.1:8000/health
```

```json
"decision_url": "http://127.0.0.1:8000/v1/systemone"
```

No API key needed (unless `laya-serve` was started with `LAYA_API_KEY`), and it
runs on CPU — no per-call cost. Set `"decision_url"` to the TypeSafe URL (or set
`typesafe_api_key`, which selects it automatically) to use TypeSafe instead. No
endpoint at all falls back to the configured chat model for target selection.

AT-SPI coverage depends on the app: GTK/Qt apps expose a tree, but browsers and
terminals often don't — Firefox needs `GNOME_ACCESSIBILITY=1` (or
`toolkit-accessibility true`) and Chromium needs `--force-renderer-accessibility`.
When an app exposes no tree, HyperHud falls back to **vision**: it screenshots
the focused window, asks the vision model for the target's pixel coordinates and
maps them back to the screen. `hyperhud --locate "<target>"` reports where it
would click, without clicking.

### Safeguards

- **`blocked_keys`** (default `["escape"]`): keys HyperHud will never press. A
  step that tries one is refused and reported, so a stray command can't, say,
  kill your editor or agent.
- **`dry_run`** (default false): plan and display, but execute nothing.
- **Voice loop guard**: an identical voice command repeated within
  `voice_command_cooldown_secs` (default 8) is ignored.
- **Voice mode auto-off**: voice mode turns itself off after
  `voice_mode_timeout_secs` (default 120).
- **Voice off by default**: only `"Hey Jev …"` runs commands unless you press
  the voice-mode toggle.
- **Killswitch**: `SUPER + SHIFT + Escape` / `hyperhud --kill` aborts everything.
- **HUD excluded**: captures and the focused window never target HyperHud itself.

## Voice commands

With a speech engine configured (`stt_cmd`), you can speak commands:

- Say **"Hey Jev, open Firefox and search rust"** — the wake phrase must lead the
  utterance; the rest is planned and executed.
- Or press **SUPER + SHIFT + V** (`voice_key`) to toggle **voice mode** and run
  bare utterances without the wake phrase; toggle it off the same way.

Config: `voice_commands` (default true), `voice_wake_phrase` (`"Hey Jev"`),
`stt_cmd` (any CLI that turns WAV into text on stdout), `stt_interval_secs`.
Speech is captured from `audio_source` (default the meeting matrix).

No engine is bundled. whisper.cpp works:

```bash
nix profile install nixpkgs#whisper-cpp
# then point stt_cmd at a model:
```
```json
"stt_cmd": ["whisper-cli", "-m", "/path/ggml-base.en.bin", "-f", "{file}", "-nt", "-np"]
```

## Killswitch

Emergency stop for executed commands. Press **SUPER + SHIFT + Escape**
(`kill_key`) or run `hyperhud --kill`: it aborts any in-flight planning or
execution, stops typing/clicking, hides the HUD and terminates HyperHud. If the
control socket is unresponsive it still kills the process.

## Speech-to-text (optional)

No STT engine bundled. Point `stt_cmd` at any CLI that turns WAV into text:

```json
"stt_cmd": ["whisper-cli", "-m", "base", "-f", "{file}"]
```

16 kHz mono WAV chunks hit `{file}`; stdout joins the rolling transcript.
Without it the HUD runs manual-only and shows a warning dot.

## Configuration

See `config.example.json`. Env overrides: `OPENCODE_API_KEY` (Go key; falls
back to the OpenCode CLI credential, then `OPENROUTER_API_KEY`),
`HYPERHUD_API_BASE`, `HYPERHUD_MODEL`, `HYPERHUD_HEADLESS` (e.g. `:99` or an
output name), `HYPERHUD_PHYSICAL`, `HYPERHUD_AUDIO_SOURCE`,
`HYPERHUD_CAPTURE_FOCUSED_WINDOW` (`0`/`false` disables window capture),
`HYPERHUD_PROACTIVE` (`0`/`false` disables auto-analysis), `TYPESAFE_API_KEY`
(action chooser).

## Notes

- Sandbox processes are ordinary user processes — nothing touches your
  Hyprland config, monitors, or inputs. `teardown.sh` removes everything it
  created; window rules are runtime-only via `hyprctl eval`.
