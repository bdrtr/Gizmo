# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Gizmo Engine — a pure-Rust, ECS-driven 3D game engine and physics simulator with **zero external physics dependencies**. Cargo workspace of ~20 crates at uniform version `0.14.0`, published to crates.io (the facade crate `crates/gizmo` is published as **`gizmo-engine`**). Aimed at large-scale, deterministic physics simulation + a WGPU renderer that also runs in the browser via WASM/WebGPU.

## Build, test, run

```bash
# Build / test the whole workspace (default features)
cargo build --workspace
cargo test --workspace --no-fail-fast   # ALWAYS --no-fail-fast — see below

# **`--no-fail-fast` is not optional here.** Cargo stops launching further test binaries after the
# first one fails, so ONE red hides everything behind it. Measured 2026-08-19, while this tree had
# a standing red (`gizmo-studio`'s icon test, which reads `media/logo.png` and fails whenever that
# file is not square): a plain `cargo test --workspace` ran **130** test binaries and
# `--no-fail-fast` ran **159** — the known red was hiding 29 of them, including every
# `gizmo-studio` integration test (`render_parity`, `studio_render_pixels`, …). That red is closed
# (2026-08-20, the logo is square again) and the rule outlives it: a gate that stops at a failure
# you have decided to ignore is a gate that covers less every time you ignore it. The whole suite
# is 159/159 green — if you see 130, you are looking at a failure, not at a shorter suite.

# The same suite, faster: builds what `cargo test` builds, then runs the test binaries 4 at a time
# instead of one after another (cargo runs them sequentially). Measured 2026-11-01: the run phase
# 307 s → ~155 s, same 2676 passed / 99 ignored. Every binary runs (no fail-fast), exit code is
# non-zero on any failure, the slowest binaries are listed, and the longest start first (timings
# kept in `target/test-parallel-times.json`). GPU test binaries still run ONE AT A TIME: each takes
# a machine-wide flock on its first GPU test (`hold_machine_gpu_lock`, in every `gpu_lock`) — the
# driver does not survive several live devices, see `gizmo-renderer/src/test_gpu.rs`. That GPU
# chain (`gizmo` lib + `studio_render_pixels` + `gizmo-renderer` lib) is now the floor.
# Do not add a test that asserts on WALL-CLOCK time: in the pool it measures its neighbours.
# The one that did (`test_performance_10k_particles`: 6 s alone, 30–54 s next to three other
# binaries, against a 30 s ceiling) ran a CPU SPH that existed only in its own test module, and
# was deleted with it on 2026-11-21. That retired the script's run-alone list.
# CI still runs plain `cargo test`; this is the local gate.
scripts/test-parallel.py                         # = cargo test --workspace --no-fail-fast
scripts/test-parallel.py -p gizmo-net --features client-server,rollback
scripts/test-parallel.py -- --ignored            # args after `--` go to every test binary

# Run a single test by name substring
cargo test --workspace soak_resting_stacks_stay_bounded
cargo test -p gizmo-physics-rigid <test_name>

# Feature-gated tests that CI runs separately (not covered by --workspace defaults):
cargo test -p gizmo-net --features client-server,rollback
cargo test -p gizmo-core -p gizmo-transform -p gizmo-physics-core -p gizmo-physics-rigid -p gizmo-scene --features reflect
cargo test -p gizmo-core --features tracing-layer   # the tracing_subscriber bridge, off by default
cargo test -p gizmo-physics-rigid --features experimental-multibody
cargo test -p gizmo-physics-soft --features gpu_physics   # steps it beside the CPU on the GPU
# Structural chaos: seeded spawn/despawn/rope churn in a closed box — finite, contained,
# deterministic. One storm runs in the suite; the three long ones are ignored (~30 s in release).
cargo test --release -p gizmo-physics-rigid --test chaos -- --ignored

# Demos live in demo/src/bin/ — `ls demo/src/bin/*.rs | wc -l` if you need the count; this line
# said 39 while there were 122, which is the same rot §3 warns about for the `#[non_exhaustive]`
# tally: count it, do not quote it. ALWAYS use --release for physics demos —
# a debug build hits a severe broad/narrow-phase CPU bottleneck.
cargo run --release -p demo                      # default: 3d_scene (PBR + physics)
cargo run --release -p demo --bin car_demo
cargo run --release -p demo --bin advanced_physics

# Determinism / stability gate — 200-box tower collapse, 3 runs, hashes must match
cargo run --release -p demo --bin headless_stress_test

# Every demo with a headless `--test` mode plays itself — autopilot, fixed step, no window — and
# exits non-zero on what it checks (a tower fell, a ball left the table) or when the engine logged
# an error during the run: `--test` goes through `gizmo::simple::run_self_test`, which the script
# requires (until 2026-11-10 nothing listened headless, and `golf` passed while the engine logged
# an error every physics step). Builds them in release
# and runs them 4 at a time with DISPLAY/WAYLAND_DISPLAY unset, so a binary that ignores the flag
# fails instead of opening a window. CI runs it in the determinism job. All 36 games, 86 s
# (2026-11-05). A game's `--test` runs on `gizmo::simple::HeadlessFrames` — its own setup and update,
# no window; see that type for what a headless frame does.
# A game joins by having the mode: the script picks up any bin whose source names "--test".
scripts/game-tests.py
scripts/game-tests.py pinbol robot   # just these

# Look at what the engine actually drew — any windowed binary, no display grab needed.
# (External screen capture does NOT work here: Xwayland runs rootless, so the X root window is
# empty and every `import`/ffmpeg grab comes back black. This reads the frame back from the GPU.)
GIZMO_SCREENSHOT=/tmp/frame.png GIZMO_SCREENSHOT_FRAME=180 GIZMO_SCREENSHOT_EXIT=1 \
  env -u WAYLAND_DISPLAY DISPLAY=:1 ./target/release/gizmo-studio
# FRAME defaults to 90 (early frames are unrepresentative: assets stream in, layout settles).
#
# GOOD FOR: is the frame black, does the camera point where you think, is the geometry/ground/
# debug overlay there, did a shader change do what you meant.
#
# NOT A BEFORE/AFTER DIFF on a physics demo, and the numbers are worth knowing before you try:
# a windowed demo steps physics with the REAL frame delta, so "frame 180" is a different amount
# of SIMULATED time on every run. Measured 2026-08-18, the same binary rendering the same frame
# number three times: 6.17 %, 6.49 % and 4.77 % of bytes differed between runs. A code change
# measured this way showed 7.39 % — indistinguishable from doing nothing at all.
# For a deterministic comparison use a fixed-timestep driver and compare a hash, which is what
# `headless_stress_test` is.
#
# FLICKER is measurable, though — on consecutive frames of ONE run: `GIZMO_SCREENSHOT_COUNT=8` writes
# frames FRAME..FRAME+7 as `frame_0.png`…`frame_7.png` (the TAA jitter cycle is 8). Frames from
# separate runs differ in window size and timing and cannot be compared; that mistake cost an hour
# on 2026-11-14 (`satranc`'s shimmer: 3508 pixels varying over a cycle before the TAA fixes, 62 after).

# Benchmarks (criterion). CI runs each one once with `--test` as a smoke gate — it catches a
# panicking or non-compiling bench, not a regression (see docs/ENGINE.md on why there is no
# timing gate). Four crates have them, and the claim "only gizmo-math and gizmo-core" was stale
# for at least two of them until 2026-08-18:
#   gizmo-core 6 · gizmo-math 5 · gizmo-physics-rigid 2 · gizmo-renderer 2
cargo bench --workspace --benches -- --test    # smoke: runs each bench once, catches runtime panics
cargo bench -p gizmo-core                       # real timing run
```

### Lint (must pass — this is the exact CI gate)

```bash
cargo clippy --workspace --all-features --all-targets -- -D warnings \
  -A clippy::too_many_arguments -A clippy::type_complexity
```

```bash
# Rustdoc is a gate too (since 2026-11-02, when 135 warnings had piled up unseen): broken
# intra-doc links and unbackticked `Vec<f32>` ("unclosed HTML tag") fail CI.
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --exclude demo --exclude demo-web
```

`-D warnings` is a real gate. The two `-A` exemptions are grandfathered architectural lints (a **ratchet**: new lint kinds break CI; the exempt list only shrinks). `rustfmt` is a gate too (since 2026-12-10): run `cargo fmt --all` before committing. The style is `rustfmt.toml`'s — the defaults, 100 columns, `style_edition` pinned — and a hand-laid table keeps its layout under `#[rustfmt::skip]`. The whole tree was formatted in one commit, listed in `.git-blame-ignore-revs`; `git config blame.ignoreRevsFile .git-blame-ignore-revs` once per clone makes `git blame` skip it.

```bash
# Feature-pair gate (CI job "Feature powerset"). RUN THIS after touching any `#[cfg(feature)]`,
# any module declaration, or any `pub use` — it is the ONLY gate that catches a `#[cfg]` that got
# detached from its item, and an insertion anchored on a `pub mod` line steals the attributes above
# it. That mistake reached CI twice on 2026-08-17 (see docs/ENGINE.md §8).
#
# It runs CLIPPY, not `check` (since 2026-08-18): the `--all-features` lint job cannot see an arm
# that a smaller feature set removes, so 66 of the facade's 150 combinations were warning with
# nothing looking. Add `--keep-going` when fixing: without it the run stops at the first failing
# combination and tells you nothing about the size of what you are fixing.
# Slow (~1 min per crate warm, longer cold) — run it in the background, not in a foreground shell.
cargo hack clippy -p gizmo-app --feature-powerset --depth 2 --no-dev-deps \
  -- -D warnings -A clippy::too_many_arguments -A clippy::type_complexity
cargo hack clippy -p gizmo-engine --feature-powerset --depth 2 --no-dev-deps \
  -- -D warnings -A clippy::too_many_arguments -A clippy::type_complexity
```

> Gotchas when reproducing CI locally: the entry crate is **`gizmo-engine`**, not `-p gizmo`. Piping cargo through `| tail` masks the exit code — check exit status separately.
>
> **`cargo hack --no-dev-deps` rewrites the manifests in place while it runs**, and restores them
> when it finishes. So a second cargo command started in parallel — in another terminal, another
> agent, a background job — compiles against a tree whose `[dev-dependencies]` have been deleted,
> and fails with an error that describes nothing real (`cannot find crate serde_json`, in a crate
> whose manifest plainly has it). Run the powerset gate alone, and if a build fails with a
> missing dev-dependency, check whether a powerset run is in flight before believing it.

### The forward-only render path (every browser's and phone's frame), on the desktop GPU

```bash
# `--cfg gizmo_forward_only` turns the browser's and the phone's path on for a Linux build; its own
# target dir, or the desktop's artifacts thrash. Run BOTH halves after a renderer change: the plain
# tests (CI's `forward-only` job runs them too, GPU tests skipping) and the ignored GPU golden ones.
# Until 2026-11-23 only the second was run, and five plain tests had been red there unseen.
env RUSTFLAGS="--cfg gizmo_forward_only" CARGO_TARGET_DIR=target/forward-only \
  cargo test -p gizmo-renderer -p gizmo-engine --lib
env RUSTFLAGS="--cfg gizmo_forward_only" CARGO_TARGET_DIR=target/forward-only \
  cargo test -p gizmo-engine --lib -- --ignored golden_render_tests frame_split_tests
env RUSTFLAGS="--cfg gizmo_forward_only" CARGO_TARGET_DIR=target/forward-only \
  cargo clippy -p gizmo-renderer -p gizmo-engine --all-targets -- -D warnings \
  -A clippy::too_many_arguments -A clippy::type_complexity
```

### WASM (browser) build

```bash
cargo build -p demo-web --target wasm32-unknown-unknown --release
# then wasm-bindgen (CLI version must EXACTLY match the resolved wasm-bindgen crate — it is
# version-locked) + `python3 -m http.server -d demo-web 8080`. See demo-web/README.md.

# The wasm target is LINTED too (CI gate, added 2026-08-15). It is a separate gate because which
# code exists is per-target: every `#[cfg(not(target_arch = "x86_64"))]` arm and every wasm-only
# branch is invisible to the native clippy job, and two real violations were living there.
cargo clippy --target wasm32-unknown-unknown -p demo-web \
  -- -D warnings -A clippy::too_many_arguments -A clippy::type_complexity

# `gizmo-editor` is linted for wasm too (added 2026-08-16) even though the browser build does not
# ship an editor: the crate declares wasm intent (target-gated `rfd`, `web-time`, cfg'd items),
# nothing ever compiled that arm, and it had stopped building for wasm entirely.
cargo clippy --target wasm32-unknown-unknown -p gizmo-editor \
  -- -D warnings -A clippy::too_many_arguments -A clippy::type_complexity

# Scripting builds for the browser since it is Rhai (2026-12-10): the crate, and the facade with it.
cargo clippy --target wasm32-unknown-unknown -p gizmo-scripting \
  -- -D warnings -A clippy::too_many_arguments -A clippy::type_complexity
cargo clippy --target wasm32-unknown-unknown -p gizmo-engine \
  --no-default-features --features render,physics,scene,scripting \
  -- -D warnings -A clippy::too_many_arguments -A clippy::type_complexity
```

> **The wasm gate is per-crate, and checking a subset is not checking it.** CI builds
> `-p gizmo-renderer` and `-p gizmo-app` on their own, not only through `-p demo-web`. Feature
> unification makes that a real difference: `demo-web`'s graph can enable a feature (getrandom's
> `wasm_js`, say) that the same crate built alone does not get, so a local check on `demo-web`
> passes while CI's standalone build fails with `compile_error!`. That happened on 2026-08-16.
> To reproduce the gate, run the crate list from `.github/workflows/ci.yml`'s `wasm` job, not a
> convenient subset of it.

### Testing the editor UI without a window or a GPU

`egui::Context::run_ui` drives a **real** editor frame headlessly — no window, no wgpu, no display,
and fast enough for ordinary unit tests. How to write one, what `output.shapes` can be asked, and
the two traps in building the state: the **`headless-editor-tests` skill**.

### Shader hot-reload (works, and is not discoverable)

Every renderer shader tries a **disk override** in `demo/assets/shaders/` before falling back to
its `include_str!` copy, and the studio rebuilds pipelines on any `.wgsl` change while it runs.
The mechanism and the workflow: the **`shader-hot-reload` skill**.

`demo/assets/shaders/` is deliberately **not** in the repository. Committing copies there would
mean two versions of every shader free to drift, with the disk one silently winning.

## Environment / machine constraints

`.cargo/config.toml` caps `jobs = 4` and sets `codegen-units=4, lto=off` — this dev machine has limited RAM (~13 GB); each rustc uses 1–2 GB, so unbounded parallelism OOMs. `[profile.dev]` uses `debug = "line-tables-only"` + `split-debuginfo = "unpacked"` (demo binaries statically link all of wgpu/egui; full DWARF blew `target/` past 600 GB). These affect debug info / build only — **runtime perf is unchanged**. Don't "fix" these settings.

## Architecture

Clean bottom-up layering, **no circular dependencies**:

```
gizmo-math ─┬─ gizmo-core ─┬─ gizmo-transform            (Transform, GlobalTransform; math, core optional)
            │              ├─ gizmo-physics-{core,rigid,dynamics,soft}  (core over gizmo-transform)
            │              ├─ gizmo-audio, gizmo-animation (animation over gizmo-transform, not physics)
            │              ├─ gizmo-{scene,net,ai}       (over physics-{core,rigid})
            │              ├─ gizmo-rts                  (strategy-game rules; math + core only)
            │              ├─ gizmo-terrain              (the ground: heights, levelled sites, paint; math + physics-core, no GPU)
            │              ├─ gizmo-renderer             (over gizmo-animation, gizmo-terrain)
            │              ├─ gizmo-scripting            (over ai + animation + physics-rigid)
            │              └─ gizmo-editor               (over renderer + scripting + ai)
            └── gizmo-app (over renderer/editor/scene/scripting/audio/net/physics)
                  ├─ gizmo-ui, gizmo-analysis
                  └─ gizmo (facade, published as `gizmo-engine`) ─ demo / cradle / studio
gizmo-window: standalone, no in-workspace dependencies.
```
<!-- Measured from the manifests, not drawn from memory: `gizmo-ui` sits ABOVE `gizmo-app`
     (it depends on it), `gizmo-window` depends on nothing of ours, and `gizmo-animation` is a
     dependency of both the renderer and scripting rather than a leaf beside them. The invariants
     this shape has to keep are tested in `crates/gizmo/tests/crate_staging.rs`. -->

- **`gizmo-math`** — vector/quat math (re-exports `glam`; also has an experimental Q16.16 `Fp32` the sim does *not* use).
- **`gizmo-core`** — archetype-based ECS: `World`, `Query`/`query_mut`, `With`/`Without`/`Changed`/`Added` filters, `Commands` (deferred structural changes), `Res`/`ResMut`, Table + SparseSet storage, scheduling, events, hierarchy, input. Component access is borrow-checked — aliasing `&mut` views can't be built in safe code.
- **`gizmo-physics-{core,rigid,dynamics,soft}`** — render-agnostic, embeddable physics. BVH/SAP broadphase (Rayon), GJK/EPA narrowphase, TGS-Soft sequential-impulse solver, soft-body FEM/cloth/rope, fracture, joints, vehicle/character dynamics, CCD.
- **`gizmo-renderer`** — WGPU deferred PBR: CSM shadows, SSAO/SSGI, bloom, volumetric, TAA. Reduced forward-only pipeline on WASM and Android (`gizmo_forward_only`: 4 bind groups, one sun cascade, no G-buffer — so no AO/GI/TAA, and decals are projected in the lit shader; STATUS has the list).
- **`gizmo-app`** — plugin-driven app loop + phase executor. Windowed loop uses winit 0.30 `ApplicationHandler` (`crates/gizmo-app/src/windowed/`).
- **`gizmo`** (facade, crate `gizmo-engine`) — `gizmo::prelude::*`, the high-level `SimpleApp`/`App<S>` API. Feature flags gate every subsystem (`render`, `audio`, `physics`, `physics-soft`, `editor`, `scene`, `scripting`, `network`, `egui`, `analysis`, …); `headless` = physics + net, no window/render. Networking is **native-only** (not on WASM); scripting is Rhai, pure Rust, and builds for WASM and Android too. **Audio is not** — this line said it was until 2026-08-20: `gizmo-audio` carries a `cfg(target_arch = "wasm32")` dependency block and wasm-specific `Send`/`Sync` impls, `demo-web` enables the `audio` feature, and its left-click beep plays through the engine's own `AudioManager` (CI's `wasm` job names audio in the web feature subset it builds).

## Determinism contract (important)

The simulation state (Transform/Velocity/solver) runs entirely on **glam/f32**. Guarantee is **same-platform** replay + rollback bit-equality, verified via `state_hash` and cross-process tests. Cross-platform bit-exact determinism is explicitly **out of scope**. When you change physics: any bit-level change must be intentional — the `headless_stress_test` and `soak_*` regression tests exist to catch unintended drift. Historical hashes in docs/comments are point-in-time and have been superseded.

## Working conventions (from docs/ENGINE.md §8)

- **Fix the root, never the easy way, for as long as the engine is in development.** The project owner's rule, 2026-11-06. A look that changes, an API that breaks, a test that has to be re-measured or a module that has to move are not reasons to stop short: they are cheap now and expensive once games are built on them. So there are no workarounds, no compatibility shims and no "use this setting to get the right result" where the engine can simply be right, and a known cause found while working on a change is fixed in that change, not written down as a limit. What may stay open is what is really a separate piece of work: name it, say why it is separate, and offer it. Writing a limit into the docs is not the same as dealing with it.
- Each change: **fix → write a regression test → build/test/clippy → done.** Verify behavior-changing physics fixes with `headless_stress_test` + focused scenarios; choose a soak-test horizon *past* the onset of instability (a too-short soak once shipped green while hiding an explosion at frame ~853).
- On bug-hunt sweeps: fan out subagents, then **verify each finding by hand** — this codebase has a documented history of false positives (see ENGINE.md §7 for the list of already-refuted "bugs" — don't re-chase them).
- Known accepted non-goals: narrowphase batch-SIMD (measured ~3% of frame, rejected). **The N≥48 tower non-goal was retired 2026-08-17** — `soak_extreme_tower_n48_stays_bounded` is un-ignored and green; it, N1's ground-size sensitivity and N2's 2 cm-gap collapse were all closed on 2026-08-06 by `be46e01` (the narrowphase depth test's missing tolerance → one-point manifolds at exact contact), and the docs simply hadn't re-run the measurement. See ENGINE.md §7.

## Docs & conventions

- **`docs/STATUS.md`** is the one-page present-tense summary — what works, what is missing, which document holds what. Update it in the same commit as anything that makes a line of it false.
- **`docs/ENGINE.md`** is the single internal engineering doc: architecture, live roadmap, the public-surface contract (§4), determinism/migration contracts, closed research. **Written in English** (translated 2026-08-06 — the bus-factor item D2); many inline code comments are still Turkish. `README.md` = user-facing intro, `CHANGELOG.md` = version history.
- Public API hygiene is continuous — not a 1.0 campaign (§3, restated 2026-08-17): `#[non_exhaustive]` is the default for a public type here — **no count is kept, deliberately**: this line said 96, then 122, and both were wrong when written (101 and 127 at the commits that recorded them), and the figure has since gone *down* rather than climbed. Count it if you need it, don't quote it — and grep the attribute, not the word, which overshoots by ~40 because the types document it. Errors are enums + `Result`. **docs/ENGINE.md §4 is the authority on what may appear on a Stage A public surface — read it before adding a dependency type to any `pub` signature, field, associated type or trait impl.** In short: `glam` is a deliberate permanent public dep; `bevy_reflect` is behind the default-off `reflect` feature and `tracing-subscriber` behind the default-off `tracing-layer` feature (`tracing` 0.1 itself is unconditional — it is frozen and leaves no type in our signatures); `crossbeam-queue` is sealed out of `gizmo-core` by the opaque `asset::AssetDropQueue`, `arrayvec` out of `gizmo-physics-core` by `ContactPoints` + `collision::ContactPointsIter`, and `ron`/`web-time` out of `gizmo-scene` by `error::{ParseError, SerializeError}` + a private `SceneSnapshot::timestamp` (no `pub use ron;`, no `gizmo::ron`); `rustc-hash` is sealed out of `gizmo-physics-rigid` by the opaque `world::EntityIndexMap` (that crate's last unsealed leak, cleared 2026-08-09 — the field stays `pub` and readable, but it is no longer a `HashMap`); `wgpu`/`winit`/`egui` leak intentionally during 0.x. **Known unsealed:** nothing on a Stage A default surface except the deliberate `glam` and `serde`/`serde_json` entries, both accepted in §4 — check there before adding a fifth.
