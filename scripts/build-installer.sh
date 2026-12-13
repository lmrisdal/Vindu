#!/usr/bin/env bash
# Builds vindu and the setup wizard: dist/vindu-setup-<version>.exe
# Needs: Rust with the x86_64-pc-windows-gnu target, mingw-w64, nsis.
set -euo pipefail
cd "$(dirname "$0")/.."

pkgid=$(cargo pkgid)
version=${pkgid##*[#@]}

cargo build --release
mkdir -p dist
makensis -V2 \
    -DVERSION="$version" \
    -DEXE="$PWD/target/x86_64-pc-windows-gnu/release/vindu.exe" \
    -DOUTFILE="$PWD/dist/vindu-setup-$version.exe" \
    installer/vindu.nsi

echo "built dist/vindu-setup-$version.exe"
