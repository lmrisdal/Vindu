#!/usr/bin/env bash
# Writes the scoop manifest dist/vindu.json for a release. It is uploaded with
# the release, so scoop installs (and later updates) from its fixed URL:
#   releases:   https://github.com/lmrisdal/Vindu/releases/latest/download/vindu.json
#   dev builds: https://github.com/lmrisdal/Vindu/releases/download/dev/vindu.json
# Usage: scripts/scoop-manifest.sh <version> <release tag> <portable exe>
# The version is what scoop compares on update, so each dev build needs its own.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$1
tag=$2
exe=$3
repo=https://github.com/lmrisdal/Vindu
hash=$(sha256sum "$exe" | cut -d' ' -f1)

mkdir -p dist
cat > dist/vindu.json <<EOF
{
    "version": "$version",
    "description": "Declarative setup for a Windows desktop",
    "homepage": "$repo",
    "url": "$repo/releases/download/$tag/$(basename "$exe")#/vindu.exe",
    "hash": "$hash",
    "bin": "vindu.exe"
}
EOF

echo "wrote dist/vindu.json for $version"
