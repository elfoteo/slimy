#!/usr/bin/env bash
# Builds an installable, debug-signed Android APK without Gradle.
#
# Usage:
#   ./scripts/build-android.sh                 # all ABIs
#   ./scripts/build-android.sh arm64-v8a       # one ABI
#
# Output: target/android/slimy.apk
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
if [[ -z "$SDK" ]]; then
    echo "Set ANDROID_HOME (or ANDROID_SDK_ROOT) to your Android SDK." >&2
    exit 1
fi

if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
    ANDROID_NDK_HOME="$(find "$SDK/ndk" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -1)"
fi
if [[ ! -d "$ANDROID_NDK_HOME" ]]; then
    echo "Android NDK not found at $ANDROID_NDK_HOME" >&2
    exit 1
fi
export ANDROID_NDK_HOME

if [[ -z "${ANDROID_BUILD_TOOLS:-}" ]]; then
    ANDROID_BUILD_TOOLS="$(find "$SDK/build-tools" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -1)"
fi
PLATFORM="${ANDROID_PLATFORM:-android-34}"
API="${ANDROID_API:-24}"

AAPT2="$ANDROID_BUILD_TOOLS/aapt2"
APKSIGNER="$ANDROID_BUILD_TOOLS/apksigner"
ZIPALIGN="$ANDROID_BUILD_TOOLS/zipalign"
ANDROID_JAR="$SDK/platforms/$PLATFORM/android.jar"
for tool in "$AAPT2" "$APKSIGNER" "$ZIPALIGN" "$ANDROID_JAR"; do
    if [[ ! -e "$tool" ]]; then
        echo "Missing Android build tool: $tool" >&2
        exit 1
    fi
done

LLVM="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
OUT="$ROOT/target/android"
STUB="$OUT/stub"
JNI="$OUT/jniLibs"
WORK="$OUT/work"
mkdir -p "$STUB" "$JNI" "$WORK"

# raylib-sys 6.0 hardcodes `-lX11` even when cross-compiling to Android
# (it checks the build script's host OS instead of TARGET). Nothing on Android
# references X11, so an empty stub shared library satisfies --as-needed.
echo 'void slimy_x11_stub(void) {}' > "$STUB/x11.c"

rust_target() {
    case "$1" in
        arm64-v8a) echo aarch64-linux-android ;;
        armeabi-v7a) echo armv7-linux-androideabi ;;
        x86_64) echo x86_64-linux-android ;;
        *) echo "Unsupported ABI: $1" >&2; return 1 ;;
    esac
}

ABIS=("$@")
if (( ${#ABIS[@]} == 0 )); then
    ABIS=(arm64-v8a armeabi-v7a x86_64)
fi

for abi in "${ABIS[@]}"; do
    target="$(rust_target "$abi")"
    case "$abi" in
        arm64-v8a) clang_prefix=aarch64-linux-android ;;
        armeabi-v7a) clang_prefix=armv7a-linux-androideabi ;;
        x86_64) clang_prefix=x86_64-linux-android ;;
    esac
    mkdir -p "$STUB/$abi"
    "$LLVM/${clang_prefix}${API}-clang" --target="${clang_prefix}${API}" \
        -shared -fPIC "$STUB/x11.c" -o "$STUB/$abi/libX11.so"

    export RUSTFLAGS="-C link-arg=-Wl,-u,ANativeActivity_onCreate \
-C link-arg=-Wl,--version-script=$ROOT/android/export.map \
-C link-arg=-L$STUB/$abi"
    echo "==> Building $abi ($target)"
    cargo ndk -t "$abi" -P "$API" -o "$JNI" build --release -p slimy-android --lib
    mkdir -p "$JNI/lib/$abi"
    cp "$JNI/$abi/libslimy.so" "$JNI/lib/$abi/libslimy.so"
done

UNSIGNED="$WORK/slimy-unsigned.apk"
ALIGNED="$WORK/slimy-aligned.apk"
APK="$OUT/slimy.apk"
RES="$WORK/res.flata"
rm -f "$UNSIGNED" "$ALIGNED" "$APK"

echo "==> Compiling launcher icon resources"
"$AAPT2" compile --dir "$ROOT/android/res" -o "$RES"

echo "==> Packaging APK"
"$AAPT2" link -o "$UNSIGNED" -I "$ANDROID_JAR" \
    --manifest "$ROOT/android/AndroidManifest.xml" \
    -R "$RES" \
    --min-sdk-version "$API" --target-sdk-version "${PLATFORM#android-}" \
    --version-code 1 --version-name 0.1

(cd "$JNI" && zip -q -r "$UNSIGNED" lib)

"$ZIPALIGN" -f -p 4 "$UNSIGNED" "$ALIGNED"

KEYSTORE="$OUT/debug.keystore"
if [[ ! -f "$KEYSTORE" ]]; then
    keytool -genkeypair -keystore "$KEYSTORE" -storepass android -keypass android \
        -alias androiddebugkey -dname "CN=Android Debug,O=Android,C=US" \
        -keyalg RSA -validity 10000 >/dev/null 2>&1
fi
"$APKSIGNER" sign --ks "$KEYSTORE" --ks-pass pass:android --key-pass pass:android \
    --v1-signing-enabled true --v2-signing-enabled true \
    --out "$APK" "$ALIGNED"

echo "==> APK: $APK"
"$APKSIGNER" verify --print-certs "$APK" | head -4
