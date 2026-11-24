# Web build

Slimy can be compiled to WebAssembly with Emscripten. `scripts/build-web.sh`
builds the Rust `wasm32-unknown-emscripten` binary and copies the generated
`slimy.js`, `slimy.wasm` and a small HTML shell into `target/web`.

## Requirements

- Rust target:

  ```sh
  rustup target add wasm32-unknown-emscripten
  ```

- Emscripten with `emcc` and `em-config` in `PATH`. The build script uses
  `em-config EMSCRIPTEN_ROOT` to point bindgen at Emscripten's headers.

## Build

```sh
./scripts/build-web.sh
```

The deployable bundle is written to `target/web`. Browsers will not load the
`.wasm` file from a `file://` URL, so serve the directory over HTTP, e.g.:

```sh
python3 -m http.server 8000 -d target/web
```

Then open <http://localhost:8000/>. Click the canvas once if the browser does
not give it keyboard focus automatically.

## Controls

- **Arrow keys** or **WASD**: move / slide.
- **R**: reroll the seed and start a new run.
- After dying, **press any key** to retry.

## Implementation notes

- The web binary is the same thin wrapper as the desktop one: it calls
  `slimy::run()`. The game logic and renderer interface remain raylib-independent;
  only the renderer backend and the composition root use raylib.
- raylib's HTML5 backend uses Emscripten's GLFW port and `ASYNCIFY`. The build
  script passes the `EMCC_CFLAGS` required by `raylib-sys`, plus the Emscripten
  include paths bindgen needs on this system.
- The HTML shell provides the `#canvas` element that raylib expects, disables
  browser scrolling/shortcut interference for the game keys, and uses
  `image-rendering: pixelated` so the integer-scaled pixel art stays crisp. Its
  favicon is `assets/icon.png`, copied into the bundle by the build script.
  The same jelly icon is generated for desktop and Android by
  `scripts/generate-icons.py`.
- The canvas fills the available viewport. The game keeps the same 368×448 base
  layout, choosing a larger integer upscale on bigger screens while still
  capping the visible world at roughly 15 cells per axis.
