#!/usr/bin/env bash
# Usage view tour (kb/plans/2026-11-16-usage-stats/usage-view.md) on a COPY of the index and the
# usage ledger: launch the app with ASM_USAGE_VIEW_AUTOPLAY and capture its window after each step
# of `AppRoot::usage_view_autoplay`. Captures in <out-dir>:
#
#   01-today.png        Today by the hour: the line at now, the dashed boxes of the day before
#   02-today-hover.png  the tooltip of today's most expensive hour (shown without the mouse)
#   03-yesterday.png    Yesterday by the hour
#   04-d30.png          30 days: a bar a day, the 7-day average, `so far` over today
#   05-d30-in.png       the chart in In
#   06-d30-hit.png      the chart in Hit rate: a line, the axis not from 0
#   07-d30-hover.png    the tooltip of the most expensive day
#   08-drill.png        that day by the hour, its chip next to the range buttons
#   09-back.png         back in the 30 days (Escape's path)
#   10-project.png      the most expensive project picked: its row lit, the numbers its own
#   11-month.png        This month, the project still picked
#   12-narrow.png       the window 900 px wide: the panels one above the other
#   13-sessions.png     the session table, the project filter still on
#   14-jump-project.png the project's ↗ (kb/plans/2026-11-16-usage-stats/usage-drilldown.md): the
#                       table with that project, Updated any time, the `Active …` tag, only the
#                       sessions with a call in This month
#   15-drawer.png       back in Usage, a click on the most expensive session the table has: it opens
#                       in the drawer on the right (its line lit, the panels stacked by the width
#                       left, its Conversation, Copy resume with only an icon, ✕ at the end of the
#                       header's buttons); Usage did not change view
#   16-jump-session.png the drawer's title (the path of a click on it): the session table with that
#                       session selected, in the detail panel, the keys on the table
#   17-sessions-narrow.png  the session table in a window 700 px wide, the `Active …` tag still on:
#                       its toolbar on more rows, every control in the window
#   18-empty.png        a range without calls: $0.00, empty axes, "No calls in this range", the
#                       drawer closed
#   19-no-usage.png     a second launch on an empty data directory: "No usage recorded yet"
#
# The app prints its state with each step (`autoplay-usage-view: <step> · view=… range=…
# chart=hourly/24 hover=… empty=… calls=… project=… width=… today-matches=… active=… updated=…
# rows=… selected=… detail=… focus=… drawer=… drawer-load=… usage-sessions=… toolbar=…`) and holds it until
# the script has captured it (`<step>.shot` in the gate directory). The script checks the state:
# today by the hour with its cost equal to the status bar's Today, 30 bars a day, the metric
# switched, a tooltip pinned, the drill by the hour and back to 30 days, the project picked and
# kept in the session table, the narrow width, the jumps (the Active filter on and Updated any
# time, the rows those of the notice's count; the session of the drawer's title selected with the
# keys on the table), the drawer (Usage kept, its session read, the keys on Usage, `drawer: <id>` in
# the log), the session table's toolbar wrapped inside a narrow window, the empty states. The rows of the project jump go to the log as `jump-rows: <ids>`, to
# compare with the ledger (see gpui-kit-guide.md). A failed check prints FAILED and
# the run goes on; it exits 1 at the end. A step the app skipped (no calls to hover or drill into)
# is not captured and fails too. Nothing is typed or clicked, and the app never comes to the
# front by itself: it comes up in the background (not activated, its window never takes the keys;
# `focus=` is the focus inside the window).
#
# Env:
#   ASM_DB              required, and not in the real data directory: a dev build must not open
#                       the real index and usage ledger. The ledger is the `usage-ledger.sqlite`
#                       next to it: put a copy there for real numbers (see gpui-kit-guide.md)
#   ASM_CLAUDE_DIR      the transcripts; may be the real ~/.claude (only read) or a copy
#   ASM_STATE           defaults to a fresh file in <out-dir>, so the tour starts from defaults
#   ASM_USAGE_VIEW_STEPS  comma-separated steps to run instead of all (their names above)
#                       Opt-in Codex steps, in order: mixed,codex-drawer,codex-jump,codex-partial,codex-cost
#                       Opt-in agy steps (set ASM_AGY_DIR to a copy), in order:
#                       agy-table,agy-meta,agy-cost,agy-usage,agy-all,agy-drawer,agy-jump: the mixed
#                       table on a project (ASM_USAGE_VIEW_AGY_PROJECT, `-` for all of them, or that
#                       of agy's costliest row) with its costliest agy row selected (Metadata); agy's costliest row of
#                       all (Metadata), its Cost tab;
#                       Usage in 30 days with Source = Antigravity, then All; agy's costliest owner
#                       in the drawer (Metadata); the drawer's title back to the table
#   ASM_USAGE_VIEW_CODEX_ID  Native ID for codex-partial (requires a subtotal with pricing gaps)
#   USAGE_VIEW_FRESH=0  skip the second launch (18-no-usage)
#
# Usage: screenshot-usage-view.sh <binary> <out-dir>.
set -euo pipefail

