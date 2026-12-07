#!/bin/bash
# Publish a release and install it on this Mac: make release VERSION=x.y.z [NOTES=file] [DRY_RUN=1]
#
#   1. checks      branch, clean tree, in sync with origin, version, tag, notes, gh, brew (all reported at once)
#   2. tag         annotated tag whose message is the release notes; push master and the tag together
#   3. wait        for the release workflow run the tag starts
#   4. verify      Release assets, the homebrew job, the cask version in the tap
#   5. install     brew update, then brew install (first time) or brew upgrade --greedy; check version,
#                  Gatekeeper and signature of the installed app
#   6. launch      open the installed app (a window appears)
#   7. asm         make install-cli from the tagged commit, check ~/.local/bin/asm
#   8. summary
# DRY_RUN=1 runs step 1 and prints the rest; nothing is tagged, pushed, installed or opened.
# Environment: NOTES (release notes file, markdown, English; asked for in $EDITOR when missing and a
# terminal is attached), DRY_RUN, APPS_DIR (default /Applications), PREFIX (default ~/.local),
# POLL_INTERVAL / RUN_APPEAR_TIMEOUT / RUN_TIMEOUT (seconds; 20 / 300 / 3600).
# Flow, timings and what to do when a step fails: kb/docs/release.md.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
source "$here/config.sh"
source "$here/version.sh"

VERSION=${VERSION:-${1:-}}
TAG=v$VERSION
BRANCH=master
DRY_RUN=${DRY_RUN:-}
NOTES=${NOTES:-}
APPS_DIR=${APPS_DIR:-/Applications}
PREFIX=${PREFIX:-$HOME/.local}
POLL_INTERVAL=${POLL_INTERVAL:-20}
RUN_APPEAR_TIMEOUT=${RUN_APPEAR_TIMEOUT:-300}
RUN_TIMEOUT=${RUN_TIMEOUT:-3600}
APP="$APPS_DIR/$APP_NAME.app"
DOC=kb/docs/release.md
failures=0
notes_file=''
scratch=$(mktemp -d)
trap 'rm -rf "${scratch:?}"' EXIT

say() { printf '%s\n' "$*"; }
ok() { say "  ok    $*"; }
warn() { say "  warn  $*"; }
bad() { say "  FAIL  $1" >&2; say "        fix: $2" >&2; failures=$((failures + 1)); }
die() { say "error: $*" >&2; exit 1; }
step() { say; say "[$1] $2"; }
dry() { [[ -n "$DRY_RUN" ]]; }

# --- 1. checks

check_branch() {
    local now
    now=$(git rev-parse --abbrev-ref HEAD)
    if [[ "$now" == "$BRANCH" ]]; then ok "on $BRANCH"; else bad "on branch $now, releases are cut from $BRANCH" "git switch $BRANCH"; fi
}

check_clean() {
    if [[ -z "$(git status --porcelain)" ]]; then ok 'working tree clean'
    else bad 'uncommitted changes (ignored files do not count)' 'commit them, or stash what does not belong to this release'; fi
}

check_origin() {
    if ! git fetch --quiet --tags origin; then
        bad 'cannot fetch origin' 'check the network and `git remote -v`'
        return
    fi
    local behind ahead
    read -r behind ahead < <(git rev-list --left-right --count "origin/$BRANCH...HEAD")
    if (( behind > 0 )); then bad "$BRANCH is $behind commit(s) behind origin/$BRANCH" "git pull --rebase origin $BRANCH, then run the tests again"
    elif (( ahead > 0 )); then ok "$ahead commit(s) ahead of origin/$BRANCH (they are pushed with the tag)"
    else ok "in sync with origin/$BRANCH"; fi
}

check_version() {
    if ! version_valid "$VERSION"; then
        bad "version '$VERSION' is not MAJOR.MINOR.PATCH" 'pass VERSION=1.2.3 (no leading v)'
        return
    fi
    local latest
    latest=$(git tag -l 'v*' | version_latest)
    if [[ -z "$latest" ]]; then ok "version $VERSION (no earlier tag)"
    elif version_gt "$VERSION" "${latest#v}"; then ok "version $VERSION is above the latest tag $latest"
    else bad "version $VERSION is not above the latest tag $latest" "pick a higher one: new features raise the minor, fixes only the patch ($DOC)"; fi
    if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then bad "tag $TAG already exists locally" "git tag -d $TAG, if nothing was published from it"
    elif git ls-remote --exit-code --tags origin "refs/tags/$TAG" >/dev/null 2>&1; then bad "tag $TAG already exists on origin" "a published tag is never moved: release the next version"
    else ok "tag $TAG is free"; fi
}

