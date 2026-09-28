#!/usr/bin/env bash
# Install rofi-launchable desktop entries into ~/.local/share/applications.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APPS="$HOME/.local/share/applications"
mkdir -p "$APPS"

cat > "$APPS/hyperhud-sandbox.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=HyperHud Sandbox
GenericName=Isolated Meeting Desktop
Comment=Open the isolated virtual display in a VNC viewer window
Exec=$ROOT/scripts/launcher.sh
TryExec=gvncviewer
Icon=video-display
Terminal=false
Categories=Network;
Keywords=vnc;sandbox;meeting;zoom;isolated;hyperhud;
StartupWMClass=Gvncviewer
EOF

cat > "$APPS/hyperhud-sandbox-stop.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=HyperHud Sandbox Stop
Comment=Tear down the isolated virtual display
Exec=bash $ROOT/scripts/sandbox.sh stop
Icon=process-stop
Terminal=false
Categories=Utility;
NoDisplay=false
EOF

command -v desktop-file-validate >/dev/null 2>&1 && \
  desktop-file-validate "$APPS/hyperhud-sandbox.desktop" "$APPS/hyperhud-sandbox-stop.desktop" || true
command -v update-desktop-database >/dev/null 2>&1 && \
  update-desktop-database "$APPS" >/dev/null 2>&1 || true

echo "installed:"
echo "  $APPS/hyperhud-sandbox.desktop"
echo "  $APPS/hyperhud-sandbox-stop.desktop"