BIN=$1
OUT=$2
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/.." && pwd)
# shellcheck source=shot-lib.sh
. "$HERE/shot-lib.sh"

require_db_copy "a dev build must not open the real index and usage ledger"
mkdir -p "$OUT"
build_winid
wake-screen
watch_front

STAMP=$(date +%H%M%S)
STEPS="today today-hover yesterday d30 d30-in d30-hit d30-hover drill back project month narrow sessions jump-project drawer jump-session sessions-narrow empty"
if [ -n "${ASM_USAGE_VIEW_STEPS:-}" ]; then
  STEPS=$(echo "$ASM_USAGE_VIEW_STEPS" | tr ',' ' ')
fi

FAILED=
fail_check() {
  echo "FAILED: $*" >&2
  FAILED="$FAILED
  - $*"
}

PID=
cleanup() {
  [ -z "$PID" ] && return 0
  kill "$PID" 2>/dev/null || true
  wait "$PID" 2>/dev/null || true
}
trap cleanup EXIT

# launch <log> <gate>: the app with the autoplay on, its window id in WID
launch() {
  local log=$1 gate=$2
  ASM_USAGE_VIEW_AUTOPLAY="$gate" "$BIN" > "$log" 2>&1 &
  PID=$!
  # keep the display awake while the app runs (captures of a sleeping screen fail)
  caffeinate -d -w "$PID" &
  WID=
  for _ in $(seq 1 100); do
    WID=$("$WINID" - --pid "$PID" 2>/dev/null) && [ -n "$WID" ] && break
    WID=
    kill -0 "$PID" 2>/dev/null || break
    sleep 0.2
  done
  [ -n "$WID" ] || { echo "FAILED: the app window never showed up; see $log" >&2; exit 1; }
}

# step <log> <gate> <n> <step>: waits for the step's line (the first one waits out the start-up
# scan), captures the window as <n>-<step>.png, lets the app go on, and leaves the line in LINE.
step() {
  local log=$1 gate=$2 n=$3 name=$4 tries=600
  [ "$n" = 01 ] && tries=3000
  LINE=
  for _ in $(seq 1 "$tries"); do
    LINE=$(grep -m1 -E "^autoplay-usage-view: $name( |$)" "$log" || true)
    [ -n "$LINE" ] && break
    if ! kill -0 "$PID" 2>/dev/null; then
      echo "FAILED: the app is gone before '$name'; see $log" >&2
      exit 1
    fi
    sleep 0.1
  done
  if [ -z "$LINE" ]; then
    echo "FAILED: step '$name' never settled; see $log" >&2
    exit 1
  fi
  echo "$LINE"
  case "$LINE" in
    *" skipped · "*)
      fail_check "$name: ${LINE#*skipped · }"
      return 0
      ;;
  esac
  sleep 0.3
  capture_window "$WID" "$OUT/$n-$name.png" || fail_check "$name: the capture failed"
  check_front "$PID" "$name"
  touch "$gate/$name.shot"
}

