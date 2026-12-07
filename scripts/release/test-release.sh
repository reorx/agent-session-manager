#!/bin/bash
# Behaviour tests for the release scripts. Touches no keychain, network or real signing identity.
set -euo pipefail
cd "$(dirname "$0")/../.."
source scripts/release/config.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

# --- bundle-app.sh: the .app is assembled from the cargo binary, versions come from the tag
mkdir -p "$work/sparkle/Sparkle.framework/Versions/B"
printf 'framework' > "$work/sparkle/Sparkle.framework/Versions/B/Sparkle"
export SPARKLE_DIR="$work/sparkle"
app="$work/out/$APP_NAME.app"
plist="$app/Contents/Info.plist"
scripts/release/bundle-app.sh /usr/bin/true "$app" 1.2.3 42 >/dev/null
expect() {
    local got
    got=$(/usr/libexec/PlistBuddy -c "Print :$1" "$plist")
    [[ "$got" == "$2" ]] || fail "$1 = $got, want $2"
}
expect CFBundleShortVersionString 1.2.3
expect CFBundleVersion 42
expect CFBundleExecutable "$EXECUTABLE"
expect CFBundleIdentifier "$BUNDLE_ID"
expect CFBundleName "$APP_NAME"
expect CFBundlePackageType APPL
expect CFBundleIconFile AppIcon
expect LSMinimumSystemVersion "$MIN_MACOS_VERSION"
expect NSHighResolutionCapable true
expect SUFeedURL "$FEED_URL_DEFAULT"
expect SUPublicEDKey "$SPARKLE_PUBLIC_KEY"
expect SUEnableAutomaticChecks true
expect SUScheduledCheckInterval 86400
expect SUAutomaticallyUpdate false
expect SUAllowsAutomaticUpdates false
[[ -x "$app/Contents/MacOS/$EXECUTABLE" ]] || fail 'executable missing'
cmp -s assets/icon/AppIcon.icns "$app/Contents/Resources/AppIcon.icns" || fail 'icon missing'
[[ -f "$app/Contents/Frameworks/Sparkle.framework/Versions/B/Sparkle" ]] || fail 'Sparkle.framework missing'
echo 'PASS: bundle-app writes the tag version, build number, bundle id, icon, Sparkle feed and public key'

FEED_URL=http://127.0.0.1:8765/appcast.xml scripts/release/bundle-app.sh /usr/bin/true "$app" 1.2.3 42 >/dev/null
expect SUFeedURL http://127.0.0.1:8765/appcast.xml
echo 'PASS: FEED_URL points a local test build at another feed'

for bad in '1.2 42' 'v1.2.3 42' '1.2.3 x'; do
    # shellcheck disable=SC2086
    if scripts/release/bundle-app.sh /usr/bin/true "$work/bad.app" $bad >/dev/null 2>&1; then fail "accepted $bad"; fi
done
echo 'PASS: bundle-app rejects malformed versions and build numbers'
scripts/release/bundle-app.sh /usr/bin/true "$app" 1.2.3 42 >/dev/null

# --- bundle-app.sh --dev (make dev-bundle): its own identity and data, no Sparkle, ad-hoc signed
dev_app="$work/dev/$DEV_APP_NAME.app"
ASM_DB="$work/dev-data/index-multi.sqlite" SPARKLE_DIR="$work/no-sparkle" \
    scripts/release/bundle-app.sh --dev /usr/bin/true "$dev_app" 0.0.0 0 >/dev/null
