#!/usr/bin/env bash
# Launch the app with ASM_AGY_AUTOPLAY and capture its window after every step of the scripted
# tour of Antigravity CLI (agy) conversations (crates/app/src/agy_tour.rs): the table as it
# starts, Source = Antigravity (an agy row's Conversation note), the project with sessions of all
# three sources, the Metadata of an agy conversation that can be resumed and of one that cannot
# (with the reason Copy resume gives), the context menu of each (what is greyed out and why), and
# the Usage view with Source = Antigravity. Steps with nothing to show are skipped.
# The app drives itself (its context menus open on a right click it sends itself) and the window
# is captured by id, so nothing is typed or clicked, and the clipboard is not written. Like every
# tour but the menu bar one, the app comes up in the background: not activated, its window never
# takes the keys (crates/app/src/launch.rs).
# Needs ASM_DB outside the real data directory (a new file name builds the index cold),
# ASM_CODEX_DIR and ASM_AGY_DIR (copies, or missing directories), never the real ~/.gemini;
# ASM_CLAUDE_DIR may be the real one or a copy. The view state is always a throwaway one in the
# output directory. Usage: screenshot-agy.sh <binary> <out-dir>.
# agy resumes only conversations in its default root (~/.gemini/antigravity-cli): to show one
# that can be resumed, run with HOME set to a throwaway home whose .gemini/antigravity-cli is
# the copy ASM_AGY_DIR names (and ASM_CLAUDE_DIR set, which HOME would otherwise move).
# ASM_AUTOPLAY_SESSION / ASM_AUTOPLAY_BLOCKED (native id prefixes) pick the conversation that can
# be resumed and the one that cannot.
# AGY_TOUR=read runs the reading tour instead (ASM_AGY_AUTOPLAY=read): a regex search of
# ASM_AUTOPLAY_QUERY (default README) under Source = Antigravity with the agy row of the most hits
# opened on its first, the next hit in a call, the Labels menu (the window as it is, then 440 px
# tall, too short to show it whole), a conversation whose log is empty, one without a log, one with only follow-up prompts in
# agy's history.jsonl, and the status bar at the default width. Steps with nothing to show (no such
# conversation in the copy) are skipped.
set -euo pipefail

BIN=$1
OUT=$2
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/.." && pwd)
# shellcheck source=shot-lib.sh
. "$HERE/shot-lib.sh"
case "${AGY_TOUR:-}" in
  "") MODE=1; STEPS=(start agy-only mixed resumable cannot-resume menu-resumable menu-cannot-resume usage-agy) ;;
  read) MODE=read; STEPS=(read-search read-next-hit labels-menu labels-menu-short read-empty read-nolog read-history status-bar) ;;
  *) echo "AGY_TOUR is empty or read, not $AGY_TOUR" >&2; exit 2 ;;
esac

# the account's own home, whatever HOME says (a throwaway home is allowed)
REAL_HOME=$(dscl . -read "/Users/$(id -un)" NFSHomeDirectory | awk '{print $2}')
[ -d "$REAL_HOME" ] || { echo "cannot find the account's home ($REAL_HOME)" >&2; exit 2; }
REAL_HOME=$(cd "$REAL_HOME" && pwd -P)
require_db_copy "a new build must not open the real index"
case "$ASM_DB" in "$REAL_HOME/Library/Application Support/dev.reorx.AgentSessionManager"/*)
  echo "ASM_DB is in the real data directory: $ASM_DB" >&2; exit 2 ;;
esac
for name in ASM_CODEX_DIR ASM_AGY_DIR; do
  if [ -z "${!name:-}" ]; then
    echo "set $name (a copy, or a missing directory)" >&2
    exit 2
  fi
done
real_agy="$REAL_HOME/.gemini/antigravity-cli"
if [ -d "$ASM_AGY_DIR" ] && [ -d "$real_agy" ] && [ "$(cd "$ASM_AGY_DIR" && pwd -P)" = "$(cd "$real_agy" && pwd -P)" ]; then
  echo "ASM_AGY_DIR is the real ~/.gemini/antigravity-cli: use a copy" >&2
  exit 2
fi
mkdir -p "$OUT"
build_winid
wake-screen
watch_front

export ASM_STATE="$OUT/state-$$.json"
ASM_AGY_AUTOPLAY=$MODE "$BIN" > "$OUT/app.log" 2>&1 &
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
    grep -Eq "^autoplay-agy: $step( skipped)?\$" "$OUT/app.log" && break
    if ! kill -0 "$PID" 2>/dev/null || grep -q '^autoplay-agy: failed ' "$OUT/app.log"; then
      echo "the agy tour failed; see $OUT/app.log" >&2
      exit 1
    fi
    sleep 0.1
  done
  if grep -q "^autoplay-agy: $step skipped\$" "$OUT/app.log"; then
    echo "step '$step' skipped"
    continue
  fi
  if ! grep -q "^autoplay-agy: $step\$" "$OUT/app.log"; then
    echo "step '$step' never settled; see $OUT/app.log" >&2
    exit 1
  fi
  capture_window "$WID" "$OUT/$n-$step.png"
  check_front "$PID" "$step"
done

echo "screenshots written to $OUT"
grep -E "^(agy-tour|agy notice|codex notice|notice|autoplay-agy):" "$OUT/app.log" || true
front_report
