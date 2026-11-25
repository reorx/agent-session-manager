# Helpers shared by the screenshot scripts. Source it after setting HERE (scripts/) and ROOT (the
# repo); it sets WINID (SHOT_WINID replaces it: test-screenshot-resident.sh's stand-in).

WINID="${SHOT_WINID:-$ROOT/tmp/winid}"

# The autoplay tours come up in the background (crates/app/src/launch.rs): the app is not
# activated and its window never takes the keys, so what the user types in another app stays
# there; the window floats above the other windows and is captured by id. The tours check it
# with these (LaunchServices, read only): watch_front once the screen is awake, check_front
# <pid> <step> after each capture (a warning when the app is in front: someone clicked its
# window, or a regression), front_report at the end. screenshot-clicks.sh and
# screenshot-resident.sh need the app in front and do not use them.
FRONT_BEFORE=
FRONT_TAKEN=

# front_pid_name: the frontmost app as "<pid> <name>"; empty when LaunchServices does not say
front_pid_name() {
  local asn info
  asn=$(lsappinfo front 2>/dev/null) || return 0
  info=$(lsappinfo info -only pid -only name "$asn" 2>/dev/null) || return 0
  printf '%s %s\n' "$(sed -n 's/^"pid"=\([0-9]*\).*/\1/p' <<<"$info")" "$(sed -n 's/^"LSDisplayName"="\(.*\)"$/\1/p' <<<"$info")"
}

watch_front() {
  FRONT_BEFORE=$(front_pid_name)
  FRONT_TAKEN=
}

check_front() {
  local now
  now=$(front_pid_name)
  if [ -n "$1" ] && [ "${now%% *}" = "$1" ]; then
    echo "WARNING: the app is in front at '$2': keys typed now go into it" >&2
    FRONT_TAKEN="$FRONT_TAKEN $2"
  fi
}

front_report() {
  local now
  now=$(front_pid_name)
  echo "front app: ${FRONT_BEFORE#* } before the launch, ${now#* } now${FRONT_TAKEN:+; the app was in front at:$FRONT_TAKEN}"
}

# Refuses to go on unless ASM_DB and ASM_CLAUDE_DIR point at copies: a dev build must not open
# the real index and usage ledger. $1 says why the script needs copies.
require_copies() {
  local real_data="$HOME/Library/Application Support/dev.reorx.AgentSessionManager"
  if [ -z "${ASM_DB:-}" ] || [ -z "${ASM_CLAUDE_DIR:-}" ]; then
    echo "set ASM_DB and ASM_CLAUDE_DIR to copies (e.g. under tmp/): $1" >&2
    exit 2
  fi
  case "$ASM_DB" in "$real_data"/*) echo "ASM_DB is in the real data directory: $ASM_DB" >&2; exit 2 ;; esac
  if [ "$(cd "$ASM_CLAUDE_DIR" && pwd -P)" = "$(cd "$HOME/.claude" && pwd -P)" ]; then
    echo "ASM_CLAUDE_DIR is the real ~/.claude: use a copy" >&2
    exit 2
  fi
}

# Refuses to go on unless ASM_DB is set and outside the real data directory; the transcripts
# (ASM_CLAUDE_DIR) may be the real ones, which the app only reads (screenshot-usage-view.sh).
require_db_copy() {
  local real_data="$HOME/Library/Application Support/dev.reorx.AgentSessionManager"
  if [ -z "${ASM_DB:-}" ]; then
    echo "set ASM_DB to a copy (e.g. under tmp/): $1" >&2
    exit 2
  fi
  case "$ASM_DB" in "$real_data"/*) echo "ASM_DB is in the real data directory: $ASM_DB" >&2; exit 2 ;; esac
}

# Compiles scripts/winid.swift into tmp/winid when it is missing or older than the source.
build_winid() {
  [ -z "${SHOT_WINID:-}" ] || return 0
  mkdir -p "$ROOT/tmp"
  if [ ! -x "$WINID" ] || [ "$HERE/winid.swift" -nt "$WINID" ]; then
    swiftc -O -o "$WINID" "$HERE/winid.swift"
  fi
}

# capture_window <window id> <png>. screencapture now and then fails with "could not create
# image from window" and the same capture a moment later works (2026-11-16): one retry.
capture_window() {
  screencapture -x -o -l "$1" "$2" 2>/dev/null && return 0
  echo "capture of window $1 failed, once more" >&2
  sleep 0.5
  screencapture -x -o -l "$1" "$2"
}

# capture_rect <x,y,w,h> <png>: a screen region (points from the top-left of the main screen),
# with the same one retry ("could not create image from rect", 2026-11-16).
capture_rect() {
  screencapture -x -R"$1" "$2" 2>/dev/null && return 0
  echo "capture of $1 failed, once more" >&2
  sleep 0.5
  screencapture -x -R"$1" "$2"
}
