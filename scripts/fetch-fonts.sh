#!/bin/bash
# Download the fonts the weekly report embeds (Inter, JetBrains Mono; latin subset, variable
# weight) and their licences into assets/fonts/vendor/, which git ignores. Each file is pinned to
# a package version and a sha256; files already there and matching are left alone, so running it
# again needs no network. The core crate's build script inlines them (crates/core/build.rs).
# Usage: scripts/fetch-fonts.sh            FONTS_DIR and FONTS_BASE_URL are for tests.
set -euo pipefail
cd "$(dirname "$0")/.."

dir=${FONTS_DIR:-assets/fonts/vendor}
base=${FONTS_BASE_URL:-https://cdn.jsdelivr.net/npm}
inter="$base/@fontsource-variable/inter@5.3.1"
mono="$base/@fontsource-variable/jetbrains-mono@5.3.1"

sha() { shasum -a 256 "$1" | cut -d' ' -f1; }

# fetch <file> <url> <sha256>
fetch() {
    local file="$dir/${1:?}" url=$2 want=$3 got
    if [[ -f "$file" && "$(sha "$file")" == "$want" ]]; then return 0; fi
    curl -fsSL --retry 2 --connect-timeout 15 --max-time 90 -o "$file.part" "$url" || {
        rm -f "${file:?}.part"
        echo "fetch-fonts: could not download $url" >&2
        return 1
    }
    got=$(sha "$file.part")
    if [[ "$got" != "$want" ]]; then
        rm -f "${file:?}.part"
        echo "fetch-fonts: sha256 of $url is $got, want $want" >&2
        return 1
    fi
    mv "$file.part" "$file"
}

mkdir -p "$dir"
fetch inter-latin.woff2 "$inter/files/inter-latin-wght-normal.woff2" 3100e775e8616cd2611beecfa23a4263d7037586789b43f035236a2e6fbd4c62
fetch inter-LICENSE.txt "$inter/LICENSE" 3b0a5fca3d17942cde889069889dedbbbd075e9b599968c82a95f4d944e9b345
fetch jetbrains-mono-latin.woff2 "$mono/files/jetbrains-mono-latin-wght-normal.woff2" 18be452724bfdc236c074ca94a249a7f41a86752c7d04ab258ce9ed5651f6a7e
fetch jetbrains-mono-LICENSE.txt "$mono/LICENSE" 403581b69dac5cff4079205e01c6b467e56af449ecbd7247693ddb1baafa005b
