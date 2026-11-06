#!/usr/bin/env bash
# Install the HyperHud shell agent: symlink the fish integration into
# ~/.config/fish, put the binaries on PATH, create the DSH home, and add a
# desktop entry that opens a terminal with the shell agent.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FISHFUN="$HOME/.config/fish/functions"
FISHCONF="$HOME/.config/fish/conf.d"
BIN="$HOME/.local/bin"
APPL="$HOME/.local/share/applications"
DSH_HOME="${HUD_DSH_HOME:-$HOME/.local/share/hyperhud-dsh}"

mkdir -p "$FISHFUN" "$FISHCONF" "$BIN" "$APPL" "$DSH_HOME"
chmod +x "$ROOT"/bin/*

# fish functions (symlinked, so the repo is the source of truth)
for f in "$ROOT"/fish/functions/*.fish; do
    ln -sfn "$f" "$FISHFUN/$(basename "$f")"
done

# conf.d
ln -sfn "$ROOT/fish/conf.d/50-ai-shell.fish" "$FISHCONF/50-ai-shell.fish"

# Remove the obsolete opencode-era files this replaced.
for old in ai.fish aido.fish __fish_ai_translate.fish; do
    rm -f "$FISHFUN/$old"
done

# binaries
ln -sfn "$ROOT/bin/dsh-shell-run" "$BIN/dsh-shell-run"
ln -sfn "$ROOT/bin/hud-shell-term" "$BIN/hud-shell-term"

# Desktop entry: launch a shell-agent terminal (HUD/rofi -> shell).
cat > "$APPL/dsh-shell.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=DSH Shell
Comment=Terminal with the DeepSeek Harness shell agent
Exec=$BIN/hud-shell-term
Icon=utilities-terminal
Terminal=false
Categories=System;Utility;
Keywords=ai;shell;dsh;hyperhud;
EOF

echo "installed:"
echo "  fish functions -> $FISHFUN (symlinks)"
echo "  runner         -> $BIN/dsh-shell-run"
echo "  launcher       -> $BIN/hud-shell-term"
echo "  desktop entry  -> $APPL/dsh-shell.desktop"
echo "  DSH home       -> $DSH_HOME"
echo
echo "Open a new fish shell to load it (or: source $FISHCONF/50-ai-shell.fish)"
