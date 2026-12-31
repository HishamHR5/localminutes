#!/bin/sh
# Builds LocalMinutes.app (macOS) with its two helpers inside: tapcap
# (records the meeting apps) and llama-server (runs the summary models).
# Usage: scripts/build-app.sh [--debug]
set -eu
cd "$(dirname "$0")/.."
TRIPLE=$(rustc -vV | sed -n 's/^host: //p')
swift build -c release --package-path sidecars/mac-tapcap
mkdir -p apps/desktop/src-tauri/binaries
# Tauri copies binaries/tapcap-<target triple> to Contents/MacOS/tapcap.
cp sidecars/mac-tapcap/.build/release/tapcap "apps/desktop/src-tauri/binaries/tapcap-$TRIPLE"
# The summary engine: the first build takes some minutes, then it is cached.
LLAMA=$(scripts/build-llama.sh)
cp "$LLAMA" "apps/desktop/src-tauri/binaries/llama-server-$TRIPLE"
cd apps/desktop
npm ci --prefix ui >/dev/null
npm ci >/dev/null
npx tauri build --bundles app "$@"
