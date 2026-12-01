# Version helpers for publish.sh (sourced, not run).

# MAJOR.MINOR.PATCH, digits only, no leading v: the form the tag workflow and bundle-app.sh accept.
version_valid() { [[ "${1:-}" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; }

# True when $1 is a higher version than $2 (numeric per part: 1.10.0 > 1.9.0).
version_gt() {
    local -a a b
    IFS=. read -r -a a <<< "$1"
    IFS=. read -r -a b <<< "$2"
    local i
    for i in 0 1 2; do
        if (( 10#${a[i]:-0} > 10#${b[i]:-0} )); then return 0; fi
        if (( 10#${a[i]:-0} < 10#${b[i]:-0} )); then return 1; fi
    done
    return 1
}

# The highest vX.Y.Z among the lines on stdin (tag names); prints nothing when there is none.
version_latest() {
    local tag best=''
    while read -r tag; do
        version_valid "${tag#v}" || continue
        if [[ -z "$best" ]] || version_gt "${tag#v}" "${best#v}"; then best=$tag; fi
    done
    [[ -z "$best" ]] || printf '%s\n' "$best"
}
