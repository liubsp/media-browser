#!/bin/sh
# Writes the licence notices of everything the programs are built from. Needs cargo-about.
#   scripts/notices.sh <file> media-browser-server    of one program, as in its image
#   scripts/notices.sh <file>                         of all, the Android app included
set -eu

case "$1" in
    /*) out=$1 ;;
    *) out=$PWD/$1 ;;
esac
cd "$(dirname "$0")/.."

if [ $# -gt 1 ]; then
    set -- --manifest-path "crates/${2#media-browser-}/Cargo.toml"
else
    set -- --workspace
    app=yes
fi
cargo about generate --locked --fail -c scripts/about.toml -o "$out" "$@" scripts/about.hbs

# shortcut: written by hand, since the app has no other library. It matters once android/app/build.gradle.kts has an
# `implementation` line.
if [ "${app:-}" ]; then
    cat >> "$out" <<'END'

--------------------------------------------------------------------------------
The Android app holds parts of the Kotlin standard library and of its annotations,
Copyright JetBrains s.r.o. and Kotlin Programming Language contributors,
under the Apache License 2.0, whose text is above.
END
fi
