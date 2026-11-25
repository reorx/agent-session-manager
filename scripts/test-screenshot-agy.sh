#!/bin/bash
# Behaviour tests for agy-tour-lib.sh, what screenshot-agy.sh's AGY_TOUR=fav changes agy's data
# with: the tour takes a conversation out only of a clone it made itself in this run, never of
# the folder it was given (a frozen copy, say) or of any other. core's agy_conv fixture stands in
# for the frozen copy. Nothing here starts the app or touches the screen. Usage:
# test-screenshot-agy.sh (or `make test-screenshot-agy`).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
# shellcheck source=agy-tour-lib.sh
. "$here/agy-tour-lib.sh"
work=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "${work:?}"' EXIT

native=a1000031-a999-4000-8000-000000000031
frozen="$work/fz/agy"
mkdir -p "$work/fz" "$work/out"
cp -R "$root/crates/core/tests/fixtures/agy_conv" "$frozen"
listing() { (cd "$1" && find . -type f -print0 | sort -z | xargs -0 shasum); }
frozen_before=$(listing "$frozen")

failed=0
pass() { echo "ok: $1"; }
fail() { echo "FAILED: $1" >&2; failed=1; }
# expect_refused <what> <command...>: the command fails and the frozen copy is as it was
expect_refused() {
  local what=$1
  shift
  if "$@" 2> "$work/why"; then
    fail "$what: went through"
  elif [ "$(listing "$frozen")" != "$frozen_before" ]; then
    fail "$what: refused, but the frozen copy changed"
  else
    pass "$what ($(head -1 "$work/why"))"
  fi
}

expect_refused "no clone made yet: the folder given is not changed" take_out_original "$frozen" "$native" "$work/aside-0"

make_agy_clone "$frozen" "$work/out" > /dev/null
case "$AGY_CLONE" in "$work/out/"*) pass "the clone is in the output folder" ;; *) fail "the clone is at $AGY_CLONE" ;; esac
[ "$(listing "$AGY_CLONE" | grep -v '\.asm-tour-clone$')" = "$frozen_before" ] && pass "the clone has the frozen copy's files" || fail "the clone differs from the frozen copy"

expect_refused "the folder given, once a clone is made" take_out_original "$frozen" "$native" "$work/aside-1"
cp -R "$AGY_CLONE" "$work/elsewhere"
expect_refused "a copy of the clone (its marker too)" take_out_original "$work/elsewhere" "$native" "$work/aside-2"
expect_refused "an id that is not a conversation id" take_out_original "$AGY_CLONE" "../$native" "$work/aside-3"
expect_refused "a folder without agy's summary database" make_agy_clone "$work/out" "$work/out"

if take_out_original "$AGY_CLONE" "$native" "$work/aside-4" > /dev/null; then
  rows=$(sqlite3 "$AGY_CLONE/conversation_summaries.db" "SELECT count(*) FROM conversation_summaries WHERE conversation_id = '$native'")
  if [ "$rows" = 0 ] && [ ! -e "$AGY_CLONE/brain/$native" ] && [ -d "$work/aside-4/brain-$native" ]; then
    pass "the clone loses the conversation as agy's cleanup does"
  else
    fail "the clone still has the conversation ($rows rows)"
  fi
else
  fail "the clone is refused"
fi
[ "$(listing "$frozen")" = "$frozen_before" ] && pass "the frozen copy is as it was" || fail "the frozen copy changed"

printf '%s' "another run" > "$AGY_CLONE/.asm-tour-clone"
expect_refused "the clone with another run's marker" take_out_original "$AGY_CLONE" "a1000035-a999-4000-8000-000000000035" "$work/aside-5"

# the user's idle time, read as the tour reads it (an assignment under set -euo pipefail, where
# a pipeline that ends early would end the tour): whole seconds, and the shell goes on
if out=$(bash -c 'set -euo pipefail; . "$1"; idle=$(idle_seconds); echo "idle=$idle"' _ "$here/agy-tour-lib.sh" 2>&1) && [[ "$out" =~ ^idle=[0-9]+$ ]]; then
  pass "the idle time is read under set -euo pipefail ($out)"
else
  fail "the idle time under set -euo pipefail: $out"
fi

exit "$failed"
