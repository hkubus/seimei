#!/usr/bin/env bash
# Captures headless GPUI screenshots against the QA server on isolated Xvnc framebuffers (zero visible windows).
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
bin="$root/desktop/target/debug/seimei-gpui"
out="${1:-$root/tmp/parity/gpui}"
url="${SEIMEI_QA_URL:-http://127.0.0.1:8431}"
pw="${SEIMEI_QA_PASSWORD:-qa-password-123}"

mkdir -p "$out"
rm -f "$out/smoke-xvnc.png" "$out/smoke-login.png"

if [ ! -x "$bin" ]; then
    (cd "$root/desktop" && cargo build --bin seimei-gpui)
fi

tmp=$(mktemp -d /tmp/seimei-gpui-parity-XXXXXX)
chmod 700 "$tmp"

vpids=()
cleanup() {
    for p in "${vpids[@]}"; do
        kill "$p" 2>/dev/null || true
    done
    rm -rf "$tmp"
}
trap cleanup EXIT

unset DISPLAY WAYLAND_DISPLAY

Xvnc :96 -geometry 1280x820 -depth 24 -SecurityTypes None -localhost -nolisten tcp >"$tmp/xvnc-desk.log" 2>&1 &
vpids+=($!)
Xvnc :95 -geometry 480x840 -depth 24 -SecurityTypes None -localhost -nolisten tcp >"$tmp/xvnc-comp.log" 2>&1 &
vpids+=($!)
sleep 0.7

shot() {
    local disp="$1"
    local name="$2"
    local wait_s="$3"
    shift 3
    local ddir="$tmp/data-$name"
    mkdir -p "$ddir"
    DISPLAY="$disp" XDG_DATA_HOME="$ddir" "$bin" --freeze-motion "$@" >"$tmp/$name.log" 2>&1 &
    local apid=$!
    sleep "$wait_s"
    DISPLAY="$disp" import -window root "$out/$name.png"
    kill "$apid" 2>/dev/null || true
    wait "$apid" 2>/dev/null || true
    echo "saved $out/$name.png"
}

# 1. Login screen (dark, matching desktop viewport)
shot :96 login-desktop-dark 1.2 --size 1280x820 --theme catppuccin:dark

# 2. Authenticated desktop dark views
shot :96 chat-desktop-dark 1.8 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route chat --lane chat
shot :96 trajectory-desktop-dark 1.6 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route chat --lane trajectory
shot :96 tasks-now-desktop-dark 1.6 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route chat --lane tasks
shot :96 tasks-all-desktop-dark 1.6 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route chat --lane tasks --tasks-view all
shot :96 agents-desktop-dark 1.6 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route agents
shot :96 agent-detail-desktop-dark 2.0 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route agents --open-first-agent
shot :96 threads-desktop-dark 1.6 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route threads
shot :96 search-desktop-dark 1.4 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route search
shot :96 watches-desktop-dark 1.6 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route watches
shot :96 files-desktop-dark 1.6 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route files
shot :96 usage-desktop-dark 1.8 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route usage
shot :96 settings-desktop-dark 1.4 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route settings
shot :96 theme-picker-desktop-dark 1.4 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:dark --route settings --open-sheet theme

# 3. Light mode
shot :96 chat-desktop-light 1.8 --size 1280x820 --server "$url" --password "$pw" --theme catppuccin:light --route chat --lane chat

# 4. Compact viewport (480x840) + modal drawer
shot :95 chat-compact-dark 1.8 --size 480x840 --server "$url" --password "$pw" --theme catppuccin:dark --route chat --lane chat
shot :95 drawer-compact-dark 1.8 --size 480x840 --server "$url" --password "$pw" --theme catppuccin:dark --route chat --lane chat --open-drawer
