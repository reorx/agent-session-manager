#!/usr/bin/env bash
# Property test of the weekly report template (crates/core/src/report/template.html) in headless
# Chromium (agent-browser): random reports from a fixed seed, at 1280px, 760px (narrow desktop, no pager) and 390px wide. For any
# data the page must not throw, show NaN / null / undefined, show a dollar amount when amounts are
# hidden, run or create injected markup, or overflow sideways. Run it after changing the template.
#
# usage: scripts/report-template/fuzz.sh [count] [seed]     (default 400 reports from seed 1)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
COUNT="${1:-400}"
SEED="${2:-1}"
OUT="${FUZZ_OUT:-$ROOT/tmp/report-template-fuzz}"
SESSION="asm-report-fuzz-$$"
mkdir -p "$OUT"
cp "$ROOT/scripts/report-template/fuzz.js" "$OUT/fuzz.js"
# the template with the generator in place of the injected data
python3 -I - "$ROOT/crates/core/src/report/template.html" "$OUT/harness.html" <<'PY'
import sys
template = open(sys.argv[1], encoding="utf-8").read()
marker = "<!--__ASM_REPORT_DATA__-->"
assert template.count(marker) == 1, "the template needs the data marker once"
open(sys.argv[2], "w", encoding="utf-8").write(template.replace(marker, '<script src="fuzz.js"></script>'))
PY
cleanup() { agent-browser --session "$SESSION" close >/dev/null 2>&1 || true; }
trap cleanup EXIT
status=0
for width in 1280 760 390; do
  agent-browser --session "$SESSION" set viewport "$width" 900 >/dev/null
  agent-browser --session "$SESSION" open "file://$OUT/harness.html" >/dev/null
  result=$(agent-browser --session "$SESSION" eval "window.__fuzz($SEED, $COUNT)")
  errors=$(agent-browser --session "$SESSION" errors)
  echo "${width}px: $result"
  [[ -n "$errors" ]] && echo "page errors: $errors"
  if [[ "$result" != *'\"failed\":0}'* || -n "$errors" ]]; then status=1; fi
done
[[ $status == 0 ]] && echo "PASS" || echo "FAIL"
exit $status