plist="$dev_app/Contents/Info.plist"
[[ "$DEV_BUNDLE_ID" == com.reorx.agent-session-manager.dev && "$DEV_APP_NAME" == 'Agent Session Manager Dev' ]] || fail 'dev identity'
expect CFBundleIdentifier "$DEV_BUNDLE_ID"
expect CFBundleName "$DEV_APP_NAME"
expect CFBundleDisplayName "$DEV_APP_NAME"
expect CFBundleExecutable "$EXECUTABLE"
expect LSEnvironment:ASM_DB "$work/dev-data/index-multi.sqlite"
! grep -q '<key>SU' "$plist" || fail 'the dev bundle has Sparkle keys'
[[ ! -e "$dev_app/Contents/Frameworks/Sparkle.framework" ]] || fail 'the dev bundle carries Sparkle'
codesign --verify --deep --strict "$dev_app" || fail 'the dev bundle does not verify'
signature=$(codesign -dv "$dev_app" 2>&1)
grep -qx 'Signature=adhoc' <<< "$signature" && grep -qx "Identifier=$DEV_BUNDLE_ID" <<< "$signature" || fail "dev signature: $signature"
plist="$app/Contents/Info.plist"
expect CFBundleIdentifier com.reorx.agent-session-manager
! grep -q LSEnvironment "$plist" || fail 'the release bundle sets an environment'
echo 'PASS: bundle-app --dev makes an ad-hoc signed bundle with the dev id, name and data directory, without Sparkle'

# --- render-appcast.sh: one item for the final dmg, signed and self-verified
mkdir -p "$work/bin"
cat > "$work/bin/sign_update" <<'SH'
#!/bin/bash
set -euo pipefail
printf '%s\n' "$*" >> "$SIGN_LOG"
if [[ " $* " == *' --verify '* ]]; then exit 0; fi
printf 'test-signature\n'
SH
chmod +x "$work/bin/sign_update"
export SIGN_UPDATE="$work/bin/sign_update" SIGN_LOG="$work/sign.log"
dmg="$work/$DMG_NAME-1.2.3.dmg"
printf 'final stapled dmg bytes' > "$dmg"
xml="$work/appcast.xml"
scripts/release/render-appcast.sh "$app" "$dmg" "$xml" 2>/dev/null
xmllint --noout "$xml"
expect_xml() {
    [[ "$(xmllint --xpath "$1" "$xml")" == "$2" ]] || fail "$1 = $(xmllint --xpath "$1" "$xml"), want $2"
}
expect_xml 'count(/rss/channel/item)' 1
expect_xml 'string(/rss/channel/item/*[local-name()="version"])' 42
expect_xml 'string(/rss/channel/item/*[local-name()="shortVersionString"])' 1.2.3
expect_xml 'string(/rss/channel/item/*[local-name()="minimumSystemVersion"])' "$MIN_MACOS_VERSION"
expect_xml 'string(/rss/channel/item/enclosure/@url)' "https://github.com/$REPO/releases/download/v1.2.3/$DMG_NAME-1.2.3.dmg"
expect_xml 'string(/rss/channel/item/enclosure/@length)' "$(stat -f%z "$dmg")"
expect_xml 'string(/rss/channel/item/enclosure/@*[local-name()="edSignature"])' test-signature
expect_xml 'boolean(/rss/channel/item/description)' true
grep -q -- '--verify' "$SIGN_LOG" || fail 'appcast signature was not verified'
echo 'PASS: appcast uses the bundle version, final dmg size and versioned URL, and verifies its signature'

mv "$dmg" "$work/$DMG_NAME-9.9.9.dmg"
if scripts/release/render-appcast.sh "$app" "$work/$DMG_NAME-9.9.9.dmg" "$xml" >/dev/null 2>&1; then
    fail 'accepted a dmg whose name does not match the bundle version'
fi
echo 'PASS: appcast rejects a dmg named for another version'

# --- render-cask.sh
scripts/release/render-cask.sh 1.2.3 "$(printf '%064d' 0)" > "$work/cask.rb"
grep -qx '  auto_updates true' "$work/cask.rb" || fail 'cask lacks auto_updates'
grep -qF "url \"https://github.com/$REPO/releases/download/v#{version}/$DMG_NAME-#{version}.dmg\"" "$work/cask.rb" || fail 'cask url'
grep -qF "app \"$APP_NAME.app\"" "$work/cask.rb" || fail 'cask app stanza'
grep -qF '"~/Library/Application Support/dev.reorx.AgentSessionManager"' "$work/cask.rb" || fail 'cask zap misses the index dir'
echo 'PASS: cask points at the versioned dmg, installs the app and declares auto_updates'

