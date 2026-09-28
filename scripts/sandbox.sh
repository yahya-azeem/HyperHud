#!/usr/bin/env bash
# HyperHud sandbox — isolated virtual X11 display + loopback VNC stream.
#
# The meeting app runs inside a headless Xvfb display that lives only in RAM.
# A VNC server exports exactly that display to localhost, and you watch it
# through a viewer window on your real desktop. Any screen share initiated
# inside the sandbox is structurally limited to the virtual display — it can
# never see windows you place over the viewer on your monitor (docs, IDE,
# the hyperhud overlay).
#
# Usage:
#   scripts/sandbox.sh start [--fresh] [--size WxHxD] [APP [ARGS...]]
#   scripts/sandbox.sh app   CMD [ARGS...]      launch CMD inside the sandbox
#   scripts/sandbox.sh view                  open a VNC viewer on your desktop
#   scripts/sandbox.sh status
#   scripts/sandbox.sh stop
#
# Env overrides: HYPERHUD_SANDBOX_DISPLAY (:99), HYPERHUD_SANDBOX_PORT (5901),
# HYPERHUD_SANDBOX_SIZE (1600x1000x24).
set -euo pipefail

DISP="${HYPERHUD_SANDBOX_DISPLAY:-99}"
PORT="${HYPERHUD_SANDBOX_PORT:-5901}"
SIZE="${HYPERHUD_SANDBOX_SIZE:-1600x1000x24}"
HOST="127.0.0.1"

STATE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/hyperhud/sandbox"
mkdir -p "$STATE_DIR/apps"
XVFB_PIDFILE="$STATE_DIR/xvfb.pid"
VNC_PIDFILE="$STATE_DIR/vnc.pid"
DESKTOP_PIDFILE="$STATE_DIR/desktop.pid"
XVFB_LOG="$STATE_DIR/xvfb.log"
VNC_LOG="$STATE_DIR/vnc.log"

# --- in-sandbox desktop (WM + bar), isolated from your Hyprland session ---
# Lives in its own nix profile so your real environment stays untouched.
# $mod is Alt on purpose: Super keypresses would trigger YOUR Hyprland binds
# even while the viewer window has focus.
DESKTOP_PROFILE="${HYPERHUD_SANDBOX_PROFILE:-$HOME/.local/share/hyperhud-profile}"
DESKTOP_DIR="$STATE_DIR/desktop"
I3_CONF="$DESKTOP_DIR/i3.conf"
I3STATUS_CONF="$DESKTOP_DIR/i3status.conf"

pick_term() {
  for t in kitty alacritty st urxvt xterm; do
    command -v "$t" >/dev/null 2>&1 && { echo "$t"; return; }
  done
}

gen_desktop_configs() {
  mkdir -p "$DESKTOP_DIR"
  local term; term=$(pick_term || true)
  cat > "$I3STATUS_CONF" <<'EOF'
general { colors = true interval = 5 color_good = '#a6e3a1' color_degraded = '#f9e2af' color_bad = '#f38ba8' }
order += "load"
order += "tztime local"
load { format = "%1min load" }
tztime local { format = "%a %d %b  %H:%M" }
EOF
  cat > "$I3_CONF" <<EOF
# hyperhud sandbox desktop — generated, do not edit by hand
font pango:monospace 10
set \$mod Mod1
set \$term ${term:-kitty}

default_orientation auto
workspace_auto_back_and_forth yes
for_window [class=".*"] border pixel 2
hide_edge_borders smart

bindsym \$mod+Return exec \$term
bindsym \$mod+d exec rofi -show drun
bindsym \$mod+r exec rofi -show run
bindsym \$mod+Shift+q kill
bindsym \$mod+f fullscreen toggle

bindsym \$mod+h focus left
bindsym \$mod+j focus down
bindsym \$mod+k focus up
bindsym \$mod+l focus right
bindsym \$mod+Left focus left
bindsym \$mod+Down focus down
bindsym \$mod+Up focus up
bindsym \$mod+Right focus right

bindsym \$mod+Shift+h move left
bindsym \$mod+Shift+j move down
bindsym \$mod+Shift+k move up
bindsym \$mod+Shift+l move right
bindsym \$mod+Shift+Left move left
bindsym \$mod+Shift+Down move down
bindsym \$mod+Shift+Up move up
bindsym \$mod+Shift+Right move right

bindsym \$mod+b split h
bindsym \$mod+v split v
bindsym \$mod+s layout stacking
bindsym \$mod+w layout tabbed
bindsym \$mod+e layout toggle split
bindsym \$mod+Shift+space floating toggle
bindsym \$mod+space focus mode_toggle

bindsym \$mod+1 workspace number 1
bindsym \$mod+2 workspace number 2
bindsym \$mod+3 workspace number 3
bindsym \$mod+4 workspace number 4
bindsym \$mod+5 workspace number 5
bindsym \$mod+Shift+1 move container to workspace number 1
bindsym \$mod+Shift+2 move container to workspace number 2
bindsym \$mod+Shift+3 move container to workspace number 3
bindsym \$mod+Shift+4 move container to workspace number 4
bindsym \$mod+Shift+5 move container to workspace number 5

exec_always --no-startup-id ${DESKTOP_PROFILE}/bin/xsetroot -solid '#181825'
bar {
    position top
    status_command ${DESKTOP_PROFILE}/bin/i3status -c ${I3STATUS_CONF}
    separator_symbol "  "
    colors {
        background #11111b
        statusline #cdd6f4
        focused_workspace_text #cba6f7
        inactive_workspace_text #6c7086
    }
}
EOF
}

