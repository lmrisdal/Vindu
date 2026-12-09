#!/bin/bash
# Runs as root.
set -euo pipefail

timedatectl set-timezone Europe/Oslo 2>/dev/null || true
