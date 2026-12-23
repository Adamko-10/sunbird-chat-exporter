#!/bin/bash
# Writes THIRD-PARTY-LICENSES.txt: the notices of the packages that end up in chat-exporter.wasm. They ask for them in
# every copy. Run it after an update of Cargo.lock; the texts come from cargo's own copies of the packages. (Not in the
# list: packages that only run while the plugin is built, and Sunbird's SDK, which has a file of its own.)
set -e
cd "$(dirname "$0")"
PACKAGES="allocator-api2 bitflags itoa lock_api memchr scopeguard serde serde_core serde_json talc tinyvec unicode-normalization wit-bindgen zmij"
OUT=THIRD-PARTY-LICENSES.txt
REGISTRY=$(ls -d "${CARGO_HOME:-$HOME/.cargo}"/registry/src/index.crates.io-*/ | head -1)
LINE="================================================================================"
{
    echo "Other people's packages in chat-exporter.wasm, with their licenses."
    echo "Where a package offers several licenses, the MIT license is used here."
    echo "ChatExporter itself is under the GNU GPL, version 3 or later (LICENSE); Sunbird's SDK: SUNBIRD-SDK-LICENSE.txt."
    for name in $PACKAGES; do
        version=$(tr -d '\r' < Cargo.lock | grep -A1 "^name = \"$name\"$" | sed -n 's/^version = "\(.*\)"/\1/p' | head -1)
        folder="$REGISTRY$name-$version"
        [ -n "$version" ] && [ -d "$folder" ] || { echo "$name $version isn't in $REGISTRY" >&2; exit 1; }
        printf '\n%s\n%s %s\n' "$LINE" "$name" "$version"
        # (as its authors wrote it down, also when the license's text names nobody)
        tr -d '\r' < "$folder/Cargo.toml" | awk '/^authors = \[/ { list = 1 } list || /^(repository|license) = / { print } /\]$/ { list = 0 }'
        found=
        for file in "$folder"/COPYRIGHT "$folder"/LICENSE-MIT* "$folder"/LICENSE.md "$folder"/LICENSE-UNICODE; do
            [ -f "$file" ] || continue
            found=yes
            printf '\n--- %s\n\n' "$(basename "$file")"
            tr -d '\r' < "$file"
        done
        [ -n "$found" ] || { echo "no license text in $folder" >&2; exit 1; }
    done
    printf '\n%s\nRust standard library\n' "$LINE"
    printf 'repository = "https://github.com/rust-lang/rust"\nlicense = "MIT OR Apache-2.0"\n'
    printf '\n--- MIT\n\n'
    tr -d '\r' < "$(rustc --print sysroot | tr '\\' '/')/share/doc/rust/licenses/MIT.txt" |
        sed 's/<year> <copyright holders>/The Rust Project Contributors/'
} > "$OUT.new"
mv "$OUT.new" "$OUT"
echo "$OUT: $(wc -l < "$OUT") lines"
