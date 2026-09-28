#!/usr/bin/env bash
# Rofi/desktop-entry launcher: make sure the sandbox is up, then open the
# viewer on the host desktop. Safe to invoke repeatedly.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
LOG_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/hyperhud/sandbox"
mkdir -p "$LOG_DIR"

if ! bash "$ROOT/scripts/sandbox.sh" start >>"$LOG_DIR/launcher.log" 2>&1; then
    notify-send -a "HyperHud" "Sandbox failed to start" "see $LOG_DIR/launcher.log" 2>/dev/null || true
    exit 1
fi
exec bash "$ROOT/scripts/sandbox.sh" view
