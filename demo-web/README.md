# demo-web — Gizmo Engine in the browser

The browser (WebGPU/WASM) counterpart of `demo/src/bin/3d_scene.rs`: the
same high-level `SimpleAppExt` API and the same engine core, compiled to
`wasm32-unknown-unknown`. The scene drops a stack of physics cubes onto a
ground disk so the live simulation loop is visible.

## Games in the browser

`?oyun=pinbol` opens the pinball game instead of the demo scene —
**https://bdrtr.github.io/Gizmo/?oyun=pinbol**. It is the same game the desktop
`pinbol` binary runs (`games/src/pinbol.rs`, one game, two hosts), with touch
flippers: on a phone the left and right halves of the screen are the two
flippers, and a tap also launches the ball and restarts a finished game.

`?oyun=nisanci` opens the twin-stick arena shooter —
**https://bdrtr.github.io/Gizmo/?oyun=nisanci** (`games/src/nisanci.rs`, the
desktop `nisanci` binary's game). On a phone the first touch puts a stick in each
bottom corner: the left one walks, the right one aims and fires while held.

`?oyun=yilan` opens the snake — **https://bdrtr.github.io/Gizmo/?oyun=yilan**. The whole game
is a Rhai script (`games/assets/scripts/yilan.rhai`): its rules, board, sun, camera and HUD; the
desktop `yilan` binary runs the same one. On a phone a swipe turns the snake and a tap restarts
it, and the camera steps back until the board fits a portrait screen. **Y**, or a tap while it runs,
lets an AI play; a turn takes the snake back.

The browser has no system fonts to borrow, so this crate turns on the engine's
`bundled-font` feature: Noto Sans Regular (SIL Open Font License 1.1, see
`crates/gizmo-renderer/assets/fonts/OFL.txt`) is built in, and text — Turkish
letters included — draws as on the desktop.

## Live demo

**https://bdrtr.github.io/Gizmo/** — no toolchain needed, just a WebGPU browser.

Published by `.github/workflows/pages.yml` on every push to `main` (and on
`workflow_dispatch`): it runs exactly the build below, then uploads
`index.html` + `pkg/` as a Pages artifact. The workflow pins `wasm-bindgen-cli`
to the version read out of the committed `Cargo.lock`, for the version-lock
reason described under Requirements.

> The link only serves once Pages is enabled for the repository
> (Settings → Pages → Source: **GitHub Actions**); until then the workflow
> builds fine and the deploy step fails at the API call.

## Requirements

- The `wasm32-unknown-unknown` Rust target (`rustup target add wasm32-unknown-unknown`)
- `wasm-bindgen-cli` **at exactly the version this workspace resolves `wasm-bindgen`
  to** — the bindgen format is version-locked, so a mismatch fails with a clear
  "schema version" error. Find the resolved version and install the matching CLI:

  ```sh
  # exact version from the committed lockfile
  cargo metadata --format-version 1 \
    | grep -o '"wasm-bindgen@[0-9.]*"' | head -1
  # e.g. wasm-bindgen@0.2.126 → install the matching CLI:
  cargo install wasm-bindgen-cli --version 0.2.126
  ```
- A WebGPU-capable browser (Chrome/Edge stable, Firefox behind a flag)

## Build & run

From the repository root:

```sh
cargo build -p demo-web --target wasm32-unknown-unknown --release
wasm-bindgen --target web --no-typescript \
    --out-dir demo-web/pkg \
    target/wasm32-unknown-unknown/release/demo_web.wasm
python3 -m http.server -d demo-web 8080
# → http://localhost:8080
```

Controls: hold right mouse button + move to look, `WASD` to move, `Shift` for
speed. Left-click starts the browser `AudioContext` and plays a beep (autoplay
policy requires a user gesture, so audio can only begin after the first click).

## What the web build does differently

Browser WebGPU exposes `maxBindGroups = 4`, so the web pipeline uses the
4-group scheme (`global`, `texture`, `skeleton`, `instance`) — deferred shading
and the screen-space effects (AO, GI, reflections, TAA) are disabled on wasm and
the forward shaders are rewritten at load (`gizmo_renderer::pipeline`'s
`load_shader_web`). The browser runs a reduced post pass,
`post_process_wasm.wgsl`: the desktop's grade, lens and shutter, the bloom, lens
flare, auto exposure and local exposure where a game asks for them
(`Renderer::forward_only_bloom`, `Renderer::set_auto_exposure`,
`Renderer::set_local_exposure`), and no blur of what moves. Networking (UDP) is native-only for
now, so this crate does not enable it. Scripting runs in the browser as on the
desktop (Rhai is pure Rust): `?oyun=yilan` above is a script, embedded in the
wasm — there is no file to read it from, so nothing hot-reloads. **Audio is not in that group** — `demo-web` enables the `audio`
feature and the left-click beep above goes through the engine's own
`AudioManager`; what the browser adds is the autoplay policy, which is why it
takes a user gesture to start. See `docs/ENGINE.md` for the full status.

`test.html` is a headless verification harness (boots the engine, counts 90
frames, samples canvas pixels, reports to the serving process); `index.html`
is the page meant for humans.
