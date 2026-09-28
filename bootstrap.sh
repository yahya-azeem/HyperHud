#!/usr/bin/env bash
# HyperHud bootstrap.
#
# Modes:
#   bash bootstrap.sh              HUD overlay + audio matrix (legacy mode:
#                                  HUD hides behind no_screen_share)
#   bash bootstrap.sh --hud        HUD only, keep your current audio
#   bash bootstrap.sh --sandbox    isolated sandbox mode (recommended): meeting
#                                  app runs in a virtual X display streamed
#                                  over loopback VNC; capture reads that
#                                  display directly. Revert: bash teardown.sh
set -euo pipefail

STATE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/hyperhud"
STATE="$STATE_DIR/state"
PID_DIR="$STATE_DIR/pids"
mkdir -p "$STATE_DIR" "$PID_DIR"
: > "$STATE"

ROOT="$(cd "$(dirname "$0")" && pwd)"

WANT_SANDBOX=0
WANT_HUD_ONLY=0
for a in "$@"; do
  case "$a" in
    --sandbox) WANT_SANDBOX=1 ;;
    --hud)     WANT_HUD_ONLY=1 ;;
    *) echo "unknown flag: $a" >&2; exit 2 ;;
  esac
done

need() { command -v "$1" >/dev/null 2>&1 || { echo "error: $1 not found"; exit 1; }; }
need hyprctl

if [ "$WANT_HUD_ONLY" != 1 ]; then
  need pactl
  need pw-loopback
  need pw-cli
fi

if [ "$WANT_SANDBOX" = 1 ]; then
  # headless virtual display + loopback VNC (idempotent)
  bash "$ROOT/scripts/sandbox.sh" start
  echo "SANDBOX=1" >> "$STATE"
fi

# --- physical monitor detection ---
PHYS=$(hyprctl -j monitors | python3 -c '
import json,sys
ms = json.load(sys.stdin)
for m in ms:
    if not m["name"].startswith("HEADLESS"):
        print(m["name"]); break
')
[ -n "$PHYS" ] || { echo "error: no physical monitor found"; exit 1; }
echo "PHYS=$PHYS" >> "$STATE"

if [ "$WANT_HUD_ONLY" != 1 ]; then
  # --- audio mixing matrix ---
  MEETING=$(pactl load-module module-null-sink media.class=Audio/Sink sink_name=meeting_matrix channel_map=stereo)
  echo "MOD_MEETING=$MEETING" >> "$STATE"

  DEF_SRC=$(pactl get-default-source 2>/dev/null || true)
  if [ -n "$DEF_SRC" ] && [ "$DEF_SRC" != "null" ]; then
    MIC_LB=$(pactl load-module module-loopback source="$DEF_SRC" sink=meeting_matrix latency_msec=50 2>/dev/null || true)
    [ -n "$MIC_LB" ] && echo "MOD_MICLOOP=$MIC_LB" >> "$STATE"
  fi

  # virtual capture source the backend records from (matrix -> rust_capture_node)
  if ! pw-cli list-objects Node 2>/dev/null | grep -q 'node.name = "rust_capture_node"'; then
    nohup pw-loopback \
      --capture-props='node.target=meeting_matrix' \
      --playback-props='media.class=Audio/Source node.name=rust_capture_node' \
      >"$STATE_DIR/loopback.log" 2>&1 &
    echo $! > "$PID_DIR/loopback.pid"
  fi

  echo "virtual source: meeting_matrix / rust_capture_node (link your meeting app's monitor with: pw-link <app>.monitor_FL meeting_matrix.playback_FL)"
fi

# --- compositor window rules ---
# no_screen_share: the HUD is visible to you on the physical display but its
# content is masked out of every screencopy/portal capture (black rectangle
# behind the window), so nothing leaks through even though the panel is
# translucent. In --sandbox mode this is pure defense-in-depth: nothing on the
# host is in the share path at all, because the share comes out of the virtual
# display.
#
# float + passive focus: the HUD is a free-floating overlay that never grabs
# keyboard focus on its own. no_initial_focus stops it focusing when it maps,
# no_follow_mouse stops hover from focusing it, and focus_on_activate ignores
# the webview's raise requests. It stays clickable so you can click in to type.
HUD_CLASS='^(hyperhud|stealth-hud|dev\\.hyperhud\\.stealth)$'
hyprctl eval "hl.window_rule({ name=\"hud-float\", match={class=\"$HUD_CLASS\"}, float=true, pin=true, no_blur=true, no_shadow=true })" >/dev/null
hyprctl eval "hl.window_rule({ name=\"hud-focus\", match={class=\"$HUD_CLASS\"}, no_initial_focus=true, no_follow_mouse=true, focus_on_activate=false })" >/dev/null
hyprctl eval "hl.window_rule({ name=\"hud-nocapture\", match={class=\"$HUD_CLASS\"}, no_screen_share=true })" >/dev/null

# --- launch HUD ---
HUD_BIN="${HYPERHUD_BIN:-$HOME/.local/bin/hyperhud}"
[ -x "$HUD_BIN" ] || { echo "warning: $HUD_BIN not found — build it with: bash scripts/build.sh"; }

if [ -x "$HUD_BIN" ]; then
  if [ "$WANT_SANDBOX" = 1 ]; then
    # point the HUD's vision capture at the sandbox display (":99")
    nohup env HYPERHUD_HEADLESS=":${HYPERHUD_SANDBOX_DISPLAY:-99}" "$HUD_BIN" >"$STATE_DIR/hud.log" 2>&1 &
  else
    nohup "$HUD_BIN" >"$STATE_DIR/hud.log" 2>&1 &
  fi
  echo $! > "$PID_DIR/hud.pid"
  echo "hyperhud running (pid $(cat "$PID_DIR/hud.pid"))"
fi

echo "done. teardown with: bash teardown.sh"