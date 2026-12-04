#!/usr/bin/env bash
# Builds the release archives: wire-<target>.tar.gz, each holding the
# directory wire-<target> with the executable and the license files.
#
#   packaging/package.sh [OUT_DIR [TARGET...]]   (default: target/dist, every target)
#
# Every target is built with cargo-zigbuild, so one Linux or macOS machine
# builds them all. It needs zig and cargo-zigbuild, and openssl and rcodesign
# to sign, plus zip to notarize.
#
# Signing the macOS executables:
#   MACOS_CERT_P12 + MACOS_CERT_PASSWORD   base64 .p12 with a Developer ID
#       Application certificate.
#   neither                                arm64 keeps the ad-hoc signature
#       the linker gives it, and x86_64 stays unsigned.
#
# Notarization runs when APPLE_API_KEY_ID and APPLE_API_ISSUER are set, plus
# the App Store Connect key as APPLE_API_KEY (base64 .p8). It needs the
# Developer ID signature.
set -euo pipefail

all_targets=(
    aarch64-apple-darwin
    x86_64-apple-darwin
    aarch64-unknown-linux-musl
    x86_64-unknown-linux-musl
)

cd "$(dirname "$0")/.."
out="${1:-target/dist}"
shift || true
targets=("$@")
if [[ ${#targets[@]} -eq 0 ]]; then
    targets=("${all_targets[@]}")
fi
mkdir -p "$out"
out="$(cd "$out" && pwd)"

pkgid="$(cargo pkgid -p wire)"
version="${pkgid##*[#@]}"

# zig's default is a newer macOS than Rust's. 11 is the first with Apple silicon.
export MACOSX_DEPLOYMENT_TARGET=11.0
# rcodesign adds the signature's load command in the header padding, which zig
# leaves too small unless it signs the executable itself, as it does on arm64.
export CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS="-C link-arg=-Wl,-headerpad_max_install_names"
export CARGO_TARGET_X86_64_APPLE_DARWIN_RUSTFLAGS="-C link-arg=-Wl,-headerpad_max_install_names"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

macos=()
for target in "${targets[@]}"; do
    echo "==> Building wire $version for $target"
    cargo zigbuild --profile dist --locked --target "$target"

    stage="$tmp/wire-$target"
    mkdir -p "$stage"
    cp "target/$target/dist/wire" LICENSE-MIT LICENSE-APACHE "$stage/"
    if [[ "$target" == *-apple-darwin ]]; then
        macos+=("wire-$target/wire")
    fi
done

if [[ ${#macos[@]} -gt 0 && -n "${MACOS_CERT_P12:-}" ]]; then
    echo "$MACOS_CERT_P12" | base64 --decode > "$tmp/cert.p12"
    printf '%s' "${MACOS_CERT_PASSWORD:-}" > "$tmp/cert-password"
    # rcodesign reads a .p12 only when it is encrypted with 3DES, so openssl
    # converts it to PEM. One that uses RC2 needs OpenSSL 3's legacy provider.
    openssl pkcs12 -in "$tmp/cert.p12" -passin "file:$tmp/cert-password" -nodes \
        -out "$tmp/cert.pem" 2> /dev/null ||
        openssl pkcs12 -legacy -in "$tmp/cert.p12" -passin "file:$tmp/cert-password" -nodes \
            -out "$tmp/cert.pem"
    notarize=false
    sign_flags=(--code-signature-flags runtime)
    if [[ -n "${APPLE_API_KEY_ID:-}" && -n "${APPLE_API_ISSUER:-}" ]]; then
        notarize=true
        # Refuses a certificate or settings that notarization would reject.
        sign_flags+=(--for-notarization)
    fi

    for executable in "${macos[@]}"; do
        echo "==> Signing $executable"
        rcodesign sign --pem-file "$tmp/cert.pem" "${sign_flags[@]}" \
            --binary-identifier io.github.wire-lang.wire "$tmp/$executable"
    done

    if $notarize; then
        echo "${APPLE_API_KEY:?set APPLE_API_KEY}" | base64 --decode > "$tmp/AuthKey.p8"
        rcodesign encode-app-store-connect-api-key --output-path "$tmp/api-key.json" \
            "$APPLE_API_ISSUER" "$APPLE_API_KEY_ID" "$tmp/AuthKey.p8"
        # Apple takes executables only inside a zip, and a ticket cannot be
        # stapled to one, so Gatekeeper looks it up online on the first run.
        (cd "$tmp" && zip -q notarize.zip "${macos[@]}")
        echo "==> Notarizing ${macos[*]} (this takes a few minutes)"
        rcodesign notary-submit --api-key-file "$tmp/api-key.json" --wait \
            --max-wait-seconds 1800 "$tmp/notarize.zip"
    else
        echo "==> Skipping notarization (no App Store Connect key)"
    fi
elif [[ ${#macos[@]} -gt 0 ]]; then
    echo "==> Not signing ${macos[*]} (no MACOS_CERT_P12)"
fi

for target in "${targets[@]}"; do
    tar -C "$tmp" -czf "$out/wire-$target.tar.gz" "wire-$target"
done

echo "==> Done"
ls -l "$out"