# has <step> <key=value>: the step's line carries it
has() {
  case " $LINE " in
    *" $2 "*) ;;
    *) fail_check "$1: expected $2" ;;
  esac
}
# lacks <step> <key=value>
lacks() {
  case " $LINE " in
    *" $2 "*) fail_check "$1: did not expect $2" ;;
    *) ;;
  esac
}

check() {
  local name=$1
  case "$LINE" in *" skipped · "*) return 0 ;; esac
  case "$name" in
    today)
      has today view=usage
      has today range=Today
      echo "$LINE" | grep -qE " chart=hourly/(23|24|25) " || fail_check "today: expected 24 hours (23 or 25 on a DST day)"
      has today today-matches=yes
      ;;
    today-hover | d30-hover) lacks "$name" hover=- ; has "$name" metric=cost ;;
    yesterday) has yesterday "range=Yesterday" ;;
    d30) has d30 "chart=daily/30" ; has d30 metric=cost ; has d30 hover=- ;;
    d30-in) has d30-in metric=in ;;
    d30-hit) has d30-hit metric=hit ;;
    drill)
      echo "$LINE" | grep -qE " chart=hourly/(23|24|25) " || fail_check "drill: expected the day by the hour"
      lacks drill "range=Last 30 days"
      ;;
    back) has back "chart=daily/30" ; echo "$LINE" | grep -q "range=Last 30 days " || fail_check "back: expected the 30 days again" ;;
    project) lacks project project=- ;;
    month) echo "$LINE" | grep -q "range=This month " || fail_check "month: expected This month" ; lacks month project=- ;;
    narrow) has narrow width=900 ;;
    sessions) has sessions view=sessions ; lacks sessions project=- ; has sessions active=- ;;
    jump-project)
      has jump-project view=sessions ; lacks jump-project project=- ; lacks jump-project active=-
      has jump-project updated=any ; lacks jump-project rows=0 ; has jump-project focus=table
      # the notice counts what Usage has and the table does not list (acceptance 10)
      local rows usage unlisted
      rows=$(echo "$LINE" | sed -nE 's/.* rows=([0-9]+) .*/\1/p')
      usage=$(echo "$LINE" | sed -nE 's/.* usage-sessions=([0-9]+)( .*|$)/\1/p')
      unlisted=$(grep -E "^notice: 这段时间还有 [0-9]+ 个" "$LOG" | tail -1 | sed -nE 's/^notice: 这段时间还有 ([0-9]+) 个.*/\1/p' || true)
      [ $((rows + ${unlisted:-0})) = "$usage" ] || fail_check "jump-project: $rows rows + ${unlisted:-0} unlisted is not Usage's $usage sessions"
      ;;
    drawer)
      # the click opens the session in the drawer and stays in Usage, keys and all
      has drawer view=usage ; has drawer focus=usage ; has drawer drawer-load=ready ; lacks drawer drawer=-
      local shown
      shown=$(echo "$LINE" | sed -nE 's/.* drawer=([^ ]+) .*/\1/p')
      grep -q "^drawer: $shown$" "$LOG" || fail_check "drawer: $shown is not the session opened"
      ;;
    jump-session)
      has jump-session view=sessions ; lacks jump-session selected=- ; has jump-session detail=yes ; has jump-session focus=table
      local sel
      sel=$(echo "$LINE" | sed -nE 's/.* selected=([^ ]+) .*/\1/p')
      grep -q "^reveal: $sel$" "$LOG" || fail_check "jump-session: $sel is not the session revealed"
      ;;
    sessions-narrow)
      has sessions-narrow view=sessions ; has sessions-narrow width=700 ; lacks sessions-narrow active=-
      local toolbar
      toolbar=$(echo "$LINE" | sed -nE 's/.* toolbar=([0-9]+)\/([a-z]+).*/\1 \2/p')
      case "$toolbar" in
        "1 "*) fail_check "sessions-narrow: the toolbar kept to one row at 700 px" ;;
        *" inside") ;;
        *) fail_check "sessions-narrow: a toolbar control is out of the window ($toolbar)" ;;
      esac
      ;;
    empty) has empty view=usage ; has empty empty=no-calls ; has empty calls=0 ; has empty project=- ; has empty drawer=- ;;
    mixed) has mixed view=usage ; lacks mixed claude-calls=0 ; lacks mixed codex-calls=0 ;;
    codex-drawer) has codex-drawer view=usage ; has codex-drawer claude-calls=0 ; lacks codex-drawer codex-calls=0 ; lacks codex-drawer drawer=- ; has codex-drawer tab=Metadata ;;
    agy-table | agy-meta | agy-cost | agy-jump)
      has "$name" view=sessions
      echo "$LINE" | grep -q " selected-key=agy:" || fail_check "$name: expected an agy row"
      case "$name" in
        agy-table | agy-meta) has "$name" tab=Metadata ; lacks "$name" agy-rows=0/0/0 ;;
        agy-cost) has agy-cost tab=Cost ;;
      esac
      ;;
    agy-usage) has agy-usage view=usage ; has agy-usage claude-calls=0 ; has agy-usage codex-calls=0 ; lacks agy-usage agy-calls=0 ;;
    agy-all) has agy-all view=usage ; lacks agy-all agy-calls=0 ; lacks agy-all claude-calls=0 ;;
    agy-drawer) has agy-drawer view=usage ; lacks agy-drawer drawer=- ; has agy-drawer tab=Metadata ; lacks agy-drawer agy-calls=0 ;;
    codex-jump | codex-partial | codex-cost)
      has "$name" view=sessions
      echo "$LINE" | grep -q " selected-key=codex:" || fail_check "$name: expected a Codex row"
      case "$name" in
        codex-partial) echo "$LINE" | grep -q ' selected-cost=[^ ]*\* ' || fail_check "$name: a partial estimate should end in *" ;;
        codex-cost) has codex-cost tab=Cost ;;
      esac
      ;;
  esac
}

