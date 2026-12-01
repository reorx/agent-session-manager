#!/bin/bash
# The GitHub Release body (the workflow passes --notes-file; the generated change list follows):
#   release-notes.sh           install instructions only
#   release-notes.sh <tag>     "What's new" from the annotated tag's message, then the install instructions;
#                              fails when the tag is not annotated or its message is blank, so a Release
#                              never goes out without notes (publish.sh refuses to make such a tag)
# Run in a checkout that has the tag with its message: actions/checkout fetches an annotated tag as a
# plain ref to its commit, so the workflow fetches the tag again first.
set -euo pipefail

source "$(dirname "$0")/config.sh"

# The message of annotated tag $1, empty for a lightweight tag (whose "contents" would be its commit's).
tag_notes() {
    [[ "$(git cat-file -t "refs/tags/$1" 2>/dev/null)" == tag ]] || return 0
    git for-each-ref --format='%(contents)' "refs/tags/$1"
}

if [[ -n "${1:-}" ]]; then
    notes=$(tag_notes "$1")
    if ! grep -q '[^[:space:]]' <<< "$notes"; then
        echo "tag $1 has no notes: it must be an annotated tag with a message (git tag -a $1 -F notes.md)" >&2
        exit 1
    fi
    printf "## What's new\n\n%s\n\n" "$notes"
fi
cat <<MD
## Install

\`\`\`sh
brew install --cask reorx/tap/$CASK_TOKEN
\`\`\`

If Homebrew 7 says it cannot load the cask, run \`brew trust --tap reorx/tap\` first. Or download the dmg below and drag $APP_NAME into Applications.

Requires macOS $MIN_MACOS_VERSION or later on Apple Silicon. Signed with Developer ID and notarized by Apple.

## Updates

The app checks for updates once a day; you can also choose **$APP_NAME → Check for Updates…**. It always asks before installing and relaunching.
MD