wm_alive() { pgrep -f -- "-c $I3_CONF\$" >/dev/null 2>&1; }

start_desktop() {
  gen_desktop_configs
  if wm_alive; then echo "desktop already running"; return 0; fi
  local stale
  stale=$(pgrep -f -- "-c $I3_CONF\$" 2>/dev/null || true)
  [ -n "$stale" ] && kill $stale 2>/dev/null || true
  sleep 0.2
  local envargs=()
  mapfile -t envargs < <(sandbox_env_args)
  setsid env "${envargs[@]}" PATH="$DESKTOP_PROFILE/bin:$PATH" \
    "$DESKTOP_PROFILE/bin/i3" -c "$I3_CONF" >"$STATE_DIR/desktop.log" 2>&1 < /dev/null &
  echo $! > "$DESKTOP_PIDFILE"
  sleep 1
  if wm_alive; then echo "desktop up (i3 + i3status, \$mod=Alt)"; else
    echo "warning: i3 may not have started (see $STATE_DIR/desktop.log)" >&2
  fi
}

find_bin() { command -v "$1" 2>/dev/null || { [ -x "$HOME/.nix-profile/bin/$1" ] && echo "$HOME/.nix-profile/bin/$1"; }; }

alive() { [ -n "${1:-}" ] && kill -0 "$1" 2>/dev/null; }

display_up() { [ -S "/tmp/.X11-unix/X$DISP" ] && DISPLAY=":$DISP" xrandr >/dev/null 2>&1; }

rfb_port_serving_our_display() {
  # pid on $PORT whose cmdline targets our display AND port answers RFB handshake
  local pids p
  pids=$(pgrep -f "x11vnc .*-rfbport ${PORT}( |$)" 2>/dev/null || true)
  for p in $pids; do
    if tr '\0' ' ' < "/proc/$p/cmdline" 2>/dev/null | grep -q -- "-display :$DISP "; then
      if timeout 2 bash -c "exec 3<>/dev/tcp/$HOST/$PORT && head -c 3 <&3 | grep -q RFB" 2>/dev/null; then
        echo "$p"; return 0
      fi
    fi
  done
  return 1
}

start_xvfb() {
  if display_up; then
    # adopt the healthy instance so `stop` can manage it too
    local owner
    owner=$(pgrep -f "Xvfb :$DISP( |$)" 2>/dev/null | head -n1 || true)
    [ -n "$owner" ] && echo "$owner" > "$XVFB_PIDFILE"
    return 0
  fi
  # stale process holding our display socket? clean it up (it serves nothing)
  local stale
  stale=$(pgrep -f "Xvfb :$DISP( |$)" 2>/dev/null || true)
  [ -n "$stale" ] && kill $stale 2>/dev/null || true
  sleep 0.3
  # dead server can leave a lock behind that makes Xvfb refuse to start
  [ -e "/tmp/.X11-unix/X$DISP-lock" ] && ! pgrep -f -- "Xvfb :$DISP( |$)" >/dev/null 2>&1 \
    && rm -f "/tmp/.X11-unix/X$DISP" "/tmp/.X11-unix/X$DISP-lock"
  local xvfb; xvfb=$(find_bin Xvfb) || { echo "error: Xvfb not found (pacman -S xorg-server-xvfb or nix-env -iA nixpkgs.xorg.xvfb)" >&2; exit 1; }
  setsid "$xvfb" ":$DISP" -screen 0 "$SIZE" -nolisten tcp -noreset >"$XVFB_LOG" 2>&1 < /dev/null &
  echo $! > "$XVFB_PIDFILE"
  for _ in $(seq 1 50); do display_up && return 0; sleep 0.2; done
  echo "error: Xvfb :$DISP did not come up (see $XVFB_LOG)" >&2
  exit 1
}

