# Sourced by the dev scripts: gives a development build its own data directory.
#
# The installed app owns ~/Library/Application Support/dev.reorx.AgentSessionManager/. A development
# build must not touch its index, ledgers or state.json, so it gets a sibling directory (outside
# tmp/, which dev-space cleans). state.json and favorites/ follow the index, so they move with it.
#
#   use_dev_data app   ASM_DB = <dev dir>/index-multi.sqlite      (the app)
#   use_dev_data cli   ASM_DB = <dev dir>/index-cli-multi.sqlite  (asm)
#
# A caller that already set ASM_DB keeps it, and nothing is created or copied (acceptance and
# screenshot runs point it into tmp/). Tests can override ASM_REAL_DATA_DIR and ASM_DEV_DATA_DIR.

use_dev_data() {
    local kind=$1 index
    case "$kind" in
        app) index=index-multi.sqlite ;;
        cli) index=index-cli-multi.sqlite ;;
        *) echo "use_dev_data: unknown kind '$kind'" >&2; return 2 ;;
    esac
    if [[ -n "${ASM_DB:-}" ]]; then
        return 0
    fi
    local support="$HOME/Library/Application Support"
    local real=${ASM_REAL_DATA_DIR:-$support/dev.reorx.AgentSessionManager}
    local dev=${ASM_DEV_DATA_DIR:-$support/dev.reorx.AgentSessionManager.dev}
    mkdir -p "$dev"
    seed_ledgers "$real" "$dev"
    export ASM_DB="$dev/$index"
}

# Copy each usage ledger the dev directory lacks from the real one. The first copy is a snapshot
# and later they go separate ways. sqlite3's backup, not cp: a database in use can have recent
# writes only in its WAL. (Reading a WAL database leaves empty -wal / -shm files beside the
# source; SQLite recreates them whenever anything opens it.) A failed seed is reported and leaves that ledger to start empty.
seed_ledgers() {
    local real=$1 dev=$2 ledger
    for ledger in usage-ledger.sqlite usage-ledger-codex.sqlite usage-ledger-agy.sqlite; do
        if [[ -e "$dev/$ledger" || ! -f "$real/$ledger" ]]; then
            continue
        fi
        # written under another name first, so a half-written seed never looks like a ledger
        if sqlite3 "$real/$ledger" ".backup '$dev/$ledger.seeding'" && mv "$dev/$ledger.seeding" "$dev/$ledger"; then
            echo "dev data: seeded $ledger from the installed app's data" >&2
        else
            rm -f "${dev:?}/$ledger.seeding"
            echo "dev data: could not seed $ledger, the dev one starts empty" >&2
        fi
    done
}
