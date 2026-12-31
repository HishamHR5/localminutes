#!/bin/sh
# Builds llama-server (llama.cpp, MIT license) for the app: the summary engine.
# The version and the SHA-256 of the source are fixed. The build has no TLS
# and no web page, so the program cannot download anything.
# The result is cached in target/llama.cpp/<version>/. Usage: scripts/build-llama.sh
set -eu
cd "$(dirname "$0")/.."
VERSION=v1.2.0
SHA256=37b7738ab4410424bc0534720c39b9cfd0157f2ee99f971b2428f512c386f895
OPTIONS=2 # Add 1 after a change of the cmake options below.
OUT="$PWD/target/llama.cpp/$VERSION-$OPTIONS"
BIN="$OUT/llama-server"
if [ -x "$BIN" ]; then
  echo "$BIN"
  exit 0
fi
command -v cmake >/dev/null || { echo "cmake is necessary: brew install cmake" >&2; exit 1; }
WORK="$OUT.work"
rm -rf "$WORK"
mkdir -p "$WORK/src" "$OUT"
curl -fsSL --proto '=https' --proto-redir '=https' -o "$WORK/src.tar.gz" \
  "https://github.com/ggml-org/llama.cpp/archive/refs/tags/$VERSION.tar.gz"
echo "$SHA256  $WORK/src.tar.gz" | shasum -a 256 -c - >&2
tar -xzf "$WORK/src.tar.gz" -C "$WORK/src" --strip-components=1
cmake -S "$WORK/src" -B "$WORK/build" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_OSX_ARCHITECTURES=arm64 \
  -DCMAKE_OSX_DEPLOYMENT_TARGET=14.2 \
  -DBUILD_SHARED_LIBS=OFF \
  -DGGML_NATIVE=OFF -DGGML_METAL=ON -DGGML_METAL_EMBED_LIBRARY=ON -DGGML_OPENMP=OFF \
  -DLLAMA_OPENSSL=OFF -DLLAMA_BUILD_UI=OFF -DLLAMA_USE_PREBUILT_UI=OFF -DLLAMA_CONNECT=OFF \
  -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_APP=OFF \
  -DLLAMA_BUILD_COMMIT="$VERSION" -DLLAMA_BUILD_NUMBER=0 \
  -DLLAMA_BUILD_TOOLS=ON -DLLAMA_BUILD_SERVER=ON >&2
cmake --build "$WORK/build" --target llama-server -j "$(sysctl -n hw.perflevel0.physicalcpu)" >&2
strip -x "$WORK/build/bin/llama-server"
cp "$WORK/src/LICENSE" "$OUT/LICENSE"
mv "$WORK/build/bin/llama-server" "$BIN"
rm -rf "$WORK"
echo "$BIN"
