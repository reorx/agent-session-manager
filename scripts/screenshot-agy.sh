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
# AGY_TOUR=fav runs the favorites tour (ASM_AGY_AUTOPLAY=fav, agy-p2-fav): the app runs on a
# clone this script makes of ASM_AGY_DIR in the output directory (which is only read, so it may be
# a frozen copy); an agy conversation (ASM_AUTOPLAY_SESSION, else the first with a log) made a
# favorite, its star; then the script takes the original out of its clone as agy's cleanup does
# (its summary row, brain folder and conversation database, moved aside; agy-tour-lib.sh changes
# no folder but the clone, test-screenshot-agy.sh); after a scan, the favorite's row and its
# Metadata; a regex search of ASM_AUTOPLAY_QUERY opened on its hits; the confirmation before its
# last copy goes to the trash (a sheet, so captured as the window's region; it is left open and
# nothing is trashed). Needs ASM_FAVORITES_DIR and ASM_TRASH_DIR outside the real ones. macOS
# brings the app to the front when that sheet opens: the script lets the app open it only after
# 25 s without keyboard or mouse input, the app checks that again right before, and the script
# quits the app right after the capture and says whether any input came in between.
# AGY_TOUR=cache runs the cache tour (ASM_AGY_AUTOPLAY=cache, agy-p3-cache): under Source =
# Antigravity, the turn card of a cache read drop of unknown cause (ASM_AUTOPLAY_SESSION), the
# card of a model change before a call (ASM_AUTOPLAY_SWITCH) and the top of a conversation without
# drops (ASM_AUTOPLAY_CACHE_NONE), each a native id prefix; a step without its variable is skipped.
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
  fav) MODE=fav; STEPS=(fav-star fav-cleaned fav-hit fav-confirm) ;;
  cache) MODE=cache; STEPS=(cache-drop cache-switch cache-none) ;;
  *) echo "AGY_TOUR is empty, read, fav or cache, not $AGY_TOUR" >&2; exit 2 ;;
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
if [ "$MODE" = fav ]; then
  # the tour saves a favorite and may trash one: never in the real places
  for name in ASM_FAVORITES_DIR ASM_TRASH_DIR; do
    [ -n "${!name:-}" ] || { echo "set $name (a throwaway directory) for AGY_TOUR=fav" >&2; exit 2; }
  done
  case "$ASM_FAVORITES_DIR" in "$REAL_HOME/Library/Application Support/dev.reorx.AgentSessionManager"*)
    echo "ASM_FAVORITES_DIR is in the real data directory: $ASM_FAVORITES_DIR" >&2; exit 2 ;;
  esac
  case "$ASM_TRASH_DIR" in "$REAL_HOME/.Trash"*) echo "ASM_TRASH_DIR is the real trash: $ASM_TRASH_DIR" >&2; exit 2 ;; esac
  # shellcheck source=agy-tour-lib.sh
  . "$HERE/agy-tour-lib.sh"
  # the tour changes agy's data: only in a clone of its own, ASM_AGY_DIR is only read
  make_agy_clone "$ASM_AGY_DIR" "$OUT" || exit 2
  echo "agy's root for this run: $AGY_CLONE (a clone of $ASM_AGY_DIR)"
  export ASM_AGY_DIR="$AGY_CLONE"
  export ASM_AGY_FAV_GATE="$OUT/fav-gate-$$"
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
# the window's place, before any sheet: a sheet is a window of its own, which a capture by id leaves out
read -r _ WX WY WW WH < <("$WINID" - --pid "$PID" --bounds)

# AGY_TOUR=fav: take the favorite's original out of this run's clone as agy's cleanup does
clean_up_favorite() {
  local native
  native=$(sed -n 's/^agy-fav: //p' "$OUT/app.log" | tail -1)
  [ -n "$native" ] || { echo "no favorite's id in $OUT/app.log" >&2; return 1; }
  take_out_original "$ASM_AGY_DIR" "$native" "$OUT/agy-cleaned-$$" || return 1
  : > "$ASM_AGY_FAV_GATE"
}

# AGY_TOUR=fav: macOS brings the app to the front when the confirmation sheet opens, so let the
# app open it only once the user has been idle for 25 seconds (keys typed then would go into it)
allow_confirmation() {
  local waited=0
  until [ "$(idle_seconds)" -ge 25 ]; do
    [ $((waited % 30)) -eq 0 ] && echo "waiting for 25 s without input before the confirmation (idle $(idle_seconds) s)"
    sleep 1
    waited=$((waited + 1))
    [ "$waited" -lt 1800 ] || { echo "the user was never idle for 25 s" >&2; return 1; }
  done
  : > "$ASM_AGY_FAV_GATE-confirm"
  CONFIRM_ALLOWED_AT=$(date +%s)
  echo "the user idle for $(idle_seconds) s: the app may open the confirmation"
}

# AGY_TOUR=fav, once the confirmation is captured: no keyboard or mouse input since the script
# let the app open it (the user's idle time covers all that time), or how long after it there was
report_input_since_allowed() {
  local idle elapsed
  idle=$(idle_seconds)
  elapsed=$(( $(date +%s) - CONFIRM_ALLOWED_AT ))
  if [ "$idle" -ge "$elapsed" ]; then
    echo "no input in the $elapsed s from letting the app open the confirmation to its capture (idle $idle s)"
  else
    echo "WARNING: input $idle s ago, $(( elapsed - idle )) s after the app was allowed to open the confirmation: it may have gone into the sheet"
  fi
}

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
  if [ "$step" = fav-confirm ]; then
    capture_rect "$WX,$WY,$WW,$WH" "$OUT/$n-$step.png"
    report_input_since_allowed
  else
    capture_window "$WID" "$OUT/$n-$step.png"
  fi
  check_front "$PID" "$step"
  if [ "$step" = fav-star ]; then
    clean_up_favorite || exit 1
  elif [ "$step" = fav-hit ]; then
    allow_confirmation || exit 1
  fi
done

echo "screenshots written to $OUT"
grep -E "^(agy-tour|agy-fav|agy notice|codex notice|notice|autoplay-agy):" "$OUT/app.log" || true
front_report
