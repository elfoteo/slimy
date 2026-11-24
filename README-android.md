# Android build

The game is built as a Rust `cdylib` loaded by Android's `NativeActivity`.
No Gradle project is needed; `scripts/build-android.sh` produces a debug-signed
APK directly with the Android SDK command-line tools.

## Requirements

- Android SDK with:
  - NDK 25 or newer (`ANDROID_NDK_HOME` is used if set; otherwise the newest
    installed NDK is selected)
  - platform `android-34` (override with `ANDROID_PLATFORM`)
  - build-tools 34 or newer (override with `ANDROID_BUILD_TOOLS`)
- Rust Android targets:

  ```sh
  rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
  ```

- `cargo-ndk`:

  ```sh
  cargo install cargo-ndk
  ```

## Build

```sh
export ANDROID_HOME=/path/to/android-sdk   # or ANDROID_SDK_ROOT
./scripts/build-android.sh                 # all ABIs
```

Or build a single ABI, e.g. `./scripts/build-android.sh arm64-v8a`.

The APK is written to `target/android/slimy.apk`. Install it with:

```sh
adb install -r target/android/slimy.apk
```

The signing key is generated on first build at `target/android/debug.keystore`
(password `android`), so rebuilds stay installable over each other.

## Controls

- **Swipe** in any of the four directions to move / slide. A direction entered
  before the current slide finishes is buffered and played next.
- **Tap the bottom-right corner** to reroll the seed (the `R` key on desktop).
- After dying, **tap anywhere** to retry. On desktop, **press any key** to retry.

## Implementation notes

- `android-lib/` is a thin `cdylib` named `slimy` that exports the C `main`
  raylib's Android backend calls from its `android_main` thread. The shared game
  library stays an `rlib`, also used by the desktop and web binaries.
- On Android the raylib window is created at `0×0`, which makes its native
  backend use the full display resolution instead of letterboxing a small
  framebuffer. The world still renders to a low-res canvas that is blitted with
  nearest-neighbour filtering, so the pixel art stays crisp at full-screen size.
- Rotation is handled by letting the activity restart on orientation changes
  (the manifest has no `screenOrientation`/`screenSize` `configChanges`), which
  is how raylib's Android backend re-reads the display size. The game state is
  snapshotted in a process-wide static, so the level, score, seed and hazard
  state continue from where they were instead of restarting.
- The upscale is chosen so the visible canvas never exceeds 15 cells on either
  axis. The 368×448 minimum still renders at 2× as on the embedded target;
  larger screens scale up instead of revealing more of the map.
- The HUD (panel, coin and text) uses the same integer upscale as the world, so
  it keeps its proportions on phones and large desktop windows instead of
  staying at the tiny 2× size.
- Death freezes the world immediately, then fades the playfield to plain black
  over half a second and shows a hue-tinted retry prompt. The HUD stays above
  the wash, and the overlay state survives rotation.
- The launcher icon is the idle jelly from `src/player.rs`. Density-specific
  PNGs live under `android/res/mipmap-*`; API 26+ uses an adaptive icon whose
  layers are compiled from the same source. All of them, plus the desktop and
  web icons, come from `python3 scripts/generate-icons.py`. The build script
  compiles `android/res` with `aapt2` and links it into the APK.
- `android/export.map` is passed as a linker version script because Rust's
  default `cdylib` version script would otherwise hide
  `ANativeActivity_onCreate`, which `NativeActivity` looks up with `dlsym`.
- raylib-sys 6.0 adds `-lX11` even for Android builds. The build script creates
  an empty `libX11.so` stub for each ABI; nothing references it, so it is not
  recorded as a runtime dependency.
- The manifest uses `android.app.NativeActivity` directly with
  `android.app.lib_name = slimy`, so no Java/Kotlin code is required.
