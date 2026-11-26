#!/usr/bin/env bash
# Launch the app with ASM_CODEX_AUTOPLAY and capture its window after every step of the scripted
# tour of Codex's threads (crates/app/src/codex_tour.rs): the table as it starts, the mixed table with a Codex thread
# selected (its Conversation note), its Metadata, a thread that cannot be resumed (Metadata and the
# reason Copy resume gives), its Cost tab note, Source = Codex, and the Usage view with Source =
# Codex. Steps with nothing to show (no Codex thread: ASM_CODEX_DIR missing) are skipped.
# The app drives itself and the window is captured by id, so nothing is typed or clicked, and the
# clipboard is not written. The app comes up in the background: not activated, its window never
# takes the keys.
# Needs ASM_DB outside the real data directory (a new file name builds the index cold) and
# ASM_CODEX_DIR; ASM_CLAUDE_DIR may be the real one or a copy. The view state is always a
# throwaway one in the output directory. Usage: screenshot-codex.sh <binary> <out-dir>.
# ASM_AUTOPLAY_SESSION=<native id prefix> picks the thread of the first two steps.
# ASM_CODEX_AUTOPLAY=read needs a readable thread, ASM_AUTOPLAY_QUERY (at least two hits),
# a fork with a gap and a history-only row. ASM_AUTOPLAY_FORK and ASM_AUTOPLAY_HISTORY can pick
# the last two by native id prefix. The export goes to the output directory.
# ASM_CODEX_AUTOPLAY=cache uses ASM_AUTOPLAY_SESSION for the drop (its card, then the top of the
# conversation with the note above the cards) and ASM_AUTOPLAY_CACHE_HIT for a thread with
# comparable calls and no recorded drop.
# ASM_AUTOPLAY_CACHE_PARTIAL optionally adds a card with incomplete input after a rollback.
set -euo pipefail

BIN=$1
OUT=$2
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/.." && pwd)
# shellcheck source=shot-lib.sh
. "$HERE/shot-lib.sh"
MODE=${ASM_CODEX_AUTOPLAY:-1}
case "$MODE" in
  1) STEPS=(start table metadata cannot-resume cost codex-only usage-codex) ;;
  read) STEPS=(conversation search-hit next-hit export fork-gap history) ;;
  cache)
    STEPS=(cache-drop cache-drop-note cache-hit)
    if [ -n "${ASM_AUTOPLAY_CACHE_PARTIAL:-}" ]; then
      STEPS+=(cache-partial)
    fi
    ;;
  *) echo "ASM_CODEX_AUTOPLAY must be 1, read or cache" >&2; exit 2 ;;
esac

require_db_copy "a new build must not open the real index"
if [ -z "${ASM_CODEX_DIR:-}" ]; then
  echo "set ASM_CODEX_DIR (a copy, or a missing directory for Claude's data only)" >&2
  exit 2
fi
mkdir -p "$OUT"
build_winid
wake-screen
watch_front

export ASM_STATE="$OUT/state-$$.json"
export ASM_AUTOPLAY_EXPORT="$OUT/codex-$$.txt"
ASM_CODEX_AUTOPLAY="$MODE" "$BIN" > "$OUT/app.log" 2>&1 &
PID=$!
trap 'kill "$PID" 2>/dev/null || true; wait "$PID" 2>/dev/null || true' EXIT
caffeinate -d -w "$PID" &
WID=
for _ in $(seq 1 50); do
  # by this process: a user's own copy of the app may be open
  WID=$("$WINID" - --pid "$PID" 2>/dev/null) && [ -n "$WID" ] && break
  sleep 0.2
done
[ -n "$WID" ] || { echo "the app window never showed up; see $OUT/app.log" >&2; exit 1; }

# a cold index first has to be scanned: up to 10 minutes for the first step
n=0
for step in "${STEPS[@]}"; do
  n=$((n + 1))
  for _ in $(seq 1 6000); do
    grep -Eq "^autoplay-codex: $step( skipped)?\$" "$OUT/app.log" && break
    if ! kill -0 "$PID" 2>/dev/null || grep -q '^autoplay-codex: failed ' "$OUT/app.log"; then
      echo "the Codex tour failed; see $OUT/app.log" >&2
      exit 1
    fi
    sleep 0.1
  done
  if grep -q "^autoplay-codex: $step skipped\$" "$OUT/app.log"; then
    echo "step '$step' skipped"
    continue
  fi
  if ! grep -q "^autoplay-codex: $step\$" "$OUT/app.log"; then
    echo "step '$step' never settled; see $OUT/app.log" >&2
    exit 1
  fi
  capture_window "$WID" "$OUT/$n-$step.png"
  check_front "$PID" "$step"
done

echo "screenshots written to $OUT"
grep -E "^(codex-tour|codex notice|notice|autoplay-codex):" "$OUT/app.log" || true
front_report
