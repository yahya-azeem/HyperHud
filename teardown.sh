#!/usr/bin/env bash
# HyperHud teardown — reverses bootstrap.sh exactly.
set -euo pipefail

STATE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/hyperhud"
STATE="$STATE_DIR/state"
PID_DIR="$STATE_DIR/pids"

[ -f "$STATE" ] || { echo "nothing to tear down"; exit 0; }

# 1. stop background processes
for pidfile in "$PID_DIR"/*.pid; do
  [ -f "$pidfile" ] || continue
  kill "$(cat "$pidfile")" 2>/dev/null || true
  rm -f "$pidfile"
done

# 2. unload pipewire modules (null sinks / loopbacks)
grep '^MOD_' "$STATE" | while IFS='=' read -r _key mod; do
  [ -n "$mod" ] && pactl unload-module "$mod" 2>/dev/null || true
done

# 3. clear runtime window rules (hud-float, hud-focus, hud-nocapture)
hyprctl reload >/dev/null 2>&1 || true

# 4. stop the sandbox if bootstrap started it
if grep -q '^SANDBOX=1$' "$STATE" 2>/dev/null; then
  ROOT="$(cd "$(dirname "$0")" && pwd)"
  bash "$ROOT/scripts/sandbox.sh" stop || true
fi

rm -f "$STATE"
echo "hyperhud torn down"