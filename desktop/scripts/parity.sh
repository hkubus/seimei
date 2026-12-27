#!/usr/bin/env bash
# Captures headless web reference screenshots against the seeded QA server, then stops it.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out="$root/tmp/parity"
mkdir -p "$out/web" "$out/gpui" "$out/diff"

cleanup() {
    "$root/tests/qa/stop.sh" >/dev/null 2>&1 || true
}
trap cleanup EXIT

if [ ! -x "$root/target/debug/seimei" ]; then
    (cd "$root" && cargo build -p seimei)
fi

"$root/tests/qa/start.sh" --board --login
SEIMEI_QA_PASSWORD="qa-password-123" node "$here/parity-web.mjs" "$out/web"
SEIMEI_QA_PASSWORD="qa-password-123" bash "$here/parity-gpui.sh" "$out/gpui"

if [ -d "$out/gpui" ] && compgen -G "$out/gpui/*.png" >/dev/null; then
    python3 "$here/parity-diff.py" "$out/web" "$out/gpui" "$out/diff"
fi