# Sets notes_file to a non-blank notes file, or reports why not. A dry run without notes only warns.
check_notes() {
    if [[ -z "$NOTES" ]] && ! dry && [[ -t 0 && -t 1 ]]; then ask_notes; fi
    if [[ -z "$NOTES" ]]; then
        if dry; then warn 'NOTES is not set: a real run needs NOTES=path/to/notes.md (English, what changed for the user)'
        else bad 'no release notes' 'write the notes (English, user-visible changes since the last tag) and pass NOTES=path/to/notes.md'; fi
        return
    fi
    if [[ ! -f "$NOTES" ]]; then bad "NOTES file not found: $NOTES" 'pass the path of an existing markdown file'
    elif ! grep -q '[^[:space:]]' "$NOTES"; then bad "NOTES file is blank: $NOTES" 'write the release notes into it'
    else notes_file=$NOTES; ok "release notes: $NOTES ($(wc -l < "$NOTES" | tr -d ' ') lines)"; fi
}

ask_notes() {
    local draft="$scratch/notes.md"
    printf '%s\n' '<!-- Release notes in English: what changed for the user since the last release. This line is removed. -->' > "$draft"
    "${EDITOR:-vi}" "$draft"
    grep -v '^<!--.*-->$' "$draft" > "$scratch/notes-final.md" || true
    NOTES="$scratch/notes-final.md"
}

check_tools() {
    if gh auth status >/dev/null 2>&1; then ok 'gh is logged in'; else bad 'gh is not logged in' 'gh auth login'; fi
    if ! command -v brew >/dev/null 2>&1; then bad 'brew not found' 'install Homebrew'; return; fi
    if ! brew tap 2>/dev/null | grep -qx "$TAP"; then bad "tap $TAP is not tapped" "brew tap $TAP"
    elif ! brew trust --json v1 2>/dev/null | grep -q "\"$TAP\""; then bad "tap $TAP is not trusted" "brew trust --tap $TAP"
    else ok "brew has $TAP, trusted"; fi
}

run_checks() {
    step 1/8 "checks for $TAG"
    check_branch; check_clean; check_origin; check_version; check_notes; check_tools
    if (( failures > 0 )); then
        say >&2
        say "stopped: $failures check(s) failed. Nothing was tagged, pushed or installed." >&2
        exit 1
    fi
}

# --- the plan

print_plan() {
    local latest
    latest=$(git tag -l 'v*' | version_latest)
    say
    say "since ${latest:-the first commit}: $(git rev-list --count "${latest:+$latest..}HEAD") commit(s); releasing $(git rev-parse --short HEAD) as $TAG"
    say
    say 'steps that follow:'
    say "  2/8 git tag -a $TAG -F <notes>; git push --atomic origin $BRANCH $TAG      (the tag starts the workflow)"
    say "  3/8 wait for the release workflow run of $TAG (about 20 to 25 minutes: tests, build, two notarizations)"
    say "  4/8 check Release $TAG: $DMG_NAME-$VERSION.dmg, SHA256SUMS, appcast.xml; the homebrew job; cask $CASK_TOKEN $VERSION in $TAP_REPO"
    say "  5/8 quit the installed app if it runs (Apple event, not key presses); brew update; brew install --cask $TAP/$CASK_TOKEN"
    say "      or, when installed, brew upgrade --cask --greedy $TAP/$CASK_TOKEN; check version, Gatekeeper (Notarized Developer ID), codesign"
    say "  6/8 open -a \"$APP\"                          (opens a window)"
    say "  7/8 make install-cli PREFIX=$PREFIX; check $PREFIX/bin/asm"
    say '  8/8 summary, and what to update afterwards'
}

# --- 2. tag and push

