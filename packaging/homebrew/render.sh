#!/usr/bin/env bash
# Prints Formula/wire.rb for a release: wire.rb.in with the version and each
# archive's sum from the release's SHA256SUMS.
#
#   packaging/homebrew/render.sh VERSION SHA256SUMS > Formula/wire.rb
set -euo pipefail

if [[ $# -ne 2 ]]; then
    echo "usage: $0 VERSION SHA256SUMS" >&2
    exit 2
fi
version="$1"
sums="$2"

targets=(
    aarch64-apple-darwin
    x86_64-apple-darwin
    aarch64-unknown-linux-musl
    x86_64-unknown-linux-musl
)

edits=(-e "s/@VERSION@/$version/g")
for target in "${targets[@]}"; do
    sum="$(awk -v name="wire-$target.tar.gz" '$2 == name { print $1 }' "$sums")"
    if [[ ! "$sum" =~ ^[0-9a-f]{64}$ ]]; then
        echo "error: $sums lists no SHA-256 sum for wire-$target.tar.gz" >&2
        exit 1
    fi
    edits+=(-e "s/@SHA256_$target@/$sum/")
done

formula="$(sed "${edits[@]}" "$(dirname "$0")/wire.rb.in" | grep -v '^# ')"
if [[ "$formula" == *@*@* ]]; then
    echo "error: wire.rb.in has a placeholder render.sh does not fill in" >&2
    exit 1
fi
printf '%s\n' "$formula"
