#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export OUT="$PWD/out" SERVER="$PWD/server" VERSION=${VERSION:-0.1.0}
ARCH=$(node -p process.arch)
export ARCH
case "$(node -p process.platform)" in
  linux) platform=linux ;;
  darwin) platform=macos ;;
  win32) platform=windows ;;
  *) exit 1 ;;
esac
cd apps/desktop-rune
export BINARY="$PWD/target/release/t3code"
if [[ $platform == windows ]]; then BINARY+=.exe; fi
bash "packaging/$platform/build.sh"
