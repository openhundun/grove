#!/usr/bin/env bash
# Rasterizes source/grove/assets/app-icon.svg to the PNG the app and the bundle embed.
# Needs bun; the first run downloads sharp-cli through bunx.
set -euo pipefail

readonly REPOSITORY_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPOSITORY_DIR"
bun x sharp-cli -i source/grove/assets/app-icon.svg -o source/grove/assets/app-icon.png