# --- verify-app.sh: every nested code object must be Developer ID, runtime, timestamped; arm64 required
mkdir -p "$app/Contents/Frameworks/Helper.app/Contents/MacOS"
cp /usr/bin/true "$app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper"
cat > "$work/bin/codesign" <<'SH'
#!/bin/bash
if [[ " $* " == *' --verify '* ]]; then exit 0; fi
if [[ " $* " == *' --entitlements '* ]]; then exit 0; fi
if [[ "$*" == *Helper* ]]; then
    case "${BAD_NESTED:-}" in
        identity) echo 'Authority=Apple Development: Wrong' ;;
        *) echo 'Authority=Developer ID Application: Test' ;;
    esac
    [[ "${BAD_NESTED:-}" == runtime ]] || echo 'CodeDirectory flags=0x10000(runtime)'
    [[ "${BAD_NESTED:-}" == timestamp ]] || echo 'Timestamp=Oct 18, 2026'
else
    echo 'Authority=Developer ID Application: Test'
    echo 'CodeDirectory flags=0x10000(runtime)'
    echo 'Timestamp=Oct 18, 2026'
fi
SH
cat > "$work/bin/lipo" <<'SH'
#!/bin/bash
echo "${FAKE_ARCHS:-arm64}"
SH
chmod +x "$work/bin/codesign" "$work/bin/lipo"
PATH="$work/bin:$PATH"
for bad in identity runtime timestamp; do
    if BAD_NESTED="$bad" scripts/release/verify-app.sh "$app" > "$work/verify.log" 2>&1; then
        fail "accepted nested code with bad $bad"
    fi
done
if FAKE_ARCHS=x86_64 scripts/release/verify-app.sh "$app" > "$work/verify.log" 2>&1; then
    fail 'accepted an executable without arm64'
fi
scripts/release/verify-app.sh "$app" > "$work/verify.log" 2>&1 || { cat "$work/verify.log" >&2; fail 'rejected a good bundle'; }
echo 'PASS: verify-app rejects bad nested identity / runtime / timestamp and a missing arm64 slice'

# --- sign-app.sh: inner code before outer bundles, entitlements kept, runtime and timestamp added
cat > "$work/bin/codesign" <<'SH'
#!/bin/bash
set -euo pipefail
if [[ " $* " == *' --verify '* ]]; then exit 0; fi
[[ " $* " == *' --options runtime '* && " $* " == *' --timestamp '* && " $* " == *' --preserve-metadata=entitlements '* ]]
printf '%s\n' "${!#}" >> "$SIGN_ORDER"
SH
export SIGN_ORDER="$work/order"
scripts/release/sign-app.sh "$app"
[[ "$(tail -1 "$SIGN_ORDER")" == "$app" ]] || fail 'outer app was not signed last'
helper_line=$(grep -nFx "$app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper" "$SIGN_ORDER" | cut -d: -f1)
bundle_line=$(grep -nFx "$app/Contents/Frameworks/Helper.app" "$SIGN_ORDER" | cut -d: -f1)
framework_line=$(grep -nFx "$app/Contents/Frameworks/Sparkle.framework" "$SIGN_ORDER" | cut -d: -f1)
[[ "$helper_line" -lt "$bundle_line" && -n "$framework_line" ]] || fail 'nested code signed out of order'
echo 'PASS: sign-app re-signs nested code inside out, keeping entitlements'