tag_and_push() {
    step 2/8 "tag $TAG and push"
    git tag -a "$TAG" -F "$notes_file" --cleanup=whitespace
    # one atomic push: the workflow must never see the tag without the commits it names
    if ! git push --atomic origin "$BRANCH" "refs/tags/$TAG"; then
        say "push failed; the tag exists only here. Fix the cause, then: git push --atomic origin $BRANCH $TAG" >&2
        say "or remove it with: git tag -d $TAG" >&2
        exit 1
    fi
    ok "pushed $BRANCH and $TAG"
}

# --- 3. wait for the workflow

run_id=''
run_url=''

find_run() {
    local sha waited=0
    sha=$(git rev-list -n1 "$TAG")
    while :; do
        run_id=$(gh run list --repo "$REPO" --workflow release.yml --branch "$TAG" --json databaseId,headSha \
            --jq "map(select(.headSha == \"$sha\")) | .[0].databaseId // empty") || run_id=''
        [[ -n "$run_id" ]] && return 0
        (( waited >= RUN_APPEAR_TIMEOUT )) && fail_run "no workflow run appeared for $TAG within ${RUN_APPEAR_TIMEOUT}s"
        sleep "$POLL_INTERVAL"; waited=$((waited + POLL_INTERVAL))
    done
}

fail_run() {
    say "release failed: $1" >&2
    say "  run:    ${run_url:-https://github.com/$REPO/actions}" >&2
    if [[ -n "$run_id" ]]; then
        gh run view "$run_id" --repo "$REPO" --json jobs \
            --jq '.jobs[] | select(.conclusion == "failure") | "  failed: job \(.name), step: \([.steps[] | select(.conclusion == "failure") | .name] | join(", "))"' >&2 || true
    fi
    say "  what to do: $DOC, section \"失败了怎么办\"" >&2
    exit 1
}

wait_for_run() {
    step 3/8 "wait for the release workflow of $TAG"
    find_run
    local status conclusion waited=0
    while :; do
        IFS=$'\t' read -r status conclusion run_url < <(gh run view "$run_id" --repo "$REPO" --json status,conclusion,url \
            --jq '[.status, .conclusion, .url] | @tsv')
        [[ "$status" == completed ]] && break
        (( waited >= RUN_TIMEOUT )) && fail_run "run still $status after ${RUN_TIMEOUT}s"
        sleep "$POLL_INTERVAL"; waited=$((waited + POLL_INTERVAL))
    done
    if [[ "$conclusion" != success ]]; then fail_run "run $run_id finished as $conclusion"; fi
    ok "run $run_id succeeded: $run_url"
}

# --- 4. the published Release and the tap

verify_release() {
    step 4/8 "verify Release $TAG and the cask"
    local assets want
    assets=$(gh release view "$TAG" --repo "$REPO" --json assets --jq '[.assets[].name] | sort | join(" ")')
    for want in "$DMG_NAME-$VERSION.dmg" SHA256SUMS appcast.xml; do
        [[ " $assets " == *" $want "* ]] || fail_run "Release $TAG lacks $want (has: $assets)"
    done
    ok "Release has the dmg, SHA256SUMS and appcast.xml"
    local homebrew
    homebrew=$(gh run view "$run_id" --repo "$REPO" --json jobs --jq '.jobs[] | select(.name == "homebrew") | .conclusion')
    [[ "$homebrew" == success ]] || fail_run "the homebrew job is '${homebrew:-missing}'"
    ok 'homebrew job succeeded'
    local cask_version
    cask_version=$(gh api "repos/$TAP_REPO/contents/Casks/$CASK_TOKEN.rb" --jq .content | base64 -d | sed -n 's/^  version "\(.*\)"$/\1/p')
    [[ "$cask_version" == "$VERSION" ]] || fail_run "cask in $TAP_REPO is at '${cask_version:-?}', not $VERSION"
    ok "cask in $TAP_REPO is at $VERSION"
}

# --- 5. install on this Mac

app_running() { pgrep -f "$APP/Contents/MacOS/$EXECUTABLE" >/dev/null 2>&1; }

