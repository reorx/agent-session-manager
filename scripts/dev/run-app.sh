#!/bin/bash
# Run the debug app on the dev data directory, replacing a running debug instance.
# Usage: run-app.sh <debug binary> [autoplay]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
source "$here/env.sh"

bin=${1:?usage: run-app.sh <binary> [autoplay]}

"$here/kill-dev-app.sh" "$bin"
use_dev_data app
if [[ "${2:-}" == autoplay ]]; then
    export ASM_SPIKE_AUTOPLAY=1
fi
exec "$bin"
