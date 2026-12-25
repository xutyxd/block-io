#!/bin/sh
# Writes the licenses of everything that ends inside the program: its libraries, Rust and the C library of Debian.
# Most of them ask for it when the program is given to others. Each text goes once, after the names of who uses it.
#   scripts/licenses.sh > third-party.txt        inside the image that builds (see Dockerfile)
set -eu

TEXTS=$(mktemp -d)
RUST=$(rustc --print sysroot)/share/doc/rust

# add <who uses it> <file>
add() {
    text=$(sha256sum "$2" | cut -c 1-64)

    cp "$2" "$TEXTS/$text"
    echo "$1" >> "$TEXTS/$text.names"
}

# "name v1.2.3": the libraries of this repository have a path after the version
cargo tree --locked --package block-io-server --edges normal --prefix none --format '{p}' |
    grep --invert-match '(/' | sort --unique > "$TEXTS/libraries"

while read -r name version _; do
    find "$CARGO_HOME"/registry/src/*/"$name-${version#v}" -type f \
        \( -iname 'LICENSE*' -o -iname 'COPYING*' -o -iname 'COPYRIGHT*' -o -iname 'NOTICE*' \) > "$TEXTS/files"

    if [ ! -s "$TEXTS/files" ]; then
        echo "$name has no license file" >&2
        exit 1
    fi

    while read -r file; do
        add "$name ${version#v}" "$file"
    done < "$TEXTS/files"
done < "$TEXTS/libraries"

add 'Rust standard library' "$RUST/COPYRIGHT-library.html"
add 'glibc' /usr/share/doc/libc6-dev/copyright

for names in "$TEXTS"/*.names; do
    echo '================================================================================'
    sort --unique "$names"
    echo '--------------------------------------------------------------------------------'
    cat "${names%.names}"
    echo
done

rm -r "$TEXTS"
