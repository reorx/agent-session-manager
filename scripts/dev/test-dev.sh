#!/bin/bash
# Behaviour tests for the dev scripts: which data directory a development build uses, and which
# processes `make run` stops. Starts no app and touches no real data directory.
set -euo pipefail
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
cleanup() {
    kill "${pids[@]:-}" 2>/dev/null || true
    rm -rf "${work:?}"
}
pids=()
trap cleanup EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

alive() { kill -0 "$1" 2>/dev/null; }
wait_gone() {
    local i
    for i in $(seq 1 30); do alive "$1" || return 0; sleep 0.1; done
    return 1
}

# --- kill-dev-app.sh: the installed app has the same executable name and must survive
installed="$work/Applications/Agent Session Manager.app/Contents/MacOS/agent-session-manager"
dev="$work/target/debug/agent-session-manager"
mkdir -p "$(dirname "$installed")" "$(dirname "$dev")"
# a copy of a system binary is killed by macOS unless it is signed again
for fake in "$installed" "$dev"; do
    cp /bin/sleep "$fake"
    codesign --force --sign - "$fake" 2>/dev/null
done
"$installed" 300 & installed_pid=$!
"$dev" 300 & dev_pid=$!
pids+=("$installed_pid" "$dev_pid")
sleep 0.3
alive "$installed_pid" && alive "$dev_pid" || fail 'the stand-in processes did not start'
scripts/dev/kill-dev-app.sh "$dev"
wait_gone "$dev_pid" || fail 'the dev binary was not stopped'
alive "$installed_pid" || fail 'the installed app was stopped too'
echo 'PASS: kill-dev-app stops the dev binary and leaves a same-named installed app alone'
scripts/dev/kill-dev-app.sh "$dev"
echo 'PASS: kill-dev-app with nothing to stop is fine'

# --- env.sh: data directory of a development build
export HOME="$work/home"
real="$work/real"
devdir="$work/dev"
mkdir -p "$real"
export ASM_REAL_DATA_DIR="$real" ASM_DEV_DATA_DIR="$devdir"
# a ledger in WAL mode whose newest row is still in the WAL file, with the connection open
python3 -I - "$real/usage-ledger.sqlite" <<'PY' &
import sqlite3, sys, time
db = sqlite3.connect(sys.argv[1], isolation_level=None)
db.execute("PRAGMA journal_mode=WAL")
db.execute("PRAGMA wal_autocheckpoint=0")
db.execute("CREATE TABLE t (v TEXT)")
db.execute("INSERT INTO t VALUES ('in the wal')")
open(sys.argv[1] + ".ready", "w").close()
time.sleep(30)
PY
pids+=($!)
for _ in $(seq 1 50); do [[ -e "$real/usage-ledger.sqlite.ready" ]] && break; sleep 0.1; done
rm -f "$real/usage-ledger.sqlite.ready"

source scripts/dev/env.sh
ASM_DB='' use_dev_data app 2>/dev/null
[[ "$ASM_DB" == "$devdir/index-multi.sqlite" ]] || fail "app index is $ASM_DB"
[[ "$(sqlite3 "$devdir/usage-ledger.sqlite" 'select v from t')" == 'in the wal' ]] || fail 'the seed missed what was in the WAL'
[[ ! -e "$devdir/usage-ledger-codex.sqlite" ]] || fail 'seeded a ledger the real directory does not have'
echo 'PASS: dev data defaults to its own directory and seeds the ledger from the real one, WAL included'

sqlite3 "$devdir/usage-ledger.sqlite" "insert into t values ('dev only')"
unset ASM_DB
use_dev_data cli 2>/dev/null
[[ "$ASM_DB" == "$devdir/index-cli-multi.sqlite" ]] || fail "cli index is $ASM_DB"
[[ "$(sqlite3 "$devdir/usage-ledger.sqlite" 'select count(*) from t')" == 2 ]] || fail 'a later call seeded again'
echo 'PASS: asm gets index-cli-multi.sqlite, and the dev ledger is seeded only once'

rm -rf "${devdir:?}"
export ASM_DB="$work/mine/index.sqlite"
use_dev_data app
[[ "$ASM_DB" == "$work/mine/index.sqlite" && ! -e "$devdir" ]] || fail 'a caller-set ASM_DB was not left alone'
echo 'PASS: a caller-set ASM_DB wins and nothing is created'
