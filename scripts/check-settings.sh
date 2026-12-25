#!/bin/sh
# Every setting in the code is in the explained example, and those of the first level are in the files for Docker.
set -eu
cd "$(dirname "$0")/.."

missing=0
lacks() {
    echo "$1 lacks $2" >&2
    missing=1
}

for program in server web; do
    code=crates/$program/src/settings.rs
    field='s/^    pub \([a-z_]*\):.*/\1/p'
    all=$(sed -n "$field" "$code")
    first=$(sed -n "/^pub struct Settings/,/^}/$field" "$code")
    [ "$first" ] || { echo "no settings found in $code" >&2; exit 1; }
    for name in $all; do
        grep -Eq "(^|[^a-z_])$name:" "settings/$program.example.ron" || lacks "settings/$program.example.ron" "$name"
    done
    for name in $first; do
        for file in docker/*/"$program.example.ron" docker/*/"$program.ron"; do
            # Of the second kind there is one for the web program, and copies that Git ignores.
            [ -e "$file" ] || continue
            grep -Eq "^    $name:" "$file" || lacks "$file" "$name"
        done
    done
done
exit $missing
