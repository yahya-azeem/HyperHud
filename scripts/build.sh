#!/usr/bin/env bash
# Build hyperhud into ~/.local/bin. Keeps build artifacts off the system disk
# by default (CARGO_TARGET_DIR lives on /tmp, which is RAM-backed tmpfs).
set -euo pipefail
cd "$(dirname "$0")/.."

TGT="${CARGO_TARGET_DIR:-/tmp/hyperhud-target}"
mkdir -p "$TGT"
export CARGO_TARGET_DIR="$TGT"

echo "building (target dir: $TGT)…"
cargo build --release --offline --manifest-path src-tauri/Cargo.toml

BIN="$TGT/release/hyperhud"
mkdir -p "$HOME/.local/bin"
cp -f "$BIN" "$HOME/.local/bin/hyperhud"
echo "installed: $HOME/.local/bin/hyperhud ($(du -h "$HOME/.local/bin/hyperhud" | cut -f1))"