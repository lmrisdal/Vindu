#!/bin/bash
# Runs as the distro's user, in their home folder. vindu runs it again
# whenever this file changes, so every step checks before it acts.
set -euo pipefail

if ! command -v rustup >/dev/null; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
fi

mkdir -p ~/src
