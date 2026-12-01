#!/usr/bin/env bash
# Launch the app with ASM_SPIKE_AUTOPLAY and capture its window three times
# (initial, after auto-scroll, after auto-filter + sort). Runs on the real index (or $ASM_DB) but
# with a throwaway view state, so every run starts from the defaults. The app comes up in the
# background (not activated, its window never takes the keys) and is captured by window id.
# Usage: screenshot.sh <binary> <out-dir>
set -euo pipefail

BIN=$1
OUT=$2
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/.." && pwd)
# shellcheck source=shot-lib.sh
. "$HERE/shot-lib.sh"
# shellcheck source=dev/env.sh
. "$HERE/dev/env.sh"
use_dev_data app

mkdir -p "$OUT"
build_winid

# Screenshots of a sleeping display are black; wake-screen exits non-zero if it cannot wake it.
wake-screen
watch_front

export ASM_STATE="$OUT/state.json"
rm -f "$ASM_STATE"
ASM_SPIKE_AUTOPLAY=1 "$BIN" > "$OUT/app.log" 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null; wait $PID 2>/dev/null || true' EXIT
# keep the display from sleeping while the app runs: a sleeping or locked screen makes window
# captures fail halfway (wake-screen only wakes it once, at the start)
caffeinate -d -w "$PID" &

sleep 2.5
WID=$("$WINID" "$(basename "$BIN")")
screencapture -x -o -l "$WID" "$OUT/1-initial.png"
check_front "$PID" initial
sleep 3
screencapture -x -o -l "$WID" "$OUT/2-scrolled.png"
check_front "$PID" scrolled
sleep 3
screencapture -x -o -l "$WID" "$OUT/3-sorted.png"
check_front "$PID" sorted

echo "screenshots written to $OUT"
front_report
cat "$OUT/app.log"
