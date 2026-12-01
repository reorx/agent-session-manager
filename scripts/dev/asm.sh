#!/bin/bash
# Build the release asm and run it on the dev data directory.
# Usage: asm.sh [asm arguments...]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
source "$here/env.sh"
cd "$here/../.."

# the cargo target dir is set globally, so ask cargo
target_dir=$(cargo metadata --format-version 1 --no-deps 2>/dev/null | python3 -c 'import sys, json; print(json.load(sys.stdin)["target_directory"])')
cargo build --release -p agent-session-core --bin asm -q
use_dev_data cli
exec "$target_dir/release/asm" "$@"
