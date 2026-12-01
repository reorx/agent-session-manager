#!/bin/bash
# Assemble the release .app around the cargo binary: Info.plist (version from the tag), icon, Sparkle.framework.
# Signing happens afterwards in sign-app.sh. The app loads Sparkle at runtime (crates/app/src/updater.rs),
# so only this bundle has an updater; the bare debug binary has none.
# Usage: bundle-app.sh [--dev] <binary> <path/to/App.app> <version> <build-number>
#   --dev        a development bundle (make dev-bundle): DEV_APP_NAME and DEV_BUNDLE_ID, no Sparkle,
#                ad-hoc signed here, and LSEnvironment pointing it at the dev data directory
#                (scripts/dev/env.sh), so that opening it never touches the installed app's data
#   FEED_URL     overrides SUFeedURL, for local update tests against a feed on 127.0.0.1
#   SPARKLE_DIR  directory holding Sparkle.framework (default: the release tarball from sparkle-tools.sh)
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
source "$here/config.sh"
usage='usage: bundle-app.sh [--dev] BINARY APP VERSION BUILD'
dev=
if [[ "${1:-}" == --dev ]]; then
    dev=1
    shift
    APP_NAME=$DEV_APP_NAME
    BUNDLE_ID=$DEV_BUNDLE_ID
fi
bin=${1:?$usage}
app=${2:?$usage}
version=${3:?$usage}
build=${4:?$usage}
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "version must be MAJOR.MINOR.PATCH: $version" >&2; exit 1; }
[[ "$build" =~ ^[0-9]+$ ]] || { echo "build number must be an integer: $build" >&2; exit 1; }
[[ -f "$bin" ]] || { echo "binary not found: $bin" >&2; exit 1; }
[[ -n "$dev" ]] || sparkle_dir=${SPARKLE_DIR:-$(dirname "$("$here/sparkle-tools.sh")")}
feed_url=${FEED_URL:-$FEED_URL_DEFAULT}

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Frameworks"
install -m 755 "$bin" "$app/Contents/MacOS/$EXECUTABLE"
cp "$root/assets/icon/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
# ditto keeps the framework's Versions/Current symlinks
[[ -n "$dev" ]] || ditto "$sparkle_dir/Sparkle.framework" "$app/Contents/Frameworks/Sparkle.framework"

# Sparkle: check once a day, always ask before installing (no silent updates)
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleDisplayName</key><string>$APP_NAME</string>
    <key>CFBundleExecutable</key><string>$EXECUTABLE</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundleIdentifier</key><string>$BUNDLE_ID</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>$APP_NAME</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$build</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>LSMinimumSystemVersion</key><string>$MIN_MACOS_VERSION</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSHumanReadableCopyright</key><string>MIT License</string>
    <key>SUFeedURL</key><string>$feed_url</string>
    <key>SUPublicEDKey</key><string>$SPARKLE_PUBLIC_KEY</string>
    <key>SUEnableAutomaticChecks</key><true/>
    <key>SUScheduledCheckInterval</key><integer>86400</integer>
    <key>SUAutomaticallyUpdate</key><false/>
    <key>SUAllowsAutomaticUpdates</key><false/>
</dict>
</plist>
PLIST
if [[ -n "$dev" ]]; then
    for key in SUFeedURL SUPublicEDKey SUEnableAutomaticChecks SUScheduledCheckInterval SUAutomaticallyUpdate SUAllowsAutomaticUpdates; do
        plutil -remove "$key" "$app/Contents/Info.plist"
    done
    source "$here/../dev/env.sh"
    use_dev_data app
    # LaunchServices starts the app with this; a relative path would be taken from /
    [[ "$ASM_DB" == /* ]] || ASM_DB="$PWD/$ASM_DB"
    plutil -insert LSEnvironment -json '{}' "$app/Contents/Info.plist"
    plutil -insert LSEnvironment.ASM_DB -string "$ASM_DB" "$app/Contents/Info.plist"
fi
plutil -lint "$app/Contents/Info.plist" >/dev/null
if [[ -n "$dev" ]]; then
    codesign --force --sign - "$app"
    echo "✓ $app (dev, $BUNDLE_ID, data $ASM_DB)"
else
    echo "✓ $app ($version, build $build, feed $feed_url)"
fi
