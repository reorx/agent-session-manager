# What screenshot-agy.sh's AGY_TOUR=fav changes agy's data with, and how it reads the user's idle
# time; sourced by it and by its tests (test-screenshot-agy.sh). The tour takes the favorite's
# original out of agy's root as agy's cleanup does; it does so only in a clone it made in this
# run (`make_agy_clone`), never in the folder it was given (a frozen copy, say) or in any other:
# `take_out_original` refuses them.

# seconds since the user last touched the keyboard or mouse, from the first HIDIdleTime. awk reads
# to the end: a reader that stops early leaves ioreg a SIGPIPE, which under pipefail fails the
# pipeline and, in an assignment under set -e, ends the tour
idle_seconds() {
  ioreg -c IOHIDSystem | awk '/HIDIdleTime/ && seen == 0 {print int($NF / 1000000000); seen = 1}'
}

# The clone this run made of agy's root (`make_agy_clone`); empty until then.
AGY_CLONE=

# make_agy_clone <agy root> <output folder>: clone the root (APFS clones: no space taken) into a
# new folder of the output folder, mark it as this run's and set AGY_CLONE to it.
make_agy_clone() {
  local from=$1 out=$2
  [ -f "$from/conversation_summaries.db" ] || { echo "no agy root (conversation_summaries.db) at $from" >&2; return 1; }
  local clone="$out/agy-clone-$$"
  [ ! -e "$clone" ] || { echo "$clone is there already" >&2; return 1; }
  mkdir -p "$out"
  cp -c -R "$from" "$clone" 2> /dev/null || cp -R "$from" "$clone"
  printf '%s' "$$" > "$clone/.asm-tour-clone"
  AGY_CLONE=$(cd "$clone" && pwd -P)
}

# require_own_clone <dir>: whether <dir> is the clone this run made (the same folder, with this
# run's mark); says why not.
require_own_clone() {
  local dir=$1
  [ -n "$AGY_CLONE" ] || { echo "refused: this run made no clone of agy's root, and changes no other" >&2; return 1; }
  [ -d "$dir" ] || { echo "refused: no folder at $dir" >&2; return 1; }
  local real
  real=$(cd "$dir" && pwd -P)
  [ "$real" = "$AGY_CLONE" ] || { echo "refused: $dir is not this run's clone ($AGY_CLONE)" >&2; return 1; }
  [ "$(cat "$dir/.asm-tour-clone" 2> /dev/null)" = "$$" ] || { echo "refused: $dir is not marked as this run's clone" >&2; return 1; }
}

# take_out_original <clone> <conversation id> <aside folder>: what agy's cleanup leaves of the
# conversation: no summary row, no brain folder, no conversation database (the last two moved to
# the aside folder). Only in this run's clone.
take_out_original() {
  local dir=$1 native=$2 aside=$3
  [[ "$native" =~ ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$ ]] || { echo "refused: not a conversation id: $native" >&2; return 1; }
  require_own_clone "$dir" || return 1
  mkdir -p "$aside"
  sqlite3 "$dir/conversation_summaries.db" "DELETE FROM conversation_summaries WHERE conversation_id = '$native';"
  mv "${dir:?}/brain/${native:?}" "$aside/brain-$native"
  if [ -f "$dir/conversations/$native.db" ]; then mv "${dir:?}/conversations/${native:?}.db" "$aside/"; fi
  echo "took $native out of $dir (kept in $aside)"
}