# --- cask description: what `brew audit` wants (no leading article, no app name, no final period)
[[ "$DESC" != [Aa]\ * && "$DESC" != [Tt]he\ * && "$DESC" != *"$APP_NAME"* && "$DESC" != *. && ${#DESC} -le 80 ]] || fail "DESC breaks brew audit rules: $DESC"
for source_name in 'Claude Code' Codex Antigravity; do [[ "$DESC" == *"$source_name"* ]] || fail "DESC lacks $source_name"; done
echo 'PASS: the cask description names the three sources and follows the audit rules'

# --- version.sh
source scripts/release/version.sh
for good in 0.0.1 1.0.0 1.10.20; do version_valid "$good" || fail "rejected version $good"; done
for bad in v1.0.0 1.0 1.0.0.0 01.0.0 1.0.x '' ' 1.0.0'; do ! version_valid "$bad" || fail "accepted version '$bad'"; done
version_gt 1.10.0 1.9.0 && version_gt 1.0.1 1.0.0 && version_gt 2.0.0 1.99.99 || fail 'version_gt misses a higher version'
! version_gt 1.0.0 1.0.0 && ! version_gt 1.9.0 1.10.0 && ! version_gt 0.9.9 1.0.0 || fail 'version_gt accepts a version that is not higher'
[[ "$(printf 'v1.9.0\nv1.10.0\nnightly\nv1.2.0\n' | version_latest)" == v1.10.0 ]] || fail 'version_latest is not the numeric maximum'
echo 'PASS: versions are compared by number, and the latest tag is the numeric maximum'

# --- release-notes.sh: What's new from the annotated tag, in front of the install instructions
notes_repo="$work/notes-repo"
git init -q "$notes_repo"
(
    cd "$notes_repo"
    export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
    git commit -q --allow-empty -m one
    printf 'Added Codex sessions.\n\n- Faster search\n' > "$work/tag-notes.md"
    git tag -a v1.1.0 -F "$work/tag-notes.md" --cleanup=whitespace
    git tag v1.2.0
    git tag -a v1.3.0 -m '   '
)
notes_script="$PWD/scripts/release/release-notes.sh"
body=$(cd "$notes_repo" && "$notes_script" v1.1.0)
[[ "$(sed -n 1p <<< "$body")" == "## What's new" ]] || fail "release body does not start with What's new"
grep -qx 'Added Codex sessions.' <<< "$body" && grep -qx -- '- Faster search' <<< "$body" || fail 'tag notes missing from the release body'
[[ "$(grep -n '^## ' <<< "$body" | cut -d: -f2- | tr '\n' '|')" == "## What's new|## Install|## Updates|" ]] || fail 'release body sections are out of order'
[[ "$("$notes_script" | sed -n 1p)" == '## Install' ]] || fail 'release-notes.sh without a tag changed'
for tag in v1.2.0 v1.3.0 v9.9.9; do
    if (cd "$notes_repo" && "$notes_script" "$tag") >/dev/null 2>&1; then fail "made a release body for $tag, which has no notes"; fi
done
echo "PASS: the release body is the tag's notes, then the install instructions; a lightweight, blank or missing tag has none"

# --- publish.sh: checks, dry run, and the whole run against stand-ins for git hosting, gh, brew and the app
stubs="$work/stubs"
mkdir -p "$stubs"
cat > "$stubs/gh" <<'SH'
#!/bin/bash
echo "gh $*" >> "$CALLS"
case "$1 $2" in
    'auth status') exit "${GH_AUTH_FAIL:-0}" ;;
    'run list') echo 1234 ;;
    'run view')
        if [[ "$*" == *'--json status'* ]]; then printf 'completed\t%s\thttps://github.com/runs/1234\n' "${RUN_CONCLUSION:-success}"
        elif [[ "$*" == *'select(.name == "homebrew")'* ]]; then echo "${HOMEBREW_JOB:-success}"
        else echo '  failed: job release, step: Notarize app, package and notarize dmg'; fi ;;
    'release view') echo "${RELEASE_ASSETS:-AgentSessionManager-$VERSION.dmg SHA256SUMS appcast.xml}" ;;
    'api '*) printf '  version "%s"\n' "${CASK_VERSION:-$VERSION}" | base64 ;;
