#!/usr/bin/env bash
# Builds a browser-ready WebAssembly bundle of Slimy.
#
# Output: target/web/index.html, slimy.js, slimy.wasm
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

TARGET="wasm32-unknown-emscripten"
if ! rustup target list --installed | grep -qx "$TARGET"; then
    echo "Missing Rust target $TARGET. Install it with:" >&2
    echo "  rustup target add $TARGET" >&2
    exit 1
fi

if ! command -v emcc >/dev/null; then
    echo "Emscripten's emcc was not found in PATH." >&2
    exit 1
fi
EM_ROOT="$(em-config EMSCRIPTEN_ROOT)"

# raylib-sys requires EMCC_CFLAGS for web builds. ASYNCIFY is needed by raylib's
# HTML5 backend; ALLOW_MEMORY_GROWTH keeps the offscreen canvases flexible.
export EMCC_CFLAGS="-O3 -sUSE_GLFW=3 -sASSERTIONS=1 -sWASM=1 -sASYNCIFY -sGL_ENABLE_GET_PROC_ADDRESS=1 -sALLOW_MEMORY_GROWTH=1"

# Rust's Emscripten target enables Wasm exception handling while raylib's web
# backend needs ASYNCIFY; emcc warns about that combination even though this
# program never throws across an async boundary. The deprecation notice is for
# Emscripten's implicit WASM_BIGINT setting. Both are toolchain chatter.
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wno-emcc -C link-arg=-Wno-deprecated"

# raylib-sys generates bindings with clang --target=wasm32-emscripten. This
# system's clang needs the Emscripten sysroot and musl include paths spelled out.
export BINDGEN_EXTRA_CLANG_ARGS="--sysroot=$EM_ROOT/system \
-I$EM_ROOT/system/include \
-I$EM_ROOT/system/include/compat \
-I$EM_ROOT/system/lib/libc/musl/include \
-I$EM_ROOT/system/lib/libc/musl/arch/emscripten \
-I$EM_ROOT/system/lib/libc/musl/arch/generic"

echo "==> Building $TARGET"
cargo build --release --target "$TARGET" --bin slimy

OUT="$ROOT/target/web"
mkdir -p "$OUT"
cp "$ROOT/web/index.html" "$OUT/index.html"
cp "$ROOT/assets/icon.png" "$OUT/icon.png"
cp "$ROOT/target/$TARGET/release/slimy.js" "$OUT/slimy.js"
cp "$ROOT/target/$TARGET/release/slimy.wasm" "$OUT/slimy.wasm"

echo "==> Web bundle: $OUT"
echo "Serve it over HTTP, for example:"
echo "  python3 -m http.server 8000 -d $OUT"
