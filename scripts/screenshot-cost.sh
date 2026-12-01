#!/usr/bin/env bash
# Launch the app with ASM_COST_AUTOPLAY and capture its window after every step of the scripted
# Cost tab tour: Opus 5.5 sessions by context compared with Fable 5.2, then Sonnet 5.5; a session
# with other models compared with Haiku 5.5; sorted by In, then by Hit% from the lowest;
# ASM_AUTOPLAY_CACHE_SESSION's turn cards at the first lost cache, its Metadata (skipped without
# the variable); Started / Size / Kind hidden. The app drives itself and the window is captured by id, so nothing is typed or clicked and the clipboard
# is left alone. The app comes up in the background: not activated, its window never takes the keys.
# Runs on the real index (or $ASM_DB) with a throwaway view state. Usage: screenshot-cost.sh <binary> <out-dir>.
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
STEPS=(opus-by-context as-sonnet other-models by-input by-hit cache-breaks cache-note metadata-hit hidden-columns)

mkdir -p "$OUT"
build_winid
wake-screen
watch_front

export ASM_STATE="$OUT/state.json"
rm -f "$ASM_STATE" "$OUT"/*.png
ASM_COST_AUTOPLAY=1 "$BIN" > "$OUT/app.log" 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null; wait $PID 2>/dev/null || true' EXIT
# keep the display from sleeping while the app runs: a sleeping or locked screen makes window
# captures fail halfway (wake-screen only wakes it once, at the start)
caffeinate -d -w "$PID" &
WID=
for _ in $(seq 1 50); do
  WID=$("$WINID" "$(basename "$BIN")" --pid "$PID" 2>/dev/null) && [ -n "$WID" ] && break
  sleep 0.2
done
[ -n "$WID" ] || { echo "the app window never showed up; see $OUT/app.log" >&2; exit 1; }

# the app prints "autoplay-cost: <step>" once a step has settled, then holds the view for 1.5s
n=0
for step in "${STEPS[@]}"; do
  n=$((n + 1))
  # the first step waits for the start-up scan
  for _ in $(seq 1 600); do
    grep -q "^autoplay-cost: $step\( skipped\)\?\$" "$OUT/app.log" && break
    sleep 0.1
  done
  if grep -q "^autoplay-cost: $step skipped\$" "$OUT/app.log"; then
    echo "step '$step' skipped: nothing to show it on" >&2
    continue
  fi
  if ! grep -q "^autoplay-cost: $step\$" "$OUT/app.log"; then
    echo "step '$step' never settled; see $OUT/app.log" >&2
    exit 1
  fi
  screencapture -x -o -l "$WID" "$OUT/$n-$step.png"
  check_front "$PID" "$step"
done

echo "screenshots written to $OUT"
cat "$OUT/app.log"
front_report