esac
SH
cat > "$stubs/brew" <<'SH'
#!/bin/bash
echo "brew $*" >> "$CALLS"
case "$1" in
    tap) [[ -n "${BREW_NO_TAP:-}" ]] || echo reorx/tap ;;
    trust) [[ -n "${BREW_UNTRUSTED:-}" ]] && echo '{"taps":[]}' || echo '{"taps":["reorx/tap"]}' ;;
    list) exit "${BREW_INSTALLED:-1}" ;;
    install | upgrade)
        plist="$APPS_DIR/Agent Session Manager.app/Contents/Info.plist"
        mkdir -p "$(dirname "$plist")"
        /usr/libexec/PlistBuddy -c "Add :CFBundleShortVersionString string ${INSTALLED_VERSION:-$VERSION}" -c 'Add :CFBundleVersion string 77' "$plist" >/dev/null 2>&1 \
            || /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${INSTALLED_VERSION:-$VERSION}" "$plist" ;;
esac
SH
cat > "$stubs/make" <<'SH'
#!/bin/bash
echo "make $*" >> "$CALLS"
prefix=${2#PREFIX=}
mkdir -p "$prefix/bin"
printf '#!/bin/sh\necho asm\n' > "$prefix/bin/asm"
chmod +x "$prefix/bin/asm"
SH
printf '#!/bin/bash\necho "spctl $*" >> "$CALLS"\necho "$2: accepted"; echo "source=${SPCTL_SOURCE:-Notarized Developer ID}"\n' > "$stubs/spctl"
printf '#!/bin/bash\necho "codesign $*" >> "$CALLS"\nexit "${CODESIGN_FAIL:-0}"\n' > "$stubs/codesign"
printf '#!/bin/bash\necho "open $*" >> "$CALLS"\ntouch "$OPENED"\n' > "$stubs/open"
printf '#!/bin/bash\necho "osascript $*" >> "$CALLS"\n' > "$stubs/osascript"
printf '#!/bin/bash\n[[ -e "$OPENED" ]]\n' > "$stubs/pgrep"
chmod +x "$stubs"/*

# a clone of a bare "origin" on master with the 1.0.0 tag, run from inside it
publish_case=0
new_repo() {
    publish_case=$((publish_case + 1))
    case_dir="$work/publish-$publish_case"
    git init -q --bare -b master "$case_dir/origin.git"
    git clone -q "$case_dir/origin.git" "$case_dir/repo" 2>/dev/null
    (
        cd "$case_dir/repo"
        export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
        git checkout -q -b master
        echo one > file
        git add file
        git commit -q -m 'first release'
        git tag -a v1.0.0 -m 'first'
        echo two > file
        git commit -q -am 'a feature'
        git push -q origin master v1.0.0
    )
    printf 'Codex and Antigravity sessions are listed next to Claude Code ones.\n' > "$case_dir/notes.md"
}
# run_publish VERSION [ENV=value ...]: stdout and stderr in $out, exit status in $rc
run_publish() {
    local version=$1
    shift
    : > "$case_dir/calls"
    rm -f "$case_dir/opened"
    set +e
    out=$(cd "$case_dir/repo" && env PATH="$stubs:$PATH" CALLS="$case_dir/calls" OPENED="$case_dir/opened" APPS_DIR="$case_dir/apps" \
        PREFIX="$case_dir/prefix" VERSION="$version" NOTES="$case_dir/notes.md" POLL_INTERVAL=0 RUN_APPEAR_TIMEOUT=1 RUN_TIMEOUT=1 \
        GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t "$@" \
        "$OLDPWD/scripts/release/publish.sh" < /dev/null 2>&1)
    rc=$?
    set -e
}
root_dir=$PWD
OLDPWD=$root_dir
tag_local() { git -C "$case_dir/repo" tag -l "$1"; }
tag_remote() { git -C "$case_dir/origin.git" tag -l "$1"; }
expect_refused() { # name, expected text; the run must stop in the checks and change nothing
    [[ "$rc" -ne 0 ]] || fail "$1: publish.sh went ahead"
    grep -qF -- "$2" <<< "$out" || { echo "$out" >&2; fail "$1: output lacks '$2'"; }
    [[ -z "$(tag_local v1.1.0)$(tag_remote v1.1.0)" ]] || fail "$1: a tag was made"
    ! grep -qE '^(brew (update|install|upgrade)|make|open) ' "$case_dir/calls" || fail "$1: it installed something"
}

new_repo
run_publish 1.1.0 'DRY_RUN=1'
[[ "$rc" -eq 0 ]] || { echo "$out" >&2; fail "dry run failed ($rc)"; }
for n in 1 2 3 4 5 6 7 8; do grep -q "$n/8" <<< "$out" || fail "dry run does not list step $n/8"; done
grep -q 'dry run: nothing was tagged' <<< "$out" || fail 'dry run does not say it changed nothing'
[[ -z "$(tag_local v1.1.0)$(tag_remote v1.1.0)" ]] || fail 'dry run made a tag'
! grep -qE '^(brew (update|install|upgrade)|make|open|osascript) ' "$case_dir/calls" || fail 'dry run touched brew, make or the app'
[[ "$(git -C "$case_dir/repo" rev-parse HEAD)" == "$(git -C "$case_dir/origin.git" rev-parse master)" ]] || fail 'dry run pushed'
[[ ! -e "$case_dir/apps" && ! -e "$case_dir/prefix" ]] || fail 'dry run installed something'
echo 'PASS: a dry run checks, lists the eight steps, and tags, pushes, installs and opens nothing'

run_publish 1.1.0 'DRY_RUN=1' 'NOTES='
[[ "$rc" -eq 0 ]] && grep -q 'warn  NOTES is not set' <<< "$out" || { echo "$out" >&2; fail 'a dry run without notes should only warn'; }
echo 'PASS: a dry run without notes warns instead of failing'

new_repo; git -C "$case_dir/repo" switch -q -c feature
run_publish 1.1.0; expect_refused 'wrong branch' 'on branch feature'

new_repo; echo x > "$case_dir/repo/untracked"
run_publish 1.1.0; expect_refused 'dirty tree' 'uncommitted changes'

new_repo; echo x > "$case_dir/repo/file"
run_publish 1.1.0; expect_refused 'modified file' 'uncommitted changes'

new_repo
git clone -q "$case_dir/origin.git" "$case_dir/other" 2>/dev/null
(cd "$case_dir/other" && echo three > file && GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t git commit -q -am 'elsewhere' && git push -q origin master)
run_publish 1.1.0; expect_refused 'behind origin' 'behind origin/master'

new_repo; echo x > "$case_dir/repo/untracked"
run_publish v1.1.0; expect_refused 'two failures at once, bad version' "is not MAJOR.MINOR.PATCH"
grep -q 'uncommitted changes' <<< "$out" || fail 'the checks stopped at the first failure instead of listing them all'

new_repo
for v in 1.0.0 0.9.0; do run_publish "$v"; expect_refused "version $v" 'is not above the latest tag v1.0.0'; done
run_publish ''; [[ "$rc" -ne 0 ]] && grep -q 'usage: make release' <<< "$out" || fail 'accepted an empty version'

new_repo; git -C "$case_dir/repo" tag v1.1.0
run_publish 1.1.0
[[ "$rc" -ne 0 ]] && grep -q 'already exists locally' <<< "$out" || fail 'accepted a tag that exists locally'

new_repo; (cd "$case_dir/repo" && git tag v1.1.0 && git push -q origin v1.1.0 && git tag -d v1.1.0 >/dev/null)
run_publish 1.1.0
# the check's own fetch brings the tag in, so it is refused as the latest tag
[[ "$rc" -ne 0 ]] && grep -q 'is not above the latest tag v1.1.0' <<< "$out" || { echo "$out" >&2; fail 'accepted a tag that exists on origin'; }

new_repo
run_publish 1.1.0 'NOTES='; expect_refused 'no notes' 'no release notes'
: > "$case_dir/blank.md"; printf '  \n\n' >> "$case_dir/blank.md"
run_publish 1.1.0 "NOTES=$case_dir/blank.md"; expect_refused 'blank notes' 'is blank'
run_publish 1.1.0 "NOTES=$case_dir/missing.md"; expect_refused 'missing notes file' 'not found'
run_publish 1.1.0 GH_AUTH_FAIL=1; expect_refused 'gh logged out' 'gh is not logged in'
run_publish 1.1.0 BREW_NO_TAP=1; expect_refused 'tap missing' 'is not tapped'
run_publish 1.1.0 BREW_UNTRUSTED=1; expect_refused 'tap untrusted' 'is not trusted'
echo 'PASS: publish.sh refuses, with the fix, a wrong branch, a dirty or behind tree, a bad, old or taken version, missing or blank notes, no gh login, an untapped or untrusted tap; and changes nothing'

new_repo
run_publish 1.1.0
[[ "$rc" -eq 0 ]] || { echo "$out" >&2; fail "the full run failed ($rc)"; }
[[ "$(git -C "$case_dir/repo" cat-file -t refs/tags/v1.1.0)" == tag ]] || fail 'the tag is not annotated'
[[ "$(git -C "$case_dir/repo" for-each-ref --format='%(contents)' refs/tags/v1.1.0)" == "$(cat "$case_dir/notes.md")" ]] || fail "the tag's message is not the notes"
[[ "$(tag_remote v1.1.0)" == v1.1.0 ]] || fail 'the tag was not pushed'
[[ "$(git -C "$case_dir/repo" rev-parse HEAD)" == "$(git -C "$case_dir/origin.git" rev-parse v1.1.0^{commit})" ]] || fail 'the tag is not on the pushed HEAD'
[[ "$(git -C "$case_dir/origin.git" rev-parse master)" == "$(git -C "$case_dir/repo" rev-parse HEAD)" ]] || fail 'master was not pushed'
calls=$(cut -d' ' -f1-2 "$case_dir/calls" | tr '\n' ',')
[[ "$calls" == *'brew update,brew list,brew install,'* && "$calls" != *'brew upgrade'* ]] || fail "a first install should be update, list, install: $calls"
grep -q 'brew install --cask reorx/tap/agent-session-manager' "$case_dir/calls" || fail 'wrong install command'
grep -q "^open -a $case_dir/apps/Agent Session Manager.app" "$case_dir/calls" || fail 'the installed app was not opened'
grep -q "^make install-cli PREFIX=$case_dir/prefix" "$case_dir/calls" || fail 'asm was not reinstalled'
grep -q '^codesign --verify --deep --strict' "$case_dir/calls" && grep -q '^spctl -a -t execute -vv' "$case_dir/calls" || fail 'the installed app was not assessed'
! grep -q '^osascript' "$case_dir/calls" || fail 'asked a stopped app to quit'
grep -q 'build 77' <<< "$out" && grep -q 'releases/tag/v1.1.0' <<< "$out" || fail 'the summary lacks the build number or the Release link'
echo 'PASS: a full run tags with the notes, pushes, waits, verifies, installs with brew, opens the app and reinstalls asm'

new_repo
run_publish 1.1.0 BREW_INSTALLED=0
grep -q 'brew upgrade --cask --greedy reorx/tap/agent-session-manager' "$case_dir/calls" && ! grep -q '^brew install' "$case_dir/calls" || fail 'an installed cask should be upgraded with --greedy'
echo 'PASS: an installed app is upgraded with --greedy, not installed again'

new_repo
run_publish 1.1.0 RUN_CONCLUSION=failure
[[ "$rc" -ne 0 ]] && grep -q 'https://github.com/runs/1234' <<< "$out" && grep -q 'Notarize app' <<< "$out" && grep -q '失败了怎么办' <<< "$out" || { echo "$out" >&2; fail 'a failed run does not print the link, the failed step and where to read on'; }
! grep -qE '^(brew (update|install|upgrade)|make|open) ' "$case_dir/calls" || fail 'installed after a failed run'
for broken in 'RELEASE_ASSETS=SHA256SUMS appcast.xml' HOMEBREW_JOB=failure CASK_VERSION=1.0.0; do
    new_repo
    run_publish 1.1.0 "$broken"
    [[ "$rc" -ne 0 ]] || fail "went on although $broken"
    ! grep -qE '^(brew (update|install|upgrade)|make|open) ' "$case_dir/calls" || fail "installed although $broken"
done
new_repo
run_publish 1.1.0 INSTALLED_VERSION=1.0.0; [[ "$rc" -ne 0 ]] && grep -q 'installed app is 1.0.0' <<< "$out" || fail 'accepted an installed app of the wrong version'
new_repo
run_publish 1.1.0 SPCTL_SOURCE='Developer ID'; [[ "$rc" -ne 0 ]] && grep -q 'Notarized Developer ID' <<< "$out" || fail 'accepted an app Gatekeeper does not call notarized'
new_repo
run_publish 1.1.0 CODESIGN_FAIL=1; [[ "$rc" -ne 0 ]] || fail 'accepted a failed codesign verification'
echo 'PASS: a failed run, missing Release files, a failed homebrew job, a stale cask, a wrong installed version or a failed Gatekeeper / codesign check stops the run before the next step'

# --- the weekly report's fonts: downloaded by checksum, required by release builds
if FONTS_DIR="$work/fonts" FONTS_BASE_URL="file://$work/nowhere" scripts/fetch-fonts.sh >/dev/null 2>&1; then fail 'fetch-fonts succeeded without a source'; fi
mkdir -p "$work/cdn/@fontsource-variable/inter@5.3.1/files"
printf 'not the font' > "$work/cdn/@fontsource-variable/inter@5.3.1/files/inter-latin-wght-normal.woff2"
if out=$(FONTS_DIR="$work/fonts" FONTS_BASE_URL="file://$work/cdn" scripts/fetch-fonts.sh 2>&1); then fail 'fetch-fonts accepted a wrong checksum'; fi
grep -q 'sha256' <<< "$out" || fail "fetch-fonts does not name the checksum: $out"
[[ -z "$(ls -A "$work/fonts")" ]] || fail 'fetch-fonts left a file it had rejected'
echo 'PASS: fetch-fonts fails without a source or with a wrong checksum and keeps nothing'

if ASM_REQUIRE_FONTS=1 ASM_FONTS_DIR="$work/fonts" cargo build -q -p agent-session-core --lib >/dev/null 2>"$work/fonts.log"; then fail 'built without fonts although they are required'; fi
grep -q 'report fonts are missing' "$work/fonts.log" || { cat "$work/fonts.log" >&2; fail 'the build failed for another reason'; }
plan=$(make -n build-release)
grep -q '^scripts/fetch-fonts.sh$' <<< "$plan" && grep -q 'ASM_REQUIRE_FONTS=1 cargo build --release' <<< "$plan" || fail "build-release does not require the fonts: $plan"
plan=$(make -n release-local)
grep -q 'ASM_REQUIRE_FONTS=1 cargo build --release' <<< "$plan" || fail 'release-local does not require the fonts'
grep -q 'ASM_REQUIRE_FONTS=1 make install-cli' scripts/release/publish.sh || fail 'the released asm does not require the fonts'
grep -q 'run: make build-release' .github/workflows/release.yml || fail 'CI does not build through build-release'
echo 'PASS: release builds (CI, release-local, the installed asm) fail without the report fonts'

# --- upgrading from 1.0: its usage is kept, its index deleted, the Codex and agy databases created (three sources)
cargo test -q -p agent-session-core --test upgrade_from_1_0 >/dev/null 2>"$work/upgrade.log" || { cat "$work/upgrade.log" >&2; fail 'the upgrade from 1.0 test failed'; }
echo 'PASS: upgrading from 1.0 keeps its usage, deletes its index and creates the Codex and agy databases (crates/core/tests/upgrade_from_1_0.rs)'