start_vnc() {
  local adopted
  if adopted=$(rfb_port_serving_our_display); then
    echo "$adopted" > "$VNC_PIDFILE"
    return 0
  fi
  # replace a stale x11vnc bound to our port/display, never touch foreign ones
  local stale p target
  for p in $(pgrep -f "x11vnc .*-rfbport ${PORT}( |$)" 2>/dev/null || true); do
    target=$(tr '\0' ' ' < "/proc/$p/cmdline" 2>/dev/null || true)
    case "$target" in *"-display :$DISP "*) kill "$p" 2>/dev/null || true ;; esac
  done
  sleep 0.3
  local vnc; vnc=$(find_bin x11vnc) || { echo "error: x11vnc not found (pacman -S x11vnc or nix-env -iA nixpkgs.x11vnc)" >&2; exit 1; }
  setsid "$vnc" -display ":$DISP" -nopw -listen localhost -rfbport "$PORT" \
    -forever -shared -quiet -noxrecord -noxfixes -noxdamage >"$VNC_LOG" 2>&1 < /dev/null &
  echo $! > "$VNC_PIDFILE"
  for _ in $(seq 1 50); do
    if rfb_port_serving_our_display >/dev/null; then return 0; fi
    sleep 0.2
  done
  echo "error: VNC endpoint :$PORT did not come up (see $VNC_LOG)" >&2
  exit 1
}

sandbox_env_args() {
  # scrub every handle back to the host compositor so capture APIs inside the
  # sandbox can only ever reach the virtual display
  printf '%s\n' \
    -u WAYLAND_DISPLAY -u WAYLAND_SOCKET \
    XDG_SESSION_TYPE=x11 "DISPLAY=:$DISP" NO_AT_BRIDGE=1
}

launch_app() {
  [ $# -ge 1 ] || { echo "usage: sandbox.sh app CMD [ARGS...]" >&2; exit 2; }
  local name cmd
  name="$(basename "$1")"
  cmd="$1"
  local log="$STATE_DIR/apps/${name}.log" pidfile="$STATE_DIR/apps/${name}.pid"

  if alive "$(cat "$pidfile" 2>/dev/null || true)"; then
    echo "${name} already running in sandbox (pid $(cat "$pidfile"))"
    return 0
  fi

  local envargs=()
  mapfile -t envargs < <(sandbox_env_args)
  # single-instance apps must be fenced off from your host session, otherwise
  # they'd IPC-remote into YOUR running copy and open windows on your desktop
  local appdata="$STATE_DIR/appdata"
  mkdir -p "$appdata"
  case "$cmd" in
    firefox*)
      envargs+=(MOZ_DISABLE_WAYLAND=1 GDK_BACKEND=x11)
      mkdir -p "$appdata/firefox-profile"
      set -- "$@" --new-instance --profile "$appdata/firefox-profile"
      ;;
    zoom|us.zoom*) envargs+=(QT_QPA_PLATFORM=xcb) ;;
  esac

  setsid env "${envargs[@]}" "$@" >"$log" 2>&1 < /dev/null &
  echo $! > "$pidfile"
  echo "launched ${name} on :$DISP (pid $(cat "$pidfile"), log $log)"
}

