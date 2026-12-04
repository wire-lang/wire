#!/bin/sh
# Installs wire from a GitHub release of wire-lang/wire.
#
#   curl -fsSL https://github.com/wire-lang/wire/releases/latest/download/install.sh | sh
#
#   WIRE_VERSION       the version to install, as in 0.1.0 (default: the latest release)
#   WIRE_INSTALL_DIR   the directory to install wire into (default: ~/.local/bin)
#
# Everything runs from main on the last line, so a download cut short runs nothing.
set -eu

repo=https://github.com/wire-lang/wire

main() {
    for tool in curl tar uname mktemp; do
        command -v "$tool" > /dev/null 2>&1 || fail "the install script needs $tool"
    done

    detect_target
    resolve_version
    archive="wire-$target.tar.gz"
    release="$repo/releases/download/v$version"

    dir="${WIRE_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}"
    mkdir -p "$dir" 2> /dev/null || fail "cannot create $dir. Set WIRE_INSTALL_DIR to another directory"
    dir="$(cd "$dir" && pwd)"
    [ -w "$dir" ] || fail "cannot write to $dir. Set WIRE_INSTALL_DIR to another directory"

    tmp="$(mktemp -d)"
    staged=
    trap 'rm -rf "$tmp"; [ -z "$staged" ] || rm -f "$staged"' EXIT
    trap 'exit 1' HUP INT TERM

    say "Downloading wire $version for $target"
    if ! download "$release/SHA256SUMS" "$tmp/SHA256SUMS"; then
        [ "$code" != 404 ] || fail "there is no release $version. The releases are at $repo/releases"
        fail "cannot download $release/SHA256SUMS${code:+ (HTTP $code)}"
    fi
    download "$release/$archive" "$tmp/$archive" ||
        fail "cannot download $release/$archive${code:+ (HTTP $code)}"
    check_sum

    tar -xzf "$tmp/$archive" -C "$tmp"
    [ -f "$tmp/wire-$target/wire" ] || fail "$archive holds no wire-$target/wire"

    # The copy sits next to its final name, so the rename replaces the old wire in one step.
    staged="$dir/.wire-install.$$"
    cp "$tmp/wire-$target/wire" "$staged"
    chmod 755 "$staged"
    printed="$("$staged" --version)" || fail "the downloaded wire does not run on this machine"
    mv -f "$staged" "$dir/wire"
    staged=
    say "Installed $printed to $dir/wire"

    case ":$PATH:" in
        *":$dir:"*)
            found="$(command -v wire 2> /dev/null || true)"
            if [ -n "$found" ] && [ "$found" != "$dir/wire" ]; then
                warn "$found comes before $dir on PATH, so \`wire\` runs that one"
            fi
            ;;
        *) explain_path ;;
    esac
}

# Sets target to the release target for this machine.
detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"
    case "$os" in
        Darwin)
            # A shell under Rosetta reports x86_64 on Apple silicon.
            if [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2> /dev/null || true)" = 1 ]; then
                arch=arm64
            fi
            case "$arch" in
                arm64 | aarch64) target=aarch64-apple-darwin ;;
                x86_64) target=x86_64-apple-darwin ;;
                *) unsupported ;;
            esac
            ;;
        Linux)
            case "$arch" in
                aarch64 | arm64) target=aarch64-unknown-linux-musl ;;
                x86_64 | amd64) target=x86_64-unknown-linux-musl ;;
                *) unsupported ;;
            esac
            ;;
        *) unsupported ;;
    esac
}

unsupported() {
    fail "there is no wire for $os on $arch. Releases have builds for aarch64-apple-darwin, \
x86_64-apple-darwin, aarch64-unknown-linux-musl and x86_64-unknown-linux-musl"
}

# Sets version to WIRE_VERSION, else to the latest release's version.
resolve_version() {
    if [ -n "${WIRE_VERSION:-}" ]; then
        case "$WIRE_VERSION" in
            v*) fail "WIRE_VERSION is $WIRE_VERSION. Write the version without the v, as in ${WIRE_VERSION#v}" ;;
        esac
        version="$WIRE_VERSION"
        return
    fi
    # github.com redirects /releases/latest to the latest release's tag, which
    # fixes the release once for both downloads. The API would also work, but
    # it limits requests without a token.
    location="$(curl -sS -o /dev/null -w '%{redirect_url}' "$repo/releases/latest")" ||
        fail "cannot reach $repo"
    case "$location" in
        */releases/tag/v?*) version="${location##*/releases/tag/v}" ;;
        *) fail "cannot find the latest release at $repo/releases/latest" ;;
    esac
}

# Downloads $1 to $2. Sets code to the HTTP status, or to nothing when curl
# fails, in which case curl has printed why.
download() {
    code="$(curl -sSL -o "$2" -w '%{http_code}' "$1")" || code=
    [ "$code" = 200 ]
}

check_sum() {
    expected=
    while read -r sum name; do
        if [ "$name" = "$archive" ]; then
            expected="$sum"
        fi
    done < "$tmp/SHA256SUMS"
    [ -n "$expected" ] || fail "SHA256SUMS lists no $archive"

    if command -v sha256sum > /dev/null 2>&1; then
        actual="$(sha256sum "$tmp/$archive")"
    elif command -v shasum > /dev/null 2>&1; then
        actual="$(shasum -a 256 "$tmp/$archive")"
    else
        fail "the install script needs sha256sum or shasum to check the download"
    fi
    actual="${actual%% *}"
    [ "$actual" = "$expected" ] ||
        fail "$archive has the SHA-256 sum $actual, but SHA256SUMS lists $expected"
}

# Prints the command that puts dir on PATH, for the shell SHELL names.
explain_path() {
    shown="$dir"
    case "$dir" in
        "$HOME"/*) [ "$HOME" = / ] || shown="\$HOME${dir#"$HOME"}" ;;
    esac
    say ""
    say "$dir is not on your PATH. To add it, run:"
    say ""
    case "${SHELL##*/}" in
        fish)
            say "    fish_add_path \"$shown\""
            return
            ;;
        zsh) rc=.zshrc ;;
        bash)
            rc=.bashrc
            [ "$(uname -s)" != Darwin ] || rc=.bash_profile
            ;;
        *)
            say "    export PATH=\"$shown:\$PATH\""
            say ""
            say "and add that line to your shell's startup file."
            return
            ;;
    esac
    say "    echo 'export PATH=\"$shown:\$PATH\"' >> ~/$rc"
    say ""
    say "Then start a new shell."
}

say() {
    printf '%s\n' "$1"
}

warn() {
    printf 'warning: %s\n' "$1" >&2
}

fail() {
    printf 'error: %s\n' "$1" >&2
    exit 1
}

main "$@"