GATE=$(mktemp -d "$OUT/gate-$STAMP.XXXX")
LOG="$OUT/app-$STAMP.log"
export ASM_STATE="${ASM_STATE:-$OUT/state-$STAMP.json}"
launch "$LOG" "$GATE"
n=0
for name in $STEPS; do
  n=$((n + 1))
  step "$LOG" "$GATE" "$(printf %02d "$n")" "$name"
  check "$name"
done
for _ in $(seq 1 50); do
  grep -q "^autoplay-usage-view: done" "$LOG" && break
  sleep 0.1
done
cleanup
PID=

if [ "${USAGE_VIEW_FRESH:-1}" != 0 ] && [ -z "${ASM_USAGE_VIEW_STEPS:-}" ]; then
  # an empty data directory: the ledger holds nothing yet
  FRESH=$(mktemp -d "$OUT/fresh-$STAMP.XXXX")
  mkdir -p "$FRESH/claude" "$FRESH/codex"
  FRESH_LOG="$OUT/app-$STAMP-fresh.log"
  ASM_DB="$FRESH/index.sqlite" ASM_CLAUDE_DIR="$FRESH/claude" ASM_CODEX_DIR="$FRESH/codex" \
    CODEX_SQLITE_HOME= ASM_STATE="$FRESH/state.json" ASM_USAGE_VIEW_STEPS=today launch "$FRESH_LOG" "$FRESH"
  n=$((n + 1))
  step "$FRESH_LOG" "$FRESH" "$(printf %02d "$n")" today
  mv "$OUT/$(printf %02d "$n")-today.png" "$OUT/$(printf %02d "$n")-no-usage.png" 2>/dev/null || true
  has no-usage empty=no-usage
  cleanup
  PID=
fi

echo "screenshots written to $OUT"
grep -E "^(autoplay-usage-view|usage view|view):" "$LOG" || true
front_report
if [ -n "$FAILED" ]; then
  echo "FAILED checks:$FAILED" >&2
  exit 1
fi
echo "all checks passed"
