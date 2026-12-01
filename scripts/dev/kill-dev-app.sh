#!/bin/bash
# Stops running instances of one development binary, matched by its full path, and waits for them.
#   scripts/dev/kill-dev-app.sh <path of the binary>
# The installed app's executable has the same name (agent-session-manager), so matching by name
# would stop it too; here a process counts only when its command starts with exactly this path.
set -euo pipefail

bin=${1:?usage: kill-dev-app.sh <binary path>}
self=$$

matching_pids() {
    local pid cmd
    for pid in $(pgrep -f -- "$bin" || true); do
        [[ "$pid" == "$self" ]] && continue
        cmd=$(ps -o command= -p "$pid" 2>/dev/null) || continue
        if [[ "$cmd" == "$bin" || "$cmd" == "$bin "* ]]; then echo "$pid"; fi
    done
}

pids=$(matching_pids)
[[ -z "$pids" ]] && exit 0
# shellcheck disable=SC2086
kill $pids 2>/dev/null || true
for _ in $(seq 1 20); do
    [[ -z "$(matching_pids)" ]] && exit 0
    sleep 0.1
done
exit 0