# The installed app is asked to quit with the Apple event `quit` addressed by bundle id: what the cask's
# `uninstall quit` sends during an upgrade, and the same as Quit in its menu. No System Events, no key
# presses (they would land in whatever window the user is typing in).
quit_installed_app() {
    app_running || return 0
    say "  the installed app is running: asking it to quit (Apple event to $BUNDLE_ID)"
    osascript -e "tell application id \"$BUNDLE_ID\" to quit" >/dev/null 2>&1 || true
    local i
    for i in $(seq 1 50); do app_running || return 0; sleep 0.2; done
    die "the installed app did not quit within 10 s. Quit it from its menu, then run: brew upgrade --cask --greedy $TAP/$CASK_TOKEN (the release itself is done)"
}

install_app() {
    step 5/8 "install $VERSION with Homebrew"
    quit_installed_app
    brew update
    if brew list --cask "$CASK_TOKEN" >/dev/null 2>&1; then
        brew upgrade --cask --greedy "$TAP/$CASK_TOKEN"
    else
        brew install --cask "$TAP/$CASK_TOKEN"
    fi
    verify_installed
}

verify_installed() {
    local plist="$APP/Contents/Info.plist" shown assessed
    [[ -f "$plist" ]] || die "$APP is not installed after brew finished"
    shown=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$plist")
    [[ "$shown" == "$VERSION" ]] || die "installed app is $shown, expected $VERSION (brew may not have seen the new cask: brew update; brew upgrade --cask --greedy $TAP/$CASK_TOKEN)"
    build=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$plist")
    ok "installed $APP: $shown (build $build)"
    assessed=$(spctl -a -t execute -vv "$APP" 2>&1 || true)
    grep -q 'source=Notarized Developer ID' <<< "$assessed" || die "Gatekeeper does not report Notarized Developer ID: $assessed"
    ok 'spctl: source=Notarized Developer ID'
    codesign --verify --deep --strict "$APP" || die "codesign --verify --deep --strict failed for $APP"
    ok 'codesign --verify --deep --strict passed'
}

# --- 6. launch

launch_app() {
    step 6/8 'open the installed app'
    open -a "$APP"
    local i
    for i in $(seq 1 50); do
        if app_running; then ok 'the app is running'; return 0; fi
        sleep 0.3
    done
    die "the app did not start within 15 s: open it by hand and check Console for crashes"
}

# --- 7. asm

install_asm() {
    step 7/8 "install asm from $(git rev-parse --short HEAD)"
    [[ "$(git rev-parse HEAD)" == "$(git rev-list -n1 "$TAG")" ]] || die "HEAD is not the commit of $TAG: git switch $BRANCH, then make install-cli"
    local marker="$scratch/marker" target="$PREFIX/bin/asm"
    touch "$marker"
    ASM_REQUIRE_FONTS=1 make install-cli PREFIX="$PREFIX"
    [[ -n "$(find "$target" -newer "$marker" 2>/dev/null)" ]] || die "$target was not rewritten by make install-cli"
    "$target" --help >/dev/null || die "$target does not run"
    ok "$target is new ($(stat -f '%Sm' "$target"))"
    local found
    found=$(command -v asm || true)
    [[ "$found" == "$target" ]] || warn "the asm found in PATH is '${found:-none}', not $target"
}

# --- 8. summary

summary() {
    step 8/8 'done'
    say "  version:   $VERSION (build $build)"
    say "  release:   https://github.com/$REPO/releases/tag/$TAG"
    say "  workflow:  $run_url"
    say "  installed: $APP"
    say "  asm:       $PREFIX/bin/asm"
    say
    say "left to do (kb/docs/release.md):"
    say "  - add a row to the release table: $TAG, $(date +%Y-%m-%d), build $build, the headline changes"
    say "  - drop what this release settled from kb/next-up.md, then commit: git add kb && git commit (push with the next release, or now)"
}

main() {
    [[ -n "$VERSION" ]] || die 'usage: make release VERSION=x.y.z [NOTES=notes.md] [DRY_RUN=1]'
    run_checks
    print_plan
    if dry; then
        say
        say 'dry run: nothing was tagged, pushed, installed or opened.'
        exit 0
    fi
    tag_and_push
    wait_for_run
    verify_release
    install_app
    launch_app
    install_asm
    summary
}

main