stop_apps() {
  local f pid
  for f in "$STATE_DIR"/apps/*.pid; do
    [ -f "$f" ] || continue
    pid=$(cat "$f")
    alive "$pid" && kill -- "-$pid" 2>/dev/null || true
    rm -f "$f"
  done
}

cmd_start() {
  start_xvfb
  start_vnc
  if [ "${HYPERHUD_SANDBOX_NODESKTOP:-0}" != 1 ]; then start_desktop; fi
  if [ $# -gt 0 ]; then launch_app "$@"; fi
  echo "sandbox up: display :$DISP -> vnc://$HOST:$PORT (localhost only)"
}

cmd_stop() {
  stop_apps
  for pf in "$DESKTOP_PIDFILE" "$VNC_PIDFILE" "$XVFB_PIDFILE"; do
    if [ -f "$pf" ]; then
      kill "$(cat "$pf")" 2>/dev/null || true
      rm -f "$pf"
    fi
  done
  # wait until the display and port are genuinely gone before returning,
  # otherwise an immediate `start` races the dying processes
  local waited=0
  while [ "$waited" -lt 25 ]; do
    display_up || break
    sleep 0.2; waited=$((waited + 1))
  done
  # SIGKILL anything still clinging on
  local p
  for p in $(pgrep -f -- "-c $I3_CONF\$" 2>/dev/null || true) \
           $(pgrep -f "x11vnc .*-rfbport ${PORT}( |$)" 2>/dev/null || true) \
           $(pgrep -f -- "Xvfb :$DISP( |$)" 2>/dev/null || true); do
    kill -9 "$p" 2>/dev/null || true
  done
  rm -f "/tmp/.X11-unix/X$DISP" "/tmp/.X11-unix/X$DISP-lock"
  echo "sandbox down"
}

cmd_status() {
  if display_up; then
    echo "xvfb   :$DISP UP ($(DISPLAY=":$DISP" xrandr 2>/dev/null | sed -n 's/current \([0-9x]*\).*/\1/p'))"
  else
    echo "xvfb   :$DISP down"
  fi
  if rfb_port_serving_our_display >/dev/null 2>&1; then
    echo "vnc    vnc://$HOST:$PORT UP (loopback only)"
  else
    echo "vnc    :$PORT down"
  fi
  if wm_alive; then
    echo "desktop i3 + i3status UP (\$mod=Alt)"
  else
    echo "desktop down"
  fi
  local f n
  for f in "$STATE_DIR"/apps/*.pid; do
    [ -f "$f" ] || continue
    n=$(basename "$f" .pid)
    alive "$(cat "$f")" && echo "app    $n running (pid $(cat "$f"))" || echo "app    $n stopped"
  done
}

cmd_view() {
  # runs on YOUR desktop — this is the only piece that touches the host session
  local viewer
  viewer=$(command -v gvncviewer || command -v vncviewer || true)
  [ -n "$viewer" ] || { echo "error: no VNC viewer found (install tigervnc or gtk-vnc)" >&2; exit 1; }
  case "$(basename "$viewer")" in
    gvncviewer)
      # gtk-vnc speaks host:DISPLAY (port = 5900 + N); older builds ignore host::port
      if [ "$PORT" -ge 5900 ] && [ "$PORT" -le 5999 ]; then
        exec "$viewer" "$HOST:$((PORT - 5900))"
      fi
      exec "$viewer" "$HOST::$PORT"
      ;;
    *)
      exec "$viewer" "$HOST::$PORT"   # tigervnc & friends
      ;;
  esac
}

usage() {
  cat <<'EOF'
HyperHud sandbox — isolated virtual display + loopback VNC.

  scripts/sandbox.sh start [--fresh] [--size WxHxD] [APP [ARGS...]]
      bring up Xvfb + x11vnc (reusing healthy instances) and launch APP inside
  scripts/sandbox.sh app CMD [ARGS...]
      launch/replace one app inside the sandbox
  scripts/sandbox.sh view
      open a VNC viewer window on your real desktop
  scripts/sandbox.sh desktop
      (re)start the in-sandbox i3 desktop
  scripts/sandbox.sh status | stop

Env: HYPERHUD_SANDBOX_DISPLAY (:99), HYPERHUD_SANDBOX_PORT (5901),
HYPERHUD_SANDBOX_SIZE (1600x1000x24).
EOF
}

case "${1:-}" in
  start)
    shift
    FRESH=0
    while [ $# -gt 0 ]; do
      case "$1" in
        --fresh) FRESH=1; shift ;;
        --size) SIZE="$2"; shift 2 ;;
        --size=*) SIZE="${1#--size=}"; shift ;;
        *) break ;;
      esac
    done
    [ "$FRESH" = 1 ] && cmd_stop
    cmd_start "$@"
    ;;
  app)     shift; launch_app "$@" ;;
  desktop) shift; start_desktop ;;
  view)    shift; cmd_view "$@" ;;
  status)  shift; cmd_status "$@" ;;
  stop)    shift; cmd_stop "$@" ;;
  *)
    usage
    exit 2
    ;;
esac
